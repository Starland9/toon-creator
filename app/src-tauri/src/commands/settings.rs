//! Settings and services commands (US1, contracts/tauri-commands.md "Réglages et services"):
//! the application settings, the connection of the AI services with the user's own keys, the
//! models those services unlock, and the default model of each step.
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic
//! is tested without a window (`cargo test -p toon-creator-app`).
//!
//! **Keys (constitution II).** A key enters through [`provider_set_key`] as a `String` (IPC
//! carries nothing else) and is wrapped into a [`SecretString`] at once; it is stored in the
//! keychain by the engine and never comes back: no DTO has a field for it, no error carries it,
//! and nothing here logs the arguments of a command.

use secrecy::SecretString;
use serde::Deserialize;
use specta::Type;
use tauri::State;
use tc_catalog::ModelSpec;
use tc_domain::{AppSettings, Capability, ModelRef, ProviderId, UiLanguage, UsdMicros};
use tc_engine::{AppError, Engine};

use crate::dto::ProviderInfoDto;
use crate::error::CommandError;
use crate::state::Shell;

// ------------------------------------------------------------------------------------ settings

/// The changes `settings_update` applies: only the fields that are present are changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Type)]
#[serde(default, rename_all = "camelCase")]
pub struct SettingsPatch {
    /// Language of the interface.
    pub ui_language: Option<UiLanguage>,
    /// Default spending cap of a new episode (never negative).
    pub default_budget_cap: Option<UsdMicros>,
    /// Where `ffmpeg` is. A blank path means "look it up in the `PATH`" again.
    pub ffmpeg_path: Option<String>,
    /// How many jobs may run at the same time for one service (at least 1).
    pub max_concurrent_jobs_per_provider: Option<u8>,
}

/// The current settings. They never contain a key.
#[tauri::command]
#[specta::specta]
pub fn settings_get(shell: State<'_, Shell>) -> Result<AppSettings, CommandError> {
    let engine = shell.engine()?;
    Ok(get_settings(&engine))
}

/// Changes the settings named by `patch` and returns the new settings. A patch that breaks a rule
/// (a negative cap, no job at a time) is refused as a whole with a `Validation` error. After
/// `ffmpegPath` changed, ffmpeg is looked for again (see `doctor`).
#[tauri::command]
#[specta::specta]
pub async fn settings_update(
    shell: State<'_, Shell>,
    patch: SettingsPatch,
) -> Result<AppSettings, CommandError> {
    let engine = shell.engine()?;
    Ok(update_settings(&engine, patch).await?)
}

/// The logic of [`settings_get`].
#[must_use]
pub fn get_settings(engine: &Engine) -> AppSettings {
    engine.settings()
}

/// The logic of [`settings_update`].
///
/// # Errors
///
/// `Validation` when the resulting settings break a rule (nothing is changed), `Io` when
/// `settings.json` cannot be written.
pub async fn update_settings(
    engine: &Engine,
    patch: SettingsPatch,
) -> Result<AppSettings, AppError> {
    let ffmpeg_changed = patch.ffmpeg_path.is_some();
    let updated = engine.update_settings(|settings| {
        if let Some(language) = patch.ui_language {
            settings.ui_language = language;
        }
        if let Some(cap) = patch.default_budget_cap {
            settings.default_budget_cap = cap;
        }
        if let Some(path) = &patch.ffmpeg_path {
            let path = path.trim();
            settings.ffmpeg_path = (!path.is_empty()).then(|| path.to_owned());
        }
        if let Some(jobs) = patch.max_concurrent_jobs_per_provider {
            settings.max_concurrent_jobs_per_provider = jobs;
        }
    })?;
    if ffmpeg_changed {
        engine.refresh_ffmpeg().await;
    }
    Ok(updated)
}

// ------------------------------------------------------------------------------------ services

/// Every service the application knows, with its state (name, steps, key stored or not, result of
/// the last check). Calls no service.
#[tauri::command]
#[specta::specta]
pub async fn providers_list(shell: State<'_, Shell>) -> Result<Vec<ProviderInfoDto>, CommandError> {
    let engine = shell.engine()?;
    Ok(list_providers(&engine).await)
}

/// Stores the key of a service in the system keychain and checks it at once with a free call.
/// The answer tells the outcome (`status`: connected, refused key, no credit, unreachable); the
/// key itself is never returned.
#[tauri::command]
#[specta::specta]
pub async fn provider_set_key(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    key: String,
) -> Result<ProviderInfoDto, CommandError> {
    // The key is secret from here on: nothing below formats it.
    let key = SecretString::from(key);
    let engine = shell.engine()?;
    Ok(set_provider_key(&engine, &provider_id, key).await?)
}

