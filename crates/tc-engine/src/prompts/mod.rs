//! Prompt building for the generation steps (FR-009, FR-010, FR-010a, FR-016).
//!
//! Everything here is a **pure function** of the domain values it is given: no I/O, no clock, no
//! randomness (apart from the fresh ids of the shots parsed from a script). That is what makes
//! the exact wording that is sent to the paid models snapshot-testable.
//!
//! * [`script`]: the system and user messages and the instantiated JSON schema of the script
//!   request ([`build_script_request`]), and the validation of the model's answer
//!   ([`parse_script_output`]).
//! * [`keyframe`]: the key image prompt and its ordered reference images
//!   ([`build_keyframe_request`]), and the short motion prompt of the video step
//!   ([`build_video_prompt`]).
//!
//! Texts are written in the **series language**: French for `fr-*`, English for every other
//! language (the model is then told which language to write the dialogue in).

use tc_domain::{Capability, LanguageTag};

pub mod keyframe;
pub mod script;

pub use keyframe::{
    KeyframeRequest, RefKind, RefSource, build_keyframe_request,
    build_keyframe_request_with_override, build_video_prompt,
};
pub use script::{ParsedScript, ScriptWarning, build_script_request, parse_script_output};

/// Why a prompt could not be built, or why the model's answer was refused.
///
/// Locations (`at`) use the JSON path of the faulty value (`shots[2].line.speakerId`).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PromptError {
    /// The episode has nobody in its cast: there is nobody to write for.
    #[error("the episode has no character in its cast")]
    EmptyCast,
    /// A cast member does not exist in the series (the episode and the series disagree).
    #[error("cast member {id} is not a character of the series")]
    CastMemberNotInSeries {
        /// The missing character.
        id: tc_domain::CharacterId,
    },
    /// The model handed to a builder is not of the capability the prompt is made for.
    #[error("expected a {expected} model, got a {found} model")]
    WrongCapability {
        /// What the prompt needs.
        expected: Capability,
        /// What was given.
        found: Capability,
    },
    /// The model's answer does not have the structure of the schema (not JSON of that shape).
    #[error("the answer does not have the expected structure: {reason}")]
    MalformedOutput {
        /// What serde reported.
        reason: String,
    },
    /// A character id that is not in the cast of the episode.
    #[error("{at}: unknown character {id:?}")]
    UnknownCharacter {
        /// Where.
        at: String,
        /// The offending id, as received.
        id: String,
    },
    /// A set id that is not in the series.
    #[error("{at}: unknown set {id:?}")]
    UnknownSet {
        /// Where.
        at: String,
        /// The offending id, as received.
        id: String,
    },
    /// A line spoken on screen by a character who is not in the shot's `charactersPresent`.
    #[error("{at}: the speaker is on screen but not in charactersPresent")]
    SpeakerNotPresent {
        /// Where.
        at: String,
    },
    /// A value outside its allowed range or empty when it must not be.
    #[error("{at}: {reason}")]
    InvalidField {
        /// Where.
        at: String,
        /// What is wrong.
        reason: String,
    },
}

/// The language of a prompt template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptLang {
    Fr,
    En,
}

impl PromptLang {
    /// French for `fr-*`, English for everything else.
    pub(crate) fn of(language: &LanguageTag) -> Self {
        if language.primary_language().eq_ignore_ascii_case("fr") {
            Self::Fr
        } else {
            Self::En
        }
    }
}

/// `text` cut to at most `max` characters (on a character boundary), and whether it was cut.
pub(crate) fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        Some((cut, _)) => (text[..cut].to_owned(), true),
        None => (text.to_owned(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn french_tags_get_the_french_template() {
        for tag in ["fr", "fr-FR", "fr-CA", "FR-be"] {
            let tag = LanguageTag::new(tag).unwrap();
            assert_eq!(PromptLang::of(&tag), PromptLang::Fr, "{tag}");
        }
        for tag in ["en-US", "es-ES", "de", "fra"] {
            let tag = LanguageTag::new(tag).unwrap();
            assert_eq!(PromptLang::of(&tag), PromptLang::En, "{tag}");
        }
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        assert_eq!(truncate_chars("héhé", 4), ("héhé".to_owned(), false));
        assert_eq!(truncate_chars("héhéhé", 3), ("héh".to_owned(), true));
        assert_eq!(truncate_chars("", 0), (String::new(), false));
        assert_eq!(truncate_chars("ab", 0), (String::new(), true));
    }
}
