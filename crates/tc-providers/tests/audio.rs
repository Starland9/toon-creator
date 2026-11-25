//! ElevenLabs `Sfx` (`POST /v1/sound-generation`) and `Music` (`POST /v1/music`) against a
//! wiremock server (constitution IV: no real call). Both answer with the audio itself, not JSON.
//! Fixtures: `tests/fixtures/elevenlabs/` (`sfx_ok.mp3`, `music_ok.mp3`: 1 s mp3s generated with
//! ffmpeg, plus the shared error bodies).

use std::net::TcpListener;
use std::time::Duration;

use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::Capability;
use tc_providers::elevenlabs::{ElevenLabsAdapter, ElevenLabsConfig};
use tc_providers::{
    CallCtx, GenOutput, GenRequest, HttpClient, MediaPayload, MusicRequest, ProviderAdapter,
    ProviderError, ProviderErrorKind, SfxRequest, Submission, UploadCache,
};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "xi-test-key-00112233445566778899";
const SFX_PATH: &str = "/v1/sound-generation";
const MUSIC_PATH: &str = "/v1/music";
const SFX_PROMPT: &str = "A cartoon boing, then a slide whistle";
const MUSIC_PROMPT: &str = "Playful pizzicato strings, light and bouncy";

fn fixture_bytes(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/elevenlabs/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

fn fixture(name: &str) -> String {
    String::from_utf8(fixture_bytes(name)).unwrap()
}

fn json_response(status: u16, body: String) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body, "application/json")
}

/// The two capabilities, which differ by path, body and request type only.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Sfx,
    Music,
}

const KINDS: [Kind; 2] = [Kind::Sfx, Kind::Music];

impl Kind {
    fn path(self) -> &'static str {
        match self {
            Self::Sfx => SFX_PATH,
            Self::Music => MUSIC_PATH,
        }
    }

    fn capability(self) -> Capability {
        match self {
            Self::Sfx => Capability::Sfx,
            Self::Music => Capability::Music,
        }
    }

    fn audio_fixture(self) -> &'static str {
        match self {
            Self::Sfx => "sfx_ok.mp3",
            Self::Music => "music_ok.mp3",
        }
    }

    fn audio(self) -> Vec<u8> {
        fixture_bytes(self.audio_fixture())
    }

    fn model_id(self) -> &'static str {
        match self {
            Self::Sfx => "sfx-model-a",
            Self::Music => "music-model-a",
        }
    }

    /// A model of this capability with the limits of the embedded catalog.
    fn model(self) -> ModelSpec {
        let limits = match self {
            Self::Sfx => json!({"minDurationS": 0.5, "maxDurationS": 30}),
            Self::Music => json!({"minDurationS": 3, "maxDurationS": 600}),
        };
        self.spec(json!({"limits": limits}))
    }

    fn spec(self, extra: Value) -> ModelSpec {
        let mut value = json!({
            "provider": "elevenlabs",
            "modelId": self.model_id(),
            "capability": match self { Self::Sfx => "Sfx", Self::Music => "Music" },
            "displayName": "test audio model",
            "pricing": {"kind": "PerSecond", "usdMicrosPerSecond": 2000},
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    fn request(self, duration_s: f32) -> GenRequest {
        match self {
            Self::Sfx => GenRequest::Sfx(SfxRequest {
                prompt: SFX_PROMPT.to_owned(),
                duration_s,
            }),
            Self::Music => GenRequest::Music(MusicRequest {
                prompt: MUSIC_PROMPT.to_owned(),
                duration_s,
                instrumental: true,
            }),
        }
    }

    fn request_with_prompt(self, prompt: &str, duration_s: f32) -> GenRequest {
        match self.request(duration_s) {
            GenRequest::Sfx(request) => GenRequest::Sfx(SfxRequest {
                prompt: prompt.to_owned(),
                ..request
            }),
            GenRequest::Music(request) => GenRequest::Music(MusicRequest {
                prompt: prompt.to_owned(),
                ..request
            }),
            other => other,
        }
    }

    /// The duration field of the body, in its own unit, as the number to compare with.
    fn sent_duration(self, body: &Value) -> f64 {
        match self {
            Self::Sfx => body["duration_seconds"].as_f64().unwrap(),
            Self::Music => body["music_length_ms"].as_f64().unwrap() / 1000.0,
        }
    }
}

/// The recorded success: the audio, as `audio/mpeg`.
fn audio_ok(kind: Kind) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(kind.audio(), "audio/mpeg")
}

struct NoUploads;

impl UploadCache for NoUploads {
    fn get(&self, _blake3: &str) -> Option<String> {
        None
    }
    fn put(&self, _blake3: &str, _url: &str, _expires_at: tc_domain::Timestamp) {}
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

async fn generate(
    server: &MockServer,
    model: &ModelSpec,
    request: GenRequest,
) -> Result<GenOutput, ProviderError> {
    match submit_with(&adapter(server), KEY, model, request).await? {
        Submission::Completed(output) => Ok(output),
        Submission::Queued(handle) => panic!("a synchronous provider queued {handle:?}"),
    }
}

/// A server that answers `kind`'s endpoint with the recorded audio.
async fn serving(kind: Kind) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(kind.path()))
        .respond_with(audio_ok(kind))
        .mount(&server)
        .await;
    server
}

