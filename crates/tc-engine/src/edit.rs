//! The editing service of an episode (US6, FR-029..FR-035): the timeline, the editing decisions,
//! music and sound effects, the preview and export renders, the cover.
//!
//! ```text
//! Assembly ──edit_update / media_import / music_generate / sfx_generate──▶ Assembly
//!    │                                                                      (an Exported episode that
//!    │ preview_render ─▶ render/preview.mp4 (540x960, fast)                  is edited goes back here:
//!    │                                                                       "export again")
//!    └ export_render ─▶ exports/<YYYYMMDD-HHMMSS>/{episode.mp4, cover.png, publication.txt}
//!                        └─▶ Exported (an export is never overwritten: a new folder each time)
//! ```
//!
//! * [`Engine::timeline_get`]: what the UI draws (`tc_render::timeline::Timeline`).
//! * [`Engine::edit_update`]: every editing decision of the user, validated as a whole (see
//!   [`EditPatch`]); nothing is written when something is wrong.
//! * [`Engine::media_import`]: music or a sound effect of the user, **only** with the rights
//!   confirmed.
//! * [`Engine::music_generate`], [`Engine::sfx_generate`]: the only paid operations of this
//!   module. They go through the job queue like every other generation (estimate, budget cap,
//!   cache, ledger, recovery); the completion handler ([`register_edit_handlers`]) puts the
//!   result where it belongs. Nothing else here can pay: a render only reads files.
//! * [`Engine::preview_render`], [`Engine::export_render`]: background renders, one at a time per
//!   episode (a second one is refused with `Conflict`), announced by `render://progress`,
//!   `render://done` and `render://failed`; [`Engine::render_cancel`] stops one.
//! * [`Engine::episode_noncommercial_models`], [`Engine::export_render_with`]: an export that
//!   uses the output of a model with a non-commercial licence (FR-041) is refused until the user
//!   has confirmed it (`ExportOptions::acknowledge_noncommercial`).
//! * [`Engine::cover_preview`]: the cover as it would be exported, for free.
//!
//! # Where the media live (`MediaRef`)
//!
//! Music and sound effects, imported or generated, are **files of the episode's `media/`
//! folder**, referenced by [`MediaRef::Asset`] (`media/music-01.mp3`, `media/sfx-<takeId>.mp3`).
//! They are not takes of a shot.
//!
//! # An edited episode asks for a new export
//!
//! An `Exported` episode whose editing decisions really change goes back to `Assembly`: the video
//! on disk no longer shows what the timeline says, and the UI offers to export again. (The state
//! machine of the domain only knows `Export` from `Assembly` and `Exported`; this is the one
//! place that moves the other way, because the episode itself is not exported any more.)

use std::collections::{BTreeMap, HashMap};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Deserializer, Serialize};
use tc_catalog::EstimateInput;
use tc_domain::{
    AssetPath, BrandingEnabled, Capability, Episode, EpisodeId, EpisodeStage, JobId, LanguageTag,
    MediaRef, MusicTrack, Publication, Series, SeriesId, SfxCue, ShotId, StageAction,
    SubtitlePreset, TakeKind, Trim, UsdMicros, ValidationError,
};
use tc_providers::{GenRequest, MusicRequest, SfxRequest};
use tc_render::cover::{CoverJob, cover_title, default_cover_shot, render_cover};
use tc_render::probe::{self, FfmpegTools};
use tc_render::progress::{CancelToken, RenderProgress};
use tc_render::publication::write_publication;
use tc_render::render::{RenderError, RenderJob, RenderProfile, render};
use tc_render::timeline::{Timeline, TimelineError, build_timeline};
use tc_store::{EpisodeHandle, EpisodeRepo, ImportKind, SeriesRepo};

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::events::{EngineEvent, EventSink, RenderId};
use crate::jobs::{JobCompletionHandler, JobContext, JobResult, JobSpec, JobTarget, TargetKind};
use crate::pipeline::{model_spec, stage_locked};
use crate::series::{import_numbered_blocking, remove_file_quietly};
use crate::series_music::{MUSIC_PROMPT_MAX_CHARS, check_duration};
use crate::voices::check_length;

/// Font family of the subtitles and of the title of the cover (research.md §R1: the cartoon font
/// of the application, `Luckiest Guy`; the fonts folder is given by the shell).
const FONT_FAMILY: &str = "Luckiest Guy";

/// The preview, in the `render/` folder of the episode.
const PREVIEW_FILE: &str = "preview.mp4";
/// The cover preview, in the `render/` folder of the episode.
const COVER_PREVIEW_FILE: &str = "cover-preview.png";
/// The video of an export.
const EXPORT_VIDEO_FILE: &str = "episode.mp4";
/// The cover of an export.
const EXPORT_COVER_FILE: &str = "cover.png";

/// Gain accepted for a volume, in dB.
const GAIN_DB: RangeInclusive<f32> = -60.0..=12.0;
/// Loudness target accepted, in LUFS (TikTok: -14).
const LOUDNESS_LUFS: RangeInclusive<f32> = -30.0..=-5.0;
/// Longest corrected subtitle, in characters (the longest line of a script).
const SUBTITLE_TEXT_MAX_CHARS: usize = 400;
/// Longest cover title, in characters (data-model.md `EditDecisions.cover`).
const COVER_TITLE_MAX_CHARS: usize = 60;

// ---------------------------------------------------------------------------------------------
// The patch of the editing decisions
// ---------------------------------------------------------------------------------------------

/// What the user changes in the editing decisions (`edit_update`). Everything is optional: a
/// field that is absent is left as it is.
///
/// For the values that can be *removed* the patch has two levels: `None` = leave alone,
/// `Some(None)` = remove (JSON `null`), `Some(Some(v))` = set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EditPatch {
    /// The background music: a track, or `null` for none.
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub music: Option<Option<MusicTrack>>,
    /// Voice gain in dB (-60 to 12).
    pub voice_volume_db: Option<f32>,
    /// Sound-effects gain in dB (-60 to 12).
    pub sfx_volume_db: Option<f32>,
    /// Subtitles.
    pub subtitles: SubtitlePatch,
    /// Loudness target in LUFS (-30 to -5).
    pub loudness_target_lufs: Option<f32>,
    /// Which branding elements of the series apply to this episode (the three flags together).
    pub branding_enabled: Option<BrandingEnabled>,
    /// The cover.
    pub cover: CoverPatch,
    /// The trim of the final clip of shots: replaces the trim of each shot named.
    pub shot_trims: BTreeMap<ShotId, Trim>,
    /// The sound-effect cues of shots: replaces **all** the cues of each shot named (an empty
    /// list removes them).
    pub sfx_cues: BTreeMap<ShotId, Vec<SfxCue>>,
}

/// The changes to the subtitles.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitlePatch {
    /// Burn the subtitles in.
    pub enabled: Option<bool>,
    /// The look.
    pub preset: Option<SubtitlePreset>,
    /// Words shown at once (at least 1).
    pub max_words_per_chunk: Option<u8>,
    /// The corrected text of the subtitles of shots: a text sets it, `null` or a blank text goes
    /// back to the words of the voice.
    pub overrides: BTreeMap<ShotId, Option<String>>,
}

/// The changes to the cover.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CoverPatch {
    /// The shot whose key image is the cover; `null` = the first shot.
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub shot_id: Option<Option<ShotId>>,
    /// The title (at most 60 characters); `null` or blank = the title of the episode.
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub title: Option<Option<String>>,
}

