//! The providers service (US1, FR-001..FR-005): connect an AI service with the user's own key,
//! check it, forget it, and list the models the connected services unlock.
//!
//! Everything is a method of [`Engine`]:
//!
//! * [`Engine::list_providers`] / [`Engine::set_key`] / [`Engine::verify`] /
//!   [`Engine::delete_key`] return a [`ProviderInfo`], the payload of the `providers_list`,
//!   `provider_set_key`, `provider_verify` and `provider_delete_key` commands;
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

use std::collections::BTreeSet;
use std::sync::Arc;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tc_catalog::ModelSpec;
use tc_domain::{
    AppSettings, Capability, ConnectionStatus, ModelRef, ProviderId, ProviderSettings, Timestamp,
    ValidationError, now,
};
use tc_providers::redact::{redact, register_secret};
use tc_providers::{AccountStatus, ProviderAdapter, ProviderError, ProviderErrorKind};

use crate::engine::Engine;
use crate::error::AppError;

/// Names shown for the services of the first version. Any other service is shown by its id.
const DISPLAY_NAMES: [(&str, &str); 3] = [
    ("openrouter", "OpenRouter"),
    ("fal", "fal.ai"),
    ("elevenlabs", "ElevenLabs"),
];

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
    /// A key is stored in the keychain.
    pub has_key: bool,
    /// Outcome of the last check of that key (`Unknown` without a key).
    pub status: ConnectionStatus,
    /// When the key was last found valid.
    pub last_verified_at: Option<Timestamp>,
    /// What the check that has just been run says about the account. Only set by
    /// [`Engine::set_key`] and [`Engine::verify`] when the key was accepted; never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountStatus>,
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
    /// * `Validation` (`key.empty`) for a blank key: nothing is stored, nothing is sent;
    /// * `Io` when the keychain cannot be written, or the settings saved.
    pub async fn set_key(
        &self,
        provider: &ProviderId,
        key: SecretString,
    ) -> Result<ProviderInfo, AppError> {
        self.adapter_of(provider)?;
        let trimmed = key.expose_secret().trim();
        if trimmed.is_empty() {
            return Err(ValidationError::new("key", "key.empty").into());
        }
        register_secret(trimmed);
        let stored = SecretString::from(trimmed.to_owned());
        drop(key);

        self.update_settings(|settings| {
            settings.providers.insert(
                provider.clone(),
                ProviderSettings {
                    enabled: true,
                    last_verified_at: None,
                    last_status: ConnectionStatus::Unknown,
                },
            );
        })?;
        self.secret_store().set(provider.as_str(), stored).await?;
        self.verify(provider).await
    }

    /// Checks the stored key of `provider` with a free call and records the outcome.
    ///
    /// `Ok` becomes `Connected` (and `lastVerifiedAt` = now); a refused key `InvalidKey`; an
    /// empty account `NoCredit`; no answer (network, `429`, `5xx`) or an answer that is not
    /// understood `Unreachable`. After a failure `lastVerifiedAt` keeps the time of the last
    /// successful check.
    ///
    /// If the key is replaced or deleted while the check is running, the answer concerns a key
    /// that is gone: it is dropped, and the current state is returned.
    ///
    /// # Errors
    ///
    /// `NotFound` without an adapter, `ProviderNotConnected` without a key, `Io` when the
    /// keychain or the settings cannot be used.
    pub async fn verify(&self, provider: &ProviderId) -> Result<ProviderInfo, AppError> {
        let adapter = self.adapter_of(provider)?;
        let key = self.provider_key(provider).await?;

        let outcome = adapter.verify_key(&key, self.http()).await;

        if !self.still_stored(provider, &key).await? {
            tracing::info!(%provider, "the key changed during its verification: the answer is dropped");
            return Ok(self.provider_info(provider, &self.settings()).await);
        }
        let (status, account) = match outcome {
            Ok(account) => (ConnectionStatus::Connected, Some(sanitized(account))),
            Err(error) => {
                tracing::info!(%provider, %error, "the key could not be verified");
                (status_of(&error), None)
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
        Ok(info)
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
    /// `NotFound` for a service nobody knows, `Io` when the keychain cannot be used.
    pub async fn delete_key(&self, provider: &ProviderId) -> Result<ProviderInfo, AppError> {
        if !self.known_providers().contains(provider) {
            return Err(AppError::not_found(format!("provider {provider}")));
        }
        self.secret_store().delete(provider.as_str()).await?;
        let mut settings = self.settings();
        if settings.providers.contains_key(provider) {
            settings = self.update_settings(|settings| {
                settings
                    .providers
                    .insert(provider.clone(), ProviderSettings::default());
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
            if checked && self.registry().get(provider).is_some() && self.has_key(provider).await {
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

    /// The keychain still holds exactly `key` for `provider`.
    async fn still_stored(
        &self,
        provider: &ProviderId,
        key: &SecretString,
    ) -> Result<bool, AppError> {
        let current = self.secret_store().get(provider.as_str()).await?;
        Ok(current.is_some_and(|current| current.expose_secret() == key.expose_secret()))
    }

    /// The state of `provider` according to `settings` and the keychain.
    async fn provider_info(&self, provider: &ProviderId, settings: &AppSettings) -> ProviderInfo {
        let has_key = self.has_key(provider).await;
        let (status, last_verified_at) = match settings.providers.get(provider) {
            // A status says nothing about a key that is not there any more.
            Some(saved) if has_key => (saved.last_status, saved.last_verified_at),
            _ => (ConnectionStatus::Unknown, None),
        };
        ProviderInfo {
            id: provider.clone(),
            display_name: display_name(provider),
            capabilities: self.capabilities_of(provider),
            has_key,
            status,
            last_verified_at,
            account: None,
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
    DISPLAY_NAMES
        .iter()
        .find(|(id, _)| *id == provider.as_str())
        .map_or_else(|| provider.to_string(), |(_, name)| (*name).to_owned())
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
