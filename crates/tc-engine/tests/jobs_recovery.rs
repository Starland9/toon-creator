//! T023: recovery after a restart (data-model.md §6 « Reprise au démarrage »): a job that the
//! provider already has is polled, never submitted again; a download restarts; a submission whose
//! outcome is unknown waits for the user; nothing is paid twice. Written before the
//! implementation.
//!
//! A restart is simulated by closing the engine and opening a new one on the same workspace:
//! the database, the files and the media server are the same, the providers are new fakes whose
//! call counters start at zero.

mod common;

use std::sync::Arc;

use common::jobs::{GatedAdapter, JobEnv, fake_png};
use tc_domain::{JobId, TakeId, UsdMicros, now};
use tc_engine::jobs::{RemoteState, StoredMedia, StoredResult};
use tc_providers::fake::{fake_handle, url_output};
use tc_providers::{PollOutcome, RemoteHandle};
use tc_store::db::{JobPatch, JobState, NewLedgerEntry};

/// Puts the (queued) job in `state` with `remote_json`, as the previous run would have left it.
fn leave_job_as(env: &JobEnv, id: JobId, state: JobState, remote_json: Option<String>) {
    let mut patch = JobPatch::none().with_attempt();
    if let Some(remote) = remote_json {
        patch = patch.with_remote(remote);
    }
    assert!(
        env.engine
            .db()
            .update_job_state(id, &[JobState::Queued], state, &patch)
            .unwrap()
    );
}

fn handle_state(handle: &RemoteHandle) -> String {
    RemoteState {
        handle: Some(handle.clone()),
        result: None,
    }
    .to_json()
}

async fn queued_job(env: &JobEnv, prompt: &str) -> JobId {
    env.engine
        .enqueue(env.keyframe_spec(0, prompt))
        .await
        .unwrap()
        .job_id
        .unwrap()
}

// ----------------------------------------------------------------------- at the provider

#[tokio::test]
async fn a_submitted_job_resumes_polling_after_a_restart_and_is_never_submitted_again() {
    let env = JobEnv::new().await;
    let url = env.serve_png("resumed.png").await;
    let id = queued_job(&env, "resumed").await;
    let handle = fake_handle("before-the-crash");
    leave_job_as(&env, id, JobState::Submitted, Some(handle_state(&handle)));

    let env = env.restart().await;
    env.fal
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    let report = env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(report.resumed_polling, 1);
    assert_eq!(
        env.fal.submit_calls(),
        0,
        "the provider already has the work"
    );
    assert!(env.fal.poll_calls() >= 1);
    assert_eq!(env.fal.polled_handles()[0], handle);
    let shot = &env.episode_on_disk().script.unwrap().shots[0];
    assert_eq!(shot.takes.keyframe.len(), 1);
    assert_eq!(env.ledger().len(), 1);
    assert_eq!(env.reserved(), UsdMicros::ZERO);
}

#[tokio::test]
async fn a_running_job_resumes_polling_too_and_a_bare_handle_is_understood() {
    let env = JobEnv::new().await;
    let url = env.serve_png("running.png").await;
    let id = queued_job(&env, "running").await;
    let handle = fake_handle("running-before-the-crash");
    // The data model's own description of `remote_json`: the handle alone.
    leave_job_as(
        &env,
        id,
        JobState::Running,
        Some(serde_json::to_string(&handle).unwrap()),
    );

    let env = env.restart().await;
    env.fal
        .push_poll(Ok(PollOutcome::Pending {
            queue_position: None,
        }))
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.fal.submit_calls(), 0);
    assert_eq!(env.fal.poll_calls(), 2);
}

#[tokio::test]
async fn a_job_that_was_really_running_when_the_application_stopped_is_resumed() {
    // The same, without forging the database: the first engine runs the job, the second takes over.
    let gated = Arc::new(GatedAdapter::new("crash-test"));
    let env = JobEnv::with_fal(gated.clone()).await;
    let id = queued_job(&env, "crash").await;
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Running).await;
    assert_eq!(gated.submits.load(std::sync::atomic::Ordering::SeqCst), 1);

    let env = env.restart().await; // stops everything, closes the engine, opens a new one
    assert_eq!(env.job(id).state, JobState::Running, "the row survived");
    let url = env.serve_png("crash.png").await;
    env.fal
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.fal.submit_calls(), 0, "never submitted again");
    assert_eq!(
        env.fal.polled_handles(),
        std::slice::from_ref(&gated.handle)
    );
    assert_eq!(env.ledger().len(), 1);
}