/// Reads a field that may be `null` as `Some(None)`; with `#[serde(default)]` an absent field
/// stays `None`.
fn present<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// What [`Engine::music_generate`] and [`Engine::sfx_generate`] queued.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaGeneration {
    /// The job that makes the sound. `None` only when the identical request was served by the
    /// cache: the sound is already attached and cost nothing.
    pub job_id: Option<JobId>,
    /// What the generation costs (what it would have cost, for a cache hit): shown to the user
    /// before it is billed.
    pub estimate: UsdMicros,
}

/// A file imported by [`Engine::media_import`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedMedia {
    /// The episode after the import (for music: with the new music).
    pub episode: Episode,
    /// The copy, relative to the episode folder (`media/music-01.mp3`); a sound effect is placed
    /// with `edit_update` (`sfxCues`) using it.
    pub asset: AssetPath,
}

// ---------------------------------------------------------------------------------------------
// The state of the renders (inside the Engine)
// ---------------------------------------------------------------------------------------------

/// The in-memory state of this module: the fonts folder and the renders in progress.
#[derive(Default)]
pub(crate) struct EditRuntime {
    fonts_dir: RwLock<Option<PathBuf>>,
    renders: Mutex<Renders>,
}

#[derive(Default)]
struct Renders {
    running: HashMap<RenderId, Running>,
    by_episode: HashMap<EpisodeId, RenderId>,
}

struct Running {
    episode_id: EpisodeId,
    cancel: CancelToken,
}

impl EditRuntime {
    /// Makes `episode_id` busy rendering; `Conflict` when it already is.
    fn begin(&self, episode_id: EpisodeId) -> Result<(RenderId, CancelToken), AppError> {
        let mut renders = self.renders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(active) = renders.by_episode.get(&episode_id) {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("episode {episode_id} is already being rendered ({active})"),
                "errors.render.inProgress",
            )
            .with_param("renderId", active.to_string()));
        }
        let id = RenderId::new();
        let cancel = CancelToken::new();
        renders.by_episode.insert(episode_id, id);
        renders.running.insert(
            id,
            Running {
                episode_id,
                cancel: cancel.clone(),
            },
        );
        Ok((id, cancel))
    }

    fn finish(&self, id: RenderId) {
        let mut renders = self.renders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = renders.running.remove(&id) {
            renders.by_episode.remove(&running.episode_id);
        }
    }

    fn cancel(&self, id: RenderId) -> bool {
        let renders = self.renders.lock().unwrap_or_else(PoisonError::into_inner);
        renders
            .running
            .get(&id)
            .map(|running| running.cancel.cancel())
            .is_some()
    }
}

/// The right to render an episode, held until the render is over (however it ends).
struct RenderSlot {
    engine: Arc<Engine>,
    id: RenderId,
}

impl Drop for RenderSlot {
    fn drop(&mut self) {
        self.engine.edit.finish(self.id);
    }
}

// ---------------------------------------------------------------------------------------------
// Music and sound effects that arrive from the queue
// ---------------------------------------------------------------------------------------------

/// Registers what is done with a generated music or sound effect (the `EpisodeMedia` jobs):
/// music becomes the music of the episode, a sound effect is placed on its shot. Call it once,
/// before [`Engine::start_jobs`], next to `register_pipeline_handlers`.
pub fn register_edit_handlers(engine: &Engine) {
    engine.register_job_handler(TargetKind::EpisodeMedia, Arc::new(EpisodeMediaHandler));
}

struct EpisodeMediaHandler;

#[async_trait]
impl JobCompletionHandler for EpisodeMediaHandler {
    async fn on_success(
        &self,
        engine: &Engine,
        job: &JobContext,
        result: JobResult,
    ) -> Result<(), AppError> {
        let JobTarget::EpisodeMedia {
            kind,
            shot_id,
            at_s,
        } = job.target.clone()
        else {
            return Err(AppError::internal(
                "the episode media handler received another kind of job",
            ));
        };
        let take = result
            .take
            .ok_or_else(|| AppError::internal("a media job produced no take: nothing to attach"))?;
        let asset = MediaRef::Asset { path: take.file };
        engine
            .with_episode(job.series_id, job.episode_id, move |_, episode| {
                match kind {
                    TakeKind::Music => {
                        let attached = episode
                            .edit
                            .music
                            .as_ref()
                            .is_some_and(|music| music.media == asset);
                        if attached {
                            return Ok(()); // the job ran this handler before a restart
                        }
                        episode.edit.music = Some(MusicTrack::new(asset));
                    }
                    TakeKind::Sfx => {
                        let Some(shot_id) = shot_id else {
                            tracing::info!(
                                "a sound effect was generated for no shot: it is only stored"
                            );
                            return Ok(());
                        };
                        let shot = episode
                            .shot_mut(shot_id)
                            .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
                        if shot.sfx.iter().any(|cue| cue.asset == asset) {
                            return Ok(());
                        }
                        shot.sfx.push(SfxCue::new(asset, at_s.unwrap_or(0.0)));
                    }
                    other => {
                        return Err(AppError::internal(format!(
                            "a {other:?} cannot be attached as music or a sound effect"
                        )));
                    }
                }
                note_edit(episode);
                Ok(())
            })
            .await
    }
}

/// An `Exported` episode whose decisions changed is no longer what was exported.
fn note_edit(episode: &mut Episode) {
    if episode.stage == EpisodeStage::Exported {
        episode.stage = EpisodeStage::Assembly;
    }
}

// ---------------------------------------------------------------------------------------------
// What an operation reads
// ---------------------------------------------------------------------------------------------

/// A series and an episode, read from disk, with where they live.
struct Loaded {
    series: Series,
    series_dir: PathBuf,
    episode: Episode,
    episode_handle: EpisodeHandle,
}

