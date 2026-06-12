//! Folder scanning and cache reconciliation.
//!
//! [`reconcile_all`] walks every configured folder, (re)reads only the files
//! whose `(mtime, size)` changed, computes their ETag and compressed variants,
//! and evicts cache entries whose source file has disappeared. Both the
//! interval task and the filesystem watcher drive the cache through this one
//! function so their behavior is identical.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;

use bytes::Bytes;
use walkdir::WalkDir;

use crate::cache::{Cache, CachedFile};
use crate::config::{ResolvedFolder, FOLDER_CONFIG_FILE};
use crate::mime;

/// Counters describing what a reconcile pass changed. Used for logging.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileStats {
    pub inserted: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub evicted: usize,
    pub skipped: usize,
}

/// Build the cache key for a file from its folder route and path relative to the
/// folder root, e.g. route `/assets` + `css/app.css` → `/assets/css/app.css`.
pub fn make_key(route: &str, rel: &Path) -> String {
    let rel_str = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if route == "/" {
        format!("/{rel_str}")
    } else {
        format!("{route}/{rel_str}")
    }
}

/// Reconcile the cache against every configured folder. Returns aggregate stats.
pub fn reconcile_all(cache: &Cache, folders: &[ResolvedFolder], max_bytes: u64) -> ReconcileStats {
    let mut stats = ReconcileStats::default();
    let mut expected: HashSet<String> = HashSet::new();

    for folder in folders {
        let route = folder.normalized_route();
        for entry in WalkDir::new(&folder.path).follow_links(false) {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!(folder = %folder.name, error = %e, "walk error");
                    continue;
                }
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();

            // Never serve the per-folder config file.
            if path.file_name().and_then(|n| n.to_str()) == Some(FOLDER_CONFIG_FILE) {
                continue;
            }

            let rel = match path.strip_prefix(&folder.path) {
                Ok(r) => r,
                Err(_) => continue,
            };

            let Some(mime) = mime::guess_mime(path) else {
                stats.skipped += 1;
                continue;
            };
            if !mime::is_allowed(&mime, &folder.mimetypes) {
                stats.skipped += 1;
                continue;
            }

            let key = make_key(&route, rel);
            expected.insert(key.clone());

            match process_file(cache, &key, path, &mime, folder, max_bytes) {
                Ok(Outcome::Inserted) => stats.inserted += 1,
                Ok(Outcome::Updated) => stats.updated += 1,
                Ok(Outcome::Unchanged) => stats.unchanged += 1,
                Ok(Outcome::Skipped) => {
                    stats.skipped += 1;
                    expected.remove(&key); // too large to cache → don't keep it alive
                }
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "failed to cache file");
                    stats.skipped += 1;
                    expected.remove(&key);
                }
            }
        }
    }

    // Evict cache entries whose source file is gone (or no longer servable).
    for (key, _, _) in cache.entries_meta() {
        if !expected.contains(&key) {
            cache.remove(&key);
            stats.evicted += 1;
        }
    }

    stats
}

enum Outcome {
    Inserted,
    Updated,
    Unchanged,
    Skipped,
}

fn process_file(
    cache: &Cache,
    key: &str,
    path: &Path,
    mime: &str,
    folder: &ResolvedFolder,
    max_bytes: u64,
) -> std::io::Result<Outcome> {
    let meta = std::fs::metadata(path)?;
    let size = meta.len();
    if size > max_bytes {
        return Ok(Outcome::Skipped);
    }
    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);

    // Fast path: unchanged file (same mtime and size) → skip the read entirely.
    let existing = cache.get(key);
    let is_new = existing.is_none();
    if let Some(ref e) = existing {
        if e.mtime == mtime && e.size == size {
            return Ok(Outcome::Unchanged);
        }
    }

    let raw = std::fs::read(path)?;
    let bytes = Bytes::from(raw);
    let etag = etag_for(&bytes);

    let (gzip, brotli) = if folder.compress && mime::is_compressible(mime) {
        (compress_gzip(&bytes), compress_brotli(&bytes))
    } else {
        (None, None)
    };

    let file = CachedFile {
        bytes,
        mime: mime.to_string(),
        etag,
        mtime,
        size,
        gzip,
        brotli,
        cache_control: folder.cache_control.clone(),
    };
    cache.insert(key.to_string(), file);

    Ok(if is_new {
        Outcome::Inserted
    } else {
        Outcome::Updated
    })
}

/// Strong content-hash ETag (blake3), already quoted per RFC 7232.
pub fn etag_for(bytes: &[u8]) -> String {
    let hash = blake3::hash(bytes);
    format!("\"{}\"", hash.to_hex())
}

/// Gzip-compress, returning the variant only if it is actually smaller.
fn compress_gzip(bytes: &[u8]) -> Option<Bytes> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(bytes).ok()?;
    let out = enc.finish().ok()?;
    smaller_than(out, bytes.len())
}

