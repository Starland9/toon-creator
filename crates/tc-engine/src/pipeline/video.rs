//! The video step (US5): an animated clip for every shot, the lips of the speaker synchronized
//! with the voice, and the episode ready to be assembled (FR-014, FR-017, FR-018, FR-019,
//! FR-022, FR-025..FR-027).
//!
//! ```text
//! storyboard validated ──hook──▶ video_generate
//!                                  │ a Video job per shot without a current clip
//!                                  │   (a clip of the user's own is a current clip)
//!                                  │ a LipSync job per shot with a line on screen whose clip is
//!                                  │   there and whose lip-sync is not
//!                                  ▼
//!                clip arrives ──▶ its lip-sync is queued (line on screen)
//!        lip-sync arrives ─┐
//!        clip arrives ─────┴──▶ every shot has its final video? ──▶ stage `Assembly`
//! ```
//!
//! * [`Engine::video_generate`] is idempotent: an element that is current, or already in the
//!   queue, is left alone, so it also resumes a launch that the cap, a missing key or an account
//!   out of credit had stopped. The first refusal stops the launch: what was queued before it
//!   stays and runs, nothing after it is created (the clips already paid for are never asked
//!   again). The jobs queued before a refusal are named in the `launched` parameter of the error.
//! * The follow-ups run in the completion handler of the shot takes (see
//!   `Engine::after_video_take`): a clip that arrives queues the lip-sync of its shot, a clip
//!   or a lip-sync that arrives may complete the episode. They never fail the job that was paid:
//!   a lip-sync that cannot be queued (the cap, a service not connected) is logged, announced
//!   (`budget://blocked`) and queued again by the next `video_generate`.
//! * A clip of the user's own (`Engine::take_import`) replaces the video job of its shot, but
//!   a line spoken on screen still needs its lip-sync: the import queues it when the video step
//!   is open, `video_generate` when it opens.
//! * `Engine::element_regenerate` also redoes a clip or a lip-sync. As the lip-sync is built
//!   on the clip and the assembly on both, the new take **replaces** the one in use (the
//!   previous one stays in the takes: FR-019, [`Engine::take_select`] brings it back): the
//!   element is flagged « to regenerate » for the time it takes, and the lip-sync that depended
//!   on the old clip is flagged too and made again from the new clip. Only this shot is billed
//!   (SC-007).
//!
//! # What a clip is asked
//!
//! The first frame is the key image in use, the prompt is [`build_video_prompt`] (or the
//! instruction of the user), the duration is the one of the shot (the adapter types it and keeps
//! it within what the model accepts, see [`effective_duration_s`]), the resolution the default of
//! the model. The estimate is what the validation of the storyboard showed: the same formulas.
//! A clip is requested without sound when the model allows it (the catalog's `defaults` and
//! `paramMap`); the native sound that remains is dropped when the episode is assembled.
//!
//! A video request has no seed: an identical one (same key image, prompt, duration, model) is
//! served by the cache, for free, as a voice is. Another instruction or another model makes a
//! new request. The same holds for a lip-sync, whose request is only the clip and the voice.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    Capability, Episode, EpisodeId, JobId, ModelRef, Series, SeriesId, Shot, ShotId, StageAction,
    TakeKind,
};
use tc_providers::params::effective_duration_s;
use tc_providers::{GenRequest, LipSyncRequest, LocalFile, VideoRequest};
use tc_store::{EpisodeRepo, SeriesRepo};

use super::estimate::Pending;
use super::storyboard::{RegenerateOutcome, has_current, invalid, normalized};
use super::{StageHook, StageHookHandler, model_spec, stage_locked};
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::jobs::{JobSpec, JobTarget};
use crate::prompts::build_video_prompt;

// ---------------------------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------------------------

/// Registers the hook that launches the video step when the storyboard is validated (FR-014).
/// [`register_pipeline_handlers`] calls it; the follow-ups of the clips and lip-syncs are part of
/// the completion handler of the shot takes (`register_storyboard_handlers`).
///
/// [`register_pipeline_handlers`]: super::register_pipeline_handlers
pub fn register_video_handlers(engine: &Engine) {
    engine.set_stage_hook(StageHook::StoryboardValidated, Arc::new(LaunchVideos));
}

/// `StoryboardValidated` -> the clips, then the lip-syncs (FR-014).
struct LaunchVideos;

