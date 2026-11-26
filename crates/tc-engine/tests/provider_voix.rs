//! T079: the local voice service `voix` as a service of the engine. It has no key: it is checked
//! with `GET /etat`, the keychain is never read nor written for it, its address is a setting that
//! survives a restart (and changes without one), and its models are offered once it answers.
//! Everything runs against wiremock servers and a keychain that records what is asked of it:
//! the real service (`http://127.0.0.1:8767`) is never called (constitution IV). Written before
//! the implementation.

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{EstimateInput, ModelSpec};
use tc_domain::{
    Capability, ConnectionStatus, Episode, EpisodeId, ModelRef, ProviderId, Series, StageAction,
    TakeKind, UsdMicros, VoiceAssignment, VoiceOrigin, VoiceSettings,
};
use tc_engine::pipeline::register_pipeline_handlers;
use tc_engine::{
    AppError, AppErrorKind, Engine, EngineConfig, JobSpec, JobTarget, JobTiming, ProviderInfo,
    RecordingSink,
};
use tc_providers::fake::url_output;
use tc_providers::voix::VoixConfig;
use tc_providers::{
    AccountStatus, CallCtx, GenRequest, HttpClient, PollOutcome, ProviderAdapter, ProviderError,
    ProviderErrorKind, ProviderRegistry, RemoteHandle, Submission, VoiceRequest, register_voix,
};
use tc_secrets::{MemoryStore, SecretStore, SecretStoreError};
use tc_store::db::{JobFilter, JobState};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::fixtures::load_fixture_bytes;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const VOICE_TEXT: &str = "Bonjour, c'est la voix locale qui parle.";
const DESCRIPTION: &str = "Une voix grave de vieux marin, lente et chaleureuse";

// ------------------------------------------------------------------------------------ helpers

fn voix() -> ProviderId {
    ProviderId::new("voix").unwrap()
}

fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

/// A keychain that remembers every question it was asked, to prove it was not asked any.
#[derive(Default)]
struct RecordingStore {
    inner: MemoryStore,
    calls: Mutex<Vec<String>>,
}

impl RecordingStore {
    fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn note(&self, call: &str, provider: &str) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{call} {provider}"));
    }
}

#[async_trait]
impl SecretStore for RecordingStore {
    async fn get(&self, provider: &str) -> Result<Option<SecretString>, SecretStoreError> {
        self.note("get", provider);
        self.inner.get(provider).await
    }

    async fn set(&self, provider: &str, key: SecretString) -> Result<(), SecretStoreError> {
        self.note("set", provider);
        self.inner.set(provider, key).await
    }

    async fn delete(&self, provider: &str) -> Result<(), SecretStoreError> {
        self.note("delete", provider);
        self.inner.delete(provider).await
    }
}

/// A registry that only knows `voix`, pointed at `base_url`.
fn registry_at(base_url: &str) -> ProviderRegistry {
    let mut registry = ProviderRegistry::new();
    register_voix(&mut registry, VoixConfig::with_base_url(base_url));
    registry
}

async fn open_engine(
    workspace: PathBuf,
    secrets: &Arc<RecordingStore>,
    registry: ProviderRegistry,
) -> Arc<Engine> {
    Engine::open(EngineConfig {
        workspace_dir: workspace,
        secret_store: secrets.clone(),
        registry,
        event_sink: Arc::new(RecordingSink::new()),
        catalog_override: None,
    })
    .await
    .unwrap()
}

/// An address on which nothing listens (the port was free a moment ago).
fn unused_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

fn etat_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        load_fixture_bytes("voix", "etat_ok.json"),
        "application/json",
    )
}

async fn mount_etat(server: &MockServer, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/etat"))
        .respond_with(answer)
        .mount(server)
        .await;
}

/// A real, tiny WAV (PCM 16-bit mono 8 kHz) of `seconds` seconds.
fn tiny_wav(seconds: f32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let samples = (seconds * RATE as f32) as u32;
    let data_len = samples * 2;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for n in 0..samples {
        let phase = n as f32 * 440.0 * std::f32::consts::TAU / RATE as f32;
        wav.extend_from_slice(&((phase.sin() * 8000.0) as i16).to_le_bytes());
    }
    wav
}

fn speech_ok(seconds: f32) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_raw(tiny_wav(seconds), "audio/wav")
        .insert_header("X-Duree", format!("{seconds}"))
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

