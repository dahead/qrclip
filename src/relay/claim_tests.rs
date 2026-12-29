//! Who gets into a room, and who may be its host.

use axum::extract::ws::Message;

use super::tests::{
    OTHER, host, host_with, last_devices, new_relay, peer_queue, plenty_of_rooms, proof,
};
use super::*;
use crate::relay::room::MAX_CAPACITY;

fn other_host() -> Role {
    host_with(MAX_CAPACITY, WhenFull::Refuse, OTHER)
}

#[test]
fn a_room_opens_only_to_the_proof_it_was_opened_with() {
    let relay = new_relay();
    let stranger = PairingProof::parse(OTHER).expect("valid proof");
    let (tx, _rx_pc) = peer_queue();
    relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "x", &stranger, Role::Guest, tx, &plenty_of_rooms()),
        Err(JoinError::NotPaired)
    );
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "x", &stranger, other_host(), tx, &plenty_of_rooms()),
        Err(JoinError::NotPaired)
    );
    let (tx, _rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("paired device");
}

#[test]
fn a_device_cannot_replace_the_host_under_its_id() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, mut rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("a");

    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "pc", &proof(), other_host(), tx, &plenty_of_rooms()),
        Err(JoinError::NotTheHost)
    );
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "pc", &proof(), Role::Guest, tx, &plenty_of_rooms()),
        Err(JoinError::NotTheHost)
    );

    // The host is still there and still the host.
    assert_eq!(last_devices(&mut rx_pc), ["a"]);
    assert_eq!(last_devices(&mut rx_a), ["pc"]);
    relay.set_capacity("r", pc, 3);
    let (tx, _rx_b) = peer_queue();
    relay
        .join("r", "b", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("b");
}

#[test]
fn the_claim_outlasts_the_hosts_absence() {
    let relay = new_relay();
    let (tx, _rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, mut rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("a");
    relay.leave("r", pc);

    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "x", &proof(), other_host(), tx, &plenty_of_rooms()),
        Err(JoinError::NotTheHost)
    );
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "pc", &proof(), Role::Guest, tx, &plenty_of_rooms()),
        Err(JoinError::NotTheHost)
    );
    let (tx, _rx_pc) = peer_queue();
    relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("the host returns");
    assert_eq!(last_devices(&mut rx_a), ["pc"]);
}

#[tokio::test]
async fn the_returning_host_replaces_its_own_connection() {
    let relay = new_relay();
    let (tx, mut rx_old) = peer_queue();
    relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, mut rx_new) = peer_queue();
    relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host again");
    assert_eq!(last_devices(&mut rx_new), Vec::<String>::new());
    // Its queue ends, which closes the old session as replaced.
    while let Some(queued) = rx_old.recv().await {
        assert!(matches!(queued.message, Message::Text(_)));
    }
}

#[test]
fn a_device_that_took_the_hosts_id_first_gives_way() {
    let relay = new_relay();
    let (tx, mut rx_fake) = peer_queue();
    relay
        .join("r", "pc", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("room without a host yet");
    let (tx, mut rx_pc) = peer_queue();
    relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host");
    assert_eq!(last_devices(&mut rx_pc), Vec::<String>::new());
    assert_eq!(last_devices(&mut rx_fake), Vec::<String>::new());
    let (tx, _rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("a");
    assert_eq!(last_devices(&mut rx_pc), ["a"]);
}

#[test]
fn an_ended_room_can_be_claimed_anew() {
    let relay = new_relay();
    let (tx, _rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), host(), tx, &plenty_of_rooms())
        .expect("host");
    relay.end("r", pc);
    let (tx, _rx) = peer_queue();
    relay
        .join("r", "pc2", &proof(), other_host(), tx, &plenty_of_rooms())
        .expect("new room");
}
