//! T047: the storyboard pipeline (US4). Validating the script launches the voices, then the key
//! images; every shot gets a voice and a key image; the duration of a shot follows its voice;
//! one element is regenerated alone (SC-007) and the previous take is kept (FR-019); the user
//! imports his own key image or clip for free (FR-019a); validating the storyboard needs the
//! video cost to be confirmed (pause 2). Everything runs against a temporary workspace, wiremock
//! ElevenLabs and fal servers (the real adapters) and an in-memory keychain: nothing is paid
//! (constitution IV). Written before the implementation.
//!
//! The scenarios of US4 are named in the tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{EstimateInput, estimate};
use tc_domain::{
    Capability, Episode, EpisodeId, EpisodeStage, ModelRef, ProviderId, Series, SeriesId, Shot,
    ShotId, StageAction, TakeId, TakeKind, TakeOrigin, UsdMicros,
};
use tc_engine::pipeline::{StageHook, StageHookHandler, register_pipeline_handlers};
use tc_engine::prompts::ScriptWarning;
use tc_engine::{AppError, AppErrorKind, Engine, EngineConfig, EngineEvent, JobTiming};
use tc_providers::params::effective_duration_s;
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::db::{JobFilter, JobRecord, JobState, LedgerEntry};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::media::{AudioFormat, make_audio, make_png, make_video};
use tc_testkit::mock::{MockProvider, MockProviders, tts_with_timestamps_body};
use wiremock::matchers::{body_partial_json, header_exists, method, path_regex};
use wiremock::{Mock, ResponseTemplate};

const PATIENCE: Duration = Duration::from_secs(60);
const TEST_KEY: &str = "sk-test-pipeline-storyboard-0123456789";
const IMAGE_ENDPOINT: &str = "fal-ai/nano-banana-pro/edit";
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

fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

