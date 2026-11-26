//! What goes wrong in a command, and the exit code it ends with (contracts/cli.md).
//!
//! | code | meaning |
//! |------|---------|
//! | `0`  | success (a pause that waits for `--yes` is a success) |
//! | `1`  | usage error: bad arguments, something that does not exist, an I/O failure |
//! | `2`  | business error: validation, budget, a stage that is locked, a service not connected |
//! | `3`  | provider error: a generation failed (or took too long) |
//! | `4`  | ffmpeg missing, too old, or failing |

use serde_json::{Value, json};
use tc_engine::{AppError, AppErrorKind};
use tc_providers::redact::redact;

/// Success.
pub const EXIT_OK: u8 = 0;
/// Usage error.
pub const EXIT_USAGE: u8 = 1;
/// Business error.
pub const EXIT_BUSINESS: u8 = 2;
/// Provider error.
pub const EXIT_PROVIDER: u8 = 3;
/// ffmpeg missing or failing.
pub const EXIT_FFMPEG: u8 = 4;

/// Why a command did not complete.
#[derive(Debug)]
pub enum CliError {
    /// The engine refused or failed.
    App(AppError),
    /// The command line asks for something that cannot be done (exit 1).
    Usage(String),
    /// The user pressed Ctrl-C (exit 1).
    Interrupted,
}

impl From<AppError> for CliError {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

impl CliError {
    /// The exit code of the process.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::App(error) => exit_code_of(error),
            Self::Usage(_) | Self::Interrupted => EXIT_USAGE,
        }
    }

    /// The message for the user. Secrets are masked.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::App(error) => redact(&error.message),
            Self::Usage(message) => redact(message),
            Self::Interrupted => "interrupted".to_owned(),
        }
    }

    /// The error as printed by `--json`: `{ "error": { kind, message, i18nKey, params } }`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self {
            // `AppError` redacts its message and parameters when it is built.
            Self::App(error) => json!({ "error": error }),
            Self::Usage(_) => json!({ "error": {
                "kind": "Usage",
                "message": self.message(),
                "i18nKey": "errors.usage",
                "params": {},
            }}),
            Self::Interrupted => json!({ "error": {
                "kind": "Interrupted",
                "message": self.message(),
                "i18nKey": "errors.interrupted",
                "params": {},
            }}),
        }
    }
}

/// The exit code of an engine error.
///
/// A thing the user named that does not exist is a usage error, except a file the render needs:
/// that is a damaged episode, a business error. A failure of ffmpeg during a render, and of
/// ffprobe, is a `4` like a missing ffmpeg.
#[must_use]
pub fn exit_code_of(error: &AppError) -> u8 {
    let key = error.i18n_key.as_str();
    match error.kind {
        AppErrorKind::Validation
        | AppErrorKind::Conflict
        | AppErrorKind::StageLocked
        | AppErrorKind::BudgetExceeded
        | AppErrorKind::ProviderNotConnected => EXIT_BUSINESS,
        AppErrorKind::Provider => EXIT_PROVIDER,
        AppErrorKind::FfmpegMissing => EXIT_FFMPEG,
        AppErrorKind::NotFound if key.starts_with("errors.render.") => EXIT_BUSINESS,
        AppErrorKind::Io
            if key.starts_with("errors.render.") || key.starts_with("errors.mediaProbe") =>
        {
            EXIT_FFMPEG
        }
        AppErrorKind::NotFound | AppErrorKind::Io | AppErrorKind::Internal => EXIT_USAGE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(kind: AppErrorKind, key: &str) -> AppError {
        AppError::new(kind, "something", key)
    }

    #[test]
    fn every_kind_of_error_has_the_code_of_the_contract() {
        let code = |kind, key| exit_code_of(&error(kind, key));
        assert_eq!(code(AppErrorKind::Validation, "errors.validation"), 2);
        assert_eq!(code(AppErrorKind::Conflict, "errors.workspaceLocked"), 2);
        assert_eq!(code(AppErrorKind::StageLocked, "errors.stageLocked"), 2);
        assert_eq!(
            code(AppErrorKind::BudgetExceeded, "errors.budgetExceeded"),
            2
        );
        assert_eq!(
            code(
                AppErrorKind::ProviderNotConnected,
                "errors.providerNotConnected"
            ),
            2
        );
        assert_eq!(code(AppErrorKind::Provider, "errors.provider.noCredit"), 3);
        assert_eq!(code(AppErrorKind::FfmpegMissing, "errors.ffmpegMissing"), 4);
        assert_eq!(code(AppErrorKind::Io, "errors.render.ffmpegFailed"), 4);
        assert_eq!(code(AppErrorKind::Io, "errors.mediaProbeFailed"), 4);
        assert_eq!(code(AppErrorKind::Io, "errors.io"), 1);
        assert_eq!(code(AppErrorKind::NotFound, "errors.notFound"), 1);
        assert_eq!(
            code(AppErrorKind::NotFound, "errors.render.missingInput"),
            2
        );
        assert_eq!(code(AppErrorKind::Internal, "errors.internal"), 1);
    }

    #[test]
    fn the_json_of_an_error_is_the_error_of_the_engine() {
        let failure = CliError::from(error(AppErrorKind::StageLocked, "errors.stageLocked"));
        let value = failure.to_json();
        assert_eq!(value["error"]["kind"], "StageLocked");
        assert_eq!(value["error"]["i18nKey"], "errors.stageLocked");
        assert_eq!(
            CliError::Usage("bad".into()).to_json()["error"]["kind"],
            "Usage"
        );
    }
}
