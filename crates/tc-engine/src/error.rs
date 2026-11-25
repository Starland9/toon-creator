//! `AppError`: the one error type that leaves the engine (contracts/tauri-commands.md).
//!
//! Every command of the desktop shell and of the CLI returns `Result<T, AppError>`. The error is
//! serialized as `{ kind, message, i18nKey, params }`:
//!
//! * `kind` tells the UI what sort of failure it is (it may change what is shown, e.g. a
//!   `BudgetExceeded` opens the "raise the cap" dialog);
//! * `message` is a technical English message for logs, never shown as is;
//! * `i18nKey` + `params` are what the UI translates and interpolates.
//!
//! **No secret ever travels in an `AppError`** (constitution II): [`AppError::new`] and
//! [`AppError::with_param`] pass every string through [`redact`], and so does `Display`, so that
//! even an error built by hand with public fields cannot print a key.
//!
//! Conversions (`From`) exist for the errors of every crate the engine builds on, so that engine
//! code simply uses `?`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_domain::{StageError, ValidationError};
use tc_providers::redact::redact;
use tc_providers::{ProviderError, ProviderErrorKind};
use tc_render::probe::ProbeError;
use tc_secrets::SecretStoreError;
use tc_store::{DbError, ImportError, PathError, SettingsError, StoreError, WorkspaceError};

// Keys used by several conversions.
const KEY_IO: &str = "errors.io";
const KEY_NOT_FOUND: &str = "errors.notFound";
const KEY_VALIDATION: &str = "errors.validation";
const KEY_INVALID_PATH: &str = "errors.invalidPath";
const KEY_UNSUPPORTED_SCHEMA: &str = "errors.unsupportedSchema";
const KEY_DOCUMENT_INVALID: &str = "errors.documentInvalid";
const KEY_INTERNAL: &str = "errors.internal";

/// What sort of failure an [`AppError`] is. Serialized as the variant name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AppErrorKind {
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

/// The error of every engine operation, as seen by the UI and the CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    /// What sort of failure.
    pub kind: AppErrorKind,
    /// Technical message (English, secrets masked).
    pub message: String,
    /// Translation key of the message shown to the user (`errors.budgetExceeded`).
    pub i18n_key: String,
    /// Values to interpolate in the translation (numbers and strings; `violations` is a list).
    #[serde(default)]
    pub params: BTreeMap<String, Value>,
}

impl AppError {
    /// A new error. `message` is redacted.
    pub fn new(kind: AppErrorKind, message: impl AsRef<str>, i18n_key: impl Into<String>) -> Self {
        Self {
            kind,
            message: redact(message.as_ref()),
            i18n_key: i18n_key.into(),
            params: BTreeMap::new(),
        }
    }

    /// Adds a parameter. Strings (also inside lists and objects) are redacted.
    #[must_use]
    pub fn with_param(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.params.insert(key.into(), redact_value(value.into()));
        self
    }

    /// `NotFound` for `what` (`"episode 0193…"`).
    pub fn not_found(what: impl Into<String>) -> Self {
        let what = what.into();
        Self::new(
            AppErrorKind::NotFound,
            format!("{what} not found"),
            KEY_NOT_FOUND,
        )
        .with_param("what", what)
    }

    /// `Internal`: a bug or an impossible situation.
    pub fn internal(message: impl AsRef<str>) -> Self {
        Self::new(AppErrorKind::Internal, message, KEY_INTERNAL)
    }

    /// `Io` for something that went wrong with `path`.
    pub fn io(path: &Path, error: &std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::NotFound {
            return Self::not_found(path.display().to_string());
        }
        Self::new(
            AppErrorKind::Io,
            format!("{}: {error}", path.display()),
            KEY_IO,
        )
        .with_param("path", path.display().to_string())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Redacted again: the fields are public, so the message may not come from `new`.
        write!(f, "{:?}: {}", self.kind, redact(&self.message))
    }
}

impl std::error::Error for AppError {}

/// Masks the secrets of every string inside `value`.
fn redact_value(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, redact_value(value)))
                .collect(),
        ),
        other => other,
    }
}

fn path_param(error: AppError, path: &Path) -> AppError {
    error.with_param("path", path.display().to_string())
}

// ---------------------------------------------------------------------------------------------
// Conversions
// ---------------------------------------------------------------------------------------------

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::new(AppErrorKind::Io, error.to_string(), KEY_IO)
    }
}

impl From<tokio::task::JoinError> for AppError {
    fn from(error: tokio::task::JoinError) -> Self {
        Self::internal(format!("a background task failed: {error}"))
    }
}

