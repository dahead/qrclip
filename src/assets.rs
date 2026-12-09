//! The web UI is embedded so the server stays a single file without
//! dependencies.

use axum::extract::{Path, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

struct Asset {
    name: &'static str,
    content_type: &'static str,
    body: &'static str,
}

macro_rules! asset {
    ($name:literal, $ctype:expr) => {
        Asset {
            name: $name,
            content_type: $ctype,
            body: include_str!(concat!("../web/", $name)),
        }
    };
}

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";
const JSON: &str = "application/json; charset=utf-8";

static ASSETS: &[Asset] = &[
    asset!("pc.html", HTML),
    asset!("phone.html", HTML),
    asset!("style.css", CSS),
    asset!("favicon.svg", SVG),
    asset!("logo.svg", SVG),
    asset!("crypto.js", JS),
    asset!("codec.js", JS),
    asset!("transfer.js", JS),
    asset!("channel.js", JS),
    asset!("confirm.js", JS),
    asset!("i18n.js", JS),
    asset!("i18n/en.json", JSON),
    asset!("i18n/de.json", JSON),
    asset!("zip.js", JS),
    asset!("history.js", JS),
    asset!("scan.js", JS),
    asset!("ui.js", JS),
    asset!("pc.js", JS),
    asset!("phone.js", JS),
    asset!("vendor/nacl-fast.min.js", JS),
    asset!("vendor/qrcode.js", JS),
    asset!("vendor/jsQR.js", JS),
];

fn serve(name: &str) -> Response {
    match ASSETS.iter().find(|a| a.name == name) {
        Some(asset) => ([(header::CONTENT_TYPE, asset.content_type)], asset.body).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn pc_page() -> Response {
    serve("pc.html")
}

pub async fn phone_page() -> Response {
    serve("phone.html")
}

pub async fn file(Path(name): Path<String>) -> Response {
    // The HTML pages have their own routes and are not reachable via /assets.
    if name.ends_with(".html") {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve(&name)
}

/// Only our own scripts may run, so an injected foreign resource cannot read
/// the key. blob: allows the in-browser preview of received images.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    img-src 'self' data: blob:; connect-src 'self' ws: wss:; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'";

pub async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeSet;

    #[test]
    fn all_assets_have_content() {
        assert!(ASSETS.iter().all(|a| !a.body.is_empty()));
    }

    fn keys(body: &str) -> BTreeSet<String> {
        let map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(body).unwrap();
        assert!(map.values().all(|v| v.is_string()));
        map.keys().cloned().collect()
    }

    fn languages() -> Vec<&'static Asset> {
        ASSETS
            .iter()
            .filter(|a| a.name.starts_with("i18n/"))
            .collect()
    }

    fn english() -> BTreeSet<String> {
        keys(serve_body("i18n/en.json"))
    }

    fn serve_body(name: &str) -> &'static str {
        ASSETS.iter().find(|a| a.name == name).unwrap().body
    }

    /// Every word between `prefix` and the next quote. The prefix must not follow
    /// an identifier character, otherwise `t("` would also match `split("`.
    fn quoted_after<'a>(body: &'a str, prefix: &str) -> Vec<&'a str> {
        body.match_indices(prefix)
            .filter(|(at, _)| {
                body[..*at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '.')
            })
            .filter_map(|(at, _)| body[at + prefix.len()..].split('"').next())
            .collect()
    }

    #[test]
    fn all_languages_have_the_same_keys() {
        let reference = english();
        assert!(languages().len() >= 2);
        for lang in languages() {
            assert_eq!(keys(lang.body), reference, "{}", lang.name);
        }
    }

    #[test]
    fn every_used_key_is_translated() {
        let reference = english();
        for asset in ASSETS.iter().filter(|a| !a.name.starts_with("vendor/")) {
            let mut used = quoted_after(asset.body, "t(\"");
            for attr in [
                "data-i18n=\"",
                "data-i18n-placeholder=\"",
                "data-i18n-aria-label=\"",
            ] {
                used.extend(quoted_after(asset.body, attr));
            }
            for key in used {
                assert!(reference.contains(key), "{}: {key}", asset.name);
            }
        }
    }
}
