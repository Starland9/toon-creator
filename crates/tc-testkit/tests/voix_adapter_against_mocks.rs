//! The real adapter of the local voice service « voix » (Voxtral and Ming) driven against a
//! wiremock server that speaks what `research.md` section R9 and `contracts/provider-adapter.md`
//! section 5bis document: no key, `GET /etat`, `GET /voix`, `POST /synthese` answering the audio
//! itself with its duration in `X-Duree`, errors as `{"erreur": "..."}`. No real service is
//! called (constitution IV). Fixtures: `crates/tc-providers/tests/fixtures/voix/`.

use std::net::TcpListener;
use std::time::Duration;

use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::{Capability, LanguageTag, ProviderId, Timestamp, UsdMicros, VoiceSettings};
use tc_providers::voix::{
    BASE_URL_ENV, DEFAULT_BASE_URL, DEFAULT_REQUEST_TIMEOUT, MING_DESCRIPTION_VOICE_ID,
    PROVIDER_ID, VoixAdapter, VoixConfig, ming_style_voice_id, model_for_voice_id,
    request_voice_id, voxtral_voice_id,
};
use tc_providers::{
    CallCtx, GenOutput, GenRequest, HttpClient, MediaPayload, ProviderAdapter, ProviderError,
    ProviderErrorKind, ProviderRegistry, Submission, UploadCache, VoiceDesigner, VoiceLibrary,
    VoiceQuery, VoiceRequest, register_voix,
};
use tc_testkit::fixtures::{load_fixture, load_fixture_bytes};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TEXT: &str = "Bonjour, c'est l'heure de 12 coups !";
const DESCRIPTION: &str = "Une voix grave de vieux marin, lente et chaleureuse";

struct NoUploads;

impl UploadCache for NoUploads {
    fn get(&self, _blake3: &str) -> Option<String> {
        None
    }
    fn put(&self, _blake3: &str, _url: &str, _expires_at: Timestamp) {}
}

/// A real, tiny WAV (PCM 16-bit mono 8 kHz, a 440 Hz tone) of `seconds` seconds.
fn tiny_wav(seconds: f32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let samples = (seconds * RATE as f32) as u32;
    let data_len = samples * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for n in 0..samples {
        let phase = n as f32 * 440.0 * std::f32::consts::TAU / RATE as f32;
        wav.extend_from_slice(&((phase.sin() * 8000.0) as i16).to_le_bytes());
    }
    wav
}

/// The catalog entry of the voix model `model_id`, as shipped.
fn model(model_id: &str) -> ModelSpec {
    let (catalog, _warnings) = Catalog::load_embedded(None);
    catalog
        .for_capability(Capability::Voice)
        .find(|spec| spec.provider.as_str() == PROVIDER_ID && spec.model_id == model_id)
        .unwrap_or_else(|| panic!("no voix/{model_id} voice model in the embedded catalog"))
        .clone()
}

fn voice_request(voice_id: &str, language: &str, speed: f32) -> VoiceRequest {
    VoiceRequest {
        voice_id: voice_id.to_owned(),
        text: TEXT.to_owned(),
        settings: VoiceSettings {
            speed,
            ..VoiceSettings::default()
        },
        language: LanguageTag::new(language).unwrap(),
    }
}

fn adapter(server: &MockServer) -> VoixAdapter {
    VoixAdapter::new(VoixConfig::with_base_url(server.uri()))
}

/// An address on which nothing listens (the port was free a moment ago).
fn unused_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

async fn speak_with(
    adapter: &VoixAdapter,
    spec: &ModelSpec,
    request: VoiceRequest,
) -> Result<GenOutput, ProviderError> {
    let http = HttpClient::new().unwrap();
    // The service has no key: whatever is handed over must never be read nor sent.
    let key = SecretString::from("must-never-be-sent-0123456789");
    let ctx = CallCtx {
        key: &key,
        http: &http,
        uploads: &NoUploads,
    };
    match adapter
        .submit(&ctx, spec, &GenRequest::Voice(request))
        .await?
    {
        Submission::Completed(output) => Ok(output),
        Submission::Queued(handle) => panic!("a synchronous service queued {handle:?}"),
    }
}

