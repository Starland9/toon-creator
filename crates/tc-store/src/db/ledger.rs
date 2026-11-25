//! The `ledger` table: one row per billable generation that succeeded or was billed
//! (constitution III, data-model.md §6–§7).
//!
//! `spent(ep)` is the sum of `actual` when known, else `estimated`, over the episode's rows
//! ([`Db::sum_for_episode`]).

use rusqlite::Row;
use tc_domain::{Capability, EpisodeId, JobId, ProviderId, SeriesId, Timestamp, UsdMicros};

use super::{Db, DbError, parse_col, ts_to_sql};

/// A ledger row to insert (the id is assigned by the database).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLedgerEntry {
    /// Job that generated (and was billed for) the result.
    pub job_id: JobId,
    /// Episode charged.
    pub episode_id: EpisodeId,
    /// Series of that episode.
    pub series_id: SeriesId,
    /// What was generated.
    pub capability: Capability,
    /// Provider that billed.
    pub provider: ProviderId,
    /// Model at that provider.
    pub model: String,
    /// Estimated cost.
    pub estimated: UsdMicros,
    /// Actual cost, when the provider reports it.
    pub actual: Option<UsdMicros>,
    /// When the spend was recorded.
    pub created_at: Timestamp,
}

/// A stored ledger row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    /// Row id (increasing: insertion order).
    pub id: i64,
    /// Job that generated (and was billed for) the result.
    pub job_id: JobId,
    /// Episode charged.
    pub episode_id: EpisodeId,
    /// Series of that episode.
    pub series_id: SeriesId,
    /// What was generated.
    pub capability: Capability,
    /// Provider that billed.
    pub provider: ProviderId,
    /// Model at that provider.
    pub model: String,
    /// Estimated cost.
    pub estimated: UsdMicros,
    /// Actual cost, when the provider reports it.
    pub actual: Option<UsdMicros>,
    /// When the spend was recorded.
    pub created_at: Timestamp,
}

impl LedgerEntry {
    /// What this row counts for in `spent`: the actual cost when known, else the estimate.
    #[must_use]
    pub fn cost(&self) -> UsdMicros {
        self.actual.unwrap_or(self.estimated)
    }
}

const LEDGER_COLUMNS: &str = "id, job_id, episode_id, series_id, capability, provider, model, \
    estimated_micros, actual_micros, created_at";

fn entry_from_row(row: &Row<'_>) -> rusqlite::Result<LedgerEntry> {
    Ok(LedgerEntry {
        id: row.get(0)?,
        job_id: parse_col(row, 1)?,
        episode_id: parse_col(row, 2)?,
        series_id: parse_col(row, 3)?,
        capability: parse_col(row, 4)?,
        provider: parse_col(row, 5)?,
        model: row.get(6)?,
        estimated: UsdMicros::new(row.get(7)?),
        actual: row.get::<_, Option<i64>>(8)?.map(UsdMicros::new),
        created_at: parse_col(row, 9)?,
    })
}

