//! T065 (US8, SC-009): a new model of a service that is already supported becomes usable by
//! editing only `<workspace>/catalog.override.json`, without touching the pipeline or the UI.
//! The engine loads the file at startup and again on demand ([`Engine::reload_catalog`]); an entry
//! that cannot be used is reported and ignored, the rest keeps working.
//!
//! Everything runs against a temporary workspace, the real fal adapter pointed at a wiremock
//! server and an in-memory keychain: nothing is paid (constitution IV). Written before the
//! implementation.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{Catalog, CatalogSource, EstimateInput, ModelSpec, Pricing, estimate};
use tc_domain::{
    Capability, ConnectionStatus, Episode, ModelRef, Series, ShotId, TakeKind, TakeOrigin,
    UsdMicros,
};
use tc_engine::{
    AppErrorKind, CATALOG_OVERRIDE_FILE, Engine, EngineConfig, JobSpec, JobTarget, JobTiming,
    RecordingSink,
};
use tc_providers::{GenRequest, LocalFile, VideoRequest};
use tc_secrets::MemoryStore;
use tc_store::db::JobState;
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::mock::{MockProvider, MockProviders};

use common::provider;

const PATIENCE: Duration = Duration::from_secs(30);
const NEW_VIDEO_MODEL: &str = "fal-ai/test-video";
const CLIP_PATH: &str = "/out/test-video.mp4";

/// A model that does not exist anywhere: priced per second and described like the embedded Kling
/// 4.0 (same parameter names, same place of the video in the result).
fn new_video_model() -> Value {
    json!({
        "provider": "fal",
        "modelId": NEW_VIDEO_MODEL,
        "capability": "Video",
        "displayName": "Test video (fictitious)",
        "pricing": {
            "kind": "PerSecond",
            "byResolution": {"720p": 100_000, "1080p": 200_000}
        },
        "limits": {
            "minDurationS": 3,
            "maxDurationS": 30,
            "durationStepS": 1,
            "resolutions": ["720p", "1080p"],
            "maxWaitS": 600
        },
        "defaults": {"resolution": "720p"},
        "paramMap": {
            "prompt": "prompt",
            "startImage": "start_image_url",
            "durationS": "duration:int",
            "resolution": "resolution",
            "aspectRatio": null,
            "audioOff": null
        },
        "outputPath": "video.url",
        "stripAudio": true
    })
}

/// An entry the catalog cannot use: a negative price.
fn broken_model() -> Value {
    json!({
        "provider": "fal",
        "modelId": "fal-ai/broken-video",
        "capability": "Video",
        "displayName": "Broken",
        "pricing": {"kind": "PerSecond", "usdMicrosPerSecond": -5}
    })
}

fn override_file(models: &[Value]) -> String {
    json!({
        "catalogVersion": 1,
        "updatedAt": "2026-11-26",
        "defaults": {},
        "models": models
    })
    .to_string()
}

fn fast_timing() -> JobTiming {
    JobTiming {
        poll_fast: Duration::from_millis(5),
        poll_slow: Duration::from_millis(10),
        fast_window: Duration::from_millis(40),
        backoff_base: Duration::from_millis(5),
        max_attempts: 4,
        download_retries: 3,
        max_wait_cap: None,
    }
}

/// A clip that starts like an MP4 (the engine checks the real type of what it downloads).
fn fake_mp4() -> Vec<u8> {
    let mut bytes = b"\0\0\0\x20ftypisom\0\0\0\0isomiso2".to_vec();
    bytes.extend_from_slice(&[9_u8; 64]);
    bytes
}

fn fake_png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[7_u8; 64]);
    bytes
}

struct Env {
    engine: Arc<Engine>,
    mocks: MockProviders,
    series: Series,
    episode: Episode,
    tmp: tempfile::TempDir,
}

