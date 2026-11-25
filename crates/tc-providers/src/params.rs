//! Model parameters as data: how a provider-independent request becomes the JSON body a given
//! model expects, and where its result's media is (contracts/catalog.schema.json, `defaults`,
//! `paramMap`, `outputPath`). No model name appears in code (constitution I): everything comes
//! from the [`ModelSpec`].
//!
//! Rules of [`build_body`]:
//! 1. start from `ModelSpec.defaults` (sent as is);
//! 2. for each generic parameter given, look it up in `paramMap`:
//!    - key absent: the model does not know it, it is **not sent** (an adapter that needs an extra
//!      field inserts it itself into the returned map);
//!    - `null`: explicitly unsupported, skipped silently;
//!    - `"name"`: sets `name`, overriding the default of the same name;
//!    - `"name:int"` / `"name:string"`: same, with the number forced to a JSON integer or to the
//!      JSON string of that integer;
//! 3. `durationS` is first clamped to `limits.minDurationS..=maxDurationS` and rounded up to
//!    `limits.durationStepS` (to whole seconds when the model only takes an integer or a string).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use tc_catalog::ModelSpec;

use crate::error::{ProviderError, ProviderErrorKind};
use crate::types::{
    ImageRequest, MediaPayload, MusicRequest, SfxRequest, VideoRequest, VoiceRequest,
};

/// The generic parameter names (the keys of `paramMap`).
pub mod generic {
    /// Text prompt.
    pub const PROMPT: &str = "prompt";
    /// Reference image URLs (JSON array of strings).
    pub const REFERENCES: &str = "references";
    /// First frame URL.
    pub const START_IMAGE: &str = "startImage";
    /// Duration in seconds (JSON number).
    pub const DURATION_S: &str = "durationS";
    /// Resolution tier (`"720p"`).
    pub const RESOLUTION: &str = "resolution";
    /// Aspect ratio (`"9:16"`).
    pub const ASPECT_RATIO: &str = "aspectRatio";
    /// Ask the model for no sound. Sent as given: no catalog entry maps it today (silent models
    /// carry their own switch in `defaults`, e.g. `generate_audio: false`).
    pub const AUDIO_OFF: &str = "audioOff";
    /// Clip URL (lip-sync).
    pub const VIDEO: &str = "video";
    /// Audio URL (lip-sync).
    pub const AUDIO: &str = "audio";
    /// Voice identifier.
    pub const VOICE_ID: &str = "voiceId";
    /// Text to speak.
    pub const TEXT: &str = "text";
    /// Primary language code (`"fr"`), used by the voice models that take one.
    pub const LANGUAGE: &str = "language";
    /// No vocals (music).
    pub const INSTRUMENTAL: &str = "instrumental";
}

/// The values of a request under their generic names, ready for [`build_body`]. URLs, not local
/// files: the adapter uploads files first. A `null` value counts as "not given".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GenericParams(BTreeMap<String, Value>);

impl GenericParams {
    /// No parameter.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder form of [`GenericParams::insert`].
    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.insert(name, value);
        self
    }

    /// Sets (or replaces) one parameter.
    pub fn insert(&mut self, name: &str, value: impl Into<Value>) {
        self.0.insert(name.to_owned(), value.into());
    }

    /// One parameter.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }

    /// All parameters, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(name, value)| (name.as_str(), value))
    }

    /// Image: prompt, uploaded reference URLs (omitted when empty), aspect ratio.
    #[must_use]
    pub fn for_image(req: &ImageRequest, reference_urls: &[String]) -> Self {
        let mut params = Self::new()
            .with(generic::PROMPT, req.prompt.as_str())
            .with(generic::ASPECT_RATIO, req.aspect_ratio.as_str());
        if !reference_urls.is_empty() {
            params.insert(generic::REFERENCES, json!(reference_urls));
        }
        params
    }

    /// Video: uploaded first frame, prompt, duration, resolution when asked for.
    #[must_use]
    pub fn for_video(req: &VideoRequest, start_image_url: &str) -> Self {
        let mut params = Self::new()
            .with(generic::START_IMAGE, start_image_url)
            .with(generic::PROMPT, req.prompt.as_str())
            .with(generic::DURATION_S, f64::from(req.duration_s));
        if let Some(resolution) = &req.resolution {
            params.insert(generic::RESOLUTION, resolution.as_str());
        }
        params
    }

    /// Lip-sync: uploaded clip and voice track.
    #[must_use]
    pub fn for_lipsync(video_url: &str, audio_url: &str) -> Self {
        Self::new()
            .with(generic::VIDEO, video_url)
            .with(generic::AUDIO, audio_url)
    }

    /// Music: prompt, duration, instrumental flag.
    #[must_use]
    pub fn for_music(req: &MusicRequest) -> Self {
        Self::new()
            .with(generic::PROMPT, req.prompt.as_str())
            .with(generic::DURATION_S, f64::from(req.duration_s))
            .with(generic::INSTRUMENTAL, req.instrumental)
    }

    /// Sound effect: prompt, duration.
    #[must_use]
    pub fn for_sfx(req: &SfxRequest) -> Self {
        Self::new()
            .with(generic::PROMPT, req.prompt.as_str())
            .with(generic::DURATION_S, f64::from(req.duration_s))
    }

    /// Voice: voice id, text, primary language code (`fr` for `fr-FR`).
    #[must_use]
    pub fn for_voice(req: &VoiceRequest) -> Self {
        Self::new()
            .with(generic::VOICE_ID, req.voice_id.as_str())
            .with(generic::TEXT, req.text.as_str())
            .with(generic::LANGUAGE, req.language.primary_language())
    }
}

