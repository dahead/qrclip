//! A room is one pairing (session ID). The server sees only the session ID and
//! ciphertext; the key stays in the clients' URL fragment.
//!
//! A room is a star: the host (the PC showing the QR code) talks to everyone,
//! every other device only to the host. Devices do not see each other, and only
//! the host decides how many devices may join. The default is strict 1:1.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::ws::Message;
use serde::Serialize;
use tokio::sync::mpsc;

/// Guards against memory exhaustion by mass-created rooms.
const MAX_ROOMS: usize = 10_000;
/// Host plus one device: the usual pairing of PC and phone.
pub const DEFAULT_CAPACITY: usize = 2;
/// More devices would only multiply the PC's upload.
pub const MAX_CAPACITY: usize = 8;

pub type PeerId = u64;
pub type PeerSender = mpsc::Sender<Message>;

#[derive(Debug, PartialEq, Eq)]
pub enum JoinError {
    TooManyRooms,
    RoomFull,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ServerEvent<'a> {
    /// Device IDs this client can reach: for the host all others, for
    /// everyone else just the host.
    Peers {
        count: usize,
        devices: Vec<&'a str>,
    },
    Msg {
        from: &'a str,
        data: &'a str,
    },
}

impl ServerEvent<'_> {
    pub fn to_message(&self) -> Option<Message> {
        serde_json::to_string(self)
            .ok()
            .map(|json| Message::Text(json.into()))
    }
}

struct Peer {
    /// Random ID stored by the client. A reconnecting device replaces its old
    /// connection instead of being refused as another device (the old one
    /// would only go away after the idle timeout).
    device: String,
    host: bool,
    sender: PeerSender,
}

struct Room {
    peers: HashMap<PeerId, Peer>,
    /// Counts the host. A seat stays free for the host even while it is
    /// disconnected, so it gets back in after a reload.
    capacity: usize,
}

impl Room {
    fn new() -> Self {
        Self {
            peers: HashMap::new(),
            capacity: DEFAULT_CAPACITY,
        }
    }

    fn host(&self) -> Option<&Peer> {
        self.peers.values().find(|peer| peer.host)
    }

    fn guests(&self) -> usize {
        self.peers.values().filter(|peer| !peer.host).count()
    }

