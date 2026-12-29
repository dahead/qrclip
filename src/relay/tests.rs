use axum::extract::ws::Message;

use super::*;
use crate::credential::HostSecret;
use crate::queue::{self, MemoryCeiling, PeerReceiver, QueueMemory, Queued};

pub(super) fn new_relay() -> Arc<Relay> {
    Relay::new(RoomLimit::default())
}

/// A queue that never runs out of memory.
pub(super) fn peer_queue() -> (PeerSender, PeerReceiver) {
    queue::peer_queue(QueueMemory::new(MemoryCeiling::default()).share())
}

const PROOF: &str = "PPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPPP";
const SECRET: &str = "SSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSS";
pub(super) const OTHER: &str = "OOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOO";

pub(super) fn proof() -> PairingProof {
    PairingProof::parse(PROOF).expect("valid proof")
}

pub(super) fn host_with(capacity: usize, when_full: WhenFull, secret: &str) -> Role {
    Role::Host {
        capacity,
        when_full,
        secret: HostSecret::parse(secret).expect("valid secret"),
    }
}

pub(super) fn host() -> Role {
    host_with(DEFAULT_CAPACITY, WhenFull::Refuse, SECRET)
}

fn asking_host() -> Role {
    host_with(DEFAULT_CAPACITY, WhenFull::Knock, SECRET)
}

/// The last list of waiting devices the host received.
fn last_knocks(rx: &mut PeerReceiver) -> Vec<String> {
    let mut last = None;
    while let Some(Message::Text(t)) = rx.try_recv() {
        let json: serde_json::Value = serde_json::from_str(&t).unwrap();
        if json["type"] == "knocks" {
            last = Some(json);
        }
    }
    last.expect("no list of waiting devices received")["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap().to_owned())
        .collect()
}

fn text_of(queued: Option<Queued>) -> String {
    match queued.map(|queued| queued.message) {
        Some(Message::Text(t)) => t.to_string(),
        other => panic!("expected a text message, got: {other:?}"),
    }
}

/// The last device list a client received, sorted.
pub(super) fn last_devices(rx: &mut PeerReceiver) -> Vec<String> {
    let mut last = None;
    while let Some(Message::Text(t)) = rx.try_recv() {
        let json: serde_json::Value = serde_json::from_str(&t).unwrap();
        if json["type"] == "peers" {
            last = Some(json);
        }
    }
    let json = last.expect("no device list received");
    let mut devices: Vec<String> = json["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap().to_owned())
        .collect();
    devices.sort();
    assert_eq!(json["count"], devices.len());
    devices
}

#[tokio::test]
async fn forwards_between_host_and_guest_and_cleans_up() {
    let relay = new_relay();
    let (tx_a, mut rx_a) = peer_queue();
    let (tx_b, mut rx_b) = peer_queue();

    let a = relay
        .join("room", "pc", &proof(), host(), tx_a)
        .expect("join a");
    assert_eq!(
        text_of(rx_a.recv().await),
        r#"{"type":"peers","count":0,"devices":[]}"#
    );
    let b = relay
        .join("room", "phone", &proof(), Role::Guest, tx_b)
        .expect("join b");
    assert_eq!(
        text_of(rx_a.recv().await),
        r#"{"type":"peers","count":1,"devices":["phone"]}"#
    );
    assert_eq!(
        text_of(rx_b.recv().await),
        r#"{"type":"peers","count":1,"devices":["pc"]}"#
    );

    relay.forward("room", a, None, "abc");
    assert_eq!(
        text_of(rx_b.recv().await),
        r#"{"type":"msg","from":"pc","data":"abc"}"#
    );
    relay.forward("room", b, None, "xyz");
    assert_eq!(
        text_of(rx_a.recv().await),
        r#"{"type":"msg","from":"phone","data":"xyz"}"#
    );

    relay.leave("room", a);
    relay.leave("room", b);
    assert_eq!(relay.room_count(), 0);
}

#[test]
fn one_to_one_by_default() {
    let relay = new_relay();
    let (tx, _rx_pc) = peer_queue();
    relay.join("r", "pc", &proof(), host(), tx).expect("host");
    let (tx, _rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx)
        .expect("guest");
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "b", &proof(), Role::Guest, tx),
        Err(JoinError::RoomFull)
    );
}

