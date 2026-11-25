//! T020: `AppError` (contracts/tauri-commands.md): serialized shape, redaction of messages and the
//! conversions from the errors of the other crates. Written before the implementation.

use std::io;
use std::path::PathBuf;

use serde_json::json;
use tc_domain::{EpisodeStage, StageAction, StageError, ValidationError};
use tc_engine::{AppError, AppErrorKind};
use tc_providers::{ProviderError, ProviderErrorKind};
use tc_render::probe::ProbeError;
use tc_secrets::SecretStoreError;
use tc_store::{DbError, ImportError, SettingsError, StoreError, WorkspaceError};

#[test]
fn serializes_as_the_contract_says() {
    let error = AppError::new(
        AppErrorKind::BudgetExceeded,
        "budget exceeded",
        "errors.budgetExceeded",
    )
    .with_param("cap", 25_000_000)
    .with_param("provider", "fal");
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "kind": "BudgetExceeded",
            "message": "budget exceeded",
            "i18nKey": "errors.budgetExceeded",
            "params": {"cap": 25_000_000, "provider": "fal"},
        })
    );
    let back: AppError = serde_json::from_value(serde_json::to_value(&error).unwrap()).unwrap();
    assert_eq!(back, error);
}

#[test]
fn every_kind_of_the_contract_exists_under_its_exact_name() {
    let kinds = [
        (AppErrorKind::Validation, "Validation"),
        (AppErrorKind::NotFound, "NotFound"),
        (AppErrorKind::Conflict, "Conflict"),
        (AppErrorKind::StageLocked, "StageLocked"),
        (AppErrorKind::BudgetExceeded, "BudgetExceeded"),
        (AppErrorKind::ProviderNotConnected, "ProviderNotConnected"),
        (AppErrorKind::Provider, "Provider"),
        (AppErrorKind::FfmpegMissing, "FfmpegMissing"),
        (AppErrorKind::Io, "Io"),
        (AppErrorKind::Internal, "Internal"),
    ];
    for (kind, name) in kinds {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
    }
}

#[test]
fn messages_and_string_params_are_redacted_but_numbers_are_kept() {
    tc_providers::redact::register_secret("zz-error-test-secret-777");
    let error = AppError::new(
        AppErrorKind::Internal,
        "boom with Authorization: Bearer abcdef0123456789 and zz-error-test-secret-777",
        "errors.internal",
    )
    .with_param("detail", "again zz-error-test-secret-777")
    .with_param("count", 3);
    assert!(
        !error.message.contains("abcdef0123456789"),
        "{}",
        error.message
    );
    assert!(!error.message.contains("zz-error-test-secret-777"));
    assert!(error.message.contains("[REDACTED]"));
    assert_eq!(error.params["detail"], "again [REDACTED]");
    assert_eq!(error.params["count"], 3);
    let shown = error.to_string();
    assert!(!shown.contains("zz-error-test-secret-777"), "{shown}");
}

#[test]
fn store_errors_map_to_not_found_conflict_io_and_validation() {
    let not_found: AppError = StoreError::NotFound {
        what: "episode x".into(),
    }
    .into();
    assert_eq!(not_found.kind, AppErrorKind::NotFound);
    assert_eq!(not_found.i18n_key, "errors.notFound");
    assert_eq!(not_found.params["what"], "episode x");

    let exists: AppError = StoreError::AlreadyExists {
        path: PathBuf::from("/w/series/a"),
    }
    .into();
    assert_eq!(exists.kind, AppErrorKind::Conflict);
    assert_eq!(exists.i18n_key, "errors.alreadyExists");

    let io_error: AppError = StoreError::Io {
        path: PathBuf::from("/w/x"),
        source: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
    }
    .into();
    assert_eq!(io_error.kind, AppErrorKind::Io);
    assert_eq!(io_error.i18n_key, "errors.io");

    let newer: AppError = StoreError::UnsupportedSchema {
        path: PathBuf::from("/w/episode.json"),
        found: 99,
        supported: 1,
    }
    .into();
    assert_eq!(newer.kind, AppErrorKind::Io);
    assert_eq!(newer.i18n_key, "errors.unsupportedSchema");
    assert_eq!(newer.params["found"], 99);
    assert_eq!(newer.params["supported"], 1);

    let parse: AppError = StoreError::Parse {
        path: PathBuf::from("/w/episode.json"),
        source: serde_json::from_str::<serde_json::Value>("{").unwrap_err(),
    }
    .into();
    assert_eq!(parse.i18n_key, "errors.documentInvalid");

    let invalid_path: AppError = StoreError::InvalidPath {
        path: "../x".into(),
        reason: "escapes".into(),
    }
    .into();
    assert_eq!(invalid_path.kind, AppErrorKind::Validation);
    assert_eq!(invalid_path.i18n_key, "errors.invalidPath");
}

