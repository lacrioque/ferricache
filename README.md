# FerriCache 🦀⚡

A small, fast, **file-based mini CDN** written in Rust. Point it at a folder, declare which
mimetypes to serve, and FerriCache serves them over HTTP straight from an in-memory cache that
stays in sync with disk automatically.

- **Fast** — every response is served from RAM; ETags, gzip/brotli variants, and content
  hashes are pre-computed at scan time, not per request.
- **Easy** — one small global `ferricache.toml`, plus an optional `ferricacheconfig.toml` in
  each folder to override defaults. A single binary, no database, no services.
- **Auto-refreshing** — a filesystem watcher plus a periodic reconcile keep the cache current.

## Features (v1)

- Static file serving from configured folders, mounted at URL `route` prefixes.
- Layered TOML configuration (global defaults + per-folder overrides).
- In-memory cache (`Arc<RwLock<HashMap<…>>>`) refreshed by a `notify` watcher **and** a
  periodic interval reconcile.
- Strong content-hash **ETag** + `304 Not Modified` (`If-None-Match`).
- Configurable **`Cache-Control`** headers per folder.
- **Gzip / Brotli** pre-compression with `Accept-Encoding` negotiation.
- **Range** requests (`206 Partial Content`).

See [`docs/`](./docs) for the full requirements, architecture, and configuration reference.

## Quick start

1. Create a folder with some assets:
   ```sh
   mkdir -p public
   echo '<h1>hello from ferricache</h1>' > public/index.html
   ```

2. Create a global config `ferricache.toml`:
   ```toml
   [server]
   host = "0.0.0.0"
   port = 8080

   [cache]
   refresh_interval_secs = 30
   watch = true

   [defaults]
   mimetypes = ["text/html", "text/css", "application/javascript", "image/png"]
   cache_control = "public, max-age=3600"
   compress = true

   [[folders]]
   name = "assets"
   path = "./public"
   route = "/assets"
   ```

3. Build and run:
   ```sh
   cargo run --release -- --config ferricache.toml
   ```

4. Fetch an asset:
   ```sh
   curl -i http://localhost:8080/assets/index.html
   curl -i -H 'Accept-Encoding: br' http://localhost:8080/assets/index.html
   curl -i -H 'Range: bytes=0-9'    http://localhost:8080/assets/index.html
   ```

## Docker

Run the published `markusfluer/ferricache` image with Docker or the documented Compose setup:

```sh
mkdir -p public
docker compose up -d
```

See [`docs/docker.md`](./docs/docker.md) for configuration, local builds, and Docker Hub
publishing instructions. The image supports `linux/amd64` and `linux/arm64`.

## Development

```sh
cargo build
cargo test            # unit + integration tests
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## Continuous integration

CI/CD pipelines are defined for **GitHub Actions** and **GitLab CI**:

- **GitHub Actions**:
  - [`.github/workflows/ci.yml`](./.github/workflows/ci.yml) — runs `cargo fmt --check`, `cargo check`, `cargo clippy -D warnings`, and `cargo test` on push to `main`, tags, and pull requests.
  - [`.github/workflows/release.yml`](./.github/workflows/release.yml) — produces release binaries and `.tar.gz` bundles (with sha256 checksums) for **`x86_64-unknown-linux-gnu`** and **`aarch64-unknown-linux-gnu`**, and creates a GitHub Release on tag push (`v*`).
  - [`.github/workflows/docker.yml`](./.github/workflows/docker.yml) — builds multi-architecture images and pushes release tags and `latest` to **`markusfluer/ferricache`** on Docker Hub.
- **GitLab CI**:
  - [`.gitlab-ci.yml`](./.gitlab-ci.yml) — runs linting/tests and produces release artifacts on tags.

### Cross-compiling locally

The only dependency that builds C code is `blake3`, so an aarch64 build needs a cross
C toolchain, linker, and libc development headers:

```sh
# Debian/Ubuntu
sudo apt-get install -y gcc-aarch64-linux-gnu libc6-dev-arm64-cross
rustup target add aarch64-unknown-linux-gnu

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
cargo build --release --locked --target aarch64-unknown-linux-gnu
```

## Non-goals (v1)

TLS (front with a reverse proxy), upstream/origin fetching, clustering, and auth are out of
scope for v1. See [docs/requirements.md](./docs/requirements.md#3-non-goals-v1).
