//! Background cache refresh: a periodic interval reconcile plus an optional
//! `notify` filesystem watcher. Both funnel through [`scanner::reconcile_all`],
//! so a refresh behaves the same regardless of what triggered it.

use std::sync::Arc;
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::cache::Cache;
use crate::config::{CacheConfig, ResolvedFolder};
use crate::error::Result;
use crate::scanner::reconcile_all;

/// Owns the live filesystem watcher; dropping this stops watching. The interval
/// task is detached and stops when the runtime shuts down.
pub struct RefreshHandles {
    _watcher: Option<RecommendedWatcher>,
}

/// Debounce window for coalescing bursts of filesystem events.
const DEBOUNCE: Duration = Duration::from_millis(200);

/// Start the interval reconcile task and (if enabled) the filesystem watcher.
/// The cache should already be warmed once before calling this.
pub fn start(
    cache: Cache,
    folders: Arc<Vec<ResolvedFolder>>,
    cfg: &CacheConfig,
) -> Result<RefreshHandles> {
    let max_bytes = cfg.max_cached_file_bytes;

    // Periodic full reconcile (safety net for missed events / network FS).
    spawn_interval(
        cache.clone(),
        folders.clone(),
        cfg.refresh_interval_secs,
        max_bytes,
    );

    let watcher = if cfg.watch {
        Some(spawn_watcher(cache, folders, max_bytes)?)
    } else {
        None
    };

    Ok(RefreshHandles { _watcher: watcher })
}

fn spawn_interval(
    cache: Cache,
    folders: Arc<Vec<ResolvedFolder>>,
    interval_secs: u64,
    max_bytes: u64,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs.max(1)));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticker.tick().await; // consume the immediate first tick (cache already warm)
        loop {
            ticker.tick().await;
            let (c, f) = (cache.clone(), folders.clone());
            match tokio::task::spawn_blocking(move || reconcile_all(&c, &f, max_bytes)).await {
                Ok(stats) => {
                    if stats != Default::default() {
                        tracing::debug!(?stats, "interval reconcile");
                    }
                }
                Err(e) => tracing::warn!(error = %e, "interval reconcile task panicked"),
            }
        }
    });
}

fn spawn_watcher(
    cache: Cache,
    folders: Arc<Vec<ResolvedFolder>>,
    max_bytes: u64,
) -> Result<RecommendedWatcher> {
    // notify runs the handler on its own OS thread; forward "something changed"
    // signals to an async task that debounces and runs the reconcile.
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(64);

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        match res {
            Ok(event) => {
                // Pure access events (reads) don't change content — ignore them.
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                let _ = tx.blocking_send(());
            }
            Err(e) => tracing::warn!(error = %e, "watch event error"),
        }
    })?;

    for folder in folders.iter() {
        if let Err(e) = watcher.watch(&folder.path, RecursiveMode::Recursive) {
            tracing::warn!(folder = %folder.name, error = %e, "failed to watch folder");
        }
    }

    tokio::spawn(async move {
        while rx.recv().await.is_some() {
            // Coalesce a burst of events into a single reconcile.
            tokio::time::sleep(DEBOUNCE).await;
            while rx.try_recv().is_ok() {}

            let (c, f) = (cache.clone(), folders.clone());
            match tokio::task::spawn_blocking(move || reconcile_all(&c, &f, max_bytes)).await {
                Ok(stats) => tracing::debug!(?stats, "watch reconcile"),
                Err(e) => tracing::warn!(error = %e, "watch reconcile task panicked"),
            }
        }
    });

    Ok(watcher)
}
