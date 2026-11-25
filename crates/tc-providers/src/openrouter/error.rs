//! OpenRouter error classification (contracts/provider-adapter.md section 3).
//!
//! Errors are `{"error": {"code", "message", "metadata"?}}` where `code` repeats the HTTP status.
//! [`map_error`] is a pure function of the response, shared by key verification and generation.

use serde::Deserialize;
use serde_json::Value;

use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::ErrorResponse;

/// `metadata.limit_source` of a 402 that is a temporary rate limit, not an empty account.
const IN_FLIGHT_BUDGET: &str = "openrouter_in_flight_budget";

/// `{"error": {...}}`; every field is optional so that a partial body still yields a message.
#[derive(Debug, Deserialize)]
struct Envelope {
    error: Option<ErrorBody>,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    code: Option<Value>,
    message: Option<String>,
    metadata: Option<Value>,
}

/// Classifies a non-success OpenRouter response (`code` repeats the HTTP status, which is what
/// decides; the body refines 402 and 403 and supplies the message).
pub fn map_error(response: &ErrorResponse) -> ProviderError {
    let error = serde_json::from_str::<Envelope>(&response.body)
        .ok()
        .and_then(|envelope| envelope.error);
    let message = error
        .as_ref()
        .and_then(|body| body.message.as_deref())
        .map(str::trim)
        .filter(|message| !message.is_empty());
    let metadata = error.as_ref().and_then(|body| body.metadata.as_ref());
    let limit_source = metadata
        .and_then(|metadata| metadata.get("limit_source"))
        .and_then(Value::as_str);
    let reasons: Vec<&str> = metadata
        .and_then(|metadata| metadata.get("reasons"))
        .and_then(Value::as_array)
        .map(|reasons| reasons.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let kind = match response.status {
        402 if limit_source == Some(IN_FLIGHT_BUDGET) => ProviderErrorKind::RateLimited {
            retry_after_s: response.retry_after_s,
        },
        403 if !reasons.is_empty() => ProviderErrorKind::ContentRejected,
        status => ProviderErrorKind::from_http_status(status, response.retry_after_s),
    };

    let mut detail = message.unwrap_or(&response.body).to_owned();
    if kind == ProviderErrorKind::ContentRejected {
        // The reasons are categories ("violence"); the flagged input itself is never copied.
        detail.push_str(&format!(" (reasons: {})", reasons.join(", ")));
    }
    let provider_code = limit_source.map(str::to_owned).or_else(|| {
        error
            .as_ref()
            .and_then(|body| body.code.as_ref())
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    ProviderError::from_classified_response(kind, response.status, &detail, provider_code)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::error::ProviderErrorKind as K;

    fn body(code: u16, message: &str, metadata: serde_json::Value) -> String {
        json!({"error": {"code": code, "message": message, "metadata": metadata}}).to_string()
    }

    fn map(status: u16, body: &str) -> ProviderError {
        map_error(&ErrorResponse::new(status, body))
    }

    #[test]
    fn statuses_follow_the_contract_table() {
        let plain = |status| body(status, "some message", serde_json::Value::Null);
        let cases = [
            (400, K::InvalidRequest),
            (401, K::InvalidKey),
            (402, K::NoCredit),
            (403, K::InvalidKey),
            (404, K::InvalidRequest),
            (408, K::Transient),
            (
                429,
                K::RateLimited {
                    retry_after_s: None,
                },
            ),
            (500, K::Transient),
            (502, K::Transient),
            (503, K::Transient),
            (418, K::Unknown),
        ];
        for (status, kind) in cases {
            let err = map(status, &plain(status));
            assert_eq!(err.kind, kind, "status {status}");
            assert_eq!(err.http_status, Some(status));
            assert_eq!(
                err.message,
                format!("HTTP {status}: some message"),
                "status {status}"
            );
        }
    }

    #[test]
    fn rate_limits_carry_the_retry_after_header() {
        let response =
            ErrorResponse::new(429, body(429, "slow down", json!(null))).with_retry_after(12);
        assert_eq!(
            map_error(&response).kind,
            K::RateLimited {
                retry_after_s: Some(12)
            }
        );
    }

    #[test]
    fn a_402_is_no_credit_except_for_the_in_flight_budget_which_is_a_rate_limit() {
        let credit = map(
            402,
            &body(
                402,
                "Insufficient credits. Add more using https://openrouter.ai/credits",
                json!(null),
            ),
        );
        assert_eq!(credit.kind, K::NoCredit);

        let in_flight = ErrorResponse::new(
            402,
            body(
                402,
                "In-flight spend budget reached",
                json!({"limit_source": "openrouter_in_flight_budget"}),
            ),
        )
        .with_retry_after(5);
        let err = map_error(&in_flight);
        assert_eq!(
            err.kind,
            K::RateLimited {
                retry_after_s: Some(5)
            }
        );
        assert_eq!(err.http_status, Some(402));
        assert_eq!(
            err.provider_code.as_deref(),
            Some("openrouter_in_flight_budget")
        );

        let other_limit = map(
            402,
            &body(402, "key limit", json!({"limit_source": "key_limit"})),
        );
        assert_eq!(other_limit.kind, K::NoCredit);
        assert_eq!(other_limit.provider_code.as_deref(), Some("key_limit"));
    }

    #[test]
    fn a_403_with_moderation_reasons_is_content_rejected() {
        let moderated = map(
            403,
            &body(
                403,
                "Your chosen model requires moderation and your input was flagged",
                json!({"reasons": ["violence", "hate"], "flagged_input": "secret prompt text",
                       "provider_name": "SomeProvider", "model_slug": "vendor/model"}),
            ),
        );
        assert_eq!(moderated.kind, K::ContentRejected);
        assert!(
            moderated.message.contains("violence, hate"),
            "{}",
            moderated.message
        );
        assert!(
            !moderated.message.contains("secret prompt text"),
            "the flagged input is not copied into errors"
        );

        let plain = map(403, &body(403, "forbidden", json!(null)));
        assert_eq!(plain.kind, K::InvalidKey);
        let empty_reasons = map(403, &body(403, "forbidden", json!({"reasons": []})));
        assert_eq!(empty_reasons.kind, K::InvalidKey);
    }

    #[test]
    fn a_string_code_is_kept_as_the_provider_code() {
        let err = map(
            400,
            &json!({"error": {"code": "invalid_prompt", "message": "bad"}}).to_string(),
        );
        assert_eq!(err.kind, K::InvalidRequest);
        assert_eq!(err.provider_code.as_deref(), Some("invalid_prompt"));
        let numeric = map(400, &body(400, "bad", json!(null)));
        assert_eq!(
            numeric.provider_code, None,
            "a numeric code repeats the status"
        );
    }

    #[test]
    fn bodies_that_are_not_the_documented_envelope_fall_back_to_the_excerpt() {
        let html = map(502, "<html>Bad gateway</html>");
        assert_eq!(html.kind, K::Transient);
        assert_eq!(html.message, "HTTP 502: <html>Bad gateway</html>");

        let empty = map(503, "");
        assert_eq!(empty.message, "HTTP 503");

        let other_json = map(401, r#"{"detail":"nope"}"#);
        assert_eq!(other_json.kind, K::InvalidKey);
        assert!(
            other_json.message.contains("nope"),
            "{}",
            other_json.message
        );
    }

    #[test]
    fn messages_are_masked() {
        let err = map(
            401,
            &body(
                401,
                "bad Authorization: Bearer sk-or-v1-0123456789abcdef0123456789",
                json!(null),
            ),
        );
        assert!(!err.message.contains("0123456789abcdef"), "{}", err.message);
    }
}
