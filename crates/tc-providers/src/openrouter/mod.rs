//! OpenRouter adapter (capability `Text`): script writing through chat completions
//! (contracts/provider-adapter.md section 3).

mod chat;
mod error;
mod verify;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::RequestBuilder;
use reqwest::header::AUTHORIZATION;
use secrecy::SecretString;
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId};

use crate::adapter::{AccountStatus, CallCtx, ProviderAdapter};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{HttpClient, base_url_override, secret_header_value, trim_base_url};
use crate::types::{GenRequest, PollOutcome, RemoteHandle, Submission};

pub use error::map_error;

/// Identifier of the provider in the catalog and the registry.
pub const PROVIDER_ID: &str = "openrouter";
/// Environment variable that replaces the base URL (tests point it at a mock server).
pub const BASE_URL_ENV: &str = "TOON_OPENROUTER_BASE_URL";
/// The real API, with its `/api/v1` prefix.
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// Default total time allowed to a chat completion (sending, generating, reading the answer): a
/// script of several thousand tokens takes minutes on a slow model. Past it the outcome is
/// unknown and the call is `Ambiguous` (the provider may have billed it).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// `HTTP-Referer` sent with every request (OpenRouter's app attribution).
const REFERER: &str = "https://toon-creator.app";
/// `X-OpenRouter-Title` sent with every request.
const TITLE: &str = "Toon Creator";

const CAPABILITIES: &[Capability] = &[Capability::Text];

/// Where the adapter sends its requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRouterConfig {
    /// API root, without trailing slash (`https://openrouter.ai/api/v1`).
    pub base_url: String,
    /// Total time allowed to one chat completion; see [`DEFAULT_REQUEST_TIMEOUT`].
    pub request_timeout: Duration,
}

impl OpenRouterConfig {
    /// A configuration pointing at `base_url` (a trailing slash is dropped).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            base_url: trim_base_url(&base_url.into()),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        }
    }

    /// Replaces the time allowed to one chat completion (tests use a short one).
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

impl Default for OpenRouterConfig {
    fn default() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }
}

/// The OpenRouter provider.
#[derive(Debug, Clone)]
pub struct OpenRouterAdapter {
    id: ProviderId,
    config: OpenRouterConfig,
}

impl OpenRouterAdapter {
    /// An adapter talking to `config.base_url`.
    pub fn new(config: OpenRouterConfig) -> Self {
        Self {
            id: ProviderId::new(PROVIDER_ID).expect("a valid provider id"),
            config,
        }
    }

    /// An adapter configured from the process environment (see [`BASE_URL_ENV`]).
    pub fn from_env() -> Self {
        Self::new(OpenRouterConfig::from_env())
    }

    pub(crate) fn config(&self) -> &OpenRouterConfig {
        &self.config
    }
}

/// Adds the bearer key and the attribution headers to `request`.
pub(crate) fn authorize(
    request: RequestBuilder,
    key: &SecretString,
) -> Result<RequestBuilder, ProviderError> {
    Ok(request
        .header(AUTHORIZATION, secret_header_value("Bearer ", key)?)
        .header("HTTP-Referer", REFERER)
        .header("X-OpenRouter-Title", TITLE))
}

/// OpenRouter answers every generation in the same HTTP exchange: there is no job to follow.
fn synchronous_only(operation: &str) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("OpenRouter answers synchronously: there is nothing to {operation}"),
    )
}

fn unsupported_capability(capability: Capability) -> ProviderError {
    ProviderError::new(
        ProviderErrorKind::InvalidRequest,
        format!("OpenRouter serves the Text capability only, not {capability}"),
    )
}

#[async_trait]
impl ProviderAdapter for OpenRouterAdapter {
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
            GenRequest::Text(text) => chat::submit(self, ctx, model, text).await,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_real_api() {
        assert_eq!(
            OpenRouterConfig::default().base_url,
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(
            OpenRouterConfig::from_lookup(|_| None),
            OpenRouterConfig::default()
        );
    }

    #[test]
    fn the_environment_variable_overrides_the_base_url() {
        let config = OpenRouterConfig::from_lookup(|name| {
            (name == "TOON_OPENROUTER_BASE_URL").then(|| "http://127.0.0.1:9/api/v1/".to_owned())
        });
        assert_eq!(config.base_url, "http://127.0.0.1:9/api/v1");
        // Other providers' variables and blank values change nothing.
        let other = OpenRouterConfig::from_lookup(|name| {
            (name == "TOON_FAL_BASE_URL").then(|| "http://127.0.0.1:9".to_owned())
        });
        assert_eq!(other, OpenRouterConfig::default());
        let blank = OpenRouterConfig::from_lookup(|_| Some("   ".to_owned()));
        assert_eq!(blank, OpenRouterConfig::default());
    }

    #[test]
    fn the_adapter_id_is_a_valid_provider_id() {
        let adapter = OpenRouterAdapter::new(OpenRouterConfig::default());
        assert_eq!(adapter.id().as_str(), PROVIDER_ID);
        assert_eq!(adapter.capabilities(), &[Capability::Text]);
    }
}
