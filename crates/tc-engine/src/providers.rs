//! The providers service (US1, FR-001..FR-005): connect an AI service with the user's own key,
//! check it, forget it, and list the models the connected services unlock.
//!
//! Everything is a method of [`Engine`]:
//!
//! * [`Engine::list_providers`] / [`Engine::set_key`] / [`Engine::verify`] /
//!   [`Engine::delete_key`] / [`Engine::set_provider_base_url`] return a [`ProviderInfo`], the
//!   payload of the `providers_list`, `provider_set_key`, `provider_verify`,
//!   `provider_delete_key` and `provider_set_base_url` commands;
//! * [`Engine::catalog_for`] is `catalog_list`: the models of one step that a **connected**
//!   service serves, deprecated ones left out;
//! * [`Engine::default_model`] / [`Engine::set_default_model`] are the model chosen for each step.
//!
//! # Where things live
//!
//! The key lives in the secret store (the OS keychain) and nowhere else (constitution II): it is
//! never returned, logged or put in an error, and every key seen here is registered with the
//! redaction layer. `settings.json` holds only the outcome of the last check
//! (`providers.<id>.lastStatus` / `lastVerifiedAt`, data-model.md section 3).
//!
//! # What "connected" means
//!
//! A service is connected when the keychain holds a key for it **and** the last check of that
//! key succeeded. The status in `settings.json` is trusted at startup (nothing is re-verified, and
//! nothing is paid, when the application starts), but a status is never shown for a key that is no
//! longer in the keychain: it reads `Unknown`.
//!
//! A failed check is not an error of the operation: the key stays stored (so that the user sees
//! it, and can replace it) and the returned [`ProviderInfo`] carries the status that tells the UI
//! what to say: `InvalidKey` (key refused), `NoCredit` (account empty) or `Unreachable` (the
//! service did not answer, or answered something that is not "this key works").
//!
//! A service that needs no key (the local voice service `voix`, see `SERVICES`) is connected when
//! its last check succeeded: the keychain is never read nor written for it,
//! [`Engine::provider_key`] hands its adapter an empty key, and the check is the adapter's own
//! (`GET /etat`). Its address (`providers.<id>.baseUrl`) is a setting:
//! [`Engine::set_provider_base_url`].

use std::collections::BTreeSet;
use std::sync::Arc;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tc_catalog::ModelSpec;
use tc_domain::{
    AppSettings, Capability, ConnectionStatus, ModelRef, ProviderId, Timestamp, ValidationError,
    VoiceAssignment, VoiceOrigin, now,
};
use tc_providers::redact::{redact, register_secret};
use tc_providers::{AccountStatus, ProviderAdapter, ProviderError, ProviderErrorKind};

use crate::engine::Engine;
use crate::error::AppError;

/// What the application knows about a service of the first version, as data: how it is shown,
/// whether it needs a key, how many calls it takes at once, and how its voices are tied to its
/// models. Any other service (a model of an override catalog) is shown by its id, needs a key and
/// follows the settings.
struct Service {
    /// The `ProviderId`.
    id: &'static str,
    /// The name shown in the UI.
    display_name: &'static str,
    /// A key is stored in the keychain and checked. `false` for the service of the machine.
    needs_key: bool,
    /// How many jobs it runs at the same time, whatever `maxConcurrentJobsPerProvider` says
    /// (the local voice service does one synthesis at a time).
    max_concurrent_jobs: Option<u8>,
    /// For a service whose voices only work with the model of their own engine: the catalog
    /// model (`modelId`) that speaks `voice_id`.
    voice_model: Option<fn(&str) -> Option<&'static str>>,
    /// For a service whose voices are not all stored as the id the request carries: that id,
    /// from the stored one and the description the voice was made from.
    request_voice_id: Option<fn(&str, Option<&str>) -> String>,
}

