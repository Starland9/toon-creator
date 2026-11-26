//! The voice ids of the voice service and their language: which engine speaks, with which voice.
//!
//! The service has two engines and a voice only makes sense for one of them, so the id says
//! which: `voxtral:<voix>` (a fixed voice), `ming:style:<style>` (a registered style) and
//! `ming:description` (a voice described by a text, that text being kept with the voice, see
//! [`request_voice_id`]). `Engine::as_str` is also the `modelId` of the engine's catalog entry:
//! a voice is only spoken by the model of its own engine.

use tc_domain::LanguageTag;

use crate::error::{ProviderError, ProviderErrorKind};

/// Prefix of a Voxtral voice id (`voxtral:fr_female`).
const VOXTRAL_PREFIX: &str = "voxtral:";
/// Prefix of a Ming registered style (`ming:style:conteuse`).
const MING_STYLE_PREFIX: &str = "ming:style:";
/// The voice id kept for a voice described by a text (the text lives in the voice origin).
pub const MING_DESCRIPTION_VOICE_ID: &str = "ming:description";
/// `ming:description:` followed by the text, the form a synthesis request carries.
const MING_DESCRIPTION_PREFIX: &str = "ming:description:";

/// Longest voice description, in characters (the limit of a designed voice in the data model).
pub const DESCRIPTION_MAX_CHARS: usize = 1000;

/// The languages Ming speaks (`GET /voix`, `moteurs.ming.parametres.langue`).
const MING_LANGUAGES: &[&str] = &["fr", "en", "de", "es", "zh", "ja", "ko"];

/// One of the two engines of the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Engine {
    Voxtral,
    Ming,
}

impl Engine {
    /// The `moteur` of the service, which is also the `modelId` of the engine in the catalog.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Voxtral => "voxtral",
            Self::Ming => "ming",
        }
    }
}

/// A voice id, taken apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Voice<'a> {
    /// A fixed Voxtral voice (`voix`).
    Voxtral(&'a str),
    /// A Ming registered style (`style`).
    MingStyle(&'a str),
    /// A Ming voice described by this text (`description`).
    MingDescription(&'a str),
}

impl Voice<'_> {
    pub(super) fn engine(&self) -> Engine {
        match self {
            Self::Voxtral(_) => Engine::Voxtral,
            Self::MingStyle(_) | Self::MingDescription(_) => Engine::Ming,
        }
    }
}

fn invalid(message: String) -> ProviderError {
    ProviderError::new(ProviderErrorKind::InvalidRequest, message)
}

/// The id of the Voxtral voice `voice` (`fr_female` gives `voxtral:fr_female`).
#[must_use]
pub fn voxtral_voice_id(voice: &str) -> String {
    format!("{VOXTRAL_PREFIX}{voice}")
}

/// The id of the Ming registered style `style` (`conteuse` gives `ming:style:conteuse`).
#[must_use]
pub fn ming_style_voice_id(style: &str) -> String {
    format!("{MING_STYLE_PREFIX}{style}")
}

/// The voice id to put in a `VoiceRequest` for a voice stored as `voice_id`.
///
/// A voice described by a text is stored as [`MING_DESCRIPTION_VOICE_ID`] with the text in its
/// origin; the synthesis needs the text, and a request has no other room for it, so it travels
/// in the id (`ming:description:<text>`, which also makes it part of the request fingerprint:
/// another description is another voice). Any other voice id, or a missing or blank description,
/// gives `voice_id` unchanged.
#[must_use]
pub fn request_voice_id(voice_id: &str, description: Option<&str>) -> String {
    match description.map(str::trim) {
        Some(text) if voice_id == MING_DESCRIPTION_VOICE_ID && !text.is_empty() => {
            format!("{MING_DESCRIPTION_PREFIX}{text}")
        }
        _ => voice_id.to_owned(),
    }
}

/// The catalog model (`modelId` of provider `voix`) that speaks the voice `voice_id`: `voxtral`
/// or `ming`; `None` when the id is not one of the service's. Only the engine prefix is looked
/// at, the rest of the id is not checked.
#[must_use]
pub fn model_for_voice_id(voice_id: &str) -> Option<&'static str> {
    if voice_id.starts_with(VOXTRAL_PREFIX) {
        Some(Engine::Voxtral.as_str())
    } else if voice_id.starts_with(MING_STYLE_PREFIX)
        || voice_id == MING_DESCRIPTION_VOICE_ID
        || voice_id.starts_with(MING_DESCRIPTION_PREFIX)
    {
        Some(Engine::Ming.as_str())
    } else {
        None
    }
}

