//! Series, characters, sets, branding and voices commands (US2, contracts/tauri-commands.md
//! « Séries, personnages, décors »).
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic is
//! tested without a window (`cargo test -p toon-creator-app`). Every write returns the whole
//! [`Series`] after the change: the UI replaces its copy.
//!
//! **Files.** An import takes the **absolute path** the native file dialog gave to the UI (a
//! `String`: IPC carries nothing else); the engine copies the file into the series. The assets a
//! [`Series`] lists (`characters/<id>/ref-01.png`...) are relative to the **folder of the
//! series**, which is not derivable from its name (a folder is never renamed): [`series_folder`]
//! gives it, relative to the workspace, ready to be put in front of an asset path to build the URL
//! of the media server.
//!
//! **Patches.** The engine's patches are serde-only types; the shell mirrors them (same JSON,
//! `specta::Type` so that `bindings.ts` types them) and converts with a `From` that lists every
//! field, so that a field added to the engine does not compile until the mirror follows. In a
//! patch an absent field is left alone, and for the nullable ones (`defaultBudgetCap`, `voice`,
//! the audio excerpts) `null` clears the value.
//!
//! **Money.** Browsing the voices is free; listening to one on a sentence is paid by the service:
//! the UI shows [`estimate_voice_preview`] first, then calls [`voice_preview`].

use std::path::Path;

use serde::{Deserialize, Deserializer};
use specta::Type;
use specta_typescript::Number;
use tauri::State;
use tc_domain::{
    AssetPath, AudioClip, CharacterId, IntroPosition, LanguageTag, LogoPosition, ProviderId,
    Series, SeriesId, SetId, UsdMicros, VoiceAssignment, VoiceSettings,
};
use tc_engine::series as engine_series;
use tc_engine::{AppError, Engine};
use tc_store::SeriesRepo;
use tc_store::workspace::SERIES_DIR;

use crate::dto::{SeriesSummaryDto, VoicePageDto, VoicePreviewDto};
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

/// What `series_update` changes: only the fields that are present.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct SeriesPatch {
    /// The new name (1-80 characters).
    pub name: Option<String>,
    /// The new language of the videos.
    pub language: Option<LanguageTag>,
    /// The new visual style, as text (at most 2000 characters).
    pub style_prompt: Option<String>,
    /// The new bible (at most 6000 characters).
    pub bible: Option<String>,
    /// The default spending cap of the episodes of the series: a number sets it, `null` goes back
    /// to the global setting.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<UsdMicros>)]
    pub default_budget_cap: Option<Option<UsdMicros>>,
}

impl From<SeriesPatch> for engine_series::SeriesPatch {
    fn from(patch: SeriesPatch) -> Self {
        let SeriesPatch {
            name,
            language,
            style_prompt,
            bible,
            default_budget_cap,
        } = patch;
        Self {
            name,
            language,
            style_prompt,
            bible,
            default_budget_cap,
        }
    }
}

/// What `character_update` changes: only the fields that are present.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct CharacterPatch {
    /// The new name (1-40 characters, unique in the series whatever the case).
    pub name: Option<String>,
    /// The new description (at most 1000 characters).
    pub description: Option<String>,
    /// A voice of the library (or the settings of the current one) assigns it, `null` removes it.
    /// Designed and cloned voices have their own flows.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<VoiceAssignment>)]
    pub voice: Option<Option<VoiceAssignment>>,
}

impl From<CharacterPatch> for engine_series::CharacterPatch {
    fn from(patch: CharacterPatch) -> Self {
        let CharacterPatch {
            name,
            description,
            voice,
        } = patch;
        Self {
            name,
            description,
            voice,
        }
    }
}

/// What `set_update` changes: only the fields that are present.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct SetPatch {
    /// The new name (1-60 characters, unique in the series whatever the case).
    pub name: Option<String>,
    /// The new description (at most 1000 characters).
    pub description: Option<String>,
}

impl From<SetPatch> for engine_series::SetPatch {
    fn from(patch: SetPatch) -> Self {
        let SetPatch { name, description } = patch;
        Self { name, description }
    }
}

/// Where an imported branding file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum BrandingSlot {
    /// The watermark (an image only).
    Logo,
    /// The media of the intro: an image or a short video (MP4, MOV, WebM).
    Intro,
    /// The media of the end card: an image or a short video (MP4, MOV, WebM).
    EndCard,
    /// An audio file the intro and the end card draw excerpts from.
    Audio,
}

impl From<BrandingSlot> for engine_series::BrandingSlot {
    fn from(slot: BrandingSlot) -> Self {
        match slot {
            BrandingSlot::Logo => Self::Logo,
            BrandingSlot::Intro => Self::Intro,
            BrandingSlot::EndCard => Self::EndCard,
            BrandingSlot::Audio => Self::Audio,
        }
    }
}

/// The settings of the logo: only the fields that are present change.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct LogoPatch {
    /// Corner of the picture (inside the safe zone).
    pub position: Option<LogoPosition>,
    /// 0 to 1.
    #[specta(type = Option<Number>)]
    pub opacity: Option<f32>,
    /// Width, in percent of the width of the picture (over 0, at most 100).
    #[specta(type = Option<Number>)]
    pub width_pct: Option<f32>,
}

impl From<LogoPatch> for engine_series::LogoPatch {
    fn from(patch: LogoPatch) -> Self {
        let LogoPatch {
            position,
            opacity,
            width_pct,
        } = patch;
        Self {
            position,
            opacity,
            width_pct,
        }
    }
}

/// The settings of the intro: only the fields that are present change.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct IntroPatch {
    /// An excerpt of an imported audio file sets the sound, `null` removes it. The intro then lasts
    /// as long as the excerpt (without one: the length of its video, or 3 s for an image) unless
    /// `durationS` is given too.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<AudioClip>)]
    pub audio: Option<Option<AudioClip>>,
    /// How long the intro lasts, in seconds.
    #[specta(type = Option<Number>)]
    pub duration_s: Option<f32>,
    /// Where the intro goes in the episode.
    pub position: Option<IntroPosition>,
}

impl From<IntroPatch> for engine_series::IntroPatch {
    fn from(patch: IntroPatch) -> Self {
        let IntroPatch {
            audio,
            duration_s,
            position,
        } = patch;
        Self {
            audio,
            duration_s,
            position,
        }
    }
}

/// The settings of the end card: only the fields that are present change.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct EndCardPatch {
    /// An excerpt of an imported audio file sets the sound, `null` removes it. The card then lasts
    /// as long as the excerpt (without one: the length of its video, or 2 s for an image) unless
    /// `durationS` is given too.
    #[serde(deserialize_with = "double_option")]
    #[specta(type = Option<AudioClip>)]
    pub audio: Option<Option<AudioClip>>,
    /// How long the card lasts, in seconds.
    #[specta(type = Option<Number>)]
    pub duration_s: Option<f32>,
}

impl From<EndCardPatch> for engine_series::EndCardPatch {
    fn from(patch: EndCardPatch) -> Self {
        let EndCardPatch { audio, duration_s } = patch;
        Self { audio, duration_s }
    }
}

