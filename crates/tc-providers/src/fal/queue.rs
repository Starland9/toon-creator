//! The fal queue: submission, status polling, immediate result read, cancellation
//! (contracts/provider-adapter.md section 5, research.md R4).
//!
//! * `POST {queue}/{endpoint_id}` answers the job's own URLs, which are kept in the
//!   [`RemoteHandle`] and used as sent, never rebuilt (fal keeps only two segments of a
//!   three-segment endpoint id in them).
//! * `GET {status_url}?logs=0`: `202` while queued or running; `200 COMPLETED` when finished,
//!   with an `error` when the job failed. A completed job's result is read **at once**
//!   (`GET {response_url}`): fal keeps it only for a short time.
//! * `PUT {cancel_url}`.
//!
//! Failure policy of [`poll`]: a job that fal says is over (`COMPLETED` with an error, an
//! expired request, a result refused for its content or its shape) is an `Ok(PollOutcome::Failed)`;
//! anything that leaves the job alive (bad or unfunded key, rate limit, server failure, network)
//! is an `Err`, so the engine can resume polling later: no paid job is abandoned on a hiccup.

use std::time::Duration;

use reqwest::{Method, Response};
use serde::Deserialize;
use serde_json::Value;
use tc_catalog::ModelSpec;

use super::error::{header_needs_retry, job_error};
use super::{FalAdapter, authorize, map_error};
use crate::adapter::CallCtx;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{
    CallKind, ErrorResponse, FREE_CALL_TIMEOUT, ensure_success_with, read_json, send_classified,
    url_with_query,
};
use crate::params::{GenericParams, build_body, extract_media};
use crate::types::{GenOutput, PollOutcome, RemoteHandle, Submission};

/// Total time allowed to a submission (the body only names URLs, fal answers at once).
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(60);

/// The answer to a submission.
#[derive(Deserialize)]
struct Submitted {
    request_id: String,
    status_url: String,
    response_url: String,
    #[serde(default)]
    cancel_url: Option<String>,
}

/// Sends the generation request of `model` built from `params` to the queue.
///
/// A failure once the request has left the machine is `Ambiguous` (the job may exist and be
/// billed): that includes a 200 answer that is not a job description.
pub(super) async fn submit(
    adapter: &FalAdapter,
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    params: &GenericParams,
) -> Result<Submission, ProviderError> {
    let body = build_body(model, params)?;
    let url = format!(
        "{}/{}",
        adapter.config().queue_url,
        model.model_id.trim_matches('/')
    );
    let request = authorize(
        ctx.http.request(Method::POST, &url, SUBMIT_TIMEOUT),
        ctx.key,
    )?
    .json(&Value::Object(body));
    let response = send_classified(request, CallKind::Paid).await?;
    let response = ensure_success_with(response, map_error).await?;
    let submitted: Submitted = read_json(response, "fal", CallKind::Paid)
        .await
        .map_err(|err| not_a_job(&err))?;
    if [
        &submitted.request_id,
        &submitted.status_url,
        &submitted.response_url,
    ]
    .iter()
    .any(|field| field.trim().is_empty())
    {
        return Err(not_a_job(&ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from fal: the job description is incomplete",
        )));
    }
    Ok(Submission::Queued(RemoteHandle {
        request_id: submitted.request_id,
        status_url: submitted.status_url,
        response_url: submitted.response_url,
        cancel_url: submitted.cancel_url.filter(|url| !url.trim().is_empty()),
    }))
}

/// A 200 answer to a paid submission that cannot be used: the job may exist.
fn not_a_job(err: &ProviderError) -> ProviderError {
    if err.kind == ProviderErrorKind::Unknown {
        ProviderError::new(
            ProviderErrorKind::Ambiguous,
            format!("{}; the job may have been queued", err.message),
        )
    } else {
        err.clone()
    }
}

/// One polling round: the status and, when the job is finished, its result.
pub(super) async fn poll(
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    handle: &RemoteHandle,
) -> Result<PollOutcome, ProviderError> {
    let url = url_with_query(&handle.status_url, &[("logs", "0")])?;
    let response = send(ctx, Method::GET, &url, FREE_CALL_TIMEOUT).await?;
    let retry_hint = header_needs_retry(response.headers());
    let accepted = response.status().as_u16() == 202;
    let response = match ensure_success_with(response, map_error).await {
        Ok(response) => response,
        Err(err) => return settle(err),
    };
    let status: Value = if accepted {
        // 202: still waiting; the body (position in the queue) is a nicety, not a requirement.
        read_json(response, "fal", CallKind::Free)
            .await
            .unwrap_or(Value::Null)
    } else {
        read_json(response, "fal", CallKind::Free).await?
    };

    match status.get("status").and_then(Value::as_str) {
        Some("COMPLETED") => match job_failure(&status, retry_hint) {
            Some(failure) => Ok(PollOutcome::Failed(failure)),
            None => read_result(ctx, model, handle).await,
        },
        // `IN_QUEUE`, `IN_PROGRESS`, and any status this adapter does not know: a paid job is
        // never given up on a word it does not understand (`maxWaitS` bounds the wait).
        other => {
            if !accepted && !matches!(other, Some("IN_QUEUE" | "IN_PROGRESS")) {
                tracing::warn!(status = other, "fal answered an unexpected job status");
            }
            Ok(PollOutcome::Pending {
                queue_position: status
                    .get("queue_position")
                    .and_then(Value::as_u64)
                    .and_then(|position| u32::try_from(position).ok()),
            })
        }
    }
}

