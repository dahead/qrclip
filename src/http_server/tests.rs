//! Clients that only hold their sockets. The clock is paused: it jumps to
//! the next timer as soon as everybody waits, so no test takes real time.

use axum::routing::get;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, sleep, timeout};

use super::*;
use crate::admission::OriginPolicy;
use crate::client::AddressSource;
use crate::occupancy::MAX_SOCKETS_PER_NETWORK;
use crate::queue::{MemoryCeiling, QueueMemory};
use crate::relay::RoomLimit;
use crate::traffic::DataBudget;

const REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: test\r\n\r\n";
const PAGE: &str = "the page";
/// Longer than any client may keep its socket without a request.
const PATIENCE: Duration = Duration::from_secs(60);

async fn serve(address_source: AddressSource) -> SocketAddr {
    let admission = Admission::new(
        OriginPolicy::Any,
        address_source,
        RoomLimit::default().per_network(),
        DataBudget::Unlimited,
        QueueMemory::new(MemoryCeiling::default()),
    );
    let router = Router::new().route("/", get(|| async { PAGE }));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("free port");
    let address = listener.local_addr().expect("bound");
    let server = HttpServer::new(listener, router, admission, Counters::new());
    tokio::spawn(server.run(std::future::pending()));
    address
}

async fn connect(server: SocketAddr) -> TcpStream {
    TcpStream::connect(server).await.expect("connects")
}

/// Whether the server closes the socket without another word.
async fn is_closed(socket: &mut TcpStream) -> bool {
    match timeout(PATIENCE, socket.read(&mut [0])).await {
        Ok(Ok(read)) => read == 0,
        Ok(Err(err)) => err.kind() == ErrorKind::ConnectionReset,
        Err(_) => false,
    }
}

/// Whether the server answers a request on this socket.
async fn is_served(socket: &mut TcpStream) -> bool {
    if socket.write_all(REQUEST).await.is_err() {
        return false;
    }
    let mut answer = Vec::new();
    while !answer.ends_with(PAGE.as_bytes()) {
        match socket.read_buf(&mut answer).await {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
    }
    answer.starts_with(b"HTTP/1.1 200")
}

#[tokio::test(start_paused = true)]
async fn closes_a_socket_that_stays_silent() {
    let mut socket = connect(serve(AddressSource::Socket).await).await;
    let opened = Instant::now();
    assert!(is_closed(&mut socket).await);
    assert!(opened.elapsed() < REQUEST_TIMEOUT * 2);
}

#[tokio::test(start_paused = true)]
async fn closes_a_socket_whose_request_trickles_in() {
    let mut socket = connect(serve(AddressSource::Socket).await).await;
    let opened = Instant::now();
    let _ = socket.write_all(b"GET / HTTP/1.1\r\nHost: ").await;
    while opened.elapsed() < PATIENCE && socket.write_all(b"x").await.is_ok() {
        sleep(Duration::from_secs(1)).await;
    }
    assert!(opened.elapsed() < REQUEST_TIMEOUT * 2);
}

#[tokio::test(start_paused = true)]
async fn closes_a_socket_that_waits_too_long_for_its_next_request() {
    let mut socket = connect(serve(AddressSource::Socket).await).await;
    assert!(is_served(&mut socket).await);
    sleep(REQUEST_TIMEOUT / 2).await;
    assert!(is_served(&mut socket).await);
    let answered = Instant::now();
    assert!(is_closed(&mut socket).await);
    assert!(answered.elapsed() < REQUEST_TIMEOUT * 2);
}

#[tokio::test(start_paused = true)]
async fn closes_the_sockets_one_client_has_too_many() {
    let server = serve(AddressSource::Socket).await;
    let mut held = Vec::new();
    for _ in 0..MAX_SOCKETS_PER_NETWORK {
        held.push(connect(server).await);
    }
    let last = held.last_mut().expect("a socket");
    assert!(is_served(last).await);
    let before = Instant::now();
    assert!(is_closed(&mut connect(server).await).await);
    assert!(before.elapsed() < REQUEST_TIMEOUT / 2);

    held.clear();
    // The server learns of the closed sockets in its own time.
    sleep(Duration::from_secs(1)).await;
    assert!(is_served(&mut connect(server).await).await);
}

#[tokio::test(start_paused = true)]
async fn does_not_count_the_sockets_of_a_proxy() {
    let server = serve(AddressSource::ProxyHeader).await;
    let mut held = Vec::new();
    for _ in 0..=MAX_SOCKETS_PER_NETWORK {
        held.push(connect(server).await);
    }
    let last = held.last_mut().expect("a socket");
    assert!(is_served(last).await);
}