impl Env {
    /// An engine whose fal service is **not** connected yet, over a workspace without override,
    /// with one series and an episode of one shot.
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mocks = MockProviders::start().await;
        mocks.mount_fal_pricing_ok().await;
        mocks.mount_fal_upload_ok().await;
        mocks.mount_media_file(CLIP_PATH, fake_mp4()).await;
        mocks
            .mount_fal_queue_success(
                NEW_VIDEO_MODEL,
                json!({"video": {"url": mocks.media_url(CLIP_PATH)}}),
            )
            .await;
        let engine = Engine::open(EngineConfig {
            workspace_dir: tmp.path().join("workspace"),
            secret_store: Arc::new(MemoryStore::new()),
            registry: mocks.registry(),
            event_sink: Arc::new(RecordingSink::new()),
            catalog_override: None,
        })
        .await
        .unwrap();
        engine.set_job_timing(fast_timing());

        let series = TestSeries::mr_lonely().series;
        let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
        let episode = TestEpisode::script_draft(&series, 1).episode;
        EpisodeRepo::new(engine.workspace())
            .create(&handle, &episode)
            .unwrap();
        Self {
            engine,
            mocks,
            series,
            episode,
            tmp,
        }
    }

    fn override_path(&self) -> std::path::PathBuf {
        self.engine.workspace_root().join(CATALOG_OVERRIDE_FILE)
    }

    fn write_override(&self, content: &str) {
        std::fs::write(self.override_path(), content).unwrap();
    }

    /// The user's key for fal is accepted by the (fake) service.
    async fn connect_fal(&self) {
        let info = self
            .engine
            .set_key(
                &provider("fal"),
                SecretString::from("fal-test-key-0123456789"),
            )
            .await
            .unwrap();
        assert_eq!(info.status, ConnectionStatus::Connected);
    }

    async fn listed_video_models(&self) -> Vec<ModelSpec> {
        self.engine.catalog_for(Capability::Video).await
    }

    async fn listed(&self, model_id: &str) -> Option<ModelSpec> {
        self.listed_video_models()
            .await
            .into_iter()
            .find(|model| model.model_id == model_id)
    }

    fn shot_id(&self) -> ShotId {
        self.episode.script.as_ref().unwrap().shots[0].id
    }

    /// A video of the first shot with the new model: 5 seconds at 720p.
    fn video_spec(&self, model_id: &str) -> JobSpec {
        let frame = self.tmp.path().join("frame.png");
        std::fs::write(&frame, fake_png()).unwrap();
        JobSpec {
            series_id: self.series.id,
            episode_id: self.episode.id,
            target: JobTarget::ShotTake {
                shot_id: self.shot_id(),
                kind: TakeKind::Video,
            },
            model: ModelRef::new(provider("fal"), model_id),
            request: GenRequest::Video(VideoRequest {
                start_image: LocalFile::from_path(frame).unwrap(),
                prompt: "Mr Lonely waves at the camera".to_owned(),
                duration_s: 5.0,
                resolution: Some("720p".to_owned()),
            }),
            estimate_input: EstimateInput::for_video(5.0, "720p"),
            prompt_override: None,
        }
    }

    fn model_of_catalog(&self, model_id: &str) -> Option<ModelSpec> {
        self.engine
            .catalog()
            .get(&ModelRef::new(provider("fal"), model_id))
            .cloned()
    }
}

fn embedded_only() -> Catalog {
    Catalog::load(Catalog::embedded(), None).0
}

