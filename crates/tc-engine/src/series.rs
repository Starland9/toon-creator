//! The series service (US2, FR-006..FR-008c): series, characters, sets (decors), branding and the
//! voices of the voice service. Everything is a method of [`Engine`]; each one mirrors a command
//! of contracts/tauri-commands.md « Séries, personnages, décors » and returns the whole
//! [`Series`] after the change (the UI replaces its copy), except the listings and the voice
//! calls.
//!
//! # Where things live
//!
//! ```text
//! series/<slug>-<id8>/series.json
//!                    characters/<characterId>/ref-NN.<ext>     (1-8 images, >= 256 px, <= 20 MiB)
//!                    sets/<setId>/ref-NN.<ext>                 (1-6 images)
//!                    style/style-NN.<ext>                      (0-6 images)
//!                    branding/{logo,intro,endcard}.<ext>, branding/audio-NN.<ext>
//! previews/voice-<fingerprint>.<ext>                           (workspace level: voice previews)
//! ```
//!
//! # Writing `series.json`
//!
//! Every write goes through [`Engine::with_series`] (or the same steps inside this module): the
//! per-series lock, then load, change, validate, [`SeriesRepo::save`] (atomic). Two concurrent
//! edits of one series therefore never lose one another. The lock is **not re-entrant**.
//!
//! A series being built is legitimately incomplete (a character with no image yet), so the
//! validation done here is `Series::validate` **without** the minimum number of reference
//! images (`referenceImages.tooFew`); the pipeline checks that minimum where it matters (before a
//! generation). Every other violation is reported at once, as one `Validation` error whose
//! `params.violations` lists them.
//!
//! # Imports
//!
//! Files are **copied** (contracts/project-format.md rule 5) under a name the application
//! chooses, their real type is checked from their magic bytes, and a refused file leaves nothing
//! behind: not a copy, not a changed `series.json`. Reference images of characters and sets must
//! be at least 256 px on their short side; this is checked with ffprobe when ffmpeg is found,
//! and skipped with a warning otherwise (the render step needs ffmpeg anyway and `doctor` says
//! so).
//!
//! # Voice previews
//!
//! Browsing the voice library is free ([`Engine::voices_list`]). Listening to a voice is paid by
//! the character: [`Engine::estimate_voice_preview`] gives the cost first, then
//! [`Engine::voice_preview`] calls the provider **directly** (the voice adapters are
//! synchronous) instead of going through the job queue: a job needs an episode (budget cap,
//! ledger row) and a preview belongs to none. What replaces the budget is a hard limit of
//! [`PREVIEW_MAX_CHARS`] characters per preview, and the content cache: an identical request is
//! never paid twice. A preview is **not** in the ledger (its `episode_id` column is mandatory):
//! it is logged, and its cost is returned to the UI.

mod branding;
mod voices;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Deserializer, Serialize};
use tc_domain::{
    AssetPath, Character, CharacterId, Episode, EpisodeStage, LanguageTag, Series, SeriesId, SetId,
    SetLocation, Timestamp, UsdMicros, ValidationError, VoiceAssignment, VoiceOrigin,
};
use tc_render::probe::{self, ProbeError};
use tc_store::{
    EpisodeRepo, ImportError, ImportKind, ImportedFile, SeriesHandle, SeriesRepo, import_file,
    import_numbered,
};
use tokio::sync::OwnedMutexGuard;

pub use branding::{BrandingPatch, BrandingSlot, EndCardPatch, IntroPatch, LogoPatch};
pub use voices::{PREVIEW_MAX_CHARS, VoicePreview};
pub(crate) use voices::{PREVIEWS_DIR, audio_extension, write_preview};

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::providers::bound_to_its_model;

/// Reference images of a character (data-model.md `Character.referenceImages`).
const CHARACTER_IMAGES_MAX: usize = 8;
/// Reference images of a set.
const SET_IMAGES_MAX: usize = 6;
/// Style images of a series.
const STYLE_IMAGES_MAX: usize = 6;
/// Shortest side of a reference image, in pixels.
const MIN_IMAGE_SIDE: u32 = 256;
/// The violation of `Series::validate` that an unfinished series always has.
const TOO_FEW_IMAGES: &str = "referenceImages.tooFew";