/// Brotli-compress, returning the variant only if it is actually smaller.
fn compress_brotli(bytes: &[u8]) -> Option<Bytes> {
    // quality 5 is a good size/speed tradeoff; lgwin 22 is the common default.
    let mut writer = brotli::CompressorWriter::new(Vec::new(), 4096, 5, 22);
    writer.write_all(bytes).ok()?;
    let out = writer.into_inner();
    smaller_than(out, bytes.len())
}

fn smaller_than(compressed: Vec<u8>, original_len: usize) -> Option<Bytes> {
    if compressed.len() < original_len {
        Some(Bytes::from(compressed))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn folder(path: PathBuf, route: &str, compress: bool) -> ResolvedFolder {
        ResolvedFolder {
            name: "t".into(),
            path,
            route: route.into(),
            mimetypes: vec![
                "text/html".into(),
                "text/plain".into(),
                "application/javascript".into(),
            ],
            cache_control: "public, max-age=60".into(),
            compress,
        }
    }

    #[test]
    fn make_key_joins_route_and_relpath() {
        assert_eq!(
            make_key("/assets", Path::new("css/app.css")),
            "/assets/css/app.css"
        );
        assert_eq!(make_key("/", Path::new("index.html")), "/index.html");
        assert_eq!(
            make_key("/assets", Path::new("index.html")),
            "/assets/index.html"
        );
    }

    #[test]
    fn etag_is_stable_and_content_dependent() {
        let a = etag_for(b"hello");
        let b = etag_for(b"hello");
        let c = etag_for(b"world");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with('"') && a.ends_with('"'));
    }

    #[test]
    fn reconcile_inserts_then_skips_unchanged_then_evicts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<h1>hi</h1>").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "plain").unwrap();
        // unknown extension → skipped
        std::fs::write(dir.path().join("data.bin"), "x").unwrap();

        let folders = vec![folder(dir.path().to_path_buf(), "/assets", true)];
        let cache = Cache::new();

        let s1 = reconcile_all(&cache, &folders, 1024 * 1024);
        assert_eq!(s1.inserted, 2);
        assert_eq!(s1.skipped, 1); // data.bin
        assert!(cache.get("/assets/index.html").is_some());
        assert!(cache.get("/assets/notes.txt").is_some());

        // Second pass with no changes → all unchanged, nothing inserted/evicted.
        let s2 = reconcile_all(&cache, &folders, 1024 * 1024);
        assert_eq!(s2.inserted, 0);
        assert_eq!(s2.updated, 0);
        assert_eq!(s2.unchanged, 2);
        assert_eq!(s2.evicted, 0);

        // Delete a file → it is evicted on next reconcile.
        std::fs::remove_file(dir.path().join("notes.txt")).unwrap();
        let s3 = reconcile_all(&cache, &folders, 1024 * 1024);
        assert_eq!(s3.evicted, 1);
        assert!(cache.get("/assets/notes.txt").is_none());
        assert!(cache.get("/assets/index.html").is_some());
    }

    #[test]
    fn reconcile_skips_per_folder_config_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FOLDER_CONFIG_FILE), "compress = false").unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        let folders = vec![folder(dir.path().to_path_buf(), "/", true)];
        let cache = Cache::new();
        reconcile_all(&cache, &folders, 1024 * 1024);
        assert!(cache.get("/a.txt").is_some());
        assert!(cache.get("/ferricacheconfig.toml").is_none());
    }

    #[test]
    fn compressible_text_gets_variants() {
        let dir = tempfile::tempdir().unwrap();
        // Repetitive content compresses well, so variants will be smaller.
        std::fs::write(dir.path().join("big.html"), "<p>hello</p>".repeat(200)).unwrap();
        let folders = vec![folder(dir.path().to_path_buf(), "/", true)];
        let cache = Cache::new();
        reconcile_all(&cache, &folders, 1024 * 1024);
        let f = cache.get("/big.html").unwrap();
        assert!(f.gzip.is_some());
        assert!(f.brotli.is_some());
    }

    #[test]
    fn compression_disabled_yields_no_variants() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big.html"), "<p>hello</p>".repeat(200)).unwrap();
        let folders = vec![folder(dir.path().to_path_buf(), "/", false)];
        let cache = Cache::new();
        reconcile_all(&cache, &folders, 1024 * 1024);
        let f = cache.get("/big.html").unwrap();
        assert!(f.gzip.is_none());
        assert!(f.brotli.is_none());
    }

    #[test]
    fn oversized_file_is_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "0123456789").unwrap();
        let folders = vec![folder(dir.path().to_path_buf(), "/", true)];
        let cache = Cache::new();
        let s = reconcile_all(&cache, &folders, 5); // 10 bytes > 5
        assert_eq!(s.skipped, 1);
        assert!(cache.get("/a.txt").is_none());
    }
}
