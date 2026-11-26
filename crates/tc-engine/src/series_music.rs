//! The background music of a series (FR-032a, data-model.md `Series.backgroundMusic`): one to five
//! instrumental tracks, imported with the rights confirmed or generated once. Every new episode
//! is given one of them by rotation (T041, `episode_create`), at no cost.
//!
//! ```text
//! music/music-01.<ext> ... music-05.<ext>        one file per track, named by the application
//! ```
//!
//! * [`Engine::series_music_import`]: a file of the user, **only** with « I have the rights »
//!   ticked (`rights.required` otherwise);
//! * [`Engine::series_music_estimate`] then [`Engine::series_music_generate`]: a paid generation
//!   with the default `Music` model, instrumental;
//! * [`Engine::series_music_remove`]: forgets a track and deletes its file. This is always safe:
//!   an episode takes its own **copy** of the track when it is created (`media/series-<file>`),
//!   and nothing refers to the file of the series afterwards.
//!
//! # Money
//!
//! Like a voice preview, a generation is a direct call to the provider: a job of the queue needs
//! an episode (budget cap, ledger row) and a track of the series belongs to none. What replaces
//! the cap is the estimate announced first, the limits of the model on the duration, and the
//! rule that a series holds at most five tracks (checked **before** the call: nothing is paid
//! for a track that could not be kept). The call is not in the ledger; it is logged and its cost
//! is returned. It is never retried. Only a model that answers with the audio itself is
//! supported (ElevenLabs Music, the default); a model that queues its jobs is refused
//! (`errors.musicModelUnsupported`) and its job cancelled, because nothing would collect it.
//!
//! If the track cannot be added to the series after it was paid for (the series changed during
//! the call), the audio file is **kept** in `music/` and its path is logged: a paid result is
//! never thrown away.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    AssetPath, BackgroundMusic, Capability, MusicOrigin, Series, SeriesId, TakeId, UsdMicros,
    ValidationError,
};
use tc_providers::{CallCtx, GenRequest, MediaPayload, MusicRequest, Submission};
use tc_render::probe::{self, ProbeError};
use tc_store::{ImportKind, next_numbered_name};

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::jobs::DbUploadCache;
use crate::series::{
    audio_extension, import_numbered_blocking, remove_file_quietly, validate_series, write_preview,
};
use crate::voices::check_length;

/// How many tracks a series holds at most (data-model.md).
pub const SERIES_MUSIC_MAX: usize = 5;

/// The longest title of a track, in characters.
pub const MUSIC_TITLE_MAX_CHARS: usize = 80;

/// The longest description of the music to generate, in characters.
pub const MUSIC_PROMPT_MAX_CHARS: usize = 1000;

/// Folder of the tracks, in the series.
const MUSIC_DIR: &str = "music";

/// Prefix of the files (`music-01.mp3`).
const MUSIC_PREFIX: &str = "music";

/// What `series_music_generate` returns: the series with its new track, and what it cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedMusic {
    /// The series, with the new track last.
    pub series: Series,
    /// What this call cost: the cost reported by the provider, else the estimate.
    pub cost: UsdMicros,
}

