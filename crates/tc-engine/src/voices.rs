//! The voices a character can be given besides the ones of the library (US2 scenarios 5 and 6,
//! FR-008d): a voice **designed** from a description, a voice **cloned** from recordings.
//!
//! ```text
//! voice_design_estimate ─▶ voice_design_previews ─▶ (listen) ─▶ voice_design_save ─▶ character.voice
//!   (free: the price)       (paid: 3 samples,                     (a voice slot of the
//!                            previews/design-<id>.mp3)             service is spent)
//!
//! voice_clone: consent ─▶ samples copied into characters/<id>/voice-samples/ ─▶ the service
//!              (refused without)  (total length checked)                          ─▶ character.voice
//! ```
//!
//! These two flows are the only way to give a character a [`VoiceOrigin::Designed`] or
//! [`VoiceOrigin::Cloned`] voice: `character_update` refuses them (`origin.notAllowed`), so that
//! a voice never claims a description or a consent it does not have.
//!
//! # Money
//!
//! Designing samples is paid by the characters of the text they speak (the one the user wrote, or
//! the one the service writes: counted as [`AUTO_SAMPLE_TEXT_CHARS`]). Like a voice preview, it
//! belongs to no episode: **no budget cap and no ledger row**; the cost is announced first
//! ([`Engine::voice_design_estimate`]), returned with the samples, and logged. Saving and cloning
//! a voice are not billed per use but take a voice slot of the user's plan.
//!
//! # Consent (constitution, FR-008d)
//!
//! A voice is cloned only after the user ticked « I have the agreement of the person recorded »
//! and named her. The sentence is stamped when the request starts and stored in
//! [`CloneConsent`] with the samples, which are **copied** into the series (the originals may move
//! or go away): the proof stays with the voice.
//!
//! # What a failure leaves behind
//!
//! Nothing, in every case but the ones where the service may hold a voice made from the samples
//! (`voice_requires_verification`, or an answer lost after the request left): the copies are kept
//! then, so that the user can retry or look into it. The error of the service reaches the UI with
//! its `providerCode` parameter (`plan_insufficient` when the plan does not include the feature).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    AssetPath, CharacterId, CloneConsent, ProviderId, Series, SeriesId, UsdMicros, ValidationError,
    VoiceAssignment, VoiceOrigin, VoiceSettings, now,
};
use tc_providers::elevenlabs::{
    DESCRIPTION_MAX_CHARS, DESCRIPTION_MIN_CHARS, MAX_CLONE_SAMPLES_BYTES, SAMPLE_TEXT_MAX_CHARS,
    SAMPLE_TEXT_MIN_CHARS,
};
use tc_providers::{LocalFile, ProviderError, ProviderErrorKind, VoiceCloner, VoiceDesigner};
use tc_render::probe::{self, ProbeError};
use tc_store::{ImportKind, ImportedFile};

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::providers::bound_to_its_model;
use crate::series::{
    PREVIEWS_DIR, audio_extension, import_numbered_blocking, remove_file_quietly, validate_series,
    write_preview,
};

/// What a sample text counts for when the service writes it (the longest it may be).
pub const AUTO_SAMPLE_TEXT_CHARS: u32 = SAMPLE_TEXT_MAX_CHARS as u32;

/// The shortest total length of the recordings of a cloned voice, in seconds (the guide of the
/// service: « at least 10 seconds in total »).
pub const MIN_CLONE_SAMPLES_S: u8 = 10;

/// The longest name of a voice, in characters.
pub const VOICE_NAME_MAX_CHARS: usize = 80;

/// The `providerCode` of a voice the service created but will not let anyone use yet.
const VOICE_REQUIRES_VERIFICATION_CODE: &str = "voice_requires_verification";

/// Prefix of the copied recordings (`sample-01.mp3`).
const SAMPLE_PREFIX: &str = "sample";

/// Longest part of a preview file name that comes from the identifier of the service.
const PREVIEW_STEM_MAX: usize = 60;

// ---------------------------------------------------------------------------------------------
// Inputs and outputs
// ---------------------------------------------------------------------------------------------

