//! OpenRouter key verification (`GET /key`) against a wiremock server (constitution IV: no real
//! call). Fixtures: `tests/fixtures/openrouter/`.

use std::net::TcpListener;

use secrecy::SecretString;
use serde_json::json;
use tc_domain::{Capability, ProviderId, UsdMicros};
use tc_providers::openrouter::{OpenRouterAdapter, OpenRouterConfig};
use tc_providers::{HttpClient, ProviderAdapter, ProviderErrorKind};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-or-v1-0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/openrouter/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
}

fn json_response(status: u16, body: String) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(body, "application/json")
}

/// An adapter whose base URL is the mock server, with the real `/api/v1` prefix.
fn adapter(server: &MockServer) -> OpenRouterAdapter {
    OpenRouterAdapter::new(OpenRouterConfig::with_base_url(format!(
        "{}/api/v1",
        server.uri()
    )))
}

async fn verify(
    server: &MockServer,
    key: &str,
) -> Result<tc_providers::AccountStatus, tc_providers::ProviderError> {
    let http = HttpClient::new().unwrap();
    adapter(server)
        .verify_key(&SecretString::from(key), &http)
        .await
}

#[tokio::test]
async fn verify_key_reads_label_and_remaining_credit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(header("http-referer", "https://toon-creator.app"))
        .and(header("x-openrouter-title", "Toon Creator"))
        .respond_with(json_response(200, fixture("key_ok.json")))
        .expect(1)
        .mount(&server)
        .await;

    let status = verify(&server, KEY).await.unwrap();

    assert_eq!(status.label.as_deref(), Some("Toon Creator"));
    assert_eq!(status.credit_usd, Some(UsdMicros::new(74_500_000)));
    let detail = status.detail.expect("usage detail");
    assert!(detail.contains("$25.50"), "{detail}");
    assert!(detail.contains("$100.00"), "{detail}");
}

#[tokio::test]
async fn a_key_without_spending_limit_reports_no_credit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(json_response(
            200,
            json!({"data": {
                "label": "unlimited",
                "limit": null,
                "limit_remaining": null,
                "usage": 3.2,
                "is_free_tier": true
            }})
            .to_string(),
        ))
        .mount(&server)
        .await;

    let status = verify(&server, KEY).await.unwrap();

    assert_eq!(status.label.as_deref(), Some("unlimited"));
    assert_eq!(status.credit_usd, None, "no limit means no known credit");
    let detail = status.detail.expect("usage detail");
    assert!(detail.contains("$3.20"), "{detail}");
    assert!(detail.contains("free tier"), "{detail}");
}

#[tokio::test]
async fn a_minimal_answer_is_accepted() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(json_response(200, json!({"data": {}}).to_string()))
        .mount(&server)
        .await;

    let status = verify(&server, KEY).await.unwrap();

    assert_eq!(status.label, None);
    assert_eq!(status.credit_usd, None);
}

#[tokio::test]
async fn a_rejected_key_is_invalid_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(json_response(401, fixture("key_401.json")))
        .expect(1)
        .mount(&server)
        .await;

    let err = verify(&server, KEY).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey, "{err}");
    assert_eq!(err.http_status, Some(401));
    assert!(err.message.contains("User not found."), "{}", err.message);
}

#[tokio::test]
async fn server_errors_and_rate_limits_are_retryable_never_ambiguous() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(json_response(
            503,
            json!({"error": {"code": 503, "message": "overloaded"}}).to_string(),
        ))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(
            json_response(
                429,
                json!({"error": {"code": 429, "message": "slow down"}}).to_string(),
            )
            .insert_header("Retry-After", "12"),
        )
        .mount(&server)
        .await;

    let first = verify(&server, KEY).await.unwrap_err();
    assert_eq!(first.kind, ProviderErrorKind::Transient, "{first}");
    assert_eq!(first.http_status, Some(503));

    let second = verify(&server, KEY).await.unwrap_err();
    assert_eq!(
        second.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(12)
        },
        "{second}"
    );
}

#[tokio::test]
async fn a_non_json_success_answer_is_an_unknown_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>captive portal</html>"))
        .mount(&server)
        .await;

    let err = verify(&server, KEY).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Unknown, "{err}");
}

#[tokio::test]
async fn an_unreachable_server_is_transient_not_ambiguous() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let adapter = OpenRouterAdapter::new(OpenRouterConfig::with_base_url(format!(
        "http://127.0.0.1:{port}/api/v1"
    )));
    let http = HttpClient::new().unwrap();

    let err = adapter
        .verify_key(&SecretString::from(KEY), &http)
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    // A key shape no pattern recognises: only the registered-secret masking can hide it.
    let opaque = "opaque-openrouter-key-7788aabbcc";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(json_response(
            401,
            json!({"error": {"code": 401, "message": format!("bad credential {opaque}")}})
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

#[tokio::test]
async fn a_label_that_echoes_the_key_is_masked() {
    let opaque = "opaque-openrouter-key-1122ddeeff";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/key"))
        .respond_with(json_response(
            200,
            json!({"data": {"label": opaque, "limit_remaining": 1}}).to_string(),
        ))
        .mount(&server)
        .await;

    let status = verify(&server, opaque).await.unwrap();

    let label = status.label.expect("label");
    assert!(!label.contains(opaque), "{label}");
    assert_eq!(status.credit_usd, Some(UsdMicros::new(1_000_000)));
}

#[test]
fn the_adapter_identifies_itself_as_the_text_provider() {
    let adapter = OpenRouterAdapter::new(OpenRouterConfig::default());
    assert_eq!(adapter.id(), ProviderId::new("openrouter").unwrap());
    assert_eq!(adapter.capabilities(), &[Capability::Text]);
}
