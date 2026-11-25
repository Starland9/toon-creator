//! The `uploads` table: files already uploaded to a provider's temporary storage (for example the
//! reference image of an image-to-video request), keyed by the BLAKE3 hash of the file content so
//! that the same file is not uploaded twice while its URL is still valid.
//!
//! The primary key is the content hash alone (one row per file): a caller that uploads the same
//! file to several providers must compare [`UploadEntry::provider`] with its own.

use rusqlite::{OptionalExtension, Row};
use tc_domain::{ProviderId, Timestamp};

use super::{Db, DbError, parse_col, ts_to_sql};

/// One uploaded file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadEntry {
    /// Primary key: hex BLAKE3 of the file content.
    pub blake3: String,
    /// Provider that holds the file.
    pub provider: ProviderId,
    /// URL of the uploaded file at that provider.
    pub url: String,
    /// When the URL stops working.
    pub expires_at: Timestamp,
}

fn entry_from_row(row: &Row<'_>) -> rusqlite::Result<UploadEntry> {
    Ok(UploadEntry {
        blake3: row.get(0)?,
        provider: parse_col(row, 1)?,
        url: row.get(2)?,
        expires_at: parse_col(row, 3)?,
    })
}

impl Db {
    /// The upload of this content if its URL is still valid at `now` (`expires_at > now`).
    /// An expired row is not returned (and stays until [`Db::upload_put`] replaces it).
    pub fn upload_get_valid(
        &self,
        blake3: &str,
        now: Timestamp,
    ) -> Result<Option<UploadEntry>, DbError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT blake3, provider, url, expires_at FROM uploads \
                     WHERE blake3 = ?1 AND expires_at > ?2",
                    rusqlite::params![blake3, ts_to_sql(now)],
                    entry_from_row,
                )
                .optional()?)
        })
    }

    /// Records an upload, replacing the row of the same content if there is one.
    pub fn upload_put(&self, entry: &UploadEntry) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO uploads (blake3, provider, url, expires_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT (blake3) DO UPDATE SET provider = excluded.provider, \
                 url = excluded.url, expires_at = excluded.expires_at",
                rusqlite::params![
                    entry.blake3,
                    entry.provider.as_str(),
                    entry.url,
                    ts_to_sql(entry.expires_at),
                ],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn upload(expires_at: &str) -> UploadEntry {
        UploadEntry {
            blake3: blake3::hash(b"reference image bytes").to_hex().to_string(),
            provider: ProviderId::new("fal").unwrap(),
            url: "https://v3.fal.media/files/abc/ref.png".into(),
            expires_at: ts(expires_at),
        }
    }

    #[test]
    fn unknown_content_is_a_miss() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(
            db.upload_get_valid("deadbeef", ts("2026-11-25T10:00:00Z"))
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_valid_upload_is_returned_until_it_expires() {
        let db = Db::open_in_memory().unwrap();
        let entry = upload("2026-11-25T12:00:00Z");
        db.upload_put(&entry).unwrap();
        for now in ["2026-11-25T10:00:00Z", "2026-11-25T11:59:59.999Z"] {
            assert_eq!(
                db.upload_get_valid(&entry.blake3, ts(now)).unwrap(),
                Some(entry.clone()),
                "{now}"
            );
        }
        // Exactly at expiry, and after: no longer valid.
        for now in [
            "2026-11-25T12:00:00Z",
            "2026-11-25T12:00:00.001Z",
            "2027-01-01T00:00:00Z",
        ] {
            assert_eq!(
                db.upload_get_valid(&entry.blake3, ts(now)).unwrap(),
                None,
                "{now}"
            );
        }
    }

    #[test]
    fn putting_again_refreshes_the_url_and_expiry() {
        let db = Db::open_in_memory().unwrap();
        let old = upload("2026-11-25T12:00:00Z");
        db.upload_put(&old).unwrap();
        let mut renewed = old.clone();
        renewed.url = "https://v3.fal.media/files/def/ref.png".into();
        renewed.expires_at = ts("2026-11-26T12:00:00Z");
        db.upload_put(&renewed).unwrap();
        let now = ts("2026-11-25T13:00:00Z");
        assert_eq!(
            db.upload_get_valid(&old.blake3, now).unwrap(),
            Some(renewed)
        );
    }

    #[test]
    fn expiry_comparison_is_chronological_across_precisions() {
        let db = Db::open_in_memory().unwrap();
        let entry = upload("2026-11-25T12:00:00.5Z");
        db.upload_put(&entry).unwrap();
        assert!(
            db.upload_get_valid(&entry.blake3, ts("2026-11-25T12:00:00Z"))
                .unwrap()
                .is_some()
        );
        assert!(
            db.upload_get_valid(&entry.blake3, ts("2026-11-25T12:00:00.6Z"))
                .unwrap()
                .is_none()
        );
    }
}
