//! The `Engine`: everything a pipeline operation needs, opened once.
//!
//! [`Engine::open`] opens the workspace (taking its single-instance lock), reads the settings,
//! opens `toon.db`, loads the model catalog (embedded + the workspace override, keeping the
//! warnings) and looks for ffmpeg (optional: without it, everything but rendering still works and
//! `doctor` shows why).
//!
//! # Writing `episode.json`
//!
//! Every write of an episode goes through [`Engine::with_episode`], which holds the per-episode
//! lock ([`Engine::episode_lock`], contracts/project-format.md rule 8) while it loads the
//! episode, runs the caller's closure, saves, and announces the change. Two concurrent updates of
//! the same episode therefore never lose one another. The lock is **not re-entrant**: do not call
//! `with_episode` (or `episode_lock`) for the same episode from inside the closure.
//!
//! A multi-step operation that must be atomic with respect to the episode (the budget check and
//! the insertion of the job it pays for) takes `episode_lock` itself and reads the episode with
//! [`Engine::load_episode`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use secrecy::{ExposeSecret, SecretString};
use tc_catalog::{Catalog, CatalogWarning};
use tc_domain::{AppSettings, Episode, EpisodeId, ProviderId, Series, SeriesId};
use tc_providers::redact::register_secret;
use tc_providers::{HttpClient, ProviderRegistry};
use tc_render::probe::{self, FfmpegTools};
use tc_secrets::SecretStore;
use tc_store::{Db, EpisodeHandle, EpisodeRepo, SeriesHandle, SeriesRepo, Workspace};
use tokio::sync::OwnedMutexGuard;

use crate::catalog_store::CatalogStore;
use crate::error::{AppError, AppErrorKind};
use crate::events::{EngineEvent, EventSink, JobDto};
use crate::jobs::JobRuntime;
use crate::series::SeriesLocks;

/// File name of the catalog override inside the workspace.
pub const CATALOG_OVERRIDE_FILE: &str = "catalog.override.json";

/// What [`Engine::open`] needs.
pub struct EngineConfig {
    /// The workspace folder (created if missing).
    pub workspace_dir: PathBuf,
    /// Where the API keys live (the OS keychain, or memory in tests).
    pub secret_store: Arc<dyn SecretStore>,
    /// The providers the engine may call.
    pub registry: ProviderRegistry,
    /// Receives the events of the engine.
    pub event_sink: Arc<dyn EventSink>,
    /// The catalog override file; `None` = `<workspace>/catalog.override.json`. A missing file is
    /// normal.
    pub catalog_override: Option<PathBuf>,
}

/// The engine. Share it as `Arc<Engine>`.
pub struct Engine {
    workspace: Workspace,
    db: Db,
    settings: RwLock<AppSettings>,
    secrets: Arc<dyn SecretStore>,
    /// The model catalog, which [`Engine::reload_catalog`] can load again.
    pub(crate) catalog_store: CatalogStore,
    /// The providers. A service whose address is a setting gets a new adapter when the address
    /// changes (see [`Engine::set_provider_base_url`]), hence the lock.
    registry: RwLock<Arc<ProviderRegistry>>,
    http: HttpClient,
    events: Arc<dyn EventSink>,
    ffmpeg: RwLock<FfmpegState>,
    episode_locks: Mutex<HashMap<EpisodeId, Arc<tokio::sync::Mutex<()>>>>,
    /// The per-series locks that serialize every write of `series.json` (see `crate::series`).
    pub(crate) series_locks: SeriesLocks,
    /// What runs when a step of the pipeline hands over to the next (see `crate::pipeline`).
    pub(crate) stage_hooks: crate::pipeline::StageHooks,
    pub(crate) jobs: JobRuntime,
    /// The fonts folder and the renders in progress (see `crate::edit`).
    pub(crate) edit: crate::edit::EditRuntime,
}

