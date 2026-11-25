//! System commands: version, `doctor`, the media server address and the startup error.

use std::time::Duration;

use serde::Serialize;
use specta::Type;
use tauri::State;
use tc_engine::{AppError, AppErrorKind, Engine};
use tc_secrets::SecretStore;

use crate::error::CommandError;
use crate::state::Shell;

/// Account name used to check that the keychain answers. Not a provider id of the catalog: the
/// probe only reads, so nothing is ever stored under it.
const KEYCHAIN_PROBE_ACCOUNT: &str = "doctor-probe";
/// How long the keychain may take to answer (a locked keychain can wait for the user).
const KEYCHAIN_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Result of `doctor`: what works on this machine, and what to fix.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    /// ffmpeg and ffprobe, needed to render.
    pub ffmpeg: FfmpegReport,
    /// The system keychain, where the API keys are kept.
    pub keychain: KeychainReport,
    /// The workspace folder (empty when it could not even be determined).
    pub workspace_path: String,
    /// How many entries of the model catalog were ignored.
    pub catalog_warnings: u32,
    /// Why the application did not start fully, if it did not.
    pub startup_error: Option<CommandError>,
}

/// ffmpeg as found at startup.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegReport {
    /// ffmpeg and ffprobe were found and are recent enough.
    pub found: bool,
    /// The version of ffmpeg, when found.
    pub version: Option<String>,
    /// ffmpeg can burn subtitles in (libass); without it a render has no subtitles.
    pub has_libass: bool,
    /// Where the `ffmpeg` binary is, when found.
    pub path: Option<String>,
    /// Why it is not usable.
    pub error: Option<CommandError>,
}

/// The system keychain.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeychainReport {
    /// The keychain answered.
    pub available: bool,
    /// Why it did not.
    pub error: Option<CommandError>,
}

/// Version of the application, shown in the settings screen.
#[tauri::command]
#[specta::specta]
pub fn app_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// What works on this machine: ffmpeg, the keychain, the workspace, the catalog. Works even when
/// the engine could not start (then `startupError` says why).
#[tauri::command]
#[specta::specta]
pub async fn doctor(shell: State<'_, Shell>) -> Result<DoctorReport, CommandError> {
    Ok(doctor_report(&shell).await)
}

/// Prefix of the URLs of the workspace files: `http://127.0.0.1:<port>/<token>/`. Append a path
/// relative to the workspace (research.md R8).
#[tauri::command]
#[specta::specta]
pub fn media_base_url(shell: State<'_, Shell>) -> Result<String, CommandError> {
    media_url(&shell)
}

/// Why the application could not start (the workspace is in use, the home folder is unknown…),
/// or `null` when it started. The UI shows it instead of its normal screens.
#[tauri::command]
#[specta::specta]
pub fn startup_error(shell: State<'_, Shell>) -> Option<CommandError> {
    startup_failure(&shell)
}

/// The logic of [`doctor`].
pub async fn doctor_report(shell: &Shell) -> DoctorReport {
    let (ffmpeg, catalog_warnings) = match shell.engine() {
        Ok(engine) => (
            ffmpeg_report(&engine),
            u32::try_from(engine.catalog_warnings().len()).unwrap_or(u32::MAX),
        ),
        // Without the engine nothing is known about ffmpeg; `startup_error` says why.
        Err(_) => (FfmpegReport::unknown(), 0),
    };
    DoctorReport {
        ffmpeg,
        keychain: probe_keychain(shell.secret_store().as_ref(), KEYCHAIN_PROBE_TIMEOUT).await,
        workspace_path: shell.workspace_dir().to_string_lossy().into_owned(),
        catalog_warnings,
        startup_error: startup_failure(shell),
    }
}

impl FfmpegReport {
    fn unknown() -> Self {
        Self {
            found: false,
            version: None,
            has_libass: false,
            path: None,
            error: None,
        }
    }
}

fn ffmpeg_report(engine: &Engine) -> FfmpegReport {
    match engine.ffmpeg() {
        Some(tools) => FfmpegReport {
            found: true,
            version: Some(tools.version),
            has_libass: tools.has_libass,
            path: Some(tools.ffmpeg.to_string_lossy().into_owned()),
            error: None,
        },
        None => FfmpegReport {
            error: engine.ffmpeg_error().map(CommandError::from),
            ..FfmpegReport::unknown()
        },
    }
}

