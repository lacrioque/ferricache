//! Mimetype detection, allow-list filtering, and compressibility decisions.

/// Guess a file's mimetype from its path extension. Returns `None` when the
/// extension is unknown (such files are not served).
pub fn guess_mime(path: &std::path::Path) -> Option<String> {
    mime_guess::from_path(path)
        .first()
        .map(|m| m.essence_str().to_string())
}

/// Is `mime` present in the folder's allow-list?
///
/// The match is case-insensitive and ignores any `; charset=…` parameters that
/// might be attached to either side.
pub fn is_allowed(mime: &str, allow_list: &[String]) -> bool {
    let needle = essence(mime);
    allow_list.iter().any(|allowed| essence(allowed) == needle)
}

/// Strip parameters (everything after `;`) and lowercase, yielding the bare
/// `type/subtype` essence used for comparisons.
fn essence(mime: &str) -> String {
    mime.split(';').next().unwrap_or(mime).trim().to_lowercase()
}

/// Should a response of this mimetype be pre-compressed? Compression only pays
/// off for text-ish, non-already-compressed content.
pub fn is_compressible(mime: &str) -> bool {
    let m = essence(mime);
    if m.starts_with("text/") {
        return true;
    }
    matches!(
        m.as_str(),
        "application/javascript"
            | "application/json"
            | "application/xml"
            | "application/xhtml+xml"
            | "application/rss+xml"
            | "application/atom+xml"
            | "application/manifest+json"
            | "application/ld+json"
            | "application/wasm"
            | "image/svg+xml"
            | "font/ttf"
            | "font/otf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn guesses_common_extensions() {
        assert_eq!(
            guess_mime(Path::new("a/b.html")).as_deref(),
            Some("text/html")
        );
        assert_eq!(
            guess_mime(Path::new("a/b.css")).as_deref(),
            Some("text/css")
        );
        assert_eq!(
            guess_mime(Path::new("logo.png")).as_deref(),
            Some("image/png")
        );
    }

    #[test]
    fn unknown_extension_is_none() {
        assert_eq!(guess_mime(Path::new("file.unknownext")), None);
        assert_eq!(guess_mime(Path::new("noext")), None);
    }

    #[test]
    fn allow_list_matches_case_insensitively_and_ignores_params() {
        let allow = vec!["text/html".to_string(), "image/png".to_string()];
        assert!(is_allowed("text/html", &allow));
        assert!(is_allowed("TEXT/HTML", &allow));
        assert!(is_allowed("text/html; charset=utf-8", &allow));
        assert!(!is_allowed("text/css", &allow));
    }

    #[test]
    fn compressibility() {
        assert!(is_compressible("text/html"));
        assert!(is_compressible("application/javascript"));
        assert!(is_compressible("image/svg+xml"));
        assert!(!is_compressible("image/png"));
        assert!(!is_compressible("application/octet-stream"));
    }
}
