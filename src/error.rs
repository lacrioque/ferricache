//! Library error type shared across modules.

use std::path::PathBuf;

/// FerriCache's library-level error type.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to read config file {0}: {1}")]
    ConfigRead(PathBuf, #[source] std::io::Error),

    #[error("failed to parse config file {0}: {1}")]
    ConfigParse(PathBuf, #[source] toml::de::Error),

    #[error("failed to read file {0}: {1}")]
    FileRead(PathBuf, #[source] std::io::Error),

    #[error("filesystem watcher error: {0}")]
    Watch(#[from] notify::Error),
}

/// Convenience alias for results carrying [`Error`].
pub type Result<T> = std::result::Result<T, Error>;
