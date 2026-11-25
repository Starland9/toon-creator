//! Provider errors (contracts/provider-adapter.md section 2).
//!
//! Every adapter failure is a [`ProviderError`] whose [`ProviderErrorKind`] tells the engine what
//! to do next: retry later, stop and ask the user, or look for an already-paid result. Messages
//! are always passed through [`crate::redact`], so a key can never travel inside an error.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::redact::redact;

/// Longest message kept from a provider response body, in characters.
const MAX_BODY_CHARS: usize = 500;
/// How much of a response body is even looked at (bounds the cost of redaction).
const MAX_BODY_SCAN_CHARS: usize = 4096;

/// What went wrong, in terms the engine can act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProviderErrorKind {
    /// The key is missing, wrong, revoked or lacks a permission.
    InvalidKey,
    /// The account has no credit (or its quota is exhausted).
    NoCredit,
    /// Too many requests; retry after the given delay when the provider says how long.
    RateLimited { retry_after_s: Option<u64> },
    /// Failure before the request was fully sent, or a 5xx: safe to retry automatically.
    Transient,
    /// The request was sent but the outcome is unknown (timeout, connection reset): the provider
    /// may have billed it. Never retried automatically; look for the existing job first.
    Ambiguous,
    /// The provider refused the content (moderation).
    ContentRejected,
    /// The request itself is wrong (bad parameter, unknown voice, invalid JSON from the model).
    InvalidRequest,
    /// The model is unknown, retired or temporarily unavailable.
    ModelUnavailable,
    /// The generated media could not be downloaded.
    Download,
    /// Anything else.
    Unknown,
}

impl ProviderErrorKind {
    /// Stable snake_case code (logs, ledger, i18n keys).
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidKey => "invalid_key",
            Self::NoCredit => "no_credit",
            Self::RateLimited { .. } => "rate_limited",
            Self::Transient => "transient",
            Self::Ambiguous => "ambiguous",
            Self::ContentRejected => "content_rejected",
            Self::InvalidRequest => "invalid_request",
            Self::ModelUnavailable => "model_unavailable",
            Self::Download => "download",
            Self::Unknown => "unknown",
        }
    }

    /// `true` for the kinds the engine may retry on its own with a growing delay
    /// (`Transient`, `RateLimited`). `Ambiguous` is never one of them (constitution III).
    pub fn auto_retryable(&self) -> bool {
        matches!(self, Self::Transient | Self::RateLimited { .. })
    }

    /// Default classification of an HTTP error status. Adapters refine it with the provider's
    /// own error codes (moderation, quota...) before falling back to this table.
    pub fn from_http_status(status: u16, retry_after_s: Option<u64>) -> Self {
        match status {
            400 | 404 | 422 => Self::InvalidRequest,
            401 | 403 => Self::InvalidKey,
            402 => Self::NoCredit,
            408 | 500 | 502 | 503 | 504 => Self::Transient,
            429 => Self::RateLimited { retry_after_s },
            _ => Self::Unknown,
        }
    }
}

impl std::fmt::Display for ProviderErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

/// An adapter failure. `message` has its secrets masked.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[error("{kind}: {message}")]
#[serde(rename_all = "camelCase")]
pub struct ProviderError {
    pub kind: ProviderErrorKind,
    pub http_status: Option<u16>,
    /// Human-readable detail with secrets masked (build it with [`ProviderError::new`]).
    pub message: String,
    /// The provider's own error code, when it gives one (`invalid_api_key`, ...).
    pub provider_code: Option<String>,
}

impl ProviderError {
    /// A new error; `message` is redacted.
    pub fn new(kind: ProviderErrorKind, message: impl AsRef<str>) -> Self {
        Self {
            kind,
            http_status: None,
            message: redact(message.as_ref()),
            provider_code: None,
        }
    }

