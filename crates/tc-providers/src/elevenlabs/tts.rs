//! Timestamped speech synthesis: `POST /v1/text-to-speech/{voice_id}/with-timestamps`
//! (contracts/provider-adapter.md section 4).
//!
//! The answer is JSON: the audio (`audio_base64`, an mp3 here) and the alignment of every
//! character of the text, which [`super::alignment`] groups into word timings for the
//! subtitles. The call is paid and synchronous: a timeout after the request left is
//! `Ambiguous`, never retried blindly (constitution III).
//!
//! # Cost
//!
//! ElevenLabs bills in characters and states how many in the `character-cost` response header
//! (not documented for this endpoint: when it is missing or unreadable there is simply no
//! usage). The adapter does not price anything: it reports `raw_usage = {"characters": n}` and
//! leaves `reported_cost` empty, since no dollar amount ever comes back. The engine prices the
//! characters with the catalog (`usdMicrosPer1kChars`), or estimates them from the text when
//! the header is absent.

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tc_catalog::ModelSpec;

use super::alignment::word_timings;
use super::{ElevenLabsAdapter, authorize, map_error};
use crate::adapter::CallCtx;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{CallKind, ensure_success_with, read_json, send_classified, url_with_query};
use crate::params::{GenericParams, build_body};
use crate::types::{GenOutput, MediaPayload, Submission, VoiceRequest};

/// The audio format asked for (`output_format`) and its media type.
pub(super) const OUTPUT_FORMAT: &str = "mp3_44100_128";
pub(super) const AUDIO_MIME: &str = "audio/mpeg";
/// Response header with the number of characters billed.
const CHARACTER_COST_HEADER: &str = "character-cost";

/// Decoder of the audio: standard alphabet, padding optional.
const AUDIO_DECODER: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// What the answer is read as. Both alignments stay raw JSON: a malformed one must not make
/// the audio that was paid for unreadable (see [`word_timings`]).
#[derive(Debug, Deserialize)]
struct TimestampedSpeech {
    audio_base64: String,
    #[serde(default)]
    alignment: Option<Value>,
    #[serde(default)]
    normalized_alignment: Option<Value>,
}

/// Synthesizes `req` with `model` and returns the audio and the word timings.
pub(super) async fn submit(
    adapter: &ElevenLabsAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &VoiceRequest,
) -> Result<Submission, ProviderError> {
    check_request(model, req)?;
    let body = request_body(model, req)?;
    let url = url_with_query(
        &format!(
            "{}/v1/text-to-speech/{}/with-timestamps",
            adapter.config().base_url,
            req.voice_id
        ),
        &[("output_format", OUTPUT_FORMAT)],
    )?;

    let request = authorize(
        ctx.http
            .post(&url, adapter.config().request_timeout)
            .json(&body),
        ctx.key,
    )?;
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_error).await?;
    let characters_billed = characters_billed(response.headers());
    let speech: TimestampedSpeech = read_json(response, "ElevenLabs", CallKind::Paid).await?;

    let bytes = decode_audio(&speech.audio_base64)?;
    Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes,
            mime: AUDIO_MIME.to_owned(),
        }],
        word_timings: word_timings(
            speech.alignment.as_ref(),
            speech.normalized_alignment.as_ref(),
        ),
        reported_cost: None,
        raw_usage: characters_billed.map(|characters| json!({ "characters": characters })),
        ..GenOutput::default()
    }))
}

/// Refuses, before any paid call, what the provider would refuse anyway: nothing to say, more
/// characters than the model takes, a voice id that is not an identifier (it goes into the URL
/// path, so it must not be able to change the path).
fn check_request(model: &ModelSpec, req: &VoiceRequest) -> Result<(), ProviderError> {
    let invalid = |message: String| ProviderError::new(ProviderErrorKind::InvalidRequest, message);
    if req.text.trim().is_empty() {
        return Err(invalid("the text to speak is empty".to_owned()));
    }
    if let Some(max_chars) = model.limits.max_chars {
        let characters = req.text.chars().count();
        if characters > usize::try_from(max_chars).unwrap_or(usize::MAX) {
            return Err(invalid(format!(
                "the text has {characters} characters but {} accepts at most {max_chars} characters",
                model.key()
            )));
        }
    }
    let is_identifier = !req.voice_id.is_empty()
        && req
            .voice_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !is_identifier {
        return Err(invalid(
            "the voice id is empty or has characters that a voice id cannot have".to_owned(),
        ));
    }
    Ok(())
}

