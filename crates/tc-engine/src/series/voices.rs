//! The voices of the voice service (FR-008, US2 scenario 2): browse the library, see what a
//! preview costs, listen to a voice on a sample sentence.
//!
//! See the module docs of [`super`] for why a preview is a direct provider call rather than a
//! job of the queue, and what replaces the budget cap and the ledger.
//!
//! # The cache
//!
//! The content cache serves an identical preview again for free. Its fingerprint holds the
//! provider, the model, the text, the voice **and** the voice settings (two voices that say the
//! same sentence are two requests), and `cache.file_path` points into `previews/` of the
//! workspace, a folder that is disposable: a missing file is a cache miss.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    AssetPath, Capability, Fingerprint, LanguageTag, MediaMeta, ModelRef, ProviderId, UsdMicros,
    ValidationError, VoiceSettings,
};
use tc_providers::types::sniff_mime;
use tc_providers::{
    CallCtx, GenRequest, GenericParams, MediaPayload, Submission, VoicePage, VoiceQuery,
    VoiceRequest, build_body,
};
use tc_render::probe;

use crate::cache::fingerprint;
use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};
use crate::jobs::DbUploadCache;
use crate::providers::voice_model_for;

/// The longest text of a preview, in characters. With no episode there is no spending cap to
/// protect the user from an expensive click, so the size of the request is capped instead (at
/// the price of ElevenLabs, 500 characters cost a few cents at most).
pub const PREVIEW_MAX_CHARS: usize = 500;

/// Folder of the previews, at the root of the workspace.
pub(crate) const PREVIEWS_DIR: &str = "previews";

/// What `voice_preview` returns: the audio and what it cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePreview {
    /// The audio file, relative to the workspace (`previews/voice-<fingerprint>.mp3`).
    pub audio_path: AssetPath,
    /// What this call cost: the cost reported by the provider, else the estimate; zero when the
    /// preview was served from the cache.
    pub cost: UsdMicros,
    /// The audio was already there (an identical preview was paid before).
    pub cached: bool,
}

impl Engine {
    /// `voices_list`: one page of the voices of `provider`'s library (free).
    ///
    /// # Errors
    ///
    /// `Validation` (`errors.noVoiceLibrary`) when the provider has no voice library;
    /// `ProviderNotConnected` without a key; `Provider` when the service refuses or does not
    /// answer.
    pub async fn voices_list(
        &self,
        provider: &ProviderId,
        search: Option<String>,
        cursor: Option<String>,
    ) -> Result<VoicePage, AppError> {
        let library = self.registry().voice_library(provider).ok_or_else(|| {
            AppError::new(
                AppErrorKind::Validation,
                format!("{provider} has no voice library"),
                "errors.noVoiceLibrary",
            )
            .with_param("provider", provider.as_str())
        })?;
        let key = self.provider_key(provider).await?;
        Ok(library
            .list_voices(&key, self.http(), VoiceQuery { search, cursor })
            .await?)
    }

    /// `estimate_voice_preview`: what [`voice_preview`](Self::voice_preview) of `text` would
    /// cost, from the catalog price of the voice model of `provider` (free).
    ///
    /// # Errors
    ///
    /// `Validation` (the text, or `errors.noVoiceModel`).
    pub async fn estimate_voice_preview(
        &self,
        provider: &ProviderId,
        text: &str,
    ) -> Result<UsdMicros, AppError> {
        self.estimate_voice_preview_with_model(provider, None, text)
            .await
    }

    /// Like [`estimate_voice_preview`](Self::estimate_voice_preview), priced with the model the
    /// voice is bound to (`model`, see [`tc_domain::VoiceAssignment::model`]); `None` = the voice
    /// model chosen for the provider.
    ///
    /// # Errors
    ///
    /// `Validation` (the text, or `errors.noVoiceModel` when `model` is not a voice model of the
    /// provider).
    pub async fn estimate_voice_preview_with_model(
        &self,
        provider: &ProviderId,
        model: Option<&str>,
        text: &str,
    ) -> Result<UsdMicros, AppError> {
        let mut violations = Vec::new();
        check_text(text, &mut violations);
        if !violations.is_empty() {
            return Err(violations.into());
        }
        let model = self.voice_preview_model(provider, model)?;
        Ok(tc_catalog::estimate(&model, &estimate_input(text)))
    }

