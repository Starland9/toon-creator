//! Fixtures of the job queue tests (T023): an engine over a temporary workspace with a series and
//! an episode of `tc-testkit`, fake providers (no network, nothing paid), and a wiremock server
//! that serves the "generated" media.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::SecretString;
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{Capability, Episode, JobId, ProviderId, Series, ShotId, TakeKind, UsdMicros};
use tc_engine::{
    AppError, Engine, EngineConfig, EngineEvent, JobCompletionHandler, JobContext, JobFailure,
    JobResult, JobSpec, JobTarget, JobTiming, RecordingSink,
};
use tc_providers::fake::{FakeAdapter, url_output};
use tc_providers::{
    AccountStatus, CallCtx, GenRequest, HttpClient, ImageRequest, PollOutcome, ProviderAdapter,
    ProviderError, ProviderErrorKind, ProviderRegistry, RemoteHandle, SfxRequest, Submission,
    TextRequest, VoiceRequest,
};
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::db::{JobRecord, JobState, LedgerEntry};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The key stored for every provider: it must never appear in a job row, an event or a file.
pub const TEST_KEY: &str = "sk-test-job-queue-0123456789abcdef";

/// How long a test waits for something that must happen (generous: the delays are milliseconds).
pub const PATIENCE: Duration = Duration::from_secs(20);

/// Delays of a few milliseconds, the same rules as the specification.
pub fn fast_timing() -> JobTiming {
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

fn id(provider: &str) -> ProviderId {
    ProviderId::new(provider).unwrap()
}

/// A tiny file that starts like a PNG (the engine checks the real type of what it downloads).
pub fn fake_png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&[7_u8; 64]);
    bytes
}

/// A tiny file that starts like an MP3 with an ID3 tag.
pub fn fake_mp3() -> Vec<u8> {
    let mut bytes = b"ID3\x04\0\0\0\0\0\0".to_vec();
    bytes.extend_from_slice(&[3_u8; 64]);
    bytes
}

/// An engine, its fake providers and a series with an episode of three shots.
pub struct JobEnv {
    pub engine: Arc<Engine>,
    pub sink: Arc<RecordingSink>,
    pub secrets: Arc<MemoryStore>,
    /// The scripted `fal` provider (`Image`, `Video`, `LipSync`, `Music`, `Sfx`).
    pub fal: Arc<FakeAdapter>,
    /// The scripted `elevenlabs` provider (`Voice`, `Music`, `Sfx`).
    pub eleven: Arc<FakeAdapter>,
    /// The scripted `openrouter` provider (`Text`).
    pub router: Arc<FakeAdapter>,
    /// Serves the generated media at `/media/<name>`.
    pub media: MockServer,
    pub series: Series,
    pub episode: Episode,
    pub tmp: tempfile::TempDir,
}

fn fakes() -> (Arc<FakeAdapter>, Arc<FakeAdapter>, Arc<FakeAdapter>) {
    (
        Arc::new(FakeAdapter::new(
            id("fal"),
            &[
                Capability::Image,
                Capability::Video,
                Capability::LipSync,
                Capability::Music,
                Capability::Sfx,
            ],
        )),
        Arc::new(FakeAdapter::new(
            id("elevenlabs"),
            &[Capability::Voice, Capability::Music, Capability::Sfx],
        )),
        Arc::new(FakeAdapter::new(id("openrouter"), &[Capability::Text])),
    )
}

async fn open_engine(
    workspace: PathBuf,
    secrets: &Arc<MemoryStore>,
    sink: &Arc<RecordingSink>,
    providers: &[Arc<dyn ProviderAdapter>],
) -> Arc<Engine> {
    let mut registry = ProviderRegistry::new();
    for adapter in providers {
        registry.register(adapter.clone());
    }
    let engine = Engine::open(EngineConfig {
        workspace_dir: workspace,
        secret_store: secrets.clone(),
        registry,
        event_sink: sink.clone(),
        catalog_override: None,
    })
    .await
    .unwrap();
    engine.set_job_timing(fast_timing());
    engine
}

impl JobEnv {
    /// A 25 dollar episode.
    pub async fn new() -> Self {
        Self::with_cap(UsdMicros::from_dollars(25)).await
    }

    /// An episode with this budget cap.
    pub async fn with_cap(cap: UsdMicros) -> Self {
        let (fal, eleven, router) = fakes();
        Self::open(cap, fal.clone(), fal, eleven, router).await
    }

    /// Like [`new`](Self::new), but `fal` is served by `adapter` (the scripted `self.fal` stays
    /// unused).
    pub async fn with_fal(adapter: Arc<dyn ProviderAdapter>) -> Self {
        let (fal, eleven, router) = fakes();
        Self::open(UsdMicros::from_dollars(25), adapter, fal, eleven, router).await
    }