/// The JSON body of the only request the server received.
async fn sent_body(server: &MockServer) -> Value {
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "exactly one request expected");
    requests[0].body_json().unwrap()
}

fn bytes_of(output: &GenOutput) -> (&[u8], &str) {
    assert_eq!(output.media.len(), 1);
    match &output.media[0] {
        MediaPayload::Bytes { bytes, mime } => (bytes, mime),
        other => panic!("expected bytes, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Success
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_sound_effect_is_requested_as_documented_and_returns_the_audio() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SFX_PATH))
        .and(query_param("output_format", "mp3_44100_128"))
        .and(header("xi-api-key", KEY))
        .and(header("content-type", "application/json"))
        .respond_with(audio_ok(Kind::Sfx))
        .expect(1)
        .mount(&server)
        .await;

    let output = generate(&server, &Kind::Sfx.model(), Kind::Sfx.request(2.5))
        .await
        .unwrap();

    assert_eq!(
        sent_body(&server).await,
        json!({
            "text": SFX_PROMPT,
            "duration_seconds": 2.5,
            "prompt_influence": 0.3,
            "model_id": "sfx-model-a"
        })
    );
    let (bytes, mime) = bytes_of(&output);
    assert_eq!(mime, "audio/mpeg");
    assert_eq!(bytes, Kind::Sfx.audio().as_slice());
    assert!(bytes.len() > 1000, "a real mp3, not a placeholder");
    assert_eq!(output.word_timings, None);
    assert_eq!(
        output.reported_cost, None,
        "no dollar amount ever comes back"
    );
    assert!(!output.strip_audio);
}

#[tokio::test]
async fn music_is_requested_as_documented_and_returns_the_audio() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(MUSIC_PATH))
        .and(query_param("output_format", "mp3_44100_128"))
        .and(header("xi-api-key", KEY))
        .and(header("content-type", "application/json"))
        .respond_with(audio_ok(Kind::Music))
        .expect(1)
        .mount(&server)
        .await;

    let output = generate(&server, &Kind::Music.model(), Kind::Music.request(75.0))
        .await
        .unwrap();

    assert_eq!(
        sent_body(&server).await,
        json!({
            "prompt": MUSIC_PROMPT,
            "music_length_ms": 75000,
            "force_instrumental": true,
            "model_id": "music-model-a"
        })
    );
    let (bytes, mime) = bytes_of(&output);
    assert_eq!(mime, "audio/mpeg");
    assert_eq!(bytes, Kind::Music.audio().as_slice());
    assert_ne!(
        Kind::Music.audio(),
        Kind::Sfx.audio(),
        "the two fixtures are distinct files"
    );
}