/// An engine over a temporary workspace, a fake `voix` server and a recording keychain.
struct Env {
    engine: Arc<Engine>,
    server: MockServer,
    secrets: Arc<RecordingStore>,
    tmp: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let secrets = Arc::new(RecordingStore::default());
        let engine = open_engine(
            tmp.path().join("workspace"),
            &secrets,
            registry_at(&server.uri()),
        )
        .await;
        Self {
            engine,
            server,
            secrets,
            tmp,
        }
    }

    fn workspace(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }

    /// "Restarts the application": the shell registers `voix` at its default address (here,
    /// `registry_at`), and the engine applies the settings on top.
    async fn restart_with(mut self, registry: ProviderRegistry) -> Self {
        let workspace = self.workspace();
        drop(self.engine);
        self.engine = open_engine(workspace, &self.secrets, registry).await;
        self
    }

    async fn info(&self) -> ProviderInfo {
        self.engine
            .list_providers()
            .await
            .into_iter()
            .find(|info| info.id == voix())
            .expect("voix is listed")
    }

    /// What the keychain was asked about the local service (listing the other services reads
    /// their keys, which is none of its business).
    fn keychain_calls_about_voix(&self) -> Vec<String> {
        self.secrets
            .calls()
            .into_iter()
            .filter(|call| call.ends_with(" voix"))
            .collect()
    }

    async fn requests_of(server: &MockServer) -> Vec<wiremock::Request> {
        server.received_requests().await.unwrap_or_default()
    }

    async fn voice_models_offered(&self) -> Vec<String> {
        self.engine
            .catalog_for(Capability::Voice)
            .await
            .iter()
            .filter(|model| model.provider == voix())
            .map(tc_catalog::ModelSpec::key)
            .collect()
    }
}

// ------------------------------------------------------------------------------------ listing

#[tokio::test]
async fn the_local_service_is_listed_as_a_service_without_key_with_its_address() {
    let env = Env::new().await;

    let voix_info = env.info().await;

    assert_eq!(voix_info.display_name, "Voix locale (Voxtral / Ming)");
    assert_eq!(voix_info.capabilities, [Capability::Voice]);
    assert!(!voix_info.needs_key, "no key is needed");
    assert!(!voix_info.has_key);
    assert_eq!(voix_info.status, ConnectionStatus::Unknown);
    assert_eq!(voix_info.base_url, None, "no address was chosen");
    assert_eq!(
        voix_info.default_base_url,
        tc_providers::default_base_url(&voix()),
        "the address that applies when none is chosen"
    );
    assert!(
        voix_info
            .default_base_url
            .as_deref()
            .is_some_and(|url| url.starts_with("http://")),
        "{voix_info:?}"
    );

    // The services of the cloud keep their key, and have no address to choose.
    let others: Vec<_> = env
        .engine
        .list_providers()
        .await
        .into_iter()
        .filter(|info| info.id != voix())
        .collect();
    assert_eq!(others.len(), 3);
    for info in others {
        assert!(info.needs_key, "{}", info.id);
        assert_eq!(info.base_url, None, "{}", info.id);
        assert_eq!(info.default_base_url, None, "{}", info.id);
    }
    assert_eq!(
        env.secrets
            .calls()
            .iter()
            .filter(|c| c.ends_with(" voix"))
            .count(),
        0,
        "the keychain is not asked about the local service"
    );
}

// --------------------------------------------------------------------------------- verifying

#[tokio::test]
async fn verifying_asks_the_state_of_the_service_and_never_the_keychain() {
    let env = Env::new().await;
    mount_etat(&env.server, etat_ok()).await;

    let info = env.engine.verify(&voix()).await.unwrap();

    assert_eq!(info.status, ConnectionStatus::Connected);
    assert!(info.last_verified_at.is_some());
    assert!(!info.has_key, "there is still no key");
    assert_eq!(info.last_error, None);
    let account = info.account.expect("what the service says about itself");
    assert_eq!(account.label.as_deref(), Some("voix"));
    assert!(
        account
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("voxtral")),
        "{account:?}"
    );

    let requests = Env::requests_of(&env.server).await;
    assert_eq!(requests.len(), 1, "one free call");
    assert_eq!(requests[0].method.as_str(), "GET");
    assert_eq!(requests[0].url.path(), "/etat");
    for header in ["authorization", "xi-api-key", "origin"] {
        assert!(requests[0].headers.get(header).is_none(), "{header}");
    }
    assert_eq!(
        env.secrets.calls(),
        Vec::<String>::new(),
        "the keychain is neither read nor written for the local service"
    );

    // What the settings screen shows next is what the check said (and nothing was re-checked).
    let listed = env.info().await;
    assert_eq!(listed.status, ConnectionStatus::Connected);
    assert_eq!(listed.last_verified_at, info.last_verified_at);
    assert!(listed.account.is_none(), "the account is not stored");
    assert_eq!(Env::requests_of(&env.server).await.len(), 1);
}

