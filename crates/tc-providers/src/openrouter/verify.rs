//! Key verification: `GET /key` (free). The key is valid when OpenRouter answers 200; the body
//! tells its label, spending limit and usage. `/credits` would give the account balance but
//! needs a management key, so it is not used (research.md R2).

use secrecy::SecretString;
use serde::Deserialize;
use tc_domain::UsdMicros;

use super::{OpenRouterAdapter, authorize, map_error};
use crate::adapter::AccountStatus;
use crate::error::ProviderError;
use crate::http::{
    CallKind, FREE_CALL_TIMEOUT, HttpClient, ensure_success_with, read_json, send_classified,
};
use crate::redact::redact;

#[derive(Debug, Deserialize)]
struct KeyResponse {
    data: KeyData,
}

/// What `GET /key` says about the key (amounts in USD).
#[derive(Debug, Default, Deserialize)]
struct KeyData {
    label: Option<String>,
    limit: Option<f64>,
    limit_remaining: Option<f64>,
    usage: Option<f64>,
    is_free_tier: Option<bool>,
}

/// Checks `key` with `GET {base}/key`.
pub(super) async fn verify_key(
    adapter: &OpenRouterAdapter,
    key: &SecretString,
    http: &HttpClient,
) -> Result<AccountStatus, ProviderError> {
    let url = format!("{}/key", adapter.config().base_url);
    let request = authorize(http.get(&url, FREE_CALL_TIMEOUT), key)?;
    let response = send_classified(request, CallKind::Free).await?;
    let response = ensure_success_with(response, map_error).await?;
    let body: KeyResponse = read_json(response, "OpenRouter", CallKind::Free).await?;
    Ok(account_status(body.data))
}

fn account_status(data: KeyData) -> AccountStatus {
    let mut details = Vec::new();
    if let Some(usage) = data.usage {
        details.push(format!("used: ${usage:.2}"));
    }
    if let Some(limit) = data.limit {
        details.push(format!("limit: ${limit:.2}"));
    }
    if data.is_free_tier == Some(true) {
        details.push("free tier".to_owned());
    }
    AccountStatus {
        // OpenRouter names a key after its (truncated) value when it has no name: never show
        // anything that looks like a key, nor the key itself if it is echoed.
        label: data
            .label
            .map(|label| redact(label.trim()))
            .filter(|label| !label.is_empty()),
        credit_usd: data.limit_remaining.map(UsdMicros::from_usd_f64),
        detail: (!details.is_empty()).then(|| details.join(", ")),
    }
}
