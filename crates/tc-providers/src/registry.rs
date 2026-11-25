//! The set of providers known to the application: `ProviderId` to adapter (and, for providers
//! that have them, to voice library, voice designer and voice cloner). Built once at startup; the engine resolves a model's
//! `provider` through it, so it never names a concrete adapter (constitution I).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use tc_domain::ProviderId;

use crate::adapter::{ProviderAdapter, VoiceCloner, VoiceDesigner, VoiceLibrary};

/// Adapters and voice libraries by provider.
#[derive(Default, Clone)]
pub struct ProviderRegistry {
    adapters: BTreeMap<ProviderId, Arc<dyn ProviderAdapter>>,
    voice_libraries: BTreeMap<ProviderId, Arc<dyn VoiceLibrary>>,
    voice_designers: BTreeMap<ProviderId, Arc<dyn VoiceDesigner>>,
    voice_cloners: BTreeMap<ProviderId, Arc<dyn VoiceCloner>>,
}

impl ProviderRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an adapter under its own [`ProviderAdapter::id`]. A previous adapter of the
    /// same provider is replaced and returned.
    pub fn register(
        &mut self,
        adapter: Arc<dyn ProviderAdapter>,
    ) -> Option<Arc<dyn ProviderAdapter>> {
        self.adapters.insert(adapter.id(), adapter)
    }

    /// Registers the voice library of `provider` (ElevenLabs lists its voices). A previous one is
    /// replaced and returned.
    pub fn register_voice_library(
        &mut self,
        provider: ProviderId,
        library: Arc<dyn VoiceLibrary>,
    ) -> Option<Arc<dyn VoiceLibrary>> {
        self.voice_libraries.insert(provider, library)
    }

    /// Registers the voice designer of `provider` (ElevenLabs creates voices from a description).
    /// A previous one is replaced and returned.
    pub fn register_voice_designer(
        &mut self,
        provider: ProviderId,
        designer: Arc<dyn VoiceDesigner>,
    ) -> Option<Arc<dyn VoiceDesigner>> {
        self.voice_designers.insert(provider, designer)
    }

    /// Registers the voice cloner of `provider` (ElevenLabs clones voices from samples). A
    /// previous one is replaced and returned.
    pub fn register_voice_cloner(
        &mut self,
        provider: ProviderId,
        cloner: Arc<dyn VoiceCloner>,
    ) -> Option<Arc<dyn VoiceCloner>> {
        self.voice_cloners.insert(provider, cloner)
    }

    /// Registers a type that is the adapter, the voice library, the voice designer and the voice
    /// cloner of its provider.
    pub fn register_with_voices<T>(&mut self, adapter: Arc<T>)
    where
        T: ProviderAdapter + VoiceLibrary + VoiceDesigner + VoiceCloner + 'static,
    {
        self.register_voice_library(adapter.id(), adapter.clone());
        self.register_voice_designer(adapter.id(), adapter.clone());
        self.register_voice_cloner(adapter.id(), adapter.clone());
        self.register(adapter);
    }

    /// The adapter of `provider`.
    #[must_use]
    pub fn get(&self, provider: &ProviderId) -> Option<Arc<dyn ProviderAdapter>> {
        self.adapters.get(provider).cloned()
    }

    /// The voice library of `provider`, when it has one.
    #[must_use]
    pub fn voice_library(&self, provider: &ProviderId) -> Option<Arc<dyn VoiceLibrary>> {
        self.voice_libraries.get(provider).cloned()
    }

    /// The voice designer of `provider` (voice creation from a description), when it has one.
    #[must_use]
    pub fn voice_designer(&self, provider: &ProviderId) -> Option<Arc<dyn VoiceDesigner>> {
        self.voice_designers.get(provider).cloned()
    }

    /// The voice cloner of `provider` (voice creation from samples), when it has one.
    #[must_use]
    pub fn voice_cloner(&self, provider: &ProviderId) -> Option<Arc<dyn VoiceCloner>> {
        self.voice_cloners.get(provider).cloned()
    }

    /// Identifiers of the registered providers, sorted.
    #[must_use]
    pub fn ids(&self) -> Vec<ProviderId> {
        self.adapters.keys().cloned().collect()
    }

    /// Number of registered providers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.adapters.len()
    }

    /// `true` when no provider is registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.adapters.is_empty()
    }
}

