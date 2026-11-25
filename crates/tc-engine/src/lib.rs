//! Pipeline engine of Toon Creator: orchestrates generation without any GUI.
//!
//! Provides the pipeline stage rules, prompt building, the cost estimates, the budget guard
//! (spending cap enforced in the core), the persisted job queue with its workers, the BLAKE3
//! content cache, invalidation of stale results, and the events observed by the UI and the CLI.
//!
//! * [`engine`]: [`Engine`], built once with [`Engine::open`]; the per-episode lock and
//!   [`Engine::with_episode`], the only way `episode.json` is written.
//! * [`error`]: [`AppError`], the serializable error of every operation.
//! * [`events`]: [`EngineEvent`] and the [`EventSink`] that receives them.
//! * [`cache`]: request fingerprints and the content cache (an identical request is never paid
//!   twice, constitution III).
//! * [`budget`]: the spending cap of an episode (constitution III).
//! * [`jobs`]: the persisted generation queue: workers, retries, recovery after a crash
//!   (constitution III and VI).

pub mod budget;
pub mod cache;
pub mod engine;
pub mod error;
pub mod events;
pub mod jobs;
pub mod prompts;

pub use budget::{BudgetError, BudgetExceeded, BudgetGuard, BudgetStatus, BudgetUsage};
pub use cache::{canonical_request, fingerprint};
pub use engine::{CATALOG_OVERRIDE_FILE, Engine, EngineConfig};
pub use error::{AppError, AppErrorKind};
pub use events::{EngineEvent, EventSink, JobDto, NullSink, RecordingSink, RenderId};
pub use jobs::{
    EnqueueOutcome, JobCompletionHandler, JobContext, JobFailure, JobResult, JobSpec, JobTarget,
    JobTiming, RecoveryReport, ResolveAction, ShotTakeHandler, TargetKind,
};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-engine");
    }
}
