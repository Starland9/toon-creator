//! The state of the desktop shell: the engine, the media server and what the UI needs to know
//! when they could not be started.
//!
//! On startup the shell finds the workspace (the settings file of the default location says
//! where it is), opens the [`Engine`] on it, and starts the media server. **If that fails (for
//! example because another instance holds the workspace) the window still opens**: the error is
//! kept in the [`Shell`] and shown by `doctor` / `startup_error`, and every command that needs the
//! engine answers with it instead of panicking.
//!
//! Commands receive `State<'_, Shell>` and call [`Shell::app`] or [`Shell::engine`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use tauri::{Manager, Runtime};
use tc_catalog::Catalog;
use tc_engine::pipeline::register_pipeline_handlers;
use tc_engine::{
    AppError, CATALOG_OVERRIDE_FILE, Engine, EngineConfig, EventSink, register_edit_handlers,
};
use tc_providers::voix::VoixConfig;
use tc_providers::{default_registry_for, register_voix};
use tc_secrets::SecretStore;
use tc_store::settings::{SETTINGS_FILE, load_settings};
use tc_store::workspace::workspace_dir_from_settings;

use crate::error::CommandError;
use crate::media_server::{self, MediaServerHandle};

/// Folder of the bundled fonts, inside the resource folder of the application (`bundle.resources`
/// of `tauri.conf.json`) and inside `resources/` of this crate.
const FONTS_DIR_NAME: &str = "fonts";

/// What runs once the application has started.
#[derive(Debug)]
pub struct AppState {
    /// The engine, opened on the workspace.
    pub engine: Arc<Engine>,
    /// The local server of the images, sounds and videos of the workspace.
    pub media: MediaServerHandle,
}

/// What [`Shell::start`] needs.
pub struct ShellConfig {
    /// The workspace folder that holds the settings which say where the workspace is
    /// (`~/ToonCreator`), or why it is unknown (no home folder).
    pub default_workspace_dir: Result<PathBuf, AppError>,
    /// Where the bundled fonts are (see [`fonts_dir`]).
    pub fonts_dir: PathBuf,
    /// Where the API keys live.
    pub secret_store: Arc<dyn SecretStore>,
    /// Receives the events of the engine.
    pub event_sink: Arc<dyn EventSink>,
}

/// The state managed by Tauri, always present: the running application, or why there is none.
pub struct Shell {
    running: Mutex<Option<Arc<AppState>>>,
    startup_error: Option<AppError>,
    workspace_dir: PathBuf,
    fonts_dir: PathBuf,
    secret_store: Arc<dyn SecretStore>,
}

impl Shell {
    /// Opens the engine and starts the media server. Never fails: a failure is kept and shown by
    /// [`startup_error`](Self::startup_error).
    pub async fn start(config: ShellConfig) -> Self {
        let ShellConfig {
            default_workspace_dir,
            fonts_dir,
            secret_store,
            event_sink,
        } = config;

        let workspace_dir = match default_workspace_dir {
            Ok(default_dir) => resolve_workspace_dir(&default_dir),
            Err(error) => {
                return Self::failed(error, PathBuf::new(), fonts_dir, secret_store);
            }
        };
        match open(&workspace_dir, secret_store.clone(), event_sink).await {
            Ok(app) => {
                // The subtitles and the cover use the bundled fonts (Luckiest Guy, Montserrat).
                app.engine.set_fonts_dir(fonts_dir.clone());
                tracing::info!(
                    workspace = %workspace_dir.display(),
                    media = %app.media.base_url,
                    "toon creator started"
                );
                let startup_error = start_background(&app.engine).await.err();
                if let Some(error) = &startup_error {
                    tracing::error!(%error, "the background services did not start");
                }
                Self {
                    running: Mutex::new(Some(Arc::new(app))),
                    startup_error,
                    workspace_dir,
                    fonts_dir,
                    secret_store,
                }
            }
            Err(error) => {
                tracing::error!(%error, workspace = %workspace_dir.display(), "toon creator could not start");
                Self::failed(error, workspace_dir, fonts_dir, secret_store)
            }
        }
    }

