//! Montage and export (US6, contracts/tauri-commands.md « Montage et export »): the timeline, the
//! editing decisions, music and sound effects, the preview and export renders, the cover.
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic is
//! tested without a window (`cargo test -p toon-creator-app`). Nothing here is a business rule:
//! the engine validates every decision (`Engine::edit_update`), estimates and queues the paid
//! generations, and renders.
//!
//! **Money (constitution III, FR-035).** Editing, previewing and exporting call no service and
//! cost nothing, so that fixing a subtitle and exporting again is free. The only paid commands are
//! [`music_generate`] and [`sfx_generate`], which go through the job queue like every other
//! generation (cap, cache, ledger); the screen shows [`media_estimate`] **before** it launches
//! one, and that amount is the one the generation then holds against the cap.
//!
//! **Renders.** [`preview_render`] and [`export_render`] return at once with the id of the render;
//! `render://progress`, `render://done` and `render://failed` tell how it goes
//! ([`crate::dto`]). [`render_cancel`] stops one. An export of an episode that uses a model with
//! a non-commercial licence is refused until the user confirmed
//! ([`episode_noncommercial_models`] says what to show; `export_render` takes
//! `acknowledge_noncommercial`).
//!
//! **What differs from the table of the contract.**
//!
//! * [`media_import`] answers with the episode **and** the copy it made (`asset`): an imported
//!   sound effect is not placed by the import, the screen places it with `edit_update`
//!   (`sfxCues`) using that path;
//! * [`cover_preview`] answers `{ imagePath }`, relative to the workspace (the URL of the media
//!   server is built from it);
//! * [`render_cancel`] answers whether a render was running (one that just ended is not an
//!   error);
//! * [`media_estimate`] is added (see above), like `series_music_estimate` for the music of a
//!   series.
//!
//! **Patches.** The engine's [`tc_engine::EditPatch`] is a serde-only type: the shell mirrors it
//! (same JSON, `specta::Type` so that `bindings.ts` types it) and converts with a `From` that
//! lists every field, so that a field added to the engine does not compile until the mirror
//! follows. An absent field is left alone; for the values that can be removed `null` removes
//! them (`music`, `cover.shotId`, `cover.title`, a subtitle correction).
//!
//! **Files.** An import takes the **absolute path** the native file dialog gave to the UI; the
//! engine copies the file into the episode.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;
use specta_typescript::Number;
use tauri::State;
use tc_domain::{
    AssetPath, BrandingEnabled, Episode, EpisodeId, JobId, MusicTrack, SeriesId, SfxCue, ShotId,
    SubtitlePreset, TakeKind, Trim, UsdMicros, ValidationError,
};
use tc_engine::{AppError, Engine, ExportOptions};
use tc_render::timeline::Timeline;

use crate::commands::series::Seconds;
use crate::dto::{NonCommercialUseDto, RenderId};
use crate::error::CommandError;
use crate::state::Shell;

// ------------------------------------------------------------------------------------ patches

/// Serde helper: a present field becomes `Some(..)` even when it is `null`, so that
/// `Option<Option<T>>` tells "absent" (`None`) from "`null`" (`Some(None)`).
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// What `edit_update` changes: only the fields that are present.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct EditPatch {
    /// The background music: a track sets it, `null` removes it.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<MusicTrack>)]
    pub music: Option<Option<MusicTrack>>,
    /// Voice gain in dB (-60 to 12).
    #[specta(type = Option<Number>)]
    pub voice_volume_db: Option<f32>,
    /// Sound-effects gain in dB (-60 to 12).
    #[specta(type = Option<Number>)]
    pub sfx_volume_db: Option<f32>,
    /// The subtitles.
    pub subtitles: SubtitlePatch,
    /// Loudness target in LUFS (-30 to -5).
    #[specta(type = Option<Number>)]
    pub loudness_target_lufs: Option<f32>,
    /// Which branding elements of the series apply to this episode (the three flags together).
    pub branding_enabled: Option<BrandingEnabled>,
    /// The cover.
    pub cover: CoverPatch,
    /// The trim of the final clip of the shots named: replaces their trim.
    pub shot_trims: BTreeMap<ShotId, Trim>,
    /// The sound-effect cues of the shots named: replaces **all** the cues of each (an empty
    /// list removes them).
    pub sfx_cues: BTreeMap<ShotId, Vec<SfxCue>>,
}

/// The changes to the subtitles.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct SubtitlePatch {
    /// Burn the subtitles in.
    pub enabled: Option<bool>,
    /// The look.
    pub preset: Option<SubtitlePreset>,
    /// Words shown at once (at least 1).
    pub max_words_per_chunk: Option<u8>,
    /// The corrected text of the subtitles of the shots named: a text sets it, `null` (or a blank
    /// text) goes back to the words of the voice.
    pub overrides: BTreeMap<ShotId, Option<String>>,
}

