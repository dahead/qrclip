//! The frames waiting for one device: what the relay hands over, and what
//! that device's connection sends out.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::extract::ws::Message;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use crate::traffic::Volume;

/// Bounds the frames waiting for one slow client. The clients themselves keep
/// only a few parts unacknowledged at a time.
const CAPACITY: usize = 16;

/// How much memory the relayed frames waiting in all queues may take
/// together. The bound per queue alone would let many slow devices add up to
/// more than the machine has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryCeiling(Volume);

impl MemoryCeiling {
    /// Below this, the parts one device may have in flight would not fit.
    const MIN_MIB: u64 = 16;
    const DEFAULT_MIB: u64 = 256;
    /// Few enough to leave most of the memory to everyone else, and with the
    /// default ceiling still more than seven devices send to a host at once.
    const NETWORKS_TO_FILL_IT: u64 = 8;

    pub fn mebibytes(mib: u64) -> Option<Self> {
        (mib >= Self::MIN_MIB).then_some(Self(Volume::mebibytes(mib)))
    }

    /// What the frames waiting for the devices of one network may take.
    fn per_network(self) -> Self {
        let share = Volume::bytes(self.0.as_bytes() / Self::NETWORKS_TO_FILL_IT);
        Self(share.max(Volume::mebibytes(Self::MIN_MIB)))
    }

    /// One permit per byte, as many as a semaphore can count.
    fn permits(self) -> usize {
        usize::try_from(self.0.as_bytes())
            .unwrap_or(usize::MAX)
            .min(Semaphore::MAX_PERMITS)
    }
}

impl Default for MemoryCeiling {
    fn default() -> Self {
        Self(Volume::mebibytes(Self::DEFAULT_MIB))
    }
}

/// The memory left for waiting frames, shared by all rooms.
pub struct QueueMemory {
    free: Arc<Semaphore>,
    ceiling: MemoryCeiling,
    refused: AtomicU64,
}

impl QueueMemory {
    pub fn new(ceiling: MemoryCeiling) -> Arc<Self> {
        Arc::new(Self {
            free: Arc::new(Semaphore::new(ceiling.permits())),
            ceiling,
            refused: AtomicU64::new(0),
        })
    }

    /// The part of it for one more client network.
    pub fn share(self: &Arc<Self>) -> MemoryShare {
        MemoryShare {
            free: Arc::new(Semaphore::new(self.ceiling.per_network().permits())),
            memory: Arc::clone(self),
        }
    }

    pub fn in_use(&self) -> Volume {
        let ceiling = self.ceiling.permits();
        Volume::of_length(ceiling.saturating_sub(self.free.available_permits()))
    }

    /// The frames that found no memory since this was last asked.
    pub fn take_refused(&self) -> u64 {
        self.refused.swap(0, Ordering::Relaxed)
    }
}

/// What the devices of one client network may take of the memory together.
/// It counts for the network a frame waits for, because the receiver decides
/// how long that is: devices that never read must not use up everyone's memory.
#[derive(Clone)]
pub struct MemoryShare {
    free: Arc<Semaphore>,
    memory: Arc<QueueMemory>,
}

impl MemoryShare {
    /// Sets the frame's size aside until its reservation is dropped. `None`
    /// when the network or the whole server is at its ceiling.
    fn reserve(&self, size: usize) -> Option<Reservation> {
        let reserved = self.try_reserve(size);
        if reserved.is_none() {
            self.memory.refused.fetch_add(1, Ordering::Relaxed);
        }
        reserved
    }

    fn try_reserve(&self, size: usize) -> Option<Reservation> {
        let size = u32::try_from(size).ok()?;
        let take = |free: &Arc<Semaphore>| Arc::clone(free).try_acquire_many_owned(size).ok();
        Some(Reservation {
            _of_network: take(&self.free)?,
            _of_server: take(&self.memory.free)?,
        })
    }
}

/// A waiting frame's memory; dropping it gives the memory back.
pub struct Reservation {
    _of_network: OwnedSemaphorePermit,
    _of_server: OwnedSemaphorePermit,
}

/// A frame on its way to one device.
pub struct Queued {
    pub message: Message,
    /// Held until the frame has left the server, or was thrown away with
    /// its queue.
    _reservation: Option<Reservation>,
}

impl Queued {
    /// For what the server itself says: small, and never to be held back.
    pub fn new(message: Message) -> Self {
        Self {
            message,
            _reservation: None,
        }
    }
}

#[derive(Clone)]
pub struct PeerSender {
    frames: mpsc::Sender<Queued>,
    memory: MemoryShare,
}

impl PeerSender {
    /// A full queue means the client is stuck, so the frame is dropped
    /// instead of holding up everyone else. Returns whether it was taken.
    pub fn send(&self, message: Message) -> bool {
        self.frames.try_send(Queued::new(message)).is_ok()
    }

