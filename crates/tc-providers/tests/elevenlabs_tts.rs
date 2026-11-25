//! ElevenLabs timestamped speech synthesis
//! (`POST /v1/text-to-speech/{voice_id}/with-timestamps`) against a wiremock server
//! (constitution IV: no real call). Fixtures: `tests/fixtures/elevenlabs/`.

use std::net::TcpListener;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::{Capability, LanguageTag, Timestamp, VoiceSettings};
use tc_providers::elevenlabs::{ElevenLabsAdapter, ElevenLabsConfig};
use tc_providers::{
    CallCtx, GenOutput, GenRequest, HttpClient, MediaPayload, ProviderAdapter, ProviderError,
    ProviderErrorKind, RemoteHandle, Submission, UploadCache, VoiceRequest,
};
use wiremock::matchers::{header, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "xi-test-key-00112233445566778899";
const VOICE_ID: &str = "21m00Tcm4TlvDq8ikWAM";
const TEXT: &str = "C'est l'heure de 12 coups !";
const SPEECH_PATH: &str = "/v1/text-to-speech/21m00Tcm4TlvDq8ikWAM/with-timestamps";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/elevenlabs/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

/// The mp3 carried (base64) by `tts_with_timestamps_ok.json`.
fn fixture_audio() -> Vec<u8> {
    let body: Value = serde_json::from_str(&fixture("tts_with_timestamps_ok.json")).unwrap();
    STANDARD
        .decode(body["audio_base64"].as_str().unwrap())
        .unwrap()
}

fn json_response(status: u16, body: String) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body, "application/json")
}

/// The recorded success, billed `character-cost: 27`.
fn tts_ok() -> ResponseTemplate {
    json_response(200, fixture("tts_with_timestamps_ok.json")).insert_header("character-cost", "27")
}

/// A model of the catalog, as data: neutral ids, only what the test needs.
fn spec(model_id: &str, extra: Value) -> ModelSpec {
    let mut value = json!({
        "provider": "elevenlabs",
        "modelId": model_id,
        "capability": "Voice",
        "displayName": "test voice model",
        "pricing": {"kind": "PerThousandChars", "usdMicrosPer1kChars": 80000},
    });
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

/// A model that does not take a language code.
fn without_language() -> ModelSpec {
    spec("tts-model-a", json!({"paramMap": {"language": null}}))
}

/// A model that takes the language as `language_code`.
fn with_language() -> ModelSpec {
    spec(
        "tts-model-b",
        json!({"paramMap": {"language": "language_code"}}),
    )
}

fn voice_request(text: &str) -> VoiceRequest {
    VoiceRequest {
        voice_id: VOICE_ID.to_owned(),
        text: text.to_owned(),
        settings: VoiceSettings {
            stability: 0.4,
            similarity: 0.8,
            style: 0.2,
            speed: 1.1,
        },
        language: LanguageTag::new("fr-FR").unwrap(),
    }
}

struct NoUploads;

impl UploadCache for NoUploads {
    fn get(&self, _blake3: &str) -> Option<String> {
        None
    }
    fn put(&self, _blake3: &str, _url: &str, _expires_at: Timestamp) {}
}

fn adapter(server: &MockServer) -> ElevenLabsAdapter {
    ElevenLabsAdapter::new(ElevenLabsConfig::with_base_url(server.uri()))
}

async fn submit_with(
    adapter: &ElevenLabsAdapter,
    key: &str,
    model: &ModelSpec,
    request: GenRequest,
) -> Result<Submission, ProviderError> {
    let http = HttpClient::new().unwrap();
    let key = SecretString::from(key);
    let ctx = CallCtx {
        key: &key,
        http: &http,
        uploads: &NoUploads,
    };
    adapter.submit(&ctx, model, &request).await
}

async fn speak(
    server: &MockServer,
    model: &ModelSpec,
    request: VoiceRequest,
) -> Result<GenOutput, ProviderError> {
    match submit_with(&adapter(server), KEY, model, GenRequest::Voice(request)).await? {
        Submission::Completed(output) => Ok(output),
        Submission::Queued(handle) => panic!("a synchronous provider queued {handle:?}"),
    }
}

/// The JSON body of the only request the server received.
async fn sent_body(server: &MockServer) -> Value {
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "exactly one request expected");
    requests[0].body_json().unwrap()
}

