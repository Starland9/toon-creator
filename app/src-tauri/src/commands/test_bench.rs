//! A bench for the tests of the commands that need a working pipeline: an engine over a temporary
//! workspace with Mr Lonely's series, the real ElevenLabs and fal adapters pointed at wiremock
//! servers (nothing is paid, constitution IV), an in-memory keychain, and the pipeline handlers
//! and the job runner started the way the shell starts them ([`start_background`]).
//!
//! The tests that use it make real media (ffmpeg), as the engine's own pipeline tests do.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use secrecy::SecretString;
use serde_json::{Value, json};
use tc_domain::{Capability, Episode, EpisodeId, Series, StageAction, TakeKind};
use tc_engine::pipeline::register_pipeline_handlers;
use tc_engine::{Engine, EngineConfig, JobTiming, RecordingSink};
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::db::{JobFilter, JobRecord, JobState};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::media::{AudioFormat, make_audio, make_png, make_video};
use tc_testkit::mock::{MockProvider, MockProviders, tts_with_timestamps_body};
use wiremock::matchers::{body_partial_json, header_exists, method, path_regex};
use wiremock::{Mock, ResponseTemplate};

use crate::state::{start_background, stop_background};

const PATIENCE: Duration = Duration::from_secs(60);
const TEST_KEY: &str = "sk-test-command-bench-0123456789";
/// The jobs that hold money: queued, in flight, or waiting for the user.
pub const PENDING: [JobState; 6] = [
    JobState::Queued,
    JobState::Submitting,
    JobState::Submitted,
    JobState::Running,
    JobState::Downloading,
    JobState::NeedsAttention,
];

/// Polls `check` until it answers, or panics after [`PATIENCE`].
pub async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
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

/// An engine, its mocked services and a series.
pub struct Bench {
    pub engine: Arc<Engine>,
    pub sink: Arc<RecordingSink>,
    pub mocks: MockProviders,
    pub series: Series,
    /// Where the test media (voices, images, clips) are made.
    media: PathBuf,
    counter: AtomicUsize,
    _tmp: tempfile::TempDir,
}

impl Bench {
    /// The job runner is running.
    pub async fn new() -> Self {
        Self::open(true).await
    }

    /// The pipeline handlers are registered but the job runner is **not** started: a job that
    /// is queued stays queued.
    pub async fn without_runner() -> Self {
        Self::open(false).await
    }

    async fn open(run_jobs: bool) -> Self {
        assert!(
            tc_testkit::media::ffmpeg_available(),
            "these tests make real media: ffmpeg and ffprobe must be installed"
        );
        let tmp = tempfile::tempdir().expect("temp dir");
        let secrets = Arc::new(MemoryStore::new());
        for service in ["openrouter", "elevenlabs", "fal"] {
            secrets
                .set(service, SecretString::from(TEST_KEY))
                .await
                .expect("store the key");
        }
        let sink = Arc::new(RecordingSink::new());
        let mocks = MockProviders::start().await;
        let engine = Engine::open(EngineConfig {
            workspace_dir: tmp.path().join("workspace"),
            secret_store: secrets,
            registry: mocks.registry(),
            event_sink: sink.clone(),
            catalog_override: None,
        })
        .await
        .expect("engine");
        engine.set_job_timing(fast_timing());

        let sample = TestSeries::mr_lonely();
        let mut series = sample.series.clone();
        // No music file on disk: the music rotation is not under test here.
        series.background_music.clear();
        let handle = SeriesRepo::new(engine.workspace())
            .create(&series)
            .expect("series");
        // The images a key image carries as references (characters, sets, style).
        for asset in &sample.assets {
            let path = asset.path.as_str();
            if ["characters/", "sets/", "style/"]
                .iter()
                .any(|prefix| path.starts_with(prefix))
            {
                asset.write_into(&handle.dir).expect("reference image");
            }
        }
        let media = tmp.path().join("media");
        std::fs::create_dir_all(&media).expect("media dir");

        // fal: the uploads, and the image queue answering with a picture.
        mocks.mount_fal_upload_ok().await;
        let frame = make_png(&media, "generated", 360, 640, [200, 60, 90]);
        mocks
            .mount_media_file("/out/generated.png", std::fs::read(frame).expect("png"))
            .await;
        let image_endpoint = model_id(&engine, Capability::Image);
        mocks
            .mount_fal_queue_success(
                &image_endpoint,
                json!({"images": [{"url": mocks.media_url("/out/generated.png")}]}),
            )
            .await;

        if run_jobs {
            start_background(&engine).await.expect("jobs");
        } else {
            register_pipeline_handlers(&engine);
        }
        Self {
            engine,
            sink,
            mocks,
            series,
            media,
            counter: AtomicUsize::new(0),
            _tmp: tmp,
        }
    }

    pub async fn stop(&self) {
        stop_background(&self.engine).await;
    }

    fn next(&self) -> usize {
        self.counter.fetch_add(1, Ordering::SeqCst)
    }

    /// Where the test can make files of its own (an image to import...).
    pub fn media_dir(&self) -> &Path {
        &self.media
    }

