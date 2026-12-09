mod assets;
mod config;
mod desktop;
mod info;
mod relay;
mod ws;

use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;
use axum::middleware;
use axum::routing::get;

use config::{Config, ConfigError};
use info::InfoState;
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
        Err(err) => {
            eprintln!("Fehler: {err}");
            desktop::pause_before_exit();
            ExitCode::FAILURE
        }
    }
}

async fn run(config: Config) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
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
    println!("qrclip laeuft auf {}", config.listen);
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
    println!("Beenden mit Strg+C");
}

async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("Signal-Handler konnte nicht registriert werden: {err}");
        std::future::pending::<()>().await;
    }
    println!("qrclip wird beendet");
}
