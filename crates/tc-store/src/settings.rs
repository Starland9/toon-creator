//! Reading and writing `settings.json` (`AppSettings`, data-model.md §3).
//!
//! * a missing file gives the defaults (first launch);
//! * a `schemaVersion` greater than the one this build writes is refused with
//!   [`SettingsError::UnsupportedSchema`] and the file is left untouched;
//! * writes are atomic and validated: an invalid `AppSettings` is never written.
//!
//! `AppSettings` has no secret field by construction: API keys live in the OS keyring only.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tc_domain::{AppSettings, SchemaVersion, ValidationError};

use crate::atomic::{AtomicWriteError, write_json_atomic};

/// File name of the settings, at the workspace root.
pub const SETTINGS_FILE: &str = "settings.json";

/// Failure to read or write `settings.json`.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// The file exists but could not be read.
    #[error("cannot read {path}: {source}")]
    Read {
        /// The settings file.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// The file is not valid settings JSON.
    #[error("{path} is not valid settings JSON: {source}")]
    Parse {
        /// The settings file.
        path: PathBuf,
        /// The underlying error.
        source: serde_json::Error,
    },
    /// The file was written by a newer version of the application.
    #[error("{path} has schema version {found}, newer than the supported version {supported}")]
    UnsupportedSchema {
        /// The settings file (left untouched).
        path: PathBuf,
        /// Version found in the file.
        found: u64,
        /// Highest version this build understands.
        supported: u32,
    },
    /// The settings to write break a rule (`AppSettings::validate`).
    #[error("invalid settings: {}", join_violations(.0))]
    Invalid(Vec<ValidationError>),
    /// The file could not be written.
    #[error("cannot write {path}: {source}")]
    Write {
        /// The settings file.
        path: PathBuf,
        /// The underlying error.
        source: AtomicWriteError,
    },
}

