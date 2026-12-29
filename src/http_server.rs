//! Takes in TCP connections and answers HTTP on them, until they close or
//! become WebSocket sessions.

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::pin::pin;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::Request;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::{Service, service_fn};
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// Out of file descriptors, most likely; until some are free again, trying
/// at once would only keep the processor busy.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_secs(1);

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
}

impl HttpServer {
    pub fn new(listener: TcpListener, router: Router) -> Self {
        Self { listener, router }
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
            self.answer(stream, client, stop.subscribe());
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

    fn answer(&self, stream: TcpStream, client: SocketAddr, mut stopping: watch::Receiver<()>) {
        let router = TowerToHyperService::new(self.router.clone());
        let service = service_fn(move |mut request: Request<Incoming>| {
            request.extensions_mut().insert(ConnectInfo(client));
            router.call(request)
        });
        let connection = http1::Builder::new()
            .serve_connection(TokioIo::new(stream), service)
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
