//! How many rooms there may be, in all and per client network.

use super::tests::{OTHER, host, last_devices, new_relay, peer_queue, plenty_of_rooms, proof};
use super::*;
use crate::occupancy::{FULL_NETWORKS_PER_SITE, Occupancy};

fn network_with(rooms: usize) -> Occupancy {
    Occupancy::of_network(RoomsPerNetwork::new(rooms).expect("a valid limit"))
}

fn open(relay: &Relay, room: &str, network: &Occupancy) -> Result<PeerId, JoinError> {
    let (tx, _rx) = peer_queue();
    relay.join(room, "pc", &proof(), host(), tx, &network.room_share(None))
}

#[test]
fn a_network_takes_a_fiftieth_of_the_rooms_by_default() {
    let limit = |rooms| RoomLimit::new(rooms).expect("a valid limit").per_network();
    assert_eq!(Some(limit(10_000)), RoomsPerNetwork::new(200));
    assert_eq!(Some(limit(500)), RoomsPerNetwork::new(10));
    // Renewing a key has to work on the smallest server too.
    assert_eq!(limit(1), RoomsPerNetwork::MIN);
    assert_eq!(RoomsPerNetwork::new(1), None);
}

#[test]
fn a_network_opens_only_so_many_rooms() {
    let relay = new_relay();
    let network = network_with(2);
    let first = open(&relay, "a", &network).expect("first room");
    open(&relay, "b", &network).expect("second room");
    assert_eq!(
        open(&relay, "c", &network),
        Err(JoinError::TooManyRoomsOfNetwork)
    );
    assert_eq!(relay.room_count(), 2);
    open(&relay, "c", &network_with(2)).expect("another network's room");

    relay.leave("a", first);
    open(&relay, "d", &network).expect("the place that became free");
}

#[test]
fn ending_a_room_frees_its_place() {
    let relay = new_relay();
    let network = network_with(2);
    let host = open(&relay, "a", &network).expect("first room");
    open(&relay, "b", &network).expect("second room");
    relay.end("a", host);
    open(&relay, "c", &network).expect("the place that became free");
}

#[test]
fn joining_a_room_costs_nothing() {
    let relay = new_relay();
    let network = network_with(2);
    open(&relay, "a", &network).expect("first room");
    open(&relay, "b", &network).expect("second room");
    let (tx, mut rx) = peer_queue();
    let share = network.room_share(None);
    relay
        .join("a", "phone", &proof(), Role::Guest, tx, &share)
        .expect("joins");
    assert_eq!(last_devices(&mut rx), ["pc"]);
    open(&relay, "a", &network).expect("the host comes back");
}

#[test]
fn a_room_counts_for_its_opener_until_it_is_gone() {
    let relay = new_relay();
    let network = network_with(2);
    let pc = open(&relay, "a", &network).expect("first room");
    let (tx, _rx) = peer_queue();
    let phone = relay
        .join("a", "phone", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("joins from another network");
    relay.leave("a", pc);
    assert!(!network.is_empty());
    relay.leave("a", phone);
    assert!(network.is_empty());
}

#[test]
fn a_refused_connection_takes_no_place() {
    let relay = new_relay();
    let network = network_with(2);
    open(&relay, "a", &network_with(2)).expect("a room");
    let stranger = PairingProof::parse(OTHER).expect("valid proof");
    let (tx, _rx) = peer_queue();
    let share = network.room_share(None);
    assert_eq!(
        relay.join("a", "x", &stranger, Role::Guest, tx, &share),
        Err(JoinError::NotPaired)
    );
    assert!(network.is_empty());
}

#[test]
fn a_full_server_opens_no_room_for_anyone() {
    let relay = Relay::new(RoomLimit::new(1).expect("a valid limit"));
    open(&relay, "a", &network_with(2)).expect("the only room");
    let network = network_with(2);
    assert_eq!(open(&relay, "b", &network), Err(JoinError::TooManyRooms));
    assert!(network.is_empty());
}

#[test]
fn the_networks_of_a_site_share_a_higher_limit() {
    let relay = new_relay();
    let rooms = RoomsPerNetwork::MIN;
    let site = Occupancy::of_site(rooms);
    let network = || Occupancy::of_network(rooms).room_share(Some(&site));
    let open = |room: &str, share: &RoomShare| {
        let (tx, _rx) = peer_queue();
        relay.join(room, "pc", &proof(), host(), tx, share)
    };
    let refused = Err(JoinError::TooManyRoomsOfNetwork);

    let mut opened = Vec::new();
    for i in 0..FULL_NETWORKS_PER_SITE {
        let share = network();
        opened.push(open(&format!("{i} first"), &share).expect("a room"));
        open(&format!("{i} second"), &share).expect("a room");
        assert_eq!(open(&format!("{i} third"), &share), refused);
    }
    let one_more = network();
    assert_eq!(open("one more", &one_more), refused);

    relay.leave("0 first", opened[0]);
    open("one more", &one_more).expect("the place that became free");
}
