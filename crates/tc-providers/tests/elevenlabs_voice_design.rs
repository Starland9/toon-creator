//! ElevenLabs voice creation against a wiremock server (constitution IV: no real call):
//!
//! - voice design: `POST /v1/text-to-voice/design` (previews) then `POST /v1/text-to-voice`
//!   (save the chosen preview as a voice);
//! - instant voice cloning: `POST /v1/voices/add` (multipart).
//!
//! The endpoints, fields and limits were read in the official OpenAPI reference on 2026-11-26
//! (see the notes at the top of `src/elevenlabs/design.rs` and `clone.rs`). The plan-error
//! fixture (`plan_insufficient.json`) is NOT documented by ElevenLabs: its shape comes from
//! third-party reports of live responses (HTTP 402, `detail.code = "paid_plan_required"`).

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use secrecy::SecretString;
use serde_json::{Value, json};
use tc_providers::elevenlabs::{
    ElevenLabsAdapter, ElevenLabsConfig, MAX_CLONE_SAMPLES_BYTES, PLAN_INSUFFICIENT_CODE,
};
use tc_providers::{
    DesignPreview, HttpClient, LocalFile, ProviderError, ProviderErrorKind, VoiceCloner,
    VoiceDesigner,
};
use wiremock::matchers::{header, header_regex, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const KEY: &str = "xi-test-key-00112233445566778899";
const DESIGN_PATH: &str = "/v1/text-to-voice/design";
const SAVE_PATH: &str = "/v1/text-to-voice";
const CLONE_PATH: &str = "/v1/voices/add";

const DESCRIPTION: &str =
    "Une voix de renard rusé, grave et malicieuse, avec un léger accent du sud.";
const SAMPLE_TEXT: &str = "Bonjour tout le monde ! Aujourd'hui, je vais vous raconter une histoire assez extraordinaire, celle d'un petit renard malin.";
const GENERATED_ID: &str = "Zl1Wx2MqBBrGhTIvGSBR";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/elevenlabs/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

fn json_response(status: u16, body: impl Into<String>) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body.into(), "application/json")
}

fn adapter(server: &MockServer) -> ElevenLabsAdapter {
    ElevenLabsAdapter::new(ElevenLabsConfig::with_base_url(server.uri()))
}

fn short_timeout_adapter(server: &MockServer) -> ElevenLabsAdapter {
    ElevenLabsAdapter::new(
        ElevenLabsConfig::with_base_url(server.uri())
            .with_request_timeout(Duration::from_millis(200)),
    )
}

/// An adapter that nothing listens behind (the port was free a moment ago).
fn unreachable_adapter() -> ElevenLabsAdapter {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    ElevenLabsAdapter::new(ElevenLabsConfig::with_base_url(format!(
        "http://127.0.0.1:{port}"
    )))
}

async fn design_with(
    adapter: &ElevenLabsAdapter,
    key: &str,
    description: &str,
    sample_text: Option<&str>,
) -> Result<Vec<DesignPreview>, ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter
        .design_previews(&SecretString::from(key), &http, description, sample_text)
        .await
}

async fn design(
    server: &MockServer,
    description: &str,
    sample_text: Option<&str>,
) -> Result<Vec<DesignPreview>, ProviderError> {
    design_with(&adapter(server), KEY, description, sample_text).await
}

async fn save_with(
    adapter: &ElevenLabsAdapter,
    key: &str,
    generated_voice_id: &str,
    name: &str,
    description: &str,
) -> Result<String, ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter
        .save_designed(
            &SecretString::from(key),
            &http,
            generated_voice_id,
            name,
            description,
        )
        .await
}

async fn save(
    server: &MockServer,
    generated_voice_id: &str,
    name: &str,
    description: &str,
) -> Result<String, ProviderError> {
    save_with(&adapter(server), KEY, generated_voice_id, name, description).await
}

async fn clone_with(
    adapter: &ElevenLabsAdapter,
    key: &str,
    name: &str,
    samples: &[LocalFile],
    description: Option<&str>,
    remove_background_noise: bool,
) -> Result<String, ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter
        .clone_voice(
            &SecretString::from(key),
            &http,
            name,
            samples,
            description,
            remove_background_noise,
        )
        .await
}

