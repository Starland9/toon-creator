//! Speech synthesis: `POST /synthese` (free).
//!
//! The request is JSON (`Content-Type: application/json`, which `reqwest` sets; no `Origin`, the
//! service refuses browsers) and has **no** `sortie`: without it the answer *is* the audio (WAV
//! here) and the header `X-Duree` tells its length in seconds. With `sortie` the service would
//! write a file on its own disk and answer JSON, which is of no use to the application.
//!
//! The call is free, so a failure after the request left is `Transient` and never `Ambiguous`: a
//! retry costs time, not money. The first call of an engine is slow (it loads), hence the long
//! request timeout (180 s by default).

use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde_json::{Map, Value, json};
use tc_catalog::ModelSpec;
use tc_domain::UsdMicros;

use super::voice_id::{Engine, Voice, check_description, ming_language, parse_voice_id};
use super::{VoixAdapter, map_error, send_free};
use crate::adapter::CallCtx;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{CallKind, HttpClient, classify_transport_error, ensure_success_with};
use crate::params::{GenericParams, build_body};
use crate::types::{GenOutput, MediaPayload, Submission, VoiceRequest, sniff_mime};

/// The audio format asked for.
const FORMAT: &str = "wav";
/// Response header with the length of the audio, in seconds.
const DURATION_HEADER: &str = "x-duree";
/// Speeds the service accepts (`GET /voix`, `vitesse`).
const SPEED_RANGE: (f64, f64) = (0.5, 2.0);
/// Fields of the body that depend on the voice, or that the adapter owns: a catalog default of
/// the same name must never mix with them.
const OWNED_FIELDS: &[&str] = &[
    "texte",
    "moteur",
    "voix",
    "style",
    "description",
    "langue",
    "vitesse",
    "format",
    "sortie",
];

/// What a synthesis gave back.
pub(super) struct Speech {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub duration_s: Option<f64>,
}

fn invalid(message: String) -> ProviderError {
    ProviderError::new(ProviderErrorKind::InvalidRequest, message)
}

/// Synthesizes `req` with `model`.
pub(super) async fn submit(
    adapter: &VoixAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    req: &VoiceRequest,
) -> Result<Submission, ProviderError> {
    let (engine, body) = request_body(model, req)?;
    let speech = synthesize(adapter, ctx.http, body).await?;
    Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: speech.bytes,
            mime: speech.mime,
        }],
        // Free: the catalog price is zero too. Said explicitly, so that the ledger records a
        // known cost rather than an estimate.
        reported_cost: Some(UsdMicros::ZERO),
        raw_usage: Some(usage(engine, speech.duration_s)),
        ..GenOutput::default()
    }))
}

/// `{"engine": "ming", "duration_s": 2.48}` (no duration when the service gave none).
fn usage(engine: Engine, duration_s: Option<f64>) -> Value {
    let mut usage = json!({ "engine": engine.as_str() });
    if let (Some(duration), Some(map)) = (duration_s, usage.as_object_mut()) {
        map.insert("duration_s".to_owned(), json!(duration));
    }
    usage
}

/// Refuses, before any call, a request the service would refuse or that does not belong to
/// `model`, and builds the JSON body.
fn request_body(
    model: &ModelSpec,
    req: &VoiceRequest,
) -> Result<(Engine, Map<String, Value>), ProviderError> {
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
    let voice = parse_voice_id(&req.voice_id)?;
    let engine = voice.engine();
    if model.model_id != engine.as_str() {
        return Err(invalid(format!(
            "the voice {:?} is spoken by the {} engine, not by {}",
            req.voice_id,
            engine.as_str(),
            model.key()
        )));
    }

    // The catalog defaults first, then what this adapter owns on top.
    let mut body = build_body(model, &GenericParams::new())?;
    for field in OWNED_FIELDS {
        body.remove(*field);
    }
    body.insert("texte".to_owned(), Value::String(req.text.clone()));
    body.insert(
        "moteur".to_owned(),
        Value::String(engine.as_str().to_owned()),
    );
    match voice {
        Voice::Voxtral(name) => {
            body.insert("voix".to_owned(), Value::String(name.to_owned()));
        }
        Voice::MingStyle(name) => {
            body.insert("style".to_owned(), Value::String(name.to_owned()));
            body.insert("langue".to_owned(), json!(ming_language(&req.language)?));
        }
        Voice::MingDescription(text) => {
            body.insert("description".to_owned(), Value::String(text.to_owned()));
            body.insert("langue".to_owned(), json!(ming_language(&req.language)?));
        }
    }
    body.insert("vitesse".to_owned(), speed(req.settings.speed));
    body.insert("format".to_owned(), Value::String(FORMAT.to_owned()));
    Ok((engine, body))
}