/// What `branding_update` changes. The settings of a slot need its media (image or video) imported
/// first.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct BrandingPatch {
    /// Settings of the logo.
    pub logo: Option<LogoPatch>,
    /// Settings of the intro.
    pub intro: Option<IntroPatch>,
    /// Settings of the end card.
    pub end_card: Option<EndCardPatch>,
    /// Slots to empty (their image or video file is deleted). The audio files go with
    /// `removeAudioFiles`.
    pub clear: Vec<BrandingSlot>,
    /// Audio files to delete (refused while the intro or the end card draws from them).
    pub remove_audio_files: Vec<AssetPath>,
}

impl From<BrandingPatch> for engine_series::BrandingPatch {
    fn from(patch: BrandingPatch) -> Self {
        let BrandingPatch {
            logo,
            intro,
            end_card,
            clear,
            remove_audio_files,
        } = patch;
        Self {
            logo: logo.map(Into::into),
            intro: intro.map(Into::into),
            end_card: end_card.map(Into::into),
            clear: clear.into_iter().map(Into::into).collect(),
            remove_audio_files,
        }
    }
}

/// Seconds, for the commands that take or answer with a duration. In TypeScript it is a plain
/// `number` (a bare `f32` argument would be typed `number | null`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct Seconds(#[specta(type = Number)] pub f32);

// ------------------------------------------------------------------------------------- series

/// The series of the workspace, sorted by name, with their number of episodes.
#[tauri::command]
#[specta::specta]
pub async fn series_list(shell: State<'_, Shell>) -> Result<Vec<SeriesSummaryDto>, CommandError> {
    let engine = shell.engine()?;
    Ok(list_series(&engine).await?)
}

/// Creates a series (name, language of the videos, and optionally the visual style and the bible)
/// and returns it. Every rule that is broken is listed in `params.violations`.
#[tauri::command]
#[specta::specta]
pub async fn series_create(
    shell: State<'_, Shell>,
    name: String,
    language: LanguageTag,
    style_prompt: Option<String>,
    bible: Option<String>,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(create_series(&engine, name, language, style_prompt, bible).await?)
}

/// One series.
#[tauri::command]
#[specta::specta]
pub async fn series_get(
    shell: State<'_, Shell>,
    series_id: SeriesId,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(get_series(&engine, series_id).await?)
}

/// Changes the name, the language, the style, the bible or the default spending cap of a series.
#[tauri::command]
#[specta::specta]
pub async fn series_update(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    patch: SeriesPatch,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(update_series(&engine, series_id, patch).await?)
}

/// The folder of a series, relative to the workspace (`series/<slug>-<id8>`). Put it in front of
/// an asset path of the series to get the path the media server serves.
#[tauri::command]
#[specta::specta]
pub async fn series_folder(
    shell: State<'_, Shell>,
    series_id: SeriesId,
) -> Result<String, CommandError> {
    let engine = shell.engine()?;
    Ok(get_series_folder(&engine, series_id).await?)
}

/// Copies an image into the style images of the series (at most 6).
#[tauri::command]
#[specta::specta]
pub async fn series_import_style_image(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    path: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(import_style_image(&engine, series_id, &path).await?)
}

/// Removes a style image (and its file).
#[tauri::command]
#[specta::specta]
pub async fn series_remove_style_image(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    image: AssetPath,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(remove_style_image(&engine, series_id, &image).await?)
}

/// The logic of [`series_list`].
///
/// # Errors
///
/// See [`Engine::series_list`].
pub async fn list_series(engine: &Engine) -> Result<Vec<SeriesSummaryDto>, AppError> {
    let listed = engine.series_list().await?;
    Ok(listed.into_iter().map(Into::into).collect())
}

/// The logic of [`series_create`].
///
/// # Errors
///
/// See [`Engine::series_create`].
pub async fn create_series(
    engine: &Engine,
    name: String,
    language: LanguageTag,
    style_prompt: Option<String>,
    bible: Option<String>,
) -> Result<Series, AppError> {
    engine
        .series_create(engine_series::NewSeries {
            name,
            language,
            style_prompt,
            bible,
        })
        .await
}

/// The logic of [`series_get`].
///
/// # Errors
///
/// See [`Engine::series_get`].
pub async fn get_series(engine: &Engine, series_id: SeriesId) -> Result<Series, AppError> {
    engine.series_get(series_id).await
}

/// The logic of [`series_update`].
///
/// # Errors
///
/// See [`Engine::series_update`].
pub async fn update_series(
    engine: &Engine,
    series_id: SeriesId,
    patch: SeriesPatch,
) -> Result<Series, AppError> {
    engine.series_update(series_id, patch.into()).await
}

/// The logic of [`series_folder`].
///
/// # Errors
///
/// `NotFound` when there is no such series.
pub async fn get_series_folder(engine: &Engine, series_id: SeriesId) -> Result<String, AppError> {
    let handle = SeriesRepo::new(engine.workspace()).find(series_id)?;
    Ok(format!("{SERIES_DIR}/{}", handle.folder))
}

/// The logic of [`series_import_style_image`].
///
/// # Errors
///
/// See [`Engine::series_import_style_image`].
pub async fn import_style_image(
    engine: &Engine,
    series_id: SeriesId,
    path: &str,
) -> Result<Series, AppError> {
    engine
        .series_import_style_image(series_id, Path::new(path))
        .await
}

/// The logic of [`series_remove_style_image`]: forgets the image, then deletes its file (the
/// document is saved first, so a file that cannot be deleted is only a stray file).
///
/// # Errors
///
/// `NotFound` when the series, or the image in its style, does not exist.
pub async fn remove_style_image(
    engine: &Engine,
    series_id: SeriesId,
    image: &AssetPath,
) -> Result<Series, AppError> {
    let file = engine
        .with_series(series_id, |series, handle| {
            let position = series
                .style
                .images
                .iter()
                .position(|stored| stored == image)
                .ok_or_else(|| AppError::not_found(format!("image {image}")))?;
            series.style.images.remove(position);
            Ok(handle.dir.join(image.as_path()))
        })
        .await?;
    if let Err(error) = std::fs::remove_file(&file)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(file = %file.display(), %error, "could not delete a style image that is no longer used");
    }
    // Read back what was saved (the save stamps `updatedAt`).
    engine.series_get(series_id).await
}

// ---------------------------------------------------------------------------------- characters

/// Adds a character (without images or voice yet) and returns the series.
#[tauri::command]
#[specta::specta]
pub async fn character_create(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    name: String,
    description: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(create_character(&engine, series_id, name, description).await?)
}

/// Changes the name, the description or the voice of a character.
#[tauri::command]
#[specta::specta]
pub async fn character_update(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    character_id: CharacterId,
    patch: CharacterPatch,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(update_character(&engine, series_id, character_id, patch).await?)
}

/// Copies an image into the reference images of a character (1 to 8 images, PNG, JPEG or WebP,
/// 256 px or more, 20 MiB at most). A refused file leaves nothing behind.
#[tauri::command]
#[specta::specta]
pub async fn character_import_image(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    character_id: CharacterId,
    path: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(import_character_image(&engine, series_id, character_id, &path).await?)
}

/// Removes a reference image of a character (and its file).
#[tauri::command]
#[specta::specta]
pub async fn character_remove_image(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    character_id: CharacterId,
    image: AssetPath,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(remove_character_image(&engine, series_id, character_id, &image).await?)
}