/// How `paramMap` asks a number to be typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeHint {
    Int,
    String,
}

/// Splits a `paramMap` target (`duration:int`) into the field name and its type hint.
fn split_target<'a>(
    spec: &ModelSpec,
    generic_name: &str,
    target: &'a str,
) -> Result<(&'a str, Option<TypeHint>), ProviderError> {
    match target.rsplit_once(':') {
        None => Ok((target, None)),
        Some((field, "int")) if !field.is_empty() => Ok((field, Some(TypeHint::Int))),
        Some((field, "string")) if !field.is_empty() => Ok((field, Some(TypeHint::String))),
        Some(_) => Err(invalid(
            spec,
            format!(
                "paramMap.{generic_name} = {target:?}: expected \"name\", \"name:int\" or \"name:string\""
            ),
        )),
    }
}

fn invalid(spec: &ModelSpec, message: impl AsRef<str>) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("model {}: {}", spec.key(), message.as_ref()),
    )
}

/// The duration a model will really be asked for: `requested_s` clamped to the model's limits
/// and rounded up to its duration step (to whole seconds when `paramMap.durationS` is typed
/// `:int` or `:string`). The engine uses it to estimate the cost of what will be billed.
#[must_use]
pub fn effective_duration_s(spec: &ModelSpec, requested_s: f64) -> f64 {
    let limits = &spec.limits;
    let mut duration = requested_s;
    if let Some(min) = limits.min_duration_s {
        duration = duration.max(min);
    }
    if let Some(max) = limits.max_duration_s {
        duration = duration.min(max);
    }
    let whole_seconds_only = spec
        .param_map
        .get(generic::DURATION_S)
        .and_then(|target| target.as_deref())
        .is_some_and(|target| target.ends_with(":int") || target.ends_with(":string"));
    let step = limits
        .duration_step_s
        .or_else(|| whole_seconds_only.then_some(1.0))
        .filter(|step| step.is_finite() && *step > 0.0);
    if let Some(step) = step {
        // The small tolerance keeps `5.0000001` (float noise) at 5 instead of jumping to 6.
        let steps = (duration / step - 1e-6).ceil();
        duration = (steps * step * 1e6).round() / 1e6;
        if let Some(max) = limits.max_duration_s {
            duration = duration.min(max);
        }
    }
    duration
}

/// A JSON number, as an integer when it is one (`6`, not `6.0`).
fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

/// A JSON number or a numeric string, as `f64`.
fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

fn typed(
    spec: &ModelSpec,
    generic_name: &str,
    value: &Value,
    hint: Option<TypeHint>,
) -> Result<Value, ProviderError> {
    let Some(hint) = hint else {
        return Ok(value.clone());
    };
    let number = as_number(value).ok_or_else(|| {
        invalid(
            spec,
            format!("parameter {generic_name} must be a number, got {value}"),
        )
    })?;
    let whole = number.round() as i64;
    Ok(match hint {
        TypeHint::Int => json!(whole),
        TypeHint::String => Value::String(whole.to_string()),
    })
}