// ---------------------------------------------------------------------------------------------
// Inputs and outputs
// ---------------------------------------------------------------------------------------------

/// What `series_create` needs. Only the name and the language are required.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSeries {
    /// 1-80 characters.
    pub name: String,
    /// The language of the videos.
    pub language: LanguageTag,
    /// The visual style, as text (at most 2000 characters).
    #[serde(default)]
    pub style_prompt: Option<String>,
    /// The series bible (at most 6000 characters).
    #[serde(default)]
    pub bible: Option<String>,
}

/// What `series_update` may change. A field that is absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesPatch {
    /// The new name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The new language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<LanguageTag>,
    /// The new style prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_prompt: Option<String>,
    /// The new bible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bible: Option<String>,
    /// The default spending cap of the episodes: `Some(Some(cap))` sets it, `Some(None)` (JSON
    /// `null`) goes back to the global setting, absent leaves it alone.
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_budget_cap: Option<Option<UsdMicros>>,
}

/// What `character_update` may change. A field that is absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CharacterPatch {
    /// The new name (1-40 characters, unique in the series whatever the case).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The new description (at most 1000 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `Some(Some(voice))` assigns a voice, `Some(None)` (JSON `null`) removes it, absent leaves
    /// it alone. Only a library voice can be assigned (or the settings of the current voice
    /// changed): designing and cloning a voice have their own flows.
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub voice: Option<Option<VoiceAssignment>>,
}

/// What `set_update` may change. A field that is absent is left alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPatch {
    /// The new name (1-60 characters, unique in the series whatever the case).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The new description (at most 1000 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One line of the series list (`series_list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesSummary {
    /// The series.
    pub id: SeriesId,
    /// Its name.
    pub name: String,
    /// How many episodes it holds.
    pub episode_count: usize,
    /// When it was last saved.
    pub updated_at: Timestamp,
}

/// Serde helper: a present field becomes `Some(..)` even when it is `null`, so that
/// `Option<Option<T>>` tells "absent" (`None`) from "`null`" (`Some(None)`).
pub(crate) fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

// ---------------------------------------------------------------------------------------------
// The lock and the one way to write series.json
// ---------------------------------------------------------------------------------------------

/// One async mutex per series: serializes every write of its `series.json`.
#[derive(Default)]
pub(crate) struct SeriesLocks(Mutex<HashMap<SeriesId, Arc<tokio::sync::Mutex<()>>>>);

impl SeriesLocks {
    async fn lock(&self, id: SeriesId) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut locks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            // Forget the locks nobody holds or waits for.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks.entry(id).or_default().clone()
        };
        mutex.lock_owned().await
    }
}

/// A series loaded under its lock; the lock is released when this is dropped.
pub(crate) struct OpenSeries {
    _lock: OwnedMutexGuard<()>,
    pub(crate) handle: SeriesHandle,
    pub(crate) series: Series,
}

impl Engine {
    /// The lock that serializes every write of the `series.json` of `series_id`. Held until the
    /// guard is dropped; not re-entrant. Prefer [`with_series`](Self::with_series).
    pub async fn series_lock(&self, series_id: SeriesId) -> OwnedMutexGuard<()> {
        self.series_locks.lock(series_id).await
    }

    pub(crate) async fn open_series(&self, series_id: SeriesId) -> Result<OpenSeries, AppError> {
        let lock = self.series_lock(series_id).await;
        let repo = SeriesRepo::new(self.workspace());
        let handle = repo.find(series_id)?;
        let series = repo.load(&handle.folder)?;
        Ok(OpenSeries {
            _lock: lock,
            handle,
            series,
        })
    }

    /// Writes `open.series` (atomically, stamping `updated_at`).
    pub(crate) fn save_series(&self, open: &mut OpenSeries) -> Result<(), AppError> {
        SeriesRepo::new(self.workspace()).save(&mut open.series)?;
        Ok(())
    }