#[tokio::test]
async fn a_stopped_service_is_unreachable_and_says_how_to_start_it() {
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(RecordingStore::default());
    let engine = open_engine(
        tmp.path().join("workspace"),
        &secrets,
        registry_at(&unused_address()),
    )
    .await;

    let info = engine
        .verify(&voix())
        .await
        .expect("a failed check is not an error");

    assert_eq!(info.status, ConnectionStatus::Unreachable);
    assert_eq!(info.last_verified_at, None);
    assert!(info.account.is_none());
    let reason = info.last_error.expect("the reason is returned");
    assert!(reason.contains("voix api on"), "{reason}");
    assert_eq!(secrets.calls(), Vec::<String>::new());
    assert_eq!(
        engine.settings().providers[&voix()].last_status,
        ConnectionStatus::Unreachable,
        "recorded like any other check"
    );
}

#[tokio::test]
async fn a_service_that_answers_an_error_is_unreachable_not_connected() {
    let env = Env::new().await;
    mount_etat(
        &env.server,
        ResponseTemplate::new(503).set_body_json(json!({"erreur": "busy"})),
    )
    .await;

    let info = env.engine.verify(&voix()).await.unwrap();

    assert_eq!(info.status, ConnectionStatus::Unreachable);
    assert!(info.last_error.is_some());
}

// ------------------------------------------------------------------------------------ models

#[tokio::test]
async fn its_models_are_offered_while_the_service_answers_and_withdrawn_when_it_does_not() {
    let env = Env::new().await;
    assert_eq!(
        env.voice_models_offered().await,
        Vec::<String>::new(),
        "never checked"
    );

    mount_etat(&env.server, etat_ok()).await;
    env.engine.verify(&voix()).await.unwrap();
    let mut offered = env.voice_models_offered().await;
    offered.sort();
    assert_eq!(offered, ["voix/ming", "voix/voxtral"]);
    assert_eq!(env.secrets.calls(), Vec::<String>::new());

    env.server.reset().await;
    mount_etat(&env.server, ResponseTemplate::new(500)).await;
    env.engine.verify(&voix()).await.unwrap();
    assert_eq!(env.voice_models_offered().await, Vec::<String>::new());
}

#[tokio::test]
async fn the_status_of_the_service_is_kept_across_a_restart() {
    let env = Env::new().await;
    mount_etat(&env.server, etat_ok()).await;
    env.engine.verify(&voix()).await.unwrap();

    let env = env.restart_with(registry_at(&unused_address())).await;

    assert_eq!(env.info().await.status, ConnectionStatus::Connected);
    assert_eq!(env.voice_models_offered().await.len(), 2);
}

// ----------------------------------------------------------------------------------------- keys

#[tokio::test]
async fn a_key_can_be_neither_stored_nor_deleted_for_a_service_without_key() {
    let env = Env::new().await;

    let set = env
        .engine
        .set_key(
            &voix(),
            SecretString::from("some-key-0123456789".to_owned()),
        )
        .await
        .expect_err("there is no key to store");
    let delete = env
        .engine
        .delete_key(&voix())
        .await
        .expect_err("nor to delete");

    for error in [set, delete] {
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert_eq!(
            violations(&error),
            [("key".to_owned(), "key.notNeeded".to_owned())]
        );
    }
    assert_eq!(
        env.secrets.calls(),
        Vec::<String>::new(),
        "the keychain is untouched"
    );
    assert!(
        Env::requests_of(&env.server).await.is_empty(),
        "nothing was sent"
    );
}

// ---------------------------------------------------------------------------- the address

#[tokio::test]
async fn the_address_is_saved_used_at_once_and_kept_across_a_restart() {
    let env = Env::new().await;
    let other = MockServer::start().await;
    mount_etat(&other, etat_ok()).await;

    let info = env
        .engine
        .set_provider_base_url(&voix(), Some(format!("{}/", other.uri())))
        .await
        .unwrap();

    // The address is stored without its trailing slash, and the old status no longer holds.
    assert_eq!(info.base_url.as_deref(), Some(other.uri().as_str()));
    assert_eq!(info.status, ConnectionStatus::Unknown);
    assert_eq!(
        env.engine.settings().providers[&voix()].base_url.as_deref(),
        Some(other.uri().as_str())
    );

    // No restart: the next check goes to the new address.
    let verified = env.engine.verify(&voix()).await.unwrap();
    assert_eq!(verified.status, ConnectionStatus::Connected);
    assert_eq!(verified.base_url.as_deref(), Some(other.uri().as_str()));
    assert_eq!(Env::requests_of(&other).await.len(), 1);
    assert!(Env::requests_of(&env.server).await.is_empty());

    // After a restart the shell registers the default address again; the setting wins.
    let default = registry_at(&env.server.uri());
    let env = env.restart_with(default).await;
    assert_eq!(
        env.info().await.base_url.as_deref(),
        Some(other.uri().as_str())
    );
    let verified = env.engine.verify(&voix()).await.unwrap();
    assert_eq!(verified.status, ConnectionStatus::Connected);
    assert_eq!(Env::requests_of(&other).await.len(), 2);
    assert!(Env::requests_of(&env.server).await.is_empty());

    let file = std::fs::read_to_string(env.workspace().join("settings.json")).unwrap();
    let saved: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(saved["providers"]["voix"]["baseUrl"], other.uri());
    assert_eq!(env.keychain_calls_about_voix(), Vec::<String>::new());
}

