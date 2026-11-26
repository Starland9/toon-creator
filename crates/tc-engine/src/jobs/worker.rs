//! The dispatcher and the loop that drives one job.
//!
//! # One task per job
//!
//! The dispatcher wakes up when a job is enqueued or resumed, lists the jobs a worker may take
//! (`queued`, `submitted`, `running`, `downloading`) and starts one task for each that has none.
//! That task ([`drive`]) reads the job row, does what its state calls for, and reads it again,
//! until the job is finished, handed to the user, or cancelled. The row is the only memory: a
//! restart starts the same loop on the same rows.
//!
//! # Persist, then act
//!
//! Every state change is a guarded `UPDATE … WHERE state IN (…)`
//! ([`Engine::transition`](crate::Engine::transition)), written **before** the action it announces:
//! `queued → submitting` before the request leaves, `→ submitted`/`→ downloading` (with the
//! provider's handle or answer) before anything else is done with it. If a guard fails, someone
//! else (a cancellation) changed the job: the worker lets it go.
//!
//! # The provider limit
//!
//! A job started here holds one permit of its provider's gate from `submitting` until it leaves
//! the provider (`downloading`, a retry delay, or the end). The dispatcher takes the permit
//! **before** it starts the task, oldest job first: a job without a free slot stays `queued` with
//! no task at all (so cancelling it is trivial), and the release of a permit wakes the
//! dispatcher. Jobs resumed after a restart are already at the provider and are not held back by
//! the gate.
//!
//! The size of a gate is `maxConcurrentJobsPerProvider`, unless the service has a limit of its
//! own (the local voice service does one synthesis at a time: its gate has one permit whatever
//! the setting says, see `crate::providers::service_job_limit`).

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use tc_domain::{JobId, ModelRef, ProviderId, now};
use tc_providers::redact::redact;
use tc_providers::{
    CallCtx, GenOutput, MediaPayload, PollOutcome, ProviderAdapter, ProviderError,
    ProviderErrorKind, RemoteHandle, Submission, UploadCache,
};
use tc_store::Db;
use tc_store::db::{JobFilter, JobPatch, JobRecord, JobState, UploadEntry};
use tokio::sync::{Notify, OwnedSemaphorePermit};

use super::download::{file_stem, write_received_bytes};
use super::{JobContext, JobFailure, JobTiming, RemoteState, StoredJob, StoredMedia, StoredResult};
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::providers::service_job_limit;
use secrecy::SecretString;

/// A provider never asks for more than this between two attempts.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(5 * 60);

/// The states in which a worker has something to do.
const WORKABLE: [JobState; 4] = [
    JobState::Queued,
    JobState::Submitted,
    JobState::Running,
    JobState::Downloading,
];

/// A slot of a provider's gate. Releasing it wakes the dispatcher, which may start the next job.
pub(super) struct GatePermit {
    permit: Option<OwnedSemaphorePermit>,
    wake: Arc<Notify>,
}

impl Drop for GatePermit {
    fn drop(&mut self) {
        // The slot first, then the wake-up: the dispatcher must find the slot free.
        self.permit.take();
        self.wake.notify_one();
    }
}

/// What the loop does after a step.
#[derive(Debug)]
pub(super) enum Step {
    /// Read the job again.
    Continue,
    /// This task has nothing more to do for the job.
    Done,
    /// Wait, without holding the provider gate, then read the job again.
    Sleep(Duration),
}

// ---------------------------------------------------------------------------------------------
// Upload cache
// ---------------------------------------------------------------------------------------------

/// The upload cache of one provider over the `uploads` table: a file already uploaded (same
/// content hash, URL still valid) is not uploaded again.
#[derive(Clone)]
pub struct DbUploadCache {
    db: Db,
    provider: ProviderId,
}

impl DbUploadCache {
    /// The cache of `provider`'s uploads.
    #[must_use]
    pub fn new(db: Db, provider: ProviderId) -> Self {
        Self { db, provider }
    }
}