async fn speak(
    server: &MockServer,
    spec: &ModelSpec,
    request: VoiceRequest,
) -> Result<GenOutput, ProviderError> {
    speak_with(&adapter(server), spec, request).await
}

fn speech_ok(wav: &[u8], duration: &str) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_raw(wav.to_vec(), "audio/wav")
        .insert_header("X-Duree", duration)
}

async fn mount_speech(server: &MockServer, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/synthese"))
        .respond_with(response)
        .mount(server)
        .await;
}

fn json_error(status: u16, fixture: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .set_body_raw(load_fixture_bytes("voix", fixture), "application/json")
}

/// The JSON body of the only request the server received, after checking that the request
/// carried no credential and no browser `Origin` (the service refuses those).
async fn the_one_request(server: &MockServer, expected_path: &str) -> Value {
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "exactly one request expected");
    let request = &requests[0];
    assert_eq!(request.url.path(), expected_path);
    for forbidden in [
        "authorization",
        "xi-api-key",
        "x-api-key",
        "origin",
        "cookie",
    ] {
        assert!(
            request.headers.get(forbidden).is_none(),
            "a `{forbidden}` header was sent: {:?}",
            request.headers
        );
    }
    if request.method.as_str() == "POST" {
        assert_eq!(
            request.headers.get("content-type").unwrap(),
            "application/json"
        );
        request.body_json().unwrap()
    } else {
        Value::Null
    }
}

async fn nothing_was_sent(server: &MockServer) {
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "the service must not be called"
    );
}

fn the_wav(output: &GenOutput) -> (&[u8], &str) {
    assert_eq!(output.media.len(), 1);
    match &output.media[0] {
        MediaPayload::Bytes { bytes, mime } => (bytes, mime),
        other => panic!("expected the audio bytes, got {other:?}"),
    }
}

fn duration_of(output: &GenOutput) -> Option<f64> {
    output.raw_usage.as_ref()?["duration_s"].as_f64()
}

// --- text to speech ---------------------------------------------------------------------------

#[tokio::test]
async fn a_voxtral_voice_speaks_with_the_documented_json_and_gets_the_wav_back() {
    let server = MockServer::start().await;
    let wav = tiny_wav(0.25);
    mount_speech(&server, speech_ok(&wav, "2.48")).await;

    let output = speak(
        &server,
        &model("voxtral"),
        voice_request(&voxtral_voice_id("fr_female"), "fr-FR", 1.1),
    )
    .await
    .unwrap();

    assert_eq!(
        the_one_request(&server, "/synthese").await,
        json!({
            "texte": TEXT,
            "moteur": "voxtral",
            "voix": "fr_female",
            "vitesse": 1.1,
            "format": "wav",
        })
    );
    let (bytes, mime) = the_wav(&output);
    assert_eq!(bytes, wav.as_slice());
    assert_eq!(mime, "audio/wav");
    assert_eq!(duration_of(&output), Some(2.48));
    assert!(
        output.word_timings.is_none(),
        "the service gives no word timing"
    );
    assert_eq!(output.reported_cost, Some(UsdMicros::ZERO));
    assert!(output.json.is_none());
}

#[tokio::test]
async fn a_ming_registered_style_speaks_in_the_language_of_the_series() {
    let server = MockServer::start().await;
    let wav = tiny_wav(0.25);
    mount_speech(&server, speech_ok(&wav, "1.5")).await;

    let output = speak(
        &server,
        &model("ming"),
        voice_request(&ming_style_voice_id("conteuse"), "fr-FR", 1.0),
    )
    .await
    .unwrap();

    assert_eq!(
        the_one_request(&server, "/synthese").await,
        json!({
            "texte": TEXT,
            "moteur": "ming",
            "style": "conteuse",
            "langue": "fr",
            "vitesse": 1.0,
            "format": "wav",
        })
    );
    assert_eq!(the_wav(&output).0, wav.as_slice());
    assert_eq!(duration_of(&output), Some(1.5));
    assert_eq!(output.reported_cost, Some(UsdMicros::ZERO));
}