    /// Loads the series under its lock, runs `change` on it, saves it, and returns what `change`
    /// returned. If `change` fails, nothing is written.
    ///
    /// The series is **not** validated here (like [`with_episode`](Self::with_episode)): an
    /// operation that takes user input validates it, with [`validate_series`]. The closure must
    /// not wait for anything (it holds the lock) and must not take the lock again.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io` (unreadable, unwritable, or written by a newer version: left untouched),
    /// or whatever `change` returns.
    pub async fn with_series<T>(
        &self,
        series_id: SeriesId,
        change: impl FnOnce(&mut Series, &SeriesHandle) -> Result<T, AppError> + Send,
    ) -> Result<T, AppError> {
        let mut open = self.open_series(series_id).await?;
        let value = change(&mut open.series, &open.handle)?;
        self.save_series(&mut open)?;
        Ok(value)
    }

    /// Like [`with_series`](Self::with_series), then validates the changed series and returns it.
    async fn edit_series(
        &self,
        series_id: SeriesId,
        change: impl FnOnce(&mut Series, &SeriesHandle) -> Result<(), AppError> + Send,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        change(&mut open.series, &open.handle)?;
        validate_series(&open.series)?;
        self.save_series(&mut open)?;
        Ok(open.series)
    }
}

/// `Series::validate` minus the minimum number of reference images (see the module docs). Every
/// remaining violation is reported at once.
///
/// # Errors
///
/// `Validation` with `params.violations`.
pub fn validate_series(series: &Series) -> Result<(), AppError> {
    let Err(violations) = series.validate() else {
        return Ok(());
    };
    let violations: Vec<ValidationError> = violations
        .into_iter()
        .filter(|violation| violation.code != TOO_FEW_IMAGES)
        .collect();
    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations.into())
    }
}

fn character_not_found(id: CharacterId) -> AppError {
    AppError::not_found(format!("character {id}"))
}

fn set_not_found(id: SetId) -> AppError {
    AppError::not_found(format!("set {id}"))
}

// ---------------------------------------------------------------------------------------------
// Series
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// `series_list`: the series of the workspace, sorted by name. A folder that cannot be read
    /// is left out (and logged): one damaged series never hides the others.
    ///
    /// # Errors
    ///
    /// `Io` when `series/` cannot be read.
    pub async fn series_list(&self) -> Result<Vec<SeriesSummary>, AppError> {
        let listing = SeriesRepo::new(self.workspace()).list()?;
        for warning in &listing.warnings {
            tracing::warn!(folder = %warning.folder, reason = %warning.message, "unreadable series folder");
        }
        Ok(listing
            .items
            .into_iter()
            .map(|summary| SeriesSummary {
                id: summary.id,
                name: summary.name,
                episode_count: summary.episode_count,
                updated_at: summary.updated_at,
            })
            .collect())
    }

    /// `series_create`: a new series and its folders.
    ///
    /// # Errors
    ///
    /// `Validation` listing every violation (nothing is created), or `Io`.
    pub async fn series_create(&self, new: NewSeries) -> Result<Series, AppError> {
        let mut series = Series::new(new.name.trim(), new.language);
        if let Some(prompt) = new.style_prompt {
            series.style.prompt = prompt;
        }
        if let Some(bible) = new.bible {
            series.bible = bible;
        }
        validate_series(&series)?;
        SeriesRepo::new(self.workspace()).create(&series)?;
        Ok(series)
    }

    /// `series_get`.
    ///
    /// # Errors
    ///
    /// `NotFound`, or `Io` when `series.json` is unreadable or written by a newer version.
    pub async fn series_get(&self, series_id: SeriesId) -> Result<Series, AppError> {
        self.load_series(series_id)
    }

    /// `series_update`: name, language, style prompt, bible, default spending cap.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Validation` listing every violation (nothing is changed).
    pub async fn series_update(
        &self,
        series_id: SeriesId,
        patch: SeriesPatch,
    ) -> Result<Series, AppError> {
        self.edit_series(series_id, |series, _| {
            if let Some(name) = patch.name {
                series.name = name.trim().to_owned();
            }
            if let Some(language) = patch.language {
                series.language = language;
            }
            if let Some(prompt) = patch.style_prompt {
                series.style.prompt = prompt;
            }
            if let Some(bible) = patch.bible {
                series.bible = bible;
            }
            if let Some(cap) = patch.default_budget_cap {
                series.default_budget_cap = cap;
            }
            Ok(())
        })
        .await
    }

    /// `series_import_style_image`: copies an image to `style/style-NN.<ext>` (at most 6).
    ///
    /// # Errors
    ///
    /// `NotFound` (series, or the file), `Validation` (not PNG/JPEG/WebP, over 20 MiB, already 6
    /// images). Nothing is written when the import is refused.
    pub async fn series_import_style_image(
        &self,
        series_id: SeriesId,
        src: &Path,
    ) -> Result<Series, AppError> {
        self.import_reference_image(series_id, Owner::Style, src)
            .await
    }
}

