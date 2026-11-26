//! T051: the video step (US5). Validating the storyboard launches a video for every shot, then
//! the lip-sync of every shot with a line spoken on screen, and the episode reaches `Assembly` by
//! itself; the cap stops the launch without losing what was launched; a restart in the middle of
//! the polling never pays twice (SC-005); one shot is regenerated alone (SC-007). Everything runs
//! against a temporary workspace, wiremock fal servers (the real adapter) and an in-memory
//! keychain: nothing is paid (constitution IV). Written before the implementation.
//!
//! The scenarios of US5 are named in the tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{EstimateInput, ModelSpec, estimate};
use tc_domain::{
    Capability, Episode, EpisodeId, EpisodeStage, ModelRef, ProviderId, Series, SeriesId, Shot,
    ShotId, TakeKind, TakeOrigin, UsdMicros,
};
use tc_engine::pipeline::{StageHook, StageHookHandler, register_pipeline_handlers};
use tc_engine::{
    AppError, AppErrorKind, Engine, EngineConfig, EngineEvent, JobTiming, RecordingSink,
};
use tc_providers::LocalFile;
use tc_providers::params::effective_duration_s;
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::db::{JobFilter, JobRecord, JobState, LedgerEntry};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::media::{ffmpeg_available, make_video};
use tc_testkit::mock::{MockProvider, MockProviders, received_count};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, Request, ResponseTemplate};

const PATIENCE: Duration = Duration::from_secs(60);
const TEST_KEY: &str = "sk-test-pipeline-video-0123456789";
const VIDEO_ENDPOINT: &str = "kling/v4/image-to-video";
const LIPSYNC_ENDPOINT: &str = "fal-ai/kling-video/lipsync/audio-to-video";
const OTHER_LIPSYNC_ENDPOINT: &str = "fal-ai/latentsync";
/// The pending states of a job (the ones that hold money).
const PENDING: [JobState; 6] = [
    JobState::Queued,
    JobState::Submitting,
    JobState::Submitted,
    JobState::Running,
    JobState::Downloading,
    JobState::NeedsAttention,
];

// ------------------------------------------------------------------------------------ helpers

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

async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn open_engine(
    workspace: PathBuf,
    secrets: &Arc<MemoryStore>,
    sink: &Arc<RecordingSink>,
    mocks: &MockProviders,
) -> Arc<Engine> {
    let engine = Engine::open(EngineConfig {
        workspace_dir: workspace,
        secret_store: secrets.clone(),
        registry: mocks.registry(),
        event_sink: sink.clone(),
        catalog_override: None,
    })
    .await
    .unwrap();
    engine.set_job_timing(fast_timing());
    register_pipeline_handlers(&engine);
    engine
}

