//! Takes in TCP connections and answers HTTP on them, until they close or
//! become WebSocket sessions.

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::Request;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::{Service, service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::admission::Admission;
use crate::socket::{ArrivalMeter, ClientSocket};
use crate::stats::Counters;

/// Out of file descriptors, most likely; until some are free again, trying
/// at once would only keep the processor busy.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// How long a client may take to send a request, and how long an open socket
/// waits for the next one. Browsers send theirs at once and open a new socket
/// when the old one is gone, while a client that takes its time only holds
/// the socket.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Far more than the headers of any browser or proxy take up.
const MAX_REQUEST_BUFFER_BYTES: usize = 64 * 1024;

/// The client was gone before its connection could be taken in.
fn concerns_one_client(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::ConnectionRefused | ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset
    )
}

pub struct HttpServer {
    listener: TcpListener,
    router: Router,
    admission: Arc<Admission>,
    counters: Arc<Counters>,
}

impl HttpServer {
    pub fn new(
        listener: TcpListener,
        router: Router,
        admission: Arc<Admission>,
        counters: Arc<Counters>,
    ) -> Self {
        Self {
            listener,
            router,
            admission,
            counters,
        }
    }

    /// Runs until the shutdown completes, and then until the requests that
    /// came before it are answered. Sessions are not waited for.
    pub async fn run(self, shutdown: impl Future<Output = ()>) {
        // Every connection holds a receiver for as long as it speaks HTTP.
        let (stop, _) = watch::channel(());
        let mut shutdown = pin!(shutdown);
        loop {
            let (stream, client) = tokio::select! {
                accepted = self.accept() => accepted,
                () = &mut shutdown => break,
            };
            // An answer would take more than the refusal is to save.
            let Some(permit) = self.admission.take_in(client) else {
                self.counters.refused_socket();
                continue;
            };
            let meter = Arc::new(ArrivalMeter::default());
            let socket = ClientSocket::new(stream, Arc::clone(&meter), permit);
            self.answer(socket, client, meter, stop.subscribe());
        }
        drop(self.listener);
        stop.send_replace(());
        stop.closed().await;
    }

    async fn accept(&self) -> (TcpStream, SocketAddr) {
        loop {
            match self.listener.accept().await {
                Ok(accepted) => return accepted,
                Err(err) if concerns_one_client(&err) => {}
                Err(_) => tokio::time::sleep(ACCEPT_RETRY_DELAY).await,
            }
        }
    }

    fn answer(
        &self,
        socket: ClientSocket,
        client: SocketAddr,
        meter: Arc<ArrivalMeter>,
        mut stopping: watch::Receiver<()>,
    ) {
        let router = TowerToHyperService::new(self.router.clone());
        let service = service_fn(move |mut request: Request<Incoming>| {
            let extensions = request.extensions_mut();
            extensions.insert(ConnectInfo(client));
            extensions.insert(Arc::clone(&meter));
            router.call(request)
        });
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(REQUEST_TIMEOUT)
            .max_buf_size(MAX_REQUEST_BUFFER_BYTES)
            .serve_connection(TokioIo::new(socket), service)
            .with_upgrades();
        tokio::spawn(async move {
            let mut connection = pin!(connection);
            let ended = tokio::select! {
                ended = connection.as_mut() => ended,
                _ = stopping.changed() => {
                    connection.as_mut().graceful_shutdown();
                    connection.await
                }
            };
            // Whatever went wrong, it concerned this client only.
            drop(ended);
        });
    }
}

#[cfg(test)]
mod tests;
