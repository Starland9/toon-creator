//! ElevenLabs error classification (contracts/provider-adapter.md section 4).
//!
//! The body is `{"detail": {"type", "code", "message", "status"?}}`, or, for validation errors
//! (422), `{"detail": [{"loc", "msg", "type"}]}`. [`map_error`] is a pure function of the
//! response, shared by key verification, voice listing and generation.

use serde::Deserialize;

use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::ErrorResponse;

/// Codes (in `detail.code` or `detail.status`) that mean the account has no credit left.
const NO_CREDIT_CODES: [&str; 2] = ["quota_exceeded", "insufficient_credits"];

/// The `detail` of an error body: an object, a list of validation problems, or plain text.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Detail {
    /// `[{"loc", "msg", "type"}]` (422). Tried first: serde would happily read a short array
    /// as the fields of [`DetailObject`].
    Validation(Vec<ValidationIssue>),
    /// `{"type", "code", "message", "status"}` (every field optional).
    Object(DetailObject),
    /// `"Not found"`.
    Text(String),
}

/// `{"detail": ...}`; anything else in the body is ignored.
#[derive(Debug, Deserialize)]
struct Envelope {
    detail: Option<Detail>,
}

/// The object form of `detail`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct DetailObject {
    /// Error family (`authentication_error`...).
    #[serde(default)]
    pub r#type: Option<String>,
    /// Machine code (`invalid_api_key`...).
    #[serde(default)]
    pub code: Option<String>,
    /// Human-readable explanation.
    #[serde(default)]
    pub message: Option<String>,
    /// Older machine code (`quota_exceeded`, `voice_not_found`...).
    #[serde(default)]
    pub status: Option<String>,
}

/// One entry of the array form of `detail`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct ValidationIssue {
    /// Where the problem is (`["body", "text"]`); entries are strings or indexes.
    #[serde(default)]
    pub loc: Vec<serde_json::Value>,
    /// What is wrong.
    #[serde(default)]
    pub msg: Option<String>,
    /// Kind of problem.
    #[serde(default)]
    pub r#type: Option<String>,
}

