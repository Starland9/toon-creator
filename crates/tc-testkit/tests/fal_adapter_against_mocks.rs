//! The real fal adapter driven against the testkit's fake fal (`MockProviders`): the mocks and
//! the adapter must agree on the wire format (upload without credentials, job URLs that keep two
//! endpoint segments and are used as sent, 202 then 200 polling, result read right away). No
//! real service is called (constitution IV).

use std::path::Path;
use std::sync::Mutex;

use secrecy::SecretString;
use serde_json::json;
use tc_catalog::{Catalog, ModelSpec};
use tc_domain::{ModelRef, ProviderId, Timestamp, now};
use tc_providers::{
    CallCtx, GenRequest, HttpClient, ImageRequest, LipSyncRequest, LocalFile, MediaPayload,
    MusicRequest, PollOutcome, ProviderAdapter, RemoteHandle, Submission, UploadCache,
    VideoRequest,
};
use tc_testkit::audit::test_keys;
use tc_testkit::fixtures::load_fixture;
use tc_testkit::mock::{MockProvider, MockProviders};

const IMAGE_ENDPOINT: &str = "fal-ai/nano-banana-pro/edit";
const KLING_ENDPOINT: &str = "kling/v4/image-to-video";
const LIPSYNC_ENDPOINT: &str = "fal-ai/kling-video/lipsync/audio-to-video";
const MUSIC_ENDPOINT: &str = "fal-ai/stable-audio-3/medium/text-to-audio";

/// Minimal in-memory upload cache.
#[derive(Default)]
struct Cache(Mutex<Vec<(String, String, Timestamp)>>);

impl UploadCache for Cache {
    fn get(&self, blake3: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|(hash, _, expires_at)| hash == blake3 && *expires_at > now())
            .map(|(_, url, _)| url.clone())
    }

    fn put(&self, blake3: &str, url: &str, expires_at: Timestamp) {
        self.0
            .lock()
            .unwrap()
            .push((blake3.to_owned(), url.to_owned(), expires_at));
    }
}

fn model(model_id: &str) -> ModelSpec {
    let (catalog, _warnings) = Catalog::load(Catalog::embedded(), None);
    catalog
        .get(&ModelRef::new(ProviderId::new("fal").unwrap(), model_id))
        .unwrap_or_else(|| panic!("fal/{model_id} is not in the embedded catalog"))
        .clone()
}

fn file(dir: &Path, name: &str, magic: &[u8], seed: u8) -> LocalFile {
    let mut bytes = magic.to_vec();
    bytes.extend_from_slice(&[seed; 32]);
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    LocalFile::from_path(path).unwrap()
}

fn png(dir: &Path, name: &str, seed: u8) -> LocalFile {
    file(dir, name, b"\x89PNG\r\n\x1a\n", seed)
}

struct Session {
    key: SecretString,
    http: HttpClient,
    cache: Cache,
}

impl Session {
    fn new() -> Self {
        Self {
            key: SecretString::from(test_keys().fal),
            http: HttpClient::new().unwrap(),
            cache: Cache::default(),
        }
    }

    fn ctx(&self) -> CallCtx<'_> {
        CallCtx {
            key: &self.key,
            http: &self.http,
            uploads: &self.cache,
        }
    }
}

fn queued(submission: Submission) -> RemoteHandle {
    match submission {
        Submission::Queued(handle) => handle,
        other => panic!("expected a queued job, got {other:?}"),
    }
}

/// Polls the mock queue: the first answer is 202 `IN_QUEUE`, the next one completes the job.
async fn poll_twice(
    adapter: &impl ProviderAdapter,
    session: &Session,
    model: &ModelSpec,
    handle: &RemoteHandle,
) -> PollOutcome {
    let first = adapter.poll(&session.ctx(), model, handle).await.unwrap();
    assert_eq!(
        first,
        PollOutcome::Pending {
            queue_position: Some(0)
        }
    );
    adapter.poll(&session.ctx(), model, handle).await.unwrap()
}

