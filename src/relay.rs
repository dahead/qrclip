//! Raum-Verwaltung des Relays: Ein Raum entspricht einer Kopplung (Sitzungs-ID).
//! Der Server sieht nur die Sitzungs-ID und Chiffretext; der Schluessel bleibt
//! im URL-Fragment der Clients.
//!
//! Ein Raum ist ein Stern: Der Gastgeber (der PC, der den QR-Code zeigt) spricht
//! mit allen, jedes andere Geraet nur mit dem Gastgeber. Die Geraete sehen sich
//! untereinander nicht, und der Gastgeber allein bestimmt, wie viele Geraete
//! beitreten duerfen. Standard ist eine strikte 1:1-Kopplung.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::ws::Message;
use serde::Serialize;
use tokio::sync::mpsc;

/// Schutz gegen Speicherverbrauch durch massenhaft angelegte Raeume.
const MAX_ROOMS: usize = 10_000;
/// Gastgeber plus ein Geraet: die uebliche Kopplung von PC und Smartphone.
pub const DEFAULT_CAPACITY: usize = 2;
/// Obergrenze fuer Gruppen; mehr Geraete vervielfachen nur den Upload des PCs.
pub const MAX_CAPACITY: usize = 8;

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
    /// Die fuer diesen Client erreichbaren Geraete (Geraete-IDs): beim
    /// Gastgeber alle anderen, bei allen anderen nur der Gastgeber.
    Peers { count: usize, devices: Vec<&'a str> },
    /// Weitergeleiteter, fuer den Server unlesbarer Chiffretext.
    Msg { from: &'a str, data: &'a str },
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
    /// Geraet neu, ersetzt es seine alte Verbindung, statt als weiteres Geraet
    /// abgewiesen zu werden (die alte faellt erst nach dem Leerlauf-Timeout weg).
    device: String,
    host: bool,
    sender: PeerSender,
}

struct Room {
    peers: HashMap<PeerId, Peer>,
    /// Zaehlt den Gastgeber mit. Ein Platz bleibt fuer ihn frei, auch wenn er
    /// gerade getrennt ist, damit er nach einem Neuladen wieder hineinkommt.
    capacity: usize,
}

impl Room {
    fn new() -> Self {
        Self {
            peers: HashMap::new(),
            capacity: DEFAULT_CAPACITY,
        }
    }

    fn host(&self) -> Option<&Peer> {
        self.peers.values().find(|peer| peer.host)
    }

    fn guests(&self) -> usize {
        self.peers.values().filter(|peer| !peer.host).count()
    }

    /// Geraete, mit denen `viewer` sprechen darf.
    fn visible_to<'a>(&'a self, viewer: &'a Peer) -> impl Iterator<Item = &'a Peer> {
        self.peers
            .values()
            .filter(move |peer| peer.device != viewer.device && (viewer.host || peer.host))
    }
}

/// Rolle beim Beitritt; nur der Gastgeber bringt eine Gruppengroesse mit.
#[derive(Clone, Copy, Debug)]
pub enum Role {
    Host { capacity: usize },
    Guest,
}

type Rooms = HashMap<String, Room>;

#[derive(Default)]
pub struct Relay {
    rooms: Mutex<Rooms>,
    next_peer_id: AtomicU64,
}