/// The services of the first version.
const SERVICES: [Service; 4] = [
    Service {
        id: "openrouter",
        display_name: "OpenRouter",
        needs_key: true,
        max_concurrent_jobs: None,
        voice_model: None,
        request_voice_id: None,
    },
    Service {
        id: "fal",
        display_name: "fal.ai",
        needs_key: true,
        max_concurrent_jobs: None,
        voice_model: None,
        request_voice_id: None,
    },
    Service {
        id: "elevenlabs",
        display_name: "ElevenLabs",
        needs_key: true,
        max_concurrent_jobs: None,
        voice_model: None,
        request_voice_id: None,
    },
    Service {
        id: "voix",
        display_name: "Voix locale (Voxtral / Ming)",
        needs_key: false,
        max_concurrent_jobs: Some(1),
        voice_model: Some(tc_providers::voix::model_for_voice_id),
        request_voice_id: Some(tc_providers::voix::request_voice_id),
    },
];

fn service(provider: &ProviderId) -> Option<&'static Service> {
    SERVICES
        .iter()
        .find(|service| service.id == provider.as_str())
}

/// The service needs an API key. Every service does but the ones of the machine.
#[must_use]
pub fn needs_key(provider: &ProviderId) -> bool {
    service(provider).is_none_or(|service| service.needs_key)
}

/// How many jobs `provider` runs at the same time whatever the settings say, when it has a limit
/// of its own.
pub(crate) fn service_job_limit(provider: &ProviderId) -> Option<u8> {
    service(provider).and_then(|service| service.max_concurrent_jobs)
}

/// The catalog model of `provider` that speaks the voice `voice_id`, when the voices of that
/// service belong to a model each.
pub(crate) fn voice_model_for(provider: &ProviderId, voice_id: &str) -> Option<&'static str> {
    service(provider)?.voice_model?(voice_id)
}

/// The voice id a request carries for `voice`: a voice described by a text travels with its
/// description (see `tc_providers::voix::request_voice_id`); any other is sent as stored.
pub(crate) fn request_voice_id(voice: &VoiceAssignment) -> String {
    let description = match &voice.origin {
        VoiceOrigin::Designed { description } => Some(description.as_str()),
        _ => None,
    };
    match service(&voice.provider).and_then(|service| service.request_voice_id) {
        Some(request_voice_id) => request_voice_id(&voice.voice_id, description),
        None => voice.voice_id.clone(),
    }
}

/// `voice` bound to the model of its own engine when the service ties voices to models and
/// the voice is not bound yet (`VoiceAssignment::model`).
pub(crate) fn bound_to_its_model(mut voice: VoiceAssignment) -> VoiceAssignment {
    if voice.model.is_none() {
        voice.model = voice_model_for(&voice.provider, &voice.voice_id).map(str::to_owned);
    }
    voice
}

/// A service as the settings screen shows it (contracts/tauri-commands.md, "Réglages et
/// services"). It never carries the key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    /// The service (`"fal"`).
    pub id: ProviderId,
    /// Its name (`"fal.ai"`).
    pub display_name: String,
    /// The steps it can serve.
    pub capabilities: Vec<Capability>,
    /// The service needs an API key. `false` for the local voice service: the screen shows its
    /// address and « Verify » instead of a key field.
    #[serde(default = "default_needs_key")]
    pub needs_key: bool,
    /// A key is stored in the keychain (always `false` for a service that needs none).
    pub has_key: bool,
    /// Outcome of the last check (`Unknown` for a service that needs a key and has none).
    pub status: ConnectionStatus,
    /// When the service was last found working.
    pub last_verified_at: Option<Timestamp>,
    /// The address the user chose for a service that runs on the machine (`None` = the default
    /// one, see [`default_base_url`](Self::default_base_url)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The address that applies when none was chosen, for a service whose address is a setting
    /// (`None` for the services of the cloud).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_base_url: Option<String>,
    /// What the check that has just been run says about the account. Only set by
    /// [`Engine::set_key`] and [`Engine::verify`] when the key was accepted; never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountStatus>,
    /// Why the check that has just been run failed (any key masked, in English: the screen adds
    /// its own advice). Only set by [`Engine::set_key`] and [`Engine::verify`]; never stored.
    /// For the local voice service it says how to start it (`voix api on`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

