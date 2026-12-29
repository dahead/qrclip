//! What the server tells its clients: events as JSON, and the reason when
//! it ends a connection.

use axum::extract::ws::{CloseFrame, Message};
use serde::Serialize;

use super::JoinError;
use crate::traffic::HoldOff;

const NANOS_PER_MILLI: u128 = 1_000_000;

/// Why the server ends a connection. The clients tell the reasons apart by the
/// close code (4000-4999 are free for applications).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The same device connected again. The client does not reconnect on its
    /// own, otherwise two tabs of one device would evict each other forever.
    Replaced,
    RoomFull,
    Busy,
    /// The host removed this device from the pairing.
    Removed,
    /// The host ended the pairing for everyone.
    Ended,
    /// The client did not show what the room asks for. It may try again:
    /// the room may be gone and open to the pairing's devices by then.
    Refused,
}

impl CloseReason {
    fn code(self) -> u16 {
        match self {
            Self::Replaced => 4001,
            Self::RoomFull => 4002,
            Self::Busy => 4003,
            Self::Removed => 4004,
            Self::Ended => 4005,
            Self::Refused => 4006,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Replaced => "replaced",
            Self::RoomFull => "room full",
            Self::Busy => "server busy",
            Self::Removed => "removed",
            Self::Ended => "ended",
            Self::Refused => "refused",
        }
    }

    pub fn to_message(self) -> Message {
        Message::Close(Some(CloseFrame {
            code: self.code(),
            reason: self.text().into(),
        }))
    }
}

impl From<JoinError> for CloseReason {
    fn from(err: JoinError) -> Self {
        match err {
            JoinError::TooManyRooms | JoinError::TooManyRoomsOfNetwork => Self::Busy,
            JoinError::RoomFull => Self::RoomFull,
            JoinError::Removed => Self::Removed,
            JoinError::NotPaired | JoinError::NotTheHost => Self::Refused,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ServerEvent<'a> {
    /// Device IDs this client can reach: for the host all others, for
    /// everyone else just the host.
    Peers {
        count: usize,
        devices: Vec<&'a str>,
    },
    Msg {
        from: &'a str,
        data: &'a str,
    },
    /// For a device that found the room full and now waits for the host's
    /// approval.
    Knocking,
    /// For the host: the devices waiting for its approval.
    Knocks {
        devices: Vec<&'a str>,
    },
    /// For a sender whose network used up its data budget: its frames are
    /// dropped for `ms` milliseconds, and `per_hour` bytes is the pace it
    /// can keep after that.
    Holdoff {
        ms: u64,
        per_hour: u64,
    },
}

impl From<HoldOff> for ServerEvent<'_> {
    fn from(hold_off: HoldOff) -> Self {
        // Rounded up: a sender that returns early is dropped again.
        let ms = hold_off.clear_in().as_nanos().div_ceil(NANOS_PER_MILLI);
        Self::Holdoff {
            ms: u64::try_from(ms).unwrap_or(u64::MAX),
            per_hour: hold_off.refill_per_hour().as_bytes(),
        }
    }
}

impl ServerEvent<'_> {
    pub fn to_message(&self) -> Option<Message> {
        serde_json::to_string(self)
            .ok()
            .map(|json| Message::Text(json.into()))
    }
}