/// An engine over a temporary workspace with Mr Lonely's series (its reference images on disk),
/// the real ElevenLabs and fal adapters pointed at wiremock servers, and the pipeline handlers
/// registered (the queue is running).
struct Env {
    engine: Arc<Engine>,
    sink: Arc<tc_engine::RecordingSink>,
    mocks: MockProviders,
    series: Series,
    titles: AtomicUsize,
    /// Where the test media (voices, images, clips) are made.
    media: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        Self::build(|_| {}).await
    }

    /// `edit` changes the series before it is stored.
    async fn build(edit: impl FnOnce(&mut Series)) -> Self {
        assert!(
            tc_testkit::media::ffmpeg_available(),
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
        let sink = Arc::new(tc_engine::RecordingSink::new());
        let mocks = MockProviders::start().await;
        let engine = Engine::open(EngineConfig {
            workspace_dir: tmp.path().join("workspace"),
            secret_store: secrets,
            registry: mocks.registry(),
            event_sink: sink.clone(),
            catalog_override: None,
        })
        .await
        .unwrap();
        engine.set_job_timing(fast_timing());
        register_pipeline_handlers(&engine);

        let sample = TestSeries::mr_lonely();
        let mut series = sample.series.clone();
        edit(&mut series);
        let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
        // The images a key image carries as references (characters, sets, style).
        for asset in &sample.assets {
            let path = asset.path.as_str();
            if ["characters/", "sets/", "style/"]
                .iter()
                .any(|prefix| path.starts_with(prefix))
            {
                asset.write_into(&handle.dir).unwrap();
            }
        }
        let media = tmp.path().join("media");
        std::fs::create_dir_all(&media).unwrap();

        // fal: uploads, the image queue, and the file the result points at.
        mocks.mount_fal_upload_ok().await;
        let frame = make_png(&media, "generated", 360, 640, [200, 60, 90]);
        mocks
            .mount_media_file("/out/generated.png", std::fs::read(frame).unwrap())
            .await;
        mocks
            .mount_fal_queue_success(
                IMAGE_ENDPOINT,
                json!({"images": [{"url": mocks.media_url("/out/generated.png")}]}),
            )
            .await;

        engine.start_jobs().await.unwrap();
        Self {
            engine,
            sink,
            mocks,
            series,
            titles: AtomicUsize::new(0),
            media,
            _tmp: tmp,
        }
    }

    fn repo(&self) -> EpisodeRepo<'_> {
        EpisodeRepo::new(self.engine.workspace())
    }

    /// Stores `episode` under a title of its own (the folder is named after the title).
    fn store(&self, mut episode: Episode) -> Episode {
        let n = self.titles.fetch_add(1, Ordering::SeqCst);
        episode.title = format!("Épisode de test {n}");
        let handle = SeriesRepo::new(self.engine.workspace())
            .find(self.series.id)
            .unwrap();
        self.repo().create(&handle, &episode).unwrap();
        episode
    }

    /// A stored script draft of `n_shots` shots: shot 0 and shot 1 are lines (Mr Lonely, Bleu),
    /// shot 2 is silent, shot 3 is a line of Bleu.
    fn draft(&self, n_shots: usize) -> Episode {
        self.store(TestEpisode::script_draft(&self.series, n_shots).episode)
    }

    /// A stored episode whose script is validated, nothing launched (no hook ran).
    fn validated(&self, n_shots: usize) -> Episode {
        let mut episode = TestEpisode::script_draft(&self.series, n_shots).episode;
        episode.apply(StageAction::ValidateScript).unwrap();
        self.store(episode)
    }

    fn load(&self, id: EpisodeId) -> Episode {
        self.engine.load_episode(self.series.id, id).unwrap()
    }

    fn jobs_of(&self, id: EpisodeId) -> Vec<JobRecord> {
        self.engine.db().list_jobs(&JobFilter::episode(id)).unwrap()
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

    /// Mounts the voice of `text`: an mp3 of `secs` seconds, with the alignment of the text.
    async fn say(&self, text: &str, secs: f32) {
        let name = format!("voice-{}", self.titles.fetch_add(1, Ordering::SeqCst));
        let audio = std::fs::read(make_audio(&self.media, &name, secs, AudioFormat::Mp3)).unwrap();
        Mock::given(method("POST"))
            .and(path_regex(r"^/v1/text-to-speech/[^/]+/with-timestamps$"))
            .and(header_exists("xi-api-key"))
            .and(body_partial_json(json!({ "text": text })))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(tts_with_timestamps_body(&audio, text)),
            )
            .mount(self.mocks.server(MockProvider::ElevenLabs))
            .await;
    }

    /// Mounts the voices of the lines of `episode`, in the order of the shots.
    async fn say_lines(&self, episode: &Episode, seconds: &[f32]) {
        let lines: Vec<String> = episode
            .shots()
            .iter()
            .filter_map(|shot| shot.line.as_ref().map(|line| line.text.clone()))
            .collect();
        assert_eq!(lines.len(), seconds.len(), "one duration per line");
        for (text, secs) in lines.iter().zip(seconds) {
            self.say(text, *secs).await;
        }
    }

    /// Waits until every shot has what the storyboard needs and the queue is idle.
    async fn wait_for_storyboard(&self, id: EpisodeId) -> Episode {
        eventually("a complete storyboard", || {
            let episode = self.load(id);
            let complete = episode.shots().iter().all(|shot| {
                shot.active_take(TakeKind::Keyframe).is_some()
                    && (shot.line.is_none() || shot.active_take(TakeKind::Voice).is_some())
            });
            let idle = self
                .engine
                .db()
                .list_jobs(&JobFilter::episode(id).in_states(&PENDING))
                .unwrap()
                .is_empty();
            (complete && idle).then_some(episode)
        })
        .await
    }

    /// Waits until no job of the episode is pending.
    async fn wait_for_idle(&self, id: EpisodeId) {
        eventually("an idle queue", || {
            self.engine
                .db()
                .list_jobs(&JobFilter::episode(id).in_states(&PENDING))
                .unwrap()
                .is_empty()
                .then_some(())
        })
        .await;
    }

    /// A draft of 4 shots (three lines, one silent shot) with its voices mounted (2, 3 and 5 s),
    /// validated through the engine, and the storyboard generated by the hook.
    async fn completed(&self) -> Episode {
        let draft = self.draft(4);
        self.say_lines(&draft, &[2.0, 3.0, 5.0]).await;
        let validation = self
            .engine
            .script_validate(self.series.id, draft.id)
            .await
            .unwrap();
        assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);
        self.wait_for_storyboard(draft.id).await
    }

    /// The bodies of the requests a provider received on a path.
    async fn bodies(&self, provider: MockProvider, post_path: &str) -> Vec<Value> {
        self.mocks
            .server(provider)
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method.as_str() == "POST" && request.url.path() == post_path)
            .map(|request| serde_json::from_slice(&request.body).unwrap_or(Value::Null))
            .collect()
    }

    /// How many key images were asked of fal.
    async fn image_requests(&self) -> usize {
        self.bodies(MockProvider::Fal, &format!("/{IMAGE_ENDPOINT}"))
            .await
            .len()
    }

    /// The texts ElevenLabs was asked to speak.
    async fn spoken(&self) -> Vec<String> {
        let mut texts = Vec::new();
        let requests = self
            .mocks
            .server(MockProvider::ElevenLabs)
            .received_requests()
            .await
            .unwrap();
        for request in requests {
            if request.url.path().ends_with("/with-timestamps") {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                texts.push(body["text"].as_str().unwrap().to_owned());
            }
        }
        texts
    }

    /// The model ElevenLabs was asked for, by spoken text.
    async fn spoken_with(&self) -> Vec<(String, String)> {
        let requests = self
            .mocks
            .server(MockProvider::ElevenLabs)
            .received_requests()
            .await
            .unwrap();
        requests
            .iter()
            .filter(|request| request.url.path().ends_with("/with-timestamps"))
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                (
                    body["text"].as_str().unwrap().to_owned(),
                    body["model_id"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    fn model(&self, capability: Capability) -> tc_catalog::ModelSpec {
        let model = self.engine.default_model(capability).unwrap();
        self.engine.catalog().get(&model).unwrap().clone()
    }

    /// What the video and lip-sync steps of `episode` still cost, computed from the catalog.
    fn video_and_lipsync_cost(&self, episode: &Episode) -> UsdMicros {
        let (video, lipsync) = (
            self.model(Capability::Video),
            self.model(Capability::LipSync),
        );
        episode
            .shots()
            .iter()
            .map(|shot| {
                let clip = effective_duration_s(&video, f64::from(shot.planned_duration_s));
                let mut cost = UsdMicros::ZERO;
                if shot.active_take(TakeKind::Video).is_none() {
                    cost = cost.saturating_add(estimate(&video, &EstimateInput::for_seconds(clip)));
                }
                if shot.needs_lipsync() {
                    cost = cost.saturating_add(estimate(
                        &lipsync,
                        &EstimateInput::for_seconds(effective_duration_s(&lipsync, clip)),
                    ));
                }
                cost
            })
            .fold(UsdMicros::ZERO, UsdMicros::saturating_add)
    }

    /// Whether the file of a take of `episode` is on disk.
    fn take_file_exists(&self, episode: &Episode, take: TakeId) -> bool {
        let (_, handle) = self
            .engine
            .locate_episode(self.series.id, episode.id)
            .unwrap();
        let (_, take) = episode.find_take(take).unwrap();
        handle.dir.join(take.file.as_path()).is_file()
    }

    fn new_png(&self, name: &str) -> PathBuf {
        make_png(&self.media, name, 360, 640, [10, 200, 30])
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

fn shot_of(episode: &Episode, index: usize) -> &Shot {
    &episode.shots()[index]
}

fn violations(error: &AppError) -> Vec<(String, String)> {
    error.params["violations"]
        .as_array()
        .unwrap_or_else(|| panic!("no violations in {error:?}"))
        .iter()
        .map(|v| {
            (
                v["path"].as_str().unwrap().to_owned(),
                v["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Records the calls of a stage hook.
#[derive(Default)]
struct RecordingHook {
    calls: Mutex<Vec<(SeriesId, EpisodeId, EpisodeStage)>>,
    fail: bool,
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
        if self.fail {
            Err(AppError::new(
                AppErrorKind::Provider,
                "the videos cannot start",
                "errors.test",
            ))
        } else {
            Ok(())
        }
    }
}

// ------------------------------------------- US4 scenarios 1 and 2: voices, then key images

#[tokio::test]
async fn validating_the_script_launches_the_voices_then_the_key_images() {
    let env = Env::new().await;
    let draft = env.draft(4);
    env.say_lines(&draft, &[2.0, 3.0, 5.0]).await;

    let validation = env
        .engine
        .script_validate(env.series.id, draft.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
    assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);
    let episode = env.wait_for_storyboard(draft.id).await;

    for (index, shot) in episode.shots().iter().enumerate() {
        // Scenario 2: a key image per shot, from the model of the catalog.
        let keyframe = shot.active_take(TakeKind::Keyframe).expect("a key image");
        assert!(matches!(keyframe.origin, TakeOrigin::Generated { .. }));
        assert_eq!(keyframe.model.as_ref().unwrap().provider, provider("fal"));
        assert!(keyframe.cost.estimated.micros() > 0);
        assert!(
            keyframe
                .file
                .as_str()
                .starts_with(&format!("takes/{}/keyframe-", shot.id)),
            "{}",
            keyframe.file
        );
        assert!(env.take_file_exists(&episode, keyframe.id));

        // Scenario 1: a voice for every line, in the voice of its character.
        match &shot.line {
            Some(_) => {
                let voice = shot.active_take(TakeKind::Voice).expect("a voice");
                assert_eq!(
                    voice.model.as_ref().unwrap().provider,
                    provider("elevenlabs")
                );
                assert!(voice.media.duration_s.is_some_and(|d| d > 1.0), "{index}");
                assert!(
                    voice
                        .media
                        .word_timings
                        .as_ref()
                        .is_some_and(|w| !w.is_empty())
                );
            }
            None => assert!(shot.active_take(TakeKind::Voice).is_none()),
        }
    }
    // Three lines, each of them spoken once, by the voice of its character.
    let spoken = env.spoken().await;
    assert_eq!(spoken.len(), 3, "{spoken:?}");
    let voices: Vec<String> = env
        .mocks
        .server(MockProvider::ElevenLabs)
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect();
    assert!(
        voices.iter().any(|p| p.contains("test-voice-mr-lonely")),
        "{voices:?}"
    );
    assert!(
        voices.iter().any(|p| p.contains("test-voice-bleu")),
        "{voices:?}"
    );
    assert_eq!(env.image_requests().await, 4);
    assert_eq!(env.ledger_count(draft.id, Capability::Voice), 3);
    assert_eq!(env.ledger_count(draft.id, Capability::Image), 4);

    // The voices come first: the key image of a shot with a line is asked once its voice exists
    // (the duration of the shot is then known); a silent shot does not wait.
    let jobs = env.jobs_of(draft.id);
    assert!(
        jobs.iter().all(|job| job.state == JobState::Succeeded),
        "{jobs:?}"
    );
    for shot in episode.shots().iter().filter(|shot| shot.line.is_some()) {
        let voice = shot.active_take(TakeKind::Voice).unwrap();
        let image_job = jobs
            .iter()
            .find(|job| job.shot_id == Some(shot.id) && job.capability == Capability::Image)
            .expect("a key image job");
        assert!(
            image_job.created_at >= voice.created_at,
            "the key image of {} was asked before its voice existed",
            shot.id
        );
    }
}

#[tokio::test]
async fn the_duration_of_a_shot_is_its_voice_plus_the_margins_rounded_up_to_the_video_step() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let video = env.model(Capability::Video);
    assert_eq!(
        video.limits.duration_step_s,
        Some(1.0),
        "the catalog's Kling step"
    );

    for shot in episode.shots() {
        let Some(line) = &shot.line else {
            // A silent shot keeps its planned duration.
            assert!((shot.planned_duration_s - Shot::DEFAULT_SILENT_DURATION_S).abs() < 1e-6);
            continue;
        };
        let spoken = shot
            .active_take(TakeKind::Voice)
            .unwrap()
            .media
            .duration_s
            .unwrap();
        let wanted = tc_domain::Line::LEAD_IN_S + spoken + tc_domain::Line::TAIL_S;
        let expected = effective_duration_s(&video, f64::from(wanted)) as f32;
        assert!(
            (shot.planned_duration_s - expected).abs() < 1e-4,
            "{:?}: {} instead of {expected}",
            line.text,
            shot.planned_duration_s
        );
        assert!(shot.planned_duration_s >= wanted, "rounded up, never down");
        assert_eq!(
            shot.planned_duration_s.fract(),
            0.0,
            "a whole number of seconds"
        );
    }
    // 2 s of speech make 2.6 s: the model's minimum (3 s). 3 s make 3.6 s: 4 s. 5 s make 5.6 s: 6 s.
    let planned: Vec<f32> = episode
        .shots()
        .iter()
        .map(|s| s.planned_duration_s)
        .collect();
    assert_eq!(planned, vec![3.0, 4.0, 3.0, 6.0]);
}

#[tokio::test]
async fn a_line_too_long_for_the_models_gets_the_longest_shot_and_a_warning() {
    let env = Env::new().await;
    let draft = env.draft(1);
    let text = draft.shots()[0].line.as_ref().unwrap().text.clone();
    env.say(&text, 11.0).await;
    env.engine
        .script_validate(env.series.id, draft.id)
        .await
        .unwrap();
    let episode = env.wait_for_storyboard(draft.id).await;

    // The lip-sync model takes 10 s at most: that is the shot, and the user is told.
    assert!((shot_of(&episode, 0).planned_duration_s - 10.0).abs() < 1e-4);
    let warnings = env.engine.script_warnings(env.series.id, draft.id).unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    match &warnings[0] {
        ScriptWarning::LineTooLong {
            shot_index,
            estimated_duration_s,
            ..
        } => {
            assert_eq!(*shot_index, 0);
            assert!(*estimated_duration_s > 11.0, "{estimated_duration_s}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_second_call_creates_nothing_when_the_storyboard_is_complete() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let (images, voices) = (env.image_requests().await, env.spoken().await.len());
    let jobs = env.jobs_of(episode.id).len();

    let again = env
        .engine
        .storyboard_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(env.jobs_of(episode.id).len(), jobs);
    assert_eq!(env.image_requests().await, images);
    assert_eq!(env.spoken().await.len(), voices);
}

#[tokio::test]
async fn the_storyboard_waits_for_the_script_to_be_validated() {
    let env = Env::new().await;
    let draft = env.draft(3);
    let error = env
        .engine
        .storyboard_generate(env.series.id, draft.id)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert!(env.jobs_of(draft.id).is_empty());

    let shot = draft.shots()[0].id;
    for result in [
        env.engine
            .element_regenerate(
                env.series.id,
                draft.id,
                shot,
                TakeKind::Keyframe,
                None,
                None,
            )
            .await
            .map(drop),
        env.engine
            .take_import(
                env.series.id,
                draft.id,
                shot,
                TakeKind::Keyframe,
                &env.new_png("a"),
            )
            .await
            .map(drop),
    ] {
        assert_eq!(result.unwrap_err().kind, AppErrorKind::StageLocked);
    }
    let error = env
        .engine
        .storyboard_validate(env.series.id, draft.id, UsdMicros::from_dollars(100))
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
}

// ------------------------------------------------------------------------ the voice is required

#[tokio::test]
async fn a_character_without_a_voice_is_named_and_nothing_is_started() {
    let env = Env::build(|series| series.characters[1].voice = None).await;
    let draft = env.draft(4);
    env.say_lines(&draft, &[2.0, 3.0, 5.0]).await;

    // Through the hook: the script is validated, the next step says why it did not start.
    let validation = env
        .engine
        .script_validate(env.series.id, draft.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
    let error = validation.next_step.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.storyboard.voiceMissing");
    assert_eq!(error.params["characters"], json!(["Bleu"]));
    assert!(error.message.contains("Bleu"), "{}", error.message);
    // Nothing was started, not even the voice of the character who has one.
    assert!(env.jobs_of(draft.id).is_empty());
    assert_eq!(env.spoken().await.len(), 0);

    let error = env
        .engine
        .storyboard_generate(env.series.id, draft.id)
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.storyboard.voiceMissing");
}

// ----------------------------------------------------------------- the budget cap (constitution III)

#[tokio::test]
async fn a_key_image_blocked_by_the_cap_does_not_fail_the_voice_that_was_paid() {
    let env = Env::new().await;
    // Voices cost a few cents; a key image 0.15 dollar: the cap lets one key image through.
    let mut draft = TestEpisode::script_draft(&env.series, 4).episode;
    draft.budget_cap = UsdMicros::new(200_000);
    let draft = env.store(draft);
    env.say_lines(&draft, &[2.0, 3.0, 5.0]).await;

    let validation = env
        .engine
        .script_validate(env.series.id, draft.id)
        .await
        .unwrap();
    assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);

    // The voices all arrive and stay (the jobs are succeeded, not failed).
    let episode = eventually("the three voices", || {
        let episode = env.load(draft.id);
        episode
            .shots()
            .iter()
            .filter(|shot| shot.line.is_some())
            .all(|shot| shot.active_take(TakeKind::Voice).is_some())
            .then_some(episode)
    })
    .await;
    env.wait_for_idle(draft.id).await;
    let jobs = env.jobs_of(draft.id);
    assert!(
        jobs.iter().all(|job| job.state == JobState::Succeeded),
        "{jobs:?}"
    );
    // One key image was created (the silent shot, which does not wait for a voice); the others
    // were refused by the cap and no job was created for them.
    let images: Vec<&JobRecord> = jobs
        .iter()
        .filter(|job| job.capability == Capability::Image)
        .collect();
    assert_eq!(images.len(), 1, "{images:?}");
    assert_eq!(images[0].shot_id, Some(shot_of(&episode, 2).id));
    let blocked = env
        .sink
        .events()
        .into_iter()
        .filter(|event| matches!(event, EngineEvent::BudgetBlocked { episode_id, .. } if *episode_id == draft.id))
        .count();
    assert_eq!(blocked, 3, "one refusal for each shot that has a line");
    assert_eq!(env.image_requests().await, 1);

    // The user raises the cap and starts again: only what is missing is generated.
    env.engine
        .raise_budget(env.series.id, draft.id, UsdMicros::from_dollars(5))
        .await
        .unwrap();
    let launched = env
        .engine
        .storyboard_generate(env.series.id, draft.id)
        .await
        .unwrap();
    assert_eq!(
        launched.len(),
        3,
        "the three missing key images, no voice again"
    );
    env.wait_for_storyboard(draft.id).await;
    assert_eq!(env.image_requests().await, 4);
    assert_eq!(env.spoken().await.len(), 3);
}

#[tokio::test]
async fn the_cap_reached_while_launching_stops_the_launch_and_reports_it() {
    let env = Env::new().await;
    // One line and two silent shots: the second silent key image does not fit under the cap.
    let mut draft = TestEpisode::script_draft(&env.series, 3).episode;
    draft.budget_cap = UsdMicros::new(200_000);
    {
        let shot = &mut draft.script.as_mut().unwrap().shots[1];
        shot.line = None;
        shot.planned_duration_s = Shot::DEFAULT_SILENT_DURATION_S;
    }
    let draft = env.store(draft);
    env.say_lines(&draft, &[2.0]).await;

    let validation = env
        .engine
        .script_validate(env.series.id, draft.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
    let error = validation.next_step.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
    assert!(
        env.sink
            .events()
            .iter()
            .any(|event| matches!(event, EngineEvent::BudgetBlocked { .. }))
    );

    // What was created before the refusal stays (and runs); nothing else is created.
    env.wait_for_idle(draft.id).await;
    let jobs = env.jobs_of(draft.id);
    let voices = jobs
        .iter()
        .filter(|j| j.capability == Capability::Voice)
        .count();
    let images: Vec<&JobRecord> = jobs
        .iter()
        .filter(|job| job.capability == Capability::Image)
        .collect();
    assert_eq!(voices, 1, "{jobs:?}");
    assert_eq!(images.len(), 1, "{jobs:?}");
    assert_eq!(images[0].shot_id, Some(shot_of(&draft, 1).id));
    assert_eq!(env.image_requests().await, 1);
}

// ------------------------------------------- US4 scenario 3: regenerate, keep, choose

#[tokio::test]
async fn regenerating_a_key_image_bills_only_that_image_and_keeps_the_previous_take() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 0).id;
    let first = shot_of(&episode, 0).active.get(TakeKind::Keyframe).unwrap();
    let (requests, billed) = (
        env.image_requests().await,
        env.ledger_count(episode.id, Capability::Image),
    );
    let voices_billed = env.ledger_count(episode.id, Capability::Voice);

    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .unwrap();
    assert!(outcome.job_id.is_some());
    let spec = env.model(Capability::Image);
    assert_eq!(
        outcome.estimate,
        estimate(&spec, &EstimateInput::for_images(1, 3)),
        "the estimate is shown before anything is billed"
    );
    env.wait_for_idle(episode.id).await;

    // SC-007: one more image request, one more ledger row, no other element touched.
    assert_eq!(env.image_requests().await, requests + 1);
    assert_eq!(env.ledger_count(episode.id, Capability::Image), billed + 1);
    assert_eq!(
        env.ledger_count(episode.id, Capability::Voice),
        voices_billed
    );
    let after = env.load(episode.id);
    let shot = after.shot(shot_id).unwrap();
    assert_eq!(
        shot.takes_of(TakeKind::Keyframe).len(),
        2,
        "FR-019: the old take stays"
    );
    for other in after.shots().iter().filter(|s| s.id != shot_id) {
        assert_eq!(other.takes_of(TakeKind::Keyframe).len(), 1);
    }
    // The user chooses: the take in use is still the first one.
    assert_eq!(shot.active.get(TakeKind::Keyframe), Some(first));
    let second = shot
        .takes_of(TakeKind::Keyframe)
        .iter()
        .map(|take| take.id)
        .find(|id| *id != first)
        .unwrap();
    assert!(
        shot.takes_of(TakeKind::Keyframe)
            .iter()
            .all(|take| env.take_file_exists(&after, take.id)),
        "both files are on disk"
    );

    // Scenario 3: choosing the new take (and going back to the old one).
    let selected = env
        .engine
        .take_select(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            second,
        )
        .await
        .unwrap();
    assert_eq!(
        selected
            .shot(shot_id)
            .unwrap()
            .active
            .get(TakeKind::Keyframe),
        Some(second)
    );
    let back = env
        .engine
        .take_select(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            first,
        )
        .await
        .unwrap();
    assert_eq!(
        back.shot(shot_id).unwrap().active.get(TakeKind::Keyframe),
        Some(first)
    );
}

#[tokio::test]
async fn the_edited_prompt_of_a_regeneration_is_sent_and_kept_on_the_take() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 1).id;

    env.engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            Some("Bleu en gros plan, les ailes grandes ouvertes".to_owned()),
            None,
        )
        .await
        .unwrap();
    env.wait_for_idle(episode.id).await;

    let prompts: Vec<String> = env
        .bodies(MockProvider::Fal, &format!("/{IMAGE_ENDPOINT}"))
        .await
        .iter()
        .map(|body| body["prompt"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(
        prompts
            .iter()
            .filter(|prompt| prompt.contains("les ailes grandes ouvertes"))
            .count(),
        1,
        "{prompts:?}"
    );
    let after = env.load(episode.id);
    let takes = after.shot(shot_id).unwrap().takes_of(TakeKind::Keyframe);
    assert_eq!(takes.len(), 2);
    assert_eq!(takes[0].prompt_override, None);
    assert_eq!(
        takes[1].prompt_override.as_deref(),
        Some("Bleu en gros plan, les ailes grandes ouvertes")
    );
}

#[tokio::test]
async fn regenerating_a_voice_bills_one_voice_and_the_duration_follows_the_chosen_take() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 0).id;
    assert!((shot_of(&episode, 0).planned_duration_s - 3.0).abs() < 1e-4);
    let (spoken, billed) = (
        env.spoken().await.len(),
        env.ledger_count(episode.id, Capability::Voice),
    );
    let images = env.image_requests().await;

    // Another wording, spoken at length (5 s).
    let text = "Quoi ? Vous n'avez jamais vu un homme assumer le rose, vraiment ?";
    env.say(text, 5.0).await;
    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Voice,
            Some(text.to_owned()),
            None,
        )
        .await
        .unwrap();
    assert!(outcome.job_id.is_some());
    assert!(outcome.estimate.micros() > 0);
    env.wait_for_idle(episode.id).await;

    assert_eq!(env.spoken().await.len(), spoken + 1);
    assert_eq!(env.ledger_count(episode.id, Capability::Voice), billed + 1);
    assert_eq!(
        env.image_requests().await,
        images,
        "no key image is asked again"
    );
    let after = env.load(episode.id);
    let shot = after.shot(shot_id).unwrap();
    assert_eq!(shot.takes_of(TakeKind::Voice).len(), 2);
    let old = shot.active.get(TakeKind::Voice).unwrap();
    let new = shot
        .takes_of(TakeKind::Voice)
        .iter()
        .find(|take| take.id != old)
        .unwrap();
    assert_eq!(new.prompt_override.as_deref(), Some(text));
    // The shot still follows the voice in use.
    assert!((shot.planned_duration_s - 3.0).abs() < 1e-4);

    // Choosing the long take makes the shot longer: 5 s + margins = 6 s.
    let selected = env
        .engine
        .take_select(env.series.id, episode.id, shot_id, TakeKind::Voice, new.id)
        .await
        .unwrap();
    assert!((selected.shot(shot_id).unwrap().planned_duration_s - 6.0).abs() < 1e-4);
}

#[tokio::test]
async fn regenerating_a_voice_with_nothing_changed_is_served_by_the_cache_for_free() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 1).id;
    let (spoken, billed) = (
        env.spoken().await.len(),
        env.ledger_count(episode.id, Capability::Voice),
    );

    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Voice,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        outcome.job_id, None,
        "an identical request is never paid twice"
    );
    assert!(outcome.estimate.micros() > 0, "what it would have cost");
    assert_eq!(env.spoken().await.len(), spoken);
    assert_eq!(env.ledger_count(episode.id, Capability::Voice), billed);
    let takes = env.load(episode.id);
    let takes = takes.shot(shot_id).unwrap().takes_of(TakeKind::Voice);
    assert_eq!(takes.len(), 2);
    assert!(matches!(takes[1].origin, TakeOrigin::CacheHit { .. }));
    assert_eq!(takes[1].cost.estimated, UsdMicros::ZERO);
}

#[tokio::test]
async fn regenerating_what_is_already_being_regenerated_is_refused() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 0).id;
    // A queue that does not run: the first request stays queued.
    env.engine.stop_jobs().await;
    let requests = env.image_requests().await;

    env.engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .unwrap();
    let error = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Conflict);
    assert_eq!(error.i18n_key, "errors.regenerate.inProgress");

    // Another element, or another shot, is not blocked.
    env.engine
        .element_regenerate(
            env.series.id,
            episode.id,
            shot_of(&episode, 1).id,
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_for_idle(episode.id).await;
    assert_eq!(env.image_requests().await, requests + 2);
}