impl UploadCache for DbUploadCache {
    fn get(&self, blake3: &str) -> Option<String> {
        match self.db.upload_get_valid(blake3, now()) {
            // The table is keyed by content alone: another provider's URL is of no use here.
            Ok(Some(entry)) if entry.provider == self.provider => Some(entry.url),
            Ok(_) => None,
            Err(error) => {
                tracing::warn!(%error, "upload cache unreadable: treated as a miss");
                None
            }
        }
    }

    fn put(&self, blake3: &str, url: &str, expires_at: tc_domain::Timestamp) {
        let entry = UploadEntry {
            blake3: blake3.to_owned(),
            provider: self.provider.clone(),
            url: url.to_owned(),
            expires_at,
        };
        if let Err(error) = self.db.upload_put(&entry) {
            tracing::warn!(%error, "upload cache not written");
        }
    }
}

/// What a call to a provider needs.
pub(super) struct ProviderCall {
    adapter: Arc<dyn ProviderAdapter>,
    key: SecretString,
    uploads: DbUploadCache,
}

impl ProviderCall {
    pub(super) fn adapter(&self) -> &dyn ProviderAdapter {
        self.adapter.as_ref()
    }

    pub(super) fn ctx<'a>(&'a self, engine: &'a Engine) -> CallCtx<'a> {
        CallCtx {
            key: &self.key,
            http: engine.http(),
            uploads: &self.uploads,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers on the engine
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// The adapter, the key and the upload cache of `provider`.
    pub(super) async fn provider_call(
        &self,
        provider: &ProviderId,
    ) -> Result<ProviderCall, AppError> {
        let adapter = self.registry().get(provider).ok_or_else(|| {
            AppError::new(
                AppErrorKind::Provider,
                format!("no adapter is registered for {provider}"),
                "errors.providerUnknown",
            )
            .with_param("provider", provider.as_str())
        })?;
        let key = self.provider_key(provider).await?;
        Ok(ProviderCall {
            adapter,
            key,
            uploads: DbUploadCache::new(self.db().clone(), provider.clone()),
        })
    }

    pub(super) async fn load_job(&self, id: JobId) -> Result<Option<JobRecord>, AppError> {
        self.blocking_db(move |db| Ok(db.get_job(id)?)).await
    }

    /// A guarded state change (only from one of `from`), announced to the UI. `None` when the job
    /// was not in one of those states any more: somebody else changed it first.
    pub(super) async fn transition(
        &self,
        id: JobId,
        from: &[JobState],
        to: JobState,
        patch: JobPatch,
    ) -> Result<Option<JobRecord>, AppError> {
        let from = from.to_vec();
        let updated = self
            .blocking_db(move |db| {
                if db.update_job_state(id, &from, to, &patch)? {
                    Ok(db.get_job(id)?)
                } else {
                    Ok(None)
                }
            })
            .await?;
        if let Some(job) = &updated {
            self.emit_job(job);
        }
        Ok(updated)
    }

    /// Who a result is for.
    pub(super) fn context_for(&self, job: &JobRecord, stored: &StoredJob) -> JobContext {
        JobContext {
            job_id: Some(job.id),
            series_id: job.series_id,
            episode_id: job.episode_id,
            target: stored.target.clone(),
            model: ModelRef::new(job.provider.clone(), job.model.clone()),
            fingerprint: job.fingerprint.clone(),
        }
    }

    /// `needs_attention`: the outcome is unknown or the job cannot go on; the user decides.
    pub(super) async fn needs_attention(
        &self,
        job: &JobRecord,
        from: &[JobState],
        kind: &str,
        message: &str,
    ) -> Result<Step, AppError> {
        tracing::warn!(job = %job.id, kind, message, "a job needs the attention of the user");
        let patch = JobPatch::none().with_error(kind, redact(message));
        self.transition(job.id, from, JobState::NeedsAttention, patch)
            .await?;
        Ok(Step::Done)
    }

    /// The job failed for good: records the error, then tells the handler of its target.
    pub(super) async fn finish_failed(
        &self,
        job: &JobRecord,
        from: &[JobState],
        context: &JobContext,
        failure: JobFailure,
        actual: Option<tc_domain::UsdMicros>,
    ) -> Result<Step, AppError> {
        let mut patch = JobPatch::none().with_error(failure.kind.clone(), failure.message.clone());
        if let Some(actual) = actual {
            patch = patch.with_actual(actual);
        }
        let failed = self
            .transition(job.id, from, JobState::Failed, patch)
            .await?
            .is_some();
        if failed && let Some(handler) = self.jobs.handler(context.target.kind()) {
            handler.on_failure(self, context, &failure).await;
        }
        Ok(Step::Done)
    }

    /// A failure before the provider took the job (or reported a definitive failure).
    async fn fail(
        &self,
        job: &JobRecord,
        from: &[JobState],
        stored: &StoredJob,
        kind: &str,
        message: &str,
    ) -> Result<Step, AppError> {
        let context = self.context_for(job, stored);
        let failure = JobFailure {
            kind: kind.to_owned(),
            message: redact(message),
        };
        self.finish_failed(job, from, &context, failure, None).await
    }

    /// Wakes the dispatcher: a job may be ready.
    pub(super) fn wake_jobs(&self) {
        self.jobs.wake();
    }

    // ---------------------------------------------------------------------------------- steps

    /// `queued`: send the request to the provider.
    async fn step_submit(&self, job: JobRecord) -> Result<Step, AppError> {
        let timing = self.jobs.timing();

        // Belt and braces: a job that already has a handle or an answer from the provider is
        // never submitted, whatever state it was left in. It resumes where it is.
        if let Some(state) = job.remote_json.as_deref().and_then(RemoteState::parse) {
            let resume = if state.result.is_some() {
                Some(JobState::Downloading)
            } else if state.handle.is_some() {
                Some(JobState::Submitted)
            } else {
                None
            };
            if let Some(resume) = resume {
                tracing::warn!(job = %job.id, ?resume, "a queued job already has its provider answer: resuming it");
                let moved = self
                    .transition(job.id, &[JobState::Queued], resume, JobPatch::none())
                    .await?;
                return Ok(if moved.is_some() {
                    Step::Continue
                } else {
                    Step::Done
                });
            }
        }
        let Ok(stored) = serde_json::from_str::<StoredJob>(&job.request_json) else {
            let message = "the request of the job is unreadable";
            let patch = JobPatch::none().with_error("internal", message);
            self.transition(job.id, &[JobState::Queued], JobState::Failed, patch)
                .await?;
            return Ok(Step::Done);
        };

        // Everything that can be checked is checked before `submitting` is written: nothing is
        // marked as sent when it cannot be.
        let model_ref = ModelRef::new(job.provider.clone(), job.model.clone());
        let Some(model) = self.catalog().get(&model_ref) else {
            return self
                .fail(
                    &job,
                    &[JobState::Queued],
                    &stored,
                    "model_unavailable",
                    "the model is not in the catalog any more",
                )
                .await;
        };
        let call = match self.provider_call(&job.provider).await {
            Ok(call) => call,
            Err(error) => {
                return self
                    .fail(
                        &job,
                        &[JobState::Queued],
                        &stored,
                        error_code(&error),
                        &error.message,
                    )
                    .await;
            }
        };

        // Persist, then send.
        let patch = JobPatch::none().with_attempt().clearing_error();
        let Some(job) = self
            .transition(job.id, &[JobState::Queued], JobState::Submitting, patch)
            .await?
        else {
            return Ok(Step::Done); // cancelled while it waited
        };
        let submitted = call
            .adapter()
            .submit(&call.ctx(self), model, &stored.request)
            .await;

        match submitted {
            Ok(Submission::Completed(output)) => {
                self.complete(&job, &[JobState::Submitting], None, output, &stored)
                    .await
            }
            Ok(Submission::Queued(handle)) => {
                let remote = RemoteState {
                    handle: Some(handle),
                    result: None,
                }
                .to_json();
                let patch = JobPatch::none().with_remote(remote);
                let moved = self
                    .transition(job.id, &[JobState::Submitting], JobState::Submitted, patch)
                    .await?;
                Ok(if moved.is_some() {
                    Step::Continue
                } else {
                    Step::Done
                })
            }
            Err(error) => {
                self.submit_failed(&job, &[JobState::Submitting], &stored, &error, &timing)
                    .await
            }
        }
    }

    /// What follows a failed submission (or a failure reported by the provider for a job it
    /// had accepted): ambiguous = the user decides; transient = again later; the rest = failed.
    async fn submit_failed(
        &self,
        job: &JobRecord,
        from: &[JobState],
        stored: &StoredJob,
        error: &ProviderError,
        timing: &JobTiming,
    ) -> Result<Step, AppError> {
        let kind = error.kind.code();
        match &error.kind {
            ProviderErrorKind::Ambiguous => {
                self.needs_attention(job, from, kind, &error.message).await
            }
            retryable if retryable.auto_retryable() => {
                if job.attempts >= timing.max_attempts {
                    return self.fail(job, from, stored, kind, &error.message).await;
                }
                let delay = retry_delay(job.attempts, retryable, timing);
                tracing::info!(job = %job.id, attempts = job.attempts, ?delay, "transient error: the job will be submitted again");
                let mut patch = JobPatch::none().with_error(kind, redact(&error.message));
                if job.remote_json.is_some() {
                    // The provider reported the job it had accepted as failed: its handle is of
                    // no use any more (and must not make the next attempt look like a resume).
                    patch = patch.with_remote(RemoteState::default().to_json());
                }
                self.transition(job.id, from, JobState::Queued, patch)
                    .await?;
                Ok(Step::Sleep(delay))
            }
            _ => self.fail(job, from, stored, kind, &error.message).await,
        }
    }

    /// The provider answered: persist its answer (and the bytes it sent, which exist nowhere
    /// else) and move to `downloading`.
    async fn complete(
        &self,
        job: &JobRecord,
        from: &[JobState],
        handle: Option<RemoteHandle>,
        output: GenOutput,
        stored: &StoredJob,
    ) -> Result<Step, AppError> {
        let take_id = tc_domain::TakeId::new();
        let mut media = Vec::new();
        if let Some(kind) = stored.target.take_kind() {
            let dir = match self.locate_episode(job.series_id, job.episode_id) {
                Ok((_, episode)) => stored.target.output_dir(&episode),
                Err(error) => {
                    return self
                        .needs_attention(job, from, "not_found", &error.message)
                        .await;
                }
            };
            for (index, payload) in output.media.into_iter().enumerate() {
                match payload {
                    MediaPayload::Url(url) => media.push(StoredMedia::Url { url }),
                    MediaPayload::Bytes { bytes, mime } => {
                        let Some(dir) = &dir else { continue };
                        let stem = file_stem(kind, take_id, index);
                        match write_received_bytes(dir, &stem, bytes, &mime).await {
                            Ok(name) => media.push(StoredMedia::File { name }),
                            Err(error) => {
                                return self.needs_attention(job, from, "io", &error.message).await;
                            }
                        }
                    }
                }
            }
        }
        let result = StoredResult {
            take_id,
            json: output.json,
            media,
            word_timings: output.word_timings,
            reported_cost: output.reported_cost,
            raw_usage: output.raw_usage,
        };
        let remote = RemoteState {
            handle,
            result: Some(result),
        }
        .to_json();
        let moved = self
            .transition(
                job.id,
                from,
                JobState::Downloading,
                JobPatch::none().with_remote(remote),
            )
            .await?;
        Ok(if moved.is_some() {
            Step::Continue
        } else {
            Step::Done
        })
    }

    /// `submitted` / `running`: ask the provider until it has finished, free of charge. Never
    /// submits.
    pub(super) async fn step_poll(&self, job: JobRecord) -> Result<Step, AppError> {
        let timing = self.jobs.timing();
        let polling = [JobState::Submitted, JobState::Running];
        let Ok(stored) = serde_json::from_str::<StoredJob>(&job.request_json) else {
            return self
                .needs_attention(
                    &job,
                    &polling,
                    "internal",
                    "the request of the job is unreadable",
                )
                .await;
        };
        let handle = job
            .remote_json
            .as_deref()
            .and_then(RemoteState::parse)
            .and_then(|state| state.handle);
        let Some(handle) = handle else {
            return self
                .needs_attention(
                    &job,
                    &polling,
                    "unknown",
                    "the identifiers of the job at the provider were lost",
                )
                .await;
        };
        let model_ref = ModelRef::new(job.provider.clone(), job.model.clone());
        let Some(model) = self.catalog().get(&model_ref) else {
            return self
                .needs_attention(
                    &job,
                    &polling,
                    "model_unavailable",
                    "the model is not in the catalog any more",
                )
                .await;
        };
        let call = match self.provider_call(&job.provider).await {
            Ok(call) => call,
            Err(error) => {
                return self
                    .needs_attention(&job, &polling, error_code(&error), &error.message)
                    .await;
            }
        };

        // How long to wait: the limit of the model, less what the job has already waited.
        let mut limit = Duration::from_secs(u64::from(model.limits.max_wait_s));
        if let Some(cap) = timing.max_wait_cap {
            limit = limit.min(cap);
        }
        let waited = (now() - job.updated_at).to_std().unwrap_or(Duration::ZERO);
        let deadline = Instant::now() + limit.saturating_sub(waited);
        let started = Instant::now();

        loop {
            // A cancellation changes the row: stop as soon as it is seen.
            let Some(current) = self.load_job(job.id).await? else {
                return Ok(Step::Done);
            };
            if !polling.contains(&current.state) {
                return Ok(Step::Done);
            }
            match call.adapter().poll(&call.ctx(self), model, &handle).await {
                Ok(PollOutcome::Pending { queue_position }) => {
                    // No position in the queue: the provider is working on it.
                    if current.state == JobState::Submitted && queue_position.is_none() {
                        let moved = self
                            .transition(
                                job.id,
                                &[JobState::Submitted],
                                JobState::Running,
                                JobPatch::none(),
                            )
                            .await?;
                        if moved.is_none() {
                            return Ok(Step::Done);
                        }
                    }
                }
                Ok(PollOutcome::Completed(output)) => {
                    return self
                        .complete(&current, &polling, Some(handle), output, &stored)
                        .await;
                }
                Ok(PollOutcome::Failed(error)) => {
                    return self
                        .submit_failed(&current, &polling, &stored, &error, &timing)
                        .await;
                }
                Err(error) => {
                    // The status call failed, not the generation: asking is free, so ask again.
                    let again = error.kind.auto_retryable()
                        || matches!(
                            error.kind,
                            ProviderErrorKind::Ambiguous | ProviderErrorKind::Download
                        );
                    if !again {
                        return self
                            .needs_attention(&current, &polling, error.kind.code(), &error.message)
                            .await;
                    }
                    tracing::debug!(job = %job.id, %error, "status call failed, asking again");
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let message = format!(
                    "timed out after {} s waiting for the provider; the job may still be running, or billed",
                    limit.as_secs()
                );
                return self
                    .needs_attention(&current, &polling, "ambiguous", &message)
                    .await;
            }
            let interval = if started.elapsed() < timing.fast_window {
                timing.poll_fast
            } else {
                timing.poll_slow
            };
            tokio::time::sleep(interval.min(remaining)).await;
        }
    }
}

/// The error code stored for a failure that is not the provider's.
fn error_code(error: &AppError) -> &'static str {
    match error.kind {
        AppErrorKind::ProviderNotConnected => "not_connected",
        AppErrorKind::NotFound => "not_found",
        AppErrorKind::Provider => "provider_unknown",
        _ => "internal",
    }
}

/// `2^attempts` times the base delay, or what the provider asked for when that is longer.
fn retry_delay(attempts: u32, kind: &ProviderErrorKind, timing: &JobTiming) -> Duration {
    let backoff = timing.backoff_base * 2_u32.saturating_pow(attempts.min(16));
    let asked = match kind {
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(seconds),
        } => Duration::from_secs(*seconds),
        _ => Duration::ZERO,
    };
    backoff.max(asked).min(MAX_RETRY_DELAY)
}

// ---------------------------------------------------------------------------------------------
// The loop and the dispatcher
// ---------------------------------------------------------------------------------------------

/// Removes the claim on a job when its task ends, however it ends (an aborted task included),
/// and wakes the dispatcher: a decision taken while the task was still ending (a retry chosen by
/// the user) would otherwise find the job claimed and be forgotten.
struct Claim {
    engine: Arc<Engine>,
    id: JobId,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.engine.jobs.release(self.id);
        self.engine.jobs.wake();
    }
}

