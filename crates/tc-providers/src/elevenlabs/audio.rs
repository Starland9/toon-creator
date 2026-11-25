//! What `Sfx` and `Music` share: both are one paid, synchronous `POST` that answers with the
//! audio itself (no JSON, no job to follow).
//!
//! Like the speech synthesis, the call is `CallKind::Paid`: a failure after the request left
//! the machine (timeout included, the body read comprised) is `Ambiguous`, never retried
//! blindly (constitution III). Nothing is priced here: no dollar amount comes back, the engine
//! prices the duration with the catalog (`effective_duration_s` tells it what is billed).
//! The total time allowed is [`super::ElevenLabsConfig::request_timeout`], like for the voice.

use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde_json::{Map, Value};
use tc_catalog::ModelSpec;

use super::tts::{AUDIO_MIME, OUTPUT_FORMAT};
use super::{ElevenLabsAdapter, authorize, map_error};
use crate::adapter::CallCtx;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{
    CallKind, classify_transport_error, ensure_success_with, send_classified, url_with_query,
};
use crate::params::{GenericParams, build_body, effective_duration_s};
use crate::types::{GenOutput, MediaPayload, Submission};

fn invalid(message: String) -> ProviderError {
    ProviderError::new(ProviderErrorKind::InvalidRequest, message)
}

/// Refuses, before any paid call, a prompt that is empty.
pub(super) fn check_prompt(prompt: &str, what: &str) -> Result<(), ProviderError> {
    if prompt.trim().is_empty() {
        return Err(invalid(format!("the {what} description is empty")));
    }
    Ok(())
}

/// The duration to ask for, in seconds and whole milliseconds: `requested_s` clamped to the
/// limits of the catalog entry, then to the bounds `api_bounds` the provider documents (so that a
/// catalog without limits, or with wider ones, never makes a paid call that is refused).
///
/// # Errors
/// `InvalidRequest` when `requested_s` is not a positive number.
pub(super) fn duration_s(
    model: &ModelSpec,
    requested_s: f32,
    (min_s, max_s): (f64, f64),
) -> Result<f64, ProviderError> {
    let requested = f64::from(requested_s);
    if !requested.is_finite() || requested <= 0.0 {
        return Err(invalid(format!(
            "the duration must be a positive number of seconds, got {requested_s}"
        )));
    }
    let effective = effective_duration_s(model, requested).clamp(min_s, max_s);
    Ok((effective * 1000.0).round() / 1000.0)
}

/// The body to start from: the catalog `defaults` as they are (empty when there are none). The
/// adapter then sets its own fields on top, so a default can never replace the request.
///
/// # Errors
/// `InvalidRequest` when the entry's `defaults` is not a JSON object.
pub(super) fn default_body(model: &ModelSpec) -> Result<Map<String, Value>, ProviderError> {
    build_body(model, &GenericParams::new())
}

/// The media type of the answer: the one the server states when it is an audio type, else mp3
/// (what was asked for).
fn audio_mime(headers: &HeaderMap) -> String {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| value.strip_prefix("audio/").is_some_and(|s| !s.is_empty()))
        .unwrap_or_else(|| AUDIO_MIME.to_owned())
}

/// Posts `body` to `path` (`/v1/...`) and returns the audio of the answer.
pub(super) async fn post_for_audio(
    adapter: &ElevenLabsAdapter,
    ctx: &CallCtx<'_>,
    path: &str,
    body: &Map<String, Value>,
) -> Result<Submission, ProviderError> {
    let url = url_with_query(
        &format!("{}{path}", adapter.config().base_url),
        &[("output_format", OUTPUT_FORMAT)],
    )?;
    let request = authorize(
        ctx.http
            .post(&url, adapter.config().request_timeout)
            .json(body),
        ctx.key,
    )?;
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_error).await?;
    let mime = audio_mime(response.headers());
    // Read after the request was sent: a failure here is classified as a paid call's.
    let bytes = response
        .bytes()
        .await
        .map_err(|err| classify_transport_error(err, CallKind::Paid))?;
    if bytes.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from ElevenLabs: the answer carries no audio",
        ));
    }
    Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: bytes.to_vec(),
            mime,
        }],
        ..GenOutput::default()
    }))
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    fn headers(content_type: Option<&'static str>) -> HeaderMap {
        let mut map = HeaderMap::new();
        if let Some(value) = content_type {
            map.insert(CONTENT_TYPE, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn the_media_type_is_the_stated_audio_type_or_mp3() {
        assert_eq!(audio_mime(&headers(Some("audio/mpeg"))), "audio/mpeg");
        assert_eq!(audio_mime(&headers(Some("audio/wav"))), "audio/wav");
        assert_eq!(
            audio_mime(&headers(Some(" Audio/MPEG ; charset=binary"))),
            "audio/mpeg"
        );
        for other in ["application/json", "application/octet-stream", "audio/", ""] {
            assert_eq!(audio_mime(&headers(Some(other))), "audio/mpeg", "{other:?}");
        }
        assert_eq!(audio_mime(&headers(None)), "audio/mpeg");
    }

    #[test]
    fn a_blank_prompt_is_refused() {
        assert!(check_prompt("a boing", "sound effect").is_ok());
        for blank in ["", "  ", "\n\t"] {
            let err = check_prompt(blank, "sound effect").unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
            assert!(err.message.contains("sound effect"), "{}", err.message);
        }
    }
}