#[tokio::test]
async fn only_what_belongs_to_a_shot_is_regenerated() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let silent = shot_of(&episode, 2).id;
    let first = shot_of(&episode, 0).id;

    // The clip and the lip-sync are regenerated too, but by the video step (tests/pipeline_video.rs).
    for kind in [TakeKind::Music, TakeKind::Sfx] {
        let error = env
            .engine
            .element_regenerate(env.series.id, episode.id, first, kind, None, None)
            .await
            .map(drop)
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{kind:?}");
        assert_eq!(
            error.i18n_key, "errors.regenerate.kindNotSupported",
            "{kind:?}"
        );
    }
    // A shot without a line has no voice to redo.
    let error = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            silent,
            TakeKind::Voice,
            None,
            None,
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    // An unknown shot.
    let error = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            ShotId::new(),
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    // A model of another step.
    let video = env.engine.default_model(Capability::Video).unwrap();
    let error = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            first,
            TakeKind::Keyframe,
            None,
            Some(video),
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.capabilityMismatch");
    // An unknown model.
    let error = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            first,
            TakeKind::Keyframe,
            None,
            Some(ModelRef::new(provider("fal"), "nobody/home")),
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    // Nothing was queued by all these refusals.
    env.wait_for_idle(episode.id).await;
    assert_eq!(env.image_requests().await, 4);
}

