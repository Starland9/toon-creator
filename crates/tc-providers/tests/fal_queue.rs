//! fal.ai queue (contracts/provider-adapter.md section 5) against a wiremock server (constitution
//! IV: no real call): reference upload, submission, polling, immediate result read, cancellation
//! and error classification. Fixtures: `tests/fixtures/fal/`. The capability modules have their
//! own files (`fal_image`, `fal_video`, `fal_audio`); the image endpoint stands for all of them
//! here.

mod common;

use std::io::Read;

use common::*;
use serde_json::{Value, json};
use tc_domain::now;
use tc_providers::fal::{FalAdapter, FalConfig};
use tc_providers::{
    GenRequest, ImageRequest, MediaPayload, PollOutcome, ProviderErrorKind, RemoteHandle,
    Submission, TextRequest,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

const IMAGE_URL: &str = "https://v3b.fal.media/files/b/0a8e5f1c/Qm7vT2c4Lw-out.png";

fn image_request(references: Vec<tc_providers::LocalFile>) -> GenRequest {
    GenRequest::Image(ImageRequest {
        prompt: "A tall rabbit in a green scarf in a tiny blue kitchen".to_owned(),
        references,
        aspect_ratio: "9:16".to_owned(),
        seed: None,
    })
}

/// A job whose status endpoint answers `status` with `body` (and optional extra header).
async fn mount_status(fal: &Fal, status: u16, body: String, extra_header: Option<(&str, &str)>) {
    let mut response = json_response(status, body);
    if let Some((name, value)) = extra_header {
        response = response.insert_header(name, value);
    }
    Mock::given(method("GET"))
        .and(path(format!(
            "/fal-ai/nano-banana-pro/requests/{REQUEST_ID}/status"
        )))
        .respond_with(response)
        .mount(&fal.server)
        .await;
}

async fn mount_result(fal: &Fal, status: u16, body: String) {
    fal.mount_result(
        &format!("/fal-ai/nano-banana-pro/requests/{REQUEST_ID}"),
        status,
        body,
    )
    .await;
}

// ---------------------------------------------------------------------------------------------
// Submission
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_submission_is_queued_and_keeps_the_urls_fal_returned() {
    let fal = Fal::start().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let model = model(IMAGE_ENDPOINT);

    let submission = fal.submit(&model, &image_request(vec![])).await.unwrap();

    let handle = queued(submission);
    assert_eq!(handle.request_id, REQUEST_ID);
    // The endpoint id has three segments but fal's URLs keep two: they are taken as sent.
    let requests = format!(
        "{}/fal-ai/nano-banana-pro/requests/{REQUEST_ID}",
        fal.base()
    );
    assert_eq!(handle.response_url, requests);
    assert_eq!(handle.status_url, format!("{requests}/status"));
    assert_eq!(handle.cancel_url, Some(format!("{requests}/cancel")));
    assert_eq!(handle, fal.handle(IMAGE_ENDPOINT));

    let body = fal.submitted_body(IMAGE_ENDPOINT).await;
    assert_eq!(
        body["prompt"],
        "A tall rabbit in a green scarf in a tiny blue kitchen"
    );
    assert_eq!(body["aspect_ratio"], "9:16");
}

#[tokio::test]
async fn a_submission_without_a_cancel_url_is_still_queued() {
    let fal = Fal::start().await;
    let mut answer = fixture_json("submit_ok.json");
    answer.as_object_mut().unwrap().remove("cancel_url");
    Mock::given(method("POST"))
        .and(path(format!("/{IMAGE_ENDPOINT}")))
        .respond_with(json_response(200, fal.localize(&answer.to_string())))
        .mount(&fal.server)
        .await;

    let handle = queued(
        fal.submit(&model(IMAGE_ENDPOINT), &image_request(vec![]))
            .await
            .unwrap(),
    );

    assert_eq!(handle.cancel_url, None);
}

#[tokio::test]
async fn the_key_is_sent_with_the_key_scheme_on_every_queue_request() {
    let fal = Fal::start().await;
    let result = fixture("result_image_ok.json");
    fal.mount_job(IMAGE_ENDPOINT, &result).await;
    let model = model(IMAGE_ENDPOINT);
    let handle = queued(fal.submit(&model, &image_request(vec![])).await.unwrap());
    fal.poll_to_the_end(&model, &handle).await;
    fal.cancel(&handle).await.unwrap();

    let requests = fal.server.received_requests().await.unwrap();
    assert!(requests.len() >= 6, "{} requests", requests.len());
    for request in requests {
        assert_eq!(
            request
                .headers
                .get("authorization")
                .unwrap()
                .to_str()
                .unwrap(),
            auth_value(),
            "{} {}",
            request.method,
            request.url.path()
        );
    }
}

#[tokio::test]
async fn a_moderated_prompt_is_rejected_at_submission() {
    let fal = Fal::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/{IMAGE_ENDPOINT}")))
        .respond_with(json_response(422, fixture("error_422_content_policy.json")))
        .mount(&fal.server)
        .await;

    let err = fal
        .submit(&model(IMAGE_ENDPOINT), &image_request(vec![]))
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::ContentRejected);
    assert_eq!(err.http_status, Some(422));
    assert_eq!(
        err.provider_code.as_deref(),
        Some("content_policy_violation")
    );
}