/// Works on a job until it is finished, handed to the user, or cancelled. `permit` is the slot
/// of the provider's gate that the dispatcher took for a queued job.
async fn drive(engine: Arc<Engine>, id: JobId, mut permit: Option<GatePermit>) {
    loop {
        let job = match engine.load_job(id).await {
            Ok(Some(job)) => job,
            Ok(None) => return,
            Err(error) => {
                tracing::error!(job = %id, %error, "cannot read the job: its worker stops");
                return;
            }
        };
        let step = match job.state {
            JobState::Queued => {
                if permit.is_none() {
                    // Back from a retry delay (the dispatcher gave the first slot): wait for one.
                    permit = engine.wait_for_slot(&job.provider).await;
                }
                engine.step_submit(job).await
            }
            JobState::Submitted | JobState::Running => engine.step_poll(job).await,
            JobState::Downloading => {
                permit = None; // the provider is done with it
                engine.step_download(job).await
            }
            _ => return,
        };
        match step {
            Ok(Step::Continue) => {}
            Ok(Step::Done) => return,
            Ok(Step::Sleep(delay)) => {
                permit = None;
                tokio::time::sleep(delay).await;
            }
            Err(error) => {
                // The database or the disk failed: leave the row as it is, a restart recovers it.
                tracing::error!(job = %id, %error, "a job step failed: its worker stops");
                return;
            }
        }
    }
}