#[tokio::test]
async fn a_take_that_is_not_in_the_shot_cannot_be_selected() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let (first, second) = (shot_of(&episode, 0), shot_of(&episode, 1));
    let before = env.load(episode.id);

    // A take of another shot, an unknown take, and an element that has no takes at all.
    let foreign = second.active.get(TakeKind::Keyframe).unwrap();
    for (kind, take) in [
        (TakeKind::Keyframe, foreign),
        (TakeKind::Keyframe, TakeId::new()),
        (TakeKind::Video, TakeId::new()),
    ] {
        let error = env
            .engine
            .take_select(env.series.id, episode.id, first.id, kind, take)
            .await
            .map(drop)
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::NotFound, "{kind:?}");
    }
    // The take of another kind of the same shot is not a key image either.
    let voice = first.active.get(TakeKind::Voice).unwrap();
    let error = env
        .engine
        .take_select(
            env.series.id,
            episode.id,
            first.id,
            TakeKind::Keyframe,
            voice,
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    // Music has no shot takes.
    let error = env
        .engine
        .take_select(env.series.id, episode.id, first.id, TakeKind::Music, voice)
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(env.load(episode.id), before, "nothing was changed");
}

#[tokio::test]
async fn choosing_a_take_settles_the_stale_flag_of_that_element() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 0).id;
    let keyframe = shot_of(&episode, 0).active.get(TakeKind::Keyframe).unwrap();
    env.engine
        .with_episode(env.series.id, episode.id, move |_, episode| {
            episode
                .shot_mut(shot_id)
                .unwrap()
                .stale
                .set(TakeKind::Keyframe, true);
            Ok(())
        })
        .await
        .unwrap();

    let selected = env
        .engine
        .take_select(
            env.series.id,
            episode.id,
            shot_id,
            TakeKind::Keyframe,
            keyframe,
        )
        .await
        .unwrap();
    assert!(
        !selected
            .shot(shot_id)
            .unwrap()
            .stale
            .get(TakeKind::Keyframe)
    );
}

