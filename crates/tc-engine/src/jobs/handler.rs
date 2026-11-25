//! What is done with a finished generation: the [`JobCompletionHandler`].
//!
//! The queue knows how to run a job and keep its result; it does not know what the result is
//! for. The pipeline registers one handler per [`TargetKind`] with
//! [`Engine::register_job_handler`](crate::Engine::register_job_handler), so adding a pipeline step never touches the runner. The
//! handler for [`JobTarget::ShotTake`] (a take of a shot) is built in.
//!
//! A handler runs **after** the money is accounted for (ledger row written, result in the cache),
//! and must be idempotent: after a crash between the handler and the `succeeded` transition it
//! runs again for the same job. If it fails, the job is `failed`, but the result stays on disk
//! and in the cache: enqueuing the same request again is then a free cache hit.

use async_trait::async_trait;

use super::{JobContext, JobFailure, JobResult, JobTarget, TargetKind};
use crate::engine::Engine;
use crate::error::AppError;

/// Receives the outcome of the jobs of one [`TargetKind`].
#[async_trait]
pub trait JobCompletionHandler: Send + Sync {
    /// The generation succeeded (or was served by the cache: `job.job_id` is then `None`).
    ///
    /// Attach the result to the episode with [`Engine::with_episode`](crate::Engine::with_episode). Must be idempotent.
    ///
    /// # Errors
    ///
    /// Any error turns the job into `failed` (the paid result is kept in the cache).
    async fn on_success(
        &self,
        engine: &Engine,
        job: &JobContext,
        result: JobResult,
    ) -> Result<(), AppError>;

    /// The job ended in `failed` (not for `cancelled` or `needs_attention`, which are not final).
    /// Nothing to do by default.
    async fn on_failure(&self, _engine: &Engine, _job: &JobContext, _failure: &JobFailure) {}
}

/// The built-in handler of [`JobTarget::ShotTake`]: appends the take to the shot, makes it the
/// active one when the shot has none (or when the active one is stale: that is what the user
/// regenerates for), and clears the stale flag of that element.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShotTakeHandler;

#[async_trait]
impl JobCompletionHandler for ShotTakeHandler {
    async fn on_success(
        &self,
        engine: &Engine,
        job: &JobContext,
        result: JobResult,
    ) -> Result<(), AppError> {
        let JobTarget::ShotTake { shot_id, kind } = job.target.clone() else {
            return Err(AppError::internal(
                "the shot take handler received another kind of job",
            ));
        };
        let take = result.take.ok_or_else(|| {
            AppError::internal("a shot take job produced no take: nothing to attach")
        })?;
        engine
            .with_episode(job.series_id, job.episode_id, move |_, episode| {
                let shot = episode
                    .shot_mut(shot_id)
                    .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
                let takes = shot.takes.list_mut(kind).ok_or_else(|| {
                    AppError::internal(format!("{kind:?} takes do not belong to a shot"))
                })?;
                if takes.iter().any(|existing| existing.id == take.id) {
                    return Ok(()); // already attached: the job ran this handler before a restart
                }
                let id = take.id;
                takes.push(take);
                if shot.active_take(kind).is_none() || shot.stale.get(kind) {
                    shot.active.set(kind, Some(id));
                }
                shot.stale.set(kind, false);
                Ok(())
            })
            .await
    }
}

impl Engine {
    /// Registers the handler of the jobs of `kind` (replacing the previous one, the built-in
    /// [`ShotTakeHandler`] included). Do it before [`Engine::start_jobs`](crate::Engine::start_jobs).
    pub fn register_job_handler(
        &self,
        kind: TargetKind,
        handler: std::sync::Arc<dyn JobCompletionHandler>,
    ) {
        self.jobs.set_handler(kind, handler);
    }
}