async fn clone(
    server: &MockServer,
    name: &str,
    samples: &[LocalFile],
    description: Option<&str>,
    remove_background_noise: bool,
) -> Result<String, ProviderError> {
    clone_with(
        &adapter(server),
        KEY,
        name,
        samples,
        description,
        remove_background_noise,
    )
    .await
}

/// The JSON body of the only request the server received.
async fn sent_body(server: &MockServer) -> Value {
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "exactly one request expected");
    requests[0].body_json().unwrap()
}

async fn nothing_was_sent(server: &MockServer) {
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "no request for something that cannot succeed"
    );
}

/// The mp3 of preview `index` in `design_previews_ok.json`, decoded.
fn fixture_audio(index: usize) -> Vec<u8> {
    let body: Value = serde_json::from_str(&fixture("design_previews_ok.json")).unwrap();
    STANDARD
        .decode(body["previews"][index]["audio_base_64"].as_str().unwrap())
        .unwrap()
}

// ---------------------------------------------------------------------------------------------
// Voice design: previews
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn previews_are_requested_as_documented_and_decoded() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(DESIGN_PATH))
        // The default output of the API may need a higher plan (mp3 192 kbps: Creator): ask for
        // the 128 kbps mp3 every plan has.
        .and(query_param("output_format", "mp3_44100_128"))
        .and(header("xi-api-key", KEY))
        .and(header("content-type", "application/json"))
        .respond_with(json_response(200, fixture("design_previews_ok.json")))
        .expect(1)
        .mount(&server)
        .await;

    let previews = design(&server, DESCRIPTION, Some(SAMPLE_TEXT))
        .await
        .unwrap();

    // The exact body: the description and the text to speak, nothing else (no model id: the API
    // default applies, no model name is hardcoded).
    assert_eq!(
        sent_body(&server).await,
        json!({"voice_description": DESCRIPTION, "text": SAMPLE_TEXT})
    );

    let ids: Vec<&str> = previews
        .iter()
        .map(|preview| preview.generated_voice_id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "Zl1Wx2MqBBrGhTIvGSBR",
            "k9XpQ3vTnLw0ZyHcE4dA",
            "Hw7uJb2RoMsF5NtYgC1e"
        ]
    );
    for (index, preview) in previews.iter().enumerate() {
        assert_eq!(
            preview.audio,
            fixture_audio(index),
            "audio of preview {index}"
        );
        assert!(preview.audio.len() > 1000, "a real mp3, not a placeholder");
        assert_eq!(preview.mime, "audio/mpeg");
    }
    assert_eq!(previews[0].duration_s, Some(0.47));
    assert_eq!(previews[2].duration_s, Some(0.65));
}

#[tokio::test]
async fn without_sample_text_the_provider_writes_one() {
    for sample_text in [None, Some(""), Some("  \n ")] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(DESIGN_PATH))
            .respond_with(json_response(200, fixture("design_previews_ok.json")))
            .mount(&server)
            .await;

        design(&server, DESCRIPTION, sample_text).await.unwrap();

        assert_eq!(
            sent_body(&server).await,
            json!({"voice_description": DESCRIPTION, "auto_generate_text": true}),
            "sample text {sample_text:?}"
        );
    }
}

#[tokio::test]
async fn texts_are_trimmed_before_they_are_sent() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, fixture("design_previews_ok.json")))
        .mount(&server)
        .await;

    design(
        &server,
        &format!("  {DESCRIPTION}\n"),
        Some(&format!("\n{SAMPLE_TEXT}  ")),
    )
    .await
    .unwrap();

    assert_eq!(
        sent_body(&server).await,
        json!({"voice_description": DESCRIPTION, "text": SAMPLE_TEXT})
    );
}