impl Engine {
    fn load_for_edit(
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
            series_dir: series_handle.dir,
            episode,
            episode_handle,
        })
    }

    /// Tells the engine where the fonts of the application are (`Luckiest Guy`, `Montserrat`):
    /// the shell passes its `resources/fonts` folder at startup. Without it, the subtitles and
    /// the cover use the fonts of the system.
    pub fn set_fonts_dir(&self, dir: PathBuf) {
        *self
            .edit
            .fonts_dir
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(dir);
    }

    /// The fonts folder given to [`set_fonts_dir`](Self::set_fonts_dir), if any.
    #[must_use]
    pub fn fonts_dir(&self) -> Option<PathBuf> {
        self.edit
            .fonts_dir
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

// ---------------------------------------------------------------------------------------------
// timeline_get
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// The timeline of the episode: its segments, voices, sound effects, music, subtitles and
    /// logo, in seconds (`timeline_get`). Free, and read-only.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Validation` when the episode cannot be assembled yet, naming the shot
    /// (`errors.timeline.missingVideo` with `shotId` and the 0-based `shotIndex`, and the other
    /// `errors.timeline.*` keys).
    pub async fn timeline_get(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Timeline, AppError> {
        let loaded = self.load_for_edit(series_id, episode_id)?;
        build_timeline(&loaded.series, &loaded.episode)
            .map_err(|error| timeline_error(&loaded.episode, &error))
    }
}

/// The `Validation` error of a timeline that cannot be built, naming the shot at fault.
fn timeline_error(episode: &Episode, error: &TimelineError) -> AppError {
    let (key, shot_id) = match error {
        TimelineError::NoShots => ("errors.timeline.noShots", None),
        TimelineError::MissingVideo { shot_id } => ("errors.timeline.missingVideo", Some(*shot_id)),
        TimelineError::MissingVideoDuration { shot_id } => {
            ("errors.timeline.missingVideoDuration", Some(*shot_id))
        }
        TimelineError::InvalidTrim { shot_id } => ("errors.timeline.invalidTrim", Some(*shot_id)),
        TimelineError::MissingVoice { shot_id } => ("errors.timeline.missingVoice", Some(*shot_id)),
        TimelineError::MissingVoiceDuration { shot_id } => {
            ("errors.timeline.missingVoiceDuration", Some(*shot_id))
        }
        TimelineError::UnknownTake { .. } => ("errors.timeline.unknownTake", None),
    };
    let mut app = AppError::new(AppErrorKind::Validation, error.to_string(), key);
    if let Some(shot_id) = shot_id {
        app = app.with_param("shotId", shot_id.to_string());
        if let Some(index) = episode.shots().iter().position(|shot| shot.id == shot_id) {
            app = app.with_param("shotIndex", index);
        }
    }
    if let TimelineError::UnknownTake { take_id } = error {
        app = app.with_param("takeId", take_id.to_string());
    }
    app
}

// ---------------------------------------------------------------------------------------------
// edit_update
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Applies the decisions of the user to the episode (`edit_update`) and returns the episode
    /// as saved.
    ///
    /// The patch is checked **as a whole** before anything is written: the rules of the domain
    /// (`EditDecisions`, `Shot.trim`, `SfxCue`) for what the patch makes wrong, plus the ones
    /// only the engine can check (volumes in range, shots that exist, a trim that leaves
    /// something of the clip, files that exist in `media/`). Every violation is listed, with its
    /// path (`edit.voiceVolumeDb`, `script.shots[0].trim.outS`, `shotTrims.<shotId>`…).
    ///
    /// Free: nothing is generated. An `Exported` episode that really changes goes back to
    /// `Assembly` (see the module documentation).
    ///
    /// # Errors
    ///
    /// `StageLocked` before `Assembly`; `Validation`; `NotFound`; `Io`.
    pub async fn edit_update(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        patch: EditPatch,
    ) -> Result<Episode, AppError> {
        let (_, episode_handle) = self.locate_episode(series_id, episode_id)?;
        let episode_dir = episode_handle.dir;
        self.with_episode(series_id, episode_id, move |series, episode| {
            if episode.stage < EpisodeStage::Assembly {
                return Err(stage_locked(episode.stage, "edit_update"));
            }
            let known = violations_of(series, episode);
            let unchanged = episode.clone();
            let mut problems = Vec::new();
            apply_patch(&patch, episode, &episode_dir, &mut problems);
            // What the domain finds wrong *because of* the patch (a hand-edited file may have
            // other flaws that the user did not just cause).
            problems.extend(
                violations_of(series, episode)
                    .into_iter()
                    .filter(|violation| !known.contains(violation)),
            );
            if !problems.is_empty() {
                return Err(problems.into());
            }
            if *episode != unchanged {
                note_edit(episode);
            }
            Ok(())
        })
        .await?;
        self.load_episode(series_id, episode_id)
    }
}

fn violations_of(series: &Series, episode: &Episode) -> Vec<ValidationError> {
    episode
        .validate_against_series(series)
        .err()
        .unwrap_or_default()
}

/// Applies `patch` to `episode`, listing what is wrong in `problems`. The episode is left
/// changed even when there are problems: the caller drops it then.
fn apply_patch(
    patch: &EditPatch,
    episode: &mut Episode,
    episode_dir: &Path,
    problems: &mut Vec<ValidationError>,
) {
    if let Some(music) = &patch.music {
        if let Some(track) = music {
            check_gain(problems, "edit.music.volumeDb", "volumeDb", track.volume_db);
            check_media(
                problems,
                "edit.music.media",
                &track.media,
                episode,
                episode_dir,
            );
        }
        episode.edit.music.clone_from(music);
    }
    if let Some(gain) = patch.voice_volume_db {
        check_gain(problems, "edit.voiceVolumeDb", "voiceVolumeDb", gain);
        episode.edit.voice_volume_db = gain;
    }
    if let Some(gain) = patch.sfx_volume_db {
        check_gain(problems, "edit.sfxVolumeDb", "sfxVolumeDb", gain);
        episode.edit.sfx_volume_db = gain;
    }
    if let Some(target) = patch.loudness_target_lufs {
        if !LOUDNESS_LUFS.contains(&target) {
            problems.push(out_of_range(
                "edit.loudnessTargetLufs",
                "loudnessTargetLufs",
                &LOUDNESS_LUFS,
            ));
        }
        episode.edit.loudness_target_lufs = target;
    }
    if let Some(branding) = patch.branding_enabled {
        episode.edit.branding_enabled = branding;
    }
    apply_subtitles(&patch.subtitles, episode, problems);
    apply_cover(&patch.cover, episode, problems);
    apply_trims(&patch.shot_trims, episode, problems);
    apply_cues(&patch.sfx_cues, episode, episode_dir, problems);
}

fn apply_subtitles(
    patch: &SubtitlePatch,
    episode: &mut Episode,
    problems: &mut Vec<ValidationError>,
) {
    let subtitles = &mut episode.edit.subtitles;
    if let Some(enabled) = patch.enabled {
        subtitles.enabled = enabled;
    }
    if let Some(preset) = patch.preset {
        subtitles.preset = preset;
    }
    if let Some(words) = patch.max_words_per_chunk {
        subtitles.max_words_per_chunk = words;
    }
    for (shot_id, text) in &patch.overrides {
        let path = format!("edit.subtitles.overrides.{shot_id}");
        if episode.shot(*shot_id).is_none() {
            problems.push(ValidationError::new(path, "shotId.unknown"));
            continue;
        }
        let text = text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let overrides = &mut episode.edit.subtitles.overrides;
        match text {
            Some(text) => {
                if text.chars().count() > SUBTITLE_TEXT_MAX_CHARS {
                    problems.push(
                        ValidationError::new(path, "text.tooLong")
                            .with_param("max", SUBTITLE_TEXT_MAX_CHARS),
                    );
                }
                overrides.insert(*shot_id, text.to_owned());
            }
            None => {
                overrides.remove(shot_id);
            }
        }
    }
}

fn apply_cover(patch: &CoverPatch, episode: &mut Episode, problems: &mut Vec<ValidationError>) {
    if let Some(shot) = patch.shot_id {
        if let Some(shot_id) = shot
            && episode.shot(shot_id).is_none()
        {
            problems.push(ValidationError::new("edit.cover.shotId", "shotId.unknown"));
        }
        episode.edit.cover.shot_id = shot;
    }
    if let Some(title) = &patch.title {
        // A blank title is no title: the episode's own is used (`cover_title`).
        episode.edit.cover.title = title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned);
    }
}