/// Checks the stored key of a service again (free call).
#[tauri::command]
#[specta::specta]
pub async fn provider_verify(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
) -> Result<ProviderInfoDto, CommandError> {
    let engine = shell.engine()?;
    Ok(verify_provider(&engine, &provider_id).await?)
}

/// Removes the key of a service from the keychain. The models of the service are no longer
/// offered.
#[tauri::command]
#[specta::specta]
pub async fn provider_delete_key(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
) -> Result<ProviderInfoDto, CommandError> {
    let engine = shell.engine()?;
    Ok(delete_provider_key(&engine, &provider_id).await?)
}

/// Sets the address of a service that runs on the machine (the local voice service `voix`),
/// or goes back to its default one with `null` (or a blank text). It takes effect at once, no
/// restart is needed; the status goes back to `Unknown` and nothing is called: the screen follows
/// with `provider_verify`. Refused (`Validation`) when the text is not an `http://` or `https://`
/// address (`providers.<id>.baseUrl` / `baseUrl.invalid`) or when the service is in the cloud
/// (`baseUrl.notSupported`).
#[tauri::command]
#[specta::specta]
pub async fn provider_set_base_url(
    shell: State<'_, Shell>,
    provider_id: ProviderId,
    base_url: Option<String>,
) -> Result<ProviderInfoDto, CommandError> {
    let engine = shell.engine()?;
    Ok(set_provider_base_url(&engine, &provider_id, base_url).await?)
}

/// The logic of [`providers_list`].
pub async fn list_providers(engine: &Engine) -> Vec<ProviderInfoDto> {
    engine
        .list_providers()
        .await
        .into_iter()
        .map(ProviderInfoDto::from)
        .collect()
}

/// The logic of [`provider_set_key`].
///
/// # Errors
///
/// See [`Engine::set_key`].
pub async fn set_provider_key(
    engine: &Engine,
    provider: &ProviderId,
    key: SecretString,
) -> Result<ProviderInfoDto, AppError> {
    engine.set_key(provider, key).await.map(Into::into)
}

/// The logic of [`provider_set_base_url`].
///
/// # Errors
///
/// See [`Engine::set_provider_base_url`].
pub async fn set_provider_base_url(
    engine: &Engine,
    provider: &ProviderId,
    base_url: Option<String>,
) -> Result<ProviderInfoDto, AppError> {
    engine
        .set_provider_base_url(provider, base_url)
        .await
        .map(Into::into)
}

/// The logic of [`provider_verify`].
///
/// # Errors
///
/// See [`Engine::verify`].
pub async fn verify_provider(
    engine: &Engine,
    provider: &ProviderId,
) -> Result<ProviderInfoDto, AppError> {
    engine.verify(provider).await.map(Into::into)
}

/// The logic of [`provider_delete_key`].
///
/// # Errors
///
/// See [`Engine::delete_key`].
pub async fn delete_provider_key(
    engine: &Engine,
    provider: &ProviderId,
) -> Result<ProviderInfoDto, AppError> {
    engine.delete_key(provider).await.map(Into::into)
}

// ------------------------------------------------------------------------------------- models

/// The models the connected services offer for `capability`, or for every step when it is absent
/// (in the order of the steps). Withdrawn (`deprecated`) models are left out, and so are the
/// models of a service that is not connected.
#[tauri::command]
#[specta::specta]
pub async fn catalog_list(
    shell: State<'_, Shell>,
    capability: Option<Capability>,
) -> Result<Vec<ModelSpec>, CommandError> {
    let engine = shell.engine()?;
    Ok(list_catalog(&engine, capability).await)
}

/// What was wrong with the model catalog when it was loaded: one readable line per ignored entry
/// (the rest of the catalog is used). Empty when all is well.
#[tauri::command]
#[specta::specta]
pub fn catalog_warnings(shell: State<'_, Shell>) -> Result<Vec<String>, CommandError> {
    let engine = shell.engine()?;
    Ok(list_catalog_warnings(&engine))
}

/// Reads `<workspace>/catalog.override.json` again and merges it with the embedded catalog (US8,
/// SC-009), with no restart: the models the file adds are offered at once. Returns what was wrong
/// with it, as `catalog_warnings` does (an invalid entry is ignored on its own, a malformed file
/// as a whole, a missing file is normal). Free: no service is called.
#[tauri::command]
#[specta::specta]
pub fn catalog_reload(shell: State<'_, Shell>) -> Result<Vec<String>, CommandError> {
    let engine = shell.engine()?;
    Ok(reload_catalog(&engine))
}

/// The model used for a step when nothing says otherwise: the user's choice, else the catalog's.
/// `null` when the catalog has no model for that step. Its service may not be connected.
#[tauri::command]
#[specta::specta]
pub fn default_model_get(
    shell: State<'_, Shell>,
    capability: Capability,
) -> Result<Option<ModelRef>, CommandError> {
    let engine = shell.engine()?;
    Ok(get_default_model(&engine, capability))
}

