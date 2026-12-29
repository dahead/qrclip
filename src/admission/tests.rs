use super::*;

use axum::extract::ws::Message;

use crate::occupancy::{
    FULL_NETWORKS_PER_SITE, MAX_CONNECTIONS_PER_NETWORK, MAX_SOCKETS_PER_NETWORK,
};
use crate::public_url::PublicUrl;
use crate::queue::{MemoryCeiling, peer_queue};
use crate::relay::RoomLimit;

fn network(text: &str) -> ClientNetwork {
    ClientNetwork::of(text.parse().expect("valid address"))
}

fn plenty_of_memory() -> Arc<QueueMemory> {
    QueueMemory::new(MemoryCeiling::default())
}

fn admission() -> Arc<Admission> {
    Admission::new(
        OriginPolicy::Any,
        AddressSource::Socket,
        RoomLimit::default().per_network(),
        DataBudget::Unlimited,
        plenty_of_memory(),
    )
}

fn origin_header(origin: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ORIGIN, origin.parse().expect("valid header"));
    headers
}

#[test]
fn caps_connections_per_network() {
    let admission = admission();
    let now = Instant::now();
    let a = network("192.0.2.1");
    // Spread out so that only the connection count can be the reason.
    let later = |i: usize| now + AttemptBudget::REFILL_EVERY * i as u32;
    let permits: Vec<Permit> = (0..MAX_CONNECTIONS_PER_NETWORK)
        .map(|i| admission.admit_network(a, later(i)).expect("below the cap"))
        .collect();
    let at_cap = later(MAX_CONNECTIONS_PER_NETWORK);
    assert_eq!(
        admission.admit_network(a, at_cap).err(),
        Some(Refusal::TooManyConnections)
    );
    assert!(
        admission
            .admit_network(network("192.0.2.2"), at_cap)
            .is_ok()
    );

    drop(permits);
    assert!(admission.admit_network(a, at_cap).is_ok());
}

#[test]
fn caps_connections_per_ipv6_site() {
    let admission = admission();
    let now = Instant::now();
    let in_site = |i: usize| network(&format!("2001:db8:1:{i:x}::1"));
    let most = MAX_CONNECTIONS_PER_NETWORK * FULL_NETWORKS_PER_SITE;
    // Every connection from another network, so that only the site is full.
    let permits: Vec<Permit> = (0..most)
        .map(|i| {
            admission
                .admit_network(in_site(i), now)
                .expect("below the cap")
        })
        .collect();
    assert_eq!(
        admission.admit_network(in_site(0), now).err(),
        Some(Refusal::TooManyConnections)
    );
    let neighbor = network("2001:db8:1:100::1");
    assert!(admission.admit_network(neighbor, now).is_ok());

    drop(permits);
    assert!(admission.admit_network(in_site(0), now).is_ok());
}

#[test]
fn caps_sockets_per_ipv6_site() {
    let admission = admission();
    let now = Instant::now();
    let in_site = |i: usize| {
        let address = format!("[2001:db8:1:{i:x}::1]:50000");
        address.parse().expect("valid address")
    };
    let most = MAX_SOCKETS_PER_NETWORK * FULL_NETWORKS_PER_SITE;
    let permits: Vec<SocketPermit> = (0..most)
        .map(|i| {
            admission
                .take_in_at(in_site(i % 0x100), now)
                .expect("below the cap")
        })
        .collect();
    assert!(admission.take_in_at(in_site(0), now).is_none());
    assert!(admission.take_in_at(in_site(0x100), now).is_some());

    drop(permits);
    assert!(admission.take_in_at(in_site(0), now).is_some());
}

#[test]
fn remembers_a_network_while_it_holds_a_socket() {
    let admission = admission();
    let now = Instant::now();
    let client = "192.0.2.1:50000".parse().expect("valid address");
    let permit = admission.take_in_at(client, now);
    let idle = |admission: &Admission| {
        let mut networks = admission.networks();
        let usage = networks.usage.get_mut(&network("192.0.2.1"));
        usage.expect("known network").is_idle(now)
    };
    assert!(!idle(&admission));
    drop(permit);
    assert!(idle(&admission));
}

