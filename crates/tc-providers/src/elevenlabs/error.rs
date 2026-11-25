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

/// What a non-success response says, whatever the shape of its `detail`.
struct Analysis {
    /// What the provider says (text).
    text: Option<String>,
    /// The provider's own code (`code`, else `status`, else the first validation `type`).
    code: Option<String>,
    /// `true` when the `code` or `status` says the account has no credit left.
    out_of_credit: bool,
}

fn analyse(response: &ErrorResponse) -> Analysis {
    let detail = serde_json::from_str::<Envelope>(&response.body)
        .ok()
        .and_then(|envelope| envelope.detail);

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
    Analysis {
        text,
        code,
        out_of_credit,
    }
}

/// Classifies a non-success ElevenLabs response.
pub fn map_error(response: &ErrorResponse) -> ProviderError {
    let Analysis {
        text,
        code,
        out_of_credit,
    } = analyse(response);
    let kind = if out_of_credit {
        ProviderErrorKind::NoCredit
    } else {
        ProviderErrorKind::from_http_status(response.status, response.retry_after_s)
    };
    let text = text.unwrap_or_else(|| response.body.clone());
    ProviderError::from_classified_response(kind, response.status, &text, code)
}

/// The `provider_code` of an error caused by a feature the account's plan does not include. The
/// UI turns it into a translated message; the kind is `InvalidRequest` (retrying cannot help).
pub const PLAN_INSUFFICIENT_CODE: &str = "plan_insufficient";

/// The `provider_code` of a 409: the same generation is already running at the provider.
const IN_PROGRESS_CODE: &str = "generation_in_progress";

/// Codes that say the plan lacks the feature. `paid_plan_required` (HTTP 402) is what live
/// responses were reported to carry (third-party reports: ElevenLabs does not document the
/// error of these endpoints); `can_not_use_instant_voice_cloning` is the older spelling for
/// cloning. Codes starting with [`PLAN_CODE_PREFIX`] (`only_for_creator`...) are tier gates.
const PLAN_CODES: [&str; 3] = [
    "paid_plan_required",
    "can_not_use_instant_voice_cloning",
    "plan_required",
];
const PLAN_CODE_PREFIX: &str = "only_for_";

/// Phrases of an error text (lowercase) that mean "your plan does not include this", for the
/// day the code changes. Only looked for in 400-403 answers that are not about credit.
const PLAN_MESSAGE_HINTS: [&str; 9] = [
    "paid plan",
    "your plan",
    "your current plan",
    "your subscription",
    "subscription tier",
    "upgrade",
    "free plan",
    "free tier",
    "free users",
];

fn is_plan_restriction(status: u16, analysis: &Analysis) -> bool {
    if !matches!(status, 400..=403) || analysis.out_of_credit {
        return false;
    }
    if let Some(code) = analysis.code.as_deref() {
        let code = code.to_ascii_lowercase();
        if PLAN_CODES.contains(&code.as_str()) || code.starts_with(PLAN_CODE_PREFIX) {
            return true;
        }
    }
    analysis.text.as_deref().is_some_and(|text| {
        let text = text.to_ascii_lowercase();
        PLAN_MESSAGE_HINTS.iter().any(|hint| text.contains(hint))
    })
}

