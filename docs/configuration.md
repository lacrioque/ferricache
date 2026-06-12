# FerriCache — Configuration Reference

FerriCache is configured by two kinds of TOML file:

1. A **global** config (default name `ferricache.toml`) passed via `--config`.
2. An optional **per-folder** `ferricacheconfig.toml` placed inside any served folder, which
   overrides the global `[defaults]` for that folder only.

## Global config: `ferricache.toml`

```toml
[server]
host = "0.0.0.0"      # bind address
port = 8080           # bind port

[cache]
refresh_interval_secs = 30        # periodic full reconcile interval
watch = true                      # enable the notify filesystem watcher
max_cached_file_bytes = 10485760  # files larger than this are not cached (skipped)

[defaults]            # inherited by every folder unless overridden per-folder
mimetypes = [
  "text/html",
  "text/css",
  "application/javascript",
  "image/png",
  "image/svg+xml",
]
cache_control = "public, max-age=3600"
compress = true       # pre-compress compressible (text-ish) mimetypes

[[folders]]
name = "assets"       # label used in logs
path = "./public"     # folder on disk
route = "/assets"     # URL prefix this folder is mounted at
# Optional per-folder overrides may also be given inline here; if omitted,
# the global [defaults] (optionally overridden by a ferricacheconfig.toml
# inside `path`) are used.
```

### `[server]`
| Key | Type | Default | Meaning |
|-----|------|---------|---------|
| `host` | string | `"0.0.0.0"` | Bind address. |
| `port` | integer | `8080` | Bind port. |

### `[cache]`
| Key | Type | Default | Meaning |
|-----|------|---------|---------|
| `refresh_interval_secs` | integer | `30` | Seconds between full reconcile scans. |
| `watch` | bool | `true` | Enable the filesystem watcher for low-latency updates. |
| `max_cached_file_bytes` | integer | `10485760` | Upper size limit for caching a file. |

### `[defaults]` and `[[folders]]`
| Key | Type | Default | Meaning |
|-----|------|---------|---------|
| `mimetypes` | string[] | see example | Allow-list of mimetypes to serve. |
| `cache_control` | string | `"public, max-age=3600"` | `Cache-Control` header value. |
| `compress` | bool | `true` | Pre-compress compressible assets (gzip + brotli). |
| `name` | string | — | (folder only) label for logs. |
| `path` | string | — | (folder only) folder on disk. **Required.** |
| `route` | string | — | (folder only) URL prefix mount point. **Required.** |

## Per-folder config: `ferricacheconfig.toml`

Place this file in the root of a served folder. Only the keys that the folder wants to change
need to be present; everything else inherits from the global `[defaults]`.

```toml
# Inside ./public/ferricacheconfig.toml
mimetypes = ["image/webp", "font/woff2", "text/html"]
cache_control = "public, max-age=86400, immutable"
compress = false
```

> The `ferricacheconfig.toml` file itself is never served, even if `text/toml` is allowed.

## Override precedence

For each folder, the effective (resolved) configuration is computed as:

```
per-folder ferricacheconfig.toml   (highest precedence; present keys win)
        ↓ falls back to
global [defaults]
        ↓ falls back to
built-in defaults
```

Each key is resolved independently — a per-folder file that only sets `cache_control` still
inherits `mimetypes` and `compress` from the global defaults.

## Worked example

Global `ferricache.toml` sets `cache_control = "public, max-age=3600"`, `compress = true`,
and `mimetypes = ["text/html", "text/css", "application/javascript"]`, mounting `./public`
at `/assets`.

`./public/ferricacheconfig.toml` contains:
```toml
cache_control = "public, max-age=86400, immutable"
```

Result for the `/assets` folder:
- `mimetypes` → inherited: `["text/html", "text/css", "application/javascript"]`
- `cache_control` → overridden: `"public, max-age=86400, immutable"`
- `compress` → inherited: `true`
