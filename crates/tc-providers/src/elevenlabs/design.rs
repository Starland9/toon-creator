//! Voice design: create a voice from a text description (trait `VoiceDesigner`).
//!
//! **Verified on 2026-11-26** from the official OpenAPI reference
//! (<https://elevenlabs.io/docs/openapi/api-reference-2.json>) and the pages
//! <https://elevenlabs.io/docs/api-reference/text-to-voice/design> and
//! <https://elevenlabs.io/docs/api-reference/text-to-voice/create>:
//!
//! 1. `POST /v1/text-to-voice/design?output_format=mp3_44100_128`, JSON
//!    `{voice_description (20-1000 chars, required), text (100-1000 chars) | auto_generate_text,
//!    model_id?, loudness?, seed?, guidance_scale?, quality?, should_enhance?, ...}`
//!    answers `{previews: [{audio_base_64, generated_voice_id, media_type, duration_secs,
//!    language}], text}` (three previews in practice). The older `create-previews` endpoint is
//!    marked deprecated and is not used. Only the description and the text are sent: `model_id`
//!    is left to the API default (`eleven_multilingual_ttv_v2`; `eleven_ttv_v3` is the other
//!    documented value), so that no model name is hardcoded here. The output format is passed
//!    explicitly because MP3 at 192 kbps (the largest) needs the Creator tier.
//! 2. `POST /v1/text-to-voice`, JSON `{voice_name, voice_description (20-1000 chars),
//!    generated_voice_id}` (+ optional `labels`) answers the created voice (`voice_id`, ...).
//!
//! Both answer 409 ("a generation for this preview is already in progress. Retry the request")
//! and 422 (validation array). **Not documented**: the error of an account whose plan lacks the
//! feature, see [`super::error::map_voice_creation_error`].
//!
//! # Cost and retries
//!
//! The previews call is paid: ElevenLabs charges credits for the characters of the preview text
//! (the text it wrote when `auto_generate_text` is used), once for the whole set of previews.
//! The adapter prices nothing (the engine does, from the catalog and the text length). Both calls
//! are `CallKind::Paid`: a failure after the request left is `Ambiguous` and never retried
//! blindly, since a second save could create a duplicate voice and a second design is billed
//! again.

use secrecy::SecretString;
use serde::Deserialize;
use serde_json::{Value, json};

use super::tts::{AUDIO_MIME, OUTPUT_FORMAT, decode_audio};
use super::{ElevenLabsAdapter, authorize, map_voice_creation_error};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::url_with_query;
use crate::http::{CallKind, HttpClient, ensure_success_with, read_json, send_classified};
use crate::types::DesignPreview;

/// Shortest voice description the API accepts, in characters.
pub const DESCRIPTION_MIN_CHARS: usize = 20;
/// Longest voice description the API accepts, in characters.
pub const DESCRIPTION_MAX_CHARS: usize = 1000;
/// Shortest preview text the API accepts, in characters.
pub const SAMPLE_TEXT_MIN_CHARS: usize = 100;
/// Longest preview text the API accepts, in characters.
pub const SAMPLE_TEXT_MAX_CHARS: usize = 1000;

fn invalid(message: String) -> ProviderError {
    ProviderError::new(ProviderErrorKind::InvalidRequest, message)
}

/// `value` trimmed, when its length in characters is within `min..=max`.
fn bounded<'a>(
    value: &'a str,
    what: &str,
    min: usize,
    max: usize,
) -> Result<&'a str, ProviderError> {
    let value = value.trim();
    let characters = value.chars().count();
    if characters == 0 {
        return Err(invalid(format!("the {what} is empty")));
    }
    if characters < min || characters > max {
        return Err(invalid(format!(
            "the {what} has {characters} characters but ElevenLabs needs between {min} and {max}"
        )));
    }
    Ok(value)
}

/// The voice description to send: trimmed, 20 to 1000 characters.
fn check_description(description: &str) -> Result<&str, ProviderError> {
    bounded(
        description,
        "voice description",
        DESCRIPTION_MIN_CHARS,
        DESCRIPTION_MAX_CHARS,
    )
}

/// The preview text to send, if any: blank means "let the provider write one"; otherwise 100 to
/// 1000 characters.
fn check_sample_text(sample_text: Option<&str>) -> Result<Option<&str>, ProviderError> {
    match sample_text.map(str::trim).filter(|text| !text.is_empty()) {
        None => Ok(None),
        Some(text) => bounded(
            text,
            "preview text",
            SAMPLE_TEXT_MIN_CHARS,
            SAMPLE_TEXT_MAX_CHARS,
        )
        .map(Some),
    }
}

/// `{"previews": [...]}`; the answer's `text` is not needed. Previews stay raw values so that one
/// malformed preview does not hide the others.
#[derive(Debug, Deserialize)]
struct PreviewsResponse {
    #[serde(default)]
    previews: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct RawPreview {
    audio_base_64: String,
    generated_voice_id: String,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    duration_secs: Option<f64>,
}

/// The preview as the engine uses it, or `None` when it cannot be used (no id, no audio).
fn into_preview(raw: Value) -> Option<DesignPreview> {
    let raw: RawPreview = serde_json::from_value(raw).ok()?;
    let generated_voice_id = raw.generated_voice_id.trim().to_owned();
    if generated_voice_id.is_empty() {
        return None;
    }
    let audio = decode_audio(&raw.audio_base_64).ok()?;
    let mime = raw
        .media_type
        .map(|mime| mime.trim().to_ascii_lowercase())
        .filter(|mime| {
            mime.strip_prefix("audio/")
                .is_some_and(|rest| !rest.is_empty())
        })
        .unwrap_or_else(|| AUDIO_MIME.to_owned());
    let duration_s = raw
        .duration_secs
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| seconds as f32);
    Some(DesignPreview {
        generated_voice_id,
        audio,
        mime,
        duration_s,
    })
}

