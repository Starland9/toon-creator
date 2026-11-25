//! T023: cancelling a job, and what the user decides about a job in `needs_attention`
//! (`resolve_ambiguous`). Written before the implementation.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::jobs::{GatedAdapter, JobEnv, SlowAdapter, error, fast_timing};
use tc_domain::{JobId, UsdMicros};
use tc_engine::{AppErrorKind, ResolveAction};
use tc_providers::fake::{fake_handle, url_output};
use tc_providers::{PollOutcome, ProviderErrorKind, Submission};
use tc_store::db::{JobPatch, JobState};

fn pending_forever(env: &JobEnv) {
    for _ in 0..2000 {
        env.fal.push_poll(Ok(PollOutcome::Pending {
            queue_position: None,
        }));
    }
}

// ------------------------------------------------------------------------------------ cancel

#[tokio::test]
async fn cancelling_a_queued_job_releases_its_money_and_it_is_never_submitted() {
    let env = JobEnv::new().await;
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "changed my mind"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    assert!(env.reserved() > UsdMicros::ZERO);

    env.engine.cancel_job(id).await.unwrap();

    assert_eq!(env.job(id).state, JobState::Cancelled);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
    assert_eq!(
        env.announced_states(id),
        [JobState::Queued, JobState::Cancelled]
    );
    env.engine.start_jobs().await.unwrap();
    env.settle().await;
    assert_eq!(env.fal.submit_calls(), 0);
    assert_eq!(env.job(id).state, JobState::Cancelled);
}

#[tokio::test]
async fn a_job_cancelled_while_waiting_for_its_turn_is_never_submitted() {
    let slow = Arc::new(SlowAdapter::new(Duration::from_millis(200)));
    let env = JobEnv::with_fal(slow.clone()).await;
    slow.set_url(env.serve_png("turn.png").await);
    env.engine
        .update_settings(|settings| settings.max_concurrent_jobs_per_provider = 1)
        .unwrap();
    let first = env
        .engine
        .enqueue(env.keyframe_spec(0, "first"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    let second = env
        .engine
        .enqueue(env.keyframe_spec(1, "second"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    env.engine.start_jobs().await.unwrap();
    env.wait_state(first, JobState::Submitting).await;
    env.engine.cancel_job(second).await.unwrap();
    env.wait_state(first, JobState::Succeeded).await;
    env.settle().await;

    assert_eq!(env.job(second).state, JobState::Cancelled);
    assert_eq!(
        slow.calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the cancelled job never reached the provider"
    );
}

#[tokio::test]
async fn cancelling_a_running_job_cancels_it_at_the_provider_and_stops_polling() {
    let env = JobEnv::new().await;
    let handle = fake_handle("to-cancel");
    env.fal.push_submit(Ok(Submission::Queued(handle.clone())));
    pending_forever(&env);
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "long video"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Running).await;

    env.engine.cancel_job(id).await.unwrap();

    assert_eq!(env.job(id).state, JobState::Cancelled);
    assert_eq!(env.fal.cancel_calls(), 1);
    assert_eq!(env.fal.cancelled_handles(), [handle]);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
    assert!(env.ledger().is_empty());
    env.settle().await;
    let polls = env.fal.poll_calls();
    env.settle().await;
    assert_eq!(env.fal.poll_calls(), polls, "polling stopped");
    assert_eq!(env.job(id).state, JobState::Cancelled);
    assert!(env.take_files(0).is_empty());
}

#[tokio::test]
async fn a_submitted_job_can_be_cancelled_before_it_runs() {
    let env = JobEnv::new().await;
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("early"))));
    for _ in 0..2000 {
        env.fal.push_poll(Ok(PollOutcome::Pending {
            queue_position: Some(3),
        }));
    }
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "waiting in line"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Submitted).await;

    env.engine.cancel_job(id).await.unwrap();

    assert_eq!(env.job(id).state, JobState::Cancelled);
    assert_eq!(env.fal.cancel_calls(), 1);
}

#[tokio::test]
async fn a_cancellation_the_provider_cannot_perform_leaves_the_job_as_it_is() {
    let env = JobEnv::new().await;
    env.fal
        .push_submit(Ok(Submission::Queued(fake_handle("stubborn"))))
        .push_cancel(Err(error(ProviderErrorKind::Transient, "HTTP 503")));
    pending_forever(&env);
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "stubborn"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Running).await;

    let refused = env.engine.cancel_job(id).await.expect_err("provider error");
    assert_eq!(refused.kind, AppErrorKind::Provider);
    assert_eq!(
        env.job(id).state,
        JobState::Running,
        "still billing: not hidden"
    );

    env.engine.cancel_job(id).await.unwrap();
    assert_eq!(env.job(id).state, JobState::Cancelled);
}

