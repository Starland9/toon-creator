//! Voice listing: `GET /voix` (free). The service's catalog lists, per engine, the voices it
//! knows: Voxtral's fixed voices (`moteurs.voxtral.parametres.voix[]`, listed as
//! `voxtral:<voix>`) and Ming's registered styles (`moteurs.ming.parametres.style[]`, listed as
//! `ming:style:<style>`). A voice described by a text is not listed: it is created, see
//! [`super::design`].
//!
//! The catalog is read from the service rather than written here, so a voice that the service
//! adds shows up without a release. It is one page: `VoiceQuery::cursor` is ignored and
//! `VoiceQuery::search` filters the voices by id or name.

use serde_json::Value;

use super::voice_id::{
    Engine, is_name, ming_languages, ming_style_voice_id, voxtral_language, voxtral_voice_id,
};
use super::{VoixAdapter, map_error, send_free};
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{CallKind, FREE_CALL_TIMEOUT, HttpClient, ensure_success_with, read_json};
use crate::types::{VoiceInfo, VoicePage, VoiceQuery};

/// The voices of the service that match `query`.
pub(super) async fn list_voices(
    adapter: &VoixAdapter,
    http: &HttpClient,
    query: VoiceQuery,
) -> Result<VoicePage, ProviderError> {
    let url = format!("{}/voix", adapter.config().base_url);
    let response = send_free(adapter, http.get(&url, FREE_CALL_TIMEOUT)).await?;
    let response = ensure_success_with(response, map_error).await?;
    let catalog: Value = read_json(response, "the voice service", CallKind::Free).await?;
    let mut voices = voices_of(&catalog)?;
    if let Some(search) = query
        .search
        .as_deref()
        .map(|search| search.trim().to_lowercase())
        .filter(|search| !search.is_empty())
    {
        voices.retain(|voice| matches_search(voice, &search));
    }
    Ok(VoicePage {
        voices,
        next_cursor: None,
    })
}

fn matches_search(voice: &VoiceInfo, search: &str) -> bool {
    voice.voice_id.to_lowercase().contains(search)
        || voice
            .name
            .as_deref()
            .is_some_and(|name| name.to_lowercase().contains(search))
}

/// The names under `moteurs.<engine>.parametres.<field>`, those that are valid names only.
fn names<'a>(catalog: &'a Value, engine: Engine, field: &str) -> Vec<&'a str> {
    catalog
        .pointer(&format!("/moteurs/{}/parametres/{field}", engine.as_str()))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter(|name| is_name(name))
                .collect()
        })
        .unwrap_or_default()
}

/// Every Voxtral voice, then every Ming style, of the catalog `GET /voix` answered.
fn voices_of(catalog: &Value) -> Result<Vec<VoiceInfo>, ProviderError> {
    if !catalog.get("moteurs").is_some_and(Value::is_object) {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from the voice service: no `moteurs` in its voice catalog",
        ));
    }
    let voxtral = names(catalog, Engine::Voxtral, "voix")
        .into_iter()
        .map(voxtral_voice);
    let ming = names(catalog, Engine::Ming, "style")
        .into_iter()
        .map(ming_style);
    Ok(voxtral.chain(ming).collect())
}

fn labels(engine: Engine, extra: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    let mut labels = std::collections::BTreeMap::new();
    labels.insert("engine".to_owned(), engine.as_str().to_owned());
    for (name, value) in extra {
        labels.insert((*name).to_owned(), (*value).to_owned());
    }
    labels
}

/// `fr_female` is a French female voice; `neutral_male` a neutral male one.
fn voxtral_voice(voice: &str) -> VoiceInfo {
    let language = voxtral_language(voice);
    let mut parts = voice.split('_');
    let prefix = parts.next().unwrap_or(voice);
    let gender = parts
        .next_back()
        .filter(|part| matches!(*part, "female" | "male"));
    let mut extra = Vec::new();
    if let Some(gender) = gender {
        extra.push(("gender", gender));
    }
    if language.is_none() && gender.is_some() {
        extra.push(("tone", prefix));
    }
    VoiceInfo {
        voice_id: voxtral_voice_id(voice),
        name: Some(format!("Voxtral · {}", readable(voice, language.is_some()))),
        labels: labels(Engine::Voxtral, &extra),
        preview_url: None,
        languages: language.map(str::to_owned).into_iter().collect(),
    }
}