/// Asks for voice previews matching `description`.
pub(super) async fn design_previews(
    adapter: &ElevenLabsAdapter,
    key: &SecretString,
    http: &HttpClient,
    description: &str,
    sample_text: Option<&str>,
) -> Result<Vec<DesignPreview>, ProviderError> {
    let description = check_description(description)?;
    let body = match check_sample_text(sample_text)? {
        Some(text) => json!({"voice_description": description, "text": text}),
        // Prefer the text the provider writes for the voice to the one the caller does not have.
        None => json!({"voice_description": description, "auto_generate_text": true}),
    };
    let url = url_with_query(
        &format!("{}/v1/text-to-voice/design", adapter.config().base_url),
        &[("output_format", OUTPUT_FORMAT)],
    )?;

    let request = authorize(
        http.post(&url, adapter.config().request_timeout)
            .json(&body),
        key,
    )?;
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_voice_creation_error).await?;
    let answer: PreviewsResponse = read_json(response, "ElevenLabs", CallKind::Paid).await?;

    let total = answer.previews.len();
    let previews: Vec<DesignPreview> = answer
        .previews
        .into_iter()
        .filter_map(into_preview)
        .collect();
    if previews.len() < total {
        tracing::warn!(
            skipped = total - previews.len(),
            "ElevenLabs returned voice previews without an id or audio: skipped"
        );
    }
    if previews.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from ElevenLabs: the answer carries no usable voice preview",
        ));
    }
    Ok(previews)
}

/// What the created voice is read as (the answer has many more fields).
#[derive(Debug, Deserialize)]
struct CreatedVoice {
    voice_id: String,
}

/// `voice_id` trimmed, when it is not blank; the error never echoes the body.
pub(super) fn checked_voice_id(voice_id: &str) -> Result<String, ProviderError> {
    let voice_id = voice_id.trim();
    if voice_id.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from ElevenLabs: the answer carries no voice id",
        ));
    }
    Ok(voice_id.to_owned())
}

/// Keeps the preview `generated_voice_id` as a voice called `name`.
pub(super) async fn save_designed(
    adapter: &ElevenLabsAdapter,
    key: &SecretString,
    http: &HttpClient,
    generated_voice_id: &str,
    name: &str,
    description: &str,
) -> Result<String, ProviderError> {
    let generated_voice_id = generated_voice_id.trim();
    if generated_voice_id.is_empty() {
        return Err(invalid("the generated voice id is empty".to_owned()));
    }
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("the voice name is empty".to_owned()));
    }
    let description = check_description(description)?;
    let body = json!({
        "voice_name": name,
        "voice_description": description,
        "generated_voice_id": generated_voice_id,
    });
    let url = format!("{}/v1/text-to-voice", adapter.config().base_url);

    let request = authorize(
        http.post(&url, adapter.config().request_timeout)
            .json(&body),
        key,
    )?;
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_voice_creation_error).await?;
    let answer: CreatedVoice = read_json(response, "ElevenLabs", CallKind::Paid).await?;
    checked_voice_id(&answer.voice_id)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_description_is_bounded_in_characters_after_trimming() {
        assert_eq!(check_description(&"a".repeat(20)).unwrap().len(), 20);
        assert_eq!(
            check_description(&"é".repeat(1000))
                .unwrap()
                .chars()
                .count(),
            1000
        );
        assert_eq!(
            check_description(&format!("  {}\n", "a".repeat(20)))
                .unwrap()
                .len(),
            20
        );
        for bad in [
            String::new(),
            "  ".to_owned(),
            "a".repeat(19),
            "a".repeat(1001),
        ] {
            let err = check_description(&bad).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        }
        let err = check_description(&"a".repeat(19)).unwrap_err();
        assert!(
            err.message.contains("19") && err.message.contains("20"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_blank_sample_text_means_none_and_a_given_one_is_bounded() {
        assert_eq!(check_sample_text(None).unwrap(), None);
        assert_eq!(check_sample_text(Some(" \n")).unwrap(), None);
        let text = "t".repeat(100);
        assert_eq!(check_sample_text(Some(&text)).unwrap(), Some(text.as_str()));
        assert!(check_sample_text(Some(&"t".repeat(99))).is_err());
        assert!(check_sample_text(Some(&"t".repeat(1001))).is_err());
        assert!(check_sample_text(Some(&"t".repeat(1000))).is_ok());
    }

    #[test]
    fn a_preview_needs_an_id_and_decodable_audio() {
        let ok = into_preview(json!({
            "audio_base_64": "aGVsbG8=", "generated_voice_id": " id1 ",
            "media_type": "Audio/MPEG", "duration_secs": 1.5, "language": null
        }))
        .unwrap();
        assert_eq!(ok.generated_voice_id, "id1");
        assert_eq!(ok.audio, b"hello");
        assert_eq!(ok.mime, "audio/mpeg");
        assert_eq!(ok.duration_s, Some(1.5));

        for bad in [
            json!({"audio_base_64": "aGVsbG8=", "generated_voice_id": "  "}),
            json!({"audio_base_64": "***", "generated_voice_id": "id1"}),
            json!({"audio_base_64": "", "generated_voice_id": "id1"}),
            json!({"generated_voice_id": "id1"}),
            json!("not an object"),
        ] {
            assert_eq!(into_preview(bad.clone()), None, "{bad}");
        }
    }

    #[test]
    fn a_created_voice_needs_a_non_blank_id() {
        assert_eq!(checked_voice_id(" abc ").unwrap(), "abc");
        let err = checked_voice_id("  ").unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Unknown);
    }
}
