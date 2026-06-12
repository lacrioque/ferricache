//! The axum HTTP layer: a single fallback handler that maps a request path to a
//! cache key and serves the entry (or `404`).

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use tower_http::trace::TraceLayer;

use crate::cache::Cache;
use crate::http::build_response;

/// Shared application state handed to every request.
#[derive(Clone)]
pub struct AppState {
    pub cache: Cache,
}

/// Build the axum router. Every request hits the fallback handler; the cache key
/// is the (normalized) request path, which already matches the keys the scanner
/// produced (`route` + relative path).
pub fn build_router(cache: Cache) -> Router {
    Router::new()
        .fallback(serve)
        .layer(TraceLayer::new_for_http())
        .with_state(AppState { cache })
}

async fn serve(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response();
    }

    let Some(key) = normalize_key(uri.path()) else {
        // Path traversal or undecodable path.
        return not_found();
    };

    match state.cache.get(&key) {
        Some(file) => {
            let mut resp = build_response(&file, &headers);
            // For HEAD, send the same headers (incl. Content-Length) with no body.
            if method == Method::HEAD {
                *resp.body_mut() = Body::empty();
            }
            resp
        }
        None => not_found(),
    }
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

/// Percent-decode the path and reject path traversal. Returns `None` if the path
/// is undecodable or contains a `..` / empty / current-dir segment that could
/// escape a folder root.
fn normalize_key(path: &str) -> Option<String> {
    let decoded = percent_decode(path)?;
    // Rebuild from clean segments to guarantee single leading slash and reject
    // traversal. Keys produced by the scanner never contain `.` or `..`.
    let mut out = String::new();
    for segment in decoded.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains('\0') {
            return None;
        }
        out.push('/');
        out.push_str(segment);
    }
    if out.is_empty() {
        out.push('/');
    }
    Some(out)
}

/// Minimal percent-decoder for request paths. Returns `None` on malformed
/// `%`-escapes or invalid UTF-8.
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hi = hex_val(*bytes.get(i + 1)?)?;
                let lo = hex_val(*bytes.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_basic_paths() {
        assert_eq!(
            normalize_key("/assets/app.css").as_deref(),
            Some("/assets/app.css")
        );
        assert_eq!(normalize_key("/").as_deref(), Some("/"));
        assert_eq!(
            normalize_key("//assets//app.css").as_deref(),
            Some("/assets/app.css")
        );
        assert_eq!(
            normalize_key("/assets/./app.css").as_deref(),
            Some("/assets/app.css")
        );
    }

    #[test]
    fn normalize_rejects_traversal() {
        assert_eq!(normalize_key("/assets/../secret"), None);
        assert_eq!(normalize_key("/../etc/passwd"), None);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(normalize_key("/a%20b/c.txt").as_deref(), Some("/a b/c.txt"));
        assert_eq!(percent_decode("%2e%2e").as_deref(), Some(".."));
        assert_eq!(percent_decode("%zz"), None);
        assert_eq!(percent_decode("%2"), None);
    }

    #[test]
    fn encoded_traversal_is_rejected() {
        // %2e%2e decodes to ".." and must still be rejected.
        assert_eq!(normalize_key("/assets/%2e%2e/secret"), None);
    }
}
