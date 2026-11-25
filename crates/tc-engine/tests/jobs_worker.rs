//! T023: the workers. The cycle of a job (`submitting → submitted → running → downloading →
//! succeeded`), retries, the ambiguous outcome, downloads, the ledger and the cache, the provider
//! limit. Written before the implementation. Providers are scripted fakes, media come from a
//! wiremock server, the delays are milliseconds.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::jobs::{JobEnv, RecordingHandler, SlowAdapter, error, fake_mp3, fake_png, fast_timing};
use serde_json::json;
use tc_domain::{Capability, MediaMeta, TakeCost, TakeKind, TakeOrigin, UsdMicros, WordTiming};
use tc_engine::jobs::RemoteState;
use tc_engine::{BudgetGuard, TargetKind};
use tc_providers::fake::{fake_handle, url_output};
use tc_providers::{GenOutput, MediaPayload, PollOutcome, ProviderErrorKind, Submission};
use tc_secrets::SecretStore as _;
use tc_store::db::JobState;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

// ----------------------------------------------------------------------------------- success

#[tokio::test]
async fn a_synchronous_provider_succeeds_and_the_take_is_attached() {
    let env = JobEnv::new().await;
    let url = env.serve_png("sync.png").await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let spec = env.keyframe_spec(0, "Mr Lonely and the pink phone");
    let estimate = env.estimate(&spec);
    let fingerprint = env.engine.job_fingerprint(&spec).unwrap();
    let id = env
        .engine
        .enqueue(spec.clone())
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(
        env.announced_states(id),
        [
            JobState::Queued,
            JobState::Submitting,
            JobState::Downloading,
            JobState::Succeeded
        ]
    );
    assert_eq!(job.attempts, 1);
    assert_eq!((env.fal.submit_calls(), env.fal.poll_calls()), (1, 0));
    assert_eq!(env.fal.submitted()[0].1, spec.request);

    // The take: on the shot, active, with its origin, model, fingerprint and cost.
    let shot = &env.episode_on_disk().script.unwrap().shots[0];
    assert_eq!(shot.takes.keyframe.len(), 1);
    let take = &shot.takes.keyframe[0];
    assert_eq!(job.result_take_id, Some(take.id));
    assert_eq!(shot.active.keyframe, Some(take.id));
    assert_eq!(take.kind, TakeKind::Keyframe);
    assert_eq!(take.origin, TakeOrigin::Generated { job_id: id });
    assert_eq!(take.model, Some(spec.model.clone()));
    assert_eq!(take.fingerprint, Some(fingerprint.clone()));
    assert_eq!(
        take.cost,
        TakeCost {
            estimated: estimate,
            actual: None
        }
    );

    // The file: `takes/<shotId>/keyframe-<takeId>.png`, complete, no `.part` left.
    let expected = format!("takes/{}/keyframe-{}.png", env.shot_id(0), take.id);
    assert_eq!(take.file.as_str(), expected);
    assert_eq!(
        std::fs::read(env.episode_dir().join(&expected)).unwrap(),
        fake_png()
    );
    assert_eq!(
        env.take_files(0),
        [format!("keyframe-{}.png", take.id)],
        "no temporary file is left"
    );

    // The money: one ledger row (the estimate: the provider did not say), nothing reserved any
    // more, and the result is in the cache.
    let ledger = env.ledger();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].job_id, id);
    assert_eq!(ledger[0].estimated, estimate);
    assert_eq!(ledger[0].actual, None);
    assert_eq!(ledger[0].capability, Capability::Image);
    assert_eq!(ledger[0].provider, spec.model.provider);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
    let cached = env.engine.cache_lookup(&fingerprint).await.unwrap();
    assert!(cached.is_some(), "the paid result is cached");
}

