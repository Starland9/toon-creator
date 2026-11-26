//! The script step (US3): create an episode, have the script written, edit it, validate it.
//!
//! * [`Engine::episode_create`] validates the idea, gives the episode the series music used the
//!   least recently (FR-032a) and **launches the script** (FR-014);
//! * [`Engine::script_generate`] queues a `Text` job; its answer is turned into the script of the
//!   episode by the handler of [`register_pipeline_handlers`] (`parse_script_output` checks it:
//!   an unusable answer fails the job and leaves the episode as it was);
//! * [`Engine::script_update`] saves the edits of the user, keeps the engine-owned parts of every
//!   shot (takes, stale flags, trim) and flags what must be regenerated (FR-020);
//! * [`Engine::script_validate`] freezes the script (pause 1) and hands over to the next step
//!   through [`StageHook::ScriptValidated`](super::StageHook);
//! * [`Engine::script_unlock`] reopens it; nothing is regenerated and nothing is flagged until
//!   the user changes a shot.
//!
//! # Who owns what in a shot
//!
//! The UI sends the whole script back when the user edits it, but only the **script fields** of a
//! shot are taken from it (`visualDescription`, `framing`, `cameraMotion`, `setId`,
//! `charactersPresent`, `line`, and the duration of a *silent* shot). `takes`, `active`, `stale`,
//! `trim` and `sfx` are the engine's: they are kept as they are on disk (a shot whose id is
//! unknown is a new shot, without any take). The duration of a shot with a line is estimated by
//! the engine (`chars / 15 + 0.6 s`) whenever the line changes, and left alone otherwise: once the
//! voice exists, it is the real one.
//!
//! # What an edit makes stale (FR-020)
//!
//! Only elements that exist can be out of date, so a flag is set only for a kind the shot has
//! takes of. For each changed shot:
//!
//! | what changed | flagged |
//! |--------------|---------|
//! | the line (speaker, text, emotion) | voice, lip-sync |
//! | description, framing, set, characters | key image, video, lip-sync |
//! | camera move, duration of a silent shot | video, lip-sync |
//! | the line moved on or off screen | lip-sync |
//!
//! A flag is never cleared here: generating the element again does that.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    AssetPath, Capability, CharacterId, EditDecisions, Episode, EpisodeId, EpisodeStage, JobId,
    MediaRef, ModelRef, MusicTrack, Publication, Script, Series, SeriesId, Shot, StageAction,
    TakeKind, TargetDuration, ValidationError,
};
use tc_providers::{GenRequest, TextRequest};
use tc_store::{EpisodeHandle, EpisodeRepo, SeriesHandle, SeriesRepo};

use super::storyboard::{max_shot_duration_s, needed_duration_s};
use super::{model_spec, stage_locked};
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::events::EngineEvent;
use crate::jobs::{JobCompletionHandler, JobContext, JobResult, JobSpec, JobTarget, TargetKind};
use crate::prompts::{
    PromptError, ScriptWarning, build_script_request, parse_script_output, truncate_chars,
};

/// How many previous episodes the model hears about (FR-010a).
const SUMMARIES_SENT: usize = 10;
/// Characters of the idea kept in the provisional title of an episode created without a title.
const PROVISIONAL_TITLE_CHARS: usize = 60;
/// Rough size of a token, in characters, to estimate the size of the prompt.
const CHARS_PER_TOKEN: f64 = 3.5;
/// Longest spoken line, in seconds (what the writing prompt promises the model: the default
/// lip-sync model takes 10 s at most). A model with a tighter limit lowers it.
pub(super) const MAX_LINE_S: f32 = 10.0;
/// Slack for the float arithmetic of the durations (141 characters make exactly 10 s).
pub(super) const DURATION_EPSILON_S: f32 = 1e-3;
/// Series music is copied into the episode under this prefix: it tells it apart from the music
/// the user imports or generates for the episode, and tells which track of the series it is.
const SERIES_MUSIC_PREFIX: &str = "series-";