/// Deletes a character, its images and its voice samples. Refused with a `Conflict`
/// (`errors.characterInUse`, the episodes in `params.episodes`) while an episode that is not
/// exported uses it.
#[tauri::command]
#[specta::specta]
pub async fn character_delete(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    character_id: CharacterId,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(delete_character(&engine, series_id, character_id).await?)
}

/// The logic of [`character_create`].
///
/// # Errors
///
/// See [`Engine::character_create`].
pub async fn create_character(
    engine: &Engine,
    series_id: SeriesId,
    name: String,
    description: String,
) -> Result<Series, AppError> {
    engine.character_create(series_id, name, description).await
}

/// The logic of [`character_update`].
///
/// # Errors
///
/// See [`Engine::character_update`].
pub async fn update_character(
    engine: &Engine,
    series_id: SeriesId,
    character_id: CharacterId,
    patch: CharacterPatch,
) -> Result<Series, AppError> {
    engine
        .character_update(series_id, character_id, patch.into())
        .await
}

/// The logic of [`character_import_image`].
///
/// # Errors
///
/// See [`Engine::character_import_image`].
pub async fn import_character_image(
    engine: &Engine,
    series_id: SeriesId,
    character_id: CharacterId,
    path: &str,
) -> Result<Series, AppError> {
    engine
        .character_import_image(series_id, character_id, Path::new(path))
        .await
}

/// The logic of [`character_remove_image`].
///
/// # Errors
///
/// See [`Engine::character_remove_image`].
pub async fn remove_character_image(
    engine: &Engine,
    series_id: SeriesId,
    character_id: CharacterId,
    image: &AssetPath,
) -> Result<Series, AppError> {
    engine
        .character_remove_image(series_id, character_id, image)
        .await
}

/// The logic of [`character_delete`].
///
/// # Errors
///
/// See [`Engine::character_delete`].
pub async fn delete_character(
    engine: &Engine,
    series_id: SeriesId,
    character_id: CharacterId,
) -> Result<Series, AppError> {
    engine.character_delete(series_id, character_id).await
}

// --------------------------------------------------------------------------------------- sets

/// Adds a set (decor) without images yet and returns the series.
#[tauri::command]
#[specta::specta]
pub async fn set_create(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    name: String,
    description: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(create_set(&engine, series_id, name, description).await?)
}

/// Changes the name or the description of a set.
#[tauri::command]
#[specta::specta]
pub async fn set_update(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    set_id: SetId,
    patch: SetPatch,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(update_set(&engine, series_id, set_id, patch).await?)
}

/// Copies an image into the reference images of a set (1 to 6 images, same rules as a character).
#[tauri::command]
#[specta::specta]
pub async fn set_import_image(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    set_id: SetId,
    path: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(import_set_image(&engine, series_id, set_id, &path).await?)
}

/// Removes a reference image of a set (and its file).
#[tauri::command]
#[specta::specta]
pub async fn set_remove_image(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    set_id: SetId,
    image: AssetPath,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(remove_set_image(&engine, series_id, set_id, &image).await?)
}

/// Deletes a set and its images. Refused with a `Conflict` (`errors.setInUse`, the episodes in
/// `params.episodes`) while a shot of an episode that is not exported is set in it.
#[tauri::command]
#[specta::specta]
pub async fn set_delete(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    set_id: SetId,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(delete_set(&engine, series_id, set_id).await?)
}

/// The logic of [`set_create`].
///
/// # Errors
///
/// See [`Engine::set_create`].
pub async fn create_set(
    engine: &Engine,
    series_id: SeriesId,
    name: String,
    description: String,
) -> Result<Series, AppError> {
    engine.set_create(series_id, name, description).await
}

/// The logic of [`set_update`].
///
/// # Errors
///
/// See [`Engine::set_update`].
pub async fn update_set(
    engine: &Engine,
    series_id: SeriesId,
    set_id: SetId,
    patch: SetPatch,
) -> Result<Series, AppError> {
    engine.set_update(series_id, set_id, patch.into()).await
}

/// The logic of [`set_import_image`].
///
/// # Errors
///
/// See [`Engine::set_import_image`].
pub async fn import_set_image(
    engine: &Engine,
    series_id: SeriesId,
    set_id: SetId,
    path: &str,
) -> Result<Series, AppError> {
    engine
        .set_import_image(series_id, set_id, Path::new(path))
        .await
}

/// The logic of [`set_remove_image`].
///
/// # Errors
///
/// See [`Engine::set_remove_image`].
pub async fn remove_set_image(
    engine: &Engine,
    series_id: SeriesId,
    set_id: SetId,
    image: &AssetPath,
) -> Result<Series, AppError> {
    engine.set_remove_image(series_id, set_id, image).await
}

/// The logic of [`set_delete`].
///
/// # Errors
///
/// See [`Engine::set_delete`].
pub async fn delete_set(
    engine: &Engine,
    series_id: SeriesId,
    set_id: SetId,
) -> Result<Series, AppError> {
    engine.set_delete(series_id, set_id).await
}

// ----------------------------------------------------------------------------------- branding

/// Copies a file into the branding of the series: the image of the logo, the image or short video
/// (MP4, MOV, WebM) of the intro or of the end card (it replaces the previous media and keeps its
/// settings; a video with no audio excerpt gives its own length as the duration of the segment),
/// or an audio file the intro and the end card draw excerpts from.
#[tauri::command]
#[specta::specta]
pub async fn branding_import(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    slot: BrandingSlot,
    path: String,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(import_branding(&engine, series_id, slot, &path).await?)
}

/// Changes the settings of the logo, the intro and the end card, and removes what is not wanted any
/// more. Every excerpt is checked against the real duration of its audio file; all the violations
/// of the request are reported together (`params.violations`, with the path of each field).
#[tauri::command]
#[specta::specta]
pub async fn branding_update(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    patch: BrandingPatch,
) -> Result<Series, CommandError> {
    let engine = shell.engine()?;
    Ok(update_branding(&engine, series_id, patch).await?)
}

/// The real duration, in seconds, of an audio file of the branding of the series.
#[tauri::command]
#[specta::specta]
pub async fn branding_audio_duration(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    file: AssetPath,
) -> Result<Seconds, CommandError> {
    let engine = shell.engine()?;
    Ok(Seconds(
        get_branding_audio_duration(&engine, series_id, &file).await?,
    ))
}

/// The logic of [`branding_import`].
///
/// # Errors
///
/// See [`Engine::branding_import`].
pub async fn import_branding(
    engine: &Engine,
    series_id: SeriesId,
    slot: BrandingSlot,
    path: &str,
) -> Result<Series, AppError> {
    engine
        .branding_import(series_id, slot.into(), Path::new(path))
        .await
}

/// The logic of [`branding_update`].
///
/// # Errors
///
/// See [`Engine::branding_update`].
pub async fn update_branding(
    engine: &Engine,
    series_id: SeriesId,
    patch: BrandingPatch,
) -> Result<Series, AppError> {
    engine.branding_update(series_id, patch.into()).await
}

/// The logic of [`branding_audio_duration`].
///
/// # Errors
///
/// See [`Engine::branding_audio_duration_s`].
pub async fn get_branding_audio_duration(
    engine: &Engine,
    series_id: SeriesId,
    file: &AssetPath,
) -> Result<f32, AppError> {
    engine.branding_audio_duration_s(series_id, file).await
}

