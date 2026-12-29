//! A room is one pairing (session ID). The server sees only the session ID and
//! ciphertext; the key stays in the clients' URL fragment.
//!
//! A room is a star: the host (the PC showing the QR code) talks to everyone,
//! every other device only to the host. Devices do not see each other, and only
//! the host decides how many devices may join. The default is strict 1:1.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::credential::PairingProof;
use crate::occupancy::{RoomShare, RoomsPerNetwork};
use crate::queue::PeerSender;

mod event;
mod room;

pub use event::{CloseReason, ServerEvent};
use room::{Changes, Room};
pub use room::{DEFAULT_CAPACITY, Role, WhenFull};

/// Guards against memory exhaustion by mass-created rooms. Every connection
/// can hold a queue of frames, so a small machine needs a lower limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomLimit(usize);

impl RoomLimit {
    /// Leaves a network enough rooms for an office, while filling the server
    /// takes more addresses than one person usually has.
    const NETWORKS_TO_FILL_IT: usize = 50;

    /// A server without rooms would relay nothing.
    pub fn new(rooms: usize) -> Option<Self> {
        (rooms > 0).then_some(Self(rooms))
    }

    /// What one client network gets of it unless the operator says otherwise.
    pub fn per_network(self) -> RoomsPerNetwork {
        RoomsPerNetwork::new(self.0 / Self::NETWORKS_TO_FILL_IT).unwrap_or(RoomsPerNetwork::MIN)
    }
}

impl Default for RoomLimit {
    fn default() -> Self {
        Self(10_000)
    }
}

pub type PeerId = u64;

#[derive(Debug, PartialEq, Eq)]
pub enum JoinError {
    TooManyRooms,
    /// The server has room left, but not for the network of this client.
    TooManyRoomsOfNetwork,
    RoomFull,
    Removed,
    /// The session ID is right, but not the proof of holding its key.
    NotPaired,
    /// Came as the host, or under the host's device ID, without the secret
    /// of the host that claimed the room.
    NotTheHost,
}

type Rooms = HashMap<String, Room>;

pub struct Relay {
    rooms: Mutex<Rooms>,
    room_limit: RoomLimit,
    next_peer_id: AtomicU64,
}

fn close_all(senders: Vec<PeerSender>, reason: CloseReason) {
    for sender in senders {
        sender.send(reason.to_message());
    }
}

impl Relay {
    pub fn new(room_limit: RoomLimit) -> Arc<Self> {
        Arc::new(Self {
            rooms: Mutex::default(),
            room_limit,
            next_peer_id: AtomicU64::default(),
        })
    }

    /// A poisoned mutex only results from a panic in another thread; the map
    /// stays consistent, so it is used anyway.
    fn rooms(&self) -> MutexGuard<'_, Rooms> {
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The first to arrive opens the room on its network's account, everyone
    /// after joins it for free. A device that has to knock gets an ID as well.
    pub fn join(
        &self,
        room: &str,
        device: &str,
        proof: &PairingProof,
        role: Role,
        sender: PeerSender,
        room_share: &RoomShare,
    ) -> Result<PeerId, JoinError> {
        let id = self.next_peer_id.fetch_add(1, Ordering::Relaxed);
        let changes = {
            let mut rooms = self.rooms();
            let room_count = rooms.len();
            let entry = match rooms.get_mut(room) {
                Some(entry) if entry.opens_to(proof) => entry,
                Some(_) => return Err(JoinError::NotPaired),
                None if room_count >= self.room_limit.0 => return Err(JoinError::TooManyRooms),
                None => {
                    let claim = room_share.open().ok_or(JoinError::TooManyRoomsOfNetwork)?;
                    rooms
                        .entry(room.to_owned())
                        .or_insert_with(|| Room::new(proof.clone(), claim))
                }
            };
            entry.enter(id, device, role, sender)?
        };
        self.settle(room, changes, CloseReason::RoomFull);
        Ok(id)
    }

