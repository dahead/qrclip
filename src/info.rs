//! Liefert der PC-Seite die Adresse, die im QR-Code stehen soll. Noetig, weil
//! ein am Server-Rechner geoeffnetes `http://localhost` vom Smartphone aus
//! nicht erreichbar ist.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

/// Steht auf der PC-Seite und hilft einem zweiten Start, eine alte Instanz zu erkennen.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize)]
pub struct ServerInfo {
    /// Fest konfigurierte Adresse (z. B. hinter Reverse-Proxy); hat Vorrang.
    pub public_url: Option<String>,
    /// Moegliche Adressen im lokalen Netz, wahrscheinlichste zuerst.
    pub lan: Vec<LanEntry>,
    pub version: &'static str,
}

#[derive(Serialize)]
pub struct LanEntry {
    pub url: String,
    /// Name der Netzwerkkarte, damit man in der Auswahl WLAN und VPN unterscheiden kann.
    pub interface: String,
}

pub struct InfoState {
    pub public_url: Option<String>,
    pub port: u16,
}

pub struct LanAddress {
    pub ip: Ipv4Addr,
    pub interface: String,
}

pub async fn handler(State(state): State<Arc<InfoState>>) -> Json<ServerInfo> {
    let lan = if state.public_url.is_some() {
        Vec::new()
    } else {
        lan_addresses()
            .into_iter()
            .map(|addr| LanEntry {
                url: format!("http://{}:{}", addr.ip, state.port),
                interface: addr.interface,
            })
            .collect()
    };
    Json(ServerInfo {
        public_url: state.public_url.clone(),
        lan,
        version: VERSION,
    })
}

/// IPv4 reicht: Smartphones im WLAN erreichen den Server praktisch immer darueber,
/// und IPv6-Adressen sind im QR-Code unhandlich.
pub fn lan_addresses() -> Vec<LanAddress> {
    let all = local_ip_address::list_afinet_netifas().unwrap_or_default();
    rank_addresses(all)
}

fn rank_addresses(all: Vec<(String, IpAddr)>) -> Vec<LanAddress> {
    let mut list: Vec<LanAddress> = all
        .into_iter()
        .filter_map(|(interface, ip)| match ip {
            IpAddr::V4(ip) if reachable_candidate(ip) => Some(LanAddress { ip, interface }),
            _ => None,
        })
        .collect();
    list.sort_by_key(|a| a.ip);
    list.dedup_by_key(|a| a.ip);
    // Stabil sortiert: innerhalb eines Rangs bleibt die Reihenfolge nach Adresse.
    list.sort_by_key(|a| rank(&a.interface, a.ip));
    list
}

/// Link-lokale Adressen (169.254.x.x) vergibt das System selbst, wenn kein
/// DHCP antwortet; ueber sie ist der PC vom Smartphone aus nie erreichbar.
fn reachable_candidate(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast())
}

/// Namensbestandteile von VPN- und virtuellen Netzwerkkarten. Ein Smartphone im
/// WLAN erreicht den PC darueber praktisch nie, also kommen sie ans Ende.
const VIRTUAL_HINTS: &[&str] = &[
    "vpn",
    "tun",
    "tap",
    "wg",
    "wireguard",
    "wintun",
    "anyconnect",
    "cisco",
    "forti",
    "globalprotect",
    "pangp",
    "juniper",
    "pulse",
    "zscaler",
    "tailscale",
    "zerotier",
    "nordlynx",
    "mullvad",
    "proton",
    "ppp",
    "ipsec",
    "vethernet",
    "hyper-v",
    "wsl",
    "virtualbox",
    "vbox",
    "vmware",
    "vmnet",
    "docker",
    "virbr",
    "lxcbr",
    "lxdbr",
    "br-",
    "veth",
    "bridge",
];

fn looks_virtual(interface: &str) -> bool {
    let name = interface.to_ascii_lowercase();
    VIRTUAL_HINTS.iter().any(|hint| name.contains(hint))
}

/// Kleiner ist wahrscheinlicher. Heim- und Buero-WLANs nutzen meist 192.168.x,
/// 10.x ist dagegen oft ein VPN oder Firmennetz. 100.64.0.0/10 (CGNAT) nutzen
/// z. B. Tailscale-Tunnel.
fn rank(interface: &str, ip: Ipv4Addr) -> u8 {
    let [a, b, ..] = ip.octets();
    if looks_virtual(interface) || (a == 100 && (64..128).contains(&b)) {
        return 3;
    }
    match (a, b) {
        (192, 168) => 0,
        (172, 16..=31) | (10, _) => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranked(input: &[(&str, &str)]) -> Vec<String> {
        let all = input
            .iter()
            .map(|(name, ip)| ((*name).to_owned(), ip.parse().unwrap()))
            .collect();
        rank_addresses(all)
            .into_iter()
            .map(|a| a.ip.to_string())
            .collect()
    }

    #[test]
    fn prefers_home_lan_over_vpn_and_drops_link_local() {
        let order = ranked(&[
            ("Ethernet 3", "10.194.254.15"),
            ("LAN-Verbindung", "169.254.102.135"),
            ("WLAN", "192.168.110.149"),
            ("vEthernet (WSL)", "192.168.122.160"),
            ("Loopback", "127.0.0.1"),
        ]);
        assert_eq!(
            order,
            ["192.168.110.149", "10.194.254.15", "192.168.122.160"]
        );
    }

    #[test]
    fn virtual_interfaces_and_cgnat_come_last() {
        let order = ranked(&[
            ("tailscale0", "100.101.1.2"),
            ("Cisco AnyConnect", "192.168.5.5"),
            ("eth0", "172.20.0.4"),
            ("eth1", "100.70.0.1"),
        ]);
        assert_eq!(
            order,
            ["172.20.0.4", "100.70.0.1", "100.101.1.2", "192.168.5.5"]
        );
    }

    #[test]
    fn duplicate_addresses_appear_once() {
        let order = ranked(&[("wlan0", "192.168.1.2"), ("wlan0", "192.168.1.2")]);
        assert_eq!(order, ["192.168.1.2"]);
    }
}
