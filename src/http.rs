//! Pure HTTP response logic: content-encoding negotiation, range parsing,
//! conditional (`If-None-Match`) handling, and final response assembly.
//!
//! Everything here is I/O-free and operates on a [`CachedFile`] plus the request
//! headers, which keeps it straightforward to unit test.

use axum::body::Body;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use bytes::Bytes;

use crate::cache::CachedFile;

/// A content-coding we can serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Identity,
    Gzip,
    Brotli,
}

impl Encoding {
    fn header_value(self) -> Option<&'static str> {
        match self {
            Encoding::Identity => None,
            Encoding::Gzip => Some("gzip"),
            Encoding::Brotli => Some("br"),
        }
    }
}

/// Outcome of parsing a `Range` header against a known content length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeResult {
    /// No (usable) `Range` header — serve the full body.
    None,
    /// A satisfiable inclusive byte range `[start, end]`.
    Satisfiable { start: u64, end: u64 },
    /// The range could not be satisfied — respond `416`.
    NotSatisfiable,
}

/// Pick the best content-coding given the client's `Accept-Encoding` and which
/// pre-compressed variants exist. Brotli is preferred over gzip when both are
/// acceptable and available.
pub fn negotiate_encoding(accept: Option<&str>, has_gzip: bool, has_brotli: bool) -> Encoding {
    let codings = parse_accept_encoding(accept);
    if has_brotli && acceptable(&codings, "br") {
        Encoding::Brotli
    } else if has_gzip && acceptable(&codings, "gzip") {
        Encoding::Gzip
    } else {
        Encoding::Identity
    }
}

/// Parse `Accept-Encoding` into `(coding, q)` pairs (lowercased codings).
fn parse_accept_encoding(accept: Option<&str>) -> Vec<(String, f32)> {
    let Some(value) = accept else {
        return Vec::new();
    };
    value
        .split(',')
        .filter_map(|part| {
            let mut bits = part.split(';');
            let coding = bits.next()?.trim().to_lowercase();
            if coding.is_empty() {
                return None;
            }
            let q = bits
                .find_map(|p| {
                    let p = p.trim();
                    p.strip_prefix("q=")
                        .and_then(|v| v.trim().parse::<f32>().ok())
                })
                .unwrap_or(1.0);
            Some((coding, q))
        })
        .collect()
}

/// Is `coding` acceptable (explicitly or via `*`) with q > 0?
fn acceptable(codings: &[(String, f32)], coding: &str) -> bool {
    if let Some((_, q)) = codings.iter().find(|(c, _)| c == coding) {
        return *q > 0.0;
    }
    if let Some((_, q)) = codings.iter().find(|(c, _)| c == "*") {
        return *q > 0.0;
    }
    false
}

/// Parse a single-range `Range` header (`bytes=…`) against the content length.
/// Multi-range requests and malformed headers fall back to [`RangeResult::None`]
/// (serve the full body).
pub fn parse_range(header: Option<&str>, len: u64) -> RangeResult {
    let Some(value) = header else {
        return RangeResult::None;
    };
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return RangeResult::None;
    };
    // Only a single range is supported; bail to full body on multi-range.
    if spec.contains(',') {
        return RangeResult::None;
    }
    let spec = spec.trim();
    let Some((start_s, end_s)) = spec.split_once('-') else {
        return RangeResult::None;
    };
    let (start_s, end_s) = (start_s.trim(), end_s.trim());

    if len == 0 {
        return RangeResult::NotSatisfiable;
    }
    let last = len - 1;

    match (start_s.is_empty(), end_s.is_empty()) {
        // suffix range: bytes=-N → last N bytes
        (true, false) => {
            let Ok(n) = end_s.parse::<u64>() else {
                return RangeResult::None;
            };
            if n == 0 {
                return RangeResult::NotSatisfiable;
            }
            let start = len.saturating_sub(n);
            RangeResult::Satisfiable { start, end: last }
        }
        // open-ended: bytes=N-
        (false, true) => {
            let Ok(start) = start_s.parse::<u64>() else {
                return RangeResult::None;
            };
            if start > last {
                return RangeResult::NotSatisfiable;
            }
            RangeResult::Satisfiable { start, end: last }
        }
        // closed: bytes=A-B
        (false, false) => {
            let (Ok(start), Ok(end)) = (start_s.parse::<u64>(), end_s.parse::<u64>()) else {
                return RangeResult::None;
            };
            if start > end || start > last {
                return RangeResult::NotSatisfiable;
            }
            RangeResult::Satisfiable {
                start,
                end: end.min(last),
            }
        }
        (true, true) => RangeResult::None,
    }
}

