//! SQLite WAL persistence for request execution history and the domain cookie jar.

use std::fs;
use std::path::Path;

use chrono::Utc;
use core_model::{HttpMethod, RequestSpec};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::error::StorageError;

/// Default maximum number of history entries retained.
pub const DEFAULT_HISTORY_CAP: usize = 500;

/// A persisted request execution history record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: i64,
    pub timestamp: String,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub total_ms: u64,
    pub size_bytes: u64,
    pub request_spec: RequestSpec,
}

/// A persisted cookie entry stored in the SQLite cookie jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub http_only: bool,
    pub secure: bool,
    pub expires_at: Option<String>,
    pub updated_at: String,
}

impl StoredCookie {
    /// Creates a cookie entry with default path `/` and current UTC timestamp.
    pub fn new(
        domain: impl Into<String>,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            domain: domain.into().to_ascii_lowercase(),
            path: "/".to_owned(),
            name: name.into(),
            value: value.into(),
            http_only: false,
            secure: false,
            expires_at: None,
            updated_at: Utc::now().to_rfc3339(),
        }
    }
}

/// SQLite-backed store configured with WAL journaling and `synchronous=NORMAL`.
pub struct SqliteStore {
    conn: Connection,
    history_cap: usize,
}

impl SqliteStore {
    /// Opens (or creates) the SQLite database at `path` and configures WAL mode.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            fs::create_dir_all(parent).map_err(|source| StorageError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn, DEFAULT_HISTORY_CAP)
    }

    /// Opens an in-memory SQLite database (useful for isolated unit tests).
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn, DEFAULT_HISTORY_CAP)
    }

    fn init(conn: Connection, history_cap: usize) -> Result<Self, StorageError> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;

             CREATE TABLE IF NOT EXISTS history (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 timestamp TEXT NOT NULL,
                 method TEXT NOT NULL,
                 url TEXT NOT NULL,
                 status INTEGER NOT NULL,
                 total_ms INTEGER NOT NULL,
                 size_bytes INTEGER NOT NULL,
                 request_spec_json TEXT NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_history_id_desc ON history(id DESC);

             CREATE TABLE IF NOT EXISTS cookies (
                 domain TEXT NOT NULL,
                 path TEXT NOT NULL,
                 name TEXT NOT NULL,
                 value TEXT NOT NULL,
                 http_only INTEGER NOT NULL DEFAULT 0,
                 secure INTEGER NOT NULL DEFAULT 0,
                 expires_at TEXT,
                 updated_at TEXT NOT NULL,
                 PRIMARY KEY (domain, path, name)
             );

             CREATE INDEX IF NOT EXISTS idx_cookies_domain ON cookies(domain);",
        )?;

        Ok(Self { conn, history_cap })
    }

    /// Returns the active SQLite journal mode (e.g. `"wal"` for file-backed DBs).
    pub fn journal_mode(&self) -> Result<String, StorageError> {
        let mode: String = self
            .conn
            .query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
        Ok(mode)
    }

    /// Returns the configured rolling cap for history entries.
    pub fn history_cap(&self) -> usize {
        self.history_cap
    }

    /// Sets the rolling cap for history entries (minimum 1).
    pub fn set_history_cap(&mut self, cap: usize) {
        self.history_cap = cap.max(1);
    }

    // -----------------------------------------------------------------------
    // History
    // -----------------------------------------------------------------------

    /// Persists an execution history entry and enforces the rolling history cap.
    pub fn record_history(
        &self,
        method: HttpMethod,
        url: &str,
        status: u16,
        total_ms: u64,
        size_bytes: u64,
        request_spec: &RequestSpec,
    ) -> Result<i64, StorageError> {
        let timestamp = Utc::now().to_rfc3339();
        let spec_json = serde_json::to_string(request_spec)?;

        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO history (timestamp, method, url, status, total_ms, size_bytes, request_spec_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                timestamp,
                method.as_str(),
                url,
                i64::from(status),
                total_ms as i64,
                size_bytes as i64,
                spec_json,
            ],
        )?;
        let id = tx.last_insert_rowid();

        tx.execute(
            "DELETE FROM history
             WHERE id NOT IN (
                 SELECT id FROM history ORDER BY id DESC LIMIT ?1
             )",
            params![self.history_cap as i64],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Lists up to `limit` history entries, newest first.
    pub fn list_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, method, url, status, total_ms, size_bytes, request_spec_json
             FROM history
             ORDER BY id DESC
             LIMIT ?1",
        )?;

        let rows = stmt.query_map(params![limit as i64], |row| {
            let id: i64 = row.get(0)?;
            let timestamp: String = row.get(1)?;
            let method: String = row.get(2)?;
            let url: String = row.get(3)?;
            let status: i64 = row.get(4)?;
            let total_ms: i64 = row.get(5)?;
            let size_bytes: i64 = row.get(6)?;
            let spec_json: String = row.get(7)?;
            Ok((
                id, timestamp, method, url, status, total_ms, size_bytes, spec_json,
            ))
        })?;

        let mut entries = Vec::new();
        for row in rows {
            let (id, timestamp, method, url, status, total_ms, size_bytes, spec_json) = row?;
            let request_spec: RequestSpec = serde_json::from_str(&spec_json)?;
            entries.push(HistoryEntry {
                id,
                timestamp,
                method,
                url,
                status: status as u16,
                total_ms: total_ms.max(0) as u64,
                size_bytes: size_bytes.max(0) as u64,
                request_spec,
            });
        }

        Ok(entries)
    }

    /// Deletes a single history record by ID. Returns `true` if a row was removed.
    pub fn delete_history_entry(&self, id: i64) -> Result<bool, StorageError> {
        let changed = self
            .conn
            .execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    /// Deletes all history records.
    pub fn clear_history(&self) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Cookie Jar
    // -----------------------------------------------------------------------

    /// Inserts or updates a cookie keyed by `(domain, path, name)`.
    pub fn set_cookie(&self, cookie: &StoredCookie) -> Result<(), StorageError> {
        let domain = cookie.domain.to_ascii_lowercase();
        let path = if cookie.path.is_empty() {
            "/"
        } else {
            cookie.path.as_str()
        };
        let updated_at = Utc::now().to_rfc3339();

        self.conn.execute(
            "INSERT INTO cookies (domain, path, name, value, http_only, secure, expires_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(domain, path, name) DO UPDATE SET
                 value = excluded.value,
                 http_only = excluded.http_only,
                 secure = excluded.secure,
                 expires_at = excluded.expires_at,
                 updated_at = excluded.updated_at",
            params![
                domain,
                path,
                cookie.name,
                cookie.value,
                i64::from(cookie.http_only),
                i64::from(cookie.secure),
                cookie.expires_at,
                updated_at,
            ],
        )?;
        Ok(())
    }

    /// Returns all cookies stored for a domain (case-insensitive exact match).
    pub fn get_cookies_for_domain(&self, domain: &str) -> Result<Vec<StoredCookie>, StorageError> {
        let domain = domain.to_ascii_lowercase();
        let mut stmt = self.conn.prepare(
            "SELECT domain, path, name, value, http_only, secure, expires_at, updated_at
             FROM cookies
             WHERE domain = ?1
             ORDER BY path ASC, name ASC",
        )?;
        let rows = stmt.query_map(params![domain], map_cookie_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Returns all stored cookies across all domains.
    pub fn list_all_cookies(&self) -> Result<Vec<StoredCookie>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT domain, path, name, value, http_only, secure, expires_at, updated_at
             FROM cookies
             ORDER BY domain ASC, path ASC, name ASC",
        )?;
        let rows = stmt.query_map([], map_cookie_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Deletes a specific cookie by `(domain, path, name)`. Returns `true` if deleted.
    pub fn delete_cookie(
        &self,
        domain: &str,
        path: &str,
        name: &str,
    ) -> Result<bool, StorageError> {
        let domain = domain.to_ascii_lowercase();
        let changed = self.conn.execute(
            "DELETE FROM cookies WHERE domain = ?1 AND path = ?2 AND name = ?3",
            params![domain, path, name],
        )?;
        Ok(changed > 0)
    }

    /// Removes all cookies for a given domain. Returns the number of rows deleted.
    pub fn clear_cookies_for_domain(&self, domain: &str) -> Result<usize, StorageError> {
        let domain = domain.to_ascii_lowercase();
        let changed = self
            .conn
            .execute("DELETE FROM cookies WHERE domain = ?1", params![domain])?;
        Ok(changed)
    }

    /// Clears all cookies from the cookie jar.
    pub fn clear_all_cookies(&self) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM cookies", [])?;
        Ok(())
    }
}

fn map_cookie_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredCookie> {
    let http_only: i64 = row.get(4)?;
    let secure: i64 = row.get(5)?;
    Ok(StoredCookie {
        domain: row.get(0)?,
        path: row.get(1)?,
        name: row.get(2)?,
        value: row.get(3)?,
        http_only: http_only != 0,
        secure: secure != 0,
        expires_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}
