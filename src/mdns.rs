//! Announces the server in the LAN under a fixed name, so a QR code built on
//! that name keeps working when the PC gets another IP address.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mdns_sd::{DaemonEvent, IfKind, RRType, ServiceDaemon, ServiceInfo};

const PREFERRED_LABEL: &str = "qrclip";
const DOMAIN: &str = "local";
/// Makes the server show up in network browsers as a web page.
const SERVICE_TYPE: &str = "_http._tcp.local.";
const INSTANCE_NAME: &str = "QR-Clip";
/// Long enough for the goodbye packets, short enough not to delay quitting.
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// A host name in the mDNS domain, e.g. `qrclip.local`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalName {
    label: String,
}

impl LocalName {
    fn preferred() -> Self {
        Self {
            label: PREFERRED_LABEL.to_owned(),
        }
    }

    /// Parses the form used on the wire, e.g. `qrclip-2.local.`.
    fn from_fqdn(fqdn: &str) -> Option<Self> {
        let label = fqdn
            .strip_suffix('.')?
            .strip_suffix(DOMAIN)?
            .strip_suffix('.')?;
        let valid = !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        valid.then(|| Self {
            label: label.to_ascii_lowercase(),
        })
    }

    fn fqdn(&self) -> String {
        format!("{}.{DOMAIN}.", self.label)
    }

    pub fn http_url(&self, port: u16) -> String {
        format!("http://{}.{DOMAIN}:{port}", self.label)
    }
}

/// Which of the host's addresses the name resolves to. It has to match what
/// the server listens on, otherwise the name leads to a closed port.
#[derive(Debug, PartialEq, Eq)]
enum Reach {
    EveryIpv4Address,
    EveryAddress,
    Only(IpAddr),
}

impl Reach {
    /// `None`: a server that listens only on this machine has nothing to announce.
    fn of(listen: IpAddr) -> Option<Self> {
        match listen {
            ip if ip.is_loopback() => None,
            IpAddr::V4(ip) if ip.is_unspecified() => Some(Self::EveryIpv4Address),
            IpAddr::V6(ip) if ip.is_unspecified() => Some(Self::EveryAddress),
            ip => Some(Self::Only(ip)),
        }
    }

    fn excluded_interfaces(&self) -> Vec<IfKind> {
        let loopback = [IfKind::LoopbackV4, IfKind::LoopbackV6];
        match self {
            Self::EveryIpv4Address | Self::Only(IpAddr::V4(_)) => {
                [IfKind::IPv6].into_iter().chain(loopback).collect()
            }
            Self::Only(IpAddr::V6(_)) => [IfKind::IPv4].into_iter().chain(loopback).collect(),
            Self::EveryAddress => loopback.into(),
        }
    }

    fn service(&self, name: &LocalName, port: u16) -> Result<ServiceInfo, mdns_sd::Error> {
        let no_properties: &[(&str, &str)] = &[];
        let service = |addresses: &str| {
            ServiceInfo::new(
                SERVICE_TYPE,
                INSTANCE_NAME,
                &name.fqdn(),
                addresses,
                port,
                no_properties,
            )
        };
        match self {
            Self::Only(ip) => service(&ip.to_string()),
            // Follows the host's addresses, which is the point of the name.
            Self::EveryIpv4Address | Self::EveryAddress => Ok(service("")?.enable_addr_auto()),
        }
    }
}

/// The running announcement. The name can differ from the preferred one: if
/// another machine in the LAN already uses it, a numbered one is taken.
pub struct Announcement {
    daemon: ServiceDaemon,
    name: Arc<Mutex<LocalName>>,
}

impl Announcement {
    /// `None` if the server is not reachable from the LAN or the announcement
    /// cannot be set up; the server then works through its IP addresses alone.
    pub fn start(listen: IpAddr, port: u16) -> Option<Self> {
        let reach = Reach::of(listen)?;
        match Self::announce(&reach, port) {
            Ok(announcement) => Some(announcement),
            Err(err) => {
                eprintln!("Could not announce the server in the LAN (mDNS): {err}");
                None
            }
        }
    }

    fn announce(reach: &Reach, port: u16) -> Result<Self, mdns_sd::Error> {
        let name = LocalName::preferred();
        let daemon = ServiceDaemon::new()?;
        daemon.disable_interface(reach.excluded_interfaces())?;
        let events = daemon.monitor()?;
        daemon.register(reach.service(&name, port)?)?;

        let name = Arc::new(Mutex::new(name));
        let current = Arc::clone(&name);
        // Ends by itself: the channel closes when the daemon shuts down.
        std::thread::spawn(move || {
            for event in events {
                if let Some(renamed) = renamed_host(&event) {
                    *current.lock().unwrap_or_else(PoisonError::into_inner) = renamed;
                }
            }
        });
        Ok(Self { daemon, name })
    }

    pub fn name(&self) -> LocalName {
        self.name
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Tells the LAN that the name is gone, so nobody waits for its cache to expire.
    pub fn stop(&self) {
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_timeout(STOP_TIMEOUT);
        }
    }
}

/// The new host name if the event reports that the host was renamed. Renamed
/// service instances are ignored: only the host name ends up in the QR code.
fn renamed_host(event: &DaemonEvent) -> Option<LocalName> {
    match event {
        DaemonEvent::NameChange(change) if matches!(change.rr_type, RRType::A | RRType::AAAA) => {
            LocalName::from_fqdn(&change.new_name)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_name_gives_the_url_for_the_qr_code() {
        let name = LocalName::preferred();
        assert_eq!(name.fqdn(), "qrclip.local.");
        assert_eq!(name.http_url(8080), "http://qrclip.local:8080");
    }

    #[test]
    fn parses_a_renamed_host() {
        let name = LocalName::from_fqdn("QRClip-2.local.").unwrap();
        assert_eq!(name.http_url(80), "http://qrclip-2.local:80");
    }

    #[test]
    fn rejects_names_that_are_no_plain_local_host() {
        for fqdn in [
            "qrclip.local",
            "qrclip.example.",
            ".local.",
            "a.b.local.",
            "QR-Clip (2).local.",
        ] {
            assert_eq!(LocalName::from_fqdn(fqdn), None, "{fqdn}");
        }
    }

    #[test]
    fn reach_follows_the_listen_address() {
        let reach = |ip: &str| Reach::of(ip.parse().unwrap());
        assert_eq!(reach("127.0.0.1"), None);
        assert_eq!(reach("::1"), None);
        assert_eq!(reach("0.0.0.0"), Some(Reach::EveryIpv4Address));
        assert_eq!(reach("::"), Some(Reach::EveryAddress));
        let lan: IpAddr = "192.168.1.5".parse().unwrap();
        assert_eq!(Reach::of(lan), Some(Reach::Only(lan)));
    }
}
