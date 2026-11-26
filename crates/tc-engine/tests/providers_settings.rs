//! T029: the providers service (US1): connect a service with a key, verify it, delete it, list the
//! models the connected services unlock, and the default model of each step. Everything runs
//! against wiremock servers and an in-memory secret store: nothing is paid, nothing touches the
//! real keychain (constitution IV). Written before the implementation.
//!
//! Acceptance scenarios of US1 are named in the tests; the last tests are the secrets audit
//! (SC-006 / FR-002): after every operation, no key is anywhere in the workspace.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use tc_catalog::Catalog;
use tc_domain::{Capability, ConnectionStatus, ModelRef, ProviderId, UsdMicros};
use tc_engine::{AppErrorKind, Engine, EngineConfig, ProviderInfo, RecordingSink};
use tc_providers::ProviderRegistry;
use tc_providers::fal::{FalAdapter, FalConfig};
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_testkit::audit::{secrets_audit, test_keys};
use tc_testkit::fixtures::load_fixture;
use tc_testkit::mock::{MockProvider, MockProviders};
use wiremock::matchers::{method, path};
use wiremock::{Mock, Request, ResponseTemplate};

// ------------------------------------------------------------------------------------ helpers

fn pid(provider: MockProvider) -> ProviderId {
    ProviderId::new(provider.id()).unwrap()
}

fn provider_id(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

/// The fake key of `provider` (see `tc_testkit::audit::test_keys`).
fn key_of(provider: MockProvider) -> &'static str {
    match provider {
        MockProvider::OpenRouter => test_keys().openrouter,
        MockProvider::ElevenLabs => test_keys().elevenlabs,
        MockProvider::Fal => test_keys().fal,
    }
}

fn secret(value: &str) -> SecretString {
    SecretString::from(value.to_owned())
}

/// The free call each provider uses to check a key.
fn verify_path(provider: MockProvider) -> &'static str {
    match provider {
        MockProvider::OpenRouter => "/api/v1/key",
        MockProvider::ElevenLabs => "/v1/user/subscription",
        MockProvider::Fal => "/v1/models/pricing",
    }
}

/// The header that carries the key, and what comes before the key in its value.
fn auth_header(provider: MockProvider) -> (&'static str, &'static str) {
    match provider {
        MockProvider::OpenRouter => ("authorization", "Bearer "),
        MockProvider::ElevenLabs => ("xi-api-key", ""),
        MockProvider::Fal => ("authorization", "Key "),
    }
}

/// The registry of the shipped providers against the mock servers, with fal checking keys with
/// the default image model of the catalog (what the application does, never a hardcoded name).
fn registry(mocks: &MockProviders) -> ProviderRegistry {
    let (catalog, _) = Catalog::load_embedded(None);
    let endpoint = catalog
        .default_for(Capability::Image)
        .expect("the catalog has a default image model")
        .model_id
        .clone();
    let adapters = mocks.adapters();
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(adapters.openrouter));
    registry.register(Arc::new(FalAdapter::new(
        FalConfig::with_base_url(mocks.base_url(MockProvider::Fal)),
        endpoint,
    )));
    registry.register_with_voices(Arc::new(adapters.elevenlabs));
    registry
}

async fn open_engine(
    workspace: PathBuf,
    secrets: &Arc<MemoryStore>,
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

/// An engine over a temporary workspace, the mock providers and an in-memory keychain.
struct Env {
    engine: Arc<Engine>,
    mocks: MockProviders,
    secrets: Arc<MemoryStore>,
    tmp: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        Self::with_catalog_override(None).await
    }

    /// Like [`new`](Self::new), with `<workspace>/catalog.override.json` = `catalog_override`.
    async fn with_catalog_override(catalog_override: Option<&Value>) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        if let Some(content) = catalog_override {
            std::fs::create_dir_all(&workspace).unwrap();
            std::fs::write(
                workspace.join("catalog.override.json"),
                serde_json::to_vec(content).unwrap(),
            )
            .unwrap();
        }
        let mocks = MockProviders::start().await;
        let secrets = Arc::new(MemoryStore::new());
        let engine = open_engine(workspace, &secrets, registry(&mocks)).await;
        Self {
            engine,
            mocks,
            secrets,
            tmp,
        }
    }

    /// An engine whose three providers do not answer: the servers are stopped.
    async fn unreachable() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mocks = MockProviders::start().await;
        let registry = registry(&mocks);
        drop(mocks); // closes the three ports
        let secrets = Arc::new(MemoryStore::new());
        let engine = open_engine(tmp.path().join("workspace"), &secrets, registry).await;
        Self {
            engine,
            // Not used by the engine: only here so that the struct is complete.
            mocks: MockProviders::start().await,
            secrets,
            tmp,
        }
    }

    fn workspace(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }

    /// "Restarts the application": closes the engine and opens a new one on the same workspace,
    /// keychain and providers.
    async fn restart(mut self) -> Self {
        let workspace = self.workspace();
        drop(self.engine);
        self.engine = open_engine(workspace, &self.secrets, registry(&self.mocks)).await;
        self
    }

    /// The key check of the three providers succeeds.
    async fn mount_all_keys_ok(&self) {
        self.mocks.mount_openrouter_key_ok().await;
        self.mocks.mount_elevenlabs_subscription_ok().await;
        self.mocks.mount_fal_pricing_ok().await;
    }

    /// Replaces what `provider` answers to the key check.
    async fn answer_verification(&self, provider: MockProvider, answer: ResponseTemplate) {
        let server = self.mocks.server(provider);
        server.reset().await;
        Mock::given(method("GET"))
            .and(path(verify_path(provider)))
            .respond_with(answer)
            .mount(server)
            .await;
    }

    async fn connect(&self, provider: MockProvider) -> ProviderInfo {
        self.engine
            .set_key(&pid(provider), secret(key_of(provider)))
            .await
            .unwrap()
    }

    async fn info(&self, provider: MockProvider) -> ProviderInfo {
        self.engine
            .list_providers()
            .await
            .into_iter()
            .find(|info| info.id == pid(provider))
            .expect("the provider is listed")
    }

    /// Every request `provider`'s server received.
    async fn requests(&self, provider: MockProvider) -> Vec<Request> {
        self.mocks
            .server(provider)
            .received_requests()
            .await
            .unwrap_or_default()
    }
}