/// An engine over a temporary workspace with Mr Lonely's series, the real fal adapter pointed at
/// a wiremock server (uploads, the video queue, the lip-sync queues and the files they point
/// at) and the pipeline handlers registered. The queue is running.
struct Env {
    engine: Arc<Engine>,
    sink: Arc<RecordingSink>,
    secrets: Arc<MemoryStore>,
    mocks: MockProviders,
    series: Series,
    /// Where the test media are made.
    media: PathBuf,
    titles: AtomicUsize,
    /// While set, the clip the provider serves is another one (a regenerated shot).
    other_clip: Arc<AtomicBool>,
    tmp: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        assert!(
            ffmpeg_available(),
            "these tests make real media: ffmpeg and ffprobe must be installed"
        );
        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::new());
        for service in ["elevenlabs", "fal"] {
            secrets
                .set(service, SecretString::from(TEST_KEY))
                .await
                .unwrap();
        }
        let sink = Arc::new(RecordingSink::new());
        let mocks = MockProviders::start().await;
        let workspace = tmp.path().join("workspace");
        let engine = open_engine(workspace, &secrets, &sink, &mocks).await;

        let sample = TestSeries::mr_lonely();
        let series = sample.series.clone();
        let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
        for asset in &sample.assets {
            let asset_path = asset.path.as_str();
            if ["characters/", "sets/", "style/"]
                .iter()
                .any(|prefix| asset_path.starts_with(prefix))
            {
                asset.write_into(&handle.dir).unwrap();
            }
        }

        let media = tmp.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        mocks.mount_fal_upload_ok().await;
        let read = |path: PathBuf| std::fs::read(path).unwrap();
        let clip = read(make_video(&media, "clip", 3.0, 360, 640, false));
        let other = read(make_video(&media, "other-clip", 4.0, 360, 640, false));
        let synced = read(make_video(&media, "synced", 3.0, 360, 640, true));
        mocks.mount_media_file("/out/clip.mp4", clip).await;
        mocks.mount_media_file("/out/synced.mp4", synced).await;
        let other_clip = Arc::new(AtomicBool::new(false));
        Mock::given(method("GET"))
            .and(path("/out/clip.mp4"))
            .and({
                let other_clip = other_clip.clone();
                move |_: &Request| other_clip.load(Ordering::SeqCst)
            })
            .respond_with(ResponseTemplate::new(200).set_body_raw(other, "video/mp4"))
            .with_priority(1)
            .mount(mocks.server(MockProvider::Fal))
            .await;
        let clip_result = json!({"video": {"url": mocks.media_url("/out/clip.mp4")}});
        let synced_result = json!({"video": {"url": mocks.media_url("/out/synced.mp4")}});
        mocks
            .mount_fal_queue_success(VIDEO_ENDPOINT, clip_result)
            .await;
        for endpoint in [LIPSYNC_ENDPOINT, OTHER_LIPSYNC_ENDPOINT] {
            mocks
                .mount_fal_queue_success(endpoint, synced_result.clone())
                .await;
        }

        engine.start_jobs().await.unwrap();
        Self {
            engine,
            sink,
            secrets,
            mocks,
            series,
            media,
            titles: AtomicUsize::new(0),
            other_clip,
            tmp,
        }
    }

    /// "Restarts the application": stops the queue, closes the engine and opens a new one on the
    /// same workspace (the queue is **not** started). The database, the files and the fake
    /// servers (with their counters) are the same.
    async fn restart(self) -> Self {
        let Self {
            engine,
            secrets,
            mocks,
            series,
            media,
            titles,
            other_clip,
            tmp,
            ..
        } = self;
        let workspace = engine.workspace_root().to_owned();
        engine.stop_jobs().await;
        drop(engine);
        let sink = Arc::new(RecordingSink::new());
        let engine = open_engine(workspace, &secrets, &sink, &mocks).await;
        Self {
            engine,
            sink,
            secrets,
            mocks,
            series,
            media,
            titles,
            other_clip,
            tmp,
        }
    }

    fn repo(&self) -> EpisodeRepo<'_> {
        EpisodeRepo::new(self.engine.workspace())
    }

    /// A stored episode with a complete storyboard (stage `ScriptValidated`, every shot has its
    /// key image and its voice) of `n_shots` shots: shots 0 and 1 and 3 have a line spoken on
    /// screen, shot 2 is silent. `edit` changes the episode before it is stored.
    fn storyboard(&self, n_shots: usize, edit: impl FnOnce(&mut Episode)) -> Episode {
        let TestEpisode {
            mut episode,
            assets,
        } = TestEpisode::storyboard_ready(&self.series, n_shots);
        edit(&mut episode);
        let n = self.titles.fetch_add(1, Ordering::SeqCst);
        episode.title = format!("Épisode vidéo {n}");
        let handle = SeriesRepo::new(self.engine.workspace())
            .find(self.series.id)
            .unwrap();
        let stored = self.repo().create(&handle, &episode).unwrap();
        for asset in &assets {
            asset.write_into(&stored.dir).unwrap();
        }
        episode
    }

    fn load(&self, id: EpisodeId) -> Episode {
        self.engine.load_episode(self.series.id, id).unwrap()
    }

    fn jobs_of(&self, id: EpisodeId) -> Vec<JobRecord> {
        self.engine.db().list_jobs(&JobFilter::episode(id)).unwrap()
    }

    /// The jobs of `capability` of one shot, oldest first.
    fn jobs_for(&self, id: EpisodeId, shot: ShotId, capability: Capability) -> Vec<JobRecord> {
        self.jobs_of(id)
            .into_iter()
            .filter(|job| job.shot_id == Some(shot) && job.capability == capability)
            .collect()
    }

    fn pending(&self, id: EpisodeId) -> usize {
        self.engine
            .db()
            .list_jobs(&JobFilter::episode(id).in_states(&PENDING))
            .unwrap()
            .len()
    }

    fn ledger(&self, id: EpisodeId) -> Vec<LedgerEntry> {
        self.engine.db().entries_for_episode(id).unwrap()
    }

    fn ledger_count(&self, id: EpisodeId, capability: Capability) -> usize {
        self.ledger(id)
            .iter()
            .filter(|entry| entry.capability == capability)
            .count()
    }

    fn ledger_estimates(&self, id: EpisodeId, capabilities: &[Capability]) -> UsdMicros {
        self.ledger(id)
            .iter()
            .filter(|entry| capabilities.contains(&entry.capability))
            .map(|entry| entry.estimated)
            .fold(UsdMicros::ZERO, UsdMicros::saturating_add)
    }

    /// Waits until the episode has reached `stage` and no job of it is pending.
    async fn wait_for_stage(&self, id: EpisodeId, stage: EpisodeStage) -> Episode {
        eventually(&format!("stage {stage:?}"), || {
            let episode = self.load(id);
            (episode.stage == stage && self.pending(id) == 0).then_some(episode)
        })
        .await
    }

    /// Waits until no job of the episode is pending.
    async fn wait_for_idle(&self, id: EpisodeId) {
        eventually("an idle queue", || (self.pending(id) == 0).then_some(())).await;
    }

    async fn submits(&self, endpoint: &str) -> usize {
        received_count(
            self.mocks.server(MockProvider::Fal),
            "POST",
            &format!("^/{endpoint}$"),
        )
        .await
    }

    /// How many video jobs of any episode have been sent to the provider (their handle is saved).
    fn video_submits_now(&self) -> usize {
        self.engine
            .db()
            .list_jobs(&JobFilter::default())
            .unwrap()
            .into_iter()
            .filter(|job| job.capability == Capability::Video && job.remote_json.is_some())
            .count()
    }

    async fn video_submits(&self) -> usize {
        self.submits(VIDEO_ENDPOINT).await
    }

    async fn lipsync_submits(&self) -> usize {
        self.submits(LIPSYNC_ENDPOINT).await
    }

    /// The bodies of the requests fal received on `/{endpoint}`.
    async fn bodies(&self, endpoint: &str) -> Vec<Value> {
        let wanted = format!("/{endpoint}");
        self.mocks
            .server(MockProvider::Fal)
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method.as_str() == "POST" && request.url.path() == wanted)
            .map(|request| serde_json::from_slice(&request.body).unwrap_or(Value::Null))
            .collect()
    }

    fn model(&self, capability: Capability) -> ModelSpec {
        let model = self.engine.default_model(capability).unwrap();
        self.engine.catalog().get(&model).unwrap().clone()
    }

    /// What the video of `shot` costs, computed from the catalog.
    fn video_cost(&self, shot: &Shot) -> UsdMicros {
        let spec = self.model(Capability::Video);
        let clip = effective_duration_s(&spec, f64::from(shot.planned_duration_s));
        estimate(&spec, &EstimateInput::for_seconds(clip))
    }

    /// What the lip-sync of `shot` costs with `spec`, computed from the catalog.
    fn lipsync_cost(&self, shot: &Shot, spec: &ModelSpec) -> UsdMicros {
        let video = self.model(Capability::Video);
        let clip = effective_duration_s(&video, f64::from(shot.planned_duration_s));
        estimate(
            spec,
            &EstimateInput::for_seconds(effective_duration_s(spec, clip)),
        )
    }

    /// Confirms what the video step costs and validates the storyboard.
    async fn validate(&self, id: EpisodeId) -> tc_engine::pipeline::StoryboardValidation {
        let cost = self
            .engine
            .storyboard_estimate(self.series.id, id)
            .await
            .unwrap();
        self.engine
            .storyboard_validate(self.series.id, id, cost)
            .await
            .unwrap()
    }

    /// Validates the storyboard and waits for the whole video step: every shot has its final
    /// video, the episode is in `Assembly`.
    async fn assembled(&self, n_shots: usize) -> Episode {
        let episode = self.storyboard(n_shots, |_| {});
        let validation = self.validate(episode.id).await;
        assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);
        self.wait_for_stage(episode.id, EpisodeStage::Assembly)
            .await
    }

    fn blocked_events(&self) -> Vec<(EpisodeId, UsdMicros)> {
        self.sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                EngineEvent::BudgetBlocked {
                    episode_id, cap, ..
                } => Some((episode_id, cap)),
                _ => None,
            })
            .collect()
    }

    /// The name under which fal's storage knows the file of the take of `kind` in use of `shot`
    /// (the adapter sends a neutral name made of the start of the content digest).
    fn sent_name(&self, episode: EpisodeId, shot: &Shot, kind: TakeKind) -> String {
        let take = shot
            .active_take(kind)
            .unwrap_or_else(|| panic!("no active {kind:?} take"));
        let (_, handle) = self.engine.locate_episode(self.series.id, episode).unwrap();
        let file = LocalFile::from_path(handle.dir.join(take.file.as_path())).unwrap();
        let extension = take.file.as_path().extension().unwrap().to_string_lossy();
        format!("{}.{extension}", &file.blake3[..16])
    }

    /// A clip of the user's own, different from what the provider serves.
    fn own_clip(&self, name: &str) -> PathBuf {
        make_video(&self.media, name, 2.0, 360, 640, true)
    }
}