// --------------------------------------------------------------------------- downloading

fn stored_result(url: &str) -> (TakeId, String, RemoteHandle) {
    let handle = fake_handle("done-before-the-crash");
    let take_id = TakeId::new();
    let state = RemoteState {
        handle: Some(handle.clone()),
        result: Some(StoredResult {
            take_id,
            json: None,
            media: vec![StoredMedia::Url {
                url: url.to_owned(),
            }],
            word_timings: None,
            reported_cost: Some(UsdMicros::new(123_456)),
            raw_usage: None,
        }),
    };
    (take_id, state.to_json(), handle)
}

#[tokio::test]
async fn a_job_that_was_downloading_downloads_again_without_asking_the_provider() {
    let env = JobEnv::new().await;
    let url = env.serve_png("redownload.png").await;
    let id = queued_job(&env, "redownload").await;
    let (take_id, remote, _) = stored_result(&url);
    leave_job_as(&env, id, JobState::Downloading, Some(remote));

    let env = env.restart().await;
    let report = env.engine.start_jobs().await.unwrap();
    let job = env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(report.redownloading, 1);
    assert_eq!((env.fal.submit_calls(), env.fal.poll_calls()), (0, 0));
    assert_eq!(env.media_hits("redownload.png").await, 1);
    assert_eq!(
        job.result_take_id,
        Some(take_id),
        "the take allocated before the crash"
    );
    let take = &env.episode_on_disk().script.unwrap().shots[0]
        .takes
        .keyframe[0];
    assert_eq!(take.id, take_id);
    assert_eq!(take.cost.actual, Some(UsdMicros::new(123_456)));
    assert_eq!(env.ledger().len(), 1);
}

#[tokio::test]
async fn a_file_already_downloaded_before_the_crash_is_not_downloaded_again() {
    let env = JobEnv::new().await;
    let url = env.serve_png("already.png").await;
    let id = queued_job(&env, "already").await;
    let (take_id, remote, _) = stored_result(&url);
    leave_job_as(&env, id, JobState::Downloading, Some(remote));
    let dir = env
        .engine
        .locate_episode(env.series.id, env.episode.id)
        .unwrap()
        .1
        .takes_dir(env.shot_id(0));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("keyframe-{take_id}.png")), fake_png()).unwrap();

    let env = env.restart().await;
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.media_hits("already.png").await, 0);
    assert_eq!(env.take_files(0), [format!("keyframe-{take_id}.png")]);
}

#[tokio::test]
async fn the_ledger_row_is_not_written_twice_when_the_crash_came_after_it() {
    let env = JobEnv::new().await;
    let url = env.serve_png("ledger.png").await;
    let id = queued_job(&env, "ledger").await;
    let (_, remote, _) = stored_result(&url);
    leave_job_as(&env, id, JobState::Downloading, Some(remote));
    // The previous run wrote the row, then stopped before the job was marked succeeded.
    let job = env.job(id);
    env.engine
        .db()
        .insert_entry(&NewLedgerEntry {
            job_id: id,
            episode_id: job.episode_id,
            series_id: job.series_id,
            capability: job.capability,
            provider: job.provider.clone(),
            model: job.model.clone(),
            estimated: job.estimated,
            actual: Some(UsdMicros::new(123_456)),
            created_at: now(),
        })
        .unwrap();

    let env = env.restart().await;
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.ledger().len(), 1, "spent once");
}

#[tokio::test]
async fn a_downloading_job_without_a_saved_answer_asks_the_provider_for_it_again() {
    let env = JobEnv::new().await;
    let url = env.serve_png("refetched.png").await;
    let id = queued_job(&env, "refetch").await;
    let handle = fake_handle("answer-lost");
    leave_job_as(&env, id, JobState::Downloading, Some(handle_state(&handle)));

    let env = env.restart().await;
    env.fal
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.fal.submit_calls(), 0);
    assert_eq!(env.fal.polled_handles(), [handle]);
    assert_eq!(env.media_hits("refetched.png").await, 1);
}

