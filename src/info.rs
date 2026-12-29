//! Tells the PC page which address to put into the QR code, because a page
//! opened via `http://localhost` would encode an address the phone cannot reach.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::mdns::Announcement;
use crate::public_url::PublicUrl;

/// Shown on the PC page; also lets a second start recognize an older running instance.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Serialize)]
pub struct ServerInfo {
    /// Configured address (e.g. behind a reverse proxy); takes precedence.
    pub public_url: Option<PublicUrl>,
    /// Most likely first.
    pub lan: Vec<LanEntry>,
    /// Address by mDNS name; unlike the LAN addresses it survives a change of
    /// the PC's IP address, but not every phone and Wi-Fi resolves it.
    pub local_url: Option<String>,
    pub version: &'static str,
}

#[derive(Serialize)]
pub struct LanEntry {
    pub url: String,
    /// Lets the user tell Wi-Fi and VPN apart in the address choice.
    pub interface: String,
}

pub struct InfoState {
    pub public_url: Option<PublicUrl>,
    pub port: u16,
    pub announcement: Option<Arc<Announcement>>,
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
    let local_url = match (&state.public_url, &state.announcement) {
        (None, Some(announcement)) => Some(announcement.name().http_url(state.port)),
        _ => None,
    };
    Json(ServerInfo {
        public_url: state.public_url.clone(),
        lan,
        local_url,
        version: VERSION,
    })
}

/// IPv4 only: phones on Wi-Fi practically always reach the server that way,
/// and IPv6 addresses are unwieldy in a QR code.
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
    // Stable sort: within a rank the addresses stay in numeric order.
    list.sort_by_key(|a| rank(&a.interface, a.ip));
    list
}

/// Link-local addresses (169.254.x.x) are self-assigned when DHCP does not
/// answer; the phone can never reach the PC through them.
fn reachable_candidate(ip: Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast())
}

/// Name fragments of VPN and virtual adapters. A phone on Wi-Fi practically
/// never reaches the PC through them, so they go last.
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

/// Lower is more likely. Home and office Wi-Fi mostly use 192.168.x, while
/// 10.x is often a VPN or corporate network. 100.64.0.0/10 (CGNAT) is used by
/// e.g. Tailscale tunnels.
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
            ("Local Area Connection", "169.254.102.135"),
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
