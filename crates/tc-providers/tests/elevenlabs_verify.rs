//! ElevenLabs key verification (`GET /v1/user/subscription`) and voice listing
//! (`GET /v2/voices`) against a wiremock server (constitution IV: no real call).
//! Fixtures: `tests/fixtures/elevenlabs/`.

use secrecy::SecretString;
use serde_json::json;
use tc_domain::{Capability, ProviderId};
use tc_providers::elevenlabs::{ElevenLabsAdapter, ElevenLabsConfig};
use tc_providers::{
    AccountStatus, HttpClient, ProviderAdapter, ProviderError, ProviderErrorKind, VoiceLibrary,
    VoicePage, VoiceQuery,
};
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "xi-test-key-00112233445566778899";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/elevenlabs/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

fn json_response(status: u16, body: String) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body, "application/json")
}

fn adapter(server: &MockServer) -> ElevenLabsAdapter {
    ElevenLabsAdapter::new(ElevenLabsConfig::with_base_url(server.uri()))
}

async fn verify(server: &MockServer, key: &str) -> Result<AccountStatus, ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter(server)
        .verify_key(&SecretString::from(key), &http)
        .await
}

async fn list(
    server: &MockServer,
    key: &str,
    query: VoiceQuery,
) -> Result<VoicePage, ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter(server)
        .list_voices(&SecretString::from(key), &http, query)
        .await
}

// ---------------------------------------------------------------------------------------------
// verify_key
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn verify_key_reports_the_tier_and_the_character_quota() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/user/subscription"))
        .and(header("xi-api-key", KEY))
        .respond_with(json_response(200, fixture("subscription_ok.json")))
        .expect(1)
        .mount(&server)
        .await;

    let status = verify(&server, KEY).await.unwrap();

    assert_eq!(
        status.detail.as_deref(),
        Some("tier: starter, 1234/30000 characters")
    );
    assert_eq!(status.credit_usd, None, "ElevenLabs bills in characters");
}

#[tokio::test]
async fn verify_key_accepts_a_sparse_subscription() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/user/subscription"))
        .respond_with(json_response(200, json!({"tier": "free"}).to_string()))
        .mount(&server)
        .await;

    let status = verify(&server, KEY).await.unwrap();

    assert_eq!(status.detail.as_deref(), Some("tier: free"));
}

#[tokio::test]
async fn verify_key_401_is_invalid_key_with_the_provider_code() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/user/subscription"))
        .respond_with(json_response(401, fixture("subscription_401.json")))
        .expect(1)
        .mount(&server)
        .await;

    let err = verify(&server, KEY).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey, "{err}");
    assert_eq!(err.http_status, Some(401));
    assert_eq!(err.provider_code.as_deref(), Some("invalid_api_key"));
    assert!(err.message.contains("Invalid API key"), "{}", err.message);
}

#[tokio::test]
async fn verify_key_failures_are_classified_without_ambiguity() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/user/subscription"))
        .respond_with(json_response(
            503,
            json!({"detail": {"status": "system_busy", "message": "try later"}}).to_string(),
        ))
        .mount(&server)
        .await;

    let err = verify(&server, KEY).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
    assert_eq!(err.http_status, Some(503));
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    let opaque = "opaque-elevenlabs-key-99aa88bb77";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/user/subscription"))
        .respond_with(json_response(
            401,
            json!({"detail": {"status": "invalid_api_key",
                "message": format!("the key {opaque} is wrong")}})
            .to_string(),
        ))
        .mount(&server)
        .await;

    let err = verify(&server, opaque).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    assert!(!err.message.contains(opaque), "{}", err.message);
    assert!(!err.to_string().contains(opaque));
    assert!(!format!("{err:?}").contains(opaque));
}

// ---------------------------------------------------------------------------------------------
// list_voices
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn first_page_of_voices_maps_labels_and_verified_languages() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(header("xi-api-key", KEY))
        .and(query_param("page_size", "100"))
        .and(query_param_is_missing("next_page_token"))
        .and(query_param_is_missing("search"))
        .respond_with(json_response(200, fixture("voices_page1.json")))
        .expect(1)
        .mount(&server)
        .await;

    let page = list(&server, KEY, VoiceQuery::default()).await.unwrap();

    assert_eq!(page.next_cursor.as_deref(), Some("ZGVtby1wYWdlLTI="));
    assert_eq!(page.voices.len(), 2);

    let rachel = &page.voices[0];
    assert_eq!(rachel.voice_id, "21m00Tcm4TlvDq8ikWAM");
    assert_eq!(rachel.name.as_deref(), Some("Rachel"));
    assert_eq!(
        rachel.labels.get("gender").map(String::as_str),
        Some("female")
    );
    assert_eq!(
        rachel.labels.get("accent").map(String::as_str),
        Some("american")
    );
    assert_eq!(rachel.labels.len(), 6);
    assert!(
        rachel
            .preview_url
            .as_deref()
            .is_some_and(|url| url.ends_with("df6788f9-5c96-470d-8312-aab3b3d8f50a.mp3"))
    );
    assert_eq!(
        rachel.languages,
        ["en", "fr"],
        "verified languages, in order, without duplicates"
    );

    let adam = &page.voices[1];
    assert_eq!(adam.voice_id, "pNInz6obpgDQGcFmaJgB");
    assert!(adam.languages.is_empty());
}

