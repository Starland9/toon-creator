//! Voice listing: `GET /v2/voices` (free, paginated by `next_page_token`).

use std::collections::BTreeMap;

use secrecy::SecretString;
use serde::Deserialize;
use serde_json::Value;

use super::{ElevenLabsAdapter, authorize, map_error};
use crate::error::ProviderError;
use crate::http::{
    CallKind, FREE_CALL_TIMEOUT, HttpClient, ensure_success_with, read_json, send_classified,
    url_with_query,
};
use crate::types::{VoiceInfo, VoicePage, VoiceQuery};

/// Voices requested per page (the API maximum).
pub(super) const PAGE_SIZE: u32 = 100;

/// `{"voices": [...], "has_more", "total_count", "next_page_token"}`.
#[derive(Debug, Deserialize)]
struct VoicesResponse {
    /// Kept as raw values so that one malformed voice does not hide the others.
    #[serde(default)]
    voices: Vec<Value>,
    #[serde(default)]
    has_more: Option<bool>,
    #[serde(default)]
    next_page_token: Option<String>,
}

/// A voice; everything but the id is optional.
#[derive(Debug, Deserialize)]
struct RawVoice {
    voice_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    labels: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    preview_url: Option<String>,
    #[serde(default)]
    verified_languages: Option<Vec<RawLanguage>>,
}

#[derive(Debug, Deserialize)]
struct RawLanguage {
    #[serde(default)]
    language: Option<String>,
}

/// One page of voices.
pub(super) async fn list_voices(
    adapter: &ElevenLabsAdapter,
    key: &SecretString,
    http: &HttpClient,
    query: VoiceQuery,
) -> Result<VoicePage, ProviderError> {
    let page_size = PAGE_SIZE.to_string();
    let mut params = vec![("page_size", page_size.as_str())];
    if let Some(search) = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|search| !search.is_empty())
    {
        params.push(("search", search));
    }
    if let Some(cursor) = query.cursor.as_deref().filter(|cursor| !cursor.is_empty()) {
        params.push(("next_page_token", cursor));
    }
    let url = url_with_query(&format!("{}/v2/voices", adapter.config().base_url), &params)?;

    let request = authorize(http.get(&url, FREE_CALL_TIMEOUT), key)?;
    let response = send_classified(request, CallKind::Free).await?;
    let response = ensure_success_with(response, map_error).await?;
    let page: VoicesResponse = read_json(response, "ElevenLabs", CallKind::Free).await?;
    Ok(into_page(page))
}

fn into_page(page: VoicesResponse) -> VoicePage {
    let total = page.voices.len();
    let voices: Vec<VoiceInfo> = page
        .voices
        .into_iter()
        .filter_map(|raw| serde_json::from_value::<RawVoice>(raw).ok())
        .filter(|raw| !raw.voice_id.is_empty())
        .map(into_voice)
        .collect();
    if voices.len() < total {
        tracing::warn!(
            skipped = total - voices.len(),
            "ElevenLabs returned voices without an id: skipped"
        );
    }
    // The last page has `has_more: false` and a null token; a token with no `has_more` at all is
    // still followed. A `has_more: true` without a token cannot be followed: stop there.
    let next_cursor = page
        .next_page_token
        .filter(|token| !token.is_empty() && page.has_more != Some(false));
    VoicePage {
        voices,
        next_cursor,
    }
}

fn into_voice(raw: RawVoice) -> VoiceInfo {
    let labels = raw
        .labels
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(name, value)| match value {
            Value::String(text) => Some((name, text)),
            Value::Number(number) => Some((name, number.to_string())),
            Value::Bool(flag) => Some((name, flag.to_string())),
            _ => None,
        })
        .collect();
    let mut languages: Vec<String> = Vec::new();
    for language in raw
        .verified_languages
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| entry.language)
        .filter(|language| !language.is_empty())
    {
        if !languages.contains(&language) {
            languages.push(language);
        }
    }
    VoiceInfo {
        voice_id: raw.voice_id,
        name: raw.name,
        labels,
        preview_url: raw.preview_url,
        languages,
    }
}