#[test]
fn provider_errors_keep_their_meaning_in_the_i18n_key() {
    let table = [
        (ProviderErrorKind::InvalidKey, "errors.provider.invalidKey"),
        (ProviderErrorKind::NoCredit, "errors.provider.noCredit"),
        (
            ProviderErrorKind::RateLimited {
                retry_after_s: Some(7),
            },
            "errors.provider.rateLimited",
        ),
        (ProviderErrorKind::Transient, "errors.provider.transient"),
        (ProviderErrorKind::Ambiguous, "errors.provider.ambiguous"),
        (
            ProviderErrorKind::ContentRejected,
            "errors.provider.contentRejected",
        ),
        (
            ProviderErrorKind::InvalidRequest,
            "errors.provider.invalidRequest",
        ),
        (
            ProviderErrorKind::ModelUnavailable,
            "errors.provider.modelUnavailable",
        ),
        (ProviderErrorKind::Download, "errors.provider.download"),
        (ProviderErrorKind::Unknown, "errors.provider.unknown"),
    ];
    for (kind, key) in table {
        let error: AppError = ProviderError::new(kind, "it failed")
            .with_status(402)
            .into();
        assert_eq!(error.kind, AppErrorKind::Provider);
        assert_eq!(error.i18n_key, key);
        assert_eq!(error.params["httpStatus"], 402);
    }
    let limited: AppError = ProviderError::new(
        ProviderErrorKind::RateLimited {
            retry_after_s: Some(7),
        },
        "slow down",
    )
    .into();
    assert_eq!(limited.params["retryAfterS"], 7);
}

#[test]
fn a_provider_error_built_by_hand_is_still_redacted() {
    tc_providers::redact::register_secret("zz-provider-error-secret-555");
    // The fields are public: the conversion must not trust the message.
    let raw = ProviderError {
        kind: ProviderErrorKind::Unknown,
        http_status: None,
        message: "echoed zz-provider-error-secret-555".into(),
        provider_code: None,
    };
    let error: AppError = raw.into();
    assert!(!error.message.contains("zz-provider-error-secret-555"));
}

#[test]
fn secret_store_errors_never_carry_a_secret_and_map_to_io_or_internal() {
    let unavailable: AppError = SecretStoreError::Unavailable("no D-Bus session".into()).into();
    assert_eq!(unavailable.kind, AppErrorKind::Io);
    assert_eq!(unavailable.i18n_key, "errors.keychainUnavailable");
    let backend: AppError = SecretStoreError::Backend("corrupted".into()).into();
    assert_eq!(backend.kind, AppErrorKind::Internal);
    assert_eq!(backend.i18n_key, "errors.secretStore");
}

