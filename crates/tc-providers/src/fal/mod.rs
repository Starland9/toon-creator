//! fal.ai adapter (capabilities `Image`, `Video`, `LipSync`, `Music`, `Sfx`)
//! (contracts/provider-adapter.md section 5).

mod audio;
mod error;
mod image;
mod lipsync;
mod queue;
mod upload;
mod verify;
mod video;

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

pub use error::{NEEDS_RETRY_HEADER, map_error};

/// Identifier of the provider in the catalog and the registry.
pub const PROVIDER_ID: &str = "fal";
/// Environment variable that replaces all three base URLs (tests point it at one mock server).
pub const BASE_URL_ENV: &str = "TOON_FAL_BASE_URL";
/// Queue host (generation requests).
pub const DEFAULT_QUEUE_URL: &str = "https://queue.fal.run";
/// Platform API root, with its `/v1` prefix (pricing).
pub const DEFAULT_PLATFORM_URL: &str = "https://api.fal.ai/v1";
/// Storage host (reference uploads).
pub const DEFAULT_STORAGE_URL: &str = "https://rest.fal.ai";
/// Endpoint whose pricing is read to check a key when the caller does not pick one. The engine
/// passes an endpoint of the catalog instead (never hardcode a model elsewhere).
pub const DEFAULT_VERIFY_ENDPOINT_ID: &str = "fal-ai/nano-banana-pro/edit";

/// Prefix of the `Authorization` value (`Key <id>:<secret>`).
const AUTH_SCHEME: &str = "Key ";

const CAPABILITIES: &[Capability] = &[
    Capability::Image,
    Capability::Video,
    Capability::LipSync,
    Capability::Music,
    Capability::Sfx,
];

/// Where the adapter sends its requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FalConfig {
    /// Queue host, without trailing slash; requests go to `{queue_url}/{endpoint_id}`.
    pub queue_url: String,
    /// Platform API root, without trailing slash, `/v1` included.
    pub platform_url: String,
    /// Storage host, without trailing slash; paths start with `/storage`.
    pub storage_url: String,
}

impl FalConfig {
    /// One server standing for the three hosts, each with the path prefix of the real API:
    /// queue at the root, platform under `/v1`, storage at the root (a trailing slash is
    /// dropped).
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let base = trim_base_url(&base_url.into());
        Self {
            platform_url: format!("{base}/v1"),
            queue_url: base.clone(),
            storage_url: base,
        }
    }

    /// The real hosts unless `lookup` knows [`BASE_URL_ENV`].
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        base_url_override(lookup, BASE_URL_ENV).map_or_else(Self::default, Self::with_base_url)
    }

    /// The real hosts unless the process environment sets [`BASE_URL_ENV`].
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }
}

impl Default for FalConfig {
    fn default() -> Self {
        Self {
            queue_url: DEFAULT_QUEUE_URL.to_owned(),
            platform_url: DEFAULT_PLATFORM_URL.to_owned(),
            storage_url: DEFAULT_STORAGE_URL.to_owned(),
        }
    }
}

/// The fal provider.
#[derive(Debug, Clone)]
pub struct FalAdapter {
    id: ProviderId,
    config: FalConfig,
    verify_endpoint_id: String,
}

impl FalAdapter {
    /// An adapter talking to `config`, checking keys against the pricing of
    /// `verify_endpoint_id` (an endpoint id of the catalog, e.g. an image model).
    pub fn new(config: FalConfig, verify_endpoint_id: impl Into<String>) -> Self {
        Self {
            id: ProviderId::new(PROVIDER_ID).expect("a valid provider id"),
            config,
            verify_endpoint_id: verify_endpoint_id.into(),
        }
    }

    /// An adapter configured from the process environment (see [`BASE_URL_ENV`]) that checks
    /// keys with [`DEFAULT_VERIFY_ENDPOINT_ID`].
    pub fn from_env() -> Self {
        Self::new(FalConfig::from_env(), DEFAULT_VERIFY_ENDPOINT_ID)
    }

    /// The endpoint whose pricing verifies a key.
    pub fn verify_endpoint_id(&self) -> &str {
        &self.verify_endpoint_id
    }