#[tokio::test]
async fn a_queued_provider_is_polled_until_the_result_then_downloaded() {
    let env = JobEnv::new().await;
    let url = env.serve_png("queued.png").await;
    let handle = fake_handle("req-1");
    env.fal
        .push_submit(Ok(Submission::Queued(handle.clone())))
        .push_poll(Ok(PollOutcome::Pending {
            queue_position: Some(2),
        }))
        .push_poll(Ok(PollOutcome::Pending {
            queue_position: None,
        }))
        .push_poll(Ok(PollOutcome::Completed(GenOutput {
            media: vec![MediaPayload::Url(url)],
            reported_cost: Some(UsdMicros::new(140_000)),
            ..GenOutput::default()
        })));
    let spec = env.keyframe_spec(0, "queued at the provider");
    let estimate = env.estimate(&spec);
    let id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(
        env.announced_states(id),
        [
            JobState::Queued,
            JobState::Submitting,
            JobState::Submitted,
            JobState::Running,
            JobState::Downloading,
            JobState::Succeeded
        ]
    );
    assert_eq!((env.fal.submit_calls(), env.fal.poll_calls()), (1, 3));
    assert!(
        env.fal
            .polled_handles()
            .iter()
            .all(|polled| *polled == handle)
    );

    // The handle and the answer of the provider stay with the job.
    let remote = RemoteState::parse(job.remote_json.as_deref().unwrap()).unwrap();
    assert_eq!(remote.handle, Some(handle));
    assert!(remote.result.is_some());

    // The actual cost reported by the provider replaces the estimate everywhere.
    assert_eq!(job.actual, Some(UsdMicros::new(140_000)));
    let ledger = env.ledger();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].estimated, estimate);
    assert_eq!(ledger[0].actual, Some(UsdMicros::new(140_000)));
    let take = &env.episode_on_disk().script.unwrap().shots[0]
        .takes
        .keyframe[0];
    assert_eq!(take.cost.actual, Some(UsdMicros::new(140_000)));
    let usage = BudgetGuard::usage(env.engine.db(), env.episode.id).unwrap();
    assert_eq!(usage.spent, UsdMicros::new(140_000));
    assert_eq!(usage.reserved, UsdMicros::ZERO);
}

#[tokio::test]
async fn a_new_take_replaces_a_stale_active_one_and_clears_the_flag() {
    let env = JobEnv::new().await;
    // The shot has an active take that was marked stale.
    let (old_id, _) = {
        let url = env.serve_png("old.png").await;
        env.fal
            .push_submit(Ok(Submission::Completed(url_output(&url))));
        let id = env
            .engine
            .enqueue(env.keyframe_spec(0, "first"))
            .await
            .unwrap()
            .job_id
            .unwrap();
        env.engine.start_jobs().await.unwrap();
        let job = env.wait_state(id, JobState::Succeeded).await;
        (job.result_take_id.unwrap(), id)
    };
    env.engine
        .with_episode(env.series.id, env.episode.id, |_, episode| {
            let shot = &mut episode.script.as_mut().unwrap().shots[0];
            shot.stale.keyframe = true;
            Ok(())
        })
        .await
        .unwrap();

    let url = env.serve_png("new.png").await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "second"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    let shot = &env.episode_on_disk().script.unwrap().shots[0];
    assert_eq!(
        shot.takes.keyframe.len(),
        2,
        "regenerating never erases a take"
    );
    assert_eq!(
        shot.active.keyframe, job.result_take_id,
        "the fresh take is used"
    );
    assert_ne!(shot.active.keyframe, Some(old_id));
    assert!(!shot.stale.keyframe);
}

#[tokio::test]
async fn a_new_take_does_not_replace_a_fresh_active_one() {
    let env = JobEnv::new().await;
    env.engine.start_jobs().await.unwrap();
    let mut ids = Vec::new();
    for prompt in ["first", "second"] {
        let url = env.serve_png(&format!("{prompt}.png")).await;
        env.fal
            .push_submit(Ok(Submission::Completed(url_output(&url))));
        let id = env
            .engine
            .enqueue(env.keyframe_spec(0, prompt))
            .await
            .unwrap()
            .job_id
            .unwrap();
        ids.push(env.wait_state(id, JobState::Succeeded).await.result_take_id);
    }
    let shot = &env.episode_on_disk().script.unwrap().shots[0];
    assert_eq!(shot.takes.keyframe.len(), 2);
    assert_eq!(shot.active.keyframe, ids[0], "the user's choice is kept");
}

// ------------------------------------------------------------------------------------ retries

