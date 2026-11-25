//! Shared helpers of the engine integration tests: an engine over a temporary workspace with an
//! in-memory secret store and a recording event sink (no paid call is possible here).

#![allow(dead_code)] // each test file uses a different subset

pub mod jobs;

use std::path::PathBuf;
use std::sync::Arc;

use tc_domain::{
    Capability, Character, Episode, EpisodeId, JobId, LanguageTag, ProviderId, Series, SeriesId,
    UsdMicros, now,
};
use tc_engine::{Engine, EngineConfig, RecordingSink};
use tc_providers::ProviderRegistry;
use tc_secrets::MemoryStore;
use tc_store::db::{JobRecord, JobState, NewLedgerEntry};
use tc_store::{EpisodeRepo, SeriesRepo};

/// An open engine and everything a test may want to look at.
pub struct TestEnv {
    pub engine: Arc<Engine>,
    pub sink: Arc<RecordingSink>,
    pub secrets: Arc<MemoryStore>,
    /// Keeps the workspace folder alive.
    pub tmp: tempfile::TempDir,
}

impl TestEnv {
    pub fn workspace_dir(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }
}

/// The configuration used by [`open_env`], over `workspace_dir`.
pub fn config(
    workspace_dir: PathBuf,
    secrets: Arc<MemoryStore>,
    sink: Arc<RecordingSink>,
) -> EngineConfig {
    EngineConfig {
        workspace_dir,
        secret_store: secrets,
        registry: ProviderRegistry::new(),
        event_sink: sink,
        catalog_override: None,
    }
}

/// An engine over a fresh temporary workspace.
pub async fn open_env() -> TestEnv {
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemoryStore::new());
    let sink = Arc::new(RecordingSink::new());
    let dir = tmp.path().join("workspace");
    let engine = Engine::open(config(dir, secrets.clone(), sink.clone()))
        .await
        .unwrap();
    TestEnv {
        engine,
        sink,
        secrets,
        tmp,
    }
}

/// Creates a series with one character and one episode (budget cap `cap`) on disk.
pub fn create_series_with_episode(engine: &Engine, cap: UsdMicros) -> (Series, Episode) {
    let mut series = Series::new("Mr Lonely Comedy", LanguageTag::default());
    let hero = Character::new("Mr Lonely", "A blasé man with a pink phone.");
    let hero_id = hero.id;
    series.characters.push(hero);
    let series_handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
    let episode = Episode::new(
        series.id,
        "Le téléphone rose",
        "Mr Lonely discovers his pink phone attracts every gaze.",
        vec![hero_id],
        cap,
    );
    EpisodeRepo::new(engine.workspace())
        .create(&series_handle, &episode)
        .unwrap();
    (series, episode)
}

pub fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

/// A ledger row of `episode` costing `estimated` (and `actual` when known).
pub fn ledger_row(
    series_id: SeriesId,
    episode_id: EpisodeId,
    estimated: i64,
    actual: Option<i64>,
) -> NewLedgerEntry {
    NewLedgerEntry {
        job_id: JobId::new(),
        episode_id,
        series_id,
        capability: Capability::Video,
        provider: provider("fal"),
        model: "some/model".into(),
        estimated: UsdMicros::new(estimated),
        actual: actual.map(UsdMicros::new),
        created_at: now(),
    }
}

/// A job of `episode` in `state` with an estimate of `estimated` micro-dollars.
pub fn job_row(
    series_id: SeriesId,
    episode_id: EpisodeId,
    state: JobState,
    estimated: i64,
) -> JobRecord {
    let at = now();
    JobRecord {
        id: JobId::new(),
        episode_id,
        series_id,
        shot_id: None,
        capability: Capability::Video,
        provider: provider("fal"),
        model: "some/model".into(),
        fingerprint: "0".repeat(64).parse().unwrap(),
        request_json: "{}".into(),
        state,
        attempts: 0,
        remote_json: None,
        estimated: UsdMicros::new(estimated),
        actual: None,
        error_kind: None,
        error_message: None,
        result_take_id: None,
        created_at: at,
        updated_at: at,
    }
}