fn shot_of(episode: &Episode, index: usize) -> &Shot {
    &episode.shots()[index]
}

/// The generation went through the provider: the shot has an active take of `kind`.
fn has_active(shot: &Shot, kind: TakeKind) -> bool {
    shot.active_take(kind).is_some() && !shot.stale.get(kind)
}

// ----------------------------------------------- US5 scenarios 1 and 2, FR-014, FR-017, FR-018

#[tokio::test]
async fn validating_the_storyboard_animates_every_shot_then_syncs_the_lips_and_assembles() {
    let env = Env::new().await;
    // Shot 1 is spoken off screen: it needs no lip-sync (FR-018). Shot 2 is silent.
    let episode = env.storyboard(4, |episode| {
        let shots = &mut episode.script.as_mut().unwrap().shots;
        shots[1].line.as_mut().unwrap().off_screen = true;
    });
    // Before the validation nothing is generated (FR-014).
    assert!(env.jobs_of(episode.id).is_empty());
    assert_eq!(env.video_submits().await, 0);

    let confirmed = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, confirmed)
        .await
        .unwrap();
    assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);

    let done = env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
    assert!(done.all_final_videos_ready());
    assert_eq!(done.stage, EpisodeStage::Assembly);

    // One clip per shot, one lip-sync per shot with a line on screen (shots 0 and 3), nothing
    // for the off-screen line and the silent shot.
    assert_eq!(env.video_submits().await, 4);
    assert_eq!(env.lipsync_submits().await, 2);
    for (index, lip_synced) in [(0, true), (1, false), (2, false), (3, true)] {
        let shot = shot_of(&done, index);
        assert!(has_active(shot, TakeKind::Video), "shot {index}: video");
        assert_eq!(shot.takes_of(TakeKind::Video).len(), 1, "shot {index}");
        assert_eq!(
            has_active(shot, TakeKind::LipSync),
            lip_synced,
            "shot {index}: lip-sync"
        );
        assert_eq!(
            shot.takes_of(TakeKind::LipSync).len(),
            usize::from(lip_synced),
            "shot {index}"
        );
        assert!(shot.final_video_ready(), "shot {index}");
        let video_jobs = env.jobs_for(episode.id, shot.id, Capability::Video);
        let lipsync_jobs = env.jobs_for(episode.id, shot.id, Capability::LipSync);
        assert_eq!(video_jobs.len(), 1, "shot {index}");
        assert_eq!(video_jobs[0].state, JobState::Succeeded, "shot {index}");
        assert_eq!(lipsync_jobs.len(), usize::from(lip_synced), "shot {index}");
        if let Some(job) = lipsync_jobs.first() {
            assert_eq!(job.state, JobState::Succeeded);
            // The lip-sync waited for its video: it was queued after the clip was asked for.
            assert!(job.created_at >= video_jobs[0].created_at);
        }
        assert!(
            matches!(
                shot.active_take(TakeKind::Video).unwrap().origin,
                TakeOrigin::Generated { .. }
            ),
            "shot {index}"
        );
    }

    // What fal was asked: the key image of the shot, the motion prompt, the duration of the shot
    // as a whole number of seconds, the model's resolution.
    let requests = env.bodies(VIDEO_ENDPOINT).await;
    assert_eq!(requests.len(), 4);
    for shot in done.shots() {
        let key_image = env.sent_name(episode.id, shot, TakeKind::Keyframe);
        let request = requests
            .iter()
            .find(|body| {
                body["start_image_url"]
                    .as_str()
                    .is_some_and(|url| url.ends_with(&key_image))
            })
            .unwrap_or_else(|| panic!("no clip was asked from {key_image}: {requests:?}"));
        let prompt = request["prompt"].as_str().unwrap();
        assert!(prompt.contains(&shot.visual_description), "{prompt}");
        assert_eq!(request["resolution"], "720p");
        let seconds = request["duration"].as_i64().expect("a whole number");
        assert!(
            (3..=30).contains(&seconds) && seconds as f32 >= shot.planned_duration_s - 1e-3,
            "{seconds} s for a shot of {} s",
            shot.planned_duration_s
        );
    }
    // The lip-sync was given the clip that was made and the voice of the line.
    let lipsyncs = env.bodies(LIPSYNC_ENDPOINT).await;
    assert_eq!(lipsyncs.len(), 2);
    for index in [0, 3] {
        let shot = shot_of(&done, index);
        let (clip, voice) = (
            env.sent_name(episode.id, shot, TakeKind::Video),
            env.sent_name(episode.id, shot, TakeKind::Voice),
        );
        assert!(
            lipsyncs.iter().any(|body| {
                body["video_url"]
                    .as_str()
                    .is_some_and(|u| u.ends_with(&clip))
                    && body["audio_url"]
                        .as_str()
                        .is_some_and(|u| u.ends_with(&voice))
            }),
            "no lip-sync of {clip} with {voice}: {lipsyncs:?}"
        );
    }

    // What the user confirmed is what was reserved and spent: one amount (the consistency of the
    // estimate and of the jobs).
    assert_eq!(
        env.ledger_estimates(episode.id, &[Capability::Video, Capability::LipSync]),
        confirmed
    );
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 4);
    assert_eq!(env.ledger_count(episode.id, Capability::LipSync), 2);
    assert!(
        env.sink
            .events()
            .iter()
            .any(|event| matches!(event, EngineEvent::EpisodeUpdated { episode_id, .. } if *episode_id == episode.id))
    );
}

