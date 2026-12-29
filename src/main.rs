mod admission;
mod assets;
mod client;
mod config;
mod credential;
mod desktop;
mod http_server;
mod info;
mod instance;
mod mdns;
mod occupancy;
mod public_url;
mod queue;
mod relay;
mod socket;
mod stats;
mod traffic;
mod ws;

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;
use axum::middleware;
use axum::routing::get;

use admission::{Admission, OriginPolicy};
use client::AddressSource;
use config::{Config, ConfigError, LanAnnouncement};
use http_server::HttpServer;
use info::{InfoState, VERSION};
use instance::Occupant;
use mdns::Announcement;
use queue::QueueMemory;
use relay::Relay;
use stats::Counters;

#[tokio::main]
async fn main() -> ExitCode {
    let config = match Config::from_env_and_args() {
        Ok(config) => config,
        Err(ConfigError::HelpRequested) => {
            print!("{}", config::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(ConfigError::VersionRequested) => {
            println!("qrclip {VERSION}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("Error: {err}\n\n{}", config::USAGE);
            desktop::pause_before_exit();
            return ExitCode::from(2);
        }
    };

    match run(config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) if err.kind() == ErrorKind::AddrInUse => {
            eprintln!("{err}");
            desktop::pause_before_exit();
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("Error: {err}");
            desktop::pause_before_exit();
            ExitCode::FAILURE
        }
    }
}

async fn run(config: Config) -> std::io::Result<()> {
    let listener = match tokio::net::TcpListener::bind(config.listen).await {
        Ok(listener) => listener,
        Err(err) if err.kind() == ErrorKind::AddrInUse => return port_in_use(&config, err).await,
        Err(err) => return Err(err),
    };
    let port = listener.local_addr()?.port();
    // A configured public address replaces everything the LAN could offer.
    let announcement = match (&config.public_url, config.lan_announcement) {
        (Some(_), _) | (None, LanAnnouncement::Silent) => None,
        (None, LanAnnouncement::Announce) => {
            Announcement::start(config.listen.ip(), port).map(Arc::new)
        }
    };
    print_start_banner(&config, port, announcement.as_deref());
    if config.open_browser {
        desktop::open_browser(&browser_url(&config, port));
    }

    let origin_policy = match &config.public_url {
        Some(url) => OriginPolicy::Only(url.origin()),
        None => OriginPolicy::Any,
    };
    let memory = QueueMemory::new(config.memory_ceiling);
    let endpoint = ws::Endpoint {
        relay: Relay::new(config.room_limit),
        admission: Admission::new(
            origin_policy,
            config.address_source,
            config.rooms_per_network,
            config.data_budget,
            Arc::clone(&memory),
        ),
        counters: Counters::new(),
    };
    if let Some(interval) = config.stats {
        tokio::spawn(stats::report(
            interval,
            Arc::clone(&endpoint.counters),
            Arc::clone(&endpoint.relay),
            Arc::clone(&endpoint.admission),
            memory,
        ));
    }
    let admission = Arc::clone(&endpoint.admission);
    let counters = Arc::clone(&endpoint.counters);
    let info_state = Arc::new(InfoState {
        public_url: config.public_url,
        port,
        announcement: announcement.clone(),
    });

    let app = Router::new()
        .route("/", get(assets::pc_page))
        .route("/s", get(assets::phone_page))
        .route("/assets/{*name}", get(assets::file))
        .route("/api/info", get(info::handler).with_state(info_state))
        .route("/ws/{room}", get(ws::handler).with_state(endpoint))
        .layer(middleware::from_fn(assets::security_headers));

    HttpServer::new(listener, app, admission, counters)
        .run(shutdown_signal())
        .await;
    // Open connections may still hold the page state, so the announcement is
    // stopped through its own handle instead of waiting for them.
    if let Some(announcement) = announcement {
        announcement.stop();
    }
    Ok(())
}

/// If the same version already runs on the port, just open its page, so a
/// double-click always means "open qrclip". Another version or a foreign
/// program is an error the user has to see.
async fn port_in_use(config: &Config, err: std::io::Error) -> std::io::Result<()> {
    let port = config.listen.port();
    let message = match instance::probe(config.listen).await {
        Occupant::Qrclip(Some(version)) if version == VERSION => {
            let url = browser_url(config, port);
            println!("qrclip {VERSION} is already running: {url}");
            if config.open_browser {
                desktop::open_browser(&url);
            }
            return Ok(());
        }
        Occupant::Qrclip(version) => {
            let running =
                version.map_or_else(|| "an older version".to_owned(), |v| format!("version {v}"));
            format!(
                "qrclip ({running}) is still running on port {port}, this file is version {VERSION}.\n\
                 Please stop the old instance first (close its window)."
            )
        }
        Occupant::Unknown => format!(
            "Port {port} is already used by another program ({err}).\n\
             Choose another port, e.g.: qrclip --listen 0.0.0.0:8081"
        ),
    };
    Err(std::io::Error::new(ErrorKind::AddrInUse, message))
}

/// If the server listens on all addresses or only locally, localhost is the
/// safest choice; the page then offers the LAN addresses for the QR code itself.
fn browser_url(config: &Config, port: u16) -> String {
    if let Some(url) = &config.public_url {
        return url.to_string();
    }
    let ip = config.listen.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        format!("http://localhost:{port}")
    } else {
        format!("http://{}", SocketAddr::new(ip, port))
    }
}

fn print_start_banner(config: &Config, port: u16, announcement: Option<&Announcement>) {
    println!("qrclip {VERSION} listening on {}", config.listen);
    match &config.public_url {
        Some(url) => {
            println!("  Public address: {url}");
            if url.is_https() && config.address_source == AddressSource::Socket {
                println!(
                    "  Warning: the proxy in front of this server makes all clients look like\n  \
                     one address, so they share the limits of one client. Let the proxy set\n  \
                     X-Forwarded-For and start qrclip with --trust-proxy."
                );
            }
        }
        None => {
            println!("  Open in a browser on this PC:");
            println!("    http://localhost:{port}");
            for addr in info::lan_addresses() {
                println!("    http://{}:{port}  ({})", addr.ip, addr.interface);
            }
            if let Some(announcement) = announcement {
                println!("    {}  (mDNS name)", announcement.name().http_url(port));
            }
        }
    }
    println!("Close this window or press Ctrl+C to quit");
}

async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("Could not register the signal handler: {err}");
        std::future::pending::<()>().await;
    }
    println!("qrclip is shutting down");
}