/// One voice proposed by `voice_design_previews`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignedPreview {
    /// What to give to `voice_design_save` to keep this voice.
    pub generated_voice_id: String,
    /// The sample to listen to, relative to the workspace (`previews/design-<id>.mp3`).
    pub audio_path: AssetPath,
    /// Its length, in seconds, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f32>,
}

/// What `voice_design_previews` returns: the samples to choose from and what they cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDesignPreviews {
    /// The voices proposed (three in practice).
    pub previews: Vec<DesignedPreview>,
    /// The price of this call, from the catalog (the service reports no cost).
    pub cost_estimate: UsdMicros,
}

/// The sentence the user confirms before a voice is cloned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneConsentInput {
    /// Whose voice is recorded.
    pub person_name: String,
    /// « I have the agreement of the person recorded » was ticked.
    pub confirmed: bool,
}

// ---------------------------------------------------------------------------------------------
// Voice design
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// `voice_design_estimate`: what [`voice_design_previews`](Self::voice_design_previews) will
    /// cost, from the catalog price of the voice model of `provider` (free).
    ///
    /// # Errors
    ///
    /// `Validation` (the sample text is out of the limits of the service, or the catalog has no
    /// voice model for the provider).
    pub async fn voice_design_estimate(
        &self,
        provider: &ProviderId,
        sample_text: Option<String>,
    ) -> Result<UsdMicros, AppError> {
        let sample_text = written_sample_text(sample_text.as_deref());
        let mut violations = Vec::new();
        check_sample_text(sample_text, &mut violations);
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let model = self.voice_preview_model(provider, None)?;
        Ok(design_cost(&model, sample_text))
    }

    /// `voice_design_previews`: the voices the service proposes for `description`, each with a
    /// sample to listen to, saved under `previews/design-<id>.mp3` (paid, see the module docs).
    ///
    /// `sample_text` is what the voices say (100 to 1000 characters); blank or `None`, the service
    /// writes one. Nothing is sent when the request is wrong. The call is **never retried**: a
    /// second one is billed again.
    ///
    /// # Errors
    ///
    /// `Validation` (`description.empty|tooShort|tooLong`, `sampleText.tooShort|tooLong`,
    /// `errors.noVoiceDesigner`, `errors.noVoiceModel`), `ProviderNotConnected`, `Provider` (the
    /// service refused; `providerCode` `plan_insufficient` when the plan lacks the feature),
    /// `Io`.
    pub async fn voice_design_previews(
        &self,
        provider: &ProviderId,
        description: &str,
        sample_text: Option<String>,
    ) -> Result<VoiceDesignPreviews, AppError> {
        let description = description.trim();
        let sample_text = written_sample_text(sample_text.as_deref());
        let mut violations = Vec::new();
        check_description(description, &mut violations);
        check_sample_text(sample_text, &mut violations);
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let designer = self.voice_designer(provider)?;
        let model = self.voice_preview_model(provider, None)?;
        let cost_estimate = design_cost(&model, sample_text);
        let key = self.provider_key(provider).await?;

        let proposed = designer
            .design_previews(&key, self.http(), description, sample_text)
            .await?;
        tracing::info!(
            %provider,
            previews = proposed.len(),
            cost_micros = cost_estimate.micros(),
            "voice design previews generated (not in the ledger: they belong to no episode)"
        );
        if proposed.is_empty() {
            return Err(AppError::new(
                AppErrorKind::Provider,
                "the voice service proposed no usable voice",
                "errors.voiceDesignNoPreview",
            ));
        }

        let mut previews = Vec::with_capacity(proposed.len());
        for sample in proposed {
            let extension = audio_extension(&sample.audio, &sample.mime);
            let file_name = format!(
                "design-{}.{extension}",
                safe_stem(&sample.generated_voice_id)
            );
            let audio_path = AssetPath::new(format!("{PREVIEWS_DIR}/{file_name}"))
                .map_err(|e| AppError::internal(e.to_string()))?;
            let file = self.workspace_root().join(PREVIEWS_DIR).join(&file_name);
            write_preview(file.clone(), sample.audio).await?;
            let duration_s = match sample.duration_s {
                Some(duration) => Some(duration),
                None => self.probe_duration_s(&file).await,
            };
            previews.push(DesignedPreview {
                generated_voice_id: sample.generated_voice_id,
                audio_path,
                duration_s,
            });
        }
        Ok(VoiceDesignPreviews {
            previews,
            cost_estimate,
        })
    }

    /// `voice_design_save`: keeps the proposed voice `generated_voice_id` at the service under
    /// `voice_name` (it takes a voice slot of the plan) and assigns it to the character, with
    /// `description` as its origin ([`VoiceOrigin::Designed`]) and the default settings.
    ///
    /// The request and the character are checked **before** the service is called. A voice the
    /// character already has is replaced.
    ///
    /// # Errors
    ///
    /// `NotFound` (series, character); `Validation` (`generatedVoiceId.empty`,
    /// `voiceName.empty|tooLong`, `description.*`, `errors.noVoiceDesigner`);
    /// `ProviderNotConnected`; `Provider` (`providerCode` `plan_insufficient` when the plan has no
    /// slot left or lacks the feature).
    pub async fn voice_design_save(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        provider: &ProviderId,
        generated_voice_id: &str,
        voice_name: &str,
        description: &str,
    ) -> Result<Series, AppError> {
        let generated_voice_id = generated_voice_id.trim();
        let voice_name = voice_name.trim();
        let description = description.trim();
        let mut violations = Vec::new();
        if generated_voice_id.is_empty() {
            violations.push(ValidationError::new(
                "generatedVoiceId",
                "generatedVoiceId.empty",
            ));
        }
        check_length(
            &mut violations,
            "voiceName",
            voice_name,
            1,
            VOICE_NAME_MAX_CHARS,
        );
        check_description(description, &mut violations);
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let designer = self.voice_designer(provider)?;
        // A voice slot is not spent for a character that is not there.
        ensure_character(&self.load_series(series_id)?, character_id)?;
        let key = self.provider_key(provider).await?;

        let voice_id = designer
            .save_designed(
                &key,
                self.http(),
                generated_voice_id,
                voice_name,
                description,
            )
            .await?;
        let voice = VoiceAssignment {
            provider: provider.clone(),
            voice_id: voice_id.clone(),
            voice_name: voice_name.to_owned(),
            origin: VoiceOrigin::Designed {
                description: description.to_owned(),
            },
            settings: VoiceSettings::default(),
            model: None,
        };
        // A voice of the local voice service (`ming:description`) is bound to its engine.
        self.assign_voice(series_id, character_id, bound_to_its_model(voice))
            .await
            .inspect_err(|_| {
                tracing::warn!(%provider, %voice_id, "the designed voice was saved at the service but could not be assigned");
            })
    }
}

