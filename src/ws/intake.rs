//! What arrives in one session and what it costs the client.

use axum::extract::ws::Message;

use super::{MAX_MESSAGE_BYTES, READ_AHEAD_BYTES};
use crate::admission::Permit;
use crate::socket::ArrivalMeter;
use crate::stats::Counters;
use crate::traffic::{Standing, Unheeded, Volume};

/// Charges everything that arrives until it is dropped: every message as soon
/// as it is complete, and in the end what belongs to none.
pub struct Intake<'a> {
    permit: &'a Permit,
    meter: &'a ArrivalMeter,
    counters: &'a Counters,
    unheeded: Unheeded,
}

impl<'a> Intake<'a> {
    pub fn start(permit: &'a Permit, meter: &'a ArrivalMeter, counters: &'a Counters) -> Self {
        meter.start_session(Self::most_unaccounted());
        Self {
            permit,
            meter,
            counters,
            unheeded: Unheeded::default(),
        }
    }

    /// The longest message just before its last byte, behind what was read
    /// ahead of it.
    fn most_unaccounted() -> Volume {
        Volume::framed(MAX_MESSAGE_BYTES).plus(Volume::of_length(READ_AHEAD_BYTES))
    }

    /// Charges a message, whether or not it makes sense, and says whether
    /// frames are relayed right now. `None` when the client keeps uploading
    /// although they are not, so that the session has to end.
    pub fn receive(&mut self, message: &Message) -> Option<Standing> {
        let length = length(message);
        self.meter.account_for(Volume::framed(length));
        // The pages pace themselves by this price, so it leaves out how many
        // frames the message came in.
        let arrived = Volume::arriving(length);
        let standing = self.permit.receive(arrived);
        if self.unheeded.goes_too_far(standing, arrived) {
            self.counters.cut_off();
            return None;
        }
        Some(standing)
    }
}

impl Drop for Intake<'_> {
    fn drop(&mut self) {
        let rest = self.meter.unaccounted();
        if rest > Self::most_unaccounted() {
            self.counters.endless_message();
        }
        self.permit.receive(rest);
    }
}

fn length(message: &Message) -> usize {
    match message {
        Message::Text(text) => text.len(),
        Message::Binary(bytes) | Message::Ping(bytes) | Message::Pong(bytes) => bytes.len(),
        Message::Close(_) => 0,
    }
}
