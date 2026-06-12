# FerriCache — Requirements

FerriCache is a small, fast, file-based mini CDN written in Rust. You point it at one or more
folders, declare which mimetypes each folder is allowed to serve, and it serves those files
over HTTP from an in-memory cache that is kept up to date automatically.

The two guiding principles are **speed** (serve from RAM, pre-compute everything possible) and
**ease of use** (a couple of small TOML files and a single binary).

## 1. Functional requirements

### 1.1 File serving
- Serve static files over HTTP from configured folders.
- Each folder is mounted at a URL `route` prefix (e.g. `/assets` → `./public`).
- A request path maps to a file under the folder root; path traversal (`..`) is rejected.
- Only files whose mimetype is in the folder's allow-list are served. Anything else → `404`.
- Unmapped paths → `404`.

### 1.2 Caching
- File contents are held in an in-memory cache keyed by the normalized request path.
- The cache is the source of truth for responses; the disk is only read during (re)scan.
- The cache is refreshed automatically (see 1.3). A request never blocks on disk I/O for a
  file that is already cached.
- Each cached entry stores: raw bytes, mimetype, a strong content-hash ETag, mtime, size,
  the resolved `Cache-Control` value, and optional pre-compressed (gzip/brotli) variants.

### 1.3 Refresh semantics ("parsed and cached regularly")
- A **filesystem watcher** reacts to create/modify/delete events and refreshes the affected
  paths with low latency.
- A **periodic interval reconcile** re-scans all folders every `refresh_interval_secs` as a
  safety net (covers missed events, editors that replace files, network filesystems).
- During a scan, a file is only re-read when its **mtime or size changed**; unchanged files
  are skipped. Files that disappeared are evicted from the cache.

### 1.4 Configuration (layered)
- A **global** `ferricache.toml` defines server settings, cache settings, global `[defaults]`,
  and the list of `[[folders]]`.
- Each served folder may contain a **`ferricacheconfig.toml`** that overrides the global
  `[defaults]` for that folder. Keys that are present override; absent keys inherit.
- Precedence: per-folder file → global `[defaults]` → built-in fallback.
- See [configuration.md](./configuration.md) for the full reference.

### 1.5 HTTP delivery features (v1 scope)
- **ETag + `304 Not Modified`** — a strong content-hash ETag is sent on every response and
  honored via `If-None-Match`.
- **`Cache-Control`** — a configurable (per folder) `Cache-Control` header is sent.
- **Gzip/Brotli compression** — text-ish assets are pre-compressed in memory; the right
  variant is served based on `Accept-Encoding` (`Content-Encoding` + `Vary: Accept-Encoding`).
- **Range requests** — `Range` is honored with `206 Partial Content` + `Content-Range`
  (served from identity bytes). `Accept-Ranges: bytes` is always advertised.

## 2. Non-functional requirements

- **Performance:** cache lookups are `O(1)` against a `HashMap` behind an `RwLock` (many
  concurrent readers, rare writers). Compression and hashing happen at scan time, not per
  request.
- **Footprint:** a single binary, no external services or database.
- **Reliability:** the server keeps serving the last-known-good cache while scans run; scans
  take the write lock only briefly to swap entries.
- **Testability:** unit tests for config merge, mimetype filtering, ETag/Range/encoding logic;
  integration tests that drive a live server.

## 3. Non-goals (v1)

- **TLS termination** — run behind a reverse proxy (nginx/caddy) for HTTPS.
- **Origin/upstream fetching** — FerriCache serves local files only; it is not a caching proxy.
- **Clustering / distributed cache** — single-node, in-process cache only.
- **Authentication / authorization** — all served content is public.

These may be revisited in later versions but are explicitly out of scope for v1.