#[test]
fn validation_errors_list_every_violation() {
    let violations = vec![
        ValidationError::new("title", "title.empty"),
        ValidationError::new("cast", "cast.tooFew").with_param("min", 1),
    ];
    let error: AppError = violations.into();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.validation");
    assert_eq!(error.params["count"], 2);
    assert_eq!(
        error.params["violations"],
        json!([
            {"path": "title", "code": "title.empty"},
            {"path": "cast", "code": "cast.tooFew", "params": {"min": "1"}},
        ])
    );
    assert!(error.message.contains("title.empty"));
    assert!(error.message.contains("cast.tooFew"));

    let single: AppError = ValidationError::new("name", "name.tooLong").into();
    assert_eq!(single.kind, AppErrorKind::Validation);
    assert_eq!(single.params["count"], 1);
}

#[test]
fn a_refused_stage_change_is_stage_locked() {
    let error: AppError = StageError::InvalidTransition {
        from: EpisodeStage::Idea,
        action: StageAction::ValidateScript,
    }
    .into();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert_eq!(error.i18n_key, "errors.stageLocked");
    assert_eq!(error.params["from"], "Idea");
    assert_eq!(error.params["action"], "ValidateScript");
}

#[test]
fn probe_errors_distinguish_a_missing_ffmpeg_from_a_bad_media_file() {
    let missing: AppError = ProbeError::NotFound {
        program: "ffmpeg",
        location: "PATH".into(),
    }
    .into();
    assert_eq!(missing.kind, AppErrorKind::FfmpegMissing);
    assert_eq!(missing.i18n_key, "errors.ffmpegMissing");
    assert_eq!(missing.params["program"], "ffmpeg");

    let old: AppError = ProbeError::TooOld {
        found: "5.1".into(),
    }
    .into();
    assert_eq!(old.kind, AppErrorKind::FfmpegMissing);
    assert_eq!(old.i18n_key, "errors.ffmpegTooOld");

    let no_libass: AppError = ProbeError::NoLibass.into();
    assert_eq!(no_libass.kind, AppErrorKind::FfmpegMissing);
    assert_eq!(no_libass.i18n_key, "errors.ffmpegNoLibass");

    let bad_file: AppError = ProbeError::Exec {
        program: "ffprobe".into(),
        message: "not a media file".into(),
    }
    .into();
    assert_eq!(bad_file.kind, AppErrorKind::Io);
    assert_eq!(bad_file.i18n_key, "errors.mediaProbeFailed");
}

#[test]
fn database_workspace_settings_and_import_errors_are_mapped() {
    let db: AppError = DbError::UnsupportedSchema {
        found: 9,
        supported: 1,
    }
    .into();
    assert_eq!(db.kind, AppErrorKind::Io);
    assert_eq!(db.i18n_key, "errors.unsupportedSchema");

    // `DbError::Sqlite` wraps a rusqlite error, which this crate cannot name: get a real one by
    // opening a database in a folder that does not exist.
    let sqlite_error = tc_store::Db::open(std::path::Path::new("/definitely/not/here/toon.db"))
        .expect_err("the folder does not exist");
    let sqlite: AppError = sqlite_error.into();
    assert_eq!(sqlite.kind, AppErrorKind::Io);
    assert_eq!(sqlite.i18n_key, "errors.database");

    let locked: AppError = WorkspaceError::Locked {
        pid: 1234,
        lock: PathBuf::from("/w/workspace.lock"),
    }
    .into();
    assert_eq!(locked.kind, AppErrorKind::Conflict);
    assert_eq!(locked.i18n_key, "errors.workspaceLocked");
    assert_eq!(locked.params["pid"], 1234);

    let invalid_settings: AppError =
        SettingsError::Invalid(vec![ValidationError::new("defaultBudgetCap", "negative")]).into();
    assert_eq!(invalid_settings.kind, AppErrorKind::Validation);

    let too_big: AppError = ImportError::TooLarge { bytes: 10, max: 5 }.into();
    assert_eq!(too_big.kind, AppErrorKind::Validation);
    assert_eq!(too_big.i18n_key, "errors.fileTooLarge");
    assert_eq!(too_big.params["max"], 5);

    let io_error: AppError = io::Error::new(io::ErrorKind::NotFound, "gone").into();
    assert_eq!(io_error.kind, AppErrorKind::Io);
}