fn apply_trims(
    trims: &BTreeMap<ShotId, Trim>,
    episode: &mut Episode,
    problems: &mut Vec<ValidationError>,
) {
    for (shot_id, trim) in trims {
        let Some(index) = episode.shots().iter().position(|shot| shot.id == *shot_id) else {
            problems.push(ValidationError::new(
                format!("shotTrims.{shot_id}"),
                "shotId.unknown",
            ));
            continue;
        };
        let base = format!("script.shots[{index}].trim");
        if trim.out_s.is_some_and(|out| !out.is_finite()) {
            problems.push(ValidationError::new(
                format!("{base}.outS"),
                "outS.outOfRange",
            ));
        }
        let Some(shot) = episode.shot_mut(*shot_id) else {
            continue;
        };
        // The shot must keep something of its clip.
        let clip_s = shot
            .active_final_video()
            .and_then(|take| take.media.duration_s);
        if let Some(clip_s) = clip_s
            && trim.in_s >= clip_s
        {
            problems.push(
                ValidationError::new(format!("{base}.inS"), "inS.outOfRange")
                    .with_param("max", clip_s),
            );
        }
        shot.trim = *trim;
    }
}

fn apply_cues(
    cues: &BTreeMap<ShotId, Vec<SfxCue>>,
    episode: &mut Episode,
    episode_dir: &Path,
    problems: &mut Vec<ValidationError>,
) {
    for (shot_id, list) in cues {
        let Some(index) = episode.shots().iter().position(|shot| shot.id == *shot_id) else {
            problems.push(ValidationError::new(
                format!("sfxCues.{shot_id}"),
                "shotId.unknown",
            ));
            continue;
        };
        for (n, cue) in list.iter().enumerate() {
            let base = format!("script.shots[{index}].sfx[{n}]");
            check_gain(
                problems,
                &format!("{base}.volumeDb"),
                "volumeDb",
                cue.volume_db,
            );
            check_media(
                problems,
                &format!("{base}.asset"),
                &cue.asset,
                episode,
                episode_dir,
            );
        }
        if let Some(shot) = episode.shot_mut(*shot_id) {
            shot.sfx.clone_from(list);
        }
    }
}

fn out_of_range(path: &str, leaf: &str, range: &RangeInclusive<f32>) -> ValidationError {
    ValidationError::new(path, format!("{leaf}.outOfRange"))
        .with_param("min", range.start())
        .with_param("max", range.end())
}

fn check_gain(problems: &mut Vec<ValidationError>, path: &str, leaf: &str, gain_db: f32) {
    if !GAIN_DB.contains(&gain_db) {
        problems.push(out_of_range(path, leaf, &GAIN_DB));
    }
}

