//! The providers shipped with the application.

use std::sync::Arc;

use tc_catalog::Catalog;
use tc_domain::{Capability, ProviderId};

use crate::adapter::ProviderAdapter;
use crate::elevenlabs::ElevenLabsAdapter;
use crate::fal::{self, DEFAULT_VERIFY_ENDPOINT_ID, FalAdapter, FalConfig};
use crate::http::HttpClient;
use crate::openrouter::OpenRouterAdapter;
use crate::registry::ProviderRegistry;
use crate::voix::{self, VoixAdapter, VoixConfig};

/// A registry with OpenRouter, fal and ElevenLabs (also registered as voice library, voice
/// designer and voice cloner).
///
/// Each adapter reads its base URL from the environment (`TOON_OPENROUTER_BASE_URL`,
/// `TOON_ELEVENLABS_BASE_URL`, `TOON_FAL_BASE_URL`) and falls back to the real API. fal checks
/// keys with a built-in endpoint ([`DEFAULT_VERIFY_ENDPOINT_ID`]): prefer [`default_registry_for`],
/// which uses a model of the catalog instead.
///
/// The adapters receive the [`HttpClient`] on every call (see `ProviderAdapter`), so it is
/// not stored: it is accepted so that callers hand over the client they share with the engine.
pub fn default_registry(_http: HttpClient) -> ProviderRegistry {
    default_registry_with(DEFAULT_VERIFY_ENDPOINT_ID)
}

/// Like [`default_registry`], but fal checks keys against the pricing of `fal_verify_endpoint`
/// (an endpoint id of the model catalog).
pub fn default_registry_with(fal_verify_endpoint: impl Into<String>) -> ProviderRegistry {
    let mut registry = ProviderRegistry::new();
    registry.register(Arc::new(OpenRouterAdapter::from_env()));
    registry.register(Arc::new(FalAdapter::new(
        FalConfig::from_env(),
        fal_verify_endpoint,
    )));
    registry.register_with_voices(Arc::new(ElevenLabsAdapter::from_env()));
    registry
}

/// Adds the local voice service « voix » to `registry`: its adapter, voice library and voice
/// designer (it has no voice cloner).
///
/// Not part of [`default_registry`]: the service is optional and its address is a setting
/// (`ProviderSettings.baseUrl`, [`VoixConfig::with_base_url`]), not only an environment variable.
pub fn register_voix(registry: &mut ProviderRegistry, config: VoixConfig) {
    let adapter = Arc::new(VoixAdapter::new(config));
    registry.register_voice_library(adapter.id(), adapter.clone());
    registry.register_voice_designer(adapter.id(), adapter.clone());
    registry.register(adapter);
}

/// The address a service listens at when the user has not set one, for the services that run on
/// the creator's machine and whose address is a setting (`ProviderSettings.baseUrl`): the
/// environment variable of the service, else its default. `None` for a service in the cloud.
#[must_use]
pub fn default_base_url(provider: &ProviderId) -> Option<String> {
    (provider.as_str() == voix::PROVIDER_ID).then(|| VoixConfig::from_env().base_url)
}

/// Points the adapter of `provider` at `base_url` (`None` = [`default_base_url`] again) by
/// registering a new adapter in its place. Returns `false`, changing nothing, for a service whose
/// address is not a setting. Calls already in progress finish with the adapter they started with.
pub fn apply_base_url(
    registry: &mut ProviderRegistry,
    provider: &ProviderId,
    base_url: Option<&str>,
) -> bool {
    if provider.as_str() != voix::PROVIDER_ID {
        return false;
    }
    let config = base_url.map_or_else(VoixConfig::from_env, VoixConfig::with_base_url);
    register_voix(registry, config);
    true
}

/// Like [`default_registry`], but fal checks keys with the default image model of `catalog`, so
/// that no model name is hardcoded (constitution I).
pub fn default_registry_for(catalog: &Catalog) -> ProviderRegistry {
    default_registry_with(fal_verify_endpoint(catalog))
}

/// The fal endpoint whose pricing verifies a key: the default `Image` model of the catalog when
/// fal serves it, else the first non-deprecated fal `Image` model, else the built-in endpoint.
fn fal_verify_endpoint(catalog: &Catalog) -> String {
    let served_by_fal = |model: &&tc_catalog::ModelSpec| {
        model.provider.as_str() == fal::PROVIDER_ID && !model.deprecated
    };
    catalog
        .default_for(Capability::Image)
        .filter(served_by_fal)
        .or_else(|| {
            catalog
                .for_capability(Capability::Image)
                .find(served_by_fal)
        })
        .map_or_else(
            || DEFAULT_VERIFY_ENDPOINT_ID.to_owned(),
            |model| model.model_id.clone(),
        )
}