/// The speed to send: inside what the service accepts, without the `f32` noise (`1.1_f32` is
/// not sent as `1.100000023841858`). A speed that is not a number is the normal one.
fn speed(requested: f32) -> Value {
    let requested = f64::from(requested);
    let speed = if requested.is_finite() {
        requested.clamp(SPEED_RANGE.0, SPEED_RANGE.1)
    } else {
        1.0
    };
    json!((speed * 1e4).round() / 1e4)
}

/// The body of a synthesis of `text` by Ming with a voice described by `description` (what
/// listening to a described voice sends): `langue` is the service default, French.
pub(super) fn description_body(
    description: &str,
    text: &str,
    language: &str,
) -> Result<Map<String, Value>, ProviderError> {
    let description = check_description(description)?;
    if text.trim().is_empty() {
        return Err(invalid("the text to speak is empty".to_owned()));
    }
    let mut body = Map::new();
    body.insert("texte".to_owned(), Value::String(text.to_owned()));
    body.insert("moteur".to_owned(), json!(Engine::Ming.as_str()));
    body.insert(
        "description".to_owned(),
        Value::String(description.to_owned()),
    );
    body.insert("langue".to_owned(), json!(language));
    body.insert("format".to_owned(), json!(FORMAT));
    Ok(body)
}

/// Posts `body` to `/synthese` and reads the audio of the answer.
pub(super) async fn synthesize(
    adapter: &VoixAdapter,
    http: &HttpClient,
    body: Map<String, Value>,
) -> Result<Speech, ProviderError> {
    let url = format!("{}/synthese", adapter.config().base_url);
    let request = http
        .post(&url, adapter.config().request_timeout)
        .json(&Value::Object(body));
    let response = send_free(adapter, request).await?;
    let response = ensure_success_with(response, map_error).await?;

    let duration_s = duration(response.headers());
    let is_json = content_type(response.headers()).is_some_and(|value| value.contains("json"));
    // Read after the request was sent: a failure here is a free call's too.
    let bytes = response
        .bytes()
        .await
        .map_err(|err| classify_transport_error(err, CallKind::Free))?;
    if is_json {
        // `sortie` set, or an error in a 200: either way there is no audio to take.
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from the voice service: JSON where the audio was expected",
        ));
    }
    if bytes.is_empty() {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from the voice service: the answer carries no audio",
        ));
    }
    let head = &bytes[..bytes.len().min(16)];
    Ok(Speech {
        mime: sniff_mime(head, Some(FORMAT)).to_owned(),
        bytes: bytes.to_vec(),
        duration_s,
    })
}

fn content_type(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    Some(value.split(';').next()?.trim().to_ascii_lowercase())
}

