//! T023: `Engine::enqueue` (validate, fingerprint, cache, estimate, budget, insert) and what a
//! queued job looks like. Written before the implementation. The queue is never started here:
//! nothing runs, nothing is submitted.

mod common;

use common::jobs::{JobEnv, TEST_KEY, fake_png};
use tc_domain::{Capability, MediaMeta, ModelRef, TakeKind, TakeOrigin, UsdMicros};
use tc_engine::jobs::StoredJob;
use tc_engine::{AppErrorKind, EngineEvent, JobTarget};
use tc_providers::{GenRequest, ImageRequest, LocalFile};
use tc_store::db::{JobFilter, JobState};

fn jobs_of(env: &JobEnv) -> Vec<tc_store::db::JobRecord> {
    env.engine
        .db()
        .list_jobs(&JobFilter::episode(env.episode.id))
        .unwrap()
}

// ------------------------------------------------------------------------------ a queued job

#[tokio::test]
async fn enqueue_inserts_a_queued_job_with_its_estimate_and_a_request_without_secret() {
    let env = JobEnv::new().await;
    let spec = env.keyframe_spec(0, "Mr Lonely looks at his pink phone");
    let estimate = env.estimate(&spec);
    assert!(estimate > UsdMicros::ZERO);

    let outcome = env.engine.enqueue(spec.clone()).await.unwrap();

    let job_id = outcome.job_id.expect("a miss creates a job");
    assert!(outcome.cache_hit_take.is_none());
    assert!(!outcome.already_in_progress);
    assert_eq!(outcome.estimate, estimate);

    let job = env.job(job_id);
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.attempts, 0);
    assert_eq!(job.estimated, estimate);
    assert_eq!(job.actual, None);
    assert_eq!(job.episode_id, env.episode.id);
    assert_eq!(job.series_id, env.series.id);
    assert_eq!(job.shot_id, Some(env.shot_id(0)));
    assert_eq!(job.capability, Capability::Image);
    assert_eq!(job.provider, spec.model.provider);
    assert_eq!(job.model, spec.model.model);
    assert_eq!(job.fingerprint, env.engine.job_fingerprint(&spec).unwrap());
    assert!(job.remote_json.is_none());

    // The request and its target are stored; no secret ever is.
    assert!(
        job.request_json
            .contains("Mr Lonely looks at his pink phone")
    );
    assert!(!job.request_json.contains(TEST_KEY));
    let stored: StoredJob = serde_json::from_str(&job.request_json).unwrap();
    assert_eq!(stored.target, spec.target);
    assert_eq!(stored.request, spec.request);

    // The money is reserved, the UI is told, and nothing was sent to the provider.
    assert_eq!(env.reserved(), estimate);
    assert_eq!(env.announced_states(job_id), [JobState::Queued]);
    assert_eq!(env.fal.submit_calls(), 0);
}

#[tokio::test]
async fn the_prompt_edited_by_the_user_is_kept_with_the_job() {
    let env = JobEnv::new().await;
    let mut spec = env.keyframe_spec(0, "original prompt");
    spec.prompt_override = Some("Mr Lonely, but angrier".to_owned());
    let job_id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();
    let stored: StoredJob = serde_json::from_str(&env.job(job_id).request_json).unwrap();
    assert_eq!(
        stored.prompt_override.as_deref(),
        Some("Mr Lonely, but angrier")
    );
}

// ----------------------------------------------------------------------------------- refusals

#[tokio::test]
async fn a_generation_over_the_cap_creates_no_job_and_tells_the_ui() {
    let env = JobEnv::with_cap(UsdMicros::new(1)).await;
    let spec = env.keyframe_spec(0, "too expensive");
    let estimate = env.estimate(&spec);

    let error = env.engine.enqueue(spec).await.expect_err("over the cap");

    assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
    assert!(jobs_of(&env).is_empty(), "nothing was inserted");
    assert_eq!(env.reserved(), UsdMicros::ZERO);
    let blocked: Vec<_> = env
        .sink
        .events()
        .into_iter()
        .filter(|event| matches!(event, EngineEvent::BudgetBlocked { .. }))
        .collect();
    assert_eq!(
        blocked,
        [EngineEvent::BudgetBlocked {
            episode_id: env.episode.id,
            cap: UsdMicros::new(1),
            spent: UsdMicros::ZERO,
            reserved: UsdMicros::ZERO,
            estimate,
        }]
    );
}

