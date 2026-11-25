//! OpenRouter structured chat generation (`POST /chat/completions`, capability `Text`) against a
//! wiremock server (constitution IV: no real call). Fixtures: `tests/fixtures/openrouter/`.

use std::net::TcpListener;
use std::time::Duration;

use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::{Capability, Timestamp, UsdMicros};
use tc_providers::openrouter::{OpenRouterAdapter, OpenRouterConfig};
use tc_providers::{
    CallCtx, GenOutput, GenRequest, HttpClient, ProviderAdapter, ProviderError, ProviderErrorKind,
    RemoteHandle, Submission, TextRequest, UploadCache,
};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-or-v1-0123456789abcdef0123456789abcdef";
const CHAT_PATH: &str = "/api/v1/chat/completions";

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

/// A model of the catalog, as data: neutral id, only what the test needs.
fn spec(model_id: &str, defaults: Value) -> ModelSpec {
    serde_json::from_value(json!({
        "provider": "openrouter",
        "modelId": model_id,
        "capability": "Text",
        "displayName": "test text model",
        "pricing": {
            "kind": "PerMillionTokens",
            "inputUsdMicrosPerMTok": 2000000,
            "outputUsdMicrosPerMTok": 10000000,
            "estimatedOutputTokens": 4000
        },
        "defaults": defaults,
    }))
    .unwrap()
}

/// A model that takes a `reasoning` switch and a temperature (like the default catalog entry).
fn model() -> ModelSpec {
    spec(
        "vendor/script-model",
        json!({"reasoning": {"effort": "none"}, "temperature": 0.9}),
    )
}

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "shots"],
        "properties": {
            "title": {"type": "string"},
            "shots": {"type": "array", "items": {"type": "object"}}
        }
    })
}

fn text_request() -> TextRequest {
    TextRequest {
        system: "Tu écris des scripts de dessin animé en français.".to_owned(),
        user: "Idée : Mr Lonely et son téléphone rose.".to_owned(),
        schema_name: "ScriptOutput".to_owned(),
        json_schema: schema(),
        max_output_tokens: 8000,
    }
}

struct NoUploads;

impl UploadCache for NoUploads {
    fn get(&self, _blake3: &str) -> Option<String> {
        None
    }
    fn put(&self, _blake3: &str, _url: &str, _expires_at: Timestamp) {}
}

fn adapter(server: &MockServer) -> OpenRouterAdapter {
    OpenRouterAdapter::new(OpenRouterConfig::with_base_url(format!(
        "{}/api/v1",
        server.uri()
    )))
}

async fn submit_with(
    adapter: &OpenRouterAdapter,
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
    request: TextRequest,
) -> Result<GenOutput, ProviderError> {
    match submit_with(&adapter(server), KEY, model, GenRequest::Text(request)).await? {
        Submission::Completed(output) => Ok(output),
        Submission::Queued(handle) => panic!("a synchronous provider queued {handle:?}"),
    }
}

/// Serves `body` (status 200) for any chat completion.
async fn serve(body: String) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(json_response(200, body))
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

/// A completed chat whose message is `content` and whose `finish_reason` is given.
fn chat(content: Value, finish_reason: &str) -> Value {
    json!({
        "id": "gen-test-0001",
        "object": "chat.completion",
        "model": "vendor/script-model",
        "choices": [{
            "index": 0,
            "finish_reason": finish_reason,
            "message": {"role": "assistant", "content": content},
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 20, "total_tokens": 30, "cost": 0.0001},
    })
}

// ---------------------------------------------------------------------------------------------
// Success
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn generation_is_requested_as_documented_and_the_script_is_parsed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(header("http-referer", "https://toon-creator.app"))
        .and(header("x-openrouter-title", "Toon Creator"))
        .and(header("content-type", "application/json"))
        .respond_with(json_response(200, fixture("chat_script_ok.json")))
        .expect(1)
        .mount(&server)
        .await;

    let output = generate(&server, &model(), text_request()).await.unwrap();

    // The exact body of the contract, with the catalog defaults merged in.
    assert_eq!(
        sent_body(&server).await,
        json!({
            "model": "vendor/script-model",
            "messages": [
                {"role": "system", "content": "Tu écris des scripts de dessin animé en français."},
                {"role": "user", "content": "Idée : Mr Lonely et son téléphone rose."},
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "ScriptOutput", "strict": true, "schema": schema()}
            },
            "provider": {"require_parameters": true},
            "max_tokens": 8000,
            "reasoning": {"effort": "none"},
            "temperature": 0.9
        })
    );

    // The structured answer: the model's JSON content, parsed.
    let script = output.json.expect("the parsed script");
    assert_eq!(script["title"], "Le téléphone rose");
    assert_eq!(script["shots"].as_array().unwrap().len(), 5);
    assert_eq!(script["shots"][0]["framing"], "Medium");
    assert_eq!(script["shots"][2]["line"], Value::Null);
    assert_eq!(script["publication"]["hashtags"][0], "#MrLonely");

    // The real cost reported by the provider (USD, number) and its whole usage block.
    assert_eq!(output.reported_cost, Some(UsdMicros::new(41_200)));
    let usage = output.raw_usage.expect("the usage object");
    assert_eq!(usage["prompt_tokens"], 1843);
    assert_eq!(usage["completion_tokens"], 912);
    assert_eq!(usage["cost"], 0.0412);

    assert!(output.media.is_empty());
    assert_eq!(output.word_timings, None);
}