fn default_needs_key() -> bool {
    true
}

impl Engine {
    // ----------------------------------------------------------------------------------- listing

    /// Every service the application knows (an adapter in the registry or a model in the
    /// catalog), sorted by id, with its state. Calls no provider.
    ///
    /// An unreadable keychain is not an error here: the services then show as having no key (and
    /// `doctor` says why), so that the settings screen can still be displayed.
    pub async fn list_providers(&self) -> Vec<ProviderInfo> {
        let settings = self.settings();
        let mut listed = Vec::new();
        for provider in self.known_providers() {
            listed.push(self.provider_info(&provider, &settings).await);
        }
        listed
    }

    // ------------------------------------------------------------------------------------ keys

    /// Stores the key of `provider` in the keychain (replacing any previous one), then checks it
    /// at once (acceptance scenario 1). Returns the state after the check.
    ///
    /// The key is trimmed. The status of the service is reset to `Unknown` before the check, so
    /// that nothing says "connected" about a key that has not been verified.
    ///
    /// # Errors
    ///
    /// * `NotFound` when no adapter can check keys of `provider`;
    /// * `Validation` (`key.notNeeded`) for a service that needs no key; (`key.empty`) for a
    ///   blank key: nothing is stored, nothing is sent;
    /// * `Io` when the keychain cannot be written, or the settings saved.
    pub async fn set_key(
        &self,
        provider: &ProviderId,
        key: SecretString,
    ) -> Result<ProviderInfo, AppError> {
        self.adapter_of(provider)?;
        if !needs_key(provider) {
            return Err(key_not_needed(provider));
        }
        let trimmed = key.expose_secret().trim();
        if trimmed.is_empty() {
            return Err(ValidationError::new("key", "key.empty").into());
        }
        register_secret(trimmed);
        let stored = SecretString::from(trimmed.to_owned());
        drop(key);

        self.update_settings(|settings| {
            let saved = settings.providers.entry(provider.clone()).or_default();
            saved.enabled = true;
            saved.last_verified_at = None;
            saved.last_status = ConnectionStatus::Unknown;
        })?;
        self.secret_store().set(provider.as_str(), stored).await?;
        self.verify(provider).await
    }

    /// Checks the stored key of `provider` with a free call and records the outcome. A service
    /// that needs no key is checked the same way, without a key (`GET /etat` for the local voice
    /// service).
    ///
    /// `Ok` becomes `Connected` (and `lastVerifiedAt` = now); a refused key `InvalidKey`; an
    /// empty account `NoCredit`; no answer (network, `429`, `5xx`) or an answer that is not
    /// understood `Unreachable`, with the reason in [`ProviderInfo::last_error`]. After a failure
    /// `lastVerifiedAt` keeps the time of the last successful check.
    ///
    /// If the key is replaced or deleted (or the address of a local service changed) while the
    /// check is running, the answer concerns something that is gone: it is dropped, and the
    /// current state is returned.
    ///
    /// # Errors
    ///
    /// `NotFound` without an adapter, `ProviderNotConnected` without a key, `Io` when the
    /// keychain or the settings cannot be used.
    pub async fn verify(&self, provider: &ProviderId) -> Result<ProviderInfo, AppError> {
        let adapter = self.adapter_of(provider)?;
        let key = self.provider_key(provider).await?;
        let address = self.saved_base_url(provider);

        let outcome = adapter.verify_key(&key, self.http()).await;

        if !self.still_current(provider, &key, &address).await? {
            tracing::info!(%provider, "the key or the address changed during its verification: the answer is dropped");
            return Ok(self.provider_info(provider, &self.settings()).await);
        }
        let (status, account, last_error) = match outcome {
            Ok(account) => (ConnectionStatus::Connected, Some(sanitized(account)), None),
            Err(error) => {
                tracing::info!(%provider, %error, "the service could not be verified");
                (status_of(&error), None, Some(redact(&error.message)))
            }
        };
        let settings = self.update_settings(|settings| {
            let saved = settings.providers.entry(provider.clone()).or_default();
            saved.last_status = status;
            if status == ConnectionStatus::Connected {
                saved.last_verified_at = Some(now());
            }
        })?;
        let mut info = self.provider_info(provider, &settings).await;
        info.account = account;
        info.last_error = last_error;
        Ok(info)
    }