#[tokio::test]
async fn the_limits_of_the_api_are_checked_before_the_paid_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, fixture("design_previews_ok.json")))
        .mount(&server)
        .await;

    let long_text = "x".repeat(1001);
    let cases: Vec<(String, Option<String>, &str)> = vec![
        (String::new(), None, "description"),
        ("   ".to_owned(), None, "description"),
        ("a".repeat(19), None, "20"),
        ("a".repeat(1001), None, "1000"),
        (DESCRIPTION.to_owned(), Some("a".repeat(99)), "100"),
        (DESCRIPTION.to_owned(), Some(long_text), "1000"),
    ];
    for (description, sample_text, fragment) in cases {
        let err = design(&server, &description, sample_text.as_deref())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
        assert!(
            err.message.contains(fragment),
            "expected {fragment:?} in {:?}",
            err.message
        );
    }
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn the_limits_count_characters_not_bytes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, fixture("design_previews_ok.json")))
        .mount(&server)
        .await;

    // 20 characters (40 bytes) of description and exactly 100 and 1000 characters of text.
    design(&server, &"é".repeat(20), None).await.unwrap();
    design(&server, &"a".repeat(1000), Some(&"è".repeat(100)))
        .await
        .unwrap();
    design(&server, DESCRIPTION, Some(&"ï".repeat(1000)))
        .await
        .unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_preview_that_cannot_be_decoded_is_skipped_but_the_others_are_kept() {
    let mut body: Value = serde_json::from_str(&fixture("design_previews_ok.json")).unwrap();
    body["previews"][1]["audio_base_64"] = json!("***not base64***");
    body["previews"][2]["generated_voice_id"] = json!("");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, body.to_string()))
        .mount(&server)
        .await;

    let previews = design(&server, DESCRIPTION, None).await.unwrap();

    assert_eq!(previews.len(), 1);
    assert_eq!(previews[0].generated_voice_id, GENERATED_ID);
}

#[tokio::test]
async fn a_missing_media_type_or_duration_is_tolerated() {
    let audio = STANDARD.encode(b"ID3-audio");
    let body = json!({"previews": [
        {"audio_base_64": audio, "generated_voice_id": "p1"},
        {"audio_base_64": audio, "generated_voice_id": "p2", "media_type": "text/html", "duration_secs": -1.0},
        {"audio_base_64": audio, "generated_voice_id": "p3", "media_type": "audio/wav", "duration_secs": 2.5, "language": null}
    ], "text": "t"});
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, body.to_string()))
        .mount(&server)
        .await;

    let previews = design(&server, DESCRIPTION, None).await.unwrap();

    assert_eq!(previews.len(), 3);
    assert_eq!(
        (previews[0].mime.as_str(), previews[0].duration_s),
        ("audio/mpeg", None)
    );
    assert_eq!(
        (previews[1].mime.as_str(), previews[1].duration_s),
        ("audio/mpeg", None),
        "a media type that is not audio, a negative duration"
    );
    assert_eq!(
        (previews[2].mime.as_str(), previews[2].duration_s),
        ("audio/wav", Some(2.5))
    );
    assert_eq!(previews[0].audio, b"ID3-audio");
}

#[tokio::test]
async fn an_answer_without_a_usable_preview_is_an_unknown_error_that_does_not_echo_the_body() {
    for body in [
        json!({"previews": [], "text": "t"}),
        json!({"previews": [{"audio_base_64": "***", "generated_voice_id": "p1"}], "text": "t"}),
        json!({"previews": [{"audio_base_64": "", "generated_voice_id": "p1"}], "text": "t"}),
        json!({"text": "t"}),
        json!({"previews": "oops"}),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(json_response(200, body.to_string()))
            .mount(&server)
            .await;

        let err = design(&server, DESCRIPTION, None).await.unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{body}: {err}");
        assert!(!err.message.contains("***"), "{}", err.message);
    }
}

// ---------------------------------------------------------------------------------------------
// Voice design: save the chosen preview
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_chosen_preview_is_saved_as_a_voice() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(SAVE_PATH))
        .and(header("xi-api-key", KEY))
        .and(header("content-type", "application/json"))
        .respond_with(json_response(200, fixture("design_save_ok.json")))
        .expect(1)
        .mount(&server)
        .await;

    let voice_id = save(&server, GENERATED_ID, "Renard malicieux", DESCRIPTION)
        .await
        .unwrap();

    assert_eq!(voice_id, "V9qLd3TzXa7BnKe2WmPc");
    assert_eq!(
        sent_body(&server).await,
        json!({
            "voice_name": "Renard malicieux",
            "voice_description": DESCRIPTION,
            "generated_voice_id": GENERATED_ID
        })
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests[0].url.query(), None, "no query on this endpoint");
}