/// A voice or style name as the service lists them (`fr_female`, `claude-attributs`): letters,
/// digits, `_`, `-` and `.`, so that it can never be anything but a name.
pub(super) fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A voice description, trimmed: not blank, at most [`DESCRIPTION_MAX_CHARS`] characters.
pub(super) fn check_description(description: &str) -> Result<&str, ProviderError> {
    let description = description.trim();
    let characters = description.chars().count();
    if characters == 0 {
        return Err(invalid("the voice description is empty".to_owned()));
    }
    if characters > DESCRIPTION_MAX_CHARS {
        return Err(invalid(format!(
            "the voice description has {characters} characters, at most {DESCRIPTION_MAX_CHARS} are accepted"
        )));
    }
    Ok(description)
}

/// Takes `voice_id` apart.
///
/// # Errors
/// `InvalidRequest` when it is not a voice of the service, has no usable name, or is a described
/// voice without its description.
pub(super) fn parse_voice_id(voice_id: &str) -> Result<Voice<'_>, ProviderError> {
    if let Some(name) = voice_id.strip_prefix(VOXTRAL_PREFIX) {
        return named(name, "voice", voice_id).map(Voice::Voxtral);
    }
    if let Some(name) = voice_id.strip_prefix(MING_STYLE_PREFIX) {
        return named(name, "style", voice_id).map(Voice::MingStyle);
    }
    if voice_id == MING_DESCRIPTION_VOICE_ID {
        return Err(invalid(format!(
            "the voice {MING_DESCRIPTION_VOICE_ID} needs its description: give the voice id of the request through request_voice_id"
        )));
    }
    if let Some(description) = voice_id.strip_prefix(MING_DESCRIPTION_PREFIX) {
        return check_description(description).map(Voice::MingDescription);
    }
    Err(invalid(format!(
        "{voice_id:?} is not a voice of the voice service (expected voxtral:<voice>, ming:style:<style> or {MING_DESCRIPTION_VOICE_ID})"
    )))
}

fn named<'a>(name: &'a str, what: &str, voice_id: &str) -> Result<&'a str, ProviderError> {
    if is_name(name) {
        Ok(name)
    } else {
        Err(invalid(format!(
            "the voice id {voice_id:?} has no valid {what} name (letters, digits, `_`, `-` and `.` only)"
        )))
    }
}

/// The `langue` Ming speaks for a series in `language` (`fr-FR` gives `fr`).
///
/// A language Ming does not speak is refused rather than replaced by another one: speaking a
/// Portuguese script in French would only look like a defective voice.
///
/// # Errors
/// `InvalidRequest` when Ming does not speak the primary language of `language`.
pub(super) fn ming_language(language: &LanguageTag) -> Result<&'static str, ProviderError> {
    let primary = language.primary_language().to_ascii_lowercase();
    MING_LANGUAGES
        .iter()
        .copied()
        .find(|supported| *supported == primary)
        .ok_or_else(|| {
            invalid(format!(
                "the Ming engine does not speak {primary:?} (it speaks {})",
                MING_LANGUAGES.join(", ")
            ))
        })
}

/// The language of the voices the service lists: the prefix of a Voxtral voice name when it is a
/// language (`fr` of `fr_female`), not when it is a tone (`neutral`, `casual`...).
pub(super) fn voxtral_language(voice: &str) -> Option<&str> {
    let prefix = voice.split('_').next()?;
    let is_language = prefix.len() == 2 && prefix.chars().all(|c| c.is_ascii_lowercase());
    is_language.then_some(prefix)
}

