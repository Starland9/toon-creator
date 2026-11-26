//! Loading of the catalog: the embedded `catalog/models.json` merged with an optional
//! `<workspace>/catalog.override.json`. Every model entry is parsed and validated on its own, so
//! one bad entry becomes a [`CatalogWarning`] instead of making the whole file unusable.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_domain::{Capability, ModelRef, ProviderId};

use crate::model::ModelSpec;

/// Which file a warning comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum CatalogSource {
    /// The catalog compiled into the application.
    Embedded,
    /// `<workspace>/catalog.override.json`.
    Override,
}

impl fmt::Display for CatalogSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Embedded => "embedded catalog",
            Self::Override => "catalog override",
        })
    }
}

/// A problem found while loading the catalog. Never fatal: the rest of the catalog is loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CatalogWarning {
    /// The file the problem was found in.
    pub source: CatalogSource,
    /// The entry concerned (`models[3] fal/some-model`, `defaults.Video`), `None` for the file.
    pub entry: Option<String>,
    /// What is wrong and what was done about it.
    pub message: String,
}

impl fmt::Display for CatalogWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.source)?;
        if let Some(entry) = &self.entry {
            write!(f, ", {entry}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// The merged, validated model catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    updated_at: String,
    models: Vec<ModelSpec>,
    defaults: BTreeMap<Capability, ModelRef>,
}

impl Catalog {
    /// The JSON of the catalog compiled into the application (`catalog/models.json`).
    #[must_use]
    pub fn embedded() -> &'static str {
        include_str!("../../../catalog/models.json")
    }

    /// Loads the embedded catalog and merges the optional override file on top.
    #[must_use]
    pub fn load_embedded(override_path: Option<&Path>) -> (Self, Vec<CatalogWarning>) {
        Self::load(Self::embedded(), override_path)
    }

    /// Loads `embedded_json`, then merges `override_path` on top: an override entry with the
    /// same `provider` + `modelId` replaces the embedded one, any other is appended; override
    /// `defaults` replace the embedded ones per capability. A missing override file is normal;
    /// an unreadable or malformed one is reported as a warning and ignored.
    #[must_use]
    pub fn load(embedded_json: &str, override_path: Option<&Path>) -> (Self, Vec<CatalogWarning>) {
        let mut warnings = Vec::new();
        let embedded = Layer::parse(embedded_json, CatalogSource::Embedded, &mut warnings);
        let overriding = override_path
            .and_then(|path| read_override(path, &mut warnings))
            .map(|json| Layer::parse(&json, CatalogSource::Override, &mut warnings));

        let mut models = embedded.models;
        let mut defaults = Vec::new();
        if let Some(layer) = overriding {
            for spec in layer.models {
                match models.iter().position(|m| same_model(m, &spec)) {
                    Some(index) => models[index] = spec,
                    None => models.push(spec),
                }
            }
            // The override's defaults win over the embedded ones.
            defaults.push((CatalogSource::Override, layer.defaults));
        }
        defaults.push((CatalogSource::Embedded, embedded.defaults));

        let defaults = resolve_defaults(&models, defaults, &mut warnings);
        let catalog = Self {
            updated_at: embedded.updated_at.unwrap_or_default(),
            models,
            defaults,
        };
        (catalog, warnings)
    }

    /// Date of the last update of the embedded catalog (`YYYY-MM-DD`).
    #[must_use]
    pub fn updated_at(&self) -> &str {
        &self.updated_at
    }

    /// Every model, deprecated ones included, in file order (override additions last).
    #[must_use]
    pub fn models(&self) -> &[ModelSpec] {
        &self.models
    }

    /// The model `model_ref` points to, if it is in the catalog.
    #[must_use]
    pub fn get(&self, model_ref: &ModelRef) -> Option<&ModelSpec> {
        self.models
            .iter()
            .find(|m| m.provider == model_ref.provider && m.model_id == model_ref.model)
    }

    /// Every model able to perform `capability`, deprecated ones included (filter on
    /// [`ModelSpec::deprecated`] to build a list of models to offer).
    pub fn for_capability(&self, capability: Capability) -> impl Iterator<Item = &ModelSpec> {
        self.models
            .iter()
            .filter(move |m| m.capability == capability)
    }

    /// The model to use for `capability` when the user has chosen none: the catalog's declared
    /// default, or else the first non-deprecated model of that capability.
    #[must_use]
    pub fn default_for(&self, capability: Capability) -> Option<&ModelSpec> {
        self.defaults
            .get(&capability)
            .and_then(|r| self.get(r))
            .or_else(|| self.for_capability(capability).find(|m| !m.deprecated))
    }

    /// The defaults declared by the catalog (and found in it), by capability.
    #[must_use]
    pub fn defaults(&self) -> &BTreeMap<Capability, ModelRef> {
        &self.defaults
    }

    /// The providers that have at least one model, sorted by id.
    #[must_use]
    pub fn providers(&self) -> Vec<&ProviderId> {
        let unique: BTreeMap<&str, &ProviderId> = self
            .models
            .iter()
            .map(|m| (m.provider.as_str(), &m.provider))
            .collect();
        unique.into_values().collect()
    }
}