pub fn clamp_capacity(capacity: usize) -> usize {
    capacity.clamp(DEFAULT_CAPACITY, MAX_CAPACITY)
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
    pub fn join(
        &self,
        room: &str,
        device: &str,
        role: Role,
        sender: PeerSender,
    ) -> Result<PeerId, JoinError> {
        let id = self.next_peer_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut rooms = self.rooms();
            let room_count = rooms.len();
            let entry = match rooms.get_mut(room) {
                Some(entry) => entry,
                None if room_count >= MAX_ROOMS => return Err(JoinError::TooManyRooms),
                None => rooms.entry(room.to_owned()).or_insert_with(Room::new),
            };
            entry.peers.retain(|_, peer| peer.device != device);
            let host = match role {
                Role::Host { capacity } => {
                    // Ein zweiter Gastgeber waere ein anderer PC mit demselben Code.
                    if entry.host().is_some() {
                        return Err(JoinError::RoomFull);
                    }
                    entry.capacity = clamp_capacity(capacity);
                    true
                }
                Role::Guest => {
                    if entry.guests() + 1 >= entry.capacity {
                        return Err(JoinError::RoomFull);
                    }
                    false
                }
            };
            let device = device.to_owned();
            entry.peers.insert(
                id,
                Peer {
                    device,
                    host,
                    sender,
                },
            );
        }
        self.announce_peers(room);
        Ok(id)
    }

    pub fn leave(&self, room: &str, id: PeerId) {
        let removed = {
            let mut rooms = self.rooms();
            let Some(entry) = rooms.get_mut(room) else {
                return;
            };
            let removed = entry.peers.remove(&id).is_some();
            if entry.peers.is_empty() {
                rooms.remove(room);
            }
            removed
        };
        // Bereits ersetzte Verbindungen aendern die Teilnehmerzahl nicht.
        if removed {
            self.announce_peers(room);
        }
    }

    /// Nur der Gastgeber darf die Gruppe vergroessern oder verkleinern;
    /// bereits verbundene Geraete bleiben dabei drin.
    pub fn set_capacity(&self, room: &str, from: PeerId, capacity: usize) {
        let mut rooms = self.rooms();
        if let Some(entry) = rooms.get_mut(room)
            && entry.peers.get(&from).is_some_and(|peer| peer.host)
        {
            entry.capacity = clamp_capacity(capacity);
        }
    }

    /// Leitet Chiffretext weiter: an `to`, falls angegeben und erreichbar,
    /// sonst an alle fuer den Absender erreichbaren Geraete.
    pub fn forward(&self, room: &str, from: PeerId, to: Option<&str>, data: &str) {
        let targets: Vec<PeerSender>;
        let message;
        {
            let rooms = self.rooms();
            let Some(entry) = rooms.get(room) else {
                return;
            };
            let Some(sender) = entry.peers.get(&from) else {
                return;
            };
            message = (ServerEvent::Msg {
                from: &sender.device,
                data,
            })
            .to_message();
            targets = entry
                .visible_to(sender)
                .filter(|peer| to.is_none_or(|to| peer.device == to))
                .map(|peer| peer.sender.clone())
                .collect();
        }
        let Some(message) = message else {
            return;
        };
        for sender in targets {
            // Volle Warteschlange = Client haengt; Nachricht verwerfen statt blockieren.
            let _ = sender.try_send(message.clone());
        }
    }

    /// Jeder bekommt seine eigene Sicht: der Gastgeber alle, die anderen nur ihn.
    fn announce_peers(&self, room: &str) {
        let views: Vec<(PeerSender, Option<Message>)> = self
            .rooms()
            .get(room)
            .map(|entry| {
                entry
                    .peers
                    .values()
                    .map(|viewer| {
                        let devices: Vec<&str> = entry
                            .visible_to(viewer)
                            .map(|peer| peer.device.as_str())
                            .collect();
                        let count = devices.len();
                        let event = ServerEvent::Peers { count, devices };
                        (viewer.sender.clone(), event.to_message())
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (sender, message) in views {
            if let Some(message) = message {
                let _ = sender.try_send(message);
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

    const HOST: Role = Role::Host {
        capacity: DEFAULT_CAPACITY,
    };

    fn text_of(msg: Option<Message>) -> String {
        match msg {
            Some(Message::Text(t)) => t.to_string(),
            other => panic!("Textnachricht erwartet, erhalten: {other:?}"),
        }
    }

    /// Letzte Geraeteliste, die ein Client bekommen hat (sortiert).
    fn last_devices(rx: &mut mpsc::Receiver<Message>) -> Vec<String> {
        let mut last = None;
        while let Ok(Message::Text(t)) = rx.try_recv() {
            let json: serde_json::Value = serde_json::from_str(&t).unwrap();
            if json["type"] == "peers" {
                last = Some(json);
            }
        }
        let json = last.expect("keine Geraeteliste erhalten");
        let mut devices: Vec<String> = json["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_str().unwrap().to_owned())
            .collect();
        devices.sort();
        assert_eq!(json["count"], devices.len());
        devices
    }

    #[tokio::test]
    async fn forwards_between_host_and_guest_and_cleans_up() {
        let relay = Relay::new();
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (tx_b, mut rx_b) = mpsc::channel(8);

        let a = relay.join("room", "pc", HOST, tx_a).expect("join a");
        assert_eq!(
            text_of(rx_a.recv().await),
            r#"{"type":"peers","count":0,"devices":[]}"#
        );
        let b = relay
            .join("room", "phone", Role::Guest, tx_b)
            .expect("join b");
        assert_eq!(
            text_of(rx_a.recv().await),
            r#"{"type":"peers","count":1,"devices":["phone"]}"#
        );
        assert_eq!(
            text_of(rx_b.recv().await),
            r#"{"type":"peers","count":1,"devices":["pc"]}"#
        );

        relay.forward("room", a, None, "abc");
        assert_eq!(
            text_of(rx_b.recv().await),
            r#"{"type":"msg","from":"pc","data":"abc"}"#
        );
        relay.forward("room", b, None, "xyz");
        assert_eq!(
            text_of(rx_a.recv().await),
            r#"{"type":"msg","from":"phone","data":"xyz"}"#
        );

        relay.leave("room", a);
        relay.leave("room", b);
        assert_eq!(relay.room_count(), 0);
    }

    #[test]
    fn one_to_one_by_default() {
        let relay = Relay::new();
        let (tx, _rx_pc) = mpsc::channel(8);
        relay.join("r", "pc", HOST, tx).expect("host");
        let (tx, _rx_a) = mpsc::channel(8);
        relay.join("r", "a", Role::Guest, tx).expect("guest");
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "b", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );
    }

    #[test]
    fn keeps_a_seat_for_the_absent_host() {
        let relay = Relay::new();
        let (tx, _rx_a) = mpsc::channel(8);
        relay.join("r", "a", Role::Guest, tx).expect("guest");
        let (tx, _rx_b) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "b", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );
        let (tx, _rx_pc) = mpsc::channel(8);
        relay
            .join("r", "pc", HOST, tx)
            .expect("host kommt immer hinein");
        let (tx, _rx_pc2) = mpsc::channel(8);
        assert_eq!(relay.join("r", "pc2", HOST, tx), Err(JoinError::RoomFull));
    }

    #[test]
    fn only_the_host_grows_the_group() {
        let relay = Relay::new();
        let (tx, _rx_pc) = mpsc::channel(8);
        let pc = relay.join("r", "pc", HOST, tx).expect("host");
        let (tx, _rx_a) = mpsc::channel(8);
        let a = relay.join("r", "a", Role::Guest, tx).expect("a");

        relay.set_capacity("r", a, 5);
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "b", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );

        relay.set_capacity("r", pc, 3);
        let (tx, _rx_b) = mpsc::channel(8);
        relay
            .join("r", "b", Role::Guest, tx)
            .expect("b nach Vergroesserung");
        let (tx, _rx) = mpsc::channel(8);
        assert_eq!(
            relay.join("r", "c", Role::Guest, tx),
            Err(JoinError::RoomFull)
        );
    }

    #[tokio::test]
    async fn guests_only_see_and_reach_the_host() {
        let relay = Relay::new();
        let (tx, mut rx_pc) = mpsc::channel(16);
        let pc = relay
            .join("r", "pc", Role::Host { capacity: 3 }, tx)
            .expect("host");
        let (tx, mut rx_a) = mpsc::channel(16);
        let a = relay.join("r", "a", Role::Guest, tx).expect("a");
        let (tx, mut rx_b) = mpsc::channel(16);
        relay.join("r", "b", Role::Guest, tx).expect("b");

        assert_eq!(last_devices(&mut rx_pc), ["a", "b"]);
        assert_eq!(last_devices(&mut rx_a), ["pc"]);
        assert_eq!(last_devices(&mut rx_b), ["pc"]);

        // Ein Gast kann andere Gaeste nicht erreichen, auch nicht gezielt.
        relay.forward("r", a, Some("b"), "nope");
        relay.forward("r", a, None, "hi");
        assert_eq!(
            text_of(rx_pc.recv().await),
            r#"{"type":"msg","from":"a","data":"hi"}"#
        );
        assert!(rx_b.try_recv().is_err());

        // Der Gastgeber kann gezielt einem Gast schreiben.
        relay.forward("r", pc, Some("b"), "nur b");
        assert_eq!(
            text_of(rx_b.recv().await),
            r#"{"type":"msg","from":"pc","data":"nur b"}"#
        );
        assert!(rx_a.try_recv().is_err());
    }

    #[tokio::test]
    async fn same_device_replaces_its_old_connection() {
        let relay = Relay::new();
        let (tx_pc, mut rx_pc) = mpsc::channel(8);
        let (tx_old, mut rx_old) = mpsc::channel(8);
        let (tx_new, mut rx_new) = mpsc::channel(8);

        relay.join("r", "pc", HOST, tx_pc).expect("join pc");
        let old = relay
            .join("r", "phone", Role::Guest, tx_old)
            .expect("join phone");
        assert_eq!(last_devices(&mut rx_old), ["pc"]);
        let new = relay
            .join("r", "phone", Role::Guest, tx_new)
            .expect("rejoin phone");
        assert_ne!(old, new);

        // Alte Verbindung: Sender entfernt, ihre Sitzung endet.
        assert!(rx_old.recv().await.is_none());
        assert_eq!(last_devices(&mut rx_new), ["pc"]);

        // Spaetes Aufraeumen der alten Sitzung aendert nichts mehr.
        while rx_pc.try_recv().is_ok() {}
        relay.leave("r", old);
        assert!(rx_pc.try_recv().is_err());
        relay.forward("r", new, None, "abc");
        assert_eq!(
            text_of(rx_pc.recv().await),
            r#"{"type":"msg","from":"phone","data":"abc"}"#
        );
    }
}