#[tokio::test]
async fn a_ming_described_voice_sends_its_description_and_the_language() {
    let server = MockServer::start().await;
    mount_speech(&server, speech_ok(&tiny_wav(0.1), "0.9")).await;

    // The voice is stored as `ming:description` with its text in the origin; the request carries
    // both through `request_voice_id`.
    let voice_id = request_voice_id(
        MING_DESCRIPTION_VOICE_ID,
        Some(&format!("  {DESCRIPTION}\n")),
    );
    speak(
        &server,
        &model("ming"),
        voice_request(&voice_id, "en-US", 0.9),
    )
    .await
    .unwrap();

    assert_eq!(
        the_one_request(&server, "/synthese").await,
        json!({
            "texte": TEXT,
            "moteur": "ming",
            "description": DESCRIPTION,
            "langue": "en",
            "vitesse": 0.9,
            "format": "wav",
        })
    );
}

#[tokio::test]
async fn the_speed_is_kept_inside_what_the_service_accepts() {
    for (asked, sent) in [(3.0_f32, 2.0), (0.1, 0.5), (f32::NAN, 1.0)] {
        let server = MockServer::start().await;
        mount_speech(&server, speech_ok(&tiny_wav(0.1), "1")).await;
        speak(
            &server,
            &model("voxtral"),
            voice_request("voxtral:fr_male", "fr-FR", asked),
        )
        .await
        .unwrap();
        let body = the_one_request(&server, "/synthese").await;
        assert_eq!(body["vitesse"], json!(sent), "speed {asked}");
    }
}

#[tokio::test]
async fn a_missing_duration_header_is_not_an_error() {
    let server = MockServer::start().await;
    let wav = tiny_wav(0.1);
    mount_speech(
        &server,
        ResponseTemplate::new(200).set_body_raw(wav.clone(), "audio/wav"),
    )
    .await;

    let output = speak(
        &server,
        &model("voxtral"),
        voice_request("voxtral:fr_female", "fr-FR", 1.0),
    )
    .await
    .unwrap();

    assert_eq!(the_wav(&output).0, wav.as_slice());
    assert_eq!(duration_of(&output), None);
}

