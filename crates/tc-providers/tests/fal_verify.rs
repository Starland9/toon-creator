//! fal.ai key verification (`GET /v1/models/pricing`) against a wiremock server (constitution
//! IV: no real call). Fixtures: `tests/fixtures/fal/`.

use secrecy::SecretString;
use tc_domain::{Capability, ProviderId};
use tc_providers::fal::{DEFAULT_VERIFY_ENDPOINT_ID, FalAdapter, FalConfig};
use tc_providers::{AccountStatus, HttpClient, ProviderAdapter, ProviderError, ProviderErrorKind};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// fal keys have the form `<id>:<secret>`.
const KEY: &str = "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9:5f6e7d8c9b0a1f2e3d4c5b6a79880011";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/fal/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

fn json_response(status: u16, body: String) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body, "application/json")
}

/// One mock server plays the queue, platform and storage hosts (paths keep the real prefixes).
fn adapter(server: &MockServer, verify_endpoint_id: &str) -> FalAdapter {
    FalAdapter::new(FalConfig::with_base_url(server.uri()), verify_endpoint_id)
}

async fn verify(server: &MockServer, key: &str) -> Result<AccountStatus, ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter(server, DEFAULT_VERIFY_ENDPOINT_ID)
        .verify_key(&SecretString::from(key), &http)
        .await
}

#[tokio::test]
async fn verify_key_asks_the_pricing_of_the_verification_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", DEFAULT_VERIFY_ENDPOINT_ID))
        .and(header("authorization", format!("Key {KEY}").as_str()))
        .respond_with(json_response(200, fixture("pricing_ok.json")))
        .expect(1)
        .mount(&server)
        .await;

    let status = verify(&server, KEY).await.unwrap();

    assert_eq!(status.credit_usd, None, "fal does not tell the balance");
}

#[tokio::test]
async fn the_verification_endpoint_is_a_constructor_argument() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "fal-ai/some-catalog/model"))
        .respond_with(json_response(200, fixture("pricing_ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();
    let adapter = adapter(&server, "fal-ai/some-catalog/model");
    assert_eq!(adapter.verify_endpoint_id(), "fal-ai/some-catalog/model");

    adapter
        .verify_key(&SecretString::from(KEY), &http)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_empty_price_list_still_proves_the_key_works() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .respond_with(json_response(
            200,
            r#"{"prices":[],"next_cursor":null,"has_more":false}"#.to_owned(),
        ))
        .mount(&server)
        .await;

    assert!(verify(&server, KEY).await.is_ok());
}

#[tokio::test]
async fn a_rejected_key_is_invalid_key_in_both_error_shapes() {
    let server = MockServer::start().await;
    // Platform API shape: {"error": {"type", "message"}}.
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "platform/shape"))
        .respond_with(json_response(401, fixture("pricing_401.json")))
        .expect(1)
        .mount(&server)
        .await;
    // Queue API shape: {"detail": "..."}.
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "queue/shape"))
        .respond_with(json_response(401, fixture("error_401.json")))
        .expect(1)
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();

    let platform = adapter(&server, "platform/shape")
        .verify_key(&SecretString::from(KEY), &http)
        .await
        .unwrap_err();
    assert_eq!(platform.kind, ProviderErrorKind::InvalidKey, "{platform}");
    assert_eq!(platform.http_status, Some(401));
    assert_eq!(
        platform.provider_code.as_deref(),
        Some("authorization_error")
    );
    assert!(
        platform.message.contains("authentication credentials"),
        "{}",
        platform.message
    );

    let queue = adapter(&server, "queue/shape")
        .verify_key(&SecretString::from(KEY), &http)
        .await
        .unwrap_err();
    assert_eq!(queue.kind, ProviderErrorKind::InvalidKey, "{queue}");
    assert!(
        queue.message.contains("Could not validate credentials"),
        "{}",
        queue.message
    );
}

#[tokio::test]
async fn a_locked_account_is_no_credit_and_a_missing_permission_is_invalid_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "locked/account"))
        .respond_with(json_response(403, fixture("error_403_locked.json")))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "no/permission"))
        .respond_with(json_response(
            403,
            r#"{"detail":"This API key does not have access to this resource"}"#.to_owned(),
        ))
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();

    let locked = adapter(&server, "locked/account")
        .verify_key(&SecretString::from(KEY), &http)
        .await
        .unwrap_err();
    assert_eq!(locked.kind, ProviderErrorKind::NoCredit, "{locked}");
    assert_eq!(locked.http_status, Some(403));

    let forbidden = adapter(&server, "no/permission")
        .verify_key(&SecretString::from(KEY), &http)
        .await
        .unwrap_err();
    assert_eq!(forbidden.kind, ProviderErrorKind::InvalidKey, "{forbidden}");
}

#[tokio::test]
async fn rate_limits_and_retry_hints_are_retryable_never_ambiguous() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "rate/limited"))
        .respond_with(
            json_response(429, r#"{"detail":"Too many requests"}"#.to_owned())
                .insert_header("Retry-After", "9"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "server/error"))
        .respond_with(json_response(502, r#"{"detail":"bad gateway"}"#.to_owned()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .and(query_param("endpoint_id", "needs/retry"))
        .respond_with(
            json_response(424, r#"{"detail":"upstream failed"}"#.to_owned())
                .insert_header("X-Fal-Needs-Retry", "1"),
        )
        .mount(&server)
        .await;
    let http = HttpClient::new().unwrap();
    let verify_with = |endpoint: &'static str| {
        let adapter = adapter(&server, endpoint);
        let http = http.clone();
        async move {
            adapter
                .verify_key(&SecretString::from(KEY), &http)
                .await
                .unwrap_err()
        }
    };

    assert_eq!(
        verify_with("rate/limited").await.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(9)
        }
    );
    assert_eq!(
        verify_with("server/error").await.kind,
        ProviderErrorKind::Transient
    );
    assert_eq!(
        verify_with("needs/retry").await.kind,
        ProviderErrorKind::Transient
    );
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models/pricing"))
        .respond_with(json_response(
            401,
            format!(r#"{{"detail":"Rejected credentials {KEY}"}}"#),
        ))
        .mount(&server)
        .await;

    let err = verify(&server, KEY).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    let secret_part = KEY.split(':').nth(1).unwrap();
    for leaked in [KEY, secret_part] {
        assert!(!err.message.contains(leaked), "{}", err.message);
        assert!(!err.to_string().contains(leaked));
        assert!(!format!("{err:?}").contains(leaked));
    }
}

#[test]
fn the_adapter_identifies_itself_as_the_media_provider() {
    let adapter = FalAdapter::from_env();
    assert_eq!(adapter.id(), ProviderId::new("fal").unwrap());
    assert_eq!(
        adapter.capabilities(),
        &[
            Capability::Image,
            Capability::Video,
            Capability::LipSync,
            Capability::Music,
            Capability::Sfx
        ]
    );
    assert_eq!(adapter.verify_endpoint_id(), DEFAULT_VERIFY_ENDPOINT_ID);
}