// ---------------------------------------------------------------------------------------------
// Parsing of one catalog file
// ---------------------------------------------------------------------------------------------

/// The only `catalogVersion` this code understands.
const SUPPORTED_VERSION: u64 = 1;

/// The keys allowed at the top level of a catalog file.
const TOP_LEVEL_KEYS: [&str; 4] = ["catalogVersion", "updatedAt", "defaults", "models"];

/// What was usable in one catalog file.
#[derive(Default)]
struct Layer {
    updated_at: Option<String>,
    defaults: Vec<(Capability, ModelRef)>,
    models: Vec<ModelSpec>,
}

impl Layer {
    /// Parses `json`, pushing a warning for everything unusable. Never fails: a file that
    /// cannot be used at all gives an empty layer.
    fn parse(json: &str, source: CatalogSource, warnings: &mut Vec<CatalogWarning>) -> Self {
        let mut warn = |entry: Option<String>, message: String| {
            warnings.push(CatalogWarning {
                source,
                entry,
                message,
            });
        };

        let root: Value = match serde_json::from_str(json) {
            Ok(value) => value,
            Err(e) => {
                warn(None, format!("not valid JSON, file ignored: {e}"));
                return Self::default();
            }
        };
        let Value::Object(root) = root else {
            warn(
                None,
                "the file must contain a JSON object, file ignored".to_owned(),
            );
            return Self::default();
        };

        for key in root
            .keys()
            .filter(|k| !TOP_LEVEL_KEYS.contains(&k.as_str()))
        {
            warn(None, format!("unknown top-level key `{key}` ignored"));
        }
        match root.get("catalogVersion") {
            Some(version) if version.as_u64() == Some(SUPPORTED_VERSION) => {}
            Some(version) => {
                warn(
                    None,
                    format!(
                        "unsupported catalogVersion {version} (expected {SUPPORTED_VERSION}), file ignored"
                    ),
                );
                return Self::default();
            }
            None => warn(None, "missing catalogVersion (expected 1)".to_owned()),
        }

        let mut layer = Self {
            updated_at: root
                .get("updatedAt")
                .and_then(Value::as_str)
                .map(str::to_owned),
            ..Self::default()
        };

        match root.get("defaults") {
            None => {}
            Some(Value::Object(map)) => {
                for (key, value) in map {
                    let entry = Some(format!("defaults.{key}"));
                    match parse_default(key, value) {
                        Ok(pair) => layer.defaults.push(pair),
                        Err(message) => warn(entry, message),
                    }
                }
            }
            Some(_) => warn(
                Some("defaults".to_owned()),
                "`defaults` must be an object, ignored".to_owned(),
            ),
        }

        match root.get("models") {
            Some(Value::Array(entries)) => {
                for (index, value) in entries.iter().enumerate() {
                    let label = entry_label(index, value);
                    match parse_model(value) {
                        Ok(spec) => match layer.models.iter().position(|m| same_model(m, &spec)) {
                            Some(first) => {
                                warn(
                                    Some(label),
                                    format!(
                                        "duplicate of an earlier entry (models[{first}]): the later one wins"
                                    ),
                                );
                                layer.models[first] = spec;
                            }
                            None => layer.models.push(spec),
                        },
                        Err(message) => warn(Some(label), format!("entry ignored: {message}")),
                    }
                }
            }
            _ => warn(None, "`models` must be an array".to_owned()),
        }
        layer
    }
}