#[tokio::test]
async fn a_transient_error_is_retried_then_succeeds() {
    let env = JobEnv::new().await;
    let url = env.serve_png("retry.png").await;
    env.fal
        .push_submit(Err(error(ProviderErrorKind::Transient, "HTTP 503")))
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "flaky provider"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(job.attempts, 2);
    assert_eq!(env.fal.submit_calls(), 2);
    assert_eq!(
        job.error_kind, None,
        "the error of the first attempt is cleared"
    );
    assert_eq!(
        env.announced_states(id),
        [
            JobState::Queued,
            JobState::Submitting,
            JobState::Queued,
            JobState::Submitting,
            JobState::Downloading,
            JobState::Succeeded
        ]
    );
    assert_eq!(env.ledger().len(), 1, "paid once");
}

#[tokio::test]
async fn a_rate_limited_job_waits_for_the_retry_after_of_the_provider() {
    let env = JobEnv::new().await;
    let url = env.serve_png("limited.png").await;
    env.fal
        .push_submit(Err(error(
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(1),
            },
            "HTTP 429",
        )))
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "rate limited"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    let started = Instant::now();
    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(job.attempts, 2);
    assert!(
        started.elapsed() >= Duration::from_millis(950),
        "the 1 s asked by the provider is longer than the backoff: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_job_that_keeps_failing_transiently_fails_after_four_attempts_with_growing_delays() {
    let env = JobEnv::new().await;
    for _ in 0..6 {
        env.fal
            .push_submit(Err(error(ProviderErrorKind::Transient, "HTTP 503")));
    }
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "down"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    let started = Instant::now();
    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;

    assert_eq!(job.attempts, 4);
    assert_eq!(job.error_kind.as_deref(), Some("transient"));
    assert!(job.error_message.unwrap().contains("503"));
    // 2^n times the 5 ms base after attempts 1, 2 and 3: 10 + 20 + 40 ms.
    assert!(
        started.elapsed() >= Duration::from_millis(70),
        "{:?}",
        started.elapsed()
    );
    env.settle().await;
    assert_eq!(env.fal.submit_calls(), 4, "never a fifth");
    assert_eq!(env.reserved(), UsdMicros::ZERO, "the money is released");
    assert!(env.ledger().is_empty(), "nothing was billed");
}

#[tokio::test]
async fn a_definitive_error_fails_at_once_and_the_handler_is_told() {
    let env = JobEnv::new().await;
    let handler = Arc::new(RecordingHandler::default());
    env.engine
        .register_job_handler(TargetKind::ShotTake, handler.clone());
    env.fal.push_submit(Err(error(
        ProviderErrorKind::ContentRejected,
        "the prompt was moderated",
    )));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "refused"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;
    env.settle().await;

    assert_eq!(job.attempts, 1);
    assert_eq!(job.error_kind.as_deref(), Some("content_rejected"));
    assert!(job.error_message.unwrap().contains("moderated"));
    assert_eq!(env.fal.submit_calls(), 1);
    let failures = handler.failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0.job_id, Some(id));
    assert_eq!(failures[0].1.kind, "content_rejected");
    assert!(handler.successes().is_empty());
}

// ------------------------------------------------------------------------ the ambiguous call

#[tokio::test]
async fn an_ambiguous_submission_is_never_submitted_again_and_keeps_its_money_reserved() {
    let env = JobEnv::new().await;
    let url = env.serve_png("never.png").await;
    env.fal
        .push_submit(Err(error(
            ProviderErrorKind::Ambiguous,
            "timed out after sending",
        )))
        // If the engine retried, it would get a result: it must not.
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let spec = env.keyframe_spec(0, "billed or not?");
    let estimate = env.estimate(&spec);
    let id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::NeedsAttention).await;
    env.settle().await;

    assert_eq!(job.error_kind.as_deref(), Some("ambiguous"));
    assert_eq!(env.fal.submit_calls(), 1, "no second submission, ever");
    assert_eq!(env.job(id).state, JobState::NeedsAttention);
    assert_eq!(
        env.announced_states(id),
        [
            JobState::Queued,
            JobState::Submitting,
            JobState::NeedsAttention
        ]
    );
    assert_eq!(env.reserved(), estimate, "it may have been billed");
    assert!(env.ledger().is_empty());
    assert!(env.take_files(0).is_empty());
}