// ---------------------------------------------------------------------------------------------
// Voice cloning
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// `voice_clone`: creates a voice from the recordings in `sample_paths` and assigns it to the
    /// character ([`VoiceOrigin::Cloned`], with the consent and the copied samples).
    ///
    /// In this order: the consent is checked (`confirmed` and a name), then the service and the
    /// character, then the size of the recordings (at most [`MAX_CLONE_SAMPLES_BYTES`] together);
    /// the recordings are **copied** into `characters/<id>/voice-samples/` (`sample-NN.<ext>`, MP3,
    /// WAV or M4A) and their total length is measured (at least [`MIN_CLONE_SAMPLES_S`] seconds,
    /// when ffmpeg is installed); only then is the service called.
    ///
    /// # Errors
    ///
    /// `Validation` (`consent.required`, `voiceName.*`, `samples.empty|tooLarge|tooShort|
    /// unreadable`, `errors.unsupportedMedia`, `errors.noVoiceCloner`), `NotFound` (series,
    /// character, a recording), `ProviderNotConnected`, `Provider` (`providerCode` is
    /// `plan_insufficient` when the plan lacks cloning, `voice_requires_verification` when the
    /// service will not let the voice be used before it is verified).
    pub async fn voice_clone(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        provider: &ProviderId,
        voice_name: &str,
        sample_paths: Vec<PathBuf>,
        consent: CloneConsentInput,
    ) -> Result<Series, AppError> {
        let confirmed_at = now();
        let person_name = consent.person_name.trim();
        let voice_name = voice_name.trim();
        let mut violations = Vec::new();
        if !consent.confirmed {
            violations.push(ValidationError::new(
                "consent.confirmed",
                "consent.required",
            ));
        }
        if person_name.is_empty() {
            violations.push(ValidationError::new(
                "consent.personName",
                "consent.required",
            ));
        }
        check_length(
            &mut violations,
            "voiceName",
            voice_name,
            1,
            VOICE_NAME_MAX_CHARS,
        );
        if sample_paths.is_empty() {
            violations.push(ValidationError::new("samples", "samples.empty"));
        }
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let cloner = self.voice_cloner(provider)?;
        ensure_character(&self.load_series(series_id)?, character_id)?;
        let key = self.provider_key(provider).await?;
        check_total_size(&sample_paths).await?;

        let (series_dir, copies) = self
            .copy_samples(series_id, character_id, &sample_paths)
            .await?;
        let prepared = self.prepare_samples(&series_dir, &copies).await;
        let (files, sample_files) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                remove_copies(&copies);
                return Err(error);
            }
        };

        let created = cloner
            .clone_voice(&key, self.http(), voice_name, &files, None, false)
            .await;
        let voice_id = match created {
            Ok(voice_id) => voice_id,
            Err(error) => {
                if !may_have_created_a_voice(&error) {
                    remove_copies(&copies);
                }
                return Err(error.into());
            }
        };
        tracing::info!(%provider, samples = files.len(), "voice cloned");

        let voice = VoiceAssignment {
            provider: provider.clone(),
            voice_id: voice_id.clone(),
            voice_name: voice_name.to_owned(),
            origin: VoiceOrigin::Cloned {
                consent: CloneConsent {
                    person_name: person_name.to_owned(),
                    confirmed_at,
                    sample_files,
                },
            },
            settings: VoiceSettings::default(),
            model: None,
        };
        match self.assign_voice(series_id, character_id, voice).await {
            Ok(series) => Ok(series),
            Err(error) => {
                tracing::warn!(%provider, %voice_id, "the cloned voice exists at the service but could not be assigned");
                remove_copies(&copies);
                Err(error)
            }
        }
    }

    /// Copies the recordings into the voice samples of the character, one after the other, under
    /// the lock of the series (the numbering of the copies must not race). A recording that is
    /// refused removes the copies already made.
    async fn copy_samples(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        sources: &[PathBuf],
    ) -> Result<(PathBuf, Vec<ImportedFile>), AppError> {
        let open = self.open_series(series_id).await?;
        ensure_character(&open.series, character_id)?;
        let destination = open.handle.voice_samples_dir(character_id);
        let mut copies: Vec<ImportedFile> = Vec::with_capacity(sources.len());
        for source in sources {
            match import_numbered_blocking(
                source,
                destination.clone(),
                SAMPLE_PREFIX,
                ImportKind::Audio,
            )
            .await
            {
                Ok(copy) => copies.push(copy),
                Err(error) => {
                    remove_copies(&copies);
                    return Err(error);
                }
            }
        }
        Ok((open.handle.dir.clone(), copies))
    }

    /// Checks the length of the copies (when ffmpeg is there) and describes them for the service
    /// and for the series.
    async fn prepare_samples(
        &self,
        series_dir: &Path,
        copies: &[ImportedFile],
    ) -> Result<(Vec<LocalFile>, Vec<AssetPath>), AppError> {
        self.check_samples_length(copies).await?;
        let sample_files = copies
            .iter()
            .map(|copy| copy.rel_to(series_dir).map_err(AppError::from))
            .collect::<Result<Vec<_>, _>>()?;
        let paths: Vec<PathBuf> = copies.iter().map(|copy| copy.abs.clone()).collect();
        let files = tokio::task::spawn_blocking(move || {
            paths
                .iter()
                .map(LocalFile::from_path)
                .collect::<Result<Vec<_>, _>>()
        })
        .await?
        .map_err(AppError::from)?;
        Ok((files, sample_files))
    }

    /// Refuses recordings that cannot be read as sound, or that last less than
    /// [`MIN_CLONE_SAMPLES_S`] seconds together. Skipped, with a warning, without ffprobe.
    async fn check_samples_length(&self, copies: &[ImportedFile]) -> Result<(), AppError> {
        let Ok(tools) = self.require_ffmpeg() else {
            tracing::warn!(
                "ffprobe is not available: the length of the voice samples was not checked"
            );
            return Ok(());
        };
        let unreadable = |copy: &ImportedFile| {
            AppError::from(
                ValidationError::new("samples", "samples.unreadable")
                    .with_param("file", copy.rel.as_str()),
            )
        };
        let mut total_s = 0.0_f32;
        for copy in copies {
            let info = match probe::probe(&tools, &copy.abs).await {
                Ok(info) => info,
                Err(ProbeError::Exec { .. }) => return Err(unreadable(copy)),
                Err(other) => return Err(other.into()),
            };
            match info.meta.duration_s {
                Some(duration_s) if info.has_audio => total_s += duration_s,
                _ => return Err(unreadable(copy)),
            }
        }
        if total_s < f32::from(MIN_CLONE_SAMPLES_S) {
            return Err(ValidationError::new("samples", "samples.tooShort")
                .with_param("min", MIN_CLONE_SAMPLES_S)
                .with_param("totalS", format!("{total_s:.1}"))
                .into());
        }
        Ok(())
    }
}