#[tokio::test]
async fn clearing_the_address_forgets_it_and_the_status_with_it() {
    let env = Env::new().await;
    let other = MockServer::start().await;
    mount_etat(&other, etat_ok()).await;
    env.engine
        .set_provider_base_url(&voix(), Some(other.uri()))
        .await
        .unwrap();
    env.engine.verify(&voix()).await.unwrap();

    // `null` and a blank text both mean « the default address » (nothing is called here: the
    // default address is where the real service lives).
    for cleared in [None, Some("   ".to_owned())] {
        env.engine
            .set_provider_base_url(&voix(), Some(other.uri()))
            .await
            .unwrap();
        let info = env
            .engine
            .set_provider_base_url(&voix(), cleared)
            .await
            .unwrap();

        assert_eq!(info.base_url, None);
        assert_eq!(info.status, ConnectionStatus::Unknown);
        assert_eq!(info.last_verified_at, None);
        assert_eq!(env.engine.settings().providers[&voix()].base_url, None);
    }
    let file = std::fs::read_to_string(env.workspace().join("settings.json")).unwrap();
    assert!(!file.contains("baseUrl"), "{file}");
}

#[tokio::test]
async fn an_address_that_is_not_a_web_address_is_refused_and_nothing_changes() {
    let env = Env::new().await;
    let before = env.engine.settings();

    for bad in [
        "voix.local:8767",
        "ftp://127.0.0.1",
        "http://",
        "http://a b",
    ] {
        let error = env
            .engine
            .set_provider_base_url(&voix(), Some(bad.to_owned()))
            .await
            .expect_err(bad);
        assert_eq!(error.kind, AppErrorKind::Validation, "{bad}");
        assert_eq!(
            violations(&error),
            [(
                "providers.voix.baseUrl".to_owned(),
                "baseUrl.invalid".to_owned()
            )],
            "{bad}"
        );
    }

    assert_eq!(env.engine.settings(), before);
    assert!(Env::requests_of(&env.server).await.is_empty());
}

#[tokio::test]
async fn only_a_service_that_runs_on_the_machine_has_an_address_to_set() {
    let env = Env::new().await;

    let cloud = env
        .engine
        .set_provider_base_url(&provider("fal"), Some("http://127.0.0.1:9".to_owned()))
        .await
        .expect_err("fal is in the cloud");
    assert_eq!(cloud.kind, AppErrorKind::Validation);
    assert_eq!(
        violations(&cloud),
        [("baseUrl".to_owned(), "baseUrl.notSupported".to_owned())]
    );

    let ghost = env
        .engine
        .set_provider_base_url(
            &provider("replicate"),
            Some("http://127.0.0.1:9".to_owned()),
        )
        .await
        .expect_err("nobody knows this service");
    assert_eq!(ghost.kind, AppErrorKind::NotFound);
    assert!(
        !env.engine
            .settings()
            .providers
            .contains_key(&provider("fal"))
    );
}