/// Classifies a non-success ElevenLabs response.
pub fn map_error(response: &ErrorResponse) -> ProviderError {
    let detail = serde_json::from_str::<Envelope>(&response.body)
        .ok()
        .and_then(|envelope| envelope.detail);

    // What the provider says (text) and its own code, from whichever shape `detail` has.
    let (text, code, identifiers) = match &detail {
        Some(Detail::Object(object)) => (
            object.message.clone().or_else(|| object.code.clone()),
            object.code.clone().or_else(|| object.status.clone()),
            [object.code.as_deref(), object.status.as_deref()],
        ),
        Some(Detail::Validation(issues)) => (
            Some(describe_issues(issues)).filter(|text| !text.is_empty()),
            issues.iter().find_map(|issue| issue.r#type.clone()),
            [None, None],
        ),
        Some(Detail::Text(text)) => (Some(text.clone()), None, [None, None]),
        None => (None, None, [None, None]),
    };

    // The old API reported an exhausted quota as a 401 `quota_exceeded`, the new one as a 402
    // `insufficient_credits`: both mean "no credit", whatever the exact status.
    let out_of_credit = matches!(response.status, 400..=403)
        && identifiers
            .iter()
            .flatten()
            .any(|identifier| NO_CREDIT_CODES.contains(identifier));
    let kind = if out_of_credit {
        ProviderErrorKind::NoCredit
    } else {
        ProviderErrorKind::from_http_status(response.status, response.retry_after_s)
    };
    let text = text.unwrap_or_else(|| response.body.clone());
    ProviderError::from_classified_response(kind, response.status, &text, code)
}

/// `body.text: Field required; query.page_size: Invalid`, one entry per validation problem.
fn describe_issues(issues: &[ValidationIssue]) -> String {
    issues
        .iter()
        .filter_map(|issue| {
            let what = issue.msg.as_deref().or(issue.r#type.as_deref())?;
            let location = issue
                .loc
                .iter()
                .map(|part| match part {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(".");
            Some(if location.is_empty() {
                what.to_owned()
            } else {
                format!("{location}: {what}")
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::error::ProviderErrorKind as K;

    fn object(status: u16, fields: serde_json::Value) -> ErrorResponse {
        ErrorResponse::new(status, json!({"detail": fields}).to_string())
    }

    #[test]
    fn detail_deserialises_from_an_object_an_array_or_a_string() {
        let object: Detail = serde_json::from_value(
            json!({"type": "authentication_error", "code": "invalid_api_key", "message": "Invalid API key", "status": "invalid_api_key", "request_id": "r1"}),
        )
        .unwrap();
        assert!(
            matches!(&object, Detail::Object(o) if o.code.as_deref() == Some("invalid_api_key"))
        );

        let list: Detail = serde_json::from_value(
            json!([{"loc": ["body", "text"], "msg": "Field required", "type": "missing"}]),
        )
        .unwrap();
        assert!(matches!(&list, Detail::Validation(items) if items.len() == 1));

        let text: Detail = serde_json::from_value(json!("Not found")).unwrap();
        assert_eq!(text, Detail::Text("Not found".to_owned()));

        let only_status: Detail =
            serde_json::from_value(json!({"status": "quota_exceeded"})).unwrap();
        assert!(matches!(&only_status, Detail::Object(o) if o.message.is_none()));
    }

    #[test]
    fn an_invalid_or_missing_key_is_invalid_key() {
        for code in ["invalid_api_key", "missing_api_key"] {
            let err = map_error(&object(
                401,
                json!({"type": "authentication_error", "code": code, "message": "Invalid API key", "status": code}),
            ));
            assert_eq!(err.kind, K::InvalidKey, "{code}");
            assert_eq!(err.http_status, Some(401));
            assert_eq!(err.provider_code.as_deref(), Some(code));
            assert_eq!(err.message, "HTTP 401: Invalid API key");
        }
        // The older shape: status only.
        let old = map_error(&object(
            401,
            json!({"status": "invalid_api_key", "message": "Invalid API key"}),
        ));
        assert_eq!(old.kind, K::InvalidKey);
        assert_eq!(old.provider_code.as_deref(), Some("invalid_api_key"));
        // Any other 401 is a key problem too.
        let unusual = map_error(&object(
            401,
            json!({"status": "detected_unusual_activity", "message": "Free tier disabled"}),
        ));
        assert_eq!(unusual.kind, K::InvalidKey);
    }

    #[test]
    fn an_exhausted_quota_is_no_credit_in_both_generations_of_the_api() {
        // Old API: 401 with status quota_exceeded.
        let old = map_error(&object(
            401,
            json!({"status": "quota_exceeded", "message": "This request exceeds your quota of 10000. You have 5 characters remaining."}),
        ));
        assert_eq!(old.kind, K::NoCredit);
        assert_eq!(old.provider_code.as_deref(), Some("quota_exceeded"));
        assert_eq!(old.http_status, Some(401));
        // New API: 402 insufficient_credits.
        let new = map_error(&object(
            402,
            json!({"type": "payment_required", "code": "insufficient_credits", "message": "Not enough credits"}),
        ));
        assert_eq!(new.kind, K::NoCredit);
        assert_eq!(new.provider_code.as_deref(), Some("insufficient_credits"));
        // A bare 402 is no credit as well.
        assert_eq!(
            map_error(&object(402, json!({"message": "pay"}))).kind,
            K::NoCredit
        );
        // The code can sit in `code` rather than `status`.
        let by_code = map_error(&object(
            401,
            json!({"code": "quota_exceeded", "message": "q"}),
        ));
        assert_eq!(by_code.kind, K::NoCredit);
    }

    #[test]
    fn a_missing_permission_is_invalid_key_with_the_explicit_message() {
        let err = map_error(&object(
            403,
            json!({"status": "missing_permissions", "message": "The API key is missing the permission text_to_speech"}),
        ));
        assert_eq!(err.kind, K::InvalidKey);
        assert!(
            err.message
                .contains("missing the permission text_to_speech"),
            "{}",
            err.message
        );
    }

    #[test]
    fn requests_the_provider_refuses_are_invalid_request() {
        let missing_voice = map_error(&object(
            404,
            json!({"status": "voice_not_found", "message": "A voice with the voice_id abc was not found."}),
        ));
        assert_eq!(missing_voice.kind, K::InvalidRequest);
        assert_eq!(
            missing_voice.provider_code.as_deref(),
            Some("voice_not_found")
        );
        assert_eq!(
            map_error(&object(400, json!({"message": "bad"}))).kind,
            K::InvalidRequest
        );
        assert_eq!(
            map_error(&object(422, json!({"message": "bad"}))).kind,
            K::InvalidRequest
        );
    }

    #[test]
    fn a_validation_array_becomes_a_readable_message() {
        let err = map_error(&ErrorResponse::new(
            422,
            json!({"detail": [
                {"loc": ["body", "voice_settings", "speed"], "msg": "Input should be less than or equal to 1.2", "type": "less_than_equal"},
                {"loc": ["query", "output_format"], "msg": "Invalid format", "type": "value_error"},
                {"loc": ["body", 3], "msg": "Bad item"}
            ]})
            .to_string(),
        ));
        assert_eq!(err.kind, K::InvalidRequest);
        assert_eq!(err.http_status, Some(422));
        assert_eq!(
            err.message,
            "HTTP 422: body.voice_settings.speed: Input should be less than or equal to 1.2; \
             query.output_format: Invalid format; body.3: Bad item"
        );
        assert_eq!(err.provider_code.as_deref(), Some("less_than_equal"));
    }

    #[test]
    fn rate_limits_are_retryable_with_the_provider_delay() {
        for status_code in [
            "rate_limit_exceeded",
            "concurrent_limit_exceeded",
            "system_busy",
        ] {
            let response = object(429, json!({"status": status_code, "message": "slow down"}))
                .with_retry_after(8);
            let err = map_error(&response);
            assert_eq!(
                err.kind,
                K::RateLimited {
                    retry_after_s: Some(8)
                },
                "{status_code}"
            );
            assert_eq!(err.provider_code.as_deref(), Some(status_code));
        }
        let no_delay = map_error(&object(429, json!({"message": "slow down"})));
        assert_eq!(
            no_delay.kind,
            K::RateLimited {
                retry_after_s: None
            }
        );
    }

    #[test]
    fn server_errors_are_transient() {
        for status in [500, 502, 503, 504] {
            let err = map_error(&object(
                status,
                json!({"status": "system_busy", "message": "busy"}),
            ));
            assert_eq!(err.kind, K::Transient, "status {status}");
        }
        assert_eq!(
            map_error(&ErrorResponse::new(418, "teapot")).kind,
            K::Unknown
        );
    }

    #[test]
    fn the_code_wins_over_the_status_as_provider_code() {
        let err = map_error(&object(
            400,
            json!({"code": "first", "status": "second", "message": "m"}),
        ));
        assert_eq!(err.provider_code.as_deref(), Some("first"));
    }

    #[test]
    fn plain_text_details_and_foreign_bodies_fall_back_gracefully() {
        let text = map_error(&ErrorResponse::new(404, r#"{"detail":"Not Found"}"#));
        assert_eq!(text.kind, K::InvalidRequest);
        assert_eq!(text.message, "HTTP 404: Not Found");

        let html = map_error(&ErrorResponse::new(502, "<html>Bad gateway</html>"));
        assert_eq!(html.kind, K::Transient);
        assert_eq!(html.message, "HTTP 502: <html>Bad gateway</html>");

        let foreign = map_error(&ErrorResponse::new(401, r#"{"error":"nope"}"#));
        assert_eq!(foreign.kind, K::InvalidKey);
        assert!(foreign.message.contains("nope"), "{}", foreign.message);

        let empty = map_error(&ErrorResponse::new(503, ""));
        assert_eq!(empty.message, "HTTP 503");
    }

    #[test]
    fn messages_are_masked() {
        let err = map_error(&object(
            401,
            json!({"status": "invalid_api_key", "message": "bad xi-api-key: abcd1234efgh5678"}),
        ));
        assert!(!err.message.contains("abcd1234efgh5678"), "{}", err.message);
    }
}