    /// A PNG to import.
    pub fn png(&self, name: &str) -> PathBuf {
        make_png(&self.media, name, 720, 1280, [10, 120, 200])
    }

    /// A clip to import.
    pub fn clip(&self, name: &str) -> PathBuf {
        make_video(&self.media, name, 2.0, 360, 640, false)
    }

    /// A stored episode whose script is validated, nothing launched (no hook ran).
    pub fn store_validated(&self, n_shots: usize) -> Episode {
        self.store_validated_with(n_shots, |_| {})
    }

    /// [`store_validated`](Self::store_validated) after `edit` changed the episode.
    pub fn store_validated_with(&self, n_shots: usize, edit: impl FnOnce(&mut Episode)) -> Episode {
        let mut episode = TestEpisode::script_draft(&self.series, n_shots).episode;
        episode
            .apply(StageAction::ValidateScript)
            .expect("validate");
        edit(&mut episode);
        self.store(&episode);
        episode
    }

    /// A stored episode with a complete storyboard (its take files on disk), ready for the
    /// second pause.
    pub fn store_storyboard(&self, n_shots: usize) -> Episode {
        self.store_storyboard_with(n_shots, |_| {})
    }

    /// [`store_storyboard`](Self::store_storyboard) after `edit` changed the episode.
    pub fn store_storyboard_with(
        &self,
        n_shots: usize,
        edit: impl FnOnce(&mut Episode),
    ) -> Episode {
        let mut ready = TestEpisode::storyboard_ready(&self.series, n_shots);
        edit(&mut ready.episode);
        let handle = self.store(&ready.episode);
        for asset in &ready.assets {
            asset.write_into(&handle.dir).expect("take file");
        }
        ready.episode
    }

    fn store(&self, episode: &Episode) -> tc_store::EpisodeHandle {
        let series = SeriesRepo::new(self.engine.workspace())
            .find(self.series.id)
            .expect("series folder");
        EpisodeRepo::new(self.engine.workspace())
            .create(&series, episode)
            .expect("episode")
    }

    pub fn load(&self, id: EpisodeId) -> Episode {
        self.engine
            .load_episode(self.series.id, id)
            .expect("episode")
    }

    pub fn jobs_of(&self, id: EpisodeId) -> Vec<JobRecord> {
        self.engine
            .db()
            .list_jobs(&JobFilter::episode(id))
            .expect("jobs")
    }

    pub fn pending_jobs(&self, id: EpisodeId) -> usize {
        self.engine
            .db()
            .list_jobs(&JobFilter::episode(id).in_states(&PENDING))
            .expect("jobs")
            .len()
    }

    /// How many ledger rows the episode has for `capability`.
    pub fn billed(&self, id: EpisodeId, capability: Capability) -> usize {
        self.engine
            .db()
            .entries_for_episode(id)
            .expect("ledger")
            .iter()
            .filter(|entry| entry.capability == capability)
            .count()
    }

    /// Mounts the voice of `text`: an mp3 of `secs` seconds, with the alignment of the text.
    pub async fn say(&self, text: &str, secs: f32) {
        let name = format!("voice-{}", self.next());
        let audio =
            std::fs::read(make_audio(&self.media, &name, secs, AudioFormat::Mp3)).expect("mp3");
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

    /// Mounts the voice of every line of `episode`.
    pub async fn say_lines(&self, episode: &Episode) {
        for shot in episode.shots() {
            if let Some(line) = &shot.line {
                self.say(&line.text, 1.2).await;
            }
        }
    }

    /// Mounts the video queue (and the lip-sync queue) with a clip as the result.
    pub async fn mount_video(&self) {
        let clip = make_video(&self.media, "clip", 2.0, 360, 640, false);
        self.mocks
            .mount_media_file("/out/clip.mp4", std::fs::read(clip).expect("mp4"))
            .await;
        let result: Value = json!({"video": {"url": self.mocks.media_url("/out/clip.mp4")}});
        for capability in [Capability::Video, Capability::LipSync] {
            let endpoint = model_id(&self.engine, capability);
            self.mocks
                .mount_fal_queue_success(&endpoint, result.clone())
                .await;
        }
    }

    /// Waits until every shot has what the storyboard needs and the queue is idle.
    pub async fn wait_for_storyboard(&self, id: EpisodeId) -> Episode {
        eventually("a complete storyboard", || {
            let episode = self.load(id);
            let complete = episode.shots().iter().all(|shot| {
                shot.active_take(TakeKind::Keyframe).is_some()
                    && (shot.line.is_none() || shot.active_take(TakeKind::Voice).is_some())
            });
            (complete && self.pending_jobs(id) == 0).then_some(episode)
        })
        .await
    }

    /// Waits until no job of the episode is pending.
    pub async fn wait_for_idle(&self, id: EpisodeId) {
        eventually("an idle queue", || {
            (self.pending_jobs(id) == 0).then_some(())
        })
        .await;
    }
}

/// The default model of `capability` in the catalog: no model name is written in the tests.
fn model_id(engine: &Engine, capability: Capability) -> String {
    engine
        .catalog()
        .default_for(capability)
        .unwrap_or_else(|| panic!("the catalog has a default {capability} model"))
        .model_id
        .clone()
}