// ------------------------------------------------------------------------------- polling

#[tokio::test]
async fn errors_of_the_status_call_do_not_stop_the_polling() {
    let env = JobEnv::new().await;
    let url = env.serve_png("polled.png").await;
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("req-2"))))
        .push_poll(Err(error(ProviderErrorKind::Transient, "HTTP 502")))
        .push_poll(Err(error(
            ProviderErrorKind::Ambiguous,
            "status call timed out",
        )))
        .push_poll(Err(error(
            ProviderErrorKind::RateLimited {
                retry_after_s: None,
            },
            "HTTP 429",
        )))
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "slow provider"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(
        env.fal.submit_calls(),
        1,
        "polling is free: never a new submission"
    );
    assert_eq!(env.fal.poll_calls(), 4);
}

#[tokio::test]
async fn a_status_call_the_provider_refuses_puts_the_job_in_needs_attention() {
    let env = JobEnv::new().await;
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("req-3"))))
        .push_poll(Err(error(ProviderErrorKind::InvalidKey, "key revoked")));
    let spec = env.keyframe_spec(0, "revoked");
    let estimate = env.estimate(&spec);
    let id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::NeedsAttention).await;

    assert_eq!(job.error_kind.as_deref(), Some("invalid_key"));
    assert!(job.remote_json.is_some(), "the handle is kept");
    assert_eq!(env.reserved(), estimate, "the job may have been billed");
}

#[tokio::test]
async fn waiting_longer_than_the_limit_puts_the_job_in_needs_attention() {
    let env = JobEnv::new().await;
    let mut timing = fast_timing();
    timing.max_wait_cap = Some(Duration::from_millis(80));
    env.engine.set_job_timing(timing);
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("req-4"))));
    for _ in 0..500 {
        env.fal.push_poll(Ok(PollOutcome::Pending {
            queue_position: Some(1),
        }));
    }
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "never finishes"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::NeedsAttention).await;

    assert_eq!(job.error_kind.as_deref(), Some("ambiguous"));
    assert!(job.error_message.unwrap().contains("timed out"));
    assert!(env.fal.poll_calls() >= 1);
    assert!(
        job.remote_json.is_some(),
        "the handle is kept: polling can resume"
    );
    env.settle().await;
    let polls = env.fal.poll_calls();
    env.settle().await;
    assert_eq!(env.fal.poll_calls(), polls, "the polling stopped");
    assert_eq!(env.fal.submit_calls(), 1);
}