    // ----------------------------------------------------------------------------- address

    /// Sets the address of a service that runs on the machine (the local voice service), or
    /// goes back to its default address with `None` (or a blank text). The adapter is replaced at
    /// once: nothing needs a restart, and the next call of the service goes to the new address.
    /// The address is saved without its trailing slash.
    ///
    /// The status of the service goes back to `Unknown` (what the old address answered says
    /// nothing about the new one): nothing is called here, the screen follows with
    /// [`verify`](Self::verify).
    ///
    /// # Errors
    ///
    /// * `NotFound` when nobody knows `provider`, or no adapter serves it;
    /// * `Validation` (`baseUrl.notSupported`) for a service of the cloud, whose address is not a
    ///   setting; (`providers.<id>.baseUrl` / `baseUrl.invalid`) when the text is not an
    ///   `http://` or `https://` address;
    /// * `Io` when the settings cannot be written.
    pub async fn set_provider_base_url(
        &self,
        provider: &ProviderId,
        base_url: Option<String>,
    ) -> Result<ProviderInfo, AppError> {
        if !self.known_providers().contains(provider) {
            return Err(AppError::not_found(format!("provider {provider}")));
        }
        if tc_providers::default_base_url(provider).is_none() {
            return Err(ValidationError::new("baseUrl", "baseUrl.notSupported")
                .with_param("provider", provider)
                .into());
        }
        self.adapter_of(provider)?;
        let wanted = base_url
            .map(|text| text.trim().trim_end_matches('/').to_owned())
            .filter(|text| !text.is_empty());
        let settings = self.update_settings(|settings| {
            let saved = settings.providers.entry(provider.clone()).or_default();
            saved.base_url.clone_from(&wanted);
            saved.last_status = ConnectionStatus::Unknown;
            saved.last_verified_at = None;
        })?;
        self.point_provider_at(provider, wanted.as_deref());
        Ok(self.provider_info(provider, &settings).await)
    }

    /// Removes the key of `provider` from the keychain and forgets its status (acceptance
    /// scenario 4). Deleting a key that is not there is not an error.
    ///
    /// The models of the service disappear from [`catalog_for`](Self::catalog_for); the default
    /// models that came from it are kept, so that the steps that depend on it can say that the
    /// service must be connected again.
    ///
    /// # Errors
    ///
    /// `NotFound` for a service nobody knows, `Validation` (`key.notNeeded`) for a service that
    /// needs no key, `Io` when the keychain cannot be used.
    pub async fn delete_key(&self, provider: &ProviderId) -> Result<ProviderInfo, AppError> {
        if !self.known_providers().contains(provider) {
            return Err(AppError::not_found(format!("provider {provider}")));
        }
        if !needs_key(provider) {
            return Err(key_not_needed(provider));
        }
        self.secret_store().delete(provider.as_str()).await?;
        let mut settings = self.settings();
        if settings.providers.contains_key(provider) {
            settings = self.update_settings(|settings| {
                if let Some(saved) = settings.providers.get_mut(provider) {
                    // The address of a service is not part of its key.
                    let base_url = saved.base_url.take();
                    *saved = tc_domain::ProviderSettings::default();
                    saved.base_url = base_url;
                }
            })?;
        }
        Ok(self.provider_info(provider, &settings).await)
    }

    // ------------------------------------------------------------------------------------ models