fn json_answer(status: u16, body: Value) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(body)
}

fn model_keys(models: &[tc_catalog::ModelSpec]) -> Vec<String> {
    models.iter().map(tc_catalog::ModelSpec::key).collect()
}

/// A catalog override that marks the model `provider/model` as deprecated.
fn deprecating(provider: &str, model: &str) -> Value {
    let embedded: Value = serde_json::from_str(Catalog::embedded()).unwrap();
    let mut entry = embedded["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["provider"] == provider && m["modelId"] == model)
        .unwrap_or_else(|| panic!("{provider}/{model} is not in the catalog"))
        .clone();
    entry["deprecated"] = json!(true);
    json!({"catalogVersion": 1, "models": [entry]})
}

// ------------------------------------------------------------------ listing (FR-001, FR-005)

#[tokio::test]
async fn the_services_are_listed_with_their_names_and_capabilities_before_any_key() {
    let env = Env::new().await;

    let listed = env.engine.list_providers().await;

    let summary: Vec<_> = listed
        .iter()
        .map(|info| {
            (
                info.id.as_str().to_owned(),
                info.display_name.clone(),
                info.capabilities.clone(),
                info.has_key,
                info.status,
                info.last_verified_at,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "elevenlabs".to_owned(),
                "ElevenLabs".to_owned(),
                vec![Capability::Voice, Capability::Music, Capability::Sfx],
                false,
                ConnectionStatus::Unknown,
                None
            ),
            (
                "fal".to_owned(),
                "fal.ai".to_owned(),
                vec![
                    Capability::Image,
                    Capability::Video,
                    Capability::LipSync,
                    Capability::Music,
                    Capability::Sfx
                ],
                false,
                ConnectionStatus::Unknown,
                None
            ),
            (
                "openrouter".to_owned(),
                "OpenRouter".to_owned(),
                vec![Capability::Text],
                false,
                ConnectionStatus::Unknown,
                None
            ),
            // The local voice service is in the catalog; this registry has no adapter for it
            // (see `provider_voix.rs` for the service itself).
            (
                "voix".to_owned(),
                "Voix locale (Voxtral / Ming)".to_owned(),
                vec![Capability::Voice],
                false,
                ConnectionStatus::Unknown,
                None
            ),
        ]
    );
    assert!(listed.iter().all(|info| info.account.is_none()));
    let needing_a_key: Vec<_> = listed
        .iter()
        .filter(|info| info.needs_key)
        .map(|info| info.id.as_str())
        .collect();
    assert_eq!(needing_a_key, ["elevenlabs", "fal", "openrouter"]);
}

#[tokio::test]
async fn a_provider_of_the_catalog_without_adapter_is_listed_but_cannot_be_connected() {
    // The registry only knows OpenRouter; the catalog also names fal, ElevenLabs and voix.
    let tmp = tempfile::tempdir().unwrap();
    let mocks = MockProviders::start().await;
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(mocks.adapters().openrouter));
    let secrets = Arc::new(MemoryStore::new());
    let engine = open_engine(tmp.path().join("workspace"), &secrets, registry).await;

    let listed = engine.list_providers().await;

    let ids: Vec<_> = listed.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["elevenlabs", "fal", "openrouter", "voix"]);
    let fal = &listed[1];
    assert_eq!(
        fal.capabilities,
        [
            Capability::Image,
            Capability::Video,
            Capability::LipSync,
            Capability::Music,
            Capability::Sfx
        ],
        "taken from the catalog models when there is no adapter"
    );

    let error = engine
        .set_key(&provider_id("fal"), secret(test_keys().fal))
        .await
        .expect_err("nothing can verify this key");
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert!(
        secrets.get("fal").await.unwrap().is_none(),
        "a key that cannot be verified is not stored"
    );
}

#[tokio::test]
async fn a_provider_unknown_to_the_registry_and_the_catalog_is_refused() {
    let env = Env::new().await;
    let ghost = provider_id("replicate");

    let set = env.engine.set_key(&ghost, secret("some-key-1234")).await;
    let verify = env.engine.verify(&ghost).await;
    let delete = env.engine.delete_key(&ghost).await;

    for result in [set, verify, delete] {
        assert_eq!(
            result.expect_err("unknown provider").kind,
            AppErrorKind::NotFound
        );
    }
    assert!(env.secrets.get("replicate").await.unwrap().is_none());
}