fn duration_value(
    spec: &ModelSpec,
    value: &Value,
    hint: Option<TypeHint>,
) -> Result<Value, ProviderError> {
    let requested = as_number(value).filter(|d| *d > 0.0).ok_or_else(|| {
        invalid(
            spec,
            format!("durationS must be a positive number, got {value}"),
        )
    })?;
    let effective = effective_duration_s(spec, requested);
    if hint.is_some() {
        typed(spec, generic::DURATION_S, &json!(effective), hint)
    } else {
        Ok(number_value(effective))
    }
}

/// Builds the JSON body for `spec` from its defaults and the given generic parameters (see the
/// module documentation for the rules).
///
/// # Errors
/// `InvalidRequest` when `durationS` or a typed parameter is not a number, or when the catalog
/// entry itself is malformed (`defaults` not an object, unknown `paramMap` type suffix).
pub fn build_body(
    spec: &ModelSpec,
    generic: &GenericParams,
) -> Result<Map<String, Value>, ProviderError> {
    let mut body = match &spec.defaults {
        Value::Object(defaults) => defaults.clone(),
        Value::Null => Map::new(),
        _ => return Err(invalid(spec, "defaults must be a JSON object")),
    };
    for (name, value) in generic.iter() {
        let Some(Some(target)) = spec.param_map.get(name) else {
            continue; // not mapped (not sent) or explicitly unsupported (null)
        };
        if value.is_null() {
            continue;
        }
        let (field, hint) = split_target(spec, name, target)?;
        let value = if name == self::generic::DURATION_S {
            duration_value(spec, value, hint)?
        } else {
            typed(spec, name, value, hint)?
        };
        body.insert(field.to_owned(), value);
    }
    Ok(body)
}

// ---------------------------------------------------------------------------------------------
// Result media
// ---------------------------------------------------------------------------------------------

/// One step of an `outputPath`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
    All,
}

/// Parses `a.b`, `a[0].b`, `images[*].url`, `[0].url`.
fn parse_path(path: &str) -> Option<Vec<Step>> {
    let mut steps = Vec::new();
    for part in path.split('.') {
        let (key, mut brackets) = match part.find('[') {
            Some(at) => part.split_at(at),
            None => (part, ""),
        };
        if key.is_empty() && brackets.is_empty() {
            return None;
        }
        if !key.is_empty() {
            steps.push(Step::Key(key.to_owned()));
        }
        while !brackets.is_empty() {
            let inner = brackets.strip_prefix('[')?;
            let (index, rest) = inner.split_once(']')?;
            steps.push(if index == "*" {
                Step::All
            } else {
                Step::Index(index.parse().ok()?)
            });
            brackets = rest;
        }
    }
    (!steps.is_empty()).then_some(steps)
}

fn resolve<'a>(value: &'a Value, steps: &[Step], found: &mut Vec<&'a Value>) {
    let Some((step, rest)) = steps.split_first() else {
        found.push(value);
        return;
    };
    match step {
        Step::Key(key) => {
            if let Some(next) = value.get(key.as_str()) {
                resolve(next, rest, found);
            }
        }
        Step::Index(index) => {
            if let Some(next) = value.get(*index) {
                resolve(next, rest, found);
            }
        }
        Step::All => {
            if let Some(items) = value.as_array() {
                for item in items {
                    resolve(item, rest, found);
                }
            }
        }
    }
}

fn collect_urls(value: &Value, media: &mut Vec<MediaPayload>) {
    match value {
        Value::String(url) if !url.is_empty() => media.push(MediaPayload::Url(url.clone())),
        // The path stops on a media object (`{url, content_type, ...}`): take its `url`.
        Value::Object(object) => {
            if let Some(Value::String(url)) = object.get("url")
                && !url.is_empty()
            {
                media.push(MediaPayload::Url(url.clone()));
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_urls(item, media);
            }
        }
        _ => {}
    }
}

/// The media URLs found in a provider result by following `path` (`a.b`, `a[0].b`,
/// `images[*].url`). Values that are objects contribute their `url` field. Empty when the path is
/// malformed or leads nowhere.
#[must_use]
pub fn extract_media_at(path: &str, result: &Value) -> Vec<MediaPayload> {
    let Some(steps) = parse_path(path) else {
        tracing::warn!(path, "malformed outputPath in the catalog");
        return Vec::new();
    };
    let mut found = Vec::new();
    resolve(result, &steps, &mut found);
    let mut media = Vec::new();
    for value in found {
        collect_urls(value, &mut media);
    }
    media
}

