//! Putting work in the queue and taking it out: [`Engine::enqueue`](crate::Engine::enqueue), [`Engine::cancel_job`](crate::Engine::cancel_job),
//! [`Engine::resolve_ambiguous`](crate::Engine::resolve_ambiguous).
//!
//! # `enqueue`
//!
//! ```text
//! validate ─▶ fingerprint ─▶ cache hit? ──yes──▶ free take, handler, done (no job, no check)
//!                               │ no
//!                               ▼
//!        episode lock { same request already queued? ─▶ return that job
//!                       budget check (spent + reserved + estimate <= cap) ─▶ insert `queued` }
//!                               ▼
//!                       announce, wake the workers
//! ```
//!
//! The budget check and the insertion happen under the episode lock, which is what makes the
//! check meaningful: the inserted job is what reserves the money for the next check. A refusal
//! creates nothing.
//!
//! # The fingerprint
//!
//! The `params` of [`fingerprint`] are the body that the model will receive (`ModelSpec.defaults`
//! merged with the request through `paramMap`, `build_body`) plus what is not part of any body
//! but changes the result (the seed, the voice settings); files count by content hash, never by
//! path. A request therefore costs money once, whatever shot it is for.

use serde_json::{Value, json};
use tc_domain::{Fingerprint, JobId, TakeCost, UsdMicros, now};
use tc_providers::{GenRequest, GenericParams, LocalFile, build_body};
use tc_store::db::{JobFilter, JobPatch, JobRecord, JobState};

use super::{
    EnqueueOutcome, JobContext, JobResult, JobSpec, RemoteState, ResolveAction, StoredJob,
    job_not_found,
};
use crate::cache::fingerprint;
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};

/// The states in which an identical request must not be enqueued again.
const IN_PROGRESS: [JobState; 6] = [
    JobState::Queued,
    JobState::Submitting,
    JobState::Submitted,
    JobState::Running,
    JobState::Downloading,
    JobState::NeedsAttention,
];

/// What happened under the episode lock.
enum Locked {
    /// The request is in the cache.
    Hit(tc_store::db::CacheEntry),
    /// The same request is already in progress.
    Existing(JobId),
    /// A job was inserted.
    Inserted(Box<JobRecord>),
}

fn validation(message: impl AsRef<str>, key: &str) -> AppError {
    AppError::new(AppErrorKind::Validation, message, key)
}

/// The `params`, the input files and the text that identify a request (see the module docs).
fn request_parts(
    model: &tc_catalog::ModelSpec,
    request: &GenRequest,
) -> Result<(Value, Vec<LocalFile>, Option<String>), AppError> {
    // Files stand in the body by their content hash: the real URLs only exist at upload time.
    let stand_in = |file: &LocalFile| format!("blake3:{}", file.blake3);
    let body = |params: &GenericParams| -> Result<Value, AppError> {
        build_body(model, params)
            .map(Value::Object)
            .map_err(AppError::from)
    };
    let (body_value, extra, files, text) = match request {
        GenRequest::Text(text) => (
            model.defaults.clone(),
            json!({
                "system": text.system,
                "schemaName": text.schema_name,
                "jsonSchema": text.json_schema,
                "maxOutputTokens": text.max_output_tokens,
            }),
            Vec::new(),
            Some(text.user.clone()),
        ),
        GenRequest::Image(image) => {
            let urls: Vec<String> = image.references.iter().map(stand_in).collect();
            (
                body(&GenericParams::for_image(image, &urls))?,
                json!({ "seed": image.seed }),
                image.references.clone(),
                Some(image.prompt.clone()),
            )
        }
        GenRequest::Video(video) => (
            body(&GenericParams::for_video(
                video,
                &stand_in(&video.start_image),
            ))?,
            Value::Null,
            vec![video.start_image.clone()],
            Some(video.prompt.clone()),
        ),
        GenRequest::Voice(voice) => (
            body(&GenericParams::for_voice(voice))?,
            // The voice id goes in the URL path, not the body: it must be part of the
            // fingerprint, or two characters saying the same line would share one cached take.
            json!({
                "settings": voice.settings,
                "voiceId": voice.voice_id,
                "language": voice.language,
            }),
            Vec::new(),
            Some(voice.text.clone()),
        ),
        GenRequest::LipSync(lipsync) => (
            body(&GenericParams::for_lipsync(
                &stand_in(&lipsync.video),
                &stand_in(&lipsync.audio),
            ))?,
            Value::Null,
            vec![lipsync.video.clone(), lipsync.audio.clone()],
            None,
        ),
        GenRequest::Music(music) => (
            body(&GenericParams::for_music(music))?,
            Value::Null,
            Vec::new(),
            Some(music.prompt.clone()),
        ),
        GenRequest::Sfx(sfx) => (
            body(&GenericParams::for_sfx(sfx))?,
            Value::Null,
            Vec::new(),
            Some(sfx.prompt.clone()),
        ),
    };
    Ok((json!({ "body": body_value, "extra": extra }), files, text))
}

