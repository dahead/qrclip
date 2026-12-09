//! Detects at startup whether a qrclip already runs on the port. On Windows
//! qrclip is started by double-click, and a second double-click should open
//! the running instance instead of failing with "port in use".

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RESPONSE: u64 = 64 * 1024;

pub enum Occupant {
    /// `None` for old versions that do not report their version yet.
    Qrclip(Option<String>),
    Unknown,
}

/// A hand-written HTTP request is enough here and saves an HTTP client dependency.
pub async fn probe(listen: SocketAddr) -> Occupant {
    let target = SocketAddr::new(local_target(listen.ip()), listen.port());
    match tokio::time::timeout(PROBE_TIMEOUT, fetch_info(target)).await {
        Ok(Some(body)) => parse_info(&body),
        _ => Occupant::Unknown,
    }
}

/// A server listening on all addresses is also reachable via loopback.
fn local_target(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        other => other,
    }
}

async fn fetch_info(target: SocketAddr) -> Option<String> {
    let mut stream = TcpStream::connect(target).await.ok()?;
    let request = "GET /api/info HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut response = Vec::new();
    stream
        .take(MAX_RESPONSE)
        .read_to_end(&mut response)
        .await
        .ok()?;
    let response = String::from_utf8(response).ok()?;
    let (head, body) = response.split_once("\r\n\r\n")?;
    let ok = head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200");
    ok.then(|| body.to_owned())
}

/// Every qrclip version reports `public_url`; `version` exists only since 0.1.2.
fn parse_info(body: &str) -> Occupant {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body) else {
        return Occupant::Unknown;
    };
    if json.get("public_url").is_none() {
        return Occupant::Unknown;
    }
    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    Occupant::Qrclip(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_qrclip_with_and_without_version() {
        let new = parse_info(r#"{"public_url":null,"lan":[],"version":"0.1.2"}"#);
        assert!(matches!(new, Occupant::Qrclip(Some(v)) if v == "0.1.2"));
        let old = parse_info(r#"{"public_url":null,"lan_urls":[]}"#);
        assert!(matches!(old, Occupant::Qrclip(None)));
    }

    #[test]
    fn other_services_are_unknown() {
        assert!(matches!(parse_info("<html>"), Occupant::Unknown));
        assert!(matches!(
            parse_info(r#"{"status":"ok"}"#),
            Occupant::Unknown
        ));
    }

    #[tokio::test]
    async fn probes_a_running_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let body = r#"{"public_url":null,"version":"9.9.9"}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        });
        assert!(matches!(probe(addr).await, Occupant::Qrclip(Some(v)) if v == "9.9.9"));
    }
}
