//! The generation jobs: listing them, cancelling one, and settling the ones whose billing is
//! uncertain (US4, FR-025, FR-027).
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic is
//! tested without a window (`cargo test -p toon-creator-app`). Each command that acts on a job
//! returns the job as it is **after** the action ([`JobDto`]); the engine also announces every
//! transition on `job://updated`.
//!
//! **Money (constitution III).** A job in `needs_attention` is never retried by itself: the
//! provider may already have billed it. The user decides, and the screen warns about the double
//! billing before it calls [`job_resolve_ambiguous`] with `retry`. `abandon` cancels the job and
//! releases the money it held; nothing is recorded in the ledger.

use serde::Deserialize;
use specta::Type;
use tauri::State;
use tc_domain::{EpisodeId, JobId};
use tc_engine::{AppError, Engine};
use tc_store::db::JobFilter;

use crate::dto::{JobDto, JobState};
use crate::error::CommandError;
use crate::state::Shell;

/// What the user decides about a job whose billing is uncertain (`job_resolve_ambiguous`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ResolveAction {
    /// Go on. A job the provider already has resumes polling (nothing is paid again); a job
    /// whose submission itself was ambiguous is submitted again, which may be billed twice.
    Retry,
    /// Give up: the job is cancelled, and its reservation released.
    Abandon,
}

impl From<ResolveAction> for tc_engine::ResolveAction {
    fn from(action: ResolveAction) -> Self {
        match action {
            ResolveAction::Retry => Self::Retry,
            ResolveAction::Abandon => Self::Abandon,
        }
    }
}

// ------------------------------------------------------------------------------------ commands

/// The jobs, oldest first, of one episode and/or in some states (`null` = no filter).
#[tauri::command]
#[specta::specta]
pub async fn jobs_list(
    shell: State<'_, Shell>,
    episode_id: Option<EpisodeId>,
    states: Option<Vec<JobState>>,
) -> Result<Vec<JobDto>, CommandError> {
    let engine = shell.engine()?;
    Ok(list_jobs(&engine, episode_id, states).await?)
}

/// Cancels a job that is queued or at the provider (the provider is asked to cancel it). A job
/// being sent or downloaded cannot be stopped without losing what is being paid for: `Conflict`.
#[tauri::command]
#[specta::specta]
pub async fn job_cancel(shell: State<'_, Shell>, job_id: JobId) -> Result<JobDto, CommandError> {
    let engine = shell.engine()?;
    Ok(cancel_job(&engine, job_id).await?)
}

/// Settles a job in `needs_attention`. `retry` risks paying twice (the user confirmed it first);
/// `abandon` gives up.
#[tauri::command]
#[specta::specta]
pub async fn job_resolve_ambiguous(
    shell: State<'_, Shell>,
    job_id: JobId,
    action: ResolveAction,
) -> Result<JobDto, CommandError> {
    let engine = shell.engine()?;
    Ok(resolve_ambiguous_job(&engine, job_id, action).await?)
}

// ---------------------------------------------------------------------------------- the logic

/// The logic of [`jobs_list`].
///
/// # Errors
///
/// `Io` when the job database cannot be read.
pub async fn list_jobs(
    engine: &Engine,
    episode_id: Option<EpisodeId>,
    states: Option<Vec<JobState>>,
) -> Result<Vec<JobDto>, AppError> {
    let filter = JobFilter {
        episode_id,
        states: states
            .unwrap_or_default()
            .into_iter()
            .map(Into::into)
            .collect(),
    };
    let db = engine.db().clone();
    // SQLite does disk I/O: not on the async runtime.
    let records = tokio::task::spawn_blocking(move || db.list_jobs(&filter)).await??;
    Ok(records
        .iter()
        .map(|record| JobDto::from(&tc_engine::JobDto::from(record)))
        .collect())
}

/// The logic of [`job_cancel`].
///
/// # Errors
///
/// See [`Engine::cancel_job`]: `NotFound`, `Conflict` (`errors.jobNotCancellable`), or the error
/// of the provider.
pub async fn cancel_job(engine: &Engine, job_id: JobId) -> Result<JobDto, AppError> {
    engine.cancel_job(job_id).await?;
    job_after(engine, job_id).await
}