/// The result of the last search for ffmpeg.
#[derive(Debug, Clone, Default)]
struct FfmpegState {
    tools: Option<FfmpegTools>,
    error: Option<AppError>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("workspace", &self.workspace.root())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Opens the workspace and everything the engine needs.
    ///
    /// # Errors
    ///
    /// * `Conflict` (`errors.workspaceLocked`) when another instance uses the workspace;
    /// * `Io` when `settings.json` or `toon.db` cannot be read (a settings or database file
    ///   written by a newer version is refused and left untouched).
    ///
    /// A missing ffmpeg and an invalid catalog entry are **not** errors (see
    /// [`ffmpeg_error`](Self::ffmpeg_error), [`catalog_warnings`](Self::catalog_warnings)).
    pub async fn open(config: EngineConfig) -> Result<Arc<Self>, AppError> {
        let workspace = Workspace::open_or_create(&config.workspace_dir)?;
        if workspace.took_over_stale_lock() {
            tracing::warn!("the previous instance of the application did not exit cleanly");
        }
        let settings = workspace.load_settings()?;
        let db = Db::open(&workspace.db_path())?;
        // The address of a local service (`ProviderSettings.baseUrl`) wins over the one the
        // caller registered (the environment, or the default).
        let mut registry = config.registry;
        for (provider, saved) in &settings.providers {
            if let Some(base_url) = &saved.base_url
                && registry.get(provider).is_some()
            {
                tc_providers::apply_base_url(&mut registry, provider, Some(base_url));
            }
        }

        let override_path = config
            .catalog_override
            .unwrap_or_else(|| workspace.root().join(CATALOG_OVERRIDE_FILE));
        let catalog_store = CatalogStore::load(override_path);

        let http = HttpClient::new()?;
        let ffmpeg = locate_ffmpeg(&settings).await;

        Ok(Arc::new(Self {
            workspace,
            db,
            settings: RwLock::new(settings),
            secrets: config.secret_store,
            catalog_store,
            registry: RwLock::new(Arc::new(registry)),
            http,
            events: config.event_sink,
            ffmpeg: RwLock::new(ffmpeg),
            episode_locks: Mutex::new(HashMap::new()),
            series_locks: SeriesLocks::default(),
            stage_hooks: crate::pipeline::StageHooks::default(),
            jobs: JobRuntime::new(HttpClient::for_downloads()?),
            edit: crate::edit::EditRuntime::default(),
        }))
    }

    // ------------------------------------------------------------------------------ accessors

    /// The open workspace (read series and episodes with `SeriesRepo` / `EpisodeRepo`).
    #[must_use]
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// The workspace folder.
    #[must_use]
    pub fn workspace_root(&self) -> &Path {
        self.workspace.root()
    }

