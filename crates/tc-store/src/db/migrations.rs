//! Schema migrations, tracked by `PRAGMA user_version`.
//!
//! `MIGRATIONS[n]` upgrades a database from version `n` to `n + 1`. Each migration runs in its own
//! transaction together with the bump of `user_version`, so a crash leaves the database at a
//! consistent version. Migrations are append-only: never edit a released one, add the next.
//!
//! A database whose version is higher than [`latest_version`] was written by a newer application
//! and is refused ([`DbError::UnsupportedSchema`]) rather than risk corrupting it.

use rusqlite::Connection;

use super::DbError;

/// Version 1: `jobs`, `ledger`, `cache` (data-model.md §6) and `uploads`.
///
/// Money columns are `INTEGER` micro-dollars. No foreign keys between the tables: the ledger must
/// outlive the pruning of old jobs. `STRICT` makes SQLite reject a value of the wrong type.
const V1: &str = "
CREATE TABLE jobs (
    id               TEXT PRIMARY KEY NOT NULL,
    episode_id       TEXT NOT NULL,
    series_id        TEXT NOT NULL,
    shot_id          TEXT,
    capability       TEXT NOT NULL,
    provider         TEXT NOT NULL,
    model            TEXT NOT NULL,
    fingerprint      TEXT NOT NULL,
    request_json     TEXT NOT NULL,
    state            TEXT NOT NULL CHECK (state IN (
        'queued', 'submitting', 'submitted', 'running', 'downloading',
        'succeeded', 'failed', 'cancelled', 'needs_attention')),
    attempts         INTEGER NOT NULL DEFAULT 0,
    remote_json      TEXT,
    estimated_micros INTEGER NOT NULL,
    actual_micros    INTEGER,
    error_kind       TEXT,
    error_message    TEXT,
    result_take_id   TEXT,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL
) STRICT;
CREATE INDEX jobs_episode_id ON jobs (episode_id);
CREATE INDEX jobs_state ON jobs (state);
CREATE INDEX jobs_fingerprint ON jobs (fingerprint);

CREATE TABLE ledger (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id           TEXT NOT NULL,
    episode_id       TEXT NOT NULL,
    series_id        TEXT NOT NULL,
    capability       TEXT NOT NULL,
    provider         TEXT NOT NULL,
    model            TEXT NOT NULL,
    estimated_micros INTEGER NOT NULL,
    actual_micros    INTEGER,
    created_at       TEXT NOT NULL
) STRICT;
CREATE INDEX ledger_episode_id ON ledger (episode_id);

CREATE TABLE cache (
    fingerprint TEXT PRIMARY KEY NOT NULL,
    capability  TEXT NOT NULL,
    file_path   TEXT NOT NULL,
    media_json  TEXT NOT NULL,
    created_at  TEXT NOT NULL
) STRICT;

CREATE TABLE uploads (
    blake3     TEXT PRIMARY KEY NOT NULL,
    provider   TEXT NOT NULL,
    url        TEXT NOT NULL,
    expires_at TEXT NOT NULL
) STRICT;
";

/// Every migration, in order.
pub const MIGRATIONS: &[&str] = &[V1];

/// The schema version written by this build (`user_version` after all migrations).
#[must_use]
pub fn latest_version() -> u32 {
    u32::try_from(MIGRATIONS.len()).expect("fewer than 2^32 migrations")
}

/// Brings `conn` up to [`latest_version`].
pub fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    migrate_with(conn, MIGRATIONS)
}