#[tokio::test]
async fn the_user_can_start_the_video_step_by_hand_and_it_asks_only_for_what_is_missing() {
    let env = Env::new().await;
    env.engine.clear_stage_hook(StageHook::StoryboardValidated);
    let episode = env.storyboard(4, |_| {});
    let validation = env.validate(episode.id).await;
    assert!(validation.next_step.is_ok());
    assert_eq!(validation.episode.stage, EpisodeStage::StoryboardValidated);
    assert!(
        env.jobs_of(episode.id).is_empty(),
        "no hook, no automatic launch"
    );

    let launched = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(launched.len(), 4, "a clip per shot: {launched:?}");
    env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;

    // Everything is there: another call asks for nothing (and nothing is billed).
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);
    let again = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(env.video_submits().await, videos);
    assert_eq!(env.lipsync_submits().await, lipsyncs);
}

#[tokio::test]
async fn the_video_step_is_not_available_before_the_storyboard_is_validated() {
    let env = Env::new().await;
    let episode = env.storyboard(3, |_| {});
    let shot = shot_of(&episode, 0).id;
    for result in [
        env.engine
            .video_generate(env.series.id, episode.id)
            .await
            .map(drop),
        env.engine
            .element_regenerate(env.series.id, episode.id, shot, TakeKind::Video, None, None)
            .await
            .map(drop),
        env.engine
            .element_regenerate(
                env.series.id,
                episode.id,
                shot,
                TakeKind::LipSync,
                None,
                None,
            )
            .await
            .map(drop),
    ] {
        assert_eq!(result.unwrap_err().kind, AppErrorKind::StageLocked);
    }
    assert!(env.jobs_of(episode.id).is_empty());
    assert_eq!(env.video_submits().await, 0);
}

// ------------------------------------------------ US5 scenario 4, SC-003: the cap of the episode

#[tokio::test]
async fn a_cap_below_the_first_clip_creates_no_video_job_and_says_so() {
    let env = Env::new().await;
    let episode = env.storyboard(4, |episode| episode.budget_cap = UsdMicros::new(500_000));
    // The user confirmed the cost of the step; the cap, however, is 0.50 dollar.
    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::from_dollars(100))
        .await
        .unwrap();
    // The validation stands; the video step says it was blocked.
    assert_eq!(validation.episode.stage, EpisodeStage::StoryboardValidated);
    let error = validation.next_step.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
    assert!(env.jobs_of(episode.id).is_empty(), "no video job");
    assert_eq!(env.video_submits().await, 0);
    let blocked = env.blocked_events();
    assert!(!blocked.is_empty(), "budget://blocked was emitted");
    assert!(
        blocked
            .iter()
            .all(|(id, cap)| *id == episode.id && *cap == UsdMicros::new(500_000))
    );
    assert_eq!(
        env.load(episode.id).stage,
        EpisodeStage::StoryboardValidated
    );

    // Raising the cap is the explicit decision that unblocks it: the same call goes on.
    env.engine
        .raise_budget(env.series.id, episode.id, UsdMicros::from_dollars(25))
        .await
        .unwrap();
    let launched = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(launched.len(), 4);
    env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
}

#[tokio::test]
async fn a_cap_reached_in_the_middle_lets_the_launched_shots_finish_and_launches_no_new_one() {
    let env = Env::new().await;
    let episode = env.storyboard(4, |_| {});
    // The cap lets two clips through (and nothing more: not even a lip-sync).
    let cap = env
        .video_cost(shot_of(&episode, 0))
        .saturating_add(env.video_cost(shot_of(&episode, 1)))
        .saturating_add(UsdMicros::new(1));
    env.engine
        .raise_budget(env.series.id, episode.id, cap)
        .await
        .unwrap();

    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::from_dollars(100))
        .await
        .unwrap();
    let error = validation.next_step.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
    // The two shots that were launched are named: they run, no third clip was asked.
    assert_eq!(error.params["launched"].as_array().unwrap().len(), 2);
    assert!(!env.blocked_events().is_empty());
    env.wait_for_idle(episode.id).await;
    assert_eq!(
        env.video_submits().await,
        2,
        "no new clip once the cap is reached"
    );
    let stopped = env.load(episode.id);
    for index in [0, 1] {
        assert!(has_active(shot_of(&stopped, index), TakeKind::Video));
    }
    for index in [2, 3] {
        assert!(!has_active(shot_of(&stopped, index), TakeKind::Video));
    }
    // Their lip-syncs did not fit under the cap either: nothing is lost, nothing goes on.
    assert_eq!(env.lipsync_submits().await, 0);
    assert_eq!(stopped.stage, EpisodeStage::StoryboardValidated);

    // The user raises the cap: only what is missing is launched, the clips paid for are kept.
    env.engine
        .raise_budget(env.series.id, episode.id, UsdMicros::from_dollars(25))
        .await
        .unwrap();
    let launched = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    // Two clips, and the lip-syncs of the two shots whose clip was already there.
    assert_eq!(launched.len(), 4, "{launched:?}");
    let done = env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
    assert!(done.all_final_videos_ready());
    assert_eq!(
        env.video_submits().await,
        4,
        "the first two clips were not asked again"
    );
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 4);
    assert_eq!(env.ledger_count(episode.id, Capability::LipSync), 3);
}

// ------------------------------------------------- US5 scenario 3, SC-005: the restart