async fn wait_for_state(
    env: &Env,
    id: tc_domain::JobId,
    state: JobState,
) -> tc_store::db::JobRecord {
    let started = Instant::now();
    loop {
        let job = env
            .engine
            .db()
            .get_job(id)
            .unwrap()
            .expect("the job exists");
        if job.state == state {
            return job;
        }
        assert!(
            !matches!(job.state, JobState::Failed | JobState::Cancelled),
            "the job ended as {job:#?}"
        );
        assert!(
            started.elapsed() < PATIENCE,
            "timed out waiting for {state}; the job is {job:#?}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// ------------------------------------------------------------------- the new model is listed

#[tokio::test]
async fn a_model_added_to_the_override_is_listed_with_its_price_once_the_service_is_connected() {
    let env = Env::new().await;
    assert!(
        env.listed(NEW_VIDEO_MODEL).await.is_none(),
        "not in the catalog yet"
    );

    // The file is written while the application runs; nothing changes until it is reloaded.
    env.write_override(&override_file(&[new_video_model()]));
    assert!(env.model_of_catalog(NEW_VIDEO_MODEL).is_none());

    let warnings = env.engine.reload_catalog();

    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(env.engine.catalog_warnings().is_empty());
    let in_catalog = env
        .model_of_catalog(NEW_VIDEO_MODEL)
        .expect("merged by the reload");
    assert_eq!(in_catalog.capability, Capability::Video);
    // fal is not connected: the model is known but not offered.
    assert!(env.listed(NEW_VIDEO_MODEL).await.is_none());

    env.connect_fal().await;

    let listed = env
        .listed(NEW_VIDEO_MODEL)
        .await
        .expect("offered once fal is connected");
    assert_eq!(listed.display_name, "Test video (fictitious)");
    assert!(
        matches!(&listed.pricing, Pricing::PerSecond { by_resolution, .. }
            if by_resolution.get("720p") == Some(&UsdMicros::new(100_000))),
        "{:?}",
        listed.pricing
    );
    // Its price is what the cost estimate uses (5 s at 720p).
    assert_eq!(
        estimate(&listed, &EstimateInput::for_video(5.0, "720p")),
        UsdMicros::new(500_000)
    );
    // The embedded models are still offered next to it.
    let ids: Vec<String> = env
        .listed_video_models()
        .await
        .into_iter()
        .map(|model| model.model_id)
        .collect();
    assert!(
        ids.iter().any(|id| id == "kling/v4/image-to-video"),
        "{ids:?}"
    );
    assert!(ids.iter().any(|id| id == NEW_VIDEO_MODEL), "{ids:?}");
}

#[tokio::test]
async fn the_override_can_make_the_new_model_the_default_of_its_step() {
    let env = Env::new().await;
    let file = json!({
        "catalogVersion": 1,
        "updatedAt": "2026-11-26",
        "defaults": {"Video": format!("fal/{NEW_VIDEO_MODEL}")},
        "models": [new_video_model()]
    });
    env.write_override(&file.to_string());

    let warnings = env.engine.reload_catalog();

    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        env.engine.default_model(Capability::Video),
        Some(ModelRef::new(provider("fal"), NEW_VIDEO_MODEL))
    );
}

#[tokio::test]
async fn a_model_of_the_override_is_known_at_startup_without_any_reload() {
    // The same file, present when the application starts.
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(
        workspace.join(CATALOG_OVERRIDE_FILE),
        override_file(&[new_video_model()]),
    )
    .unwrap();

    let engine = Engine::open(EngineConfig {
        workspace_dir: workspace,
        secret_store: Arc::new(MemoryStore::new()),
        registry: tc_providers::ProviderRegistry::new(),
        event_sink: Arc::new(RecordingSink::new()),
        catalog_override: None,
    })
    .await
    .unwrap();

    assert!(
        engine
            .catalog()
            .get(&ModelRef::new(provider("fal"), NEW_VIDEO_MODEL))
            .is_some()
    );
    assert!(engine.catalog_warnings().is_empty());
}

// --------------------------------------------------------------- the new model generates

#[tokio::test]
async fn a_video_generated_with_the_new_model_succeeds_through_the_queue() {
    let env = Env::new().await;
    let spec = env.video_spec(NEW_VIDEO_MODEL);

    // Before the reload the model does not exist for the engine: nothing can be queued.
    let refused = env.engine.enqueue(spec.clone()).await.unwrap_err();
    assert_eq!(refused.kind, AppErrorKind::Validation);
    assert_eq!(refused.i18n_key, "errors.modelUnknown");

    env.write_override(&override_file(&[new_video_model()]));
    assert!(env.engine.reload_catalog().is_empty());
    env.connect_fal().await;

    let outcome = env.engine.enqueue(spec.clone()).await.unwrap();
    assert_eq!(
        outcome.estimate,
        UsdMicros::new(500_000),
        "5 s x 100 000 per second"
    );
    let job_id = outcome.job_id.expect("a job, not a cache hit");
    env.engine.start_jobs().await.unwrap();
    let job = wait_for_state(&env, job_id, JobState::Succeeded).await;

    // The job ran against the endpoint named by the override.
    assert_eq!(job.provider.as_str(), "fal");
    assert_eq!(job.model, NEW_VIDEO_MODEL);
    assert_eq!(
        env.mocks
            .received_count(MockProvider::Fal, "POST", "^/fal-ai/test-video$")
            .await,
        1
    );
    // The parameters were named as the override's paramMap says (like Kling 4.0).
    let submitted = env
        .mocks
        .server(MockProvider::Fal)
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|request| {
            request.method.as_str() == "POST" && request.url.path() == "/fal-ai/test-video"
        })
        .expect("the submission");
    let body: Value = serde_json::from_slice(&submitted.body).unwrap();
    assert_eq!(body["prompt"], "Mr Lonely waves at the camera");
    assert_eq!(body["duration"], 5, "durationS:int");
    assert_eq!(body["resolution"], "720p");
    assert!(
        body["start_image_url"]
            .as_str()
            .is_some_and(|url| url.contains("/files/uploaded/")),
        "{body}"
    );
    assert!(
        body.get("aspect_ratio").is_none(),
        "aspectRatio is unsupported: null in the map"
    );

    // The result is a take of the shot, with its model, and the money is in the ledger.
    let episode = env
        .engine
        .load_episode(env.series.id, env.episode.id)
        .unwrap();
    let shot = episode.shot(env.shot_id()).unwrap();
    let take = shot
        .active_take(TakeKind::Video)
        .expect("the video is the active take");
    assert_eq!(
        take.model,
        Some(ModelRef::new(provider("fal"), NEW_VIDEO_MODEL))
    );
    assert_eq!(take.origin, TakeOrigin::Generated { job_id });
    assert_eq!(take.file.extension_lowercase().as_deref(), Some("mp4"));
    let (_, folder) = env
        .engine
        .locate_episode(env.series.id, env.episode.id)
        .unwrap();
    assert!(folder.dir.join(take.file.as_str()).is_file());
    let ledger = env.engine.db().entries_for_episode(env.episode.id).unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].model, NEW_VIDEO_MODEL);
    assert_eq!(ledger[0].capability, Capability::Video);
    assert_eq!(ledger[0].estimated, UsdMicros::new(500_000));
    let summary = env
        .engine
        .ledger_episode(env.series.id, env.episode.id)
        .await
        .unwrap();
    assert_eq!(summary.by_provider.len(), 1);
}

