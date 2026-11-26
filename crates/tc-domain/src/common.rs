//! Cross-cutting value types: capabilities, provider/model references, fingerprints, safe
//! relative paths, language tags, schema versions and timestamps.
//!
//! Types that wrap a string (`ProviderId`, `AssetPath`, `Fingerprint`, `LanguageTag`) are
//! validated on construction **and on deserialization**: a hand-edited `series.json` containing
//! `"../../etc/passwd"` as an image path is rejected when read.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::validation::{ValidationError, join};

/// A point in time (UTC). Serialized as RFC 3339 (`2026-11-25T22:00:00Z`).
pub type Timestamp = chrono::DateTime<chrono::Utc>;

/// The current time.
#[must_use]
pub fn now() -> Timestamp {
    chrono::Utc::now()
}

/// A rejected value of one of the validated string types.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValueError {
    /// Not matching `[a-z0-9-]+`.
    #[error("invalid provider id {0:?}: expected one or more of [a-z0-9-]")]
    ProviderId(String),
    /// Absolute, escaping or malformed relative path.
    #[error("invalid asset path {path:?}: {reason}")]
    AssetPath {
        /// The rejected path.
        path: String,
        /// Why it was rejected.
        reason: &'static str,
    },
    /// Not 64 lowercase hex characters.
    #[error("invalid fingerprint {0:?}: expected 64 lowercase hex characters")]
    Fingerprint(String),
    /// Not a BCP-47 shaped tag.
    #[error("invalid language tag {0:?}: expected a BCP-47 tag such as fr-FR")]
    LanguageTag(String),
    /// Unknown capability name.
    #[error("unknown capability {0:?}")]
    Capability(String),
}

// ---------------------------------------------------------------------------------------------
// Capability
// ---------------------------------------------------------------------------------------------

/// One step of the pipeline = one capability. Serialized as the variant name (`"LipSync"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum Capability {
    /// Script writing (LLM).
    Text,
    /// Key images.
    Image,
    /// Image-to-video clips.
    Video,
    /// Speech synthesis.
    Voice,
    /// Lip-sync of a clip with a voice.
    LipSync,
    /// Background music.
    Music,
    /// Sound effects.
    Sfx,
}

impl Capability {
    /// Every capability, in pipeline-ish order.
    pub const ALL: [Self; 7] = [
        Self::Text,
        Self::Image,
        Self::Video,
        Self::Voice,
        Self::LipSync,
        Self::Music,
        Self::Sfx,
    ];

    /// The variant name, identical to its JSON form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Voice => "Voice",
            Self::LipSync => "LipSync",
            Self::Music => "Music",
            Self::Sfx => "Sfx",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Capability {
    type Err = ValueError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| ValueError::Capability(s.to_owned()))
    }
}

// ---------------------------------------------------------------------------------------------
// Validated string newtypes
// ---------------------------------------------------------------------------------------------

macro_rules! validated_string {
    ($(#[$meta:meta])* $name:ident, $validate:path) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        // A plain string on the wire. Written by hand because specta refuses the asymmetric
        // `try_from` conversion in the unified (no serialize/deserialize phases) export.
        #[cfg(feature = "specta")]
        impl specta::Type for $name {
            fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
                <String as specta::Type>::definition(types)
            }
        }

        impl $name {
            /// Validates and wraps `value`.
            pub fn new(value: impl Into<String>) -> Result<Self, ValueError> {
                let value = value.into();
                $validate(&value)?;
                Ok(Self(value))
            }

            /// The validated string.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = ValueError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl FromStr for $name {
            type Err = ValueError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::new(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }
    };
}

fn validate_provider_id(s: &str) -> Result<(), ValueError> {
    let ok = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(ValueError::ProviderId(s.to_owned()))
    }
}

validated_string!(
    /// Identifier of an AI provider (`"openrouter"`, `"fal"`, `"elevenlabs"`): `[a-z0-9-]+`.
    ProviderId,
    validate_provider_id
);