#[tokio::test]
async fn a_restart_while_the_provider_is_working_resumes_the_polling_and_never_submits_again() {
    let env = Env::new().await;
    let episode = env.storyboard(4, |_| {});
    // While `holding` is set, fal says that every clip is still being made.
    let holding = Arc::new(AtomicBool::new(true));
    Mock::given(method("GET"))
        .and(wiremock::matchers::path_regex(
            r"^/kling/v4/requests/[^/]+/status$",
        ))
        .and({
            let holding = holding.clone();
            move |_: &Request| holding.load(Ordering::SeqCst)
        })
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({"status": "IN_PROGRESS"})))
        .with_priority(1)
        .mount(env.mocks.server(MockProvider::Fal))
        .await;

    let validation = env.validate(episode.id).await;
    assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);
    // Three clips are at the provider (the queue lets three go at a time), each with its handle
    // saved; they are being polled.
    let at_provider = |env: &Env| {
        env.jobs_of(episode.id)
            .into_iter()
            .filter(|job| {
                matches!(job.state, JobState::Submitted | JobState::Running)
                    && job.remote_json.is_some()
            })
            .count()
    };
    eventually("three clips at the provider", || {
        (at_provider(&env) == 3).then_some(())
    })
    .await;
    let submitted = env.video_submits().await;
    assert_eq!(submitted, 3);

    // The application is closed and opened again.
    let env = env.restart().await;
    holding.store(false, Ordering::SeqCst);
    let report = env.engine.start_jobs().await.unwrap();
    assert_eq!(report.resumed_polling, 3, "{report:?}");

    let done = env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
    assert!(done.all_final_videos_ready());
    // One submission per shot, in all: the three that were being polled were never sent again.
    assert_eq!(env.video_submits().await, 4);
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 4);
    assert_eq!(env.lipsync_submits().await, 3);
    assert_eq!(env.ledger_count(episode.id, Capability::LipSync), 3);
    for job in env.jobs_of(episode.id) {
        assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    }
}

#[tokio::test]
async fn a_clip_that_is_being_made_is_not_asked_twice() {
    let env = Env::new().await;
    let episode = env.storyboard(3, |_| {});
    let holding = Arc::new(AtomicBool::new(true));
    Mock::given(method("GET"))
        .and(wiremock::matchers::path_regex(
            r"^/kling/v4/requests/[^/]+/status$",
        ))
        .and({
            let holding = holding.clone();
            move |_: &Request| holding.load(Ordering::SeqCst)
        })
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({"status": "IN_PROGRESS"})))
        .with_priority(1)
        .mount(env.mocks.server(MockProvider::Fal))
        .await;
    assert!(env.validate(episode.id).await.next_step.is_ok());
    eventually("the clips at the provider", || {
        (env.video_submits_now() == 3).then_some(())
    })
    .await;

    // The same clip cannot be asked again while it is being made, neither by hand nor by
    // starting the step again.
    let error = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_of(&episode, 0).id,
            TakeKind::Video,
            None,
            None,
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Conflict);
    assert_eq!(error.i18n_key, "errors.regenerate.inProgress");
    let again = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    // Nothing was flagged for a regeneration that did not start.
    assert!(!env.load(episode.id).shots()[0].stale.get(TakeKind::Video));

    holding.store(false, Ordering::SeqCst);
    env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
    assert_eq!(env.video_submits().await, 3);
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 3);
}

#[tokio::test]
async fn a_clip_out_of_date_is_asked_again_and_an_identical_request_is_served_by_the_cache() {
    let env = Env::new().await;
    let episode = env.assembled(4).await;
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);
    let spent = env.ledger(episode.id).len();
    // The clip of shot 3 is flagged « to regenerate » (what a change upstream does).
    let shot_id = shot_of(&episode, 3).id;
    env.engine
        .with_episode(env.series.id, episode.id, move |_, episode| {
            let shot = episode.shot_mut(shot_id).unwrap();
            shot.stale.set(TakeKind::Video, true);
            shot.stale.set(TakeKind::LipSync, true);
            Ok(())
        })
        .await
        .unwrap();

    // The request is the one that was paid for: the cache gives the clip and its lip-sync, and
    // there is no job to wait for.
    let launched = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert!(launched.is_empty(), "{launched:?}");
    let after = env.load(episode.id);
    let shot = shot_of(&after, 3);
    assert!(has_active(shot, TakeKind::Video));
    assert!(has_active(shot, TakeKind::LipSync));
    assert_eq!(shot.takes_of(TakeKind::Video).len(), 2);
    assert_eq!(shot.takes_of(TakeKind::LipSync).len(), 2);
    assert_eq!(env.pending(episode.id), 0);
    assert_eq!(env.video_submits().await, videos);
    assert_eq!(env.lipsync_submits().await, lipsyncs);
    assert_eq!(env.ledger(episode.id).len(), spent, "nothing was billed");
}

// ---------------------------------------------------------- credit exhausted in the middle

#[tokio::test]
async fn a_service_out_of_credit_for_one_shot_fails_that_shot_and_keeps_the_others() {
    let env = Env::new().await;
    let episode = env.storyboard(4, |_| {});
    let doomed = shot_of(&episode, 1);
    let key_image = env.sent_name(episode.id, doomed, TakeKind::Keyframe);
    // fal refuses the clip of shot 1: the account is locked (403), the others go through.
    let exhausted = Arc::new(AtomicBool::new(true));
    Mock::given(method("POST"))
        .and(path(format!("/{VIDEO_ENDPOINT}")))
        .and(body_string_contains(key_image))
        .and({
            let exhausted = exhausted.clone();
            move |_: &Request| exhausted.load(Ordering::SeqCst)
        })
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "detail": "User is locked. Reason: Exhausted balance. Top up your balance at fal.ai/dashboard/billing."
        })))
        .with_priority(1)
        .mount(env.mocks.server(MockProvider::Fal))
        .await;

    let validation = env.validate(episode.id).await;
    assert!(validation.next_step.is_ok());
    env.wait_for_idle(episode.id).await;

    let stopped = env.load(episode.id);
    // The shot that was refused: its job failed, with the reason, and it was not billed.
    let failed = env.jobs_for(episode.id, doomed.id, Capability::Video);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].state, JobState::Failed);
    assert_eq!(failed[0].error_kind.as_deref(), Some("no_credit"));
    assert!(!has_active(shot_of(&stopped, 1), TakeKind::Video));
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 3);
    // The others succeeded and are kept, lip-sync included.
    for index in [0, 2, 3] {
        let shot = shot_of(&stopped, index);
        assert!(has_active(shot, TakeKind::Video), "shot {index}");
        assert_eq!(
            has_active(shot, TakeKind::LipSync),
            shot.needs_lipsync(),
            "shot {index}"
        );
    }
    // Not all the shots are ready: the episode waits for the missing clip.
    assert_eq!(stopped.stage, EpisodeStage::StoryboardValidated);
    assert!(!stopped.all_final_videos_ready());

    // The account is topped up: the same call asks only for the shot that is missing.
    exhausted.store(false, Ordering::SeqCst);
    let launched = env
        .engine
        .video_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(launched.len(), 1, "{launched:?}");
    let done = env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
    assert!(done.all_final_videos_ready());
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 4);
    assert_eq!(env.ledger_count(episode.id, Capability::LipSync), 3);
}

