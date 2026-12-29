//! A room is one pairing (session ID). The server sees only the session ID and
//! ciphertext; the key stays in the clients' URL fragment.
//!
//! A room is a star: the host (the PC showing the QR code) talks to everyone,
//! every other device only to the host. Devices do not see each other, and only
//! the host decides how many devices may join. The default is strict 1:1.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::ws::Message;

use crate::credential::{HostSecret, PairingProof};
use crate::queue::{PeerSender, QueueMemory};

mod event;

pub use event::{CloseReason, ServerEvent};

/// Guards against memory exhaustion by mass-created rooms. Every connection
/// can hold a queue of frames, so a small machine needs a lower limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomLimit(usize);

impl RoomLimit {
    /// A server without rooms would relay nothing.
    pub fn new(rooms: usize) -> Option<Self> {
        (rooms > 0).then_some(Self(rooms))
    }
}

impl Default for RoomLimit {
    fn default() -> Self {
        Self(10_000)
    }
}
/// Host plus one device: the usual pairing of PC and phone.
pub const DEFAULT_CAPACITY: usize = 2;
/// More devices would only multiply the PC's upload.
pub const MAX_CAPACITY: usize = 8;
/// Bounds the memory a host can claim by removing made-up device IDs.
const MAX_REMOVED: usize = 64;
/// Bounds the connections a full room holds open for devices nobody let in.
const MAX_KNOCKERS: usize = 8;

pub type PeerId = u64;

#[derive(Debug, PartialEq, Eq)]
pub enum JoinError {
    TooManyRooms,
    RoomFull,
    Removed,
    /// The session ID is right, but not the proof of holding its key.
    NotPaired,
    /// Came as the host, or under the host's device ID, without the secret
    /// of the host that claimed the room.
    NotTheHost,
}

struct Peer {
    /// Random ID stored by the client. A reconnecting device replaces its old
    /// connection instead of being refused as another device (the old one
    /// would only go away after the idle timeout).
    device: String,
    host: bool,
    sender: PeerSender,
}

/// A device that found the room full and waits for the host to let it in. It
/// neither sees nor reaches anyone.
struct Knocker {
    device: String,
    sender: PeerSender,
}

/// What happens to a device that finds the room full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WhenFull {
    /// It is turned away, so nobody learns about a pairing by trying.
    #[default]
    Refuse,
    /// It waits, and the host is asked whether to let it in.
    Knock,
}

/// The host a room belongs to. Every device of a pairing holds the same key,
/// so without this any of them could come back as the host, read what the
/// others send and end the pairing.
struct HostClaim {
    secret: HostSecret,
    /// Announced to the devices as the host's ID, so none of them may use it.
    device: String,
}

struct Room {
    /// Set by whoever opens the room; everyone after has to show the same.
    proof: PairingProof,
    /// Made by the first host to arrive and kept while the room exists, also
    /// while that host is away.
    host_claim: Option<HostClaim>,
    peers: HashMap<PeerId, Peer>,
    knockers: HashMap<PeerId, Knocker>,
    when_full: WhenFull,
    /// Counts the host. A seat stays free for the host even while it is
    /// disconnected, so it gets back in after a reload.
    capacity: usize,
    /// Device IDs the host removed; they are refused for as long as the room
    /// exists.
    removed: HashSet<String>,
}

impl Room {
    fn new(proof: PairingProof) -> Self {
        Self {
            proof,
            host_claim: None,
            peers: HashMap::new(),
            knockers: HashMap::new(),
            when_full: WhenFull::default(),
            capacity: DEFAULT_CAPACITY,
            removed: HashSet::new(),
        }
    }

    /// The first host claims the room; after that only its secret makes a
    /// connection the host.
    fn seat_host(&mut self, device: &str, secret: &HostSecret) -> Result<(), JoinError> {
        match &mut self.host_claim {
            Some(claim) if claim.secret.matches(secret) => device.clone_into(&mut claim.device),
            Some(_) => return Err(JoinError::NotTheHost),
            None => {
                self.host_claim = Some(HostClaim {
                    secret: secret.clone(),
                    device: device.to_owned(),
                });
            }
        }
        // The host's earlier connection, and a device that took the host's ID
        // before the host first arrived.
        self.peers
            .retain(|_, peer| !peer.host && peer.device != device);
        Ok(())
    }

