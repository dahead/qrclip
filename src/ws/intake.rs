//! What arrives in one session and what it costs the client.

use axum::extract::ws::Message;

use crate::admission::Permit;
use crate::stats::Counters;
use crate::traffic::{Standing, Unheeded, Volume};

pub struct Intake<'a> {
    permit: &'a Permit,
    counters: &'a Counters,
    unheeded: Unheeded,
}

impl<'a> Intake<'a> {
    pub fn new(permit: &'a Permit, counters: &'a Counters) -> Self {
        Self {
            permit,
            counters,
            unheeded: Unheeded::default(),
        }
    }

    /// Charges a message, whether or not it makes sense, and says whether
    /// frames are relayed right now. `None` when the client keeps uploading
    /// although they are not, so that the session has to end.
    pub fn receive(&mut self, message: &Message) -> Option<Standing> {
        let arrived = Volume::arriving(length(message));
        let standing = self.permit.receive(arrived);
        if self.unheeded.goes_too_far(standing, arrived) {
            self.counters.cut_off();
            return None;
        }
        Some(standing)
    }
}

fn length(message: &Message) -> usize {
    match message {
        Message::Text(text) => text.len(),
        Message::Binary(bytes) | Message::Ping(bytes) | Message::Pong(bytes) => bytes.len(),
        Message::Close(_) => 0,
    }
}