    /// The log folder of the workspace (`<workspace>/logs`), see [`crate::logging`].
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.workspace.logs_dir()
    }

    /// The database: jobs, ledger, cache, uploads. Cloning it is cheap; its calls are short and
    /// synchronous (use `spawn_blocking` for several in a row).
    #[must_use]
    pub fn db(&self) -> &Db {
        &self.db
    }

    /// The model catalog (embedded + override). After [`reload_catalog`](Self::reload_catalog)
    /// it is the reloaded one; a reference taken before stays valid and unchanged.
    #[must_use]
    pub fn catalog(&self) -> &Catalog {
        self.catalog_store.catalog()
    }

    /// The problems found by the last load of the catalog (entries that were ignored).
    #[must_use]
    pub fn catalog_warnings(&self) -> &[CatalogWarning] {
        self.catalog_store.warnings()
    }

    /// The providers, as they are now: a registry taken before a change of address stays valid
    /// and unchanged.
    #[must_use]
    pub fn registry(&self) -> Arc<ProviderRegistry> {
        self.registry
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the adapter of `provider` by one that talks to `base_url` (`None` = the default
    /// address). `false` when the address of that service is not a setting (nothing changes).
    pub(crate) fn point_provider_at(&self, provider: &ProviderId, base_url: Option<&str>) -> bool {
        let mut registry = self
            .registry
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let mut next = ProviderRegistry::clone(&registry);
        let known = tc_providers::apply_base_url(&mut next, provider, base_url);
        if known {
            *registry = Arc::new(next);
        }
        known
    }

    /// The HTTP client shared by the adapters.
    #[must_use]
    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    /// Where the API keys are stored.
    #[must_use]
    pub fn secret_store(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    /// The event sink.
    #[must_use]
    pub fn event_sink(&self) -> &Arc<dyn EventSink> {
        &self.events
    }

    /// Announces something to the UI.
    pub fn emit(&self, event: EngineEvent) {
        self.events.emit(event);
    }

    /// Announces that a job changed (`job://updated`).
    pub fn emit_job(&self, job: &tc_store::db::JobRecord) {
        self.emit(EngineEvent::JobUpdated(JobDto::from(job)));
    }

    // ---------------------------------------------------------------------------------- settings

    /// A copy of the current settings.
    #[must_use]
    pub fn settings(&self) -> AppSettings {
        self.settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Changes the settings: `change` edits a copy, the result is validated, written to
    /// `settings.json` and only then becomes the current settings. A refused change leaves
    /// everything as it was.
    ///
    /// # Errors
    ///
    /// `Validation` listing every violation, or `Io` when the file cannot be written.
    pub fn update_settings(
        &self,
        change: impl FnOnce(&mut AppSettings),
    ) -> Result<AppSettings, AppError> {
        let mut current = self
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let mut next = current.clone();
        change(&mut next);
        next.validate().map_err(AppError::from)?;
        self.workspace.save_settings(&next)?;
        *current = next.clone();
        Ok(next)
    }

    // -------------------------------------------------------------------------------------- keys

    /// The API key of `provider`, read from the secret store. The value is also registered with
    /// the redaction layer, so that it is masked in every message from now on, whatever shape it
    /// has.
    ///
    /// A service that needs no key (the local voice service) gets an empty one **without the
    /// keychain being asked**: its adapter never reads it, so that every call site can fetch "the
    /// key" the same way.
    ///
    /// # Errors
    ///
    /// `ProviderNotConnected` when there is no key.
    pub async fn provider_key(&self, provider: &ProviderId) -> Result<SecretString, AppError> {
        if !crate::providers::needs_key(provider) {
            return Ok(SecretString::from(String::new()));
        }
        match self.secrets.get(provider.as_str()).await? {
            Some(key) => {
                register_secret(key.expose_secret());
                Ok(key)
            }
            None => Err(AppError::new(
                AppErrorKind::ProviderNotConnected,
                format!("no API key stored for {provider}"),
                "errors.providerNotConnected",
            )
            .with_param("provider", provider.as_str())),
        }
    }

    // ------------------------------------------------------------------------------------ ffmpeg

    /// The ffmpeg found at startup (or by the last [`refresh_ffmpeg`](Self::refresh_ffmpeg)).
    #[must_use]
    pub fn ffmpeg(&self) -> Option<FfmpegTools> {
        self.ffmpeg
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .tools
            .clone()
    }

    /// Why ffmpeg is not usable, when it is not (for `doctor`).
    #[must_use]
    pub fn ffmpeg_error(&self) -> Option<AppError> {
        self.ffmpeg
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .error
            .clone()
    }

    /// The ffmpeg tools, or the `FfmpegMissing` error to show.
    pub fn require_ffmpeg(&self) -> Result<FfmpegTools, AppError> {
        let state = self.ffmpeg.read().unwrap_or_else(PoisonError::into_inner);
        match (&state.tools, &state.error) {
            (Some(tools), _) => Ok(tools.clone()),
            (None, Some(error)) => Err(error.clone()),
            (None, None) => Err(AppError::new(
                AppErrorKind::FfmpegMissing,
                "ffmpeg has not been located",
                "errors.ffmpegMissing",
            )),
        }
    }

    /// Looks for ffmpeg again with the current settings (after the user changed `ffmpegPath`).
    pub async fn refresh_ffmpeg(&self) {
        let state = locate_ffmpeg(&self.settings()).await;
        *self.ffmpeg.write().unwrap_or_else(PoisonError::into_inner) = state;
    }

    // -------------------------------------------------------------------------------- episodes

    /// The lock that serializes every write of the episode (contracts/project-format.md rule 8).
    /// Held until the guard is dropped; not re-entrant.
    pub async fn episode_lock(&self, episode_id: EpisodeId) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut locks = self
                .episode_locks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // Forget the locks nobody holds or waits for: the map stays as small as the number of
            // episodes being worked on.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks.entry(episode_id).or_default().clone()
        };
        mutex.lock_owned().await
    }

    /// The folders of a series and of one of its episodes.
    ///
    /// # Errors
    ///
    /// `NotFound` when either does not exist.
    pub fn locate_episode(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(SeriesHandle, EpisodeHandle), AppError> {
        let series = SeriesRepo::new(&self.workspace).find(series_id)?;
        let episode = EpisodeRepo::new(&self.workspace).find(&series, episode_id)?;
        Ok((series, episode))
    }

    /// Reads a series from disk.
    pub fn load_series(&self, series_id: SeriesId) -> Result<Series, AppError> {
        Ok(SeriesRepo::new(&self.workspace).load_by_id(series_id)?)
    }

    /// Reads an episode from disk. Writes are atomic, so a read never sees a torn file and needs
    /// no lock.
    pub fn load_episode(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<Episode, AppError> {
        let (series, episode) = self.locate_episode(series_id, episode_id)?;
        Ok(EpisodeRepo::new(&self.workspace).load(&series, &episode.folder)?)
    }

    /// Loads the episode under its lock, runs `change` on it, saves it and announces
    /// `EpisodeUpdated`; returns what `change` returned.
    ///
    /// If `change` fails, nothing is written and nothing is announced. The episode is **not**
    /// validated here: a paid result must never be lost because something unrelated in a
    /// hand-edited file is out of range; operations that take user input validate it themselves.
    ///
    /// The closure must not wait for anything (it holds the episode lock) and must not take the
    /// lock of the same episode again.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io` (unreadable, unwritable, or written by a newer version: left untouched),
    /// or whatever `change` returns.
    pub async fn with_episode<T>(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
        change: impl FnOnce(&Series, &mut Episode) -> Result<T, AppError> + Send,
    ) -> Result<T, AppError> {
        let value = {
            let _lock = self.episode_lock(episode_id).await;
            let series_repo = SeriesRepo::new(&self.workspace);
            let episode_repo = EpisodeRepo::new(&self.workspace);
            let series_handle = series_repo.find(series_id)?;
            let episode_handle = episode_repo.find(&series_handle, episode_id)?;
            let series = series_repo.load(&series_handle.folder)?;
            let mut episode = episode_repo.load(&series_handle, &episode_handle.folder)?;
            let value = change(&series, &mut episode)?;
            episode_repo.save(&series_handle, &mut episode)?;
            value
        };
        self.emit(EngineEvent::EpisodeUpdated {
            series_id,
            episode_id,
        });
        Ok(value)
    }

    // --------------------------------------------------------------------------------- database

    /// Runs `work` on the blocking pool (SQLite calls do disk I/O and `fsync`).
    pub(crate) async fn blocking_db<T, F>(&self, work: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&Db) -> Result<T, AppError> + Send + 'static,
    {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || work(&db)).await?
    }
}

async fn locate_ffmpeg(settings: &AppSettings) -> FfmpegState {
    let explicit = settings.ffmpeg_path.as_deref().map(Path::new);
    match probe::locate(explicit).await {
        Ok(tools) => FfmpegState {
            tools: Some(tools),
            error: None,
        },
        Err(error) => {
            tracing::warn!(%error, "ffmpeg is not usable: rendering is unavailable");
            FfmpegState {
                tools: None,
                error: Some(error.into()),
            }
        }
    }
}
