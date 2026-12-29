//! Whole sessions over a real socket, with frames no page would send.

use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;

use axum::Router;
use axum::routing::get;

use super::*;
use crate::admission::OriginPolicy;
use crate::client::AddressSource;
use crate::http_server::HttpServer;
use crate::occupancy::RoomsPerNetwork;
use crate::queue::{MemoryCeiling, QueueMemory};
use crate::relay::RoomLimit;
use crate::traffic::DataBudget;

const ROOM: &str = "RRRRRRRRRRRRRRRRRRRRRR";
const DEVICE: &str = "DDDDDDDDDDDDDDDDDDDDDD";
/// Shorter than every timeout of the server, so that only a refusal can end
/// a connection in time.
const PATIENCE: Duration = Duration::from_secs(5);

async fn serve(rooms: RoomsPerNetwork, data_budget: DataBudget) -> SocketAddr {
    let endpoint = Endpoint {
        relay: Relay::new(RoomLimit::default()),
        admission: Admission::new(
            OriginPolicy::Any,
            AddressSource::Socket,
            rooms,
            data_budget,
            QueueMemory::new(MemoryCeiling::default()),
        ),
        counters: Counters::new(),
    };
    let admission = Arc::clone(&endpoint.admission);
    let counters = Arc::clone(&endpoint.counters);
    let app = Router::new().route("/ws/{room}", get(handler).with_state(endpoint));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("free port");
    let address = listener.local_addr().expect("bound");
    tokio::spawn(HttpServer::new(listener, app, admission, counters).run(std::future::pending()));
    address
}

/// Speaks WebSocket by hand, because a library would not send bad frames.
struct RawClient(TcpStream);

impl RawClient {
    fn connect(server: SocketAddr, room: &str) -> Self {
        let mut socket = TcpStream::connect(server).expect("connects");
        socket.set_read_timeout(Some(PATIENCE)).expect("timeout");
        write!(
            socket,
            "GET /ws/{room}?d={DEVICE} HTTP/1.1\r\nHost: test\r\nConnection: Upgrade\r\n\
             Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n\r\n"
        )
        .expect("sends the request");
        let mut response = Vec::new();
        let mut byte = [0];
        while !response.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).expect("a response");
            response.push(byte[0]);
        }
        assert!(response.starts_with(b"HTTP/1.1 101"));
        Self(socket)
    }

    /// The start of a text frame that says how long it is going to be.
    fn announce_text(&mut self, length: usize) {
        const FINAL_TEXT: u8 = 0x81;
        const MASKED_LONG_LENGTH: u8 = 0xff;
        const NO_MASK: [u8; 4] = [0; 4];
        let mut header = vec![FINAL_TEXT, MASKED_LONG_LENGTH];
        header.extend((length as u64).to_be_bytes());
        header.extend(NO_MASK);
        // Fails once the server has ended the connection.
        let _ = self.0.write_all(&header);
    }

    fn introduce(&mut self) {
        let hello = format!(r#"{{"type":"hello","proof":"{}"}}"#, "P".repeat(43));
        self.announce_text(hello.len());
        self.0.write_all(hello.as_bytes()).expect("sends the hello");
    }

    /// Whether the server took it, as far as the socket can tell.
    fn send_text(&mut self, text: &[u8]) -> bool {
        self.announce_text(text.len());
        self.0.write_all(text).is_ok()
    }

    /// The code the server ends the connection with, if that is the first
    /// thing it says.
    fn close_code(&mut self) -> Option<u16> {
        const FINAL_CLOSE: u8 = 0x88;
        let mut start = [0; 4];
        self.0.read_exact(&mut start).ok()?;
        let [kind, _length, high, low] = start;
        (kind == FINAL_CLOSE).then_some(u16::from_be_bytes([high, low]))
    }

    /// Whether the server ends the connection before patience runs out.
    fn is_dropped(&mut self) -> bool {
        let mut rest = Vec::new();
        match self.0.read_to_end(&mut rest) {
            Ok(_) => true,
            Err(err) => err.kind() == ErrorKind::ConnectionReset,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_an_oversized_frame_before_its_content_arrives() {
    let server = serve(RoomsPerNetwork::MIN, DataBudget::Unlimited).await;
    let mut client = RawClient::connect(server, ROOM);
    client.announce_text(MAX_MESSAGE_BYTES + 1);
    assert!(client.is_dropped());
}

#[tokio::test(flavor = "multi_thread")]
async fn ends_a_connection_that_uploads_on_during_a_hold_off() {
    const FAR_TOO_MANY: usize = 100;
    let budget = DataBudget::per_hour(Volume::mebibytes(1)).expect("a limited budget");
    let server = serve(RoomsPerNetwork::MIN, budget).await;
    // Alone in its room, so nothing it sends goes anywhere.
    let mut client = RawClient::connect(server, ROOM);
    client.introduce();
    let frame = vec![b'A'; MAX_MESSAGE_BYTES];
    let taken = (0..FAR_TOO_MANY)
        .take_while(|_| client.send_text(&frame))
        .count();
    assert!(taken < FAR_TOO_MANY);
    assert!(client.is_dropped());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_at_its_room_limit_opens_no_further_room() {
    const SERVER_BUSY: u16 = 4003;
    let rooms = ["A", "B", "C"].map(|letter| letter.repeat(ID_LEN));
    let server = serve(RoomsPerNetwork::MIN, DataBudget::Unlimited).await;
    let mut clients = rooms.map(|room| {
        let mut client = RawClient::connect(server, &room);
        client.introduce();
        let refused_with = client.close_code();
        (client, refused_with)
    });
    let refused = clients.each_ref().map(|(_, code)| *code);
    assert_eq!(refused, [None, None, Some(SERVER_BUSY)]);
    assert!(clients[2].0.is_dropped());
}