/// The service may hold a voice made from the recordings: it answered « created, but verify
/// it », or the answer was lost after the request left.
fn may_have_created_a_voice(error: &ProviderError) -> bool {
    error.kind == ProviderErrorKind::Ambiguous
        || error.provider_code.as_deref() == Some(VOICE_REQUIRES_VERIFICATION_CODE)
}

/// Refuses recordings that weigh more than the service takes in one call. A recording that does
/// not exist is `NotFound`.
async fn check_total_size(sources: &[PathBuf]) -> Result<(), AppError> {
    let mut total: u64 = 0;
    for source in sources {
        let metadata = tokio::fs::metadata(source)
            .await
            .map_err(|e| AppError::io(source, &e))?;
        total = total.saturating_add(metadata.len());
    }
    if total > MAX_CLONE_SAMPLES_BYTES {
        return Err(ValidationError::new("samples", "samples.tooLarge")
            .with_param("maxBytes", MAX_CLONE_SAMPLES_BYTES)
            .with_param("bytes", total)
            .into());
    }
    Ok(())
}

/// Deletes the copies made by a flow that did not end, and the folders it created if they are
/// empty (a folder that still holds something is left alone).
fn remove_copies(copies: &[ImportedFile]) {
    for copy in copies {
        remove_file_quietly(&copy.abs);
    }
    let Some(samples_dir) = copies.first().and_then(|copy| copy.abs.parent()) else {
        return;
    };
    // Both fail, harmlessly, when the folder is not empty.
    if std::fs::remove_dir(samples_dir).is_ok()
        && let Some(character_dir) = samples_dir.parent()
    {
        let _ = std::fs::remove_dir(character_dir);
    }
}