// ---------------------------------------------------------------------------------------------
// Characters
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// `character_create`: a character without images or voice yet.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Validation` (name empty, too long or already used, description too long).
    pub async fn character_create(
        &self,
        series_id: SeriesId,
        name: impl Into<String> + Send,
        description: impl Into<String> + Send,
    ) -> Result<Series, AppError> {
        let name = name.into();
        let description = description.into();
        self.edit_series(series_id, |series, _| {
            series
                .characters
                .push(Character::new(name.trim(), description));
            Ok(())
        })
        .await
    }

    /// `character_update`: name, description, voice.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Validation` (including a voice whose origin is `Designed` or `Cloned` and is
    /// not the one the character already has: `origin.notAllowed`).
    pub async fn character_update(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        patch: CharacterPatch,
    ) -> Result<Series, AppError> {
        self.edit_series(series_id, |series, _| {
            let position = series
                .characters
                .iter()
                .position(|c| c.id == character_id)
                .ok_or_else(|| character_not_found(character_id))?;
            let character = &mut series.characters[position];
            if let Some(name) = patch.name {
                character.name = name.trim().to_owned();
            }
            if let Some(description) = patch.description {
                character.description = description;
            }
            if let Some(voice) = patch.voice {
                if let Some(voice) = &voice {
                    check_voice_origin(character.voice.as_ref(), voice, position)?;
                }
                // A voice of the local voice service is bound to the engine its id names.
                character.voice = voice.map(bound_to_its_model);
            }
            Ok(())
        })
        .await
    }

    /// `character_import_image`: copies an image to `characters/<id>/ref-NN.<ext>` (1-8 images,
    /// at least 256 px on the short side, at most 20 MiB).
    ///
    /// # Errors
    ///
    /// `NotFound` (series, character, or the file); `Validation` (not PNG/JPEG/WebP:
    /// `errors.unsupportedMedia`; over 20 MiB: `errors.fileTooLarge`; too small:
    /// `referenceImages.tooSmall`; already 8: `referenceImages.tooMany`). Nothing is written
    /// when the import is refused.
    pub async fn character_import_image(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        src: &Path,
    ) -> Result<Series, AppError> {
        self.import_reference_image(series_id, Owner::Character(character_id), src)
            .await
    }

    /// `character_remove_image`: forgets the image and deletes its file.
    ///
    /// # Errors
    ///
    /// `NotFound` when the character does not have this image.
    pub async fn character_remove_image(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        image: &AssetPath,
    ) -> Result<Series, AppError> {
        self.remove_reference_image(series_id, Owner::Character(character_id), image)
            .await
    }

    /// `character_delete`: removes the character, its images and its voice samples.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Conflict` (`errors.characterInUse`, with the titles of the episodes in
    /// `params.episodes`) when an episode of the series that is not `Exported` has the character
    /// in its cast or its shots.
    pub async fn character_delete(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let position = open
            .series
            .characters
            .iter()
            .position(|c| c.id == character_id)
            .ok_or_else(|| character_not_found(character_id))?;
        let name = open.series.characters[position].name.clone();
        let episodes = self.unexported_episodes(&open.handle)?;
        let users = titles_of(&episodes, |episode| uses_character(episode, character_id));
        if !users.is_empty() {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("character {name} is used by episodes that are not exported"),
                "errors.characterInUse",
            )
            .with_param("name", name)
            .with_param("episodes", users));
        }
        open.series.characters.remove(position);
        self.save_series(&mut open)?;
        remove_dir_quietly(&open.handle.character_dir(character_id));
        Ok(open.series)
    }
}