impl Engine {
    /// The model of `spec`, after checking that the request, the model and the target agree.
    fn check_spec(&self, spec: &JobSpec) -> Result<tc_catalog::ModelSpec, AppError> {
        let model = self.catalog().get(&spec.model).ok_or_else(|| {
            validation(
                format!(
                    "model {}/{} is not in the catalog",
                    spec.model.provider, spec.model.model
                ),
                "errors.modelUnknown",
            )
            .with_param("provider", spec.model.provider.as_str())
            .with_param("model", spec.model.model.clone())
        })?;
        let capability = spec.request.capability();
        if model.capability != capability {
            return Err(validation(
                format!(
                    "{} is a {} model, the request is a {capability} one",
                    model.key(),
                    model.capability
                ),
                "errors.capabilityMismatch",
            )
            .with_param("model", model.key())
            .with_param("capability", capability.as_str()));
        }
        if !spec.target.accepts(capability) {
            return Err(validation(
                format!("a {capability} result cannot become {:?}", spec.target),
                "errors.takeKindMismatch",
            )
            .with_param("capability", capability.as_str())
            .with_param("target", format!("{:?}", spec.target.kind())));
        }
        Ok(model.clone())
    }

    /// The fingerprint of the request of `spec`: what [`enqueue`](Self::enqueue) looks up in the
    /// cache. Lets the pipeline tell, before anything is queued, that a generation is free.
    ///
    /// # Errors
    ///
    /// `Validation` when the model is unknown or does not match the request.
    pub fn job_fingerprint(&self, spec: &JobSpec) -> Result<Fingerprint, AppError> {
        let model = self.check_spec(spec)?;
        let (params, files, text) = request_parts(&model, &spec.request)?;
        Ok(fingerprint(
            &model.provider,
            &model.model_id,
            model.capability,
            &params,
            &files,
            text.as_deref(),
        ))
    }

    /// Puts a generation in the queue.
    ///
    /// * A request whose result is already in the cache (and has a file) is **free**: no job, no
    ///   budget check, no key needed. The take is created, handed to the completion handler of
    ///   its target, and returned in `cache_hit_take`.
    /// * The same request, for the same target, already queued or running (or waiting for the
    ///   user) is not queued again: the existing job is returned (`already_in_progress`).
    /// * Otherwise the estimate must fit under the cap of the episode
    ///   (`spent + reserved + estimate <= cap`), or nothing is created and `BudgetExceeded` is
    ///   returned (and `budget://blocked` emitted). Then the job is inserted as `queued`.
    ///
    /// The jobs run once [`start_jobs`](Self::start_jobs) has been called.
    ///
    /// # Errors
    ///
    /// `Validation` (unknown model, capability or target mismatch), `NotFound` (episode),
    /// `ProviderNotConnected` (no key), `BudgetExceeded`, `Io`.
    pub async fn enqueue(&self, spec: JobSpec) -> Result<EnqueueOutcome, AppError> {
        let model = self.check_spec(&spec)?;
        let (params, files, text) = request_parts(&model, &spec.request)?;
        let fingerprint = fingerprint(
            &model.provider,
            &model.model_id,
            model.capability,
            &params,
            &files,
            text.as_deref(),
        );
        let estimate = tc_catalog::estimate(&model, &spec.estimate_input);

        let locked = {
            let _lock = self.episode_lock(spec.episode_id).await;
            self.reserve(&spec, &fingerprint, estimate).await?
        };
        // The lock is released: the handlers write the episode with `with_episode`.

        match locked {
            Locked::Inserted(job) => {
                self.emit_job(&job);
                self.wake_jobs();
                Ok(EnqueueOutcome {
                    job_id: Some(job.id),
                    cache_hit_take: None,
                    estimate,
                    already_in_progress: false,
                })
            }
            Locked::Existing(id) => Ok(EnqueueOutcome {
                job_id: Some(id),
                cache_hit_take: None,
                estimate,
                already_in_progress: true,
            }),
            Locked::Hit(entry) => {
                let take = self.attach_cache_hit(&spec, &fingerprint, &entry).await?;
                Ok(EnqueueOutcome {
                    job_id: None,
                    cache_hit_take: take,
                    estimate,
                    already_in_progress: false,
                })
            }
        }
    }

