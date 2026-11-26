//! Adapter of the local voice service « voix » (capability `Voice`, plus the voice library and
//! the listening to a voice described by a text) — contracts/provider-adapter.md section 5bis,
//! research.md section R9.
//!
//! The service runs on the creator's machine (`voix api on`), **without a key**: this adapter
//! never reads the key it is handed and never sends an authorization header, nor an `Origin`
//! (the service refuses browsers). It is free (the catalog price is zero), so none of its calls
//! is billable: a failure is `Transient` whatever the moment, never `Ambiguous`. A service that
//! is not running is a `Transient` connection error whose message tells to run `voix api on`;
//! the engine reads any failed check other than `InvalidKey`/`NoCredit` as "unreachable".
//!
//! Two engines speak: Voxtral (fixed voices, `voxtral:<voix>`, output licence CC BY-NC) and Ming
//! (registered styles `ming:style:<style>` or a voice described by a text,
//! `ming:description`). A voice only works with the model of its own engine, which the adapter
//! checks before any call (see [`model_for_voice_id`] and [`request_voice_id`]).

mod design;
mod error;
mod etat;
mod synthese;
mod voice_id;
mod voices;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{RequestBuilder, Response};
use secrecy::SecretString;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId};

use crate::adapter::{AccountStatus, CallCtx, ProviderAdapter, VoiceDesigner, VoiceLibrary};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{
    CallKind, HttpClient, base_url_override, classify_transport_error, trim_base_url,
};
use crate::types::{
    DesignPreview, GenRequest, PollOutcome, RemoteHandle, Submission, VoicePage, VoiceQuery,
};

pub use design::DEFAULT_SAMPLE_TEXT;
pub use error::map_error;
pub use voice_id::{
    DESCRIPTION_MAX_CHARS, MING_DESCRIPTION_VOICE_ID, ming_style_voice_id, model_for_voice_id,
    request_voice_id, voxtral_voice_id,
};

/// Identifier of the provider in the catalog and the registry.
pub const PROVIDER_ID: &str = "voix";
/// Environment variable that replaces the base URL (tests point it at a mock server).
pub const BASE_URL_ENV: &str = "TOON_VOIX_BASE_URL";
/// The service as it listens by default.
pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8767";

/// Default total time allowed to a synthesis (sending, generating, reading the audio): the first
/// call of an engine loads it, which can take tens of seconds, and changing engine costs a few
/// more. The service does one synthesis at a time, so a request may also wait for another.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

const CAPABILITIES: &[Capability] = &[Capability::Voice];

/// Where the adapter sends its requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoixConfig {
    /// Address of the service, without trailing slash (`http://127.0.0.1:8767`).
    pub base_url: String,
    /// Total time allowed to one synthesis; see [`DEFAULT_REQUEST_TIMEOUT`].
    pub request_timeout: Duration,
}

impl VoixConfig {
    /// A configuration pointing at `base_url` (a trailing slash is dropped).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            base_url: trim_base_url(&base_url.into()),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }

    /// Replaces the time allowed to one synthesis (tests use a short one).
    #[must_use]
    pub fn with_request_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = request_timeout;
        self
    }

    /// The default address unless `lookup` knows [`BASE_URL_ENV`].
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        base_url_override(lookup, BASE_URL_ENV).map_or_else(Self::default, Self::with_base_url)
    }

    /// The default address unless the process environment sets [`BASE_URL_ENV`].
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }
}

impl Default for VoixConfig {
    fn default() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }
}

/// The local voice service.
#[derive(Debug, Clone)]
pub struct VoixAdapter {
    id: ProviderId,
    config: VoixConfig,
}

impl VoixAdapter {
    /// An adapter talking to `config.base_url`.
    pub fn new(config: VoixConfig) -> Self {
        Self {
            id: ProviderId::new(PROVIDER_ID).expect("a valid provider id"),
            config,
        }
    }

    /// An adapter configured from the process environment (see [`BASE_URL_ENV`]).
    pub fn from_env() -> Self {
        Self::new(VoixConfig::from_env())
    }

    pub(crate) fn config(&self) -> &VoixConfig {
        &self.config
    }
}