    /// A connection replaces only the device's own earlier one, never the
    /// host's: the host's device ID is known to every device.
    fn seat_guest(&mut self, device: &str) -> Result<(), JoinError> {
        if self
            .host_claim
            .as_ref()
            .is_some_and(|claim| claim.device == device)
        {
            return Err(JoinError::NotTheHost);
        }
        self.peers.retain(|_, peer| peer.device != device);
        Ok(())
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

    fn is_full(&self) -> bool {
        self.guests() + 1 >= self.capacity
    }

    fn is_empty(&self) -> bool {
        self.peers.is_empty() && self.knockers.is_empty()
    }

    /// Returns the waiting devices that are turned away by the change.
    fn set_when_full(&mut self, when_full: WhenFull) -> Vec<PeerSender> {
        self.when_full = when_full;
        match when_full {
            WhenFull::Knock => Vec::new(),
            WhenFull::Refuse => self.take_knockers(|_| true),
        }
    }

    fn take_knockers(&mut self, matches: impl Fn(&Knocker) -> bool) -> Vec<PeerSender> {
        let ids: Vec<PeerId> = self
            .knockers
            .iter()
            .filter(|(_, knocker)| matches(knocker))
            .map(|(id, _)| *id)
            .collect();
        ids.iter()
            .filter_map(|id| self.knockers.remove(id))
            .map(|knocker| knocker.sender)
            .collect()
    }

    fn visible_to<'a>(&'a self, viewer: &'a Peer) -> impl Iterator<Item = &'a Peer> {
        self.peers
            .values()
            .filter(move |peer| peer.device != viewer.device && (viewer.host || peer.host))
    }
}

#[derive(Clone, Debug)]
pub enum Role {
    Host {
        capacity: usize,
        when_full: WhenFull,
        secret: HostSecret,
    },
    Guest,
}

type Rooms = HashMap<String, Room>;

pub struct Relay {
    rooms: Mutex<Rooms>,
    room_limit: RoomLimit,
    memory: Arc<QueueMemory>,
    next_peer_id: AtomicU64,
}

pub fn clamp_capacity(capacity: usize) -> usize {
    capacity.clamp(DEFAULT_CAPACITY, MAX_CAPACITY)
}

fn close_all(senders: Vec<PeerSender>, reason: CloseReason) {
    for sender in senders {
        sender.send(reason.to_message());
    }
}

impl Relay {
    pub fn new(room_limit: RoomLimit, memory: Arc<QueueMemory>) -> Arc<Self> {
        Arc::new(Self {
            rooms: Mutex::default(),
            room_limit,
            memory,
            next_peer_id: AtomicU64::default(),
        })
    }

    /// A poisoned mutex only results from a panic in another thread; the map
    /// stays consistent, so it is used anyway.
    fn rooms(&self) -> MutexGuard<'_, Rooms> {
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// An older connection of the same device is removed; dropping its sender
    /// ends its session. A device that has to knock gets an ID as well, but
    /// stays outside until the host admits it.
    pub fn join(
        &self,
        room: &str,
        device: &str,
        proof: &PairingProof,
        role: Role,
        sender: PeerSender,
    ) -> Result<PeerId, JoinError> {
        let id = self.next_peer_id.fetch_add(1, Ordering::Relaxed);
        let seated;
        let knocks_changed;
        let turned_away;
        {
            let mut rooms = self.rooms();
            let room_count = rooms.len();
            let entry = match rooms.get_mut(room) {
                Some(entry) if entry.proof.matches(proof) => entry,
                Some(_) => return Err(JoinError::NotPaired),
                None if room_count >= self.room_limit.0 => return Err(JoinError::TooManyRooms),
                None => rooms
                    .entry(room.to_owned())
                    .or_insert_with(|| Room::new(proof.clone())),
            };
            match &role {
                Role::Host { secret, .. } => entry.seat_host(device, secret)?,
                Role::Guest => entry.seat_guest(device)?,
            }
            let knocked_before = !entry
                .take_knockers(|knocker| knocker.device == device)
                .is_empty();
            match role {
                Role::Host {
                    capacity,
                    when_full,
                    ..
                } => {
                    entry.capacity = clamp_capacity(capacity);
                    turned_away = entry.set_when_full(when_full);
                    seated = true;
                    // The returning host has to learn who is waiting.
                    knocks_changed = knocked_before || !entry.knockers.is_empty();
                }
                Role::Guest => {
                    if entry.removed.contains(device) {
                        return Err(JoinError::Removed);
                    }
                    turned_away = Vec::new();
                    seated = !entry.is_full();
                    if !seated
                        && (entry.when_full == WhenFull::Refuse
                            || entry.knockers.len() >= MAX_KNOCKERS)
                    {
                        return Err(JoinError::RoomFull);
                    }
                    knocks_changed = knocked_before || !seated;
                }
            }
            let device = device.to_owned();
            if seated {
                let host = matches!(role, Role::Host { .. });
                entry.peers.insert(
                    id,
                    Peer {
                        device,
                        host,
                        sender,
                    },
                );
            } else {
                if let Some(message) = ServerEvent::Knocking.to_message() {
                    sender.send(message);
                }
                entry.knockers.insert(id, Knocker { device, sender });
            }
        }
        close_all(turned_away, CloseReason::RoomFull);
        if seated {
            self.announce_peers(room);
        }
        if knocks_changed {
            self.announce_knocks(room);
        }
        Ok(id)
    }