/// The failure carried by a `COMPLETED` status, if any (`error` null, absent or empty = none).
fn job_failure(status: &Value, retry_hint: bool) -> Option<ProviderError> {
    let error = match status.get("error")? {
        Value::Null => return None,
        Value::String(text) => text.trim().to_owned(),
        other => other.to_string(),
    };
    if error.is_empty() {
        return None;
    }
    let error_type = status
        .get("error_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|kind| !kind.is_empty());
    Some(job_error(&error, error_type, retry_hint))
}

/// Reads the result of a finished job and extracts its media (`ModelSpec.outputPath`).
async fn read_result(
    ctx: &CallCtx<'_>,
    model: &ModelSpec,
    handle: &RemoteHandle,
) -> Result<PollOutcome, ProviderError> {
    let response = send(ctx, Method::GET, &handle.response_url, FREE_CALL_TIMEOUT).await?;
    let response = match ensure_success_with(response, map_error).await {
        Ok(response) => response,
        Err(err) => return settle(err),
    };
    let result: Value = read_json(response, "fal", CallKind::Free).await?;
    let media = extract_media(model, &result);
    if media.is_empty() {
        return Ok(PollOutcome::Failed(ProviderError::new(
            ProviderErrorKind::Unknown,
            format!(
                "the result of the job has no media at {}",
                model.output_path.as_deref().unwrap_or("(no outputPath)")
            ),
        )));
    }
    Ok(PollOutcome::Completed(GenOutput {
        media,
        raw_usage: Some(result),
        strip_audio: model.strip_audio,
        ..GenOutput::default()
    }))
}

/// Turns an error answer about a job into the outcome described in the module documentation.
fn settle(err: ProviderError) -> Result<PollOutcome, ProviderError> {
    match err.kind {
        ProviderErrorKind::ModelUnavailable if err.http_status == Some(404) => {
            Ok(PollOutcome::Failed(
                ProviderError::new(
                    ProviderErrorKind::ModelUnavailable,
                    "fal no longer has this request: the job or its result expired",
                )
                .with_status(404),
            ))
        }
        ProviderErrorKind::ModelUnavailable
        | ProviderErrorKind::ContentRejected
        | ProviderErrorKind::InvalidRequest => Ok(PollOutcome::Failed(err)),
        _ => Err(err),
    }
}

/// Cancels the job at its own cancel URL. A job that already finished is not an error.
pub(super) async fn cancel(ctx: &CallCtx<'_>, handle: &RemoteHandle) -> Result<(), ProviderError> {
    let Some(url) = handle.cancel_url.as_deref() else {
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            "this fal job has no cancel URL",
        ));
    };
    let response = send(ctx, Method::PUT, url, FREE_CALL_TIMEOUT).await?;
    let mut already_completed = false;
    let outcome = ensure_success_with(response, |failure| {
        already_completed = is_already_completed(failure);
        map_error(failure)
    })
    .await;
    match outcome {
        Ok(_) => Ok(()),
        Err(_) if already_completed => Ok(()),
        Err(err) => Err(err),
    }
}

/// `400 {"status": "ALREADY_COMPLETED"}`: nothing left to cancel.
fn is_already_completed(failure: &ErrorResponse) -> bool {
    failure.status == 400 && failure.body.contains("ALREADY_COMPLETED")
}

/// An authorised request to a URL of the queue.
async fn send(
    ctx: &CallCtx<'_>,
    http_method: Method,
    url: &str,
    timeout: Duration,
) -> Result<Response, ProviderError> {
    let request = authorize(ctx.http.request(http_method, url, timeout), ctx.key)?;
    send_classified(request, CallKind::Free).await
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderMap;
    use serde_json::json;

    use super::*;

    #[test]
    fn a_status_error_is_read_whatever_its_shape() {
        let failure = |value: Value| job_failure(&value, false);
        assert!(failure(json!({"status": "COMPLETED"})).is_none());
        assert!(failure(json!({"status": "COMPLETED", "error": null})).is_none());
        assert!(failure(json!({"status": "COMPLETED", "error": "  "})).is_none());
        let text = failure(json!({"error": "boom", "error_type": "runtime_error"})).unwrap();
        assert_eq!(text.kind, ProviderErrorKind::Unknown);
        assert_eq!(text.provider_code.as_deref(), Some("runtime_error"));
        let object = failure(json!({"error": {"message": "boom"}})).unwrap();
        assert!(object.message.contains("boom"), "{}", object.message);
        let retry = job_failure(&json!({"error": "boom"}), true).unwrap();
        assert_eq!(retry.kind, ProviderErrorKind::Transient);
    }

    #[test]
    fn only_a_400_already_completed_is_a_harmless_cancellation() {
        let body = r#"{"status":"ALREADY_COMPLETED"}"#;
        assert!(is_already_completed(&ErrorResponse::new(400, body)));
        assert!(!is_already_completed(&ErrorResponse::new(500, body)));
        assert!(!is_already_completed(&ErrorResponse::new(400, "{}")));
    }

    #[test]
    fn a_submission_the_provider_may_have_accepted_is_never_just_unknown() {
        let unknown = ProviderError::new(ProviderErrorKind::Unknown, "unexpected response");
        assert_eq!(not_a_job(&unknown).kind, ProviderErrorKind::Ambiguous);
        let transient = ProviderError::new(ProviderErrorKind::Transient, "reset");
        assert_eq!(not_a_job(&transient), transient);
    }

    #[test]
    fn the_headers_hint_is_read_from_the_response() {
        let mut headers = HeaderMap::new();
        assert!(!header_needs_retry(&headers));
        headers.insert("x-fal-needs-retry", "1".parse().unwrap());
        assert!(header_needs_retry(&headers));
    }
}