#[async_trait]
impl StageHookHandler for LaunchVideos {
    async fn run(
        &self,
        engine: &Engine,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError> {
        engine.video_generate(series_id, episode_id).await.map(drop)
    }
}

// ---------------------------------------------------------------------------------------------
// What a shot needs
// ---------------------------------------------------------------------------------------------

/// The next thing the video step makes for `shot`, if anything: its clip when it has no current
/// one, else, for a line spoken on screen, its lip-sync once the clip is there. Nothing while the
/// clip is being made (its lip-sync is queued when it arrives).
fn next_for(shot: &Shot, pending: &Pending) -> Option<TakeKind> {
    if pending.needs(shot, TakeKind::Video) {
        return Some(TakeKind::Video);
    }
    let clip_is_there = has_current(shot, TakeKind::Video);
    (clip_is_there && shot.needs_lipsync() && pending.needs(shot, TakeKind::LipSync))
        .then_some(TakeKind::LipSync)
}

/// The shot has its final video, and it is up to date: the clip, and, for a line spoken on
/// screen, the lip-sync of it (data-model.md §5).
fn final_video_current(shot: &Shot) -> bool {
    has_current(shot, TakeKind::Video)
        && (!shot.needs_lipsync() || has_current(shot, TakeKind::LipSync))
}

/// Every shot has its final video (and there is at least one shot).
fn videos_ready(episode: &Episode) -> bool {
    let shots = episode.shots();
    !shots.is_empty() && shots.iter().all(final_video_current)
}

/// What a clip of `shot` costs with `spec`: the duration as the model bills it. The same as
/// [`episode_estimate`](Engine::episode_estimate) counts.
fn video_input(spec: &ModelSpec, shot: &Shot) -> EstimateInput {
    EstimateInput::for_seconds(effective_duration_s(
        spec,
        f64::from(shot.planned_duration_s),
    ))
}

/// What the lip-sync of `shot` costs with `spec`: it processes the clip, which lasts what the
/// video model makes of the shot. The same as [`episode_estimate`](Engine::episode_estimate)
/// counts.
fn lipsync_input(video: Option<&ModelSpec>, spec: &ModelSpec, shot: &Shot) -> EstimateInput {
    let planned_s = f64::from(shot.planned_duration_s);
    let clip_s = video.map_or(planned_s, |video| effective_duration_s(video, planned_s));
    EstimateInput::for_seconds(effective_duration_s(spec, clip_s))
}

// ---------------------------------------------------------------------------------------------
// What is loaded, and the jobs
// ---------------------------------------------------------------------------------------------

/// The series and the episode as they are on disk, and where the episode is.
struct Loaded {
    series: Series,
    episode: Episode,
    dir: PathBuf,
}

/// The input of a job that is not there: the shot has no such take in use.
fn input_missing(shot: &Shot, input: &str) -> AppError {
    invalid(
        format!("shot {} has no {input} to start from", shot.id),
        "errors.video.inputMissing",
    )
    .with_param("shotId", shot.id.to_string())
    .with_param("input", input)
}

/// Reads and hashes a file of the episode (blocking work).
async fn local_file(path: PathBuf) -> Result<LocalFile, AppError> {
    tokio::task::spawn_blocking(move || LocalFile::from_path(&path))
        .await?
        .map_err(|error| {
            AppError::new(
                AppErrorKind::Io,
                format!("an input file cannot be read: {error}"),
                "errors.video.inputUnreadable",
            )
            .with_param("reason", error.to_string())
        })
}

impl Engine {
    fn load_for_video(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Loaded, AppError> {
        let (series_handle, episode_handle) = self.locate_episode(series_id, episode_id)?;
        let series = SeriesRepo::new(self.workspace()).load(&series_handle.folder)?;
        let episode =
            EpisodeRepo::new(self.workspace()).load(&series_handle, &episode_handle.folder)?;
        Ok(Loaded {
            series,
            episode,
            dir: episode_handle.dir,
        })
    }

    /// The input file of a job: the file of the take of `kind` in use.
    async fn input_file(
        loaded: &Loaded,
        shot: &Shot,
        kind: TakeKind,
        name: &str,
    ) -> Result<LocalFile, AppError> {
        let take = shot
            .active_take(kind)
            .ok_or_else(|| input_missing(shot, name))?;
        local_file(loaded.dir.join(take.file.as_path())).await
    }

    /// The `Video` job of `shot`: its key image brought to life. `prompt_override` is the motion
    /// the user wrote in place of the generated prompt; `requested` the model he chose.
    async fn video_job(
        &self,
        loaded: &Loaded,
        shot: &Shot,
        requested: Option<ModelSpec>,
        prompt_override: Option<String>,
    ) -> Result<JobSpec, AppError> {
        let spec = requested
            .or_else(|| model_spec(self, &loaded.episode, Capability::Video))
            .ok_or_else(|| {
                invalid("the catalog has no model for videos", "errors.noModel")
                    .with_param("capability", Capability::Video.as_str())
            })?;
        let start_image = Self::input_file(loaded, shot, TakeKind::Keyframe, "keyframe").await?;
        let prompt = prompt_override
            .clone()
            .unwrap_or_else(|| build_video_prompt(&loaded.series, shot));
        Ok(JobSpec {
            series_id: loaded.series.id,
            episode_id: loaded.episode.id,
            target: JobTarget::ShotTake {
                shot_id: shot.id,
                kind: TakeKind::Video,
            },
            model: spec.model_ref(),
            request: GenRequest::Video(VideoRequest {
                start_image,
                prompt,
                duration_s: shot.planned_duration_s,
                resolution: None,
            }),
            estimate_input: video_input(&spec, shot),
            prompt_override,
        })
    }

    /// The `LipSync` job of `shot`: the clip in use and the voice in use.
    async fn lipsync_job(
        &self,
        loaded: &Loaded,
        shot: &Shot,
        requested: Option<ModelSpec>,
    ) -> Result<JobSpec, AppError> {
        let spec = requested
            .or_else(|| model_spec(self, &loaded.episode, Capability::LipSync))
            .ok_or_else(|| {
                invalid("the catalog has no model for lip-sync", "errors.noModel")
                    .with_param("capability", Capability::LipSync.as_str())
            })?;
        let video = Self::input_file(loaded, shot, TakeKind::Video, "video").await?;
        let audio = Self::input_file(loaded, shot, TakeKind::Voice, "voice").await?;
        let video_model = model_spec(self, &loaded.episode, Capability::Video);
        Ok(JobSpec {
            series_id: loaded.series.id,
            episode_id: loaded.episode.id,
            target: JobTarget::ShotTake {
                shot_id: shot.id,
                kind: TakeKind::LipSync,
            },
            model: spec.model_ref(),
            request: GenRequest::LipSync(LipSyncRequest { video, audio }),
            estimate_input: lipsync_input(video_model.as_ref(), &spec, shot),
            prompt_override: None,
        })
    }

    /// Queues what `kind` says for `shot` (a clip or a lip-sync), with the models of the
    /// episode. `None` when the request was served by the cache: the take is already attached.
    async fn launch(
        &self,
        loaded: &Loaded,
        shot: &Shot,
        kind: TakeKind,
    ) -> Result<Option<JobId>, AppError> {
        let spec = match kind {
            TakeKind::LipSync => self.lipsync_job(loaded, shot, None).await?,
            _ => self.video_job(loaded, shot, None, None).await?,
        };
        Ok(self.enqueue(spec).await?.job_id)
    }
}

// ---------------------------------------------------------------------------------------------
// video_generate
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Launches the clips, then the lip-syncs, of every shot that does not have them yet
    /// (FR-014, FR-017, FR-018).
    ///
    /// * A `Video` job for each shot without a current clip: none, or out of date, and not
    ///   already being made. A clip the user imported is a current clip.
    /// * A `LipSync` job for each shot with a line spoken on screen whose clip is there (made or
    ///   imported) and whose lip-sync is not. The lip-sync of a clip that is still being made is
    ///   queued when the clip arrives, by the completion handler.
    ///
    /// Returns the jobs queued by this call. Calling it again queues only what is still
    /// missing, which is how the user resumes after raising the cap, topping up an account or
    /// connecting a service. When everything is already there, the episode moves on to
    /// `Assembly` (once).
    ///
    /// # Errors
    ///
    /// `StageLocked` before the storyboard is validated; `BudgetExceeded` when the cap refuses
    /// a job (`budget://blocked` was emitted); `ProviderNotConnected`; `Validation` when a
    /// request cannot be built (`errors.video.inputMissing`); `Io`. A refusal in the middle stops
    /// the launch: what was queued before it stays and runs, nothing after it is created, and
    /// the error's `launched` parameter lists the jobs that were queued.
    pub async fn video_generate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Vec<JobId>, AppError> {
        let loaded = self.load_for_video(series_id, episode_id)?;
        if !loaded.episode.allows(Capability::Video) {
            return Err(stage_locked(loaded.episode.stage, "video_generate"));
        }
        let pending = self.pending_elements(episode_id).await?;

        let mut launched = Vec::new();
        let mut refused = None;
        for shot in loaded.episode.shots() {
            let Some(kind) = next_for(shot, &pending) else {
                continue;
            };
            match self.launch(&loaded, shot, kind).await {
                Ok(job) => launched.extend(job),
                Err(error) => {
                    refused = Some(error);
                    break;
                }
            }
        }

        // Everything may already be there (clips of the user's own, a launch that was resumed).
        if let Err(error) = self.advance_when_videos_ready(series_id, episode_id).await {
            tracing::warn!(%error, "the episode could not move on to the assembly");
        }
        match refused {
            None => Ok(launched),
            Some(error) => {
                let names: Vec<String> = launched.iter().map(ToString::to_string).collect();
                Err(error.with_param("launched", names))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What follows a clip or a lip-sync
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// What follows a clip or a lip-sync that was attached to its shot (or a clip the user
    /// imported): the lip-sync of a new clip is queued when the shot speaks on screen, then the
    /// episode moves on to `Assembly` if every shot has its final video.
    ///
    /// The take is paid and attached already, so what cannot be done now (the cap, a service that
    /// is not connected) must not turn the job into a failure: it is logged, `budget://blocked`
    /// was announced by the budget check, and the next [`video_generate`](Self::video_generate)
    /// does it again.
    pub(super) async fn after_video_take(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        kind: TakeKind,
    ) {
        if kind == TakeKind::Video
            && let Err(error) = self.launch_lipsync(series_id, episode_id, shot_id).await
        {
            tracing::info!(shot = %shot_id, %error, "the lip-sync that follows the clip was not queued");
        }
        if let Err(error) = self.advance_when_videos_ready(series_id, episode_id).await {
            tracing::warn!(%error, "the episode could not move on to the assembly");
        }
    }

    /// Queues the lip-sync of one shot when it needs one and the stage allows it.
    async fn launch_lipsync(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
    ) -> Result<(), AppError> {
        let loaded = self.load_for_video(series_id, episode_id)?;
        let Some(shot) = loaded.episode.shot(shot_id) else {
            return Ok(());
        };
        if !loaded.episode.allows(Capability::LipSync) {
            return Ok(());
        }
        let pending = self.pending_elements(episode_id).await?;
        if next_for(shot, &pending) == Some(TakeKind::LipSync) {
            self.launch(&loaded, shot, TakeKind::LipSync).await?;
        }
        Ok(())
    }

    /// Moves the episode from `StoryboardValidated` to `Assembly` when every shot has its final
    /// video (FR-014, data-model.md §5). `true` when it moved. Safe to call at any time and from
    /// several jobs at once: the stage is checked again under the lock of the episode.
    async fn advance_when_videos_ready(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<bool, AppError> {
        let ready = |episode: &Episode| {
            episode.stage.can(StageAction::AllVideosReady) && videos_ready(episode)
        };
        if !ready(&self.load_episode(series_id, episode_id)?) {
            return Ok(false);
        }
        self.with_episode(series_id, episode_id, move |_, episode| {
            if !ready(episode) {
                return Ok(false);
            }
            episode.apply(StageAction::AllVideosReady)?;
            Ok(true)
        })
        .await
    }
}

// ---------------------------------------------------------------------------------------------
// element_regenerate for a clip or a lip-sync
// ---------------------------------------------------------------------------------------------

/// The « to regenerate » flags of a shot that a regeneration sets, to put them back if it cannot
/// start.
#[derive(Debug, Clone, Copy)]
struct Flags {
    video: bool,
    lipsync: bool,
}

impl Engine {
    /// Queues a new clip or a new lip-sync of one shot (US5 scenario 5; the entry point is
    /// [`element_regenerate`](Self::element_regenerate)). See the module documentation: the new
    /// take replaces the one in use, and a new clip brings its lip-sync back with it.
    ///
    /// # Errors
    ///
    /// `StageLocked` before the storyboard is validated; `NotFound` (shot); `Validation`: the
    /// model is unknown or of another step, a lip-sync for a shot without a line spoken on
    /// screen (`errors.regenerate.noOnScreenLine`), an instruction for a lip-sync
    /// (`errors.regenerate.noInstruction`), an input that is missing (`errors.video.inputMissing`,
    /// `input`: `keyframe`, `video` or `voice`); `Conflict` (`errors.regenerate.inProgress`);
    /// `ProviderNotConnected`; `BudgetExceeded`.
    pub(super) async fn video_element_regenerate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        kind: TakeKind,
        prompt_override: Option<String>,
        model_override: Option<ModelRef>,
    ) -> Result<RegenerateOutcome, AppError> {
        let loaded = self.load_for_video(series_id, episode_id)?;
        if !loaded.episode.allows(kind.capability()) {
            return Err(stage_locked(loaded.episode.stage, "element_regenerate"));
        }
        let shot = loaded
            .episode
            .shot(shot_id)
            .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
        let requested = self.requested_model(model_override, kind.capability())?;
        let prompt_override = normalized(prompt_override);
        if kind == TakeKind::LipSync {
            if prompt_override.is_some() {
                return Err(invalid(
                    "a lip-sync is made from the clip and the voice: it has no instruction",
                    "errors.regenerate.noInstruction",
                ));
            }
            if !shot.needs_lipsync() {
                return Err(invalid(
                    format!("shot {shot_id} has no line spoken on screen: nothing to lip-sync"),
                    "errors.regenerate.noOnScreenLine",
                )
                .with_param("shotId", shot_id.to_string()));
            }
        }
        if self
            .pending_elements(episode_id)
            .await?
            .in_progress(shot_id, kind)
        {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("a {kind:?} of shot {shot_id} is already being generated"),
                "errors.regenerate.inProgress",
            )
            .with_param("shotId", shot_id.to_string())
            .with_param("kind", format!("{kind:?}")));
        }

        let spec = match kind {
            TakeKind::LipSync => self.lipsync_job(&loaded, shot, requested).await?,
            _ => {
                self.video_job(&loaded, shot, requested, prompt_override)
                    .await?
            }
        };
        // The flags go first: a take served by the cache is attached while the job is queued.
        let before = self
            .flag_for_replacement(series_id, episode_id, shot_id, kind)
            .await?;
        match self.enqueue(spec).await {
            Ok(outcome) => Ok(RegenerateOutcome {
                job_id: outcome.job_id,
                estimate: outcome.estimate,
                cache_hit_take: outcome.cache_hit_take,
            }),
            Err(error) => {
                if let Err(restore) = self
                    .restore_flags(series_id, episode_id, shot_id, before)
                    .await
                {
                    tracing::warn!(%restore, "the flags of the shot could not be put back");
                }
                Err(error)
            }
        }
    }

    /// Flags what the new take replaces: the element itself (the new take becomes the one in use
    /// when it arrives) and the lip-sync that was made from the old clip. Returns the flags as
    /// they were.
    async fn flag_for_replacement(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        kind: TakeKind,
    ) -> Result<Flags, AppError> {
        self.with_episode(series_id, episode_id, move |_, episode| {
            let shot = episode
                .shot_mut(shot_id)
                .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
            let before = Flags {
                video: shot.stale.get(TakeKind::Video),
                lipsync: shot.stale.get(TakeKind::LipSync),
            };
            if kind == TakeKind::Video {
                shot.stale.set(TakeKind::Video, true);
            }
            if !shot.takes.list(TakeKind::LipSync).is_empty() {
                shot.stale.set(TakeKind::LipSync, true);
            }
            Ok(before)
        })
        .await
    }

    async fn restore_flags(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        before: Flags,
    ) -> Result<(), AppError> {
        self.with_episode(series_id, episode_id, move |_, episode| {
            if let Some(shot) = episode.shot_mut(shot_id) {
                shot.stale.set(TakeKind::Video, before.video);
                shot.stale.set(TakeKind::LipSync, before.lipsync);
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use tc_catalog::Catalog;
    use tc_domain::{AssetPath, Framing, Line, Take, TakeOrigin, UsdMicros};
    use tc_testkit::builders::{TestEpisode, TestSeries};

    use super::*;

    fn take_of(kind: TakeKind) -> Take {
        Take::new(
            kind,
            AssetPath::new(format!("takes/s/{kind:?}.mp4")).unwrap(),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        )
    }

    fn give(shot: &mut Shot, kind: TakeKind) {
        let take = take_of(kind);
        shot.active.set(kind, Some(take.id));
        shot.takes.list_mut(kind).unwrap().push(take);
    }

    fn speaking(off_screen: bool) -> Shot {
        let mut shot = Shot::new("Un plan.", Framing::Medium);
        let speaker = tc_domain::CharacterId::new();
        let mut line = Line::new(speaker, "Bonjour.", "neutre");
        line.off_screen = off_screen;
        shot.line = Some(line);
        shot
    }

    fn model(capability: Capability) -> ModelSpec {
        let (catalog, _) = Catalog::load_embedded(None);
        catalog
            .default_for(capability)
            .expect("the catalog has a default model")
            .clone()
    }

    #[test]
    fn a_shot_without_a_clip_needs_its_clip_first() {
        let pending = Pending::default();
        let silent = Shot::new("Un plan.", Framing::Medium);
        assert_eq!(next_for(&silent, &pending), Some(TakeKind::Video));
        let talking = speaking(false);
        assert_eq!(next_for(&talking, &pending), Some(TakeKind::Video));
    }

    #[test]
    fn a_line_on_screen_needs_its_lip_sync_once_the_clip_is_there() {
        let pending = Pending::default();
        let mut shot = speaking(false);
        give(&mut shot, TakeKind::Video);
        assert_eq!(next_for(&shot, &pending), Some(TakeKind::LipSync));
        give(&mut shot, TakeKind::LipSync);
        assert_eq!(next_for(&shot, &pending), None);
    }

    #[test]
    fn a_silent_shot_or_an_off_screen_line_needs_nothing_after_its_clip() {
        let pending = Pending::default();
        for mut shot in [Shot::new("Un plan.", Framing::Medium), speaking(true)] {
            give(&mut shot, TakeKind::Video);
            assert_eq!(next_for(&shot, &pending), None);
            assert!(final_video_current(&shot));
        }
    }

    #[test]
    fn a_clip_or_a_lip_sync_that_is_out_of_date_is_made_again() {
        let pending = Pending::default();
        let mut shot = speaking(false);
        give(&mut shot, TakeKind::Video);
        give(&mut shot, TakeKind::LipSync);
        shot.stale.set(TakeKind::LipSync, true);
        assert_eq!(next_for(&shot, &pending), Some(TakeKind::LipSync));
        assert!(!final_video_current(&shot));
        // A clip out of date is made again before anything is built on it.
        shot.stale.set(TakeKind::Video, true);
        assert_eq!(next_for(&shot, &pending), Some(TakeKind::Video));
    }

    #[test]
    fn the_final_video_of_a_line_on_screen_is_its_lip_sync() {
        let mut shot = speaking(false);
        give(&mut shot, TakeKind::Video);
        assert!(!final_video_current(&shot), "the clip alone is not final");
        give(&mut shot, TakeKind::LipSync);
        assert!(final_video_current(&shot));
        shot.stale.set(TakeKind::Video, true);
        assert!(
            !final_video_current(&shot),
            "a lip-sync of an old clip is not final"
        );
    }

    #[test]
    fn the_episode_is_ready_when_every_shot_is() {
        let series = TestSeries::mr_lonely().series;
        let ready = TestEpisode::videos_ready(&series, 4).episode;
        assert!(videos_ready(&ready));
        let mut missing = ready.clone();
        let shots = &mut missing.script.as_mut().unwrap().shots;
        shots[0].active.set(TakeKind::LipSync, None);
        assert!(!videos_ready(&missing));
        let mut stale = ready;
        stale.script.as_mut().unwrap().shots[2]
            .stale
            .set(TakeKind::Video, true);
        assert!(!videos_ready(&stale));
        let empty = Episode::new(
            series.id,
            "Vide",
            "Rien",
            vec![series.characters[0].id],
            UsdMicros::ZERO,
        );
        assert!(
            !videos_ready(&empty),
            "an episode without a shot is not ready"
        );
    }

    #[test]
    fn the_estimate_of_a_job_is_the_one_of_the_validation() {
        // The lip-sync is billed for the clip as the video model makes it (rounded up to its
        // step, at least five seconds for the default model), whatever the shot's own length.
        let (video, lipsync) = (model(Capability::Video), model(Capability::LipSync));
        let mut shot = speaking(false);
        shot.planned_duration_s = 4.2;
        let clip = effective_duration_s(&video, 4.2);
        assert_eq!(clip, 5.0);
        assert_eq!(video_input(&video, &shot), EstimateInput::for_seconds(5.0));
        assert_eq!(
            lipsync_input(Some(&video), &lipsync, &shot),
            EstimateInput::for_seconds(effective_duration_s(&lipsync, 5.0))
        );
        // Without a video model, the plan is the length of the shot.
        assert_eq!(
            lipsync_input(None, &lipsync, &shot),
            EstimateInput::for_seconds(effective_duration_s(&lipsync, f64::from(4.2_f32)))
        );
    }
}