// ---------------------------------------------------------------------------------------------
// Shared steps
// ---------------------------------------------------------------------------------------------

impl Engine {
    fn voice_designer(
        &self,
        provider: &ProviderId,
    ) -> Result<std::sync::Arc<dyn VoiceDesigner>, AppError> {
        self.registry().voice_designer(provider).ok_or_else(|| {
            AppError::new(
                AppErrorKind::Validation,
                format!("{provider} cannot design voices"),
                "errors.noVoiceDesigner",
            )
            .with_param("provider", provider.as_str())
        })
    }

    fn voice_cloner(
        &self,
        provider: &ProviderId,
    ) -> Result<std::sync::Arc<dyn VoiceCloner>, AppError> {
        self.registry().voice_cloner(provider).ok_or_else(|| {
            AppError::new(
                AppErrorKind::Validation,
                format!("{provider} cannot clone voices"),
                "errors.noVoiceCloner",
            )
            .with_param("provider", provider.as_str())
        })
    }

    /// Gives the character `voice` (replacing the one it had) and saves the series, under its
    /// lock.
    async fn assign_voice(
        &self,
        series_id: SeriesId,
        character_id: CharacterId,
        voice: VoiceAssignment,
    ) -> Result<Series, AppError> {
        let mut open = self.open_series(series_id).await?;
        let position = character_position(&open.series, character_id)?;
        open.series.characters[position].voice = Some(voice);
        validate_series(&open.series)?;
        self.save_series(&mut open)?;
        Ok(open.series)
    }