// ----------------------------------------- US4 scenario 4: the user's own key image and clip

#[tokio::test]
async fn an_imported_key_image_becomes_the_active_take_and_costs_nothing() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 3).id;
    let (requests, ledger) = (env.image_requests().await, env.ledger(episode.id).len());
    let own = env.new_png("ma-propre-image");

    let after = env
        .engine
        .take_import(env.series.id, episode.id, shot_id, TakeKind::Keyframe, &own)
        .await
        .unwrap();

    let shot = after.shot(shot_id).unwrap();
    assert_eq!(
        shot.takes_of(TakeKind::Keyframe).len(),
        2,
        "the generated one is kept"
    );
    let take = shot.active_take(TakeKind::Keyframe).unwrap();
    assert_eq!(take.origin, TakeOrigin::Imported);
    assert_eq!(take.model, None);
    assert_eq!(take.cost, tc_domain::TakeCost::ZERO);
    assert_eq!(
        (take.media.width, take.media.height),
        (Some(360), Some(640))
    );
    assert!(take.validate().is_ok());
    // A copy in the folder of the shot, named like a generated take.
    assert!(
        take.file
            .as_str()
            .starts_with(&format!("takes/{shot_id}/keyframe-{}", take.id)),
        "{}",
        take.file
    );
    assert!(env.take_file_exists(&after, take.id));
    assert!(own.is_file(), "the original is left alone");
    // Free: nothing asked, nothing billed.
    assert_eq!(env.image_requests().await, requests);
    assert_eq!(env.ledger(episode.id).len(), ledger);
    assert_eq!(env.load(episode.id), after);
}

