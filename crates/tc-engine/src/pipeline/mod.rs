//! The pipeline of an episode, from the idea to the validated script (US3, FR-009..FR-014).
//!
//! ```text
//! episode_create ──▶ script_generate ──(job: Text)──▶ ScriptDraft ──script_validate──▶ ScriptValidated
//!   (music by rotation)   │                              ▲ script_update                   │ hook
//!                         └── no key / over budget:      └──────── script_unlock ◀─────────┘ ScriptValidated
//!                             the episode exists anyway                                      │
//!                                  storyboard_generate: voices ──▶ key images ◀─────────────┘
//!                                  (element_regenerate, take_select, take_import)
//!                                                │ storyboard_validate (cost confirmed)
//!                                                ▼ hook StoryboardValidated
//!                                      StoryboardValidated ──▶ videos, lip-sync (US5)
//! ```
//!
//! * [`script`]: the operations of the script step on [`Engine`] (`episode_create`,
//!   `script_generate`, `script_update`, `script_validate`, `script_unlock`, `script_warnings`)
//!   and the completion handler of the script job ([`register_pipeline_handlers`]).
//! * [`estimate`]: [`EpisodeEstimate`], what the rest of the episode will cost (FR-013).
//! * [`storyboard`]: the voices and key images of every shot, regenerating one element, choosing
//!   or importing a take, and validating the storyboard (US4, FR-015, FR-016, FR-019, FR-019a).
//! * [`video`]: a clip for every shot, then the lip-sync of the lines spoken on screen, and the
//!   move to `Assembly` once every shot has its final video (US5, FR-014, FR-017, FR-018).
//! * [`StageHook`]: the points where a later step plugs in, so that this one never has to know
//!   about it.
//!
//! # Chaining the steps (FR-014)
//!
//! Creating an episode launches the script by itself. Validating the script is the first pause;
//! what follows it (the voices, then the key images) is the storyboard step, which registers
//! itself with [`Engine::set_stage_hook`] for [`StageHook::ScriptValidated`]
//! ([`register_pipeline_handlers`] does it). The hook runs **after** the validation is saved: if
//! it fails, the script stays validated and the failure is reported next to the episode
//! ([`script::ScriptValidation::next_step`]), so that the user can start the step by hand.
//!
//! Validating the storyboard is the second pause: it needs the video cost to be confirmed, saves
//! the stage, then runs [`StageHook::StoryboardValidated`], where the video step plugs in
//! ([`register_pipeline_handlers`] registers [`video`] there). It reports its outcome the same
//! way ([`storyboard::StoryboardValidation::next_step`]).

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use async_trait::async_trait;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, Episode, EpisodeId, EpisodeStage, SeriesId};

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};

pub mod estimate;
pub mod script;
pub mod storyboard;
pub mod video;

pub use estimate::EpisodeEstimate;
pub use script::{EpisodeCreated, EpisodeDraft, ScriptValidation, register_pipeline_handlers};
pub use storyboard::{RegenerateOutcome, StoryboardValidation, register_storyboard_handlers};
pub use video::register_video_handlers;

/// A moment of the pipeline where another step may plug in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StageHook {
    /// The script has just been validated and saved (stage `ScriptValidated`): the next step
    /// (voices, then key images) may start.
    ScriptValidated,
    /// The storyboard has just been validated and saved (stage `StoryboardValidated`).
    StoryboardValidated,
}

/// What runs at a [`StageHook`]. Registered with [`Engine::set_stage_hook`].
#[async_trait]
pub trait StageHookHandler: Send + Sync {
    /// Runs the next step for the episode. Must not wait for the generations it queues: it
    /// returns once they are in the queue.
    ///
    /// # Errors
    ///
    /// Reported to the caller of the operation that triggered the hook; the operation itself
    /// (the validation) is **not** undone.
    async fn run(
        &self,
        engine: &Engine,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError>;
}

/// The hooks registered with an engine.
#[derive(Default)]
pub(crate) struct StageHooks {
    handlers: RwLock<HashMap<StageHook, Arc<dyn StageHookHandler>>>,
}

impl StageHooks {
    fn set(&self, hook: StageHook, handler: Arc<dyn StageHookHandler>) {
        self.handlers
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(hook, handler);
    }

    fn clear(&self, hook: StageHook) {
        self.handlers
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&hook);
    }

    fn get(&self, hook: StageHook) -> Option<Arc<dyn StageHookHandler>> {
        self.handlers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&hook)
            .cloned()
    }
}

impl Engine {
    /// Registers what runs at `hook` (replacing the previous handler). Do it once, when the
    /// engine is built, next to [`register_pipeline_handlers`].
    pub fn set_stage_hook(&self, hook: StageHook, handler: Arc<dyn StageHookHandler>) {
        self.stage_hooks.set(hook, handler);
    }

    /// Removes what runs at `hook`: the step then stops at the pause and the user starts the next
    /// one by hand (the operations stay available on the engine).
    pub fn clear_stage_hook(&self, hook: StageHook) {
        self.stage_hooks.clear(hook);
    }

    /// The extension point of the script validation: runs the handler of
    /// [`StageHook::ScriptValidated`], if there is one.
    pub(crate) async fn on_script_validated(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError> {
        match self.stage_hooks.get(StageHook::ScriptValidated) {
            Some(handler) => handler.run(self, series_id, episode_id).await,
            None => Ok(()),
        }
    }
}

impl Engine {
    /// The extension point of the storyboard validation: runs the handler of
    /// [`StageHook::StoryboardValidated`], if there is one (the video step).
    pub(crate) async fn on_storyboard_validated(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError> {
        match self.stage_hooks.get(StageHook::StoryboardValidated) {
            Some(handler) => handler.run(self, series_id, episode_id).await,
            None => Ok(()),
        }
    }
}

/// The model of `capability` for this episode: the one chosen for the episode, else the default
/// one (settings, then catalog). `None` when the catalog has none.
pub(crate) fn model_spec(
    engine: &Engine,
    episode: &Episode,
    capability: Capability,
) -> Option<ModelSpec> {
    episode
        .stage_models
        .get(&capability)
        .and_then(|chosen| engine.catalog().get(chosen))
        .or_else(|| {
            engine
                .default_model(capability)
                .and_then(|model| engine.catalog().get(&model))
        })
        .cloned()
}

/// The error of an operation that the stage of the episode does not allow.
pub(crate) fn stage_locked(stage: EpisodeStage, operation: &str) -> AppError {
    AppError::new(
        AppErrorKind::StageLocked,
        format!("{operation} is not allowed in stage {stage:?}"),
        "errors.stageLocked",
    )
    .with_param("from", format!("{stage:?}"))
    .with_param("action", operation)
}