#[tokio::test]
async fn the_unsupported_language_of_a_ming_voice_is_refused_before_any_call() {
    let server = MockServer::start().await;
    mount_speech(&server, speech_ok(&tiny_wav(0.1), "1")).await;

    let err = speak(
        &server,
        &model("ming"),
        voice_request("ming:style:claude", "pt-BR", 1.0),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    assert!(err.message.contains("pt"), "{}", err.message);
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn a_voice_that_does_not_belong_to_the_model_is_refused_before_any_call() {
    let server = MockServer::start().await;
    mount_speech(&server, speech_ok(&tiny_wav(0.1), "1")).await;

    let cases = [
        // A Ming voice with the Voxtral model, and the other way round.
        ("voxtral", "ming:style:claude"),
        ("voxtral", "ming:description:une voix de conteur"),
        ("ming", "voxtral:fr_female"),
        // Not a voix voice at all (an ElevenLabs id), unknown engine, empty voice.
        ("voxtral", "21m00Tcm4TlvDq8ikWAM"),
        ("ming", "bark:speaker_0"),
        ("voxtral", "voxtral:"),
        ("ming", "ming:style:"),
        // A described voice whose description is missing or blank.
        ("ming", "ming:description"),
        ("ming", "ming:description:   "),
        // A name that is not a plain identifier.
        ("voxtral", "voxtral:fr female"),
        ("voxtral", "voxtral:../etat"),
    ];
    for (model_id, voice_id) in cases {
        let err = speak(
            &server,
            &model(model_id),
            voice_request(voice_id, "fr-FR", 1.0),
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{model_id} with {voice_id:?}: {err}"
        );
    }
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn an_empty_text_is_refused_before_any_call() {
    let server = MockServer::start().await;
    let mut request = voice_request("voxtral:fr_female", "fr-FR", 1.0);
    request.text = "  \n".to_owned();

    let err = speak(&server, &model("voxtral"), request)
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn the_service_error_message_is_carried_by_a_400() {
    let server = MockServer::start().await;
    mount_speech(&server, json_error(400, "synthese_400.json")).await;

    let err = speak(
        &server,
        &model("voxtral"),
        voice_request("voxtral:ghost_voice", "fr-FR", 1.0),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    assert_eq!(err.http_status, Some(400));
    assert!(err.message.contains("ghost_voice"), "{}", err.message);
    assert!(err.message.contains("fr_female"), "{}", err.message);
    assert!(!err.message.contains("erreur"), "{}", err.message);
}

#[tokio::test]
async fn a_403_and_a_415_are_invalid_requests() {
    for (status, fixture) in [(403, "synthese_403.json"), (415, "synthese_415.json")] {
        let server = MockServer::start().await;
        mount_speech(&server, json_error(status, fixture)).await;

        let err = speak(
            &server,
            &model("voxtral"),
            voice_request("voxtral:fr_female", "fr-FR", 1.0),
        )
        .await
        .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{status}");
        assert_eq!(err.http_status, Some(status));
    }
}

#[tokio::test]
async fn an_engine_failure_is_transient_and_the_adapter_does_not_retry_it() {
    let server = MockServer::start().await;
    mount_speech(&server, json_error(500, "synthese_500.json")).await;

    let err = speak(
        &server,
        &model("voxtral"),
        voice_request("voxtral:fr_female", "fr-FR", 1.0),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient);
    assert_eq!(err.http_status, Some(500));
    assert!(err.message.contains("ffmpeg"), "{}", err.message);
    // The job queue owns the single retry, never the adapter.
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_stopped_service_is_transient_and_says_how_to_start_it() {
    let adapter = VoixAdapter::new(VoixConfig::with_base_url(unused_address()));

    let err = speak_with(
        &adapter,
        &model("voxtral"),
        voice_request("voxtral:fr_female", "fr-FR", 1.0),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient);
    assert!(err.message.contains("voix api on"), "{}", err.message);
}

#[tokio::test]
async fn a_slow_answer_is_transient_never_ambiguous_because_the_call_is_free() {
    let server = MockServer::start().await;
    mount_speech(
        &server,
        speech_ok(&tiny_wav(0.1), "1").set_delay(Duration::from_millis(600)),
    )
    .await;
    let adapter = VoixAdapter::new(
        VoixConfig::with_base_url(server.uri()).with_request_timeout(Duration::from_millis(100)),
    );

    let err = speak_with(
        &adapter,
        &model("voxtral"),
        voice_request("voxtral:fr_female", "fr-FR", 1.0),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
}

#[tokio::test]
async fn a_json_answer_where_the_audio_was_expected_is_not_taken_for_audio() {
    let server = MockServer::start().await;
    mount_speech(
        &server,
        ResponseTemplate::new(200).set_body_raw(
            r#"{"fichier": "/tmp/x.wav", "duree": 1.0}"#,
            "application/json",
        ),
    )
    .await;

    let err = speak(
        &server,
        &model("voxtral"),
        voice_request("voxtral:fr_female", "fr-FR", 1.0),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Unknown);
}

// --- the voice library ------------------------------------------------------------------------

#[tokio::test]
async fn the_library_lists_voxtral_voices_and_ming_styles_without_any_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/voix"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            load_fixture_bytes("voix", "voix_ok.json"),
            "application/json",
        ))
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();

    let page = adapter(&server)
        .list_voices(&SecretString::from(""), &http, VoiceQuery::default())
        .await
        .unwrap();

    assert_eq!(
        the_one_request(&server, "/voix").await,
        Value::Null,
        "a GET carries no body"
    );
    let ids: Vec<&str> = page
        .voices
        .iter()
        .map(|voice| voice.voice_id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "voxtral:fr_female",
            "voxtral:fr_male",
            "voxtral:neutral_female",
            "voxtral:neutral_male",
            "voxtral:casual_female",
            "voxtral:casual_male",
            "voxtral:cheerful_female",
            "voxtral:de_female",
            "ming:style:claude",
            "ming:style:claude-attributs",
            "ming:style:claude-en",
            "ming:style:conteuse",
        ]
    );
    assert_eq!(page.next_cursor, None);

    let by_id = |id: &str| {
        page.voices
            .iter()
            .find(|voice| voice.voice_id == id)
            .unwrap()
    };
    let french = by_id("voxtral:fr_female");
    assert_eq!(french.languages, ["fr"]);
    assert_eq!(french.labels["engine"], "voxtral");
    assert_eq!(french.labels["gender"], "female");
    assert!(french.name.as_deref().unwrap().contains("Voxtral"));
    assert_eq!(by_id("voxtral:de_female").languages, ["de"]);
    // A prefix that is a tone, not a language: no language claimed.
    let neutral = by_id("voxtral:neutral_male");
    assert!(neutral.languages.is_empty());
    assert_eq!(neutral.labels["gender"], "male");
    let style = by_id("ming:style:conteuse");
    assert_eq!(style.labels["engine"], "ming");
    assert_eq!(style.languages, ["fr", "en", "de", "es", "zh", "ja", "ko"]);
    assert!(style.name.as_deref().unwrap().contains("conteuse"));
    // Every listed voice can be sent to the model of its engine as is.
    for voice in &page.voices {
        assert!(
            model_for_voice_id(&voice.voice_id).is_some(),
            "{}",
            voice.voice_id
        );
    }
}

#[tokio::test]
async fn the_library_search_filters_by_id_or_name() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/voix"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            load_fixture_bytes("voix", "voix_ok.json"),
            "application/json",
        ))
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();
    let key = SecretString::from("");

    let search = |text: &str| VoiceQuery {
        search: Some(text.to_owned()),
        cursor: None,
    };
    let styles = adapter(&server)
        .list_voices(&key, &http, search(" CONTEUSE "))
        .await
        .unwrap();
    assert_eq!(
        styles
            .voices
            .iter()
            .map(|v| v.voice_id.as_str())
            .collect::<Vec<_>>(),
        ["ming:style:conteuse"]
    );
    let females = adapter(&server)
        .list_voices(&key, &http, search("female"))
        .await
        .unwrap();
    assert_eq!(females.voices.len(), 5);
    let none = adapter(&server)
        .list_voices(&key, &http, search("zzz"))
        .await
        .unwrap();
    assert!(none.voices.is_empty());
}