/// Reads the keychain through `store` to see whether it answers within `timeout`.
pub async fn probe_keychain(store: &dyn SecretStore, timeout: Duration) -> KeychainReport {
    let error = match tokio::time::timeout(timeout, store.get(KEYCHAIN_PROBE_ACCOUNT)).await {
        Ok(Ok(_)) => None,
        Ok(Err(error)) => Some(AppError::from(error)),
        Err(_) => Some(AppError::new(
            AppErrorKind::Io,
            format!("the system keychain did not answer within {timeout:?}"),
            "errors.keychainUnavailable",
        )),
    };
    KeychainReport {
        available: error.is_none(),
        error: error.map(CommandError::from),
    }
}

/// The logic of [`media_base_url`].
pub fn media_url(shell: &Shell) -> Result<String, CommandError> {
    Ok(shell.app()?.media.base_url.clone())
}

/// The logic of [`startup_error`].
#[must_use]
pub fn startup_failure(shell: &Shell) -> Option<CommandError> {
    shell.startup_error().map(CommandError::from)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use async_trait::async_trait;
    use secrecy::SecretString;
    use tc_engine::NullSink;
    use tc_secrets::{MemoryStore, SecretStoreError};
    use tc_testkit::media::ffmpeg_available;

    use super::*;
    use crate::error::ErrorKind;
    use crate::state::ShellConfig;

    /// A keychain that cannot be used (no Secret Service session).
    struct BrokenKeychain;

    #[async_trait]
    impl SecretStore for BrokenKeychain {
        async fn get(&self, _provider: &str) -> Result<Option<SecretString>, SecretStoreError> {
            Err(SecretStoreError::Unavailable("no D-Bus session".to_owned()))
        }
        async fn set(&self, _provider: &str, _key: SecretString) -> Result<(), SecretStoreError> {
            Err(SecretStoreError::Unavailable("no D-Bus session".to_owned()))
        }
        async fn delete(&self, _provider: &str) -> Result<(), SecretStoreError> {
            Err(SecretStoreError::Unavailable("no D-Bus session".to_owned()))
        }
    }

    /// A keychain waiting for the user to unlock it, forever.
    struct LockedKeychain;

    #[async_trait]
    impl SecretStore for LockedKeychain {
        async fn get(&self, _provider: &str) -> Result<Option<SecretString>, SecretStoreError> {
            std::future::pending().await
        }
        async fn set(&self, _provider: &str, _key: SecretString) -> Result<(), SecretStoreError> {
            std::future::pending().await
        }
        async fn delete(&self, _provider: &str) -> Result<(), SecretStoreError> {
            std::future::pending().await
        }
    }

    async fn shell_with(workspace: &Path, store: Arc<dyn SecretStore>) -> Shell {
        Shell::start(ShellConfig {
            default_workspace_dir: Ok(workspace.to_owned()),
            fonts_dir: workspace.join("fonts"),
            secret_store: store,
            event_sink: Arc::new(NullSink),
        })
        .await
    }

    async fn shell(workspace: &Path) -> Shell {
        shell_with(workspace, Arc::new(MemoryStore::new())).await
    }

    #[test]
    fn app_version_matches_package_version() {
        assert_eq!(app_version(), env!("CARGO_PKG_VERSION"));
    }

    // ----------------------------------------------------------------------------------- doctor

    #[tokio::test]
    async fn doctor_describes_ffmpeg_as_the_engine_found_it() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let shell = shell(workspace.path()).await;

        let report = doctor_report(&shell).await;

        assert_eq!(report.ffmpeg.found, ffmpeg_available());
        if report.ffmpeg.found {
            let tools = shell.engine().expect("engine").ffmpeg().expect("tools");
            assert_eq!(
                report.ffmpeg.version.as_deref(),
                Some(tools.version.as_str())
            );
            assert_eq!(report.ffmpeg.has_libass, tools.has_libass);
            assert_eq!(
                report.ffmpeg.path.as_deref(),
                Some(tools.ffmpeg.to_string_lossy().as_ref())
            );
            assert!(report.ffmpeg.error.is_none());
        } else {
            assert!(report.ffmpeg.version.is_none());
            assert!(!report.ffmpeg.has_libass);
            let error = report.ffmpeg.error.expect("why ffmpeg is missing");
            assert_eq!(error.kind, ErrorKind::FfmpegMissing);
        }
        shell.close().await;
    }

    #[tokio::test]
    async fn doctor_reports_the_workspace_and_a_clean_catalog() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let shell = shell(workspace.path()).await;

        let report = doctor_report(&shell).await;

        assert_eq!(Path::new(&report.workspace_path), workspace.path());
        assert_eq!(report.catalog_warnings, 0);
        assert!(report.startup_error.is_none());
        shell.close().await;
    }

    #[tokio::test]
    async fn doctor_counts_the_ignored_catalog_entries() {
        let workspace = tempfile::tempdir().expect("temp dir");
        fs::write(workspace.path().join("catalog.override.json"), "{ not json").expect("write");
        let shell = shell(workspace.path()).await;

        let report = doctor_report(&shell).await;

        assert!(report.catalog_warnings >= 1, "{}", report.catalog_warnings);
        shell.close().await;
    }

    #[tokio::test]
    async fn doctor_finds_the_keychain_available() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let shell = shell(workspace.path()).await;

        let report = doctor_report(&shell).await;

        assert!(report.keychain.available);
        assert!(report.keychain.error.is_none());
        shell.close().await;
    }

    #[tokio::test]
    async fn doctor_says_when_the_keychain_is_unavailable() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let shell = shell_with(workspace.path(), Arc::new(BrokenKeychain)).await;

        let report = doctor_report(&shell).await;

        assert!(!report.keychain.available);
        let error = report.keychain.error.expect("why");
        assert_eq!(error.i18n_key, "errors.keychainUnavailable");
        assert!(
            error.message.contains("no D-Bus session"),
            "{}",
            error.message
        );
        shell.close().await;
    }

    #[tokio::test]
    async fn a_keychain_that_never_answers_is_unavailable() {
        let report = probe_keychain(&LockedKeychain, Duration::from_millis(50)).await;

        assert!(!report.available);
        let error = report.error.expect("why");
        assert_eq!(error.i18n_key, "errors.keychainUnavailable");
        assert_eq!(error.kind, ErrorKind::Io);
    }

    #[tokio::test]
    async fn the_probe_never_writes_to_the_keychain() {
        let store = MemoryStore::new();

        let report = probe_keychain(&store, Duration::from_secs(1)).await;

        assert!(report.available);
        assert!(format!("{store:?}").contains("[]"), "{store:?}");
    }

    #[tokio::test]
    async fn doctor_works_when_the_workspace_is_locked() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let first = shell(workspace.path()).await;
        let second = shell(workspace.path()).await;

        let report = doctor_report(&second).await;

        let error = report.startup_error.expect("startup error");
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert_eq!(error.i18n_key, "errors.workspaceLocked");
        assert!(!report.ffmpeg.found);
        assert!(
            report.keychain.available,
            "the keychain does not need the engine"
        );
        assert_eq!(Path::new(&report.workspace_path), workspace.path());
        assert_eq!(report.catalog_warnings, 0);
        first.close().await;
    }

    #[tokio::test]
    async fn the_report_serializes_with_the_names_the_ui_reads() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let shell = shell(workspace.path()).await;

        let json = serde_json::to_value(doctor_report(&shell).await).expect("json");

        let mut top: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        top.sort_unstable();
        assert_eq!(
            top,
            [
                "catalogWarnings",
                "ffmpeg",
                "keychain",
                "startupError",
                "workspacePath"
            ]
        );
        let mut ffmpeg: Vec<&str> = json["ffmpeg"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        ffmpeg.sort_unstable();
        assert_eq!(ffmpeg, ["error", "found", "hasLibass", "path", "version"]);
        let mut keychain: Vec<&str> = json["keychain"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keychain.sort_unstable();
        assert_eq!(keychain, ["available", "error"]);
        shell.close().await;
    }

    // ------------------------------------------------------------------- media_base_url, startup

    #[tokio::test]
    async fn media_base_url_is_the_url_of_the_running_server() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let shell = shell(workspace.path()).await;

        let url = media_url(&shell).expect("url");

        assert_eq!(url, shell.app().expect("running").media.base_url);
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        assert!(url.ends_with('/'), "{url}");
        assert!(startup_failure(&shell).is_none());
        shell.close().await;
    }

    #[tokio::test]
    async fn media_base_url_and_startup_error_explain_a_failed_start() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let first = shell(workspace.path()).await;
        let second = shell(workspace.path()).await;

        let refused = media_url(&second).expect_err("no server");
        let failure = startup_failure(&second).expect("startup error");

        assert_eq!(refused, failure);
        assert_eq!(failure.kind, ErrorKind::Conflict);
        assert_eq!(
            AppErrorKind::Conflict,
            second.startup_error().expect("error").kind
        );
        first.close().await;
    }
}
