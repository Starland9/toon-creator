//! The providers shipped with the application.

use std::sync::Arc;

use crate::elevenlabs::ElevenLabsAdapter;
use crate::fal::FalAdapter;
use crate::http::HttpClient;
use crate::openrouter::OpenRouterAdapter;
use crate::registry::ProviderRegistry;

/// A registry with OpenRouter, fal and ElevenLabs (also registered as a voice library).
///
/// Each adapter reads its base URL from the environment (`TOON_OPENROUTER_BASE_URL`,
/// `TOON_ELEVENLABS_BASE_URL`, `TOON_FAL_BASE_URL`) and falls back to the real API. fal checks
/// keys with its default endpoint: build a [`FalAdapter`] with `FalAdapter::new` and register it
/// yourself to use a catalog model instead.
///
/// The adapters receive the [`HttpClient`] on every call (see `ProviderAdapter`), so it is
/// not stored: it is accepted so that callers hand over the client they share with the engine.
pub fn default_registry(_http: HttpClient) -> ProviderRegistry {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(OpenRouterAdapter::from_env()));
    registry.register(Arc::new(FalAdapter::from_env()));
    registry.register_with_voices(Arc::new(ElevenLabsAdapter::from_env()));
    registry
}

#[cfg(test)]
mod tests {
    use tc_domain::{Capability, ProviderId};

    use super::*;

    fn id(s: &str) -> ProviderId {
        ProviderId::new(s).unwrap()
    }

    #[test]
    fn registers_the_three_providers_with_their_capabilities() {
        let registry = default_registry(HttpClient::new().unwrap());

        assert_eq!(
            registry.ids(),
            [id("elevenlabs"), id("fal"), id("openrouter")]
        );
        assert_eq!(
            registry.get(&id("openrouter")).unwrap().capabilities(),
            &[Capability::Text]
        );
        assert_eq!(
            registry.get(&id("elevenlabs")).unwrap().capabilities(),
            &[Capability::Voice, Capability::Music, Capability::Sfx]
        );
        assert_eq!(
            registry.get(&id("fal")).unwrap().capabilities(),
            &[
                Capability::Image,
                Capability::Video,
                Capability::LipSync,
                Capability::Music,
                Capability::Sfx
            ]
        );
    }

    #[test]
    fn only_elevenlabs_lists_voices() {
        let registry = default_registry(HttpClient::new().unwrap());
        assert!(registry.voice_library(&id("elevenlabs")).is_some());
        assert!(registry.voice_library(&id("fal")).is_none());
        assert!(registry.voice_library(&id("openrouter")).is_none());
    }
}