pub(crate) fn migrate_with(conn: &mut Connection, migrations: &[&str]) -> Result<(), DbError> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let supported = u32::try_from(migrations.len()).expect("fewer than 2^32 migrations");
    if current > supported {
        return Err(DbError::UnsupportedSchema {
            found: current,
            supported,
        });
    }
    for (index, sql) in migrations.iter().enumerate().skip(current as usize) {
        let transaction = conn.transaction()?;
        transaction.execute_batch(sql)?;
        let version = u32::try_from(index + 1).expect("fewer than 2^32 migrations");
        transaction.pragma_update(None, "user_version", version)?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(conn: &Connection) -> u32 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    fn names(conn: &Connection, kind: &str) -> Vec<String> {
        let mut statement = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = ?1 AND name NOT LIKE 'sqlite_%' \
                 ORDER BY name",
            )
            .unwrap();
        statement
            .query_map([kind], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn columns(conn: &Connection, table: &str) -> Vec<(String, String, bool)> {
        let mut statement = conn
            .prepare(&format!(
                "SELECT name, type, \"notnull\" FROM pragma_table_info('{table}')"
            ))
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? == 1))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn fresh_database_gets_the_full_schema() {
        let mut conn = Connection::open_in_memory().unwrap();
        assert_eq!(version(&conn), 0);
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn), latest_version());
        assert_eq!(
            names(&conn, "table"),
            ["cache", "jobs", "ledger", "uploads"]
        );
        assert_eq!(
            names(&conn, "index")
                .into_iter()
                .filter(|n| !n.starts_with("sqlite_"))
                .collect::<Vec<_>>(),
            [
                "jobs_episode_id",
                "jobs_fingerprint",
                "jobs_state",
                "ledger_episode_id"
            ]
        );
    }

    #[test]
    fn columns_follow_the_data_model() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        let jobs: Vec<String> = columns(&conn, "jobs").into_iter().map(|c| c.0).collect();
        assert_eq!(
            jobs,
            [
                "id",
                "episode_id",
                "series_id",
                "shot_id",
                "capability",
                "provider",
                "model",
                "fingerprint",
                "request_json",
                "state",
                "attempts",
                "remote_json",
                "estimated_micros",
                "actual_micros",
                "error_kind",
                "error_message",
                "result_take_id",
                "created_at",
                "updated_at"
            ]
        );
        let ledger: Vec<String> = columns(&conn, "ledger").into_iter().map(|c| c.0).collect();
        assert_eq!(
            ledger,
            [
                "id",
                "job_id",
                "episode_id",
                "series_id",
                "capability",
                "provider",
                "model",
                "estimated_micros",
                "actual_micros",
                "created_at"
            ]
        );
        let cache: Vec<String> = columns(&conn, "cache").into_iter().map(|c| c.0).collect();
        assert_eq!(
            cache,
            [
                "fingerprint",
                "capability",
                "file_path",
                "media_json",
                "created_at"
            ]
        );
        let uploads = columns(&conn, "uploads");
        assert_eq!(
            uploads,
            [
                ("blake3".to_owned(), "TEXT".to_owned(), true),
                ("provider".to_owned(), "TEXT".to_owned(), true),
                ("url".to_owned(), "TEXT".to_owned(), true),
                ("expires_at".to_owned(), "TEXT".to_owned(), true),
            ]
        );
        // Money is stored as integers.
        for (name, kind, _) in columns(&conn, "jobs") {
            if name.ends_with("_micros") {
                assert_eq!(kind, "INTEGER", "{name}");
            }
        }
    }

    #[test]
    fn migrating_twice_is_a_no_op() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        conn.execute(
            "INSERT INTO cache VALUES ('f', 'Image', 'a/b.png', '{}', '2026-01-01T00:00:00.000Z')",
            [],
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM cache", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        assert_eq!(version(&conn), latest_version());
    }

    #[test]
    fn a_newer_database_is_refused_and_left_alone() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        conn.pragma_update(None, "user_version", latest_version() + 1)
            .unwrap();
        let error = migrate(&mut conn).unwrap_err();
        assert!(
            matches!(error, DbError::UnsupportedSchema { found, supported }
                if found == latest_version() + 1 && supported == latest_version()),
            "{error:?}"
        );
        assert_eq!(version(&conn), latest_version() + 1);
    }

    #[test]
    fn upgrades_apply_only_the_missing_migrations() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate_with(&mut conn, &[V1]).unwrap();
        conn.execute(
            "INSERT INTO uploads VALUES ('h', 'fal', 'https://x', '2030-01-01T00:00:00.000Z')",
            [],
        )
        .unwrap();
        let v2 = "ALTER TABLE uploads ADD COLUMN size_bytes INTEGER";
        migrate_with(&mut conn, &[V1, v2]).unwrap();
        assert_eq!(version(&conn), 2);
        let size: Option<i64> = conn
            .query_row(
                "SELECT size_bytes FROM uploads WHERE blake3 = 'h'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(size, None, "existing rows survive the upgrade");
    }

    #[test]
    fn a_failing_migration_rolls_back_and_keeps_the_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate_with(&mut conn, &[V1]).unwrap();
        let broken = "CREATE TABLE half_done (x INTEGER); THIS IS NOT SQL;";
        assert!(migrate_with(&mut conn, &[V1, broken]).is_err());
        assert_eq!(version(&conn), 1);
        assert!(!names(&conn, "table").contains(&"half_done".to_owned()));
    }

    #[test]
    fn wrong_typed_values_are_rejected_by_strict_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        let result = conn.execute(
            "INSERT INTO ledger (job_id, episode_id, series_id, capability, provider, model, \
             estimated_micros, created_at) VALUES ('j', 'e', 's', 'Image', 'fal', 'm', 'cheap', 't')",
            [],
        );
        assert!(result.is_err());
    }
}
