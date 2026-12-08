mod assets;
mod config;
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
            return ExitCode::from(2);
        }
    };

    match run(config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Fehler: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(config: Config) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    let port = listener.local_addr()?.port();
    print_start_banner(&config, port);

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

fn print_start_banner(config: &Config, port: u16) {
    println!("qrclip laeuft auf {}", config.listen);
    match &config.public_url {
        Some(url) => println!("  Oeffentliche Adresse: {url}"),
        None => {
            println!("  Am PC im Browser oeffnen:");
            println!("    http://localhost:{port}");
            for ip in info::lan_ipv4_addresses() {
                println!("    http://{ip}:{port}");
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