/// Only a library voice can be attached by hand (consent is collected by the cloning flow): the
/// origin of the new voice must be `Library`, or the one the character already has.
fn check_voice_origin(
    current: Option<&VoiceAssignment>,
    new: &VoiceAssignment,
    position: usize,
) -> Result<(), AppError> {
    let unchanged = current.is_some_and(|voice| voice.origin == new.origin);
    if new.origin == VoiceOrigin::Library || unchanged {
        return Ok(());
    }
    Err(ValidationError::new(
        format!("characters[{position}].voice.origin"),
        "origin.notAllowed",
    )
    .into())
}

fn uses_character(episode: &Episode, id: CharacterId) -> bool {
    episode.cast.contains(&id)
        || episode.shots().iter().any(|shot| {
            shot.characters_present.contains(&id)
                || shot.line.as_ref().is_some_and(|line| line.speaker == id)
        })
}

fn uses_set(episode: &Episode, id: SetId) -> bool {
    episode.shots().iter().any(|shot| shot.set_id == Some(id))
}

fn titles_of(episodes: &[Episode], uses: impl Fn(&Episode) -> bool) -> Vec<String> {
    episodes
        .iter()
        .filter(|episode| uses(episode))
        .map(|episode| episode.title.clone())
        .collect()
}

impl Engine {
    /// The episodes of the series that are not `Exported`. An episode that cannot be read is
    /// left out and logged: it must not make the series undeletable.
    fn unexported_episodes(&self, handle: &SeriesHandle) -> Result<Vec<Episode>, AppError> {
        let repo = EpisodeRepo::new(self.workspace());
        let listing = repo.list(handle)?;
        for warning in &listing.warnings {
            tracing::warn!(folder = %warning.folder, reason = %warning.message, "unreadable episode folder");
        }
        Ok(listing
            .items
            .into_iter()
            .filter(|summary| summary.stage != EpisodeStage::Exported)
            .filter_map(|summary| match repo.load(handle, &summary.folder) {
                Ok(episode) => Some(episode),
                Err(error) => {
                    tracing::warn!(folder = %summary.folder, %error, "unreadable episode");
                    None
                }
            })
            .collect())
    }
}

// ---------------------------------------------------------------------------------------------
// Sets
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// `set_create`: a set (decor) without images yet.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Validation` (name empty, too long or already used, description too long).
    pub async fn set_create(
        &self,
        series_id: SeriesId,
        name: impl Into<String> + Send,
        description: impl Into<String> + Send,
    ) -> Result<Series, AppError> {
        let name = name.into();
        let description = description.into();
        self.edit_series(series_id, |series, _| {
            series.sets.push(SetLocation::new(name.trim(), description));
            Ok(())
        })
        .await
    }

    /// `set_update`: name, description.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Validation`.
    pub async fn set_update(
        &self,
        series_id: SeriesId,
        set_id: SetId,
        patch: SetPatch,
    ) -> Result<Series, AppError> {
        self.edit_series(series_id, |series, _| {
            let set = series
                .set_mut(set_id)
                .ok_or_else(|| set_not_found(set_id))?;
            if let Some(name) = patch.name {
                set.name = name.trim().to_owned();
            }
            if let Some(description) = patch.description {
                set.description = description;
            }
            Ok(())
        })
        .await
    }

    /// `set_import_image`: copies an image to `sets/<id>/ref-NN.<ext>` (1-6 images, same rules as
    /// the images of a character).
    ///
    /// # Errors
    ///
    /// As [`character_import_image`](Self::character_import_image).
    pub async fn set_import_image(
        &self,
        series_id: SeriesId,
        set_id: SetId,
        src: &Path,
    ) -> Result<Series, AppError> {
        self.import_reference_image(series_id, Owner::Set(set_id), src)
            .await
    }

    /// `set_remove_image`: forgets the image and deletes its file.
    ///
    /// # Errors
    ///
    /// `NotFound` when the set does not have this image.
    pub async fn set_remove_image(
        &self,
        series_id: SeriesId,
        set_id: SetId,
        image: &AssetPath,
    ) -> Result<Series, AppError> {
        self.remove_reference_image(series_id, Owner::Set(set_id), image)
            .await
    }

    /// `set_delete`: removes the set and its images.
    ///
    /// # Errors
    ///
    /// `NotFound`; `Conflict` (`errors.setInUse`) when a shot of an episode of the series that is
    /// not `Exported` is set in it.
    pub async fn set_delete(&self, series_id: SeriesId, set_id: SetId) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let position = open
            .series
            .sets
            .iter()
            .position(|s| s.id == set_id)
            .ok_or_else(|| set_not_found(set_id))?;
        let name = open.series.sets[position].name.clone();
        let episodes = self.unexported_episodes(&open.handle)?;
        let users = titles_of(&episodes, |episode| uses_set(episode, set_id));
        if !users.is_empty() {
            return Err(AppError::new(
                AppErrorKind::Conflict,
                format!("set {name} is used by episodes that are not exported"),
                "errors.setInUse",
            )
            .with_param("name", name)
            .with_param("episodes", users));
        }
        open.series.sets.remove(position);
        self.save_series(&mut open)?;
        remove_dir_quietly(&open.handle.set_dir(set_id));
        Ok(open.series)
    }
}

