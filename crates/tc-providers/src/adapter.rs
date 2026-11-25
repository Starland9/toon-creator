//! The traits every provider integration implements (contracts/provider-adapter.md section 1).
//!
//! The engine only ever talks to `dyn ProviderAdapter` / `dyn VoiceLibrary` / `dyn UploadCache`,
//! so adding a provider never touches it (constitution I) and tests swap in fakes.

use std::fmt;

use async_trait::async_trait;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use tc_catalog::ModelSpec;
use tc_domain::{Capability, ProviderId, Timestamp, UsdMicros};

use crate::error::ProviderError;
use crate::http::HttpClient;
use crate::types::{GenRequest, PollOutcome, RemoteHandle, Submission, VoicePage, VoiceQuery};

/// How long an uploaded file stays usable at the provider, in days.
pub const UPLOAD_VALIDITY_DAYS: i64 = 6;

/// The expiry to record for an upload made at `uploaded_at` ([`UPLOAD_VALIDITY_DAYS`] later).
#[must_use]
pub fn upload_expires_at(uploaded_at: Timestamp) -> Timestamp {
    uploaded_at + chrono::Duration::days(UPLOAD_VALIDITY_DAYS)
}

/// Cache of files already uploaded to a provider, keyed by the BLAKE3 digest of their content,
/// so that a reference image is never uploaded twice. The application backs it with the SQLite
/// `uploads` table; it is synchronous because it is a local lookup. A failing cache must behave
/// as a miss: neither method reports errors.
pub trait UploadCache: Send + Sync {
    /// The URL of an unexpired upload of this content, if any. Expired entries are never returned.
    fn get(&self, blake3: &str) -> Option<String>;
    /// Remembers that this content lives at `url` until `expires_at`.
    fn put(&self, blake3: &str, url: &str, expires_at: Timestamp);
}

/// What an adapter needs for one call. Cheap to copy, never stored.
#[derive(Clone, Copy)]
pub struct CallCtx<'a> {
    /// The provider key (never logged, see `crate::redact`).
    pub key: &'a SecretString,
    /// The shared HTTP client.
    pub http: &'a HttpClient,
    /// Files already uploaded to the provider.
    pub uploads: &'a dyn UploadCache,
}

impl fmt::Debug for CallCtx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallCtx").finish_non_exhaustive()
    }
}

/// What a key check tells about the account.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    /// Name or label of the key / account.
    pub label: Option<String>,
    /// Remaining credit, when the provider says it.
    pub credit_usd: Option<UsdMicros>,
    /// Any other useful detail (plan, quota used...).
    pub detail: Option<String>,
}

/// One provider (OpenRouter, fal.ai, ElevenLabs...).
///
/// Implementations do not retry and do not persist anything: the engine's job queue owns retries,
/// budget and recovery. They classify every failure into a [`ProviderError`] (never an
/// `Ambiguous` one for free calls).
#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    /// The provider's identifier (`"fal"`).
    fn id(&self) -> ProviderId;

    /// The capabilities this provider can serve.
    fn capabilities(&self) -> &'static [Capability];

    /// Checks the key with a free call.
    async fn verify_key(
        &self,
        key: &SecretString,
        http: &HttpClient,
    ) -> Result<AccountStatus, ProviderError>;

    /// Starts a generation with `model` (parameters come from `ModelSpec.defaults` and
    /// `param_map`, see `crate::params`).
    async fn submit(
        &self,
        ctx: &CallCtx<'_>,
        model: &ModelSpec,
        req: &GenRequest,
    ) -> Result<Submission, ProviderError>;

    /// Asks about a queued job. Synchronous providers never return `Submission::Queued`, so
    /// this is never called on them.
    async fn poll(
        &self,
        ctx: &CallCtx<'_>,
        model: &ModelSpec,
        handle: &RemoteHandle,
    ) -> Result<PollOutcome, ProviderError>;

    /// Cancels a queued job (an already finished job is not an error).
    async fn cancel(&self, ctx: &CallCtx<'_>, handle: &RemoteHandle) -> Result<(), ProviderError>;
}

/// A provider that can list its voices (ElevenLabs).
#[async_trait]
pub trait VoiceLibrary: Send + Sync {
    /// One page of voices matching `query`.
    async fn list_voices(
        &self,
        key: &SecretString,
        http: &HttpClient,
        query: VoiceQuery,
    ) -> Result<VoicePage, ProviderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_expire_six_days_after_the_upload() {
        let now = tc_domain::now();
        let expires = upload_expires_at(now);
        assert_eq!((expires - now).num_days(), 6);
        assert_eq!((expires - now).num_hours(), 6 * 24);
    }

    #[test]
    fn traits_are_object_safe_and_send_sync() {
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn ProviderAdapter>();
        assert_send_sync::<dyn VoiceLibrary>();
        assert_send_sync::<dyn UploadCache>();
    }
}