#[tokio::test]
async fn a_failure_reported_by_the_provider_fails_the_job_or_resubmits_when_transient() {
    let env = JobEnv::new().await;
    let url = env.serve_png("second-chance.png").await;
    // Job 1: refused by moderation. Job 2: failed on the provider's side (not billed): resubmitted.
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("moderated"))))
        .push_poll(Ok(PollOutcome::Failed(error(
            ProviderErrorKind::ContentRejected,
            "no_media_generated",
        ))));
    let first = env
        .engine
        .enqueue(env.keyframe_spec(0, "moderated"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(first, JobState::Failed).await;
    assert_eq!(job.error_kind.as_deref(), Some("content_rejected"));
    assert!(env.ledger().is_empty(), "nothing was generated");

    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("glitch"))))
        .push_poll(Ok(PollOutcome::Failed(error(
            ProviderErrorKind::Transient,
            "X-Fal-Needs-Retry",
        ))))
        .push_submit(Ok(Submission::Queued(fake_handle("second-try"))))
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    let second = env
        .engine
        .enqueue(env.keyframe_spec(1, "glitch"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    let job = env.wait_state(second, JobState::Succeeded).await;
    assert_eq!(job.attempts, 2);
    let remote = RemoteState::parse(job.remote_json.as_deref().unwrap()).unwrap();
    assert_eq!(remote.handle, Some(fake_handle("second-try")));
}

// ------------------------------------------------------------------------------- downloads

#[tokio::test]
async fn a_failed_download_is_retried_without_paying_again() {
    let env = JobEnv::new().await;
    // The first request for the file fails, the next ones work.
    Mock::given(method("GET"))
        .and(path("/media/flaky.png"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&env.media)
        .await;
    let url = env.serve_png("flaky.png").await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "flaky download"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(
        env.fal.submit_calls(),
        1,
        "the generation is never submitted again"
    );
    assert_eq!(env.media_hits("flaky.png").await, 2);
    assert_eq!(
        env.episode_on_disk().script.unwrap().shots[0]
            .takes
            .keyframe
            .len(),
        1
    );
    assert_eq!(env.ledger().len(), 1);
}

#[tokio::test]
async fn a_download_that_never_works_fails_the_job_but_the_spending_is_recorded() {
    let env = JobEnv::new().await;
    Mock::given(method("GET"))
        .and(path("/media/broken.png"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&env.media)
        .await;
    env.fal.push_submit(Ok(Submission::Completed(url_output(
        &env.media_url("broken.png"),
    ))));
    let spec = env.keyframe_spec(0, "broken download");
    let estimate = env.estimate(&spec);
    let id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;

    assert_eq!(job.error_kind.as_deref(), Some("download"));
    assert_eq!(
        env.media_hits("broken.png").await,
        4,
        "the first try and 3 retries"
    );
    assert_eq!(env.fal.submit_calls(), 1);
    // The provider did generate (and bill) it: the ledger says so, and the URL is kept.
    let ledger = env.ledger();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].estimated, estimate);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
    let remote = RemoteState::parse(job.remote_json.as_deref().unwrap()).unwrap();
    assert!(remote.result.is_some());
    assert!(env.take_files(0).is_empty());
}

#[tokio::test]
async fn a_download_refused_for_good_is_not_retried() {
    let env = JobEnv::new().await;
    env.fal.push_submit(Ok(Submission::Completed(url_output(
        &env.media_url("gone.png"),
    ))));
    // Nothing is served at that URL: 404.
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "expired link"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;

    assert_eq!(job.error_kind.as_deref(), Some("download"));
    assert_eq!(env.media_hits("gone.png").await, 1);
}

#[tokio::test]
async fn something_that_is_not_a_medium_is_not_kept_as_one() {
    let env = JobEnv::new().await;
    let url = env
        .serve(
            "page.png",
            b"<html>link expired</html>".to_vec(),
            "text/html",
        )
        .await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "an html page"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;

    assert_eq!(job.error_kind.as_deref(), Some("download"));
    assert!(env.take_files(0).is_empty());
}

#[tokio::test]
async fn the_extension_follows_the_real_type_of_the_file() {
    let env = JobEnv::new().await;
    // Announced as a jpeg, served as a PNG.
    let url = env.serve("liar.jpg", fake_png(), "image/jpeg").await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "lying server"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    let take = &env.episode_on_disk().script.unwrap().shots[0]
        .takes
        .keyframe[0];
    assert!(take.file.as_str().ends_with(".png"), "{}", take.file);
}

// ------------------------------------------------------------------------ what the answer holds

#[tokio::test]
async fn the_bytes_of_a_synchronous_provider_are_written_as_a_take_with_its_word_timings() {
    let env = JobEnv::new().await;
    let timings = vec![
        WordTiming {
            word: "Bonjour".into(),
            start_s: 0.0,
            end_s: 0.5,
        },
        WordTiming {
            word: "tout".into(),
            start_s: 0.5,
            end_s: 0.7,
        },
    ];
    env.eleven.push_submit(Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: fake_mp3(),
            mime: "audio/mpeg".into(),
        }],
        word_timings: Some(timings.clone()),
        reported_cost: Some(UsdMicros::new(1_200)),
        ..GenOutput::default()
    })));
    let id = env
        .engine
        .enqueue(env.voice_spec(0, "Bonjour tout"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(
        env.announced_states(id),
        [
            JobState::Queued,
            JobState::Submitting,
            JobState::Downloading,
            JobState::Succeeded
        ]
    );
    let shot = &env.episode_on_disk().script.unwrap().shots[0];
    let take = &shot.takes.voice[0];
    assert_eq!(take.kind, TakeKind::Voice);
    assert!(take.file.as_str().ends_with(".mp3"), "{}", take.file);
    assert_eq!(
        std::fs::read(env.episode_dir().join(take.file.as_str())).unwrap(),
        fake_mp3()
    );
    assert_eq!(take.media.word_timings.as_ref(), Some(&timings));
    assert_eq!(shot.active.voice, Some(take.id));
    assert_eq!(job.actual, Some(UsdMicros::new(1_200)));
    assert_eq!(env.ledger()[0].actual, Some(UsdMicros::new(1_200)));
}

#[tokio::test]
async fn the_metadata_of_the_file_comes_from_ffprobe_when_it_is_available() {
    tc_testkit::require_ffmpeg!();
    let env = JobEnv::new().await;
    let work = tempfile::tempdir().unwrap();
    let png = tc_testkit::media::make_png(work.path(), "real.png", 36, 64, [200, 30, 30]);
    let url = env
        .serve("real.png", std::fs::read(png).unwrap(), "image/png")
        .await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "a real image"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    let take = &env.episode_on_disk().script.unwrap().shots[0]
        .takes
        .keyframe[0];
    assert_eq!((take.media.width, take.media.height), (Some(36), Some(64)));
    // The cache keeps the same metadata for the next hit.
    let fingerprint = env.job(id).fingerprint;
    let cached = env
        .engine
        .cache_lookup(&fingerprint)
        .await
        .unwrap()
        .unwrap();
    let cached_meta: MediaMeta = serde_json::from_str(&cached.media_json).unwrap();
    assert_eq!(cached_meta.width, Some(36));
}

#[tokio::test]
async fn a_text_answer_goes_to_the_handler_without_a_file_or_a_cache_entry() {
    let env = JobEnv::new().await;
    let handler = Arc::new(RecordingHandler::default());
    env.engine
        .register_job_handler(TargetKind::EpisodeScript, handler.clone());
    let script = json!({"title": "Le téléphone rose", "shots": []});
    env.router.push_submit(Ok(Submission::Completed(GenOutput {
        json: Some(script.clone()),
        reported_cost: Some(UsdMicros::new(9_000)),
        raw_usage: Some(json!({"prompt_tokens": 500})),
        ..GenOutput::default()
    })));
    let spec = env.script_spec("write the script");
    let estimate = env.estimate(&spec);
    let id = env
        .engine
        .enqueue(spec.clone())
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(job.result_take_id, None);
    let successes = handler.successes();
    assert_eq!(successes.len(), 1);
    let (context, result) = &successes[0];
    assert_eq!(context.job_id, Some(id));
    assert_eq!(context.target, spec.target);
    assert_eq!(context.model, spec.model);
    assert_eq!(result.json, Some(script));
    assert!(result.take.is_none() && result.files.is_empty());
    assert_eq!(result.cost.estimated, estimate);
    assert_eq!(result.cost.actual, Some(UsdMicros::new(9_000)));
    assert_eq!(result.raw_usage, Some(json!({"prompt_tokens": 500})));
    let ledger = env.ledger();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].capability, Capability::Text);
    assert_eq!(ledger[0].actual, Some(UsdMicros::new(9_000)));
    assert!(
        env.engine
            .cache_lookup(&job.fingerprint)
            .await
            .unwrap()
            .is_none(),
        "an answer without a file is not cached"
    );
}