// ------------------------------------------------------------------------- bad entries

#[tokio::test]
async fn an_invalid_entry_is_reported_and_everything_else_keeps_working() {
    let env = Env::new().await;
    env.connect_fal().await;
    let embedded_models = embedded_only().models().len();
    env.write_override(&override_file(&[broken_model(), new_video_model()]));

    let warnings = env.engine.reload_catalog();

    // One warning, about the broken entry, from the override file.
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].source, CatalogSource::Override);
    assert!(
        warnings[0].to_string().contains("fal-ai/broken-video"),
        "{}",
        warnings[0]
    );
    assert_eq!(env.engine.catalog_warnings(), warnings.as_slice());
    // The broken model is not offered or known; the valid one next to it is; the embedded ones
    // are all there.
    assert!(env.model_of_catalog("fal-ai/broken-video").is_none());
    assert!(env.listed("fal-ai/broken-video").await.is_none());
    assert!(env.listed(NEW_VIDEO_MODEL).await.is_some());
    assert_eq!(env.engine.catalog().models().len(), embedded_models + 1);

    // And generating still works with the valid new model.
    let outcome = env
        .engine
        .enqueue(env.video_spec(NEW_VIDEO_MODEL))
        .await
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    wait_for_state(&env, outcome.job_id.unwrap(), JobState::Succeeded).await;
}

