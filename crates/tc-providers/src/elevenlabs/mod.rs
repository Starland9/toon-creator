//! ElevenLabs adapter (capabilities `Voice`, `Music`, `Sfx`, plus the voice library)
//! (contracts/provider-adapter.md section 4).

mod alignment;
mod audio;
mod clone;
mod design;
mod error;
mod music;
mod sfx;
mod tts;
mod verify;
mod voices;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::RequestBuilder;
use secrecy::SecretString;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId};

use crate::adapter::{
    AccountStatus, CallCtx, ProviderAdapter, VoiceCloner, VoiceDesigner, VoiceLibrary,
};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{HttpClient, base_url_override, secret_header_value, trim_base_url};
use crate::types::{
    DesignPreview, GenRequest, LocalFile, PollOutcome, RemoteHandle, Submission, VoicePage,
    VoiceQuery,
};

pub use alignment::words_from_alignment;
pub use clone::MAX_CLONE_SAMPLES_BYTES;
pub use design::{
    DESCRIPTION_MAX_CHARS, DESCRIPTION_MIN_CHARS, SAMPLE_TEXT_MAX_CHARS, SAMPLE_TEXT_MIN_CHARS,
};
pub use error::{
    Detail, DetailObject, PLAN_INSUFFICIENT_CODE, ValidationIssue, map_error,
    map_voice_creation_error,
};

/// Identifier of the provider in the catalog and the registry.
pub const PROVIDER_ID: &str = "elevenlabs";
/// Environment variable that replaces the base URL (tests point it at a mock server).
pub const BASE_URL_ENV: &str = "TOON_ELEVENLABS_BASE_URL";
/// The real API.
pub const DEFAULT_BASE_URL: &str = "https://api.elevenlabs.io";

/// Header that carries the key.
const API_KEY_HEADER: &str = "xi-api-key";

/// Default total time allowed to a speech synthesis request (sending, generating, reading the
/// answer). Past it the outcome is unknown and the call is `Ambiguous` (the provider may have
/// billed it).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

const CAPABILITIES: &[Capability] = &[Capability::Voice, Capability::Music, Capability::Sfx];

/// Where the adapter sends its requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevenLabsConfig {
    /// API root, without trailing slash (`https://api.elevenlabs.io`); paths start with `/v1`.
    pub base_url: String,
    /// Total time allowed to one paid generation request; see [`DEFAULT_REQUEST_TIMEOUT`].
    pub request_timeout: Duration,
}

impl ElevenLabsConfig {
    /// A configuration pointing at `base_url` (a trailing slash is dropped).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            base_url: trim_base_url(&base_url.into()),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }

    /// Replaces the time allowed to one paid generation request (tests use a short one).
    #[must_use]
    pub fn with_request_timeout(mut self, request_timeout: Duration) -> Self {
        self.request_timeout = request_timeout;
        self
    }

    /// The real API unless `lookup` knows [`BASE_URL_ENV`].
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        base_url_override(lookup, BASE_URL_ENV).map_or_else(Self::default, Self::with_base_url)
    }

    /// The real API unless the process environment sets [`BASE_URL_ENV`].
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }
}

impl Default for ElevenLabsConfig {
    fn default() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }
}

/// The ElevenLabs provider.
#[derive(Debug, Clone)]
pub struct ElevenLabsAdapter {
    id: ProviderId,
    config: ElevenLabsConfig,
}

impl ElevenLabsAdapter {
    /// An adapter talking to `config.base_url`.
    pub fn new(config: ElevenLabsConfig) -> Self {
        Self {
            id: ProviderId::new(PROVIDER_ID).expect("a valid provider id"),
            config,
        }
    }

    /// An adapter configured from the process environment (see [`BASE_URL_ENV`]).
    pub fn from_env() -> Self {
        Self::new(ElevenLabsConfig::from_env())
    }

    pub(crate) fn config(&self) -> &ElevenLabsConfig {
        &self.config
    }
}