/// A medium of the episode: a file of `media/` that exists, or a take that exists.
fn check_media(
    problems: &mut Vec<ValidationError>,
    path: &str,
    media: &MediaRef,
    episode: &Episode,
    episode_dir: &Path,
) {
    match media {
        MediaRef::Asset { path: file } => {
            if !file.as_str().starts_with("media/") {
                problems.push(ValidationError::new(path, "media.invalid"));
            } else if !episode_dir.join(file.as_path()).is_file() {
                problems.push(ValidationError::new(path, "media.missing"));
            }
        }
        MediaRef::Take { take_id } => {
            if episode.find_take(*take_id).is_none() {
                problems.push(ValidationError::new(path, "media.unknown"));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// media_import
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Copies a sound file of the user into `media/` (`media_import`): `music-NN.<ext>` or
    /// `sfx-NN.<ext>`. Imported **music** becomes the music of the episode (volume -14 dB,
    /// ducking on); an imported **sound effect** is only returned in
    /// [`ImportedMedia::asset`]: the user places it with `edit_update` (`sfxCues`).
    ///
    /// # Errors
    ///
    /// `Validation`: the rights are not confirmed (`rightsConfirmed: rights.required`), another
    /// kind than music or sound effect (`errors.media.kindNotSupported`), a file that is not
    /// MP3, WAV or M4A (`errors.unsupportedMedia`), too big (`errors.fileTooLarge`) or without
    /// sound (`errors.media.unreadable`); `StageLocked` before the script is validated;
    /// `NotFound` (episode, or the file). A refused import leaves no copy behind.
    pub async fn media_import(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        kind: TakeKind,
        path: &Path,
        rights_confirmed: bool,
    ) -> Result<ImportedMedia, AppError> {
        let prefix = match kind {
            TakeKind::Music => "music",
            TakeKind::Sfx => "sfx",
            other => return Err(kind_not_supported(other)),
        };
        if !rights_confirmed {
            return Err(ValidationError::new("rightsConfirmed", "rights.required").into());
        }
        let loaded = self.load_for_edit(series_id, episode_id)?;
        if !loaded.episode.allows(kind.capability()) {
            return Err(stage_locked(loaded.episode.stage, "media_import"));
        }

        let imported = import_numbered_blocking(
            path,
            loaded.episode_handle.media_dir(),
            prefix,
            ImportKind::Audio,
        )
        .await?;
        let copy = imported.abs.clone();
        let attached = async {
            self.check_audio(&copy).await?;
            let asset = imported
                .rel_to(&loaded.episode_handle.dir)
                .map_err(AppError::from)?;
            if kind == TakeKind::Music {
                let track = MusicTrack::new(MediaRef::Asset {
                    path: asset.clone(),
                });
                self.with_episode(series_id, episode_id, move |_, episode| {
                    episode.edit.music = Some(track);
                    note_edit(episode);
                    Ok(())
                })
                .await?;
            }
            Ok::<_, AppError>(asset)
        }
        .await;
        match attached {
            Ok(asset) => Ok(ImportedMedia {
                episode: self.load_episode(series_id, episode_id)?,
                asset,
            }),
            Err(error) => {
                remove_file_quietly(&copy);
                Err(error)
            }
        }
    }

    /// Refuses an imported file that has no sound. Skipped, with a warning, without ffprobe.
    async fn check_audio(&self, file: &Path) -> Result<(), AppError> {
        let Some(tools) = self.ffmpeg() else {
            tracing::warn!(file = %file.display(), "ffprobe is not available: the audio file was not checked");
            return Ok(());
        };
        let unreadable = |reason: String| {
            AppError::new(
                AppErrorKind::Validation,
                format!("the file cannot be used as a sound: {reason}"),
                "errors.media.unreadable",
            )
            .with_param("reason", reason)
        };
        match probe::probe(&tools, file).await {
            Ok(info) if info.has_audio && info.meta.duration_s.is_some() => Ok(()),
            Ok(_) => Err(unreadable("it has no sound".to_owned())),
            Err(error) => Err(unreadable(error.to_string())),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// music_generate, sfx_generate
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// Queues the generation of an instrumental music for the episode (`music_generate`): a
    /// paid job like the others (the estimate is returned and held against the cap, the same
    /// request is never paid twice). When it completes, the music becomes the music of the
    /// episode (volume -14 dB, ducking on); the file is in `media/`.
    ///
    /// # Errors
    ///
    /// `Validation` (`prompt.*`, `durationS.*` for the limits of the model,
    /// `errors.noMusicModel`); `StageLocked` before the script is validated; `NotFound`;
    /// `ProviderNotConnected`; `BudgetExceeded`.
    pub async fn music_generate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        prompt: &str,
        duration_s: f32,
    ) -> Result<MediaGeneration, AppError> {
        let prompt = prompt.trim();
        let episode = self.load_episode(series_id, episode_id)?;
        if !episode.allows(Capability::Music) {
            return Err(stage_locked(episode.stage, "music_generate"));
        }
        let model = model_spec(self, &episode, Capability::Music)
            .ok_or_else(|| no_media_model(Capability::Music))?;
        let mut violations = Vec::new();
        check_length(&mut violations, "prompt", prompt, 1, MUSIC_PROMPT_MAX_CHARS);
        violations.extend(check_duration(&model, duration_s).err());
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let outcome = self
            .enqueue(JobSpec {
                series_id,
                episode_id,
                target: JobTarget::EpisodeMedia {
                    kind: TakeKind::Music,
                    shot_id: None,
                    at_s: None,
                },
                model: model.model_ref(),
                request: GenRequest::Music(MusicRequest {
                    prompt: prompt.to_owned(),
                    duration_s,
                    instrumental: true,
                }),
                estimate_input: EstimateInput::for_seconds(f64::from(duration_s)),
                prompt_override: None,
            })
            .await?;
        Ok(MediaGeneration {
            job_id: outcome.job_id,
            estimate: outcome.estimate,
        })
    }

    /// Queues the generation of a sound effect for a shot (`sfx_generate`), to start `at_s`
    /// seconds into the shot. Same rules as [`music_generate`](Self::music_generate); when it
    /// completes, the cue is added to the shot.
    ///
    /// # Errors
    ///
    /// As [`music_generate`](Self::music_generate), plus `NotFound` (shot) and `Validation`
    /// (`atS.outOfRange`).
    pub async fn sfx_generate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: ShotId,
        prompt: &str,
        duration_s: f32,
        at_s: f32,
    ) -> Result<MediaGeneration, AppError> {
        let prompt = prompt.trim();
        let episode = self.load_episode(series_id, episode_id)?;
        if !episode.allows(Capability::Sfx) {
            return Err(stage_locked(episode.stage, "sfx_generate"));
        }
        if episode.shot(shot_id).is_none() {
            return Err(AppError::not_found(format!("shot {shot_id}")));
        }
        let model = model_spec(self, &episode, Capability::Sfx)
            .ok_or_else(|| no_media_model(Capability::Sfx))?;
        let mut violations = Vec::new();
        check_length(&mut violations, "prompt", prompt, 1, MUSIC_PROMPT_MAX_CHARS);
        violations.extend(check_duration(&model, duration_s).err());
        if !at_s.is_finite() || at_s < 0.0 {
            violations.push(ValidationError::new("atS", "atS.outOfRange").with_param("min", 0));
        }
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let outcome = self
            .enqueue(JobSpec {
                series_id,
                episode_id,
                target: JobTarget::EpisodeMedia {
                    kind: TakeKind::Sfx,
                    shot_id: Some(shot_id),
                    at_s: Some(at_s),
                },
                model: model.model_ref(),
                request: GenRequest::Sfx(SfxRequest {
                    prompt: prompt.to_owned(),
                    duration_s,
                }),
                estimate_input: EstimateInput::for_seconds(f64::from(duration_s)),
                prompt_override: None,
            })
            .await?;
        Ok(MediaGeneration {
            job_id: outcome.job_id,
            estimate: outcome.estimate,
        })
    }
}

impl Engine {
    /// What [`music_generate`](Self::music_generate) (`kind` = `Music`) or
    /// [`sfx_generate`](Self::sfx_generate) (`Sfx`) of `duration_s` seconds will cost, from the
    /// catalog price of the model the episode uses (`media_estimate`). Free: nothing is queued,
    /// held or paid. It is the amount the generation then returns as its estimate, so the UI
    /// shows it **before** the user launches the generation (constitution III).
    ///
    /// # Errors
    ///
    /// `Validation` (`errors.media.kindNotSupported` for another kind, `durationS.*` for the
    /// limits of the model, `errors.noMusicModel`, `errors.noSfxModel`); `StageLocked` before
    /// the script is validated; `NotFound`.
    pub async fn media_estimate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        kind: TakeKind,
        duration_s: f32,
    ) -> Result<UsdMicros, AppError> {
        let capability = match kind {
            TakeKind::Music => Capability::Music,
            TakeKind::Sfx => Capability::Sfx,
            other => return Err(kind_not_supported(other)),
        };
        let episode = self.load_episode(series_id, episode_id)?;
        if !episode.allows(capability) {
            return Err(stage_locked(episode.stage, "media_estimate"));
        }
        let model =
            model_spec(self, &episode, capability).ok_or_else(|| no_media_model(capability))?;
        check_duration(&model, duration_s).map_err(AppError::from)?;
        Ok(tc_catalog::estimate(
            &model,
            &EstimateInput::for_seconds(f64::from(duration_s)),
        ))
    }
}

/// The error of a kind of take that is neither music nor a sound effect.
fn kind_not_supported(kind: TakeKind) -> AppError {
    AppError::new(
        AppErrorKind::Validation,
        format!(
            "a {kind:?} is not music or a sound effect: it cannot be imported or generated here"
        ),
        "errors.media.kindNotSupported",
    )
    .with_param("kind", format!("{kind:?}"))
}

/// The error of a catalog without a model for music or sound effects.
fn no_media_model(capability: Capability) -> AppError {
    let (message, key) = if capability == Capability::Music {
        ("the catalog has no music model", "errors.noMusicModel")
    } else {
        ("the catalog has no sound effect model", "errors.noSfxModel")
    };
    AppError::new(AppErrorKind::Validation, message, key)
}

// ---------------------------------------------------------------------------------------------
// The cover
// ---------------------------------------------------------------------------------------------

/// The key image of the cover: the file of the active key image of `chosen`, else of the shot
/// the episode uses by default.
fn cover_keyframe(
    episode: &Episode,
    episode_dir: &Path,
    chosen: Option<ShotId>,
) -> Result<PathBuf, AppError> {
    let shot_id = match chosen.or_else(|| default_cover_shot(episode)) {
        Some(shot_id) => shot_id,
        None => {
            return Err(AppError::new(
                AppErrorKind::Validation,
                "no shot has a key image: there is nothing to make the cover from",
                "errors.cover.noKeyframe",
            ));
        }
    };
    let shot = episode
        .shot(shot_id)
        .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
    let take = shot.active_take(TakeKind::Keyframe).ok_or_else(|| {
        AppError::new(
            AppErrorKind::Validation,
            format!("shot {shot_id} has no key image to make the cover from"),
            "errors.cover.shotWithoutKeyframe",
        )
        .with_param("shotId", shot_id.to_string())
    })?;
    Ok(episode_dir.join(take.file.as_path()))
}

impl Engine {
    /// Draws the cover as it would be exported (`cover_preview`): the active key image of
    /// `shot_id` (default: the cover shot of the episode) with `title` (default: the cover title
    /// of the episode, else the title of the episode), written to `render/cover-preview.png`.
    /// Returns its path relative to the workspace (with `/`). Free; the episode is not changed:
    /// the choice is saved with [`edit_update`](Self::edit_update).
    ///
    /// # Errors
    ///
    /// `NotFound` (episode, shot); `Validation` (`title.tooLong`, `errors.cover.noKeyframe`,
    /// `errors.cover.shotWithoutKeyframe`); `FfmpegMissing`; `Io`.
    pub async fn cover_preview(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        shot_id: Option<ShotId>,
        title: Option<String>,
    ) -> Result<String, AppError> {
        let title = title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned);
        if let Some(title) = &title {
            let mut violations = Vec::new();
            check_length(&mut violations, "title", title, 1, COVER_TITLE_MAX_CHARS);
            if !violations.is_empty() {
                return Err(violations.into());
            }
        }
        let tools = self.require_ffmpeg()?;
        let loaded = self.load_for_edit(series_id, episode_id)?;
        let keyframe = cover_keyframe(&loaded.episode, &loaded.episode_handle.dir, shot_id)?;
        let render_dir = loaded.episode_handle.render_dir();
        let output = render_dir.join(COVER_PREVIEW_FILE);
        let job = CoverJob {
            keyframe,
            title: title.unwrap_or_else(|| cover_title(&loaded.episode).to_owned()),
            font_family: FONT_FAMILY.to_owned(),
            fonts_dir: self.fonts_dir(),
            output: output.clone(),
            work_dir: render_dir,
        };
        render_cover(&tools, job).await.map_err(render_error)?;
        Ok(workspace_relative(self.workspace_root(), &output))
    }
}

// ---------------------------------------------------------------------------------------------
// preview_render, export_render, render_cancel
// ---------------------------------------------------------------------------------------------

/// What the user has confirmed before an export (`export_render_with`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExportOptions {
    /// The user knows that the episode uses the output of a model whose licence forbids
    /// commercial use ([`Engine::episode_noncommercial_models`]) and exports anyway. Without it,
    /// such an export is refused (`errors.noncommercialExport`); it changes nothing otherwise.
    pub acknowledge_noncommercial: bool,
}