// ----------------------------------------------------- US5 scenario 5, SC-007: one shot again

#[tokio::test]
async fn regenerating_a_clip_bills_only_that_shot_and_syncs_its_lips_again() {
    let env = Env::new().await;
    let episode = env.assembled(4).await;
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);
    let shot = shot_of(&episode, 0);
    let before = shot.clone();

    // The new clip is another one, so the lip-sync is another request too.
    env.other_clip.store(true, Ordering::SeqCst);
    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot.id,
            TakeKind::Video,
            Some("Mr Lonely se lève d'un bond, la caméra tremble.".to_owned()),
            None,
        )
        .await
        .unwrap();
    assert!(outcome.job_id.is_some());
    assert_eq!(outcome.estimate, env.video_cost(shot));
    assert!(outcome.cache_hit_take.is_none());

    eventually("the new clip and its lip-sync", || {
        let episode = env.load(episode.id);
        let shot = shot_of(&episode, 0);
        (shot.takes_of(TakeKind::LipSync).len() == 2
            && shot.takes_of(TakeKind::Video).len() == 2
            && env.pending(episode.id) == 0)
            .then_some(())
    })
    .await;
    let after = env.load(episode.id);
    let regenerated = shot_of(&after, 0);

    // One more clip and one more lip-sync were billed, for this shot only.
    assert_eq!(env.video_submits().await, videos + 1);
    assert_eq!(env.lipsync_submits().await, lipsyncs + 1);
    assert_eq!(env.ledger_count(episode.id, Capability::Video), 5);
    assert_eq!(env.ledger_count(episode.id, Capability::LipSync), 4);
    // The other shots were not touched.
    for index in 1..4 {
        assert_eq!(
            shot_of(&after, index),
            shot_of(&episode, index),
            "shot {index}"
        );
    }
    // The previous takes are kept (FR-019) and can be compared; the new clip, and the lip-sync of
    // it, are the ones in use, nothing is out of date any more.
    assert_eq!(
        regenerated.takes_of(TakeKind::Video)[0],
        before.takes_of(TakeKind::Video)[0]
    );
    assert_eq!(
        regenerated.takes_of(TakeKind::LipSync)[0],
        before.takes_of(TakeKind::LipSync)[0]
    );
    let new_video = &regenerated.takes_of(TakeKind::Video)[1];
    let new_lipsync = &regenerated.takes_of(TakeKind::LipSync)[1];
    assert_eq!(regenerated.active.video, Some(new_video.id));
    assert_eq!(regenerated.active.lipsync, Some(new_lipsync.id));
    assert_eq!(
        new_video.prompt_override.as_deref(),
        Some("Mr Lonely se lève d'un bond, la caméra tremble.")
    );
    assert!(!regenerated.stale.get(TakeKind::Video));
    assert!(!regenerated.stale.get(TakeKind::LipSync));
    let (_, handle) = env
        .engine
        .locate_episode(env.series.id, episode.id)
        .unwrap();
    for take in regenerated
        .takes_of(TakeKind::Video)
        .iter()
        .chain(regenerated.takes_of(TakeKind::LipSync))
    {
        assert!(handle.dir.join(take.file.as_path()).is_file(), "{take:?}");
    }
    // The prompt the user wrote is the one that was sent.
    let sent = env.bodies(VIDEO_ENDPOINT).await;
    assert!(
        sent.iter()
            .any(|body| body["prompt"] == "Mr Lonely se lève d'un bond, la caméra tremble.")
    );
    assert_eq!(after.stage, EpisodeStage::Assembly);
}

#[tokio::test]
async fn regenerating_a_clip_with_the_same_instruction_is_served_by_the_cache_for_free() {
    let env = Env::new().await;
    let episode = env.assembled(4).await;
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);
    let spent = env.ledger(episode.id).len();
    let shot = shot_of(&episode, 3);

    // A video request has no seed: the same instruction is the same request (constitution III).
    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot.id,
            TakeKind::Video,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(outcome.job_id, None);
    assert!(outcome.cache_hit_take.is_some());
    assert_eq!(outcome.estimate, env.video_cost(shot));

    env.wait_for_idle(episode.id).await;
    let after = env.load(episode.id);
    let again = shot_of(&after, 3);
    assert_eq!(again.takes_of(TakeKind::Video).len(), 2);
    assert!(matches!(
        again.takes_of(TakeKind::Video)[1].origin,
        TakeOrigin::CacheHit { .. }
    ));
    // The lip-sync followed, from the cache as well (the same clip and the same voice).
    assert_eq!(again.takes_of(TakeKind::LipSync).len(), 2);
    assert!(has_active(again, TakeKind::LipSync));
    assert_eq!(env.video_submits().await, videos);
    assert_eq!(env.lipsync_submits().await, lipsyncs);
    assert_eq!(env.ledger(episode.id).len(), spent, "nothing was billed");
}