#[tokio::test]
async fn the_reasoning_switch_is_sent_only_when_the_catalog_says_so() {
    let server = serve(chat(json!("{}"), "stop").to_string()).await;

    generate(&server, &spec("vendor/other", json!({})), text_request())
        .await
        .unwrap();

    let body = sent_body(&server).await;
    assert!(body.get("reasoning").is_none(), "{body}");
    assert!(body.get("temperature").is_none(), "{body}");
    assert_eq!(body["model"], "vendor/other");
    assert_eq!(body["provider"], json!({"require_parameters": true}));
}

#[tokio::test]
async fn catalog_defaults_never_override_what_the_request_needs() {
    let model = spec(
        "vendor/pinned",
        json!({
            "max_tokens": 1,
            "model": "other/model",
            "messages": [],
            "response_format": {"type": "text"},
            "provider": {"order": ["ExampleProvider"], "require_parameters": false},
            "top_p": 0.8
        }),
    );
    let server = serve(chat(json!("{}"), "stop").to_string()).await;

    generate(&server, &model, text_request()).await.unwrap();

    let body = sent_body(&server).await;
    assert_eq!(body["max_tokens"], 8000);
    assert_eq!(body["model"], "vendor/pinned");
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(
        body["provider"],
        json!({"order": ["ExampleProvider"], "require_parameters": true}),
        "provider routing hints of the catalog are kept, require_parameters is forced"
    );
    assert_eq!(body["top_p"], 0.8, "other defaults pass through");
}

#[tokio::test]
async fn the_cost_is_rounded_up_to_the_next_micro_dollar_and_may_be_absent() {
    for (cost, expected) in [
        (json!(0.0000011), Some(UsdMicros::new(2))),
        (json!(0.0123), Some(UsdMicros::new(12_300))),
        (json!(0), Some(UsdMicros::ZERO)),
        (json!(null), None),
        (json!("0.5"), None),
        (json!(-1.0), None),
    ] {
        let mut body = chat(json!("{}"), "stop");
        body["usage"]["cost"] = cost.clone();
        let server = serve(body.to_string()).await;

        let output = generate(&server, &model(), text_request()).await.unwrap();

        assert_eq!(output.reported_cost, expected, "cost {cost}");
        assert!(output.raw_usage.is_some());
    }

    let mut without_usage = chat(json!("{}"), "stop");
    without_usage.as_object_mut().unwrap().remove("usage");
    let server = serve(without_usage.to_string()).await;
    let output = generate(&server, &model(), text_request()).await.unwrap();
    assert_eq!(output.reported_cost, None);
    assert_eq!(output.raw_usage, None);
}

