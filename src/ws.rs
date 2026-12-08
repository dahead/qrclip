//! WebSocket-Endpunkt: verbindet einen Client mit seinem Raum und leitet
//! Chiffretext unveraendert weiter.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;

use crate::relay::{JoinError, Relay};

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
/// 16 zufaellige Bytes in Base64url ohne Padding.
const ROOM_ID_LEN: usize = 22;

pub async fn handler(
    ws: WebSocketUpgrade,
    Path(room): Path<String>,
    State(relay): State<Arc<Relay>>,
) -> Response {
    if !is_valid_room_id(&room) {
        return (StatusCode::BAD_REQUEST, "ungueltige Sitzungs-ID").into_response();
    }
    ws.max_message_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| run_session(socket, room, relay))
}

fn is_valid_room_id(id: &str) -> bool {
    id.len() == ROOM_ID_LEN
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

async fn run_session(socket: WebSocket, room: String, relay: Arc<Relay>) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<Message>(OUTBOX_CAPACITY);

    let peer = match relay.join(&room, tx) {
        Ok(peer) => peer,
        Err(err) => {
            let reason = match err {
                JoinError::TooManyRooms => "Server ausgelastet",
                JoinError::RoomFull => "Sitzung voll",
            };
            let _ = sink.send(Message::Text(reason.into())).await;
            let _ = sink.close().await;
            return;
        }
    };

    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING_INTERVAL);
        loop {
            let outgoing = tokio::select! {
                msg = rx.recv() => match msg {
                    Some(msg) => msg,
                    None => break,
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
            Message::Text(text) if is_valid_payload(&text) => relay.forward(&room, peer, &text),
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
    fn validates_room_ids() {
        assert!(is_valid_room_id("AbCdEfGhIjKlMnOpQr-_09"));
        assert!(!is_valid_room_id("zu-kurz"));
        assert!(!is_valid_room_id("AbCdEfGhIjKlMnOpQr/+09"));
    }

    #[test]
    fn validates_payload() {
        assert!(is_valid_payload("aGFsbG8+/w=="));
        assert!(!is_valid_payload(""));
        assert!(!is_valid_payload(r#"{"x":1}"#));
    }
}