#[test]
fn caps_attempts_until_time_passes() {
    let admission = admission();
    let now = Instant::now();
    let a = network("192.0.2.1");
    for _ in 0..AttemptBudget::BURST {
        assert!(admission.admit_network(a, now).is_ok());
    }
    assert_eq!(
        admission.admit_network(a, now).err(),
        Some(Refusal::TooManyAttempts)
    );
    assert!(admission.admit_network(network("192.0.2.2"), now).is_ok());

    let one_more = now + AttemptBudget::REFILL_EVERY;
    assert!(admission.admit_network(a, one_more).is_ok());
    assert_eq!(
        admission.admit_network(a, one_more).err(),
        Some(Refusal::TooManyAttempts)
    );
}

#[test]
fn refused_attempts_use_up_the_budget_too() {
    let admission = admission();
    let now = Instant::now();
    let a = network("192.0.2.1");
    for _ in 0..AttemptBudget::BURST + 5 {
        let _ = admission.admit_network(a, now);
    }
    let half_a_step = now + AttemptBudget::REFILL_EVERY / 2;
    assert_eq!(
        admission.admit_network(a, half_a_step).err(),
        Some(Refusal::TooManyAttempts)
    );
}

#[test]
fn forgets_idle_networks() {
    let admission = admission();
    let now = Instant::now();
    let held = admission.admit_network(network("192.0.2.1"), now);
    for i in 1..MIN_SWEEP_SIZE as u32 {
        let visitor = ClientNetwork::of(std::net::Ipv4Addr::from_bits(i).into());
        drop(admission.admit_network(visitor, now));
    }
    assert_eq!(admission.networks().usage.len(), MIN_SWEEP_SIZE);

    // By now every budget is full again, so only the open connection is left
    // besides the newcomer that triggers the sweep.
    let later = now + AttemptBudget::REFILL_EVERY * 2;
    drop(admission.admit_network(network("192.0.2.2"), later));
    assert_eq!(admission.networks().usage.len(), 2);
    drop(held);
}

#[test]
fn forgets_idle_sites_with_their_networks() {
    let admission = admission();
    let now = Instant::now();
    let held = admission.admit_network(network("2001:db8:1::1"), now);
    for i in 1..MIN_SWEEP_SIZE {
        let visitor = network(&format!("2001:db8:{:x}::1", i + 1));
        drop(admission.admit_network(visitor, now));
    }
    assert_eq!(admission.networks().sites.len(), MIN_SWEEP_SIZE);

    let later = now + AttemptBudget::REFILL_EVERY * 2;
    drop(admission.admit_network(network("192.0.2.2"), later));
    assert_eq!(admission.networks().sites.len(), 1);
    drop(held);
}

#[test]
fn remembers_a_network_while_a_room_it_opened_exists() {
    let admission = admission();
    let now = Instant::now();
    let opener = network("192.0.2.1");
    let permit = admission.admit_network(opener, now).expect("admitted");
    let room = permit.room_share().open().expect("a room");
    drop(permit);

    let later = now + AttemptBudget::REFILL_EVERY * 2;
    let idle = |admission: &Admission| {
        let mut networks = admission.networks();
        let usage = networks.usage.get_mut(&opener).expect("known network");
        usage.is_idle(later)
    };
    assert!(!idle(&admission));
    drop(room);
    assert!(idle(&admission));
}

#[test]
fn any_origin_is_allowed_without_a_public_address() {
    assert!(OriginPolicy::Any.allows(&HeaderMap::new()));
    assert!(OriginPolicy::Any.allows(&origin_header("http://192.168.1.5:8080")));
}

#[test]
fn only_the_public_origin_is_allowed() {
    let url = PublicUrl::parse("https://qr.example.org").expect("valid URL");
    let policy = OriginPolicy::Only(url.origin());
    assert!(policy.allows(&origin_header("https://qr.example.org")));
    assert!(!policy.allows(&origin_header("https://evil.example")));
    assert!(!policy.allows(&HeaderMap::new()));
}