impl From<StoreError> for AppError {
    fn from(error: StoreError) -> Self {
        let message = error.to_string();
        match error {
            StoreError::NotFound { what } => {
                Self::new(AppErrorKind::NotFound, message, KEY_NOT_FOUND).with_param("what", what)
            }
            StoreError::AlreadyExists { path } => path_param(
                Self::new(AppErrorKind::Conflict, message, "errors.alreadyExists"),
                &path,
            ),
            StoreError::Io { path, .. } | StoreError::Write { path, .. } => {
                path_param(Self::new(AppErrorKind::Io, message, KEY_IO), &path)
            }
            StoreError::Parse { path, .. } => path_param(
                Self::new(AppErrorKind::Io, message, KEY_DOCUMENT_INVALID),
                &path,
            ),
            StoreError::UnsupportedSchema {
                path,
                found,
                supported,
            } => path_param(
                Self::new(AppErrorKind::Io, message, KEY_UNSUPPORTED_SCHEMA),
                &path,
            )
            .with_param("found", found)
            .with_param("supported", supported),
            StoreError::Migration { path, from, reason } => path_param(
                Self::new(AppErrorKind::Io, message, "errors.migrationFailed"),
                &path,
            )
            .with_param("from", from)
            .with_param("reason", reason),
            StoreError::InvalidPath { path, reason } => {
                Self::new(AppErrorKind::Validation, message, KEY_INVALID_PATH)
                    .with_param("path", path)
                    .with_param("reason", reason)
            }
            StoreError::SeriesMismatch { expected, found } => {
                Self::new(AppErrorKind::Conflict, message, "errors.seriesMismatch")
                    .with_param("expected", expected.to_string())
                    .with_param("found", found.to_string())
            }
        }
    }
}

impl From<DbError> for AppError {
    fn from(error: DbError) -> Self {
        let message = error.to_string();
        match error {
            DbError::Sqlite(_) => Self::new(AppErrorKind::Io, message, "errors.database"),
            DbError::UnsupportedSchema { found, supported } => {
                Self::new(AppErrorKind::Io, message, KEY_UNSUPPORTED_SCHEMA)
                    .with_param("found", found)
                    .with_param("supported", supported)
            }
        }
    }
}

impl From<PathError> for AppError {
    fn from(error: PathError) -> Self {
        let message = error.to_string();
        match error {
            PathError::Io(_) => Self::new(AppErrorKind::Io, message, KEY_IO),
            _ => Self::new(AppErrorKind::Validation, message, KEY_INVALID_PATH),
        }
    }
}

impl From<WorkspaceError> for AppError {
    fn from(error: WorkspaceError) -> Self {
        let message = error.to_string();
        match error {
            WorkspaceError::NoHomeDir => Self::new(AppErrorKind::Io, message, "errors.noHomeDir"),
            WorkspaceError::Locked { pid, lock } => path_param(
                Self::new(AppErrorKind::Conflict, message, "errors.workspaceLocked"),
                &lock,
            )
            .with_param("pid", pid),
            WorkspaceError::Io { path, .. } => {
                path_param(Self::new(AppErrorKind::Io, message, KEY_IO), &path)
            }
            WorkspaceError::Path(error) => error.into(),
            WorkspaceError::Settings(error) => error.into(),
        }
    }
}

impl From<SettingsError> for AppError {
    fn from(error: SettingsError) -> Self {
        let message = error.to_string();
        match error {
            SettingsError::Read { path, .. } | SettingsError::Write { path, .. } => {
                path_param(Self::new(AppErrorKind::Io, message, KEY_IO), &path)
            }
            SettingsError::Parse { path, .. } => path_param(
                Self::new(AppErrorKind::Io, message, KEY_DOCUMENT_INVALID),
                &path,
            ),
            SettingsError::UnsupportedSchema {
                path,
                found,
                supported,
            } => path_param(
                Self::new(AppErrorKind::Io, message, KEY_UNSUPPORTED_SCHEMA),
                &path,
            )
            .with_param("found", found)
            .with_param("supported", supported),
            SettingsError::Invalid(violations) => violations.into(),
        }
    }
}

impl From<ImportError> for AppError {
    fn from(error: ImportError) -> Self {
        let message = error.to_string();
        match error {
            ImportError::Io { path, .. } => {
                path_param(Self::new(AppErrorKind::Io, message, KEY_IO), &path)
            }
            ImportError::NotAFile(path) => path_param(
                Self::new(AppErrorKind::Validation, message, "errors.notAFile"),
                &path,
            ),
            ImportError::UnsupportedFormat { kind, detected } => {
                Self::new(AppErrorKind::Validation, message, "errors.unsupportedMedia")
                    .with_param("kind", format!("{kind:?}"))
                    .with_param("detected", detected.map(|format| format.extension()))
            }
            ImportError::TooLarge { bytes, max } => {
                Self::new(AppErrorKind::Validation, message, "errors.fileTooLarge")
                    .with_param("bytes", bytes)
                    .with_param("max", max)
            }
            ImportError::InvalidStem(_) | ImportError::NotUnder { .. } => {
                Self::new(AppErrorKind::Internal, message, KEY_INTERNAL)
            }
        }
    }
}