#[tokio::test]
async fn an_image_goes_from_submission_to_result_through_the_mocks() {
    let mocks = MockProviders::start().await;
    mocks.mount_fal_upload_ok().await;
    let result = load_fixture("fal", "result_image_ok.json");
    mocks
        .mount_fal_queue_success(IMAGE_ENDPOINT, result.clone())
        .await;
    let adapter = mocks.adapters().fal;
    let session = Session::new();
    let dir = tempfile::tempdir().unwrap();
    let rabbit = png(dir.path(), "rabbit.png", 1);
    let model = model(IMAGE_ENDPOINT);

    let submission = adapter
        .submit(
            &session.ctx(),
            &model,
            &GenRequest::Image(ImageRequest {
                prompt: "A rabbit in a kitchen".to_owned(),
                references: vec![rabbit],
                aspect_ratio: "9:16".to_owned(),
                seed: None,
            }),
        )
        .await
        .unwrap();

    let handle = queued(submission);
    let base = mocks.base_url(MockProvider::Fal);
    assert!(
        handle.status_url.starts_with(&base),
        "{}",
        handle.status_url
    );
    let outcome = poll_twice(&adapter, &session, &model, &handle).await;
    let PollOutcome::Completed(output) = outcome else {
        panic!("expected a completed job, got {outcome:?}");
    };
    assert_eq!(
        output.media,
        vec![MediaPayload::Url(
            "https://v3b.fal.media/files/b/0a8e5f1c/Qm7vT2c4Lw-out.png".to_owned()
        )]
    );
    assert_eq!(output.raw_usage, Some(result));
    // One upload (the mock refuses a PUT that carries credentials), one submission.
    assert_eq!(
        mocks
            .received_count(MockProvider::Fal, "POST", "^/storage/upload/initiate$")
            .await,
        1
    );
    assert_eq!(
        mocks
            .received_count(MockProvider::Fal, "PUT", "^/storage/upload-target/")
            .await,
        1
    );
    assert_eq!(
        mocks
            .received_count(MockProvider::Fal, "POST", "^/fal-ai/nano-banana-pro/edit$")
            .await,
        1
    );
}

#[tokio::test]
async fn a_video_reuses_the_cached_first_frame_and_keeps_the_job_urls() {
    let mocks = MockProviders::start().await;
    mocks.mount_fal_upload_ok().await;
    mocks
        .mount_fal_queue_success(KLING_ENDPOINT, load_fixture("fal", "result_video_ok.json"))
        .await;
    let adapter = mocks.adapters().fal;
    let session = Session::new();
    let dir = tempfile::tempdir().unwrap();
    let frame = png(dir.path(), "frame.png", 1);
    let model = model(KLING_ENDPOINT);
    let request = GenRequest::Video(VideoRequest {
        start_image: frame,
        prompt: "He waves".to_owned(),
        duration_s: 4.5,
        resolution: None,
    });

    let first = queued(
        adapter
            .submit(&session.ctx(), &model, &request)
            .await
            .unwrap(),
    );
    let second = queued(
        adapter
            .submit(&session.ctx(), &model, &request)
            .await
            .unwrap(),
    );

    assert_ne!(first.request_id, second.request_id);
    // `kling/v4/image-to-video` has three segments; the mock's job URLs keep two, like fal's.
    assert!(
        first.status_url.contains("/kling/v4/requests/"),
        "{}",
        first.status_url
    );
    assert_eq!(
        mocks
            .received_count(MockProvider::Fal, "POST", "^/storage/upload/initiate$")
            .await,
        1,
        "the second submission uses the cached upload"
    );
    let outcome = poll_twice(&adapter, &session, &model, &second).await;
    let PollOutcome::Completed(output) = outcome else {
        panic!("expected a completed job, got {outcome:?}");
    };
    assert_eq!(output.media.len(), 1);
    assert!(output.strip_audio, "Kling's track is dropped at editing");
}

