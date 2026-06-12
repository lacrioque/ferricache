# FerriCache — Architecture

## Overview

FerriCache is a single async binary built on **axum 0.8 + tokio**. At startup it loads the
global config, scans the configured folders into an in-memory cache, then starts two things:

1. an **axum HTTP server** that answers every request from the cache, and
2. **refresh tasks** (a `notify` filesystem watcher + a periodic interval reconcile) that keep
   the cache in sync with disk.

```
                       ┌──────────────────────────────────────────┐
   HTTP request  ──▶   │ axum Router (fallback handler) → http.rs  │  ──▶  HTTP response
                       │   read-lock lookup in Cache               │
                       └───────────────▲──────────────────────────┘
                                       │ shared Arc<Cache>
                       ┌───────────────┴──────────────────────────┐
   disk changes  ──▶   │ watcher.rs: notify events + interval tick │
                       │   → scanner.rs (diff by mtime/size)       │  ──▶  write-lock swap
                       └────────────────────────────────────────── ┘
```

## Module map (`src/`)

| Module | Responsibility |
|--------|----------------|
| `main.rs` | Parse `--config`, init `tracing`, load config, build + warm the cache, spawn watcher/interval tasks, start the axum server. |
| `config.rs` | `GlobalConfig`, `ServerConfig`, `CacheConfig`, `Defaults`, `FolderConfig`; load the global TOML; load and merge each folder's `ferricacheconfig.toml` over the defaults via `resolve()`. |
| `mime.rs` | Map a file extension to a mimetype (via `mime_guess`); decide if a mimetype is in a folder's allow-list; decide if a mimetype is "compressible". |
| `cache.rs` | `CachedFile` data structure and the `Cache` newtype wrapping `Arc<RwLock<HashMap<String, CachedFile>>>` with `get` / `insert` / `remove` / `keys`. |
| `scanner.rs` | Walk a folder (`walkdir`), filter by allowed mimetypes, read changed files, compute ETags, pre-compress, and reconcile the cache against the current folder contents. |
| `watcher.rs` | A `notify` watcher that triggers targeted re-scans on FS events, plus a `tokio::time::interval` task that triggers a full reconcile. |
| `server.rs` | Build the axum `Router` with a single `fallback` handler; own the request→cache-key mapping and shared state. |
| `http.rs` | Pure response logic: conditional `304`, `Range` parsing → `206`, `Accept-Encoding` negotiation, and final header assembly. Kept free of I/O so it is easy to unit test. |

## Request lifecycle

1. axum routes every request to the `fallback` handler (`server.rs`).
2. The handler normalizes the URL path, rejects traversal, and builds the cache key.
3. It takes a **read lock** and looks the key up in the `HashMap`. Miss → `404`.
4. On a hit it delegates to `http.rs`:
   - `If-None-Match` matches the ETag → `304 Not Modified`.
   - `Range` present → parse and return `206 Partial Content` from identity bytes.
   - else negotiate `Accept-Encoding` and return the brotli/gzip/identity variant.
5. The response always carries `Content-Type`, `ETag`, `Cache-Control`, `Content-Length`,
   and `Accept-Ranges`; compressed responses add `Content-Encoding` + `Vary`.

## Cache & refresh model

- **Store:** `Arc<RwLock<HashMap<String, CachedFile>>>` — std-only, optimized for many
  readers and rare writers (`std` not `tokio` lock; critical sections are short and
  non-`.await`).
- **Key:** the normalized request path, i.e. `route` + the file's path relative to the
  folder root (e.g. folder `/assets` + file `css/app.css` → key `/assets/css/app.css`).
- **`CachedFile`:**
  ```rust
  struct CachedFile {
      bytes: Bytes,            // raw identity content
      mime: String,
      etag: String,            // blake3 of content, quoted
      mtime: SystemTime,
      size: u64,
      gzip: Option<Bytes>,     // present when compressible && compress=true
      brotli: Option<Bytes>,
      cache_control: String,
  }
  ```
- **Diffing:** `scanner.rs` compares each on-disk file's `(mtime, size)` against the cached
  entry. Unchanged → skip. New/changed → read, hash, pre-compress, insert. Deleted → evict.
- **Two triggers, one path:** both the watcher and the interval call the same scanner logic,
  so behavior is identical regardless of what initiated the refresh.

## Concurrency notes

- Readers (request handlers) hold the read lock only long enough to clone the `Bytes`
  (cheap, ref-counted) and a few small fields, then release it.
- Writers (scans) compute everything (read, hash, compress) **outside** the lock and take the
  write lock only to insert/remove finished entries, minimizing reader stalls.