/// Chooses the default model of a step and returns the new settings. A model that is not in the
/// catalog, belongs to another step or is withdrawn is refused with a `Validation` error.
#[tauri::command]
#[specta::specta]
pub fn default_model_set(
    shell: State<'_, Shell>,
    capability: Capability,
    model: ModelRef,
) -> Result<AppSettings, CommandError> {
    let engine = shell.engine()?;
    Ok(set_default_model(&engine, capability, model)?)
}

/// The logic of [`catalog_list`].
pub async fn list_catalog(engine: &Engine, capability: Option<Capability>) -> Vec<ModelSpec> {
    let mut models = Vec::new();
    let steps = capability.map_or(Capability::ALL.to_vec(), |one| vec![one]);
    for step in steps {
        models.extend(engine.catalog_for(step).await);
    }
    models
}

/// The logic of [`catalog_warnings`].
#[must_use]
pub fn list_catalog_warnings(engine: &Engine) -> Vec<String> {
    engine
        .catalog_warnings()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The logic of [`catalog_reload`].
#[must_use]
pub fn reload_catalog(engine: &Engine) -> Vec<String> {
    engine
        .reload_catalog()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The logic of [`default_model_get`].
#[must_use]
pub fn get_default_model(engine: &Engine, capability: Capability) -> Option<ModelRef> {
    engine.default_model(capability)
}

/// The logic of [`default_model_set`].
///
/// # Errors
///
/// See [`Engine::set_default_model`].
pub fn set_default_model(
    engine: &Engine,
    capability: Capability,
    model: ModelRef,
) -> Result<AppSettings, AppError> {
    engine.set_default_model(capability, model)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use secrecy::SecretString;
    use serde_json::json;
    use tc_domain::{
        AppSettings, Capability, ConnectionStatus, ModelRef, ProviderId, UiLanguage, UsdMicros,
    };
    use tc_engine::{AppErrorKind, Engine, EngineConfig, NullSink};
    use tc_providers::voix::VoixConfig;
    use tc_providers::{ProviderRegistry, register_voix};
    use tc_secrets::{MemoryStore, SecretStore as _};
    use tc_store::settings::{SETTINGS_FILE, load_settings};
    use tc_testkit::audit::{secrets_audit, test_keys};
    use tc_testkit::media::ffmpeg_available;
    use tc_testkit::mock::{MockProvider, MockProviders};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::error::{CommandError, ErrorKind};

    fn pid(id: &str) -> ProviderId {
        ProviderId::new(id).expect("provider id")
    }

    fn secret(value: &str) -> SecretString {
        SecretString::from(value.to_owned())
    }

    /// An engine over a temporary workspace, mocked providers and an in-memory keychain.
    struct Env {
        engine: Arc<Engine>,
        mocks: MockProviders,
        secrets: Arc<MemoryStore>,
        _tmp: tempfile::TempDir,
    }

    impl Env {
        async fn new() -> Self {
            let mocks = MockProviders::start().await;
            let registry = mocks.registry();
            Self::with(mocks, registry, None).await
        }

        /// The three servers are stopped: nothing answers.
        async fn unreachable() -> Self {
            let mocks = MockProviders::start().await;
            let registry = mocks.registry();
            let env = Self::with(MockProviders::start().await, registry, None).await;
            drop(mocks);
            env
        }

        /// The three services and the local voice service, which answers at `voix_url`.
        async fn with_voix_at(voix_url: &str) -> Self {
            let mocks = MockProviders::start().await;
            let mut registry = mocks.registry();
            register_voix(&mut registry, VoixConfig::with_base_url(voix_url));
            Self::with(mocks, registry, None).await
        }

        async fn with_catalog_override(content: &str) -> Self {
            let mocks = MockProviders::start().await;
            let registry = mocks.registry();
            Self::with(mocks, registry, Some(content)).await
        }

        async fn with(
            mocks: MockProviders,
            registry: ProviderRegistry,
            catalog_override: Option<&str>,
        ) -> Self {
            let tmp = tempfile::tempdir().expect("temp dir");
            let workspace = tmp.path().join("workspace");
            if let Some(content) = catalog_override {
                std::fs::create_dir_all(&workspace).expect("workspace");
                std::fs::write(workspace.join("catalog.override.json"), content).expect("write");
            }
            let secrets = Arc::new(MemoryStore::new());
            let engine = Engine::open(EngineConfig {
                workspace_dir: workspace,
                secret_store: secrets.clone(),
                registry,
                event_sink: Arc::new(NullSink),
                catalog_override: None,
            })
            .await
            .expect("engine");
            Self {
                engine,
                mocks,
                secrets,
                _tmp: tmp,
            }
        }

        async fn mount_all_keys_ok(&self) {
            self.mocks.mount_openrouter_key_ok().await;
            self.mocks.mount_elevenlabs_subscription_ok().await;
            self.mocks.mount_fal_pricing_ok().await;
        }

        /// The key check of OpenRouter answers `status` and a body that echoes the key.
        async fn openrouter_answers(&self, status: u16) {
            let echoing = json!({"error": {
                "message": format!("No auth credentials found for {}", test_keys().openrouter),
                "code": status
            }});
            Mock::given(method("GET"))
                .and(path("/api/v1/key"))
                .respond_with(ResponseTemplate::new(status).set_body_json(echoing))
                .mount(self.mocks.server(MockProvider::OpenRouter))
                .await;
        }

        fn root(&self) -> &Path {
            self.engine.workspace_root()
        }
    }

    fn json_of<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_string(value).expect("json")
    }

    fn assert_no_key(text: &str) {
        for key in test_keys().all() {
            assert!(!text.contains(key), "a key leaked into: {text}");
        }
    }

    fn has_models(models: &[tc_catalog::ModelSpec], provider: &str) -> bool {
        models
            .iter()
            .any(|model| model.provider.as_str() == provider)
    }

    // ---------------------------------------------------------------------------- providers_list

    #[tokio::test]
    async fn the_services_are_listed_without_a_key_at_first() {
        let env = Env::new().await;

        let listed = list_providers(&env.engine).await;

        // The local voice service is in the catalog even when it has no adapter.
        let ids: Vec<&str> = listed.iter().map(|info| info.id.as_str()).collect();
        assert_eq!(ids, ["elevenlabs", "fal", "openrouter", "voix"]);
        assert!(listed.iter().all(|info| !info.has_key));
        let needing_a_key: Vec<&str> = listed
            .iter()
            .filter(|info| info.needs_key)
            .map(|info| info.id.as_str())
            .collect();
        assert_eq!(needing_a_key, ["elevenlabs", "fal", "openrouter"]);
        assert!(
            listed
                .iter()
                .all(|info| info.status == ConnectionStatus::Unknown)
        );
        let fal = listed
            .iter()
            .find(|info| info.id.as_str() == "fal")
            .unwrap();
        assert_eq!(fal.display_name, "fal.ai");
        assert!(fal.capabilities.contains(&Capability::Video));
    }

    #[tokio::test]
    async fn the_listing_uses_the_names_the_ui_reads() {
        let env = Env::new().await;

        let json = serde_json::to_value(list_providers(&env.engine).await).expect("json");

        let first = json[0].as_object().expect("an object");
        let mut fields: Vec<&str> = first.keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "capabilities",
                "displayName",
                "hasKey",
                "id",
                "lastVerifiedAt",
                "needsKey",
                "status"
            ]
        );
    }

    // ----------------------------------------------------- provider_set_base_url (local service)

    #[tokio::test]
    async fn the_address_of_the_local_service_is_set_then_checked_at_the_new_address() {
        let before = MockServer::start().await;
        let after = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/etat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "service": "voix", "version": "1.0", "moteurs_charges": ["ming"]
            })))
            .mount(&after)
            .await;
        let env = Env::with_voix_at(&before.uri()).await;

        let set = set_provider_base_url(&env.engine, &pid("voix"), Some(after.uri()))
            .await
            .expect("an address");
        assert_eq!(set.base_url.as_deref(), Some(after.uri().as_str()));
        assert_eq!(set.status, ConnectionStatus::Unknown);
        assert!(!set.needs_key && !set.has_key);

        let verified = verify_provider(&env.engine, &pid("voix"))
            .await
            .expect("verified");
        assert_eq!(verified.status, ConnectionStatus::Connected);
        assert!(verified.last_error.is_none());
        assert_eq!(after.received_requests().await.expect("requests").len(), 1);
        assert!(
            before
                .received_requests()
                .await
                .expect("requests")
                .is_empty()
        );
        let saved = load_settings(&env.root().join(SETTINGS_FILE)).expect("settings");
        assert_eq!(
            saved.providers[&pid("voix")].base_url.as_deref(),
            Some(after.uri().as_str())
        );
        // The local service is listed and unlocks its models, with no key anywhere.
        let models = list_catalog(&env.engine, Some(Capability::Voice)).await;
        assert!(has_models(&models, "voix"));
        assert!(env.secrets.get("voix").await.expect("keychain").is_none());
    }

    #[tokio::test]
    async fn a_stopped_local_service_is_unreachable_with_the_command_to_start_it() {
        let env = Env::with_voix_at("http://127.0.0.1:9").await;
        // An address on which nothing listens (the port was free a moment ago), set once the
        // servers of the environment are up so that none of them can take it over.
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = format!("http://{}", free.local_addr().expect("its address"));
        drop(free);
        set_provider_base_url(&env.engine, &pid("voix"), Some(address))
            .await
            .expect("an address");

        let info = verify_provider(&env.engine, &pid("voix"))
            .await
            .expect("an answer, not an error");

        assert_eq!(info.status, ConnectionStatus::Unreachable);
        let json = serde_json::to_value(&info).expect("json");
        assert!(
            json["lastError"]
                .as_str()
                .is_some_and(|reason| reason.contains("voix api on")),
            "{json}"
        );
    }

    #[tokio::test]
    async fn a_wrong_address_or_a_service_of_the_cloud_is_refused() {
        let env = Env::with_voix_at("http://127.0.0.1:9").await;

        let wrong = set_provider_base_url(&env.engine, &pid("voix"), Some("voix.local".into()))
            .await
            .expect_err("not an http address");
        let cloud =
            set_provider_base_url(&env.engine, &pid("fal"), Some("http://127.0.0.1:9".into()))
                .await
                .expect_err("fal is in the cloud");
        let nobody = set_provider_base_url(&env.engine, &pid("nowhere"), None)
            .await
            .expect_err("nobody knows it");

        assert_eq!(wrong.kind, AppErrorKind::Validation);
        assert_eq!(cloud.kind, AppErrorKind::Validation);
        assert_eq!(nobody.kind, AppErrorKind::NotFound);
        assert_eq!(
            get_settings(&env.engine).providers.get(&pid("voix")),
            None,
            "nothing was saved"
        );
    }

    #[tokio::test]
    async fn a_key_is_refused_for_the_local_service_without_touching_the_keychain() {
        let env = Env::with_voix_at("http://127.0.0.1:9").await;

        let error = set_provider_key(&env.engine, &pid("voix"), secret("some-key-0123456789"))
            .await
            .expect_err("no key for this service");

        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(env.secrets.get("voix").await.expect("keychain").is_none());
    }

    // ----------------------------------------------------------------- provider_set_key (scenario 1)

    #[tokio::test]
    async fn a_valid_key_connects_the_service_and_unlocks_its_models() {
        let env = Env::new().await;
        env.mount_all_keys_ok().await;
        assert!(
            list_catalog(&env.engine, Some(Capability::Text))
                .await
                .is_empty()
        );

        let info = set_provider_key(
            &env.engine,
            &pid("openrouter"),
            secret(test_keys().openrouter),
        )
        .await
        .expect("connected");

        assert_eq!(info.status, ConnectionStatus::Connected);
        assert!(info.has_key);
        assert!(info.last_verified_at.is_some());
        assert!(
            info.account.is_some(),
            "what the check says about the account"
        );
        let models = list_catalog(&env.engine, Some(Capability::Text)).await;
        assert!(has_models(&models, "openrouter"));
        // The key is in the keychain, and only there.
        let stored = env
            .secrets
            .get("openrouter")
            .await
            .expect("get")
            .expect("a key");
        assert_eq!(
            secrecy::ExposeSecret::expose_secret(&stored),
            test_keys().openrouter
        );
    }

    #[tokio::test]
    async fn the_key_is_never_in_what_comes_back() {
        let env = Env::new().await;
        env.mount_all_keys_ok().await;
        let mut returned = Vec::new();
        for (id, key) in test_keys().by_provider() {
            let info = set_provider_key(&env.engine, &pid(id), secret(key))
                .await
                .expect("connected");
            returned.push(json_of(&info));
            returned.push(json_of(
                &verify_provider(&env.engine, &pid(id)).await.unwrap(),
            ));
        }
        returned.push(json_of(&list_providers(&env.engine).await));
        returned.push(json_of(&get_settings(&env.engine)));
        returned.push(json_of(&list_catalog(&env.engine, None).await));

        for text in &returned {
            assert_no_key(text);
        }
        secrets_audit(env.root(), &test_keys().all()).expect("no key in the workspace");
    }

    #[tokio::test]
    async fn a_refused_key_says_so_and_is_not_connected() {
        let env = Env::new().await;
        env.openrouter_answers(401).await;

        let info = set_provider_key(
            &env.engine,
            &pid("openrouter"),
            secret(test_keys().openrouter),
        )
        .await
        .expect("the check ran");

        assert_eq!(info.status, ConnectionStatus::InvalidKey);
        assert!(
            info.has_key,
            "the key stays so that the user can replace it"
        );
        assert!(info.last_verified_at.is_none());
        assert_no_key(&json_of(&info));
        assert!(
            list_catalog(&env.engine, Some(Capability::Text))
                .await
                .is_empty(),
            "nothing is enabled by a refused key"
        );
    }

    #[tokio::test]
    async fn an_empty_account_says_so() {
        let env = Env::new().await;
        env.openrouter_answers(402).await;

        let info = set_provider_key(
            &env.engine,
            &pid("openrouter"),
            secret(test_keys().openrouter),
        )
        .await
        .expect("the check ran");

        assert_eq!(info.status, ConnectionStatus::NoCredit);
        assert_no_key(&json_of(&info));
    }

    #[tokio::test]
    async fn a_service_that_does_not_answer_is_unreachable() {
        let env = Env::unreachable().await;

        let info = set_provider_key(
            &env.engine,
            &pid("openrouter"),
            secret(test_keys().openrouter),
        )
        .await
        .expect("the check ran");

        assert_eq!(info.status, ConnectionStatus::Unreachable);
        assert!(info.has_key);
    }

    #[tokio::test]
    async fn a_blank_key_is_refused_and_nothing_is_stored() {
        let env = Env::new().await;

        let error = set_provider_key(&env.engine, &pid("openrouter"), secret("   "))
            .await
            .expect_err("blank");

        let error = CommandError::from(error);
        assert_eq!(error.kind, ErrorKind::Validation);
        assert!(env.secrets.get("openrouter").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_unknown_service_is_refused_without_echoing_the_key() {
        let env = Env::new().await;

        let error = set_provider_key(&env.engine, &pid("nowhere"), secret(test_keys().fal))
            .await
            .expect_err("unknown service");

        let error = CommandError::from(error);
        assert_eq!(error.kind, ErrorKind::NotFound);
        assert_no_key(&json_of(&error));
        assert!(env.secrets.get("nowhere").await.unwrap().is_none());
    }

    // ----------------------------------------------------------------------------- provider_verify

    #[tokio::test]
    async fn verifying_again_updates_the_status() {
        let env = Env::new().await;
        env.openrouter_answers(401).await;
        let first = set_provider_key(
            &env.engine,
            &pid("openrouter"),
            secret(test_keys().openrouter),
        )
        .await
        .expect("checked");
        assert_eq!(first.status, ConnectionStatus::InvalidKey);
        env.mocks.server(MockProvider::OpenRouter).reset().await;
        env.mocks.mount_openrouter_key_ok().await;

        let second = verify_provider(&env.engine, &pid("openrouter"))
            .await
            .expect("checked");

        assert_eq!(second.status, ConnectionStatus::Connected);
        assert!(second.last_verified_at.is_some());
    }

    #[tokio::test]
    async fn verifying_without_a_key_says_the_service_is_not_connected() {
        let env = Env::new().await;

        let error = verify_provider(&env.engine, &pid("fal"))
            .await
            .expect_err("no key");

        assert_eq!(
            CommandError::from(error).kind,
            ErrorKind::ProviderNotConnected
        );
    }

    // ------------------------------------------------------------------ provider_delete_key (scenario 4)

    #[tokio::test]
    async fn deleting_a_key_removes_it_and_the_models_it_unlocked() {
        let env = Env::new().await;
        env.mount_all_keys_ok().await;
        set_provider_key(&env.engine, &pid("fal"), secret(test_keys().fal))
            .await
            .expect("connected");
        assert!(has_models(
            &list_catalog(&env.engine, Some(Capability::Video)).await,
            "fal"
        ));

        let info = delete_provider_key(&env.engine, &pid("fal"))
            .await
            .expect("deleted");

        assert!(!info.has_key);
        assert_eq!(info.status, ConnectionStatus::Unknown);
        assert!(info.last_verified_at.is_none());
        assert!(env.secrets.get("fal").await.unwrap().is_none());
        assert!(
            list_catalog(&env.engine, Some(Capability::Video))
                .await
                .is_empty()
        );
        // Deleting a key that is not there is not an error.
        delete_provider_key(&env.engine, &pid("fal"))
            .await
            .expect("idempotent");
    }

    // -------------------------------------------------------------------------------- catalog_list

    #[tokio::test]
    async fn without_a_connected_service_no_model_is_offered() {
        let env = Env::new().await;

        assert!(list_catalog(&env.engine, None).await.is_empty());
        for capability in Capability::ALL {
            assert!(
                list_catalog(&env.engine, Some(capability)).await.is_empty(),
                "{capability}"
            );
        }
    }

    #[tokio::test]
    async fn the_catalog_is_listed_by_capability_or_all_at_once() {
        let env = Env::new().await;
        env.mount_all_keys_ok().await;
        for (id, key) in test_keys().by_provider() {
            set_provider_key(&env.engine, &pid(id), secret(key))
                .await
                .expect("connected");
        }

        let all = list_catalog(&env.engine, None).await;
        let videos = list_catalog(&env.engine, Some(Capability::Video)).await;

        assert!(!videos.is_empty());
        assert!(videos.iter().all(|m| m.capability == Capability::Video));
        for capability in Capability::ALL {
            assert!(
                all.iter().any(|model| model.capability == capability),
                "{capability} has models once every service is connected"
            );
        }
        assert!(
            videos.iter().all(|video| all.contains(video)),
            "the listing of all steps contains the listing of one"
        );
        assert!(all.iter().all(|model| !model.deprecated));
    }

    #[tokio::test]
    async fn catalog_warnings_are_the_ignored_entries_as_text() {
        let clean = Env::new().await;
        assert!(list_catalog_warnings(&clean.engine).is_empty());

        let broken = Env::with_catalog_override("{ not json").await;

        let warnings = list_catalog_warnings(&broken.engine);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(!warnings[0].is_empty());
    }

    #[tokio::test]
    async fn reloading_the_catalog_reads_the_override_file_again_and_reports_its_problems() {
        let env = Env::new().await;
        assert!(list_catalog_warnings(&env.engine).is_empty());
        let embedded = env.engine.catalog().models().len();
        let file = env.root().join("catalog.override.json");

        // A file that appeared after the start is read on demand: its problems are returned and
        // kept for `catalog_warnings`.
        std::fs::write(&file, "{ not json").expect("write");
        let warnings = reload_catalog(&env.engine);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(list_catalog_warnings(&env.engine), warnings);
        assert_eq!(
            env.engine.catalog().models().len(),
            embedded,
            "a malformed file leaves the embedded catalog"
        );

        // An entry the catalog cannot use is ignored on its own.
        let broken_entry = json!({
            "catalogVersion": 1,
            "updatedAt": "2026-11-26",
            "defaults": {},
            "models": [{
                "provider": "fal",
                "modelId": "fal-ai/broken-video",
                "capability": "Video",
                "displayName": "Broken",
                "pricing": {"kind": "PerSecond", "usdMicrosPerSecond": -5}
            }]
        });
        std::fs::write(&file, broken_entry.to_string()).expect("write");
        let warnings = reload_catalog(&env.engine);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(env.engine.catalog().models().len(), embedded);

        // Fixed: the warnings are gone after the next reload.
        std::fs::remove_file(&file).expect("remove");
        assert!(reload_catalog(&env.engine).is_empty());
        assert!(list_catalog_warnings(&env.engine).is_empty());
    }

    // ------------------------------------------------------------------------------- default models

    #[tokio::test]
    async fn each_step_has_a_default_model_from_the_catalog() {
        let env = Env::new().await;

        for capability in Capability::ALL {
            let model = get_default_model(&env.engine, capability)
                .unwrap_or_else(|| panic!("{capability} has a default"));
            let spec = env.engine.catalog().get(&model).expect("in the catalog");
            assert_eq!(spec.capability, capability);
        }
    }

    #[tokio::test]
    async fn the_chosen_default_model_is_kept_across_a_restart() {
        let env = Env::new().await;
        env.mount_all_keys_ok().await;
        set_provider_key(
            &env.engine,
            &pid("openrouter"),
            secret(test_keys().openrouter),
        )
        .await
        .expect("connected");
        let current = get_default_model(&env.engine, Capability::Text).expect("default");
        let other = list_catalog(&env.engine, Some(Capability::Text))
            .await
            .into_iter()
            .map(|spec| spec.model_ref())
            .find(|model| *model != current)
            .expect("a second text model");

        let settings =
            set_default_model(&env.engine, Capability::Text, other.clone()).expect("chosen");

        assert_eq!(settings.default_models.get(&Capability::Text), Some(&other));
        assert_eq!(
            get_default_model(&env.engine, Capability::Text),
            Some(other.clone())
        );
        let on_disk = load_settings(&env.root().join(SETTINGS_FILE)).expect("settings.json");
        assert_eq!(on_disk.default_models.get(&Capability::Text), Some(&other));
    }

    #[tokio::test]
    async fn a_model_of_another_step_or_an_unknown_one_cannot_be_the_default() {
        let env = Env::new().await;
        let video = get_default_model(&env.engine, Capability::Video).expect("default");

        let wrong_step = set_default_model(&env.engine, Capability::Text, video)
            .expect_err("a video model is not a text model");
        let unknown = set_default_model(
            &env.engine,
            Capability::Text,
            ModelRef::new(pid("openrouter"), "no/such-model"),
        )
        .expect_err("unknown");

        for error in [wrong_step, unknown] {
            assert_eq!(CommandError::from(error).kind, ErrorKind::Validation);
        }
    }

    // ------------------------------------------------------------------------------------ settings

    #[tokio::test]
    async fn settings_are_the_defaults_at_first() {
        let env = Env::new().await;

        let settings = get_settings(&env.engine);

        assert_eq!(settings.ui_language, UiLanguage::Fr);
        assert_eq!(settings.default_budget_cap, AppSettings::DEFAULT_BUDGET_CAP);
        assert_eq!(settings.max_concurrent_jobs_per_provider, 3);
        assert!(settings.ffmpeg_path.is_none());
    }

    #[tokio::test]
    async fn an_update_changes_only_what_the_patch_names_and_is_saved() {
        let env = Env::new().await;

        let updated = update_settings(
            &env.engine,
            SettingsPatch {
                ui_language: Some(UiLanguage::En),
                default_budget_cap: Some(UsdMicros::new(40_000_000)),
                max_concurrent_jobs_per_provider: Some(5),
                ..SettingsPatch::default()
            },
        )
        .await
        .expect("updated");

        assert_eq!(updated.ui_language, UiLanguage::En);
        assert_eq!(updated.default_budget_cap, UsdMicros::new(40_000_000));
        assert_eq!(updated.max_concurrent_jobs_per_provider, 5);
        assert_eq!(updated.ffmpeg_path, None, "untouched");
        assert_eq!(get_settings(&env.engine), updated);
        let on_disk = load_settings(&env.root().join(SETTINGS_FILE)).expect("settings.json");
        assert_eq!(on_disk, updated);
    }

    #[tokio::test]
    async fn an_empty_patch_changes_nothing() {
        let env = Env::new().await;
        let before = get_settings(&env.engine);

        let after = update_settings(&env.engine, SettingsPatch::default())
            .await
            .expect("updated");

        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn an_invalid_patch_is_refused_as_a_whole() {
        let env = Env::new().await;
        let before = get_settings(&env.engine);

        let negative = update_settings(
            &env.engine,
            SettingsPatch {
                ui_language: Some(UiLanguage::En),
                default_budget_cap: Some(UsdMicros::new(-1)),
                ..SettingsPatch::default()
            },
        )
        .await
        .expect_err("a negative cap");
        let no_worker = update_settings(
            &env.engine,
            SettingsPatch {
                max_concurrent_jobs_per_provider: Some(0),
                ..SettingsPatch::default()
            },
        )
        .await
        .expect_err("at least one job at a time");

        for error in [negative, no_worker] {
            assert_eq!(CommandError::from(error).kind, ErrorKind::Validation);
        }
        assert_eq!(get_settings(&env.engine), before, "nothing was applied");
    }

    #[tokio::test]
    async fn changing_the_ffmpeg_path_looks_for_ffmpeg_again() {
        let env = Env::new().await;

        let broken = update_settings(
            &env.engine,
            SettingsPatch {
                ffmpeg_path: Some("/nowhere/ffmpeg".to_owned()),
                ..SettingsPatch::default()
            },
        )
        .await
        .expect("saved even if it does not work");
        assert_eq!(broken.ffmpeg_path.as_deref(), Some("/nowhere/ffmpeg"));
        assert!(env.engine.ffmpeg().is_none());
        let why = env.engine.ffmpeg_error().expect("why ffmpeg is missing");
        assert_eq!(why.kind, AppErrorKind::FfmpegMissing);

        // A blank path means "look in the PATH again".
        let cleared = update_settings(
            &env.engine,
            SettingsPatch {
                ffmpeg_path: Some("  ".to_owned()),
                ..SettingsPatch::default()
            },
        )
        .await
        .expect("cleared");
        assert_eq!(cleared.ffmpeg_path, None);
        assert_eq!(env.engine.ffmpeg().is_some(), ffmpeg_available());
    }

    #[test]
    fn the_patch_is_read_from_the_json_the_ui_sends() {
        let patch: SettingsPatch = serde_json::from_value(json!({
            "uiLanguage": "en",
            "defaultBudgetCap": 12_000_000,
            "ffmpegPath": "/usr/bin/ffmpeg",
            "maxConcurrentJobsPerProvider": 2
        }))
        .expect("patch");
        assert_eq!(
            patch,
            SettingsPatch {
                ui_language: Some(UiLanguage::En),
                default_budget_cap: Some(UsdMicros::new(12_000_000)),
                ffmpeg_path: Some("/usr/bin/ffmpeg".to_owned()),
                max_concurrent_jobs_per_provider: Some(2),
            }
        );

        let partial: SettingsPatch =
            serde_json::from_value(json!({ "uiLanguage": "fr" })).expect("partial");
        assert_eq!(partial.default_budget_cap, None);
        let empty: SettingsPatch = serde_json::from_value(json!({})).expect("empty");
        assert_eq!(empty, SettingsPatch::default());
    }
}