/// `{text, model_id, voice_settings, language_code?}` on top of the catalog `defaults`. The
/// request's own fields always win over a default of the same name; `language_code` comes from
/// `paramMap.language` (absent or `null` there means the model does not take one).
fn request_body(
    model: &ModelSpec,
    req: &VoiceRequest,
) -> Result<Map<String, Value>, ProviderError> {
    let mut body = build_body(model, &GenericParams::for_voice(req))?;

    // Settings: what the catalog defaults say (e.g. `use_speaker_boost`), then the request's.
    let mut settings = match body.remove("voice_settings") {
        Some(Value::Object(defaults)) => defaults,
        _ => Map::new(),
    };
    settings.insert("stability".to_owned(), setting(req.settings.stability));
    settings.insert(
        "similarity_boost".to_owned(),
        setting(req.settings.similarity),
    );
    settings.insert("style".to_owned(), setting(req.settings.style));
    settings.insert("speed".to_owned(), setting(req.settings.speed));
    settings
        .entry("use_speaker_boost")
        .or_insert(Value::Bool(true));

    body.insert("text".to_owned(), Value::String(req.text.clone()));
    body.insert("model_id".to_owned(), Value::String(model.model_id.clone()));
    body.insert("voice_settings".to_owned(), Value::Object(settings));
    Ok(body)
}

/// A setting as JSON, without the `f32` noise (`0.3_f32` is not sent as `0.30000001192...`).
fn setting(value: f32) -> Value {
    json!((f64::from(value) * 1e4).round() / 1e4)
}

/// Characters billed according to the `character-cost` header, when it is a whole number.
fn characters_billed(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(CHARACTER_COST_HEADER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The audio bytes of `audio_base64`. The error never echoes the text it could not decode.
pub(super) fn decode_audio(encoded: &str) -> Result<Vec<u8>, ProviderError> {
    let unusable = |what: &str| {
        ProviderError::new(
            ProviderErrorKind::Unknown,
            format!("unexpected response from ElevenLabs: {what}"),
        )
    };
    let bytes = AUDIO_DECODER
        .decode(encoded.trim())
        .map_err(|_| unusable("the audio is not valid base64"))?;
    if bytes.is_empty() {
        return Err(unusable("the answer carries no audio"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use reqwest::header::{HeaderMap, HeaderValue};

    use super::*;

    #[test]
    fn settings_are_sent_without_float_noise() {
        assert_eq!(setting(0.3), json!(0.3));
        assert_eq!(setting(0.75), json!(0.75));
        assert_eq!(setting(1.1), json!(1.1));
        assert_eq!(setting(0.0), json!(0.0));
        assert_eq!(setting(1.0), json!(1.0));
    }

    #[test]
    fn the_audio_decoder_accepts_standard_base64_with_or_without_padding() {
        assert_eq!(decode_audio("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_audio("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_audio(" aGVsbG8=\n").unwrap(), b"hello");
        assert!(decode_audio("").is_err());
        assert!(decode_audio("***").is_err());
        // URL-safe characters are not standard base64.
        assert!(decode_audio("a-_b").is_err());
    }

    #[test]
    fn the_character_cost_header_must_be_a_whole_number() {
        let headers = |value: &'static str| {
            let mut map = HeaderMap::new();
            map.insert(CHARACTER_COST_HEADER, HeaderValue::from_static(value));
            map
        };
        assert_eq!(characters_billed(&headers("27")), Some(27));
        assert_eq!(characters_billed(&headers(" 0 ")), Some(0));
        assert_eq!(characters_billed(&headers("2.5")), None);
        assert_eq!(characters_billed(&headers("")), None);
        assert_eq!(characters_billed(&HeaderMap::new()), None);
    }
}