#[tokio::test]
async fn a_rejected_key_is_invalid_key_and_never_echoed() {
    let fal = Fal::start().await;
    // A server that repeats the credentials it received in its error text.
    Mock::given(method("POST"))
        .and(path(format!("/{IMAGE_ENDPOINT}")))
        .respond_with(json_response(
            401,
            json!({"detail": format!("Invalid credentials: Authorization: Key {KEY}")}).to_string(),
        ))
        .mount(&fal.server)
        .await;

    let err = fal
        .submit(&model(IMAGE_ENDPOINT), &image_request(vec![]))
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    assert_eq!(err.http_status, Some(401));
    for text in [err.message.clone(), format!("{err:?}"), err.to_string()] {
        assert!(!text.contains(KEY_SECRET), "{text}");
    }
}

#[tokio::test]
async fn a_locked_account_is_no_credit_and_another_403_is_a_key_problem() {
    let fal = Fal::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/{IMAGE_ENDPOINT}")))
        .respond_with(json_response(403, fixture("error_403_locked.json")))
        .up_to_n_times(1)
        .mount(&fal.server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/{IMAGE_ENDPOINT}")))
        .respond_with(json_response(
            403,
            r#"{"detail":"This key does not have access to this model"}"#.to_owned(),
        ))
        .mount(&fal.server)
        .await;
    let model = model(IMAGE_ENDPOINT);

    let locked = fal
        .submit(&model, &image_request(vec![]))
        .await
        .unwrap_err();
    let forbidden = fal
        .submit(&model, &image_request(vec![]))
        .await
        .unwrap_err();

    assert_eq!(locked.kind, ProviderErrorKind::NoCredit);
    assert!(
        locked.message.contains("User is locked"),
        "{}",
        locked.message
    );
    assert_eq!(forbidden.kind, ProviderErrorKind::InvalidKey);
}

#[tokio::test]
async fn rate_limits_and_server_failures_are_retryable_at_submission() {
    let fal = Fal::start().await;
    let post = || Mock::given(method("POST")).and(path(format!("/{IMAGE_ENDPOINT}")));
    post()
        .respond_with(
            json_response(429, r#"{"detail":"Too many requests"}"#.to_owned())
                .insert_header("retry-after", "7"),
        )
        .up_to_n_times(1)
        .mount(&fal.server)
        .await;
    post()
        .respond_with(json_response(502, "<html>Bad gateway</html>".to_owned()))
        .up_to_n_times(1)
        .mount(&fal.server)
        .await;
    // fal says the failure was on its side, whatever the status: nothing was billed.
    post()
        .respond_with(
            json_response(
                422,
                r#"{"detail":[{"loc":["body"],"msg":"worker crashed","type":"internal"}]}"#
                    .to_owned(),
            )
            .insert_header("x-fal-needs-retry", "1"),
        )
        .mount(&fal.server)
        .await;
    let model = model(IMAGE_ENDPOINT);

    let limited = fal
        .submit(&model, &image_request(vec![]))
        .await
        .unwrap_err();
    let gateway = fal
        .submit(&model, &image_request(vec![]))
        .await
        .unwrap_err();
    let retry = fal
        .submit(&model, &image_request(vec![]))
        .await
        .unwrap_err();

    assert_eq!(
        limited.kind,
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(7)
        }
    );
    assert_eq!(gateway.kind, ProviderErrorKind::Transient);
    assert_eq!(retry.kind, ProviderErrorKind::Transient);
    assert!(retry.kind.auto_retryable());
}

#[tokio::test]
async fn a_connection_dropped_after_the_request_was_sent_is_ambiguous() {
    // A server that reads the request and closes the connection without answering: the job may
    // have been created and billed, so it must never be retried automatically.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        // Gives up after a few seconds so that a test that never connects cannot hang.
        for _ in 0..100 {
            if let Ok((mut stream, _)) = listener.accept() {
                stream.set_nonblocking(false).unwrap();
                let mut buffer = [0_u8; 8192];
                let _ = stream.read(&mut buffer);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    let mut fal = Fal::start().await;
    fal.adapter = FalAdapter::new(FalConfig::with_base_url(base), "fal-ai/x");

    let err = fal
        .submit(&model(IMAGE_ENDPOINT), &image_request(vec![]))
        .await
        .unwrap_err();

    server.join().unwrap();
    assert_eq!(err.kind, ProviderErrorKind::Ambiguous, "{err}");
    assert!(!err.kind.auto_retryable());
}

#[tokio::test]
async fn a_refused_connection_is_transient_because_nothing_was_sent() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut fal = Fal::start().await;
    fal.adapter = FalAdapter::new(FalConfig::with_base_url(base), "fal-ai/x");

    let err = fal
        .submit(&model(IMAGE_ENDPOINT), &image_request(vec![]))
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::Transient, "{err}");
}

#[tokio::test]
async fn an_accepted_submission_that_is_not_a_job_is_ambiguous() {
    let fal = Fal::start().await;
    for body in [
        "<html>captive portal</html>",
        r#"{"status":"IN_QUEUE"}"#,
        r#"{"request_id":"","status_url":"","response_url":""}"#,
    ] {
        fal.server.reset().await;
        Mock::given(method("POST"))
            .and(path(format!("/{IMAGE_ENDPOINT}")))
            .respond_with(json_response(200, body.to_owned()))
            .mount(&fal.server)
            .await;

        let err = fal
            .submit(&model(IMAGE_ENDPOINT), &image_request(vec![]))
            .await
            .unwrap_err();

        assert_eq!(err.kind, ProviderErrorKind::Ambiguous, "{body}: {err}");
    }
}

#[tokio::test]
async fn requests_fal_cannot_serve_are_refused_before_any_network_call() {
    let fal = Fal::start().await;
    let image = model(IMAGE_ENDPOINT);
    let text = GenRequest::Text(TextRequest {
        system: String::new(),
        user: String::new(),
        schema_name: "s".to_owned(),
        json_schema: json!({}),
        max_output_tokens: 1,
    });
    let mut elsewhere = image.clone();
    elsewhere.provider = tc_domain::ProviderId::new("elevenlabs").unwrap();

    let cases = [
        ("text request", fal.submit(&image, &text).await),
        (
            "capability of the model differs",
            fal.submit(&model(KLING_ENDPOINT), &image_request(vec![]))
                .await,
        ),
        (
            "model of another provider",
            fal.submit(&elsewhere, &image_request(vec![])).await,
        ),
    ];

    for (name, result) in cases {
        let err = result.unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{name}: {err}");
    }
    assert!(fal.server.received_requests().await.unwrap().is_empty());
}

// ---------------------------------------------------------------------------------------------
// Polling
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_job_goes_in_queue_in_progress_then_completes_and_its_result_is_read_at_once() {
    let fal = Fal::start().await;
    let result = fixture("result_image_ok.json");
    fal.mount_job(IMAGE_ENDPOINT, &result).await;
    let model = model(IMAGE_ENDPOINT);
    let handle = queued(fal.submit(&model, &image_request(vec![])).await.unwrap());
    let result_path = format!("/fal-ai/nano-banana-pro/requests/{REQUEST_ID}");

    let queue = fal.poll(&model, &handle).await.unwrap();
    assert_eq!(
        queue,
        PollOutcome::Pending {
            queue_position: Some(1)
        }
    );
    let progress = fal.poll(&model, &handle).await.unwrap();
    assert_eq!(
        progress,
        PollOutcome::Pending {
            queue_position: None
        }
    );
    assert_eq!(
        fal.count("GET", &result_path).await,
        0,
        "no result before the end"
    );

    let output = completed(fal.poll(&model, &handle).await.unwrap());

    assert_eq!(output.media, vec![MediaPayload::Url(IMAGE_URL.to_owned())]);
    assert_eq!(
        output.raw_usage,
        Some(serde_json::from_str::<Value>(&result).unwrap())
    );
    assert!(!output.strip_audio);
    assert_eq!(output.reported_cost, None);
    assert_eq!(
        fal.count("GET", &result_path).await,
        1,
        "read right away, once"
    );
    assert_eq!(fal.count("GET", &format!("{result_path}/status")).await, 3);
}

#[tokio::test]
async fn the_status_is_asked_with_logs_off() {
    let fal = Fal::start().await;
    fal.mount_job(IMAGE_ENDPOINT, &fixture("result_image_ok.json"))
        .await;
    let model = model(IMAGE_ENDPOINT);
    let handle = queued(fal.submit(&model, &image_request(vec![])).await.unwrap());

    fal.poll(&model, &handle).await.unwrap();

    let status = fal
        .requests_under("GET", "/fal-ai/nano-banana-pro/requests/")
        .await;
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].url.query(), Some("logs=0"));
}