#[tokio::test]
async fn following_the_cursor_reads_the_last_page_with_optional_fields_missing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(query_param("page_size", "100"))
        .and(query_param("next_page_token", "ZGVtby1wYWdlLTI="))
        .respond_with(json_response(200, fixture("voices_page2.json")))
        .expect(1)
        .mount(&server)
        .await;

    let page = list(
        &server,
        KEY,
        VoiceQuery {
            search: None,
            cursor: Some("ZGVtby1wYWdlLTI=".to_owned()),
        },
    )
    .await
    .unwrap();

    assert_eq!(page.next_cursor, None, "has_more is false: last page");
    assert_eq!(page.voices.len(), 2);
    let bare = &page.voices[0];
    assert_eq!(bare.voice_id, "bare-voice-id-001");
    assert_eq!(bare.name, None);
    assert!(bare.labels.is_empty());
    assert_eq!(bare.preview_url, None);
    assert!(bare.languages.is_empty());
    let sparse = &page.voices[1];
    assert_eq!(sparse.voice_id, "sparse-voice-id-002");
    assert_eq!(sparse.name, None);
    assert!(sparse.labels.is_empty());
    assert!(sparse.languages.is_empty());
}

#[tokio::test]
async fn the_search_text_is_forwarded_and_blank_search_is_not() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(query_param("search", "voix grave"))
        .respond_with(json_response(
            200,
            json!({"voices": [{"voice_id": "found"}], "has_more": false}).to_string(),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(query_param_is_missing("search"))
        .respond_with(json_response(
            200,
            json!({"voices": [], "has_more": false}).to_string(),
        ))
        .expect(1)
        .mount(&server)
        .await;

    let found = list(
        &server,
        KEY,
        VoiceQuery {
            search: Some("voix grave".to_owned()),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(found.voices.len(), 1);

    let blank = list(
        &server,
        KEY,
        VoiceQuery {
            search: Some("   ".to_owned()),
            cursor: Some(String::new()),
        },
    )
    .await
    .unwrap();
    assert!(blank.voices.is_empty());
}

#[tokio::test]
async fn has_more_without_a_token_does_not_loop_forever() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .respond_with(json_response(
            200,
            json!({"voices": [{"voice_id": "a"}], "has_more": true, "next_page_token": null})
                .to_string(),
        ))
        .mount(&server)
        .await;

    let page = list(&server, KEY, VoiceQuery::default()).await.unwrap();

    assert_eq!(page.next_cursor, None);
}

#[tokio::test]
async fn a_voice_entry_without_an_id_is_skipped_not_fatal() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .respond_with(json_response(
            200,
            json!({"voices": [{"name": "ghost"}, {"voice_id": "kept", "labels": {"age": 30, "tags": ["x"], "ok": "yes"}}],
                "has_more": false})
            .to_string(),
        ))
        .mount(&server)
        .await;

    let page = list(&server, KEY, VoiceQuery::default()).await.unwrap();

    assert_eq!(page.voices.len(), 1);
    assert_eq!(page.voices[0].voice_id, "kept");
    assert_eq!(
        page.voices[0].labels.get("age").map(String::as_str),
        Some("30"),
        "scalar labels are kept as text"
    );
    assert_eq!(
        page.voices[0].labels.get("ok").map(String::as_str),
        Some("yes")
    );
    assert!(!page.voices[0].labels.contains_key("tags"));
}

#[tokio::test]
async fn list_voices_errors_use_the_elevenlabs_classification() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(query_param("search", "unauthorised"))
        .respond_with(json_response(401, fixture("subscription_401.json")))
        .mount(&server)
        .await;
    // A validation error carries `detail` as an array (422).
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(query_param("search", "invalid"))
        .respond_with(json_response(
            422,
            json!({"detail": [{"loc": ["query", "page_size"], "msg": "ensure this value is less than or equal to 100", "type": "value_error"}]})
                .to_string(),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .and(query_param("search", "busy"))
        .respond_with(
            json_response(
                429,
                json!({"detail": {"status": "too_many_concurrent_requests", "message": "slow down"}})
                    .to_string(),
            )
            .insert_header("Retry-After", "3"),
        )
        .mount(&server)
        .await;

    let query = |search: &str| VoiceQuery {
        search: Some(search.to_owned()),
        cursor: None,
    };
    let unauthorised = list(&server, KEY, query("unauthorised")).await.unwrap_err();
    assert_eq!(unauthorised.kind, ProviderErrorKind::InvalidKey);

    let invalid = list(&server, KEY, query("invalid")).await.unwrap_err();
    assert_eq!(invalid.kind, ProviderErrorKind::InvalidRequest);
    assert_eq!(invalid.http_status, Some(422));
    assert!(invalid.message.contains("page_size"), "{}", invalid.message);

    let busy = list(&server, KEY, query("busy")).await.unwrap_err();
    assert_eq!(
        busy.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(3)
        }
    );
}

#[tokio::test]
async fn an_unparseable_voice_page_is_an_unknown_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v2/voices"))
        .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
        .mount(&server)
        .await;

    let err = list(&server, KEY, VoiceQuery::default()).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Unknown, "{err}");
}

#[test]
fn the_adapter_identifies_itself_as_the_voice_provider() {
    let adapter = ElevenLabsAdapter::new(ElevenLabsConfig::default());
    assert_eq!(adapter.id(), ProviderId::new("elevenlabs").unwrap());
    assert_eq!(
        adapter.capabilities(),
        &[Capability::Voice, Capability::Music, Capability::Sfx]
    );
}