impl Db {
    /// Appends a row to the ledger and returns its id.
    pub fn insert_entry(&self, entry: &NewLedgerEntry) -> Result<i64, DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO ledger (job_id, episode_id, series_id, capability, provider, model, \
                 estimated_micros, actual_micros, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    entry.job_id.to_string(),
                    entry.episode_id.to_string(),
                    entry.series_id.to_string(),
                    entry.capability.as_str(),
                    entry.provider.as_str(),
                    entry.model,
                    entry.estimated.micros(),
                    entry.actual.map(UsdMicros::micros),
                    ts_to_sql(entry.created_at),
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    /// The rows of an episode, oldest first.
    pub fn entries_for_episode(&self, episode_id: EpisodeId) -> Result<Vec<LedgerEntry>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {LEDGER_COLUMNS} FROM ledger WHERE episode_id = ?1 ORDER BY id"
            ))?;
            let rows = statement.query_map([episode_id.to_string()], entry_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// `(estimated_total, actual_or_estimated_total)` over the episode's rows: the sum of the
    /// estimates, and the sum where each row counts its actual cost when known (this second
    /// number is `spent(ep)`). Both are zero for an episode without rows.
    pub fn sum_for_episode(
        &self,
        episode_id: EpisodeId,
    ) -> Result<(UsdMicros, UsdMicros), DbError> {
        self.with_conn(|conn| {
            let (estimated, spent): (i64, i64) = conn.query_row(
                "SELECT COALESCE(SUM(estimated_micros), 0), \
                 COALESCE(SUM(COALESCE(actual_micros, estimated_micros)), 0) \
                 FROM ledger WHERE episode_id = ?1",
                [episode_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Ok((UsdMicros::new(estimated), UsdMicros::new(spent)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_entry(
        episode: EpisodeId,
        estimated: i64,
        actual: Option<i64>,
        created_at: &str,
    ) -> NewLedgerEntry {
        NewLedgerEntry {
            job_id: JobId::new(),
            episode_id: episode,
            series_id: SeriesId::new(),
            capability: Capability::Voice,
            provider: ProviderId::new("elevenlabs").unwrap(),
            model: "voice-model".into(),
            estimated: UsdMicros::new(estimated),
            actual: actual.map(UsdMicros::new),
            created_at: created_at.parse().unwrap(),
        }
    }

    #[test]
    fn insert_then_list_round_trips_every_column() {
        let db = Db::open_in_memory().unwrap();
        let episode = EpisodeId::new();
        let first = new_entry(
            episode,
            1_000_000,
            Some(900_000),
            "2026-11-25T10:00:00.123456789Z",
        );
        let second = new_entry(episode, 250_000, None, "2026-11-25T10:00:05Z");
        let id1 = db.insert_entry(&first).unwrap();
        let id2 = db.insert_entry(&second).unwrap();
        assert!(id2 > id1);

        let rows = db.entries_for_episode(episode).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, id1);
        assert_eq!(rows[0].job_id, first.job_id);
        assert_eq!(rows[0].series_id, first.series_id);
        assert_eq!(rows[0].capability, Capability::Voice);
        assert_eq!(rows[0].provider.as_str(), "elevenlabs");
        assert_eq!(rows[0].model, "voice-model");
        assert_eq!(rows[0].estimated, UsdMicros::new(1_000_000));
        assert_eq!(rows[0].actual, Some(UsdMicros::new(900_000)));
        assert_eq!(rows[0].created_at, first.created_at);
        assert_eq!(rows[1].id, id2);
        assert_eq!(rows[1].actual, None);
        assert_eq!(rows[0].cost(), UsdMicros::new(900_000));
        assert_eq!(rows[1].cost(), UsdMicros::new(250_000));
    }

    #[test]
    fn entries_are_scoped_to_their_episode() {
        let db = Db::open_in_memory().unwrap();
        let (a, b) = (EpisodeId::new(), EpisodeId::new());
        db.insert_entry(&new_entry(a, 1, None, "2026-11-25T10:00:00Z"))
            .unwrap();
        db.insert_entry(&new_entry(b, 2, None, "2026-11-25T10:00:00Z"))
            .unwrap();
        db.insert_entry(&new_entry(a, 4, None, "2026-11-25T10:00:00Z"))
            .unwrap();
        let of_a: Vec<_> = db
            .entries_for_episode(a)
            .unwrap()
            .iter()
            .map(|e| e.estimated.micros())
            .collect();
        assert_eq!(of_a, [1, 4]);
        assert!(db.entries_for_episode(EpisodeId::new()).unwrap().is_empty());
    }

    #[test]
    fn sums_use_the_actual_cost_when_known() {
        let db = Db::open_in_memory().unwrap();
        let ep = EpisodeId::new();
        let other = EpisodeId::new();
        for (estimated, actual) in [
            (1_000_000, Some(700_000)),
            (2_000_000, None),
            (500_000, Some(600_000)),
        ] {
            db.insert_entry(&new_entry(ep, estimated, actual, "2026-11-25T10:00:00Z"))
                .unwrap();
        }
        db.insert_entry(&new_entry(other, 9_000_000, None, "2026-11-25T10:00:00Z"))
            .unwrap();
        let (estimated, spent) = db.sum_for_episode(ep).unwrap();
        assert_eq!(estimated, UsdMicros::new(3_500_000));
        // 0.70 (actual) + 2.00 (estimate, actual unknown) + 0.60 (actual, above its estimate).
        assert_eq!(spent, UsdMicros::new(3_300_000));
    }

    #[test]
    fn sums_of_an_empty_episode_are_zero() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(
            db.sum_for_episode(EpisodeId::new()).unwrap(),
            (UsdMicros::ZERO, UsdMicros::ZERO)
        );
    }

    #[test]
    fn a_zero_actual_cost_counts_as_zero_not_as_unknown() {
        let db = Db::open_in_memory().unwrap();
        let ep = EpisodeId::new();
        db.insert_entry(&new_entry(ep, 1_000_000, Some(0), "2026-11-25T10:00:00Z"))
            .unwrap();
        assert_eq!(
            db.sum_for_episode(ep).unwrap(),
            (UsdMicros::new(1_000_000), UsdMicros::ZERO)
        );
    }

    #[test]
    fn the_ledger_outlives_its_jobs() {
        // No foreign key: pruning old jobs must never erase spending history.
        let db = Db::open_in_memory().unwrap();
        let ep = EpisodeId::new();
        db.insert_entry(&new_entry(ep, 5, None, "2026-11-25T10:00:00Z"))
            .unwrap();
        assert_eq!(db.entries_for_episode(ep).unwrap().len(), 1);
    }
}
