//! FerriCache — a small, fast, file-based mini CDN.
//!
//! The crate is split into focused modules (see `docs/architecture.md`):
//! [`config`] (layered TOML), [`cache`] (in-memory store), [`scanner`]
//! (folder → cache reconciliation), [`watcher`] (refresh tasks), [`http`]
//! (response logic) and [`server`] (axum wiring).

pub mod cache;
pub mod config;
pub mod error;
pub mod http;
pub mod mime;
pub mod scanner;
pub mod server;
pub mod watcher;

use std::sync::Arc;

use axum::Router;

use crate::cache::Cache;
use crate::config::{GlobalConfig, ResolvedFolder};
use crate::error::Result;
use crate::watcher::RefreshHandles;

/// A fully wired, ready-to-serve application: a warmed cache, the axum router,
/// and the live refresh handles (kept alive for as long as this value lives).
pub struct RunningApp {
    /// The axum router to hand to `axum::serve`.
    pub router: Router,
    /// Shared cache handle (useful for tests / introspection).
    pub cache: Cache,
    /// The resolved folder configs.
    pub folders: Arc<Vec<ResolvedFolder>>,
    /// Keep the filesystem watcher alive; dropping this stops watching.
    pub _handles: RefreshHandles,
}

/// Resolve folders, warm the cache with an initial scan, start the refresh
/// tasks, and build the router. Must be called inside a tokio runtime.
pub fn start_app(config: &GlobalConfig) -> Result<RunningApp> {
    let folders = Arc::new(config.resolved_folders()?);

    let cache = Cache::new();
    let stats = scanner::reconcile_all(&cache, &folders, config.cache.max_cached_file_bytes);
    tracing::info!(
        folders = folders.len(),
        cached = cache.len(),
        ?stats,
        "initial scan complete"
    );

    let handles = watcher::start(cache.clone(), folders.clone(), &config.cache)?;
    let router = server::build_router(cache.clone());

    Ok(RunningApp {
        router,
        cache,
        folders,
        _handles: handles,
    })
}
