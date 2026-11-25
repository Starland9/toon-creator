//! fal error classification (contracts/provider-adapter.md section 5).
//!
//! fal speaks several error shapes: `{"detail": "text"}` (queue, 401/403),
//! `{"detail": [{"loc", "msg", "type", ...}]}` (422), and `{"error": {"type", "message"}}`
//! (platform API). [`map_error`] reads any of them and is a pure function of the response,
//! shared by key verification, submission, polling and cancellation.

use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::ErrorResponse;

/// Header fal sets when the failed request can safely be sent again.
pub const NEEDS_RETRY_HEADER: &str = "x-fal-needs-retry";

/// Words of a 403 message that say the account is out of money (or blocked for it); any other
/// 403 is a permission problem with the key.
const NO_CREDIT_WORDS: [&str; 4] = ["locked", "balance", "credit", "limit"];
/// Error types (422, or the `error_type` of a failed job) that mean the provider refused the
/// content.
const MODERATION_TYPES: [&str; 2] = ["content_policy_violation", "no_media_generated"];
/// Longest job error text kept in a message, in characters.
const MAX_JOB_ERROR_CHARS: usize = 500;

/// What a fal error body says, whatever its shape.
#[derive(Debug, Default, PartialEq)]
struct Parsed {
    /// Readable text, when the body has one.
    message: Option<String>,
    /// Error types: the `type` of each 422 issue, or of the `error` object.
    types: Vec<String>,
}

/// Classifies a non-success fal response.
pub fn map_error(response: &ErrorResponse) -> ProviderError {
    let parsed = parse_body(&response.body);
    let moderation = parsed
        .types
        .iter()
        .find(|kind| MODERATION_TYPES.contains(&kind.as_str()));
    let text = parsed.message.as_deref().unwrap_or(&response.body);

    let kind = if needs_retry(response) {
        ProviderErrorKind::Transient
    } else {
        match response.status {
            403 if mentions_no_credit(text) => ProviderErrorKind::NoCredit,
            422 if moderation.is_some() => ProviderErrorKind::ContentRejected,
            // On a status or result request this means the job expired; on a submission, an
            // unknown endpoint: either way the model cannot serve the call.
            404 => ProviderErrorKind::ModelUnavailable,
            413 => ProviderErrorKind::InvalidRequest,
            status if status >= 500 => ProviderErrorKind::Transient,
            status => ProviderErrorKind::from_http_status(status, response.retry_after_s),
        }
    };
    let provider_code = moderation.or_else(|| parsed.types.first()).cloned();
    ProviderError::from_classified_response(kind, response.status, text, provider_code)
}

/// `true` when fal says the same request may be sent again (the failure was on its side and
/// nothing was billed).
fn needs_retry(response: &ErrorResponse) -> bool {
    header_needs_retry(&response.headers)
}

