//! The in-memory cache: a `HashMap` of request-path → [`CachedFile`] behind a
//! std `RwLock` (many readers, rare writers).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use bytes::Bytes;

/// A single cached file plus everything needed to answer a request without
/// touching disk. Pre-computed variants (etag, gzip, brotli) are built once at
/// scan time.
#[derive(Debug, Clone)]
pub struct CachedFile {
    /// Raw identity content.
    pub bytes: Bytes,
    /// Resolved mimetype (`type/subtype`, no params).
    pub mime: String,
    /// Strong content-hash ETag, already quoted (e.g. `"abc123"`).
    pub etag: String,
    /// Last-modified time of the source file (used for change detection).
    pub mtime: SystemTime,
    /// Size of the identity content in bytes.
    pub size: u64,
    /// Pre-compressed gzip variant, when compression applies.
    pub gzip: Option<Bytes>,
    /// Pre-compressed brotli variant, when compression applies.
    pub brotli: Option<Bytes>,
    /// Resolved `Cache-Control` header value.
    pub cache_control: String,
}

/// Thread-safe, cheaply cloneable handle to the shared cache.
#[derive(Debug, Clone, Default)]
pub struct Cache {
    inner: Arc<RwLock<HashMap<String, CachedFile>>>,
}

impl Cache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up a key, returning a clone of the entry (cloning is cheap: `Bytes`
    /// and `String` fields are ref-counted or small). The read lock is held only
    /// for the duration of the clone.
    pub fn get(&self, key: &str) -> Option<CachedFile> {
        self.inner
            .read()
            .expect("cache lock poisoned")
            .get(key)
            .cloned()
    }

    /// Insert or replace an entry.
    pub fn insert(&self, key: String, file: CachedFile) {
        self.inner
            .write()
            .expect("cache lock poisoned")
            .insert(key, file);
    }

    /// Remove an entry, returning it if present.
    pub fn remove(&self, key: &str) -> Option<CachedFile> {
        self.inner.write().expect("cache lock poisoned").remove(key)
    }

    /// Number of cached entries.
    pub fn len(&self) -> usize {
        self.inner.read().expect("cache lock poisoned").len()
    }

    /// Is the cache empty?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Snapshot of the current `(key, mtime, size)` triples. Used by the scanner
    /// to diff against disk and to find entries whose source file disappeared.
    pub fn entries_meta(&self) -> Vec<(String, SystemTime, u64)> {
        self.inner
            .read()
            .expect("cache lock poisoned")
            .iter()
            .map(|(k, v)| (k.clone(), v.mtime, v.size))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(content: &str) -> CachedFile {
        CachedFile {
            bytes: Bytes::from(content.to_owned()),
            mime: "text/plain".into(),
            etag: "\"x\"".into(),
            mtime: SystemTime::UNIX_EPOCH,
            size: content.len() as u64,
            gzip: None,
            brotli: None,
            cache_control: "public".into(),
        }
    }

    #[test]
    fn insert_get_remove_roundtrip() {
        let cache = Cache::new();
        assert!(cache.is_empty());
        cache.insert("/a".into(), sample("hello"));
        assert_eq!(cache.len(), 1);
        let got = cache.get("/a").unwrap();
        assert_eq!(&got.bytes[..], b"hello");
        assert!(cache.get("/missing").is_none());
        let removed = cache.remove("/a").unwrap();
        assert_eq!(removed.size, 5);
        assert!(cache.is_empty());
    }

    #[test]
    fn entries_meta_reports_all_keys() {
        let cache = Cache::new();
        cache.insert("/a".into(), sample("aa"));
        cache.insert("/b".into(), sample("bbbb"));
        let mut meta = cache.entries_meta();
        meta.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(meta.len(), 2);
        assert_eq!(meta[0].0, "/a");
        assert_eq!(meta[0].2, 2);
        assert_eq!(meta[1].2, 4);
    }

    #[test]
    fn clone_shares_storage() {
        let a = Cache::new();
        let b = a.clone();
        a.insert("/k".into(), sample("v"));
        assert_eq!(b.len(), 1); // same underlying Arc
    }
}
