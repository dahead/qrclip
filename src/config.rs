use std::fmt;
use std::net::SocketAddr;

use crate::client::AddressSource;
use crate::occupancy::RoomsPerNetwork;
use crate::public_url::{InvalidPublicUrl, PublicUrl};
use crate::queue::MemoryCeiling;
use crate::relay::RoomLimit;
use crate::stats::StatsInterval;
use crate::traffic::{DataBudget, Volume};

const DEFAULT_LISTEN: &str = "0.0.0.0:8080";

pub const USAGE: &str = "\
qrclip - send text and files from a smartphone to a PC via QR code pairing

Usage:
  qrclip [--listen ADDRESS:PORT] [--public-url URL] [--trust-proxy]
         [--data-budget MIB] [--queue-memory MIB] [--max-rooms N]
         [--max-rooms-per-address N] [--stats MINUTES]
         [--no-mdns] [--browser | --no-browser]

Options:
  --listen ADDRESS:PORT   Address the server listens on (default: 0.0.0.0:8080)
                          Environment variable: QRCLIP_LISTEN
  --public-url URL        Address put into the QR code, e.g. https://qr.example.org
                          (needed behind a reverse proxy; if omitted it is taken
                          from the browser or the network addresses)
                          Environment variable: QRCLIP_PUBLIC_URL
  --trust-proxy           Take the client address for the connection limits from
                          the X-Forwarded-For header. Only behind a reverse proxy
                          that sets it and that every request passes.
                          Environment variable: QRCLIP_TRUST_PROXY=1
  --data-budget MIB       Data each client address may send at once and again
                          over every hour, in MiB; beyond it transfers continue
                          only as fast as it refills (default: unlimited)
                          Environment variable: QRCLIP_DATA_BUDGET
  --queue-memory MIB      Memory for frames waiting for slow devices, all rooms
                          together, at least 16; beyond it frames are dropped
                          and sent again by the pages (default: 256)
                          Environment variable: QRCLIP_QUEUE_MEMORY
  --max-rooms N           Pairings the server holds at once (default: 10000)
                          Environment variable: QRCLIP_MAX_ROOMS
  --max-rooms-per-address N
                          Pairings each client address may hold open at once,
                          at least 2 (default: a fiftieth of --max-rooms)
                          Environment variable: QRCLIP_MAX_ROOMS_PER_ADDRESS
  --stats MINUTES         Print load figures at this interval (default: never)
                          Environment variable: QRCLIP_STATS
  --no-mdns               Do not announce the server in the LAN as qrclip.local
  --browser, --no-browser Open the PC page in the browser on startup or not
                          (default: yes on Windows, no elsewhere)
  -V, --version           Show the version
  -h, --help              Show this help
";

/// Whether the server makes itself known in the LAN under its mDNS name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanAnnouncement {
    Announce,
    Silent,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub public_url: Option<PublicUrl>,
    pub address_source: AddressSource,
    pub data_budget: DataBudget,
    pub memory_ceiling: MemoryCeiling,
    pub room_limit: RoomLimit,
    pub rooms_per_network: RoomsPerNetwork,
    pub stats: Option<StatsInterval>,
    pub lan_announcement: LanAnnouncement,
    pub open_browser: bool,
}