// -------------------------------------------------------------------------------------- voices

/// One page of the voice library of a service (free). `cursor` is the `nextCursor` of the previous
/// page.
#[tauri::command]
#[specta::specta]
pub async fn voices_list(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    search: Option<String>,
    cursor: Option<String>,
) -> Result<VoicePageDto, CommandError> {
    let engine = shell.engine()?;
    Ok(list_voices(&engine, &provider_id, search, cursor).await?)
}

/// What listening to a voice on `text` would cost (free to ask). Show it before `voice_preview`.
#[tauri::command]
#[specta::specta]
pub async fn estimate_voice_preview(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    text: String,
) -> Result<UsdMicros, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_preview(&engine, &provider_id, &text).await?)
}

/// `text` spoken by a voice, saved under `previews/` (paid by the service unless the same preview
/// was already made: then it is free and `cached` is true).
#[tauri::command]
#[specta::specta]
pub async fn voice_preview(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    voice_id: String,
    text: String,
    settings: VoiceSettings,
) -> Result<VoicePreviewDto, CommandError> {
    let engine = shell.engine()?;
    Ok(preview_voice(&engine, &provider_id, &voice_id, &text, settings).await?)
}

/// The logic of [`voices_list`].
///
/// # Errors
///
/// See [`Engine::voices_list`].
pub async fn list_voices(
    engine: &Engine,
    provider: &ProviderId,
    search: Option<String>,
    cursor: Option<String>,
) -> Result<VoicePageDto, AppError> {
    engine
        .voices_list(provider, search, cursor)
        .await
        .map(Into::into)
}

/// The logic of [`estimate_voice_preview`].
///
/// # Errors
///
/// See [`Engine::estimate_voice_preview`].
pub async fn estimate_preview(
    engine: &Engine,
    provider: &ProviderId,
    text: &str,
) -> Result<UsdMicros, AppError> {
    engine.estimate_voice_preview(provider, text).await
}