    /// `voice_preview`: `text` spoken by `voice_id`, saved under `previews/`.
    ///
    /// The cost is shown first by [`estimate_voice_preview`](Self::estimate_voice_preview). An
    /// identical request (same voice, text, settings and model) is served from the cache: no
    /// call, no key needed, cost zero. Otherwise the provider is called once and **never
    /// retried**: if the answer is lost after the request left, the error says so and the user
    /// decides.
    ///
    /// # Errors
    ///
    /// `Validation` (empty or too long text, empty voice id, settings out of range, no voice
    /// model for the provider); `ProviderNotConnected`; `Provider` (the service refused, had no
    /// credit, did not answer...).
    pub async fn voice_preview(
        &self,
        provider: &ProviderId,
        voice_id: &str,
        text: &str,
        settings: VoiceSettings,
    ) -> Result<VoicePreview, AppError> {
        self.voice_preview_with_model(provider, None, voice_id, text, settings)
            .await
    }

    /// Like [`voice_preview`](Self::voice_preview), spoken by the model the voice is bound to
    /// (`model`, see [`tc_domain::VoiceAssignment::model`]) instead of the voice model chosen
    /// for the provider: a voice of the local service only works with its own engine. The model
    /// is part of the cache key, so the same voice and text on two models are two previews.
    /// Without `model`, the voices of the local service are spoken by the engine their id names
    /// (`voxtral:...`, `ming:style:...`).
    ///
    /// # Errors
    ///
    /// As [`voice_preview`](Self::voice_preview); `Validation` (`errors.noVoiceModel`) when
    /// `model` is not a voice model of the provider, before anything is sent.
    pub async fn voice_preview_with_model(
        &self,
        provider: &ProviderId,
        model: Option<&str>,
        voice_id: &str,
        text: &str,
        settings: VoiceSettings,
    ) -> Result<VoicePreview, AppError> {
        let mut violations = Vec::new();
        check_text(text, &mut violations);
        if voice_id.trim().is_empty() {
            violations.push(ValidationError::new("voiceId", "voiceId.empty"));
        }
        if let Err(faults) = settings.validate() {
            violations.extend(faults.into_iter().map(|mut fault| {
                fault.path = format!("settings.{}", fault.path);
                fault
            }));
        }
        if !violations.is_empty() {
            return Err(violations.into());
        }

        // A voice of a service with several engines is only spoken by its own (the local voice
        // service): the library voice ids say which, so a listening needs no model chosen.
        let model = model.or_else(|| voice_model_for(provider, voice_id.trim()));
        let model = self.voice_preview_model(provider, model)?;
        let request = VoiceRequest {
            voice_id: voice_id.trim().to_owned(),
            text: text.to_owned(),
            settings,
            language: LanguageTag::default(),
        };
        let fp = preview_fingerprint(&model, &request)?;
        if let Some(entry) = self.cache_lookup(&fp).await? {
            return Ok(VoicePreview {
                audio_path: entry.file_path,
                cost: UsdMicros::ZERO,
                cached: true,
            });
        }

        let estimate = tc_catalog::estimate(&model, &estimate_input(text));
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
        let output = match adapter
            .submit(&ctx, &model, &GenRequest::Voice(request))
            .await?
        {
            Submission::Completed(output) => output,
            Submission::Queued(handle) => {
                // Not a voice service as the specification knows them: do not leave a paid job
                // behind a call that has no way to collect it.
                if let Err(error) = adapter.cancel(&ctx, &handle).await {
                    tracing::warn!(%error, "could not cancel the queued preview");
                }
                return Err(AppError::internal(
                    "a voice preview needs a synchronous voice service",
                ));
            }
        };
        let Some(MediaPayload::Bytes { bytes, mime }) = output.media.into_iter().next() else {
            return Err(AppError::internal(
                "the voice service did not send the audio itself: not supported for previews",
            ));
        };

        let extension = audio_extension(&bytes, &mime);
        let file_name = format!("voice-{}.{extension}", &fp.as_str()[..16]);
        let audio_path = AssetPath::new(format!("{PREVIEWS_DIR}/{file_name}"))
            .map_err(|e| AppError::internal(e.to_string()))?;
        let file = self.workspace_root().join(PREVIEWS_DIR).join(&file_name);
        write_preview(file.clone(), bytes).await?;

        let mut media = MediaMeta {
            word_timings: output.word_timings,
            ..MediaMeta::default()
        };
        if let Ok(tools) = self.require_ffmpeg()
            && let Ok(info) = probe::probe(&tools, &file).await
        {
            media.duration_s = info.meta.duration_s;
        }
        self.cache_store(&fp, Capability::Voice, &file, &media)
            .await?;

        let cost = output.reported_cost.unwrap_or(estimate);
        tracing::info!(
            %provider,
            cost_micros = cost.micros(),
            "voice preview generated (not in the ledger: it belongs to no episode)"
        );
        Ok(VoicePreview {
            audio_path,
            cost,
            cached: false,
        })
    }