#[test]
fn foreign_origin_is_refused_before_anything_is_counted() {
    let url = PublicUrl::parse("https://qr.example.org").expect("valid URL");
    let admission = Admission::new(
        OriginPolicy::Only(url.origin()),
        AddressSource::Socket,
        RoomLimit::default().per_network(),
        DataBudget::Unlimited,
        plenty_of_memory(),
    );
    let socket = "192.0.2.1:50000".parse().expect("valid address");
    assert_eq!(
        admission
            .admit(socket, &origin_header("https://evil.example"))
            .err(),
        Some(Refusal::ForeignOrigin)
    );
    assert!(admission.networks().usage.is_empty());
    assert!(
        admission
            .admit(socket, &origin_header("https://qr.example.org"))
            .is_ok()
    );
}

fn metered(mib_per_hour: u64) -> Arc<Admission> {
    let budget = DataBudget::per_hour(Volume::mebibytes(mib_per_hour)).expect("a limited budget");
    Admission::new(
        OriginPolicy::Any,
        AddressSource::Socket,
        RoomLimit::default().per_network(),
        budget,
        plenty_of_memory(),
    )
}

#[test]
fn without_a_budget_nothing_is_ever_held_off() {
    let admission = admission();
    let now = Instant::now();
    let permit = admission
        .admit_network(network("192.0.2.1"), now)
        .expect("admitted");
    permit.spend_at(Volume::mebibytes(100_000), now);
    assert!(
        !permit
            .receive_at(Volume::default(), now)
            .hold_off()
            .is_some()
    );
}

#[test]
fn a_network_shares_its_data_budget_across_connections() {
    let admission = metered(60);
    let now = Instant::now();
    let a = network("192.0.2.1");
    let first = admission.admit_network(a, now).expect("admitted");
    let second = admission.admit_network(a, now).expect("admitted");
    let other = admission
        .admit_network(network("192.0.2.2"), now)
        .expect("admitted");

    first.spend_at(Volume::mebibytes(61), now);
    assert!(
        first
            .receive_at(Volume::default(), now)
            .hold_off()
            .is_some()
    );
    assert!(
        second
            .receive_at(Volume::default(), now)
            .hold_off()
            .is_some()
    );
    assert!(
        !other
            .receive_at(Volume::default(), now)
            .hold_off()
            .is_some()
    );
    assert!(
        !second
            .receive_at(Volume::default(), now + Duration::from_secs(120))
            .hold_off()
            .is_some()
    );
}

#[test]
fn a_spent_budget_outlives_the_connection() {
    let admission = metered(60);
    let now = Instant::now();
    let a = network("192.0.2.1");
    let permit = admission.admit_network(a, now).expect("admitted");
    permit.spend_at(Volume::mebibytes(90), now);
    drop(permit);

    let back = admission.admit_network(a, now).expect("admitted");
    assert!(back.receive_at(Volume::default(), now).hold_off().is_some());
}

#[test]
fn counts_open_connections() {
    let admission = admission();
    let now = Instant::now();
    let one = admission.admit_network(network("192.0.2.1"), now);
    let two = admission.admit_network(network("192.0.2.2"), now);
    assert_eq!(admission.connection_count(), 2);
    drop(one);
    assert_eq!(admission.connection_count(), 1);
    drop(two);
}

#[test]
fn a_network_shares_its_queue_memory_across_connections() {
    const FRAME: usize = 1024 * 1024;
    let admission = admission();
    let now = Instant::now();
    let waiting_for = |address: &str| {
        let permit = admission
            .admit_network(network(address), now)
            .expect("admitted");
        peer_queue(permit.memory_share())
    };
    // Nobody reads any of these queues.
    let queues: Vec<_> = (0..7).map(|_| waiting_for("192.0.2.1")).collect();
    let taken = queues
        .iter()
        .flat_map(|(sender, _)| std::iter::repeat_n(sender, 16))
        .filter(|sender| sender.relay(Message::Text("x".into()), FRAME))
        .count();
    assert_eq!(taken, 32);

    let (other, _receiver) = waiting_for("192.0.2.2");
    assert!(other.relay(Message::Text("x".into()), FRAME));
}
