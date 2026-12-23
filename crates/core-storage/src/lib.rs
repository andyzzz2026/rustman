//! Local-first YAML storage, variable interpolation, SQLite WAL history & cookies,
//! and Postman v2.1 JSON importer for Rustman.

pub mod error;
pub mod postman;
pub mod sqlite;
pub mod variables;
pub mod workspace;

pub use error::StorageError;
pub use postman::{
    import_postman_collection, import_postman_environment, parse_postman_collection,
    parse_postman_environment,
};
pub use sqlite::{DEFAULT_HISTORY_CAP, HistoryEntry, SqliteStore, StoredCookie};
pub use variables::{ResolveResult, VariableContext, resolve_string, resolve_variables};
pub use workspace::{WorkspaceStore, atomic_write, sanitize_name};
