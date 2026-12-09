use std::fmt;
use std::net::SocketAddr;

const DEFAULT_LISTEN: &str = "0.0.0.0:8080";

pub const USAGE: &str = "\
qrclip - Text per QR-Code-Kopplung vom Smartphone an den PC senden

Aufruf:
  qrclip [--listen ADRESSE:PORT] [--public-url URL] [--browser | --no-browser]

Optionen:
  --listen ADRESSE:PORT   Adresse, auf der der Server lauscht (Standard: 0.0.0.0:8080)
                          Umgebungsvariable: QRCLIP_LISTEN
  --public-url URL        Adresse, die im QR-Code steht, z. B. https://qr.example.org
                          (noetig hinter Reverse-Proxy; ohne Angabe wird sie aus
                          dem Browser bzw. den Netzwerkadressen ermittelt)
                          Umgebungsvariable: QRCLIP_PUBLIC_URL
  --browser, --no-browser PC-Seite beim Start im Browser oeffnen oder nicht
                          (Standard: unter Windows ja, sonst nein)
  -h, --help              Diese Hilfe anzeigen
";

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub public_url: Option<String>,
    pub open_browser: bool,
}

#[derive(Debug)]
pub enum ConfigError {
    HelpRequested,
    MissingValue(String),
    UnknownArgument(String),
    InvalidListen(String),
    InvalidPublicUrl(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HelpRequested => write!(f, "Hilfe angefordert"),
            Self::MissingValue(arg) => write!(f, "{arg} erwartet einen Wert"),
            Self::UnknownArgument(arg) => write!(f, "Unbekanntes Argument: {arg}"),
            Self::InvalidListen(v) => write!(f, "Ungueltige Listen-Adresse: {v}"),
            Self::InvalidPublicUrl(v) => {
                write!(
                    f,
                    "Ungueltige Public-URL (http:// oder https:// erwartet): {v}"
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Kommandozeile hat Vorrang vor Umgebungsvariablen, diese vor den Standardwerten.
    pub fn from_env_and_args() -> Result<Self, ConfigError> {
        let mut listen = std::env::var("QRCLIP_LISTEN").ok();
        let mut public_url = std::env::var("QRCLIP_PUBLIC_URL").ok();

        // Unter Windows wird qrclip meist per Doppelklick gestartet, ohne Terminal davor.
        let mut open_browser = cfg!(windows);

        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-h" | "--help" => return Err(ConfigError::HelpRequested),
                "--listen" => listen = Some(args.next().ok_or(ConfigError::MissingValue(arg))?),
                "--public-url" => {
                    public_url = Some(args.next().ok_or(ConfigError::MissingValue(arg))?);
                }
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
