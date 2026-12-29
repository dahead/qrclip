//! WebSocket endpoint: joins a client to its room and forwards ciphertext
//! unchanged.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;

use crate::admission::{Admission, Permit};
use crate::queue::{Queued, peer_queue};
use crate::relay::{CloseReason, DEFAULT_CAPACITY, Relay, Role, WhenFull};
use crate::stats::Counters;
use crate::traffic::{ToldHoldOff, Volume};

/// Clients split long texts into parts that stay below this limit once
/// encrypted and base64-encoded.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// Keeps connections open through proxies/NAT that cut idle connections.
const PING_INTERVAL: Duration = Duration::from_secs(25);
/// Without any sign of life (not even a pong) the client counts as gone, e.g. a
/// locked phone. The peer count then drops and the other side holds texts back
/// instead of sending them into a dead connection.
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
/// Session and device IDs: 16 random bytes each, base64url without padding.
const ID_LEN: usize = 22;

#[derive(Deserialize)]
pub struct ConnectParams {
    /// Device ID
    d: String,
    /// `h=1` when the PC showing the QR code (the host) connects.
    #[serde(default)]
    h: Option<u8>,
    /// The host's group size, including itself.
    #[serde(default)]
    c: Option<usize>,
    /// `k=1` when the host wants to be asked about devices that find the
    /// pairing full.
    #[serde(default)]
    k: Option<u8>,
}

fn when_full(knock: bool) -> WhenFull {
    if knock {
        WhenFull::Knock
    } else {
        WhenFull::Refuse
    }
}

impl ConnectParams {
    fn role(&self) -> Role {
        match self.h {
            Some(1) => Role::Host {
                capacity: self.c.unwrap_or(DEFAULT_CAPACITY),
                when_full: when_full(self.k == Some(1)),
            },
            _ => Role::Guest,
        }
    }
}

/// The host's control frame to the server; everything else is ciphertext.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Control {
    Capacity { n: usize },
    Remove { device: String },
    Knock { on: bool },
    Admit { device: String },
    End,
}

/// Ciphertext to everyone (`<base64>`), ciphertext to one device
/// (`<device id>:<base64>`) or a control frame (JSON).
#[derive(Debug, PartialEq, Eq)]
enum Frame<'a> {
    Data { to: Option<&'a str>, data: &'a str },
    Capacity(usize),
    Remove(String),
    WhenFull(WhenFull),
    Admit(String),
    End,
}

fn parse_frame(text: &str) -> Option<Frame<'_>> {
    if text.starts_with('{') {
        return match serde_json::from_str(text).ok()? {
            Control::Capacity { n } => Some(Frame::Capacity(n)),
            Control::Remove { device } => is_valid_id(&device).then_some(Frame::Remove(device)),
            Control::Knock { on } => Some(Frame::WhenFull(when_full(on))),
            Control::Admit { device } => is_valid_id(&device).then_some(Frame::Admit(device)),
            Control::End => Some(Frame::End),
        };
    }
    let (to, data) = match text.split_once(':') {
        Some((to, data)) if is_valid_id(to) => (Some(to), data),
        Some(_) => return None,
        None => (None, text),
    };
    is_valid_payload(data).then_some(Frame::Data { to, data })
}

#[derive(Clone)]
pub struct Endpoint {
    pub relay: Arc<Relay>,
    pub admission: Arc<Admission>,
    pub counters: Arc<Counters>,
}

pub async fn handler(
    ws: WebSocketUpgrade,
    Path(room): Path<String>,
    Query(params): Query<ConnectParams>,
    ConnectInfo(socket): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(endpoint): State<Endpoint>,
) -> Response {
    // Malformed requests count as attempts as well.
    let permit = match endpoint.admission.admit(socket, &headers) {
        Ok(permit) => permit,
        Err(refusal) => {
            endpoint.counters.refused(refusal);
            return refusal.into_response();
        }
    };
    endpoint.counters.admitted();
    if !is_valid_id(&room) {
        return (StatusCode::BAD_REQUEST, "invalid session ID").into_response();
    }
    if !is_valid_id(&params.d) {
        return (StatusCode::BAD_REQUEST, "invalid device ID").into_response();
    }
    let role = params.role();
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| run_session(socket, room, params.d, role, endpoint, permit))
}