fn ming_style(style: &str) -> VoiceInfo {
    VoiceInfo {
        voice_id: ming_style_voice_id(style),
        name: Some(format!("Ming · {style}")),
        labels: labels(Engine::Ming, &[("style", style)]),
        preview_url: None,
        languages: ming_languages(),
    }
}

/// `fr_female` as `FR female` (the prefix is a language code), `neutral_male` as `Neutral male`.
fn readable(voice: &str, language_prefix: bool) -> String {
    let spaced = voice.replace('_', " ");
    if language_prefix {
        let (code, rest) = spaced.split_once(' ').unwrap_or((spaced.as_str(), ""));
        return format!("{} {rest}", code.to_uppercase()).trim().to_owned();
    }
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn catalog() -> Value {
        json!({
            "moteurs": {
                "voxtral": {"parametres": {"voix": ["fr_female", "neutral_male", "bad voice", 3]}},
                "ming": {"parametres": {"style": ["claude", "conteuse", "../x"]}}
            }
        })
    }

    #[test]
    fn voices_come_from_the_catalog_of_the_service_in_order() {
        let voices = voices_of(&catalog()).unwrap();
        let ids: Vec<&str> = voices.iter().map(|voice| voice.voice_id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "voxtral:fr_female",
                "voxtral:neutral_male",
                "ming:style:claude",
                "ming:style:conteuse"
            ]
        );
    }

    #[test]
    fn voxtral_voices_are_named_and_labelled_from_their_id() {
        let voices = voices_of(&catalog()).unwrap();
        assert_eq!(voices[0].name.as_deref(), Some("Voxtral · FR female"));
        assert_eq!(voices[0].languages, ["fr"]);
        assert_eq!(voices[0].labels["gender"], "female");
        assert!(!voices[0].labels.contains_key("tone"));
        assert_eq!(voices[1].name.as_deref(), Some("Voxtral · Neutral male"));
        assert!(voices[1].languages.is_empty());
        assert_eq!(voices[1].labels["tone"], "neutral");
        assert_eq!(voices[1].labels["engine"], "voxtral");
        assert!(voices.iter().all(|voice| voice.preview_url.is_none()));
    }

    #[test]
    fn ming_styles_are_spoken_in_every_language_of_the_engine() {
        let voices = voices_of(&catalog()).unwrap();
        assert_eq!(voices[3].name.as_deref(), Some("Ming · conteuse"));
        assert_eq!(voices[3].labels["style"], "conteuse");
        assert_eq!(voices[3].languages.len(), 7);
    }

    #[test]
    fn an_engine_that_is_absent_or_empty_lists_nothing() {
        let only_ming = json!({"moteurs": {"ming": {"parametres": {"style": ["claude"]}}}});
        assert_eq!(voices_of(&only_ming).unwrap().len(), 1);
        assert!(voices_of(&json!({"moteurs": {}})).unwrap().is_empty());
    }

    #[test]
    fn an_answer_without_engines_is_not_the_catalog_of_the_service() {
        for bad in [json!({}), json!({"moteurs": []}), json!([]), json!("x")] {
            let err = voices_of(&bad).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::Unknown, "{bad}");
        }
    }

    #[test]
    fn the_search_looks_at_ids_and_names_without_case() {
        let voices = voices_of(&catalog()).unwrap();
        let found = |search: &str| {
            voices
                .iter()
                .filter(|voice| matches_search(voice, search))
                .count()
        };
        assert_eq!(found("female"), 1);
        assert_eq!(found("ming"), 2);
        assert_eq!(found("neutral"), 1);
        assert_eq!(found("nothing"), 0);
    }
}
