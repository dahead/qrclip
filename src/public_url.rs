//! The address under which the server is reached from outside, and the web
//! origin browsers derive from it.

use std::fmt;

use serde::Serialize;

const HTTP: &str = "http://";
const HTTPS: &str = "https://";

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidPublicUrl(pub String);

/// Base address put into the QR code, without a trailing slash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PublicUrl(String);

impl PublicUrl {
    pub fn parse(raw: &str) -> Result<Self, InvalidPublicUrl> {
        let trimmed = raw.trim().trim_end_matches('/');
        let has_host = [HTTP, HTTPS]
            .iter()
            .filter_map(|scheme| trimmed.strip_prefix(scheme))
            .any(|rest| !rest.is_empty());
        if has_host {
            Ok(Self(trimmed.to_owned()))
        } else {
            Err(InvalidPublicUrl(raw.to_owned()))
        }
    }

    /// TLS is never terminated by this server, so an HTTPS address means a
    /// proxy stands in front of it.
    pub fn is_https(&self) -> bool {
        self.0.starts_with(HTTPS)
    }

    pub fn origin(&self) -> WebOrigin {
        let (scheme, default_port) = if self.is_https() {
            (HTTPS, ":443")
        } else {
            (HTTP, ":80")
        };
        let rest = &self.0[scheme.len()..];
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let authority = authority.strip_suffix(default_port).unwrap_or(authority);
        WebOrigin(format!("{scheme}{}", authority.to_ascii_lowercase()))
    }
}

impl fmt::Display for PublicUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Scheme, host and port the way a browser names them in its `Origin` header:
/// lower case and without the scheme's default port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebOrigin(String);

impl WebOrigin {
    /// Browsers send exactly the normalized form, so anything else is foreign.
    pub fn is_named_by(&self, header: &str) -> bool {
        self.0 == header
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin_of(url: &str) -> WebOrigin {
        PublicUrl::parse(url).expect("valid URL").origin()
    }

    #[test]
    fn parses_and_trims() {
        let url = PublicUrl::parse(" https://qr.example.org/ ").expect("valid URL");
        assert_eq!(url.to_string(), "https://qr.example.org");
        assert!(url.is_https());
        assert!(
            !PublicUrl::parse("http://pc:8080")
                .expect("valid URL")
                .is_https()
        );
    }

    #[test]
    fn rejects_other_schemes_and_empty_hosts() {
        assert!(PublicUrl::parse("qr.example.org").is_err());
        assert!(PublicUrl::parse("ftp://qr.example.org").is_err());
        assert!(PublicUrl::parse("https://").is_err());
    }

    #[test]
    fn origin_is_what_browsers_send() {
        assert!(origin_of("https://QR.Example.org/qrclip").is_named_by("https://qr.example.org"));
        assert!(origin_of("https://qr.example.org:443").is_named_by("https://qr.example.org"));
        assert!(origin_of("http://pc.lan:80").is_named_by("http://pc.lan"));
        assert!(origin_of("http://pc.lan:8080").is_named_by("http://pc.lan:8080"));
        assert!(!origin_of("https://qr.example.org").is_named_by("https://evil.example"));
        assert!(!origin_of("https://qr.example.org").is_named_by("http://qr.example.org"));
    }
}