/// A model with a non-commercial licence whose output an episode uses (FR-041).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NonCommercialUse {
    /// `provider/modelId` (`voix/voxtral`).
    pub model: String,
    /// The name of the model shown in the choices.
    pub display_name: String,
    /// The name of its licence (`CC BY-NC 4.0`).
    pub license: String,
    /// What the model does (`Voice` for the voices).
    pub capability: Capability,
    /// The shots whose active take comes from this model, in script order.
    pub shots: Vec<NonCommercialShot>,
}

/// A shot that uses a model with a non-commercial licence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NonCommercialShot {
    /// The shot.
    pub shot_id: ShotId,
    /// Its position in the script, from 0 (like `shotIndex` in the errors of the timeline).
    pub index: u32,
}

/// What a render produces.
enum Plan {
    /// `render/preview.mp4`.
    Preview,
    /// `exports/<stamp>/{episode.mp4, cover.png, publication.txt}`.
    Export(Box<ExportPlan>),
}

struct ExportPlan {
    /// The new folder `exports/<stamp>`.
    dir: PathBuf,
    cover: CoverJob,
    publication: Publication,
    language: LanguageTag,
    title: String,
}

/// A render, ready to run in the background.
struct RenderTask {
    engine: Arc<Engine>,
    id: RenderId,
    cancel: CancelToken,
    series_id: SeriesId,
    episode_id: EpisodeId,
    tools: FfmpegTools,
    job: RenderJob,
    plan: Plan,
}

