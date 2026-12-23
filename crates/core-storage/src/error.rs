//! Error types for `core-storage`.

use std::path::PathBuf;

/// Unified error type returned by storage, interpolation, SQLite, and import operations.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("YAML error at {path}: {source}")]
    Yaml {
        path: PathBuf,
        #[source]
        source: serde_yaml_ng::Error,
    },

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("invalid workspace item name: {0}")]
    InvalidName(String),

    #[error("item not found: {0}")]
    NotFound(String),

    #[error("invalid Postman document: {0}")]
    InvalidPostman(String),
}