/// The logic of [`voice_preview`].
///
/// # Errors
///
/// See [`Engine::voice_preview`].
pub async fn preview_voice(
    engine: &Engine,
    provider: &ProviderId,
    voice_id: &str,
    text: &str,
    settings: VoiceSettings,
) -> Result<VoicePreviewDto, AppError> {
    engine
        .voice_preview(provider, voice_id, text, settings)
        .await
        .map(Into::into)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use secrecy::SecretString;
    use serde_json::{Value, json};
    use tc_domain::{
        AssetPath, AudioClip, Episode, LanguageTag, LogoPosition, ProviderId, Series, UsdMicros,
        VoiceAssignment, VoiceSettings,
    };
    use tc_engine::{AppError, AppErrorKind, Engine, EngineConfig, NullSink};
    use tc_secrets::{MemoryStore, SecretStore as _};
    use tc_store::{EpisodeRepo, SeriesRepo};
    use tc_testkit::audit::{secrets_audit, test_keys};
    use tc_testkit::media::{AudioFormat, make_audio, make_video, sample_character_images};
    use tc_testkit::mock::{MockProvider, MockProviders};
    use tc_testkit::require_ffmpeg;

    use super::*;

    fn eleven() -> ProviderId {
        ProviderId::new("elevenlabs").expect("provider id")
    }

    /// An engine over a temporary workspace, the mock providers and an in-memory keychain, and a
    /// folder with the files the user imports.
    struct Env {
        engine: Arc<Engine>,
        mocks: MockProviders,
        secrets: Arc<MemoryStore>,
        tmp: tempfile::TempDir,
        /// The sample pictures of the test kit, copied (sorted by name).
        photos: Vec<String>,
    }

    async fn open_engine(
        workspace: PathBuf,
        secrets: &Arc<MemoryStore>,
        mocks: &MockProviders,
    ) -> Arc<Engine> {
        Engine::open(EngineConfig {
            workspace_dir: workspace,
            secret_store: secrets.clone(),
            registry: mocks.registry(),
            event_sink: Arc::new(NullSink),
            catalog_override: None,
        })
        .await
        .expect("engine")
    }

    impl Env {
        async fn new() -> Self {
            let tmp = tempfile::tempdir().expect("temp dir");
            let mocks = MockProviders::start().await;
            let secrets = Arc::new(MemoryStore::new());
            let engine = open_engine(tmp.path().join("workspace"), &secrets, &mocks).await;
            let imports = tmp.path().join("imports");
            std::fs::create_dir_all(&imports).expect("imports");
            let photos = sample_character_images()
                .iter()
                .map(|source| {
                    let copy = imports.join(source.file_name().expect("name"));
                    std::fs::copy(source, &copy).expect("copy");
                    copy.to_string_lossy().into_owned()
                })
                .collect();
            Self {
                engine,
                mocks,
                secrets,
                tmp,
                photos,
            }
        }

        fn imports(&self) -> PathBuf {
            self.tmp.path().join("imports")
        }

        fn workspace(&self) -> PathBuf {
            self.tmp.path().join("workspace")
        }

        /// "Restarts the application": a new engine on the same workspace.
        async fn restart(mut self) -> Self {
            let workspace = self.workspace();
            drop(self.engine);
            self.engine = open_engine(workspace, &self.secrets, &self.mocks).await;
            self
        }

        async fn connect_elevenlabs(&self) {
            self.secrets
                .set(
                    "elevenlabs",
                    SecretString::from(test_keys().elevenlabs.to_owned()),
                )
                .await
                .expect("store the key");
        }

        /// A series with a name and the default language.
        async fn series(&self, name: &str) -> Series {
            create_series(
                &self.engine,
                name.to_owned(),
                LanguageTag::default(),
                None,
                None,
            )
            .await
            .expect("series")
        }

        /// The absolute path of an asset of `series` (a `series.json`-relative path).
        async fn asset_file(&self, series: &Series, asset: &AssetPath) -> PathBuf {
            let folder = get_series_folder(&self.engine, series.id)
                .await
                .expect("folder");
            self.workspace().join(folder).join(asset.as_path())
        }
    }

    fn violations(error: &AppError) -> Vec<(String, String)> {
        error.params["violations"]
            .as_array()
            .unwrap_or_else(|| panic!("no violations in {error:?}"))
            .iter()
            .map(|v| {
                (
                    v["path"].as_str().expect("path").to_owned(),
                    v["code"].as_str().expect("code").to_owned(),
                )
            })
            .collect()
    }

    fn assert_violation(error: &AppError, path: &str, code: &str) {
        assert_eq!(error.kind, AppErrorKind::Validation, "{error:?}");
        assert!(
            violations(error).contains(&(path.to_owned(), code.to_owned())),
            "expected {path}: {code} in {:?}",
            violations(error)
        );
    }

    fn wire<T: serde::Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("json")
    }

    // -------------------------------------------------------------------------------- series

    #[tokio::test]
    async fn a_series_is_created_listed_updated_and_survives_a_restart() {
        let env = Env::new().await;
        assert!(list_series(&env.engine).await.expect("list").is_empty());

        let created = create_series(
            &env.engine,
            "Mr Lonely Comedy".to_owned(),
            LanguageTag::new("en-US").expect("tag"),
            Some("Flat 2D cartoon.".to_owned()),
            Some("Mr Lonely is bored.".to_owned()),
        )
        .await
        .expect("created");
        assert_eq!(created.name, "Mr Lonely Comedy");
        assert_eq!(created.language.as_str(), "en-US");
        assert_eq!(created.style.prompt, "Flat 2D cartoon.");
        assert_eq!(created.bible, "Mr Lonely is bored.");

        let listed = list_series(&env.engine).await.expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);
        assert_eq!(listed[0].name, "Mr Lonely Comedy");
        assert_eq!(listed[0].episode_count, 0);

        let updated = update_series(
            &env.engine,
            created.id,
            SeriesPatch {
                name: Some("Mr Lonely Show".to_owned()),
                bible: Some("New bible.".to_owned()),
                default_budget_cap: Some(Some(UsdMicros::from_dollars(10))),
                ..SeriesPatch::default()
            },
        )
        .await
        .expect("updated");
        assert_eq!(updated.name, "Mr Lonely Show");
        assert_eq!(updated.bible, "New bible.");
        assert_eq!(
            updated.style.prompt, "Flat 2D cartoon.",
            "absent = unchanged"
        );
        assert_eq!(
            updated.default_budget_cap,
            Some(UsdMicros::from_dollars(10))
        );

        // `null` goes back to the global setting.
        let cleared = update_series(
            &env.engine,
            created.id,
            SeriesPatch {
                default_budget_cap: Some(None),
                ..SeriesPatch::default()
            },
        )
        .await
        .expect("cleared");
        assert_eq!(cleared.default_budget_cap, None);

        let env = env.restart().await;
        assert_eq!(
            get_series(&env.engine, created.id).await.expect("get"),
            cleared,
            "closed and reopened: the series is there"
        );
    }

    #[tokio::test]
    async fn a_series_without_a_name_is_refused_with_its_violation() {
        let env = Env::new().await;

        let error = create_series(
            &env.engine,
            "   ".to_owned(),
            LanguageTag::default(),
            None,
            None,
        )
        .await
        .expect_err("refused");

        assert_violation(&error, "name", "name.empty");
        assert!(list_series(&env.engine).await.expect("list").is_empty());

        let unknown = get_series(&env.engine, tc_domain::SeriesId::new())
            .await
            .expect_err("unknown series");
        assert_eq!(unknown.kind, AppErrorKind::NotFound);
    }

    #[tokio::test]
    async fn the_series_folder_is_where_the_assets_are_served_from() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;
        let series = create_character(&env.engine, series.id, "Mr Lonely".into(), String::new())
            .await
            .expect("character");
        let hero = series.characters[0].id;

        let series = import_character_image(&env.engine, series.id, hero, &env.photos[0])
            .await
            .expect("imported");

        let folder = get_series_folder(&env.engine, series.id)
            .await
            .expect("folder");
        assert!(
            folder.starts_with("series/"),
            "relative to the workspace: {folder}"
        );
        assert!(!folder.starts_with('/'));
        let image = &series.characters[0].reference_images[0];
        assert!(
            env.workspace()
                .join(&folder)
                .join(image.as_path())
                .is_file(),
            "{folder}/{image} is the copied image"
        );

        // A rename never moves the folder: the answer is what is on disk, not a slug of the name.
        update_series(
            &env.engine,
            series.id,
            SeriesPatch {
                name: Some("Another name".to_owned()),
                ..SeriesPatch::default()
            },
        )
        .await
        .expect("renamed");
        assert_eq!(
            get_series_folder(&env.engine, series.id)
                .await
                .expect("folder"),
            folder
        );
        let unknown = get_series_folder(&env.engine, tc_domain::SeriesId::new())
            .await
            .expect_err("unknown");
        assert_eq!(unknown.kind, AppErrorKind::NotFound);
    }

    #[tokio::test]
    async fn style_images_are_imported_and_removed() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;

        let series = import_style_image(&env.engine, series.id, &env.photos[0])
            .await
            .expect("imported");
        let series = import_style_image(&env.engine, series.id, &env.photos[1])
            .await
            .expect("imported");
        assert_eq!(series.style.images.len(), 2);
        let first = series.style.images[0].clone();
        let file = env.asset_file(&series, &first).await;
        assert!(file.is_file());

        let series = remove_style_image(&env.engine, series.id, &first)
            .await
            .expect("removed");

        assert_eq!(series.style.images.len(), 1);
        assert!(!series.style.images.contains(&first));
        assert!(!file.exists(), "the file is deleted with its reference");
        assert_eq!(
            get_series(&env.engine, series.id).await.expect("get"),
            series,
            "saved"
        );

        let error = remove_style_image(&env.engine, series.id, &first)
            .await
            .expect_err("already gone");
        assert_eq!(error.kind, AppErrorKind::NotFound);
    }

    // ----------------------------------------------------------------------------- characters

    #[tokio::test]
    async fn a_character_gets_images_a_voice_and_is_deleted() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;

        let series = create_character(
            &env.engine,
            series.id,
            "Mr Lonely".to_owned(),
            "Blasé.".to_owned(),
        )
        .await
        .expect("created");
        let hero = series.characters[0].id;
        assert_eq!(series.characters[0].name, "Mr Lonely");

        // Images are copied into the series (US2 scenario 1).
        let series = import_character_image(&env.engine, series.id, hero, &env.photos[0])
            .await
            .expect("first image");
        let series = import_character_image(&env.engine, series.id, hero, &env.photos[1])
            .await
            .expect("second image");
        let images = series.characters[0].reference_images.clone();
        assert_eq!(images.len(), 2);
        for image in &images {
            assert!(env.asset_file(&series, image).await.is_file());
        }

        let series = remove_character_image(&env.engine, series.id, hero, &images[0])
            .await
            .expect("removed");
        assert_eq!(series.characters[0].reference_images, [images[1].clone()]);
        assert!(!env.asset_file(&series, &images[0]).await.exists());

        // Name, description and voice (US2 scenario 2).
        let voice = VoiceAssignment::library(eleven(), "21m00Tcm4TlvDq8ikWAM", "Rachel");
        let series = update_character(
            &env.engine,
            series.id,
            hero,
            CharacterPatch {
                name: Some("Mr Lonely 2".to_owned()),
                description: Some("Plus blasé.".to_owned()),
                voice: Some(Some(voice.clone())),
            },
        )
        .await
        .expect("updated");
        assert_eq!(series.characters[0].name, "Mr Lonely 2");
        assert_eq!(series.characters[0].description, "Plus blasé.");
        assert_eq!(series.characters[0].voice, Some(voice.clone()));

        // Absent leaves the voice alone; `null` removes it.
        let series = update_character(
            &env.engine,
            series.id,
            hero,
            CharacterPatch {
                description: Some("Encore plus blasé.".to_owned()),
                ..CharacterPatch::default()
            },
        )
        .await
        .expect("updated");
        assert_eq!(series.characters[0].voice, Some(voice));
        let series = update_character(
            &env.engine,
            series.id,
            hero,
            CharacterPatch {
                voice: Some(None),
                ..CharacterPatch::default()
            },
        )
        .await
        .expect("voice removed");
        assert_eq!(series.characters[0].voice, None);

        let series = delete_character(&env.engine, series.id, hero)
            .await
            .expect("deleted");
        assert!(series.characters.is_empty());
    }

    #[tokio::test]
    async fn a_file_that_is_not_an_image_is_refused_and_nothing_is_corrupted() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;
        let series = create_character(&env.engine, series.id, "Mr Lonely".into(), String::new())
            .await
            .expect("character");
        let hero = series.characters[0].id;
        let fake = env.imports().join("not-an-image.png");
        std::fs::write(&fake, "just text, not a PNG").expect("write");

        let error = import_character_image(&env.engine, series.id, hero, &fake.to_string_lossy())
            .await
            .expect_err("refused");

        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(error.i18n_key, "errors.unsupportedMedia");
        assert_eq!(
            get_series(&env.engine, series.id).await.expect("get"),
            series,
            "nothing changed"
        );

        let missing = import_character_image(&env.engine, series.id, hero, "/no/such/file.png")
            .await
            .expect_err("missing");
        assert_eq!(missing.kind, AppErrorKind::NotFound);
    }

    #[tokio::test]
    async fn a_character_of_an_unexported_episode_cannot_be_deleted() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;
        let series = create_character(&env.engine, series.id, "Mr Lonely".into(), String::new())
            .await
            .expect("character");
        let hero = series.characters[0].id;
        let handle = SeriesRepo::new(env.engine.workspace())
            .find(series.id)
            .expect("series folder");
        let episode = Episode::new(
            series.id,
            "Le téléphone rose",
            "Une idée.",
            vec![hero],
            UsdMicros::from_dollars(25),
        );
        EpisodeRepo::new(env.engine.workspace())
            .create(&handle, &episode)
            .expect("episode");

        let error = delete_character(&env.engine, series.id, hero)
            .await
            .expect_err("in use");

        assert_eq!(error.kind, AppErrorKind::Conflict);
        assert_eq!(error.i18n_key, "errors.characterInUse");
        assert_eq!(error.params["episodes"], json!(["Le téléphone rose"]));
        assert_eq!(
            get_series(&env.engine, series.id)
                .await
                .expect("get")
                .characters
                .len(),
            1
        );
    }

    // ------------------------------------------------------------------------------------ sets

    #[tokio::test]
    async fn a_set_gets_images_and_is_renamed_and_deleted() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;

        let series = create_set(
            &env.engine,
            series.id,
            "Salon au rideau jaune".to_owned(),
            "Un salon années 70.".to_owned(),
        )
        .await
        .expect("created");
        let salon = series.sets[0].id;
        let series = import_set_image(&env.engine, series.id, salon, &env.photos[2])
            .await
            .expect("imported");
        let image = series.sets[0].reference_images[0].clone();
        assert!(env.asset_file(&series, &image).await.is_file());

        let series = update_set(
            &env.engine,
            series.id,
            salon,
            SetPatch {
                name: Some("Salon".to_owned()),
                description: None,
            },
        )
        .await
        .expect("updated");
        assert_eq!(series.sets[0].name, "Salon");
        assert_eq!(series.sets[0].description, "Un salon années 70.");

        let series = remove_set_image(&env.engine, series.id, salon, &image)
            .await
            .expect("removed");
        assert!(series.sets[0].reference_images.is_empty());

        let series = delete_set(&env.engine, series.id, salon)
            .await
            .expect("deleted");
        assert!(series.sets.is_empty());

        let error = create_set(&env.engine, series.id, String::new(), String::new())
            .await
            .expect_err("a set needs a name");
        assert_violation(&error, "sets[0].name", "name.empty");
    }

    // -------------------------------------------------------------------------------- branding

    /// A series with a logo-less branding and `jingle` (10 s) imported as an audio file.
    async fn series_with_jingle(env: &Env) -> (Series, AssetPath) {
        let series = env.series("Mr Lonely Comedy").await;
        let jingle = make_audio(&env.imports(), "jingle", 10.0, AudioFormat::Mp3);
        let series = import_branding(
            &env.engine,
            series.id,
            BrandingSlot::Audio,
            &jingle.to_string_lossy(),
        )
        .await
        .expect("audio imported");
        let file = series.branding.as_ref().expect("branding").audio_files[0].clone();
        (series, file)
    }

    #[tokio::test]
    async fn the_branding_takes_a_logo_settings_an_intro_and_an_end_card() {
        require_ffmpeg!();
        let env = Env::new().await;
        let (series, jingle) = series_with_jingle(&env).await;

        let series = import_branding(&env.engine, series.id, BrandingSlot::Logo, &env.photos[0])
            .await
            .expect("logo");
        let series = import_branding(&env.engine, series.id, BrandingSlot::Intro, &env.photos[1])
            .await
            .expect("intro image");
        let series = import_branding(
            &env.engine,
            series.id,
            BrandingSlot::EndCard,
            &env.photos[2],
        )
        .await
        .expect("end card image");
        let branding = series.branding.clone().expect("branding");
        assert_eq!(
            branding.logo.as_ref().expect("logo").position,
            LogoPosition::TopLeft
        );
        assert!(
            env.asset_file(&series, &branding.intro.expect("intro").media)
                .await
                .is_file()
        );

        // The duration of an imported audio file, from ffprobe: the picker needs it.
        let duration = get_branding_audio_duration(&env.engine, series.id, &jingle)
            .await
            .expect("duration");
        assert!((duration - 10.0).abs() < 0.3, "about 10 s, got {duration}");

        let series = update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({
                "logo": { "position": "BottomRight", "opacity": 0.5, "widthPct": 20 },
                "intro": {
                    "audio": { "file": jingle.as_str(), "inS": 1.0, "outS": 4.0 },
                    "position": "Start"
                },
                "endCard": { "audio": { "file": jingle.as_str(), "inS": 0.0, "outS": 2.5 } }
            }))
            .expect("a patch as the UI sends it"),
        )
        .await
        .expect("updated");
        let branding = series.branding.clone().expect("branding");
        let logo = branding.logo.expect("logo");
        assert_eq!(logo.position, LogoPosition::BottomRight);
        assert!((logo.opacity - 0.5).abs() < f32::EPSILON);
        assert!((logo.width_pct - 20.0).abs() < f32::EPSILON);
        let intro = branding.intro.expect("intro");
        assert_eq!(intro.position, tc_domain::IntroPosition::Start);
        assert_eq!(intro.audio, Some(AudioClip::new(jingle.clone(), 1.0, 4.0)));
        assert!(
            (intro.duration_s - 3.0).abs() < 0.01,
            "the clip gives the duration"
        );
        assert_eq!(
            branding.end_card.expect("card").audio,
            Some(AudioClip::new(jingle.clone(), 0.0, 2.5))
        );

        // `null` detaches the excerpt, then the audio file can be removed.
        let series = update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({
                "intro": { "audio": null },
                "endCard": { "audio": null },
                "removeAudioFiles": [jingle.as_str()],
                "clear": ["logo"]
            }))
            .expect("patch"),
        )
        .await
        .expect("cleared");
        let branding = series.branding.expect("branding");
        assert!(branding.logo.is_none(), "the logo slot is emptied");
        assert!(branding.audio_files.is_empty());
        assert!(branding.intro.expect("intro").audio.is_none());
    }

    #[tokio::test]
    async fn an_excerpt_past_the_end_of_its_file_is_refused_where_it_is() {
        require_ffmpeg!();
        let env = Env::new().await;
        let (series, jingle) = series_with_jingle(&env).await;
        let series = import_branding(&env.engine, series.id, BrandingSlot::Intro, &env.photos[1])
            .await
            .expect("intro image");

        let error = update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({
                "intro": { "audio": { "file": jingle.as_str(), "inS": 0.0, "outS": 99.0 } }
            }))
            .expect("patch"),
        )
        .await
        .expect_err("past the end");

        assert_violation(&error, "branding.intro.audio.outS", "outS.exceedsFile");
        assert_eq!(
            get_series(&env.engine, series.id).await.expect("get"),
            series,
            "a refused update changes nothing"
        );

        // A setting of a slot without an image, and an audio file still in use.
        let error = update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({ "logo": { "opacity": 0.5 } })).expect("patch"),
        )
        .await
        .expect_err("no logo yet");
        assert_violation(&error, "branding.logo", "logo.imageMissing");

        update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({
                "intro": { "audio": { "file": jingle.as_str(), "inS": 0.0, "outS": 3.0 } }
            }))
            .expect("patch"),
        )
        .await
        .expect("a valid excerpt");
        let error = update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({ "removeAudioFiles": [jingle.as_str()] }))
                .expect("patch"),
        )
        .await
        .expect_err("in use");
        assert_eq!(error.kind, AppErrorKind::Conflict);
        assert_eq!(error.i18n_key, "errors.brandingAudioInUse");
    }

    #[tokio::test]
    async fn a_video_is_imported_as_an_intro_or_an_end_card_and_lasts_as_long_as_the_video() {
        require_ffmpeg!();
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;
        let intro_clip = make_video(&env.imports(), "intro-clip", 2.5, 540, 960, true);
        let card_clip = make_video(&env.imports(), "card-clip", 1.5, 540, 960, false);

        let series = import_branding(
            &env.engine,
            series.id,
            BrandingSlot::Intro,
            &intro_clip.to_string_lossy(),
        )
        .await
        .expect("video intro");
        let series = import_branding(
            &env.engine,
            series.id,
            BrandingSlot::EndCard,
            &card_clip.to_string_lossy(),
        )
        .await
        .expect("video end card");

        let branding = series.branding.clone().expect("branding");
        let intro = branding.intro.expect("intro");
        assert_eq!(intro.media.as_str(), "branding/intro.mp4");
        assert!(intro.media.is_video());
        assert!(
            (intro.duration_s - 2.5).abs() < 0.2,
            "the length of the video, got {}",
            intro.duration_s
        );
        assert!(intro.audio.is_none());
        let card = branding.end_card.expect("end card");
        assert_eq!(card.media.as_str(), "branding/endcard.mp4");
        assert!(
            (card.duration_s - 1.5).abs() < 0.2,
            "the length of the video, got {}",
            card.duration_s
        );
        assert!(env.asset_file(&series, &intro.media).await.is_file());
        // The UI reads the wire shape: `media`, no `image`.
        let wire = wire(&series);
        assert_eq!(wire["branding"]["intro"]["media"], "branding/intro.mp4");
        assert!(wire["branding"]["intro"].get("image").is_none());

        // Emptying the slot deletes the video file.
        let series = update_branding(
            &env.engine,
            series.id,
            serde_json::from_value(json!({ "clear": ["intro"] })).expect("patch"),
        )
        .await
        .expect("cleared");
        assert!(series.branding.as_ref().expect("branding").intro.is_none());
        assert!(
            !env.asset_file(&series, &intro.media).await.exists(),
            "the video of the intro is deleted"
        );
    }

    #[tokio::test]
    async fn a_video_is_refused_as_a_logo_and_nothing_is_written() {
        require_ffmpeg!();
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;
        let clip = make_video(&env.imports(), "logo-clip", 1.0, 540, 960, false);

        let error = import_branding(
            &env.engine,
            series.id,
            BrandingSlot::Logo,
            &clip.to_string_lossy(),
        )
        .await
        .expect_err("a logo is an image");

        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(error.i18n_key, "errors.unsupportedMedia");
        assert_eq!(
            get_series(&env.engine, series.id).await.expect("get"),
            series,
            "a refused import changes nothing"
        );
    }

    #[tokio::test]
    async fn the_duration_of_a_file_that_is_not_a_branding_audio_file_is_not_found() {
        let env = Env::new().await;
        let series = env.series("Mr Lonely Comedy").await;

        let error = get_branding_audio_duration(
            &env.engine,
            series.id,
            &AssetPath::new("branding/audio-01.mp3").expect("path"),
        )
        .await
        .expect_err("unknown file");

        assert_eq!(error.kind, AppErrorKind::NotFound);
    }

    // ---------------------------------------------------------------------------------- voices

    #[tokio::test]
    async fn the_voice_library_is_browsed_page_by_page() {
        let env = Env::new().await;
        env.mocks.mount_elevenlabs_voice_fixtures().await;

        let error = list_voices(&env.engine, &eleven(), None, None)
            .await
            .expect_err("no key");
        assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);

        env.connect_elevenlabs().await;
        let first = list_voices(&env.engine, &eleven(), None, None)
            .await
            .expect("page 1");
        let ids: Vec<&str> = first.voices.iter().map(|v| v.voice_id.as_str()).collect();
        assert_eq!(ids, ["21m00Tcm4TlvDq8ikWAM", "pNInz6obpgDQGcFmaJgB"]);
        let json = wire(&first);
        assert!(json["voices"][0]["voiceId"].is_string(), "{json}");
        assert!(json["voices"][0].get("previewUrl").is_some(), "{json}");
        assert!(json["nextCursor"].is_string(), "{json}");

        let cursor = first.next_cursor.clone().expect("a second page");
        let second = list_voices(&env.engine, &eleven(), None, Some(cursor))
            .await
            .expect("page 2");
        assert_eq!(second.voices.len(), 2);
        assert_eq!(second.next_cursor, None);

        let error = list_voices(
            &env.engine,
            &ProviderId::new("fal").expect("id"),
            None,
            None,
        )
        .await
        .expect_err("no library");
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(error.i18n_key, "errors.noVoiceLibrary");
    }

    #[tokio::test]
    async fn a_voice_preview_announces_its_cost_then_leaves_an_audio_file() {
        require_ffmpeg!();
        let env = Env::new().await;
        env.connect_elevenlabs().await;
        let text = "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?";
        let audio_file = make_audio(&env.imports(), "voice", 2.0, AudioFormat::Mp3);
        let audio = std::fs::read(&audio_file).expect("audio");
        env.mocks
            .mount_elevenlabs_tts_ok("21m00Tcm4TlvDq8ikWAM", &audio, text)
            .await;

        let estimate = estimate_preview(&env.engine, &eleven(), text)
            .await
            .expect("estimate");
        assert!(estimate > UsdMicros::ZERO);
        assert_eq!(
            env.mocks
                .received_count(MockProvider::ElevenLabs, "POST", "text-to-speech")
                .await,
            0,
            "estimating is free"
        );

        let preview = preview_voice(
            &env.engine,
            &eleven(),
            "21m00Tcm4TlvDq8ikWAM",
            text,
            VoiceSettings::default(),
        )
        .await
        .expect("preview");
        assert!(!preview.cached);
        assert_eq!(preview.cost, estimate);
        assert!(preview.audio_path.as_str().starts_with("previews/"));
        assert_eq!(
            std::fs::read(env.workspace().join(preview.audio_path.as_str())).expect("file"),
            audio
        );
        let json = wire(&preview);
        assert_eq!(json["audioPath"], preview.audio_path.as_str());
        assert!(
            json["cost"].is_number() && json["cached"] == Value::Bool(false),
            "{json}"
        );

        // The same request is never paid twice.
        let again = preview_voice(
            &env.engine,
            &eleven(),
            "21m00Tcm4TlvDq8ikWAM",
            text,
            VoiceSettings::default(),
        )
        .await
        .expect("cached");
        assert!(again.cached);
        assert_eq!(again.cost, UsdMicros::ZERO);

        secrets_audit(env.tmp.path(), &test_keys().all())
            .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
    }

    #[tokio::test]
    async fn a_preview_is_checked_before_anything_is_paid() {
        let env = Env::new().await;
        env.connect_elevenlabs().await;

        let error = estimate_preview(&env.engine, &eleven(), "   ")
            .await
            .expect_err("empty text");
        assert_violation(&error, "text", "text.empty");
        let error = estimate_preview(&env.engine, &eleven(), &"a".repeat(501))
            .await
            .expect_err("too long");
        assert_violation(&error, "text", "text.tooLong");

        let error = preview_voice(
            &env.engine,
            &eleven(),
            "",
            "Bonjour",
            VoiceSettings::default(),
        )
        .await
        .expect_err("no voice");
        assert_violation(&error, "voiceId", "voiceId.empty");
        let error = estimate_preview(&env.engine, &ProviderId::new("fal").expect("id"), "Bonjour")
            .await
            .expect_err("no voice model");
        assert_eq!(error.i18n_key, "errors.noVoiceModel");
        assert_eq!(
            env.mocks
                .received_count(MockProvider::ElevenLabs, "POST", "text-to-speech")
                .await,
            0
        );
    }

    // ---------------------------------------------------------------------- what the UI sends

    #[test]
    fn a_patch_tells_an_absent_field_from_a_null_one() {
        let absent: SeriesPatch = serde_json::from_value(json!({})).expect("patch");
        assert_eq!(absent, SeriesPatch::default());
        assert_eq!(
            tc_engine::series::SeriesPatch::from(absent).default_budget_cap,
            None
        );

        let null: SeriesPatch =
            serde_json::from_value(json!({ "defaultBudgetCap": null })).expect("patch");
        assert_eq!(null.default_budget_cap, Some(None));
        let set: SeriesPatch =
            serde_json::from_value(json!({ "defaultBudgetCap": 5_000_000 })).expect("patch");
        assert_eq!(
            tc_engine::series::SeriesPatch::from(set).default_budget_cap,
            Some(Some(UsdMicros::from_dollars(5)))
        );

        let absent: CharacterPatch = serde_json::from_value(json!({ "name": "A" })).expect("patch");
        assert_eq!(absent.voice, None);
        let null: CharacterPatch = serde_json::from_value(json!({ "voice": null })).expect("patch");
        assert_eq!(null.voice, Some(None));
    }

    #[test]
    fn the_patches_and_slots_are_the_engines_once_converted() {
        // Same JSON, same value: the mirror cannot drift from the engine's wire format.
        let branding = json!({
            "logo": { "position": "TopRight", "opacity": 0.4, "widthPct": 12.5 },
            "intro": {
                "audio": { "file": "branding/audio-01.mp3", "inS": 0.5, "outS": 3.5, "fadeOutS": 0.2 },
                "durationS": 3.0,
                "position": "AfterFirstShot"
            },
            "endCard": { "audio": null, "durationS": 2.0 },
            "clear": ["logo", "intro", "endCard"],
            "removeAudioFiles": ["branding/audio-02.mp3"]
        });
        let mirrored: BrandingPatch = serde_json::from_value(branding.clone()).expect("mirror");
        let engine: tc_engine::series::BrandingPatch =
            serde_json::from_value(branding).expect("engine");
        assert_eq!(tc_engine::series::BrandingPatch::from(mirrored), engine);

        for (wire, slot) in [
            ("logo", tc_engine::series::BrandingSlot::Logo),
            ("intro", tc_engine::series::BrandingSlot::Intro),
            ("endCard", tc_engine::series::BrandingSlot::EndCard),
            ("audio", tc_engine::series::BrandingSlot::Audio),
        ] {
            let mirrored: BrandingSlot = serde_json::from_value(json!(wire)).expect("slot");
            assert_eq!(tc_engine::series::BrandingSlot::from(mirrored), slot);
        }

        let voice = json!({
            "name": "Bleu",
            "description": "Perruche.",
            "voice": {
                "provider": "elevenlabs", "voiceId": "v1", "voiceName": "Rachel",
                "origin": { "kind": "Library" },
                "settings": { "stability": 0.4, "similarity": 0.8, "style": 0.1, "speed": 1.1 }
            }
        });
        let mirrored: CharacterPatch = serde_json::from_value(voice.clone()).expect("mirror");
        let engine: tc_engine::series::CharacterPatch =
            serde_json::from_value(voice).expect("engine");
        assert_eq!(tc_engine::series::CharacterPatch::from(mirrored), engine);

        let set = json!({ "name": "Salon", "description": "Jaune." });
        let mirrored: SetPatch = serde_json::from_value(set.clone()).expect("mirror");
        let engine: tc_engine::series::SetPatch = serde_json::from_value(set).expect("engine");
        assert_eq!(tc_engine::series::SetPatch::from(mirrored), engine);
    }

    #[test]
    fn the_output_mirrors_serialize_like_the_engine_types() {
        let summary = tc_engine::SeriesSummary {
            id: tc_domain::SeriesId::new(),
            name: "Mr Lonely".to_owned(),
            episode_count: 3,
            updated_at: tc_domain::now(),
        };
        assert_eq!(
            wire(&SeriesSummaryDto::from(summary.clone())),
            wire(&summary)
        );

        let page = tc_providers::VoicePage {
            voices: vec![
                tc_providers::VoiceInfo {
                    voice_id: "v1".to_owned(),
                    name: Some("Rachel".to_owned()),
                    labels: [("accent".to_owned(), "american".to_owned())].into(),
                    preview_url: Some("https://example.invalid/v1.mp3".to_owned()),
                    languages: vec!["en".to_owned()],
                },
                tc_providers::VoiceInfo {
                    voice_id: "v2".to_owned(),
                    name: None,
                    labels: Default::default(),
                    preview_url: None,
                    languages: vec![],
                },
            ],
            next_cursor: Some("next".to_owned()),
        };
        assert_eq!(wire(&VoicePageDto::from(page.clone())), wire(&page));

        let preview = tc_engine::VoicePreview {
            audio_path: AssetPath::new("previews/voice-ab.mp3").expect("path"),
            cost: UsdMicros::from_dollars(1),
            cached: true,
        };
        assert_eq!(
            wire(&VoicePreviewDto::from(preview.clone())),
            wire(&preview)
        );
    }
}
