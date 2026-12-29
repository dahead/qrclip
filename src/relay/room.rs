//! One pairing as the server sees it: who is in, who waits outside, and what
//! its host decided about both.

use std::collections::{HashMap, HashSet};

use axum::extract::ws::Message;

use super::{JoinError, PeerId, ServerEvent};
use crate::credential::{HostSecret, PairingProof};
use crate::occupancy::RoomClaim;
use crate::queue::PeerSender;

/// Host plus one device: the usual pairing of PC and phone.
pub const DEFAULT_CAPACITY: usize = 2;
/// More devices would only multiply the PC's upload.
pub const MAX_CAPACITY: usize = 8;
/// Bounds the memory a host can claim by removing made-up device IDs.
const MAX_REMOVED: usize = 64;
/// Bounds the connections a full room holds open for devices nobody let in.
const MAX_KNOCKERS: usize = 8;

fn clamp_capacity(capacity: usize) -> usize {
    capacity.clamp(DEFAULT_CAPACITY, MAX_CAPACITY)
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

#[derive(Clone, Debug)]
pub enum Role {
    Host {
        capacity: usize,
        when_full: WhenFull,
        secret: HostSecret,
    },
    Guest,
}

/// The host a room belongs to. Every device of a pairing holds the same key,
/// so without this any of them could come back as the host, read what the
/// others send and end the pairing.
struct HostClaim {
    secret: HostSecret,
    /// Announced to the devices as the host's ID, so none of them may use it.
    device: String,
}

/// What a step changed for the others, who have to be told.
#[derive(Default)]
pub struct Changes {
    /// Who can reach whom.
    pub peers: bool,
    /// Who waits to be let in.
    pub knocks: bool,
    /// Lost their place, but are still connected.
    pub dismissed: Vec<PeerSender>,
}

pub struct Room {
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
    /// Frees the opener's place once the room is gone.
    _claim: RoomClaim,
}

impl Room {
    pub fn new(proof: PairingProof, claim: RoomClaim) -> Self {
        Self {
            proof,
            host_claim: None,
            peers: HashMap::new(),
            knockers: HashMap::new(),
            when_full: WhenFull::default(),
            capacity: DEFAULT_CAPACITY,
            removed: HashSet::new(),
            _claim: claim,
        }
    }

    pub fn opens_to(&self, proof: &PairingProof) -> bool {
        self.proof.matches(proof)
    }

    /// An older connection of the same device is removed; dropping its sender
    /// ends its session. A device that has to knock stays outside until the
    /// host admits it.
    pub fn enter(
        &mut self,
        id: PeerId,
        device: &str,
        role: Role,
        sender: PeerSender,
    ) -> Result<Changes, JoinError> {
        match role {
            Role::Host {
                capacity,
                when_full,
                secret,
            } => {
                self.seat_host(device, &secret)?;
                let knocked_before = self.stop_knocking(device);
                self.capacity = clamp_capacity(capacity);
                let dismissed = self.replace_when_full(when_full);
                self.seat(id, device.to_owned(), true, sender);
                Ok(Changes {
                    peers: true,
                    // The returning host has to learn who is waiting.
                    knocks: knocked_before || !self.knockers.is_empty(),
                    dismissed,
                })
            }
            Role::Guest => {
                self.seat_guest(device)?;
                let knocked_before = self.stop_knocking(device);
                if self.removed.contains(device) {
                    return Err(JoinError::Removed);
                }
                let seated = !self.is_full();
                if seated {
                    self.seat(id, device.to_owned(), false, sender);
                } else {
                    self.knock(id, device.to_owned(), sender)?;
                }
                Ok(Changes {
                    peers: seated,
                    knocks: knocked_before || !seated,
                    dismissed: Vec::new(),
                })
            }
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

    fn seat(&mut self, id: PeerId, device: String, host: bool, sender: PeerSender) {
        let peer = Peer {
            device,
            host,
            sender,
        };
        self.peers.insert(id, peer);
    }

    fn knock(&mut self, id: PeerId, device: String, sender: PeerSender) -> Result<(), JoinError> {
        if self.when_full == WhenFull::Refuse || self.knockers.len() >= MAX_KNOCKERS {
            return Err(JoinError::RoomFull);
        }
        if let Some(message) = ServerEvent::Knocking.to_message() {
            sender.send(message);
        }
        self.knockers.insert(id, Knocker { device, sender });
        Ok(())
    }

    /// Returns whether the device was waiting.
    fn stop_knocking(&mut self, device: &str) -> bool {
        !self
            .take_knockers(|knocker| knocker.device == device)
            .is_empty()
    }

    /// Connections that were already replaced change nothing.
    pub fn leave(&mut self, id: PeerId) -> Changes {
        Changes {
            peers: self.peers.remove(&id).is_some(),
            knocks: self.knockers.remove(&id).is_some(),
            dismissed: Vec::new(),
        }
    }

    pub fn is_host(&self, id: PeerId) -> bool {
        self.peers.get(&id).is_some_and(|peer| peer.host)
    }

    fn guests(&self) -> usize {
        self.peers.values().filter(|peer| !peer.host).count()
    }

    fn is_full(&self) -> bool {
        self.guests() + 1 >= self.capacity
    }

    pub fn is_empty(&self) -> bool {
        self.peers.is_empty() && self.knockers.is_empty()
    }

    /// Devices already connected stay in.
    pub fn set_capacity(&mut self, capacity: usize) -> Changes {
        self.capacity = clamp_capacity(capacity);
        Changes::default()
    }

    /// Turning knocking off sends the waiting devices away like any other
    /// device that finds the room full.
    pub fn set_when_full(&mut self, when_full: WhenFull) -> Changes {
        let dismissed = self.replace_when_full(when_full);
        Changes {
            peers: false,
            knocks: !dismissed.is_empty(),
            dismissed,
        }
    }

    /// Returns the waiting devices that are turned away by the change.
    fn replace_when_full(&mut self, when_full: WhenFull) -> Vec<PeerSender> {
        self.when_full = when_full;
        match when_full {
            WhenFull::Knock => Vec::new(),
            WhenFull::Refuse => self.take_knockers(|_| true),
        }
    }

    fn take_knockers(&mut self, matches: impl Fn(&Knocker) -> bool) -> Vec<PeerSender> {
        self.knockers
            .extract_if(|_, knocker| matches(knocker))
            .map(|(_, knocker)| knocker.sender)
            .collect()
    }

    /// The group grows by one seat for the waiting device in the same step,
    /// so nobody else can take that seat.
    pub fn admit(&mut self, device: &str) -> Changes {
        let waiting = self
            .knockers
            .iter()
            .find(|(_, knocker)| knocker.device == device)
            .map(|(id, _)| *id);
        let Some(id) = waiting else {
            return Changes::default();
        };
        self.capacity = clamp_capacity(self.capacity + 1);
        // At the largest group size only a free seat is left to give.
        if self.is_full() {
            return Changes::default();
        }
        if let Some(Knocker { device, sender }) = self.knockers.remove(&id) {
            self.seat(id, device, false, sender);
        }
        Changes {
            peers: true,
            knocks: true,
            dismissed: Vec::new(),
        }
    }

    /// The device is refused from then on, also when it is away right now or
    /// was only waiting to be let in.
    pub fn remove(&mut self, device: &str) -> Changes {
        if self.removed.len() < MAX_REMOVED {
            self.removed.insert(device.to_owned());
        }
        let mut dismissed: Vec<PeerSender> = self
            .peers
            .extract_if(|_, peer| !peer.host && peer.device == device)
            .map(|(_, peer)| peer.sender)
            .collect();
        let peers = !dismissed.is_empty();
        let knocking = self.take_knockers(|knocker| knocker.device == device);
        let knocks = !knocking.is_empty();
        dismissed.extend(knocking);
        Changes {
            peers,
            knocks,
            dismissed,
        }
    }

    /// Everyone in or at the room. Waiting devices hold the key too.
    pub fn into_senders(self) -> Vec<PeerSender> {
        let peers = self.peers.into_values().map(|peer| peer.sender);
        let knockers = self.knockers.into_values().map(|knocker| knocker.sender);
        peers.chain(knockers).collect()
    }

    fn visible_to<'a>(&'a self, viewer: &'a Peer) -> impl Iterator<Item = &'a Peer> {
        self.peers
            .values()
            .filter(move |peer| peer.device != viewer.device && (viewer.host || peer.host))
    }

    /// The sending device's ID and the devices its frame goes to: `to` if
    /// given and reachable, otherwise all it can reach.
    pub fn audience(&self, from: PeerId, to: Option<&str>) -> Option<(&str, Vec<PeerSender>)> {
        let sender = self.peers.get(&from)?;
        let targets = self
            .visible_to(sender)
            .filter(|peer| to.is_none_or(|to| peer.device == to))
            .map(|peer| peer.sender.clone())
            .collect();
        Some((&sender.device, targets))
    }

    pub fn sender_of(&self, id: PeerId) -> Option<PeerSender> {
        self.peers.get(&id).map(|peer| peer.sender.clone())
    }

    /// Everyone gets their own view: the host sees all, the others only the host.
    pub fn peer_lists(&self) -> Vec<(PeerSender, Option<Message>)> {
        self.peers
            .values()
            .map(|viewer| {
                let devices: Vec<&str> = self
                    .visible_to(viewer)
                    .map(|peer| peer.device.as_str())
                    .collect();
                let count = devices.len();
                let event = ServerEvent::Peers { count, devices };
                (viewer.sender.clone(), event.to_message())
            })
            .collect()
    }

    /// Tells the host who is waiting, in the order they knocked.
    pub fn knock_list(&self) -> Option<(PeerSender, Message)> {
        let host = self.peers.values().find(|peer| peer.host)?;
        let mut waiting: Vec<(&PeerId, &Knocker)> = self.knockers.iter().collect();
        waiting.sort_by_key(|(id, _)| **id);
        let devices = waiting
            .iter()
            .map(|(_, knocker)| knocker.device.as_str())
            .collect();
        let message = ServerEvent::Knocks { devices }.to_message()?;
        Some((host.sender.clone(), message))
    }
}
