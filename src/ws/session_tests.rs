//! Whole sessions over a real socket, with frames no page would send.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};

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

const UNFINISHED_TEXT: u8 = 0x01;
const CONTINUED: u8 = 0x00;
const FINISHED: u8 = 0x80;
const NO_MASK: [u8; 4] = [0; 4];

fn short_frame(start: u8, content: &[u8]) -> Vec<u8> {
    const MASKED: u8 = 0x80;
    let mut frame = vec![start, MASKED | content.len() as u8];
    frame.extend(NO_MASK);
    frame.extend(content);
    frame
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
        let mut header = vec![FINAL_TEXT, MASKED_LONG_LENGTH];
        header.extend((length as u64).to_be_bytes());
        header.extend(NO_MASK);
        // Fails once the server has ended the connection.
        let _ = self.0.write_all(&header);
    }

    /// One frame of up to 125 bytes.
    fn send_frame(&mut self, start: u8, content: &[u8]) {
        self.0
            .write_all(&short_frame(start, content))
            .expect("sends the frame");
    }

    /// A message in frames of 512 bytes, far shorter than any browser's.
    fn send_in_small_frames(&mut self, text: &[u8]) {
        const FRAME_LENGTH: usize = 512;
        const MASKED_MEDIUM_LENGTH: u8 = 0xfe;
        let mut message = Vec::new();
        for (i, content) in text.chunks(FRAME_LENGTH).enumerate() {
            message.push(if i == 0 { UNFINISHED_TEXT } else { CONTINUED });
            message.push(MASKED_MEDIUM_LENGTH);
            message.extend((content.len() as u16).to_be_bytes());
            message.extend(NO_MASK);
            message.extend(content);
        }
        message.extend(short_frame(FINISHED, b""));
        self.0.write_all(&message).expect("sends the message");
    }

    /// Whether the server says this before patience runs out.
    fn hears(&mut self, expected: &[u8]) -> bool {
        let mut heard = Vec::new();
        let mut byte = [0];
        while !heard.ends_with(expected) {
            match self.0.read(&mut byte) {
                Ok(1) => heard.push(byte[0]),
                _ => return false,
            }
        }
        true
    }

    /// Whether the session goes on: the server answers a ping with its content.
    fn is_alive(&mut self) -> bool {
        const PING: u8 = 0x89;
        const CONTENT: &[u8] = b"still here?";
        self.send_frame(PING, CONTENT);
        self.hears(CONTENT)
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

#[tokio::test(flavor = "multi_thread")]
async fn ends_a_message_of_endless_empty_frames() {
    // More than the socket buffers on both sides take in unread.
    const FAR_TOO_MANY: usize = 32;
    let server = serve(RoomsPerNetwork::MIN, DataBudget::Unlimited).await;
    let empty_frames = short_frame(CONTINUED, b"").repeat(MAX_MESSAGE_BYTES / 6);
    // Neither before the hello nor after it.
    for introduced in [false, true] {
        let mut client = RawClient::connect(server, ROOM);
        if introduced {
            client.introduce();
        }
        client.send_frame(UNFINISHED_TEXT, b"A");
        let taken = (0..FAR_TOO_MANY)
            .take_while(|_| client.0.write_all(&empty_frames).is_ok())
            .count();
        assert!(taken < FAR_TOO_MANY);
        assert!(client.is_dropped());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn takes_long_messages_in_many_frames() {
    let server = serve(RoomsPerNetwork::MIN, DataBudget::Unlimited).await;
    let mut client = RawClient::connect(server, ROOM);
    client.introduce();
    let longest = vec![b'A'; MAX_MESSAGE_BYTES];
    for _ in 0..4 {
        client.send_in_small_frames(&longest);
    }
    assert!(client.is_alive());
}

#[tokio::test(flavor = "multi_thread")]
async fn charges_a_message_that_never_got_complete() {
    let budget = DataBudget::per_hour(Volume::mebibytes(1)).expect("a limited budget");
    let server = serve(RoomsPerNetwork::MIN, budget).await;
    let mut client = RawClient::connect(server, ROOM);
    client.introduce();
    client.announce_text(MAX_MESSAGE_BYTES);
    let most = vec![b'A'; MAX_MESSAGE_BYTES - 1];
    client.0.write_all(&most).expect("sends most of it");
    client.0.shutdown(Shutdown::Write).expect("hangs up");
    assert!(client.is_dropped());

    let mut next = RawClient::connect(server, ROOM);
    next.introduce();
    assert!(next.send_text(b"aGk="));
    assert!(next.hears(b"holdoff"));
}