    fn failed(
        error: AppError,
        workspace_dir: PathBuf,
        fonts_dir: PathBuf,
        secret_store: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            running: Mutex::new(None),
            startup_error: Some(error),
            workspace_dir,
            fonts_dir,
            secret_store,
        }
    }

    /// The running application.
    ///
    /// # Errors
    ///
    /// The startup error when the engine could not be opened (the same error every time), or an
    /// `Internal` error once [`close`](Self::close) was called.
    pub fn app(&self) -> Result<Arc<AppState>, CommandError> {
        let running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        match (&*running, &self.startup_error) {
            (Some(app), _) => Ok(app.clone()),
            (None, Some(error)) => Err(error.into()),
            (None, None) => Err(AppError::internal("the application is shutting down").into()),
        }
    }

    /// The engine (see [`app`](Self::app) for the errors).
    pub fn engine(&self) -> Result<Arc<Engine>, CommandError> {
        self.app().map(|app| app.engine.clone())
    }

    /// Why the application could not start fully, if it could not. `Some` while the engine is
    /// running only when a background service failed to start.
    #[must_use]
    pub fn startup_error(&self) -> Option<&AppError> {
        self.startup_error.as_ref()
    }

    /// The workspace folder the shell tried to open (empty when even that is unknown).
    #[must_use]
    pub fn workspace_dir(&self) -> &Path {
        &self.workspace_dir
    }

    /// The folder of the bundled fonts (Luckiest Guy, Montserrat), for subtitles and covers.
    #[must_use]
    pub fn fonts_dir(&self) -> &Path {
        &self.fonts_dir
    }

    /// The secret store, usable even when the engine did not start (`doctor`).
    #[must_use]
    pub fn secret_store(&self) -> &Arc<dyn SecretStore> {
        &self.secret_store
    }

    /// Stops the application: the background services, the media server, and the engine, which
    /// releases the workspace (so that the next launch does not find a stale lock). Called when
    /// the application exits. Commands still running keep the engine alive until they finish.
    pub async fn close(&self) {
        let app = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(app) = app {
            stop_background(&app.engine).await;
        }
    }
}

async fn open(
    workspace_dir: &Path,
    secret_store: Arc<dyn SecretStore>,
    event_sink: Arc<dyn EventSink>,
) -> Result<AppState, AppError> {
    // fal checks a key with the pricing of a model of the catalog (the default image model), so
    // that no model name is written in the code (constitution I). The engine loads the same
    // catalog (and reports its warnings); a missing override file is normal.
    let (catalog, _) = Catalog::load_embedded(Some(&workspace_dir.join(CATALOG_OVERRIDE_FILE)));
    let mut registry = default_registry_for(&catalog);
    // The local voice service, which needs no key: at the address of the environment, else the
    // default one. The engine puts the address of the settings (`providers.voix.baseUrl`) on top
    // when it opens, and again when the user changes it.
    register_voix(&mut registry, VoixConfig::from_env());
    let engine = Engine::open(EngineConfig {
        workspace_dir: workspace_dir.to_owned(),
        secret_store,
        registry,
        event_sink,
        catalog_override: None,
    })
    .await?;
    let media = media_server::start(engine.workspace_root())
        .await
        .map_err(|error| AppError::io(workspace_dir, &error))?;
    Ok(AppState { engine, media })
}

/// The workspace folder designated by the settings of the default location
/// (`<default>/settings.json`, key `workspaceDir`), or `default_dir` itself when there is no
/// such file. A settings file that cannot be read also gives `default_dir`: opening the engine
/// there fails with the precise error, which the UI shows.
#[must_use]
pub fn resolve_workspace_dir(default_dir: &Path) -> PathBuf {
    let settings_path = default_dir.join(SETTINGS_FILE);
    // A missing file would load as the default settings, which designate `~/ToonCreator`: only
    // right when that is `default_dir`, so the file is looked for first.
    if !settings_path.exists() {
        return default_dir.to_owned();
    }
    let settings = match load_settings(&settings_path) {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "the settings of the default workspace cannot be read");
            return default_dir.to_owned();
        }
    };
    workspace_dir_from_settings(&settings).unwrap_or_else(|error| {
        tracing::warn!(%error, "the workspace folder of the settings cannot be resolved");
        default_dir.to_owned()
    })
}

/// Starts what runs in the background once the engine is open: the job runner, which first
/// recovers the jobs the last run left behind (polling resumes for those already at a provider,
/// a job that was being sent becomes `needs_attention`) and then runs the queued ones.
///
/// The completion handlers of the jobs (`Engine::register_job_handler`) and the hooks that chain
/// the steps (FR-014) are registered here, before `start_jobs`, by the tasks that add them: the
/// pipeline's (the script of an episode, then the storyboard that follows its validation) comes
/// from [`register_pipeline_handlers`].
///
/// # Errors
///
/// A service that could not start; the application keeps running and `doctor` shows the error.
pub async fn start_background(engine: &Arc<Engine>) -> Result<(), AppError> {
    register_pipeline_handlers(engine);
    // The music and sound effects generated for an episode land in it when their job completes.
    register_edit_handlers(engine);
    engine.start_jobs().await.map(|_| ())
}

/// Stops what [`start_background`] started, before the engine is released.
pub async fn stop_background(engine: &Arc<Engine>) {
    engine.stop_jobs().await;
}

