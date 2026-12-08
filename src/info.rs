//! Liefert der PC-Seite die Adresse, die im QR-Code stehen soll. Noetig, weil
//! ein am Server-Rechner geoeffnetes `http://localhost` vom Smartphone aus
//! nicht erreichbar ist.

use std::net::IpAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

#[derive(Serialize)]
pub struct ServerInfo {
    /// Fest konfigurierte Adresse (z. B. hinter Reverse-Proxy); hat Vorrang.
    pub public_url: Option<String>,
    /// Moegliche Adressen im lokalen Netz, falls keine feste Adresse gesetzt ist.
    pub lan_urls: Vec<String>,
}

pub struct InfoState {
    pub public_url: Option<String>,
    pub port: u16,
}

pub async fn handler(State(state): State<Arc<InfoState>>) -> Json<ServerInfo> {
    let lan_urls = if state.public_url.is_some() {
        Vec::new()
    } else {
        lan_ipv4_addresses()
            .into_iter()
            .map(|ip| format!("http://{ip}:{}", state.port))
            .collect()
    };
    Json(ServerInfo {
        public_url: state.public_url.clone(),
        lan_urls,
    })
}

/// IPv4 reicht: Smartphones im WLAN erreichen den Server praktisch immer darueber,
/// und IPv6-Adressen sind im QR-Code unhandlich.
pub fn lan_ipv4_addresses() -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = local_ip_address::list_afinet_netifas()
        .map(|list| list.into_iter().map(|(_, ip)| ip).collect())
        .unwrap_or_default();
    ips.retain(|ip| ip.is_ipv4() && !ip.is_loopback());
    ips.sort();
    ips.dedup();
    ips
}