/// Does `If-None-Match` match the entity's `etag` (→ respond `304`)?
/// Supports `*`, comma lists, and weak (`W/"…"`) comparators.
pub fn if_none_match_satisfied(header: Option<&str>, etag: &str) -> bool {
    let Some(value) = header else {
        return false;
    };
    let value = value.trim();
    if value == "*" {
        return true;
    }
    let target = strip_weak(etag);
    value
        .split(',')
        .map(|t| strip_weak(t.trim()))
        .any(|t| t == target)
}

fn strip_weak(etag: &str) -> &str {
    etag.strip_prefix("W/").unwrap_or(etag).trim()
}

/// Build the full HTTP response for a cached file given the request headers.
pub fn build_response(file: &CachedFile, headers: &HeaderMap) -> Response {
    let h = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());

    // 1. Conditional request → 304.
    if if_none_match_satisfied(h(header::IF_NONE_MATCH), &file.etag) {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, &file.etag)
            .header(header::CACHE_CONTROL, &file.cache_control)
            .body(Body::empty())
            .expect("valid 304 response");
    }

    // 2. Range request → 206 / 416 (served from identity bytes).
    match parse_range(h(header::RANGE), file.size) {
        RangeResult::Satisfiable { start, end } => return partial_response(file, start, end),
        RangeResult::NotSatisfiable => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{}", file.size))
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::ETAG, &file.etag)
                .body(Body::empty())
                .expect("valid 416 response");
        }
        RangeResult::None => {}
    }

    // 3. Full body with negotiated content-encoding.
    let encoding = negotiate_encoding(
        h(header::ACCEPT_ENCODING),
        file.gzip.is_some(),
        file.brotli.is_some(),
    );
    let body: Bytes = match encoding {
        Encoding::Brotli => file.brotli.clone().expect("brotli present"),
        Encoding::Gzip => file.gzip.clone().expect("gzip present"),
        Encoding::Identity => file.bytes.clone(),
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, &file.mime)
        .header(header::ETAG, &file.etag)
        .header(header::CACHE_CONTROL, &file.cache_control)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, body.len());

    if let Some(enc) = encoding.header_value() {
        builder = builder.header(header::CONTENT_ENCODING, enc);
    }
    // Advertise that the representation varies by Accept-Encoding whenever a
    // compressed variant exists for this resource.
    if file.gzip.is_some() || file.brotli.is_some() {
        builder = builder.header(header::VARY, "Accept-Encoding");
    }

    builder.body(Body::from(body)).expect("valid 200 response")
}

