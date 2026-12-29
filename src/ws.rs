//! WebSocket endpoint: joins a client to its room and forwards ciphertext
//! unchanged.

mod intake;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitStream;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;

use crate::admission::{Admission, Permit};
use crate::credential::{HostSecret, PairingProof};
use crate::queue::{Queued, peer_queue};
use crate::relay::{CloseReason, DEFAULT_CAPACITY, Relay, Role, WhenFull};
use crate::socket::ArrivalMeter;
use crate::stats::Counters;
use crate::traffic::{ToldHoldOff, Volume};
use intake::Intake;

/// Clients split long texts into parts that stay below this limit once
/// encrypted and base64-encoded.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// How much of the next messages may be read along with one.
const READ_AHEAD_BYTES: usize = 128 * 1024;
/// Keeps connections open through proxies/NAT that cut idle connections.
const PING_INTERVAL: Duration = Duration::from_secs(25);
/// Without any sign of life (not even a pong) the client counts as gone, e.g. a
/// locked phone. The peer count then drops and the other side holds texts back
/// instead of sending them into a dead connection.
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
/// A page introduces itself as soon as the connection stands; whoever stays
/// silent only holds a connection open.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// Session and device IDs: 16 random bytes each, base64url without padding.
const ID_LEN: usize = 22;

#[derive(Deserialize)]
pub struct ConnectParams {
    /// Device ID
    d: String,
}

fn when_full(knock: bool) -> WhenFull {
    if knock {
        WhenFull::Knock
    } else {
        WhenFull::Refuse
    }
}

fn default_capacity() -> usize {
    DEFAULT_CAPACITY
}

#[derive(Deserialize)]
struct HostHello {
    secret: HostSecret,
    /// The host's group size, including itself.
    #[serde(default = "default_capacity")]
    capacity: usize,
    /// Whether the host wants to be asked about devices that find the
    /// pairing full.
    #[serde(default)]
    knock: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Opening {
    Hello {
        proof: PairingProof,
        /// Present when the PC showing the QR code (the host) connects.
        #[serde(default)]
        host: Option<HostHello>,
    },
}

/// What a connection shows before it gets into a room. It travels in the
/// first frame instead of the URL, because proxies write URLs to their logs.
struct Introduction {
    proof: PairingProof,
    role: Role,
}

impl Introduction {
    fn parse(text: &str) -> Option<Self> {
        let Opening::Hello { proof, host } = serde_json::from_str(text).ok()?;
        let role = match host {
            Some(host) => Role::Host {
                capacity: host.capacity,
                when_full: when_full(host.knock),
                secret: host.secret,
            },
            None => Role::Guest,
        };
        Some(Self { proof, role })
    }

    /// The connection's first text frame, if it comes in time and is one.
    async fn read(stream: &mut SplitStream<WebSocket>, intake: &mut Intake<'_>) -> Option<Self> {
        let first_text = async {
            loop {
                let message = stream.next().await?.ok()?;
                intake.receive(&message)?;
                match message {
                    Message::Text(text) => return Some(text),
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => return None,
                }
            }
        };
        let text = tokio::time::timeout(HELLO_TIMEOUT, first_text)
            .await
            .ok()??;
        Self::parse(&text)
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
    Extension(meter): Extension<Arc<ArrivalMeter>>,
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
    // The message limit alone is checked only once a frame is complete, and
    // until then the library would buffer far more of it.
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .read_buffer_size(READ_AHEAD_BYTES)
        .on_upgrade(move |socket| run_session(socket, room, params.d, endpoint, permit, meter))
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
    endpoint: Endpoint,
    permit: Permit,
    meter: Arc<ArrivalMeter>,
) {
    let Endpoint {
        relay, counters, ..
    } = endpoint;
    let (mut sink, mut stream) = socket.split();
    let mut intake = Intake::start(&permit, &meter, &counters);
    let introduction = Introduction::read(&mut stream, &mut intake).await;
    let Some(Introduction { proof, role }) = introduction else {
        let _ = sink.send(CloseReason::Refused.to_message()).await;
        return;
    };
    let (tx, mut rx) = peer_queue(permit.memory_share());

    let peer = match relay.join(&room, &device, &proof, role, tx, permit.room_share()) {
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
        // To a page the end looks like a lost connection, so it comes back.
        let Some(standing) = intake.receive(&message) else {
            break;
        };
        match message {
            Message::Text(text) => match parse_frame(&text) {
                Some(Frame::Data { to, data }) => {
                    // Dropped like a frame for a stuck receiver; the sender
                    // repeats it once the budget has refilled, and learns
                    // here when that is.
                    if let Some(hold_off) = standing.hold_off() {
                        counters.dropped_over_budget();
                        if told.is_news(hold_off, Instant::now()) {
                            relay.tell(&room, peer, hold_off.into());
                        }
                        continue;
                    }
                    let deliveries = relay.forward(&room, peer, to, data);
                    let copy = Volume::of_length(data.len());
                    counters.relayed(copy.times(deliveries));
                    // The first copy was paid for when the frame arrived.
                    permit.spend(copy.times(deliveries.saturating_sub(1)));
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
mod session_tests;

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
    fn reads_introductions() {
        let token = "A".repeat(43);
        let guest = Introduction::parse(&format!(r#"{{"type":"hello","proof":"{token}"}}"#));
        assert!(matches!(guest.map(|hello| hello.role), Some(Role::Guest)));
        let host = Introduction::parse(&format!(
            r#"{{"type":"hello","proof":"{token}","host":{{"secret":"{token}","capacity":3,"knock":true}}}}"#
        ));
        assert!(matches!(
            host.map(|hello| hello.role),
            Some(Role::Host {
                capacity: 3,
                when_full: WhenFull::Knock,
                ..
            })
        ));
        for refused in [
            r#"{"type":"hello"}"#.to_owned(),
            r#"{"type":"hello","proof":"short"}"#.to_owned(),
            format!(r#"{{"type":"hello","proof":"{token}","host":{{}}}}"#),
            format!(r#"{{"type":"end","proof":"{token}"}}"#),
            "aGk=".to_owned(),
        ] {
            assert!(Introduction::parse(&refused).is_none(), "{refused}");
        }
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