/// The languages Ming speaks, for the listing.
pub(super) fn ming_languages() -> Vec<String> {
    MING_LANGUAGES.iter().map(|&code| code.to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_ids_are_built_and_taken_apart() {
        assert_eq!(voxtral_voice_id("fr_female"), "voxtral:fr_female");
        assert_eq!(ming_style_voice_id("claude-en"), "ming:style:claude-en");
        assert_eq!(
            parse_voice_id("voxtral:fr_female").unwrap(),
            Voice::Voxtral("fr_female")
        );
        assert_eq!(
            parse_voice_id("ming:style:claude-en").unwrap(),
            Voice::MingStyle("claude-en")
        );
        assert_eq!(
            parse_voice_id("ming:description: une voix grave ").unwrap(),
            Voice::MingDescription("une voix grave")
        );
        assert_eq!(Voice::Voxtral("a").engine(), Engine::Voxtral);
        assert_eq!(Voice::MingStyle("a").engine(), Engine::Ming);
        assert_eq!(Voice::MingDescription("a").engine(), Engine::Ming);
    }

    #[test]
    fn a_description_needs_to_travel_with_the_request() {
        assert_eq!(
            request_voice_id("ming:description", Some(" grave et lente ")),
            "ming:description:grave et lente"
        );
        for (voice_id, description) in [
            ("ming:description", None),
            ("ming:description", Some("  ")),
            ("voxtral:fr_female", Some("grave")),
            ("ming:style:claude", Some("grave")),
        ] {
            assert_eq!(request_voice_id(voice_id, description), voice_id);
        }
        // The bare id cannot be spoken: there is nothing to describe the voice with.
        let err = parse_voice_id("ming:description").unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        assert!(err.message.contains("request_voice_id"), "{}", err.message);
    }

    #[test]
    fn what_is_not_a_voice_of_the_service_is_refused() {
        for bad in [
            "",
            "21m00Tcm4TlvDq8ikWAM",
            "bark:speaker_0",
            "voxtral:",
            "voxtral:fr female",
            "voxtral:../etat",
            "voxtral:fr_female/",
            "ming:style:",
            "ming:style:a b",
            "ming:description:   ",
            "Voxtral:fr_female",
        ] {
            let err = parse_voice_id(bad).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest, "{bad:?}");
        }
        let too_long = format!("ming:description:{}", "a".repeat(1001));
        assert!(parse_voice_id(&too_long).is_err());
        let longest = format!("ming:description:{}", "é".repeat(1000));
        assert!(parse_voice_id(&longest).is_ok());
    }

    #[test]
    fn the_engine_of_a_voice_id_is_the_catalog_model_that_speaks_it() {
        assert_eq!(model_for_voice_id("voxtral:fr_male"), Some("voxtral"));
        assert_eq!(model_for_voice_id("ming:style:claude"), Some("ming"));
        assert_eq!(model_for_voice_id("ming:description"), Some("ming"));
        assert_eq!(model_for_voice_id("ming:description:grave"), Some("ming"));
        assert_eq!(model_for_voice_id("fr_female"), None);
        assert_eq!(model_for_voice_id(""), None);
        assert_eq!(Engine::Voxtral.as_str(), "voxtral");
        assert_eq!(Engine::Ming.as_str(), "ming");
    }

    #[test]
    fn ming_speaks_the_primary_language_of_the_series() {
        let tag = |text: &str| LanguageTag::new(text).unwrap();
        for (series, spoken) in [
            ("fr-FR", "fr"),
            ("fr", "fr"),
            ("en-US", "en"),
            ("zh-CN", "zh"),
            ("ko-KR", "ko"),
            ("zh-Hans-CN", "zh"),
        ] {
            assert_eq!(ming_language(&tag(series)).unwrap(), spoken, "{series}");
        }
        let err = ming_language(&tag("pt-BR")).unwrap_err();
        assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        assert!(err.message.contains("pt"), "{}", err.message);
    }

    #[test]
    fn a_voxtral_voice_claims_a_language_only_when_its_prefix_is_one() {
        assert_eq!(voxtral_language("fr_female"), Some("fr"));
        assert_eq!(voxtral_language("de_female"), Some("de"));
        assert_eq!(voxtral_language("neutral_female"), None);
        assert_eq!(voxtral_language("casual_male"), None);
        assert_eq!(voxtral_language(""), None);
    }

    #[test]
    fn names_are_plain_identifiers() {
        for good in ["fr_female", "claude-attributs", "v1.2", "A"] {
            assert!(is_name(good), "{good}");
        }
        for bad in ["", "a b", "a/b", "a:b", "é", "a\n"] {
            assert!(!is_name(bad), "{bad:?}");
        }
    }
}