#[derive(Debug)]
pub enum ConfigError {
    HelpRequested,
    VersionRequested,
    MissingValue(String),
    UnknownArgument(String),
    InvalidListen(String),
    InvalidPublicUrl(String),
    InvalidTrustProxy(String),
    InvalidAmount { option: &'static str, value: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HelpRequested => write!(f, "help requested"),
            Self::VersionRequested => write!(f, "version requested"),
            Self::MissingValue(arg) => write!(f, "{arg} expects a value"),
            Self::UnknownArgument(arg) => write!(f, "unknown argument: {arg}"),
            Self::InvalidListen(v) => write!(f, "invalid listen address: {v}"),
            Self::InvalidPublicUrl(v) => {
                write!(f, "invalid public URL (expected http:// or https://): {v}")
            }
            Self::InvalidAmount { option, value } => {
                write!(f, "{option} does not accept this amount: {value}")
            }
            Self::InvalidTrustProxy(v) => {
                write!(f, "invalid QRCLIP_TRUST_PROXY (expected 1 or 0): {v}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Command line beats environment variables, which beat the defaults.
    pub fn from_env_and_args() -> Result<Self, ConfigError> {
        let mut listen = std::env::var("QRCLIP_LISTEN").ok();
        let mut public_url = std::env::var("QRCLIP_PUBLIC_URL").ok();
        let mut data_budget = std::env::var("QRCLIP_DATA_BUDGET").ok();
        let mut queue_memory = std::env::var("QRCLIP_QUEUE_MEMORY").ok();
        let mut max_rooms = std::env::var("QRCLIP_MAX_ROOMS").ok();
        let mut rooms_per_address = std::env::var("QRCLIP_MAX_ROOMS_PER_ADDRESS").ok();
        let mut stats = std::env::var("QRCLIP_STATS").ok();
        let mut address_source = match std::env::var("QRCLIP_TRUST_PROXY") {
            Ok(value) => address_source_from_env(value)?,
            Err(_) => AddressSource::Socket,
        };

        // On Windows qrclip is usually started by double-click, with no terminal to read.
        let mut open_browser = cfg!(windows);
        let mut lan_announcement = LanAnnouncement::Announce;

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => return Err(ConfigError::HelpRequested),
                "-V" | "--version" => return Err(ConfigError::VersionRequested),
                "--listen" => listen = Some(args.next().ok_or(ConfigError::MissingValue(arg))?),
                "--public-url" => {
                    public_url = Some(args.next().ok_or(ConfigError::MissingValue(arg))?);
                }
                "--trust-proxy" => address_source = AddressSource::ProxyHeader,
                "--data-budget" => {
                    data_budget = Some(args.next().ok_or(ConfigError::MissingValue(arg))?);
                }
                "--queue-memory" => {
                    queue_memory = Some(args.next().ok_or(ConfigError::MissingValue(arg))?);
                }
                "--max-rooms" => {
                    max_rooms = Some(args.next().ok_or(ConfigError::MissingValue(arg))?);
                }
                "--max-rooms-per-address" => {
                    rooms_per_address = Some(args.next().ok_or(ConfigError::MissingValue(arg))?);
                }
                "--stats" => stats = Some(args.next().ok_or(ConfigError::MissingValue(arg))?),
                "--no-mdns" => lan_announcement = LanAnnouncement::Silent,
                "--browser" => open_browser = true,
                "--no-browser" => open_browser = false,
                _ => return Err(ConfigError::UnknownArgument(arg)),
            }
        }

        let listen_raw = listen.unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
        let listen = listen_raw
            .parse()
            .map_err(|_| ConfigError::InvalidListen(listen_raw))?;
        let public_url = public_url
            .filter(|u| !u.trim().is_empty())
            .map(|u| PublicUrl::parse(&u))
            .transpose()
            .map_err(|InvalidPublicUrl(raw)| ConfigError::InvalidPublicUrl(raw))?;

        let data_budget = amount("--data-budget", data_budget, |mib| {
            DataBudget::per_hour(Volume::mebibytes(mib))
        })?
        .unwrap_or_default();
        let memory_ceiling =
            amount("--queue-memory", queue_memory, MemoryCeiling::mebibytes)?.unwrap_or_default();
        let room_limit = amount("--max-rooms", max_rooms, |rooms| {
            RoomLimit::new(usize::try_from(rooms).ok()?)
        })?
        .unwrap_or_default();
        let rooms_per_network = amount("--max-rooms-per-address", rooms_per_address, |rooms| {
            RoomsPerNetwork::new(usize::try_from(rooms).ok()?)
        })?
        .unwrap_or_else(|| room_limit.per_network());
        let stats = amount("--stats", stats, StatsInterval::minutes)?;

        Ok(Self {
            listen,
            public_url,
            address_source,
            data_budget,
            memory_ceiling,
            room_limit,
            rooms_per_network,
            stats,
            lan_announcement,
            open_browser,
        })
    }
}

/// An option that was not given stays absent; one that was given must be valid.
fn amount<T>(
    option: &'static str,
    raw: Option<String>,
    build: impl Fn(u64) -> Option<T>,
) -> Result<Option<T>, ConfigError> {
    let Some(value) = raw.filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    match value.trim().parse().ok().and_then(build) {
        Some(built) => Ok(Some(built)),
        None => Err(ConfigError::InvalidAmount { option, value }),
    }
}

fn address_source_from_env(value: String) -> Result<AddressSource, ConfigError> {
    match value.trim() {
        "1" => Ok(AddressSource::ProxyHeader),
        "" | "0" => Ok(AddressSource::Socket),
        _ => Err(ConfigError::InvalidTrustProxy(value)),
    }
}