#[tokio::test]
async fn saving_checks_its_arguments_before_the_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(200, fixture("design_save_ok.json")))
        .mount(&server)
        .await;

    let cases = [
        ("", "Nom", DESCRIPTION, "generated voice id"),
        ("  ", "Nom", DESCRIPTION, "generated voice id"),
        (GENERATED_ID, "", DESCRIPTION, "name"),
        (GENERATED_ID, "  ", DESCRIPTION, "name"),
        (GENERATED_ID, "Nom", "trop court", "20"),
    ];
    for (generated_id, name, description, fragment) in cases {
        let err = save(&server, generated_id, name, description)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
        assert!(
            err.message.contains(fragment),
            "expected {fragment:?} in {:?}",
            err.message
        );
    }
    let too_long = "d".repeat(1001);
    let err = save(&server, GENERATED_ID, "Nom", &too_long)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn an_answer_without_a_voice_id_is_an_unknown_error() {
    for body in [
        json!({}),
        json!({"voice_id": ""}),
        json!({"voice_id": 12}),
        json!([]),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(json_response(200, body.to_string()))
            .mount(&server)
            .await;

        let err = save(&server, GENERATED_ID, "Nom", DESCRIPTION)
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{body}: {err}");
    }
}

// ---------------------------------------------------------------------------------------------
// Instant voice cloning
// ---------------------------------------------------------------------------------------------

/// One part of a `multipart/form-data` body.
#[derive(Debug)]
struct FormPart {
    name: String,
    file_name: Option<String>,
    content_type: Option<String>,
    body: Vec<u8>,
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| position + from)
}

/// `name="value"` in a header line.
fn disposition_param(headers: &str, param: &str) -> Option<String> {
    let marker = format!("{param}=\"");
    let start = headers.find(&marker)? + marker.len();
    let end = headers[start..].find('"')? + start;
    Some(headers[start..end].to_owned())
}

fn multipart_parts(request: &Request) -> Vec<FormPart> {
    let content_type = request
        .headers
        .get("content-type")
        .expect("a content type")
        .to_str()
        .unwrap();
    assert!(
        content_type.starts_with("multipart/form-data; boundary="),
        "{content_type}"
    );
    let boundary = content_type
        .split("boundary=")
        .nth(1)
        .unwrap()
        .trim_matches('"');
    let delimiter = format!("--{boundary}").into_bytes();
    let body = &request.body;

    let mut parts = Vec::new();
    let mut cursor = find(body, &delimiter, 0).expect("a first boundary") + delimiter.len();
    loop {
        if body[cursor..].starts_with(b"--") {
            break;
        }
        // Skip the CRLF after the boundary, read the headers up to the blank line.
        let headers_start = cursor + 2;
        let headers_end = find(body, b"\r\n\r\n", headers_start).expect("end of the part headers");
        let headers = String::from_utf8_lossy(&body[headers_start..headers_end]).into_owned();
        let content_start = headers_end + 4;
        let next = find(body, &delimiter, content_start).expect("the closing boundary");
        let content_end = next - 2; // the CRLF before the boundary
        let content_type = headers.lines().find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-type:")
                .map(|v| v.trim().to_owned())
        });
        parts.push(FormPart {
            name: disposition_param(&headers, "name").expect("a part name"),
            file_name: disposition_param(&headers, "filename"),
            content_type,
            body: body[content_start..content_end].to_vec(),
        });
        cursor = next + delimiter.len();
    }
    parts
}

fn text_of(part: &FormPart) -> &str {
    std::str::from_utf8(&part.body).unwrap()
}

fn write_sample(dir: &Path, name: &str, bytes: &[u8]) -> LocalFile {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    LocalFile::from_path(path).unwrap()
}