fn words(output: &GenOutput) -> Vec<&str> {
    output
        .word_timings
        .as_ref()
        .expect("word timings")
        .iter()
        .map(|timing| timing.word.as_str())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Success
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn speech_is_requested_as_documented_and_returns_audio_and_word_timings() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SPEECH_PATH))
        .and(query_param("output_format", "mp3_44100_128"))
        .and(header("xi-api-key", KEY))
        .and(header("content-type", "application/json"))
        .respond_with(tts_ok())
        .expect(1)
        .mount(&server)
        .await;

    let output = speak(&server, &without_language(), voice_request(TEXT))
        .await
        .unwrap();

    // The exact body of the contract: no `language_code` for this model.
    assert_eq!(
        sent_body(&server).await,
        json!({
            "text": TEXT,
            "model_id": "tts-model-a",
            "voice_settings": {
                "stability": 0.4,
                "similarity_boost": 0.8,
                "style": 0.2,
                "speed": 1.1,
                "use_speaker_boost": true
            }
        })
    );

    // The audio, decoded.
    assert_eq!(output.media.len(), 1);
    match &output.media[0] {
        MediaPayload::Bytes { bytes, mime } => {
            assert_eq!(mime, "audio/mpeg");
            assert_eq!(bytes, &fixture_audio());
            assert!(bytes.len() > 1000, "a real mp3, not a placeholder");
        }
        other => panic!("expected bytes, got {other:?}"),
    }

    // Words of the ORIGINAL text ("12", not "douze"), punctuation attached.
    assert_eq!(
        words(&output),
        ["C'est", "l'heure", "de", "12", "coups", "!"]
    );
    let timings = output.word_timings.as_ref().unwrap();
    assert!((timings[0].start_s - 0.0).abs() < 1e-4);
    assert!((timings[0].end_s - 0.185).abs() < 1e-4, "{:?}", timings[0]);
    assert!(
        timings
            .windows(2)
            .all(|pair| pair[0].end_s <= pair[1].start_s),
        "{timings:?}"
    );
    let last = timings.last().unwrap();
    assert!(last.end_s > 0.9 && last.end_s <= 1.0, "{last:?}");

    // The provider bills in characters: no dollar amount, the usage carries the characters.
    assert_eq!(output.reported_cost, None);
    assert_eq!(output.raw_usage, Some(json!({"characters": 27})));
    assert_eq!(output.json, None);
}

#[tokio::test]
async fn the_language_code_is_sent_only_when_the_catalog_maps_it() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SPEECH_PATH))
        .respond_with(tts_ok())
        .mount(&server)
        .await;

    speak(&server, &with_language(), voice_request("Salut"))
        .await
        .unwrap();

    let body = sent_body(&server).await;
    assert_eq!(body["language_code"], "fr", "primary subtag of fr-FR");
    assert_eq!(body["model_id"], "tts-model-b");

    let other = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(tts_ok())
        .mount(&other)
        .await;
    speak(&other, &without_language(), voice_request("Salut"))
        .await
        .unwrap();
    assert!(sent_body(&other).await.get("language_code").is_none());

    // A model that says nothing about the language does not get one either.
    let silent = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(tts_ok())
        .mount(&silent)
        .await;
    speak(
        &silent,
        &spec("tts-model-c", json!({})),
        voice_request("Salut"),
    )
    .await
    .unwrap();
    assert!(sent_body(&silent).await.get("language_code").is_none());
}

#[tokio::test]
async fn catalog_defaults_are_sent_but_never_override_the_request() {
    let model = spec(
        "tts-model-d",
        json!({"defaults": {
            "apply_text_normalization": "off",
            "text": "ignored",
            "model_id": "ignored",
            "voice_settings": {"use_speaker_boost": false, "stability": 0.9}
        }}),
    );
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(tts_ok())
        .mount(&server)
        .await;

    speak(&server, &model, voice_request(TEXT)).await.unwrap();

    let body = sent_body(&server).await;
    assert_eq!(body["apply_text_normalization"], "off");
    assert_eq!(body["text"], TEXT);
    assert_eq!(body["model_id"], "tts-model-d");
    assert_eq!(body["voice_settings"]["stability"], 0.4, "the request wins");
    assert_eq!(
        body["voice_settings"]["use_speaker_boost"], false,
        "a catalog default for a field the request does not set is kept"
    );
}