/// Adds the `xi-api-key` header to `request`.
pub(crate) fn authorize(
    request: RequestBuilder,
    key: &SecretString,
) -> Result<RequestBuilder, ProviderError> {
    Ok(request.header(API_KEY_HEADER, secret_header_value("", key)?))
}

/// ElevenLabs answers every generation in the same HTTP exchange: there is no job to follow.
fn synchronous_only(operation: &str) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("ElevenLabs answers synchronously: there is nothing to {operation}"),
    )
}

fn unsupported_capability(capability: Capability) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("ElevenLabs does not serve the {capability} capability"),
    )
}

#[async_trait]
impl ProviderAdapter for ElevenLabsAdapter {
    fn id(&self) -> ProviderId {
        self.id.clone()
    }

    fn capabilities(&self) -> &'static [Capability] {
        CAPABILITIES
    }

    async fn verify_key(
        &self,
        key: &SecretString,
        http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError> {
        verify::verify_key(self, key, http).await
    }

    async fn submit(
        &self,
        ctx: &CallCtx<'_>,
        model: &ModelSpec,
        req: &GenRequest,
    ) -> Result<Submission, ProviderError> {
        match req {
            GenRequest::Voice(voice) => tts::submit(self, ctx, model, voice).await,
            GenRequest::Music(music) => music::submit(self, ctx, model, music).await,
            GenRequest::Sfx(sfx) => sfx::submit(self, ctx, model, sfx).await,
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
impl VoiceLibrary for ElevenLabsAdapter {
    async fn list_voices(
        &self,
        key: &SecretString,
        http: &HttpClient,
        query: VoiceQuery,
    ) -> Result<VoicePage, ProviderError> {
        voices::list_voices(self, key, http, query).await
    }
}

#[async_trait]
impl VoiceDesigner for ElevenLabsAdapter {
    async fn design_previews(
        &self,
        key: &SecretString,
        http: &HttpClient,
        description: &str,
        sample_text: Option<&str>,
    ) -> Result<Vec<DesignPreview>, ProviderError> {
        design::design_previews(self, key, http, description, sample_text).await
    }

    async fn save_designed(
        &self,
        key: &SecretString,
        http: &HttpClient,
        generated_voice_id: &str,
        name: &str,
        description: &str,
    ) -> Result<String, ProviderError> {
        design::save_designed(self, key, http, generated_voice_id, name, description).await
    }
}

#[async_trait]
impl VoiceCloner for ElevenLabsAdapter {
    async fn clone_voice(
        &self,
        key: &SecretString,
        http: &HttpClient,
        name: &str,
        samples: &[LocalFile],
        description: Option<&str>,
        remove_background_noise: bool,
    ) -> Result<String, ProviderError> {
        clone::clone_voice(
            self,
            key,
            http,
            name,
            samples,
            description,
            remove_background_noise,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_real_api() {
        assert_eq!(
            ElevenLabsConfig::default().base_url,
            "https://api.elevenlabs.io"
        );
        assert_eq!(
            ElevenLabsConfig::from_lookup(|_| None),
            ElevenLabsConfig::default()
        );
    }

    #[test]
    fn the_environment_variable_overrides_the_base_url() {
        let config = ElevenLabsConfig::from_lookup(|name| {
            (name == "TOON_ELEVENLABS_BASE_URL").then(|| "http://127.0.0.1:9/".to_owned())
        });
        assert_eq!(config.base_url, "http://127.0.0.1:9");
        let other = ElevenLabsConfig::from_lookup(|name| {
            (name == "TOON_OPENROUTER_BASE_URL").then(|| "http://127.0.0.1:9".to_owned())
        });
        assert_eq!(other, ElevenLabsConfig::default());
        let blank = ElevenLabsConfig::from_lookup(|_| Some(String::new()));
        assert_eq!(blank, ElevenLabsConfig::default());
    }

    #[test]
    fn the_adapter_id_is_a_valid_provider_id() {
        let adapter = ElevenLabsAdapter::new(ElevenLabsConfig::default());
        assert_eq!(adapter.id().as_str(), PROVIDER_ID);
    }
}
