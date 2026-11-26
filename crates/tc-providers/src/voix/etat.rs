//! Connection check: `GET /etat` (free). A `200` JSON answer means the service runs; there is no
//! key to check and no credit to report.

use serde_json::Value;

use super::{VoixAdapter, send_free};
use crate::adapter::AccountStatus;
use crate::error::{ProviderError, ProviderErrorKind};
use crate::http::{CallKind, FREE_CALL_TIMEOUT, HttpClient, ensure_success_with, read_json};

/// Asks the service for its state.
pub(super) async fn verify(
    adapter: &VoixAdapter,
    http: &HttpClient,
) -> Result<AccountStatus, ProviderError> {
    let url = format!("{}/etat", adapter.config().base_url);
    let response = send_free(adapter, http.get(&url, FREE_CALL_TIMEOUT)).await?;
    let response = ensure_success_with(response, super::map_error).await?;
    let state: Value = read_json(response, "the voice service", CallKind::Free).await?;
    account_status(&state)
}

/// `{"service": "voix", "version": "1.0", "moteurs_charges": ["voxtral"], ...}` in plain English
/// (`version 1.0, loaded engines: voxtral`): the UI shows the text, it does not parse it.
fn account_status(state: &Value) -> Result<AccountStatus, ProviderError> {
    let Some(state) = state.as_object() else {
        return Err(ProviderError::new(
            ProviderErrorKind::Unknown,
            "unexpected response from the voice service: its state is not a JSON object",
        ));
    };
    let text = |name: &str| {
        state
            .get(name)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let loaded: Vec<&str> = state
        .get("moteurs_charges")
        .and_then(Value::as_array)
        .map(|engines| engines.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut details = Vec::new();
    if let Some(version) = text("version") {
        details.push(format!("version {version}"));
    }
    details.push(if loaded.is_empty() {
        "no engine loaded".to_owned()
    } else {
        format!("loaded engines: {}", loaded.join(", "))
    });
    Ok(AccountStatus {
        label: Some(text("service").unwrap_or("voix").to_owned()),
        credit_usd: None,
        detail: Some(details.join(", ")),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_state_tells_the_version_and_the_loaded_engines() {
        let status = account_status(&json!({
            "service": "voix", "version": "1.0", "moteurs_charges": ["voxtral", "ming"]
        }))
        .unwrap();
        assert_eq!(status.label.as_deref(), Some("voix"));
        assert_eq!(status.credit_usd, None);
        assert_eq!(
            status.detail.as_deref(),
            Some("version 1.0, loaded engines: voxtral, ming")
        );
    }

    #[test]
    fn an_idle_service_or_a_sparse_state_is_still_a_running_service() {
        let idle = account_status(&json!({"moteurs_charges": []})).unwrap();
        assert_eq!(idle.label.as_deref(), Some("voix"));
        assert_eq!(idle.detail.as_deref(), Some("no engine loaded"));
        assert!(account_status(&json!({})).is_ok());
    }

    #[test]
    fn a_state_that_is_not_an_object_is_unexpected() {
        for bad in [json!([]), json!("ok"), json!(null), json!(1)] {
            let err = account_status(&bad).unwrap_err();
            assert_eq!(err.kind, ProviderErrorKind::Unknown, "{bad}");
        }
    }
}