fn join_violations(violations: &[ValidationError]) -> String {
    violations
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Loads the settings at `path`. A missing file gives `AppSettings::default()`.
///
/// The result is not validated (a hand-edited file must still load so that the user can fix it
/// in the UI): call [`AppSettings::validate`] where it matters.
pub fn load_settings(path: &Path) -> Result<AppSettings, SettingsError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(AppSettings::default()),
        Err(source) => {
            return Err(SettingsError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let parse_error = |source| SettingsError::Parse {
        path: path.to_owned(),
        source,
    };
    let value: serde_json::Value = serde_json::from_str(&text).map_err(parse_error)?;
    let found = value
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64);
    if let Some(found) = found
        && found > u64::from(SchemaVersion::CURRENT.get())
    {
        return Err(SettingsError::UnsupportedSchema {
            path: path.to_owned(),
            found,
            supported: SchemaVersion::CURRENT.get(),
        });
    }
    let mut settings: AppSettings = serde_json::from_value(value).map_err(parse_error)?;
    // Older versions (none exist yet) would be migrated here, in memory.
    settings.schema_version = SchemaVersion::CURRENT;
    Ok(settings)
}

/// Validates then atomically writes `settings` to `path` (indented JSON, camelCase keys).
pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<(), SettingsError> {
    settings.validate().map_err(SettingsError::Invalid)?;
    let mut settings = settings.clone();
    settings.schema_version = SchemaVersion::CURRENT;
    write_json_atomic(path, &settings).map_err(|source| SettingsError::Write {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tc_domain::{
        Capability, ConnectionStatus, ModelRef, ProviderId, ProviderSettings, UiLanguage, UsdMicros,
    };

    fn file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        (dir, path)
    }

    #[test]
    fn missing_file_gives_the_defaults() {
        let (_dir, path) = file();
        assert_eq!(load_settings(&path).unwrap(), AppSettings::default());
        assert!(!path.exists(), "loading must not create the file");
    }

    #[test]
    fn round_trip_keeps_every_field() {
        let (_dir, path) = file();
        let mut settings = AppSettings::with_workspace_dir("/home/me/ToonCreator");
        settings.ui_language = UiLanguage::En;
        settings.ffmpeg_path = Some("/usr/bin/ffmpeg".into());
        settings.default_budget_cap = UsdMicros::from_dollars(40);
        settings.max_concurrent_jobs_per_provider = 2;
        settings.default_models.insert(
            Capability::Video,
            ModelRef::new(ProviderId::new("fal").unwrap(), "some/model"),
        );
        settings.providers.insert(
            ProviderId::new("fal").unwrap(),
            ProviderSettings {
                enabled: true,
                last_verified_at: Some("2026-11-25T22:00:00Z".parse().unwrap()),
                last_status: ConnectionStatus::Connected,
                base_url: Some("http://127.0.0.1:8767".into()),
            },
        );
        save_settings(&path, &settings).unwrap();
        assert_eq!(load_settings(&path).unwrap(), settings);
    }

    #[test]
    fn file_is_indented_camel_case_with_schema_version_and_a_trailing_newline() {
        let (_dir, path) = file();
        save_settings(&path, &AppSettings::default()).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("{\n  \"schemaVersion\": 1,\n"), "{text}");
        assert!(text.ends_with("}\n"));
        assert!(text.contains("\"maxConcurrentJobsPerProvider\": 3"));
        for forbidden in ["apikey", "token", "secret", "authorization"] {
            assert!(!text.to_lowercase().contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn partial_files_fall_back_to_defaults_field_by_field() {
        let (_dir, path) = file();
        fs::write(&path, r#"{"uiLanguage": "en", "somethingNew": 1}"#).unwrap();
        let settings = load_settings(&path).unwrap();
        assert_eq!(settings.ui_language, UiLanguage::En);
        assert_eq!(settings.max_concurrent_jobs_per_provider, 3);
        assert_eq!(settings.schema_version, SchemaVersion::CURRENT);
    }

    #[test]
    fn newer_schema_is_refused_and_the_file_is_left_untouched() {
        let (_dir, path) = file();
        let original = r#"{"schemaVersion": 2, "uiLanguage": "en", "future": true}"#;
        fs::write(&path, original).unwrap();
        let error = load_settings(&path).unwrap_err();
        assert!(
            matches!(
                error,
                SettingsError::UnsupportedSchema {
                    found: 2,
                    supported: 1,
                    ..
                }
            ),
            "{error:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn corrupt_json_is_a_parse_error() {
        let (_dir, path) = file();
        fs::write(&path, "{ not json").unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(SettingsError::Parse { .. })
        ));
        fs::write(&path, r#"{"uiLanguage": "de"}"#).unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(SettingsError::Parse { .. })
        ));
    }

    #[test]
    fn invalid_settings_are_not_written() {
        let (_dir, path) = file();
        let settings = AppSettings {
            max_concurrent_jobs_per_provider: 0,
            ..AppSettings::default()
        };
        let error = save_settings(&path, &settings).unwrap_err();
        match error {
            SettingsError::Invalid(violations) => {
                assert_eq!(violations.len(), 1);
                assert_eq!(violations[0].path, "maxConcurrentJobsPerProvider");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!path.exists());
    }

    #[test]
    fn saving_replaces_the_previous_file_atomically() {
        let (dir, path) = file();
        save_settings(&path, &AppSettings::default()).unwrap();
        let changed = AppSettings {
            ui_language: UiLanguage::En,
            ..AppSettings::default()
        };
        save_settings(&path, &changed).unwrap();
        assert_eq!(load_settings(&path).unwrap(), changed);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temporary file left: {names:?}");
    }

    #[test]
    fn schema_version_zero_is_normalised_to_current() {
        let (_dir, path) = file();
        fs::write(&path, json!({"schemaVersion": 0}).to_string()).unwrap();
        assert_eq!(
            load_settings(&path).unwrap().schema_version,
            SchemaVersion::CURRENT
        );
    }
}