    /// The part of `enqueue` that needs the episode lock.
    async fn reserve(
        &self,
        spec: &JobSpec,
        fingerprint: &Fingerprint,
        estimate: UsdMicros,
    ) -> Result<Locked, AppError> {
        // Free first: a cache hit costs nothing, so the budget does not apply to it.
        if spec.target.take_kind().is_some()
            && let Some(entry) = self.cache_lookup(fingerprint).await?
        {
            return Ok(Locked::Hit(entry));
        }

        // From here on it costs money: the provider must be usable.
        if self.registry().get(&spec.model.provider).is_none() {
            return Err(AppError::new(
                AppErrorKind::Provider,
                format!("no adapter is registered for {}", spec.model.provider),
                "errors.providerUnknown",
            )
            .with_param("provider", spec.model.provider.as_str()));
        }
        self.provider_key(&spec.model.provider).await?;

        let episode = self.load_episode(spec.series_id, spec.episode_id)?;

        if let Some(existing) = self.find_in_progress(spec, fingerprint).await? {
            return Ok(Locked::Existing(existing));
        }

        self.check_or_emit(&episode, estimate).await?;

        let stored = StoredJob {
            target: spec.target.clone(),
            request: spec.request.clone(),
            prompt_override: spec.prompt_override.clone(),
        };
        let request_json = serde_json::to_string(&stored)
            .map_err(|e| AppError::internal(format!("cannot serialize the request: {e}")))?;
        let at = now();
        let job = JobRecord {
            id: JobId::new(),
            episode_id: spec.episode_id,
            series_id: spec.series_id,
            shot_id: spec.target.shot_id(),
            capability: spec.request.capability(),
            provider: spec.model.provider.clone(),
            model: spec.model.model.clone(),
            fingerprint: fingerprint.clone(),
            request_json,
            state: JobState::Queued,
            attempts: 0,
            remote_json: None,
            estimated: estimate,
            actual: None,
            error_kind: None,
            error_message: None,
            result_take_id: None,
            created_at: at,
            updated_at: at,
        };
        let row = job.clone();
        self.blocking_db(move |db| Ok(db.insert_job(&row)?)).await?;
        Ok(Locked::Inserted(Box::new(job)))
    }

    /// The job of the same episode, with the same fingerprint and the same target, that is not
    /// finished.
    async fn find_in_progress(
        &self,
        spec: &JobSpec,
        fingerprint: &Fingerprint,
    ) -> Result<Option<JobId>, AppError> {
        let episode_id = spec.episode_id;
        let fingerprint = fingerprint.clone();
        let target = spec.target.clone();
        self.blocking_db(move |db| {
            let jobs = db.list_jobs(&JobFilter::episode(episode_id).in_states(&IN_PROGRESS))?;
            Ok(jobs.into_iter().find_map(|job| {
                let same_target = serde_json::from_str::<StoredJob>(&job.request_json)
                    .is_ok_and(|stored| stored.target == target);
                (job.fingerprint == fingerprint && same_target).then_some(job.id)
            }))
        })
        .await
    }

    /// A cache hit: copies the file into the episode and gives the take to the handler.
    async fn attach_cache_hit(
        &self,
        spec: &JobSpec,
        fingerprint: &Fingerprint,
        entry: &tc_store::db::CacheEntry,
    ) -> Result<Option<tc_domain::Take>, AppError> {
        let Some(kind) = spec.target.take_kind() else {
            return Ok(None);
        };
        let (_, episode) = self.locate_episode(spec.series_id, spec.episode_id)?;
        let Some(dir) = spec.target.output_dir(&episode) else {
            return Ok(None);
        };
        let mut take = self
            .materialize_cache_hit(entry, &dir, &episode.dir, kind)
            .await?;
        take.model = Some(spec.model.clone());
        take.prompt_override.clone_from(&spec.prompt_override);

        let context = JobContext {
            job_id: None,
            series_id: spec.series_id,
            episode_id: spec.episode_id,
            target: spec.target.clone(),
            model: spec.model.clone(),
            fingerprint: fingerprint.clone(),
        };
        let result = JobResult {
            files: vec![episode.dir.join(take.file.as_str())],
            word_timings: take.media.word_timings.clone(),
            take: Some(take.clone()),
            json: None,
            cost: TakeCost::ZERO,
            raw_usage: None,
        };
        match self.jobs.handler(spec.target.kind()) {
            Some(handler) => handler.on_success(self, &context, result).await?,
            None => tracing::warn!(
                target = ?spec.target.kind(),
                "no handler registered for this kind of job: the take was not attached"
            ),
        }
        Ok(Some(take))
    }

    // ----------------------------------------------------------------------------- cancel

    async fn job_or_not_found(&self, id: JobId) -> Result<JobRecord, AppError> {
        self.load_job(id).await?.ok_or_else(|| job_not_found(id))
    }