fn same_model(a: &ModelSpec, b: &ModelSpec) -> bool {
    a.provider == b.provider && a.model_id == b.model_id
}

/// `models[3] fal/some-model`, as far as the entry lets us tell.
fn entry_label(index: usize, value: &Value) -> String {
    let field = |name: &str| value.get(name).and_then(Value::as_str);
    match (field("provider"), field("modelId")) {
        (Some(provider), Some(model)) => format!("models[{index}] {provider}/{model}"),
        _ => format!("models[{index}]"),
    }
}

/// One model entry: JSON value -> `ModelSpec` -> semantic validation.
fn parse_model(value: &Value) -> Result<ModelSpec, String> {
    let Value::Object(object) = value else {
        return Err("not a JSON object".to_owned());
    };
    // A dedicated message for the most likely mistake in a hand-written override.
    if let Some(Value::String(name)) = object.get("capability")
        && name.parse::<Capability>().is_err()
    {
        return Err(format!(
            "unknown capability \"{name}\" (expected one of {})",
            Capability::ALL.map(Capability::as_str).join(", ")
        ));
    }
    let spec = ModelSpec::deserialize(value).map_err(|e| e.to_string())?;
    spec.validate().map_err(|e| e.to_string())?;
    Ok(spec)
}

/// One `defaults` item: `"Video": "provider/modelId"`.
fn parse_default(key: &str, value: &Value) -> Result<(Capability, ModelRef), String> {
    let capability = key
        .parse::<Capability>()
        .map_err(|_| format!("`{key}` is not a capability, default ignored"))?;
    let Some(text) = value.as_str() else {
        return Err("the value must be a string \"provider/modelId\", default ignored".to_owned());
    };
    let model_ref = text
        .split_once('/')
        .filter(|(_, model)| !model.is_empty())
        .and_then(|(provider, model)| {
            ProviderId::new(provider)
                .ok()
                .map(|provider| ModelRef::new(provider, model))
        })
        .ok_or_else(|| {
            format!("\"{text}\" is not of the form provider/modelId, default ignored")
        })?;
    Ok((capability, model_ref))
}

/// Reads the override file. A missing file is normal (no warning); any other failure is one.
fn read_override(path: &Path, warnings: &mut Vec<CatalogWarning>) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(json) => Some(json),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            warnings.push(CatalogWarning {
                source: CatalogSource::Override,
                entry: None,
                message: format!("cannot read {}, file ignored: {e}", path.display()),
            });
            None
        }
    }
}