/// An mp3-looking sample whose content depends on `seed`.
fn mp3_sample(dir: &Path, name: &str, seed: u8) -> LocalFile {
    let mut bytes = b"ID3\x04\0\0\0\0\0\0".to_vec();
    bytes.extend_from_slice(&[seed; 3000]);
    write_sample(dir, name, &bytes)
}

fn clone_ok() -> ResponseTemplate {
    json_response(200, fixture("clone_ok.json"))
}

#[tokio::test]
async fn a_clone_is_uploaded_as_documented_multipart() {
    let dir = tempfile::tempdir().unwrap();
    let first = mp3_sample(dir.path(), "interview.mp3", 1);
    let second = mp3_sample(dir.path(), "lecture.mp3", 2);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(CLONE_PATH))
        .and(header("xi-api-key", KEY))
        .and(header_regex(
            "content-type",
            "^multipart/form-data; boundary=",
        ))
        .respond_with(clone_ok())
        .expect(1)
        .mount(&server)
        .await;

    let voice_id = clone(
        &server,
        "Papa",
        &[first.clone(), second.clone()],
        Some("La voix de Papa, posée et chaleureuse."),
        true,
    )
    .await
    .unwrap();

    assert_eq!(voice_id, "c38kUX8pkfYO2kHyqfFy");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.query(), None);
    let parts = multipart_parts(&requests[0]);

    let field =
        |name: &str| -> Vec<&FormPart> { parts.iter().filter(|part| part.name == name).collect() };
    assert_eq!(text_of(field("name")[0]), "Papa");
    assert_eq!(text_of(field("remove_background_noise")[0]), "true");
    assert_eq!(
        text_of(field("description")[0]),
        "La voix de Papa, posée et chaleureuse."
    );
    // One `files` part per sample, in order, with the real bytes, file name and media type.
    let files = field("files");
    assert_eq!(files.len(), 2);
    for (part, (sample, name)) in files
        .iter()
        .zip([(&first, "interview.mp3"), (&second, "lecture.mp3")])
    {
        assert_eq!(part.file_name.as_deref(), Some(name));
        assert_eq!(part.content_type.as_deref(), Some("audio/mpeg"));
        assert_eq!(part.body, std::fs::read(&sample.path).unwrap());
    }
    assert_eq!(parts.len(), 5, "no other part: {parts:?}");
}

#[tokio::test]
async fn background_noise_removal_is_false_by_default_and_the_description_is_optional() {
    let dir = tempfile::tempdir().unwrap();
    let sample = mp3_sample(dir.path(), "voice.mp3", 7);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(clone_ok())
        .mount(&server)
        .await;

    for description in [None, Some(""), Some("   ")] {
        server.reset().await;
        Mock::given(method("POST"))
            .respond_with(clone_ok())
            .mount(&server)
            .await;
        clone(
            &server,
            "Maman",
            std::slice::from_ref(&sample),
            description,
            false,
        )
        .await
        .unwrap();

        let requests = server.received_requests().await.unwrap();
        let parts = multipart_parts(&requests[0]);
        let names: Vec<&str> = parts.iter().map(|part| part.name.as_str()).collect();
        assert_eq!(
            names,
            ["name", "remove_background_noise", "files"],
            "description {description:?}"
        );
        assert_eq!(text_of(&parts[1]), "false");
    }
}

fn sample_error(dir: &Path) -> Vec<(&'static str, String, Vec<LocalFile>, &'static str)> {
    let png = {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(&[0_u8; 64]);
        write_sample(dir, "picture.png", &bytes)
    };
    let mp4 = {
        let mut bytes = b"\0\0\0\x20ftypisom\0\0\0\0".to_vec();
        bytes.extend_from_slice(&[0_u8; 64]);
        write_sample(dir, "clip.mp4", &bytes)
    };
    let empty = write_sample(dir, "empty.mp3", b"");
    let missing = LocalFile {
        path: dir.join("missing.mp3"),
        blake3: "0".repeat(64),
        mime: "audio/mpeg".to_owned(),
    };
    let good = mp3_sample(dir, "good.mp3", 3);
    vec![
        ("no sample", "Papa".to_owned(), vec![], "sample"),
        ("blank name", "  ".to_owned(), vec![good.clone()], "name"),
        ("image", "Papa".to_owned(), vec![png], "audio"),
        ("video", "Papa".to_owned(), vec![mp4], "audio"),
        (
            "one bad among good",
            "Papa".to_owned(),
            vec![good.clone(), empty.clone()],
            "empty",
        ),
        ("empty file", "Papa".to_owned(), vec![empty], "empty"),
        (
            "missing file",
            "Papa".to_owned(),
            vec![missing],
            "missing.mp3",
        ),
    ]
}