// ---------------------------------------------------------------------------------------------
// Reference images (characters, sets, style)
// ---------------------------------------------------------------------------------------------

/// Whose images they are.
#[derive(Debug, Clone, Copy)]
enum Owner {
    Style,
    Character(CharacterId),
    Set(SetId),
}

/// The list of images of an [`Owner`], with what the violations need to say.
struct Slot<'a> {
    images: &'a mut Vec<AssetPath>,
    /// Where the list is in the series (`characters[0].referenceImages`).
    path: String,
    /// The leaf field name of the codes (`referenceImages.tooMany`).
    leaf: &'static str,
    max: usize,
}

impl Owner {
    fn slot(self, series: &mut Series) -> Result<Slot<'_>, AppError> {
        Ok(match self {
            Self::Style => Slot {
                images: &mut series.style.images,
                path: "style.images".to_owned(),
                leaf: "images",
                max: STYLE_IMAGES_MAX,
            },
            Self::Character(id) => {
                let position = series
                    .characters
                    .iter()
                    .position(|c| c.id == id)
                    .ok_or_else(|| character_not_found(id))?;
                Slot {
                    images: &mut series.characters[position].reference_images,
                    path: format!("characters[{position}].referenceImages"),
                    leaf: "referenceImages",
                    max: CHARACTER_IMAGES_MAX,
                }
            }
            Self::Set(id) => {
                let position = series
                    .sets
                    .iter()
                    .position(|s| s.id == id)
                    .ok_or_else(|| set_not_found(id))?;
                Slot {
                    images: &mut series.sets[position].reference_images,
                    path: format!("sets[{position}].referenceImages"),
                    leaf: "referenceImages",
                    max: SET_IMAGES_MAX,
                }
            }
        })
    }

    fn dir(self, handle: &SeriesHandle) -> PathBuf {
        match self {
            Self::Style => handle.style_dir(),
            Self::Character(id) => handle.character_dir(id),
            Self::Set(id) => handle.set_dir(id),
        }
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::Style => "style",
            Self::Character(_) | Self::Set(_) => "ref",
        }
    }

    /// Style images are mood boards: only characters and sets must be big enough to be used as
    /// references.
    const fn min_side(self) -> Option<u32> {
        match self {
            Self::Style => None,
            Self::Character(_) | Self::Set(_) => Some(MIN_IMAGE_SIDE),
        }
    }
}