/// The changes to the cover.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct CoverPatch {
    /// The shot whose key image is the cover; `null` = the first shot.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<ShotId>)]
    pub shot_id: Option<Option<ShotId>>,
    /// The title (at most 60 characters); `null` or blank = the title of the episode.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<String>)]
    pub title: Option<Option<String>>,
}

impl From<EditPatch> for tc_engine::EditPatch {
    fn from(patch: EditPatch) -> Self {
        let EditPatch {
            music,
            voice_volume_db,
            sfx_volume_db,
            subtitles,
            loudness_target_lufs,
            branding_enabled,
            cover,
            shot_trims,
            sfx_cues,
        } = patch;
        Self {
            music,
            voice_volume_db,
            sfx_volume_db,
            subtitles: subtitles.into(),
            loudness_target_lufs,
            branding_enabled,
            cover: cover.into(),
            shot_trims,
            sfx_cues,
        }
    }
}

impl From<SubtitlePatch> for tc_engine::SubtitlePatch {
    fn from(patch: SubtitlePatch) -> Self {
        let SubtitlePatch {
            enabled,
            preset,
            max_words_per_chunk,
            overrides,
        } = patch;
        Self {
            enabled,
            preset,
            max_words_per_chunk,
            overrides,
        }
    }
}

impl From<CoverPatch> for tc_engine::CoverPatch {
    fn from(patch: CoverPatch) -> Self {
        let CoverPatch { shot_id, title } = patch;
        Self { shot_id, title }
    }
}

// --------------------------------------------------------------------------------- answers

/// What a music or sound-effect generation queued (`music_generate`, `sfx_generate`). In
/// TypeScript it is `MediaGeneration`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "MediaGeneration", rename_all = "camelCase")]
pub struct MediaGenerationDto {
    /// The job that makes the sound, `null` when the identical request was served by the cache:
    /// the sound is already attached and cost nothing.
    pub job_id: Option<JobId>,
    /// What the generation costs (what it would have cost, for a cache hit): the amount the
    /// screen showed before the user launched it.
    pub estimate: UsdMicros,
}

impl From<tc_engine::MediaGeneration> for MediaGenerationDto {
    fn from(generation: tc_engine::MediaGeneration) -> Self {
        let tc_engine::MediaGeneration { job_id, estimate } = generation;
        Self { job_id, estimate }
    }
}

/// A sound the user imported (`media_import`). In TypeScript it is `ImportedMedia`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "ImportedMedia", rename_all = "camelCase")]
pub struct ImportedMediaDto {
    /// The episode after the import (for music: with the new music).
    pub episode: Episode,
    /// The copy, relative to the episode folder (`media/music-01.mp3`): a sound effect is placed
    /// with `edit_update` (`sfxCues`) using it.
    pub asset: AssetPath,
}

impl From<tc_engine::ImportedMedia> for ImportedMediaDto {
    fn from(imported: tc_engine::ImportedMedia) -> Self {
        let tc_engine::ImportedMedia { episode, asset } = imported;
        Self { episode, asset }
    }
}

/// The cover as it would be exported (`cover_preview`). In TypeScript it is `CoverPreview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "CoverPreview", rename_all = "camelCase")]
pub struct CoverPreviewDto {
    /// The image (1080 x 1920 PNG), relative to the workspace with `/` separators.
    pub image_path: String,
}

// ------------------------------------------------------------------------------------ commands

/// The timeline of the episode: its segments, voices, sound effects, music, subtitles and logo,
/// in seconds. Free. Paths are relative to the **episode** folder (shots, voices, sounds, music)
/// or to the **series** folder (branding).
#[tauri::command]
#[specta::specta]
pub async fn timeline_get(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Timeline, CommandError> {
    let engine = shell.engine()?;
    Ok(get_timeline(&engine, series_id, episode_id).await?)
}

/// Applies the decisions of the user (trim, volumes, subtitles, music, branding, cover, sound
/// cues) and returns the episode as saved. The patch is checked as a whole: when something is
/// wrong nothing is written and `params.violations` lists every fault. Free.
#[tauri::command]
#[specta::specta]
pub async fn edit_update(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    patch: EditPatch,
) -> Result<Episode, CommandError> {
    let engine = shell.engine()?;
    Ok(update_edit(&engine, series_id, episode_id, patch).await?)
}

/// Copies a sound file of the user into the episode: music (it becomes the music of the episode)
/// or a sound effect. `rights_confirmed` must be `true` ("I have the rights"), else the import is
/// refused.
#[tauri::command]
#[specta::specta]
pub async fn media_import(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    kind: TakeKind,
    path: String,
    rights_confirmed: bool,
) -> Result<ImportedMediaDto, CommandError> {
    let engine = shell.engine()?;
    Ok(import_media(
        &engine,
        series_id,
        episode_id,
        kind,
        &path,
        rights_confirmed,
    )
    .await?)
}

/// What generating `duration_s` seconds of music (`kind` = `Music`) or of a sound effect (`Sfx`)
/// will cost. Free: shown before the user launches the generation.
#[tauri::command]
#[specta::specta]
pub async fn media_estimate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    kind: TakeKind,
    duration_s: Seconds,
) -> Result<UsdMicros, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_media(&engine, series_id, episode_id, kind, duration_s.0).await?)
}

