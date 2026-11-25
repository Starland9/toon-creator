//! The `cache` table: results already paid for, by content fingerprint (constitution III).
//!
//! An identical request (same fingerprint) reuses the cached file instead of being paid twice.
//! The fingerprint itself is computed by the engine (BLAKE3 of the canonical request).

use rusqlite::{OptionalExtension, Row};
use tc_domain::{AssetPath, Capability, Fingerprint, Timestamp};

use super::{Db, DbError, parse_col, ts_to_sql};

/// One cached result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    /// Primary key: content fingerprint of the request.
    pub fingerprint: Fingerprint,
    /// What was generated.
    pub capability: Capability,
    /// The cached file, relative to the workspace folder.
    pub file_path: AssetPath,
    /// Media metadata (duration, dimensions…) as JSON text.
    pub media_json: String,
    /// When the result was cached.
    pub created_at: Timestamp,
}

fn entry_from_row(row: &Row<'_>) -> rusqlite::Result<CacheEntry> {
    Ok(CacheEntry {
        fingerprint: parse_col(row, 0)?,
        capability: parse_col(row, 1)?,
        file_path: parse_col(row, 2)?,
        media_json: row.get(3)?,
        created_at: parse_col(row, 4)?,
    })
}

impl Db {
    /// The cached result of a request, if any.
    pub fn cache_get(&self, fingerprint: &Fingerprint) -> Result<Option<CacheEntry>, DbError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT fingerprint, capability, file_path, media_json, created_at \
                     FROM cache WHERE fingerprint = ?1",
                    [fingerprint.as_str()],
                    entry_from_row,
                )
                .optional()?)
        })
    }

    /// Records a result, replacing the entry of the same fingerprint if there is one (e.g. the
    /// cached file went missing and was generated again).
    pub fn cache_put(&self, entry: &CacheEntry) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO cache (fingerprint, capability, file_path, media_json, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT (fingerprint) DO UPDATE SET capability = excluded.capability, \
                 file_path = excluded.file_path, media_json = excluded.media_json, \
                 created_at = excluded.created_at",
                rusqlite::params![
                    entry.fingerprint.as_str(),
                    entry.capability.as_str(),
                    entry.file_path.as_str(),
                    entry.media_json,
                    ts_to_sql(entry.created_at),
                ],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(fingerprint_char: char, path: &str) -> CacheEntry {
        CacheEntry {
            fingerprint: Fingerprint::new(fingerprint_char.to_string().repeat(64)).unwrap(),
            capability: Capability::Image,
            file_path: path.parse().unwrap(),
            media_json: r#"{"width":1080,"height":1920}"#.into(),
            created_at: tc_domain::now(),
        }
    }

    #[test]
    fn miss_then_hit() {
        let db = Db::open_in_memory().unwrap();
        let cached = entry('a', "series/x/episodes/y/takes/s/keyframe-t.png");
        assert_eq!(db.cache_get(&cached.fingerprint).unwrap(), None);
        db.cache_put(&cached).unwrap();
        assert_eq!(db.cache_get(&cached.fingerprint).unwrap(), Some(cached));
    }

    #[test]
    fn entries_are_keyed_by_fingerprint() {
        let db = Db::open_in_memory().unwrap();
        let (a, b) = (entry('a', "one.png"), entry('b', "two.png"));
        db.cache_put(&a).unwrap();
        db.cache_put(&b).unwrap();
        assert_eq!(
            db.cache_get(&a.fingerprint)
                .unwrap()
                .unwrap()
                .file_path
                .as_str(),
            "one.png"
        );
        assert_eq!(
            db.cache_get(&b.fingerprint)
                .unwrap()
                .unwrap()
                .file_path
                .as_str(),
            "two.png"
        );
    }

    #[test]
    fn putting_the_same_fingerprint_again_replaces_the_entry() {
        let db = Db::open_in_memory().unwrap();
        let first = entry('c', "old.png");
        let mut second = entry('c', "new.png");
        second.capability = Capability::Video;
        db.cache_put(&first).unwrap();
        db.cache_put(&second).unwrap();
        assert_eq!(db.cache_get(&first.fingerprint).unwrap(), Some(second));
        let rows: i64 = db
            .with_conn(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM cache", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn a_stored_path_that_escapes_the_workspace_is_reported() {
        let db = Db::open_in_memory().unwrap();
        let cached = entry('d', "ok.png");
        db.cache_put(&cached).unwrap();
        db.with_conn(|conn| {
            conn.execute("UPDATE cache SET file_path = '../../etc/passwd'", [])?;
            Ok(())
        })
        .unwrap();
        assert!(db.cache_get(&cached.fingerprint).is_err());
    }
}