// ---------------------------------------------------------------------------------------------
// Inputs and outputs
// ---------------------------------------------------------------------------------------------

/// What the user fills in to create an episode (`episode_create`, data-model.md §5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeDraft {
    /// Title, 1–100 characters. Left blank, the episode gets a provisional title made from the
    /// idea, which the title written with the script replaces.
    pub title: String,
    /// The idea, 1–4000 characters.
    pub idea: String,
    /// Tone (« comique absurde »).
    #[serde(default)]
    pub tone: String,
    /// Target duration (default 60–90 s).
    #[serde(default)]
    pub target_duration: TargetDuration,
    /// The characters of the episode: at least one, all in the series.
    pub cast: Vec<CharacterId>,
}

/// An episode that was created, and what became of the script it launched.
#[derive(Debug, Clone)]
pub struct EpisodeCreated {
    /// The episode as created (stage `Idea`).
    pub episode: Episode,
    /// The script job, or why it could not be queued (service not connected, budget cap...).
    /// The episode exists either way; `script_generate` starts the script again.
    pub script_job: Result<JobId, AppError>,
}

/// A script that was validated, and what became of the next step.
#[derive(Debug, Clone)]
pub struct ScriptValidation {
    /// The episode, validated (stage `ScriptValidated`).
    pub episode: Episode,
    /// The outcome of the step launched by the validation
    /// ([`StageHook::ScriptValidated`](super::StageHook::ScriptValidated)); `Ok` when nothing is
    /// registered. A failure does not undo the validation.
    pub next_step: Result<(), AppError>,
}

// ---------------------------------------------------------------------------------------------
// The completion handler of the script job
// ---------------------------------------------------------------------------------------------

/// Registers what the pipeline does with the results of the jobs it queues. Call it once,
/// before [`Engine::start_jobs`] (the shell does it at startup, tests after
/// [`Engine::open`]).
pub fn register_pipeline_handlers(engine: &Engine) {
    engine.register_job_handler(TargetKind::EpisodeScript, Arc::new(ScriptHandler));
    super::storyboard::register_storyboard_handlers(engine);
    super::video::register_video_handlers(engine);
}

/// Turns the answer of the script job into the script of the episode.
struct ScriptHandler;

#[async_trait]
impl JobCompletionHandler for ScriptHandler {
    /// Replaces the script, the summary and the publication, keeps the title of the user and
    /// moves the episode to `ScriptDraft`. An answer that does not fit the series, or that
    /// arrives once the script was validated, is refused (the job fails, the episode is left
    /// as it was). Running it twice for the same answer gives the same episode, except for the
    /// ids of the shots.
    async fn on_success(
        &self,
        engine: &Engine,
        job: &JobContext,
        result: JobResult,
    ) -> Result<(), AppError> {
        let json = result
            .json
            .ok_or_else(|| AppError::internal("the script job returned no JSON"))?;
        engine
            .with_episode(job.series_id, job.episode_id, move |series, episode| {
                if !episode.stage.can(StageAction::ScriptReady) {
                    return Err(AppError::new(
                        AppErrorKind::StageLocked,
                        "the script was validated while a new one was being written: the new \
                         script was not applied",
                        "errors.script.validatedMeanwhile",
                    ));
                }
                let parsed = parse_script_output(&json, series, episode).map_err(prompt_error)?;
                if !parsed.warnings.is_empty() {
                    tracing::info!(warnings = ?parsed.warnings, "the script of the model was adjusted");
                }
                episode.script = Some(Script {
                    shots: parsed.shots,
                });
                episode.summary = parsed.summary;
                episode.publication = parsed.publication;
                if episode.title == provisional_title(&episode.idea) {
                    episode.title = parsed.title;
                }
                episode
                    .validate_against_series(series)
                    .map_err(AppError::from)?;
                episode.apply(StageAction::ScriptReady)?;
                Ok(())
            })
            .await
    }
}