/// The logic of [`job_resolve_ambiguous`].
///
/// # Errors
///
/// See [`Engine::resolve_ambiguous`]: `NotFound`, `Conflict` (`errors.jobNotWaiting`).
pub async fn resolve_ambiguous_job(
    engine: &Engine,
    job_id: JobId,
    action: ResolveAction,
) -> Result<JobDto, AppError> {
    engine.resolve_ambiguous(job_id, action.into()).await?;
    job_after(engine, job_id).await
}

/// The job as it is now.
async fn job_after(engine: &Engine, job_id: JobId) -> Result<JobDto, AppError> {
    let db = engine.db().clone();
    let record = tokio::task::spawn_blocking(move || db.get_job(job_id)).await??;
    record
        .map(|record| JobDto::from(&tc_engine::JobDto::from(&record)))
        .ok_or_else(|| AppError::not_found(format!("job {job_id}")))
}

#[cfg(test)]
mod tests {
    use tc_domain::{Capability, Episode, Fingerprint, JobId, ProviderId, UsdMicros};
    use tc_engine::AppErrorKind;
    use tc_store::db::{JobRecord, JobState as EngineJobState};
    use tc_testkit::require_ffmpeg;

    use super::*;
    use crate::commands::test_bench::Bench;
    use crate::dto::JobState;

    /// A job of `episode` as the queue would have stored it, in `state`.
    fn record(bench: &Bench, episode: &Episode, state: EngineJobState, n: u8) -> JobRecord {
        let now = tc_domain::now();
        JobRecord {
            id: JobId::new(),
            episode_id: episode.id,
            series_id: bench.series.id,
            shot_id: episode.shots().first().map(|shot| shot.id),
            capability: Capability::Voice,
            provider: ProviderId::new("elevenlabs").expect("provider"),
            model: "some-voice-model".to_owned(),
            fingerprint: Fingerprint::from_hex(format!("{n:064x}")).expect("fingerprint"),
            request_json: "{}".to_owned(),
            state,
            attempts: 1,
            remote_json: None,
            estimated: UsdMicros::new(250_000),
            actual: None,
            error_kind: (state == EngineJobState::NeedsAttention).then(|| "ambiguous".to_owned()),
            error_message: (state == EngineJobState::NeedsAttention)
                .then(|| "the request timed out".to_owned()),
            result_take_id: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn insert(bench: &Bench, job: &JobRecord) {
        bench.engine.db().insert_job(job).expect("insert");
    }

    fn reserved(bench: &Bench, episode: &Episode) -> UsdMicros {
        bench
            .engine
            .db()
            .reserved_for_episode(episode.id)
            .expect("reserved")
    }

    // --------------------------------------------------------------------------- the listing

    #[tokio::test]
    async fn the_jobs_are_listed_whole_by_episode_and_by_state() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let first = bench.store_validated(2);
        let second = bench.store_validated(2);
        let queued = record(&bench, &first, EngineJobState::Queued, 1);
        let waiting = record(&bench, &first, EngineJobState::NeedsAttention, 2);
        let elsewhere = record(&bench, &second, EngineJobState::Running, 3);
        for job in [&queued, &waiting, &elsewhere] {
            insert(&bench, job);
        }

        let all = list_jobs(&bench.engine, None, None).await.expect("all");
        let of_first = list_jobs(&bench.engine, Some(first.id), None)
            .await
            .expect("episode");
        let waiting_only = list_jobs(
            &bench.engine,
            Some(first.id),
            Some(vec![JobState::NeedsAttention]),
        )
        .await
        .expect("state");

        assert_eq!(all.len(), 3);
        assert_eq!(
            of_first.iter().map(|job| job.id).collect::<Vec<_>>(),
            [queued.id, waiting.id]
        );
        assert_eq!(waiting_only.len(), 1);
        let job = &waiting_only[0];
        assert_eq!(job.id, waiting.id);
        assert_eq!(job.state, JobState::NeedsAttention);
        assert_eq!(job.error_kind.as_deref(), Some("ambiguous"));
        assert_eq!(job.estimated, UsdMicros::new(250_000));
        assert_eq!(job.series_id, bench.series.id);
        bench.stop().await;
    }

    // ---------------------------------------------------------------------------- cancelling

    #[tokio::test]
    async fn cancelling_a_queued_job_returns_it_cancelled_and_releases_its_money() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = bench.store_validated(2);
        let job = record(&bench, &episode, EngineJobState::Queued, 1);
        insert(&bench, &job);
        assert_eq!(reserved(&bench, &episode), UsdMicros::new(250_000));

        let cancelled = cancel_job(&bench.engine, job.id).await.expect("cancelled");

        assert_eq!(cancelled.id, job.id);
        assert_eq!(cancelled.state, JobState::Cancelled);
        assert_eq!(reserved(&bench, &episode), UsdMicros::ZERO);
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_job_that_cannot_be_cancelled_says_so() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = bench.store_validated(2);
        let done = record(&bench, &episode, EngineJobState::Succeeded, 1);
        insert(&bench, &done);

        let finished = cancel_job(&bench.engine, done.id)
            .await
            .expect_err("already done");
        let unknown = cancel_job(&bench.engine, JobId::new())
            .await
            .expect_err("unknown");

        assert_eq!(finished.kind, AppErrorKind::Conflict);
        assert_eq!(finished.i18n_key, "errors.jobNotCancellable");
        assert_eq!(unknown.kind, AppErrorKind::NotFound);
        bench.stop().await;
    }