#[tokio::test]
async fn the_urls_of_the_handle_are_used_verbatim_never_rebuilt() {
    let fal = Fal::start().await;
    let base = fal.base();
    // A shape no rule of fal would produce: a rebuilt URL could not hit these paths.
    let handle = RemoteHandle {
        request_id: "job-1".to_owned(),
        status_url: format!("{base}/odd/place/state/job-1?token=abc"),
        response_url: format!("{base}/elsewhere/answer/job-1"),
        cancel_url: Some(format!("{base}/odd/place/stop/job-1")),
    };
    Mock::given(method("GET"))
        .and(path("/odd/place/state/job-1"))
        .respond_with(json_response(200, fixture("status_completed.json")))
        .mount(&fal.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/elsewhere/answer/job-1"))
        .respond_with(json_response(200, fixture("result_image_ok.json")))
        .mount(&fal.server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/odd/place/stop/job-1"))
        .respond_with(json_response(200, fixture("cancel_ok.json")))
        .mount(&fal.server)
        .await;

    let outcome = fal.poll(&model(IMAGE_ENDPOINT), &handle).await.unwrap();
    fal.cancel(&handle).await.unwrap();

    assert_eq!(completed(outcome).media.len(), 1);
    let status = fal.requests("GET", "/odd/place/state/job-1").await;
    // An existing query of the status URL is kept; `logs=0` is added.
    assert_eq!(status[0].url.query(), Some("token=abc&logs=0"));
}

#[tokio::test]
async fn a_failed_job_is_a_completed_status_with_an_error() {
    let fal = Fal::start().await;
    mount_status(&fal, 200, fixture("status_completed_error.json"), None).await;
    // The result must not even be requested.
    Mock::given(method("GET"))
        .and(path(format!(
            "/fal-ai/nano-banana-pro/requests/{REQUEST_ID}"
        )))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&fal.server)
        .await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    let err = failed(outcome);
    assert_eq!(err.kind, ProviderErrorKind::ContentRejected);
    assert_eq!(
        err.provider_code.as_deref(),
        Some("content_policy_violation")
    );
    assert!(err.message.contains("content checker"), "{}", err.message);
}

#[tokio::test]
async fn a_job_error_of_another_kind_is_unknown_or_transient_when_fal_says_retry() {
    let fal = Fal::start().await;
    let crashed = json!({
        "status": "COMPLETED",
        "error": "Worker crashed while generating",
        "error_type": "runtime_error"
    })
    .to_string();
    mount_status(&fal, 200, crashed.clone(), None).await;
    let model = model(IMAGE_ENDPOINT);
    let handle = fal.handle(IMAGE_ENDPOINT);

    let err = failed(fal.poll(&model, &handle).await.unwrap());
    assert_eq!(err.kind, ProviderErrorKind::Unknown);
    assert_eq!(err.provider_code.as_deref(), Some("runtime_error"));
    assert!(err.message.contains("Worker crashed"), "{}", err.message);

    fal.server.reset().await;
    mount_status(&fal, 200, crashed, Some(("x-fal-needs-retry", "1"))).await;
    let err = failed(fal.poll(&model, &handle).await.unwrap());
    assert_eq!(err.kind, ProviderErrorKind::Transient);
}

#[tokio::test]
async fn a_null_or_empty_error_is_not_a_failure() {
    let fal = Fal::start().await;
    fal.mount_job(IMAGE_ENDPOINT, &fixture("result_image_ok.json"))
        .await;
    fal.server.reset().await;
    let mut status = fixture_json("status_completed.json");
    status["error"] = Value::Null;
    status["error_type"] = json!("");
    mount_status(&fal, 200, fal.localize(&status.to_string()), None).await;
    mount_result(&fal, 200, fixture("result_image_ok.json")).await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    assert_eq!(completed(outcome).media.len(), 1);
}

#[tokio::test]
async fn a_200_status_still_waiting_is_pending() {
    let fal = Fal::start().await;
    mount_status(&fal, 200, fixture("status_in_progress.json"), None).await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    assert_eq!(
        outcome,
        PollOutcome::Pending {
            queue_position: None
        }
    );
}

#[tokio::test]
async fn an_expired_result_is_model_unavailable() {
    let fal = Fal::start().await;
    mount_status(&fal, 200, fixture("status_completed.json"), None).await;
    mount_result(&fal, 404, r#"{"detail":"Request not found"}"#.to_owned()).await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    let err = failed(outcome);
    assert_eq!(err.kind, ProviderErrorKind::ModelUnavailable);
    assert_eq!(err.http_status, Some(404));
    assert!(err.message.contains("expired"), "{}", err.message);
}

#[tokio::test]
async fn an_unknown_request_at_the_status_is_model_unavailable() {
    let fal = Fal::start().await;
    mount_status(
        &fal,
        404,
        r#"{"detail":"Request not found"}"#.to_owned(),
        None,
    )
    .await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    assert_eq!(failed(outcome).kind, ProviderErrorKind::ModelUnavailable);
}

#[tokio::test]
async fn a_result_refused_for_content_reasons_fails_the_job() {
    let fal = Fal::start().await;
    mount_status(&fal, 200, fixture("status_completed.json"), None).await;
    mount_result(&fal, 422, fixture("error_422_content_policy.json")).await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    assert_eq!(failed(outcome).kind, ProviderErrorKind::ContentRejected);
}

#[tokio::test]
async fn a_result_without_the_expected_media_fails_the_job() {
    let fal = Fal::start().await;
    mount_status(&fal, 200, fixture("status_completed.json"), None).await;
    mount_result(&fal, 200, r#"{"images":[],"description":""}"#.to_owned()).await;

    let outcome = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap();

    let err = failed(outcome);
    assert_eq!(err.kind, ProviderErrorKind::Unknown);
    assert!(err.message.contains("images[0].url"), "{}", err.message);
}

#[tokio::test]
async fn polling_failures_that_leave_the_job_alive_are_errors_to_retry_later() {
    let fal = Fal::start().await;
    let model = model(IMAGE_ENDPOINT);
    let handle = fal.handle(IMAGE_ENDPOINT);
    let cases = [
        (500, "{}", None, ProviderErrorKind::Transient),
        (
            422,
            r#"{"detail":"retry me"}"#,
            Some(("x-fal-needs-retry", "1")),
            ProviderErrorKind::Transient,
        ),
        (
            429,
            r#"{"detail":"slow down"}"#,
            Some(("retry-after", "4")),
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(4),
            },
        ),
        (
            401,
            r#"{"detail":"Could not validate credentials"}"#,
            None,
            ProviderErrorKind::InvalidKey,
        ),
        (
            403,
            r#"{"detail":"User is locked. Reason: Exhausted balance."}"#,
            None,
            ProviderErrorKind::NoCredit,
        ),
    ];

    for (status, body, extra, expected) in cases {
        fal.server.reset().await;
        mount_status(&fal, status, body.to_owned(), extra).await;

        let err = fal.poll(&model, &handle).await.unwrap_err();

        assert_eq!(err.kind, expected, "status {status}: {err}");
        assert_eq!(err.http_status, Some(status));
    }
}

#[tokio::test]
async fn a_failing_result_read_can_be_polled_again() {
    let fal = Fal::start().await;
    mount_status(&fal, 200, fixture("status_completed.json"), None).await;
    let result_path = format!("/fal-ai/nano-banana-pro/requests/{REQUEST_ID}");
    Mock::given(method("GET"))
        .and(path(result_path.clone()))
        .respond_with(json_response(503, "{}".to_owned()))
        .up_to_n_times(1)
        .mount(&fal.server)
        .await;
    mount_result(&fal, 200, fixture("result_image_ok.json")).await;
    let model = model(IMAGE_ENDPOINT);
    let handle = fal.handle(IMAGE_ENDPOINT);

    let err = fal.poll(&model, &handle).await.unwrap_err();
    let outcome = fal.poll(&model, &handle).await.unwrap();

    assert_eq!(err.kind, ProviderErrorKind::Transient);
    assert_eq!(completed(outcome).media.len(), 1);
}

#[tokio::test]
async fn polling_errors_never_contain_the_key() {
    let fal = Fal::start().await;
    mount_status(
        &fal,
        401,
        json!({"detail": format!("bad credentials Key {KEY}")}).to_string(),
        None,
    )
    .await;

    let err = fal
        .poll(&model(IMAGE_ENDPOINT), &fal.handle(IMAGE_ENDPOINT))
        .await
        .unwrap_err();

    assert!(!format!("{err:?}").contains(KEY_SECRET), "{err:?}");
}

// ---------------------------------------------------------------------------------------------
// Cancellation
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn cancelling_puts_the_cancel_url() {
    let fal = Fal::start().await;
    fal.mount_job(IMAGE_ENDPOINT, &fixture("result_image_ok.json"))
        .await;

    fal.cancel(&fal.handle(IMAGE_ENDPOINT)).await.unwrap();

    assert_eq!(
        fal.count(
            "PUT",
            &format!("/fal-ai/nano-banana-pro/requests/{REQUEST_ID}/cancel")
        )
        .await,
        1
    );
}

#[tokio::test]
async fn cancelling_a_finished_job_is_not_an_error() {
    let fal = Fal::start().await;
    Mock::given(method("PUT"))
        .and(path(format!(
            "/fal-ai/nano-banana-pro/requests/{REQUEST_ID}/cancel"
        )))
        .respond_with(json_response(400, fixture("cancel_already_completed.json")))
        .mount(&fal.server)
        .await;

    fal.cancel(&fal.handle(IMAGE_ENDPOINT)).await.unwrap();
}

#[tokio::test]
async fn other_cancellation_failures_are_reported() {
    let fal = Fal::start().await;
    let handle = fal.handle(IMAGE_ENDPOINT);
    let cancel_path = format!("/fal-ai/nano-banana-pro/requests/{REQUEST_ID}/cancel");
    let cases = [
        (
            400,
            r#"{"detail":"Bad request"}"#,
            ProviderErrorKind::InvalidRequest,
        ),
        (
            401,
            r#"{"detail":"Could not validate credentials"}"#,
            ProviderErrorKind::InvalidKey,
        ),
        (503, "{}", ProviderErrorKind::Transient),
    ];
    for (status, body, expected) in cases {
        fal.server.reset().await;
        Mock::given(method("PUT"))
            .and(path(cancel_path.clone()))
            .respond_with(json_response(status, body.to_owned()))
            .mount(&fal.server)
            .await;

        let err = fal.cancel(&handle).await.unwrap_err();

        assert_eq!(err.kind, expected, "status {status}: {err}");
    }
}

#[tokio::test]
async fn a_job_without_cancel_url_cannot_be_cancelled_and_nothing_is_guessed() {
    let fal = Fal::start().await;
    let mut handle = fal.handle(IMAGE_ENDPOINT);
    handle.cancel_url = None;

    let err = fal.cancel(&handle).await.unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
    assert!(fal.server.received_requests().await.unwrap().is_empty());
}

// ---------------------------------------------------------------------------------------------
// Uploads of reference files
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_reference_is_uploaded_in_two_steps_and_the_put_carries_no_credentials() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let dir = tempfile::tempdir().unwrap();
    let reference = png(dir.path(), "ref-01.png", 7);

    let submission = fal
        .submit(
            &model(IMAGE_ENDPOINT),
            &image_request(vec![reference.clone()]),
        )
        .await
        .unwrap();

    assert!(matches!(submission, Submission::Queued(_)));
    // Step 1: initiate, with the key, announcing the type and a neutral file name.
    let initiate = fal.requests("POST", "/storage/upload/initiate").await;
    assert_eq!(initiate.len(), 1);
    assert_eq!(initiate[0].url.query(), Some("storage_type=fal-cdn-v3"));
    let announced: Value = initiate[0].body_json().unwrap();
    assert_eq!(announced["content_type"], "image/png");
    assert_eq!(
        announced["file_name"],
        format!("{}.png", &reference.blake3[..16])
    );
    // Step 2: the raw bytes, with their content type and no Authorization header at all (the
    // mock only serves a PUT without one).
    let put = fal.requests("PUT", "/storage/upload-target/0001").await;
    assert_eq!(put.len(), 1);
    assert_eq!(put[0].body, std::fs::read(&reference.path).unwrap());
    assert_eq!(content_type(&put[0]), "image/png");
    assert!(put[0].headers.get("authorization").is_none());
    // Step 3: the submission uses the file URL, and the cache remembers it for six days.
    let file_url = format!(
        "https://v3b.fal.media/files/b/0001/{}.png",
        &reference.blake3[..16]
    );
    assert_eq!(
        fal.submitted_body(IMAGE_ENDPOINT).await["image_urls"],
        json!([file_url])
    );
    let (cached_url, expires_at) = fal.cache.entry(&reference.blake3).unwrap();
    assert_eq!(cached_url, file_url);
    let validity = expires_at - now();
    assert!(
        validity.num_hours() > 5 * 24 && validity.num_hours() <= 6 * 24,
        "{validity}"
    );
}

#[tokio::test]
async fn a_cached_upload_is_not_uploaded_again() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let dir = tempfile::tempdir().unwrap();
    let reference = png(dir.path(), "ref.png", 1);
    let model = model(IMAGE_ENDPOINT);
    let request = image_request(vec![reference]);

    fal.submit(&model, &request).await.unwrap();
    fal.submit(&model, &request).await.unwrap();

    assert_eq!(fal.count("POST", "/storage/upload/initiate").await, 1);
    assert_eq!(
        fal.requests_under("PUT", "/storage/upload-target/")
            .await
            .len(),
        1
    );
    assert_eq!(fal.cache.puts(), 1);
    let bodies = fal.submitted_bodies(IMAGE_ENDPOINT).await;
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0]["image_urls"], bodies[1]["image_urls"]);
}