/// Seconds of audio according to `X-Duree`, when it is a number that is not negative.
fn duration(headers: &HeaderMap) -> Option<f64> {
    let seconds: f64 = headers
        .get(DURATION_HEADER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;
    use serde_json::json;
    use tc_domain::{LanguageTag, VoiceSettings};

    use super::*;

    fn spec(model_id: &str, extra: Value) -> ModelSpec {
        let mut value = json!({
            "provider": "voix",
            "modelId": model_id,
            "capability": "Voice",
            "displayName": "test voice model",
            "pricing": {"kind": "PerThousandChars", "usdMicrosPer1kChars": 0},
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    fn request(voice_id: &str, language: &str, speed: f32) -> VoiceRequest {
        VoiceRequest {
            voice_id: voice_id.to_owned(),
            text: "Bonjour".to_owned(),
            settings: VoiceSettings {
                speed,
                ..VoiceSettings::default()
            },
            language: LanguageTag::new(language).unwrap(),
        }
    }

    #[test]
    fn the_speed_is_clamped_and_sent_without_float_noise() {
        assert_eq!(speed(1.1), json!(1.1));
        assert_eq!(speed(0.85), json!(0.85));
        assert_eq!(speed(1.0), json!(1.0));
        assert_eq!(speed(0.0), json!(0.5));
        assert_eq!(speed(9.0), json!(2.0));
        assert_eq!(speed(f32::NAN), json!(1.0));
        assert_eq!(speed(f32::INFINITY), json!(1.0));
    }

    #[test]
    fn the_catalog_defaults_never_replace_the_voice_nor_ask_for_a_file() {
        let model = spec(
            "voxtral",
            json!({"defaults": {"brut": true, "voix": "fr_male", "sortie": "/tmp/x.wav", "style": "claude"}}),
        );
        let (engine, body) =
            request_body(&model, &request("voxtral:fr_female", "fr-FR", 1.0)).unwrap();
        assert_eq!(engine, Engine::Voxtral);
        assert_eq!(
            Value::Object(body),
            json!({
                "brut": true,
                "texte": "Bonjour",
                "moteur": "voxtral",
                "voix": "fr_female",
                "vitesse": 1.0,
                "format": "wav",
            })
        );
    }

    #[test]
    fn a_voice_of_the_other_engine_is_refused() {
        let voxtral = spec("voxtral", json!({}));
        let ming = spec("ming", json!({}));
        for (model, voice_id) in [
            (&voxtral, "ming:style:claude"),
            (&voxtral, "ming:description:grave"),
            (&ming, "voxtral:fr_female"),
        ] {
            let err = request_body(model, &request(voice_id, "fr-FR", 1.0)).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
            assert!(err.message.contains(voice_id), "{}", err.message);
        }
        assert!(request_body(&ming, &request("ming:style:claude", "fr-FR", 1.0)).is_ok());
    }

    #[test]
    fn the_text_limit_of_the_catalog_is_honoured_when_there_is_one() {
        let model = spec("voxtral", json!({"limits": {"maxChars": 5}}));
        let err = request_body(&model, &request("voxtral:fr_female", "fr-FR", 1.0)).unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        assert!(err.message.contains('5'), "{}", err.message);
    }

    #[test]
    fn a_listening_body_has_a_description_and_no_speed() {
        let body = description_body("  voix grave ", "Bonjour", "fr").unwrap();
        assert_eq!(
            Value::Object(body),
            json!({
                "texte": "Bonjour",
                "moteur": "ming",
                "description": "voix grave",
                "langue": "fr",
                "format": "wav",
            })
        );
        assert!(description_body(" ", "Bonjour", "fr").is_err());
        assert!(description_body("voix grave", "  ", "fr").is_err());
    }

    #[test]
    fn the_duration_header_must_be_a_positive_number() {
        let headers = |value: &'static str| {
            let mut map = HeaderMap::new();
            map.insert(DURATION_HEADER, HeaderValue::from_static(value));
            map
        };
        assert_eq!(duration(&headers("2.48")), Some(2.48));
        assert_eq!(duration(&headers(" 3 ")), Some(3.0));
        assert_eq!(duration(&headers("0")), Some(0.0));
        for bad in ["", "-1", "abc", "NaN", "inf"] {
            assert_eq!(duration(&headers(bad)), None, "{bad:?}");
        }
        assert_eq!(duration(&HeaderMap::new()), None);
    }

    #[test]
    fn the_usage_names_the_engine_and_the_duration_when_known() {
        assert_eq!(
            usage(Engine::Ming, Some(1.5)),
            json!({"engine": "ming", "duration_s": 1.5})
        );
        assert_eq!(usage(Engine::Voxtral, None), json!({"engine": "voxtral"}));
    }
}
