//! The storyboard step (US4): the voice and the key image of every shot, the choice between
//! takes, and the second pause (FR-014, FR-015, FR-016, FR-019, FR-019a, FR-020, FR-021).
//!
//! ```text
//! script validated ──hook──▶ storyboard_generate
//!                              │ pass 1: a Voice job per line without a current voice
//!                              │ pass 2: an Image job per shot without a current key image,
//!                              │         for the shots that do not wait for a voice
//!                              ▼
//!            voice arrives ──▶ the shot lasts lead-in + voice + tail (rounded up to the video
//!                              model's step, at most what the models accept)
//!                              └─▶ its key image is asked (the duration is known by now)
//! ```
//!
//! * [`Engine::storyboard_generate`] is idempotent: an element that is current, or already in the
//!   queue, is left alone, so it also resumes a launch that the budget cap or a missing key had
//!   stopped. Every speaking character must have a voice, checked before anything is queued.
//! * [`Engine::element_regenerate`] queues one new take of one element (a voice, a key image).
//!   The previous takes stay (FR-019); the new one becomes the take in use only when the element
//!   had none or was out of date, otherwise the user chooses it with [`Engine::take_select`].
//!   Only that element is billed (SC-007). A key image is asked again with a fresh seed, which
//!   makes the request a new one for the cache: asking for the same picture twice would
//!   otherwise be served by the cache and give the same picture. A voice request has no seed: an
//!   identical one (same text, voice, settings, model) is served by the cache, for free.
//! * [`Engine::take_import`] copies the user's own key image or clip into the shot (FR-019a):
//!   free, immediately the take in use. A clip replaces the video step of the shot.
//! * [`Engine::storyboard_validate`] is the second pause: every shot needs its voice (when it has
//!   a line) and its key image (unless the user's own clip stands in), and the user must confirm
//!   at least the cost of the video and lip-sync steps that are left
//!   ([`Engine::storyboard_estimate`]). It then runs [`StageHook::StoryboardValidated`].
//!
//! # The duration of a shot
//!
//! `leadIn 0.25 s + voice + tail 0.35 s`, rounded **up** to the duration the video model accepts
//! (its minimum and its step), and at most 10 s, or less when the video
//! model, or the lip-sync model for a line spoken on screen, accepts less. A line that needs
//! more still gets that longest shot, and [`Engine::script_warnings`] keeps reporting it as
//! `LineTooLong` (measured on the voice itself), so the user can split it. A silent shot keeps
//! its planned duration. The duration follows the voice **in use**: choosing another voice take
//! changes it.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    AssetPath, Capability, Episode, EpisodeId, EpisodeStage, JobId, Line, MediaMeta, ModelRef,
    Series, SeriesId, Shot, ShotId, StageAction, Take, TakeId, TakeKind, TakeOrigin, UsdMicros,
    ValidationError, VoiceAssignment,
};
use tc_providers::params::effective_duration_s;
use tc_providers::{GenRequest, VoiceRequest};
use tc_store::db::JobFilter;
use tc_store::{EpisodeRepo, ImportKind, SeriesRepo};

use super::estimate::{PENDING, Pending};
use super::script::{DURATION_EPSILON_S, MAX_LINE_S, prompt_error};
use super::{StageHook, StageHookHandler, model_spec, stage_locked};
use crate::cache::kind_slug;
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::jobs::{
    JobCompletionHandler, JobContext, JobResult, JobSpec, JobTarget, ShotTakeHandler, TargetKind,
};
use crate::prompts::build_keyframe_request_with_override;
use crate::providers::request_voice_id;
use crate::series::import_file_blocking;

// ---------------------------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------------------------

/// What [`Engine::element_regenerate`] queued.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegenerateOutcome {
    /// The job that makes the new take. `None` only when the identical request was served by the
    /// cache: the new take already exists ([`cache_hit_take`](Self::cache_hit_take)) and cost
    /// nothing.
    pub job_id: Option<JobId>,
    /// What the generation costs (what it would have cost, for a cache hit): shown to the user
    /// before it is billed.
    pub estimate: UsdMicros,
    /// The take created from the cache, when there is no job.
    pub cache_hit_take: Option<Take>,
}

/// A storyboard that was validated, and what became of the video step.
#[derive(Debug, Clone)]
pub struct StoryboardValidation {
    /// The episode, validated (stage `StoryboardValidated`).
    pub episode: Episode,
    /// The outcome of the step launched by the validation
    /// ([`StageHook::StoryboardValidated`]); `Ok` when nothing is registered. A failure does not
    /// undo the validation.
    pub next_step: Result<(), AppError>,
}

// ---------------------------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------------------------

/// Registers the storyboard step: the completion handler of the shot takes (a voice that arrives
/// sets the duration of its shot and launches its key image) and the hook that launches the
/// storyboard when the script is validated. [`register_pipeline_handlers`] calls it.
///
/// [`register_pipeline_handlers`]: super::register_pipeline_handlers
pub fn register_storyboard_handlers(engine: &Engine) {
    engine.register_job_handler(TargetKind::ShotTake, Arc::new(StoryboardTakeHandler));
    engine.set_stage_hook(StageHook::ScriptValidated, Arc::new(LaunchStoryboard));
}

/// `ScriptValidated` -> the voices, then the key images (FR-014).
struct LaunchStoryboard;