#[tokio::test]
async fn an_unexpired_cache_entry_is_used_without_any_storage_call() {
    let fal = Fal::start().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let dir = tempfile::tempdir().unwrap();
    let reference = png(dir.path(), "ref.png", 2);
    fal.cache.preload(
        &reference.blake3,
        "https://v3b.fal.media/files/b/cached/ref.png",
        now() + chrono::Duration::days(3),
    );

    fal.submit(&model(IMAGE_ENDPOINT), &image_request(vec![reference]))
        .await
        .unwrap();

    assert_eq!(
        fal.submitted_body(IMAGE_ENDPOINT).await["image_urls"],
        json!(["https://v3b.fal.media/files/b/cached/ref.png"])
    );
    let storage = fal.requests_under("POST", "/storage").await;
    assert!(storage.is_empty(), "{storage:?}");
    assert_eq!(fal.cache.puts(), 0);
}

#[tokio::test]
async fn an_expired_cache_entry_is_uploaded_again() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let dir = tempfile::tempdir().unwrap();
    let reference = png(dir.path(), "ref.png", 3);
    fal.cache.preload(
        &reference.blake3,
        "https://v3b.fal.media/files/b/stale/ref.png",
        now() - chrono::Duration::hours(1),
    );

    fal.submit(
        &model(IMAGE_ENDPOINT),
        &image_request(vec![reference.clone()]),
    )
    .await
    .unwrap();

    assert_eq!(fal.count("POST", "/storage/upload/initiate").await, 1);
    let (url, _) = fal.cache.entry(&reference.blake3).unwrap();
    assert!(url.contains("/files/b/0001/"), "{url}");
}