#[tokio::test]
async fn the_normalized_alignment_is_used_when_the_original_is_null() {
    let mut body: Value = serde_json::from_str(&fixture("tts_with_timestamps_ok.json")).unwrap();
    body["alignment"] = Value::Null;
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, body.to_string()))
        .mount(&server)
        .await;

    let output = speak(&server, &without_language(), voice_request(TEXT))
        .await
        .unwrap();

    assert_eq!(
        words(&output),
        ["C'est", "l'heure", "de", "douze", "coups", "!"]
    );
    assert!(!matches!(&output.media[0], MediaPayload::Bytes { bytes, .. } if bytes.is_empty()));
}

#[tokio::test]
async fn without_any_alignment_the_audio_is_still_returned_and_timings_are_absent() {
    // eleven_v3-like answers: alignment null (or missing altogether).
    for body in [
        json!({"audio_base64": STANDARD.encode(b"ID3-audio"), "alignment": null, "normalized_alignment": null}),
        json!({"audio_base64": STANDARD.encode(b"ID3-audio")}),
        // A malformed alignment must never lose the audio that was paid for.
        json!({"audio_base64": STANDARD.encode(b"ID3-audio"),
               "alignment": {"characters": "oops", "character_start_times_seconds": 1},
               "normalized_alignment": [1, 2, 3]}),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                json_response(200, body.to_string()).insert_header("character-cost", "27"),
            )
            .mount(&server)
            .await;

        let output = speak(&server, &without_language(), voice_request(TEXT))
            .await
            .unwrap();

        assert_eq!(output.word_timings, None, "{body}");
        assert_eq!(
            output.media,
            [MediaPayload::Bytes {
                bytes: b"ID3-audio".to_vec(),
                mime: "audio/mpeg".to_owned()
            }]
        );
        assert_eq!(output.raw_usage, Some(json!({"characters": 27})));
    }
}

#[tokio::test]
async fn audio_tags_are_stripped_from_the_word_timings() {
    let text = "[laughs] Bonjour tout le monde !";
    let alignment = json!({
        "characters": text.chars().map(String::from).collect::<Vec<_>>(),
        "character_start_times_seconds": (0..text.chars().count()).map(|i| i as f64 * 0.05).collect::<Vec<_>>(),
        "character_end_times_seconds": (1..=text.chars().count()).map(|i| i as f64 * 0.05).collect::<Vec<_>>(),
    });
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(
            200,
            json!({"audio_base64": STANDARD.encode(b"mp3"), "alignment": alignment, "normalized_alignment": null})
                .to_string(),
        ))
        .mount(&server)
        .await;

    let output = speak(&server, &without_language(), voice_request(text))
        .await
        .unwrap();

    assert_eq!(words(&output), ["Bonjour", "tout", "le", "monde", "!"]);
}

#[tokio::test]
async fn the_character_cost_header_is_the_usage_when_it_is_a_whole_number() {
    for (header_value, expected) in [
        (Some("27"), Some(json!({"characters": 27}))),
        (Some(" 1250 "), Some(json!({"characters": 1250}))),
        (Some("not a number"), None),
        (Some("-3"), None),
        (None, None),
    ] {
        let server = MockServer::start().await;
        let mut response = json_response(200, fixture("tts_with_timestamps_ok.json"));
        if let Some(value) = header_value {
            response = response.insert_header("character-cost", value);
        }
        Mock::given(method("POST"))
            .respond_with(response)
            .mount(&server)
            .await;

        let output = speak(&server, &without_language(), voice_request(TEXT))
            .await
            .unwrap();

        assert_eq!(output.raw_usage, expected, "header {header_value:?}");
        assert_eq!(output.reported_cost, None);
    }
}