/// Keeps, per capability, the first default (override layer first) that names a model of the
/// catalog with that capability; the others are reported and dropped.
fn resolve_defaults(
    models: &[ModelSpec],
    layers: Vec<(CatalogSource, Vec<(Capability, ModelRef)>)>,
    warnings: &mut Vec<CatalogWarning>,
) -> BTreeMap<Capability, ModelRef> {
    let mut resolved = BTreeMap::new();
    for (source, defaults) in layers {
        for (capability, model_ref) in defaults {
            if resolved.contains_key(&capability) {
                continue;
            }
            let problem = match models
                .iter()
                .find(|m| m.provider == model_ref.provider && m.model_id == model_ref.model)
            {
                None => Some(format!(
                    "{}/{} is not in the catalog, default ignored",
                    model_ref.provider, model_ref.model
                )),
                Some(m) if m.capability != capability => Some(format!(
                    "{}/{} is a {} model, not {capability}, default ignored",
                    model_ref.provider, model_ref.model, m.capability
                )),
                Some(_) => None,
            };
            match problem {
                None => {
                    resolved.insert(capability, model_ref);
                }
                Some(message) => warnings.push(CatalogWarning {
                    source,
                    entry: Some(format!("defaults.{capability}")),
                    message,
                }),
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;
    use tc_domain::UsdMicros;

    use super::*;
    use crate::{ModelLicense, Pricing};

    fn model_json(provider: &str, model: &str, capability: &str, price: i64) -> String {
        json!({
            "provider": provider,
            "modelId": model,
            "capability": capability,
            "displayName": format!("{provider}/{model}"),
            "pricing": {"kind": "PerRequest", "usdMicros": price},
        })
        .to_string()
    }

    fn catalog_json(defaults: &str, models: &[String]) -> String {
        format!(
            r#"{{"catalogVersion": 1, "updatedAt": "2026-11-25", "defaults": {defaults}, "models": [{}]}}"#,
            models.join(",")
        )
    }

    fn mref(provider: &str, model: &str) -> ModelRef {
        ModelRef::new(ProviderId::new(provider).unwrap(), model)
    }

    fn write_override(dir: &tempfile::TempDir, content: &str) -> std::path::PathBuf {
        let path = dir.path().join("catalog.override.json");
        std::fs::File::create(&path)
            .unwrap()
            .write_all(content.as_bytes())
            .unwrap();
        path
    }

    // ----- embedded catalog -----

    #[test]
    fn embedded_catalog_loads_without_warning_and_has_a_default_per_capability() {
        let (catalog, warnings) = Catalog::load(Catalog::embedded(), None);
        assert_eq!(warnings, Vec::<CatalogWarning>::new());
        assert!(catalog.models().len() >= 20, "{}", catalog.models().len());
        assert_eq!(catalog.updated_at(), "2026-11-26");
        assert_eq!(catalog.defaults().len(), Capability::ALL.len());
        for capability in Capability::ALL {
            let default = catalog
                .default_for(capability)
                .unwrap_or_else(|| panic!("no default for {capability}"));
            assert_eq!(default.capability, capability);
            assert!(!default.deprecated);
            assert_eq!(catalog.defaults()[&capability], default.model_ref());
        }
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().key(),
            "fal/kling/v4/image-to-video"
        );
        assert_eq!(
            catalog.default_for(Capability::Text).unwrap().key(),
            "openrouter/anthropic/claude-sonnet-5"
        );
    }

    #[test]
    fn embedded_catalog_exposes_every_field_of_a_rich_entry() {
        let (catalog, _) = Catalog::load(Catalog::embedded(), None);
        let kling = catalog
            .get(&mref("fal", "kling/v4/image-to-video"))
            .expect("Kling 4.0 is in the catalog");
        assert_eq!(kling.capability, Capability::Video);
        assert!(kling.strip_audio);
        assert!(!kling.deprecated);
        assert_eq!(kling.output_path.as_deref(), Some("video.url"));
        assert_eq!(
            kling.param_map["durationS"].as_deref(),
            Some("duration:int")
        );
        assert!(kling.param_map.contains_key("audioOff"));
        assert_eq!(kling.param_map["audioOff"], None);
        assert_eq!(kling.defaults["resolution"], "720p");
        assert_eq!(kling.limits.max_wait_s, 1800);
        assert_eq!(kling.limits.duration_step_s, Some(1.0));
        assert_eq!(kling.limits.resolutions, ["720p", "1080p"]);
        let Pricing::PerSecond { by_resolution, .. } = &kling.pricing else {
            panic!("Kling is billed per second");
        };
        assert_eq!(by_resolution["1080p"], UsdMicros::new(235_000));
    }

    #[test]
    fn embedded_catalog_covers_all_six_pricing_kinds_and_four_providers() {
        let (catalog, _) = Catalog::load(Catalog::embedded(), None);
        let mut kinds: Vec<&str> = catalog
            .models()
            .iter()
            .map(|m| match m.pricing {
                Pricing::PerSecond { .. } => "PerSecond",
                Pricing::PerMinute { .. } => "PerMinute",
                Pricing::PerImage { .. } => "PerImage",
                Pricing::PerThousandChars { .. } => "PerThousandChars",
                Pricing::PerMillionTokens { .. } => "PerMillionTokens",
                Pricing::PerRequest { .. } => "PerRequest",
            })
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), 6, "{kinds:?}");
        let providers: Vec<&str> = catalog
            .providers()
            .into_iter()
            .map(ProviderId::as_str)
            .collect();
        assert_eq!(providers, ["elevenlabs", "fal", "openrouter", "voix"]);
    }

    #[test]
    fn embedded_catalog_has_the_free_local_voices_with_their_licenses() {
        let (catalog, warnings) = Catalog::load(Catalog::embedded(), None);
        assert_eq!(warnings, Vec::<CatalogWarning>::new());

        let voxtral = catalog
            .get(&mref("voix", "voxtral"))
            .expect("voix/voxtral is in the catalog");
        assert_eq!(voxtral.key(), "voix/voxtral");
        assert_eq!(voxtral.capability, Capability::Voice);
        assert_eq!(
            voxtral.license,
            Some(ModelLicense {
                name: "CC BY-NC 4.0".to_owned(),
                commercial_use: false,
            })
        );
        assert!(!voxtral.commercial_use_allowed());

        let ming = catalog
            .get(&mref("voix", "ming"))
            .expect("voix/ming is in the catalog");
        assert_eq!(ming.capability, Capability::Voice);
        assert_eq!(
            ming.license,
            Some(ModelLicense {
                name: "MIT".to_owned(),
                commercial_use: true,
            })
        );
        assert!(ming.commercial_use_allowed());

        for spec in [voxtral, ming] {
            assert_eq!(
                spec.pricing,
                Pricing::PerThousandChars {
                    usd_micros_per_1k_chars: UsdMicros::new(0)
                },
                "{} is free",
                spec.key()
            );
            assert!(!spec.deprecated, "{}", spec.key());
            spec.validate().unwrap();
        }

        // The paid voices declare no license: the service's own conditions apply.
        let eleven = catalog
            .get(&mref("elevenlabs", "eleven_multilingual_v2"))
            .unwrap();
        assert_eq!(eleven.license, None);
        assert!(eleven.commercial_use_allowed());
        // The free local voices are offered, but never chosen for the user.
        assert_eq!(
            catalog.default_for(Capability::Voice).unwrap().key(),
            "elevenlabs/eleven_multilingual_v2"
        );
    }

    #[test]
    fn lookups_by_capability_and_reference() {
        let (catalog, _) = Catalog::load(Catalog::embedded(), None);
        let voices: Vec<&str> = catalog
            .for_capability(Capability::Voice)
            .map(|m| m.model_id.as_str())
            .collect();
        assert_eq!(
            voices,
            [
                "eleven_multilingual_v2",
                "eleven_flash_v2_5",
                "eleven_v3",
                "voxtral",
                "ming"
            ]
        );
        assert!(catalog.get(&mref("fal", "nope")).is_none());
        assert!(
            catalog
                .get(&mref("elevenlabs", "kling/v4/image-to-video"))
                .is_none()
        );
    }

    // ----- invalid entries -----

    #[test]
    fn an_invalid_entry_is_ignored_with_a_warning_and_the_rest_is_loaded() {
        let bad_entries = [
            // negative price
            model_json("fal", "negative", "Video", -5),
            // unknown capability
            model_json("fal", "telepathic", "Telepathy", 1),
            // provider id with a forbidden character
            model_json("Fal AI", "bad-provider", "Video", 1),
            // not an object
            "42".to_owned(),
            // unknown pricing kind
            r#"{"provider":"fal","modelId":"weird","capability":"Video","displayName":"x","pricing":{"kind":"PerParsec","usdMicros":1}}"#.to_owned(),
            // missing required field (displayName)
            r#"{"provider":"fal","modelId":"nameless","capability":"Video","pricing":{"kind":"PerRequest","usdMicros":1}}"#.to_owned(),
            // unknown field
            r#"{"provider":"fal","modelId":"extra","capability":"Video","displayName":"x","colour":"red","pricing":{"kind":"PerRequest","usdMicros":1}}"#.to_owned(),
            // defaults is not an object
            r#"{"provider":"fal","modelId":"arr","capability":"Video","displayName":"x","defaults":[1],"pricing":{"kind":"PerRequest","usdMicros":1}}"#.to_owned(),
        ];
        let mut models = vec![model_json("fal", "good-1", "Video", 10)];
        models.extend(bad_entries.iter().cloned());
        models.push(model_json("fal", "good-2", "Image", 20));
        let json = catalog_json(r#"{"Video": "fal/good-1"}"#, &models);

        let (catalog, warnings) = Catalog::load(&json, None);

        let ids: Vec<&str> = catalog
            .models()
            .iter()
            .map(|m| m.model_id.as_str())
            .collect();
        assert_eq!(ids, ["good-1", "good-2"]);
        assert_eq!(warnings.len(), bad_entries.len(), "{warnings:#?}");
        assert!(warnings.iter().all(|w| w.source == CatalogSource::Embedded));
        let entries: Vec<&str> = warnings.iter().filter_map(|w| w.entry.as_deref()).collect();
        assert_eq!(entries.len(), warnings.len());
        assert!(entries[0].starts_with("models[1]") && entries[0].contains("fal/negative"));
        assert!(
            warnings[0].message.contains("negative"),
            "{}",
            warnings[0].message
        );
        assert!(
            warnings[1].message.contains("Telepathy"),
            "{}",
            warnings[1].message
        );
        assert!(entries[7].starts_with("models[8]"));
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().model_id,
            "good-1"
        );
    }

    #[test]
    fn a_duplicate_entry_makes_the_later_one_win_with_a_warning() {
        let json = catalog_json(
            "{}",
            &[
                model_json("fal", "dup", "Video", 10),
                model_json("fal", "other", "Video", 5),
                model_json("fal", "dup", "Video", 99),
            ],
        );
        let (catalog, warnings) = Catalog::load(&json, None);
        assert_eq!(catalog.models().len(), 2);
        let dup = catalog.get(&mref("fal", "dup")).unwrap();
        assert!(matches!(
            dup.pricing,
            Pricing::PerRequest { usd_micros, .. } if usd_micros == UsdMicros::new(99)
        ));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(
            warnings[0].message.contains("duplicate"),
            "{}",
            warnings[0].message
        );
        assert!(warnings[0].entry.as_deref().unwrap().contains("models[2]"));
    }

    #[test]
    fn a_default_pointing_outside_the_catalog_is_dropped_with_a_warning() {
        let json = catalog_json(
            r#"{"Video": "fal/missing", "Image": "fal/vid", "Sfx": "no-slash", "Nonsense": "fal/vid", "Voice": 3}"#,
            &[model_json("fal", "vid", "Video", 10)],
        );
        let (catalog, warnings) = Catalog::load(&json, None);
        assert!(catalog.defaults().is_empty());
        assert_eq!(warnings.len(), 5, "{warnings:#?}");
        let by_entry = |entry: &str| {
            warnings
                .iter()
                .find(|w| w.entry.as_deref() == Some(entry))
                .unwrap_or_else(|| panic!("no warning for {entry}: {warnings:#?}"))
        };
        assert!(by_entry("defaults.Video").message.contains("fal/missing"));
        assert!(by_entry("defaults.Image").message.contains("Video"));
        assert!(
            by_entry("defaults.Sfx")
                .message
                .contains("provider/modelId")
        );
        assert!(by_entry("defaults.Nonsense").message.contains("capability"));
        assert!(by_entry("defaults.Voice").message.contains("string"));
        // The video default falls back to the first non-deprecated Video model.
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().model_id,
            "vid"
        );
        assert!(catalog.default_for(Capability::Music).is_none());
    }

    #[test]
    fn default_for_skips_deprecated_models_when_falling_back() {
        let old = json!({
            "provider": "fal", "modelId": "old", "capability": "Video", "displayName": "old",
            "pricing": {"kind": "PerRequest", "usdMicros": 1}, "deprecated": true
        })
        .to_string();
        let json = catalog_json("{}", &[old, model_json("fal", "new", "Video", 1)]);
        let (catalog, warnings) = Catalog::load(&json, None);
        assert!(warnings.is_empty());
        assert_eq!(catalog.for_capability(Capability::Video).count(), 2);
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().model_id,
            "new"
        );
    }

    #[test]
    fn a_broken_file_gives_an_empty_catalog_and_a_warning() {
        for (json, needle) in [
            ("{ not json", "JSON"),
            ("[]", "object"),
            (
                r#"{"catalogVersion": 2, "updatedAt": "x", "models": []}"#,
                "catalogVersion",
            ),
            (
                r#"{"catalogVersion": 1, "updatedAt": "x", "models": {}}"#,
                "models",
            ),
        ] {
            let (catalog, warnings) = Catalog::load(json, None);
            assert!(catalog.models().is_empty(), "{json}");
            assert_eq!(warnings.len(), 1, "{json}: {warnings:#?}");
            assert!(
                warnings[0].message.contains(needle),
                "{json}: {}",
                warnings[0]
            );
        }
    }

    #[test]
    fn unknown_top_level_keys_and_a_missing_version_only_warn() {
        let json = r#"{"updatedAt": "x", "color": 1, "models": []}"#;
        let (_, warnings) = Catalog::load(json, None);
        assert_eq!(warnings.len(), 2, "{warnings:#?}");
    }

    // ----- override file -----

    #[test]
    fn override_replaces_a_model_with_the_same_key_and_appends_new_ones() {
        let embedded = catalog_json(
            r#"{"Video": "fal/a"}"#,
            &[
                model_json("fal", "a", "Video", 10),
                model_json("fal", "b", "Video", 20),
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let path = write_override(
            &dir,
            &catalog_json(
                "{}",
                &[
                    model_json("fal", "a", "Video", 77),
                    model_json("mine", "custom", "Video", 5),
                ],
            ),
        );
        let (catalog, warnings) = Catalog::load(&embedded, Some(&path));
        assert_eq!(warnings, Vec::<CatalogWarning>::new());
        let ids: Vec<String> = catalog.models().iter().map(ModelSpec::key).collect();
        assert_eq!(ids, ["fal/a", "fal/b", "mine/custom"]);
        let price = |model_ref: &ModelRef| match catalog.get(model_ref).unwrap().pricing {
            Pricing::PerRequest { usd_micros, .. } => usd_micros.micros(),
            _ => panic!("PerRequest expected"),
        };
        assert_eq!(price(&mref("fal", "a")), 77);
        assert_eq!(price(&mref("fal", "b")), 20);
        assert_eq!(price(&mref("mine", "custom")), 5);
        let providers: Vec<&str> = catalog
            .providers()
            .into_iter()
            .map(ProviderId::as_str)
            .collect();
        assert_eq!(providers, ["fal", "mine"]);
        // The embedded default is kept.
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().model_id,
            "a"
        );
    }

    #[test]
    fn override_defaults_replace_embedded_ones_and_may_use_added_models() {
        let embedded = catalog_json(
            r#"{"Video": "fal/a", "Image": "fal/img"}"#,
            &[
                model_json("fal", "a", "Video", 10),
                model_json("fal", "img", "Image", 10),
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let path = write_override(
            &dir,
            &catalog_json(
                r#"{"Video": "mine/custom"}"#,
                &[model_json("mine", "custom", "Video", 5)],
            ),
        );
        let (catalog, warnings) = Catalog::load(&embedded, Some(&path));
        assert!(warnings.is_empty(), "{warnings:#?}");
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().key(),
            "mine/custom"
        );
        assert_eq!(
            catalog.default_for(Capability::Image).unwrap().key(),
            "fal/img"
        );
    }

    #[test]
    fn an_invalid_override_default_warns_and_keeps_the_embedded_one() {
        let embedded = catalog_json(
            r#"{"Video": "fal/a"}"#,
            &[model_json("fal", "a", "Video", 10)],
        );
        let dir = tempfile::tempdir().unwrap();
        let path = write_override(&dir, &catalog_json(r#"{"Video": "mine/ghost"}"#, &[]));
        let (catalog, warnings) = Catalog::load(&embedded, Some(&path));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert_eq!(warnings[0].source, CatalogSource::Override);
        assert_eq!(
            catalog.default_for(Capability::Video).unwrap().key(),
            "fal/a"
        );
    }

    #[test]
    fn invalid_override_entries_are_ignored_and_the_embedded_entry_survives() {
        let embedded = catalog_json("{}", &[model_json("fal", "a", "Video", 10)]);
        let dir = tempfile::tempdir().unwrap();
        // Same key as the embedded entry, but invalid: the embedded one must stay.
        let path = write_override(
            &dir,
            &catalog_json(
                "{}",
                &[
                    model_json("fal", "a", "Video", -1),
                    model_json("mine", "ok", "Sfx", 1),
                ],
            ),
        );
        let (catalog, warnings) = Catalog::load(&embedded, Some(&path));
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert_eq!(warnings[0].source, CatalogSource::Override);
        assert!(
            warnings[0]
                .to_string()
                .starts_with("catalog override, models[0]")
        );
        let ids: Vec<String> = catalog.models().iter().map(ModelSpec::key).collect();
        assert_eq!(ids, ["fal/a", "mine/ok"]);
        assert!(matches!(
            catalog.get(&mref("fal", "a")).unwrap().pricing,
            Pricing::PerRequest { usd_micros, .. } if usd_micros == UsdMicros::new(10)
        ));
    }

    #[test]
    fn a_malformed_override_file_warns_and_the_embedded_catalog_is_still_loaded() {
        let (reference, _) = Catalog::load(Catalog::embedded(), None);
        let dir = tempfile::tempdir().unwrap();
        for content in ["{ this is not json", "", "\u{0}\u{1}", "[1, 2]"] {
            let path = write_override(&dir, content);
            let (catalog, warnings) = Catalog::load(Catalog::embedded(), Some(&path));
            assert_eq!(catalog, reference, "{content:?}");
            assert_eq!(warnings.len(), 1, "{content:?}: {warnings:#?}");
            assert_eq!(warnings[0].source, CatalogSource::Override);
        }
    }

    #[test]
    fn an_unreadable_override_warns_but_a_missing_one_is_silent() {
        let (reference, _) = Catalog::load(Catalog::embedded(), None);
        let dir = tempfile::tempdir().unwrap();

        let missing = dir.path().join("nope.json");
        let (catalog, warnings) = Catalog::load(Catalog::embedded(), Some(&missing));
        assert_eq!(catalog, reference);
        assert!(warnings.is_empty());

        // A directory where a file is expected, and bytes that are not UTF-8.
        let (catalog, warnings) = Catalog::load(Catalog::embedded(), Some(dir.path()));
        assert_eq!(catalog, reference);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        let binary = dir.path().join("binary.json");
        std::fs::write(&binary, [0xff, 0xfe, 0xfd]).unwrap();
        let (catalog, warnings) = Catalog::load(Catalog::embedded(), Some(&binary));
        assert_eq!(catalog, reference);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
    }

    #[test]
    fn the_embedded_catalog_with_an_override_through_the_convenience_loader() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_override(
            &dir,
            &catalog_json("{}", &[model_json("mine", "fiction", "Video", 1)]),
        );
        let (catalog, warnings) = Catalog::load_embedded(Some(&path));
        assert!(warnings.is_empty());
        assert!(catalog.get(&mref("mine", "fiction")).is_some());
        assert!(
            catalog
                .get(&mref("fal", "kling/v4/image-to-video"))
                .is_some()
        );
    }
}