// ------------------------------------------------------------ scenario 1: a valid key connects

#[tokio::test]
async fn pasting_a_valid_key_verifies_it_and_connects_the_service() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;

    for provider in MockProvider::ALL {
        let before = env.info(provider).await;
        assert!(!before.has_key);
        assert_eq!(before.status, ConnectionStatus::Unknown);

        let info = env.connect(provider).await;

        assert_eq!(info.id, pid(provider));
        assert!(info.has_key, "{provider:?}");
        assert_eq!(info.status, ConnectionStatus::Connected, "{provider:?}");
        assert!(info.last_verified_at.is_some(), "{provider:?}");
        assert!(
            info.account.is_some(),
            "the account is returned: {provider:?}"
        );

        // What the next listing says is what the verification said.
        let listed = env.info(provider).await;
        assert!(listed.has_key);
        assert_eq!(listed.status, ConnectionStatus::Connected);
        assert_eq!(listed.last_verified_at, info.last_verified_at);
        assert!(listed.account.is_none(), "the account is not stored");
    }
}

#[tokio::test]
async fn the_account_of_a_verified_key_is_returned() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;

    let router = env.connect(MockProvider::OpenRouter).await.account.unwrap();
    let eleven = env.connect(MockProvider::ElevenLabs).await.account.unwrap();

    assert_eq!(router.label.as_deref(), Some("Toon Creator"));
    assert_eq!(router.credit_usd, Some(UsdMicros::new(74_500_000)));
    assert!(
        eleven.detail.as_deref().unwrap().contains("starter"),
        "{eleven:?}"
    );
}