/// The media of a provider result according to `spec.output_path` (empty without one).
#[must_use]
pub fn extract_media(spec: &ModelSpec, result: &Value) -> Vec<MediaPayload> {
    spec.output_path
        .as_deref()
        .map_or_else(Vec::new, |path| extract_media_at(path, result))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;
    use tc_catalog::Catalog;
    use tc_domain::{LanguageTag, ModelRef, ProviderId, VoiceSettings};

    use super::*;
    use crate::types::LocalFile;

    /// A REAL entry of `catalog/models.json`.
    fn model(provider: &str, model_id: &str) -> ModelSpec {
        let (catalog, _warnings) = Catalog::load(Catalog::embedded(), None);
        let reference = ModelRef::new(ProviderId::new(provider).unwrap(), model_id);
        catalog
            .get(&reference)
            .unwrap_or_else(|| panic!("{provider}/{model_id} is not in the embedded catalog"))
            .clone()
    }

    fn kling() -> ModelSpec {
        model("fal", "kling/v4/image-to-video")
    }
    fn seedance() -> ModelSpec {
        model("fal", "bytedance/seedance-2.5/image-to-video")
    }
    fn wan() -> ModelSpec {
        model("fal", "alibaba/wan-3.0/image-to-video")
    }

    fn video_params(duration_s: f64) -> GenericParams {
        GenericParams::new()
            .with(generic::START_IMAGE, "https://cdn.example/start.png")
            .with(generic::PROMPT, "He walks to the window")
            .with(generic::DURATION_S, duration_s)
    }

    fn body(spec: &ModelSpec, params: &GenericParams) -> Map<String, Value> {
        build_body(spec, params).unwrap()
    }

    // --- Kling 4.0 ---------------------------------------------------------------------

    #[test]
    fn kling_4_maps_start_image_and_sends_an_integer_duration() {
        let body = body(&kling(), &video_params(5.0));
        assert_eq!(body["start_image_url"], "https://cdn.example/start.png");
        assert_eq!(body["prompt"], "He walks to the window");
        assert_eq!(body["duration"], json!(5));
        assert!(body["duration"].is_i64(), "{}", body["duration"]);
        assert_eq!(body["resolution"], "720p", "from the catalog defaults");
        assert!(!body.contains_key("aspect_ratio"));
        assert!(!body.contains_key("generate_audio"));
        assert_eq!(body.len(), 4, "{body:?}");
    }

    #[test]
    fn kling_4_ignores_unsupported_and_unmapped_parameters() {
        let params = video_params(5.0)
            .with(generic::ASPECT_RATIO, "9:16") // paramMap: null
            .with(generic::AUDIO_OFF, true) // paramMap: null
            .with(generic::REFERENCES, json!(["https://cdn.example/r.png"])) // not in paramMap
            .with("seed", 42); // not a generic name at all
        let body = body(&kling(), &params);
        for absent in [
            "aspect_ratio",
            "audio",
            "generate_audio",
            "image_urls",
            "seed",
        ] {
            assert!(!body.contains_key(absent), "{absent} must not be sent");
        }
        assert_eq!(body.len(), 4, "{body:?}");
    }

    #[test]
    fn a_given_resolution_overrides_the_catalog_default() {
        let params = video_params(5.0).with(generic::RESOLUTION, "1080p");
        assert_eq!(body(&kling(), &params)["resolution"], "1080p");
    }

    #[test]
    fn a_duration_below_the_minimum_is_raised_to_it() {
        // Kling 4.0 minimum is 3 s.
        assert_eq!(body(&kling(), &video_params(2.0))["duration"], json!(3));
    }

    #[test]
    fn a_duration_above_the_maximum_is_lowered_to_it() {
        assert_eq!(body(&kling(), &video_params(45.0))["duration"], json!(30));
    }

    #[test]
    fn a_fractional_duration_is_rounded_up_to_the_step() {
        let spec = kling();
        assert_eq!(body(&spec, &video_params(4.2))["duration"], json!(5));
        // f32 noise (5.0 coming from a f32 computation) must not cost an extra second.
        assert_eq!(
            body(&spec, &video_params(5.000_000_1))["duration"],
            json!(5)
        );
        assert_eq!(effective_duration_s(&spec, 2.0), 3.0);
        assert_eq!(effective_duration_s(&spec, 6.5), 7.0);
        assert_eq!(effective_duration_s(&spec, 99.0), 30.0);
    }

    // --- Seedance 2.5 ------------------------------------------------------------------

    #[test]
    fn seedance_2_5_sends_the_duration_as_a_string() {
        let params = video_params(6.0).with(generic::ASPECT_RATIO, "9:16");
        let body = body(&seedance(), &params);
        assert_eq!(body["image_url"], "https://cdn.example/start.png");
        assert_eq!(body["duration"], json!("6"));
        assert_eq!(
            body["generate_audio"],
            json!(false),
            "from the catalog defaults"
        );
        assert_eq!(body["resolution"], "720p");
        assert_eq!(
            body["aspect_ratio"], "auto",
            "aspectRatio is unsupported (null)"
        );
        assert!(!body.contains_key("start_image_url"));
    }

    #[test]
    fn seedance_2_5_clamps_then_stringifies_the_duration() {
        let spec = seedance(); // minimum 4 s
        assert_eq!(body(&spec, &video_params(2.0))["duration"], json!("4"));
        assert_eq!(body(&spec, &video_params(6.2))["duration"], json!("7"));
    }

    // --- Wan 3.0 -----------------------------------------------------------------------

    #[test]
    fn wan_3_keeps_its_silent_vertical_defaults() {
        let body = body(&wan(), &video_params(5.0));
        assert_eq!(body["start_image_url"], "https://cdn.example/start.png");
        assert_eq!(body["aspect_ratio"], "9:16");
        assert_eq!(body["audio"], json!(false));
        assert_eq!(body["resolution"], "720p");
        assert_eq!(body["duration"], json!(5));
        assert!(body["duration"].is_i64());
    }

    #[test]
    fn wan_3_accepts_an_explicit_aspect_ratio_and_enforces_its_minimum() {
        let params = video_params(1.0).with(generic::ASPECT_RATIO, "16:9");
        let body = body(&wan(), &params);
        assert_eq!(
            body["aspect_ratio"], "16:9",
            "a mapped parameter overrides a default"
        );
        assert_eq!(body["duration"], json!(2));
    }

    // --- Images ------------------------------------------------------------------------

    #[test]
    fn nano_banana_pro_edit_sends_references_as_an_array() {
        let spec = model("fal", "fal-ai/nano-banana-pro/edit");
        let params = GenericParams::new()
            .with(generic::PROMPT, "Mr Lonely in his yellow living room")
            .with(generic::ASPECT_RATIO, "9:16")
            .with(
                generic::REFERENCES,
                json!(["https://cdn.example/a.png", "https://cdn.example/b.png"]),
            );
        let body = body(&spec, &params);
        assert_eq!(
            body["image_urls"],
            json!(["https://cdn.example/a.png", "https://cdn.example/b.png"])
        );
        assert_eq!(body["aspect_ratio"], "9:16");
        assert_eq!(body["prompt"], "Mr Lonely in his yellow living room");
        assert_eq!(body["num_images"], json!(1), "defaults are kept");
        assert_eq!(body["resolution"], "1K");
        assert_eq!(body["output_format"], "png");
    }

    #[test]
    fn seedream_has_no_aspect_ratio_parameter_but_a_size_default() {
        let spec = model("fal", "bytedance/seedream/v5.5/edit");
        let params = GenericParams::new()
            .with(generic::PROMPT, "x")
            .with(generic::ASPECT_RATIO, "9:16");
        let body = body(&spec, &params);
        assert!(!body.contains_key("aspect_ratio"));
        assert_eq!(body["image_size"], json!({"width": 1080, "height": 1920}));
    }

    // --- Lip-sync / audio --------------------------------------------------------------

    #[test]
    fn kling_lipsync_maps_video_and_audio_urls() {
        let spec = model("fal", "fal-ai/kling-video/lipsync/audio-to-video");
        let body = body(
            &spec,
            &GenericParams::for_lipsync("https://cdn.example/v.mp4", "https://cdn.example/a.mp3"),
        );
        assert_eq!(body["video_url"], "https://cdn.example/v.mp4");
        assert_eq!(body["audio_url"], "https://cdn.example/a.mp3");
        assert_eq!(body.len(), 2, "{body:?}");
    }

    #[test]
    fn sync_lipsync_keeps_its_default_mode() {
        let spec = model("fal", "fal-ai/sync-lipsync/v2/pro");
        let body = body(&spec, &GenericParams::for_lipsync("v", "a"));
        assert_eq!(body["sync_mode"], "cut_off");
    }

    #[test]
    fn sfx_duration_is_an_integer_within_the_limits() {
        let spec = model("fal", "fal-ai/stable-audio-3/small/sfx/text-to-audio");
        let request = SfxRequest {
            prompt: "door slam".into(),
            duration_s: 0.5,
        };
        let body = body(&spec, &GenericParams::for_sfx(&request)); // minimum is 1 s
        assert_eq!(body["prompt"], "door slam");
        assert_eq!(body["duration"], json!(1));
    }

    #[test]
    fn a_model_without_param_map_gets_only_its_defaults() {
        // OpenRouter text models carry no paramMap: adapters build their own body.
        let spec = model("openrouter", "mistralai/mistral-large-4-0");
        let body = body(&spec, &GenericParams::new().with(generic::PROMPT, "hi"));
        assert_eq!(Value::Object(body), json!({"temperature": 0.9}));
    }

    #[test]
    fn voice_language_follows_the_param_map() {
        let request = VoiceRequest {
            voice_id: "v1".into(),
            text: "Bonjour".into(),
            settings: VoiceSettings::default(),
            language: LanguageTag::new("fr-FR").unwrap(),
        };
        let params = GenericParams::for_voice(&request);
        let flash = body(&model("elevenlabs", "eleven_flash_v2_5"), &params);
        assert_eq!(flash["language_code"], "fr");
        // eleven_multilingual_v2: "language": null -> no language_code.
        let multilingual = body(&model("elevenlabs", "eleven_multilingual_v2"), &params);
        assert!(multilingual.is_empty(), "{multilingual:?}");
    }

    // --- Errors and malformed catalog entries ------------------------------------------

    #[test]
    fn a_non_numeric_duration_is_an_invalid_request() {
        for bad in [json!("soon"), json!(-1), json!(0), json!(true)] {
            let params = video_params(5.0).with(generic::DURATION_S, bad.clone());
            let err = build_body(&kling(), &params).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{bad}");
            assert!(
                err.message.contains("kling/v4/image-to-video"),
                "{}",
                err.message
            );
        }
    }

    #[test]
    fn a_numeric_string_duration_is_accepted() {
        let params = video_params(5.0).with(generic::DURATION_S, "6");
        assert_eq!(body(&kling(), &params)["duration"], json!(6));
    }

    #[test]
    fn an_unknown_type_suffix_in_the_catalog_is_rejected_not_sent() {
        let mut spec = kling();
        spec.param_map
            .insert("durationS".into(), Some("duration:float".into()));
        let err = build_body(&spec, &video_params(5.0)).unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        assert!(err.message.contains("duration:float"), "{}", err.message);
    }

    #[test]
    fn non_object_defaults_are_rejected() {
        let mut spec = kling();
        spec.defaults = json!([1, 2]);
        assert_eq!(
            build_body(&spec, &GenericParams::new()).unwrap_err().kind,
            ProviderErrorKind::InvalidRequest
        );
        spec.defaults = Value::Null;
        assert!(build_body(&spec, &GenericParams::new()).unwrap().is_empty());
    }

    #[test]
    fn null_generic_values_are_treated_as_not_given() {
        let params = video_params(5.0).with(generic::RESOLUTION, Value::Null);
        assert_eq!(body(&kling(), &params)["resolution"], "720p");
    }

    // --- Helpers building generic parameters -------------------------------------------

    #[test]
    fn request_helpers_use_the_generic_names() {
        let start = LocalFile {
            path: PathBuf::from("s.png"),
            blake3: "00".repeat(32),
            mime: "image/png".into(),
        };
        let video = VideoRequest {
            start_image: start,
            prompt: "p".into(),
            duration_s: 4.5,
            resolution: Some("1080p".into()),
        };
        let params = GenericParams::for_video(&video, "https://cdn.example/s.png");
        assert_eq!(
            params.get("startImage"),
            Some(&json!("https://cdn.example/s.png"))
        );
        assert_eq!(params.get("durationS"), Some(&json!(4.5)));
        assert_eq!(params.get("resolution"), Some(&json!("1080p")));

        let image = ImageRequest {
            prompt: "p".into(),
            references: vec![],
            aspect_ratio: "9:16".into(),
            seed: None,
        };
        let no_refs = GenericParams::for_image(&image, &[]);
        assert!(no_refs.get("references").is_none());
        let with_refs = GenericParams::for_image(&image, &["u1".into(), "u2".into()]);
        assert_eq!(with_refs.get("references"), Some(&json!(["u1", "u2"])));

        let music = GenericParams::for_music(&MusicRequest {
            prompt: "jazz".into(),
            duration_s: 30.0,
            instrumental: true,
        });
        assert_eq!(music.get("instrumental"), Some(&json!(true)));
        assert_eq!(music.iter().count(), 3);
    }

    // --- extract_media -----------------------------------------------------------------

    fn urls(media: &[MediaPayload]) -> Vec<&str> {
        media
            .iter()
            .map(|m| match m {
                MediaPayload::Url(url) => url.as_str(),
                MediaPayload::Bytes { .. } => panic!("unexpected bytes"),
            })
            .collect()
    }

    #[test]
    fn extracts_the_image_url_of_nano_banana() {
        let spec = model("fal", "fal-ai/nano-banana-pro/edit");
        let result = json!({
            "images": [{"url": "https://v3.fal.media/files/a.png", "content_type": "image/png",
                        "file_name": "a.png", "file_size": 123}],
            "description": "ok"
        });
        assert_eq!(
            urls(&extract_media(&spec, &result)),
            ["https://v3.fal.media/files/a.png"]
        );
    }

    #[test]
    fn extracts_the_video_url() {
        let result = json!({"video": {"url": "https://v3.fal.media/files/v.mp4"}, "seed": 7});
        assert_eq!(
            urls(&extract_media(&kling(), &result)),
            ["https://v3.fal.media/files/v.mp4"]
        );
        let audio = model("fal", "fal-ai/stable-audio-3/small/sfx/text-to-audio");
        let result = json!({"audio": {"url": "https://v3.fal.media/files/s.wav"}});
        assert_eq!(
            urls(&extract_media(&audio, &result)),
            ["https://v3.fal.media/files/s.wav"]
        );
    }

    #[test]
    fn extracts_every_item_of_a_wildcard_path() {
        let mut spec = model("fal", "fal-ai/nano-banana-pro/edit");
        spec.output_path = Some("images[*].url".into());
        let result = json!({"images": [{"url": "u1"}, {"url": "u2"}, {"nourl": 1}]});
        assert_eq!(urls(&extract_media(&spec, &result)), ["u1", "u2"]);
    }

    #[test]
    fn paths_may_end_on_a_media_object_a_string_or_an_array() {
        let result = json!({
            "video": {"url": "v", "content_type": "video/mp4"},
            "files": ["a", "b"],
            "nested": {"list": [[{"url": "deep"}]]}
        });
        assert_eq!(urls(&extract_media_at("video", &result)), ["v"]);
        assert_eq!(urls(&extract_media_at("video.url", &result)), ["v"]);
        assert_eq!(urls(&extract_media_at("files", &result)), ["a", "b"]);
        assert_eq!(urls(&extract_media_at("files[1]", &result)), ["b"]);
        assert_eq!(
            urls(&extract_media_at("nested.list[0][0].url", &result)),
            ["deep"]
        );
        assert_eq!(
            urls(&extract_media_at("[0].url", &json!([{"url": "root"}]))),
            ["root"]
        );
    }

    #[test]
    fn missing_or_malformed_paths_yield_nothing() {
        let result = json!({"images": [{"url": "u"}], "video": null});
        for path in [
            "images[1].url",
            "images[0].href",
            "nothing.here",
            "video",
            "images[x].url",
            "images[0.url",
            "images..url",
            "",
        ] {
            assert!(extract_media_at(path, &result).is_empty(), "{path:?}");
        }
        let mut spec = kling();
        spec.output_path = None;
        assert!(extract_media(&spec, &json!({"video": {"url": "u"}})).is_empty());
    }
}