fn is_valid_id(id: &str) -> bool {
    id.len() == ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Ciphertext is standard base64; anything else is not forwarded.
fn is_valid_payload(data: &str) -> bool {
    !data.is_empty()
        && data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

async fn run_session(
    socket: WebSocket,
    room: String,
    device: String,
    role: Role,
    endpoint: Endpoint,
    permit: Permit,
) {
    let Endpoint {
        relay, counters, ..
    } = endpoint;
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = peer_queue();

    let peer = match relay.join(&room, &device, role, tx) {
        Ok(peer) => peer,
        Err(err) => {
            let _ = sink.send(CloseReason::from(err).to_message()).await;
            return;
        }
    };

    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING_INTERVAL);
        loop {
            let outgoing = tokio::select! {
                queued = rx.recv() => match queued {
                    Some(queued) => queued,
                    // Without a close message of its own, the room drops the
                    // sender before this session ends only when the same
                    // device has reconnected.
                    None => Queued::new(CloseReason::Replaced.to_message()),
                },
                _ = ping.tick() => Queued::new(Message::Ping(Default::default())),
            };
            let closing = matches!(outgoing.message, Message::Close(_));
            if sink.send(outgoing.message).await.is_err() || closing {
                break;
            }
        }
    });

    let mut told = ToldHoldOff::default();
    while let Ok(Some(Ok(message))) = tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await {
        match message {
            Message::Text(text) => match parse_frame(&text) {
                Some(Frame::Data { to, data }) => {
                    // Dropped like a frame for a stuck receiver; the sender
                    // repeats it once the budget has refilled, and learns
                    // here when that is.
                    if let Some(hold_off) = permit.standing().hold_off() {
                        counters.dropped_over_budget();
                        if told.is_news(hold_off, Instant::now()) {
                            relay.tell(&room, peer, hold_off.into());
                        }
                        continue;
                    }
                    let deliveries = relay.forward(&room, peer, to, data);
                    let volume =
                        Volume::bytes((data.len() as u64).saturating_mul(deliveries as u64));
                    permit.spend(volume);
                    counters.relayed(volume);
                }
                Some(Frame::Capacity(n)) => relay.set_capacity(&room, peer, n),
                Some(Frame::Remove(device)) => relay.remove_device(&room, peer, &device),
                Some(Frame::WhenFull(when_full)) => relay.set_when_full(&room, peer, when_full),
                Some(Frame::Admit(device)) => relay.admit(&room, peer, &device),
                Some(Frame::End) => relay.end(&room, peer),
                None => {}
            },
            Message::Close(_) => break,
            _ => {}
        }
    }

    relay.leave(&room, peer);
    writer.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids() {
        assert!(is_valid_id("AbCdEfGhIjKlMnOpQr-_09"));
        assert!(!is_valid_id("too-short"));
        assert!(!is_valid_id("AbCdEfGhIjKlMnOpQr/+09"));
    }

    #[test]
    fn validates_payload() {
        assert!(is_valid_payload("aGFsbG8+/w=="));
        assert!(!is_valid_payload(""));
        assert!(!is_valid_payload(r#"{"x":1}"#));
    }

    #[test]
    fn parses_frames() {
        let id = "AbCdEfGhIjKlMnOpQr-_09";
        assert_eq!(
            parse_frame("aGk="),
            Some(Frame::Data {
                to: None,
                data: "aGk="
            })
        );
        assert_eq!(
            parse_frame(&format!("{id}:aGk=")),
            Some(Frame::Data {
                to: Some(id),
                data: "aGk="
            })
        );
        assert_eq!(
            parse_frame(r#"{"type":"capacity","n":3}"#),
            Some(Frame::Capacity(3))
        );
        assert_eq!(
            parse_frame(&format!(r#"{{"type":"remove","device":"{id}"}}"#)),
            Some(Frame::Remove(id.to_owned()))
        );
        assert_eq!(parse_frame(r#"{"type":"remove","device":"x"}"#), None);
        assert_eq!(parse_frame(r#"{"type":"end"}"#), Some(Frame::End));
        assert_eq!(
            parse_frame(r#"{"type":"knock","on":true}"#),
            Some(Frame::WhenFull(WhenFull::Knock))
        );
        assert_eq!(
            parse_frame(r#"{"type":"knock","on":false}"#),
            Some(Frame::WhenFull(WhenFull::Refuse))
        );
        assert_eq!(
            parse_frame(&format!(r#"{{"type":"admit","device":"{id}"}}"#)),
            Some(Frame::Admit(id.to_owned()))
        );
        assert_eq!(parse_frame(r#"{"type":"admit","device":"x"}"#), None);
        assert_eq!(parse_frame("short:aGk="), None);
        assert_eq!(parse_frame(&format!("{id}:")), None);
        assert_eq!(parse_frame(r#"{"type":"other"}"#), None);
    }
}
