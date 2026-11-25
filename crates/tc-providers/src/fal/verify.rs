//! Key verification: `GET {platform}/models/pricing?endpoint_id=...` (free). fal has no "whoami"
//! endpoint and does not tell the balance without a billing-scoped key (research.md R4): a 200
//! on the pricing of one catalog endpoint proves the key is accepted.

use secrecy::SecretString;
use serde::de::IgnoredAny;

use super::{FalAdapter, authorize, map_error};
use crate::adapter::AccountStatus;
use crate::error::ProviderError;
use crate::http::{
    CallKind, FREE_CALL_TIMEOUT, HttpClient, ensure_success_with, read_json, send_classified,
    url_with_query,
};

/// Checks `key` with the pricing of the adapter's verification endpoint.
pub(super) async fn verify_key(
    adapter: &FalAdapter,
    key: &SecretString,
    http: &HttpClient,
) -> Result<AccountStatus, ProviderError> {
    let url = url_with_query(
        &format!("{}/models/pricing", adapter.config().platform_url),
        &[("endpoint_id", adapter.verify_endpoint_id())],
    )?;
    let request = authorize(http.get(&url, FREE_CALL_TIMEOUT), key)?;
    let response = send_classified(request, CallKind::Free).await?;
    let response = ensure_success_with(response, map_error).await?;
    // The prices themselves are of no use here, but the answer must be JSON (a captive portal
    // answering 200 with a web page does not verify anything).
    let _: IgnoredAny = read_json(response, "fal", CallKind::Free).await?;
    Ok(AccountStatus::default())
}