#[tokio::test]
async fn the_key_goes_to_its_own_provider_only_with_the_right_scheme() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    for provider in MockProvider::ALL {
        env.connect(provider).await;
    }

    for provider in MockProvider::ALL {
        let requests = env.requests(provider).await;
        assert!(!requests.is_empty(), "{provider:?} was asked");
        let (header, prefix) = auth_header(provider);
        let expected = format!("{prefix}{}", key_of(provider));
        for request in &requests {
            let sent = request
                .headers
                .get(header)
                .unwrap_or_else(|| panic!("{provider:?}: no {header} header"));
            assert_eq!(sent.to_str().unwrap(), expected, "{provider:?}");
        }
        // No other key ever reached this server (constitution II).
        for other in MockProvider::ALL
            .into_iter()
            .filter(|other| *other != provider)
        {
            for request in &requests {
                let everything = format!("{:?} {}", request.headers, request.url);
                assert!(
                    !everything.contains(key_of(other)),
                    "{other:?}'s key reached {provider:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn fal_checks_the_key_with_the_default_image_model_of_the_catalog() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;

    env.connect(MockProvider::Fal).await;

    let endpoint = env
        .engine
        .catalog()
        .default_for(Capability::Image)
        .unwrap()
        .model_id
        .clone();
    let requests = env.requests(MockProvider::Fal).await;
    assert_eq!(requests.len(), 1, "one free call");
    let asked: Vec<_> = requests[0]
        .url
        .query_pairs()
        .filter(|(name, _)| name == "endpoint_id")
        .map(|(_, value)| value.into_owned())
        .collect();
    assert_eq!(asked, [endpoint]);
}

#[tokio::test]
async fn the_key_is_trimmed_before_it_is_stored_and_sent() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    let key = key_of(MockProvider::OpenRouter);

    let info = env
        .engine
        .set_key(
            &pid(MockProvider::OpenRouter),
            secret(&format!("  {key}\n")),
        )
        .await
        .unwrap();

    assert_eq!(info.status, ConnectionStatus::Connected);
    let stored = env.secrets.get("openrouter").await.unwrap().unwrap();
    assert_eq!(stored.expose_secret(), key);
    let requests = env.requests(MockProvider::OpenRouter).await;
    assert_eq!(
        requests[0].headers.get("authorization").unwrap(),
        format!("Bearer {key}").as_str()
    );
}

#[tokio::test]
async fn an_empty_key_is_refused_and_nothing_is_stored_or_sent() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;

    for blank in ["", "   ", "\n\t"] {
        let error = env
            .engine
            .set_key(&pid(MockProvider::OpenRouter), secret(blank))
            .await
            .expect_err("a blank key");
        assert_eq!(error.kind, AppErrorKind::Validation, "{blank:?}");
    }

    assert!(env.secrets.get("openrouter").await.unwrap().is_none());
    assert!(env.requests(MockProvider::OpenRouter).await.is_empty());
    assert_eq!(
        env.info(MockProvider::OpenRouter).await.status,
        ConnectionStatus::Unknown
    );
}

#[tokio::test]
async fn replacing_a_key_resets_the_status_and_verifies_the_new_key() {
    let env = Env::new().await;
    env.answer_verification(
        MockProvider::OpenRouter,
        json_answer(401, load_fixture("openrouter", "key_401.json")),
    )
    .await;
    let bad = env.connect(MockProvider::OpenRouter).await;
    assert_eq!(bad.status, ConnectionStatus::InvalidKey);

    env.mocks.server(MockProvider::OpenRouter).reset().await;
    env.mocks.mount_openrouter_key_ok().await;
    let good = env
        .engine
        .set_key(
            &pid(MockProvider::OpenRouter),
            secret("sk-or-v1-the-second-key-0123456789abcdef"),
        )
        .await
        .unwrap();

    assert_eq!(good.status, ConnectionStatus::Connected);
    let stored = env.secrets.get("openrouter").await.unwrap().unwrap();
    assert_eq!(
        stored.expose_secret(),
        "sk-or-v1-the-second-key-0123456789abcdef"
    );
    let last = env
        .requests(MockProvider::OpenRouter)
        .await
        .pop()
        .expect("a request");
    assert!(
        last.headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap()
            .ends_with("the-second-key-0123456789abcdef")
    );
}

// --------------------------------------------- scenario 2: an invalid or empty account is not connected

#[tokio::test]
async fn a_refused_key_is_stored_but_not_connected() {
    let env = Env::new().await;
    env.answer_verification(
        MockProvider::OpenRouter,
        json_answer(401, load_fixture("openrouter", "key_401.json")),
    )
    .await;
    env.answer_verification(
        MockProvider::ElevenLabs,
        json_answer(401, load_fixture("elevenlabs", "subscription_401.json")),
    )
    .await;
    env.answer_verification(
        MockProvider::Fal,
        json_answer(401, load_fixture("fal", "pricing_401.json")),
    )
    .await;

    for provider in MockProvider::ALL {
        let info = env.connect(provider).await;

        assert_eq!(info.status, ConnectionStatus::InvalidKey, "{provider:?}");
        assert!(
            info.has_key,
            "the user can see and replace it: {provider:?}"
        );
        assert_eq!(info.last_verified_at, None, "never verified: {provider:?}");
        assert!(info.account.is_none());
        assert_eq!(
            env.engine.settings().providers[&pid(provider)].last_status,
            ConnectionStatus::InvalidKey
        );
    }
    // Nothing is offered for the services that refuse the key.
    for capability in Capability::ALL {
        assert!(env.engine.catalog_for(capability).await.is_empty());
    }
}

#[tokio::test]
async fn an_account_without_credit_is_no_credit() {
    let env = Env::new().await;
    env.answer_verification(
        MockProvider::OpenRouter,
        json_answer(402, load_fixture("openrouter", "chat_402.json")),
    )
    .await;
    env.answer_verification(
        MockProvider::ElevenLabs,
        json_answer(402, load_fixture("elevenlabs", "tts_402.json")),
    )
    .await;
    env.answer_verification(
        MockProvider::Fal,
        json_answer(403, load_fixture("fal", "error_403_locked.json")),
    )
    .await;

    for provider in MockProvider::ALL {
        let info = env.connect(provider).await;

        assert_eq!(info.status, ConnectionStatus::NoCredit, "{provider:?}");
        assert!(info.has_key);
        assert_eq!(info.last_verified_at, None);
    }
    assert!(env.engine.catalog_for(Capability::Text).await.is_empty());
}

#[tokio::test]
async fn a_service_that_does_not_answer_is_unreachable() {
    let env = Env::unreachable().await;

    for provider in MockProvider::ALL {
        let info = env.connect(provider).await;

        assert_eq!(info.status, ConnectionStatus::Unreachable, "{provider:?}");
        assert!(info.has_key, "the key is kept: {provider:?}");
        assert_eq!(info.last_verified_at, None);
    }
}

#[tokio::test]
async fn a_busy_or_failing_service_is_unreachable_not_invalid() {
    let env = Env::new().await;
    let busy = ResponseTemplate::new(429).insert_header("Retry-After", "3");
    let failing = ResponseTemplate::new(503);

    env.answer_verification(MockProvider::OpenRouter, busy)
        .await;
    env.answer_verification(MockProvider::ElevenLabs, failing)
        .await;

    assert_eq!(
        env.connect(MockProvider::OpenRouter).await.status,
        ConnectionStatus::Unreachable
    );
    assert_eq!(
        env.connect(MockProvider::ElevenLabs).await.status,
        ConnectionStatus::Unreachable
    );
}

#[tokio::test]
async fn an_answer_that_is_not_understood_is_never_a_connection() {
    let env = Env::new().await;
    // A captive portal answering 200 with a web page, and a 404.
    env.answer_verification(
        MockProvider::OpenRouter,
        ResponseTemplate::new(200).set_body_raw("<html>login</html>", "text/html"),
    )
    .await;
    env.answer_verification(MockProvider::ElevenLabs, ResponseTemplate::new(404))
        .await;

    for provider in [MockProvider::OpenRouter, MockProvider::ElevenLabs] {
        let info = env.connect(provider).await;
        assert_ne!(info.status, ConnectionStatus::Connected, "{provider:?}");
    }
}

// ---------------------------------------------------------------------------- verify

#[tokio::test]
async fn verify_without_a_key_says_the_service_is_not_connected() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;

    let error = env
        .engine
        .verify(&pid(MockProvider::Fal))
        .await
        .expect_err("no key");

    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    assert!(env.requests(MockProvider::Fal).await.is_empty());
}