#[tokio::test]
async fn the_library_says_so_when_the_service_is_stopped() {
    let adapter = VoixAdapter::new(VoixConfig::with_base_url(unused_address()));
    let http = HttpClient::new().unwrap();

    let err = adapter
        .list_voices(&SecretString::from(""), &http, VoiceQuery::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient);
    assert!(err.message.contains("voix api on"), "{}", err.message);
}

#[tokio::test]
async fn a_catalog_that_is_not_the_service_catalog_is_an_unexpected_answer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/voix"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(r#"{"voices": []}"#, "application/json"),
        )
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();

    let err = adapter(&server)
        .list_voices(&SecretString::from(""), &http, VoiceQuery::default())
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Unknown);
}

// --- connection check -------------------------------------------------------------------------

#[tokio::test]
async fn the_service_is_connected_when_its_state_answers_without_any_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/etat"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            load_fixture_bytes("voix", "etat_ok.json"),
            "application/json",
        ))
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();

    // The key is not read: an empty one does not make the check fail.
    let status = adapter(&server)
        .verify_key(&SecretString::from(""), &http)
        .await
        .unwrap();

    the_one_request(&server, "/etat").await;
    assert_eq!(status.label.as_deref(), Some("voix"));
    assert_eq!(status.credit_usd, None);
    let detail = status.detail.unwrap();
    assert!(detail.contains("1.0"), "{detail}");
    assert!(detail.contains("voxtral"), "{detail}");
}

#[tokio::test]
async fn an_idle_service_is_connected_too() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/etat"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            load_fixture_bytes("voix", "etat_idle.json"),
            "application/json",
        ))
        .mount(&server)
        .await;

    let status = adapter(&server)
        .verify_key(&SecretString::from(""), &HttpClient::new().unwrap())
        .await
        .unwrap();

    assert_eq!(status.label.as_deref(), Some("voix"));
}

