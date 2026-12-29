//! What a client network holds at the same time. Everything held is a claim
//! that frees its place when it is dropped, however that comes about.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Generous for an office or a mobile carrier behind one address, yet far
/// below what the whole server holds.
pub const MAX_CONNECTIONS_PER_NETWORK: usize = 64;

/// How many rooms the devices of one client network may hold open together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomsPerNetwork(usize);

impl RoomsPerNetwork {
    /// Renewing the key of a pairing opens the new room before it ends the
    /// old one, so with fewer it could never succeed.
    pub const MIN: Self = Self(2);

    pub fn new(rooms: usize) -> Option<Self> {
        (rooms >= Self::MIN.0).then_some(Self(rooms))
    }
}

/// So many places and no more.
#[derive(Clone)]
struct Quota {
    free: Arc<Semaphore>,
    places: usize,
}

impl Quota {
    fn new(places: usize) -> Self {
        let places = places.min(Semaphore::MAX_PERMITS);
        Self {
            free: Arc::new(Semaphore::new(places)),
            places,
        }
    }

    fn claim(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.free).try_acquire_owned().ok()
    }

    fn in_use(&self) -> usize {
        self.places.saturating_sub(self.free.available_permits())
    }
}

pub struct Occupancy {
    connections: Quota,
    rooms: Quota,
}

impl Occupancy {
    pub fn new(rooms: RoomsPerNetwork) -> Self {
        Self {
            connections: Quota::new(MAX_CONNECTIONS_PER_NETWORK),
            rooms: Quota::new(rooms.0),
        }
    }

    /// `None` when the network holds as many connections as it may.
    pub fn connect(&self) -> Option<ConnectionClaim> {
        let place = self.connections.claim()?;
        Some(ConnectionClaim { _place: place })
    }

    /// Lets a connection open rooms on this network's account.
    pub fn room_share(&self) -> RoomShare {
        RoomShare {
            of_network: self.rooms.clone(),
        }
    }

    pub fn connections(&self) -> usize {
        self.connections.in_use()
    }

    /// A room can outlast the connections of the network that opened it.
    pub fn is_empty(&self) -> bool {
        self.connections() == 0 && self.rooms.in_use() == 0
    }
}

/// One open connection.
pub struct ConnectionClaim {
    _place: OwnedSemaphorePermit,
}

/// The rooms one client network may open.
#[derive(Clone)]
pub struct RoomShare {
    of_network: Quota,
}

impl RoomShare {
    /// `None` when the network holds as many rooms open as it may.
    pub fn open(&self) -> Option<RoomClaim> {
        let place = self.of_network.claim()?;
        Some(RoomClaim { _place: place })
    }
}

/// One open room. It counts for the network that opened it until the room is
/// gone: otherwise somebody could open rooms from one network after the other
/// and keep them all from a single one.
pub struct RoomClaim {
    _place: OwnedSemaphorePermit,
}