#[tokio::test]
async fn a_clone_that_cannot_succeed_is_refused_before_anything_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(clone_ok())
        .mount(&server)
        .await;

    for (label, name, samples, fragment) in sample_error(dir.path()) {
        let err = clone(&server, &name, &samples, None, false)
            .await
            .unwrap_err();
        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{label}: {err}"
        );
        assert!(
            err.message.contains(fragment),
            "{label}: expected {fragment:?} in {:?}",
            err.message
        );
    }
    nothing_was_sent(&server).await;
}

/// A sparse file of `len` bytes described as an mp3 (nothing is read: only its size matters).
fn sparse_sample(dir: &Path, name: &str, len: u64) -> LocalFile {
    let path: PathBuf = dir.join(name);
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(len).unwrap();
    LocalFile {
        path,
        blake3: "0".repeat(64),
        mime: "audio/mpeg".to_owned(),
    }
}

#[tokio::test]
async fn too_much_audio_is_refused_before_it_is_read_or_sent() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(clone_ok())
        .mount(&server)
        .await;

    let one_big = sparse_sample(dir.path(), "big.mp3", MAX_CLONE_SAMPLES_BYTES + 1);
    let half = sparse_sample(dir.path(), "half.mp3", MAX_CLONE_SAMPLES_BYTES / 2 + 1);
    let other_half = sparse_sample(dir.path(), "other.mp3", MAX_CLONE_SAMPLES_BYTES / 2 + 1);

    for samples in [vec![one_big], vec![half, other_half]] {
        let err = clone(&server, "Papa", &samples, None, false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
        assert!(err.message.contains("MB"), "{}", err.message);
    }
    nothing_was_sent(&server).await;
}

