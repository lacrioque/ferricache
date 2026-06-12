//! End-to-end integration tests: build a temp folder of assets, start a real
//! FerriCache server on an ephemeral port, and drive it over HTTP with reqwest.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use ferricache::config::GlobalConfig;
use ferricache::RunningApp;
use tempfile::TempDir;

/// Keeps the server's refresh handles (and thus the watcher) alive for the test.
struct TestServer {
    base_url: String,
    _handles: ferricache::watcher::RefreshHandles,
    _dir: TempDir,
}

/// Create a temp asset folder, write a per-folder override, start the server.
async fn start_server() -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    std::fs::write(root.join("index.html"), "<h1>hello ferricache</h1>").unwrap();
    // Repetitive, compressible content so gzip/brotli variants are produced.
    std::fs::write(root.join("app.css"), "body{color:red}\n".repeat(100)).unwrap();
    // A mimetype intentionally excluded from the allow-list below.
    std::fs::write(root.join("secret.json"), "{\"k\":1}").unwrap();
    // Per-folder override: only HTML/CSS allowed, custom cache-control.
    std::fs::write(
        root.join("ferricacheconfig.toml"),
        "mimetypes = [\"text/html\", \"text/css\"]\ncache_control = \"public, max-age=86400, immutable\"\n",
    )
    .unwrap();

    let config = build_config(root);
    let app = ferricache::start_app(&config).unwrap();

    let RunningApp {
        router,
        cache: _cache,
        folders: _folders,
        _handles,
    } = app;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    TestServer {
        base_url: format!("http://{addr}"),
        _handles,
        _dir: dir,
    }
}

fn build_config(root: &Path) -> GlobalConfig {
    // Build via TOML so config parsing is exercised too. Short refresh interval
    // so the interval reconcile picks up new files quickly in the live test.
    let toml = format!(
        r#"
        [server]
        host = "127.0.0.1"
        port = 0

        [cache]
        refresh_interval_secs = 1
        watch = true

        [defaults]
        mimetypes = ["text/html", "text/css", "application/javascript"]
        cache_control = "public, max-age=3600"
        compress = true

        [[folders]]
        name = "assets"
        path = {path:?}
        route = "/assets"
        "#,
        path = root,
    );
    toml::from_str(&toml).unwrap()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().build().unwrap()
}

#[tokio::test]
async fn serves_file_with_headers() {
    let srv = start_server().await;
    let resp = client()
        .get(format!("{}/assets/index.html", srv.base_url))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "text/html");
    // Per-folder override applied.
    assert_eq!(
        resp.headers()["cache-control"],
        "public, max-age=86400, immutable"
    );
    assert_eq!(resp.headers()["accept-ranges"], "bytes");
    assert!(resp.headers().contains_key("etag"));

    let body = resp.text().await.unwrap();
    assert_eq!(body, "<h1>hello ferricache</h1>");
}

#[tokio::test]
async fn not_modified_with_if_none_match() {
    let srv = start_server().await;
    let url = format!("{}/assets/index.html", srv.base_url);

    let first = client().get(&url).send().await.unwrap();
    let etag = first.headers()["etag"].to_str().unwrap().to_string();

    let second = client()
        .get(&url)
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), 304);
    assert_eq!(second.headers()["etag"], etag.as_str());
    let body = second.bytes().await.unwrap();
    assert!(body.is_empty());
}

#[tokio::test]
async fn range_request_returns_partial_content() {
    let srv = start_server().await;
    let resp = client()
        .get(format!("{}/assets/index.html", srv.base_url))
        .header("Range", "bytes=0-4")
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 206);
    assert_eq!(resp.headers()["content-range"], "bytes 0-4/25");
    assert_eq!(resp.headers()["content-length"], "5");
    let body = resp.bytes().await.unwrap();
    assert_eq!(&body[..], b"<h1>h");
}

#[tokio::test]
async fn gzip_negotiation_returns_compressed_body() {
    let srv = start_server().await;
    let resp = client()
        .get(format!("{}/assets/app.css", srv.base_url))
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-encoding"], "gzip");
    assert_eq!(resp.headers()["vary"], "Accept-Encoding");

    let compressed = resp.bytes().await.unwrap();
    // Decode and confirm it matches the original asset.
    let mut decoder = flate2::read::GzDecoder::new(&compressed[..]);
    let mut out = String::new();
    decoder.read_to_string(&mut out).unwrap();
    assert_eq!(out, "body{color:red}\n".repeat(100));
}

#[tokio::test]
async fn brotli_negotiation_sets_encoding() {
    let srv = start_server().await;
    let resp = client()
        .get(format!("{}/assets/app.css", srv.base_url))
        .header("Accept-Encoding", "br")
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-encoding"], "br");
}

#[tokio::test]
async fn unmapped_and_disallowed_paths_are_404() {
    let srv = start_server().await;

    let missing = client()
        .get(format!("{}/assets/nope.html", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);

    // secret.json is application/json, excluded by the per-folder allow-list.
    let disallowed = client()
        .get(format!("{}/assets/secret.json", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(disallowed.status(), 404);

    // The per-folder config file is never served.
    let config_file = client()
        .get(format!("{}/assets/ferricacheconfig.toml", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(config_file.status(), 404);
}

#[tokio::test]
async fn live_refresh_picks_up_new_file() {
    let srv = start_server().await;
    let url = format!("{}/assets/late.html", srv.base_url);

    // Not present yet.
    let before = client().get(&url).send().await.unwrap();
    assert_eq!(before.status(), 404);

    // Create it on disk; the watcher (+ 1s interval) should cache it.
    std::fs::write(srv._dir.path().join("late.html"), "<p>late</p>").unwrap();

    let mut served = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if client().get(&url).send().await.unwrap().status() == 200 {
            served = true;
            break;
        }
    }
    assert!(served, "new file was not served within the refresh window");
}