#[tokio::test]
async fn the_same_content_under_two_names_is_uploaded_once() {
    let fal = Fal::start().await;
    fal.mount_upload().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    let dir = tempfile::tempdir().unwrap();
    let first = png(dir.path(), "a.png", 9);
    let copy = png(dir.path(), "b.png", 9);
    assert_eq!(first.blake3, copy.blake3);

    fal.submit(&model(IMAGE_ENDPOINT), &image_request(vec![first, copy]))
        .await
        .unwrap();

    assert_eq!(fal.count("POST", "/storage/upload/initiate").await, 1);
    let body = fal.submitted_body(IMAGE_ENDPOINT).await;
    assert_eq!(body["image_urls"][0], body["image_urls"][1]);
}

#[tokio::test]
async fn a_failed_upload_stops_the_request_before_anything_is_submitted_or_billed() {
    let dir = tempfile::tempdir().unwrap();
    let reference = png(dir.path(), "ref.png", 4);
    let model = model(IMAGE_ENDPOINT);

    // The initiation is refused.
    let fal = Fal::start().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    Mock::given(method("POST"))
        .and(path("/storage/upload/initiate"))
        .respond_with(json_response(
            401,
            json!({"detail": format!("no good: Key {KEY}")}).to_string(),
        ))
        .mount(&fal.server)
        .await;
    let err = fal
        .submit(&model, &image_request(vec![reference.clone()]))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::InvalidKey);
    assert!(!format!("{err:?}").contains(KEY_SECRET));
    assert!(
        fal.requests("POST", &format!("/{IMAGE_ENDPOINT}"))
            .await
            .is_empty()
    );

    // The initiation answers something unusable.
    let fal = Fal::start().await;
    fal.mount_submit(IMAGE_ENDPOINT).await;
    Mock::given(method("POST"))
        .and(path("/storage/upload/initiate"))
        .respond_with(json_response(
            200,
            r#"{"file_url":"https://x/y.png"}"#.to_owned(),
        ))
        .mount(&fal.server)
        .await;
    let err = fal
        .submit(&model, &image_request(vec![reference.clone()]))
        .await
        .unwrap_err();
    assert_eq!(err.kind, ProviderErrorKind::Unknown, "{err}");

    // The transfer fails: a server error is worth retrying, a refusal of the storage is not a
    // key problem (no key was sent there), and nothing is cached either way.
    for (status, expected) in [
        (500, ProviderErrorKind::Transient),
        (403, ProviderErrorKind::Unknown),
        (413, ProviderErrorKind::InvalidRequest),
    ] {
        let fal = Fal::start().await;
        fal.mount_submit(IMAGE_ENDPOINT).await;
        fal.mount_upload_with_put(ResponseTemplate::new(status))
            .await;
        let err = fal
            .submit(&model, &image_request(vec![reference.clone()]))
            .await
            .unwrap_err();
        assert_eq!(err.kind, expected, "PUT {status}: {err}");
        assert_eq!(fal.cache.puts(), 0);
        assert!(
            fal.requests("POST", &format!("/{IMAGE_ENDPOINT}"))
                .await
                .is_empty()
        );
    }
}

#[tokio::test]
async fn a_missing_local_file_is_an_invalid_request_with_no_network_call() {
    let fal = Fal::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut reference = png(dir.path(), "ref.png", 5);
    std::fs::remove_file(&reference.path).unwrap();
    reference.blake3 = "00".repeat(32);

    let err = fal
        .submit(&model(IMAGE_ENDPOINT), &image_request(vec![reference]))
        .await
        .unwrap_err();

    assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{err}");
    assert!(fal.server.received_requests().await.unwrap().is_empty());
}