    // ------------------------------------------------------------- the ambiguous jobs (FR-027)

    #[tokio::test]
    async fn abandoning_an_uncertain_job_cancels_it_and_releases_its_reservation() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = bench.store_validated(2);
        let job = record(&bench, &episode, EngineJobState::NeedsAttention, 1);
        insert(&bench, &job);
        assert_eq!(
            reserved(&bench, &episode),
            UsdMicros::new(250_000),
            "held until the user decides"
        );

        let resolved = resolve_ambiguous_job(&bench.engine, job.id, ResolveAction::Abandon)
            .await
            .expect("abandoned");

        assert_eq!(resolved.state, JobState::Cancelled);
        assert_eq!(reserved(&bench, &episode), UsdMicros::ZERO);
        assert_eq!(bench.billed(episode.id, Capability::Voice), 0, "not billed");
        bench.stop().await;
    }

    #[tokio::test]
    async fn retrying_an_uncertain_job_queues_it_again_on_the_decision_of_the_user() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = bench.store_validated(2);
        let job = record(&bench, &episode, EngineJobState::NeedsAttention, 1);
        insert(&bench, &job);

        let resolved = resolve_ambiguous_job(&bench.engine, job.id, ResolveAction::Retry)
            .await
            .expect("retried");

        // The provider has no handle for it (the submission itself was ambiguous): it goes back
        // in the queue, and may be billed twice - the warning is the screen's, before this call.
        assert_eq!(resolved.state, JobState::Queued);
        assert_eq!(resolved.error_kind, None, "the notice is cleared");
        bench.stop().await;
    }

    #[tokio::test]
    async fn only_a_job_waiting_for_the_user_can_be_resolved() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = bench.store_validated(2);
        let running = record(&bench, &episode, EngineJobState::Running, 1);
        insert(&bench, &running);

        let error = resolve_ambiguous_job(&bench.engine, running.id, ResolveAction::Retry)
            .await
            .expect_err("it does not wait for a decision");
        let unknown = resolve_ambiguous_job(&bench.engine, JobId::new(), ResolveAction::Abandon)
            .await
            .expect_err("unknown");

        assert_eq!(error.kind, AppErrorKind::Conflict);
        assert_eq!(error.i18n_key, "errors.jobNotWaiting");
        assert_eq!(unknown.kind, AppErrorKind::NotFound);
        bench.stop().await;
    }

    #[test]
    fn the_resolution_is_read_from_the_words_of_the_contract() {
        let retry: ResolveAction = serde_json::from_str("\"retry\"").expect("retry");
        let abandon: ResolveAction = serde_json::from_str("\"abandon\"").expect("abandon");

        assert_eq!(retry, ResolveAction::Retry);
        assert_eq!(abandon, ResolveAction::Abandon);
        assert!(serde_json::from_str::<ResolveAction>("\"Retry\"").is_err());
    }
}