    /// The models of `capability` the user can pick from (FR-003): those of the services that are
    /// connected (a key is stored and its last check succeeded), without the deprecated ones.
    /// The default model of the catalog comes first, then the others by name.
    pub async fn catalog_for(&self, capability: Capability) -> Vec<ModelSpec> {
        let settings = self.settings();
        let mut connected = BTreeSet::new();
        for provider in self.catalog().providers() {
            let checked = settings
                .providers
                .get(provider)
                .is_some_and(|saved| saved.last_status == ConnectionStatus::Connected);
            if checked
                && self.registry().get(provider).is_some()
                && (!needs_key(provider) || self.has_key(provider).await)
            {
                connected.insert(provider.clone());
            }
        }

        let catalog_default = self
            .catalog()
            .default_for(capability)
            .map(ModelSpec::model_ref);
        let mut models: Vec<ModelSpec> = self
            .catalog()
            .for_capability(capability)
            .filter(|model| !model.deprecated && connected.contains(&model.provider))
            .cloned()
            .collect();
        models.sort_by_cached_key(|model| {
            (
                Some(model.model_ref()) != catalog_default,
                model.display_name.to_lowercase(),
                model.model_id.clone(),
            )
        });
        models
    }

    /// The model used for `capability` when nothing says otherwise: the user's choice if it is
    /// still in the catalog (for that step, and not withdrawn), else the default of the catalog.
    /// The service of that model may not be connected: the step then reports that it must be.
    #[must_use]
    pub fn default_model(&self, capability: Capability) -> Option<ModelRef> {
        let chosen = self.settings().default_models.remove(&capability);
        chosen
            .filter(|model| self.is_offerable(model, capability))
            .or_else(|| {
                let catalog = self.catalog();
                catalog
                    .default_for(capability)
                    .filter(|model| !model.deprecated)
                    .or_else(|| {
                        catalog
                            .for_capability(capability)
                            .find(|model| !model.deprecated)
                    })
                    .map(ModelSpec::model_ref)
            })
    }

    /// Chooses the default model of `capability` and saves it in `settings.json`; returns the new
    /// settings.
    ///
    /// # Errors
    ///
    /// `Validation` when the model is not in the catalog (`defaultModel.unknown`), is a model of
    /// another step (`defaultModel.capabilityMismatch`) or is deprecated (`defaultModel.deprecated`);
    /// `Io` when the settings cannot be written.
    pub fn set_default_model(
        &self,
        capability: Capability,
        model: ModelRef,
    ) -> Result<AppSettings, AppError> {
        let path = format!("defaultModels.{capability}");
        let violation = |code: &str| {
            ValidationError::new(path.clone(), code)
                .with_param("provider", &model.provider)
                .with_param("model", &model.model)
        };
        let Some(spec) = self.catalog().get(&model) else {
            return Err(violation("defaultModel.unknown").into());
        };
        if spec.capability != capability {
            return Err(violation("defaultModel.capabilityMismatch")
                .with_param("expected", capability)
                .with_param("found", spec.capability)
                .into());
        }
        if spec.deprecated {
            return Err(violation("defaultModel.deprecated").into());
        }
        self.update_settings(|settings| {
            settings.default_models.insert(capability, model);
        })
    }

    // ------------------------------------------------------------------------------------ helpers

    /// The services known to the registry or the catalog, sorted.
    fn known_providers(&self) -> BTreeSet<ProviderId> {
        let mut known: BTreeSet<ProviderId> = self.registry().ids().into_iter().collect();
        known.extend(self.catalog().providers().into_iter().cloned());
        known
    }

    /// The adapter that checks and uses the keys of `provider`.
    fn adapter_of(&self, provider: &ProviderId) -> Result<Arc<dyn ProviderAdapter>, AppError> {
        self.registry()
            .get(provider)
            .ok_or_else(|| AppError::not_found(format!("provider {provider}")))
    }