impl fmt::Debug for ProviderRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderRegistry")
            .field("providers", &self.ids())
            .field(
                "voice_libraries",
                &self.voice_libraries.keys().collect::<Vec<_>>(),
            )
            .field(
                "voice_designers",
                &self.voice_designers.keys().collect::<Vec<_>>(),
            )
            .field(
                "voice_cloners",
                &self.voice_cloners.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use tc_domain::Capability;

    use super::*;
    use crate::fake::FakeAdapter;

    fn id(s: &str) -> ProviderId {
        ProviderId::new(s).unwrap()
    }

    fn fake(provider: &str, capabilities: &'static [Capability]) -> Arc<FakeAdapter> {
        Arc::new(FakeAdapter::new(id(provider), capabilities))
    }

    #[test]
    fn starts_empty() {
        let registry = ProviderRegistry::new();
        assert!(registry.is_empty());
        assert_eq!(registry.len(), 0);
        assert!(registry.ids().is_empty());
        assert!(registry.get(&id("fal")).is_none());
    }

    #[test]
    fn resolves_adapters_by_their_own_id() {
        let mut registry = ProviderRegistry::new();
        assert!(
            registry
                .register(fake("fal", &[Capability::Video]))
                .is_none()
        );
        registry.register(fake("elevenlabs", &[Capability::Voice, Capability::Sfx]));
        registry.register(fake("openrouter", &[Capability::Text]));

        assert_eq!(registry.len(), 3);
        assert_eq!(
            registry.ids(),
            [id("elevenlabs"), id("fal"), id("openrouter")],
            "sorted"
        );
        let fal = registry.get(&id("fal")).unwrap();
        assert_eq!(fal.id(), id("fal"));
        assert_eq!(fal.capabilities(), &[Capability::Video]);
        assert!(registry.get(&id("replicate")).is_none());
    }

    #[test]
    fn registering_again_replaces_and_returns_the_previous_adapter() {
        let mut registry = ProviderRegistry::new();
        let first = fake("fal", &[Capability::Video]);
        let second = fake("fal", &[Capability::Image]);
        registry.register(first);
        let replaced = registry.register(second).expect("the first adapter");
        assert_eq!(replaced.capabilities(), &[Capability::Video]);
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry.get(&id("fal")).unwrap().capabilities(),
            &[Capability::Image]
        );
    }

    #[test]
    fn voice_libraries_are_optional_and_per_provider() {
        let mut registry = ProviderRegistry::new();
        registry.register(fake("elevenlabs", &[Capability::Voice]));
        registry.register(fake("fal", &[Capability::Video]));
        assert!(registry.voice_library(&id("elevenlabs")).is_none());

        registry.register_voice_library(id("elevenlabs"), fake("elevenlabs", &[Capability::Voice]));
        assert!(registry.voice_library(&id("elevenlabs")).is_some());
        assert!(registry.voice_library(&id("fal")).is_none());
        assert_eq!(registry.len(), 2, "a library alone is not a provider");
    }

    #[test]
    fn one_object_can_be_adapter_voice_library_designer_and_cloner() {
        let mut registry = ProviderRegistry::new();
        registry.register_with_voices(fake("elevenlabs", &[Capability::Voice]));
        assert!(registry.get(&id("elevenlabs")).is_some());
        assert!(registry.voice_library(&id("elevenlabs")).is_some());
        assert!(registry.voice_designer(&id("elevenlabs")).is_some());
        assert!(registry.voice_cloner(&id("elevenlabs")).is_some());
        assert_eq!(registry.ids(), [id("elevenlabs")]);
    }

    #[test]
    fn voice_designers_and_cloners_are_optional_and_per_provider() {
        let mut registry = ProviderRegistry::new();
        registry.register(fake("elevenlabs", &[Capability::Voice]));
        registry.register(fake("fal", &[Capability::Video]));
        assert!(registry.voice_designer(&id("elevenlabs")).is_none());
        assert!(registry.voice_cloner(&id("elevenlabs")).is_none());

        let eleven = fake("elevenlabs", &[Capability::Voice]);
        assert!(
            registry
                .register_voice_designer(id("elevenlabs"), eleven.clone())
                .is_none()
        );
        assert!(registry.voice_designer(&id("elevenlabs")).is_some());
        assert!(
            registry.voice_cloner(&id("elevenlabs")).is_none(),
            "designing and cloning are registered separately"
        );
        assert!(
            registry
                .register_voice_cloner(id("elevenlabs"), eleven)
                .is_none()
        );
        assert!(registry.voice_cloner(&id("elevenlabs")).is_some());
        assert!(registry.voice_designer(&id("fal")).is_none());
        assert!(registry.voice_cloner(&id("fal")).is_none());
        assert_eq!(registry.len(), 2, "creators alone are not providers");

        // A second registration replaces and returns the first.
        assert!(
            registry
                .register_voice_designer(id("elevenlabs"), fake("elevenlabs", &[]))
                .is_some()
        );
    }

    #[test]
    fn debug_lists_providers_without_requiring_debug_adapters() {
        let mut registry = ProviderRegistry::new();
        registry.register(fake("fal", &[Capability::Video]));
        let shown = format!("{registry:?}");
        assert!(shown.contains("fal"), "{shown}");
    }

    #[test]
    fn a_registry_clone_shares_the_adapters() {
        let mut registry = ProviderRegistry::new();
        let adapter = fake("fal", &[Capability::Video]);
        registry.register(adapter.clone());
        let copy = registry.clone();
        assert_eq!(copy.ids(), registry.ids());
        assert_eq!(Arc::strong_count(&adapter), 3);
    }
}