#[test]
fn keeps_a_seat_for_the_absent_host() {
    let relay = new_relay();
    let (tx, _rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx)
        .expect("guest");
    let (tx, _rx_b) = peer_queue();
    assert_eq!(
        relay.join("r", "b", &proof(), Role::Guest, tx),
        Err(JoinError::RoomFull)
    );
    let (tx, _rx_pc) = peer_queue();
    relay
        .join("r", "pc", &proof(), host(), tx)
        .expect("host always gets in");
    let (tx, _rx_pc2) = peer_queue();
    assert_eq!(
        relay.join(
            "r",
            "pc2",
            &proof(),
            host_with(DEFAULT_CAPACITY, WhenFull::Refuse, OTHER),
            tx
        ),
        Err(JoinError::NotTheHost)
    );
}

#[test]
fn only_the_host_grows_the_group() {
    let relay = new_relay();
    let (tx, _rx_pc) = peer_queue();
    let pc = relay.join("r", "pc", &proof(), host(), tx).expect("host");
    let (tx, _rx_a) = peer_queue();
    let a = relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");

    relay.set_capacity("r", a, 5);
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "b", &proof(), Role::Guest, tx),
        Err(JoinError::RoomFull)
    );

    relay.set_capacity("r", pc, 3);
    let (tx, _rx_b) = peer_queue();
    relay
        .join("r", "b", &proof(), Role::Guest, tx)
        .expect("b after growing");
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "c", &proof(), Role::Guest, tx),
        Err(JoinError::RoomFull)
    );
}

#[tokio::test]
async fn guests_only_see_and_reach_the_host() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join(
            "r",
            "pc",
            &proof(),
            host_with(3, WhenFull::Refuse, SECRET),
            tx,
        )
        .expect("host");
    let (tx, mut rx_a) = peer_queue();
    let a = relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");
    let (tx, mut rx_b) = peer_queue();
    relay.join("r", "b", &proof(), Role::Guest, tx).expect("b");

    assert_eq!(last_devices(&mut rx_pc), ["a", "b"]);
    assert_eq!(last_devices(&mut rx_a), ["pc"]);
    assert_eq!(last_devices(&mut rx_b), ["pc"]);

    // A guest cannot reach other guests, not even when addressing them.
    relay.forward("r", a, Some("b"), "nope");
    relay.forward("r", a, None, "hi");
    assert_eq!(
        text_of(rx_pc.recv().await),
        r#"{"type":"msg","from":"a","data":"hi"}"#
    );
    assert!(rx_b.try_recv().is_none());

    relay.forward("r", pc, Some("b"), "only b");
    assert_eq!(
        text_of(rx_b.recv().await),
        r#"{"type":"msg","from":"pc","data":"only b"}"#
    );
    assert!(rx_a.try_recv().is_none());
}

fn close_code(queued: Option<Queued>) -> u16 {
    match queued.map(|queued| queued.message) {
        Some(Message::Close(Some(frame))) => frame.code,
        other => panic!("expected a close message, got: {other:?}"),
    }
}

#[tokio::test]
async fn host_removes_a_device_for_good() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay.join("r", "pc", &proof(), host(), tx).expect("host");
    let (tx, mut rx_a) = peer_queue();
    let a = relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");

    // A guest cannot remove anyone.
    relay.remove_device("r", a, "pc");
    relay.remove_device("r", a, "a");
    assert_eq!(last_devices(&mut rx_pc), ["a"]);
    assert_eq!(last_devices(&mut rx_a), ["pc"]);

    relay.remove_device("r", pc, "a");
    assert_eq!(close_code(rx_a.recv().await), 4004);
    assert!(last_devices(&mut rx_pc).is_empty());
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "a", &proof(), Role::Guest, tx),
        Err(JoinError::Removed)
    );
    // The seat is free again for another device.
    let (tx, _rx_b) = peer_queue();
    relay.join("r", "b", &proof(), Role::Guest, tx).expect("b");

    // Removing an absent device keeps it out when it returns.
    relay.remove_device("r", pc, "c");
    relay.set_capacity("r", pc, 3);
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "c", &proof(), Role::Guest, tx),
        Err(JoinError::Removed)
    );
}

#[tokio::test]
async fn host_ends_the_pairing_for_everyone() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay.join("r", "pc", &proof(), host(), tx).expect("host");
    let (tx, mut rx_a) = peer_queue();
    let a = relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");
    last_devices(&mut rx_pc);
    last_devices(&mut rx_a);

    relay.end("r", a);
    assert_eq!(relay.room_count(), 1);

    relay.end("r", pc);
    assert_eq!(close_code(rx_a.recv().await), 4005);
    assert_eq!(close_code(rx_pc.recv().await), 4005);
    assert_eq!(relay.room_count(), 0);
    // Late cleanups of the closed sessions find nothing to do.
    relay.leave("r", a);
    relay.leave("r", pc);
    assert_eq!(relay.room_count(), 0);
}