impl Engine {
    /// Renders a fast preview of the episode (`preview_render`): 540x960, to
    /// `render/preview.mp4`, in the background. Returns at once with the id of the render;
    /// `render://progress` (`phase`: `normalize`, `mix`, `loudness`, `encode`; progress from 0 to
    /// 1 and never going back), then `render://done` (or `render://failed`) tell how it goes.
    /// The stage does not change. Free (FR-035).
    ///
    /// # Errors
    ///
    /// `FfmpegMissing`; `Conflict` (`errors.render.inProgress`) when the episode is already being
    /// rendered; `StageLocked` before `Assembly`; `Validation` when a shot has no video
    /// (`errors.timeline.missingVideo`…); `NotFound`.
    pub async fn preview_render(
        self: &Arc<Self>,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<RenderId, AppError> {
        self.start_render(series_id, episode_id, None)
    }

    /// Exports the episode (`export_render`): the final 1080x1920 video, the cover and the
    /// publication text, in a new folder `exports/<YYYYMMDD-HHMMSS>/`, in the background, then
    /// the stage becomes `Exported`. Same announcements as
    /// [`preview_render`](Self::preview_render), with the extra phases `cover` and `publish`;
    /// `render://done` carries the path of the video and of `publication.txt`. If it fails or is cancelled, the folder is removed: an export
    /// either is complete or does not exist. Free (FR-035, SC-007).
    ///
    /// An episode that uses the output of a model with a non-commercial licence is **refused**
    /// by this call (the safe default): use [`export_render_with`](Self::export_render_with) once
    /// the user has confirmed.
    ///
    /// # Errors
    ///
    /// As [`export_render_with`](Self::export_render_with).
    pub async fn export_render(
        self: &Arc<Self>,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<RenderId, AppError> {
        self.export_render_with(series_id, episode_id, ExportOptions::default())
            .await
    }

    /// [`export_render`](Self::export_render) with what the user has confirmed (FR-041).
    ///
    /// # Errors
    ///
    /// As [`preview_render`](Self::preview_render), plus `Validation`
    /// (`errors.cover.noKeyframe`, `errors.cover.shotWithoutKeyframe`) when the cover cannot be
    /// made, and `Validation` (`errors.noncommercialExport`, params `models`: the models and
    /// their licences as text, `uses`: the [`NonCommercialUse`] list) when an active take comes
    /// from a model whose licence forbids commercial use and
    /// `options.acknowledge_noncommercial` is `false`. Every refusal comes before anything is
    /// written, and the episode is free again.
    pub async fn export_render_with(
        self: &Arc<Self>,
        series_id: SeriesId,
        episode_id: EpisodeId,
        options: ExportOptions,
    ) -> Result<RenderId, AppError> {
        self.start_render(series_id, episode_id, Some(options))
    }

    /// The models with a non-commercial licence whose output the **active takes** of the episode
    /// use (`episode_noncommercial_models`), one entry per model sorted by `provider/modelId`:
    /// what the UI shows before asking the user to confirm an export (FR-041). Voices first of
    /// all (Voxtral), but any capability counts. Empty when there is none. A model that the
    /// catalog no longer has cannot be judged and is left out (logged at debug level); so is a
    /// take without model (imported). Read-only and free; works at every stage.
    ///
    /// # Errors
    ///
    /// `NotFound` when the series or the episode does not exist.
    pub fn episode_noncommercial_models(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Vec<NonCommercialUse>, AppError> {
        let episode = self.load_episode(series_id, episode_id)?;
        Ok(noncommercial_uses(self, &episode))
    }

    /// Asks the render `render_id` to stop (`render_cancel`). Returns whether a render was
    /// running: one that already ended is not an error (the UI may click just as it finishes).
    /// The render then ends with `render://failed` (`errors.render.cancelled`).
    pub fn render_cancel(&self, render_id: RenderId) -> bool {
        self.edit.cancel(render_id)
    }

    /// Starts a render: a preview (`export` is `None`) or an export with what the user confirmed.
    fn start_render(
        self: &Arc<Self>,
        series_id: SeriesId,
        episode_id: EpisodeId,
        export: Option<ExportOptions>,
    ) -> Result<RenderId, AppError> {
        let tools = self.require_ffmpeg()?;
        // First of all: a second render is refused whatever else is wrong.
        let (id, cancel) = self.edit.begin(episode_id)?;
        let slot = RenderSlot {
            engine: Arc::clone(self),
            id,
        };

        let loaded = self.load_for_edit(series_id, episode_id)?;
        let Loaded {
            series,
            series_dir,
            episode,
            episode_handle,
        } = loaded;
        let export_options = export;
        let export = export_options.is_some();
        let stage_ok = if export {
            episode.stage.can(StageAction::Export)
        } else {
            episode.stage >= EpisodeStage::Assembly
        };
        if !stage_ok {
            return Err(stage_locked(
                episode.stage,
                if export {
                    "export_render"
                } else {
                    "preview_render"
                },
            ));
        }
        let timeline =
            build_timeline(&series, &episode).map_err(|error| timeline_error(&episode, &error))?;

        let render_dir = episode_handle.render_dir();
        let (profile, output, plan) = if let Some(options) = export_options {
            let dir = new_export_dir(&episode_handle.exports_dir());
            let cover = CoverJob {
                keyframe: cover_keyframe(&episode, &episode_handle.dir, None)?,
                title: cover_title(&episode).to_owned(),
                font_family: FONT_FAMILY.to_owned(),
                fonts_dir: self.fonts_dir(),
                output: dir.join(EXPORT_COVER_FILE),
                work_dir: render_dir.clone(),
            };
            // What is wrong with the episode comes first; the question to the user, last.
            if !options.acknowledge_noncommercial {
                let uses = noncommercial_uses(self, &episode);
                if !uses.is_empty() {
                    return Err(noncommercial_refusal(&uses));
                }
            }
            let output = dir.join(EXPORT_VIDEO_FILE);
            let plan = Plan::Export(Box::new(ExportPlan {
                dir,
                cover,
                publication: episode.publication.clone(),
                language: series.language.clone(),
                title: episode.title.clone(),
            }));
            (RenderProfile::Final, output, plan)
        } else {
            (
                RenderProfile::Preview,
                render_dir.join(PREVIEW_FILE),
                Plan::Preview,
            )
        };
        let job = RenderJob {
            tools: tools.clone(),
            timeline,
            episode_dir: episode_handle.dir,
            series_dir,
            render_dir,
            fonts_dir: self.fonts_dir(),
            font_family: FONT_FAMILY.to_owned(),
            subtitle_preset: episode.edit.subtitles.preset,
            loudness_target_lufs: f64::from(episode.edit.loudness_target_lufs),
            profile,
            output,
        };
        let task = RenderTask {
            engine: Arc::clone(self),
            id,
            cancel,
            series_id,
            episode_id,
            tools,
            job,
            plan,
        };
        spawn_render(task, slot);
        Ok(id)
    }
}

/// Runs the render in the background and announces how it ended. The episode is free again
/// before the announcement, so that a UI that reacts to it can start the next render at once.
fn spawn_render(task: RenderTask, slot: RenderSlot) {
    let engine = Arc::clone(&task.engine);
    let id = task.id;
    let root = engine.workspace_root().to_owned();
    let output = task.job.output.clone();
    tokio::spawn(async move {
        // The inner task is what a panic would take down: the UI is told either way.
        let outcome = match tokio::spawn(task.run()).await {
            Ok(outcome) => outcome,
            Err(error) => Err(AppError::internal(format!(
                "the render task failed: {error}"
            ))),
        };
        drop(slot);
        match outcome {
            Ok(publication) => {
                // Relative to the workspace, from the paths this module chose (the renderer
                // makes its own absolute).
                let video = workspace_relative(&root, &output);
                let publication = publication
                    .as_deref()
                    .map(|path| workspace_relative(&root, path));
                engine.emit(EngineEvent::RenderDone {
                    render_id: id,
                    output_path: video,
                    publication_path: publication,
                });
            }
            Err(error) => engine.emit(EngineEvent::RenderFailed {
                render_id: id,
                error,
            }),
        }
    });
}

impl RenderTask {
    /// Renders; returns the publication text of an export.
    async fn run(self) -> Result<Option<PathBuf>, AppError> {
        match &self.plan {
            Plan::Preview => {
                let report = reporter(self.engine.event_sink().clone(), self.id, 0.0, 1.0);
                render(self.job.clone(), report, self.cancel.clone())
                    .await
                    .map_err(render_error)?;
                Ok(None)
            }
            Plan::Export(export) => {
                let finished = self.export(export).await;
                if finished.is_err() {
                    // An export either is complete or does not exist.
                    if let Err(error) = tokio::fs::remove_dir_all(&export.dir).await
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        tracing::warn!(folder = %export.dir.display(), %error, "could not remove an incomplete export");
                    }
                }
                finished
            }
        }
    }

    /// The cover first (it is quick, and a missing key image is found before minutes of
    /// encoding), then the publication text, then the video, then the stage.
    async fn export(&self, export: &ExportPlan) -> Result<Option<PathBuf>, AppError> {
        let sink = self.engine.event_sink().clone();
        let announce = |phase: &str, progress: f32| {
            sink.emit(EngineEvent::RenderProgress {
                render_id: self.id,
                phase: phase.to_owned(),
                progress,
            });
        };
        announce("cover", 0.0);
        render_cover(&self.tools, export.cover.clone())
            .await
            .map_err(render_error)?;
        self.check_cancelled()?;
        let publication = write_publication(
            &export.dir,
            &export.publication,
            &export.language,
            &export.title,
        )
        .map_err(render_error)?;
        announce("cover", EXPORT_VIDEO_START);

        let report = reporter(sink.clone(), self.id, EXPORT_VIDEO_START, EXPORT_VIDEO_END);
        render(self.job.clone(), report, self.cancel.clone())
            .await
            .map_err(render_error)?;
        self.check_cancelled()?;

        announce("publish", EXPORT_VIDEO_END);
        self.engine
            .with_episode(self.series_id, self.episode_id, |_, episode| {
                episode.apply(StageAction::Export).map_err(AppError::from)
            })
            .await?;
        announce("publish", 1.0);
        Ok(Some(publication))
    }

    fn check_cancelled(&self) -> Result<(), AppError> {
        if self.cancel.is_cancelled() {
            Err(cancelled())
        } else {
            Ok(())
        }
    }
}

/// The models with a non-commercial licence that the active takes of `episode` come from,
/// sorted by `provider/modelId`, their shots in script order.
fn noncommercial_uses(engine: &Engine, episode: &Episode) -> Vec<NonCommercialUse> {
    let catalog = engine.catalog();
    let mut by_model: BTreeMap<String, NonCommercialUse> = BTreeMap::new();
    for (index, shot) in episode.shots().iter().enumerate() {
        for kind in TakeKind::ALL {
            // An imported take has no model; `Music` and `Sfx` are not takes of a shot.
            let Some(model) = shot.active_take(kind).and_then(|take| take.model.as_ref()) else {
                continue;
            };
            let Some(spec) = catalog.get(model) else {
                tracing::debug!(
                    provider = model.provider.as_str(),
                    model = %model.model,
                    "a take comes from a model the catalog no longer has: its licence is unknown"
                );
                continue;
            };
            if spec.commercial_use_allowed() {
                continue;
            }
            // Not allowed means that the model declares a licence.
            let license = spec
                .license
                .as_ref()
                .map(|license| license.name.clone())
                .unwrap_or_default();
            let key = spec.key();
            let entry = by_model
                .entry(key.clone())
                .or_insert_with(|| NonCommercialUse {
                    model: key,
                    display_name: spec.display_name.clone(),
                    license,
                    capability: spec.capability,
                    shots: Vec::new(),
                });
            if !entry.shots.iter().any(|used| used.shot_id == shot.id) {
                entry.shots.push(NonCommercialShot {
                    shot_id: shot.id,
                    index: u32::try_from(index).unwrap_or(u32::MAX),
                });
            }
        }
    }
    by_model.into_values().collect()
}

/// The error of an export that needs the confirmation of the user (FR-041).
fn noncommercial_refusal(uses: &[NonCommercialUse]) -> AppError {
    let models = uses
        .iter()
        .map(|used| format!("{} ({})", used.model, used.license))
        .collect::<Vec<_>>()
        .join(", ");
    AppError::new(
        AppErrorKind::Validation,
        format!("the episode uses models whose licence forbids commercial use: {models}"),
        "errors.noncommercialExport",
    )
    .with_param("uses", serde_json::to_value(uses).unwrap_or_default())
    .with_param("models", models)
}

/// Share of an export spent on the cover, then on the video.
const EXPORT_VIDEO_START: f32 = 0.04;
const EXPORT_VIDEO_END: f32 = 0.98;

/// A callback for the renderer: tells the UI how far a render is, from `low` to `high`.
fn reporter(
    sink: Arc<dyn EventSink>,
    render_id: RenderId,
    low: f32,
    high: f32,
) -> impl Fn(RenderProgress) + Send + Sync {
    move |progress| {
        let (phase, share) = overall(progress);
        sink.emit(EngineEvent::RenderProgress {
            render_id,
            phase: phase.to_owned(),
            progress: (low + (high - low) * share).clamp(0.0, 1.0),
        });
    }
}

/// Where a step of the renderer is in the whole render (`0..=1`): the segments, the mix and the
/// loudness are quick, the encoding is most of the time.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn overall(progress: RenderProgress) -> (&'static str, f32) {
    match progress {
        RenderProgress::Normalizing { i, n } => ("normalize", 0.40 * i as f32 / n.max(1) as f32),
        RenderProgress::Mixing => ("mix", 0.40),
        RenderProgress::Loudness => ("loudness", 0.45),
        RenderProgress::Encoding { progress } => ("encode", 0.50 + 0.50 * progress as f32),
        RenderProgress::Done => ("encode", 1.0),
    }
}

/// `exports/<YYYYMMDD-HHMMSS>` in local time; `-2`, `-3`… when that folder exists (two exports
/// in the same second): an export is never overwritten.
fn new_export_dir(exports: &Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let first = exports.join(&stamp);
    if !first.exists() {
        return first;
    }
    (2_u32..)
        .map(|n| exports.join(format!("{stamp}-{n}")))
        .find(|dir| !dir.exists())
        .unwrap_or(first)
}

/// `path` relative to the workspace, with `/` separators (what the UI hands to the media server).
fn workspace_relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The error of a render that was cancelled.
fn cancelled() -> AppError {
    AppError::new(
        AppErrorKind::Conflict,
        "the render was cancelled",
        "errors.render.cancelled",
    )
}

/// The error of a failed render, for the UI.
fn render_error(error: RenderError) -> AppError {
    let message = error.to_string();
    match error {
        RenderError::EmptyTimeline => AppError::new(
            AppErrorKind::Validation,
            message,
            "errors.render.emptyTimeline",
        ),
        RenderError::MissingInput { path } => AppError::new(
            AppErrorKind::NotFound,
            message,
            "errors.render.missingInput",
        )
        .with_param("path", path.display().to_string()),
        RenderError::Probe(error) => error.into(),
        RenderError::Spawn { program, .. } => {
            AppError::new(AppErrorKind::FfmpegMissing, message, "errors.render.spawn")
                .with_param("program", program)
        }
        RenderError::Ffmpeg {
            step,
            status,
            stderr,
        } => AppError::new(AppErrorKind::Io, message, "errors.render.ffmpegFailed")
            .with_param("step", step)
            .with_param("status", status)
            .with_param("stderr", stderr),
        RenderError::Io { context, .. } => {
            AppError::new(AppErrorKind::Io, message, "errors.render.io")
                .with_param("context", context)
        }
        RenderError::Cancelled => cancelled(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_field_is_left_alone_and_a_null_one_removes_the_value() {
        let absent: EditPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(absent, EditPatch::default());
        assert_eq!(absent.music, None);

        let removed: EditPatch = serde_json::from_str(r#"{"music": null}"#).unwrap();
        assert_eq!(removed.music, Some(None));

        let cover: CoverPatch = serde_json::from_str(r#"{"shotId": null}"#).unwrap();
        assert_eq!(cover.shot_id, Some(None));
        assert_eq!(cover.title, None);
        let cover: CoverPatch = serde_json::from_str(r#"{"title": "Le rose"}"#).unwrap();
        assert_eq!(cover.title, Some(Some("Le rose".to_owned())));
        assert_eq!(cover.shot_id, None);
    }

    #[test]
    fn a_patch_survives_its_json() {
        let shot = ShotId::new();
        let patch = EditPatch {
            music: Some(None),
            voice_volume_db: Some(-3.0),
            subtitles: SubtitlePatch {
                overrides: [(shot, None), (ShotId::new(), Some("x".to_owned()))].into(),
                ..SubtitlePatch::default()
            },
            cover: CoverPatch {
                shot_id: Some(Some(shot)),
                title: Some(None),
            },
            shot_trims: [(
                shot,
                Trim {
                    in_s: 0.5,
                    out_s: Some(1.5),
                },
            )]
            .into(),
            ..EditPatch::default()
        };
        let json = serde_json::to_string(&patch).unwrap();
        assert_eq!(serde_json::from_str::<EditPatch>(&json).unwrap(), patch);
        // What the UI sends is camelCase and omits what it does not change.
        let value = serde_json::to_value(EditPatch {
            sfx_volume_db: Some(-6.0),
            ..EditPatch::default()
        })
        .unwrap();
        assert_eq!(value["sfxVolumeDb"], -6.0);
        assert!(value.get("music").is_none(), "{value}");
    }

    #[test]
    fn the_progress_of_the_renderer_maps_onto_one_increasing_scale() {
        let steps = [
            RenderProgress::Normalizing { i: 0, n: 4 },
            RenderProgress::Normalizing { i: 3, n: 4 },
            RenderProgress::Mixing,
            RenderProgress::Loudness,
            RenderProgress::Encoding { progress: 0.0 },
            RenderProgress::Encoding { progress: 0.5 },
            RenderProgress::Encoding { progress: 0.99 },
            RenderProgress::Done,
        ];
        let shares: Vec<f32> = steps.iter().map(|step| overall(*step).1).collect();
        assert!(
            shares.windows(2).all(|pair| pair[0] <= pair[1]),
            "{shares:?}"
        );
        assert!(shares.iter().all(|share| (0.0..=1.0).contains(share)));
        assert_eq!(shares.last(), Some(&1.0));
        // A timeline with no segment cannot divide by zero.
        assert_eq!(overall(RenderProgress::Normalizing { i: 0, n: 0 }).1, 0.0);
    }

    #[test]
    fn an_export_folder_is_never_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let first = new_export_dir(tmp.path());
        std::fs::create_dir_all(&first).unwrap();
        let second = new_export_dir(tmp.path());
        assert_ne!(first, second);
        assert_eq!(second.parent(), Some(tmp.path()));
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name.len(), 15, "{name}");
        assert!(
            second
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&name)
        );
    }

    #[test]
    fn paths_announced_to_the_ui_are_relative_to_the_workspace() {
        let root = Path::new("/home/me/ToonCreator");
        let file = root.join("series/a/episodes/b/exports/20261126-101010/episode.mp4");
        assert_eq!(
            workspace_relative(root, &file),
            "series/a/episodes/b/exports/20261126-101010/episode.mp4"
        );
    }
}
