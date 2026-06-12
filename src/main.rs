//! FerriCache binary entrypoint.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use ferricache::config::GlobalConfig;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "ferricache=info,tower_http=info".into()),
        )
        .init();

    let config_path = parse_config_path();
    let config = GlobalConfig::load(&config_path)
        .with_context(|| format!("loading config {}", config_path.display()))?;

    let addr: SocketAddr = format!("{}:{}", config.server.host, config.server.port)
        .parse()
        .with_context(|| {
            format!(
                "invalid bind address {}:{}",
                config.server.host, config.server.port
            )
        })?;

    let app = ferricache::start_app(&config).context("starting application")?;
    // Keep the refresh handles alive for the lifetime of the server.
    let _handles = app._handles;

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    tracing::info!(%addr, "FerriCache listening");

    axum::serve(listener, app.router)
        .await
        .context("server error")?;
    Ok(())
}

/// Parse `--config <path>` (or `-c <path>`), defaulting to `ferricache.toml`.
fn parse_config_path() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" | "-c" => {
                if let Some(p) = args.next() {
                    return PathBuf::from(p);
                }
            }
            other => {
                if let Some(p) = other.strip_prefix("--config=") {
                    return PathBuf::from(p);
                }
            }
        }
    }
    PathBuf::from("ferricache.toml")
}