#[tokio::test]
async fn music_is_instrumental_only_when_the_request_says_so() {
    for instrumental in [true, false] {
        let server = serving(Kind::Music).await;
        let request = GenRequest::Music(MusicRequest {
            prompt: MUSIC_PROMPT.to_owned(),
            duration_s: 10.0,
            instrumental,
        });
        generate(&server, &Kind::Music.model(), request)
            .await
            .unwrap();
        assert_eq!(
            sent_body(&server).await["force_instrumental"],
            json!(instrumental)
        );
    }
}

#[tokio::test]
async fn durations_are_clamped_to_the_limits_of_the_catalog() {
    // (requested, sent) in seconds.
    let sfx = [(0.1, 0.5), (2.5, 2.5), (0.7, 0.7), (120.0, 30.0)];
    let music = [(1.0, 3.0), (30.0, 30.0), (30.0004, 30.0), (9999.0, 600.0)];
    for (kind, cases) in [(Kind::Sfx, sfx), (Kind::Music, music)] {
        for (requested, sent) in cases {
            let server = serving(kind).await;
            generate(&server, &kind.model(), kind.request(requested))
                .await
                .unwrap();
            let body = sent_body(&server).await;
            assert!(
                (kind.sent_duration(&body) - sent).abs() < 1e-9,
                "{kind:?}: asked {requested} s, sent {body}"
            );
        }
    }
}

#[tokio::test]
async fn the_documented_bounds_apply_even_without_catalog_limits() {
    for (kind, requested, sent) in [
        (Kind::Sfx, 100.0, 30.0),
        (Kind::Sfx, 0.01, 0.5),
        (Kind::Music, 1.0, 3.0),
        (Kind::Music, 1200.0, 600.0),
    ] {
        let server = serving(kind).await;
        generate(&server, &kind.spec(json!({})), kind.request(requested))
            .await
            .unwrap();
        let body = sent_body(&server).await;
        assert!((kind.sent_duration(&body) - sent).abs() < 1e-9, "{body}");
    }
}

#[tokio::test]
async fn catalog_defaults_are_sent_but_never_override_the_request() {
    for kind in KINDS {
        let server = serving(kind).await;
        let model = kind.spec(json!({"defaults": {
            "prompt_influence": 0.8,
            "loop": true,
            "text": "from the catalog",
            "prompt": "from the catalog",
            "model_id": "from-the-catalog",
            "duration_seconds": 1,
            "music_length_ms": 1,
            "force_instrumental": false
        }}));

        generate(&server, &model, kind.request(10.0)).await.unwrap();

        let body = sent_body(&server).await;
        assert_eq!(
            body["loop"],
            json!(true),
            "{kind:?}: extra defaults are sent"
        );
        assert_eq!(body["model_id"], kind.model_id(), "the request wins");
        match kind {
            Kind::Sfx => {
                assert_eq!(body["text"], SFX_PROMPT);
                assert_eq!(body["prompt_influence"], json!(0.8), "the catalog tunes it");
                assert_eq!(body["duration_seconds"].as_f64(), Some(10.0));
            }
            Kind::Music => {
                assert_eq!(body["prompt"], MUSIC_PROMPT);
                assert_eq!(body["music_length_ms"], json!(10000));
                assert_eq!(body["force_instrumental"], json!(true));
            }
        }
    }
}

#[tokio::test]
async fn the_media_type_is_the_one_the_server_states_when_it_is_audio() {
    let cases = [
        (Some("audio/mpeg"), "audio/mpeg"),
        (Some("audio/wav"), "audio/wav"),
        (Some("Audio/MPEG; charset=binary"), "audio/mpeg"),
        (Some("application/octet-stream"), "audio/mpeg"),
        (Some("application/json"), "audio/mpeg"),
        (None, "audio/mpeg"),
    ];
    for kind in KINDS {
        for (content_type, expected) in cases {
            let server = MockServer::start().await;
            let response = match content_type {
                Some(value) => ResponseTemplate::new(200).set_body_raw(kind.audio(), value),
                None => ResponseTemplate::new(200).set_body_bytes(kind.audio()),
            };
            Mock::given(method("POST"))
                .and(path(kind.path()))
                .respond_with(response)
                .mount(&server)
                .await;

            let output = generate(&server, &kind.model(), kind.request(5.0))
                .await
                .unwrap();

            assert_eq!(bytes_of(&output).1, expected, "{kind:?} {content_type:?}");
        }
    }
}

