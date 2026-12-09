use std::fmt;
use std::net::SocketAddr;

const DEFAULT_LISTEN: &str = "0.0.0.0:8080";

pub const USAGE: &str = "\
qrclip - send text and files from a smartphone to a PC via QR code pairing

Usage:
  qrclip [--listen ADDRESS:PORT] [--public-url URL] [--no-mdns]
         [--browser | --no-browser]

Options:
  --listen ADDRESS:PORT   Address the server listens on (default: 0.0.0.0:8080)
                          Environment variable: QRCLIP_LISTEN
  --public-url URL        Address put into the QR code, e.g. https://qr.example.org
                          (needed behind a reverse proxy; if omitted it is taken
                          from the browser or the network addresses)
                          Environment variable: QRCLIP_PUBLIC_URL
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
    pub public_url: Option<String>,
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
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Command line beats environment variables, which beat the defaults.
    pub fn from_env_and_args() -> Result<Self, ConfigError> {
        let mut listen = std::env::var("QRCLIP_LISTEN").ok();
        let mut public_url = std::env::var("QRCLIP_PUBLIC_URL").ok();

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
            .map(normalize_public_url)
            .transpose()?;

        Ok(Self {
            listen,
            public_url,
            lan_announcement,
            open_browser,
        })
    }
}

fn normalize_public_url(url: String) -> Result<String, ConfigError> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        Ok(trimmed.to_owned())
    } else {
        Err(ConfigError::InvalidPublicUrl(url))
    }
}
