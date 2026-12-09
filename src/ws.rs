//! WebSocket-Endpunkt: verbindet einen Client mit seinem Raum und leitet
//! Chiffretext unveraendert weiter.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::relay::{DEFAULT_CAPACITY, JoinError, Relay, Role};

/// Lange Texte zerlegen die Clients in Teile, die verschluesselt und als
/// Base64 unter dieser Grenze bleiben.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// Haelt Verbindungen durch Proxys/NAT offen, die ruhende Verbindungen kappen.
const PING_INTERVAL: Duration = Duration::from_secs(25);
/// Ohne jedes Lebenszeichen (auch kein Pong) gilt der Client als weg, etwa ein
/// gesperrtes Smartphone. So sinkt die Teilnehmerzahl und die Gegenstelle haelt
/// Texte zurueck, statt sie an eine tote Verbindung zu senden.
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
/// Begrenzt den Speicher pro langsamem Client (Kapazitaet mal Nachrichtengroesse).
/// Die Clients halten selbst nur wenige Teile gleichzeitig unbestaetigt.
const OUTBOX_CAPACITY: usize = 16;
/// Sitzungs-ID und Geraete-ID: je 16 zufaellige Bytes in Base64url ohne Padding.
const ID_LEN: usize = 22;

/// Schliesscodes, an denen die Clients den Grund erkennen (4000-4999 sind frei
/// fuer Anwendungen). Bei "ersetzt" verbindet sich der Client nicht selbst neu,
/// sonst wuerden sich zwei Tabs desselben Geraets endlos gegenseitig verdraengen.
const CLOSE_REPLACED: u16 = 4001;
const CLOSE_ROOM_FULL: u16 = 4002;
const CLOSE_BUSY: u16 = 4003;

#[derive(Deserialize)]
pub struct ConnectParams {
    /// Geraete-ID
    d: String,
    /// Gesetzt (`h=1`), wenn der PC verbindet, der den QR-Code zeigt.
    #[serde(default)]
    h: Option<u8>,
    /// Gruppengroesse des Gastgebers, einschliesslich ihm selbst.
    #[serde(default)]
    c: Option<usize>,
}

impl ConnectParams {
    fn role(&self) -> Role {
        match self.h {
            Some(1) => Role::Host {
                capacity: self.c.unwrap_or(DEFAULT_CAPACITY),
            },
            _ => Role::Guest,
        }
    }
}

/// Steuernachricht des Gastgebers an den Server (alles andere ist Chiffretext).
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Control {
    Capacity { n: usize },
}

/// Was ein Client schicken kann: Chiffretext an alle (`<base64>`), Chiffretext
/// an ein Geraet (`<geraete-id>:<base64>`) oder eine Steuernachricht (JSON).
#[derive(Debug, PartialEq, Eq)]
enum Frame<'a> {
    Data { to: Option<&'a str>, data: &'a str },
    Capacity(usize),
}

fn parse_frame(text: &str) -> Option<Frame<'_>> {
    if text.starts_with('{') {
        return match serde_json::from_str(text).ok()? {
            Control::Capacity { n } => Some(Frame::Capacity(n)),
        };
    }
    let (to, data) = match text.split_once(':') {
        Some((to, data)) if is_valid_id(to) => (Some(to), data),
        Some(_) => return None,
        None => (None, text),
    };
    is_valid_payload(data).then_some(Frame::Data { to, data })
}

pub async fn handler(
    ws: WebSocketUpgrade,
    Path(room): Path<String>,
    Query(params): Query<ConnectParams>,
    State(relay): State<Arc<Relay>>,
) -> Response {
    if !is_valid_id(&room) {
        return (StatusCode::BAD_REQUEST, "ungueltige Sitzungs-ID").into_response();
    }
    if !is_valid_id(&params.d) {
        return (StatusCode::BAD_REQUEST, "ungueltige Geraete-ID").into_response();
    }
    let role = params.role();
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| run_session(socket, room, params.d, role, relay))
}

fn is_valid_id(id: &str) -> bool {
    id.len() == ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Chiffretext kommt als Standard-Base64; alles andere wird nicht weitergeleitet.
fn is_valid_payload(data: &str) -> bool {
    !data.is_empty()
        && data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

fn close_message(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }))
}

async fn run_session(
    socket: WebSocket,
    room: String,
    device: String,
    role: Role,
    relay: Arc<Relay>,
) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<Message>(OUTBOX_CAPACITY);

    let peer = match relay.join(&room, &device, role, tx) {
        Ok(peer) => peer,
        Err(err) => {
            let close = match err {
                JoinError::TooManyRooms => close_message(CLOSE_BUSY, "Server ausgelastet"),
                JoinError::RoomFull => close_message(CLOSE_ROOM_FULL, "Kopplung belegt"),
            };
            let _ = sink.send(close).await;
            return;
        }
    };

    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING_INTERVAL);
        loop {
            let outgoing = tokio::select! {
                msg = rx.recv() => match msg {
                    Some(msg) => msg,
                    // Der Raum hat den Sender nur dann vor dem Ende dieser
                    // Sitzung entfernt, wenn dasselbe Geraet neu verbunden ist.
                    None => {
                        let _ = sink.send(close_message(CLOSE_REPLACED, "ersetzt")).await;
                        break;
                    }
                },
                _ = ping.tick() => Message::Ping(Default::default()),
            };
            if sink.send(outgoing).await.is_err() {
                break;
            }
        }
    });

    while let Ok(Some(Ok(message))) = tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await {
        match message {
            Message::Text(text) => match parse_frame(&text) {
                Some(Frame::Data { to, data }) => relay.forward(&room, peer, to, data),
                Some(Frame::Capacity(n)) => relay.set_capacity(&room, peer, n),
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
        assert!(!is_valid_id("zu-kurz"));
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
        assert_eq!(parse_frame("kurz:aGk="), None);
        assert_eq!(parse_frame(&format!("{id}:")), None);
        assert_eq!(parse_frame(r#"{"type":"other"}"#), None);
    }
}