#[tokio::test]
async fn a_stopped_service_fails_the_check_with_the_command_to_start_it() {
    let adapter = VoixAdapter::new(VoixConfig::with_base_url(unused_address()));

    let err = adapter
        .verify_key(&SecretString::from(""), &HttpClient::new().unwrap())
        .await
        .unwrap_err();

    // Not `InvalidKey` / `NoCredit`: the engine reads any other kind as "unreachable".
    assert_eq!(err.kind, ProviderErrorKind::Transient);
    assert!(err.message.contains("voix api on"), "{}", err.message);
}

#[tokio::test]
async fn something_else_answering_on_the_port_fails_the_check() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/etat"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<html>hello</html>", "text/html"))
        .mount(&server)
        .await;

    let err = adapter(&server)
        .verify_key(&SecretString::from(""), &HttpClient::new().unwrap())
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Unknown);
}

#[tokio::test]
async fn a_server_error_on_the_state_is_transient() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/etat"))
        .respond_with(json_error(500, "synthese_500.json"))
        .mount(&server)
        .await;

    let err = adapter(&server)
        .verify_key(&SecretString::from(""), &HttpClient::new().unwrap())
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient);
}

// --- voice described by a text (Ming) ---------------------------------------------------------

#[tokio::test]
async fn a_described_voice_is_listened_to_with_one_free_synthesis() {
    let server = MockServer::start().await;
    let wav = tiny_wav(0.2);
    mount_speech(&server, speech_ok(&wav, "1.2")).await;
    let http = HttpClient::new().unwrap();
    let sample = "Voici un échantillon de ma voix pour votre série.";

    let previews = adapter(&server)
        .design_previews(
            &SecretString::from(""),
            &http,
            &format!(" {DESCRIPTION} "),
            Some(sample),
        )
        .await
        .unwrap();

    assert_eq!(
        the_one_request(&server, "/synthese").await,
        json!({
            "texte": sample,
            "moteur": "ming",
            "description": DESCRIPTION,
            "langue": "fr",
            "format": "wav",
        })
    );
    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0].generated_voice_id, MING_DESCRIPTION_VOICE_ID);
    assert_eq!(previews[0].audio, wav);
    assert_eq!(previews[0].mime, "audio/wav");
    assert_eq!(previews[0].duration_s, Some(1.2));
}

#[tokio::test]
async fn a_described_voice_without_a_sample_text_speaks_a_default_sentence() {
    let server = MockServer::start().await;
    mount_speech(&server, speech_ok(&tiny_wav(0.2), "1")).await;

    adapter(&server)
        .design_previews(
            &SecretString::from(""),
            &HttpClient::new().unwrap(),
            DESCRIPTION,
            None,
        )
        .await
        .unwrap();

    let body = the_one_request(&server, "/synthese").await;
    assert!(!body["texte"].as_str().unwrap().trim().is_empty());
}