#[tokio::test]
async fn choosing_the_previous_clip_again_brings_its_lip_sync_back_for_free() {
    let env = Env::new().await;
    let episode = env.assembled(4).await;
    let first = shot_of(&episode, 0).clone();
    env.other_clip.store(true, Ordering::SeqCst);
    env.engine
        .element_regenerate(
            env.series.id,
            episode.id,
            first.id,
            TakeKind::Video,
            Some("Un autre mouvement.".to_owned()),
            None,
        )
        .await
        .unwrap();
    eventually("the new clip and its lip-sync", || {
        let shot = env.load(episode.id).shots()[0].clone();
        (shot.takes_of(TakeKind::LipSync).len() == 2 && env.pending(episode.id) == 0).then_some(())
    })
    .await;
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);
    let spent = env.ledger(episode.id).len();

    // The user prefers the first clip: its lip-sync was made before, the cache has it.
    let old_clip = first.takes_of(TakeKind::Video)[0].id;
    let chosen = env
        .engine
        .take_select(
            env.series.id,
            episode.id,
            first.id,
            TakeKind::Video,
            old_clip,
        )
        .await
        .unwrap();
    assert_eq!(chosen.shot(first.id).unwrap().active.video, Some(old_clip));
    eventually("the lip-sync of the clip that was chosen", || {
        let episode = env.load(episode.id);
        let shot = shot_of(&episode, 0);
        (shot.takes_of(TakeKind::LipSync).len() == 3
            && has_active(shot, TakeKind::LipSync)
            && env.pending(episode.id) == 0)
            .then_some(())
    })
    .await;
    let after = env.load(episode.id);
    let shot = shot_of(&after, 0);
    assert!(matches!(
        shot.active_take(TakeKind::LipSync).unwrap().origin,
        TakeOrigin::CacheHit { .. }
    ));
    assert_eq!(env.video_submits().await, videos);
    assert_eq!(env.lipsync_submits().await, lipsyncs);
    assert_eq!(env.ledger(episode.id).len(), spent, "nothing was billed");
    assert_eq!(after.stage, EpisodeStage::Assembly);
}

#[tokio::test]
async fn regenerating_a_lip_sync_with_another_model_leaves_the_clip_alone() {
    let env = Env::new().await;
    let episode = env.assembled(4).await;
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);
    let shot = shot_of(&episode, 0);
    let latentsync = env
        .engine
        .catalog()
        .get(&ModelRef::new(
            ProviderId::new("fal").unwrap(),
            OTHER_LIPSYNC_ENDPOINT,
        ))
        .unwrap()
        .clone();

    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot.id,
            TakeKind::LipSync,
            None,
            Some(latentsync.model_ref()),
        )
        .await
        .unwrap();
    assert!(outcome.job_id.is_some());
    assert_eq!(outcome.estimate, env.lipsync_cost(shot, &latentsync));
    eventually("the new lip-sync", || {
        let episode = env.load(episode.id);
        (shot_of(&episode, 0).takes_of(TakeKind::LipSync).len() == 2
            && env.pending(episode.id) == 0)
            .then_some(())
    })
    .await;

    let after = env.load(episode.id);
    let regenerated = shot_of(&after, 0);
    assert_eq!(
        env.video_submits().await,
        videos,
        "the clip was not asked again"
    );
    assert_eq!(env.lipsync_submits().await, lipsyncs);
    assert_eq!(env.submits(OTHER_LIPSYNC_ENDPOINT).await, 1);
    assert_eq!(
        regenerated.takes_of(TakeKind::Video),
        shot.takes_of(TakeKind::Video)
    );
    assert_eq!(regenerated.active.video, shot.active.video);
    // The new lip-sync is the one in use (the old one stays in the takes).
    let new = &regenerated.takes_of(TakeKind::LipSync)[1];
    assert_eq!(regenerated.active.lipsync, Some(new.id));
    assert_eq!(
        new.model.as_ref().map(|model| model.model.as_str()),
        Some(OTHER_LIPSYNC_ENDPOINT)
    );
    assert!(!regenerated.stale.get(TakeKind::LipSync));
    assert_eq!(after.stage, EpisodeStage::Assembly);
}

#[tokio::test]
async fn what_cannot_be_regenerated_is_refused_before_anything_is_billed() {
    let env = Env::new().await;
    env.engine.clear_stage_hook(StageHook::StoryboardValidated);
    // Shot 1 is spoken off screen; shot 3 has lost its key image.
    let episode = env.storyboard(4, |episode| {
        let shots = &mut episode.script.as_mut().unwrap().shots;
        shots[1].line.as_mut().unwrap().off_screen = true;
        shots[3].active.set(TakeKind::Keyframe, None);
    });
    // Shot 3 keeps its key image take but none is in use: validated through a clip of its own.
    let clip = env.own_clip("own-shot-3");
    env.engine
        .take_import(
            env.series.id,
            episode.id,
            shot_of(&episode, 3).id,
            TakeKind::Video,
            &clip,
        )
        .await
        .unwrap();
    assert!(env.validate(episode.id).await.next_step.is_ok());
    let id = |index: usize| shot_of(&episode, index).id;
    let regenerate = |shot: ShotId, kind, prompt: Option<&str>, model| {
        let env = &env;
        let episode = episode.id;
        let prompt = prompt.map(str::to_owned);
        async move {
            env.engine
                .element_regenerate(env.series.id, episode, shot, kind, prompt, model)
                .await
                .map(drop)
                .unwrap_err()
        }
    };

    // A lip-sync only exists for a line spoken on screen (FR-018).
    for shot in [id(1), id(2)] {
        let error = regenerate(shot, TakeKind::LipSync, None, None).await;
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(error.i18n_key, "errors.regenerate.noOnScreenLine");
    }
    // ... and it needs a clip to start from.
    let error = regenerate(id(0), TakeKind::LipSync, None, None).await;
    assert_eq!(error.i18n_key, "errors.video.inputMissing");
    assert_eq!(error.params["input"], "video");
    // A lip-sync has no instruction to write.
    let error = regenerate(id(0), TakeKind::LipSync, Some("plus vite"), None).await;
    assert_eq!(error.i18n_key, "errors.regenerate.noInstruction");
    // A clip needs its key image.
    let error = regenerate(id(3), TakeKind::Video, None, None).await;
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.video.inputMissing");
    assert_eq!(error.params["input"], "keyframe");
    // The model must be one of the step.
    let image_model = env.engine.default_model(Capability::Image).unwrap();
    let error = regenerate(id(0), TakeKind::Video, None, Some(image_model)).await;
    assert_eq!(error.i18n_key, "errors.capabilityMismatch");
    // An unknown shot.
    let error = regenerate(ShotId::new(), TakeKind::Video, None, None).await;
    assert_eq!(error.kind, AppErrorKind::NotFound);

    assert!(env.jobs_of(episode.id).is_empty());
    assert_eq!(env.video_submits().await, 0);
    assert_eq!(env.lipsync_submits().await, 0);
}