impl Engine {
    async fn import_reference_image(
        &self,
        series_id: SeriesId,
        owner: Owner,
        src: &Path,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let (path, leaf) = {
            let slot = owner.slot(&mut open.series)?;
            if slot.images.len() >= slot.max {
                return Err(
                    ValidationError::new(slot.path, format!("{}.tooMany", slot.leaf))
                        .with_param("max", slot.max)
                        .into(),
                );
            }
            (slot.path, slot.leaf)
        };

        let imported = import_numbered_blocking(
            src,
            owner.dir(&open.handle),
            owner.prefix(),
            ImportKind::Image,
        )
        .await?;
        let stored = async {
            let relative = imported.rel_to(&open.handle.dir).map_err(AppError::from)?;
            if let Some(min_side) = owner.min_side() {
                self.check_min_side(&imported.abs, min_side, &path, leaf)
                    .await?;
            }
            owner.slot(&mut open.series)?.images.push(relative);
            validate_series(&open.series)?;
            self.save_series(&mut open)
        }
        .await;
        match stored {
            Ok(()) => Ok(open.series),
            Err(error) => {
                remove_file_quietly(&imported.abs);
                Err(error)
            }
        }
    }

    async fn remove_reference_image(
        &self,
        series_id: SeriesId,
        owner: Owner,
        image: &AssetPath,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let slot = owner.slot(&mut open.series)?;
        let position = slot
            .images
            .iter()
            .position(|stored| stored == image)
            .ok_or_else(|| AppError::not_found(format!("image {image}")))?;
        slot.images.remove(position);
        self.save_series(&mut open)?;
        remove_file_quietly(&open.handle.dir.join(image.as_path()));
        Ok(open.series)
    }

    /// Refuses an image whose short side is under `min_side` pixels (or that ffprobe cannot read).
    /// Without ffmpeg the check is skipped, with a warning.
    async fn check_min_side(
        &self,
        file: &Path,
        min_side: u32,
        path: &str,
        leaf: &str,
    ) -> Result<(), AppError> {
        let Ok(tools) = self.require_ffmpeg() else {
            tracing::warn!(
                file = %file.display(),
                "ffprobe is not available: the size of the reference image was not checked"
            );
            return Ok(());
        };
        let unreadable = || ValidationError::new(path, format!("{leaf}.unreadable"));
        let info = match probe::probe(&tools, file).await {
            Ok(info) => info,
            Err(ProbeError::Exec { .. }) => return Err(unreadable().into()),
            Err(other) => return Err(other.into()),
        };
        let (Some(width), Some(height)) = (info.meta.width, info.meta.height) else {
            return Err(unreadable().into());
        };
        if width.min(height) < min_side {
            return Err(ValidationError::new(path, format!("{leaf}.tooSmall"))
                .with_param("min", min_side)
                .with_param("width", width)
                .with_param("height", height)
                .into());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// File helpers
// ---------------------------------------------------------------------------------------------

fn import_error(error: ImportError) -> AppError {
    match error {
        // A source that does not exist is `NotFound`, not a disk failure.
        ImportError::Io { path, source } => AppError::io(&path, &source),
        other => other.into(),
    }
}

/// `import_numbered` on the blocking pool (the copy can be 20 MiB).
pub(crate) async fn import_numbered_blocking(
    src: &Path,
    dest_dir: PathBuf,
    prefix: &'static str,
    kind: ImportKind,
) -> Result<ImportedFile, AppError> {
    let src = src.to_owned();
    tokio::task::spawn_blocking(move || import_numbered(&src, &dest_dir, prefix, kind))
        .await?
        .map_err(import_error)
}

/// `import_file` on the blocking pool.
pub(crate) async fn import_file_blocking(
    src: &Path,
    dest_dir: PathBuf,
    stem: String,
    kind: ImportKind,
) -> Result<ImportedFile, AppError> {
    let src = src.to_owned();
    tokio::task::spawn_blocking(move || import_file(&src, &dest_dir, &stem, kind))
        .await?
        .map_err(import_error)
}

/// Deletes a file that nothing refers to any more. A failure is logged, not reported: the
/// document was saved, and a stray file is harmless.
pub(crate) fn remove_file_quietly(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(file = %path.display(), %error, "could not delete a file that is no longer used");
    }
}

fn remove_dir_quietly(path: &Path) {
    if let Err(error) = std::fs::remove_dir_all(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(folder = %path.display(), %error, "could not delete a folder that is no longer used");
    }
}