#[tokio::test]
async fn every_audio_model_of_the_embedded_catalog_is_called_as_its_entry_says() {
    let (catalog, _warnings) = Catalog::load_embedded(None);
    for kind in KINDS {
        let models: Vec<&ModelSpec> = catalog
            .for_capability(kind.capability())
            .filter(|model| model.provider.as_str() == "elevenlabs")
            .collect();
        assert!(
            !models.is_empty(),
            "{kind:?}: the catalog has ElevenLabs models"
        );

        for model in models {
            let server = serving(kind).await;
            // Far beyond any limit: the catalog's maximum must be what is sent.
            generate(&server, model, kind.request(100_000.0))
                .await
                .unwrap_or_else(|err| panic!("{}: {err}", model.key()));

            let body = sent_body(&server).await;
            assert_eq!(body["model_id"], model.model_id.as_str());
            if let Some(max) = model.limits.max_duration_s {
                assert!(
                    (kind.sent_duration(&body) - max).abs() < 1e-9,
                    "{}: {body}",
                    model.key()
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP errors (contracts/provider-adapter.md section 4)
// ---------------------------------------------------------------------------------------------

async fn failing(
    kind: Kind,
    status: u16,
    body: String,
    retry_after: Option<&str>,
) -> ProviderError {
    let server = MockServer::start().await;
    let mut response = json_response(status, body);
    if let Some(seconds) = retry_after {
        response = response.insert_header("retry-after", seconds);
    }
    Mock::given(method("POST"))
        .and(path(kind.path()))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    generate(&server, &kind.model(), kind.request(5.0))
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_402_insufficient_credits_is_no_credit() {
    for kind in KINDS {
        let err = failing(kind, 402, fixture("tts_402.json"), None).await;
        assert_eq!(err.kind, ProviderErrorKind::NoCredit, "{kind:?}: {err}");
        assert_eq!(err.http_status, Some(402));
        assert_eq!(err.provider_code.as_deref(), Some("insufficient_credits"));
        assert!(!err.kind.auto_retryable());
    }
}

#[tokio::test]
async fn the_legacy_401_quota_exceeded_is_no_credit_too() {
    for kind in KINDS {
        let err = failing(kind, 401, fixture("tts_401_quota.json"), None).await;
        assert_eq!(err.kind, ProviderErrorKind::NoCredit, "{kind:?}: {err}");
    }
}

#[tokio::test]
async fn a_422_validation_array_is_an_invalid_request_with_readable_causes() {
    for kind in KINDS {
        let err = failing(kind, 422, fixture("tts_422.json"), None).await;
        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{kind:?}: {err}"
        );
        assert_eq!(err.http_status, Some(422));
        assert!(
            err.message.starts_with("HTTP 422: body."),
            "{}",
            err.message
        );
    }
}

#[tokio::test]
async fn a_429_is_rate_limited_with_the_retry_after_delay() {
    for kind in KINDS {
        let err = failing(kind, 429, fixture("tts_429.json"), Some("7")).await;
        assert_eq!(
            err.kind,
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(7)
            },
            "{kind:?}: {err}"
        );
        assert!(err.kind.auto_retryable());
    }
}

#[tokio::test]
async fn other_statuses_follow_the_contract_table() {
    let cases = [
        (400, ProviderErrorKind::InvalidRequest),
        (403, ProviderErrorKind::InvalidKey),
        (404, ProviderErrorKind::InvalidRequest),
        (500, ProviderErrorKind::Transient),
        (503, ProviderErrorKind::Transient),
    ];
    for kind in KINDS {
        for (status, expected) in &cases {
            let body = json!({"detail": {"status": "some_status", "message": "nope"}});
            let err = failing(kind, *status, body.to_string(), None).await;
            assert_eq!(&err.kind, expected, "{kind:?} HTTP {status}: {err}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Network failures: a paid request that may have been billed is never retried blindly
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_timeout_after_the_request_was_sent_is_ambiguous() {
    for kind in KINDS {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(kind.path()))
            .respond_with(audio_ok(kind).set_delay(Duration::from_millis(1500)))
            .expect(1)
            .mount(&server)
            .await;
        let adapter = ElevenLabsAdapter::new(
            ElevenLabsConfig::with_base_url(server.uri())
                .with_request_timeout(Duration::from_millis(200)),
        );

        let err = submit_with(&adapter, KEY, &kind.model(), kind.request(5.0))
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Ambiguous, "{kind:?}: {err}");
        assert!(!err.kind.auto_retryable());
        assert!(!err.message.contains(KEY), "{}", err.message);
    }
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
    for kind in KINDS {
        let err = submit_with(&adapter, KEY, &kind.model(), kind.request(5.0))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Transient, "{kind:?}: {err}");
        assert!(!err.message.contains(KEY), "{}", err.message);
    }
}

#[tokio::test]
async fn an_answer_without_audio_is_an_unknown_error() {
    for kind in KINDS {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(kind.path()))
            .respond_with(ResponseTemplate::new(200).set_body_raw(Vec::new(), "audio/mpeg"))
            .mount(&server)
            .await;

        let err = generate(&server, &kind.model(), kind.request(5.0))
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{kind:?}: {err}");
        assert!(err.message.contains("no audio"), "{}", err.message);
    }
}

// ---------------------------------------------------------------------------------------------
// Requests refused before anything is sent, secrets, capabilities
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn invalid_requests_are_refused_before_anything_is_sent() {
    for kind in KINDS {
        let server = serving(kind).await;
        let model = kind.model();
        let bad = [
            kind.request_with_prompt("", 5.0),
            kind.request_with_prompt("   \n\t", 5.0),
            kind.request(0.0),
            kind.request(-3.0),
            kind.request(f32::NAN),
            kind.request(f32::INFINITY),
        ];
        for request in bad {
            let err = submit_with(&adapter(&server), KEY, &model, request.clone())
                .await
                .unwrap_err();
            assert_eq!(
                err.kind,
                ProviderErrorKind::InvalidRequest,
                "{request:?}: {err}"
            );
        }
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "{kind:?}: nothing may be sent (and billed) for a request that cannot work"
        );
    }
}

#[tokio::test]
async fn a_sound_effect_request_never_reaches_the_music_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(audio_ok(Kind::Sfx))
        .mount(&server)
        .await;
    generate(&server, &Kind::Sfx.model(), Kind::Sfx.request(3.0))
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.path(), SFX_PATH);
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    let opaque = "opaque-elevenlabs-key-99aa88bb77";
    for kind in KINDS {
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

        let err = submit_with(&adapter(&server), opaque, &kind.model(), kind.request(5.0))
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
        assert!(!err.message.contains(opaque), "{}", err.message);
        assert!(!err.to_string().contains(opaque));
        assert!(!format!("{err:?}").contains(opaque));
    }
}

#[tokio::test]
async fn the_key_is_sent_in_the_header_only() {
    for kind in KINDS {
        let server = serving(kind).await;
        generate(&server, &kind.model(), kind.request(5.0))
            .await
            .unwrap();
        let requests = server.received_requests().await.unwrap();
        let request = &requests[0];
        assert!(!request.url.as_str().contains(KEY), "not in the URL");
        assert!(
            !String::from_utf8_lossy(&request.body).contains(KEY),
            "not in the body"
        );
        assert_eq!(request.headers.get("xi-api-key").unwrap(), KEY);
    }
}