#[tokio::test]
async fn an_answer_that_ends_after_the_address_changed_is_dropped() {
    let env = Env::new().await;
    mount_etat(&env.server, etat_ok().set_delay(Duration::from_millis(400))).await;
    let other = MockServer::start().await;

    let engine = env.engine.clone();
    let slow = tokio::spawn(async move { engine.verify(&voix()).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    env.engine
        .set_provider_base_url(&voix(), Some(other.uri()))
        .await
        .unwrap();
    let late = slow.await.unwrap().unwrap();

    assert_eq!(
        late.status,
        ConnectionStatus::Unknown,
        "what the old address said does not hold for the new one"
    );
    assert_eq!(
        env.engine.settings().providers[&voix()].last_status,
        ConnectionStatus::Unknown
    );
    assert_eq!(env.voice_models_offered().await, Vec::<String>::new());
}

// ------------------------------------------------------------------------- voices, free calls

#[tokio::test]
async fn the_voice_library_is_listed_without_a_key() {
    let env = Env::new().await;
    Mock::given(method("GET"))
        .and(path("/voix"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            load_fixture_bytes("voix", "voix_ok.json"),
            "application/json",
        ))
        .mount(&env.server)
        .await;

    let page = env.engine.voices_list(&voix(), None, None).await.unwrap();

    let ids: Vec<&str> = page.voices.iter().map(|v| v.voice_id.as_str()).collect();
    assert!(ids.contains(&"voxtral:fr_female"), "{ids:?}");
    assert!(ids.contains(&"ming:style:conteuse"), "{ids:?}");
    assert_eq!(env.secrets.calls(), Vec::<String>::new());
}

#[tokio::test]
async fn a_voice_is_listened_to_for_free_with_the_engine_of_its_own_voice_id() {
    let env = Env::new().await;
    Mock::given(method("POST"))
        .and(path("/synthese"))
        .respond_with(speech_ok(0.5))
        .mount(&env.server)
        .await;

    // The price is zero whatever the engine.
    assert_eq!(
        env.engine
            .estimate_voice_preview(&voix(), VOICE_TEXT)
            .await
            .unwrap(),
        UsdMicros::ZERO
    );
    let preview = env
        .engine
        .voice_preview(
            &voix(),
            "ming:style:conteuse",
            VOICE_TEXT,
            VoiceSettings::default(),
        )
        .await
        .unwrap();

    assert_eq!(preview.cost, UsdMicros::ZERO);
    assert!(!preview.cached);
    assert!(preview.audio_path.as_str().ends_with(".wav"), "{preview:?}");
    assert!(
        env.engine
            .workspace_root()
            .join(preview.audio_path.as_path())
            .is_file()
    );
    let requests = Env::requests_of(&env.server).await;
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(
        body["moteur"], "ming",
        "the engine follows the voice id: {body}"
    );
    assert_eq!(body["style"], "conteuse");
    assert!(requests[0].headers.get("authorization").is_none());
    assert_eq!(env.secrets.calls(), Vec::<String>::new());
}

#[tokio::test]
async fn a_voice_described_by_a_text_is_listened_to_and_kept_without_any_call_or_key() {
    let env = Env::new().await;
    Mock::given(method("POST"))
        .and(path("/synthese"))
        .respond_with(speech_ok(0.5))
        .mount(&env.server)
        .await;

    let proposed = env
        .engine
        .voice_design_previews(&voix(), DESCRIPTION, None)
        .await
        .unwrap();

    assert_eq!(proposed.cost_estimate, UsdMicros::ZERO);
    assert_eq!(proposed.previews.len(), 1);
    assert_eq!(proposed.previews[0].generated_voice_id, "ming:description");
    let requests = Env::requests_of(&env.server).await;
    assert_eq!(requests.len(), 1, "the listening is the only call");
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["description"], DESCRIPTION);
    assert_eq!(env.secrets.calls(), Vec::<String>::new());
}

// ------------------------------------------------------------------ jobs: a voice that costs nothing

const PATIENCE: Duration = Duration::from_secs(30);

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

fn voxtral_voice() -> VoiceAssignment {
    VoiceAssignment::library(voix(), "voxtral:fr_female", "fr_female").with_model("voxtral")
}

/// The voice of Bleu: described by a text, spoken by Ming. Stored as `ming:description`, the
/// text living in the origin.
fn described_voice() -> VoiceAssignment {
    VoiceAssignment {
        provider: voix(),
        voice_id: "ming:description".to_owned(),
        voice_name: "Vieux marin".to_owned(),
        origin: VoiceOrigin::Designed {
            description: DESCRIPTION.to_owned(),
        },
        settings: VoiceSettings::default(),
        model: Some("ming".to_owned()),
    }
}

/// An engine with the real `voix` adapter against a fake server, a series whose two characters
/// speak with the local service, and an episode whose script is validated.
struct StoryEnv {
    engine: Arc<Engine>,
    server: MockServer,
    secrets: Arc<RecordingStore>,
    series: Series,
    episode: Episode,
    _tmp: tempfile::TempDir,
}

impl StoryEnv {
    async fn new() -> Self {
        assert!(
            tc_testkit::media::ffmpeg_available(),
            "these tests make real media: ffmpeg and ffprobe must be installed"
        );
        let tmp = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let secrets = Arc::new(RecordingStore::default());
        let engine = open_engine(
            tmp.path().join("workspace"),
            &secrets,
            registry_at(&server.uri()),
        )
        .await;
        engine.set_job_timing(fast_timing());
        register_pipeline_handlers(&engine);

        let mut series = TestSeries::mr_lonely().series;
        series.characters[0].voice = Some(voxtral_voice());
        series.characters[1].voice = Some(described_voice());
        let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
        let mut episode = TestEpisode::script_draft(&series, 4).episode;
        episode.apply(StageAction::ValidateScript).unwrap();
        EpisodeRepo::new(engine.workspace())
            .create(&handle, &episode)
            .unwrap();
        engine.start_jobs().await.unwrap();
        Self {
            engine,
            server,
            secrets,
            series,
            episode,
            _tmp: tmp,
        }
    }

    fn episode_on_disk(&self) -> Episode {
        self.engine
            .load_episode(self.series.id, self.episode.id)
            .unwrap()
    }

    async fn wait_for_idle_queue(&self) {
        let id: EpisodeId = self.episode.id;
        eventually("an idle queue", || {
            self.engine
                .db()
                .list_jobs(&JobFilter::episode(id).in_states(&[
                    JobState::Queued,
                    JobState::Submitting,
                    JobState::Submitted,
                    JobState::Running,
                    JobState::Downloading,
                    JobState::NeedsAttention,
                ]))
                .unwrap()
                .is_empty()
                .then_some(())
        })
        .await;
    }
}

#[tokio::test]
async fn the_voices_of_a_storyboard_are_made_by_the_local_service_for_nothing() {
    let env = StoryEnv::new().await;
    // Voxtral lasts one second, Ming two: the answer tells which engine was asked.
    Mock::given(method("POST"))
        .and(path("/synthese"))
        .and(body_partial_json(json!({"moteur": "voxtral"})))
        .respond_with(speech_ok(1.0))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/synthese"))
        .and(body_partial_json(json!({"moteur": "ming"})))
        .respond_with(speech_ok(2.0))
        .mount(&env.server)
        .await;
    let shots: Vec<_> = env
        .episode
        .shots()
        .iter()
        .filter(|shot| shot.line.is_some())
        .map(|shot| (shot.id, shot.line.clone().unwrap()))
        .collect();
    assert_eq!(shots.len(), 3, "three lines: Mr Lonely, Bleu, Bleu");

    for (shot_id, _) in &shots {
        let outcome = env
            .engine
            .element_regenerate(
                env.series.id,
                env.episode.id,
                *shot_id,
                TakeKind::Voice,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(outcome.estimate, UsdMicros::ZERO, "the service is free");
    }
    env.wait_for_idle_queue().await;

    // Every line has its voice take: a WAV file, free.
    let episode = env.episode_on_disk();
    let (_, handle) = env
        .engine
        .locate_episode(env.series.id, env.episode.id)
        .unwrap();
    let mut seen_models = Vec::new();
    for (shot_id, line) in &shots {
        let shot = episode.shot(*shot_id).unwrap();
        let take = shot.active_take(TakeKind::Voice).expect("a voice take");
        assert!(take.file.as_str().ends_with(".wav"), "{}", take.file);
        assert!(handle.dir.join(take.file.as_path()).is_file());
        assert_eq!(take.cost.estimated, UsdMicros::ZERO);
        assert_eq!(take.cost.actual.unwrap_or(UsdMicros::ZERO), UsdMicros::ZERO);
        let model = take.model.clone().expect("the model is kept on the take");
        assert_eq!(model.provider, voix());
        seen_models.push((line.speaker, model.model));
    }
    assert_eq!(
        seen_models,
        [
            (env.series.characters[0].id, "voxtral".to_owned()),
            (env.series.characters[1].id, "ming".to_owned()),
            (env.series.characters[1].id, "ming".to_owned()),
        ],
        "each voice is spoken by the model it is bound to"
    );

    // Nothing was paid, nothing is held.
    for entry in env.engine.db().entries_for_episode(env.episode.id).unwrap() {
        assert_eq!(entry.estimated, UsdMicros::ZERO, "{entry:?}");
        assert_eq!(
            entry.actual.unwrap_or(UsdMicros::ZERO),
            UsdMicros::ZERO,
            "{entry:?}"
        );
    }
    assert_eq!(
        env.engine
            .db()
            .reserved_for_episode(env.episode.id)
            .unwrap(),
        UsdMicros::ZERO
    );

    // What the service was asked: the description of Bleu travels with the request, Voxtral
    // gets its voice, and no credential is sent.
    let requests = Env::requests_of(&env.server).await;
    let bodies: Vec<Value> = requests
        .iter()
        .filter(|request| request.url.path() == "/synthese")
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect();
    assert_eq!(bodies.len(), 3);
    let voxtral: Vec<_> = bodies.iter().filter(|b| b["moteur"] == "voxtral").collect();
    let ming: Vec<_> = bodies.iter().filter(|b| b["moteur"] == "ming").collect();
    assert_eq!((voxtral.len(), ming.len()), (1, 2));
    assert_eq!(voxtral[0]["voix"], "fr_female");
    for body in &ming {
        assert_eq!(body["description"], DESCRIPTION, "{body}");
        assert!(body.get("style").is_none(), "{body}");
    }
    for request in &requests {
        for header in ["authorization", "xi-api-key", "origin"] {
            assert!(request.headers.get(header).is_none(), "{header}");
        }
    }
    assert_eq!(
        env.secrets.calls(),
        Vec::<String>::new(),
        "no key was read or written to run the jobs"
    );
}

#[tokio::test]
async fn a_service_that_is_down_fails_the_voice_with_the_way_to_start_it_and_costs_nothing() {
    assert!(tc_testkit::media::ffmpeg_available());
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(RecordingStore::default());
    let engine = open_engine(
        tmp.path().join("workspace"),
        &secrets,
        registry_at(&unused_address()),
    )
    .await;
    engine.set_job_timing(JobTiming {
        max_attempts: 2,
        ..fast_timing()
    });
    let mut series = TestSeries::mr_lonely().series;
    series.characters[0].voice = Some(voxtral_voice());
    let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
    let mut episode = TestEpisode::script_draft(&series, 4).episode;
    episode.apply(StageAction::ValidateScript).unwrap();
    EpisodeRepo::new(engine.workspace())
        .create(&handle, &episode)
        .unwrap();
    engine.start_jobs().await.unwrap();
    let shot = episode.shots()[0].id;

    engine
        .element_regenerate(series.id, episode.id, shot, TakeKind::Voice, None, None)
        .await
        .unwrap();
    let job = eventually("a failed job", || {
        engine
            .db()
            .list_jobs(&JobFilter::episode(episode.id))
            .unwrap()
            .into_iter()
            .find(|job| matches!(job.state, JobState::Failed | JobState::NeedsAttention))
    })
    .await;

    let message = job.error_message.unwrap_or_default();
    assert!(message.contains("voix api on"), "{message}");
    assert!(
        engine
            .db()
            .entries_for_episode(episode.id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        engine.db().reserved_for_episode(episode.id).unwrap(),
        UsdMicros::ZERO
    );
    assert_eq!(secrets.calls(), Vec::<String>::new());
}

#[tokio::test]
async fn a_voice_chosen_in_the_library_or_described_is_bound_to_its_engine() {
    let env = StoryEnv::new().await;
    let [mr_lonely, bleu] = [env.series.characters[0].id, env.series.characters[1].id];

    // A library voice sent without its model (an older screen, a hand-made call): the engine its
    // id names is filled in.
    let unbound = VoiceAssignment::library(voix(), "ming:style:conteuse", "conteuse");
    let series = env
        .engine
        .character_update(
            env.series.id,
            mr_lonely,
            tc_engine::series::CharacterPatch {
                voice: Some(Some(unbound)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let voice = series.character(mr_lonely).unwrap().voice.clone().unwrap();
    assert_eq!(voice.model.as_deref(), Some("ming"));

    // A voice of another service is left as it is.
    let eleven = VoiceAssignment::library(
        ProviderId::new("elevenlabs").unwrap(),
        "21m00Tcm4TlvDq8ikWAM",
        "Rachel",
    );
    let series = env
        .engine
        .character_update(
            env.series.id,
            bleu,
            tc_engine::series::CharacterPatch {
                voice: Some(Some(eleven)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        series.character(bleu).unwrap().voice.clone().unwrap().model,
        None
    );

    // A voice described by a text: kept without any call, bound to Ming, its text in the origin.
    Mock::given(method("POST"))
        .and(path("/synthese"))
        .respond_with(speech_ok(0.5))
        .mount(&env.server)
        .await;
    let proposed = env
        .engine
        .voice_design_previews(&voix(), DESCRIPTION, None)
        .await
        .unwrap();
    let calls_before = Env::requests_of(&env.server).await.len();
    let series = env
        .engine
        .voice_design_save(
            env.series.id,
            bleu,
            &voix(),
            &proposed.previews[0].generated_voice_id,
            "Vieux marin",
            DESCRIPTION,
        )
        .await
        .unwrap();
    assert_eq!(
        Env::requests_of(&env.server).await.len(),
        calls_before,
        "no call"
    );
    let voice = series.character(bleu).unwrap().voice.clone().unwrap();
    assert_eq!(voice.voice_id, "ming:description");
    assert_eq!(voice.model.as_deref(), Some("ming"));
    assert_eq!(
        voice.origin,
        VoiceOrigin::Designed {
            description: DESCRIPTION.to_owned()
        }
    );
    assert_eq!(
        env.secrets
            .calls()
            .iter()
            .filter(|c| c.ends_with(" voix"))
            .count(),
        0
    );
}

// ------------------------------------------------------- jobs: one synthesis at a time (T080)

/// A voice service that holds every synthesis for a while and remembers how many ran at once.
struct DelayedVoice {
    id: ProviderId,
    delay: Duration,
    url: String,
    current: AtomicUsize,
    peak: AtomicUsize,
    calls: AtomicUsize,
}

impl DelayedVoice {
    fn new(id: &str, delay: Duration, url: String) -> Self {
        Self {
            id: ProviderId::new(id).unwrap(),
            delay,
            url,
            current: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
        }
    }
}

#[async_trait]
impl ProviderAdapter for DelayedVoice {
    fn id(&self) -> ProviderId {
        self.id.clone()
    }

    fn capabilities(&self) -> &'static [Capability] {
        &[Capability::Voice]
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
        Ok(Submission::Completed(url_output(&self.url)))
    }

    async fn poll(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "synchronous provider",
        ))
    }

    async fn cancel(
        &self,
        _ctx: &CallCtx<'_>,
        _handle: &RemoteHandle,
    ) -> Result<(), ProviderError> {
        Ok(())
    }
}

/// Runs three voice jobs of `provider` (a fake that takes 250 ms per synthesis) with the
/// settings allowing three at a time, and returns the most that ran together.
async fn peak_of_three_voice_jobs(provider: &str) -> usize {
    let tmp = tempfile::tempdir().unwrap();
    let media = MockServer::start().await;
    let mut mp3 = b"ID3\x04\0\0\0\0\0\0".to_vec();
    mp3.extend_from_slice(&[3_u8; 64]);
    Mock::given(method("GET"))
        .and(path("/media/voice.mp3"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(mp3, "audio/mpeg"))
        .mount(&media)
        .await;
    let adapter = Arc::new(DelayedVoice::new(
        provider,
        Duration::from_millis(250),
        format!("{}/media/voice.mp3", media.uri()),
    ));
    let mut registry = ProviderRegistry::new();
    registry.register(adapter.clone());
    let secrets = Arc::new(RecordingStore::default());
    let engine = open_engine(tmp.path().join("workspace"), &secrets, registry).await;
    engine.set_job_timing(fast_timing());
    engine
        .update_settings(|settings| settings.max_concurrent_jobs_per_provider = 3)
        .unwrap();
    if provider != "voix" {
        secrets
            .set(
                provider,
                SecretString::from("sk-test-limit-0123456789".to_owned()),
            )
            .await
            .unwrap();
    }

    let series = TestSeries::mr_lonely().series;
    let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
    let episode = TestEpisode::script_draft(&series, 3).episode;
    EpisodeRepo::new(engine.workspace())
        .create(&handle, &episode)
        .unwrap();
    let model = engine
        .catalog()
        .for_capability(Capability::Voice)
        .find(|model| model.provider.as_str() == provider)
        .unwrap_or_else(|| panic!("a voice model of {provider}"))
        .model_ref();

    let mut ids = Vec::new();
    for (n, shot) in episode.shots().iter().enumerate() {
        let text = format!("Ligne numéro {n}");
        let spec = JobSpec {
            series_id: series.id,
            episode_id: episode.id,
            target: JobTarget::ShotTake {
                shot_id: shot.id,
                kind: TakeKind::Voice,
            },
            model: ModelRef::clone(&model),
            request: GenRequest::Voice(VoiceRequest {
                voice_id: "voxtral:fr_female".to_owned(),
                text: text.clone(),
                settings: VoiceSettings::default(),
                language: tc_domain::LanguageTag::default(),
            }),
            estimate_input: EstimateInput::for_chars(u32::try_from(text.len()).unwrap()),
            prompt_override: None,
        };
        ids.push(engine.enqueue(spec).await.unwrap().job_id.unwrap());
    }
    engine.start_jobs().await.unwrap();
    for id in ids {
        eventually("a finished job", || {
            let job = engine.db().get_job(id).unwrap().unwrap();
            assert_ne!(job.state, JobState::Failed, "{job:?}");
            (job.state == JobState::Succeeded).then_some(())
        })
        .await;
    }
    assert_eq!(adapter.calls.load(Ordering::SeqCst), 3);
    adapter.peak.load(Ordering::SeqCst)
}

#[tokio::test]
async fn the_local_voice_service_does_one_synthesis_at_a_time_whatever_the_settings_say() {
    assert_eq!(
        peak_of_three_voice_jobs("voix").await,
        1,
        "three jobs were allowed at a time, the service takes one"
    );
}

#[tokio::test]
async fn the_other_services_keep_the_limit_of_the_settings() {
    assert_eq!(
        peak_of_three_voice_jobs("elevenlabs").await,
        3,
        "the three jobs ran together: the limit of the settings"
    );
}