fn partial_response(file: &CachedFile, start: u64, end: u64) -> Response {
    let slice = file.bytes.slice(start as usize..=(end as usize));
    let len = end - start + 1;
    Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, &file.mime)
        .header(header::ETAG, &file.etag)
        .header(header::CACHE_CONTROL, &file.cache_control)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", file.size),
        )
        .header(header::CONTENT_LENGTH, len)
        .body(Body::from(slice))
        .expect("valid 206 response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn file_with(gzip: bool, brotli: bool) -> CachedFile {
        CachedFile {
            bytes: Bytes::from_static(b"0123456789"),
            mime: "text/plain".into(),
            etag: "\"abc\"".into(),
            mtime: SystemTime::UNIX_EPOCH,
            size: 10,
            gzip: gzip.then(|| Bytes::from_static(b"GZ")),
            brotli: brotli.then(|| Bytes::from_static(b"BR")),
            cache_control: "public, max-age=60".into(),
        }
    }

    #[test]
    fn negotiate_prefers_brotli_then_gzip_then_identity() {
        assert_eq!(
            negotiate_encoding(Some("br, gzip"), true, true),
            Encoding::Brotli
        );
        assert_eq!(negotiate_encoding(Some("gzip"), true, true), Encoding::Gzip);
        assert_eq!(
            negotiate_encoding(Some("br"), true, false),
            Encoding::Identity
        );
        assert_eq!(negotiate_encoding(None, true, true), Encoding::Identity);
        assert_eq!(negotiate_encoding(Some("*"), true, true), Encoding::Brotli);
    }

    #[test]
    fn negotiate_respects_q_zero() {
        assert_eq!(
            negotiate_encoding(Some("br;q=0, gzip"), true, true),
            Encoding::Gzip
        );
        assert_eq!(
            negotiate_encoding(Some("gzip;q=0"), true, false),
            Encoding::Identity
        );
    }

    #[test]
    fn parse_range_closed_open_suffix() {
        assert_eq!(
            parse_range(Some("bytes=0-4"), 10),
            RangeResult::Satisfiable { start: 0, end: 4 }
        );
        assert_eq!(
            parse_range(Some("bytes=5-"), 10),
            RangeResult::Satisfiable { start: 5, end: 9 }
        );
        assert_eq!(
            parse_range(Some("bytes=-3"), 10),
            RangeResult::Satisfiable { start: 7, end: 9 }
        );
        // end clamped to last byte
        assert_eq!(
            parse_range(Some("bytes=8-100"), 10),
            RangeResult::Satisfiable { start: 8, end: 9 }
        );
    }

    #[test]
    fn parse_range_invalid_and_unsatisfiable() {
        assert_eq!(parse_range(None, 10), RangeResult::None);
        assert_eq!(parse_range(Some("items=0-4"), 10), RangeResult::None);
        assert_eq!(parse_range(Some("bytes=0-4,6-8"), 10), RangeResult::None); // multi-range
        assert_eq!(
            parse_range(Some("bytes=20-30"), 10),
            RangeResult::NotSatisfiable
        );
        assert_eq!(
            parse_range(Some("bytes=5-3"), 10),
            RangeResult::NotSatisfiable
        );
    }

    #[test]
    fn if_none_match() {
        assert!(if_none_match_satisfied(Some("\"abc\""), "\"abc\""));
        assert!(if_none_match_satisfied(Some("*"), "\"abc\""));
        assert!(if_none_match_satisfied(Some("\"x\", \"abc\""), "\"abc\""));
        assert!(if_none_match_satisfied(Some("W/\"abc\""), "\"abc\""));
        assert!(!if_none_match_satisfied(Some("\"other\""), "\"abc\""));
        assert!(!if_none_match_satisfied(None, "\"abc\""));
    }

    #[test]
    fn build_response_304_on_match() {
        let f = file_with(false, false);
        let mut h = HeaderMap::new();
        h.insert(header::IF_NONE_MATCH, "\"abc\"".parse().unwrap());
        let resp = build_response(&f, &h);
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(resp.headers().get(header::ETAG).unwrap(), "\"abc\"");
    }

    #[test]
    fn build_response_206_on_range() {
        let f = file_with(false, false);
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, "bytes=0-4".parse().unwrap());
        let resp = build_response(&f, &h);
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 0-4/10"
        );
        assert_eq!(resp.headers().get(header::CONTENT_LENGTH).unwrap(), "5");
    }

    #[test]
    fn build_response_serves_brotli_when_negotiated() {
        let f = file_with(true, true);
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT_ENCODING, "br".parse().unwrap());
        let resp = build_response(&f, &h);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(header::CONTENT_ENCODING).unwrap(), "br");
        assert_eq!(resp.headers().get(header::VARY).unwrap(), "Accept-Encoding");
    }

    #[test]
    fn build_response_416_when_unsatisfiable() {
        let f = file_with(false, false);
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, "bytes=50-60".parse().unwrap());
        let resp = build_response(&f, &h);
        assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            resp.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */10"
        );
    }
}