    async fn open(
        cap: UsdMicros,
        fal_adapter: Arc<dyn ProviderAdapter>,
        fal: Arc<FakeAdapter>,
        eleven: Arc<FakeAdapter>,
        router: Arc<FakeAdapter>,
    ) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::new());
        for provider in ["fal", "elevenlabs", "openrouter"] {
            secrets
                .set(provider, SecretString::from(TEST_KEY))
                .await
                .unwrap();
        }
        let sink = Arc::new(RecordingSink::new());
        let engine = open_engine(
            tmp.path().join("workspace"),
            &secrets,
            &sink,
            &[fal_adapter, eleven.clone(), router.clone()],
        )
        .await;

        let series = TestSeries::mr_lonely().series;
        let series_handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
        let mut episode = TestEpisode::script_draft(&series, 3).episode;
        episode.budget_cap = cap;
        EpisodeRepo::new(engine.workspace())
            .create(&series_handle, &episode)
            .unwrap();

        Self {
            engine,
            sink,
            secrets,
            fal,
            eleven,
            router,
            media: MockServer::start().await,
            series,
            episode,
            tmp,
        }
    }

    /// "Restarts the application": stops the queue, closes the engine and opens a new one on the
    /// same workspace, with fresh fake providers and an empty event log. The series, the episode,
    /// the database and the media server are the same.
    pub async fn restart(self) -> Self {
        let Self {
            engine,
            secrets,
            media,
            series,
            episode,
            tmp,
            ..
        } = self;
        let workspace = engine.workspace_root().to_owned();
        engine.stop_jobs().await;
        drop(engine);
        let (fal, eleven, router) = fakes();
        let sink = Arc::new(RecordingSink::new());
        let engine = open_engine(
            workspace,
            &secrets,
            &sink,
            &[fal.clone(), eleven.clone(), router.clone()],
        )
        .await;
        Self {
            engine,
            sink,
            secrets,
            fal,
            eleven,
            router,
            media,
            series,
            episode,
            tmp,
        }
    }

    // ------------------------------------------------------------------------------- media

    /// Serves `bytes` at `/media/<name>` and returns its URL.
    pub async fn serve(&self, name: &str, bytes: Vec<u8>, content_type: &str) -> String {
        Mock::given(method("GET"))
            .and(path(format!("/media/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_raw(bytes, content_type))
            .mount(&self.media)
            .await;
        self.media_url(name)
    }

    /// Serves a PNG at `/media/<name>` and returns its URL.
    pub async fn serve_png(&self, name: &str) -> String {
        self.serve(name, fake_png(), "image/png").await
    }

    /// The URL of `/media/<name>`.
    pub fn media_url(&self, name: &str) -> String {
        format!("{}/media/{name}", self.media.uri())
    }

    /// How many times `/media/<name>` was requested.
    pub async fn media_hits(&self, name: &str) -> usize {
        let wanted = format!("/media/{name}");
        self.media
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|request| request.url.path() == wanted)
            .count()
    }

    // -------------------------------------------------------------------------------- specs

    /// The model the catalog proposes for `capability`.
    pub fn model(&self, capability: Capability) -> ModelSpec {
        self.engine
            .catalog()
            .default_for(capability)
            .expect("the catalog has a default model for every capability")
            .clone()
    }

    /// The id of the shot at `index`.
    pub fn shot_id(&self, index: usize) -> ShotId {
        self.episode.script.as_ref().unwrap().shots[index].id
    }

    /// A key image job for the shot at `index`; the prompt makes the request unique.
    pub fn keyframe_spec(&self, index: usize, prompt: &str) -> JobSpec {
        JobSpec {
            series_id: self.series.id,
            episode_id: self.episode.id,
            target: JobTarget::ShotTake {
                shot_id: self.shot_id(index),
                kind: TakeKind::Keyframe,
            },
            model: self.model(Capability::Image).model_ref(),
            request: GenRequest::Image(ImageRequest {
                prompt: prompt.to_owned(),
                references: Vec::new(),
                aspect_ratio: "9:16".to_owned(),
                seed: None,
            }),
            estimate_input: EstimateInput::for_images(1, 0),
            prompt_override: None,
        }
    }

    /// A voice job for the shot at `index`.
    pub fn voice_spec(&self, index: usize, text: &str) -> JobSpec {
        JobSpec {
            series_id: self.series.id,
            episode_id: self.episode.id,
            target: JobTarget::ShotTake {
                shot_id: self.shot_id(index),
                kind: TakeKind::Voice,
            },
            model: self.model(Capability::Voice).model_ref(),
            request: GenRequest::Voice(VoiceRequest {
                voice_id: "voice-1".to_owned(),
                text: text.to_owned(),
                settings: tc_domain::VoiceSettings::default(),
                language: tc_domain::LanguageTag::default(),
            }),
            estimate_input: EstimateInput::for_chars(u32::try_from(text.len()).unwrap()),
            prompt_override: None,
        }
    }

    /// The script job of the episode.
    pub fn script_spec(&self, user: &str) -> JobSpec {
        JobSpec {
            series_id: self.series.id,
            episode_id: self.episode.id,
            target: JobTarget::EpisodeScript,
            model: self.model(Capability::Text).model_ref(),
            request: GenRequest::Text(TextRequest {
                system: "You write scripts.".to_owned(),
                user: user.to_owned(),
                schema_name: "script".to_owned(),
                json_schema: serde_json::json!({"type": "object"}),
                max_output_tokens: 1000,
            }),
            estimate_input: EstimateInput::for_tokens(500, None),
            prompt_override: None,
        }
    }

    /// A sound effect job stored in the `media/` folder of the episode.
    pub fn sfx_spec(&self, prompt: &str) -> JobSpec {
        JobSpec {
            series_id: self.series.id,
            episode_id: self.episode.id,
            target: JobTarget::EpisodeMedia {
                kind: TakeKind::Sfx,
                shot_id: None,
                at_s: None,
            },
            model: self.model(Capability::Sfx).model_ref(),
            request: GenRequest::Sfx(SfxRequest {
                prompt: prompt.to_owned(),
                duration_s: 2.0,
            }),
            estimate_input: EstimateInput::for_seconds(2.0),
            prompt_override: None,
        }
    }

    /// What `spec` is estimated to cost (the catalog price, not a constant of the test).
    pub fn estimate(&self, spec: &JobSpec) -> UsdMicros {
        let model = self.engine.catalog().get(&spec.model).unwrap();
        tc_catalog::estimate(model, &spec.estimate_input)
    }

    // ------------------------------------------------------------------------------ observing

    /// The job, as stored.
    pub fn job(&self, id: JobId) -> JobRecord {
        self.engine
            .db()
            .get_job(id)
            .unwrap()
            .expect("the job exists")
    }

    /// Waits until `condition` holds for the job; panics (with the job) after [`PATIENCE`].
    pub async fn wait_for(
        &self,
        id: JobId,
        what: &str,
        condition: impl Fn(&JobRecord) -> bool,
    ) -> JobRecord {
        let started = Instant::now();
        loop {
            let job = self.job(id);
            if condition(&job) {
                return job;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "timed out waiting for {what}; the job is {job:#?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Waits until the job is in `state`, and until the UI has been told (the event follows the
    /// write by a hair).
    pub async fn wait_state(&self, id: JobId, state: JobState) -> JobRecord {
        let job = self
            .wait_for(id, &format!("state {state}"), |job| job.state == state)
            .await;
        let started = Instant::now();
        while !self.announced_states(id).contains(&state) {
            assert!(
                started.elapsed() < PATIENCE,
                "the event of {state} was never announced"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        job
    }

    /// Waits until `condition` holds (a count of calls, a file...).
    pub async fn wait_until(&self, what: &str, condition: impl Fn() -> bool) {
        let started = Instant::now();
        while !condition() {
            assert!(started.elapsed() < PATIENCE, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Lets the queue run for a while, to prove that something does **not** happen.
    pub async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    /// The states the job went through, as announced by `job://updated` (consecutive repeats
    /// removed).
    pub fn announced_states(&self, id: JobId) -> Vec<JobState> {
        let mut states: Vec<JobState> = Vec::new();
        for event in self.sink.events() {
            if let EngineEvent::JobUpdated(job) = event
                && job.id == id
                && states.last() != Some(&job.state)
            {
                states.push(job.state);
            }
        }
        states
    }

    /// The episode as it is on disk now.
    pub fn episode_on_disk(&self) -> Episode {
        self.engine
            .load_episode(self.series.id, self.episode.id)
            .unwrap()
    }

    /// The ledger of the episode.
    pub fn ledger(&self) -> Vec<LedgerEntry> {
        self.engine
            .db()
            .entries_for_episode(self.episode.id)
            .unwrap()
    }

    /// `reserved(ep)`.
    pub fn reserved(&self) -> UsdMicros {
        self.engine
            .db()
            .reserved_for_episode(self.episode.id)
            .unwrap()
    }

    /// The file names in `takes/<shotId>/`, sorted.
    pub fn take_files(&self, index: usize) -> Vec<String> {
        let (_, episode) = self
            .engine
            .locate_episode(self.series.id, self.episode.id)
            .unwrap();
        let dir = episode.takes_dir(self.shot_id(index));
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// The folder of the episode.
    pub fn episode_dir(&self) -> PathBuf {
        self.engine
            .locate_episode(self.series.id, self.episode.id)
            .unwrap()
            .1
            .dir
    }
}

/// `ProviderError` shorthands.
pub fn error(kind: ProviderErrorKind, message: &str) -> ProviderError {
    ProviderError::new(kind, message)
}

/// A provider that holds every submission for a while and records how many run at once.
pub struct SlowAdapter {
    pub delay: Duration,
    pub url: Mutex<String>,
    pub current: AtomicUsize,
    pub peak: AtomicUsize,
    pub calls: AtomicUsize,
}

impl SlowAdapter {
    pub fn new(delay: Duration) -> Self {
        Self {
            delay,
            url: Mutex::new(String::new()),
            current: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
        }
    }

    /// The URL every submission "generates".
    pub fn set_url(&self, url: String) {
        *self.url.lock().unwrap_or_else(PoisonError::into_inner) = url;
    }
}

#[async_trait]
impl ProviderAdapter for SlowAdapter {
    fn id(&self) -> ProviderId {
        id("fal")
    }

    fn capabilities(&self) -> &'static [Capability] {
        &[Capability::Image]
    }

    async fn verify_key(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError> {
        Ok(AccountStatus::default())
    }

    async fn submit(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let now = self.current.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.current.fetch_sub(1, Ordering::SeqCst);
        let url = self
            .url
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Ok(Submission::Completed(url_output(&url)))
    }

    async fn poll(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        Err(error(ProviderErrorKind::Unknown, "synchronous provider"))
    }

    async fn cancel(
        &self,
        _ctx: &CallCtx<'_>,
        _handle: &RemoteHandle,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
}

/// A completion handler that records what it receives and can be told to fail.
#[derive(Default)]
pub struct RecordingHandler {
    pub successes: Mutex<Vec<(JobContext, JobResult)>>,
    pub failures: Mutex<Vec<(JobContext, JobFailure)>>,
    pub fail_with: Mutex<Option<AppError>>,
}

impl RecordingHandler {
    pub fn successes(&self) -> Vec<(JobContext, JobResult)> {
        self.successes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn failures(&self) -> Vec<(JobContext, JobFailure)> {
        self.failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// From now on `on_success` fails with `error` (`None`: succeeds again).
    pub fn fail_with(&self, error: Option<AppError>) {
        *self
            .fail_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = error;
    }
}

#[async_trait]
impl JobCompletionHandler for RecordingHandler {
    async fn on_success(
        &self,
        _engine: &Engine,
        job: &JobContext,
        result: JobResult,
    ) -> Result<(), AppError> {
        self.successes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((job.clone(), result));
        match self
            .fail_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    async fn on_failure(&self, _engine: &Engine, job: &JobContext, failure: &JobFailure) {
        self.failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((job.clone(), failure.clone()));
    }
}

/// A queued provider whose answer is held back until the test releases it: every poll is
/// `Pending` until then, then `Completed`.
pub struct GatedAdapter {
    pub handle: RemoteHandle,
    pub url: Mutex<String>,
    pub released: std::sync::atomic::AtomicBool,
    pub submits: AtomicUsize,
    pub polls: AtomicUsize,
    pub cancelled: Mutex<Vec<RemoteHandle>>,
}

impl GatedAdapter {
    pub fn new(request_id: &str) -> Self {
        Self {
            handle: tc_providers::fake::fake_handle(request_id),
            url: Mutex::new(String::new()),
            released: std::sync::atomic::AtomicBool::new(false),
            submits: AtomicUsize::new(0),
            polls: AtomicUsize::new(0),
            cancelled: Mutex::new(Vec::new()),
        }
    }

    /// The URL of the finished result, and lets the next poll return it.
    pub fn release(&self, url: String) {
        *self.url.lock().unwrap_or_else(PoisonError::into_inner) = url;
        self.released.store(true, Ordering::SeqCst);
    }

    pub fn cancelled(&self) -> Vec<RemoteHandle> {
        self.cancelled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl ProviderAdapter for GatedAdapter {
    fn id(&self) -> ProviderId {
        id("fal")
    }

    fn capabilities(&self) -> &'static [Capability] {
        &[Capability::Image]
    }

    async fn verify_key(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError> {
        Ok(AccountStatus::default())
    }

    async fn submit(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        self.submits.fetch_add(1, Ordering::SeqCst);
        Ok(Submission::Queued(self.handle.clone()))
    }

    async fn poll(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        self.polls.fetch_add(1, Ordering::SeqCst);
        if self.released.load(Ordering::SeqCst) {
            let url = self
                .url
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            Ok(PollOutcome::Completed(url_output(&url)))
        } else {
            Ok(PollOutcome::Pending {
                queue_position: None,
            })
        }
    }

    async fn cancel(&self, _ctx: &CallCtx<'_>, handle: &RemoteHandle) -> Result<(), ProviderError> {
        self.cancelled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(handle.clone());
        Ok(())
    }
}