#[tokio::test]
async fn media_of_the_episode_are_written_to_its_media_folder() {
    let env = JobEnv::new().await;
    let handler = Arc::new(RecordingHandler::default());
    env.engine
        .register_job_handler(TargetKind::EpisodeMedia, handler.clone());
    env.eleven.push_submit(Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: fake_mp3(),
            mime: "audio/mpeg".into(),
        }],
        ..GenOutput::default()
    })));
    let id = env
        .engine
        .enqueue(env.sfx_spec("a door slams"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    let successes = handler.successes();
    let take = successes[0].1.take.as_ref().expect("a take for a medium");
    assert_eq!(take.kind, TakeKind::Sfx);
    assert!(
        take.file.as_str().starts_with("media/sfx-"),
        "{}",
        take.file
    );
    assert!(env.episode_dir().join(take.file.as_str()).is_file());
    assert_eq!(successes[0].1.files.len(), 1);
}

#[tokio::test]
async fn a_result_without_a_handler_is_kept_and_the_job_still_succeeds() {
    let env = JobEnv::new().await;
    env.eleven.push_submit(Ok(Submission::Completed(GenOutput {
        media: vec![MediaPayload::Bytes {
            bytes: fake_mp3(),
            mime: "audio/mpeg".into(),
        }],
        ..GenOutput::default()
    })));
    let spec = env.sfx_spec("a door slams");
    let id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    // Nobody attached it, but it is paid for: the ledger, the cache and the file are there.
    assert_eq!(env.ledger().len(), 1);
    assert!(
        env.engine
            .cache_lookup(&job.fingerprint)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        std::fs::read_dir(env.episode_dir().join("media"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test]
async fn a_failing_handler_fails_the_job_but_never_loses_the_paid_result() {
    let env = JobEnv::new().await;
    let handler = Arc::new(RecordingHandler::default());
    handler.fail_with(Some(tc_engine::AppError::not_found("shot 42")));
    env.engine
        .register_job_handler(TargetKind::ShotTake, handler.clone());
    let url = env.serve_png("kept.png").await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));
    let spec = env.keyframe_spec(0, "attach me later");
    let id = env
        .engine
        .enqueue(spec.clone())
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;

    assert_eq!(job.error_kind.as_deref(), Some("handler"));
    assert_eq!(env.ledger().len(), 1, "the money was spent");
    assert!(
        env.engine
            .cache_lookup(&job.fingerprint)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(handler.failures().len(), 1);

    // Asking again costs nothing: the cache serves it, and this time it can be attached.
    handler.fail_with(None);
    let again = env.engine.enqueue(spec).await.unwrap();
    assert_eq!(again.job_id, None);
    assert!(again.cache_hit_take.is_some());
    assert_eq!(env.fal.submit_calls(), 1);
    assert_eq!(env.ledger().len(), 1);
}

// -------------------------------------------------------------------------------- limits

#[tokio::test]
async fn at_most_the_configured_number_of_jobs_run_at_once_per_provider() {
    let slow = Arc::new(SlowAdapter::new(Duration::from_millis(60)));
    let env = JobEnv::with_fal(slow.clone()).await;
    slow.set_url(env.serve_png("many.png").await);
    env.engine
        .update_settings(|settings| settings.max_concurrent_jobs_per_provider = 2)
        .unwrap();

    let mut ids = Vec::new();
    for n in 0..5 {
        let spec = env.keyframe_spec(n % 3, &format!("job number {n}"));
        ids.push(env.engine.enqueue(spec).await.unwrap().job_id.unwrap());
    }
    env.engine.start_jobs().await.unwrap();
    for id in &ids {
        env.wait_state(*id, JobState::Succeeded).await;
    }

    assert_eq!(slow.calls.load(Ordering::SeqCst), 5);
    assert_eq!(
        slow.peak.load(Ordering::SeqCst),
        2,
        "two at a time: the limit is reached and never exceeded"
    );
}

#[tokio::test]
async fn a_missing_key_at_run_time_fails_the_job_without_calling_the_provider() {
    let env = JobEnv::new().await;
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "key removed"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.secrets.delete("fal").await.unwrap();

    env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Failed).await;

    assert_eq!(job.error_kind.as_deref(), Some("not_connected"));
    assert_eq!(env.fal.submit_calls(), 0);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
}

#[tokio::test]
async fn the_key_is_never_written_to_the_workspace() {
    let env = JobEnv::new().await;
    let url = env.serve_png("audit.png").await;
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("audit"))))
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "audit"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;
    env.engine.stop_jobs().await;

    let findings =
        tc_testkit::audit::secrets_audit(env.engine.workspace_root(), &[common::jobs::TEST_KEY]);
    assert_eq!(findings, Ok(()));
    let events = format!("{:?}", env.sink.events());
    assert!(!events.contains(common::jobs::TEST_KEY));
}