/// `true` when `headers` carry `X-Fal-Needs-Retry: 1` (or `true`).
pub(super) fn header_needs_retry(headers: &HeaderMap) -> bool {
    headers
        .get(NEEDS_RETRY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

/// The failure of a job that fal reports in a `COMPLETED` status (`error`, `error_type`):
/// `Transient` when fal says it may be retried, `ContentRejected` for a moderation refusal
/// (by type, or named in the text), `Unknown` for anything else. The text is bounded and masked.
pub(super) fn job_error(error: &str, error_type: Option<&str>, needs_retry: bool) -> ProviderError {
    let lower = error.to_lowercase();
    let moderated = error_type.is_some_and(|kind| MODERATION_TYPES.contains(&kind))
        || MODERATION_TYPES.iter().any(|kind| lower.contains(kind));
    let kind = if needs_retry {
        ProviderErrorKind::Transient
    } else if moderated {
        ProviderErrorKind::ContentRejected
    } else {
        ProviderErrorKind::Unknown
    };
    let text: String = error.trim().chars().take(MAX_JOB_ERROR_CHARS).collect();
    let mut failure = ProviderError::new(kind, format!("fal job failed: {text}"));
    failure.provider_code = error_type.map(str::to_owned);
    failure
}

fn mentions_no_credit(text: &str) -> bool {
    let lower = text.to_lowercase();
    NO_CREDIT_WORDS.iter().any(|word| lower.contains(word))
}

/// Reads `{"detail": "text"}`, `{"detail": [{loc, msg, type}]}`, `{"detail": {message, type}}`,
/// `{"error": {"type", "message"}}`, `{"error": "text"}` and `{"message": "text"}`.
fn parse_body(body: &str) -> Parsed {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Parsed::default();
    };
    if let Some(detail) = value.get("detail") {
        match detail {
            Value::String(text) => {
                return Parsed {
                    message: non_empty(text),
                    types: Vec::new(),
                };
            }
            Value::Array(issues) => return parse_issues(issues),
            Value::Object(_) => return parse_error_object(detail),
            _ => {}
        }
    }
    match value.get("error") {
        Some(Value::String(text)) => Parsed {
            message: non_empty(text),
            types: Vec::new(),
        },
        Some(error @ Value::Object(_)) => parse_error_object(error),
        _ => Parsed {
            message: value
                .get("message")
                .and_then(Value::as_str)
                .and_then(non_empty),
            types: Vec::new(),
        },
    }
}

fn parse_error_object(object: &Value) -> Parsed {
    Parsed {
        message: ["message", "msg"]
            .iter()
            .find_map(|field| object.get(*field).and_then(Value::as_str))
            .and_then(non_empty),
        types: object
            .get("type")
            .and_then(Value::as_str)
            .and_then(non_empty)
            .into_iter()
            .collect(),
    }
}

/// One `location: message` entry per issue; the echoed `input` is deliberately not read.
fn parse_issues(issues: &[Value]) -> Parsed {
    let mut messages = Vec::new();
    let mut types = Vec::new();
    for issue in issues {
        if let Some(kind) = issue
            .get("type")
            .and_then(Value::as_str)
            .and_then(non_empty)
        {
            types.push(kind);
        }
        let Some(what) = issue
            .get("msg")
            .and_then(Value::as_str)
            .and_then(non_empty)
            .or_else(|| types.last().cloned())
        else {
            continue;
        };
        let location = issue
            .get("loc")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .map(|part| match part {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(".")
            })
            .unwrap_or_default();
        messages.push(if location.is_empty() {
            what
        } else {
            format!("{location}: {what}")
        });
    }
    Parsed {
        message: (!messages.is_empty()).then(|| messages.join("; ")),
        types,
    }
}

fn non_empty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ProviderErrorKind as K;

    fn fixture(name: &str) -> String {
        let path = format!("{}/tests/fixtures/fal/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {path}: {e}"))
    }

    fn map(status: u16, body: &str) -> ProviderError {
        map_error(&ErrorResponse::new(status, body))
    }

    #[test]
    fn a_401_is_invalid_key_in_the_queue_and_platform_shapes() {
        let queue = map(401, &fixture("error_401.json"));
        assert_eq!(queue.kind, K::InvalidKey);
        assert_eq!(queue.http_status, Some(401));
        assert_eq!(queue.message, "HTTP 401: Could not validate credentials");
        assert_eq!(queue.provider_code, None);

        let platform = map(401, &fixture("pricing_401.json"));
        assert_eq!(platform.kind, K::InvalidKey);
        assert_eq!(
            platform.message,
            "HTTP 401: Invalid or missing authentication credentials"
        );
        assert_eq!(
            platform.provider_code.as_deref(),
            Some("authorization_error")
        );
    }

    #[test]
    fn a_403_is_no_credit_when_the_message_speaks_of_money_or_a_lock() {
        let locked = map(403, &fixture("error_403_locked.json"));
        assert_eq!(locked.kind, K::NoCredit);
        assert!(
            locked.message.contains("User is locked"),
            "{}",
            locked.message
        );

        for message in [
            "Your account balance is too low",
            "Not enough CREDITS to run this model",
            "Monthly spending limit reached",
            "ACCOUNT LOCKED",
            "Exhausted balance",
        ] {
            let body = serde_json::json!({ "detail": message }).to_string();
            assert_eq!(map(403, &body).kind, K::NoCredit, "{message}");
        }
        // Same words in the platform error shape.
        let platform =
            serde_json::json!({"error": {"type": "forbidden", "message": "balance exhausted"}});
        assert_eq!(map(403, &platform.to_string()).kind, K::NoCredit);

        for message in [
            "This API key does not have access to this resource",
            "Forbidden",
        ] {
            let body = serde_json::json!({ "detail": message }).to_string();
            assert_eq!(map(403, &body).kind, K::InvalidKey, "{message}");
        }
        assert_eq!(map(403, "").kind, K::InvalidKey);
        assert_eq!(map(403, "<html>nope</html>").kind, K::InvalidKey);
    }

    #[test]
    fn a_422_distinguishes_moderation_from_a_bad_request() {
        let policy = map(422, &fixture("error_422_content_policy.json"));
        assert_eq!(policy.kind, K::ContentRejected);
        assert_eq!(
            policy.provider_code.as_deref(),
            Some("content_policy_violation")
        );
        assert!(
            policy.message.contains("content checker"),
            "{}",
            policy.message
        );
        assert!(
            !policy.message.contains("a prompt"),
            "the echoed input is not copied: {}",
            policy.message
        );

        let no_media = map(
            422,
            r#"{"detail":[{"loc":["body"],"msg":"The model did not generate any media","type":"no_media_generated"}]}"#,
        );
        assert_eq!(no_media.kind, K::ContentRejected);
        assert_eq!(
            no_media.provider_code.as_deref(),
            Some("no_media_generated")
        );

        let invalid = map(
            422,
            r#"{"detail":[{"loc":["body","duration"],"msg":"Input should be 5 or 10","type":"literal_error"}]}"#,
        );
        assert_eq!(invalid.kind, K::InvalidRequest);
        assert_eq!(invalid.provider_code.as_deref(), Some("literal_error"));
        assert_eq!(
            invalid.message,
            "HTTP 422: body.duration: Input should be 5 or 10"
        );

        // A moderation item among other issues still wins.
        let mixed = map(
            422,
            r#"{"detail":[{"loc":["body","a"],"msg":"bad","type":"value_error"},{"loc":["body","prompt"],"msg":"flagged","type":"content_policy_violation"}]}"#,
        );
        assert_eq!(mixed.kind, K::ContentRejected);

        let text = map(422, r#"{"detail":"Unprocessable"}"#);
        assert_eq!(text.kind, K::InvalidRequest);
    }

    #[test]
    fn the_other_statuses_follow_the_contract_table() {
        let detail = r#"{"detail":"something"}"#;
        let cases = [
            (400, K::InvalidRequest),
            (404, K::ModelUnavailable),
            (413, K::InvalidRequest),
            (
                429,
                K::RateLimited {
                    retry_after_s: None,
                },
            ),
            (500, K::Transient),
            (502, K::Transient),
            (503, K::Transient),
            (504, K::Transient),
            (418, K::Unknown),
        ];
        for (status, kind) in cases {
            let err = map(status, detail);
            assert_eq!(err.kind, kind, "status {status}");
            assert_eq!(err.http_status, Some(status));
            assert_eq!(err.message, format!("HTTP {status}: something"));
        }
    }

    #[test]
    fn rate_limits_carry_the_retry_after_header() {
        let response =
            ErrorResponse::new(429, r#"{"detail":"Too many requests"}"#).with_retry_after(3);
        assert_eq!(
            map_error(&response).kind,
            K::RateLimited {
                retry_after_s: Some(3)
            }
        );
    }

    #[test]
    fn the_needs_retry_header_makes_any_failure_transient() {
        for value in ["1", "true", "True"] {
            let response = ErrorResponse::new(422, fixture("error_422_content_policy.json"))
                .with_header(NEEDS_RETRY_HEADER, value);
            let err = map_error(&response);
            assert_eq!(err.kind, K::Transient, "{value}");
            assert_eq!(err.http_status, Some(422));
        }
        for value in ["0", "false", ""] {
            let response = ErrorResponse::new(422, fixture("error_422_content_policy.json"))
                .with_header(NEEDS_RETRY_HEADER, value);
            assert_eq!(map_error(&response).kind, K::ContentRejected, "{value:?}");
        }
    }

    #[test]
    fn bodies_in_no_known_shape_fall_back_to_the_excerpt() {
        let html = map(502, "<html>Bad gateway</html>");
        assert_eq!(html.kind, K::Transient);
        assert_eq!(html.message, "HTTP 502: <html>Bad gateway</html>");
        assert_eq!(map(503, "").message, "HTTP 503");
        let other = map(400, r#"{"unexpected": 1}"#);
        assert_eq!(other.kind, K::InvalidRequest);
        assert!(other.message.contains("unexpected"), "{}", other.message);
    }

    #[test]
    fn messages_are_masked() {
        let err = map(
            401,
            r#"{"detail":"bad Authorization: Key 0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9:5f6e7d8c9b0a1f2e"}"#,
        );
        assert!(!err.message.contains("5f6e7d8c9b0a1f2e"), "{}", err.message);
    }
}
