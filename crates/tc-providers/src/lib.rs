//! Provider adapters of Toon Creator: the only code that talks to paid AI services.
//!
//! Defines the capability-level request/response types, the `ProviderAdapter` trait, the shared
//! HTTP client (retries, secret redaction, `ProviderError`), the provider registry, and one
//! adapter per service (OpenRouter for text, fal.ai for media, ElevenLabs for voice, music and
//! sound effects, and the creation of voices by description or by cloning), plus the local voice
//! service « voix » (no key, free). The engine only ever sees the traits.

pub mod adapter;
pub mod elevenlabs;
pub mod error;
#[cfg(any(test, feature = "testing"))]
pub mod fake;
pub mod fal;
pub mod http;
pub mod openrouter;
pub mod params;
pub mod providers;
pub mod redact;
pub mod registry;
pub mod types;
pub mod voix;

pub use adapter::{
    AccountStatus, CallCtx, ProviderAdapter, UPLOAD_VALIDITY_DAYS, UploadCache, VoiceCloner,
    VoiceDesigner, VoiceLibrary, upload_expires_at,
};
pub use error::{ProviderError, ProviderErrorKind};
pub use http::HttpClient;
pub use params::{
    GenericParams, build_body, effective_duration_s, extract_media, extract_media_at,
};
pub use providers::{
    apply_base_url, default_base_url, default_registry, default_registry_for,
    default_registry_with, register_voix,
};
pub use registry::ProviderRegistry;
pub use types::{
    DesignPreview, GenOutput, GenRequest, ImageRequest, LipSyncRequest, LocalFile, MediaPayload,
    MusicRequest, PollOutcome, RemoteHandle, SfxRequest, Submission, TextRequest, VideoRequest,
    VoiceInfo, VoicePage, VoiceQuery, VoiceRequest,
};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-providers");
    }
}