// -------------------------------------------------------- FR-019a: the user's own clip

#[tokio::test]
async fn an_imported_clip_with_a_line_on_screen_only_needs_its_lip_sync() {
    let env = Env::new().await;
    let episode = env.storyboard(4, |_| {});
    // The user imports his own clip for shot 0 (a line spoken on screen) before validating.
    let clip = env.own_clip("own-shot-0");
    env.engine
        .take_import(
            env.series.id,
            episode.id,
            shot_of(&episode, 0).id,
            TakeKind::Video,
            &clip,
        )
        .await
        .unwrap();
    let imported = env.load(episode.id);
    let imported_file = env.sent_name(episode.id, shot_of(&imported, 0), TakeKind::Video);

    let validation = env.validate(episode.id).await;
    assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);
    let done = env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;

    // No clip was asked for shot 0; its lip-sync was, from the clip of the user.
    assert!(
        env.jobs_for(episode.id, shot_of(&done, 0).id, Capability::Video)
            .is_empty()
    );
    let lipsyncs = env.jobs_for(episode.id, shot_of(&done, 0).id, Capability::LipSync);
    assert_eq!(lipsyncs.len(), 1);
    assert_eq!(env.video_submits().await, 3, "shots 1, 2 and 3");
    assert_eq!(env.lipsync_submits().await, 3, "shots 0, 1 and 3");
    assert!(env.bodies(LIPSYNC_ENDPOINT).await.iter().any(|body| {
        body["video_url"]
            .as_str()
            .is_some_and(|url| url.ends_with(&imported_file))
    }));
    let first = shot_of(&done, 0);
    assert_eq!(first.takes_of(TakeKind::Video).len(), 1);
    assert_eq!(
        first.active_take(TakeKind::Video).unwrap().origin,
        TakeOrigin::Imported
    );
    assert!(has_active(first, TakeKind::LipSync));
    assert!(done.all_final_videos_ready());
}

#[tokio::test]
async fn clips_of_the_users_own_replace_the_video_step_even_when_the_cap_blocks_it() {
    let env = Env::new().await;
    // Shot 1 is spoken off screen.
    let episode = env.storyboard(4, |episode| {
        episode.budget_cap = UsdMicros::new(500_000);
        let shots = &mut episode.script.as_mut().unwrap().shots;
        shots[1].line.as_mut().unwrap().off_screen = true;
    });
    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::from_dollars(100))
        .await
        .unwrap();
    assert_eq!(
        validation.next_step.unwrap_err().kind,
        AppErrorKind::BudgetExceeded
    );

    // The user films the shots himself, after the validation. Each import is free; a line on
    // screen is lip-synced (0.07 dollar a shot: the cap allows it), the others are final at once.
    for index in 0..4 {
        let clip = env.own_clip(&format!("own-{index}"));
        env.engine
            .take_import(
                env.series.id,
                episode.id,
                shot_of(&episode, index).id,
                TakeKind::Video,
                &clip,
            )
            .await
            .unwrap();
    }
    let done = env.wait_for_stage(episode.id, EpisodeStage::Assembly).await;
    assert!(done.all_final_videos_ready());
    assert_eq!(env.video_submits().await, 0, "not a single clip was bought");
    assert_eq!(env.lipsync_submits().await, 2, "shots 0 and 3");
    assert!(
        env.jobs_of(episode.id)
            .iter()
            .all(|job| job.capability == Capability::LipSync)
    );
}

#[tokio::test]
async fn importing_a_clip_after_the_assembly_replaces_the_lip_sync_that_depended_on_the_old_one() {
    let env = Env::new().await;
    let episode = env.assembled(4).await;
    let (videos, lipsyncs) = (env.video_submits().await, env.lipsync_submits().await);

    let clip = env.own_clip("own-after");
    env.engine
        .take_import(
            env.series.id,
            episode.id,
            shot_of(&episode, 3).id,
            TakeKind::Video,
            &clip,
        )
        .await
        .unwrap();
    // The lip-sync of the old clip is out of date: the one of the new clip is made by itself.
    eventually("the lip-sync of the imported clip", || {
        let episode = env.load(episode.id);
        let shot = shot_of(&episode, 3);
        (shot.takes_of(TakeKind::LipSync).len() == 2 && env.pending(episode.id) == 0).then_some(())
    })
    .await;
    let after = env.load(episode.id);
    let shot = shot_of(&after, 3);
    assert!(has_active(shot, TakeKind::LipSync));
    assert!(!shot.stale.get(TakeKind::LipSync));
    assert_eq!(env.video_submits().await, videos);
    assert_eq!(env.lipsync_submits().await, lipsyncs + 1);
}

// ------------------------------------------------------------- the hook, as seen by a handler

/// Records the calls of a stage hook.
#[derive(Default)]
struct RecordingHook {
    calls: Mutex<Vec<(SeriesId, EpisodeId, EpisodeStage)>>,
}

#[async_trait]
impl StageHookHandler for RecordingHook {
    async fn run(
        &self,
        engine: &Engine,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError> {
        let stage = engine.load_episode(series_id, episode_id).unwrap().stage;
        self.calls
            .lock()
            .unwrap()
            .push((series_id, episode_id, stage));
        Ok(())
    }
}

#[tokio::test]
async fn another_step_can_replace_the_video_hook() {
    let env = Env::new().await;
    let hook = Arc::new(RecordingHook::default());
    env.engine
        .set_stage_hook(StageHook::StoryboardValidated, hook.clone());
    let episode = env.storyboard(3, |_| {});
    assert!(env.validate(episode.id).await.next_step.is_ok());
    assert_eq!(
        *hook.calls.lock().unwrap(),
        vec![(env.series.id, episode.id, EpisodeStage::StoryboardValidated)]
    );
    assert!(env.jobs_of(episode.id).is_empty());
}