fn validate_asset_path(s: &str) -> Result<(), ValueError> {
    let fail = |reason: &'static str| {
        Err(ValueError::AssetPath {
            path: s.to_owned(),
            reason,
        })
    };
    if s.is_empty() {
        return fail("empty");
    }
    if s.starts_with('/') {
        return fail("absolute");
    }
    if s.contains('\\') {
        return fail("contains a backslash (use `/` separators)");
    }
    if s.contains(':') {
        return fail("contains `:` (drive prefix)");
    }
    if s.chars().any(char::is_control) {
        return fail("contains a control character");
    }
    for segment in s.split('/') {
        match segment {
            "" => return fail("empty segment"),
            "." => return fail("contains a `.` segment"),
            ".." => return fail("contains a `..` segment"),
            _ => {}
        }
    }
    Ok(())
}

validated_string!(
    /// A path **relative** to the folder of the JSON file that holds it (series folder or episode
    /// folder), with `/` separators. Never absolute, never containing `..`: assets can only live
    /// inside the workspace (constitution VII).
    AssetPath,
    validate_asset_path
);

impl AssetPath {
    /// The path as a `std::path::Path` (still relative; no I/O).
    #[must_use]
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    /// The last segment (`ref-01.png`).
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The extension of the last segment, lowercased (`png`), if any.
    #[must_use]
    pub fn extension_lowercase(&self) -> Option<String> {
        let name = self.file_name();
        let (stem, ext) = name.rsplit_once('.')?;
        (!stem.is_empty() && !ext.is_empty()).then(|| ext.to_lowercase())
    }

    /// Whether the file is a video, judged by its extension alone (no I/O): `mp4`, `mov` or
    /// `webm`, whatever the case. Anything else (`png`, `jpg`, `webp`, no extension) counts as a
    /// still image. It tells a branding intro or end card that is a short clip from one that is
    /// a picture.
    #[must_use]
    pub fn is_video(&self) -> bool {
        self.extension_lowercase()
            .is_some_and(|ext| VIDEO_EXTENSIONS.contains(&ext.as_str()))
    }
}

/// Extensions (lowercase, no dot) of the video files the branding accepts.
const VIDEO_EXTENSIONS: [&str; 3] = ["mp4", "mov", "webm"];

fn validate_fingerprint(s: &str) -> Result<(), ValueError> {
    let ok = s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if ok {
        Ok(())
    } else {
        Err(ValueError::Fingerprint(s.to_owned()))
    }
}

validated_string!(
    /// Hex BLAKE3 digest (64 lowercase characters) of the canonical form of a generation
    /// request: two identical requests have the same fingerprint (data-model.md §6).
    Fingerprint,
    validate_fingerprint
);

impl Fingerprint {
    /// Validates a hex digest (alias of [`Fingerprint::new`]).
    pub fn from_hex(hex: impl Into<String>) -> Result<Self, ValueError> {
        Self::new(hex)
    }
}

fn validate_language_tag(s: &str) -> Result<(), ValueError> {
    let mut subtags = s.split('-');
    let primary_ok = subtags
        .next()
        .is_some_and(|p| (2..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()));
    let rest_ok =
        subtags.all(|t| (1..=8).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric()));
    if primary_ok && rest_ok {
        Ok(())
    } else {
        Err(ValueError::LanguageTag(s.to_owned()))
    }
}

validated_string!(
    /// BCP-47 language tag (`fr-FR`, `en-US`, `fr`). Defaults to `fr-FR`.
    LanguageTag,
    validate_language_tag
);

impl LanguageTag {
    /// The primary language subtag (`fr` for `fr-FR`).
    #[must_use]
    pub fn primary_language(&self) -> &str {
        self.0.split('-').next().unwrap_or(&self.0)
    }
}

impl Default for LanguageTag {
    fn default() -> Self {
        Self("fr-FR".to_owned())
    }
}

// ---------------------------------------------------------------------------------------------
// ModelRef
// ---------------------------------------------------------------------------------------------