/// Classifies a non-success response of a voice creation call (design, save, clone): everything
/// [`map_error`] knows, plus
///
/// - a feature the plan does not include becomes `InvalidRequest` with `provider_code`
///   [`PLAN_INSUFFICIENT_CODE`] (the generic table would call ElevenLabs' 402 a lack of credit);
/// - a 409 ("a generation for this preview is already in progress. Retry the request", the
///   only documented non-422 failure of these endpoints) is `Transient`.
pub fn map_voice_creation_error(response: &ErrorResponse) -> ProviderError {
    let analysis = analyse(response);
    if response.status == 409 {
        let text = analysis.text.unwrap_or_else(|| response.body.clone());
        let code = analysis.code.unwrap_or_else(|| IN_PROGRESS_CODE.to_owned());
        return ProviderError::from_classified_response(
            ProviderErrorKind::Transient,
            response.status,
            &text,
            Some(code),
        );
    }
    if is_plan_restriction(response.status, &analysis) {
        let text = analysis.text.unwrap_or_else(|| response.body.clone());
        return ProviderError::from_classified_response(
            ProviderErrorKind::InvalidRequest,
            response.status,
            &text,
            Some(PLAN_INSUFFICIENT_CODE.to_owned()),
        );
    }
    map_error(response)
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

    // --- voice creation (design, save, clone) ----------------------------------------------

    #[test]
    fn a_missing_plan_feature_is_invalid_request_plan_insufficient() {
        // Observed (not documented) shape: 402 + `paid_plan_required`, which the generic table
        // would call a lack of credit.
        let observed = map_voice_creation_error(&object(
            402,
            json!({"type": "payment_required", "code": "paid_plan_required", "status": "payment_required",
                   "message": "Instant voice cloning is not available on your current plan."}),
        ));
        assert_eq!(observed.kind, K::InvalidRequest);
        assert_eq!(
            observed.provider_code.as_deref(),
            Some(PLAN_INSUFFICIENT_CODE)
        );
        assert_eq!(observed.http_status, Some(402));
        assert!(
            observed
                .message
                .contains("not available on your current plan"),
            "{}",
            observed.message
        );
        assert_eq!(
            map_error(&object(402, json!({"code": "paid_plan_required"}))).kind,
            K::NoCredit
        );

        // Plan codes, in `code` or in the older `status`, at any of the statuses used for it.
        for (status, fields) in [
            (
                400,
                json!({"status": "can_not_use_instant_voice_cloning", "message": "m"}),
            ),
            (401, json!({"code": "only_for_creator", "message": "m"})),
            (403, json!({"status": "only_for_pro_tier", "message": "m"})),
            (402, json!({"code": "paid_plan_required"})),
        ] {
            let err = map_voice_creation_error(&object(status, fields.clone()));
            assert_eq!(err.kind, K::InvalidRequest, "{status} {fields}");
            assert_eq!(
                err.provider_code.as_deref(),
                Some(PLAN_INSUFFICIENT_CODE),
                "{status} {fields}"
            );
        }
    }

    #[test]
    fn a_plan_message_without_a_known_code_is_recognised_as_a_fallback() {
        for (status, detail) in [
            (
                401,
                json!({"detail": {"status": "new_code", "message": "Free users cannot use this. Please upgrade your subscription."}}),
            ),
            (
                403,
                json!({"detail": "Your plan does not include voice cloning."}),
            ),
            (
                400,
                json!({"detail": {"message": "Upgrade to a paid plan to clone voices"}}),
            ),
            (
                402,
                json!({"detail": {"message": "This feature requires a paid plan"}}),
            ),
        ] {
            let err = map_voice_creation_error(&ErrorResponse::new(status, detail.to_string()));
            assert_eq!(err.kind, K::InvalidRequest, "{detail}");
            assert_eq!(
                err.provider_code.as_deref(),
                Some(PLAN_INSUFFICIENT_CODE),
                "{detail}"
            );
        }
    }

    #[test]
    fn a_lack_of_credit_is_never_taken_for_a_plan_problem() {
        for (status, fields) in [
            (
                402,
                json!({"code": "insufficient_credits", "message": "Upgrade your plan or buy credits"}),
            ),
            (
                401,
                json!({"status": "quota_exceeded", "message": "Please upgrade your subscription"}),
            ),
            (402, json!({"message": "pay"})),
        ] {
            let err = map_voice_creation_error(&object(status, fields.clone()));
            assert_eq!(err.kind, K::NoCredit, "{fields}");
            assert_ne!(
                err.provider_code.as_deref(),
                Some(PLAN_INSUFFICIENT_CODE),
                "{fields}"
            );
        }
    }

    #[test]
    fn ordinary_errors_are_not_plan_errors() {
        for (status, fields, kind) in [
            (
                401,
                json!({"code": "invalid_api_key", "status": "invalid_api_key", "message": "Invalid API key"}),
                K::InvalidKey,
            ),
            (
                403,
                json!({"status": "missing_permissions", "message": "The API key is missing the permission voices_write"}),
                K::InvalidKey,
            ),
            (
                404,
                json!({"status": "voice_not_found", "message": "voice abc not found"}),
                K::InvalidRequest,
            ),
            (
                400,
                json!({"status": "bad", "message": "The name is too long"}),
                K::InvalidRequest,
            ),
            (
                500,
                json!({"status": "system_busy", "message": "your plan is fine, we are busy"}),
                K::Transient,
            ),
        ] {
            let err = map_voice_creation_error(&object(status, fields.clone()));
            assert_eq!(err.kind, kind, "{fields}");
            assert_ne!(
                err.provider_code.as_deref(),
                Some(PLAN_INSUFFICIENT_CODE),
                "{fields}"
            );
        }
        let rate = map_voice_creation_error(
            &object(
                429,
                json!({"status": "rate_limit_exceeded", "message": "slow"}),
            )
            .with_retry_after(4),
        );
        assert_eq!(
            rate.kind,
            K::RateLimited {
                retry_after_s: Some(4)
            }
        );
    }

    #[test]
    fn a_generation_in_progress_conflict_is_transient() {
        let err = map_voice_creation_error(&object(
            409,
            json!({"status": "generation_in_progress", "message": "A generation for this preview is already in progress."}),
        ));
        assert_eq!(err.kind, K::Transient);
        assert_eq!(err.http_status, Some(409));
        assert_eq!(err.provider_code.as_deref(), Some("generation_in_progress"));
        // The same status with no body at all.
        assert_eq!(
            map_voice_creation_error(&ErrorResponse::new(409, "")).kind,
            K::Transient
        );
    }

    #[test]
    fn plan_error_messages_are_masked() {
        let err = map_voice_creation_error(&object(
            402,
            json!({"code": "paid_plan_required", "message": "bad xi-api-key: abcd1234efgh5678 on your plan"}),
        ));
        assert!(!err.message.contains("abcd1234efgh5678"), "{}", err.message);
    }
}
