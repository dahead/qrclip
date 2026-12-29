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

    pub fn mebibytes(mib: u64) -> Option<Self> {
        (mib >= Self::MIN_MIB).then_some(Self(Volume::mebibytes(mib)))
    }
}

impl Default for MemoryCeiling {
    fn default() -> Self {
        Self(Volume::mebibytes(Self::DEFAULT_MIB))
    }
}

/// The memory left for waiting frames, shared by all rooms.
pub struct QueueMemory {
    /// One permit per free byte.
    free: Arc<Semaphore>,
    ceiling: usize,
    refused: AtomicU64,
}

impl QueueMemory {
    pub fn new(ceiling: MemoryCeiling) -> Arc<Self> {
        let ceiling = usize::try_from(ceiling.0.as_bytes())
            .unwrap_or(usize::MAX)
            .min(Semaphore::MAX_PERMITS);
        Arc::new(Self {
            free: Arc::new(Semaphore::new(ceiling)),
            ceiling,
            refused: AtomicU64::new(0),
        })
    }

    /// Sets the frame's size aside until its reservation is dropped. `None`
    /// when the server is at its ceiling.
    pub fn reserve(&self, size: usize) -> Option<Reservation> {
        let reserved = u32::try_from(size)
            .ok()
            .and_then(|size| Arc::clone(&self.free).try_acquire_many_owned(size).ok());
        if reserved.is_none() {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        reserved.map(Reservation)
    }

    pub fn in_use(&self) -> Volume {
        let in_use = self.ceiling.saturating_sub(self.free.available_permits());
        Volume::bytes(u64::try_from(in_use).unwrap_or(u64::MAX))
    }

    /// The frames that found no memory since this was last asked.
    pub fn take_refused(&self) -> u64 {
        self.refused.swap(0, Ordering::Relaxed)
    }
}

/// A waiting frame's share of the memory; dropping it gives the share back.
pub struct Reservation(#[allow(dead_code)] OwnedSemaphorePermit);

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
pub struct PeerSender(mpsc::Sender<Queued>);

impl PeerSender {
    /// A full queue means the client is stuck, so the frame is dropped
    /// instead of holding up everyone else. Returns whether it was taken.
    pub fn send(&self, message: Message) -> bool {
        self.0.try_send(Queued::new(message)).is_ok()
    }

    /// For relayed frames, which count against the server's memory.
    pub fn send_reserved(&self, message: Message, reservation: Reservation) -> bool {
        let queued = Queued {
            message,
            _reservation: Some(reservation),
        };
        self.0.try_send(queued).is_ok()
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

pub fn peer_queue() -> (PeerSender, PeerReceiver) {
    let (sender, receiver) = mpsc::channel(CAPACITY);
    (PeerSender(sender), PeerReceiver(receiver))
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
    fn refuses_beyond_the_ceiling_and_counts_it() {
        let memory = memory();
        let held: Vec<Reservation> = (0..16).filter_map(|_| memory.reserve(MIB)).collect();
        assert_eq!(held.len(), 16);
        assert_eq!(memory.in_use(), Volume::mebibytes(16));
        assert!(memory.reserve(1).is_none());
        assert!(memory.reserve(MIB).is_none());
        assert_eq!(memory.take_refused(), 2);
        assert_eq!(memory.take_refused(), 0);

        drop(held);
        assert_eq!(memory.in_use(), Volume::default());
        assert!(memory.reserve(MIB).is_some());
    }

    #[tokio::test]
    async fn a_frame_gives_its_memory_back_when_it_leaves_the_queue() {
        let memory = memory();
        let (sender, mut receiver) = peer_queue();
        let reservation = memory.reserve(MIB).expect("memory is free");
        assert!(sender.send_reserved(Message::Text("x".into()), reservation));
        assert_eq!(memory.in_use(), Volume::mebibytes(1));

        let queued = receiver.recv().await.expect("queued frame");
        assert_eq!(memory.in_use(), Volume::mebibytes(1));
        drop(queued);
        assert_eq!(memory.in_use(), Volume::default());
    }

    #[test]
    fn frames_of_a_dropped_queue_give_their_memory_back() {
        let memory = memory();
        let (sender, receiver) = peer_queue();
        let reservation = memory.reserve(MIB).expect("memory is free");
        assert!(sender.send_reserved(Message::Text("x".into()), reservation));
        drop(receiver);
        assert_eq!(memory.in_use(), Volume::default());

        // A frame the queue did not take is not kept either.
        let reservation = memory.reserve(MIB).expect("memory is free");
        assert!(!sender.send_reserved(Message::Text("x".into()), reservation));
        assert_eq!(memory.in_use(), Volume::default());
    }
}
