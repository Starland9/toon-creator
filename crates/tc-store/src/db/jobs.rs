//! The `jobs` table: the persisted generation queue (data-model.md §6).
//!
//! State changes are **optimistic**: [`Db::update_job_state`] only applies when the job is still in
//! one of the expected states, in a single `UPDATE … WHERE state IN (…)`, so that two workers (or
//! a worker and a cancellation) can never both win the same transition.

use std::fmt;
use std::str::FromStr;

use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use tc_domain::{
    Capability, EpisodeId, Fingerprint, JobId, ProviderId, SeriesId, ShotId, TakeId, Timestamp,
    UsdMicros,
};

use super::{Db, DbError, parse_col, parse_opt_col, ts_to_sql};

/// State of a job. Stored (and serialized) as snake_case text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Waiting for a worker (also: back after a transient error).
    Queued,
    /// The submission request is being sent.
    Submitting,
    /// The provider accepted the job.
    Submitted,
    /// The provider is working on it.
    Running,
    /// The result is being downloaded.
    Downloading,
    /// Done: the result is a take.
    Succeeded,
    /// Definitive failure.
    Failed,
    /// Cancelled by the user.
    Cancelled,
    /// Ambiguous outcome (billing uncertain): never retried automatically.
    NeedsAttention,
}

impl JobState {
    /// Every state.
    pub const ALL: [Self; 9] = [
        Self::Queued,
        Self::Submitting,
        Self::Submitted,
        Self::Running,
        Self::Downloading,
        Self::Succeeded,
        Self::Failed,
        Self::Cancelled,
        Self::NeedsAttention,
    ];

    /// The states from `queued` to `downloading`: the ones to recover after a restart. Money is
    /// reserved for these jobs and for `needs_attention` ones (`reserved(ep)`, data-model.md §7;
    /// a `needs_attention` job is not recovered: the user decides).
    pub const ACTIVE: [Self; 5] = [
        Self::Queued,
        Self::Submitting,
        Self::Submitted,
        Self::Running,
        Self::Downloading,
    ];

    /// The stored text (`needs_attention`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Submitting => "submitting",
            Self::Submitted => "submitted",
            Self::Running => "running",
            Self::Downloading => "downloading",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::NeedsAttention => "needs_attention",
        }
    }

    /// `true` for `queued … downloading`.
    #[must_use]
    pub fn is_active(self) -> bool {
        Self::ACTIVE.contains(&self)
    }

    /// `true` for the states a job never leaves on its own: `succeeded`, `failed`, `cancelled`.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

impl fmt::Display for JobState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Unknown job state text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown job state {0:?}")]
pub struct UnknownJobState(pub String);

impl FromStr for JobState {
    type Err = UnknownJobState;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|state| state.as_str() == s)
            .ok_or_else(|| UnknownJobState(s.to_owned()))
    }
}

/// One row of `jobs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    /// Primary key.
    pub id: JobId,
    /// Episode the job belongs to.
    pub episode_id: EpisodeId,
    /// Series of that episode.
    pub series_id: SeriesId,
    /// Shot concerned; `None` for script and music jobs.
    pub shot_id: Option<ShotId>,
    /// What is generated.
    pub capability: Capability,
    /// Provider that generates it.
    pub provider: ProviderId,
    /// Model at that provider.
    pub model: String,
    /// Content fingerprint of the request (cache key).
    pub fingerprint: Fingerprint,
    /// Generic request as JSON text, **without any secret**.
    pub request_json: String,
    /// Current state.
    pub state: JobState,
    /// Number of submission attempts so far.
    pub attempts: u32,
    /// Identifiers at the provider (request id, status and result URLs) as JSON text. Once set,
    /// the job is never submitted again: only polled and downloaded.
    pub remote_json: Option<String>,
    /// Estimated cost, reserved against the budget while the job is active.
    pub estimated: UsdMicros,
    /// Actual cost once known.
    pub actual: Option<UsdMicros>,
    /// `ProviderErrorKind` name of the last error.
    pub error_kind: Option<String>,
    /// Human-readable last error (secrets masked).
    pub error_message: Option<String>,
    /// Take created from the result.
    pub result_take_id: Option<TakeId>,
    /// Creation time.
    pub created_at: Timestamp,
    /// Last modification time.
    pub updated_at: Timestamp,
}

/// What to do with the error columns when changing a state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ErrorPatch {
    /// Leave them as they are.
    #[default]
    Keep,
    /// Set them to NULL (e.g. a retry succeeded).
    Clear,
    /// Record an error.
    Set {
        /// `ProviderErrorKind` name.
        kind: String,
        /// Readable message, secrets masked.
        message: String,
    },
}