    fn visible_to<'a>(&'a self, viewer: &'a Peer) -> impl Iterator<Item = &'a Peer> {
        self.peers
            .values()
            .filter(move |peer| peer.device != viewer.device && (viewer.host || peer.host))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Role {
    Host { capacity: usize },
    Guest,
}

type Rooms = HashMap<String, Room>;

#[derive(Default)]
pub struct Relay {
    rooms: Mutex<Rooms>,
    next_peer_id: AtomicU64,
}

pub fn clamp_capacity(capacity: usize) -> usize {
    capacity.clamp(DEFAULT_CAPACITY, MAX_CAPACITY)
}

impl Relay {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A poisoned mutex only results from a panic in another thread; the map
    /// stays consistent, so it is used anyway.
    fn rooms(&self) -> MutexGuard<'_, Rooms> {
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An older connection of the same device is removed; dropping its sender
    /// ends its session.
    pub fn join(
        &self,
        room: &str,
        device: &str,
        role: Role,
        sender: PeerSender,
    ) -> Result<PeerId, JoinError> {
        let id = self.next_peer_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut rooms = self.rooms();
            let room_count = rooms.len();
            let entry = match rooms.get_mut(room) {
                Some(entry) => entry,
                None if room_count >= MAX_ROOMS => return Err(JoinError::TooManyRooms),
                None => rooms.entry(room.to_owned()).or_insert_with(Room::new),
            };
            entry.peers.retain(|_, peer| peer.device != device);
            let host = match role {
                Role::Host { capacity } => {
                    // A second host would be another PC using the same code.
                    if entry.host().is_some() {
                        return Err(JoinError::RoomFull);
                    }
                    entry.capacity = clamp_capacity(capacity);
                    true
                }
                Role::Guest => {
                    if entry.guests() + 1 >= entry.capacity {
                        return Err(JoinError::RoomFull);
                    }
                    false
                }
            };
            let device = device.to_owned();
            entry.peers.insert(
                id,
                Peer {
                    device,
                    host,
                    sender,
                },
            );
        }
        self.announce_peers(room);
        Ok(id)
    }

    pub fn leave(&self, room: &str, id: PeerId) {
        let removed = {
            let mut rooms = self.rooms();
            let Some(entry) = rooms.get_mut(room) else {
                return;
            };
            let removed = entry.peers.remove(&id).is_some();
            if entry.peers.is_empty() {
                rooms.remove(room);
            }
            removed
        };
        // Connections that were already replaced do not change the peer count.
        if removed {
            self.announce_peers(room);
        }
    }

    /// Only the host may change it; devices already connected stay in.
    pub fn set_capacity(&self, room: &str, from: PeerId, capacity: usize) {
        let mut rooms = self.rooms();
        if let Some(entry) = rooms.get_mut(room)
            && entry.peers.get(&from).is_some_and(|peer| peer.host)
        {
            entry.capacity = clamp_capacity(capacity);
        }
    }

    /// Sends to `to` if given and reachable, otherwise to every device the
    /// sender can reach.
    pub fn forward(&self, room: &str, from: PeerId, to: Option<&str>, data: &str) {
        let targets: Vec<PeerSender>;
        let message;
        {
            let rooms = self.rooms();
            let Some(entry) = rooms.get(room) else {
                return;
            };
            let Some(sender) = entry.peers.get(&from) else {
                return;
            };
            message = (ServerEvent::Msg {
                from: &sender.device,
                data,
            })
            .to_message();
            targets = entry
                .visible_to(sender)
                .filter(|peer| to.is_none_or(|to| peer.device == to))
                .map(|peer| peer.sender.clone())
                .collect();
        }
        let Some(message) = message else {
            return;
        };
        for sender in targets {
            // A full queue means the client is stuck; drop instead of blocking.
            let _ = sender.try_send(message.clone());
        }
    }

    /// Everyone gets their own view: the host sees all, the others only the host.
    fn announce_peers(&self, room: &str) {
        let views: Vec<(PeerSender, Option<Message>)> = self
            .rooms()
            .get(room)
            .map(|entry| {
                entry
                    .peers
                    .values()
                    .map(|viewer| {
                        let devices: Vec<&str> = entry
                            .visible_to(viewer)
                            .map(|peer| peer.device.as_str())
                            .collect();
                        let count = devices.len();
                        let event = ServerEvent::Peers { count, devices };
                        (viewer.sender.clone(), event.to_message())
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (sender, message) in views {
            if let Some(message) = message {
                let _ = sender.try_send(message);
            }
        }
    }

    #[cfg(test)]
    fn room_count(&self) -> usize {
        self.rooms().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: Role = Role::Host {
        capacity: DEFAULT_CAPACITY,
    };

    fn text_of(msg: Option<Message>) -> String {
        match msg {
            Some(Message::Text(t)) => t.to_string(),
            other => panic!("expected a text message, got: {other:?}"),
        }
    }

    /// The last device list a client received, sorted.
    fn last_devices(rx: &mut mpsc::Receiver<Message>) -> Vec<String> {
        let mut last = None;
        while let Ok(Message::Text(t)) = rx.try_recv() {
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
        let relay = Relay::new();
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (tx_b, mut rx_b) = mpsc::channel(8);

        let a = relay.join("room", "pc", HOST, tx_a).expect("join a");
        assert_eq!(
            text_of(rx_a.recv().await),
            r#"{"type":"peers","count":0,"devices":[]}"#
        );
        let b = relay
            .join("room", "phone", Role::Guest, tx_b)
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
        let relay = Relay::new();
        let (tx, _rx_pc) = mpsc::channel(8);
        relay.join("r", "pc", HOST, tx).expect("host");
        let (tx, _rx_a) = mpsc::channel(8);
        relay.join("r", "a", Role::Guest, tx).expect("guest");
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "b", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );
    }

    #[test]
    fn keeps_a_seat_for_the_absent_host() {
        let relay = Relay::new();
        let (tx, _rx_a) = mpsc::channel(8);
        relay.join("r", "a", Role::Guest, tx).expect("guest");
        let (tx, _rx_b) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "b", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );
        let (tx, _rx_pc) = mpsc::channel(8);
        relay
            .join("r", "pc", HOST, tx)
            .expect("host always gets in");
        let (tx, _rx_pc2) = mpsc::channel(8);
        assert_eq!(relay.join("r", "pc2", HOST, tx), Err(JoinError::RoomFull));
    }

    #[test]
    fn only_the_host_grows_the_group() {
        let relay = Relay::new();
        let (tx, _rx_pc) = mpsc::channel(8);
        let pc = relay.join("r", "pc", HOST, tx).expect("host");
        let (tx, _rx_a) = mpsc::channel(8);
        let a = relay.join("r", "a", Role::Guest, tx).expect("a");

        relay.set_capacity("r", a, 5);
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "b", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );

        relay.set_capacity("r", pc, 3);
        let (tx, _rx_b) = mpsc::channel(8);
        relay
            .join("r", "b", Role::Guest, tx)
            .expect("b after growing");
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "c", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );
    }

    #[tokio::test]
    async fn guests_only_see_and_reach_the_host() {
        let relay = Relay::new();
        let (tx, mut rx_pc) = mpsc::channel(16);
        let pc = relay
            .join("r", "pc", Role::Host { capacity: 3 }, tx)
            .expect("host");
        let (tx, mut rx_a) = mpsc::channel(16);
        let a = relay.join("r", "a", Role::Guest, tx).expect("a");
        let (tx, mut rx_b) = mpsc::channel(16);
        relay.join("r", "b", Role::Guest, tx).expect("b");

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
        assert!(rx_b.try_recv().is_err());

        relay.forward("r", pc, Some("b"), "only b");
        assert_eq!(
            text_of(rx_b.recv().await),
            r#"{"type":"msg","from":"pc","data":"only b"}"#
        );
        assert!(rx_a.try_recv().is_err());
    }

    #[tokio::test]
    async fn same_device_replaces_its_old_connection() {
        let relay = Relay::new();
        let (tx_pc, mut rx_pc) = mpsc::channel(8);
        let (tx_old, mut rx_old) = mpsc::channel(8);
        let (tx_new, mut rx_new) = mpsc::channel(8);

        relay.join("r", "pc", HOST, tx_pc).expect("join pc");
        let old = relay
            .join("r", "phone", Role::Guest, tx_old)
            .expect("join phone");
        assert_eq!(last_devices(&mut rx_old), ["pc"]);
        let new = relay
            .join("r", "phone", Role::Guest, tx_new)
            .expect("rejoin phone");
        assert_ne!(old, new);

        // The old connection's sender is dropped, so its session ends.
        assert!(rx_old.recv().await.is_none());
        assert_eq!(last_devices(&mut rx_new), ["pc"]);

        // A late cleanup of the old session changes nothing anymore.
        while rx_pc.try_recv().is_ok() {}
        relay.leave("r", old);
        assert!(rx_pc.try_recv().is_err());
        relay.forward("r", new, None, "abc");
        assert_eq!(
            text_of(rx_pc.recv().await),
            r#"{"type":"msg","from":"phone","data":"abc"}"#
        );
    }
}
