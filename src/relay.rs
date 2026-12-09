//! Raum-Verwaltung des Relays: Ein Raum entspricht einer Kopplung (Sitzungs-ID).
//! Der Server sieht nur die Sitzungs-ID und Chiffretext; der Schluessel bleibt
//! im URL-Fragment der Clients.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::ws::Message;
use serde::Serialize;
use tokio::sync::mpsc;

/// Schutz gegen Speicherverbrauch durch massenhaft angelegte Raeume.
const MAX_ROOMS: usize = 10_000;
/// Eine Kopplung verbindet genau zwei Geraete (PC und Smartphone). Nur so
/// bedeutet die Empfangsbestaetigung der Gegenstelle wirklich "zugestellt".
const MAX_PEERS_PER_ROOM: usize = 2;

pub type PeerId = u64;
pub type PeerSender = mpsc::Sender<Message>;

#[derive(Debug, PartialEq, Eq)]
pub enum JoinError {
    TooManyRooms,
    RoomFull,
}

/// Nachrichten vom Server an die Clients.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ServerEvent<'a> {
    /// Anzahl der anderen Teilnehmer im Raum.
    Peers { count: usize },
    /// Weitergeleiteter, fuer den Server unlesbarer Chiffretext.
    Msg { data: &'a str },
}

impl ServerEvent<'_> {
    pub fn to_message(&self) -> Option<Message> {
        serde_json::to_string(self)
            .ok()
            .map(|json| Message::Text(json.into()))
    }
}

struct Peer {
    /// Zufaellige, vom Client gespeicherte Kennung. Verbindet sich dasselbe
    /// Geraet neu, ersetzt es seine alte Verbindung, statt als drittes Geraet
    /// abgewiesen zu werden (die alte faellt erst nach dem Leerlauf-Timeout weg).
    device: String,
    sender: PeerSender,
}

type Rooms = HashMap<String, HashMap<PeerId, Peer>>;

#[derive(Default)]
pub struct Relay {
    rooms: Mutex<Rooms>,
    next_peer_id: AtomicU64,
}