#[tokio::test]
async fn a_malformed_override_is_reported_and_the_embedded_catalog_stays_intact() {
    let env = Env::new().await;
    env.connect_fal().await;
    env.write_override(&override_file(&[new_video_model()]));
    assert!(env.engine.reload_catalog().is_empty());
    assert!(env.listed(NEW_VIDEO_MODEL).await.is_some());

    // The user saves a half-written file.
    env.write_override(r#"{"catalogVersion": 1, "models": [ {"provider": "fal""#);
    let warnings = env.engine.reload_catalog();

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].source, CatalogSource::Override);
    assert!(
        warnings[0].message.contains("not valid JSON"),
        "{}",
        warnings[0]
    );
    assert_eq!(env.engine.catalog_warnings(), warnings.as_slice());
    // The file as a whole is ignored: the catalog is the embedded one, exactly.
    assert_eq!(env.engine.catalog().models(), embedded_only().models());
    assert_eq!(env.engine.catalog().defaults(), embedded_only().defaults());
    assert!(env.listed(NEW_VIDEO_MODEL).await.is_none());
    assert!(env.listed("kling/v4/image-to-video").await.is_some());
}

#[tokio::test]
async fn fixing_the_override_and_reloading_clears_the_warnings() {
    let env = Env::new().await;
    env.write_override("not json at all");
    assert_eq!(env.engine.reload_catalog().len(), 1);
    assert_eq!(env.engine.catalog_warnings().len(), 1);

    env.write_override(&override_file(&[new_video_model()]));
    let warnings = env.engine.reload_catalog();

    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(env.engine.catalog_warnings().is_empty());
    assert!(env.model_of_catalog(NEW_VIDEO_MODEL).is_some());
}

#[tokio::test]
async fn removing_the_override_and_reloading_goes_back_to_the_embedded_catalog() {
    let env = Env::new().await;
    env.write_override(&override_file(&[new_video_model()]));
    assert!(env.engine.reload_catalog().is_empty());
    assert!(env.model_of_catalog(NEW_VIDEO_MODEL).is_some());

    std::fs::remove_file(env.override_path()).unwrap();
    let warnings = env.engine.reload_catalog();

    assert!(
        warnings.is_empty(),
        "a missing file is normal: {warnings:?}"
    );
    assert_eq!(env.engine.catalog().models(), embedded_only().models());
}

#[tokio::test]
async fn reloading_without_any_override_file_is_harmless() {
    let env = Env::new().await;
    assert!(!env.override_path().exists());

    let warnings = env.engine.reload_catalog();

    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(env.engine.catalog().models(), embedded_only().models());
}

#[tokio::test]
async fn reloading_a_file_that_did_not_change_keeps_the_same_catalog() {
    let env = Env::new().await;
    env.write_override(&override_file(&[new_video_model()]));
    env.engine.reload_catalog();
    let before: *const Catalog = env.engine.catalog();

    for _ in 0..3 {
        env.engine.reload_catalog();
    }

    assert!(
        std::ptr::eq(before, env.engine.catalog()),
        "a reload that finds nothing new does not build another catalog"
    );
}

// ------------------------------------------------------------------------ the swap is atomic

#[tokio::test]
async fn a_reload_never_shows_a_half_loaded_catalog_to_a_concurrent_reader() {
    let env = Env::new().await;
    let base = embedded_only().models().len();
    let with_override = override_file(&[new_video_model()]);
    let stop = Arc::new(AtomicBool::new(false));

    let readers: Vec<_> = (0..4)
        .map(|_| {
            let engine = env.engine.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut reads = 0_u32;
                while !stop.load(Ordering::Relaxed) {
                    let catalog = engine.catalog();
                    let count = catalog.models().len();
                    assert!(
                        count == base || count == base + 1,
                        "a catalog with {count} models is neither of the two files"
                    );
                    // The lookup agrees with the list of the same catalog.
                    let found = catalog
                        .get(&ModelRef::new(provider("fal"), NEW_VIDEO_MODEL))
                        .is_some();
                    assert_eq!(found, count == base + 1);
                    reads += 1;
                }
                reads
            })
        })
        .collect();

    for round in 0..40 {
        if round % 2 == 0 {
            env.write_override(&with_override);
        } else {
            std::fs::remove_file(env.override_path()).unwrap();
        }
        env.engine.reload_catalog();
        tokio::task::yield_now().await;
    }
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        assert!(reader.join().expect("a reader panicked") > 0);
    }
}