#[tokio::test]
async fn a_queued_job_that_already_has_its_provider_handle_is_polled_never_submitted() {
    let env = JobEnv::new().await;
    let url = env.serve_png("belt.png").await;
    let id = queued_job(&env, "belt and braces").await;
    // A row that should not exist (queued, but the provider has the work): the money comes first.
    let handle = fake_handle("already-there");
    assert!(
        env.engine
            .db()
            .set_remote(id, &handle_state(&handle))
            .unwrap()
    );
    env.fal
        .push_poll(Ok(PollOutcome::Completed(url_output(&url))));

    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;

    assert_eq!(env.fal.submit_calls(), 0);
    assert_eq!(env.fal.polled_handles(), [handle]);
}

// ---------------------------------------------------------------- the others

#[tokio::test]
async fn a_job_found_submitting_has_an_unknown_outcome_and_waits_for_the_user() {
    let env = JobEnv::new().await;
    let id = queued_job(&env, "interrupted").await;
    let estimate = env.job(id).estimated;
    leave_job_as(&env, id, JobState::Submitting, None);

    let env = env.restart().await;
    let report = env.engine.start_jobs().await.unwrap();
    env.settle().await;

    assert_eq!(report.needs_attention, 1);
    let job = env.job(id);
    assert_eq!(job.state, JobState::NeedsAttention);
    assert_eq!(job.error_kind.as_deref(), Some("ambiguous"));
    assert_eq!((env.fal.submit_calls(), env.fal.poll_calls()), (0, 0));
    assert_eq!(env.reserved(), estimate, "it may have been billed");
    assert_eq!(
        env.announced_states(id),
        [JobState::NeedsAttention],
        "the UI is told"
    );
}

#[tokio::test]
async fn a_job_still_queued_runs_normally_and_one_waiting_for_the_user_is_left_alone() {
    let env = JobEnv::new().await;
    let queued = queued_job(&env, "still queued").await;
    let waiting = env
        .engine
        .enqueue(env.keyframe_spec(1, "waiting"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    leave_job_as(&env, waiting, JobState::NeedsAttention, None);

    let env = env.restart().await;
    let url = env.serve_png("normal.png").await;
    env.fal
        .push_submit(Ok(tc_providers::Submission::Completed(url_output(&url))));
    let report = env.engine.start_jobs().await.unwrap();
    env.wait_state(queued, JobState::Succeeded).await;
    env.settle().await;

    assert_eq!(report.queued, 1);
    assert_eq!(env.fal.submit_calls(), 1);
    assert_eq!(env.job(waiting).state, JobState::NeedsAttention);
}

#[tokio::test]
async fn starting_twice_does_not_run_a_job_twice_and_the_queue_can_be_restarted() {
    let env = JobEnv::new().await;
    let url = env.serve_png("twice.png").await;
    env.fal
        .push_submit(Ok(tc_providers::Submission::Completed(url_output(&url))));
    let id = queued_job(&env, "twice").await;

    env.engine.start_jobs().await.unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_state(id, JobState::Succeeded).await;
    env.settle().await;
    assert_eq!(env.fal.submit_calls(), 1);

    env.engine.stop_jobs().await;
    let url = env.serve_png("again.png").await;
    env.fal
        .push_submit(Ok(tc_providers::Submission::Completed(url_output(&url))));
    let later = env
        .engine
        .enqueue(env.keyframe_spec(1, "after a stop"))
        .await
        .unwrap()
        .job_id
        .unwrap();
    env.settle().await;
    assert_eq!(
        env.job(later).state,
        JobState::Queued,
        "stopped: nothing runs"
    );
    env.engine.start_jobs().await.unwrap();
    env.wait_state(later, JobState::Succeeded).await;
}

#[tokio::test]
async fn jobs_enqueued_while_the_queue_runs_are_picked_up() {
    let env = JobEnv::new().await;
    env.engine.start_jobs().await.unwrap();
    let url = env.serve_png("live.png").await;
    env.fal
        .push_submit(Ok(tc_providers::Submission::Completed(url_output(&url))));
    let id = queued_job(&env, "live").await;
    env.wait_state(id, JobState::Succeeded).await;
}