#[tokio::test]
async fn verifying_again_follows_what_the_provider_says_now() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    let connected = env.connect(MockProvider::Fal).await;
    let first_check = connected.last_verified_at.unwrap();

    // The key is revoked: the status follows, the time of the last good check stays.
    env.answer_verification(
        MockProvider::Fal,
        json_answer(401, load_fixture("fal", "pricing_401.json")),
    )
    .await;
    let revoked = env.engine.verify(&pid(MockProvider::Fal)).await.unwrap();
    assert_eq!(revoked.status, ConnectionStatus::InvalidKey);
    assert_eq!(revoked.last_verified_at, Some(first_check));
    assert!(env.engine.catalog_for(Capability::Video).await.is_empty());

    // The key works again.
    tokio::time::sleep(Duration::from_millis(5)).await;
    env.answer_verification(
        MockProvider::Fal,
        json_answer(200, load_fixture("fal", "pricing_ok.json")),
    )
    .await;
    let again = env.engine.verify(&pid(MockProvider::Fal)).await.unwrap();
    assert_eq!(again.status, ConnectionStatus::Connected);
    assert!(again.last_verified_at.unwrap() > first_check);
    assert!(!env.engine.catalog_for(Capability::Video).await.is_empty());
}

#[tokio::test]
async fn a_verification_that_ends_after_the_key_was_deleted_is_discarded() {
    let env = Env::new().await;
    env.answer_verification(
        MockProvider::OpenRouter,
        json_answer(200, load_fixture("openrouter", "key_ok.json"))
            .set_delay(Duration::from_millis(500)),
    )
    .await;
    env.secrets
        .set("openrouter", secret(key_of(MockProvider::OpenRouter)))
        .await
        .unwrap();
    let router = pid(MockProvider::OpenRouter);

    let (verified, deleted) = tokio::join!(env.engine.verify(&router), async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        env.engine.delete_key(&router).await
    });

    let verified = verified.unwrap();
    deleted.unwrap();
    assert!(!verified.has_key);
    assert_eq!(verified.status, ConnectionStatus::Unknown);
    assert!(
        env.engine
            .settings()
            .providers
            .get(&router)
            .is_none_or(|saved| saved.last_status != ConnectionStatus::Connected),
        "the late answer about a deleted key must not mark the service connected"
    );
    assert!(env.engine.catalog_for(Capability::Text).await.is_empty());
}

// ------------------------------------------------------ scenario 3: the models a key unlocks

#[tokio::test]
async fn models_appear_when_their_service_is_connected_default_first() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    let video_default = env
        .engine
        .catalog()
        .default_for(Capability::Video)
        .unwrap()
        .model_ref();

    assert!(
        env.engine.catalog_for(Capability::Video).await.is_empty(),
        "no service connected yet"
    );

    env.connect(MockProvider::Fal).await;
    let video = env.engine.catalog_for(Capability::Video).await;

    let expected = env
        .engine
        .catalog()
        .for_capability(Capability::Video)
        .filter(|model| model.provider == pid(MockProvider::Fal) && !model.deprecated)
        .count();
    assert!(expected > 1, "the catalog offers several video models");
    assert_eq!(video.len(), expected);
    assert!(
        video
            .iter()
            .all(|model| model.capability == Capability::Video
                && model.provider == pid(MockProvider::Fal)
                && !model.deprecated)
    );
    assert_eq!(
        video[0].model_ref(),
        video_default,
        "the default comes first"
    );
    let others: Vec<_> = video[1..]
        .iter()
        .map(|model| model.display_name.to_lowercase())
        .collect();
    let mut sorted = others.clone();
    sorted.sort();
    assert_eq!(others, sorted, "the others are sorted by name");

    // The other steps follow their own service.
    assert!(env.engine.catalog_for(Capability::Text).await.is_empty());
    assert!(env.engine.catalog_for(Capability::Voice).await.is_empty());
    assert!(!env.engine.catalog_for(Capability::Image).await.is_empty());
    assert!(!env.engine.catalog_for(Capability::LipSync).await.is_empty());
}

#[tokio::test]
async fn a_step_served_by_two_services_lists_the_connected_ones_only() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    let music_default = env
        .engine
        .catalog()
        .default_for(Capability::Music)
        .unwrap()
        .key();

    env.connect(MockProvider::Fal).await;
    let only_fal = env.engine.catalog_for(Capability::Music).await;
    assert!(
        only_fal
            .iter()
            .all(|m| m.provider == pid(MockProvider::Fal))
    );
    assert!(!only_fal.is_empty());

    env.connect(MockProvider::ElevenLabs).await;
    let both = env.engine.catalog_for(Capability::Music).await;

    assert!(both.len() > only_fal.len());
    assert_eq!(
        both[0].key(),
        music_default,
        "the default of the catalog first"
    );
    assert!(both.iter().any(|m| m.provider == pid(MockProvider::Fal)));
    assert!(
        both.iter()
            .any(|m| m.provider == pid(MockProvider::ElevenLabs))
    );
}