    pub fn leave(&self, room: &str, id: PeerId) {
        let changes = {
            let mut rooms = self.rooms();
            let Some(entry) = rooms.get_mut(room) else {
                return;
            };
            let changes = entry.leave(id);
            if entry.is_empty() {
                rooms.remove(room);
            }
            changes
        };
        self.announce(room, &changes);
    }

    /// A step only the host may take; from anyone else it changes nothing.
    fn step_of_host(
        &self,
        room: &str,
        from: PeerId,
        step: impl FnOnce(&mut Room) -> Changes,
    ) -> Changes {
        self.rooms()
            .get_mut(room)
            .filter(|entry| entry.is_host(from))
            .map(step)
            .unwrap_or_default()
    }

    /// Only the host may change it.
    pub fn set_capacity(&self, room: &str, from: PeerId, capacity: usize) {
        let changes = self.step_of_host(room, from, |entry| entry.set_capacity(capacity));
        self.announce(room, &changes);
    }

    /// Only the host may change it.
    pub fn set_when_full(&self, room: &str, from: PeerId, when_full: WhenFull) {
        let changes = self.step_of_host(room, from, |entry| entry.set_when_full(when_full));
        self.settle(room, changes, CloseReason::RoomFull);
    }

    /// Lets a waiting device in. Only the host may do this.
    pub fn admit(&self, room: &str, from: PeerId, device: &str) {
        let changes = self.step_of_host(room, from, |entry| entry.admit(device));
        self.announce(room, &changes);
    }

    /// Only the host may do this.
    pub fn remove_device(&self, room: &str, from: PeerId, device: &str) {
        let changes = self.step_of_host(room, from, |entry| entry.remove(device));
        self.settle(room, changes, CloseReason::Removed);
    }

    /// Only the host may do this. Everyone is closed with the reason "ended",
    /// the host included, which tells it that the others were notified.
    pub fn end(&self, room: &str, from: PeerId) {
        let ended = {
            let mut rooms = self.rooms();
            if !rooms.get(room).is_some_and(|entry| entry.is_host(from)) {
                return;
            }
            rooms.remove(room)
        };
        let closed = ended.map(Room::into_senders).unwrap_or_default();
        close_all(closed, CloseReason::Ended);
    }

    /// Returns how many devices the frame was handed to.
    pub fn forward(&self, room: &str, from: PeerId, to: Option<&str>, data: &str) -> usize {
        let (message, targets) = {
            let rooms = self.rooms();
            let Some((from, targets)) = rooms.get(room).and_then(|entry| entry.audience(from, to))
            else {
                return 0;
            };
            (ServerEvent::Msg { from, data }.to_message(), targets)
        };
        let Some(message) = message else {
            return 0;
        };
        // Dropped where the server's memory or the device's queue is full.
        targets
            .into_iter()
            .filter(|sender| sender.relay(message.clone(), data.len()))
            .count()
    }

    /// Says something to one device alone.
    pub fn tell(&self, room: &str, to: PeerId, event: ServerEvent<'_>) {
        let sender = self.rooms().get(room).and_then(|entry| entry.sender_of(to));
        if let (Some(sender), Some(message)) = (sender, event.to_message()) {
            sender.send(message);
        }
    }

    /// Closes whoever lost their place for this reason and tells the others.
    fn settle(&self, room: &str, mut changes: Changes, reason: CloseReason) {
        close_all(std::mem::take(&mut changes.dismissed), reason);
        self.announce(room, &changes);
    }

    fn announce(&self, room: &str, changes: &Changes) {
        if changes.peers {
            let lists = self.rooms().get(room).map(Room::peer_lists);
            for (sender, message) in lists.unwrap_or_default() {
                if let Some(message) = message {
                    sender.send(message);
                }
            }
        }
        if changes.knocks {
            let list = self.rooms().get(room).and_then(Room::knock_list);
            if let Some((sender, message)) = list {
                sender.send(message);
            }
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

#[cfg(test)]
mod knock_tests;

#[cfg(test)]
mod limit_tests;
