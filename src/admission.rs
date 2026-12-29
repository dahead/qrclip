//! Decides which connection requests may become sessions, so that neither a
//! foreign website nor a single client can use up the relay.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::http::header::ORIGIN;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::client::{AddressSource, ClientNetwork, ClientSite};
use crate::occupancy::{ConnectionClaim, Occupancy, RoomShare, RoomsPerNetwork, SocketClaim};
use crate::public_url::WebOrigin;
use crate::queue::{MemoryShare, QueueMemory};
use crate::traffic::{Allowance, DataBudget, Standing, Volume};

/// Below this size the bookkeeping is not worth sweeping.
const MIN_SWEEP_SIZE: usize = 1024;

/// Which pages may open a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginPolicy {
    /// In the LAN the page is reached under many addresses and names.
    Any,
    /// Keeps other websites from using the relay as their own backend.
    Only(WebOrigin),
}

impl OriginPolicy {
    fn allows(&self, headers: &HeaderMap) -> bool {
        match self {
            Self::Any => true,
            Self::Only(origin) => headers
                .get(ORIGIN)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| origin.is_named_by(value)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ForeignOrigin,
    TooManyAttempts,
    TooManyConnections,
}

impl Refusal {
    pub const ALL: [Self; 3] = [
        Self::ForeignOrigin,
        Self::TooManyAttempts,
        Self::TooManyConnections,
    ];

    /// What the client had too much of, or got wrong.
    pub fn cause(self) -> &'static str {
        match self {
            Self::ForeignOrigin => "origin",
            Self::TooManyAttempts => "attempts",
            Self::TooManyConnections => "connections",
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        match self {
            Self::ForeignOrigin => (StatusCode::FORBIDDEN, "foreign origin"),
            Self::TooManyAttempts => (StatusCode::TOO_MANY_REQUESTS, "too many attempts"),
            Self::TooManyConnections => (StatusCode::TOO_MANY_REQUESTS, "too many connections"),
        }
        .into_response()
    }
}

/// Connection attempts a network has left. It fills up again over time, so
/// reconnecting phones are never held back for long.
struct AttemptBudget {
    left: u32,
    refilled: Instant,
}

impl AttemptBudget {
    /// Covers a page full of devices that all reconnect at once.
    const BURST: u32 = 60;
    /// A phone that waits for a seat retries every 10 s at most.
    const REFILL_EVERY: Duration = Duration::from_secs(1);

    fn full(now: Instant) -> Self {
        Self {
            left: Self::BURST,
            refilled: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.refilled);
        let earned = elapsed.as_millis() / Self::REFILL_EVERY.as_millis();
        let missing = Self::BURST - self.left;
        match u32::try_from(earned) {
            Ok(earned) if earned < missing => {
                self.left += earned;
                self.refilled += Self::REFILL_EVERY * earned;
            }
            _ => *self = Self::full(now),
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        self.refill(now);
        let granted = self.left > 0;
        if granted {
            self.left -= 1;
        }
        granted
    }

    fn is_full(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.left == Self::BURST
    }
}

struct Usage {
    occupancy: Occupancy,
    attempts: AttemptBudget,
    /// Absent when the operator set no data budget.
    allowance: Option<Allowance>,
    /// For the frames that wait for this network's devices.
    memory: MemoryShare,
}

impl Usage {
    fn new(
        rooms: RoomsPerNetwork,
        data_budget: DataBudget,
        memory: MemoryShare,
        now: Instant,
    ) -> Self {
        Self {
            occupancy: Occupancy::of_network(rooms),
            attempts: AttemptBudget::full(now),
            allowance: data_budget.allowance(now),
            memory,
        }
    }

    fn open_connection(
        &mut self,
        site: Option<&Occupancy>,
        now: Instant,
    ) -> Result<Admitted, Refusal> {
        if !self.attempts.take(now) {
            return Err(Refusal::TooManyAttempts);
        }
        let connection = self
            .occupancy
            .connect(site)
            .ok_or(Refusal::TooManyConnections)?;
        Ok(Admitted {
            _connection: connection,
            rooms: self.occupancy.room_share(site),
            memory: self.memory.clone(),
        })
    }

    /// Nothing would be lost by forgetting this network.
    fn is_idle(&mut self, now: Instant) -> bool {
        self.occupancy.is_empty()
            && self.attempts.is_full(now)
            && self
                .allowance
                .as_mut()
                .is_none_or(|allowance| allowance.is_full(now))
    }
}

/// What a new connection gets from its network.
struct Admitted {
    _connection: ConnectionClaim,
    // Both shared with the network's other connections.
    rooms: RoomShare,
    memory: MemoryShare,
}

struct Networks {
    usage: HashMap<ClientNetwork, Usage>,
    /// Never more than networks, so both are swept together.
    sites: HashMap<ClientSite, Occupancy>,
    /// Size at which idle networks are swept out. It doubles with the busy
    /// ones, so sweeping stays cheap however many networks there are.
    sweep_at: usize,
    rooms_per_network: RoomsPerNetwork,
    data_budget: DataBudget,
    queue_memory: Arc<QueueMemory>,
}

impl Networks {
    /// What is known about a network, and what the site around it holds.
    fn account(
        &mut self,
        network: ClientNetwork,
        now: Instant,
    ) -> (&mut Usage, Option<&Occupancy>) {
        if self.usage.len() >= self.sweep_at {
            self.usage.retain(|_, usage| !usage.is_idle(now));
            self.sites.retain(|_, site| !site.is_empty());
            self.sweep_at = (self.usage.len() * 2).max(MIN_SWEEP_SIZE);
        }
        let site = network.site().map(|site| {
            &*self
                .sites
                .entry(site)
                .or_insert_with(|| Occupancy::of_site(self.rooms_per_network))
        });
        let usage = self.usage.entry(network).or_insert_with(|| {
            let memory = self.queue_memory.share();
            Usage::new(self.rooms_per_network, self.data_budget, memory, now)
        });
        (usage, site)
    }

    fn open_connection(
        &mut self,
        network: ClientNetwork,
        now: Instant,
    ) -> Result<Admitted, Refusal> {
        let (usage, site) = self.account(network, now);
        usage.open_connection(site, now)
    }

    fn open_socket(&mut self, network: ClientNetwork, now: Instant) -> Option<SocketClaim> {
        let (usage, site) = self.account(network, now);
        usage.occupancy.open_socket(site)
    }

    fn allowance(&mut self, network: ClientNetwork) -> Option<&mut Allowance> {
        self.usage.get_mut(&network)?.allowance.as_mut()
    }
}

pub struct Admission {
    origin_policy: OriginPolicy,
    address_source: AddressSource,
    networks: Mutex<Networks>,
}

impl Admission {
    pub fn new(
        origin_policy: OriginPolicy,
        address_source: AddressSource,
        rooms_per_network: RoomsPerNetwork,
        data_budget: DataBudget,
        queue_memory: Arc<QueueMemory>,
    ) -> Arc<Self> {
        Arc::new(Self {
            origin_policy,
            address_source,
            networks: Mutex::new(Networks {
                usage: HashMap::new(),
                sites: HashMap::new(),
                sweep_at: MIN_SWEEP_SIZE,
                rooms_per_network,
                data_budget,
                queue_memory,
            }),
        })
    }

    /// A poisoned mutex only results from a panic in another thread; the
    /// counters stay usable, so they are used anyway.
    fn networks(&self) -> MutexGuard<'_, Networks> {
        self.networks.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn connection_count(&self) -> usize {
        let networks = self.networks();
        networks
            .usage
            .values()
            .map(|usage| usage.occupancy.connections())
            .sum()
    }

    /// Decides about a socket as soon as it is open, before anything was read
    /// from it. `None` when its client holds as many as it may.
    pub fn take_in(&self, socket: SocketAddr) -> Option<SocketPermit> {
        self.take_in_at(socket, Instant::now())
    }

    fn take_in_at(&self, socket: SocketAddr, now: Instant) -> Option<SocketPermit> {
        let claim = match self.address_source.socket_owner(socket) {
            Some(network) => Some(self.networks().open_socket(network, now)?),
            None => None,
        };
        Some(SocketPermit { _claim: claim })
    }

    pub fn admit(
        self: &Arc<Self>,
        socket: SocketAddr,
        headers: &HeaderMap,
    ) -> Result<Permit, Refusal> {
        if !self.origin_policy.allows(headers) {
            return Err(Refusal::ForeignOrigin);
        }
        let network = self.address_source.client_network(socket, headers);
        self.admit_network(network, Instant::now())
    }

    fn admit_network(
        self: &Arc<Self>,
        network: ClientNetwork,
        now: Instant,
    ) -> Result<Permit, Refusal> {
        let admitted = self.networks().open_connection(network, now)?;
        Ok(Permit {
            admission: Arc::clone(self),
            network,
            admitted,
        })
    }
}

/// One open socket. It counts against its client until it is dropped, or not
/// at all if it belongs to the proxy.
pub struct SocketPermit {
    _claim: Option<SocketClaim>,
}

/// One admitted connection. It counts against its network until it is
/// dropped, however the session ends.
pub struct Permit {
    admission: Arc<Admission>,
    network: ClientNetwork,
    admitted: Admitted,
}

impl Permit {
    /// The rooms this connection may open.
    pub fn room_share(&self) -> &RoomShare {
        &self.admitted.rooms
    }

    /// Where the frames waiting for this connection find their memory.
    pub fn memory_share(&self) -> MemoryShare {
        self.admitted.memory.clone()
    }

    /// Charges this connection's network for what just arrived and says
    /// whether its frames are relayed right now.
    pub fn receive(&self, arrived: Volume) -> Standing {
        self.receive_at(arrived, Instant::now())
    }

    fn receive_at(&self, arrived: Volume, now: Instant) -> Standing {
        let mut networks = self.admission.networks();
        networks
            .allowance(self.network)
            .map_or(Standing::Clear, |allowance| allowance.receive(arrived, now))
    }

    pub fn spend(&self, volume: Volume) {
        self.spend_at(volume, Instant::now());
    }

    fn spend_at(&self, volume: Volume, now: Instant) {
        if let Some(allowance) = self.admission.networks().allowance(self.network) {
            allowance.spend(volume, now);
        }
    }
}

#[cfg(test)]
mod tests;