#[tokio::test]
async fn every_voice_model_of_the_embedded_catalog_is_called_as_its_entry_says() {
    let (catalog, _warnings) = Catalog::load_embedded(None);
    let models: Vec<&ModelSpec> = catalog
        .for_capability(Capability::Voice)
        .filter(|model| model.provider.as_str() == "elevenlabs")
        .collect();
    assert!(
        !models.is_empty(),
        "the catalog has ElevenLabs voice models"
    );

    for model in models {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_regex(r"^/v1/text-to-speech/[^/]+/with-timestamps$"))
            .respond_with(tts_ok())
            .mount(&server)
            .await;

        speak(&server, model, voice_request("Salut"))
            .await
            .unwrap_or_else(|err| panic!("{}: {err}", model.key()));

        let body = sent_body(&server).await;
        assert_eq!(body["model_id"], model.model_id.as_str());
        let maps_language = matches!(model.param_map.get("language"), Some(Some(_)));
        assert_eq!(
            body.get("language_code").is_some(),
            maps_language,
            "{}: language_code follows paramMap.language",
            model.key()
        );
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP errors (contracts/provider-adapter.md section 4)
// ---------------------------------------------------------------------------------------------

async fn failing(status: u16, body: String, retry_after: Option<&str>) -> ProviderError {
    let server = MockServer::start().await;
    let mut response = json_response(status, body);
    if let Some(seconds) = retry_after {
        response = response.insert_header("retry-after", seconds);
    }
    Mock::given(method("POST"))
        .and(path(SPEECH_PATH))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    speak(&server, &without_language(), voice_request(TEXT))
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_402_insufficient_credits_is_no_credit() {
    let err = failing(402, fixture("tts_402.json"), None).await;

    assert_eq!(err.kind, ProviderErrorKind::NoCredit, "{err}");
    assert_eq!(err.http_status, Some(402));
    assert_eq!(err.provider_code.as_deref(), Some("insufficient_credits"));
    assert!(
        err.message.contains("12 credits remaining"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn the_legacy_401_quota_exceeded_is_no_credit_too() {
    let err = failing(401, fixture("tts_401_quota.json"), None).await;

    assert_eq!(err.kind, ProviderErrorKind::NoCredit, "{err}");
    assert_eq!(err.http_status, Some(401));
    assert_eq!(err.provider_code.as_deref(), Some("quota_exceeded"));
}

#[tokio::test]
async fn a_422_validation_array_is_an_invalid_request_with_readable_causes() {
    let err = failing(422, fixture("tts_422.json"), None).await;

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert_eq!(err.http_status, Some(422));
    assert!(
        err.message
            .contains("body.voice_settings.speed: Input should be less than or equal to 1.2"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("body.text: Field required"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn a_429_concurrent_limit_is_rate_limited_with_the_retry_after_delay() {
    let err = failing(429, fixture("tts_429.json"), Some("3")).await;

    assert_eq!(
        err.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(3)
        },
        "{err}"
    );
    assert_eq!(
        err.provider_code.as_deref(),
        Some("concurrent_limit_exceeded")
    );
    assert!(err.kind.auto_retryable());

    let without_delay = failing(429, fixture("tts_429.json"), None).await;
    assert_eq!(
        without_delay.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: None
        }
    );
}

#[tokio::test]
async fn other_statuses_follow_the_contract_table() {
    let cases = [
        (
            401,
            json!({"detail": {"type": "authentication_error", "code": "invalid_api_key", "message": "Invalid API key", "status": "invalid_api_key"}}),
            ProviderErrorKind::InvalidKey,
        ),
        (
            403,
            json!({"detail": {"status": "missing_permissions", "message": "The API key is missing the permission text_to_speech"}}),
            ProviderErrorKind::InvalidKey,
        ),
        (
            404,
            json!({"detail": {"status": "voice_not_found", "message": "A voice with the voice_id abc was not found."}}),
            ProviderErrorKind::InvalidRequest,
        ),
        (
            400,
            json!({"detail": {"status": "text_too_long", "message": "Text too long"}}),
            ProviderErrorKind::InvalidRequest,
        ),
        (
            500,
            json!({"detail": {"status": "internal_error", "message": "oops"}}),
            ProviderErrorKind::Transient,
        ),
        (
            503,
            json!({"detail": {"status": "system_busy", "message": "busy"}}),
            ProviderErrorKind::Transient,
        ),
    ];
    for (status, body, kind) in cases {
        let err = failing(status, body.to_string(), None).await;
        assert_eq!(err.kind, kind, "status {status}: {err}");
        assert_eq!(err.http_status, Some(status));
    }
}

// ---------------------------------------------------------------------------------------------
// Network failures: a paid request that may have been billed is never retried blindly
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_timeout_after_the_request_was_sent_is_ambiguous() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SPEECH_PATH))
        .respond_with(tts_ok().set_delay(Duration::from_millis(1500)))
        .expect(1)
        .mount(&server)
        .await;
    let adapter = ElevenLabsAdapter::new(
        ElevenLabsConfig::with_base_url(server.uri())
            .with_request_timeout(Duration::from_millis(200)),
    );

    let err = submit_with(
        &adapter,
        KEY,
        &without_language(),
        GenRequest::Voice(voice_request(TEXT)),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Ambiguous, "{err}");
    assert!(!err.kind.auto_retryable());
    assert!(!err.message.contains(KEY), "{}", err.message);
}

#[tokio::test]
async fn an_unreachable_server_is_transient_because_nothing_was_sent() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let adapter = ElevenLabsAdapter::new(ElevenLabsConfig::with_base_url(format!(
        "http://127.0.0.1:{port}"
    )));

    let err = submit_with(
        &adapter,
        KEY,
        &without_language(),
        GenRequest::Voice(voice_request(TEXT)),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
    assert!(!err.message.contains(KEY), "{}", err.message);
}

#[test]
fn the_default_request_timeout_is_generous_and_configurable() {
    let config = ElevenLabsConfig::default();
    assert!(config.request_timeout >= Duration::from_secs(60));
    let short = config.with_request_timeout(Duration::from_secs(5));
    assert_eq!(short.request_timeout, Duration::from_secs(5));
}

// ---------------------------------------------------------------------------------------------
// Bad answers and bad requests
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_audio_that_cannot_be_decoded_is_an_unknown_error_without_echoing_the_body() {
    for body in [
        json!({"audio_base64": "***not base64***"}),
        json!({"audio_base64": ""}),
        json!({"alignment": null}),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(json_response(200, body.to_string()))
            .mount(&server)
            .await;

        let err = speak(&server, &without_language(), voice_request(TEXT))
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{body}: {err}");
        assert!(!err.message.contains("***"), "{}", err.message);
    }
}

#[tokio::test]
async fn invalid_requests_are_refused_before_anything_is_sent() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(tts_ok())
        .mount(&server)
        .await;

    let too_long = spec("tts-model-e", json!({"limits": {"maxChars": 10}}));
    let mut cases = vec![
        (without_language(), voice_request(""), "text"),
        (without_language(), voice_request("  \n "), "text"),
        (
            too_long,
            voice_request("Ceci dépasse dix caractères"),
            "10 characters",
        ),
    ];
    for bad_id in ["", "../v1/user", "abc/def", "a b", "x?y=1"] {
        let mut request = voice_request(TEXT);
        request.voice_id = bad_id.to_owned();
        cases.push((without_language(), request, "voice id"));
    }
    for (model, request, fragment) in cases {
        let err = speak(&server, &model, request.clone()).await.unwrap_err();
        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{request:?}: {err}"
        );
        assert!(
            err.message.contains(fragment),
            "{request:?}: expected {fragment:?} in {:?}",
            err.message
        );
    }

    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "no paid request for a request that cannot succeed"
    );
}

#[tokio::test]
async fn the_character_limit_counts_characters_not_bytes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(tts_ok())
        .mount(&server)
        .await;
    let model = spec("tts-model-f", json!({"limits": {"maxChars": 5}}));

    // Five characters, ten bytes.
    speak(&server, &model, voice_request("éééèè"))
        .await
        .unwrap();
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    let opaque = "opaque-elevenlabs-key-99aa88bb77";
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(
            401,
            json!({"detail": {"status": "invalid_api_key",
                "message": format!("the key {opaque} is wrong")}})
            .to_string(),
        ))
        .mount(&server)
        .await;

    let err = submit_with(
        &adapter(&server),
        opaque,
        &without_language(),
        GenRequest::Voice(voice_request(TEXT)),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    assert!(!err.message.contains(opaque), "{}", err.message);
    assert!(!err.to_string().contains(opaque));
    assert!(!format!("{err:?}").contains(opaque));
}