#[tokio::test]
async fn a_file_that_is_not_an_image_is_refused_and_leaves_nothing_behind() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 0).id;
    let before = env.load(episode.id);
    let text = env.media.join("notes.png");
    std::fs::write(&text, "pas une image du tout").unwrap();
    let video = make_video(&env.media, "clip", 1.0, 360, 640, false);

    for (kind, file) in [
        (TakeKind::Keyframe, &text),
        (TakeKind::Keyframe, &video),
        (TakeKind::Video, &text),
    ] {
        let error = env
            .engine
            .take_import(env.series.id, episode.id, shot_id, kind, file)
            .await
            .map(drop)
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{kind:?} {file:?}");
    }
    // Only a key image or a clip can be imported, and only for a shot of the episode.
    for kind in [TakeKind::Voice, TakeKind::LipSync, TakeKind::Music] {
        let error = env
            .engine
            .take_import(env.series.id, episode.id, shot_id, kind, &env.new_png("x"))
            .await
            .map(drop)
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{kind:?}");
        assert_eq!(error.i18n_key, "errors.takeImport.kindNotSupported");
    }
    let error = env
        .engine
        .take_import(
            env.series.id,
            episode.id,
            ShotId::new(),
            TakeKind::Keyframe,
            &env.new_png("y"),
        )
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert_eq!(env.load(episode.id), before);
    let leftovers = std::fs::read_dir(
        env.engine
            .locate_episode(env.series.id, episode.id)
            .unwrap()
            .1
            .takes_dir(shot_id),
    )
    .unwrap()
    .count();
    assert_eq!(leftovers, 2, "a voice and a key image: no stray copy");
}

#[tokio::test]
async fn an_imported_clip_replaces_the_video_step_of_its_shot() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let estimate_before = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(estimate_before, env.video_and_lipsync_cost(&episode));
    assert!(estimate_before.micros() > 0);

    // The clip of a shot with a line (the lip-sync stays: the line is spoken on screen).
    let (video, lipsync) = (env.model(Capability::Video), env.model(Capability::LipSync));
    let with_line = shot_of(&episode, 0);
    let clip = make_video(&env.media, "mon-clip", 3.0, 360, 640, true);
    let after = env
        .engine
        .take_import(
            env.series.id,
            episode.id,
            with_line.id,
            TakeKind::Video,
            &clip,
        )
        .await
        .unwrap();
    let take = after
        .shot(with_line.id)
        .unwrap()
        .active_take(TakeKind::Video)
        .unwrap();
    assert_eq!(take.origin, TakeOrigin::Imported);
    assert_eq!(take.cost, tc_domain::TakeCost::ZERO);
    assert!(
        take.media
            .duration_s
            .is_some_and(|d| (2.5..3.5).contains(&d)),
        "{:?}",
        take.media
    );
    assert_eq!(
        (take.media.width, take.media.height),
        (Some(360), Some(640))
    );
    assert!(take.file.as_str().ends_with(".mp4"), "{}", take.file);

    let estimate_after = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    let clip_cost = estimate(
        &video,
        &EstimateInput::for_seconds(effective_duration_s(
            &video,
            f64::from(with_line.planned_duration_s),
        )),
    );
    assert!(clip_cost.micros() > 0);
    assert_eq!(
        estimate_before.micros() - estimate_after.micros(),
        clip_cost.micros(),
        "the video of that shot is no longer to pay for, its lip-sync still is"
    );
    assert_eq!(estimate_after, env.video_and_lipsync_cost(&after));
    let _ = lipsync;

    // The clip of the silent shot: nothing is left to pay for that shot.
    let silent = shot_of(&episode, 2);
    let clip = make_video(&env.media, "mon-clip-2", 3.0, 360, 640, false);
    let after = env
        .engine
        .take_import(env.series.id, episode.id, silent.id, TakeKind::Video, &clip)
        .await
        .unwrap();
    let estimate_silent = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    assert!(estimate_silent < estimate_after);
    assert_eq!(estimate_silent, env.video_and_lipsync_cost(&after));
}

// ------------------------------------------- US4 scenario 5: validating the storyboard (pause 2)

#[tokio::test]
async fn the_storyboard_is_validated_once_the_video_cost_is_confirmed() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let hook = Arc::new(RecordingHook::default());
    env.engine
        .set_stage_hook(StageHook::StoryboardValidated, hook.clone());
    let cost = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(cost, env.video_and_lipsync_cost(&episode));

    // Not enough: refused, with the amount to confirm; nothing changed, nothing launched.
    let error = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::new(cost.micros() - 1))
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.storyboard.costNotConfirmed");
    assert_eq!(error.params["estimate"], json!(cost.micros()));
    assert_eq!(env.load(episode.id).stage, EpisodeStage::ScriptValidated);
    assert!(hook.calls.lock().unwrap().is_empty());
    let none = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::ZERO)
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(none.i18n_key, "errors.storyboard.costNotConfirmed");

    // The exact amount is enough.
    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, cost)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::StoryboardValidated);
    assert!(validation.next_step.is_ok());
    assert_eq!(
        env.load(episode.id).stage,
        EpisodeStage::StoryboardValidated
    );
    // The video step is launched after the validation was saved, once.
    assert_eq!(
        *hook.calls.lock().unwrap(),
        vec![(env.series.id, episode.id, EpisodeStage::StoryboardValidated)]
    );
    // And the pause is over: it cannot be validated twice.
    let error = env
        .engine
        .storyboard_validate(env.series.id, episode.id, cost)
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert_eq!(hook.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failing_video_step_does_not_undo_the_storyboard_validation() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let hook = Arc::new(RecordingHook {
        fail: true,
        ..RecordingHook::default()
    });
    env.engine
        .set_stage_hook(StageHook::StoryboardValidated, hook.clone());
    let cost = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();

    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::new(cost.micros() + 5))
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::StoryboardValidated);
    assert_eq!(validation.next_step.unwrap_err().i18n_key, "errors.test");
    assert_eq!(
        env.load(episode.id).stage,
        EpisodeStage::StoryboardValidated
    );
}