/// The error for something that is wrong with a prompt or with the model's answer.
pub(super) fn prompt_error(error: PromptError) -> AppError {
    let key = match &error {
        PromptError::WrongCapability { .. } => "errors.capabilityMismatch",
        PromptError::EmptyCast => "errors.script.emptyCast",
        PromptError::CastMemberNotInSeries { .. } => "errors.script.castNotInSeries",
        _ => "errors.script.invalidOutput",
    };
    AppError::new(
        AppErrorKind::Validation,
        format!("the script cannot be used: {error}"),
        key,
    )
    .with_param("reason", error.to_string())
}

// ---------------------------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Creates an episode (stage `Idea`) and launches the writing of its script (FR-014).
    ///
    /// The draft is validated like the data model says (every violation is reported). The cap is
    /// the series' default, else the one of the settings. The series music used the least
    /// recently (FR-032a) is copied into the episode (`media/series-<file>`) and becomes
    /// `edit.music`: free, and the user can change it when editing. Whatever happens next, the
    /// episode exists: if the script cannot be queued (service not connected, cap too low...),
    /// [`EpisodeCreated::script_job`] says why.
    ///
    /// # Errors
    ///
    /// `NotFound` (series), `Validation` (the draft), `Io`.
    pub async fn episode_create(
        &self,
        series_id: SeriesId,
        draft: EpisodeDraft,
    ) -> Result<EpisodeCreated, AppError> {
        let series_repo = SeriesRepo::new(self.workspace());
        let series_handle = series_repo.find(series_id)?;
        let series = series_repo.load(&series_handle.folder)?;

        let idea = draft.idea.trim().to_owned();
        let title = match draft.title.trim() {
            "" => provisional_title(&idea),
            title => title.to_owned(),
        };
        let cap = series
            .default_budget_cap
            .unwrap_or_else(|| self.settings().default_budget_cap);
        let mut episode = Episode::new(series_id, title, idea, draft.cast, cap);
        episode.tone = draft.tone.trim().to_owned();
        episode.target_duration = draft.target_duration;
        episode.edit = EditDecisions::for_series(&series);
        episode
            .validate_against_series(&series)
            .map_err(AppError::from)?;

        let music = self.next_series_music(&series, &series_handle);
        let repo = EpisodeRepo::new(self.workspace());
        let episode_handle = repo.create(&series_handle, &episode)?;
        if let Some(index) = music {
            match self
                .give_series_music(&series, &series_handle, &episode_handle, index)
                .await
            {
                Ok(track) => {
                    episode.edit.music = Some(track);
                    repo.save(&series_handle, &mut episode)?;
                }
                Err(error) => {
                    tracing::warn!(%error, "the series music could not be given to the episode");
                }
            }
        }
        self.emit(EngineEvent::EpisodeUpdated {
            series_id,
            episode_id: episode.id,
        });

        let script_job = self.script_generate(series_id, episode.id, None).await;
        if let Err(error) = &script_job {
            tracing::info!(%error, "the script of the new episode was not launched");
        }
        Ok(EpisodeCreated {
            episode,
            script_job,
        })
    }

    /// Queues the writing of the script (a `Text` job): the answer replaces the script, the
    /// summary and the publication of the episode, and the stage becomes `ScriptDraft`.
    ///
    /// The model is `model_override`, else the one chosen for this episode, else the default
    /// `Text` model. The prompt carries the bible, the cast, the sets, the idea and the summaries
    /// of the ten latest **other** episodes of the series (FR-010a). The same request already in
    /// the queue is not queued twice: its job is returned.
    ///
    /// # Errors
    ///
    /// `StageLocked` (the script is validated), `Validation` (unknown model, model of another
    /// step, cast not in the series), `ProviderNotConnected`, `BudgetExceeded`, `NotFound`.
    pub async fn script_generate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        model_override: Option<ModelRef>,
    ) -> Result<JobId, AppError> {
        let (series_handle, episode_handle) = self.locate_episode(series_id, episode_id)?;
        let series = SeriesRepo::new(self.workspace()).load(&series_handle.folder)?;
        let episode =
            EpisodeRepo::new(self.workspace()).load(&series_handle, &episode_handle.folder)?;
        if !episode.stage.can(StageAction::GenerateScript) {
            return Err(stage_locked(episode.stage, "script_generate"));
        }

        let spec = match model_override {
            Some(chosen) => self.catalog().get(&chosen).cloned().ok_or_else(|| {
                AppError::new(
                    AppErrorKind::Validation,
                    format!(
                        "model {}/{} is not in the catalog",
                        chosen.provider, chosen.model
                    ),
                    "errors.modelUnknown",
                )
                .with_param("provider", chosen.provider.as_str())
                .with_param("model", chosen.model.clone())
            })?,
            None => model_spec(self, &episode, Capability::Text).ok_or_else(|| {
                AppError::new(
                    AppErrorKind::Validation,
                    "the catalog has no model for the script",
                    "errors.noModel",
                )
                .with_param("capability", Capability::Text.as_str())
            })?,
        };
        let (request, input_tokens) = text_request(self, &series_handle, &series, &episode, &spec)?;
        let outcome = self
            .enqueue(JobSpec {
                series_id,
                episode_id,
                target: JobTarget::EpisodeScript,
                model: spec.model_ref(),
                request: GenRequest::Text(request),
                estimate_input: EstimateInput::for_tokens(input_tokens, None),
                prompt_override: None,
            })
            .await?;
        outcome
            .job_id
            .ok_or_else(|| AppError::internal("a script request cannot be answered by the cache"))
    }

    /// Saves the script, the publication and (when given) the summary as the user edited them.
    ///
    /// See the module documentation for what comes from `script` and what the engine keeps. A
    /// shot of `script` whose id is unknown is a new shot. The result is validated like the
    /// whole episode (every violation is reported, nothing is written when there is one).
    ///
    /// # Errors
    ///
    /// `StageLocked` outside `ScriptDraft`, `Validation`, `NotFound`, `Io`.
    pub async fn script_update(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        script: Script,
        publication: Publication,
        summary: Option<String>,
    ) -> Result<Episode, AppError> {
        self.with_episode(series_id, episode_id, move |series, episode| {
            if episode.stage != EpisodeStage::ScriptDraft {
                return Err(stage_locked(episode.stage, "script_update"));
            }
            let previous = episode.script.take().unwrap_or_default().shots;
            episode.script = Some(Script {
                shots: merge_shots(&previous, script.shots),
            });
            episode.publication = Publication {
                ai_label_reminder: true,
                ..publication
            };
            if let Some(summary) = summary {
                episode.summary = summary.trim().to_owned();
            }
            episode
                .validate_against_series(series)
                .map_err(AppError::from)?;
            Ok(())
        })
        .await?;
        self.load_episode(series_id, episode_id)
    }

    /// Validates the script: the first pause (FR-014). The script is frozen (`script_update` is
    /// then `StageLocked`), and the next step is launched through the
    /// [`StageHook::ScriptValidated`](super::StageHook) hook.
    ///
    /// The script needs at least one shot and no violation of the data model; the warnings of
    /// [`script_warnings`](Self::script_warnings) are advice and do not block.
    ///
    /// # Errors
    ///
    /// `StageLocked` outside `ScriptDraft`, `Validation`, `NotFound`, `Io`. A failure of the next
    /// step is in [`ScriptValidation::next_step`], not here.
    pub async fn script_validate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<ScriptValidation, AppError> {
        self.with_episode(series_id, episode_id, |series, episode| {
            episode.stage.transition(StageAction::ValidateScript)?;
            if episode.shots().is_empty() {
                return Err(ValidationError::new("script.shots", "shots.tooFew")
                    .with_param("min", 1)
                    .into());
            }
            episode
                .validate_against_series(series)
                .map_err(AppError::from)?;
            episode.apply(StageAction::ValidateScript)?;
            Ok(())
        })
        .await?;
        let episode = self.load_episode(series_id, episode_id)?;
        let next_step = self.on_script_validated(series_id, episode_id).await;
        if let Err(error) = &next_step {
            tracing::warn!(%error, "the step after the script validation could not start");
        }
        Ok(ScriptValidation { episode, next_step })
    }

    /// Reopens a validated script for editing (stage `ScriptDraft`). Nothing is regenerated and
    /// nothing is flagged: the elements that depend on what the user then changes are flagged by
    /// [`script_update`](Self::script_update) (FR-020).
    ///
    /// # Errors
    ///
    /// `StageLocked` when the script is not validated (or beyond), `NotFound`, `Io`.
    pub async fn script_unlock(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Episode, AppError> {
        self.with_episode(series_id, episode_id, |_, episode| {
            episode.apply(StageAction::UnlockScript)?;
            Ok(())
        })
        .await?;
        self.load_episode(series_id, episode_id)
    }

    /// What the user should look at in the script: the lines too long for one shot (FR-012).
    /// Recomputed from the episode on disk, so it is always current. The limit is 10 s, or less
    /// when the video model of the episode (or the lip-sync model, for a line spoken on screen)
    /// accepts less. A shot whose voice exists is measured by that voice (lead-in, voice and
    /// tail), not by the estimate made when the script was written.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io`.
    pub fn script_warnings(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Vec<ScriptWarning>, AppError> {
        let episode = self.load_episode(series_id, episode_id)?;
        let off_screen = max_shot_duration_s(self, &episode, false);
        let on_screen = max_shot_duration_s(self, &episode, true);
        Ok(episode
            .shots()
            .iter()
            .enumerate()
            .filter(|(_, shot)| shot.line.is_some())
            .filter(|(_, shot)| {
                let limit = if shot.needs_lipsync() {
                    on_screen
                } else {
                    off_screen
                };
                needed_duration_s(shot) > limit + DURATION_EPSILON_S
            })
            .map(|(index, shot)| ScriptWarning::LineTooLong {
                shot_id: shot.id,
                shot_index: index,
                estimated_duration_s: needed_duration_s(shot),
            })
            .collect())
    }
}

// ---------------------------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------------------------

/// The script request of `episode` and the size of its prompt in tokens (for the estimate).
pub(super) fn text_request(
    engine: &Engine,
    series_handle: &SeriesHandle,
    series: &Series,
    episode: &Episode,
    spec: &ModelSpec,
) -> Result<(TextRequest, u32), AppError> {
    let summaries = previous_summaries(engine, series_handle, episode.id)?;
    let request = build_script_request(series, episode, &summaries, spec).map_err(prompt_error)?;
    let characters = request.system.chars().count()
        + request.user.chars().count()
        + request.json_schema.to_string().chars().count();
    #[allow(clippy::cast_precision_loss)]
    let tokens = (characters as f64 / CHARS_PER_TOKEN).ceil();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let tokens = tokens.min(f64::from(u32::MAX)) as u32;
    Ok((request, tokens))
}

/// The summaries of the latest episodes of the series other than `episode_id`, oldest first.
fn previous_summaries(
    engine: &Engine,
    series_handle: &SeriesHandle,
    episode_id: EpisodeId,
) -> Result<Vec<String>, AppError> {
    let listing = EpisodeRepo::new(engine.workspace()).list(series_handle)?;
    let mut summaries: Vec<String> = listing
        .items
        .into_iter()
        .filter(|other| other.id != episode_id && !other.summary.trim().is_empty())
        .map(|other| other.summary)
        .collect();
    let skip = summaries.len().saturating_sub(SUMMARIES_SENT);
    summaries.drain(..skip);
    Ok(summaries)
}

/// The title of an episode created without one: the first line of the idea, cut. The script
/// handler replaces a title that is exactly this one (the user never wrote one).
fn provisional_title(idea: &str) -> String {
    let first_line = idea
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let line = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let (cut, was_cut) = truncate_chars(&line, PROVISIONAL_TITLE_CHARS);
    if was_cut {
        format!("{}…", cut.trim_end())
    } else {
        cut
    }
}

// ---------------------------------------------------------------------------------------------
// Music of the series (FR-032a)
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// The track of the series music that the existing episodes used the least recently: one
    /// that none of them uses comes first, else the one whose latest user is the oldest (in the
    /// order episodes were created), else the first. `None` when the series has no music.
    fn next_series_music(&self, series: &Series, series_handle: &SeriesHandle) -> Option<usize> {
        if series.background_music.is_empty() {
            return None;
        }
        let repo = EpisodeRepo::new(self.workspace());
        // `last_use[i]`: the rank (creation order) of the latest episode that uses track `i`.
        let mut last_use: Vec<Option<usize>> = vec![None; series.background_music.len()];
        match repo.list(series_handle) {
            Ok(listing) => {
                for (rank, summary) in listing.items.iter().enumerate() {
                    let Ok(episode) = repo.load(series_handle, &summary.folder) else {
                        continue;
                    };
                    let Some(MediaRef::Asset { path }) =
                        episode.edit.music.as_ref().map(|music| &music.media)
                    else {
                        continue;
                    };
                    let used = series.background_music.iter().position(|track| {
                        path.as_str() == series_music_asset(&track.file).as_str()
                    });
                    if let Some(track) = used {
                        last_use[track] = Some(rank);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "the episodes of the series cannot be listed: the first music is used");
            }
        }
        // `None` (never used) sorts before any `Some`; the first track wins a tie.
        (0..last_use.len()).min_by_key(|&track| (last_use[track], track))
    }

    /// Copies track `index` of the series music into the episode and returns the music of the
    /// episode (default volume, ducking on).
    async fn give_series_music(
        &self,
        series: &Series,
        series_handle: &SeriesHandle,
        episode_handle: &EpisodeHandle,
        index: usize,
    ) -> Result<MusicTrack, AppError> {
        let track = &series.background_music[index];
        let asset = series_music_asset(&track.file);
        let source = self
            .workspace()
            .resolve_asset(&series_handle.dir, track.file.as_str())?;
        let target = episode_handle.dir.join(asset.as_path());
        tokio::task::spawn_blocking(move || {
            if let Some(folder) = target.parent() {
                std::fs::create_dir_all(folder).map_err(|e| AppError::io(folder, &e))?;
            }
            std::fs::copy(&source, &target)
                .map(drop)
                .map_err(|e| AppError::io(&source, &e))
        })
        .await??;
        Ok(MusicTrack::new(MediaRef::Asset { path: asset }))
    }
}

/// Where the copy of a track of the series music lives in an episode.
fn series_music_asset(file: &AssetPath) -> AssetPath {
    AssetPath::new(format!("media/{SERIES_MUSIC_PREFIX}{}", file.file_name()))
        .expect("`media/` and a file name that is already a valid path segment")
}

// ---------------------------------------------------------------------------------------------
// Merging an edited script
// ---------------------------------------------------------------------------------------------

/// The edited shots of the user, in their order, with the engine-owned parts of the stored ones.
fn merge_shots(previous: &[Shot], edited: Vec<Shot>) -> Vec<Shot> {
    let known: HashSet<_> = previous.iter().map(|shot| shot.id).collect();
    edited
        .into_iter()
        .map(|shot| {
            let old = known
                .contains(&shot.id)
                .then(|| previous.iter().find(|old| old.id == shot.id))
                .flatten();
            merge_shot(old, shot)
        })
        .collect()
}

fn merge_shot(old: Option<&Shot>, edited: Shot) -> Shot {
    let mut shot = edited;
    shot.visual_description = shot.visual_description.trim().to_owned();
    shot.camera_motion = shot
        .camera_motion
        .map(|motion| motion.trim().to_owned())
        .filter(|motion| !motion.is_empty());
    let mut seen = HashSet::new();
    shot.characters_present.retain(|id| seen.insert(*id));
    if let Some(line) = &mut shot.line {
        line.text = line.text.trim().to_owned();
        line.emotion = line.emotion.trim().to_owned();
    }

    // What belongs to the engine: kept from disk, never taken from the UI.
    match old {
        Some(old) => {
            shot.takes = old.takes.clone();
            shot.active = old.active;
            shot.stale = old.stale;
            shot.trim = old.trim;
            shot.sfx.clone_from(&old.sfx);
        }
        None => {
            shot.takes = Default::default();
            shot.active = Default::default();
            shot.stale = Default::default();
            shot.trim = Default::default();
            shot.sfx = Vec::new();
        }
    }

    // The duration of a shot with a line follows the line; a silent shot keeps what was sent.
    let old_line = old.and_then(|old| old.line.as_ref().map(|line| (line, old.planned_duration_s)));
    shot.planned_duration_s = match (&shot.line, old_line) {
        (Some(line), Some((previous, planned)))
            if previous.speaker == line.speaker && previous.text == line.text =>
        {
            planned
        }
        (Some(line), _) => line.estimated_duration_s(),
        (None, Some(_)) => Shot::DEFAULT_SILENT_DURATION_S,
        (None, None) => shot.planned_duration_s,
    };

    if let Some(old) = old {
        flag_dependents(old, &mut shot);
    }
    shot
}

/// Sets the stale flags of the elements of `shot` that depend on what differs from `old`.
fn flag_dependents(old: &Shot, shot: &mut Shot) {
    let voice = match (&old.line, &shot.line) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(before), Some(after)) => {
            before.speaker != after.speaker
                || before.text != after.text
                || before.emotion != after.emotion
        }
    };
    let picture = old.visual_description != shot.visual_description
        || old.framing != shot.framing
        || old.set_id != shot.set_id
        || old.characters_present != shot.characters_present;
    let motion = old.camera_motion != shot.camera_motion
        || (shot.line.is_none()
            && (old.planned_duration_s - shot.planned_duration_s).abs() > DURATION_EPSILON_S);
    let moved_on_or_off_screen = matches!(
        (&old.line, &shot.line),
        (Some(before), Some(after)) if before.off_screen != after.off_screen
    );

    let mut flag = |kind: TakeKind| {
        if !shot.takes.list(kind).is_empty() {
            shot.stale.set(kind, true);
        }
    };
    if picture {
        flag(TakeKind::Keyframe);
        flag(TakeKind::Video);
        flag(TakeKind::LipSync);
    }
    if motion {
        flag(TakeKind::Video);
        flag(TakeKind::LipSync);
    }
    if voice {
        flag(TakeKind::Voice);
        flag(TakeKind::LipSync);
    }
    if moved_on_or_off_screen {
        flag(TakeKind::LipSync);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_provisional_title_is_the_start_of_the_idea() {
        assert_eq!(provisional_title("  Un   chat\nqui vole "), "Un chat");
        assert_eq!(provisional_title("Une idée courte."), "Une idée courte.");
        let long = "mot ".repeat(40);
        let title = provisional_title(&long);
        assert!(title.ends_with('…'), "{title}");
        assert!(title.chars().count() <= PROVISIONAL_TITLE_CHARS + 1);
        assert_eq!(provisional_title(""), "");
    }

    #[test]
    fn a_track_of_the_series_has_one_place_in_the_episode() {
        let file = AssetPath::new("music/music-02.mp3").unwrap();
        assert_eq!(
            series_music_asset(&file).as_str(),
            "media/series-music-02.mp3"
        );
    }
}
