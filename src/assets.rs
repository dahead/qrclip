//! Eingebettete Web-Oberflaeche, damit der Server eine einzige Datei ohne
//! Abhaengigkeiten bleibt.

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

static ASSETS: &[Asset] = &[
    asset!("pc.html", HTML),
    asset!("phone.html", HTML),
    asset!("style.css", CSS),
    asset!("favicon.svg", SVG),
    asset!("crypto.js", JS),
    asset!("codec.js", JS),
    asset!("transfer.js", JS),
    asset!("channel.js", JS),
    asset!("ui.js", JS),
    asset!("pc.js", JS),
    asset!("phone.js", JS),
    asset!("vendor/nacl-fast.min.js", JS),
    asset!("vendor/qrcode.js", JS),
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
    // Die HTML-Seiten haben eigene Routen und sind ueber /assets nicht abrufbar.
    if name.ends_with(".html") {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve(&name)
}

/// Strikte Sicherheits-Header: Nur eigene Skripte duerfen laufen, damit eine
/// eingeschleuste Fremd-Ressource den Schluessel nicht abgreifen kann. blob:
/// erlaubt die im Browser erzeugte Vorschau empfangener Bilder.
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

    #[test]
    fn all_assets_have_content() {
        assert!(ASSETS.iter().all(|a| !a.body.is_empty()));
    }
}