#[tokio::test]
async fn deprecated_models_are_not_offered() {
    let (catalog, _) = Catalog::load_embedded(None);
    let video_default = catalog.default_for(Capability::Video).unwrap().clone();
    let other = catalog
        .for_capability(Capability::Video)
        .find(|model| {
            model.model_id != video_default.model_id && model.provider == video_default.provider
        })
        .unwrap()
        .clone();
    let env =
        Env::with_catalog_override(Some(&deprecating(other.provider.as_str(), &other.model_id)))
            .await;
    env.mount_all_keys_ok().await;
    assert!(env.engine.catalog_warnings().is_empty());

    env.connect(MockProvider::Fal).await;
    let video = env.engine.catalog_for(Capability::Video).await;

    assert!(!model_keys(&video).contains(&other.key()), "{video:?}");
    assert_eq!(
        video.len(),
        catalog.for_capability(Capability::Video).count() - 1
    );
    assert_eq!(video[0].key(), video_default.key());
}

#[tokio::test]
async fn a_deprecated_default_is_neither_offered_nor_the_default_model() {
    let (catalog, _) = Catalog::load_embedded(None);
    let video_default = catalog.default_for(Capability::Video).unwrap().clone();
    let env = Env::with_catalog_override(Some(&deprecating(
        video_default.provider.as_str(),
        &video_default.model_id,
    )))
    .await;
    env.mount_all_keys_ok().await;
    env.connect(MockProvider::Fal).await;

    let video = env.engine.catalog_for(Capability::Video).await;
    let default = env.engine.default_model(Capability::Video).unwrap();

    assert!(!video.is_empty());
    assert!(!model_keys(&video).contains(&video_default.key()));
    assert_ne!(default, video_default.model_ref());
    let spec = env.engine.catalog().get(&default).unwrap();
    assert!(!spec.deprecated && spec.capability == Capability::Video);
}

// ------------------------------------------------------------------ scenario 4: deleting a key

#[tokio::test]
async fn deleting_a_key_removes_it_and_the_models_that_depended_on_it() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    env.connect(MockProvider::Fal).await;
    env.connect(MockProvider::ElevenLabs).await;
    assert!(!env.engine.catalog_for(Capability::Video).await.is_empty());

    let info = env
        .engine
        .delete_key(&pid(MockProvider::Fal))
        .await
        .unwrap();

    assert!(!info.has_key);
    assert_eq!(info.status, ConnectionStatus::Unknown);
    assert_eq!(info.last_verified_at, None);
    assert!(
        env.secrets.get("fal").await.unwrap().is_none(),
        "gone from the keychain"
    );
    assert_eq!(
        env.engine.settings().providers[&pid(MockProvider::Fal)].last_status,
        ConnectionStatus::Unknown
    );
    assert!(env.engine.catalog_for(Capability::Video).await.is_empty());
    assert!(env.engine.catalog_for(Capability::Image).await.is_empty());
    // The other service is untouched.
    assert!(env.info(MockProvider::ElevenLabs).await.has_key);
    assert!(!env.engine.catalog_for(Capability::Voice).await.is_empty());
    // Music is still offered, by ElevenLabs only.
    assert!(
        env.engine
            .catalog_for(Capability::Music)
            .await
            .iter()
            .all(|m| m.provider == pid(MockProvider::ElevenLabs))
    );
}

#[tokio::test]
async fn a_step_whose_service_was_deleted_still_names_its_model_but_the_service_is_to_connect() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    env.connect(MockProvider::Fal).await;
    let fal = pid(MockProvider::Fal);
    env.engine.delete_key(&fal).await.unwrap();

    let default = env
        .engine
        .default_model(Capability::Video)
        .expect("a default");

    assert_eq!(default.provider, fal);
    let error = env.engine.provider_key(&fal).await.expect_err("no key");
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
}

#[tokio::test]
async fn deleting_twice_or_without_a_key_is_not_an_error() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    let router = pid(MockProvider::OpenRouter);

    let never_set = env.engine.delete_key(&router).await.unwrap();
    assert!(!never_set.has_key);

    env.connect(MockProvider::OpenRouter).await;
    env.engine.delete_key(&router).await.unwrap();
    let again = env.engine.delete_key(&router).await.unwrap();
    assert!(!again.has_key);
    assert_eq!(again.status, ConnectionStatus::Unknown);
}

// -------------------------------------------------------------------------------- restart

#[tokio::test]
async fn statuses_are_kept_when_the_application_is_restarted() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    env.connect(MockProvider::Fal).await;
    env.answer_verification(
        MockProvider::ElevenLabs,
        json_answer(401, load_fixture("elevenlabs", "subscription_401.json")),
    )
    .await;
    env.connect(MockProvider::ElevenLabs).await;
    let before = env.engine.list_providers().await;
    let asked = env.requests(MockProvider::Fal).await.len();

    let env = env.restart().await;
    let after = env.engine.list_providers().await;

    assert_eq!(after, before);
    assert_eq!(
        env.info(MockProvider::Fal).await.status,
        ConnectionStatus::Connected
    );
    assert_eq!(
        env.info(MockProvider::ElevenLabs).await.status,
        ConnectionStatus::InvalidKey
    );
    assert!(!env.engine.catalog_for(Capability::Video).await.is_empty());
    assert_eq!(
        env.requests(MockProvider::Fal).await.len(),
        asked,
        "nothing is re-verified (and nothing paid) at startup"
    );
}