    pub(crate) fn config(&self) -> &FalConfig {
        &self.config
    }
}

/// Adds the `Authorization: Key ...` header to `request`.
pub(crate) fn authorize(
    request: RequestBuilder,
    key: &SecretString,
) -> Result<RequestBuilder, ProviderError> {
    Ok(request.header(AUTHORIZATION, secret_header_value(AUTH_SCHEME, key)?))
}

/// Checks that `model` is a fal model of the capability `req` asks for, before any network
/// call (the key is only ever sent to the endpoint of the model it belongs to).
fn check_request(model: &ModelSpec, req: &GenRequest) -> Result<(), ProviderError> {
    let invalid = |message: String| ProviderError::new(ProviderErrorKind::InvalidRequest, message);
    let capability = req.capability();
    if !CAPABILITIES.contains(&capability) {
        return Err(invalid(format!(
            "fal does not serve {capability:?} requests"
        )));
    }
    if model.provider.as_str() != PROVIDER_ID {
        return Err(invalid(format!(
            "model {} is not served by fal",
            model.key()
        )));
    }
    if model.capability != capability {
        return Err(invalid(format!(
            "model {} is a {:?} model, the request is {capability:?}",
            model.key(),
            model.capability
        )));
    }
    Ok(())
}

#[async_trait]
impl ProviderAdapter for FalAdapter {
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
        check_request(model, req)?;
        match req {
            GenRequest::Image(req) => image::submit(self, ctx, model, req).await,
            GenRequest::Video(req) => video::submit(self, ctx, model, req).await,
            GenRequest::LipSync(req) => lipsync::submit(self, ctx, model, req).await,
            GenRequest::Music(req) => audio::submit_music(self, ctx, model, req).await,
            GenRequest::Sfx(req) => audio::submit_sfx(self, ctx, model, req).await,
            // `check_request` already refused the capabilities fal does not serve.
            GenRequest::Text(_) | GenRequest::Voice(_) => Err(ProviderError::new(
                ProviderErrorKind::InvalidRequest,
                "fal does not serve this capability",
            )),
        }
    }

    async fn poll(
        &self,
        ctx: &CallCtx<'_>,
        model: &ModelSpec,
        handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError> {
        queue::poll(ctx, model, handle).await
    }

    async fn cancel(&self, ctx: &CallCtx<'_>, handle: &RemoteHandle) -> Result<(), ProviderError> {
        queue::cancel(ctx, handle).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_real_hosts() {
        let config = FalConfig::default();
        assert_eq!(config.queue_url, "https://queue.fal.run");
        assert_eq!(config.platform_url, "https://api.fal.ai/v1");
        assert_eq!(config.storage_url, "https://rest.fal.ai");
        assert_eq!(FalConfig::from_lookup(|_| None), config);
    }

    #[test]
    fn one_base_url_stands_for_the_three_hosts_with_the_real_prefixes() {
        let config = FalConfig::from_lookup(|name| {
            (name == "TOON_FAL_BASE_URL").then(|| "http://127.0.0.1:9/".to_owned())
        });
        assert_eq!(config.queue_url, "http://127.0.0.1:9");
        assert_eq!(config.platform_url, "http://127.0.0.1:9/v1");
        assert_eq!(config.storage_url, "http://127.0.0.1:9");
        assert_eq!(config, FalConfig::with_base_url("http://127.0.0.1:9"));

        let other = FalConfig::from_lookup(|name| {
            (name == "TOON_OPENROUTER_BASE_URL").then(|| "http://127.0.0.1:9".to_owned())
        });
        assert_eq!(other, FalConfig::default());
        assert_eq!(
            FalConfig::from_lookup(|_| Some("  ".to_owned())),
            FalConfig::default()
        );
    }

    #[test]
    fn the_verification_endpoint_defaults_and_is_overridable() {
        let adapter = FalAdapter::new(FalConfig::default(), "fal-ai/other");
        assert_eq!(adapter.verify_endpoint_id(), "fal-ai/other");
        assert_eq!(adapter.id().as_str(), PROVIDER_ID);
        assert_eq!(
            FalAdapter::from_env().verify_endpoint_id(),
            DEFAULT_VERIFY_ENDPOINT_ID
        );
    }
}
