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
//! * [`providers`]: connecting the AI services with the user's keys, and the models they unlock
//!   (constitution II).
//! * [`series`]: series, characters, sets, branding and voice previews (US2); every write of
//!   `series.json` goes through [`Engine::with_series`] (the per-series lock).
//! * [`voices`]: voices designed from a description and cloned from recordings, with the consent
//!   that cloning requires (US2, FR-008d).
//! * [`series_music`]: the one to five background music tracks of a series (US2, FR-032a).
//! * `catalog_store`: the model catalog and [`Engine::reload_catalog`] (US8).
//! * [`ledger`]: the spending summary of an episode and the spending list of a series (US7,
//!   FR-024).
//! * [`logging`]: the `tracing` setup: a daily rotating log file in `<workspace>/logs/` and the
//!   terminal, every line with its secrets masked (constitution II).
//! * [`edit`]: the editing service of an episode: timeline, editing decisions, music and sound
//!   effects, preview and export renders, cover (US6, FR-029..FR-035).

pub mod budget;
pub mod cache;
mod catalog_store;
pub mod edit;
pub mod engine;
pub mod error;
pub mod events;
pub mod jobs;
pub mod ledger;
pub mod logging;
pub mod pipeline;
pub mod prompts;
pub mod providers;
pub mod series;
pub mod series_music;
pub mod voices;

pub use budget::{BudgetError, BudgetExceeded, BudgetGuard, BudgetStatus, BudgetUsage};
pub use cache::{canonical_request, fingerprint};
pub use edit::{
    CoverPatch, EditPatch, ExportOptions, ImportedMedia, MediaGeneration, NonCommercialShot,
    NonCommercialUse, SubtitlePatch, register_edit_handlers,
};
pub use engine::{CATALOG_OVERRIDE_FILE, Engine, EngineConfig};
pub use error::{AppError, AppErrorKind};
pub use events::{EngineEvent, EventSink, JobDto, NullSink, RecordingSink, RenderId};
pub use jobs::{
    EnqueueOutcome, JobCompletionHandler, JobContext, JobFailure, JobResult, JobSpec, JobTarget,
    JobTiming, RecoveryReport, ResolveAction, ShotTakeHandler, TargetKind,
};
pub use ledger::{Amounts, EpisodeSpend, EstimateVsActual, LedgerEntryDto, LedgerSummary};
pub use providers::ProviderInfo;
pub use series::{NewSeries, SeriesPatch, SeriesSummary, VoicePreview};
pub use series_music::GeneratedMusic;
pub use voices::{CloneConsentInput, DesignedPreview, VoiceDesignPreviews};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-engine");
    }
}