#[tokio::test]
async fn validating_without_a_video_step_registered_is_enough() {
    let env = Env::new().await;
    // `register_pipeline_handlers` plugs the video step in (tests/pipeline_video.rs): unplug it.
    env.engine.clear_stage_hook(StageHook::StoryboardValidated);
    let episode = env.completed().await;
    let cost = env
        .engine
        .storyboard_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    let validation = env
        .engine
        .storyboard_validate(env.series.id, episode.id, cost)
        .await
        .unwrap();
    assert!(validation.next_step.is_ok());
}

#[tokio::test]
async fn the_storyboard_needs_an_active_voice_and_key_image_for_every_shot() {
    let env = Env::new().await;
    // Validated, nothing generated (the hook did not run: the episode was stored as validated).
    let episode = env.validated(3);
    let rich = UsdMicros::from_dollars(1000);

    let error = env
        .engine
        .storyboard_validate(env.series.id, episode.id, rich)
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    let listed = violations(&error);
    for expected in [
        ("script.shots[0].voice", "voice.missing"),
        ("script.shots[0].keyframe", "keyframe.missing"),
        ("script.shots[1].voice", "voice.missing"),
        ("script.shots[1].keyframe", "keyframe.missing"),
        ("script.shots[2].keyframe", "keyframe.missing"),
    ] {
        assert!(
            listed
                .iter()
                .any(|(p, c)| (p.as_str(), c.as_str()) == expected),
            "{expected:?} is missing from {listed:?}"
        );
    }
    assert!(
        !listed.iter().any(|(p, _)| p == "script.shots[2].voice"),
        "a silent shot has no voice to wait for: {listed:?}"
    );
    assert_eq!(env.load(episode.id).stage, EpisodeStage::ScriptValidated);

    // The user's own clip stands in for the key image of its shot (FR-019a).
    let clip = make_video(&env.media, "clip-muet", 3.0, 360, 640, false);
    env.engine
        .take_import(
            env.series.id,
            episode.id,
            shot_of(&episode, 2).id,
            TakeKind::Video,
            &clip,
        )
        .await
        .unwrap();
    let error = env
        .engine
        .storyboard_validate(env.series.id, episode.id, rich)
        .await
        .map(drop)
        .unwrap_err();
    assert!(
        !violations(&error)
            .iter()
            .any(|(path, _)| path.starts_with("script.shots[2]")),
        "{:?}",
        violations(&error)
    );
}

#[tokio::test]
async fn a_voice_that_is_out_of_date_is_not_accepted() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let shot_id = shot_of(&episode, 0).id;
    env.engine
        .with_episode(env.series.id, episode.id, move |_, episode| {
            episode
                .shot_mut(shot_id)
                .unwrap()
                .stale
                .set(TakeKind::Voice, true);
            Ok(())
        })
        .await
        .unwrap();

    let error = env
        .engine
        .storyboard_validate(env.series.id, episode.id, UsdMicros::from_dollars(1000))
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(
        violations(&error),
        vec![("script.shots[0].voice".to_owned(), "voice.stale".to_owned())]
    );
}

// ------------------------------------------- unlocking the script and generating again (FR-020)

#[tokio::test]
async fn a_stale_element_is_the_only_one_generated_again() {
    let env = Env::new().await;
    let episode = env.completed().await;
    let (shot0, shot1) = (shot_of(&episode, 0).id, shot_of(&episode, 1).id);
    let (images, voices) = (env.image_requests().await, env.spoken().await.len());
    // The user edited the picture of shot 0 and the line of shot 1 (what `script_update` flags).
    env.engine
        .with_episode(env.series.id, episode.id, move |_, episode| {
            let picture = episode.shot_mut(shot0).unwrap();
            picture.visual_description = "Mr Lonely, cette fois de dos.".to_owned();
            picture.stale.set(TakeKind::Keyframe, true);
            let shot = episode.shot_mut(shot1).unwrap();
            shot.stale.set(TakeKind::Voice, true);
            shot.line.as_mut().unwrap().text = "Le rose, c'est une attitude.".to_owned();
            Ok(())
        })
        .await
        .unwrap();
    env.say("Le rose, c'est une attitude.", 2.0).await;

    let launched = env
        .engine
        .storyboard_generate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(launched.len(), 2, "{launched:?}");
    env.wait_for_storyboard(episode.id).await;
    // The picture of shot 0 once, the voice of shot 1 and, since it follows its voice, nothing
    // for its key image (it is not stale).
    assert_eq!(env.image_requests().await, images + 1);
    assert_eq!(env.spoken().await.len(), voices + 1);
    let after = env.load(episode.id);
    assert!(!after.shot(shot0).unwrap().stale.get(TakeKind::Keyframe));
    assert!(!after.shot(shot1).unwrap().stale.get(TakeKind::Voice));
    // The new take replaced the stale one as the one in use; the old one is kept.
    assert_eq!(
        after
            .shot(shot0)
            .unwrap()
            .takes_of(TakeKind::Keyframe)
            .len(),
        2
    );
    assert_ne!(
        after.shot(shot0).unwrap().active.get(TakeKind::Keyframe),
        shot_of(&episode, 0).active.get(TakeKind::Keyframe)
    );
}

// ------------------------------------------------ a voice bound to its model (FR-040, T077)

/// A voice model of ElevenLabs that is not the default one.
const BOUND_MODEL: &str = "eleven_flash_v2_5";
/// Another one, for the model of the episode.
const EPISODE_MODEL: &str = "eleven_v3";

fn eleven_model(model_id: &str) -> ModelRef {
    ModelRef::new(provider("elevenlabs"), model_id)
}

/// Binds the voice of the character `name` to the catalog model `model_id` of its provider.
fn bind_voice(series: &mut Series, name: &str, model_id: &str) {
    let voice = series
        .characters
        .iter_mut()
        .find(|character| character.name == name)
        .and_then(|character| character.voice.as_mut())
        .unwrap_or_else(|| panic!("{name} has no voice"));
    voice.model = Some(model_id.to_owned());
}

/// The text of the line of the shot `index`.
fn line_of(episode: &Episode, index: usize) -> String {
    shot_of(episode, index).line.as_ref().unwrap().text.clone()
}