    /// Records the HTTP status of the response.
    #[must_use]
    pub fn with_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
    }

    /// Records the provider's own error code.
    #[must_use]
    pub fn with_provider_code(mut self, code: impl Into<String>) -> Self {
        self.provider_code = Some(code.into());
        self
    }

    /// Generic error for a non-success HTTP response: kind from
    /// [`ProviderErrorKind::from_http_status`], message `HTTP <status>: <body excerpt>` with
    /// secrets masked and the body cut to a few hundred characters.
    pub fn from_http_status(status: u16, retry_after_s: Option<u64>, body: &str) -> Self {
        let scanned: String = body.chars().take(MAX_BODY_SCAN_CHARS).collect();
        let excerpt: String = redact(scanned.trim())
            .chars()
            .take(MAX_BODY_CHARS)
            .collect();
        let message = if excerpt.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {excerpt}")
        };
        Self::new(
            ProviderErrorKind::from_http_status(status, retry_after_s),
            message,
        )
        .with_status(status)
    }

    /// Error for a non-success HTTP response that an adapter has classified with its own rules:
    /// message `HTTP <status>: <detail excerpt>` built like [`ProviderError::from_http_status`]
    /// (masked, bounded), with the given `kind` and the provider's own `code`.
    pub fn from_classified_response(
        kind: ProviderErrorKind,
        status: u16,
        detail: &str,
        provider_code: Option<String>,
    ) -> Self {
        let mut error = Self::from_http_status(status, None, detail);
        error.kind = kind;
        error.provider_code = provider_code;
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_table_matches_the_contract() {
        use ProviderErrorKind as K;
        let cases = [
            (400, K::InvalidRequest),
            (401, K::InvalidKey),
            (402, K::NoCredit),
            (403, K::InvalidKey),
            (404, K::InvalidRequest),
            (408, K::Transient),
            (422, K::InvalidRequest),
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
            (302, K::Unknown),
        ];
        for (status, expected) in cases {
            assert_eq!(
                K::from_http_status(status, None),
                expected,
                "status {status}"
            );
        }
        assert_eq!(
            K::from_http_status(429, Some(7)),
            K::RateLimited {
                retry_after_s: Some(7)
            }
        );
    }

    #[test]
    fn only_transient_and_rate_limited_retry_automatically() {
        use ProviderErrorKind as K;
        assert!(K::Transient.auto_retryable());
        assert!(
            K::RateLimited {
                retry_after_s: None
            }
            .auto_retryable()
        );
        for kind in [
            K::Ambiguous,
            K::InvalidKey,
            K::NoCredit,
            K::ContentRejected,
            K::InvalidRequest,
            K::ModelUnavailable,
            K::Download,
            K::Unknown,
        ] {
            assert!(!kind.auto_retryable(), "{kind}");
        }
    }

    #[test]
    fn codes_are_stable_snake_case() {
        use ProviderErrorKind as K;
        assert_eq!(K::InvalidKey.code(), "invalid_key");
        assert_eq!(K::NoCredit.code(), "no_credit");
        assert_eq!(
            K::RateLimited {
                retry_after_s: Some(1)
            }
            .code(),
            "rate_limited"
        );
        assert_eq!(K::Transient.code(), "transient");
        assert_eq!(K::Ambiguous.code(), "ambiguous");
        assert_eq!(K::ContentRejected.code(), "content_rejected");
        assert_eq!(K::InvalidRequest.code(), "invalid_request");
        assert_eq!(K::ModelUnavailable.code(), "model_unavailable");
        assert_eq!(K::Download.code(), "download");
        assert_eq!(K::Unknown.code(), "unknown");
    }

    #[test]
    fn new_masks_secrets_in_the_message() {
        let err = ProviderError::new(
            ProviderErrorKind::InvalidKey,
            "rejected: Authorization: Bearer sk-or-v1-0123456789abcdef and xi-api-key: abcd1234efgh",
        );
        assert!(!err.message.contains("0123456789abcdef"), "{}", err.message);
        assert!(!err.message.contains("abcd1234efgh"), "{}", err.message);
        assert!(!err.to_string().contains("0123456789abcdef"));
    }

    #[test]
    fn from_http_status_builds_a_masked_bounded_error() {
        let long = format!("Bearer sk-or-v1-secretsecret {}", "x".repeat(10_000));
        let err = ProviderError::from_http_status(429, Some(3), &long);
        assert_eq!(
            err.kind,
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(3)
            }
        );
        assert_eq!(err.http_status, Some(429));
        assert_eq!(err.provider_code, None);
        assert!(err.message.starts_with("HTTP 429: "), "{}", err.message);
        assert!(!err.message.contains("secretsecret"));
        assert!(err.message.chars().count() <= "HTTP 429: ".len() + 500 + 1);

        let empty = ProviderError::from_http_status(503, None, "  ");
        assert_eq!(empty.message, "HTTP 503");
        assert_eq!(empty.kind, ProviderErrorKind::Transient);
    }

    #[test]
    fn classified_responses_keep_the_adapter_kind_and_the_standard_message() {
        let err = ProviderError::from_classified_response(
            ProviderErrorKind::NoCredit,
            401,
            "quota Bearer sk-or-v1-secretsecretsecret",
            Some("quota_exceeded".to_owned()),
        );
        assert_eq!(err.kind, ProviderErrorKind::NoCredit);
        assert_eq!(err.http_status, Some(401));
        assert_eq!(err.provider_code.as_deref(), Some("quota_exceeded"));
        assert!(
            err.message.starts_with("HTTP 401: quota "),
            "{}",
            err.message
        );
        assert!(!err.message.contains("secretsecret"));
    }

    #[test]
    fn builders_set_status_and_provider_code() {
        let err = ProviderError::new(ProviderErrorKind::NoCredit, "no credit")
            .with_status(402)
            .with_provider_code("insufficient_credits");
        assert_eq!(err.http_status, Some(402));
        assert_eq!(err.provider_code.as_deref(), Some("insufficient_credits"));
        assert_eq!(err.to_string(), "no_credit: no credit");
    }

    #[test]
    fn serde_roundtrip_keeps_every_kind() {
        let err = ProviderError::new(
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(9),
            },
            "slow down",
        )
        .with_status(429);
        let json = serde_json::to_string(&err).unwrap();
        assert!(json.contains("\"httpStatus\":429"), "{json}");
        assert!(json.contains("\"retryAfterS\":9"), "{json}");
        let back: ProviderError = serde_json::from_str(&json).unwrap();
        assert_eq!(back, err);

        let unit = serde_json::to_string(&ProviderErrorKind::Ambiguous).unwrap();
        assert_eq!(unit, r#"{"type":"ambiguous"}"#);
    }
}