/// Extra columns changed together with a state in [`Db::update_job_state`]. The default patch
/// changes nothing but the state and `updated_at`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobPatch {
    /// Add one to `attempts`.
    pub increment_attempts: bool,
    /// Set `remote_json`.
    pub remote_json: Option<String>,
    /// Set `actual_micros`.
    pub actual: Option<UsdMicros>,
    /// Set `result_take_id`.
    pub result_take_id: Option<TakeId>,
    /// Error columns.
    pub error: ErrorPatch,
}

impl JobPatch {
    /// A patch that changes nothing besides the state.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Also adds one to `attempts`.
    #[must_use]
    pub fn with_attempt(mut self) -> Self {
        self.increment_attempts = true;
        self
    }

    /// Also stores the provider identifiers.
    #[must_use]
    pub fn with_remote(mut self, remote_json: impl Into<String>) -> Self {
        self.remote_json = Some(remote_json.into());
        self
    }

    /// Also stores the actual cost.
    #[must_use]
    pub fn with_actual(mut self, actual: UsdMicros) -> Self {
        self.actual = Some(actual);
        self
    }

    /// Also stores the resulting take.
    #[must_use]
    pub fn with_result_take(mut self, take: TakeId) -> Self {
        self.result_take_id = Some(take);
        self
    }

    /// Also records an error.
    #[must_use]
    pub fn with_error(mut self, kind: impl Into<String>, message: impl Into<String>) -> Self {
        self.error = ErrorPatch::Set {
            kind: kind.into(),
            message: message.into(),
        };
        self
    }

    /// Also clears the error columns.
    #[must_use]
    pub fn clearing_error(mut self) -> Self {
        self.error = ErrorPatch::Clear;
        self
    }
}

/// Filter of [`Db::list_jobs`]; the default matches every job.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobFilter {
    /// Only the jobs of this episode.
    pub episode_id: Option<EpisodeId>,
    /// Only the jobs in one of these states (empty = any state).
    pub states: Vec<JobState>,
}

impl JobFilter {
    /// Every job of an episode.
    #[must_use]
    pub fn episode(episode_id: EpisodeId) -> Self {
        Self {
            episode_id: Some(episode_id),
            states: Vec::new(),
        }
    }

    /// Every job in a state.
    #[must_use]
    pub fn state(state: JobState) -> Self {
        Self {
            episode_id: None,
            states: vec![state],
        }
    }

    /// Restricts the filter to these states.
    #[must_use]
    pub fn in_states(mut self, states: &[JobState]) -> Self {
        self.states = states.to_vec();
        self
    }
}

const JOB_COLUMNS: &str = "id, episode_id, series_id, shot_id, capability, provider, model, \
    fingerprint, request_json, state, attempts, remote_json, estimated_micros, actual_micros, \
    error_kind, error_message, result_take_id, created_at, updated_at";

fn job_from_row(row: &Row<'_>) -> rusqlite::Result<JobRecord> {
    Ok(JobRecord {
        id: parse_col(row, 0)?,
        episode_id: parse_col(row, 1)?,
        series_id: parse_col(row, 2)?,
        shot_id: parse_opt_col(row, 3)?,
        capability: parse_col(row, 4)?,
        provider: parse_col(row, 5)?,
        model: row.get(6)?,
        fingerprint: parse_col(row, 7)?,
        request_json: row.get(8)?,
        state: parse_col(row, 9)?,
        attempts: row.get(10)?,
        remote_json: row.get(11)?,
        estimated: UsdMicros::new(row.get(12)?),
        actual: row.get::<_, Option<i64>>(13)?.map(UsdMicros::new),
        error_kind: row.get(14)?,
        error_message: row.get(15)?,
        result_take_id: parse_opt_col(row, 16)?,
        created_at: parse_col(row, 17)?,
        updated_at: parse_col(row, 18)?,
    })
}

fn text(value: impl ToString) -> Value {
    Value::Text(value.to_string())
}

fn opt_text(value: Option<impl ToString>) -> Value {
    value.map_or(Value::Null, text)
}