#[tokio::test]
async fn reserved_money_counts_and_the_cap_can_be_reached_exactly() {
    let env = JobEnv::new().await;
    let first = env.keyframe_spec(0, "one");
    let estimate = env.estimate(&first);
    env.engine
        .raise_budget(env.series.id, env.episode.id, estimate + estimate)
        .await
        .unwrap();

    env.engine.enqueue(first).await.unwrap();
    env.engine
        .enqueue(env.keyframe_spec(1, "two"))
        .await
        .expect("spent + reserved + estimate == cap is allowed");
    let refused = env
        .engine
        .enqueue(env.keyframe_spec(2, "three"))
        .await
        .expect_err("one request too many");

    assert_eq!(refused.kind, AppErrorKind::BudgetExceeded);
    assert_eq!(refused.params["reserved"], (estimate + estimate).micros());
    assert_eq!(jobs_of(&env).len(), 2);
}

#[tokio::test]
async fn a_job_waiting_for_the_user_keeps_its_money_reserved() {
    let env = JobEnv::new().await;
    let spec = env.keyframe_spec(0, "ambiguous one");
    let estimate = env.estimate(&spec);
    env.engine
        .raise_budget(env.series.id, env.episode.id, estimate)
        .await
        .unwrap();
    let job_id = env.engine.enqueue(spec).await.unwrap().job_id.unwrap();
    env.engine
        .db()
        .update_job_state(
            job_id,
            &[JobState::Queued],
            JobState::NeedsAttention,
            &tc_store::db::JobPatch::none(),
        )
        .unwrap();

    let refused = env
        .engine
        .enqueue(env.keyframe_spec(1, "another"))
        .await
        .expect_err("the ambiguous job may have been billed");
    assert_eq!(refused.kind, AppErrorKind::BudgetExceeded);
}

#[tokio::test]
async fn an_unknown_model_or_a_wrong_capability_is_refused_before_anything_is_reserved() {
    let env = JobEnv::new().await;

    let mut unknown = env.keyframe_spec(0, "x");
    unknown.model = ModelRef::new(unknown.model.provider.clone(), "no-such-model");
    let mut wrong_model = env.keyframe_spec(0, "x");
    wrong_model.model = env.model(Capability::Video).model_ref();
    let mut wrong_target = env.keyframe_spec(0, "x");
    wrong_target.target = JobTarget::ShotTake {
        shot_id: env.shot_id(0),
        kind: TakeKind::Voice,
    };
    let mut script_as_image = env.keyframe_spec(0, "x");
    script_as_image.target = JobTarget::EpisodeScript;
    // Music belongs to the episode, not to a shot.
    let mut music_on_a_shot = env.sfx_spec("x");
    music_on_a_shot.target = JobTarget::ShotTake {
        shot_id: env.shot_id(0),
        kind: TakeKind::Sfx,
    };

    for (what, spec) in [
        ("unknown model", unknown),
        ("a video model for an image request", wrong_model),
        ("an image request for a voice take", wrong_target),
        ("an image request for the script", script_as_image),
        ("a sound effect as the take of a shot", music_on_a_shot),
    ] {
        let error = env.engine.enqueue(spec).await.expect_err(what);
        assert_eq!(error.kind, AppErrorKind::Validation, "{what}: {error}");
    }
    assert!(jobs_of(&env).is_empty());
    assert_eq!(env.reserved(), UsdMicros::ZERO);
}

