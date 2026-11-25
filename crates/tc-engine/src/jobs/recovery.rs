//! Starting the queue, and what is done with the jobs a previous run left behind
//! (data-model.md §6 « Reprise au démarrage »).
//!
//! | state found            | what happens                                                    |
//! |------------------------|-----------------------------------------------------------------|
//! | `queued`               | runs normally                                                   |
//! | `submitted`, `running` | polling resumes with the saved handle: **never submitted again** |
//! | `downloading`          | the saved answer is downloaded again (or asked for again with the handle) |
//! | `submitting`           | the request may have left: `needs_attention`, the user decides  |
//! | `needs_attention`      | left alone                                                      |
//!
//! Only the `submitting` rows need a write here; for the others the workers simply start from
//! the row, which is the whole point of persisting every step first.

use std::sync::Arc;

use tc_store::db::{JobPatch, JobState};

use super::worker::dispatch;
use super::{JobTiming, RecoveryReport};
use crate::engine::Engine;
use crate::error::AppError;

impl Engine {
    /// Replaces the delays of the queue (the default is the specification: poll every 2 s then
    /// 5 s, back off `2^n` s). Tests use milliseconds.
    pub fn set_job_timing(&self, timing: JobTiming) {
        self.jobs.set_timing(timing);
    }

    /// Recovers what the previous run left, then starts the workers: from now on, queued jobs
    /// run, up to `maxConcurrentJobsPerProvider` per provider.
    ///
    /// Calling it while the queue already runs does nothing (the report is then empty).
    /// Register the completion handlers ([`register_job_handler`](Self::register_job_handler))
    /// first.
    ///
    /// # Errors
    ///
    /// `Io` when the database cannot be read.
    pub async fn start_jobs(self: &Arc<Self>) -> Result<RecoveryReport, AppError> {
        if !self.jobs.begin() {
            return Ok(RecoveryReport::default());
        }
        let report = match self.recover_jobs().await {
            Ok(report) => report,
            Err(error) => {
                // Not running after all: a later call may try again.
                drop(self.jobs.take_tasks());
                return Err(error);
            }
        };
        let dispatcher = dispatch(Arc::downgrade(self), self.jobs.wake_handle());
        self.jobs.spawn(dispatcher);
        self.wake_jobs();
        Ok(report)
    }

    /// Stops the workers where they are, as a crash would: nothing is finished, nothing is
    /// undone, every job keeps the state it had. [`start_jobs`](Self::start_jobs) recovers them
    /// (and a job that was being sent becomes `needs_attention`). Used on shutdown and in tests;
    /// once it returns, no task of the queue holds the engine any more.
    pub async fn stop_jobs(&self) {
        if let Some(mut tasks) = self.jobs.take_tasks() {
            tasks.shutdown().await;
        }
        self.jobs.clear_claims();
    }

    /// Applies the recovery rules to the rows left by the previous run.
    async fn recover_jobs(&self) -> Result<RecoveryReport, AppError> {
        let jobs = self.blocking_db(|db| Ok(db.jobs_to_recover()?)).await?;
        let mut report = RecoveryReport::default();
        for job in jobs {
            match job.state {
                JobState::Queued => report.queued += 1,
                JobState::Submitted | JobState::Running => report.resumed_polling += 1,
                JobState::Downloading => report.redownloading += 1,
                JobState::Submitting => {
                    // The request may have reached the provider before the application stopped:
                    // it may be billed, and it must never be sent again on its own.
                    let patch = JobPatch::none().with_error(
                        "ambiguous",
                        "the application stopped while the request was being sent: \
                         the provider may have started (and billed) the generation",
                    );
                    let moved = self
                        .transition(
                            job.id,
                            &[JobState::Submitting],
                            JobState::NeedsAttention,
                            patch,
                        )
                        .await?;
                    if moved.is_some() {
                        report.needs_attention += 1;
                    }
                }
                _ => {}
            }
        }
        if report != RecoveryReport::default() {
            tracing::info!(?report, "jobs recovered");
        }
        Ok(report)
    }
}
