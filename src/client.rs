//! Who a connection request comes from, as far as the limits are concerned.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::http::HeaderMap;

const FORWARDED_FOR: &str = "x-forwarded-for";
/// An IPv6 customer gets at least a /64 and can pick any address in it, so
/// the whole prefix counts as one client.
const IPV6_NETWORK_BITS: u32 = 64;

/// The unit the limits are counted for: one IPv4 address or one IPv6 network.
/// Several people behind one NAT share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClientNetwork(IpAddr);

impl ClientNetwork {
    pub fn of(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            IpAddr::V4(v4) => Self(IpAddr::V4(v4)),
            IpAddr::V6(v6) => {
                let mask = u128::MAX << (u128::BITS - IPV6_NETWORK_BITS);
                Self(IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() & mask)))
            }
        }
    }
}

/// Where the client's address is read from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddressSource {
    /// The TCP connection: right whenever clients connect directly.
    #[default]
    Socket,
    /// The address a reverse proxy in front of the server reports. Only safe
    /// when every request passes that proxy, because clients can send the
    /// header themselves.
    ProxyHeader,
}

impl AddressSource {
    pub fn client_network(self, socket: SocketAddr, headers: &HeaderMap) -> ClientNetwork {
        let reported = match self {
            Self::Socket => None,
            Self::ProxyHeader => forwarded_for(headers),
        };
        ClientNetwork::of(reported.unwrap_or_else(|| socket.ip()))
    }
}

/// A proxy appends the address it saw to whatever the client sent, so only
/// the last entry is trustworthy.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last_line = headers.get_all(FORWARDED_FOR).iter().next_back()?;
    let last_entry = last_line.to_str().ok()?.rsplit(',').next()?;
    last_entry.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("valid address")
    }

    fn socket(text: &str) -> SocketAddr {
        SocketAddr::new(ip(text), 50_000)
    }

    fn forwarded(lines: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(FORWARDED_FOR, line.parse().expect("valid header"));
        }
        headers
    }

    #[test]
    fn ipv4_addresses_count_one_by_one() {
        assert_ne!(
            ClientNetwork::of(ip("192.0.2.1")),
            ClientNetwork::of(ip("192.0.2.2"))
        );
        assert_eq!(
            ClientNetwork::of(ip("::ffff:192.0.2.1")),
            ClientNetwork::of(ip("192.0.2.1"))
        );
    }

    #[test]
    fn ipv6_addresses_count_by_network() {
        assert_eq!(
            ClientNetwork::of(ip("2001:db8:1:2:aaaa::1")),
            ClientNetwork::of(ip("2001:db8:1:2:bbbb::2"))
        );
        assert_ne!(
            ClientNetwork::of(ip("2001:db8:1:2::1")),
            ClientNetwork::of(ip("2001:db8:1:3::1"))
        );
    }

    #[test]
    fn socket_source_ignores_the_header() {
        let headers = forwarded(&["203.0.113.9"]);
        assert_eq!(
            AddressSource::Socket.client_network(socket("192.0.2.1"), &headers),
            ClientNetwork::of(ip("192.0.2.1"))
        );
    }

    #[test]
    fn proxy_source_takes_the_last_reported_address() {
        let headers = forwarded(&["198.51.100.7", "10.0.0.1, 203.0.113.9"]);
        assert_eq!(
            AddressSource::ProxyHeader.client_network(socket("127.0.0.1"), &headers),
            ClientNetwork::of(ip("203.0.113.9"))
        );
    }

    #[test]
    fn proxy_source_falls_back_to_the_socket() {
        for headers in [HeaderMap::new(), forwarded(&["unknown"])] {
            assert_eq!(
                AddressSource::ProxyHeader.client_network(socket("127.0.0.1"), &headers),
                ClientNetwork::of(ip("127.0.0.1"))
            );
        }
    }
}