#[tokio::test]
async fn same_device_replaces_its_old_connection() {
    let relay = new_relay();
    let (tx_pc, mut rx_pc) = peer_queue();
    let (tx_old, mut rx_old) = peer_queue();
    let (tx_new, mut rx_new) = peer_queue();

    relay
        .join("r", "pc", &proof(), host(), tx_pc)
        .expect("join pc");
    let old = relay
        .join("r", "phone", &proof(), Role::Guest, tx_old)
        .expect("join phone");
    assert_eq!(last_devices(&mut rx_old), ["pc"]);
    let new = relay
        .join("r", "phone", &proof(), Role::Guest, tx_new)
        .expect("rejoin phone");
    assert_ne!(old, new);

    // The old connection's sender is dropped, so its session ends.
    assert!(rx_old.recv().await.is_none());
    assert_eq!(last_devices(&mut rx_new), ["pc"]);

    // A late cleanup of the old session changes nothing anymore.
    while rx_pc.try_recv().is_some() {}
    relay.leave("r", old);
    assert!(rx_pc.try_recv().is_none());
    relay.forward("r", new, None, "abc");
    assert_eq!(
        text_of(rx_pc.recv().await),
        r#"{"type":"msg","from":"phone","data":"abc"}"#
    );
}

#[tokio::test]
async fn a_full_room_lets_devices_knock_when_the_host_asks_for_it() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), asking_host(), tx)
        .expect("host");
    let (tx, mut rx_a) = peer_queue();
    let a = relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");
    let (tx, mut rx_b) = peer_queue();
    let b = relay
        .join("r", "b", &proof(), Role::Guest, tx)
        .expect("b knocks");

    assert_eq!(text_of(rx_b.recv().await), r#"{"type":"knocking"}"#);
    assert_eq!(last_knocks(&mut rx_pc), ["b"]);
    // Outside the room it reaches nobody, and only the host lets it in.
    relay.forward("r", b, None, "abc");
    relay.admit("r", b, "b");
    relay.admit("r", a, "b");
    assert!(rx_pc.try_recv().is_none());
    assert!(rx_b.try_recv().is_none());

    relay.admit("r", pc, "b");
    assert_eq!(last_devices(&mut rx_b), ["pc"]);
    assert_eq!(last_devices(&mut rx_a), ["pc"]);
    relay.forward("r", b, None, "abc");
    let mut from_b = None;
    let mut knocks = None;
    while let Some(Message::Text(t)) = rx_pc.try_recv() {
        let json: serde_json::Value = serde_json::from_str(&t).unwrap();
        match json["type"].as_str() {
            Some("msg") => from_b = Some(json),
            Some("knocks") => knocks = Some(json),
            _ => {}
        }
    }
    assert_eq!(from_b.expect("message from b")["from"], "b");
    assert_eq!(
        knocks.expect("waiting list")["devices"],
        serde_json::json!([])
    );

    // The seat was added for b alone: the next device has to knock again.
    let (tx, mut rx_c) = peer_queue();
    relay
        .join("r", "c", &proof(), Role::Guest, tx)
        .expect("c knocks");
    assert_eq!(text_of(rx_c.recv().await), r#"{"type":"knocking"}"#);
}

#[tokio::test]
async fn knocking_ends_when_the_host_denies_it_or_turns_it_off() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), asking_host(), tx)
        .expect("host");
    let (tx, _rx_a) = peer_queue();
    relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");
    let (tx, mut rx_b) = peer_queue();
    relay
        .join("r", "b", &proof(), Role::Guest, tx)
        .expect("b knocks");
    let (tx, mut rx_c) = peer_queue();
    let c = relay
        .join("r", "c", &proof(), Role::Guest, tx)
        .expect("c knocks");
    assert_eq!(last_knocks(&mut rx_pc), ["b", "c"]);

    // Denied devices stay out like removed ones.
    relay.remove_device("r", pc, "b");
    assert_eq!(text_of(rx_b.recv().await), r#"{"type":"knocking"}"#);
    assert_eq!(close_code(rx_b.recv().await), 4004);
    assert_eq!(last_knocks(&mut rx_pc), ["c"]);
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "b", &proof(), Role::Guest, tx),
        Err(JoinError::Removed)
    );

    // A guest cannot change what happens to a full room.
    relay.set_when_full("r", c, WhenFull::Refuse);
    assert!(rx_pc.try_recv().is_none());

    relay.set_when_full("r", pc, WhenFull::Refuse);
    assert_eq!(text_of(rx_c.recv().await), r#"{"type":"knocking"}"#);
    assert_eq!(close_code(rx_c.recv().await), 4002);
    assert!(last_knocks(&mut rx_pc).is_empty());
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "c", &proof(), Role::Guest, tx),
        Err(JoinError::RoomFull)
    );
}