#[tokio::test]
async fn a_key_that_disappeared_from_the_keychain_is_not_connected_any_more() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;
    env.connect(MockProvider::Fal).await;
    // The user removed the entry with the keychain manager, behind our back.
    env.secrets.delete("fal").await.unwrap();

    let info = env.info(MockProvider::Fal).await;

    assert!(!info.has_key);
    assert_eq!(info.status, ConnectionStatus::Unknown);
    assert_eq!(info.last_verified_at, None);
    assert!(env.engine.catalog_for(Capability::Video).await.is_empty());
}

// ------------------------------------------------------------------- the default model

#[tokio::test]
async fn the_default_model_is_the_one_of_the_catalog_until_the_user_chooses() {
    let env = Env::new().await;

    for capability in Capability::ALL {
        let expected = env
            .engine
            .catalog()
            .default_for(capability)
            .unwrap()
            .model_ref();
        assert_eq!(
            env.engine.default_model(capability),
            Some(expected),
            "{capability}"
        );
    }
}

#[tokio::test]
async fn the_chosen_default_model_is_kept_across_restarts() {
    let env = Env::new().await;
    let chosen = env
        .engine
        .catalog()
        .for_capability(Capability::Video)
        .find(|model| {
            Some(model.model_ref()) != env.engine.default_model(Capability::Video)
                && !model.deprecated
        })
        .unwrap()
        .model_ref();

    // The service need not be connected yet: the choice is remembered.
    let settings = env
        .engine
        .set_default_model(Capability::Video, chosen.clone())
        .unwrap();
    assert_eq!(settings.default_models[&Capability::Video], chosen);
    assert_eq!(
        env.engine.default_model(Capability::Video),
        Some(chosen.clone())
    );

    let env = env.restart().await;
    assert_eq!(env.engine.default_model(Capability::Video), Some(chosen));
    let text = env
        .engine
        .catalog()
        .default_for(Capability::Text)
        .unwrap()
        .model_ref();
    assert_eq!(
        env.engine.default_model(Capability::Text),
        Some(text),
        "the other steps keep the catalog default"
    );
}

#[tokio::test]
async fn a_default_that_does_not_fit_the_step_is_refused() {
    let env = Env::new().await;
    let image = env
        .engine
        .catalog()
        .default_for(Capability::Image)
        .unwrap()
        .model_ref();
    let ghost = ModelRef::new(pid(MockProvider::Fal), "does/not-exist");

    let wrong_step = env
        .engine
        .set_default_model(Capability::Video, image)
        .expect_err("an image model is not a video model");
    let unknown = env
        .engine
        .set_default_model(Capability::Video, ghost)
        .expect_err("not in the catalog");

    assert_eq!(wrong_step.kind, AppErrorKind::Validation);
    assert!(
        wrong_step.message.contains("capabilityMismatch"),
        "{wrong_step}"
    );
    assert_eq!(unknown.kind, AppErrorKind::Validation);
    assert!(unknown.message.contains("unknown"), "{unknown}");
    assert!(
        env.engine.settings().default_models.is_empty(),
        "nothing was saved"
    );
}

#[tokio::test]
async fn a_deprecated_model_cannot_become_the_default() {
    let (catalog, _) = Catalog::load_embedded(None);
    let other = catalog
        .for_capability(Capability::Video)
        .find(|model| {
            Some(model.model_ref())
                != catalog
                    .default_for(Capability::Video)
                    .map(|m| m.model_ref())
        })
        .unwrap()
        .clone();
    let env =
        Env::with_catalog_override(Some(&deprecating(other.provider.as_str(), &other.model_id)))
            .await;

    let error = env
        .engine
        .set_default_model(Capability::Video, other.model_ref())
        .expect_err("withdrawn model");

    assert_eq!(error.kind, AppErrorKind::Validation);
    assert!(error.message.contains("deprecated"), "{error}");
}

#[tokio::test]
async fn a_saved_default_that_left_the_catalog_falls_back_to_the_catalog_default() {
    let env = Env::new().await;
    env.engine
        .update_settings(|settings| {
            settings.default_models.insert(
                Capability::Video,
                ModelRef::new(pid(MockProvider::Fal), "retired/model"),
            );
        })
        .unwrap();

    let default = env.engine.default_model(Capability::Video).unwrap();

    assert_eq!(
        default,
        env.engine
            .catalog()
            .default_for(Capability::Video)
            .unwrap()
            .model_ref()
    );
}

// ----------------------------------------------------- SC-006: no key anywhere, ever