    /// For relayed frames of this size, which count against the memory of
    /// the device's network and are dropped as well when none is left.
    pub fn relay(&self, message: Message, size: usize) -> bool {
        self.memory.reserve(size).is_some_and(|reservation| {
            let queued = Queued {
                message,
                _reservation: Some(reservation),
            };
            self.frames.try_send(queued).is_ok()
        })
    }
}

pub struct PeerReceiver(mpsc::Receiver<Queued>);

impl PeerReceiver {
    /// Ends once the relay has dropped the device.
    pub async fn recv(&mut self) -> Option<Queued> {
        self.0.recv().await
    }

    #[cfg(test)]
    pub fn try_recv(&mut self) -> Option<Message> {
        self.0.try_recv().ok().map(|queued| queued.message)
    }
}

pub fn peer_queue(memory: MemoryShare) -> (PeerSender, PeerReceiver) {
    let (frames, receiver) = mpsc::channel(CAPACITY);
    (PeerSender { frames, memory }, PeerReceiver(receiver))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    fn memory() -> Arc<QueueMemory> {
        QueueMemory::new(MemoryCeiling::mebibytes(16).expect("valid ceiling"))
    }

    #[test]
    fn ceiling_must_hold_one_full_queue() {
        assert_eq!(MemoryCeiling::mebibytes(15), None);
        assert!(MemoryCeiling::mebibytes(16).is_some());
    }

    #[test]
    fn a_network_gets_an_eighth_but_at_least_one_full_queue() {
        let share = |mib| {
            MemoryCeiling::mebibytes(mib)
                .expect("valid ceiling")
                .per_network()
        };
        assert_eq!(Some(share(256)), MemoryCeiling::mebibytes(32));
        assert_eq!(Some(share(64)), MemoryCeiling::mebibytes(16));
        assert_eq!(Some(share(16)), MemoryCeiling::mebibytes(16));
    }

    #[test]
    fn one_network_cannot_use_up_the_memory_of_the_others() {
        let memory = QueueMemory::new(MemoryCeiling::default());
        let greedy = memory.share();
        let held: Vec<Reservation> = (0..256).filter_map(|_| greedy.reserve(MIB)).collect();
        assert_eq!(held.len(), 32);
        assert_eq!(memory.in_use(), Volume::mebibytes(32));
        assert_eq!(memory.take_refused(), 224);

        // The network's other connections share the same part.
        assert!(greedy.clone().reserve(1).is_none());
        assert!(memory.share().reserve(MIB).is_some());
        drop(held);
        assert!(greedy.reserve(MIB).is_some());
    }

    #[test]
    fn what_the_server_refuses_does_not_count_for_the_network() {
        let memory = memory();
        let first = memory.share();
        let second = memory.share();
        let held: Vec<Reservation> = (0..16).filter_map(|_| first.reserve(MIB)).collect();
        for _ in 0..20 {
            assert!(second.reserve(MIB).is_none());
        }
        drop(held);
        let held: Vec<Reservation> = (0..16).filter_map(|_| second.reserve(MIB)).collect();
        assert_eq!(held.len(), 16);
    }

    #[test]
    fn refuses_beyond_the_ceiling_and_counts_it() {
        let memory = memory();
        let share = memory.share();
        let held: Vec<Reservation> = (0..16).filter_map(|_| share.reserve(MIB)).collect();
        assert_eq!(held.len(), 16);
        assert_eq!(memory.in_use(), Volume::mebibytes(16));
        assert!(share.reserve(1).is_none());
        assert!(share.reserve(MIB).is_none());
        assert_eq!(memory.take_refused(), 2);
        assert_eq!(memory.take_refused(), 0);

        drop(held);
        assert_eq!(memory.in_use(), Volume::default());
        assert!(share.reserve(MIB).is_some());
    }

    #[tokio::test]
    async fn a_frame_gives_its_memory_back_when_it_leaves_the_queue() {
        let memory = memory();
        let (sender, mut receiver) = peer_queue(memory.share());
        assert!(sender.relay(Message::Text("x".into()), MIB));
        assert_eq!(memory.in_use(), Volume::mebibytes(1));

        let queued = receiver.recv().await.expect("queued frame");
        assert_eq!(memory.in_use(), Volume::mebibytes(1));
        drop(queued);
        assert_eq!(memory.in_use(), Volume::default());
    }

    #[test]
    fn frames_of_a_dropped_queue_give_their_memory_back() {
        let memory = memory();
        let (sender, receiver) = peer_queue(memory.share());
        assert!(sender.relay(Message::Text("x".into()), MIB));
        drop(receiver);
        assert_eq!(memory.in_use(), Volume::default());

        // A frame the queue did not take is not kept either.
        assert!(!sender.relay(Message::Text("x".into()), MIB));
        assert_eq!(memory.in_use(), Volume::default());
    }
}
