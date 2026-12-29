//! What a client network holds at the same time. Everything held is a claim
//! that frees its place when it is dropped, however that comes about.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Generous for an office or a mobile carrier behind one address, yet far
/// below what the whole server holds.
pub const MAX_CONNECTIONS_PER_NETWORK: usize = 64;

/// So many places and no more.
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
}

impl Occupancy {
    pub fn new() -> Self {
        Self {
            connections: Quota::new(MAX_CONNECTIONS_PER_NETWORK),
        }
    }

    /// `None` when the network holds as many connections as it may.
    pub fn connect(&self) -> Option<ConnectionClaim> {
        let place = self.connections.claim()?;
        Some(ConnectionClaim { _place: place })
    }

    pub fn connections(&self) -> usize {
        self.connections.in_use()
    }

    pub fn is_empty(&self) -> bool {
        self.connections() == 0
    }
}

/// One open connection.
pub struct ConnectionClaim {
    _place: OwnedSemaphorePermit,
}
