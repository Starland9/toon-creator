//! Provider adapters of Toon Creator: the only code that talks to paid AI services.
//!
//! Defines the capability-level request/response types, the `ProviderAdapter` trait, the shared
//! HTTP client (retries, secret redaction, `ProviderError`), the provider registry, and one
//! adapter per service (OpenRouter for text, fal.ai for media, ElevenLabs for voice, music and
//! sound effects). The engine only ever sees the traits.

pub mod error;
pub mod http;
pub mod redact;

pub use error::{ProviderError, ProviderErrorKind};
pub use http::HttpClient;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-providers");
    }
}