    /// The voice model that previews of `provider` use: the model the voice is bound to when
    /// there is one (`bound`, see [`VoiceAssignment::model`](tc_domain::VoiceAssignment)), else
    /// the user's default voice model when it belongs to the provider, else the catalog's first
    /// current voice model of the provider.
    ///
    /// # Errors
    ///
    /// `Validation` (`errors.noVoiceModel`) when the provider has no voice model, or `bound` is
    /// not one of its voice models.
    pub(crate) fn voice_preview_model(
        &self,
        provider: &ProviderId,
        bound: Option<&str>,
    ) -> Result<ModelSpec, AppError> {
        if let Some(bound) = bound {
            return self.bound_voice_model(provider, bound);
        }
        let catalog = self.catalog();
        self.default_model(Capability::Voice)
            .filter(|model| &model.provider == provider)
            .and_then(|model| catalog.get(&model))
            .or_else(|| {
                catalog
                    .for_capability(Capability::Voice)
                    .find(|model| &model.provider == provider && !model.deprecated)
            })
            .cloned()
            .ok_or_else(|| {
                AppError::new(
                    AppErrorKind::Validation,
                    format!("the catalog has no voice model for {provider}"),
                    "errors.noVoiceModel",
                )
                .with_param("provider", provider.as_str())
            })
    }

    /// The voice model `model_id` of `provider`, the one a voice is bound to. A model that
    /// became deprecated is still the voice's: the voice does not work with another.
    ///
    /// # Errors
    ///
    /// `Validation` (`errors.noVoiceModel`, with `provider` and `model`) when the catalog has no
    /// such model, or it is not a voice model.
    pub(crate) fn bound_voice_model(
        &self,
        provider: &ProviderId,
        model_id: &str,
    ) -> Result<ModelSpec, AppError> {
        self.catalog()
            .get(&ModelRef::new(provider.clone(), model_id))
            .filter(|model| model.capability == Capability::Voice)
            .cloned()
            .ok_or_else(|| {
                AppError::new(
                    AppErrorKind::Validation,
                    format!("the catalog has no voice model {provider}/{model_id}"),
                    "errors.noVoiceModel",
                )
                .with_param("provider", provider.as_str())
                .with_param("model", model_id)
            })
    }
}

fn check_text(text: &str, violations: &mut Vec<ValidationError>) {
    if text.trim().is_empty() {
        violations.push(ValidationError::new("text", "text.empty"));
    } else if text.chars().count() > PREVIEW_MAX_CHARS {
        violations.push(
            ValidationError::new("text", "text.tooLong").with_param("max", PREVIEW_MAX_CHARS),
        );
    }
}

fn estimate_input(text: &str) -> EstimateInput {
    EstimateInput::for_chars(u32::try_from(text.chars().count()).unwrap_or(u32::MAX))
}

/// The fingerprint of a preview: what the model receives (defaults + mapped parameters), the
/// text, and what is part of no body but changes the audio (the voice, whose id goes into the
/// URL, and its settings).
fn preview_fingerprint(model: &ModelSpec, request: &VoiceRequest) -> Result<Fingerprint, AppError> {
    let body = build_body(model, &GenericParams::for_voice(request))?;
    let params = json!({
        "body": Value::Object(body),
        "extra": { "settings": request.settings, "voiceId": request.voice_id },
    });
    Ok(fingerprint(
        &model.provider,
        &model.model_id,
        model.capability,
        &params,
        &[],
        Some(&request.text),
    ))
}

/// The extension of the audio: its real type first, then what the service declared; MP3 is what
/// the voice services are asked for.
pub(crate) fn audio_extension(bytes: &[u8], declared_mime: &str) -> &'static str {
    let sniffed = sniff_mime(&bytes[..bytes.len().min(32)], None);
    let declared = declared_mime
        .split(';')
        .next()
        .unwrap_or(declared_mime)
        .trim()
        .to_ascii_lowercase();
    for mime in [sniffed, declared.as_str()] {
        match mime {
            "audio/mpeg" => return "mp3",
            "audio/wav" | "audio/x-wav" | "audio/wave" => return "wav",
            "audio/mp4" | "audio/x-m4a" => return "m4a",
            "audio/ogg" => return "ogg",
            "audio/flac" => return "flac",
            _ => {}
        }
    }
    "mp3"
}

/// Writes the audio atomically (a crash never leaves half a file that the cache would serve).
pub(crate) async fn write_preview(
    file: std::path::PathBuf,
    bytes: Vec<u8>,
) -> Result<(), AppError> {
    tokio::task::spawn_blocking(move || {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| AppError::io(dir, &e))?;
        }
        tc_store::write_atomic(&file, &bytes).map_err(|e| AppError::io(&file, &e))
    })
    .await?
}