    /// The length of an audio file when ffprobe can tell it.
    async fn probe_duration_s(&self, file: &Path) -> Option<f32> {
        let tools = self.require_ffmpeg().ok()?;
        probe::probe(&tools, file).await.ok()?.meta.duration_s
    }
}

fn character_position(series: &Series, character_id: CharacterId) -> Result<usize, AppError> {
    series
        .characters
        .iter()
        .position(|character| character.id == character_id)
        .ok_or_else(|| AppError::not_found(format!("character {character_id}")))
}

fn ensure_character(series: &Series, character_id: CharacterId) -> Result<(), AppError> {
    character_position(series, character_id).map(drop)
}

// ---------------------------------------------------------------------------------------------
// Validation and prices
// ---------------------------------------------------------------------------------------------

/// Adds the violation of `value` (`path.empty`, `path.tooShort`, `path.tooLong`) when its length
/// in characters is not within `min..=max`. `value` is already trimmed.
pub(crate) fn check_length(
    violations: &mut Vec<ValidationError>,
    path: &str,
    value: &str,
    min: usize,
    max: usize,
) {
    let characters = value.chars().count();
    let problem = if characters == 0 {
        "empty"
    } else if characters < min {
        "tooShort"
    } else if characters > max {
        "tooLong"
    } else {
        return;
    };
    violations.push(
        ValidationError::new(path, format!("{path}.{problem}"))
            .with_param("min", min)
            .with_param("max", max),
    );
}

fn check_description(description: &str, violations: &mut Vec<ValidationError>) {
    check_length(
        violations,
        "description",
        description,
        DESCRIPTION_MIN_CHARS,
        DESCRIPTION_MAX_CHARS,
    );
}

/// The text of the user, trimmed; `None` when there is none (the service then writes one).
fn written_sample_text(sample_text: Option<&str>) -> Option<&str> {
    sample_text.map(str::trim).filter(|text| !text.is_empty())
}

fn check_sample_text(sample_text: Option<&str>, violations: &mut Vec<ValidationError>) {
    if let Some(text) = sample_text {
        check_length(
            violations,
            "sampleText",
            text,
            SAMPLE_TEXT_MIN_CHARS,
            SAMPLE_TEXT_MAX_CHARS,
        );
    }
}

/// The price of the previews: the characters they speak, at the price of the voice model.
fn design_cost(model: &ModelSpec, sample_text: Option<&str>) -> UsdMicros {
    let characters = sample_text.map_or(AUTO_SAMPLE_TEXT_CHARS, |text| {
        u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
    });
    tc_catalog::estimate(model, &EstimateInput::for_chars(characters))
}

/// A file name part made from an identifier of the service: letters, digits, `-` and `_` only
/// (an identifier is a string from outside: it must never leave `previews/`). An identifier that
/// had to be changed gets a short digest of itself, so that two of them never share a file.
fn safe_stem(id: &str) -> String {
    let kept: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(PREVIEW_STEM_MAX)
        .collect();
    if kept == id {
        return kept;
    }
    let digest = blake3::hash(id.as_bytes()).to_hex();
    format!("{kept}-{}", &digest.as_str()[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_identifier_becomes_a_safe_unique_file_name_part() {
        assert_eq!(safe_stem("abc-DEF_123"), "abc-DEF_123");
        let odd = safe_stem("../../etc/passwd");
        assert!(odd.starts_with("etcpasswd-"), "{odd}");
        assert!(!odd.contains(['/', '.']), "{odd}");
        assert_ne!(
            safe_stem("a/b"),
            safe_stem("a?b"),
            "same letters, two files"
        );
        let long = safe_stem(&"x".repeat(500));
        assert!(long.len() <= PREVIEW_STEM_MAX + 9, "{}", long.len());
        let empty = safe_stem("///");
        assert!(empty.starts_with('-') && empty.len() == 9, "{empty}");
    }

    #[test]
    fn lengths_are_counted_in_characters_not_bytes() {
        let mut violations = Vec::new();
        check_length(&mut violations, "description", &"é".repeat(20), 20, 1000);
        assert!(violations.is_empty(), "{violations:?}");
        check_length(&mut violations, "description", &"é".repeat(19), 20, 1000);
        assert_eq!(violations[0].code, "description.tooShort");
    }
}
