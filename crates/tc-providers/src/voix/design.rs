//! Voices described by a text (trait `VoiceDesigner`): only Ming does that.
//!
//! The service keeps no voice: a described voice is a text that Ming reads at every synthesis (and
//! that may sound slightly different each time, so the same text is kept for a character).
//! Listening to a description is therefore one ordinary, **free** synthesis with `description`
//! instead of `style`, and keeping it calls nothing: the voice is [`MING_DESCRIPTION_VOICE_ID`]
//! and its text stays in the voice origin (`VoiceOrigin::Designed`). See [`super::request_voice_id`]
//! for how the text reaches a synthesis.

use super::VoixAdapter;
use super::synthese::{description_body, synthesize};
use super::voice_id::{MING_DESCRIPTION_VOICE_ID, check_description};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::HttpClient;
use crate::types::DesignPreview;

/// What the voices say when the caller gives no text to speak.
pub const DEFAULT_SAMPLE_TEXT: &str = "Bonjour, voici un aperçu de ma voix pour votre série.";
/// The language of the listening: the one of the service by default (`langue_defaut`). The trait
/// carries no language, so a series in another language hears its description in French here.
const PREVIEW_LANGUAGE: &str = "fr";

/// One free synthesis of `sample_text` (or [`DEFAULT_SAMPLE_TEXT`]) by a voice described by
/// `description`.
pub(super) async fn design_previews(
    adapter: &VoixAdapter,
    http: &HttpClient,
    description: &str,
    sample_text: Option<&str>,
) -> Result<Vec<DesignPreview>, ProviderError> {
    let text = sample_text
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_SAMPLE_TEXT);
    let body = description_body(description, text, PREVIEW_LANGUAGE)?;
    let speech = synthesize(adapter, http, body).await?;
    Ok(vec![DesignPreview {
        generated_voice_id: MING_DESCRIPTION_VOICE_ID.to_owned(),
        audio: speech.bytes,
        mime: speech.mime,
        duration_s: speech.duration_s.map(|seconds| seconds as f32),
    }])
}

/// Keeps the voice proposed by [`design_previews`]: no call, the voice id is the constant one.
pub(super) fn save_designed(
    generated_voice_id: &str,
    description: &str,
) -> Result<String, ProviderError> {
    check_description(description)?;
    if generated_voice_id.trim() != MING_DESCRIPTION_VOICE_ID {
        return Err(ProviderError::new(
            ProviderErrorKind::InvalidRequest,
            format!(
                "the voice service proposed {MING_DESCRIPTION_VOICE_ID:?}, not {generated_voice_id:?}"
            ),
        ));
    }
    Ok(MING_DESCRIPTION_VOICE_ID.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_proposed_voice_with_a_description_can_be_kept() {
        assert_eq!(
            save_designed("ming:description", "une voix grave").unwrap(),
            "ming:description"
        );
        assert_eq!(
            save_designed(" ming:description ", "une voix grave").unwrap(),
            "ming:description"
        );
        for (generated, description) in [
            ("other", "une voix grave"),
            ("", "une voix grave"),
            ("ming:description", ""),
            ("ming:description", "   "),
        ] {
            let err = save_designed(generated, description).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::InvalidRequest);
        }
    }
}