#[tokio::test]
async fn a_voice_that_needs_verification_is_reported_with_its_id_not_returned_as_usable() {
    let dir = tempfile::tempdir().unwrap();
    let sample = mp3_sample(dir.path(), "voice.mp3", 4);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(
            200,
            json!({
                "voice_id": "ProtectedVoice123456",
                "requires_verification": true,
                "library_voice_match": {"library_voice_id": "lib1", "public_owner_id": "owner1"}
            })
            .to_string(),
        ))
        .mount(&server)
        .await;

    let err = clone(&server, "Papa", &[sample], None, false)
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert_eq!(
        err.provider_code.as_deref(),
        Some("voice_requires_verification")
    );
    assert!(
        err.message.contains("ProtectedVoice123456"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn a_clone_answer_without_a_voice_id_is_an_unknown_error() {
    let dir = tempfile::tempdir().unwrap();
    let sample = mp3_sample(dir.path(), "voice.mp3", 5);
    for body in [
        json!({}),
        json!({"voice_id": ""}),
        json!({"requires_verification": false}),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(json_response(200, body.to_string()))
            .mount(&server)
            .await;

        let err = clone(&server, "Papa", std::slice::from_ref(&sample), None, false)
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{body}: {err}");
    }
}

// ---------------------------------------------------------------------------------------------
// Errors (shared by the three calls)
// ---------------------------------------------------------------------------------------------

/// Which of the three calls a failure is injected into.
#[derive(Debug, Clone, Copy)]
enum Call {
    Design,
    Save,
    Clone,
}

impl Call {
    const ALL: [Call; 3] = [Call::Design, Call::Save, Call::Clone];

    fn path(self) -> &'static str {
        match self {
            Call::Design => DESIGN_PATH,
            Call::Save => SAVE_PATH,
            Call::Clone => CLONE_PATH,
        }
    }
}

/// Runs `call` against `adapter` with the given `key`; the clone call uploads a small mp3 held in
/// `dir`.
async fn run_call(
    call: Call,
    adapter: &ElevenLabsAdapter,
    key: &str,
    dir: &Path,
) -> Result<(), ProviderError> {
    match call {
        Call::Design => design_with(adapter, key, DESCRIPTION, None)
            .await
            .map(|_| ()),
        Call::Save => save_with(adapter, key, GENERATED_ID, "Nom", DESCRIPTION)
            .await
            .map(|_| ()),
        Call::Clone => {
            let sample = mp3_sample(dir, "voice.mp3", 9);
            clone_with(adapter, key, "Papa", &[sample], None, false)
                .await
                .map(|_| ())
        }
    }
}

async fn failing(
    call: Call,
    status: u16,
    body: String,
    retry_after: Option<&str>,
) -> ProviderError {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let mut response = json_response(status, body);
    if let Some(seconds) = retry_after {
        response = response.insert_header("retry-after", seconds);
    }
    Mock::given(method("POST"))
        .and(path(call.path()))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    run_call(call, &adapter(&server), KEY, dir.path())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_feature_missing_from_the_plan_is_plan_insufficient() {
    for call in Call::ALL {
        let err = failing(call, 402, fixture("plan_insufficient.json"), None).await;

        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{call:?}: {err}"
        );
        assert_eq!(
            err.provider_code.as_deref(),
            Some(PLAN_INSUFFICIENT_CODE),
            "{call:?}"
        );
        assert_eq!(PLAN_INSUFFICIENT_CODE, "plan_insufficient");
        assert_eq!(err.http_status, Some(402));
        assert!(
            err.message.contains("not available on your current plan"),
            "the provider's explanation is kept: {}",
            err.message
        );
        assert!(!err.kind.auto_retryable(), "{call:?}");
    }
}

#[tokio::test]
async fn other_plan_restrictions_are_recognised_too() {
    let cases = [
        (
            400,
            json!({"detail": {"status": "can_not_use_instant_voice_cloning", "message": "Instant voice cloning is only available from the Starter plan."}}),
        ),
        (
            403,
            json!({"detail": {"type": "forbidden", "code": "only_for_creator", "message": "This feature is only for Creator subscribers and above."}}),
        ),
        (
            401,
            json!({"detail": {"status": "something_new", "message": "Free users cannot use this feature. Please upgrade your subscription."}}),
        ),
        (
            403,
            json!({"detail": "Your plan does not include this feature."}),
        ),
    ];
    for (status, body) in cases {
        let err = failing(Call::Clone, status, body.to_string(), None).await;
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{body}: {err}");
        assert_eq!(
            err.provider_code.as_deref(),
            Some("plan_insufficient"),
            "{body}"
        );
        assert_eq!(err.http_status, Some(status));
    }
}

#[tokio::test]
async fn a_lack_of_credit_stays_no_credit_even_if_the_message_talks_about_plans() {
    let bodies = [
        (
            402,
            json!({"detail": {"type": "payment_required", "code": "insufficient_credits", "status": "insufficient_credits", "message": "Not enough credits. Upgrade your plan or buy more."}}),
        ),
        (
            401,
            json!({"detail": {"status": "quota_exceeded", "message": "You have 5 characters remaining. Please upgrade your subscription."}}),
        ),
    ];
    for (status, body) in bodies {
        let err = failing(Call::Design, status, body.to_string(), None).await;
        assert_eq!(err.kind, ProviderErrorKind::NoCredit, "{body}: {err}");
        assert_ne!(err.provider_code.as_deref(), Some("plan_insufficient"));
    }
}

#[tokio::test]
async fn an_invalid_key_is_invalid_key() {
    let body = json!({"detail": {"type": "authentication_error", "code": "invalid_api_key",
        "message": "Invalid API key", "status": "invalid_api_key"}});
    for call in Call::ALL {
        let err = failing(call, 401, body.to_string(), None).await;
        assert_eq!(err.kind, ProviderErrorKind::InvalidKey, "{call:?}: {err}");
        assert_eq!(err.http_status, Some(401));
        assert_eq!(err.provider_code.as_deref(), Some("invalid_api_key"));
    }
    // A key without the permission: still a key problem, with the provider's explanation.
    let err = failing(
        Call::Save,
        403,
        json!({"detail": {"status": "missing_permissions", "message": "The API key is missing the permission voices_write"}}).to_string(),
        None,
    )
    .await;
    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    assert!(err.message.contains("voices_write"), "{}", err.message);
}

#[tokio::test]
async fn a_422_validation_array_is_an_invalid_request_with_readable_causes() {
    let body = json!({"detail": [
        {"loc": ["body", "voice_description"], "msg": "String should have at least 20 characters", "type": "string_too_short"}
    ]});
    for call in Call::ALL {
        let err = failing(call, 422, body.to_string(), None).await;
        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{call:?}: {err}"
        );
        assert!(
            err.message
                .contains("body.voice_description: String should have at least 20 characters"),
            "{}",
            err.message
        );
    }
}