#[cfg(test)]
mod tests {
    use tc_catalog::Catalog;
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

    #[test]
    fn only_elevenlabs_creates_voices() {
        let registry = default_registry(HttpClient::new().unwrap());
        assert!(registry.voice_designer(&id("elevenlabs")).is_some());
        assert!(registry.voice_cloner(&id("elevenlabs")).is_some());
        for other in ["fal", "openrouter"] {
            assert!(registry.voice_designer(&id(other)).is_none(), "{other}");
            assert!(registry.voice_cloner(&id(other)).is_none(), "{other}");
        }
        let with_endpoint = default_registry_with("fal-ai/some/model");
        assert!(with_endpoint.voice_designer(&id("elevenlabs")).is_some());
        assert!(with_endpoint.voice_cloner(&id("elevenlabs")).is_some());
    }

    #[test]
    fn default_registry_with_registers_the_same_providers() {
        let registry = default_registry_with("fal-ai/some/model");
        assert_eq!(
            registry.ids(),
            [id("elevenlabs"), id("fal"), id("openrouter")]
        );
        assert!(registry.voice_library(&id("elevenlabs")).is_some());
    }

    #[test]
    fn default_registry_for_registers_the_same_providers() {
        let (catalog, _) = Catalog::load_embedded(None);
        let registry = default_registry_for(&catalog);
        assert_eq!(
            registry.ids(),
            [id("elevenlabs"), id("fal"), id("openrouter")]
        );
    }

    #[test]
    fn only_the_local_voice_service_has_an_address_of_its_own() {
        assert_eq!(
            default_base_url(&id("voix")).as_deref(),
            Some(voix::VoixConfig::from_env().base_url.as_str())
        );
        for other in ["fal", "elevenlabs", "openrouter", "nowhere"] {
            assert_eq!(default_base_url(&id(other)), None, "{other}");
        }
    }

    #[test]
    fn applying_an_address_registers_a_new_voix_adapter_and_keeps_the_others() {
        let mut registry = default_registry_with("fal-ai/some/model");
        register_voix(
            &mut registry,
            VoixConfig::with_base_url("http://127.0.0.1:1"),
        );
        let before = registry.get(&id("voix")).unwrap();

        assert!(apply_base_url(
            &mut registry,
            &id("voix"),
            Some("http://127.0.0.1:2/")
        ));

        let after = registry.get(&id("voix")).unwrap();
        assert!(
            !Arc::ptr_eq(&before, &after),
            "a new adapter was registered"
        );
        assert!(registry.voice_library(&id("voix")).is_some());
        assert!(registry.voice_designer(&id("voix")).is_some());
        assert_eq!(
            registry.ids(),
            [id("elevenlabs"), id("fal"), id("openrouter"), id("voix")]
        );
        assert!(registry.voice_library(&id("elevenlabs")).is_some());
    }

    #[test]
    fn applying_an_address_to_a_cloud_service_changes_nothing() {
        let mut registry = default_registry_with("fal-ai/some/model");
        let before = registry.get(&id("fal")).unwrap();
        assert!(!apply_base_url(
            &mut registry,
            &id("fal"),
            Some("http://127.0.0.1:2")
        ));
        assert!(Arc::ptr_eq(&before, &registry.get(&id("fal")).unwrap()));
        assert!(registry.get(&id("voix")).is_none());
    }

    #[test]
    fn fal_checks_keys_with_the_default_image_model_of_the_catalog() {
        let (catalog, _) = Catalog::load_embedded(None);
        let default = catalog.default_for(Capability::Image).unwrap();
        assert_eq!(
            default.provider,
            id("fal"),
            "the shipped default is a fal model"
        );
        assert_eq!(fal_verify_endpoint(&catalog), default.model_id);
    }

    #[test]
    fn a_catalog_override_changes_the_verification_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.override.json");
        std::fs::write(
            &path,
            r#"{"catalogVersion": 1, "defaults": {"Image": "fal/fal-ai/nano-banana-2/edit"}, "models": []}"#,
        )
        .unwrap();
        let (catalog, warnings) = Catalog::load_embedded(Some(&path));
        assert!(warnings.is_empty(), "{warnings:?}");

        assert_eq!(fal_verify_endpoint(&catalog), "fal-ai/nano-banana-2/edit");
    }

    #[test]
    fn without_a_fal_image_model_the_built_in_endpoint_is_used() {
        let (catalog, _) = Catalog::load(r#"{"catalogVersion": 1, "models": []}"#, None);
        assert!(catalog.default_for(Capability::Image).is_none());

        assert_eq!(fal_verify_endpoint(&catalog), DEFAULT_VERIFY_ENDPOINT_ID);
    }
}
