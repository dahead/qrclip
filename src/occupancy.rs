//! What a client network, and the site around it, hold at the same time.
//! Everything held is a claim that frees its places when it is dropped,
//! however that comes about.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Generous for an office or a mobile carrier behind one address, yet far
/// below what the whole server holds.
pub const MAX_CONNECTIONS_PER_NETWORK: usize = 64;
/// More than the connections, because a page is loaded over sockets of its
/// own, up to six per browser, which stay open for a moment afterwards.
pub const MAX_SOCKETS_PER_NETWORK: usize = 128;
/// A site holds as much as this many of its networks. More than one, because
/// the phones of a mobile carrier are networks of their own.
pub const FULL_NETWORKS_PER_SITE: usize = 4;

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

    /// The same for a whole site.
    fn of_site(places: usize) -> Self {
        Self::new(places.saturating_mul(FULL_NETWORKS_PER_SITE))
    }

    fn within(&self, site: Option<&Self>) -> NestedQuota {
        NestedQuota {
            of_network: self.clone(),
            of_site: site.cloned(),
        }
    }

    fn claim(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.free).try_acquire_owned().ok()
    }

    fn in_use(&self) -> usize {
        self.places.saturating_sub(self.free.available_permits())
    }
}

/// The quota of a network and that of its site, if it is in one. Whatever is
/// claimed needs a place in both.
#[derive(Clone)]
struct NestedQuota {
    of_network: Quota,
    of_site: Option<Quota>,
}

impl NestedQuota {
    fn claim(&self) -> Option<Places> {
        let of_network = self.of_network.claim()?;
        let of_site = match &self.of_site {
            Some(site) => Some(site.claim()?),
            None => None,
        };
        Some(Places {
            _of_network: of_network,
            _of_site: of_site,
        })
    }
}

struct Places {
    _of_network: OwnedSemaphorePermit,
    _of_site: Option<OwnedSemaphorePermit>,
}

pub struct Occupancy {
    sockets: Quota,
    connections: Quota,
    rooms: Quota,
}

impl Occupancy {
    pub fn of_network(rooms: RoomsPerNetwork) -> Self {
        Self {
            sockets: Quota::new(MAX_SOCKETS_PER_NETWORK),
            connections: Quota::new(MAX_CONNECTIONS_PER_NETWORK),
            rooms: Quota::new(rooms.0),
        }
    }

    pub fn of_site(rooms: RoomsPerNetwork) -> Self {
        Self {
            sockets: Quota::of_site(MAX_SOCKETS_PER_NETWORK),
            connections: Quota::of_site(MAX_CONNECTIONS_PER_NETWORK),
            rooms: Quota::of_site(rooms.0),
        }
    }

    /// `None` when this network, or the site it is in, holds as many sockets
    /// as it may.
    pub fn open_socket(&self, site: Option<&Self>) -> Option<SocketClaim> {
        let sockets = self.sockets.within(site.map(|site| &site.sockets));
        let places = sockets.claim()?;
        Some(SocketClaim { _places: places })
    }

    /// `None` when this network, or the site it is in, holds as many
    /// connections as it may.
    pub fn connect(&self, site: Option<&Self>) -> Option<ConnectionClaim> {
        let connections = self.connections.within(site.map(|site| &site.connections));
        let places = connections.claim()?;
        Some(ConnectionClaim { _places: places })
    }

    /// Lets a connection open rooms on the account of this network and of the
    /// site it is in.
    pub fn room_share(&self, site: Option<&Self>) -> RoomShare {
        RoomShare(self.rooms.within(site.map(|site| &site.rooms)))
    }

    pub fn connections(&self) -> usize {
        self.connections.in_use()
    }

    /// A room can outlast the connections of the network that opened it.
    pub fn is_empty(&self) -> bool {
        self.sockets.in_use() == 0 && self.connections() == 0 && self.rooms.in_use() == 0
    }
}

/// One open socket, whatever is spoken on it.
pub struct SocketClaim {
    _places: Places,
}

/// One open connection to the relay.
pub struct ConnectionClaim {
    _places: Places,
}

/// The rooms one client network may open.
#[derive(Clone)]
pub struct RoomShare(NestedQuota);

impl RoomShare {
    /// `None` when the network or its site holds as many rooms open as it may.
    pub fn open(&self) -> Option<RoomClaim> {
        let places = self.0.claim()?;
        Some(RoomClaim { _places: places })
    }
}

/// One open room. It counts for the network that opened it until the room is
/// gone: otherwise somebody could open rooms from one network after the other
/// and keep them all from a single one.
pub struct RoomClaim {
    _places: Places,
}