#[tokio::test]
async fn a_blank_or_too_long_description_is_refused_before_any_call() {
    let server = MockServer::start().await;
    let http = HttpClient::new().unwrap();
    let key = SecretString::from("");
    let too_long = "a".repeat(1001);

    for bad in ["", "   ", too_long.as_str()] {
        let err = adapter(&server)
            .design_previews(&key, &http, bad, None)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        let err = adapter(&server)
            .save_designed(&key, &http, MING_DESCRIPTION_VOICE_ID, "Capitaine", bad)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    }
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn keeping_a_described_voice_makes_no_call_and_gives_its_voice_id() {
    let server = MockServer::start().await;
    let http = HttpClient::new().unwrap();
    let key = SecretString::from("");

    let voice_id = adapter(&server)
        .save_designed(
            &key,
            &http,
            MING_DESCRIPTION_VOICE_ID,
            "Capitaine",
            DESCRIPTION,
        )
        .await
        .unwrap();

    assert_eq!(voice_id, MING_DESCRIPTION_VOICE_ID);
    nothing_was_sent(&server).await;
    // A preview that is not the one this service proposed cannot be kept.
    let err = adapter(&server)
        .save_designed(&key, &http, "some-other-preview", "Capitaine", DESCRIPTION)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    nothing_was_sent(&server).await;
}

// --- the provider itself ----------------------------------------------------------------------

#[test]
fn the_adapter_is_a_keyless_synchronous_voice_provider() {
    let adapter = VoixAdapter::new(VoixConfig::default());
    assert_eq!(adapter.id().as_str(), "voix");
    assert_eq!(PROVIDER_ID, "voix");
    assert_eq!(adapter.capabilities(), &[Capability::Voice]);
}

#[tokio::test]
async fn nothing_is_queued_so_nothing_is_polled_or_cancelled() {
    let adapter = VoixAdapter::new(VoixConfig::default());
    let http = HttpClient::new().unwrap();
    let key = SecretString::from("");
    let ctx = CallCtx {
        key: &key,
        http: &http,
        uploads: &NoUploads,
    };
    let handle = tc_providers::RemoteHandle {
        request_id: "r".to_owned(),
        status_url: "http://127.0.0.1:1/s".to_owned(),
        response_url: "http://127.0.0.1:1/r".to_owned(),
        cancel_url: None,
    };
    let spec = model("voxtral");
    assert_eq!(
        adapter.poll(&ctx, &spec, &handle).await.unwrap_err().kind,
        ProviderErrorKind::InvalidRequest
    );
    assert_eq!(
        adapter.cancel(&ctx, &handle).await.unwrap_err().kind,
        ProviderErrorKind::InvalidRequest
    );
    // Other capabilities are not served.
    let image = GenRequest::Image(tc_providers::ImageRequest {
        prompt: "a cat".to_owned(),
        references: vec![],
        aspect_ratio: "9:16".to_owned(),
        seed: None,
    });
    assert_eq!(
        adapter.submit(&ctx, &spec, &image).await.unwrap_err().kind,
        ProviderErrorKind::InvalidRequest
    );
}

#[test]
fn the_base_url_defaults_to_the_local_service_and_the_environment_overrides_it() {
    assert_eq!(DEFAULT_BASE_URL, "http://127.0.0.1:8767");
    assert_eq!(DEFAULT_REQUEST_TIMEOUT, Duration::from_secs(180));
    assert_eq!(VoixConfig::default().base_url, "http://127.0.0.1:8767");
    assert_eq!(
        VoixConfig::default().request_timeout,
        Duration::from_secs(180)
    );
    assert_eq!(BASE_URL_ENV, "TOON_VOIX_BASE_URL");
    let overridden = VoixConfig::from_lookup(|name| {
        (name == BASE_URL_ENV).then(|| "http://localhost:9000/".to_owned())
    });
    assert_eq!(overridden.base_url, "http://localhost:9000");
    assert_eq!(VoixConfig::from_lookup(|_| None), VoixConfig::default());
}

#[test]
fn the_catalog_models_of_the_service_are_the_two_engines_of_its_voice_ids() {
    for (model_id, voice_id) in [
        ("voxtral", voxtral_voice_id("fr_female")),
        ("ming", ming_style_voice_id("claude")),
        ("ming", MING_DESCRIPTION_VOICE_ID.to_owned()),
    ] {
        let spec = model(model_id);
        assert_eq!(model_for_voice_id(&voice_id), Some(spec.model_id.as_str()));
        // Free: the catalog price is zero, which is what the adapter reports.
        assert_eq!(
            tc_catalog::estimate(&spec, &tc_catalog::EstimateInput::for_chars(5000)),
            UsdMicros::ZERO
        );
    }
    assert_eq!(model_for_voice_id("21m00Tcm4TlvDq8ikWAM"), None);
}

#[test]
fn the_service_is_registered_with_its_library_and_designer_but_no_cloner() {
    let mut registry = ProviderRegistry::new();
    register_voix(&mut registry, VoixConfig::default());

    let voix = ProviderId::new("voix").unwrap();
    assert_eq!(registry.ids(), vec![voix.clone()]);
    assert_eq!(
        registry.get(&voix).unwrap().capabilities(),
        &[Capability::Voice]
    );
    assert!(registry.voice_library(&voix).is_some());
    assert!(registry.voice_designer(&voix).is_some());
    assert!(registry.voice_cloner(&voix).is_none());
}

#[test]
fn the_fixture_catalog_is_valid_json() {
    let catalog = load_fixture("voix", "voix_ok.json");
    assert!(catalog["moteurs"]["voxtral"]["parametres"]["voix"].is_array());
}