#[tokio::test]
async fn a_returning_host_learns_who_is_waiting() {
    let relay = new_relay();
    let (tx, _rx) = peer_queue();
    let old_pc = relay
        .join("r", "pc", &proof(), asking_host(), tx)
        .expect("host");
    let (tx, _rx_a) = peer_queue();
    let a = relay.join("r", "a", &proof(), Role::Guest, tx).expect("a");
    let (tx, _rx_b) = peer_queue();
    let b = relay
        .join("r", "b", &proof(), Role::Guest, tx)
        .expect("b knocks");

    relay.leave("r", old_pc);
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), asking_host(), tx)
        .expect("host again");
    assert_eq!(last_knocks(&mut rx_pc), ["b"]);

    // A waiting device that gives up disappears from the list.
    relay.leave("r", b);
    assert!(last_knocks(&mut rx_pc).is_empty());

    // The room lives as long as anyone is connected, waiting devices included.
    let (tx, _rx_c) = peer_queue();
    let c = relay
        .join("r", "c", &proof(), Role::Guest, tx)
        .expect("c knocks");
    relay.leave("r", a);
    relay.leave("r", pc);
    assert_eq!(relay.room_count(), 1);
    relay.leave("r", c);
    assert_eq!(relay.room_count(), 0);
}

#[tokio::test]
async fn drops_frames_beyond_the_memory_ceiling() {
    const ROOM: &str = "room";
    let ceiling = MemoryCeiling::mebibytes(16).expect("valid ceiling");
    let memory = QueueMemory::new(ceiling);
    let peer_queue = || queue::peer_queue(memory.share());
    let relay = new_relay();
    let host = host_with(3, WhenFull::Refuse, SECRET);
    let (tx, _rx_pc) = peer_queue();
    let pc = relay.join(ROOM, "pc", &proof(), host, tx).unwrap();
    let (tx, mut rx_a) = peer_queue();
    relay.join(ROOM, "a", &proof(), Role::Guest, tx).unwrap();
    let (tx, _rx_b) = peer_queue();
    relay.join(ROOM, "b", &proof(), Role::Guest, tx).unwrap();

    // Each frame waits for both phones, so eight of them fill 16 MiB while
    // both queues still have room.
    let frame = "A".repeat(1024 * 1024);
    for _ in 0..8 {
        assert_eq!(relay.forward(ROOM, pc, None, &frame), 2);
    }
    assert_eq!(relay.forward(ROOM, pc, None, &frame), 0);

    // One phone takes its frames: that memory is free again.
    while rx_a.try_recv().is_some() {}
    assert_eq!(relay.forward(ROOM, pc, None, &frame), 2);
}

#[tokio::test]
async fn tells_one_device_alone() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay.join("r", "pc", &proof(), host(), tx).unwrap();
    let (tx, mut rx_a) = peer_queue();
    relay.join("r", "a", &proof(), Role::Guest, tx).unwrap();
    while rx_pc.try_recv().is_some() {}
    while rx_a.try_recv().is_some() {}

    let event = ServerEvent::Holdoff {
        ms: 1500,
        per_hour: 1024,
    };
    relay.tell("r", pc, event);
    assert_eq!(
        text_of(rx_pc.recv().await),
        r#"{"type":"holdoff","ms":1500,"per_hour":1024}"#
    );
    assert!(rx_a.try_recv().is_none());
}

#[test]
fn a_hold_off_is_told_in_whole_milliseconds_rounded_up() {
    use crate::traffic::{DataBudget, Volume};
    use std::time::Instant;

    let now = Instant::now();
    // One MiB per minute, overdrawn by two.
    let mut allowance = DataBudget::per_hour(Volume::mebibytes(60))
        .and_then(|budget| budget.allowance(now))
        .expect("a limited budget");
    allowance.spend(Volume::mebibytes(62), now);
    let hold_off = allowance
        .receive(Volume::default(), now)
        .hold_off()
        .expect("held off");
    let json = ServerEvent::from(hold_off).to_message();
    assert_eq!(
        text_of(json.map(Queued::new)),
        r#"{"type":"holdoff","ms":120001,"per_hour":62914560}"#
    );
}
