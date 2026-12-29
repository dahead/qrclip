use super::*;

use crate::public_url::PublicUrl;

fn network(text: &str) -> ClientNetwork {
    ClientNetwork::of(text.parse().expect("valid address"))
}

fn admission() -> Arc<Admission> {
    Admission::new(OriginPolicy::Any, AddressSource::Socket)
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
    let admission = Admission::new(OriginPolicy::Only(url.origin()), AddressSource::Socket);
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