impl Relay {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Ein vergiftetes Mutex entsteht nur durch Panik in einem anderen Thread;
    /// die Map bleibt dabei konsistent, daher wird sie weiterverwendet.
    fn rooms(&self) -> MutexGuard<'_, Rooms> {
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Nimmt ein Geraet in den Raum auf. Eine aeltere Verbindung desselben
    /// Geraets wird entfernt; mit ihrem Sender endet auch ihre Sitzung.
    pub fn join(&self, room: &str, device: &str, sender: PeerSender) -> Result<PeerId, JoinError> {
        let id = self.next_peer_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut rooms = self.rooms();
            let room_count = rooms.len();
            let peers = match rooms.get_mut(room) {
                Some(peers) => peers,
                None if room_count >= MAX_ROOMS => return Err(JoinError::TooManyRooms),
                None => rooms.entry(room.to_owned()).or_default(),
            };
            peers.retain(|_, peer| peer.device != device);
            if peers.len() >= MAX_PEERS_PER_ROOM {
                return Err(JoinError::RoomFull);
            }
            let device = device.to_owned();
            peers.insert(id, Peer { device, sender });
        }
        self.announce_peers(room);
        Ok(id)
    }

    pub fn leave(&self, room: &str, id: PeerId) {
        let removed = {
            let mut rooms = self.rooms();
            let Some(peers) = rooms.get_mut(room) else {
                return;
            };
            let removed = peers.remove(&id).is_some();
            if peers.is_empty() {
                rooms.remove(room);
            }
            removed
        };
        // Bereits ersetzte Verbindungen aendern die Teilnehmerzahl nicht.
        if removed {
            self.announce_peers(room);
        }
    }

    /// Leitet Chiffretext an alle anderen Teilnehmer des Raums weiter.
    pub fn forward(&self, room: &str, from: PeerId, data: &str) {
        let Some(message) = (ServerEvent::Msg { data }).to_message() else {
            return;
        };
        for (_, sender) in self.others(room, from) {
            // Volle Warteschlange = Client haengt; Nachricht verwerfen statt blockieren.
            let _ = sender.try_send(message.clone());
        }
    }

    fn others(&self, room: &str, exclude: PeerId) -> Vec<(PeerId, PeerSender)> {
        self.rooms()
            .get(room)
            .map(|peers| {
                peers
                    .iter()
                    .filter(|(id, _)| **id != exclude)
                    .map(|(id, peer)| (*id, peer.sender.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn announce_peers(&self, room: &str) {
        let peers: Vec<PeerSender> = self
            .rooms()
            .get(room)
            .map(|p| p.values().map(|peer| peer.sender.clone()).collect())
            .unwrap_or_default();
        let count = peers.len().saturating_sub(1);
        if let Some(message) = (ServerEvent::Peers { count }).to_message() {
            for sender in peers {
                let _ = sender.try_send(message.clone());
            }
        }
    }

    #[cfg(test)]
    fn room_count(&self) -> usize {
        self.rooms().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(msg: Option<Message>) -> String {
        match msg {
            Some(Message::Text(t)) => t.to_string(),
            other => panic!("Textnachricht erwartet, erhalten: {other:?}"),
        }
    }

    #[tokio::test]
    async fn forwards_only_to_other_peers_and_cleans_up() {
        let relay = Relay::new();
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (tx_b, mut rx_b) = mpsc::channel(8);

        let a = relay.join("room", "dev-a", tx_a).expect("join a");
        assert_eq!(text_of(rx_a.recv().await), r#"{"type":"peers","count":0}"#);
        let b = relay.join("room", "dev-b", tx_b).expect("join b");
        assert_eq!(text_of(rx_a.recv().await), r#"{"type":"peers","count":1}"#);
        assert_eq!(text_of(rx_b.recv().await), r#"{"type":"peers","count":1}"#);

        relay.forward("room", a, "abc");
        assert_eq!(text_of(rx_b.recv().await), r#"{"type":"msg","data":"abc"}"#);
        assert!(rx_a.try_recv().is_err());

        relay.leave("room", a);
        relay.leave("room", b);
        assert_eq!(relay.room_count(), 0);
    }

    #[test]
    fn rejects_full_room() {
        let relay = Relay::new();
        let mut keep = Vec::new();
        for n in 0..MAX_PEERS_PER_ROOM {
            let (tx, rx) = mpsc::channel(64);
            keep.push(rx);
            relay.join("r", &format!("dev-{n}"), tx).expect("join");
        }
        let (tx, _rx) = mpsc::channel(1);
        assert_eq!(relay.join("r", "fremd", tx), Err(JoinError::RoomFull));
    }

    #[tokio::test]
    async fn same_device_replaces_its_old_connection() {
        let relay = Relay::new();
        let (tx_pc, mut rx_pc) = mpsc::channel(8);
        let (tx_old, mut rx_old) = mpsc::channel(8);
        let (tx_new, mut rx_new) = mpsc::channel(8);

        relay.join("r", "pc", tx_pc).expect("join pc");
        let old = relay.join("r", "phone", tx_old).expect("join phone");
        assert_eq!(
            text_of(rx_old.recv().await),
            r#"{"type":"peers","count":1}"#
        );
        let new = relay.join("r", "phone", tx_new).expect("rejoin phone");
        assert_ne!(old, new);

        // Alte Verbindung: Sender entfernt, ihre Sitzung endet.
        assert!(rx_old.recv().await.is_none());
        assert_eq!(
            text_of(rx_new.recv().await),
            r#"{"type":"peers","count":1}"#
        );

        // Spaetes Aufraeumen der alten Sitzung aendert nichts mehr.
        while rx_pc.try_recv().is_ok() {}
        relay.leave("r", old);
        assert!(rx_pc.try_recv().is_err());
        relay.forward("r", new, "abc");
        assert_eq!(
            text_of(rx_pc.recv().await),
            r#"{"type":"msg","data":"abc"}"#
        );
    }
}