impl Engine {
    /// The gate of a provider, with the limit of the settings, or the one of the service itself
    /// when it has one (the local voice service does one synthesis at a time, whatever the
    /// settings say).
    fn gate_of(&self, provider: &ProviderId) -> Arc<tokio::sync::Semaphore> {
        let settings = self.settings().max_concurrent_jobs_per_provider;
        let limit = service_job_limit(provider).map_or(settings, |cap| cap.min(settings));
        self.jobs.gate(provider, usize::from(limit))
    }

    /// Waits for a free slot of the provider's gate.
    async fn wait_for_slot(&self, provider: &ProviderId) -> Option<GatePermit> {
        let permit = self.gate_of(provider).acquire_owned().await.ok()?;
        Some(GatePermit {
            permit: Some(permit),
            wake: self.jobs.wake_handle(),
        })
    }

    /// Starts a task for every job that a worker may take and has none: the resumed jobs at
    /// once, the queued ones while their provider has a free slot, oldest first.
    async fn spawn_ready_jobs(self: &Arc<Self>) {
        let listed = self
            .blocking_db(|db| Ok(db.list_jobs(&JobFilter::default().in_states(&WORKABLE))?))
            .await;
        let jobs = match listed {
            Ok(jobs) => jobs,
            Err(error) => {
                tracing::error!(%error, "cannot list the jobs to run");
                return;
            }
        };
        for job in jobs {
            if self.jobs.is_claimed(job.id) {
                continue;
            }
            let permit = if job.state == JobState::Queued {
                match self.gate_of(&job.provider).try_acquire_owned() {
                    Ok(permit) => Some(GatePermit {
                        permit: Some(permit),
                        wake: self.jobs.wake_handle(),
                    }),
                    // No free slot: it stays queued until one is released.
                    Err(_) => continue,
                }
            } else {
                None
            };
            if !self.jobs.claim(job.id) {
                continue;
            }
            let claim = Claim {
                engine: self.clone(),
                id: job.id,
            };
            let engine = self.clone();
            let id = job.id;
            let running = self.jobs.spawn(async move {
                let _claim = claim;
                drive(engine, id, permit).await;
            });
            if !running {
                self.jobs.release(job.id);
            }
        }
    }
}

/// The dispatcher: scans, starts the tasks, sleeps until woken. Holds the engine only while it
/// scans, so that dropping the engine ends it.
pub(super) async fn dispatch(engine: Weak<Engine>, wake: Arc<Notify>) {
    loop {
        {
            let Some(engine) = engine.upgrade() else {
                return;
            };
            engine.jobs.reap();
            engine.spawn_ready_jobs().await;
        }
        wake.notified().await;
    }
}