    /// A key is in the keychain. An unreadable keychain counts as "no key" (and is logged).
    async fn has_key(&self, provider: &ProviderId) -> bool {
        match self.secret_store().get(provider.as_str()).await {
            Ok(key) => key.is_some(),
            Err(error) => {
                tracing::warn!(%provider, %error, "the keychain cannot be read");
                false
            }
        }
    }

    /// The keychain still holds exactly `key` for `provider` (a service that needs no key: its
    /// address is still `address`).
    async fn still_current(
        &self,
        provider: &ProviderId,
        key: &SecretString,
        address: &Option<String>,
    ) -> Result<bool, AppError> {
        if !needs_key(provider) {
            return Ok(self.saved_base_url(provider) == *address);
        }
        let current = self.secret_store().get(provider.as_str()).await?;
        Ok(current.is_some_and(|current| current.expose_secret() == key.expose_secret()))
    }

    /// The address the user chose for `provider`.
    fn saved_base_url(&self, provider: &ProviderId) -> Option<String> {
        self.settings()
            .providers
            .get(provider)
            .and_then(|saved| saved.base_url.clone())
    }

    /// The state of `provider` according to `settings` and the keychain.
    async fn provider_info(&self, provider: &ProviderId, settings: &AppSettings) -> ProviderInfo {
        let needs_key = needs_key(provider);
        let has_key = needs_key && self.has_key(provider).await;
        let saved = settings.providers.get(provider);
        let (status, last_verified_at) = match saved {
            // A status says nothing about a key that is not there any more.
            Some(saved) if has_key || !needs_key => (saved.last_status, saved.last_verified_at),
            _ => (ConnectionStatus::Unknown, None),
        };
        ProviderInfo {
            id: provider.clone(),
            display_name: display_name(provider),
            capabilities: self.capabilities_of(provider),
            needs_key,
            has_key,
            status,
            last_verified_at,
            base_url: saved.and_then(|saved| saved.base_url.clone()),
            default_base_url: tc_providers::default_base_url(provider),
            account: None,
            last_error: None,
        }
    }

    /// What `provider` can do: what its adapter says, or else what the catalog has of it.
    fn capabilities_of(&self, provider: &ProviderId) -> Vec<Capability> {
        if let Some(adapter) = self.registry().get(provider) {
            return adapter.capabilities().to_vec();
        }
        let offered: BTreeSet<Capability> = self
            .catalog()
            .models()
            .iter()
            .filter(|model| &model.provider == provider)
            .map(|model| model.capability)
            .collect();
        offered.into_iter().collect()
    }

    /// `model` can be the default of `capability`.
    fn is_offerable(&self, model: &ModelRef, capability: Capability) -> bool {
        self.catalog()
            .get(model)
            .is_some_and(|spec| spec.capability == capability && !spec.deprecated)
    }
}

/// The name of a service in the UI.
fn display_name(provider: &ProviderId) -> String {
    service(provider).map_or_else(
        || provider.to_string(),
        |service| service.display_name.to_owned(),
    )
}

/// The refusal to store, or to delete, the key of a service that has none.
fn key_not_needed(provider: &ProviderId) -> AppError {
    ValidationError::new("key", "key.notNeeded")
        .with_param("provider", provider)
        .into()
}

/// What a failed check says about the connection. Only the two kinds that are about the key or
/// the account have their own status; everything else (no answer, `429`, `5xx`, an answer that
/// is not understood) means "could not confirm that the key works".
fn status_of(error: &ProviderError) -> ConnectionStatus {
    match error.kind {
        ProviderErrorKind::InvalidKey => ConnectionStatus::InvalidKey,
        ProviderErrorKind::NoCredit => ConnectionStatus::NoCredit,
        _ => ConnectionStatus::Unreachable,
    }
}

/// The account as shown to the user, with anything that looks like a key masked (a provider may
/// name a key after its value).
fn sanitized(account: AccountStatus) -> AccountStatus {
    AccountStatus {
        label: account.label.map(|label| redact(&label)),
        credit_usd: account.credit_usd,
        detail: account.detail.map(|detail| redact(&detail)),
    }
}