    /// Cancels a job.
    ///
    /// * `queued`: cancelled at once, the money is released;
    /// * `submitted` / `running`: the provider is asked to cancel (an error from the provider
    ///   leaves the job as it is: it may still be billing), then the job is cancelled;
    /// * any other state: `Conflict`. A job being sent or downloaded cannot be stopped without
    ///   losing what is being paid for; a job waiting for the user is resolved with
    ///   [`resolve_ambiguous`](Self::resolve_ambiguous).
    ///
    /// # Errors
    ///
    /// `NotFound`, `Conflict`, or the error of the provider.
    pub async fn cancel_job(&self, id: JobId) -> Result<(), AppError> {
        let job = self.job_or_not_found(id).await?;
        let not_cancellable = |state: JobState| {
            AppError::new(
                AppErrorKind::Conflict,
                format!("job {id} is {state}: it cannot be cancelled now"),
                "errors.jobNotCancellable",
            )
            .with_param("state", state.as_str())
        };
        match job.state {
            JobState::Queued => {
                let cancelled = self
                    .transition(
                        id,
                        &[JobState::Queued],
                        JobState::Cancelled,
                        JobPatch::none(),
                    )
                    .await?;
                if cancelled.is_some() {
                    Ok(())
                } else {
                    let now = self.job_or_not_found(id).await?;
                    Err(not_cancellable(now.state))
                }
            }
            JobState::Submitted | JobState::Running => {
                if let Some(handle) = remote_handle(&job) {
                    let call = self.provider_call(&job.provider).await?;
                    call.adapter().cancel(&call.ctx(self), &handle).await?;
                }
                let cancelled = self
                    .transition(
                        id,
                        &[JobState::Submitted, JobState::Running],
                        JobState::Cancelled,
                        JobPatch::none(),
                    )
                    .await?;
                if cancelled.is_some() {
                    Ok(())
                } else {
                    let now = self.job_or_not_found(id).await?;
                    Err(not_cancellable(now.state))
                }
            }
            other => Err(not_cancellable(other)),
        }
    }

    /// The decision of the user about a job in `needs_attention` (an ambiguous submission, a job
    /// that waited too long, a status the provider refuses).
    ///
    /// * [`Retry`](ResolveAction::Retry): a job the provider already has (its handle is known)
    ///   resumes polling, and one whose answer is saved resumes downloading: nothing is paid
    ///   again. A job without a handle is submitted again: the explicit decision of the user,
    ///   who may pay twice.
    /// * [`Abandon`](ResolveAction::Abandon): the job is cancelled (at the provider too, as far
    ///   as that is possible); nothing is recorded in the ledger.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Conflict` when the job is not in `needs_attention`.
    pub async fn resolve_ambiguous(
        &self,
        id: JobId,
        action: ResolveAction,
    ) -> Result<(), AppError> {
        let job = self.job_or_not_found(id).await?;
        if job.state != JobState::NeedsAttention {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("job {id} is {}: it does not wait for a decision", job.state),
                "errors.jobNotWaiting",
            )
            .with_param("state", job.state.as_str()));
        }
        let remote = job.remote_json.as_deref().and_then(RemoteState::parse);
        let patch = JobPatch::none().clearing_error();
        let moved = match action {
            ResolveAction::Retry => {
                let target = match &remote {
                    Some(state) if state.result.is_some() => JobState::Downloading,
                    Some(state) if state.handle.is_some() => JobState::Submitted,
                    _ => JobState::Queued,
                };
                self.transition(id, &[JobState::NeedsAttention], target, patch)
                    .await?
            }
            ResolveAction::Abandon => {
                if let Some(handle) = remote.and_then(|state| state.handle) {
                    // Best effort: the user gives up either way.
                    match self.provider_call(&job.provider).await {
                        Ok(call) => {
                            if let Err(error) =
                                call.adapter().cancel(&call.ctx(self), &handle).await
                            {
                                tracing::warn!(job = %id, %error, "the provider could not cancel the abandoned job");
                            }
                        }
                        Err(error) => {
                            tracing::warn!(job = %id, %error, "cannot reach the provider to cancel the abandoned job");
                        }
                    }
                }
                self.transition(id, &[JobState::NeedsAttention], JobState::Cancelled, patch)
                    .await?
            }
        };
        if moved.is_none() {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("job {id} changed while it was being resolved"),
                "errors.jobNotWaiting",
            ));
        }
        self.wake_jobs();
        Ok(())
    }
}

/// The provider's handle of a job, when it has one.
fn remote_handle(job: &JobRecord) -> Option<tc_providers::RemoteHandle> {
    job.remote_json
        .as_deref()
        .and_then(RemoteState::parse)
        .and_then(|state| state.handle)
}