    pub fn leave(&self, room: &str, id: PeerId) {
        let (left, stopped_knocking) = {
            let mut rooms = self.rooms();
            let Some(entry) = rooms.get_mut(room) else {
                return;
            };
            let left = entry.peers.remove(&id).is_some();
            let stopped_knocking = entry.knockers.remove(&id).is_some();
            if entry.is_empty() {
                rooms.remove(room);
            }
            (left, stopped_knocking)
        };
        // Connections that were already replaced do not change the peer count.
        if left {
            self.announce_peers(room);
        }
        if stopped_knocking {
            self.announce_knocks(room);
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

    /// Only the host may change it. Turning knocking off sends the waiting
    /// devices away like any other device that finds the room full.
    pub fn set_when_full(&self, room: &str, from: PeerId, when_full: WhenFull) {
        let turned_away = {
            let mut rooms = self.rooms();
            match rooms.get_mut(room) {
                Some(entry) if entry.is_host(from) => entry.set_when_full(when_full),
                _ => return,
            }
        };
        if turned_away.is_empty() {
            return;
        }
        close_all(turned_away, CloseReason::RoomFull);
        self.announce_knocks(room);
    }

    /// Only the host may do this. The group grows by one seat for the waiting
    /// device in the same step, so nobody else can take that seat.
    pub fn admit(&self, room: &str, from: PeerId, device: &str) {
        {
            let mut rooms = self.rooms();
            let Some(entry) = rooms.get_mut(room) else {
                return;
            };
            if !entry.is_host(from) {
                return;
            }
            let Some(id) = entry
                .knockers
                .iter()
                .find(|(_, knocker)| knocker.device == device)
                .map(|(id, _)| *id)
            else {
                return;
            };
            entry.capacity = clamp_capacity(entry.capacity + 1);
            // At the largest group size only a free seat is left to give.
            if entry.is_full() {
                return;
            }
            if let Some(Knocker { device, sender }) = entry.knockers.remove(&id) {
                let host = false;
                entry.peers.insert(
                    id,
                    Peer {
                        device,
                        host,
                        sender,
                    },
                );
            }
        }
        self.announce_peers(room);
        self.announce_knocks(room);
    }

    /// Only the host may do this. The device is closed with the reason
    /// "removed" and refused from then on, also when it is away right now or
    /// was only waiting to be let in.
    pub fn remove_device(&self, room: &str, from: PeerId, device: &str) {
        let knocking;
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
            knocking = entry.take_knockers(|knocker| knocker.device == device);
            ids.iter()
                .filter_map(|id| entry.peers.remove(id))
                .map(|peer| peer.sender)
                .collect()
        };
        if !closed.is_empty() {
            close_all(closed, CloseReason::Removed);
            self.announce_peers(room);
        }
        if !knocking.is_empty() {
            close_all(knocking, CloseReason::Removed);
            self.announce_knocks(room);
        }
    }

    /// Only the host may do this. Everyone is closed with the reason "ended",
    /// the host included, which tells it that the others were notified.
    /// Waiting devices hold the key too, so they are told as well.
    pub fn end(&self, room: &str, from: PeerId) {
        let closed: Vec<PeerSender> = {
            let mut rooms = self.rooms();
            if !rooms.get(room).is_some_and(|entry| entry.is_host(from)) {
                return;
            }
            rooms
                .remove(room)
                .map(|entry| {
                    let peers = entry.peers.into_values().map(|peer| peer.sender);
                    let knockers = entry.knockers.into_values().map(|knocker| knocker.sender);
                    peers.chain(knockers).collect()
                })
                .unwrap_or_default()
        };
        close_all(closed, CloseReason::Ended);
    }

    /// Sends to `to` if given and reachable, otherwise to every device the
    /// sender can reach.
    /// Returns how many devices the frame was handed to.
    pub fn forward(&self, room: &str, from: PeerId, to: Option<&str>, data: &str) -> usize {
        let targets: Vec<PeerSender>;
        let message;
        {
            let rooms = self.rooms();
            let Some(entry) = rooms.get(room) else {
                return 0;
            };
            let Some(sender) = entry.peers.get(&from) else {
                return 0;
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
            return 0;
        };
        // Dropped where the server's memory or the device's queue is full.
        targets
            .into_iter()
            .filter(|sender| {
                self.memory
                    .reserve(data.len())
                    .is_some_and(|reservation| sender.send_reserved(message.clone(), reservation))
            })
            .count()
    }

    /// Says something to one device alone.
    pub fn tell(&self, room: &str, to: PeerId, event: ServerEvent<'_>) {
        let sender = self
            .rooms()
            .get(room)
            .and_then(|entry| entry.peers.get(&to))
            .map(|peer| peer.sender.clone());
        if let (Some(sender), Some(message)) = (sender, event.to_message()) {
            sender.send(message);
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
                sender.send(message);
            }
        }
    }

    /// Tells the host who is waiting, in the order they knocked.
    fn announce_knocks(&self, room: &str) {
        let update = self.rooms().get(room).and_then(|entry| {
            let host = entry.host()?;
            let mut waiting: Vec<(&PeerId, &Knocker)> = entry.knockers.iter().collect();
            waiting.sort_by_key(|(id, _)| **id);
            let devices = waiting
                .iter()
                .map(|(_, knocker)| knocker.device.as_str())
                .collect();
            let message = ServerEvent::Knocks { devices }.to_message()?;
            Some((host.sender.clone(), message))
        });
        if let Some((sender, message)) = update {
            sender.send(message);
        }
    }

    pub fn room_count(&self) -> usize {
        self.rooms().len()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod claim_tests;