#[tokio::test]
async fn without_a_key_nothing_is_reserved() {
    use tc_secrets::SecretStore as _;
    let env = JobEnv::new().await;
    env.secrets.delete("fal").await.unwrap();

    let error = env
        .engine
        .enqueue(env.keyframe_spec(0, "x"))
        .await
        .expect_err("no key for fal");

    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    assert!(jobs_of(&env).is_empty());
}

#[tokio::test]
async fn an_unknown_episode_is_not_found() {
    let env = JobEnv::new().await;
    let mut spec = env.keyframe_spec(0, "x");
    spec.episode_id = tc_domain::EpisodeId::new();
    let error = env.engine.enqueue(spec).await.expect_err("no such episode");
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

// ------------------------------------------------------------------------- the same request

#[tokio::test]
async fn an_identical_request_in_progress_is_not_paid_twice() {
    let env = JobEnv::new().await;
    let spec = env.keyframe_spec(0, "double click");
    let estimate = env.estimate(&spec);

    let first = env.engine.enqueue(spec.clone()).await.unwrap();
    let second = env.engine.enqueue(spec).await.unwrap();

    assert!(!first.already_in_progress);
    assert!(second.already_in_progress);
    assert_eq!(second.job_id, first.job_id, "the existing job is returned");
    assert_eq!(jobs_of(&env).len(), 1);
    assert_eq!(env.reserved(), estimate, "reserved once");
}

#[tokio::test]
async fn the_same_request_for_another_shot_is_a_job_of_its_own() {
    let env = JobEnv::new().await;
    let first = env
        .engine
        .enqueue(env.keyframe_spec(0, "same"))
        .await
        .unwrap();
    let second = env
        .engine
        .enqueue(env.keyframe_spec(1, "same"))
        .await
        .unwrap();

    assert!(!second.already_in_progress);
    assert_ne!(first.job_id, second.job_id);
    assert_eq!(jobs_of(&env).len(), 2);
}

// ------------------------------------------------------------------------------ fingerprint

#[tokio::test]
async fn the_fingerprint_follows_the_content_of_the_request_never_a_path() {
    let env = JobEnv::new().await;
    let with_reference = |prompt: &str, path: &str, blake3: &str| {
        let mut spec = env.keyframe_spec(0, prompt);
        spec.request = GenRequest::Image(ImageRequest {
            prompt: prompt.to_owned(),
            references: vec![LocalFile {
                path: path.into(),
                blake3: blake3.to_owned(),
                mime: "image/png".into(),
            }],
            aspect_ratio: "9:16".into(),
            seed: None,
        });
        spec
    };
    let fp = |spec| env.engine.job_fingerprint(&spec).unwrap();
    let hash_a = "aa".repeat(32);
    let hash_b = "bb".repeat(32);

    let base = fp(with_reference("p", "/one/ref.png", &hash_a));
    assert_eq!(
        base,
        fp(with_reference("p", "/elsewhere/other.png", &hash_a))
    );
    assert_ne!(base, fp(with_reference("p", "/one/ref.png", &hash_b)));
    assert_ne!(
        base,
        fp(with_reference("another prompt", "/one/ref.png", &hash_a))
    );

    // What the result is for does not change what is asked of the provider.
    assert_eq!(
        fp(env.keyframe_spec(0, "same")),
        fp(env.keyframe_spec(1, "same"))
    );
    // Another model is another request.
    let mut other_model = env.keyframe_spec(0, "same");
    other_model.model = env
        .engine
        .catalog()
        .for_capability(Capability::Image)
        .map(tc_catalog::ModelSpec::model_ref)
        .find(|model| *model != other_model.model)
        .expect("the catalog has several image models");
    assert_ne!(fp(env.keyframe_spec(0, "same")), fp(other_model));
}

// ---------------------------------------------------------------------------------- cache hit

#[tokio::test]
async fn a_cache_hit_attaches_a_free_take_without_a_job_a_check_or_a_call() {
    // A cap of zero: a free action must not be refused by the budget.
    let env = JobEnv::with_cap(UsdMicros::ZERO).await;
    let spec = env.keyframe_spec(1, "already paid for");
    let fingerprint = env.engine.job_fingerprint(&spec).unwrap();

    // An earlier generation of this request left its file in the workspace and in the cache.
    let earlier = env.episode_dir().join("takes").join("earlier.png");
    std::fs::create_dir_all(earlier.parent().unwrap()).unwrap();
    std::fs::write(&earlier, fake_png()).unwrap();
    let meta = MediaMeta {
        width: Some(360),
        height: Some(640),
        ..MediaMeta::default()
    };
    env.engine
        .cache_store(&fingerprint, Capability::Image, &earlier, &meta)
        .await
        .unwrap();

    let outcome = env.engine.enqueue(spec.clone()).await.unwrap();

    assert_eq!(outcome.job_id, None, "no job: nothing to run");
    assert!(!outcome.already_in_progress);
    assert!(
        outcome.estimate > UsdMicros::ZERO,
        "what the request would have cost"
    );
    let take = outcome
        .cache_hit_take
        .expect("the take made from the cache");
    assert_eq!(
        take.origin,
        TakeOrigin::CacheHit {
            from_fingerprint: fingerprint.clone()
        }
    );
    assert_eq!(take.cost.estimated, UsdMicros::ZERO);
    assert_eq!(take.cost.actual, None);
    assert_eq!(take.media, meta);
    assert_eq!(take.model, Some(spec.model.clone()));
    assert_eq!(take.fingerprint, Some(fingerprint));

    // The default handler attached it to the shot and made it active; the copy is on disk.
    let shot = &env.episode_on_disk().script.unwrap().shots[1];
    assert_eq!(shot.takes.keyframe, std::slice::from_ref(&take));
    assert_eq!(shot.active.keyframe, Some(take.id));
    assert_eq!(
        std::fs::read(env.episode_dir().join(take.file.as_str())).unwrap(),
        fake_png()
    );

    // Free: no call, no job, no ledger row, no money reserved, no "budget blocked".
    assert_eq!(env.fal.submit_calls(), 0);
    assert!(jobs_of(&env).is_empty());
    assert!(env.ledger().is_empty());
    assert!(
        !env.sink
            .events()
            .iter()
            .any(|event| matches!(event, EngineEvent::BudgetBlocked { .. }))
    );
}

// ------------------------------------------------------------------- fingerprint regression

/// Regression: the voice id travels in the URL path, not in the body. It must still be part of
/// the fingerprint, otherwise two characters saying the same line would share one cached take
/// and the second character would get the first one's voice.
#[tokio::test]
async fn two_voices_saying_the_same_line_do_not_share_a_fingerprint() {
    let env = JobEnv::new().await;
    let first = env.voice_spec(0, "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?");
    let mut second = first.clone();
    if let GenRequest::Voice(voice) = &mut second.request {
        voice.voice_id = "voice-2".to_owned();
    }
    let a = env.engine.job_fingerprint(&first).unwrap();
    let b = env.engine.job_fingerprint(&second).unwrap();
    assert_ne!(a, b, "a different voice must give a different fingerprint");
    assert_eq!(a, env.engine.job_fingerprint(&first).unwrap());
}

/// A service with several voice models (ElevenLabs today, the two engines of the local `voix`
/// service): the same voice and the same line asked of two models are two requests. A voice
/// bound to a model must never be served the take of another model from the cache.
#[tokio::test]
async fn the_same_line_and_voice_on_two_models_of_a_service_do_not_share_a_fingerprint() {
    let env = JobEnv::new().await;
    let first = env.voice_spec(0, "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?");
    let other = env
        .engine
        .catalog()
        .for_capability(Capability::Voice)
        .map(tc_catalog::ModelSpec::model_ref)
        .find(|model| model.provider == first.model.provider && *model != first.model)
        .expect("the catalog has several voice models for the provider");
    let mut second = first.clone();
    second.model = other;
    let a = env.engine.job_fingerprint(&first).unwrap();
    let b = env.engine.job_fingerprint(&second).unwrap();
    assert_ne!(a, b, "another model must give another fingerprint");
}
