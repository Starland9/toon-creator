//! Errors of the voice service: `{"erreur": "..."}` with the HTTP status that says what to do.
//!
//! The service has no key and no account, so nothing here is `InvalidKey` or `NoCredit`: the
//! engine would tell the user to fix a key that does not exist. `400` (bad parameter, the message
//! lists the valid values), `403` (a browser, or another host, is calling) and `415` (no
//! `Content-Type`) are requests the service refuses: `InvalidRequest`. `500` (an engine or ffmpeg
//! failure) is `Transient`: the job queue retries it once.

use serde::Deserialize;

use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::ErrorResponse;

/// The body of an error answer.
#[derive(Debug, Deserialize)]
struct ServiceError {
    erreur: Option<String>,
}

/// The text of the error: the service's own message when the body is its JSON, else the start
/// of whatever came back.
fn service_message(body: &str) -> String {
    serde_json::from_str::<ServiceError>(body)
        .ok()
        .and_then(|error| error.erreur)
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| body.to_owned())
}

/// Classifies a non-success answer of the service.
pub fn map_error(failure: &ErrorResponse) -> ProviderError {
    let kind = match failure.status {
        400 | 403 | 404 | 405 | 409 | 413 | 415 | 422 => ProviderErrorKind::InvalidRequest,
        // 401 and 402 are not the service's: something else answers on this port. Neither is a
        // key problem, there is no key.
        401 | 402 => ProviderErrorKind::Unknown,
        status => ProviderErrorKind::from_http_status(status, failure.retry_after_s),
    };
    ProviderError::from_classified_response(
        kind,
        failure.status,
        &service_message(&failure.body),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(status: u16, body: &str) -> ProviderError {
        map_error(&ErrorResponse::new(status, body))
    }

    #[test]
    fn the_service_message_is_carried_and_the_status_decides_the_kind() {
        for (status, kind) in [
            (400, ProviderErrorKind::InvalidRequest),
            (403, ProviderErrorKind::InvalidRequest),
            (404, ProviderErrorKind::InvalidRequest),
            (415, ProviderErrorKind::InvalidRequest),
            (500, ProviderErrorKind::Transient),
            (502, ProviderErrorKind::Transient),
            (503, ProviderErrorKind::Transient),
            (418, ProviderErrorKind::Unknown),
        ] {
            let error = failure(status, r#"{"erreur": "voix inconnue : x"}"#);
            assert_eq!(error.kind, kind, "{status}");
            assert_eq!(error.http_status, Some(status));
            assert!(
                error.message.contains("voix inconnue : x"),
                "{}",
                error.message
            );
            assert!(!error.message.contains("erreur"), "{}", error.message);
            assert_eq!(error.provider_code, None);
        }
    }

    #[test]
    fn no_status_is_taken_for_a_key_problem() {
        for status in [401, 402] {
            let kind = failure(status, "").kind;
            assert!(
                !matches!(
                    kind,
                    ProviderErrorKind::InvalidKey | ProviderErrorKind::NoCredit
                ),
                "{status}: {kind:?}"
            );
        }
        assert_eq!(failure(401, "").kind, ProviderErrorKind::Unknown);
    }

    #[test]
    fn too_many_requests_keep_their_delay() {
        let error = map_error(&ErrorResponse::new(429, "").with_retry_after(7));
        assert_eq!(
            error.kind,
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(7)
            }
        );
    }

    #[test]
    fn a_body_that_is_not_the_service_json_is_quoted_as_is() {
        let error = failure(502, "Bad Gateway");
        assert_eq!(error.kind, ProviderErrorKind::Transient);
        assert!(error.message.contains("Bad Gateway"), "{}", error.message);
        let blank = failure(400, r#"{"erreur": "  "}"#);
        assert_eq!(blank.kind, ProviderErrorKind::InvalidRequest);
        let empty = failure(500, "");
        assert_eq!(empty.message, "HTTP 500");
    }
}