impl Engine {
    /// `series_music_import`: copies a MP3, WAV or M4A file into `music/music-NN.<ext>` and adds
    /// it to the series (origin `Imported`).
    ///
    /// # Errors
    ///
    /// `Validation`: `rights.required` (« I have the rights » not ticked), `title.empty|tooLong`,
    /// `backgroundMusic.tooMany` (already five), `errors.unsupportedMedia`, `errors.fileTooLarge`,
    /// `backgroundMusic.unreadable` (no sound); `NotFound` (series, or the file). Nothing is
    /// written when the import is refused.
    pub async fn series_music_import(
        &self,
        series_id: SeriesId,
        path: &Path,
        title: &str,
        rights_confirmed: bool,
    ) -> Result<Series, AppError> {
        let title = title.trim();
        let mut violations = Vec::new();
        if !rights_confirmed {
            violations.push(ValidationError::new("rightsConfirmed", "rights.required"));
        }
        check_length(&mut violations, "title", title, 1, MUSIC_TITLE_MAX_CHARS);
        if !violations.is_empty() {
            return Err(violations.into());
        }

        let mut open = self.open_series(series_id).await?;
        check_room(&open.series)?;
        let imported = import_numbered_blocking(
            path,
            open.handle.music_dir(),
            MUSIC_PREFIX,
            ImportKind::Audio,
        )
        .await?;
        let stored = async {
            self.check_music_file(&imported.abs).await?;
            let file = imported.rel_to(&open.handle.dir).map_err(AppError::from)?;
            open.series.background_music.push(BackgroundMusic {
                file,
                title: title.to_owned(),
                origin: MusicOrigin::Imported {
                    rights_confirmed: true,
                },
            });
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

    /// `series_music_remove`: forgets the track `index` (from 0) and deletes its file. Episodes
    /// that took this track keep their own copy.
    ///
    /// # Errors
    ///
    /// `NotFound` (series, or no such track).
    pub async fn series_music_remove(
        &self,
        series_id: SeriesId,
        index: usize,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        if index >= open.series.background_music.len() {
            return Err(AppError::not_found(format!("music track {index}")));
        }
        let track = open.series.background_music.remove(index);
        self.save_series(&mut open)?;
        remove_file_quietly(&open.handle.dir.join(track.file.as_path()));
        Ok(open.series)
    }

    /// `series_music_estimate`: what [`series_music_generate`](Self::series_music_generate) of
    /// `duration_s` seconds will cost, from the catalog price of the default `Music` model (free).
    ///
    /// # Errors
    ///
    /// `Validation` (`durationS.invalid|tooShort|tooLong` for the limits of the model,
    /// `errors.noMusicModel`).
    pub async fn series_music_estimate(&self, duration_s: f32) -> Result<UsdMicros, AppError> {
        let model = self.music_model()?;
        check_duration(&model, duration_s).map_err(AppError::from)?;
        Ok(music_cost(&model, duration_s))
    }

    /// `series_music_generate`: one paid, instrumental track made from `prompt`, written to
    /// `music/music-NN.<ext>` and added to the series (origin `Generated`). See the module docs
    /// for how the money is controlled.
    ///
    /// # Errors
    ///
    /// `Validation` (`prompt.empty|tooLong`, `title.empty|tooLong`, `durationS.*`,
    /// `backgroundMusic.tooMany`, `errors.noMusicModel`, `errors.musicModelUnsupported`),
    /// `NotFound`, `ProviderNotConnected`, `Provider`, `Io`. Nothing is sent when the request is
    /// wrong or the series is full.
    pub async fn series_music_generate(
        &self,
        series_id: SeriesId,
        prompt: &str,
        duration_s: f32,
        title: &str,
    ) -> Result<GeneratedMusic, AppError> {
        let prompt = prompt.trim();
        let title = title.trim();
        let model = self.music_model()?;
        let mut violations = Vec::new();
        check_length(&mut violations, "prompt", prompt, 1, MUSIC_PROMPT_MAX_CHARS);
        check_length(&mut violations, "title", title, 1, MUSIC_TITLE_MAX_CHARS);
        violations.extend(check_duration(&model, duration_s).err());
        if !violations.is_empty() {
            return Err(violations.into());
        }
        check_room(&self.load_series(series_id)?)?;
        let estimate = music_cost(&model, duration_s);

        let provider = &model.provider;
        let adapter = self.registry().get(provider).ok_or_else(|| {
            AppError::new(
                AppErrorKind::Provider,
                format!("no adapter is registered for {provider}"),
                "errors.providerUnknown",
            )
            .with_param("provider", provider.as_str())
        })?;
        let key = self.provider_key(provider).await?;
        let uploads = DbUploadCache::new(self.db().clone(), provider.clone());
        let ctx = CallCtx {
            key: &key,
            http: self.http(),
            uploads: &uploads,
        };
        let request = GenRequest::Music(MusicRequest {
            prompt: prompt.to_owned(),
            duration_s,
            instrumental: true,
        });
        let output = match adapter.submit(&ctx, &model, &request).await? {
            Submission::Completed(output) => output,
            Submission::Queued(handle) => {
                // Nothing here would collect the result: do not leave a paid job behind.
                if let Err(error) = adapter.cancel(&ctx, &handle).await {
                    tracing::warn!(%error, "could not cancel the queued music");
                }
                return Err(unsupported(&model));
            }
        };
        let cost = output.reported_cost.unwrap_or(estimate);
        let Some(MediaPayload::Bytes { bytes, mime }) = output.media.into_iter().next() else {
            tracing::warn!(model = %model.key(), "the music service did not send the audio itself");
            return Err(unsupported(&model));
        };
        tracing::info!(
            %provider,
            cost_micros = cost.micros(),
            "series music generated (not in the ledger: it belongs to no episode)"
        );

        // The audio is paid for: it reaches the disk before anything else can go wrong.
        let mut open = self.open_series(series_id).await?;
        let extension = audio_extension(&bytes, &mime);
        let music_dir = open.handle.music_dir();
        let name = next_numbered_name(&music_dir, MUSIC_PREFIX, extension)
            .map_err(|e| AppError::io(&music_dir, &e))?;
        let file = AssetPath::new(format!("{MUSIC_DIR}/{name}"))
            .map_err(|e| AppError::internal(e.to_string()))?;
        let absolute = music_dir.join(&name);
        write_preview(absolute.clone(), bytes).await?;

        let added = check_room(&open.series).and_then(|()| {
            open.series.background_music.push(BackgroundMusic {
                file,
                title: title.to_owned(),
                origin: MusicOrigin::Generated {
                    take_id: TakeId::new(),
                },
            });
            validate_series(&open.series)?;
            self.save_series(&mut open)
        });
        if let Err(error) = added {
            tracing::warn!(file = %absolute.display(), %error, "the generated music was paid for but could not be added to the series: the file is kept");
            return Err(error);
        }
        Ok(GeneratedMusic {
            series: open.series,
            cost,
        })
    }

    /// The default `Music` model, from the catalog.
    fn music_model(&self) -> Result<ModelSpec, AppError> {
        self.default_model(Capability::Music)
            .and_then(|model| self.catalog().get(&model).cloned())
            .ok_or_else(|| {
                AppError::new(
                    AppErrorKind::Validation,
                    "the catalog has no music model",
                    "errors.noMusicModel",
                )
            })
    }

    /// Refuses an imported file that has no sound (an audio-only MP4 passes the type check, a
    /// video does not have to). Skipped, with a warning, without ffprobe.
    async fn check_music_file(&self, file: &Path) -> Result<(), AppError> {
        let Ok(tools) = self.require_ffmpeg() else {
            tracing::warn!(file = %file.display(), "ffprobe is not available: the music file was not checked");
            return Ok(());
        };
        let unreadable = || ValidationError::new("backgroundMusic", "backgroundMusic.unreadable");
        match probe::probe(&tools, file).await {
            Ok(info) if info.has_audio && info.meta.duration_s.is_some() => Ok(()),
            Ok(_) | Err(ProbeError::Exec { .. }) => Err(unreadable().into()),
            Err(other) => Err(other.into()),
        }
    }
}

/// Refuses a sixth track.
fn check_room(series: &Series) -> Result<(), AppError> {
    if series.background_music.len() >= SERIES_MUSIC_MAX {
        return Err(
            ValidationError::new("backgroundMusic", "backgroundMusic.tooMany")
                .with_param("max", SERIES_MUSIC_MAX)
                .into(),
        );
    }
    Ok(())
}

/// The duration must be a real one, within the limits of the model when the catalog gives them.
pub(crate) fn check_duration(model: &ModelSpec, duration_s: f32) -> Result<(), ValidationError> {
    let invalid = || ValidationError::new("durationS", "durationS.invalid");
    if !duration_s.is_finite() || duration_s <= 0.0 {
        return Err(invalid());
    }
    let seconds = f64::from(duration_s);
    if let Some(min) = model.limits.min_duration_s.filter(|min| seconds < *min) {
        return Err(ValidationError::new("durationS", "durationS.tooShort").with_param("min", min));
    }
    if let Some(max) = model.limits.max_duration_s.filter(|max| seconds > *max) {
        return Err(ValidationError::new("durationS", "durationS.tooLong").with_param("max", max));
    }
    Ok(())
}

fn music_cost(model: &ModelSpec, duration_s: f32) -> UsdMicros {
    tc_catalog::estimate(model, &EstimateInput::for_seconds(f64::from(duration_s)))
}

fn unsupported(model: &ModelSpec) -> AppError {
    AppError::new(
        AppErrorKind::Validation,
        format!(
            "{} does not answer with the audio itself: it cannot generate the music of a series",
            model.key()
        ),
        "errors.musicModelUnsupported",
    )
    .with_param("model", model.key())
}
