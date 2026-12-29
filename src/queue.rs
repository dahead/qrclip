//! The frames waiting for one device: what the relay hands over, and what
//! that device's connection sends out.

use axum::extract::ws::Message;
use tokio::sync::mpsc;

/// Bounds the frames waiting for one slow client. The clients themselves keep
/// only a few parts unacknowledged at a time.
const CAPACITY: usize = 16;

/// A frame on its way to one device.
pub struct Queued {
    pub message: Message,
}

impl Queued {
    pub fn new(message: Message) -> Self {
        Self { message }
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