#[tokio::test]
async fn every_text_model_of_the_embedded_catalog_is_called_as_its_entry_says() {
    let (catalog, _warnings) = Catalog::load_embedded(None);
    let models: Vec<&ModelSpec> = catalog
        .for_capability(Capability::Text)
        .filter(|model| model.provider.as_str() == "openrouter")
        .collect();
    assert!(!models.is_empty(), "the catalog has OpenRouter text models");

    for model in models {
        let server = serve(chat(json!("{\"ok\":true}"), "stop").to_string()).await;

        let output = generate(&server, model, text_request())
            .await
            .unwrap_or_else(|err| panic!("{}: {err}", model.key()));

        assert_eq!(output.json, Some(json!({"ok": true})));
        let body = sent_body(&server).await;
        assert_eq!(body["model"], model.model_id.as_str());
        assert_eq!(body["provider"]["require_parameters"], true);
        for (name, value) in model.defaults.as_object().unwrap() {
            assert_eq!(
                &body[name.as_str()],
                value,
                "{}: default {name}",
                model.key()
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Failures reported with HTTP 200, and unusable answers
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_error_inside_a_200_answer_is_transient() {
    let top_level = json!({
        "error": {"code": 502, "message": "Provider returned error", "metadata": {"provider_name": "ExampleProvider"}},
        "user_id": "user_123"
    });
    let in_choice = {
        let mut body = chat(json!(""), "stop");
        body["choices"][0]["error"] = json!({"code": 500, "message": "upstream failure"});
        body
    };
    let finish_error = chat(json!(""), "error");
    for (name, body) in [
        (
            "fixture",
            serde_json::from_str(&fixture("chat_200_error.json")).unwrap(),
        ),
        ("top-level error", top_level),
        ("choices[0].error", in_choice),
        ("finish_reason error", finish_error),
    ] {
        let server = serve(body.to_string()).await;

        let err = generate(&server, &model(), text_request())
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Transient, "{name}: {err}");
        assert!(err.kind.auto_retryable());
        assert!(
            err.message.contains("200"),
            "{name}: the message says it came with a 200: {}",
            err.message
        );
    }
}

#[tokio::test]
async fn the_embedded_error_message_and_code_are_reported() {
    let server = serve(fixture("chat_200_error.json")).await;

    let err = generate(&server, &model(), text_request())
        .await
        .unwrap_err();

    assert!(
        err.message.contains("Provider returned error"),
        "{}",
        err.message
    );
    assert_eq!(err.provider_code.as_deref(), Some("502"));
}

#[tokio::test]
async fn empty_content_cut_by_the_length_limit_asks_for_a_larger_budget() {
    let server = serve(fixture("chat_length_empty.json")).await;

    let err = generate(&server, &model(), text_request())
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert!(err.message.contains("max_tokens"), "{}", err.message);
    assert!(err.message.contains("8000"), "{}", err.message);
    assert!(!err.kind.auto_retryable());
}

#[tokio::test]
async fn content_that_is_not_json_is_an_invalid_request() {
    for content in [
        json!("Voici le script : il était une fois..."),
        json!("{\"title\": \"coupé"),
        json!("```json\n{\"title\": \"x\"}\n```"),
        json!(""),
        json!(null),
        json!(42),
    ] {
        let server = serve(chat(content.clone(), "stop").to_string()).await;

        let err = generate(&server, &model(), text_request())
            .await
            .unwrap_err();

        assert_eq!(
            err.kind,
            ProviderErrorKind::InvalidRequest,
            "{content}: {err}"
        );
        assert!(err.message.contains("answer"), "{content}: {}", err.message);
    }
}

#[tokio::test]
async fn truncated_json_after_the_length_limit_also_points_at_max_tokens() {
    let server = serve(chat(json!("{\"title\": \"Le télé"), "length").to_string()).await;

    let err = generate(&server, &model(), text_request())
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert!(err.message.contains("max_tokens"), "{}", err.message);
}

#[tokio::test]
async fn an_answer_without_any_choice_is_an_unknown_error() {
    for body in [
        json!({"id": "gen-1", "choices": []}),
        json!({"id": "gen-1"}),
    ] {
        let server = serve(body.to_string()).await;

        let err = generate(&server, &model(), text_request())
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Unknown, "{body}: {err}");
    }
    let server = serve("<html>not json</html>".to_owned()).await;
    let err = generate(&server, &model(), text_request())
        .await
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Unknown, "{err}");
    assert!(!err.message.contains("<html>"), "the body is not echoed");
}

// ---------------------------------------------------------------------------------------------
// HTTP errors (contracts/provider-adapter.md section 3)
// ---------------------------------------------------------------------------------------------

async fn failing(status: u16, body: String, retry_after: Option<&str>) -> ProviderError {
    let server = MockServer::start().await;
    let mut response = json_response(status, body);
    if let Some(seconds) = retry_after {
        response = response.insert_header("retry-after", seconds);
    }
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    generate(&server, &model(), text_request())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_402_is_no_credit() {
    let err = failing(402, fixture("chat_402.json"), None).await;

    assert_eq!(err.kind, ProviderErrorKind::NoCredit, "{err}");
    assert_eq!(err.http_status, Some(402));
    assert!(
        err.message.contains("Insufficient credits"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn a_402_for_the_in_flight_budget_is_a_rate_limit() {
    let body = json!({"error": {
        "code": 402,
        "message": "In-flight spend budget reached, retry shortly",
        "metadata": {"limit_source": "openrouter_in_flight_budget"}
    }});

    let err = failing(402, body.to_string(), Some("5")).await;

    assert_eq!(
        err.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(5)
        },
        "{err}"
    );
    assert_eq!(err.http_status, Some(402));
    assert_eq!(
        err.provider_code.as_deref(),
        Some("openrouter_in_flight_budget")
    );
}

#[tokio::test]
async fn a_403_moderation_is_content_rejected_with_its_reasons_but_not_the_flagged_input() {
    let err = failing(403, fixture("chat_403_moderation.json"), None).await;

    assert_eq!(err.kind, ProviderErrorKind::ContentRejected, "{err}");
    assert_eq!(err.http_status, Some(403));
    assert!(
        err.message.contains("harassment, violence"),
        "{}",
        err.message
    );
    assert!(
        !err.message.contains("menace son voisin"),
        "the flagged input is not copied: {}",
        err.message
    );
}

#[tokio::test]
async fn a_429_is_rate_limited_with_the_retry_after_delay() {
    let err = failing(429, fixture("chat_429.json"), Some("7")).await;

    assert_eq!(
        err.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(7)
        },
        "{err}"
    );
    assert!(err.kind.auto_retryable());

    let without_delay = failing(429, fixture("chat_429.json"), None).await;
    assert_eq!(
        without_delay.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: None
        }
    );
}

#[tokio::test]
async fn other_statuses_follow_the_contract_table() {
    for (status, kind) in [
        (400, ProviderErrorKind::InvalidRequest),
        (401, ProviderErrorKind::InvalidKey),
        (403, ProviderErrorKind::InvalidKey),
        (408, ProviderErrorKind::Transient),
        (502, ProviderErrorKind::Transient),
        (503, ProviderErrorKind::Transient),
    ] {
        let body = json!({"error": {"code": status, "message": "some message"}});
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
        .and(path(CHAT_PATH))
        .respond_with(
            json_response(200, fixture("chat_script_ok.json"))
                .set_delay(Duration::from_millis(1500)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let adapter = OpenRouterAdapter::new(
        OpenRouterConfig::with_base_url(format!("{}/api/v1", server.uri()))
            .with_request_timeout(Duration::from_millis(200)),
    );

    let err = submit_with(&adapter, KEY, &model(), GenRequest::Text(text_request()))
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
    let adapter = OpenRouterAdapter::new(OpenRouterConfig::with_base_url(format!(
        "http://127.0.0.1:{port}/api/v1"
    )));

    let err = submit_with(&adapter, KEY, &model(), GenRequest::Text(text_request()))
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
    assert!(!err.message.contains(KEY), "{}", err.message);
}

#[test]
fn the_default_request_timeout_is_generous_and_configurable() {
    let config = OpenRouterConfig::default();
    assert!(config.request_timeout >= Duration::from_secs(120));
    let short = config.with_request_timeout(Duration::from_secs(5));
    assert_eq!(short.request_timeout, Duration::from_secs(5));
}

#[tokio::test]
async fn errors_never_contain_the_key_even_when_the_provider_echoes_it() {
    let opaque = "opaque-openrouter-key-99aa88bb77";
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(json_response(
            401,
            json!({"error": {"code": 401, "message": format!("the key {opaque} is wrong")}})
                .to_string(),
        ))
        .mount(&server)
        .await;

    let err = submit_with(
        &adapter(&server),
        opaque,
        &model(),
        GenRequest::Text(text_request()),
    )
    .await
    .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    assert!(!err.message.contains(opaque), "{}", err.message);
    assert!(!err.to_string().contains(opaque));
    assert!(!format!("{err:?}").contains(opaque));

    // The same holds for an error embedded in a 200 answer.
    let embedded = serve(
        json!({"error": {"code": 500, "message": format!("boom with {opaque}")}}).to_string(),
    )
    .await;
    let err = submit_with(
        &adapter(&embedded),
        opaque,
        &model(),
        GenRequest::Text(text_request()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Transient);
    assert!(!err.message.contains(opaque), "{}", err.message);
}

// ---------------------------------------------------------------------------------------------
// Capabilities and the synchronous contract
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_request_of_another_capability_is_refused() {
    let server = MockServer::start().await;
    let request = GenRequest::Sfx(tc_providers::SfxRequest {
        prompt: "door slam".to_owned(),
        duration_s: 1.0,
    });

    let err = submit_with(&adapter(&server), KEY, &model(), request)
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert!(err.message.contains("Text"), "{}", err.message);
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_request_without_output_budget_is_refused_before_anything_is_sent() {
    let server = serve(chat(json!("{}"), "stop").to_string()).await;
    let mut request = text_request();
    request.max_output_tokens = 0;

    let err = generate(&server, &model(), request).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert!(err.message.contains("max_output_tokens"), "{}", err.message);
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

    let poll = adapter.poll(&ctx, &model(), &handle).await.unwrap_err();
    let cancel = adapter.cancel(&ctx, &handle).await.unwrap_err();

    for err in [poll, cancel] {
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
        assert!(err.message.contains("synchronous"), "{}", err.message);
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