#[tokio::test]
async fn jobs_that_cannot_be_cancelled_are_refused() {
    let env = JobEnv::new().await;
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "busy"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    for state in [
        JobState::Submitting,
        JobState::Downloading,
        JobState::Succeeded,
        JobState::Failed,
        JobState::Cancelled,
    ] {
        let current = env.job(id).state;
        env.engine
            .db()
            .update_job_state(id, &[current], state, &JobPatch::none())
            .unwrap();
        let error = env
            .engine
            .cancel_job(id)
            .await
            .expect_err("not cancellable in this state");
        assert_eq!(error.kind, AppErrorKind::Conflict, "{state}");
        assert_eq!(env.job(id).state, state, "{state}: untouched");
    }
    let unknown = env.engine.cancel_job(JobId::new()).await.unwrap_err();
    assert_eq!(unknown.kind, AppErrorKind::NotFound);
    assert_eq!(env.fal.cancel_calls(), 0);
}

// ------------------------------------------------------------------------ resolve_ambiguous

/// A job whose submission was ambiguous, waiting for the user.
async fn ambiguous_job(env: &JobEnv) -> JobId {
    env.fal.push_submit(Err(error(
        ProviderErrorKind::Ambiguous,
        "timed out after sending",
    )));
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "billed or not?"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::NeedsAttention).await;
    id
}

#[tokio::test]
async fn abandoning_an_ambiguous_job_cancels_it_and_releases_the_money() {
    let env = JobEnv::new().await;
    let id = ambiguous_job(&env).await;
    assert!(env.reserved() > UsdMicros::ZERO);

    env.engine
        .resolve_ambiguous(id, ResolveAction::Abandon)
        .await
        .unwrap();

    assert_eq!(env.job(id).state, JobState::Cancelled);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
    assert!(env.ledger().is_empty(), "nothing is recorded");
    assert_eq!(env.fal.cancel_calls(), 0, "there is no handle to cancel");
}

#[tokio::test]
async fn retrying_an_ambiguous_submission_submits_again_on_the_explicit_decision() {
    let env = JobEnv::new().await;
    let id = ambiguous_job(&env).await;
    let url = env.serve_png("retry-ambiguous.png").await;
    env.fal
        .push_submit(Ok(Submission::Completed(url_output(&url))));

    env.engine
        .resolve_ambiguous(id, ResolveAction::Retry)
        .await
        .unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.fal.submit_calls(), 2, "the user accepted to pay again");
    assert_eq!(job.attempts, 2);
    assert_eq!(job.error_kind, None);
    assert_eq!(env.ledger().len(), 1);
}

#[tokio::test]
async fn retrying_a_job_that_timed_out_resumes_polling_and_never_pays_again() {
    let gated = Arc::new(GatedAdapter::new("slow-one"));
    let env = JobEnv::with_fal(gated.clone()).await;
    let mut timing = fast_timing();
    timing.max_wait_cap = Some(Duration::from_millis(60));
    env.engine.set_job_timing(timing);
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "very slow"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::NeedsAttention).await;

    // The provider finishes at last; the user decides to keep waiting.
    env.engine.set_job_timing(fast_timing());
    gated.release(env.serve_png("slow.png").await);
    env.engine
        .resolve_ambiguous(id, ResolveAction::Retry)
        .await
        .unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(
        gated.submits.load(Ordering::SeqCst),
        1,
        "the provider already had the work"
    );
    assert_eq!(env.ledger().len(), 1);
}

#[tokio::test]
async fn abandoning_a_job_that_timed_out_cancels_it_at_the_provider() {
    let gated = Arc::new(GatedAdapter::new("abandon-me"));
    let env = JobEnv::with_fal(gated.clone()).await;
    let mut timing = fast_timing();
    timing.max_wait_cap = Some(Duration::from_millis(60));
    env.engine.set_job_timing(timing);
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "abandon"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::NeedsAttention).await;

    env.engine
        .resolve_ambiguous(id, ResolveAction::Abandon)
        .await
        .unwrap();

    assert_eq!(env.job(id).state, JobState::Cancelled);
    assert_eq!(gated.cancelled(), std::slice::from_ref(&gated.handle));
    assert_eq!(env.reserved(), UsdMicros::ZERO);
}

#[tokio::test]
async fn only_a_job_waiting_for_the_user_can_be_resolved() {
    let env = JobEnv::new().await;
    let id = env
        .engine
        .enqueue(env.keyframe_spec(0, "just queued"))
        .await
        .unwrap()
        .job_id
        .unwrap();

    for action in [ResolveAction::Retry, ResolveAction::Abandon] {
        let error = env.engine.resolve_ambiguous(id, action).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Conflict);
    }
    assert_eq!(env.job(id).state, JobState::Queued);
    let unknown = env
        .engine
        .resolve_ambiguous(JobId::new(), ResolveAction::Retry)
        .await
        .unwrap_err();
    assert_eq!(unknown.kind, AppErrorKind::NotFound);
}
