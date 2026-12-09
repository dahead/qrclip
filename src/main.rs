mod assets;
mod config;
mod desktop;
mod info;
mod instance;
mod relay;
mod ws;

use std::io::ErrorKind;
use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;
use axum::middleware;
use axum::routing::get;

use config::{Config, ConfigError};
use info::{InfoState, VERSION};
use instance::Occupant;
use relay::Relay;

#[tokio::main]
async fn main() -> ExitCode {
    let config = match Config::from_env_and_args() {
        Ok(config) => config,
        Err(ConfigError::HelpRequested) => {
            print!("{}", config::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("Fehler: {err}\n\n{}", config::USAGE);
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
            eprintln!("Fehler: {err}");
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
    print_start_banner(&config, port);
    if config.open_browser {
        desktop::open_browser(&browser_url(&config, port));
    }

    let info_state = Arc::new(InfoState {
        public_url: config.public_url,
        port,
    });

    let app = Router::new()
        .route("/", get(assets::pc_page))
        .route("/s", get(assets::phone_page))
        .route("/assets/{*name}", get(assets::file))
        .route("/api/info", get(info::handler).with_state(info_state))
        .route("/ws/{room}", get(ws::handler).with_state(Relay::new()))
        .layer(middleware::from_fn(assets::security_headers));

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
}

/// Laeuft auf dem Port schon dieselbe Version, wird nur deren Seite geoeffnet:
/// so bedeutet ein Doppelklick immer "qrclip oeffnen". Eine andere Version oder
/// ein fremdes Programm ist dagegen ein Fehler, den man sehen muss.
async fn port_in_use(config: &Config, err: std::io::Error) -> std::io::Result<()> {
    let port = config.listen.port();
    let message = match instance::probe(config.listen).await {
        Occupant::Qrclip(Some(version)) if version == VERSION => {
            let url = browser_url(config, port);
            println!("qrclip {VERSION} laeuft bereits: {url}");
            if config.open_browser {
                desktop::open_browser(&url);
            }
            return Ok(());
        }
        Occupant::Qrclip(version) => {
            let running = version.map_or_else(
                || "eine aeltere Version".to_owned(),
                |v| format!("Version {v}"),
            );
            format!(
                "Auf Port {port} laeuft noch qrclip ({running}), diese Datei ist Version {VERSION}.\n\
                 Bitte zuerst die alte Instanz beenden (ihr Fenster schliessen)."
            )
        }
        Occupant::Unknown => format!(
            "Port {port} ist schon von einem anderen Programm belegt ({err}).\n\
             Anderen Port waehlen, z. B.: qrclip --listen 0.0.0.0:8081"
        ),
    };
    Err(std::io::Error::new(ErrorKind::AddrInUse, message))
}

/// Lauscht der Server auf allen Adressen oder nur lokal, ist localhost der
/// sicherste Weg; die Seite bietet dann selbst die LAN-Adressen fuer den QR-Code an.
fn browser_url(config: &Config, port: u16) -> String {
    if let Some(url) = &config.public_url {
        return url.clone();
    }
    let ip = config.listen.ip();
    if ip.is_unspecified() || ip.is_loopback() {
        format!("http://localhost:{port}")
    } else {
        format!("http://{}", std::net::SocketAddr::new(ip, port))
    }
}

fn print_start_banner(config: &Config, port: u16) {
    println!("qrclip {VERSION} laeuft auf {}", config.listen);
    match &config.public_url {
        Some(url) => println!("  Oeffentliche Adresse: {url}"),
        None => {
            println!("  Am PC im Browser oeffnen:");
            println!("    http://localhost:{port}");
            for addr in info::lan_addresses() {
                println!("    http://{}:{port}  ({})", addr.ip, addr.interface);
            }
        }
    }
    println!("Zum Beenden dieses Fenster schliessen oder Strg+C druecken");
}

async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("Signal-Handler konnte nicht registriert werden: {err}");
        std::future::pending::<()>().await;
    }
    println!("qrclip wird beendet");
}