#[tokio::test]
async fn a_lipsync_job_of_a_four_segment_endpoint_is_polled_at_its_own_urls() {
    let mocks = MockProviders::start().await;
    mocks.mount_fal_upload_ok().await;
    mocks
        .mount_fal_queue_success(
            LIPSYNC_ENDPOINT,
            load_fixture("fal", "result_lipsync_ok.json"),
        )
        .await;
    let adapter = mocks.adapters().fal;
    let session = Session::new();
    let dir = tempfile::tempdir().unwrap();
    let clip = file(dir.path(), "shot.mp4", b"\0\0\0\x20ftypisom\0\0\0\0", 1);
    let voice = file(dir.path(), "line.mp3", b"ID3\x04\0\0\0\0\0\0", 2);
    let model = model(LIPSYNC_ENDPOINT);

    let handle = queued(
        adapter
            .submit(
                &session.ctx(),
                &model,
                &GenRequest::LipSync(LipSyncRequest {
                    video: clip,
                    audio: voice,
                }),
            )
            .await
            .unwrap(),
    );

    assert!(
        handle
            .response_url
            .contains("/fal-ai/kling-video/requests/"),
        "{}",
        handle.response_url
    );
    let outcome = poll_twice(&adapter, &session, &model, &handle).await;
    let PollOutcome::Completed(output) = outcome else {
        panic!("expected a completed job, got {outcome:?}");
    };
    assert_eq!(
        output.media,
        vec![MediaPayload::Url(
            "https://v3.fal.media/files/panda/Rt9yU3bNk6-lipsync.mp4".to_owned()
        )]
    );
    assert_eq!(
        mocks
            .received_count(MockProvider::Fal, "POST", "^/storage/upload/initiate$")
            .await,
        2
    );
}

#[tokio::test]
async fn music_and_cancellation_work_against_the_mock_queue() {
    let mocks = MockProviders::start().await;
    mocks
        .mount_fal_queue_success(MUSIC_ENDPOINT, load_fixture("fal", "result_audio_ok.json"))
        .await;
    let adapter = mocks.adapters().fal;
    let session = Session::new();
    let model = model(MUSIC_ENDPOINT);
    let request = GenRequest::Music(MusicRequest {
        prompt: "Bouncy strings".to_owned(),
        duration_s: 20.0,
        instrumental: true,
    });

    let cancelled = queued(
        adapter
            .submit(&session.ctx(), &model, &request)
            .await
            .unwrap(),
    );
    adapter.cancel(&session.ctx(), &cancelled).await.unwrap();
    let handle = queued(
        adapter
            .submit(&session.ctx(), &model, &request)
            .await
            .unwrap(),
    );
    let outcome = poll_twice(&adapter, &session, &model, &handle).await;

    let PollOutcome::Completed(output) = outcome else {
        panic!("expected a completed job, got {outcome:?}");
    };
    assert_eq!(
        output.media,
        vec![MediaPayload::Url(
            "https://v3.fal.media/files/zebra/Jc2wE8vFg5-out.wav".to_owned()
        )]
    );
    assert_eq!(
        mocks
            .received_count(MockProvider::Fal, "PUT", "/cancel$")
            .await,
        1
    );
    let body = mocks
        .server(MockProvider::Fal)
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|request| request.url.path() == format!("/{MUSIC_ENDPOINT}"))
        .unwrap()
        .body_json::<serde_json::Value>()
        .unwrap();
    assert_eq!(body, json!({"prompt": "Bouncy strings", "duration": 20}));
}

#[tokio::test]
async fn an_empty_key_is_refused_before_anything_is_sent() {
    let mocks = MockProviders::start().await;
    mocks
        .mount_fal_queue_success(MUSIC_ENDPOINT, load_fixture("fal", "result_audio_ok.json"))
        .await;
    let adapter = mocks.adapters().fal;
    let session = Session {
        // An empty key never reaches the network.
        key: SecretString::from("  "),
        ..Session::new()
    };

    let err = adapter
        .submit(
            &session.ctx(),
            &model(MUSIC_ENDPOINT),
            &GenRequest::Music(MusicRequest {
                prompt: "x".to_owned(),
                duration_s: 5.0,
                instrumental: false,
            }),
        )
        .await
        .unwrap_err();

    assert_eq!(err.kind, tc_providers::ProviderErrorKind::InvalidKey);
    assert_eq!(
        mocks.received_count(MockProvider::Fal, "POST", "^/").await,
        0
    );
}