/// A model chosen for a step: `{ provider, model }`. It must exist in the catalog to be used for
/// a generation (checked by the engine, not here).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    /// The provider that serves the model.
    pub provider: ProviderId,
    /// The model identifier at that provider (`ModelSpec.modelId`).
    pub model: String,
}

impl ModelRef {
    /// Creates a reference.
    pub fn new(provider: ProviderId, model: impl Into<String>) -> Self {
        Self {
            provider,
            model: model.into(),
        }
    }

    /// Reports a blank model identifier at `base` (`<base>.model`).
    pub(crate) fn check(&self, base: &str, out: &mut Vec<ValidationError>) {
        if self.model.trim().is_empty() {
            out.push(ValidationError::new(join(base, "model"), "model.empty"));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// SchemaVersion
// ---------------------------------------------------------------------------------------------

/// Version of the on-disk schema of `series.json` / `episode.json` / `settings.json`.
/// Serialized as a bare number; v1 = `1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(transparent)]
pub struct SchemaVersion(u32);

impl SchemaVersion {
    /// The version written by this build.
    pub const CURRENT: Self = Self(1);

    /// Wraps a raw version number.
    #[must_use]
    pub const fn new(version: u32) -> Self {
        Self(version)
    }

    /// The raw version number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl Default for SchemaVersion {
    fn default() -> Self {
        Self::CURRENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_serializes_as_variant_name() {
        assert_eq!(
            serde_json::to_string(&Capability::LipSync).unwrap(),
            "\"LipSync\""
        );
        assert_eq!(
            serde_json::to_string(&Capability::Text).unwrap(),
            "\"Text\""
        );
        for c in Capability::ALL {
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(serde_json::from_str::<Capability>(&json).unwrap(), c);
            assert_eq!(c.as_str().parse::<Capability>().unwrap(), c);
            assert_eq!(format!("\"{c}\""), json);
        }
        assert_eq!(Capability::ALL.len(), 7);
        assert!("Nope".parse::<Capability>().is_err());
    }

    #[test]
    fn capability_works_as_json_map_key() {
        let mut map = std::collections::BTreeMap::new();
        map.insert(
            Capability::Video,
            ModelRef::new(ProviderId::new("fal").unwrap(), "some-model"),
        );
        let json = serde_json::to_value(&map).unwrap();
        assert_eq!(json["Video"]["provider"], "fal");
        assert_eq!(json["Video"]["model"], "some-model");
        let back: std::collections::BTreeMap<Capability, ModelRef> =
            serde_json::from_value(json).unwrap();
        assert_eq!(back, map);
    }

    #[test]
    fn provider_id_accepts_only_lowercase_alnum_and_dash() {
        for ok in ["openrouter", "fal", "elevenlabs", "my-provider-2", "0"] {
            assert!(ProviderId::new(ok).is_ok(), "{ok}");
        }
        for bad in ["", "Fal", "fal ai", "fal_ai", "fal/ai", "é", "a.b"] {
            assert!(ProviderId::new(bad).is_err(), "{bad:?}");
        }
        assert!(serde_json::from_str::<ProviderId>("\"Bad Id\"").is_err());
        let id: ProviderId = serde_json::from_str("\"fal\"").unwrap();
        assert_eq!(id.as_str(), "fal");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"fal\"");
    }

    #[test]
    fn model_ref_uses_camel_case_fields() {
        let m = ModelRef::new(ProviderId::new("openrouter").unwrap(), "vendor/model");
        assert_eq!(
            serde_json::to_value(&m).unwrap(),
            serde_json::json!({"provider": "openrouter", "model": "vendor/model"})
        );
    }

    #[test]
    fn asset_path_must_be_relative_and_stay_inside() {
        for ok in [
            "characters/0193/ref-01.png",
            "ref-01.png",
            "takes/a/voice-b.mp3",
            "a b/é.png",
        ] {
            assert!(AssetPath::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "\\windows\\x",
            "C:\\x\\y.png",
            "C:/x/y.png",
            "../x.png",
            "a/../x.png",
            "a/..",
            "..",
            "./a.png",
            "a/./b.png",
            "a//b.png",
            "a/b/",
            "a\\b.png",
            "a\0b",
            "a\nb",
        ] {
            assert!(AssetPath::new(bad).is_err(), "{bad:?}");
        }
        assert!(serde_json::from_str::<AssetPath>("\"../secret\"").is_err());
        assert!(serde_json::from_str::<AssetPath>("\"/abs\"").is_err());
    }

    #[test]
    fn asset_path_helpers() {
        let p = AssetPath::new("characters/abc/ref-01.PNG").unwrap();
        assert_eq!(p.as_str(), "characters/abc/ref-01.PNG");
        assert_eq!(p.file_name(), "ref-01.PNG");
        assert_eq!(p.extension_lowercase().as_deref(), Some("png"));
        assert_eq!(AssetPath::new("noext").unwrap().extension_lowercase(), None);
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            "\"characters/abc/ref-01.PNG\""
        );
    }

    #[test]
    fn asset_path_tells_videos_from_images() {
        for video in [
            "branding/intro.mp4",
            "branding/intro.MOV",
            "branding/endcard.WebM",
            "branding/endcard.mov",
            "a/b/clip.Mp4",
        ] {
            assert!(AssetPath::new(video).unwrap().is_video(), "{video}");
        }
        for other in [
            "branding/intro.png",
            "branding/intro.jpg",
            "branding/intro.jpeg",
            "branding/intro.webp",
            "branding/intro",
            "branding/.mp4",
            "branding/mp4",
            "branding.mp4/intro",
            "branding/intro.mp4.png",
            "branding/intro.mp3",
        ] {
            assert!(!AssetPath::new(other).unwrap().is_video(), "{other}");
        }
    }

    #[test]
    fn fingerprint_is_64_lowercase_hex() {
        let hex = "a".repeat(64);
        assert!(Fingerprint::from_hex(hex.clone()).is_ok());
        assert!(Fingerprint::from_hex("a".repeat(63)).is_err());
        assert!(Fingerprint::from_hex("A".repeat(64)).is_err());
        assert!(Fingerprint::from_hex("g".repeat(64)).is_err());
        let fp: Fingerprint = serde_json::from_str(&format!("\"{hex}\"")).unwrap();
        assert_eq!(fp.as_str(), hex);
        assert!(serde_json::from_str::<Fingerprint>("\"abc\"").is_err());
    }

    #[test]
    fn language_tag_is_bcp47_shaped_with_fr_fr_default() {
        assert_eq!(LanguageTag::default().as_str(), "fr-FR");
        for ok in ["fr-FR", "en-US", "fr", "zh-Hans-CN", "pt-BR"] {
            assert!(LanguageTag::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "f",
            "fr_FR",
            "fr-",
            "-fr",
            "fr--FR",
            "français",
            "fr-FRANCE123",
        ] {
            assert!(LanguageTag::new(bad).is_err(), "{bad:?}");
        }
        assert_eq!(LanguageTag::new("en-US").unwrap().primary_language(), "en");
        assert_eq!(LanguageTag::new("fr").unwrap().primary_language(), "fr");
    }

    #[test]
    fn schema_version_is_a_bare_number_defaulting_to_current() {
        assert_eq!(SchemaVersion::default(), SchemaVersion::CURRENT);
        assert_eq!(SchemaVersion::CURRENT.get(), 1);
        assert_eq!(serde_json::to_string(&SchemaVersion::CURRENT).unwrap(), "1");
        let newer: SchemaVersion = serde_json::from_str("2").unwrap();
        assert!(newer > SchemaVersion::CURRENT);
    }

    #[test]
    fn timestamps_use_rfc3339_with_z() {
        let t: Timestamp = serde_json::from_str("\"2026-11-25T22:00:00Z\"").unwrap();
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            "\"2026-11-25T22:00:00Z\""
        );
    }
}