/// Sends `request` (a free call: any transport failure is `Transient`). A refused connection is
/// the usual failure, that of a service that is not running: its message says how to start it.
pub(crate) async fn send_free(
    adapter: &VoixAdapter,
    request: RequestBuilder,
) -> Result<Response, ProviderError> {
    request.send().await.map_err(|err| {
        let refused = err.is_connect();
        let error = classify_transport_error(err, CallKind::Free);
        if refused {
            ProviderError::new(
                error.kind,
                format!(
                    "the voice service does not answer at {}: start it with `voix api on` ({})",
                    adapter.config().base_url,
                    error.message
                ),
            )
        } else {
            error
        }
    })
}

/// The service answers every synthesis in the same exchange: there is no job to follow.
fn synchronous_only(operation: &str) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("the voice service answers synchronously: there is nothing to {operation}"),
    )
}

fn unsupported_capability(capability: Capability) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("the voice service does not serve the {capability} capability"),
    )
}

#[async_trait]
impl ProviderAdapter for VoixAdapter {
    fn id(&self) -> ProviderId {
        self.id.clone()
    }

    fn capabilities(&self) -> &'static [Capability] {
        CAPABILITIES
    }

    /// Checks that the service runs (`GET /etat`). The key is not read: there is none.
    async fn verify_key(
        &self,
        _key: &SecretString,
        http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError> {
        etat::verify(self, http).await
    }

    async fn submit(
        &self,
        ctx: &CallCtx<'_>,
        model: &ModelSpec,
        req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        match req {
            GenRequest::Voice(voice) => synthese::submit(self, ctx, model, voice).await,
            other => Err(unsupported_capability(other.capability())),
        }
    }

    async fn poll(
        &self,
        _ctx: &CallCtx<'_>,
        _model: &ModelSpec,
        _handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        Err(synchronous_only("poll"))
    }

    async fn cancel(
        &self,
        _ctx: &CallCtx<'_>,
        _handle: &RemoteHandle,
    ) -> Result<(), ProviderError> {
        Err(synchronous_only("cancel"))
    }
}

#[async_trait]
impl VoiceLibrary for VoixAdapter {
    async fn list_voices(
        &self,
        _key: &SecretString,
        http: &HttpClient,
        query: VoiceQuery,
    ) -> Result<VoicePage, ProviderError> {
        voices::list_voices(self, http, query).await
    }
}

#[async_trait]
impl VoiceDesigner for VoixAdapter {
    async fn design_previews(
        &self,
        _key: &SecretString,
        http: &HttpClient,
        description: &str,
        sample_text: Option<&str>,
    ) -> Result<Vec<DesignPreview>, ProviderError> {
        design::design_previews(self, http, description, sample_text).await
    }

    async fn save_designed(
        &self,
        _key: &SecretString,
        _http: &HttpClient,
        generated_voice_id: &str,
        _name: &str,
        description: &str,
    ) -> Result<String, ProviderError> {
        design::save_designed(generated_voice_id, description)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_local_service() {
        assert_eq!(VoixConfig::default().base_url, "http://127.0.0.1:8767");
        assert_eq!(
            VoixConfig::default().request_timeout,
            Duration::from_secs(180)
        );
        assert_eq!(VoixConfig::from_lookup(|_| None), VoixConfig::default());
    }

    #[test]
    fn the_environment_variable_overrides_the_base_url() {
        let config = VoixConfig::from_lookup(|name| {
            (name == "TOON_VOIX_BASE_URL").then(|| " http://192.168.1.20:8767/ ".to_owned())
        });
        assert_eq!(config.base_url, "http://192.168.1.20:8767");
        let other = VoixConfig::from_lookup(|name| {
            (name == "TOON_ELEVENLABS_BASE_URL").then(|| "http://127.0.0.1:9".to_owned())
        });
        assert_eq!(other, VoixConfig::default());
        assert_eq!(
            VoixConfig::from_lookup(|_| Some("  ".to_owned())),
            VoixConfig::default()
        );
    }

    #[test]
    fn the_adapter_id_is_a_valid_provider_id() {
        let adapter = VoixAdapter::new(VoixConfig::default());
        assert_eq!(adapter.id().as_str(), PROVIDER_ID);
        assert_eq!(adapter.capabilities(), &[Capability::Voice]);
    }
}