#[tokio::test]
async fn a_voice_bound_to_a_model_is_always_spoken_by_that_model_whatever_the_episode_chose() {
    let env = Env::build(|series| bind_voice(series, "Bleu", BOUND_MODEL)).await;
    // The episode chose another voice model: it holds for the voices that are not bound.
    let mut draft = TestEpisode::script_draft(&env.series, 4).episode;
    draft
        .stage_models
        .insert(Capability::Voice, eleven_model(EPISODE_MODEL));
    let draft = env.store(draft);
    env.say_lines(&draft, &[2.0, 3.0, 5.0]).await;

    let validation = env
        .engine
        .script_validate(env.series.id, draft.id)
        .await
        .unwrap();
    assert!(validation.next_step.is_ok(), "{:?}", validation.next_step);
    env.wait_for_storyboard(draft.id).await;

    let spoken = env.spoken_with().await;
    assert_eq!(spoken.len(), 3, "{spoken:?}");
    // Shot 0 is Mr Lonely (not bound): the model of the episode. Shots 1 and 3 are Bleu.
    for (index, model) in [(0, EPISODE_MODEL), (1, BOUND_MODEL), (3, BOUND_MODEL)] {
        assert!(
            spoken.contains(&(line_of(&draft, index), model.to_owned())),
            "shot {index} should be spoken by {model}: {spoken:?}"
        );
    }
    let jobs = env.jobs_of(draft.id);
    let voice_models: Vec<&str> = jobs
        .iter()
        .filter(|job| job.capability == Capability::Voice)
        .map(|job| job.model.as_str())
        .collect();
    assert_eq!(
        voice_models.iter().filter(|m| **m == BOUND_MODEL).count(),
        2
    );
    assert_eq!(
        voice_models.iter().filter(|m| **m == EPISODE_MODEL).count(),
        1
    );
}

#[tokio::test]
async fn a_model_asked_for_that_is_not_the_one_of_the_voice_is_refused_before_anything_is_paid() {
    let env = Env::build(|series| bind_voice(series, "Bleu", BOUND_MODEL)).await;
    let episode = env.validated(4);
    let (mr_lonely_shot, bleu_shot) = (shot_of(&episode, 0).id, shot_of(&episode, 1).id);
    let default_model = env.engine.default_model(Capability::Voice).unwrap();
    assert_ne!(
        default_model.model, BOUND_MODEL,
        "the test needs two models"
    );

    // Bleu is bound to the Flash model: the default model, or any other, does not fit.
    for other in [default_model.clone(), eleven_model(EPISODE_MODEL)] {
        let error = env
            .engine
            .element_regenerate(
                env.series.id,
                episode.id,
                bleu_shot,
                TakeKind::Voice,
                None,
                Some(other.clone()),
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{error:?}");
        assert_eq!(error.i18n_key, "errors.voiceModelMismatch");
        assert_eq!(error.params["model"], format!("elevenlabs/{}", other.model));
        assert_eq!(error.params["provider"], "elevenlabs");
    }
    assert!(env.jobs_of(episode.id).is_empty(), "nothing was queued");
    assert!(env.ledger(episode.id).is_empty(), "nothing was paid");
    assert!(env.spoken().await.is_empty(), "nothing was sent");

    // The bound model itself is accepted, and is the one that speaks.
    let bleu_text = line_of(&episode, 1);
    env.say(&bleu_text, 2.0).await;
    let outcome = env
        .engine
        .element_regenerate(
            env.series.id,
            episode.id,
            bleu_shot,
            TakeKind::Voice,
            None,
            Some(eleven_model(BOUND_MODEL)),
        )
        .await
        .unwrap();
    assert!(outcome.job_id.is_some());
    env.wait_for_idle(episode.id).await;
    assert_eq!(
        env.spoken_with().await,
        [(bleu_text, BOUND_MODEL.to_owned())]
    );

    // A voice that is not bound keeps today's rule: any voice model of its provider.
    let lonely_text = line_of(&episode, 0);
    env.say(&lonely_text, 2.0).await;
    env.engine
        .element_regenerate(
            env.series.id,
            episode.id,
            mr_lonely_shot,
            TakeKind::Voice,
            None,
            Some(eleven_model(EPISODE_MODEL)),
        )
        .await
        .unwrap();
    env.wait_for_idle(episode.id).await;
    assert!(
        env.spoken_with()
            .await
            .contains(&(lonely_text.clone(), EPISODE_MODEL.to_owned()))
    );
    // Without a request, the default model of the step speaks for a voice that is not bound.
    let again = format!("{lonely_text} Vraiment.");
    env.say(&again, 2.0).await;
    env.engine
        .element_regenerate(
            env.series.id,
            episode.id,
            mr_lonely_shot,
            TakeKind::Voice,
            Some(again.clone()),
            None,
        )
        .await
        .unwrap();
    env.wait_for_idle(episode.id).await;
    assert!(
        env.spoken_with()
            .await
            .contains(&(again, default_model.model.clone()))
    );
}

#[tokio::test]
async fn a_voice_bound_to_a_model_the_catalog_does_not_have_is_refused_clearly() {
    for unknown in ["no-such-model", "music_v2_5"] {
        // The second one exists, but it is not a voice model.
        let env = Env::build(|series| bind_voice(series, "Bleu", unknown)).await;
        let episode = env.validated(4);

        let error = env
            .engine
            .element_regenerate(
                env.series.id,
                episode.id,
                shot_of(&episode, 1).id,
                TakeKind::Voice,
                None,
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{unknown}: {error:?}");
        assert_eq!(error.i18n_key, "errors.noVoiceModel", "{unknown}");
        assert_eq!(error.params["provider"], "elevenlabs");
        assert_eq!(error.params["model"], unknown);
        assert!(env.jobs_of(episode.id).is_empty(), "nothing was queued");

        // Launching the storyboard names the problem too, and starts nothing: the voice of
        // Mr Lonely (shot 0, which comes first) is not paid for when Bleu's cannot be made.
        let error = env
            .engine
            .storyboard_generate(env.series.id, episode.id)
            .await
            .unwrap_err();
        assert_eq!(error.i18n_key, "errors.noVoiceModel", "{unknown}");
        assert!(
            env.jobs_of(episode.id).is_empty(),
            "{unknown}: nothing queued"
        );
        assert!(env.spoken().await.is_empty());
    }
}

#[tokio::test]
async fn the_estimate_prices_a_bound_voice_with_its_own_model() {
    let env = Env::build(|series| bind_voice(series, "Bleu", BOUND_MODEL)).await;
    let episode = env.validated(4);

    let estimated = env
        .engine
        .episode_estimate(env.series.id, episode.id)
        .await
        .unwrap()
        .by_capability[&Capability::Voice];

    let price = |model: &ModelRef, text: &str| {
        let spec = env.engine.catalog().get(model).unwrap();
        let chars = u32::try_from(text.chars().count()).unwrap();
        estimate(spec, &EstimateInput::for_chars(chars))
    };
    let default_model = env.engine.default_model(Capability::Voice).unwrap();
    let expected = price(&default_model, &line_of(&episode, 0))
        .saturating_add(price(&eleven_model(BOUND_MODEL), &line_of(&episode, 1)))
        .saturating_add(price(&eleven_model(BOUND_MODEL), &line_of(&episode, 3)));
    assert_eq!(estimated, expected);
    let all_default = [0, 1, 3]
        .into_iter()
        .map(|index| price(&default_model, &line_of(&episode, index)))
        .fold(UsdMicros::ZERO, UsdMicros::saturating_add);
    assert!(estimated < all_default, "Flash is cheaper than the default");
}