/// `?n, ?n+1, …` for `count` values starting at parameter number `first`.
fn placeholders(first: usize, count: usize) -> String {
    (first..first + count)
        .map(|n| format!("?{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Db {
    /// Inserts a job. Fails if the id already exists.
    pub fn insert_job(&self, job: &JobRecord) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO jobs ({JOB_COLUMNS}) VALUES ({})",
                    placeholders(1, 19)
                ),
                rusqlite::params![
                    job.id.to_string(),
                    job.episode_id.to_string(),
                    job.series_id.to_string(),
                    job.shot_id.map(|id| id.to_string()),
                    job.capability.as_str(),
                    job.provider.as_str(),
                    job.model,
                    job.fingerprint.as_str(),
                    job.request_json,
                    job.state.as_str(),
                    job.attempts,
                    job.remote_json,
                    job.estimated.micros(),
                    job.actual.map(UsdMicros::micros),
                    job.error_kind,
                    job.error_message,
                    job.result_take_id.map(|id| id.to_string()),
                    ts_to_sql(job.created_at),
                    ts_to_sql(job.updated_at),
                ],
            )?;
            Ok(())
        })
    }

    /// The job with this id, if any.
    pub fn get_job(&self, id: JobId) -> Result<Option<JobRecord>, DbError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id = ?1"),
                    [id.to_string()],
                    job_from_row,
                )
                .optional()?)
        })
    }

    /// Moves a job to `to`, **only if** its current state is one of `from_states`, applying
    /// `patch` in the same statement and bumping `updated_at`.
    ///
    /// Returns `true` when the job was updated, `false` when it does not exist or was in another
    /// state (somebody else changed it first): the caller must then give up on that transition.
    pub fn update_job_state(
        &self,
        id: JobId,
        from_states: &[JobState],
        to: JobState,
        patch: &JobPatch,
    ) -> Result<bool, DbError> {
        if from_states.is_empty() {
            return Ok(false);
        }
        let (clear_error, error_kind, error_message) = match &patch.error {
            ErrorPatch::Keep => (false, None, None),
            ErrorPatch::Clear => (true, None, None),
            ErrorPatch::Set { kind, message } => (false, Some(kind.clone()), Some(message.clone())),
        };
        let mut params: Vec<Value> = vec![
            text(to),
            text(ts_to_sql(tc_domain::now())),
            Value::Integer(i64::from(patch.increment_attempts)),
            opt_text(patch.remote_json.as_ref()),
            patch
                .actual
                .map_or(Value::Null, |actual| Value::Integer(actual.micros())),
            Value::Integer(i64::from(clear_error)),
            opt_text(error_kind),
            opt_text(error_message),
            opt_text(patch.result_take_id),
            text(id),
        ];
        params.extend(from_states.iter().map(text));
        let sql = format!(
            "UPDATE jobs SET state = ?1, updated_at = ?2, attempts = attempts + ?3, \
             remote_json = COALESCE(?4, remote_json), \
             actual_micros = COALESCE(?5, actual_micros), \
             error_kind = CASE WHEN ?6 THEN NULL ELSE COALESCE(?7, error_kind) END, \
             error_message = CASE WHEN ?6 THEN NULL ELSE COALESCE(?8, error_message) END, \
             result_take_id = COALESCE(?9, result_take_id) \
             WHERE id = ?10 AND state IN ({})",
            placeholders(11, from_states.len())
        );
        self.with_conn(|conn| {
            let changed = conn.execute(&sql, rusqlite::params_from_iter(params))?;
            Ok(changed > 0)
        })
    }

    /// Stores the provider identifiers of a job (state unchanged). `false` if the job is unknown.
    pub fn set_remote(&self, id: JobId, remote_json: &str) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE jobs SET remote_json = ?1, updated_at = ?2 WHERE id = ?3",
                rusqlite::params![remote_json, ts_to_sql(tc_domain::now()), id.to_string()],
            )?;
            Ok(changed > 0)
        })
    }

    /// Stores the resulting take and, when known, the actual cost (state unchanged). `false` if
    /// the job is unknown.
    pub fn set_result(
        &self,
        id: JobId,
        take: TakeId,
        actual: Option<UsdMicros>,
    ) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE jobs SET result_take_id = ?1, \
                 actual_micros = COALESCE(?2, actual_micros), updated_at = ?3 WHERE id = ?4",
                rusqlite::params![
                    take.to_string(),
                    actual.map(UsdMicros::micros),
                    ts_to_sql(tc_domain::now()),
                    id.to_string()
                ],
            )?;
            Ok(changed > 0)
        })
    }

    /// Records the last error of a job (state unchanged). `false` if the job is unknown.
    pub fn set_error(&self, id: JobId, kind: &str, message: &str) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE jobs SET error_kind = ?1, error_message = ?2, updated_at = ?3 \
                 WHERE id = ?4",
                rusqlite::params![kind, message, ts_to_sql(tc_domain::now()), id.to_string()],
            )?;
            Ok(changed > 0)
        })
    }

    /// Adds one to `attempts` and returns the new value (`None` if the job is unknown).
    pub fn increment_attempts(&self, id: JobId) -> Result<Option<u32>, DbError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "UPDATE jobs SET attempts = attempts + 1, updated_at = ?1 WHERE id = ?2 \
                     RETURNING attempts",
                    rusqlite::params![ts_to_sql(tc_domain::now()), id.to_string()],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// The jobs matching `filter`, oldest first.
    pub fn list_jobs(&self, filter: &JobFilter) -> Result<Vec<JobRecord>, DbError> {
        let mut conditions: Vec<String> = Vec::new();
        let mut params: Vec<Value> = Vec::new();
        if let Some(episode) = filter.episode_id {
            params.push(text(episode));
            conditions.push(format!("episode_id = ?{}", params.len()));
        }
        if !filter.states.is_empty() {
            let first = params.len() + 1;
            params.extend(filter.states.iter().map(text));
            conditions.push(format!(
                "state IN ({})",
                placeholders(first, filter.states.len())
            ));
        }
        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        let sql = format!("SELECT {JOB_COLUMNS} FROM jobs{where_clause} ORDER BY created_at, id");
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map(rusqlite::params_from_iter(params), job_from_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// The jobs to look at after a restart: every job in `queued … downloading`, oldest first.
    /// The engine applies the recovery rules (data-model.md §6): a job with `remote_json` is
    /// polled or re-downloaded and **never** submitted again; `submitting` becomes
    /// `needs_attention`; `queued` runs normally.
    pub fn jobs_to_recover(&self) -> Result<Vec<JobRecord>, DbError> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM jobs WHERE state IN ({}) ORDER BY created_at, id",
            placeholders(1, JobState::ACTIVE.len())
        );
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map(
                rusqlite::params_from_iter(JobState::ACTIVE.iter().map(text)),
                job_from_row,
            )?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }

    /// Sum of the estimates of the episode's jobs in `queued … downloading` **and** in
    /// `needs_attention`: the money that is committed but not yet in the ledger
    /// (`reserved(ep)`, data-model.md §7). An ambiguous call may have been billed, so it counts
    /// until the user resolves it (retry = active again, abandon = released).
    pub fn reserved_for_episode(&self, episode_id: EpisodeId) -> Result<UsdMicros, DbError> {
        let reserved_states: Vec<JobState> = JobState::ACTIVE
            .into_iter()
            .chain([JobState::NeedsAttention])
            .collect();
        // A job that already has its ledger row (billed, still `downloading` while its
        // completion handler runs) is counted by the ledger: never twice.
        let sql = format!(
            "SELECT COALESCE(SUM(estimated_micros), 0) FROM jobs \
             WHERE episode_id = ?1 AND state IN ({}) \
             AND id NOT IN (SELECT job_id FROM ledger WHERE episode_id = ?1)",
            placeholders(2, reserved_states.len())
        );
        let params = std::iter::once(text(episode_id)).chain(reserved_states.iter().map(text));
        self.with_conn(|conn| {
            let micros: i64 =
                conn.query_row(&sql, rusqlite::params_from_iter(params), |row| row.get(0))?;
            Ok(UsdMicros::new(micros))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    fn job(episode: EpisodeId, state: JobState, estimated: i64) -> JobRecord {
        let now: Timestamp = tc_domain::now();
        JobRecord {
            id: JobId::new(),
            episode_id: episode,
            series_id: SeriesId::new(),
            shot_id: Some(ShotId::new()),
            capability: Capability::Video,
            provider: ProviderId::new("fal").unwrap(),
            model: "some/model".into(),
            fingerprint: Fingerprint::new("0".repeat(64)).unwrap(),
            request_json: r#"{"prompt":"a cat"}"#.into(),
            state,
            attempts: 0,
            remote_json: None,
            estimated: UsdMicros::new(estimated),
            actual: None,
            error_kind: None,
            error_message: None,
            result_take_id: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn db_with(jobs: &[&JobRecord]) -> Db {
        let db = Db::open_in_memory().unwrap();
        for job in jobs {
            db.insert_job(job).unwrap();
        }
        db
    }

    // ------------------------------------------------------------- state enum

    #[test]
    fn states_are_snake_case_text() {
        let expected = [
            (JobState::Queued, "queued"),
            (JobState::Submitting, "submitting"),
            (JobState::Submitted, "submitted"),
            (JobState::Running, "running"),
            (JobState::Downloading, "downloading"),
            (JobState::Succeeded, "succeeded"),
            (JobState::Failed, "failed"),
            (JobState::Cancelled, "cancelled"),
            (JobState::NeedsAttention, "needs_attention"),
        ];
        assert_eq!(expected.len(), JobState::ALL.len());
        for (state, text) in expected {
            assert_eq!(state.as_str(), text);
            assert_eq!(state.to_string(), text);
            assert_eq!(text.parse::<JobState>().unwrap(), state);
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{text}\"")
            );
            assert_eq!(
                serde_json::from_str::<JobState>(&format!("\"{text}\"")).unwrap(),
                state
            );
        }
        assert!("Queued".parse::<JobState>().is_err());
        assert!(serde_json::from_str::<JobState>("\"nope\"").is_err());
    }

    #[test]
    fn active_and_terminal_states() {
        let active: Vec<_> = JobState::ALL
            .into_iter()
            .filter(|s| s.is_active())
            .collect();
        assert_eq!(active, JobState::ACTIVE);
        let terminal: Vec<_> = JobState::ALL
            .into_iter()
            .filter(|s| s.is_terminal())
            .collect();
        assert_eq!(
            terminal,
            [JobState::Succeeded, JobState::Failed, JobState::Cancelled]
        );
        assert!(!JobState::NeedsAttention.is_active() && !JobState::NeedsAttention.is_terminal());
    }

    // ------------------------------------------------------- insert and read

    #[test]
    fn insert_then_get_returns_every_column() {
        let mut record = job(EpisodeId::new(), JobState::Running, 1_234_567);
        record.attempts = 2;
        record.remote_json = Some(r#"{"requestId":"abc"}"#.into());
        record.actual = Some(UsdMicros::new(1_000_000));
        record.error_kind = Some("Transient".into());
        record.error_message = Some("503 from provider".into());
        record.result_take_id = Some(TakeId::new());
        record.shot_id = None;
        let db = db_with(&[&record]);
        assert_eq!(db.get_job(record.id).unwrap(), Some(record));
    }

    #[test]
    fn get_unknown_job_is_none() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.get_job(JobId::new()).unwrap(), None);
    }

    #[test]
    fn inserting_the_same_id_twice_fails() {
        let record = job(EpisodeId::new(), JobState::Queued, 1);
        let db = db_with(&[&record]);
        assert!(db.insert_job(&record).is_err());
    }

    #[test]
    fn money_is_stored_as_integer_micros() {
        let record = job(EpisodeId::new(), JobState::Queued, i64::from(i32::MAX) * 4);
        let db = db_with(&[&record]);
        let stored: i64 = db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT typeof(estimated_micros) = 'integer' AND estimated_micros = ?1 FROM jobs",
                    [record.estimated.micros()],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(stored, 1);
    }

    // ------------------------------------------------------ guarded transitions

    #[test]
    fn transition_applies_when_the_state_matches() {
        let record = job(EpisodeId::new(), JobState::Queued, 10);
        let db = db_with(&[&record]);
        let before = db.get_job(record.id).unwrap().unwrap();
        thread::sleep(std::time::Duration::from_millis(5));
        let patch = JobPatch::none().with_attempt();
        assert!(
            db.update_job_state(record.id, &[JobState::Queued], JobState::Submitting, &patch)
                .unwrap()
        );
        let after = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(after.state, JobState::Submitting);
        assert_eq!(after.attempts, 1);
        assert!(after.updated_at > before.updated_at);
        assert_eq!(after.created_at, before.created_at);
    }

    #[test]
    fn transition_is_refused_when_the_state_differs() {
        let record = job(EpisodeId::new(), JobState::Cancelled, 10);
        let db = db_with(&[&record]);
        let patch = JobPatch::none().with_attempt().with_remote("{}");
        let updated = db
            .update_job_state(
                record.id,
                &[JobState::Queued, JobState::Submitting],
                JobState::Submitted,
                &patch,
            )
            .unwrap();
        assert!(!updated);
        // Nothing at all changed, not even the patch columns.
        assert_eq!(db.get_job(record.id).unwrap().unwrap(), record);
    }

    #[test]
    fn transition_accepts_any_of_several_source_states() {
        let record = job(EpisodeId::new(), JobState::Running, 10);
        let db = db_with(&[&record]);
        let cancelled = db
            .update_job_state(
                record.id,
                &[JobState::Submitted, JobState::Running],
                JobState::Cancelled,
                &JobPatch::none(),
            )
            .unwrap();
        assert!(cancelled);
    }

    #[test]
    fn transition_with_no_source_state_or_unknown_job_is_false() {
        let record = job(EpisodeId::new(), JobState::Queued, 10);
        let db = db_with(&[&record]);
        assert!(
            !db.update_job_state(record.id, &[], JobState::Failed, &JobPatch::none())
                .unwrap()
        );
        assert!(
            !db.update_job_state(
                JobId::new(),
                &[JobState::Queued],
                JobState::Failed,
                &JobPatch::none()
            )
            .unwrap()
        );
        assert_eq!(
            db.get_job(record.id).unwrap().unwrap().state,
            JobState::Queued
        );
    }

    #[test]
    fn patch_columns_are_applied_with_the_transition() {
        let record = job(EpisodeId::new(), JobState::Downloading, 5_000_000);
        let db = db_with(&[&record]);
        let take = TakeId::new();
        let patch = JobPatch::none()
            .with_remote(r#"{"requestId":"r1"}"#)
            .with_actual(UsdMicros::new(4_800_000))
            .with_result_take(take);
        assert!(
            db.update_job_state(
                record.id,
                &[JobState::Downloading],
                JobState::Succeeded,
                &patch
            )
            .unwrap()
        );
        let done = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(done.state, JobState::Succeeded);
        assert_eq!(done.remote_json.as_deref(), Some(r#"{"requestId":"r1"}"#));
        assert_eq!(done.actual, Some(UsdMicros::new(4_800_000)));
        assert_eq!(done.result_take_id, Some(take));
        assert_eq!(done.attempts, 0);
        assert_eq!(done.estimated, UsdMicros::new(5_000_000));
    }

    #[test]
    fn error_patch_set_keep_clear() {
        let record = job(EpisodeId::new(), JobState::Submitting, 1);
        let db = db_with(&[&record]);
        let set = JobPatch::none()
            .with_attempt()
            .with_error("Transient", "502 bad gateway");
        assert!(
            db.update_job_state(record.id, &[JobState::Submitting], JobState::Queued, &set)
                .unwrap()
        );
        let queued = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(queued.error_kind.as_deref(), Some("Transient"));
        assert_eq!(queued.error_message.as_deref(), Some("502 bad gateway"));
        assert_eq!(queued.attempts, 1);

        // Keep: the previous error is still there for the user to see.
        assert!(
            db.update_job_state(
                record.id,
                &[JobState::Queued],
                JobState::Submitting,
                &JobPatch::none()
            )
            .unwrap()
        );
        let again = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(again.error_kind.as_deref(), Some("Transient"));

        // Clear.
        assert!(
            db.update_job_state(
                record.id,
                &[JobState::Submitting],
                JobState::Submitted,
                &JobPatch::none().clearing_error()
            )
            .unwrap()
        );
        let clear = db.get_job(record.id).unwrap().unwrap();
        assert_eq!((clear.error_kind, clear.error_message), (None, None));
    }

    #[test]
    fn only_one_of_many_racing_threads_wins_a_transition_on_a_shared_db() {
        let record = job(EpisodeId::new(), JobState::Queued, 1);
        let db = db_with(&[&record]);
        let winners = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let db = db.clone();
                let winners = Arc::clone(&winners);
                thread::spawn(move || {
                    let patch = JobPatch::none().with_attempt();
                    if db
                        .update_job_state(
                            record.id,
                            &[JobState::Queued],
                            JobState::Submitting,
                            &patch,
                        )
                        .unwrap()
                    {
                        winners.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(winners.load(Ordering::SeqCst), 1);
        let after = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(after.state, JobState::Submitting);
        assert_eq!(
            after.attempts, 1,
            "the losers must not have touched the row"
        );
    }

    #[test]
    fn only_one_of_many_racing_connections_wins_a_transition_on_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("toon.db");
        let record = job(EpisodeId::new(), JobState::Queued, 1);
        Db::open(&path).unwrap().insert_job(&record).unwrap();
        let winners = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let path = path.clone();
                let winners = Arc::clone(&winners);
                thread::spawn(move || {
                    // Each thread has its own connection, as two processes would.
                    let db = Db::open(&path).unwrap();
                    if db
                        .update_job_state(
                            record.id,
                            &[JobState::Queued],
                            JobState::Submitting,
                            &JobPatch::none().with_attempt(),
                        )
                        .unwrap()
                    {
                        winners.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(winners.load(Ordering::SeqCst), 1);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.get_job(record.id).unwrap().unwrap().attempts, 1);
    }

    #[test]
    fn cancellation_wins_over_a_late_success() {
        let record = job(EpisodeId::new(), JobState::Downloading, 1);
        let db = db_with(&[&record]);
        // The user cancels while the worker is finishing the download.
        assert!(
            db.update_job_state(
                record.id,
                &[JobState::Queued, JobState::Downloading],
                JobState::Cancelled,
                &JobPatch::none()
            )
            .unwrap()
        );
        let success = JobPatch::none().with_result_take(TakeId::new());
        assert!(
            !db.update_job_state(
                record.id,
                &[JobState::Downloading],
                JobState::Succeeded,
                &success
            )
            .unwrap()
        );
        let after = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(
            (after.state, after.result_take_id),
            (JobState::Cancelled, None)
        );
    }

    // ------------------------------------------------------------- setters

    #[test]
    fn setters_change_their_columns_only() {
        let record = job(EpisodeId::new(), JobState::Submitted, 9);
        let db = db_with(&[&record]);
        assert!(
            db.set_remote(record.id, r#"{"statusUrl":"https://x/s"}"#)
                .unwrap()
        );
        assert!(db.set_error(record.id, "RateLimited", "slow down").unwrap());
        let take = TakeId::new();
        assert!(
            db.set_result(record.id, take, Some(UsdMicros::new(7)))
                .unwrap()
        );
        assert_eq!(db.increment_attempts(record.id).unwrap(), Some(1));
        assert_eq!(db.increment_attempts(record.id).unwrap(), Some(2));

        let after = db.get_job(record.id).unwrap().unwrap();
        assert_eq!(after.state, JobState::Submitted);
        assert_eq!(
            after.remote_json.as_deref(),
            Some(r#"{"statusUrl":"https://x/s"}"#)
        );
        assert_eq!(after.error_kind.as_deref(), Some("RateLimited"));
        assert_eq!(after.error_message.as_deref(), Some("slow down"));
        assert_eq!(after.result_take_id, Some(take));
        assert_eq!(after.actual, Some(UsdMicros::new(7)));
        assert_eq!(after.attempts, 2);
        assert_eq!(after.estimated, UsdMicros::new(9));

        // A result without a known cost keeps the cost already stored.
        assert!(db.set_result(record.id, TakeId::new(), None).unwrap());
        assert_eq!(
            db.get_job(record.id).unwrap().unwrap().actual,
            Some(UsdMicros::new(7))
        );
    }

    #[test]
    fn setters_report_unknown_jobs() {
        let db = Db::open_in_memory().unwrap();
        let id = JobId::new();
        assert!(!db.set_remote(id, "{}").unwrap());
        assert!(!db.set_error(id, "k", "m").unwrap());
        assert!(!db.set_result(id, TakeId::new(), None).unwrap());
        assert_eq!(db.increment_attempts(id).unwrap(), None);
    }

    // ----------------------------------------------------------- queries

    #[test]
    fn list_filters_by_episode_and_state_oldest_first() {
        let ep1 = EpisodeId::new();
        let ep2 = EpisodeId::new();
        let mut a = job(ep1, JobState::Queued, 1);
        let mut b = job(ep1, JobState::Succeeded, 2);
        let mut c = job(ep2, JobState::Queued, 4);
        a.created_at = "2026-11-25T10:00:00.000Z".parse().unwrap();
        b.created_at = "2026-11-25T10:00:01.000Z".parse().unwrap();
        c.created_at = "2026-11-25T10:00:02.000Z".parse().unwrap();
        // Inserted out of order on purpose.
        let db = db_with(&[&c, &a, &b]);

        let all = db.list_jobs(&JobFilter::default()).unwrap();
        assert_eq!(
            all.iter().map(|j| j.id).collect::<Vec<_>>(),
            [a.id, b.id, c.id]
        );

        let of_ep1 = db.list_jobs(&JobFilter::episode(ep1)).unwrap();
        assert_eq!(
            of_ep1.iter().map(|j| j.id).collect::<Vec<_>>(),
            [a.id, b.id]
        );

        let queued = db.list_jobs(&JobFilter::state(JobState::Queued)).unwrap();
        assert_eq!(
            queued.iter().map(|j| j.id).collect::<Vec<_>>(),
            [a.id, c.id]
        );

        let ep1_queued = db
            .list_jobs(&JobFilter::episode(ep1).in_states(&[JobState::Queued]))
            .unwrap();
        assert_eq!(ep1_queued.iter().map(|j| j.id).collect::<Vec<_>>(), [a.id]);

        let two_states = db
            .list_jobs(&JobFilter::episode(ep1).in_states(&[JobState::Queued, JobState::Succeeded]))
            .unwrap();
        assert_eq!(two_states.len(), 2);

        assert!(
            db.list_jobs(&JobFilter::episode(EpisodeId::new()))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn jobs_to_recover_are_the_active_ones() {
        let ep = EpisodeId::new();
        let mut records = Vec::new();
        for (i, state) in JobState::ALL.into_iter().enumerate() {
            let mut record = job(ep, state, 1);
            record.created_at = format!("2026-11-25T10:00:0{i}.000Z").parse().unwrap();
            records.push(record);
        }
        let db = db_with(&records.iter().rev().collect::<Vec<_>>());
        let recover = db.jobs_to_recover().unwrap();
        let states: Vec<JobState> = recover.iter().map(|j| j.state).collect();
        assert_eq!(states, JobState::ACTIVE);
    }

    #[test]
    fn reserved_sums_the_estimates_of_active_jobs_of_the_episode() {
        let ep = EpisodeId::new();
        let other = EpisodeId::new();
        let records = [
            job(ep, JobState::Queued, 1_000_000),
            job(ep, JobState::Submitting, 2_000_000),
            job(ep, JobState::Submitted, 4_000_000),
            job(ep, JobState::Running, 8_000_000),
            job(ep, JobState::Downloading, 16_000_000),
            // Finished: not reserved any more.
            job(ep, JobState::Succeeded, 100_000_000),
            job(ep, JobState::Failed, 200_000_000),
            job(ep, JobState::Cancelled, 400_000_000),
            // An ambiguous call may have been billed: reserved until the user resolves it.
            job(ep, JobState::NeedsAttention, 800_000_000),
            // Another episode.
            job(other, JobState::Running, 1_600_000_000),
        ];
        let db = db_with(&records.iter().collect::<Vec<_>>());
        assert_eq!(
            db.reserved_for_episode(ep).unwrap(),
            UsdMicros::new(831_000_000)
        );
        assert_eq!(
            db.reserved_for_episode(other).unwrap(),
            UsdMicros::new(1_600_000_000)
        );
        assert_eq!(
            db.reserved_for_episode(EpisodeId::new()).unwrap(),
            UsdMicros::ZERO
        );
    }

    #[test]
    fn a_needs_attention_job_stays_reserved_until_it_is_resolved() {
        let ep = EpisodeId::new();
        let record = job(ep, JobState::Submitting, 5_000_000);
        let db = db_with(&[&record]);
        let to = |from: JobState, to: JobState| {
            assert!(
                db.update_job_state(record.id, &[from], to, &JobPatch::none())
                    .unwrap()
            );
        };
        to(JobState::Submitting, JobState::NeedsAttention);
        assert_eq!(
            db.reserved_for_episode(ep).unwrap(),
            UsdMicros::new(5_000_000),
            "an ambiguous call may have been billed"
        );
        // Resolved by the user: retried (active again) or abandoned (released).
        to(JobState::NeedsAttention, JobState::Queued);
        assert_eq!(
            db.reserved_for_episode(ep).unwrap(),
            UsdMicros::new(5_000_000)
        );
        to(JobState::Queued, JobState::NeedsAttention);
        to(JobState::NeedsAttention, JobState::Cancelled);
        assert_eq!(db.reserved_for_episode(ep).unwrap(), UsdMicros::ZERO);
    }

    /// A job that is still `downloading` but already has its ledger row must not be counted
    /// twice (once reserved, once spent): with a cap equal to the confirmed estimate, the
    /// follow-up lip-sync jobs were wrongly refused. Found while implementing T051.
    #[test]
    fn a_job_already_in_the_ledger_is_not_reserved_twice() {
        let ep = EpisodeId::new();
        let billed = job(ep, JobState::Downloading, 7_000_000);
        let pending = job(ep, JobState::Queued, 2_000_000);
        let db = db_with(&[&billed, &pending]);
        assert_eq!(
            db.reserved_for_episode(ep).unwrap(),
            UsdMicros::new(9_000_000)
        );
        db.insert_entry(&crate::db::NewLedgerEntry {
            job_id: billed.id,
            episode_id: ep,
            series_id: billed.series_id,
            capability: billed.capability,
            provider: billed.provider.clone(),
            model: billed.model.clone(),
            estimated: billed.estimated,
            actual: None,
            created_at: tc_domain::now(),
        })
        .unwrap();
        assert_eq!(
            db.reserved_for_episode(ep).unwrap(),
            UsdMicros::new(2_000_000),
            "the billed job is now counted by the ledger only"
        );
    }

    #[test]
    fn reserved_follows_the_state_transitions() {
        let ep = EpisodeId::new();
        let record = job(ep, JobState::Queued, 3_000_000);
        let db = db_with(&[&record]);
        assert_eq!(
            db.reserved_for_episode(ep).unwrap(),
            UsdMicros::new(3_000_000)
        );
        db.update_job_state(
            record.id,
            &[JobState::Queued],
            JobState::Cancelled,
            &JobPatch::none(),
        )
        .unwrap();
        assert_eq!(db.reserved_for_episode(ep).unwrap(), UsdMicros::ZERO);
    }

    #[test]
    fn corrupt_rows_are_reported_not_ignored() {
        let record = job(EpisodeId::new(), JobState::Queued, 1);
        let db = db_with(&[&record]);
        db.with_conn(|conn| {
            conn.execute("UPDATE jobs SET capability = 'Telepathy'", [])?;
            Ok(())
        })
        .unwrap();
        assert!(db.get_job(record.id).is_err());
    }

    #[test]
    fn the_state_check_constraint_rejects_unknown_states() {
        let record = job(EpisodeId::new(), JobState::Queued, 1);
        let db = db_with(&[&record]);
        let result = db.with_conn(|conn| {
            conn.execute("UPDATE jobs SET state = 'paused'", [])?;
            Ok(())
        });
        assert!(result.is_err());
    }
}