#[tokio::test]
async fn no_key_is_written_anywhere_in_the_workspace_whatever_happens() {
    let env = Env::new().await;
    env.mount_all_keys_ok().await;

    // Valid keys, then a refused one, an empty account, a service that is down, deletions,
    // a restart: every path through the service.
    for provider in MockProvider::ALL {
        env.connect(provider).await;
    }
    env.answer_verification(
        MockProvider::OpenRouter,
        json_answer(401, load_fixture("openrouter", "key_401.json")),
    )
    .await;
    env.engine
        .verify(&pid(MockProvider::OpenRouter))
        .await
        .unwrap();
    env.answer_verification(
        MockProvider::ElevenLabs,
        json_answer(402, load_fixture("elevenlabs", "tts_402.json")),
    )
    .await;
    env.engine
        .verify(&pid(MockProvider::ElevenLabs))
        .await
        .unwrap();
    env.mocks.server(MockProvider::Fal).reset().await; // 404: not understood
    env.engine.verify(&pid(MockProvider::Fal)).await.unwrap();
    env.engine
        .set_default_model(
            Capability::Voice,
            env.engine
                .catalog()
                .default_for(Capability::Voice)
                .unwrap()
                .model_ref(),
        )
        .unwrap();
    let env = env.restart().await;
    env.engine
        .delete_key(&pid(MockProvider::Fal))
        .await
        .unwrap();

    // What the engine hands to the UI carries no key either.
    let listed = serde_json::to_string(&env.engine.list_providers().await).unwrap();
    let settings = serde_json::to_string(&env.engine.settings()).unwrap();
    for key in test_keys().all() {
        assert!(!listed.contains(key));
        assert!(!settings.contains(key));
        assert!(!format!("{:?}", env.engine.list_providers().await).contains(key));
    }

    // Still in the keychain (they were not deleted), but nowhere on disk.
    assert!(env.secrets.get("openrouter").await.unwrap().is_some());
    let workspace = env.workspace();
    secrets_audit(&workspace, &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
    secrets_audit(env.tmp.path(), &test_keys().all())
        .unwrap_or_else(|findings| panic!("keys found on disk: {findings:?}"));
}

#[tokio::test]
async fn an_error_never_echoes_the_key() {
    let env = Env::new().await;
    // A provider that echoes the key it received in its error message.
    let key = key_of(MockProvider::OpenRouter);
    env.answer_verification(
        MockProvider::OpenRouter,
        ResponseTemplate::new(400).set_body_json(json!({
            "error": {"code": 400, "message": format!("bad request for key {key}")}
        })),
    )
    .await;

    let info = env.connect(MockProvider::OpenRouter).await;

    assert_ne!(info.status, ConnectionStatus::Connected);
    assert!(!format!("{info:?}").contains(key));
    let missing = env
        .engine
        .verify(&pid(MockProvider::Fal))
        .await
        .expect_err("no fal key");
    assert!(!format!("{missing} {missing:?}").contains(key));
}

#[test]
fn provider_info_has_the_shape_of_the_contract() {
    let info = ProviderInfo {
        id: provider_id("fal"),
        display_name: "fal.ai".to_owned(),
        capabilities: vec![Capability::Image, Capability::LipSync],
        needs_key: true,
        has_key: true,
        status: ConnectionStatus::Connected,
        last_verified_at: Some("2026-11-26T10:00:00Z".parse().unwrap()),
        base_url: None,
        default_base_url: None,
        account: None,
        last_error: None,
    };

    assert_eq!(
        serde_json::to_value(&info).unwrap(),
        json!({
            "id": "fal",
            "displayName": "fal.ai",
            "capabilities": ["Image", "LipSync"],
            "needsKey": true,
            "hasKey": true,
            "status": "Connected",
            "lastVerifiedAt": "2026-11-26T10:00:00Z"
        }),
        "no `account` unless the service was just verified, no address for a service of the cloud"
    );
    let with_account = ProviderInfo {
        account: Some(tc_providers::AccountStatus {
            label: Some("Toon Creator".to_owned()),
            credit_usd: Some(UsdMicros::new(1_500_000)),
            detail: None,
        }),
        ..info
    };
    let json = serde_json::to_value(&with_account).unwrap();
    assert_eq!(json["account"]["label"], "Toon Creator");
    assert_eq!(json["account"]["creditUsd"], 1_500_000);

    // The service of the machine: no key, an address, and why the last check failed.
    let local = ProviderInfo {
        id: provider_id("voix"),
        display_name: "Voix locale (Voxtral / Ming)".to_owned(),
        capabilities: vec![Capability::Voice],
        needs_key: false,
        has_key: false,
        status: ConnectionStatus::Unreachable,
        last_verified_at: None,
        base_url: Some("http://192.168.1.20:8767".to_owned()),
        default_base_url: Some("http://127.0.0.1:8767".to_owned()),
        account: None,
        last_error: Some("start it with `voix api on`".to_owned()),
    };
    assert_eq!(
        serde_json::to_value(&local).unwrap(),
        json!({
            "id": "voix",
            "displayName": "Voix locale (Voxtral / Ming)",
            "capabilities": ["Voice"],
            "needsKey": false,
            "hasKey": false,
            "status": "Unreachable",
            "lastVerifiedAt": null,
            "baseUrl": "http://192.168.1.20:8767",
            "defaultBaseUrl": "http://127.0.0.1:8767",
            "lastError": "start it with `voix api on`"
        })
    );
}

#[tokio::test]
async fn listing_never_calls_a_provider() {
    // It works with every server stopped, and nothing is sent anywhere.
    let env = Env::unreachable().await;

    let listed = env.engine.list_providers().await;

    assert_eq!(
        listed.len(),
        4,
        "the three services with a key, and the local one"
    );
}
