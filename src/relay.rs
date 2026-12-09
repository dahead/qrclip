//! A room is one pairing (session ID). The server sees only the session ID and
//! ciphertext; the key stays in the clients' URL fragment.
//!
//! A room is a star: the host (the PC showing the QR code) talks to everyone,
//! every other device only to the host. Devices do not see each other, and only
//! the host decides how many devices may join. The default is strict 1:1.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::ws::{CloseFrame, Message};
use serde::Serialize;
use tokio::sync::mpsc;

/// Guards against memory exhaustion by mass-created rooms.
const MAX_ROOMS: usize = 10_000;
/// Host plus one device: the usual pairing of PC and phone.
pub const DEFAULT_CAPACITY: usize = 2;
/// More devices would only multiply the PC's upload.
pub const MAX_CAPACITY: usize = 8;
/// Bounds the memory a host can claim by removing made-up device IDs.
const MAX_REMOVED: usize = 64;

pub type PeerId = u64;
pub type PeerSender = mpsc::Sender<Message>;

#[derive(Debug, PartialEq, Eq)]
pub enum JoinError {
    TooManyRooms,
    RoomFull,
    Removed,
}

/// Why the server ends a connection. The clients tell the reasons apart by the
/// close code (4000-4999 are free for applications).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The same device connected again. The client does not reconnect on its
    /// own, otherwise two tabs of one device would evict each other forever.
    Replaced,
    RoomFull,
    Busy,
    /// The host removed this device from the pairing.
    Removed,
    /// The host ended the pairing for everyone.
    Ended,
}

impl CloseReason {
    fn code(self) -> u16 {
        match self {
            Self::Replaced => 4001,
            Self::RoomFull => 4002,
            Self::Busy => 4003,
            Self::Removed => 4004,
            Self::Ended => 4005,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Replaced => "replaced",
            Self::RoomFull => "room full",
            Self::Busy => "server busy",
            Self::Removed => "removed",
            Self::Ended => "ended",
        }
    }

    pub fn to_message(self) -> Message {
        Message::Close(Some(CloseFrame {
            code: self.code(),
            reason: self.text().into(),
        }))
    }
}

impl From<JoinError> for CloseReason {
    fn from(err: JoinError) -> Self {
        match err {
            JoinError::TooManyRooms => Self::Busy,
            JoinError::RoomFull => Self::RoomFull,
            JoinError::Removed => Self::Removed,
        }
    }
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
    /// Device IDs the host removed; they are refused for as long as the room
    /// exists.
    removed: HashSet<String>,
}

impl Room {
    fn new() -> Self {
        Self {
            peers: HashMap::new(),
            capacity: DEFAULT_CAPACITY,
            removed: HashSet::new(),
        }
    }

    fn is_host(&self, id: PeerId) -> bool {
        self.peers.get(&id).is_some_and(|peer| peer.host)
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
                    if entry.removed.contains(device) {
                        return Err(JoinError::Removed);
                    }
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
            && entry.is_host(from)
        {
            entry.capacity = clamp_capacity(capacity);
        }
    }

    /// Only the host may do this. The device is closed with the reason
    /// "removed" and refused from then on, also when it is away right now.
    pub fn remove_device(&self, room: &str, from: PeerId, device: &str) {
        let closed: Vec<PeerSender> = {
            let mut rooms = self.rooms();
            let Some(entry) = rooms.get_mut(room) else {
                return;
            };
            if !entry.is_host(from) {
                return;
            }
            if entry.removed.len() < MAX_REMOVED {
                entry.removed.insert(device.to_owned());
            }
            let ids: Vec<PeerId> = entry
                .peers
                .iter()
                .filter(|(_, peer)| !peer.host && peer.device == device)
                .map(|(id, _)| *id)
                .collect();
            ids.iter()
                .filter_map(|id| entry.peers.remove(id))
                .map(|peer| peer.sender)
                .collect()
        };
        if closed.is_empty() {
            return;
        }
        for sender in closed {
            let _ = sender.try_send(CloseReason::Removed.to_message());
        }
        self.announce_peers(room);
    }

    /// Only the host may do this. Everyone is closed with the reason "ended",
    /// the host included, which tells it that the others were notified.
    pub fn end(&self, room: &str, from: PeerId) {
        let closed: Vec<PeerSender> = {
            let mut rooms = self.rooms();
            if !rooms.get(room).is_some_and(|entry| entry.is_host(from)) {
                return;
            }
            rooms
                .remove(room)
                .map(|entry| entry.peers.into_values().map(|peer| peer.sender).collect())
                .unwrap_or_default()
        };
        for sender in closed {
            let _ = sender.try_send(CloseReason::Ended.to_message());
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
mod tests;
