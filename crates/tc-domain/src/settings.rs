//! Application settings (`settings.json`, data-model.md §3).
//!
//! **No API key ever lives here**: keys are stored in the OS keyring only
//! (`service = "toon-creator"`, `account = "<providerId>"`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::common::{Capability, ModelRef, ProviderId, SchemaVersion, Timestamp};
use crate::money::UsdMicros;
use crate::validation::{ValidationError, ValidationResult, check_text, run};

/// Language of the user interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    /// French (default).
    #[default]
    Fr,
    /// English.
    En,
}

/// Result of the last connection check of a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ConnectionStatus {
    /// Never verified.
    #[default]
    Unknown,
    /// The key works.
    Connected,
    /// The provider rejected the key.
    InvalidKey,
    /// The key works but the account has no credit.
    NoCredit,
    /// The provider could not be reached.
    Unreachable,
}

/// Per-provider settings (never the key).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderSettings {
    /// Whether the provider is offered in the model pickers.
    pub enabled: bool,
    /// When the key was last verified.
    pub last_verified_at: Option<Timestamp>,
    /// Outcome of the last verification.
    pub last_status: ConnectionStatus,
    /// Address of a service that runs on the creator's machine (the local voice service `voix`:
    /// `http://127.0.0.1:8767` unless set). `None` = the default address, and nothing is written.
    /// Files written before this field existed read as `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

/// `settings.json`. Every field has a default so that a partial or hand-edited file loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// On-disk schema version.
    pub schema_version: SchemaVersion,
    /// Language of the UI.
    pub ui_language: UiLanguage,
    /// Root folder of the workspace. The only absolute path stored anywhere (it is specific to
    /// the machine). The default is the literal `~/ToonCreator`: `tc-store` expands `~`.
    pub workspace_dir: String,
    /// Path of the `ffmpeg` binary; `None` = look it up in the `PATH`.
    pub ffmpeg_path: Option<String>,
    /// Default per-episode budget cap (default 25 USD).
    pub default_budget_cap: UsdMicros,
    /// Default model of each pipeline step.
    pub default_models: BTreeMap<Capability, ModelRef>,
    /// Settings of each provider.
    pub providers: BTreeMap<ProviderId, ProviderSettings>,
    /// Maximum simultaneous jobs per provider (default 3, at least 1).
    pub max_concurrent_jobs_per_provider: u8,
}

impl AppSettings {
    /// Default workspace location (home-relative, expanded by `tc-store`).
    pub const DEFAULT_WORKSPACE_DIR: &'static str = "~/ToonCreator";
    /// Default per-episode budget cap: 25 USD.
    pub const DEFAULT_BUDGET_CAP: UsdMicros = UsdMicros::from_dollars(25);
    /// Default number of simultaneous jobs per provider.
    pub const DEFAULT_MAX_CONCURRENT_JOBS: u8 = 3;

    /// Default settings with a specific (already resolved) workspace folder.
    pub fn with_workspace_dir(workspace_dir: impl Into<String>) -> Self {
        Self {
            workspace_dir: workspace_dir.into(),
            ..Self::default()
        }
    }

    /// Checks every rule and returns **all** violations.
    pub fn validate(&self) -> ValidationResult {
        run(|out| {
            check_text(
                out,
                "",
                "workspaceDir",
                &self.workspace_dir,
                true,
                usize::MAX,
            );
            if let Some(path) = &self.ffmpeg_path {
                check_text(out, "", "ffmpegPath", path, true, usize::MAX);
            }
            if self.default_budget_cap.is_negative() {
                out.push(ValidationError::new(
                    "defaultBudgetCap",
                    "defaultBudgetCap.negative",
                ));
            }
            for (capability, model) in &self.default_models {
                model.check(&format!("defaultModels.{capability}"), out);
            }
            for (provider, saved) in &self.providers {
                if let Some(base_url) = &saved.base_url {
                    check_base_url(out, &format!("providers.{provider}.baseUrl"), base_url);
                }
            }
            if self.max_concurrent_jobs_per_provider == 0 {
                out.push(
                    ValidationError::new(
                        "maxConcurrentJobsPerProvider",
                        "maxConcurrentJobsPerProvider.outOfRange",
                    )
                    .with_param("min", 1),
                );
            }
        })
    }
}