// ---------------------------------------------------------------------------------------------
// Capabilities and the synchronous contract
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_request_of_another_capability_is_refused() {
    let server = MockServer::start().await;
    let request = GenRequest::Text(tc_providers::TextRequest {
        system: "s".to_owned(),
        user: "u".to_owned(),
        schema_name: "n".to_owned(),
        json_schema: json!({}),
        max_output_tokens: 10,
    });

    let err = submit_with(&adapter(&server), KEY, &without_language(), request)
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn poll_and_cancel_are_not_supported_by_a_synchronous_provider() {
    let server = MockServer::start().await;
    let adapter = adapter(&server);
    let http = HttpClient::new().unwrap();
    let key = SecretString::from(KEY);
    let ctx = CallCtx {
        key: &key,
        http: &http,
        uploads: &NoUploads,
    };
    let handle = RemoteHandle {
        request_id: "r".to_owned(),
        status_url: format!("{}/status", server.uri()),
        response_url: format!("{}/response", server.uri()),
        cancel_url: None,
    };

    let poll = adapter
        .poll(&ctx, &without_language(), &handle)
        .await
        .unwrap_err();
    let cancel = adapter.cancel(&ctx, &handle).await.unwrap_err();

    for err in [poll, cancel] {
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
        assert!(err.message.contains("synchronous"), "{}", err.message);
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
