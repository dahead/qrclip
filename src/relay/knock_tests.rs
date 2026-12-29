//! Devices that find the room full and ask to be let in.

use axum::extract::ws::Message;

use super::tests::{
    SECRET, close_code, host_with, last_devices, new_relay, peer_queue, plenty_of_rooms, proof,
    text_of,
};
use super::*;
use crate::queue::PeerReceiver;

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

#[tokio::test]
async fn a_full_room_lets_devices_knock_when_the_host_asks_for_it() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), asking_host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, mut rx_a) = peer_queue();
    let a = relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("a");
    let (tx, mut rx_b) = peer_queue();
    let b = relay
        .join("r", "b", &proof(), Role::Guest, tx, &plenty_of_rooms())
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
        .join("r", "c", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("c knocks");
    assert_eq!(text_of(rx_c.recv().await), r#"{"type":"knocking"}"#);
}

#[tokio::test]
async fn knocking_ends_when_the_host_denies_it_or_turns_it_off() {
    let relay = new_relay();
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), asking_host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, _rx_a) = peer_queue();
    relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("a");
    let (tx, mut rx_b) = peer_queue();
    relay
        .join("r", "b", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("b knocks");
    let (tx, mut rx_c) = peer_queue();
    let c = relay
        .join("r", "c", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("c knocks");
    assert_eq!(last_knocks(&mut rx_pc), ["b", "c"]);

    // Denied devices stay out like removed ones.
    relay.remove_device("r", pc, "b");
    assert_eq!(text_of(rx_b.recv().await), r#"{"type":"knocking"}"#);
    assert_eq!(close_code(rx_b.recv().await), 4004);
    assert_eq!(last_knocks(&mut rx_pc), ["c"]);
    let (tx, _rx) = peer_queue();
    assert_eq!(
        relay.join("r", "b", &proof(), Role::Guest, tx, &plenty_of_rooms()),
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
        relay.join("r", "c", &proof(), Role::Guest, tx, &plenty_of_rooms()),
        Err(JoinError::RoomFull)
    );
}

#[tokio::test]
async fn a_returning_host_learns_who_is_waiting() {
    let relay = new_relay();
    let (tx, _rx) = peer_queue();
    let old_pc = relay
        .join("r", "pc", &proof(), asking_host(), tx, &plenty_of_rooms())
        .expect("host");
    let (tx, _rx_a) = peer_queue();
    let a = relay
        .join("r", "a", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("a");
    let (tx, _rx_b) = peer_queue();
    let b = relay
        .join("r", "b", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("b knocks");

    relay.leave("r", old_pc);
    let (tx, mut rx_pc) = peer_queue();
    let pc = relay
        .join("r", "pc", &proof(), asking_host(), tx, &plenty_of_rooms())
        .expect("host again");
    assert_eq!(last_knocks(&mut rx_pc), ["b"]);

    // A waiting device that gives up disappears from the list.
    relay.leave("r", b);
    assert!(last_knocks(&mut rx_pc).is_empty());

    // The room lives as long as anyone is connected, waiting devices included.
    let (tx, _rx_c) = peer_queue();
    let c = relay
        .join("r", "c", &proof(), Role::Guest, tx, &plenty_of_rooms())
        .expect("c knocks");
    relay.leave("r", a);
    relay.leave("r", pc);
    assert_eq!(relay.room_count(), 1);
    relay.leave("r", c);
    assert_eq!(relay.room_count(), 0);
}