/// Queues the generation of an instrumental music for the episode (paid: the estimate is
/// returned and held against the cap). When it completes it becomes the music of the episode.
#[tauri::command]
#[specta::specta]
pub async fn music_generate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    prompt: String,
    duration_s: Seconds,
) -> Result<MediaGenerationDto, CommandError> {
    let engine = shell.engine()?;
    Ok(generate_music(&engine, series_id, episode_id, &prompt, duration_s.0).await?)
}

/// Queues the generation of a sound effect for a shot, to start `at_s` seconds into the shot
/// (paid, like [`music_generate`]). When it completes the cue is added to the shot.
#[tauri::command]
#[specta::specta]
pub async fn sfx_generate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    prompt: String,
    duration_s: Seconds,
    at_s: Seconds,
) -> Result<MediaGenerationDto, CommandError> {
    let engine = shell.engine()?;
    Ok(generate_sfx(
        &engine,
        series_id,
        episode_id,
        shot_id,
        &prompt,
        duration_s.0,
        at_s.0,
    )
    .await?)
}

/// Starts a fast preview (540x960, `render/preview.mp4`) in the background and returns the id of
/// the render. Free.
#[tauri::command]
#[specta::specta]
pub async fn preview_render(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<RenderId, CommandError> {
    let engine = shell.engine()?;
    Ok(start_preview(&engine, series_id, episode_id).await?)
}

/// Starts the export in the background and returns the id of the render: the final 1080x1920
/// video, the cover and the publication text, in a new folder `exports/<date>-<time>/`. Free:
/// exporting again after an edit costs nothing.
///
/// An episode that uses the output of a model whose licence forbids commercial use is **refused**
/// (`Validation`, `errors.noncommercialExport`) unless `acknowledge_noncommercial` is `true`: the
/// screen asks [`episode_noncommercial_models`], shows what it answers, and only sends `true`
/// once the user confirmed (FR-041).
#[tauri::command]
#[specta::specta]
pub async fn export_render(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    acknowledge_noncommercial: bool,
) -> Result<RenderId, CommandError> {
    let engine = shell.engine()?;
    Ok(start_export(&engine, series_id, episode_id, acknowledge_noncommercial).await?)
}

/// The models with a non-commercial licence whose output the active takes of the episode use,
/// with the shots that use them: what the screen shows before the user confirms an export
/// (FR-041). Empty when there is none. Free; works at every stage.
#[tauri::command]
#[specta::specta]
pub fn episode_noncommercial_models(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Vec<NonCommercialUseDto>, CommandError> {
    let engine = shell.engine()?;
    Ok(noncommercial_models(&engine, series_id, episode_id)?)
}

/// Draws the cover as it would be exported, for the chosen shot (default: the cover shot of the
/// episode) and title (default: the cover title, else the title of the episode). Free; the
/// episode is not changed (the choice is saved with `edit_update`).
#[tauri::command]
#[specta::specta]
pub async fn cover_preview(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: Option<ShotId>,
    title: Option<String>,
) -> Result<CoverPreviewDto, CommandError> {
    let engine = shell.engine()?;
    Ok(preview_cover(&engine, series_id, episode_id, shot_id, title).await?)
}

/// Asks a render to stop; it then ends with `render://failed` (`errors.render.cancelled`).
/// Answers whether the render was running: one that already ended is not an error.
#[tauri::command]
#[specta::specta]
pub async fn render_cancel(
    shell: State<'_, Shell>,
    render_id: RenderId,
) -> Result<bool, CommandError> {
    let engine = shell.engine()?;
    Ok(cancel_render(&engine, render_id.as_str())?)
}

// ------------------------------------------------------------------------------------- logic

/// The logic of [`timeline_get`].
///
/// # Errors
///
/// See [`Engine::timeline_get`]: `Validation` naming the shot that has no video yet.
pub async fn get_timeline(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Timeline, AppError> {
    engine.timeline_get(series_id, episode_id).await
}

/// The logic of [`edit_update`].
///
/// # Errors
///
/// See [`Engine::edit_update`].
pub async fn update_edit(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    patch: EditPatch,
) -> Result<Episode, AppError> {
    engine
        .edit_update(series_id, episode_id, patch.into())
        .await
}

/// The logic of [`media_import`].
///
/// # Errors
///
/// See [`Engine::media_import`]: `Validation` without the rights (`rights.required`), for a
/// file that is not a sound, or for another kind than music or sound effect.
pub async fn import_media(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    kind: TakeKind,
    path: &str,
    rights_confirmed: bool,
) -> Result<ImportedMediaDto, AppError> {
    engine
        .media_import(
            series_id,
            episode_id,
            kind,
            Path::new(path),
            rights_confirmed,
        )
        .await
        .map(Into::into)
}

/// The logic of [`media_estimate`].
///
/// # Errors
///
/// See [`Engine::media_estimate`].
pub async fn estimate_media(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    kind: TakeKind,
    duration_s: f32,
) -> Result<UsdMicros, AppError> {
    engine
        .media_estimate(series_id, episode_id, kind, duration_s)
        .await
}

/// The logic of [`music_generate`].
///
/// # Errors
///
/// See [`Engine::music_generate`].
pub async fn generate_music(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    prompt: &str,
    duration_s: f32,
) -> Result<MediaGenerationDto, AppError> {
    engine
        .music_generate(series_id, episode_id, prompt, duration_s)
        .await
        .map(Into::into)
}

/// The logic of [`sfx_generate`].
///
/// # Errors
///
/// See [`Engine::sfx_generate`].
pub async fn generate_sfx(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    prompt: &str,
    duration_s: f32,
    at_s: f32,
) -> Result<MediaGenerationDto, AppError> {
    engine
        .sfx_generate(series_id, episode_id, shot_id, prompt, duration_s, at_s)
        .await
        .map(Into::into)
}

/// The logic of [`preview_render`].
///
/// # Errors
///
/// See [`Engine::preview_render`].
pub async fn start_preview(
    engine: &Arc<Engine>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<RenderId, AppError> {
    engine
        .preview_render(series_id, episode_id)
        .await
        .map(Into::into)
}

/// The logic of [`export_render`].
///
/// # Errors
///
/// See [`Engine::export_render_with`].
pub async fn start_export(
    engine: &Arc<Engine>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    acknowledge_noncommercial: bool,
) -> Result<RenderId, AppError> {
    engine
        .export_render_with(
            series_id,
            episode_id,
            ExportOptions {
                acknowledge_noncommercial,
            },
        )
        .await
        .map(Into::into)
}

/// The logic of [`episode_noncommercial_models`].
///
/// # Errors
///
/// See [`Engine::episode_noncommercial_models`].
pub fn noncommercial_models(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Vec<NonCommercialUseDto>, AppError> {
    engine
        .episode_noncommercial_models(series_id, episode_id)
        .map(|uses| uses.into_iter().map(Into::into).collect())
}

/// The logic of [`cover_preview`].
///
/// # Errors
///
/// See [`Engine::cover_preview`].
pub async fn preview_cover(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: Option<ShotId>,
    title: Option<String>,
) -> Result<CoverPreviewDto, AppError> {
    engine
        .cover_preview(series_id, episode_id, shot_id, title)
        .await
        .map(|image_path| CoverPreviewDto { image_path })
}

/// The logic of [`render_cancel`].
///
/// # Errors
///
/// `Validation` (`renderId.invalid`) when `render_id` is not the id of a render.
pub fn cancel_render(engine: &Engine, render_id: &str) -> Result<bool, AppError> {
    let id = render_id
        .parse::<tc_engine::RenderId>()
        .map_err(|_| ValidationError::new("renderId", "renderId.invalid"))?;
    Ok(engine.render_cancel(id))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use serde_json::json;
    use tc_domain::{
        BrandingEnabled, Capability, Episode, EpisodeId, EpisodeStage, MediaRef, ModelRef,
        ProviderId, ShotId, TakeKind, Trim, UsdMicros,
    };
    use tc_engine::{AppErrorKind, EngineEvent};
    use tc_render::probe::probe;
    use tc_render::timeline::SegmentKind;
    use tc_store::{EpisodeRepo, SeriesRepo};
    use tc_testkit::builders::{TestEpisode, TestSeries};
    use tc_testkit::media::{AudioFormat, make_audio};
    use tc_testkit::mock::MockProvider;
    use tc_testkit::require_ffmpeg;

    use super::*;
    use crate::commands::test_bench::{Bench, eventually};

    /// The bundled fonts, the way the shell hands them to the engine.
    fn fonts_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/fonts")
    }

    /// A stored episode at stage `Assembly`: every shot has its final video (real files).
    /// `branding` = the intro, the end card and the logo of the series apply.
    fn assembled(bench: &Bench, shots: usize, branding: bool) -> Episode {
        let series = SeriesRepo::new(bench.engine.workspace())
            .find(bench.series.id)
            .expect("series");
        // The branding files of the series (the bench writes only the reference images).
        for asset in TestSeries::mr_lonely().assets {
            if asset.path.as_str().starts_with("branding/") {
                asset.write_into(&series.dir).expect("branding file");
            }
        }
        let mut ready = TestEpisode::videos_ready(&bench.series, shots);
        if !branding {
            ready.episode.edit.branding_enabled = BrandingEnabled {
                logo: false,
                intro: false,
                end_card: false,
            };
        }
        let handle = EpisodeRepo::new(bench.engine.workspace())
            .create(&series, &ready.episode)
            .expect("episode");
        for asset in &ready.assets {
            asset.write_into(&handle.dir).expect("take file");
        }
        bench.engine.set_fonts_dir(fonts_dir());
        ready.episode
    }

    fn shot(episode: &Episode, index: usize) -> ShotId {
        episode.shots()[index].id
    }

    fn violations(error: &AppError) -> Vec<(String, String)> {
        error.params["violations"]
            .as_array()
            .unwrap_or_else(|| panic!("no violations in {error:?}"))
            .iter()
            .map(|v| {
                (
                    v["path"].as_str().unwrap().to_owned(),
                    v["code"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// How many requests reached any of the three mocked services, whatever the path.
    async fn provider_requests(bench: &Bench) -> usize {
        let mut total = 0;
        for provider in MockProvider::ALL {
            total += bench
                .mocks
                .server(provider)
                .received_requests()
                .await
                .expect("recorded requests")
                .len();
        }
        total
    }

    /// Waits for the end of render `id`: its output and publication paths, or its error.
    async fn finished(bench: &Bench, id: &RenderId) -> Result<(String, Option<String>), AppError> {
        eventually("the end of the render", || {
            bench
                .sink
                .events()
                .into_iter()
                .find_map(|event| match event {
                    EngineEvent::RenderDone {
                        render_id,
                        output_path,
                        publication_path,
                    } if render_id.to_string() == id.as_str() => {
                        Some(Ok((output_path, publication_path)))
                    }
                    EngineEvent::RenderFailed { render_id, error }
                        if render_id.to_string() == id.as_str() =>
                    {
                        Some(Err(error))
                    }
                    _ => None,
                })
        })
        .await
    }

    // ------------------------------------------------------------------------- the patch (JSON)

    #[test]
    fn a_patch_of_the_ui_tells_absent_null_and_value_apart() {
        let absent: EditPatch = serde_json::from_value(json!({})).expect("patch");
        assert_eq!(absent, EditPatch::default());
        assert_eq!(absent.music, None);
        assert_eq!(absent.cover.shot_id, None);

        let removed: EditPatch = serde_json::from_value(json!({
            "music": null,
            "cover": { "shotId": null, "title": "Le rose" },
            "subtitles": { "overrides": { "0193b2c4-0000-7000-8000-0000000000a1": null } },
        }))
        .expect("patch");
        assert_eq!(removed.music, Some(None));
        assert_eq!(removed.cover.shot_id, Some(None));
        assert_eq!(removed.cover.title, Some(Some("Le rose".to_owned())));
        assert_eq!(
            removed.subtitles.overrides.values().collect::<Vec<_>>(),
            [&None]
        );
    }

    #[test]
    fn the_mirror_of_the_patch_is_the_patch_of_the_engine() {
        let shot = ShotId::new();
        let engine_patch = tc_engine::EditPatch {
            music: Some(None),
            voice_volume_db: Some(-3.0),
            sfx_volume_db: Some(-8.5),
            subtitles: tc_engine::SubtitlePatch {
                enabled: Some(false),
                preset: Some(tc_domain::SubtitlePreset::TikTokBold),
                max_words_per_chunk: Some(4),
                overrides: [(shot, Some("Bonjour".to_owned())), (ShotId::new(), None)].into(),
            },
            loudness_target_lufs: Some(-16.0),
            branding_enabled: Some(BrandingEnabled {
                logo: true,
                intro: false,
                end_card: true,
            }),
            cover: tc_engine::CoverPatch {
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
            sfx_cues: [(shot, Vec::new())].into(),
        };
        let wire = serde_json::to_value(&engine_patch).expect("json");

        let mirror: EditPatch = serde_json::from_value(wire).expect("the UI patch");

        assert_eq!(tc_engine::EditPatch::from(mirror), engine_patch);
    }

    // ------------------------------------------------------------------------------- the timeline

    #[tokio::test]
    async fn the_timeline_lists_the_shots_the_intro_and_the_end_card() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 3, true);

        let timeline = get_timeline(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("timeline");

        let kinds: Vec<&str> = timeline
            .segments
            .iter()
            .map(|segment| match segment.kind {
                SegmentKind::Shot { .. } => "shot",
                SegmentKind::Intro { .. } => "intro",
                SegmentKind::EndCard { .. } => "endCard",
            })
            .collect();
        // The intro goes after the first shot (the hook), the end card last.
        assert_eq!(kinds, ["shot", "intro", "shot", "shot", "endCard"]);
        let sum: f64 = timeline.segments.iter().map(|s| s.duration_s).sum();
        assert!((timeline.total_duration_s - sum).abs() < 1e-6);
        assert!(!timeline.voice_events.is_empty());
        assert!(!timeline.subtitles.is_empty());
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_timeline_that_cannot_be_built_names_the_shot() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_storyboard(2);

        let error = get_timeline(&bench.engine, bench.series.id, episode.id)
            .await
            .expect_err("no videos yet");

        assert_eq!(error.i18n_key, "errors.timeline.missingVideo");
        assert_eq!(error.params["shotIndex"], 0);
        bench.stop().await;
    }

    // ------------------------------------------------------------------------------------ editing

    #[tokio::test]
    async fn trim_subtitle_and_volume_edits_are_saved_and_move_the_timeline_for_free() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 3, false);
        let first = shot(&episode, 0);
        let before = get_timeline(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("timeline");

        let patch: EditPatch = serde_json::from_value(json!({
            "voiceVolumeDb": -4.0,
            "shotTrims": { first.to_string(): { "inS": 0.25, "outS": 0.75 } },
            "subtitles": { "overrides": { first.to_string(): "Salut les amis" } },
        }))
        .expect("patch");
        let saved = update_edit(&bench.engine, bench.series.id, episode.id, patch)
            .await
            .expect("edit");

        assert_eq!(saved.edit.voice_volume_db, -4.0);
        assert_eq!(saved.shot(first).expect("shot").trim.out_s, Some(0.75));
        assert_eq!(
            saved
                .edit
                .subtitles
                .overrides
                .get(&first)
                .map(String::as_str),
            Some("Salut les amis")
        );
        // The saved episode is the one on disk, and the timeline follows the trim.
        assert_eq!(bench.load(episode.id), saved);
        let after = get_timeline(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("timeline");
        // The used part of the clip of the first shot shrank to the trim (the shot itself still
        // lasts as long as its voice).
        let used = |timeline: &Timeline| {
            timeline
                .segments
                .iter()
                .find_map(|segment| match &segment.kind {
                    SegmentKind::Shot {
                        shot_id,
                        source_duration_s,
                        ..
                    } if *shot_id == first => Some(*source_duration_s),
                    _ => None,
                })
        };
        assert!((used(&before).expect("shot") - 1.0).abs() < 1e-6);
        assert!((used(&after).expect("shot") - 0.5).abs() < 1e-6);
        // Nothing was generated, nothing was paid.
        assert_eq!(provider_requests(&bench).await, 0);
        assert!(
            bench
                .engine
                .db()
                .entries_for_episode(episode.id)
                .expect("ledger")
                .iter()
                .all(|entry| entry.capability != Capability::Music)
        );
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_wrong_patch_is_refused_with_its_violations() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);

        let patch: EditPatch =
            serde_json::from_value(json!({ "voiceVolumeDb": 99.0 })).expect("patch");
        let error = update_edit(&bench.engine, bench.series.id, episode.id, patch)
            .await
            .expect_err("out of range");

        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(
            violations(&error).contains(&(
                "edit.voiceVolumeDb".to_owned(),
                "voiceVolumeDb.outOfRange".to_owned()
            )),
            "{:?}",
            violations(&error)
        );
        assert_eq!(bench.load(episode.id).edit.voice_volume_db, 0.0);
        bench.stop().await;
    }

    // --------------------------------------------------------------------------- music and sounds

    #[tokio::test]
    async fn imported_music_needs_the_rights_and_becomes_the_music_that_null_removes() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);
        let file = make_audio(bench.media_dir(), "theme", 2.0, AudioFormat::Mp3);
        let file = file.to_str().expect("utf-8 path");

        let refused = import_media(
            &bench.engine,
            bench.series.id,
            episode.id,
            TakeKind::Music,
            file,
            false,
        )
        .await
        .expect_err("rights not confirmed");
        assert!(
            violations(&refused)
                .contains(&("rightsConfirmed".to_owned(), "rights.required".to_owned()))
        );
        assert!(bench.load(episode.id).edit.music.is_none());

        let imported = import_media(
            &bench.engine,
            bench.series.id,
            episode.id,
            TakeKind::Music,
            file,
            true,
        )
        .await
        .expect("import");
        assert!(imported.asset.as_str().starts_with("media/music-"));
        let music = imported.episode.edit.music.as_ref().expect("the music");
        assert_eq!(
            music.media,
            MediaRef::Asset {
                path: imported.asset.clone()
            }
        );

        let removed: EditPatch = serde_json::from_value(json!({ "music": null })).expect("patch");
        let saved = update_edit(&bench.engine, bench.series.id, episode.id, removed)
            .await
            .expect("edit");
        assert!(saved.edit.music.is_none());
        bench.stop().await;
    }

    #[tokio::test]
    async fn the_cost_of_a_generated_music_is_known_first_and_the_music_arrives_with_its_job() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);
        let audio = std::fs::read(make_audio(bench.media_dir(), "made", 2.0, AudioFormat::Mp3))
            .expect("mp3");
        bench.mocks.mount_elevenlabs_music_ok(&audio).await;

        let estimate = estimate_media(
            &bench.engine,
            bench.series.id,
            episode.id,
            TakeKind::Music,
            20.0,
        )
        .await
        .expect("estimate");
        assert!(estimate > UsdMicros::ZERO);
        assert_eq!(
            bench.jobs_of(episode.id).len(),
            0,
            "an estimate queues nothing"
        );

        let generation = generate_music(
            &bench.engine,
            bench.series.id,
            episode.id,
            "un thème léger",
            20.0,
        )
        .await
        .expect("generation");
        assert_eq!(generation.estimate, estimate);
        assert!(generation.job_id.is_some());

        let episode_id = episode.id;
        let music = eventually("the generated music", || bench.load(episode_id).edit.music).await;
        assert!(matches!(music.media, MediaRef::Asset { .. }));
        assert_eq!(bench.billed(episode.id, Capability::Music), 1);
        bench.stop().await;
    }

    // ---------------------------------------------------------------------------- cover, renders

    #[tokio::test]
    async fn the_cover_preview_is_a_workspace_relative_png() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);

        let preview = preview_cover(
            &bench.engine,
            bench.series.id,
            episode.id,
            Some(shot(&episode, 1)),
            Some("Le rose".to_owned()),
        )
        .await
        .expect("cover");

        assert!(preview.image_path.ends_with("render/cover-preview.png"));
        assert!(!preview.image_path.starts_with('/'));
        let file = bench.engine.workspace_root().join(&preview.image_path);
        assert!(file.is_file(), "{}", file.display());
        // Free: the episode is unchanged and no service was called.
        assert_eq!(bench.load(episode.id).edit.cover.title, None);
        assert_eq!(provider_requests(&bench).await, 0);
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_preview_and_an_export_make_real_files_and_call_no_service() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);
        let tools = bench.engine.require_ffmpeg().expect("ffmpeg");

        let preview_id = start_preview(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("preview");
        let (preview, publication) = finished(&bench, &preview_id).await.expect("preview done");
        assert!(preview.ends_with("render/preview.mp4"), "{preview}");
        assert_eq!(publication, None);
        let info = probe(&tools, &bench.engine.workspace_root().join(&preview))
            .await
            .expect("probe");
        assert_eq!((info.meta.width, info.meta.height), (Some(540), Some(960)));
        assert_eq!(bench.load(episode.id).stage, EpisodeStage::Assembly);

        let export_id = start_export(&bench.engine, bench.series.id, episode.id, false)
            .await
            .expect("export");
        assert_ne!(export_id, preview_id);
        let (video, publication) = finished(&bench, &export_id).await.expect("export done");
        let folder = Path::new(&video)
            .parent()
            .expect("export folder")
            .to_owned();
        let root = bench.engine.workspace_root();
        for name in ["episode.mp4", "cover.png", "publication.txt"] {
            assert!(root.join(&folder).join(name).is_file(), "{name} is missing");
        }
        assert_eq!(
            publication.as_deref(),
            folder.join("publication.txt").to_str()
        );
        let info = probe(&tools, &root.join(&video)).await.expect("probe");
        assert_eq!(
            (info.meta.width, info.meta.height),
            (Some(1080), Some(1920))
        );
        assert_eq!(bench.load(episode.id).stage, EpisodeStage::Exported);

        // Editing, previewing and exporting never reach a service (FR-035, SC-007).
        assert_eq!(provider_requests(&bench).await, 0);
        assert!(
            bench
                .engine
                .db()
                .entries_for_episode(episode.id)
                .expect("ledger")
                .is_empty()
        );
        bench.stop().await;
    }

    #[tokio::test]
    async fn cancelling_a_render_that_is_not_running_is_not_an_error() {
        require_ffmpeg!();
        let bench = Bench::new().await;

        let unknown = tc_engine::RenderId::new().to_string();
        let running = cancel_render(&bench.engine, &unknown).expect("cancel");
        assert!(!running);

        let refused = cancel_render(&bench.engine, "not-a-render").expect_err("bad id");
        assert_eq!(refused.kind, AppErrorKind::Validation);
        bench.stop().await;
    }

    #[tokio::test]
    async fn an_export_of_a_storyboard_is_refused_before_any_work() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_storyboard(2);

        let error = start_export(&bench.engine, bench.series.id, episode.id, false)
            .await
            .expect_err("no videos");

        assert!(
            matches!(
                error.kind,
                AppErrorKind::StageLocked | AppErrorKind::Validation
            ),
            "{error:?}"
        );
        assert_eq!(provider_requests(&bench).await, 0);
        tokio::time::sleep(Duration::from_millis(10)).await;
        bench.stop().await;
    }

    // ------------------------------------------------------- non-commercial models (T081, FR-041)

    /// Points the active voice take of the shots `at` to the model `provider/model`, as the
    /// voice step records the model that spoke.
    async fn spoken_by(
        bench: &Bench,
        episode: &Episode,
        at: &[usize],
        provider: &str,
        model: &str,
    ) {
        let shots: Vec<ShotId> = at.iter().map(|&index| shot(episode, index)).collect();
        let model = ModelRef::new(ProviderId::new(provider).expect("provider id"), model);
        bench
            .engine
            .with_episode(bench.series.id, episode.id, |_, stored| {
                for id in shots {
                    let shot = stored.shot_mut(id).expect("shot");
                    let active = shot.active.get(TakeKind::Voice).expect("a voice");
                    shot.takes
                        .list_mut(TakeKind::Voice)
                        .expect("voice takes")
                        .iter_mut()
                        .find(|take| take.id == active)
                        .expect("the active take")
                        .model = Some(model.clone());
                }
                Ok(())
            })
            .await
            .expect("episode saved");
    }

    /// How many `exports/<stamp>` folders the episode has.
    fn exports_made(bench: &Bench, episode: &Episode) -> usize {
        let series = SeriesRepo::new(bench.engine.workspace())
            .find(bench.series.id)
            .expect("series");
        let handle = EpisodeRepo::new(bench.engine.workspace())
            .find(&series, episode.id)
            .expect("episode");
        std::fs::read_dir(handle.exports_dir()).map_or(0, Iterator::count)
    }

    #[tokio::test]
    async fn the_models_with_a_non_commercial_licence_are_listed_for_the_confirmation() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 3, false);

        // Nothing to say about an episode without such a model.
        let none = noncommercial_models(&bench.engine, bench.series.id, episode.id).expect("list");
        assert!(none.is_empty(), "{none:?}");

        // Voxtral says the first shot, Ming the second (the third is silent): only Voxtral counts.
        spoken_by(&bench, &episode, &[0], "voix", "voxtral").await;
        spoken_by(&bench, &episode, &[1], "voix", "ming").await;
        let listed =
            noncommercial_models(&bench.engine, bench.series.id, episode.id).expect("list");

        assert_eq!(listed.len(), 1, "{listed:?}");
        let voxtral = &listed[0];
        assert_eq!(voxtral.model, "voix/voxtral");
        assert_eq!(voxtral.license, "CC BY-NC 4.0");
        assert_eq!(voxtral.capability, Capability::Voice);
        assert!(!voxtral.display_name.is_empty());
        assert_eq!(
            voxtral
                .shots
                .iter()
                .map(|used| used.index)
                .collect::<Vec<_>>(),
            [0]
        );
        assert_eq!(voxtral.shots[0].shot_id, shot(&episode, 0));
        // The UI gets camelCase fields it can use as is.
        let json = serde_json::to_value(&listed).expect("json");
        assert_eq!(json[0]["displayName"], voxtral.display_name.as_str());
        assert_eq!(json[0]["shots"][0]["index"], 0);
        // Asking is free and changes nothing.
        assert_eq!(provider_requests(&bench).await, 0);
        assert_eq!(bench.load(episode.id).stage, EpisodeStage::Assembly);

        let unknown = noncommercial_models(&bench.engine, bench.series.id, EpisodeId::new())
            .expect_err("no such episode");
        assert_eq!(unknown.kind, AppErrorKind::NotFound);
        bench.stop().await;
    }

    #[tokio::test]
    async fn an_export_with_a_non_commercial_voice_waits_for_the_confirmation_and_costs_nothing() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);
        spoken_by(&bench, &episode, &[0, 1], "voix", "voxtral").await;

        // Without the confirmation: refused before anything is made, with what to tell the user.
        let refused = start_export(&bench.engine, bench.series.id, episode.id, false)
            .await
            .expect_err("not confirmed");
        assert_eq!(refused.kind, AppErrorKind::Validation);
        assert_eq!(refused.i18n_key, "errors.noncommercialExport");
        assert_eq!(refused.params["uses"][0]["model"], "voix/voxtral");
        assert_eq!(refused.params["uses"][0]["license"], "CC BY-NC 4.0");
        assert_eq!(
            refused.params["uses"][0]["shots"].as_array().map(Vec::len),
            Some(2)
        );
        assert_eq!(exports_made(&bench, &episode), 0, "nothing was written");
        assert_eq!(bench.load(episode.id).stage, EpisodeStage::Assembly);
        assert_eq!(provider_requests(&bench).await, 0);

        // Confirmed: the export goes through, for free.
        let id = start_export(&bench.engine, bench.series.id, episode.id, true)
            .await
            .expect("confirmed export");
        let (video, _) = finished(&bench, &id).await.expect("export done");
        assert!(bench.engine.workspace_root().join(&video).is_file());
        assert_eq!(exports_made(&bench, &episode), 1);
        assert_eq!(bench.load(episode.id).stage, EpisodeStage::Exported);
        assert_eq!(provider_requests(&bench).await, 0);
        assert!(
            bench
                .engine
                .db()
                .entries_for_episode(episode.id)
                .expect("ledger")
                .is_empty()
        );
        bench.stop().await;
    }

    #[tokio::test]
    async fn an_export_without_a_non_commercial_model_needs_no_confirmation() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = assembled(&bench, 2, false);
        spoken_by(&bench, &episode, &[0, 1], "voix", "ming").await;

        let id = start_export(&bench.engine, bench.series.id, episode.id, false)
            .await
            .expect("export");

        finished(&bench, &id).await.expect("export done");
        bench.stop().await;
    }
}
