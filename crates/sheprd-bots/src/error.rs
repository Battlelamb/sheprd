//! Typed errors for `sheprd-bots`.

use std::path::PathBuf;

/// Result alias for `sheprd-bots`.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors returned by bot home, store, memory, dreaming, and look-around operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("TOML parse error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("TOML serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("invalid bot slug: {0}")]
    InvalidSlug(String),
    #[error("invalid topic name: {0}")]
    InvalidTopic(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("unsafe memory content: {0}")]
    UnsafeMemory(#[from] sheprd_memory::Unsafe),
    #[error("unsupported bot store schema version {found}")]
    Schema { found: i64 },
    #[error("dream update refused: {0}")]
    DreamRefused(String),
    #[error("cannot determine home directory for bot storage")]
    NoHomeDir,
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