/// The folder of the bundled fonts for this run: the resource folder of the application when it
/// has them, otherwise (debug builds) the `resources/fonts` folder of this crate.
pub fn fonts_dir<R: Runtime>(app: &impl Manager<R>) -> PathBuf {
    let resource_dir = app.path().resource_dir().ok();
    let dev_dir = cfg!(debug_assertions).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(FONTS_DIR_NAME)
    });
    resolve_fonts_dir(resource_dir.as_deref(), dev_dir.as_deref())
}

/// The first existing folder among `<resource_dir>/fonts` and `dev_dir`; the bundled one when
/// neither exists (the engine then reports the missing fonts where it needs them).
#[must_use]
pub fn resolve_fonts_dir(resource_dir: Option<&Path>, dev_dir: Option<&Path>) -> PathBuf {
    let bundled = resource_dir.map(|dir| dir.join(FONTS_DIR_NAME));
    let candidates = [bundled.as_deref(), dev_dir];
    candidates
        .into_iter()
        .flatten()
        .find(|dir| dir.is_dir())
        .or(bundled.as_deref())
        .or(dev_dir)
        .map_or_else(|| PathBuf::from(FONTS_DIR_NAME), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;
    use tc_engine::{AppErrorKind, NullSink, RecordingSink};
    use tc_secrets::MemoryStore;

    use super::*;

    fn config(default_dir: &Path) -> ShellConfig {
        ShellConfig {
            default_workspace_dir: Ok(default_dir.to_owned()),
            fonts_dir: PathBuf::from("fonts"),
            secret_store: Arc::new(MemoryStore::new()),
            event_sink: Arc::new(NullSink),
        }
    }

    // -------------------------------------------------------------------------- workspace folder

    #[test]
    fn without_settings_the_workspace_is_the_default_folder() {
        let default_dir = tempfile::tempdir().expect("temp dir");

        assert_eq!(
            resolve_workspace_dir(default_dir.path()),
            default_dir.path()
        );
    }

    #[test]
    fn the_settings_of_the_default_folder_designate_the_workspace() {
        let default_dir = tempfile::tempdir().expect("temp dir");
        let elsewhere = tempfile::tempdir().expect("temp dir");
        let settings = json!({ "workspaceDir": elsewhere.path().to_str().expect("utf-8") });
        fs::write(default_dir.path().join(SETTINGS_FILE), settings.to_string()).expect("write");

        assert_eq!(resolve_workspace_dir(default_dir.path()), elsewhere.path());
    }

    #[test]
    fn unreadable_settings_fall_back_to_the_default_folder() {
        let default_dir = tempfile::tempdir().expect("temp dir");
        fs::write(default_dir.path().join(SETTINGS_FILE), "{ not json").expect("write");

        assert_eq!(
            resolve_workspace_dir(default_dir.path()),
            default_dir.path()
        );
    }

    // ----------------------------------------------------------------------------------- startup

    #[tokio::test]
    async fn the_local_voice_service_is_registered_at_the_address_of_the_settings() {
        use tc_domain::{ConnectionStatus, ProviderId};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let service = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/etat"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"service": "voix"})))
            .mount(&service)
            .await;
        let workspace = tempfile::tempdir().expect("temp dir");
        // `workspaceDir` points at the folder itself: without it the settings would designate
        // the real `~/ToonCreator` of whoever runs the tests.
        let settings = json!({
            "workspaceDir": workspace.path().to_str().expect("utf-8"),
            "providers": { "voix": { "baseUrl": service.uri() } },
        });
        fs::write(workspace.path().join(SETTINGS_FILE), settings.to_string()).expect("write");
        let voix = ProviderId::new("voix").expect("provider id");

        let shell = Shell::start(config(workspace.path())).await;

        let engine = shell.engine().expect("the engine started");
        assert!(engine.registry().get(&voix).is_some(), "registered");
        assert!(engine.registry().voice_library(&voix).is_some());
        let info = engine.verify(&voix).await.expect("a check");
        assert_eq!(info.status, ConnectionStatus::Connected);
        assert_eq!(info.base_url.as_deref(), Some(service.uri().as_str()));
        assert_eq!(
            service.received_requests().await.expect("requests").len(),
            1,
            "the check went to the address of the settings"
        );
        shell.close().await;
    }

    #[tokio::test]
    async fn starts_the_engine_and_the_media_server_on_the_workspace() {
        let workspace = tempfile::tempdir().expect("temp dir");
        fs::write(workspace.path().join("hello.txt"), "hello").expect("write");

        let shell = Shell::start(config(workspace.path())).await;

        assert!(
            shell.startup_error().is_none(),
            "{:?}",
            shell.startup_error()
        );
        let app = shell.app().expect("running");
        assert_eq!(
            app.engine.workspace_root().canonicalize().unwrap(),
            workspace.path().canonicalize().unwrap()
        );
        assert_eq!(shell.workspace_dir(), workspace.path());
        let url = format!("{}hello.txt", app.media.base_url);
        let body = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .expect("media request")
            .text()
            .await
            .unwrap();
        assert_eq!(body, "hello");
        shell.close().await;
    }

    #[tokio::test]
    async fn the_engine_reports_to_the_event_sink_it_was_given() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let sink = Arc::new(RecordingSink::new());
        let mut config = config(workspace.path());
        config.event_sink = sink.clone();

        let shell = Shell::start(config).await;

        let app = shell.app().expect("running");
        app.engine.emit(tc_engine::EngineEvent::EpisodeUpdated {
            series_id: tc_domain::SeriesId::new(),
            episode_id: tc_domain::EpisodeId::new(),
        });
        assert_eq!(sink.events().len(), 1);
        shell.close().await;
    }

    #[tokio::test]
    async fn a_locked_workspace_still_gives_a_shell_that_explains_why() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let first = Shell::start(config(workspace.path())).await;
        assert!(first.startup_error().is_none());

        let second = Shell::start(config(workspace.path())).await;

        let error = second.startup_error().expect("startup error");
        assert_eq!(error.kind, AppErrorKind::Conflict);
        assert_eq!(error.i18n_key, "errors.workspaceLocked");
        assert_eq!(second.workspace_dir(), workspace.path());
        for refused in [second.app().err(), second.engine().err()] {
            let refused = refused.expect("commands are refused");
            assert_eq!(refused, CommandError::from(error));
        }
        // The first instance is not disturbed.
        assert!(first.app().is_ok());
        first.close().await;
    }

    #[tokio::test]
    async fn an_unknown_home_folder_is_a_startup_error() {
        let mut config = config(Path::new("unused"));
        config.default_workspace_dir = Err(AppError::new(
            AppErrorKind::Io,
            "cannot determine the home directory",
            "errors.noHomeDir",
        ));

        let shell = Shell::start(config).await;

        assert_eq!(
            shell.startup_error().expect("error").i18n_key,
            "errors.noHomeDir"
        );
        assert!(shell.app().is_err());
    }

    #[tokio::test]
    async fn closing_releases_the_workspace_for_the_next_launch() {
        let workspace = tempfile::tempdir().expect("temp dir");
        let first = Shell::start(config(workspace.path())).await;
        assert!(first.app().is_ok());

        first.close().await;

        let refused = first.app().expect_err("closed");
        assert_eq!(refused.i18n_key, "errors.internal");
        let next = Shell::start(config(workspace.path())).await;
        assert!(next.startup_error().is_none(), "{:?}", next.startup_error());
        next.close().await;
    }

    // --------------------------------------------------------------------------------------- fonts

    #[test]
    fn the_bundled_fonts_win_when_they_exist() {
        let resources = tempfile::tempdir().expect("temp dir");
        let dev = tempfile::tempdir().expect("temp dir");
        fs::create_dir(resources.path().join("fonts")).expect("fonts");

        let dir = resolve_fonts_dir(Some(resources.path()), Some(dev.path()));

        assert_eq!(dir, resources.path().join("fonts"));
    }

    #[test]
    fn the_crate_fonts_are_the_fallback_in_development() {
        let resources = tempfile::tempdir().expect("temp dir");
        let dev = tempfile::tempdir().expect("temp dir");

        let dir = resolve_fonts_dir(Some(resources.path()), Some(dev.path()));

        assert_eq!(dir, dev.path());
    }

    #[test]
    fn without_any_fonts_folder_the_bundled_one_is_named() {
        let resources = tempfile::tempdir().expect("temp dir");

        assert_eq!(
            resolve_fonts_dir(Some(resources.path()), None),
            resources.path().join("fonts")
        );
        assert_eq!(
            resolve_fonts_dir(None, Some(Path::new("/nowhere/fonts"))),
            Path::new("/nowhere/fonts")
        );
    }

    #[test]
    fn the_shipped_fonts_come_with_their_licences() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/fonts");

        for file in [
            "LuckiestGuy-Regular.ttf",
            "LuckiestGuy-LICENSE.txt",
            "Montserrat-VariableFont_wght.ttf",
            "Montserrat-OFL.txt",
        ] {
            let path = dir.join(file);
            assert!(
                fs::metadata(&path).is_ok_and(|meta| meta.len() > 1000),
                "{} is missing",
                path.display()
            );
        }
        let apache = fs::read_to_string(dir.join("LuckiestGuy-LICENSE.txt")).expect("licence");
        assert!(apache.contains("Apache License"));
        let ofl = fs::read_to_string(dir.join("Montserrat-OFL.txt")).expect("licence");
        assert!(ofl.contains("SIL Open Font License"));
    }
}
