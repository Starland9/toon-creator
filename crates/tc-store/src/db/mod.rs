//! SQLite database `toon.db` (data-model.md §6): job queue, spending ledger, content-hash cache
//! and upload cache.
//!
//! [`Db`] is a synchronous, typed repository API over one connection wrapped in
//! `Arc<Mutex<Connection>>`: it is `Send + Sync` and cheap to clone, so the engine shares it and
//! calls it from `tokio::task::spawn_blocking`. Every method is one short statement (or one
//! transaction); the lock is never held across an `await`.
//!
//! The connection runs in WAL mode (readers never block the writer, and a crash never loses a
//! committed row), with foreign keys enforced and a 5 s busy timeout so that a second connection
//! to the same file (CLI next to the app, tests) waits instead of failing.
//!
//! Money columns are `INTEGER` micro-dollars ([`tc_domain::UsdMicros`]). Timestamps are RFC 3339
//! UTC text with nanosecond precision (`2026-11-25T22:00:00.123456789Z`): lossless, and it sorts
//! chronologically as plain text.
//!
//! Schema changes are numbered migrations tracked by `PRAGMA user_version` (see [`migrations`]).

mod cache;
mod jobs;
mod ledger;
pub mod migrations;
mod uploads;

use std::error::Error as StdError;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::SecondsFormat;
use rusqlite::types::Type;
use rusqlite::{Connection, Row};
use tc_domain::Timestamp;

pub use cache::CacheEntry;
pub use jobs::{ErrorPatch, JobFilter, JobPatch, JobRecord, JobState};
pub use ledger::{LedgerEntry, NewLedgerEntry};
pub use uploads::UploadEntry;

/// How long a statement waits for a lock held by another connection.
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// Failure of a database operation.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// SQLite reported an error (includes values that could not be decoded from a row).
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The database was created by a newer version of the application.
    #[error(
        "the database has schema version {found}, newer than the supported version {supported}"
    )]
    UnsupportedSchema {
        /// `PRAGMA user_version` found in the file.
        found: u32,
        /// Highest version this build understands.
        supported: u32,
    },
}

/// Handle on the database. Clone it freely: all clones share the same connection.
#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db").finish_non_exhaustive()
    }
}

impl Db {
    /// Opens (creating it if needed) the database file at `path` and brings its schema up to
    /// date. The parent folder must exist.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        Self::from_connection(Connection::open(path)?)
    }

    /// A private in-memory database (tests of other crates). WAL does not apply to it.
    pub fn open_in_memory() -> Result<Self, DbError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(mut conn: Connection) -> Result<Self, DbError> {
        // The timeout first, so that switching to WAL also waits if another connection is busy.
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let _mode: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrations::migrate(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// `PRAGMA user_version` of the open database.
    pub fn schema_version(&self) -> Result<u32, DbError> {
        self.with_conn(|conn| Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?))
    }

    /// `PRAGMA journal_mode` of the open database (`wal` for a file database).
    pub fn journal_mode(&self) -> Result<String, DbError> {
        self.with_conn(|conn| Ok(conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?))
    }

    /// Runs `f` with exclusive use of the connection.
    pub(crate) fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        f(&self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic in another thread cannot leave the connection half-written: SQLite rolls back
        // any open transaction when its handle is released, so a poisoned lock is still usable.
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// ---------------------------------------------------------------------------------------------
// Column encoding helpers shared by the repositories
// ---------------------------------------------------------------------------------------------

/// A timestamp as stored in a `TEXT` column.
pub(crate) fn ts_to_sql(timestamp: Timestamp) -> String {
    timestamp.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn conversion_error(index: usize, error: impl StdError + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
}

/// Reads a `TEXT` column and parses it (`Id`, `Capability`, `ProviderId`, `Timestamp`…).
pub(crate) fn parse_col<T>(row: &Row<'_>, index: usize) -> rusqlite::Result<T>
where
    T: FromStr,
    T::Err: StdError + Send + Sync + 'static,
{
    let text: String = row.get(index)?;
    text.parse().map_err(|error| conversion_error(index, error))
}

/// Same as [`parse_col`] for a nullable column.
pub(crate) fn parse_opt_col<T>(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<T>>
where
    T: FromStr,
    T::Err: StdError + Send + Sync + 'static,
{
    let text: Option<String> = row.get(index)?;
    text.map(|text| text.parse().map_err(|error| conversion_error(index, error)))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn assert_send_sync<T: Send + Sync + Clone + 'static>() {}

    #[test]
    fn db_is_send_sync_and_clone() {
        assert_send_sync::<Db>();
    }

    #[test]
    fn open_creates_the_file_in_wal_mode_with_the_current_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("toon.db");
        let db = Db::open(&path).unwrap();
        assert!(path.is_file());
        assert_eq!(db.journal_mode().unwrap(), "wal");
        assert_eq!(db.schema_version().unwrap(), migrations::latest_version());
        // Keep the connection busy with a write: the WAL side files appear.
        db.cache_put(&CacheEntry {
            fingerprint: "a".repeat(64).parse().unwrap(),
            capability: tc_domain::Capability::Image,
            file_path: "series/x/y.png".parse().unwrap(),
            media_json: "{}".into(),
            created_at: tc_domain::now(),
        })
        .unwrap();
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"toon.db-wal".to_owned()), "{names:?}");
    }

    #[test]
    fn pragmas_are_applied() {
        let db = Db::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let foreign_keys: i64 =
                conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
            assert_eq!(foreign_keys, 1);
            let busy: i64 = conn.pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
            assert_eq!(busy, 5000);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn reopening_keeps_the_data_and_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("toon.db");
        let entry = CacheEntry {
            fingerprint: "b".repeat(64).parse().unwrap(),
            capability: tc_domain::Capability::Video,
            file_path: "series/x/clip.mp4".parse().unwrap(),
            media_json: r#"{"durationS":5.0}"#.into(),
            created_at: tc_domain::now(),
        };
        Db::open(&path).unwrap().cache_put(&entry).unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), migrations::latest_version());
        assert_eq!(db.cache_get(&entry.fingerprint).unwrap(), Some(entry));
    }

    #[test]
    fn timestamps_sort_as_text() {
        let early: Timestamp = "2026-11-25T22:00:00.100Z".parse().unwrap();
        let late: Timestamp = "2026-11-25T22:00:00.900Z".parse().unwrap();
        assert!(ts_to_sql(early) < ts_to_sql(late));
        assert_eq!(ts_to_sql(early), "2026-11-25T22:00:00.100000000Z");
        let now = tc_domain::now();
        assert_eq!(
            ts_to_sql(now).parse::<Timestamp>().unwrap(),
            now,
            "lossless"
        );
        let roundtrip: Timestamp = ts_to_sql(late).parse().unwrap();
        assert_eq!(roundtrip, late);
    }
}