#[async_trait]
impl StageHookHandler for LaunchStoryboard {
    async fn run(
        &self,
        engine: &Engine,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError> {
        engine
            .storyboard_generate(series_id, episode_id)
            .await
            .map(drop)
    }
}

/// What is done with the takes of the shots: the built-in handler, then, for a voice, the new
/// duration of the shot and the key image that was waiting for it; for a clip, the lip-sync of
/// its shot; for a clip or a lip-sync, the move to `Assembly` once every shot has its final
/// video (the video step, see [`super::video`]).
struct StoryboardTakeHandler;

#[async_trait]
impl JobCompletionHandler for StoryboardTakeHandler {
    async fn on_success(
        &self,
        engine: &Engine,
        job: &JobContext,
        result: JobResult,
    ) -> Result<(), AppError> {
        ShotTakeHandler.on_success(engine, job, result).await?;
        if let JobTarget::ShotTake { shot_id, kind } = job.target {
            match kind {
                TakeKind::Voice => engine.after_voice(job, shot_id).await?,
                TakeKind::Video | TakeKind::LipSync => {
                    engine
                        .after_video_take(job.series_id, job.episode_id, shot_id, kind)
                        .await;
                }
                TakeKind::Keyframe | TakeKind::Music | TakeKind::Sfx => {}
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// The duration of a shot
// ---------------------------------------------------------------------------------------------

/// The length of the voice of `shot` that is in use, in seconds: what was measured on the file,
/// else the end of the last word. `None` without a voice, or when nothing says how long it is.
pub(super) fn voice_duration_s(shot: &Shot) -> Option<f32> {
    let take = shot.active_take(TakeKind::Voice)?;
    let positive = |seconds: &f32| seconds.is_finite() && *seconds > 0.0;
    take.media.duration_s.filter(positive).or_else(|| {
        take.media
            .word_timings
            .as_ref()
            .and_then(|words| words.last())
            .map(|word| word.end_s)
            .filter(positive)
    })
}

/// What a shot with a line needs, before rounding: lead-in, voice and tail. Without a voice, the
/// planned duration (the estimate made with the script).
pub(super) fn needed_duration_s(shot: &Shot) -> f32 {
    voice_duration_s(shot).map_or(shot.planned_duration_s, |voice| {
        Line::LEAD_IN_S + voice + Line::TAIL_S
    })
}

/// The longest shot the models accept: 10 s (what the writing prompt promises), or less when the
/// video model of the episode accepts less, or, for a line spoken on screen, the lip-sync model.
pub(super) fn max_shot_duration_s(engine: &Engine, episode: &Episode, on_screen: bool) -> f32 {
    let max_of = |capability| {
        model_spec(engine, episode, capability)
            .and_then(|spec| spec.limits.max_duration_s)
            .map_or(f32::INFINITY, |seconds| seconds as f32)
    };
    let video = MAX_LINE_S.min(max_of(Capability::Video));
    if on_screen {
        video.min(max_of(Capability::LipSync))
    } else {
        video
    }
}

/// `needed_s` rounded up to what the video model accepts (minimum and step), then cut to `limit_s`.
fn final_duration_s(needed_s: f32, video: Option<&ModelSpec>, limit_s: f32) -> f32 {
    let rounded = video.map_or(needed_s, |spec| {
        effective_duration_s(spec, f64::from(needed_s)) as f32
    });
    rounded.min(limit_s)
}

/// What `shot` lasts according to its voice in use: lead-in, voice and tail, rounded up to what
/// the video model accepts, at most [`max_shot_duration_s`]. `None` for a shot without a line,
/// or whose voice has no known length.
fn duration_from_voice_s(engine: &Engine, episode: &Episode, shot: &Shot) -> Option<f32> {
    shot.line.as_ref()?;
    let voice_s = voice_duration_s(shot)?;
    let limit_s = max_shot_duration_s(engine, episode, shot.needs_lipsync());
    let video = model_spec(engine, episode, Capability::Video);
    Some(final_duration_s(
        Line::LEAD_IN_S + voice_s + Line::TAIL_S,
        video.as_ref(),
        limit_s,
    ))
}

/// Gives the shot the duration of its voice in use. `true` when the duration changed.
fn retime(engine: &Engine, episode: &mut Episode, shot_id: ShotId) -> bool {
    let Some(duration_s) = episode
        .shot(shot_id)
        .and_then(|shot| duration_from_voice_s(engine, episode, shot))
    else {
        return false;
    };
    let Some(shot) = episode.shot_mut(shot_id) else {
        return false;
    };
    let changed = (shot.planned_duration_s - duration_s).abs() > DURATION_EPSILON_S;
    shot.planned_duration_s = duration_s;
    changed
}

/// Flags what was built on the element of `shot` that just changed (FR-020): the elements that
/// exist and depend on it become « to regenerate ». `duration_changed`: the shot now lasts
/// another time (the video must follow).
fn flag_dependents_of(shot: &mut Shot, kind: TakeKind, duration_changed: bool) {
    let mut flag = |dependent: TakeKind| {
        if !shot.takes.list(dependent).is_empty() {
            shot.stale.set(dependent, true);
        }
    };
    match kind {
        TakeKind::Keyframe => {
            flag(TakeKind::Video);
            flag(TakeKind::LipSync);
        }
        TakeKind::Voice => {
            flag(TakeKind::LipSync);
            if duration_changed {
                flag(TakeKind::Video);
            }
        }
        TakeKind::Video => flag(TakeKind::LipSync),
        TakeKind::LipSync | TakeKind::Music | TakeKind::Sfx => {}
    }
}

// ---------------------------------------------------------------------------------------------
// What is loaded for an operation
// ---------------------------------------------------------------------------------------------

/// The series and the episode as they are on disk, and where the images of the series are.
struct Loaded {
    series_dir: std::path::PathBuf,
    series: Series,
    episode: Episode,
}

pub(super) fn invalid(message: impl AsRef<str>, key: &str) -> AppError {
    AppError::new(AppErrorKind::Validation, message, key)
}

/// A paid element of a shot (the ones this step makes).
fn is_storyboard_kind(kind: TakeKind) -> bool {
    matches!(kind, TakeKind::Voice | TakeKind::Keyframe)
}

/// A non-blank override, trimmed.
pub(super) fn normalized(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

impl Engine {
    fn load_for_storyboard(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Loaded, AppError> {
        let (series_handle, episode_handle) = self.locate_episode(series_id, episode_id)?;
        let series = SeriesRepo::new(self.workspace()).load(&series_handle.folder)?;
        let episode =
            EpisodeRepo::new(self.workspace()).load(&series_handle, &episode_handle.folder)?;
        Ok(Loaded {
            series_dir: series_handle.dir,
            series,
            episode,
        })
    }

    /// The elements of the episode that have a job in the queue.
    pub(super) async fn pending_elements(
        &self,
        episode_id: EpisodeId,
    ) -> Result<Pending, AppError> {
        let jobs = self
            .blocking_db(move |db| {
                Ok(db.list_jobs(&JobFilter::episode(episode_id).in_states(&PENDING))?)
            })
            .await?;
        Ok(Pending::of(&jobs))
    }

    /// The model asked for by the user: in the catalog, and of the right step.
    pub(super) fn requested_model(
        &self,
        requested: Option<ModelRef>,
        capability: Capability,
    ) -> Result<Option<ModelSpec>, AppError> {
        let Some(requested) = requested else {
            return Ok(None);
        };
        let spec = self.catalog().get(&requested).ok_or_else(|| {
            invalid(
                format!(
                    "model {}/{} is not in the catalog",
                    requested.provider, requested.model
                ),
                "errors.modelUnknown",
            )
            .with_param("provider", requested.provider.as_str())
            .with_param("model", requested.model.clone())
        })?;
        if spec.capability != capability {
            return Err(invalid(
                format!(
                    "{} is a {} model, a {capability} model is needed",
                    spec.key(),
                    spec.capability
                ),
                "errors.capabilityMismatch",
            )
            .with_param("model", spec.key())
            .with_param("capability", capability.as_str()));
        }
        Ok(Some(spec.clone()))
    }

    /// The voice model for a character: the one the voice is bound to, else the one asked for,
    /// else the one of the episode, else the first of the catalog; always one of the service that
    /// holds the voice.
    ///
    /// A voice bound to a model ([`VoiceAssignment::model`]: the engines of the local voice
    /// service, whose voices are not interchangeable) is only ever spoken by that model: the
    /// default of the episode is set aside, and a model asked for that is another one is refused
    /// (`errors.voiceModelMismatch`). A model the catalog no longer has is `errors.noVoiceModel`.
    fn voice_model(
        &self,
        episode: &Episode,
        voice: &VoiceAssignment,
        requested: Option<ModelSpec>,
    ) -> Result<ModelSpec, AppError> {
        let wrong_service = |spec: &ModelSpec| {
            let error = invalid(
                format!(
                    "{} cannot speak with a voice of {}{}",
                    spec.key(),
                    voice.provider,
                    voice
                        .model
                        .as_deref()
                        .map_or_else(String::new, |bound| format!(" (bound to {bound})"))
                ),
                "errors.voiceModelMismatch",
            )
            .with_param("model", spec.key())
            .with_param("provider", voice.provider.as_str());
            match &voice.model {
                Some(bound) => error.with_param("voiceModel", bound.clone()),
                None => error,
            }
        };
        if let Some(bound) = voice.model.as_deref() {
            if let Some(spec) = requested
                .as_ref()
                .filter(|spec| spec.provider != voice.provider || spec.model_id != bound)
            {
                return Err(wrong_service(spec));
            }
            return self.bound_voice_model(&voice.provider, bound);
        }
        if let Some(spec) = requested {
            return if spec.provider == voice.provider {
                Ok(spec)
            } else {
                Err(wrong_service(&spec))
            };
        }
        model_spec(self, episode, Capability::Voice)
            .filter(|spec| spec.provider == voice.provider)
            .or_else(|| {
                self.catalog()
                    .for_capability(Capability::Voice)
                    .find(|spec| spec.provider == voice.provider && !spec.deprecated)
                    .cloned()
            })
            .ok_or_else(|| {
                invalid(
                    format!("the catalog has no voice model for {}", voice.provider),
                    "errors.noVoiceModel",
                )
                .with_param("provider", voice.provider.as_str())
            })
    }

    /// The `Voice` job of the line of `shot`: the voice, the settings and the language come from
    /// the character and the series; `text_override` is spoken in place of the line.
    fn voice_job(
        &self,
        loaded: &Loaded,
        shot: &Shot,
        requested: Option<ModelSpec>,
        text_override: Option<String>,
    ) -> Result<JobSpec, AppError> {
        let line = shot.line.as_ref().ok_or_else(|| {
            invalid(
                format!("shot {} has no line: there is no voice to make", shot.id),
                "errors.regenerate.noLine",
            )
            .with_param("shotId", shot.id.to_string())
        })?;
        let voice = loaded
            .series
            .character(line.speaker)
            .and_then(|character| character.voice.as_ref())
            .ok_or_else(|| voice_missing(&loaded.series, [shot]))?;
        let spec = self.voice_model(&loaded.episode, voice, requested)?;
        let text = text_override.clone().unwrap_or_else(|| line.text.clone());
        let chars = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
        Ok(JobSpec {
            series_id: loaded.series.id,
            episode_id: loaded.episode.id,
            target: JobTarget::ShotTake {
                shot_id: shot.id,
                kind: TakeKind::Voice,
            },
            model: spec.model_ref(),
            request: GenRequest::Voice(VoiceRequest {
                // A voice described by a text travels with its description.
                voice_id: request_voice_id(voice),
                text,
                settings: voice.settings,
                language: loaded.series.language.clone(),
            }),
            estimate_input: EstimateInput::for_chars(chars),
            prompt_override: text_override,
        })
    }

    /// The `Image` job of the key image of `shot`. `prompt_override` is the scene the user wrote
    /// in place of the description of the shot; a `seed` makes the request a new one.
    async fn keyframe_job(
        &self,
        loaded: &Loaded,
        shot: &Shot,
        requested: Option<ModelSpec>,
        prompt_override: Option<String>,
        seed: Option<u64>,
    ) -> Result<JobSpec, AppError> {
        let spec = requested
            .or_else(|| model_spec(self, &loaded.episode, Capability::Image))
            .ok_or_else(|| {
                invalid("the catalog has no model for key images", "errors.noModel")
                    .with_param("capability", Capability::Image.as_str())
            })?;
        let series_dir = loaded.series_dir.clone();
        let request = build_keyframe_request_with_override(
            &loaded.series,
            &loaded.episode,
            shot,
            &spec,
            prompt_override.as_deref(),
            |asset: &AssetPath| series_dir.join(asset.as_path()),
        )
        .map_err(prompt_error)?;
        let references = u32::try_from(request.references.len()).unwrap_or(u32::MAX);
        // Reading and hashing the reference images is blocking work.
        let mut image = tokio::task::spawn_blocking(move || request.to_image_request())
            .await?
            .map_err(|error| {
                AppError::new(
                    AppErrorKind::Io,
                    format!("a reference image cannot be read: {error}"),
                    "errors.referenceImageUnreadable",
                )
                .with_param("reason", error.to_string())
            })?;
        image.seed = seed;
        Ok(JobSpec {
            series_id: loaded.series.id,
            episode_id: loaded.episode.id,
            target: JobTarget::ShotTake {
                shot_id: shot.id,
                kind: TakeKind::Keyframe,
            },
            model: spec.model_ref(),
            request: GenRequest::Image(image),
            estimate_input: EstimateInput::for_images(1, references),
            prompt_override,
        })
    }
}

/// The `Validation` error that names the characters who speak without a voice.
fn voice_missing<'a>(series: &Series, shots: impl IntoIterator<Item = &'a Shot>) -> AppError {
    let mut names: Vec<String> = Vec::new();
    for shot in shots {
        let Some(line) = &shot.line else {
            continue;
        };
        let name = series.character(line.speaker).map_or_else(
            || line.speaker.to_string(),
            |character| character.name.clone(),
        );
        if !names.contains(&name) {
            names.push(name);
        }
    }
    invalid(
        format!(
            "no voice is chosen for: {}. Choose one in the series before the voices are made",
            names.join(", ")
        ),
        "errors.storyboard.voiceMissing",
    )
    .with_param("characters", names)
}

// ---------------------------------------------------------------------------------------------
// storyboard_generate
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Launches the voices, then the key images, of every shot that does not have them yet
    /// (FR-014, FR-015, FR-016).
    ///
    /// * Pass 1 queues a `Voice` job for each line without a current voice (none, or out of
    ///   date, and not already being made), with the voice and settings of its character.
    /// * Pass 2 queues an `Image` job for each shot without a current key image, except the
    ///   shots that wait for their voice: their key image is asked when the voice arrives, so
    ///   that the duration of the shot is known (see the module documentation).
    ///
    /// Returns the jobs queued by this call; a key image that follows a voice is queued later,
    /// by the completion handler. Calling it again queues only what is still missing, which is
    /// how the user resumes after raising the cap or connecting a service.
    ///
    /// # Errors
    ///
    /// `StageLocked` before the script is validated; `Validation` when a speaking character has
    /// no voice (`errors.storyboard.voiceMissing`, `characters` names them: nothing is queued) or
    /// when a request cannot be built; `ProviderNotConnected`; `BudgetExceeded`. A refusal in the
    /// middle stops the launch: what was queued before it stays and runs, nothing after it is
    /// created.
    pub async fn storyboard_generate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Vec<JobId>, AppError> {
        let loaded = self.load_for_storyboard(series_id, episode_id)?;
        if !loaded.episode.allows(Capability::Voice) {
            return Err(stage_locked(loaded.episode.stage, "storyboard_generate"));
        }
        let pending = self.pending_elements(episode_id).await?;

        // Pass 1: the voices. All the characters are checked before the first job is queued.
        let wanted: Vec<&Shot> = loaded
            .episode
            .shots()
            .iter()
            .filter(|shot| shot.line.is_some() && pending.needs(shot, TakeKind::Voice))
            .collect();
        let speaking_without_voice: Vec<&Shot> = wanted
            .iter()
            .copied()
            .filter(|shot| {
                shot.line
                    .as_ref()
                    .and_then(|line| loaded.series.character(line.speaker))
                    .is_none_or(|character| character.voice.is_none())
            })
            .collect();
        if !speaking_without_voice.is_empty() {
            return Err(voice_missing(&loaded.series, speaking_without_voice));
        }
        // Every voice has its model before the first job is queued (a voice bound to a model the
        // catalog does not have must not leave the voices before it paid for nothing).
        let specs = wanted
            .iter()
            .map(|shot| self.voice_job(&loaded, shot, None, None))
            .collect::<Result<Vec<_>, _>>()?;
        let mut jobs = Vec::new();
        for spec in specs {
            jobs.extend(self.enqueue(spec).await?.job_id);
        }

        // Pass 2: the key images that do not wait for a voice. A voice served by the cache was
        // attached (and its key image queued) by pass 1: read the episode again.
        let loaded = self.load_for_storyboard(series_id, episode_id)?;
        let pending = self.pending_elements(episode_id).await?;
        for shot in loaded.episode.shots() {
            // A shot whose voice is not current has its voice queued (pass 1, or earlier): its
            // key image follows the voice.
            let waits_for_voice = shot.line.is_some() && !has_current(shot, TakeKind::Voice);
            if waits_for_voice || !pending.needs(shot, TakeKind::Keyframe) {
                continue;
            }
            let spec = self.keyframe_job(&loaded, shot, None, None, None).await?;
            jobs.extend(self.enqueue(spec).await?.job_id);
        }
        Ok(jobs)
    }
}

/// The element has a take in use that is not out of date.
pub(super) fn has_current(shot: &Shot, kind: TakeKind) -> bool {
    shot.active_take(kind).is_some() && !shot.stale.get(kind)
}

// ---------------------------------------------------------------------------------------------
// A voice arrives
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// What follows a voice that was attached to its shot: the shot lasts what the voice in use
    /// lasts, then its key image is asked if it has none (the duration is known by now).
    ///
    /// The take is paid and attached already, so a key image that cannot be queued (the cap, a
    /// service that is not connected) must not turn the voice job into a failure: it is logged,
    /// `budget://blocked` was announced by the budget check, and the next `storyboard_generate`
    /// starts it again.
    async fn after_voice(&self, job: &JobContext, shot_id: ShotId) -> Result<(), AppError> {
        self.with_episode(job.series_id, job.episode_id, move |_, episode| {
            retime(self, episode, shot_id);
            Ok(())
        })
        .await?;
        if let Err(error) = self
            .launch_keyframe(job.series_id, job.episode_id, shot_id)
            .await
        {
            tracing::info!(shot = %shot_id, %error, "the key image that follows the voice was not queued");
        }
        Ok(())
    }

    /// Queues the key image of one shot when it needs one and the stage allows it.
    async fn launch_keyframe(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
    ) -> Result<(), AppError> {
        let loaded = self.load_for_storyboard(series_id, episode_id)?;
        let Some(shot) = loaded.episode.shot(shot_id) else {
            return Ok(());
        };
        if !loaded.episode.allows(Capability::Image) {
            return Ok(());
        }
        let pending = self.pending_elements(episode_id).await?;
        if !pending.needs(shot, TakeKind::Keyframe) {
            return Ok(());
        }
        let spec = self.keyframe_job(&loaded, shot, None, None, None).await?;
        self.enqueue(spec).await?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// element_regenerate
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Queues a new take of the voice, of the key image, of the clip or of the lip-sync of a
    /// shot, with another instruction and/or another model (FR-019, FR-021).
    ///
    /// `prompt_override` is the text to speak (voice), the scene to draw (key image) or the
    /// motion to film (clip), in place of the line / the description of the shot; it is kept on
    /// the take. A lip-sync has no instruction. `model_override` must be a model of the same
    /// step. The estimate is returned before anything is billed. The old takes stay.
    ///
    /// * For a voice or a key image, the new take becomes the one in use when the element had
    ///   none or was out of date, else the user chooses it with
    ///   [`take_select`](Self::take_select).
    /// * For a clip or a lip-sync (stage `StoryboardValidated` on), the new take replaces the one
    ///   in use, and a new clip brings the lip-sync of its shot back with it; see
    ///   [`video`](super::video).
    ///
    /// Only this element is billed (SC-007). See the module documentation for the cache: a key
    /// image is always a new request, an unchanged voice, clip or lip-sync is served by the
    /// cache.
    ///
    /// # Errors
    ///
    /// `Validation`: the kind is not a voice, a key image, a clip or a lip-sync
    /// (`errors.regenerate.kindNotSupported`), the shot has no line, the
    /// model is unknown or of another step, or an input of a clip or lip-sync is missing (see
    /// [`video`](super::video)); `StageLocked` before the script is validated (before the
    /// storyboard is validated for a clip or a lip-sync);
    /// `NotFound` (shot); `Conflict` (`errors.regenerate.inProgress`) when this element is already
    /// being generated; `ProviderNotConnected`; `BudgetExceeded`.
    pub async fn element_regenerate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        kind: TakeKind,
        prompt_override: Option<String>,
        model_override: Option<ModelRef>,
    ) -> Result<RegenerateOutcome, AppError> {
        if matches!(kind, TakeKind::Video | TakeKind::LipSync) {
            return self
                .video_element_regenerate(
                    series_id,
                    episode_id,
                    shot_id,
                    kind,
                    prompt_override,
                    model_override,
                )
                .await;
        }
        if !is_storyboard_kind(kind) {
            return Err(invalid(
                format!(
                    "{kind:?} cannot be regenerated: only a voice, a key image, a clip or a lip-sync"
                ),
                "errors.regenerate.kindNotSupported",
            )
            .with_param("kind", format!("{kind:?}")));
        }
        let loaded = self.load_for_storyboard(series_id, episode_id)?;
        if !loaded.episode.allows(kind.capability()) {
            return Err(stage_locked(loaded.episode.stage, "element_regenerate"));
        }
        let shot = loaded
            .episode
            .shot(shot_id)
            .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
        let requested = self.requested_model(model_override, kind.capability())?;
        let prompt_override = normalized(prompt_override);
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
            TakeKind::Voice => self.voice_job(&loaded, shot, requested, prompt_override)?,
            _ => {
                let seed = fresh_seed();
                self.keyframe_job(&loaded, shot, requested, prompt_override, Some(seed))
                    .await?
            }
        };
        let outcome = self.enqueue(spec).await?;
        Ok(RegenerateOutcome {
            job_id: outcome.job_id,
            estimate: outcome.estimate,
            cache_hit_take: outcome.cache_hit_take,
        })
    }
}

/// A seed nobody has used: it makes the request of a regenerated key image a new one.
fn fresh_seed() -> u64 {
    let id = TakeId::new().as_uuid().as_u128();
    // The low 64 bits of a UUID v7 are random.
    u64::try_from(id & u128::from(u64::MAX)).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// take_select, take_import
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Makes `take_id` the take in use for `kind` of a shot (FR-019). The element is no longer
    /// « to regenerate » (the user chose), and what was built on it is flagged instead
    /// (FR-020): a new key image makes the video and the lip-sync stale, a new voice the
    /// lip-sync (and the video, when the shot now lasts another time: the duration follows the
    /// voice in use). Choosing the take already in use changes nothing but the flag. Once the
    /// video step is open, a clip that is chosen is given the lip-sync it needs and does not
    /// have (free when it was made before: the cache has it, see [`video`](super::video)).
    ///
    /// # Errors
    ///
    /// `Validation` for a kind that has no takes in a shot (music, sound effect); `NotFound`
    /// (shot, or a take that is not in the list of that kind of the shot).
    pub async fn take_select(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        kind: TakeKind,
        take_id: TakeId,
    ) -> Result<Episode, AppError> {
        if !matches!(
            kind,
            TakeKind::Voice | TakeKind::Keyframe | TakeKind::Video | TakeKind::LipSync
        ) {
            return Err(invalid(
                format!("{kind:?} takes do not belong to a shot"),
                "errors.takeSelect.kindNotSupported",
            )
            .with_param("kind", format!("{kind:?}")));
        }
        self.with_episode(series_id, episode_id, move |_, episode| {
            let shot = episode
                .shot_mut(shot_id)
                .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
            if !shot.takes.list(kind).iter().any(|take| take.id == take_id) {
                return Err(AppError::not_found(format!("{kind:?} take {take_id}")));
            }
            let changed = shot.active.get(kind) != Some(take_id);
            shot.active.set(kind, Some(take_id));
            shot.stale.set(kind, false);
            if changed {
                let duration_changed = kind == TakeKind::Voice && retime(self, episode, shot_id);
                if let Some(shot) = episode.shot_mut(shot_id) {
                    flag_dependents_of(shot, kind, duration_changed);
                }
            }
            Ok(())
        })
        .await?;
        if kind == TakeKind::Video {
            // The lip-sync of the clip that was chosen (free when it was made before: the
            // cache has it) and, if it was the last thing missing, the move to `Assembly`.
            self.after_video_take(series_id, episode_id, shot_id, kind)
                .await;
        }
        self.load_episode(series_id, episode_id)
    }

    /// Imports the user's own key image (PNG, JPG, WebP) or clip (MP4, MOV, WebM) as a take of a
    /// shot (FR-019a): the file is copied into `takes/<shotId>/`, checked and measured, and the
    /// new take is `Imported`, free, and becomes the take in use. A key image is animated like a
    /// generated one; a clip replaces the video step of the shot (the lip-sync stays when a line
    /// is spoken on screen), so it is left out of the cost of the video step. What was built on
    /// the replaced element is flagged (FR-020).
    ///
    /// Allowed from the validation of the script on, the same as the voices and key images.
    ///
    /// # Errors
    ///
    /// `Validation` for another kind (`errors.takeImport.kindNotSupported`), a file that is not
    /// of the right kind or too big, or that ffprobe cannot read (`errors.takeImport.unreadable`);
    /// `StageLocked`; `NotFound` (shot); `Io`. A refused import leaves no copy behind.
    pub async fn take_import(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        kind: TakeKind,
        source: &Path,
    ) -> Result<Episode, AppError> {
        let import_kind = match kind {
            TakeKind::Keyframe => ImportKind::Image,
            TakeKind::Video => ImportKind::Video,
            _ => {
                return Err(invalid(
                    format!("a {kind:?} cannot be imported: only a key image or a clip"),
                    "errors.takeImport.kindNotSupported",
                )
                .with_param("kind", format!("{kind:?}")));
            }
        };
        let (_, episode_handle) = self.locate_episode(series_id, episode_id)?;
        let episode = self.load_episode(series_id, episode_id)?;
        if episode.stage < EpisodeStage::ScriptValidated {
            return Err(stage_locked(episode.stage, "take_import"));
        }
        if episode.shot(shot_id).is_none() {
            return Err(AppError::not_found(format!("shot {shot_id}")));
        }

        let take_id = TakeId::new();
        let stem = format!("{}-{take_id}", kind_slug(kind));
        let imported =
            import_file_blocking(source, episode_handle.takes_dir(shot_id), stem, import_kind)
                .await?;
        let copy = imported.abs.clone();
        let attached = async {
            let file = imported.rel_to(&episode_handle.dir)?;
            let media = self.measure_import(&copy, kind).await?;
            let mut take = Take::new(kind, file, TakeOrigin::Imported);
            take.id = take_id;
            take.media = media;
            self.with_episode(series_id, episode_id, move |_, episode| {
                let shot = episode
                    .shot_mut(shot_id)
                    .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
                let takes = shot
                    .takes
                    .list_mut(kind)
                    .ok_or_else(|| AppError::internal("a shot take kind has no list"))?;
                takes.push(take);
                shot.active.set(kind, Some(take_id));
                shot.stale.set(kind, false);
                flag_dependents_of(shot, kind, false);
                Ok(())
            })
            .await
        }
        .await;
        if let Err(error) = attached {
            crate::series::remove_file_quietly(&copy);
            return Err(error);
        }
        if kind == TakeKind::Video {
            // A clip of the user's own replaces the video job; once the video step is open, a
            // line spoken on screen still needs its lip-sync, and the episode may be complete.
            self.after_video_take(series_id, episode_id, shot_id, kind)
                .await;
        }
        self.load_episode(series_id, episode_id)
    }

    /// The technical metadata of an imported file. Without ffmpeg there is none (the file was
    /// checked by its content when it was copied); with it, a file that cannot be read is refused.
    async fn measure_import(&self, file: &Path, kind: TakeKind) -> Result<MediaMeta, AppError> {
        let Some(tools) = self.ffmpeg() else {
            return Ok(MediaMeta::default());
        };
        let unreadable = |reason: String| {
            invalid(
                format!("the file cannot be used as a {kind:?}: {reason}"),
                "errors.takeImport.unreadable",
            )
            .with_param("reason", reason)
        };
        match tc_render::probe::probe(&tools, file).await {
            Ok(info) if info.has_video => Ok(info.meta),
            Ok(_) => Err(unreadable("it has no picture".to_owned())),
            Err(error) => Err(unreadable(error.to_string())),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// storyboard_estimate, storyboard_validate
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// What the video and lip-sync steps still cost: the amount to confirm to validate the
    /// storyboard (FR-014, FR-021). Free. A shot with a clip of the user's own is left out of the
    /// video step; the lip-sync of the lines spoken on screen is counted (see
    /// [`episode_estimate`](Self::episode_estimate)).
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io`.
    pub async fn storyboard_estimate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<UsdMicros, AppError> {
        let estimate = self.episode_estimate(series_id, episode_id).await?;
        Ok([Capability::Video, Capability::LipSync]
            .into_iter()
            .map(|capability| {
                estimate
                    .by_capability
                    .get(&capability)
                    .copied()
                    .unwrap_or(UsdMicros::ZERO)
            })
            .fold(UsdMicros::ZERO, UsdMicros::saturating_add))
    }

    /// Validates the storyboard: the second pause (FR-014, US4 scenario 5).
    ///
    /// Every shot needs a current voice (when it has a line) and a current key image, unless the
    /// user's own clip stands in for the video of the shot (then the key image is optional).
    /// `confirm_cost` must be at least [`storyboard_estimate`](Self::storyboard_estimate): the
    /// user saw the amount and agrees. The stage is saved, then
    /// [`StageHook::StoryboardValidated`] launches the video step.
    ///
    /// # Errors
    ///
    /// `StageLocked` unless the stage is `ScriptValidated`; `Validation` listing every missing
    /// or out-of-date element (`violations`: `script.shots[i].voice` / `.keyframe`, with the code
    /// `voice.missing`, `voice.stale`, `keyframe.missing`, `keyframe.stale`), or the cost that
    /// is not confirmed (`errors.storyboard.costNotConfirmed`, params `estimate` and
    /// `confirmed`, in micro-dollars). A failure of the next step is in
    /// [`StoryboardValidation::next_step`], not here.
    pub async fn storyboard_validate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        confirm_cost: UsdMicros,
    ) -> Result<StoryboardValidation, AppError> {
        let episode = self.load_episode(series_id, episode_id)?;
        episode.stage.transition(StageAction::ValidateStoryboard)?;
        check_storyboard_complete(&episode)?;
        let estimate = self.storyboard_estimate(series_id, episode_id).await?;
        if confirm_cost < estimate {
            return Err(AppError::new(
                AppErrorKind::Validation,
                format!(
                    "the cost of the video step is {estimate} and only {confirm_cost} was confirmed"
                ),
                "errors.storyboard.costNotConfirmed",
            )
            .with_param("estimate", estimate.micros())
            .with_param("confirmed", confirm_cost.micros()));
        }

        // The episode may have changed while the estimate was computed: check again, then move.
        self.with_episode(series_id, episode_id, |_, episode| {
            episode.stage.transition(StageAction::ValidateStoryboard)?;
            check_storyboard_complete(episode)?;
            episode.apply(StageAction::ValidateStoryboard)?;
            Ok(())
        })
        .await?;
        let episode = self.load_episode(series_id, episode_id)?;
        let next_step = self.on_storyboard_validated(series_id, episode_id).await;
        if let Err(error) = &next_step {
            tracing::warn!(%error, "the step after the storyboard validation could not start");
        }
        Ok(StoryboardValidation { episode, next_step })
    }
}

/// Every shot has what the video step needs, or the violations (all of them, in shot order).
fn check_storyboard_complete(episode: &Episode) -> Result<(), AppError> {
    let mut violations = Vec::new();
    let mut check = |index: usize, element: &str, shot: &Shot, kind: TakeKind| {
        let path = format!("script.shots[{index}].{element}");
        if shot.active_take(kind).is_none() {
            violations.push(ValidationError::new(path, format!("{element}.missing")));
        } else if shot.stale.get(kind) {
            violations.push(ValidationError::new(path, format!("{element}.stale")));
        }
    };
    for (index, shot) in episode.shots().iter().enumerate() {
        if shot.line.is_some() {
            check(index, "voice", shot, TakeKind::Voice);
        }
        // The user's own clip is the video of the shot: the key image is not needed to make it.
        let own_clip = !shot.stale.get(TakeKind::Video)
            && shot
                .active_take(TakeKind::Video)
                .is_some_and(|take| take.origin == TakeOrigin::Imported);
        if !own_clip {
            check(index, "keyframe", shot, TakeKind::Keyframe);
        }
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations.into())
    }
}

#[cfg(test)]
mod tests {
    use tc_catalog::Catalog;
    use tc_domain::{Framing, JobId, TakeOrigin, WordTiming};
    use tc_testkit::builders::{TestEpisode, TestSeries};

    use super::*;

    fn video_model() -> ModelSpec {
        let (catalog, _) = Catalog::load_embedded(None);
        let model = catalog
            .default_for(Capability::Video)
            .expect("the catalog has a default video model");
        assert_eq!(
            model.limits.duration_step_s,
            Some(1.0),
            "the test counts on a 1 s step"
        );
        model.clone()
    }

    fn take_of(kind: TakeKind) -> Take {
        Take::new(
            kind,
            AssetPath::new(format!("takes/s/{kind:?}.mp4")).unwrap(),
            TakeOrigin::Generated {
                job_id: JobId::new(),
            },
        )
    }

    // ------------------------------------------------------------------ the duration of a shot

    #[test]
    fn a_shot_lasts_its_voice_and_the_margins_rounded_up_to_the_step() {
        let video = video_model();
        let lasts = |needed| final_duration_s(needed, Some(&video), 10.0);
        // The lead-in and the tail are 0.6 s: 4.2 s of voice make 4.8 s, so 5 s.
        assert_eq!(lasts(0.25 + 4.2 + 0.35), 5.0);
        // Exactly on a step stays there (no jump to the next second for float noise)...
        assert_eq!(lasts(0.25 + 3.4 + 0.35), 4.0);
        // ... and a little over goes up.
        assert_eq!(lasts(4.01), 5.0);
        // The model's minimum is the shortest shot.
        assert_eq!(
            lasts(0.25 + 0.5 + 0.35),
            video.limits.min_duration_s.unwrap() as f32
        );
    }

    #[test]
    fn a_shot_never_lasts_more_than_the_models_accept() {
        let video = video_model();
        assert_eq!(final_duration_s(11.6, Some(&video), 10.0), 10.0);
        // The limit of the lip-sync model can be tighter than the video model's.
        assert_eq!(final_duration_s(6.6, Some(&video), 5.0), 5.0);
    }

    #[test]
    fn without_a_video_model_the_duration_is_not_rounded() {
        assert!((final_duration_s(4.2, None, 10.0) - 4.2).abs() < 1e-6);
        assert_eq!(final_duration_s(12.0, None, 10.0), 10.0);
    }

    #[test]
    fn the_length_of_a_voice_is_measured_or_read_from_its_words() {
        let mut shot = Shot::new("Un plan.", Framing::Medium);
        assert_eq!(voice_duration_s(&shot), None, "no voice");

        let mut voice = take_of(TakeKind::Voice);
        voice.media.word_timings = Some(vec![
            WordTiming {
                word: "Quoi".to_owned(),
                start_s: 0.0,
                end_s: 0.4,
            },
            WordTiming {
                word: "donc".to_owned(),
                start_s: 0.5,
                end_s: 1.25,
            },
        ]);
        let id = voice.id;
        shot.takes.voice.push(voice);
        shot.active.voice = Some(id);
        assert_eq!(
            voice_duration_s(&shot),
            Some(1.25),
            "the end of the last word"
        );

        shot.takes.voice[0].media.duration_s = Some(2.0);
        assert_eq!(
            voice_duration_s(&shot),
            Some(2.0),
            "the measured length wins"
        );

        // A length that makes no sense is ignored.
        shot.takes.voice[0].media.duration_s = Some(0.0);
        assert_eq!(voice_duration_s(&shot), Some(1.25));
    }

    #[test]
    fn a_shot_needs_its_voice_to_be_measured_by_the_voice() {
        let mut shot = Shot::new("Un plan.", Framing::Medium);
        shot.planned_duration_s = 7.0;
        assert_eq!(needed_duration_s(&shot), 7.0, "the estimate of the script");
        let mut voice = take_of(TakeKind::Voice);
        voice.media.duration_s = Some(2.0);
        let id = voice.id;
        shot.takes.voice.push(voice);
        shot.active.voice = Some(id);
        assert!((needed_duration_s(&shot) - 2.6).abs() < 1e-6);
    }

    // ------------------------------------------------------------------------ what depends on what

    fn shot_with_everything() -> Shot {
        let mut shot = Shot::new("Un plan.", Framing::Medium);
        for kind in [
            TakeKind::Voice,
            TakeKind::Keyframe,
            TakeKind::Video,
            TakeKind::LipSync,
        ] {
            let take = take_of(kind);
            shot.active.set(kind, Some(take.id));
            shot.takes.list_mut(kind).unwrap().push(take);
        }
        shot
    }

    fn stale_kinds(shot: &Shot) -> Vec<TakeKind> {
        [
            TakeKind::Voice,
            TakeKind::Keyframe,
            TakeKind::Video,
            TakeKind::LipSync,
        ]
        .into_iter()
        .filter(|kind| shot.stale.get(*kind))
        .collect()
    }

    #[test]
    fn another_key_image_makes_the_video_and_the_lip_sync_stale() {
        let mut shot = shot_with_everything();
        flag_dependents_of(&mut shot, TakeKind::Keyframe, false);
        assert_eq!(stale_kinds(&shot), vec![TakeKind::Video, TakeKind::LipSync]);
    }

    #[test]
    fn another_voice_makes_the_lip_sync_stale_and_the_video_only_if_the_shot_changed_length() {
        let mut shot = shot_with_everything();
        flag_dependents_of(&mut shot, TakeKind::Voice, false);
        assert_eq!(stale_kinds(&shot), vec![TakeKind::LipSync]);
        let mut shot = shot_with_everything();
        flag_dependents_of(&mut shot, TakeKind::Voice, true);
        assert_eq!(stale_kinds(&shot), vec![TakeKind::Video, TakeKind::LipSync]);
    }

    #[test]
    fn another_video_makes_the_lip_sync_stale_and_the_lip_sync_nothing() {
        let mut shot = shot_with_everything();
        flag_dependents_of(&mut shot, TakeKind::Video, false);
        assert_eq!(stale_kinds(&shot), vec![TakeKind::LipSync]);
        let mut shot = shot_with_everything();
        flag_dependents_of(&mut shot, TakeKind::LipSync, true);
        assert_eq!(stale_kinds(&shot), vec![]);
    }

    #[test]
    fn only_what_exists_can_be_stale() {
        let mut shot = Shot::new("Un plan.", Framing::Medium);
        let take = take_of(TakeKind::Keyframe);
        shot.takes.keyframe.push(take);
        flag_dependents_of(&mut shot, TakeKind::Keyframe, true);
        assert_eq!(stale_kinds(&shot), vec![], "no video and no lip-sync yet");
    }

    // ------------------------------------------------------------------ the second pause

    fn storyboard() -> Episode {
        let series = TestSeries::mr_lonely().series;
        TestEpisode::storyboard_ready(&series, 3).episode
    }

    fn codes(error: &AppError) -> Vec<(String, String)> {
        error.params["violations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["path"].as_str().unwrap().to_owned(),
                    v["code"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn a_complete_storyboard_can_be_validated() {
        assert!(check_storyboard_complete(&storyboard()).is_ok());
    }

    #[test]
    fn every_missing_or_stale_element_is_listed_in_shot_order() {
        let mut episode = storyboard();
        let shots = &mut episode.script.as_mut().unwrap().shots;
        shots[0].active.set(TakeKind::Voice, None);
        shots[1].stale.set(TakeKind::Keyframe, true);
        shots[2].active.set(TakeKind::Keyframe, None);
        let error = check_storyboard_complete(&episode).unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(
            codes(&error),
            vec![
                (
                    "script.shots[0].voice".to_owned(),
                    "voice.missing".to_owned()
                ),
                (
                    "script.shots[1].keyframe".to_owned(),
                    "keyframe.stale".to_owned()
                ),
                (
                    "script.shots[2].keyframe".to_owned(),
                    "keyframe.missing".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn the_users_own_clip_stands_in_for_the_key_image_but_not_for_the_voice() {
        let mut episode = storyboard();
        let shots = &mut episode.script.as_mut().unwrap().shots;
        let mut clip = take_of(TakeKind::Video);
        clip.origin = TakeOrigin::Imported;
        let id = clip.id;
        shots[0].takes.video.push(clip);
        shots[0].active.video = Some(id);
        shots[0].active.set(TakeKind::Keyframe, None);
        shots[0].active.set(TakeKind::Voice, None);
        let error = check_storyboard_complete(&episode).unwrap_err();
        assert_eq!(
            codes(&error),
            vec![(
                "script.shots[0].voice".to_owned(),
                "voice.missing".to_owned()
            )]
        );

        // A clip that is out of date does not.
        shots_of(&mut episode)[0].stale.set(TakeKind::Video, true);
        let error = check_storyboard_complete(&episode).unwrap_err();
        assert!(codes(&error).contains(&(
            "script.shots[0].keyframe".to_owned(),
            "keyframe.missing".to_owned()
        )));
    }

    fn shots_of(episode: &mut Episode) -> &mut Vec<Shot> {
        &mut episode.script.as_mut().unwrap().shots
    }

    #[test]
    fn an_override_is_kept_only_when_it_says_something() {
        assert_eq!(normalized(None), None);
        assert_eq!(normalized(Some("  \n ".to_owned())), None);
        assert_eq!(
            normalized(Some("  plus fort ".to_owned())).as_deref(),
            Some("plus fort")
        );
    }

    #[test]
    fn two_seeds_are_not_the_same() {
        let seeds: std::collections::HashSet<u64> = (0..50).map(|_| fresh_seed()).collect();
        assert_eq!(seeds.len(), 50);
    }
}