/// A service address: `http://` or `https://`, then a host, no blank and no `?`/`#` (the adapters
/// add their own paths). Nothing is resolved nor contacted here.
fn check_base_url(out: &mut Vec<ValidationError>, path: &str, base_url: &str) {
    let rest = base_url
        .strip_prefix("http://")
        .or_else(|| base_url.strip_prefix("https://"));
    let valid = rest.is_some_and(|rest| {
        let host = rest.split('/').next().unwrap_or_default();
        !host.is_empty()
            && !host.starts_with(':')
            && !base_url.contains(|c: char| c.is_whitespace() || c == '?' || c == '#')
    });
    if !valid {
        out.push(ValidationError::new(path, "baseUrl.invalid"));
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: SchemaVersion::CURRENT,
            ui_language: UiLanguage::default(),
            workspace_dir: Self::DEFAULT_WORKSPACE_DIR.to_owned(),
            ffmpeg_path: None,
            default_budget_cap: Self::DEFAULT_BUDGET_CAP,
            default_models: BTreeMap::new(),
            providers: BTreeMap::new(),
            max_concurrent_jobs_per_provider: Self::DEFAULT_MAX_CONCURRENT_JOBS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn codes(result: ValidationResult) -> Vec<(String, String)> {
        result
            .err()
            .unwrap_or_default()
            .into_iter()
            .map(|e| (e.path, e.code))
            .collect()
    }

    #[test]
    fn defaults_match_the_data_model() {
        let s = AppSettings::default();
        assert_eq!(s.schema_version, SchemaVersion::CURRENT);
        assert_eq!(s.ui_language, UiLanguage::Fr);
        assert_eq!(s.workspace_dir, "~/ToonCreator");
        assert_eq!(s.ffmpeg_path, None);
        assert_eq!(s.default_budget_cap, UsdMicros::new(25_000_000));
        assert!(s.default_models.is_empty());
        assert!(s.providers.is_empty());
        assert_eq!(s.max_concurrent_jobs_per_provider, 3);
        assert_eq!(s.validate(), Ok(()));
    }

    #[test]
    fn json_shape() {
        let mut s = AppSettings::with_workspace_dir("/home/me/ToonCreator");
        s.default_models.insert(
            Capability::Video,
            ModelRef::new(ProviderId::new("fal").unwrap(), "some/model"),
        );
        s.providers.insert(
            ProviderId::new("fal").unwrap(),
            ProviderSettings {
                enabled: true,
                last_verified_at: Some("2026-11-25T22:00:00Z".parse().unwrap()),
                last_status: ConnectionStatus::Connected,
                base_url: None,
            },
        );
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(
            json,
            json!({
                "schemaVersion": 1,
                "uiLanguage": "fr",
                "workspaceDir": "/home/me/ToonCreator",
                "ffmpegPath": null,
                "defaultBudgetCap": 25000000,
                "defaultModels": {"Video": {"provider": "fal", "model": "some/model"}},
                "providers": {"fal": {
                    "enabled": true,
                    "lastVerifiedAt": "2026-11-25T22:00:00Z",
                    "lastStatus": "Connected"
                }},
                "maxConcurrentJobsPerProvider": 3
            })
        );
        assert_eq!(serde_json::from_value::<AppSettings>(json).unwrap(), s);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let s: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, AppSettings::default());
        let s: AppSettings = serde_json::from_value(json!({"uiLanguage": "en"})).unwrap();
        assert_eq!(s.ui_language, UiLanguage::En);
        assert_eq!(s.max_concurrent_jobs_per_provider, 3);
    }

    #[test]
    fn ui_language_is_lowercase_and_unknown_is_rejected() {
        assert_eq!(serde_json::to_string(&UiLanguage::En).unwrap(), "\"en\"");
        assert!(serde_json::from_str::<UiLanguage>("\"de\"").is_err());
        assert_eq!(UiLanguage::default(), UiLanguage::Fr);
    }

    #[test]
    fn connection_status_variants() {
        let all = [
            (ConnectionStatus::Unknown, "Unknown"),
            (ConnectionStatus::Connected, "Connected"),
            (ConnectionStatus::InvalidKey, "InvalidKey"),
            (ConnectionStatus::NoCredit, "NoCredit"),
            (ConnectionStatus::Unreachable, "Unreachable"),
        ];
        for (status, name) in all {
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{name}\"")
            );
        }
        assert_eq!(ConnectionStatus::default(), ConnectionStatus::Unknown);
        let p = ProviderSettings::default();
        assert!(!p.enabled && p.last_verified_at.is_none());
        assert_eq!(p.last_status, ConnectionStatus::Unknown);
    }

    #[test]
    fn settings_never_contain_a_secret_field() {
        let json = serde_json::to_string(&AppSettings::default())
            .unwrap()
            .to_lowercase();
        for forbidden in ["apikey", "\"key\"", "token", "secret", "authorization"] {
            assert!(!json.contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn validation_collects_every_violation() {
        let mut s = AppSettings {
            workspace_dir: "  ".into(),
            ffmpeg_path: Some(String::new()),
            default_budget_cap: UsdMicros::new(-1),
            max_concurrent_jobs_per_provider: 0,
            ..AppSettings::default()
        };
        s.default_models.insert(
            Capability::Image,
            ModelRef::new(ProviderId::new("fal").unwrap(), " "),
        );
        let got = codes(s.validate());
        for expected in [
            ("workspaceDir", "workspaceDir.empty"),
            ("ffmpegPath", "ffmpegPath.empty"),
            ("defaultBudgetCap", "defaultBudgetCap.negative"),
            (
                "maxConcurrentJobsPerProvider",
                "maxConcurrentJobsPerProvider.outOfRange",
            ),
            ("defaultModels.Image.model", "model.empty"),
        ] {
            assert!(
                got.contains(&(expected.0.to_owned(), expected.1.to_owned())),
                "missing {expected:?} in {got:?}"
            );
        }
        assert_eq!(got.len(), 5);
    }

    #[test]
    fn a_service_address_is_optional_and_not_written_when_absent() {
        let without: ProviderSettings = serde_json::from_value(json!({"enabled": true})).unwrap();
        assert_eq!(without.base_url, None);
        assert_eq!(
            serde_json::to_value(&without).unwrap(),
            json!({"enabled": true, "lastVerifiedAt": null, "lastStatus": "Unknown"}),
            "an old file reads unchanged and is written back unchanged"
        );

        let with: ProviderSettings =
            serde_json::from_value(json!({"baseUrl": "http://127.0.0.1:8767"})).unwrap();
        assert_eq!(with.base_url.as_deref(), Some("http://127.0.0.1:8767"));
        assert_eq!(
            serde_json::to_value(&with).unwrap()["baseUrl"],
            "http://127.0.0.1:8767"
        );
    }

    #[test]
    fn service_addresses_are_http_urls_without_blanks() {
        let provider = ProviderId::new("voix").unwrap();
        let violations = |base_url: &str| {
            let mut s = AppSettings::default();
            s.providers.insert(
                provider.clone(),
                ProviderSettings {
                    base_url: Some(base_url.to_owned()),
                    ..ProviderSettings::default()
                },
            );
            codes(s.validate())
        };
        for good in [
            "http://127.0.0.1:8767",
            "http://localhost:8767/",
            "https://voix.example.org",
            "http://192.168.1.20:8767/api",
        ] {
            assert!(violations(good).is_empty(), "{good}");
        }
        for bad in [
            "",
            "  ",
            "127.0.0.1:8767",
            "ftp://127.0.0.1",
            "http://",
            "http:///path",
            "http://:8767",
            "http://127.0.0.1 :8767",
            "http://127.0.0.1:8767?x=1",
            "http://127.0.0.1:8767/#top",
        ] {
            assert_eq!(
                violations(bad),
                [(
                    "providers.voix.baseUrl".to_owned(),
                    "baseUrl.invalid".to_owned()
                )],
                "{bad:?}"
            );
        }
    }

    #[test]
    fn zero_budget_cap_is_allowed() {
        let s = AppSettings {
            default_budget_cap: UsdMicros::ZERO,
            ..AppSettings::default()
        };
        assert_eq!(s.validate(), Ok(()));
    }
}
