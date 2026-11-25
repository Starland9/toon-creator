//! Key verification: `GET /v1/user/subscription` (free). The answer tells the tier and the
//! character quota; ElevenLabs bills in characters, so no dollar credit is reported.

use secrecy::SecretString;
use serde::Deserialize;

use super::{ElevenLabsAdapter, authorize, map_error};
use crate::adapter::AccountStatus;
use crate::error::ProviderError;
use crate::http::{
    CallKind, FREE_CALL_TIMEOUT, HttpClient, ensure_success_with, read_json, send_classified,
};

/// The fields of the subscription that matter here (all optional: the API adds fields freely).
#[derive(Debug, Default, Deserialize)]
struct Subscription {
    tier: Option<String>,
    character_count: Option<f64>,
    character_limit: Option<f64>,
}

/// Checks `key` with `GET {base}/v1/user/subscription`.
pub(super) async fn verify_key(
    adapter: &ElevenLabsAdapter,
    key: &SecretString,
    http: &HttpClient,
) -> Result<AccountStatus, ProviderError> {
    let url = format!("{}/v1/user/subscription", adapter.config().base_url);
    let request = authorize(http.get(&url, FREE_CALL_TIMEOUT), key)?;
    let response = send_classified(request, CallKind::Free).await?;
    let response = ensure_success_with(response, map_error).await?;
    let subscription: Subscription = read_json(response, "ElevenLabs", CallKind::Free).await?;
    Ok(account_status(&subscription))
}

/// Raw numbers in plain English (`tier: starter, 1234/30000 characters`): the UI shows the
/// label and the numbers, it does not parse this text.
fn account_status(subscription: &Subscription) -> AccountStatus {
    let mut details = Vec::new();
    if let Some(tier) = subscription.tier.as_deref().filter(|tier| !tier.is_empty()) {
        details.push(format!("tier: {tier}"));
    }
    if let (Some(used), Some(limit)) = (subscription.character_count, subscription.character_limit)
    {
        details.push(format!("{used:.0}/{limit:.0} characters"));
    }
    AccountStatus {
        label: None,
        credit_usd: None,
        detail: (!details.is_empty()).then(|| details.join(", ")),
    }
}