#[tokio::test]
async fn a_generation_already_in_progress_is_transient() {
    // Documented 409: "A generation for this preview is already in progress. Retry the request."
    for call in [Call::Design, Call::Save] {
        let err = failing(
            call,
            409,
            json!({"detail": {"status": "generation_in_progress", "message": "A generation for this preview is already in progress."}}).to_string(),
            None,
        )
        .await;
        assert_eq!(err.kind, ProviderErrorKind::Transient, "{call:?}: {err}");
        assert_eq!(err.http_status, Some(409));
    }
}

#[tokio::test]
async fn rate_limits_and_server_errors_follow_the_contract_table() {
    let limited = failing(
        Call::Design,
        429,
        json!({"detail": {"status": "concurrent_limit_exceeded", "message": "slow down"}})
            .to_string(),
        Some("3"),
    )
    .await;
    assert_eq!(
        limited.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(3)
        }
    );
    for status in [500, 503] {
        let err = failing(
            Call::Save,
            status,
            json!({"detail": {"status": "system_busy", "message": "busy"}}).to_string(),
            None,
        )
        .await;
        assert_eq!(err.kind, ProviderErrorKind::Transient, "status {status}");
    }
}

#[tokio::test]
async fn a_timeout_after_the_request_was_sent_is_ambiguous_for_every_call() {
    for call in Call::ALL {
        let dir = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(call.path()))
            .respond_with(
                json_response(200, fixture("design_previews_ok.json"))
                    .set_delay(Duration::from_millis(1500)),
            )
            .expect(1)
            .mount(&server)
            .await;

        let err = run_call(call, &short_timeout_adapter(&server), KEY, dir.path())
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Ambiguous, "{call:?}: {err}");
        assert!(!err.kind.auto_retryable());
        assert!(!err.message.contains(KEY), "{}", err.message);
    }
}

#[tokio::test]
async fn an_unreachable_server_is_transient_because_nothing_was_sent() {
    for call in Call::ALL {
        let dir = tempfile::tempdir().unwrap();
        let err = run_call(call, &unreachable_adapter(), KEY, dir.path())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::Transient, "{call:?}: {err}");
        assert!(!err.message.contains(KEY), "{}", err.message);
    }
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    let opaque = "opaque-elevenlabs-key-99aa88bb77";
    for call in Call::ALL {
        let dir = tempfile::tempdir().unwrap();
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

        let err = run_call(call, &adapter(&server), opaque, dir.path())
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
        assert!(!err.message.contains(opaque), "{}", err.message);
        assert!(!err.to_string().contains(opaque));
        assert!(!format!("{err:?}").contains(opaque));
    }
}

#[tokio::test]
async fn an_empty_key_is_refused_before_anything_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(clone_ok())
        .mount(&server)
        .await;

    for call in Call::ALL {
        let err = run_call(call, &adapter(&server), "  ", dir.path())
            .await
            .unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidKey, "{call:?}: {err}");
    }
    nothing_was_sent(&server).await;
}
