//! The error of every IPC command, as the UI receives it.
//!
//! [`tc_engine::AppError`] is the one error type of the engine. It cannot derive `specta::Type`
//! (the engine does not depend on specta), so the shell mirrors it with [`CommandError`], which
//! has the same fields, the same names and therefore the same JSON, and is exported to
//! TypeScript under the name of the contract: `AppError`
//! (contracts/tauri-commands.md). The tests below pin the equivalence: they compare the JSON of
//! both types, and the `From<AppErrorKind>` conversion is an exhaustive `match`, so adding a kind
//! to the engine does not compile until the mirror follows.
//!
//! The values are JSON-safe: numbers in `params` are `serde_json::Number` (never an `i64`
//! specta would refuse), and the strings were redacted by the engine (constitution II).

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use specta::Type;
use tc_engine::{AppError, AppErrorKind};

/// What sort of failure it is (`AppError.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum ErrorKind {
    /// The input breaks a rule (the details are in `params.violations`).
    Validation,
    /// The series, episode, job, file... does not exist.
    NotFound,
    /// The request conflicts with the current state (already exists, still in use, locked).
    Conflict,
    /// The episode is not at a stage where this action is allowed.
    StageLocked,
    /// The generation would exceed the spending cap of the episode.
    BudgetExceeded,
    /// There is no API key for the provider.
    ProviderNotConnected,
    /// The provider refused or failed (the precise reason is in the `i18nKey`).
    Provider,
    /// ffmpeg / ffprobe is missing or unusable.
    FfmpegMissing,
    /// A file, the database or the keychain could not be used.
    Io,
    /// A bug or an impossible situation.
    Internal,
}

impl From<AppErrorKind> for ErrorKind {
    fn from(kind: AppErrorKind) -> Self {
        match kind {
            AppErrorKind::Validation => Self::Validation,
            AppErrorKind::NotFound => Self::NotFound,
            AppErrorKind::Conflict => Self::Conflict,
            AppErrorKind::StageLocked => Self::StageLocked,
            AppErrorKind::BudgetExceeded => Self::BudgetExceeded,
            AppErrorKind::ProviderNotConnected => Self::ProviderNotConnected,
            AppErrorKind::Provider => Self::Provider,
            AppErrorKind::FfmpegMissing => Self::FfmpegMissing,
            AppErrorKind::Io => Self::Io,
            AppErrorKind::Internal => Self::Internal,
        }
    }
}

/// The TypeScript type of a value of `AppError.params`.
///
/// Only the bindings use it (`#[specta(type = ...)]` on [`CommandError::params`]): the values
/// sent are `serde_json::Value`, whose number type specta refuses to export because it contains
/// an `i64`. Every JSON number is a `number` in TypeScript.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(untagged)]
pub enum ParamValue {
    /// A string.
    Text(String),
    /// A number.
    Number(#[specta(type = specta_typescript::Number)] f64),
    /// A boolean.
    Flag(bool),
    /// `null`.
    Null,
    /// A list (`violations`).
    List(Vec<ParamValue>),
    /// An object.
    Object(BTreeMap<String, ParamValue>),
}

/// The error returned by every command: `{ kind, message, i18nKey, params }`. In TypeScript it is
/// `AppError`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "AppError", rename_all = "camelCase")]
pub struct CommandError {
    /// What sort of failure.
    pub kind: ErrorKind,
    /// Technical message (English, secrets masked): for the logs, never shown as is.
    pub message: String,
    /// Translation key of the message shown to the user (`errors.budgetExceeded`).
    pub i18n_key: String,
    /// Values to interpolate in the translation (`violations` is a list).
    #[specta(type = BTreeMap<String, ParamValue>)]
    pub params: BTreeMap<String, Value>,
}

impl From<AppError> for CommandError {
    fn from(error: AppError) -> Self {
        Self {
            kind: error.kind.into(),
            message: error.message,
            i18n_key: error.i18n_key,
            params: error.params,
        }
    }
}

impl From<&AppError> for CommandError {
    fn from(error: &AppError) -> Self {
        error.clone().into()
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for CommandError {}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ALL_KINDS: [AppErrorKind; 10] = [
        AppErrorKind::Validation,
        AppErrorKind::NotFound,
        AppErrorKind::Conflict,
        AppErrorKind::StageLocked,
        AppErrorKind::BudgetExceeded,
        AppErrorKind::ProviderNotConnected,
        AppErrorKind::Provider,
        AppErrorKind::FfmpegMissing,
        AppErrorKind::Io,
        AppErrorKind::Internal,
    ];

    fn wire<T: Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("serialize")
    }

    #[test]
    fn serializes_exactly_like_the_engine_error() {
        let errors = [
            AppError::not_found("episode 0193"),
            AppError::internal("boom"),
            AppError::new(
                AppErrorKind::BudgetExceeded,
                "over the cap",
                "errors.budgetExceeded",
            )
            .with_param("cap", 25_000_000_i64)
            .with_param("ratio", 0.5)
            .with_param("episodeId", "0193")
            .with_param("violations", json!([{ "field": "title", "code": "empty" }])),
        ];

        for error in errors {
            assert_eq!(wire(&CommandError::from(error.clone())), wire(&error));
        }
    }

    #[test]
    fn has_the_four_fields_of_the_contract() {
        let error = CommandError::from(AppError::not_found("series"));

        let json = wire(&error);

        let mut fields: Vec<&str> = json
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        fields.sort_unstable();
        assert_eq!(fields, ["i18nKey", "kind", "message", "params"]);
        assert_eq!(json["kind"], "NotFound");
        assert_eq!(json["i18nKey"], "errors.notFound");
        assert_eq!(json["params"]["what"], "series");
    }

    #[test]
    fn every_kind_keeps_its_name_on_the_wire() {
        for kind in ALL_KINDS {
            let app = AppError::new(kind, "message", "errors.x");

            let mirrored = wire(&CommandError::from(app.clone()));

            assert_eq!(mirrored["kind"], wire(&app)["kind"], "{kind:?}");
        }
    }

    #[test]
    fn keeps_params_and_messages_redacted_by_the_engine() {
        tc_providers::redact::register_secret("sk-test-secret-value-1234");
        let app = AppError::internal("the key sk-test-secret-value-1234 was rejected")
            .with_param("detail", "sk-test-secret-value-1234");

        let json = wire(&CommandError::from(app)).to_string();

        assert!(!json.contains("sk-test-secret-value-1234"), "{json}");
    }

    #[test]
    fn displays_the_kind_and_the_message() {
        let error = CommandError::from(AppError::internal("boom"));

        assert_eq!(error.to_string(), "Internal: boom");
    }
}