impl From<SecretStoreError> for AppError {
    fn from(error: SecretStoreError) -> Self {
        let message = error.to_string();
        match error {
            SecretStoreError::Unavailable(_) => {
                Self::new(AppErrorKind::Io, message, "errors.keychainUnavailable")
            }
            SecretStoreError::Backend(_) => {
                Self::new(AppErrorKind::Internal, message, "errors.secretStore")
            }
        }
    }
}

/// The i18n key of a provider failure: what the user can do about it differs per kind.
fn provider_key(kind: &ProviderErrorKind) -> &'static str {
    match kind {
        ProviderErrorKind::InvalidKey => "errors.provider.invalidKey",
        ProviderErrorKind::NoCredit => "errors.provider.noCredit",
        ProviderErrorKind::RateLimited { .. } => "errors.provider.rateLimited",
        ProviderErrorKind::Transient => "errors.provider.transient",
        ProviderErrorKind::Ambiguous => "errors.provider.ambiguous",
        ProviderErrorKind::ContentRejected => "errors.provider.contentRejected",
        ProviderErrorKind::InvalidRequest => "errors.provider.invalidRequest",
        ProviderErrorKind::ModelUnavailable => "errors.provider.modelUnavailable",
        ProviderErrorKind::Download => "errors.provider.download",
        ProviderErrorKind::Unknown => "errors.provider.unknown",
    }
}

impl From<ProviderError> for AppError {
    fn from(error: ProviderError) -> Self {
        // The message is redacted by `new` even if the error was built with its public fields.
        let mut app = Self::new(
            AppErrorKind::Provider,
            format!("{}: {}", error.kind.code(), error.message),
            provider_key(&error.kind),
        );
        if let Some(status) = error.http_status {
            app = app.with_param("httpStatus", status);
        }
        if let Some(code) = error.provider_code {
            app = app.with_param("providerCode", code);
        }
        if let ProviderErrorKind::RateLimited {
            retry_after_s: Some(seconds),
        } = error.kind
        {
            app = app.with_param("retryAfterS", seconds);
        }
        app
    }
}

impl From<Vec<ValidationError>> for AppError {
    fn from(violations: Vec<ValidationError>) -> Self {
        let summary = violations
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        // Serializing plain strings and maps cannot fail; `Null` keeps the error usable anyway.
        let listed = serde_json::to_value(&violations).unwrap_or(Value::Null);
        Self::new(
            AppErrorKind::Validation,
            format!("validation failed: {summary}"),
            KEY_VALIDATION,
        )
        .with_param("count", violations.len())
        .with_param("violations", listed)
    }
}

impl From<ValidationError> for AppError {
    fn from(violation: ValidationError) -> Self {
        vec![violation].into()
    }
}

impl From<StageError> for AppError {
    fn from(error: StageError) -> Self {
        let message = error.to_string();
        let StageError::InvalidTransition { from, action } = error;
        Self::new(AppErrorKind::StageLocked, message, "errors.stageLocked")
            .with_param("from", format!("{from:?}"))
            .with_param("action", format!("{action:?}"))
    }
}

impl From<ProbeError> for AppError {
    fn from(error: ProbeError) -> Self {
        let message = error.to_string();
        match error {
            ProbeError::NotFound { program, location } => {
                Self::new(AppErrorKind::FfmpegMissing, message, "errors.ffmpegMissing")
                    .with_param("program", program)
                    .with_param("location", location)
            }
            ProbeError::TooOld { found } => {
                Self::new(AppErrorKind::FfmpegMissing, message, "errors.ffmpegTooOld")
                    .with_param("found", found)
            }
            ProbeError::NoLibass => Self::new(
                AppErrorKind::FfmpegMissing,
                message,
                "errors.ffmpegNoLibass",
            ),
            ProbeError::Exec { program, .. } => {
                Self::new(AppErrorKind::Io, message, "errors.mediaProbeFailed")
                    .with_param("program", program)
            }
            ProbeError::Timeout { program } => {
                Self::new(AppErrorKind::Io, message, "errors.mediaProbeTimeout")
                    .with_param("program", program)
            }
        }
    }
}
