//! The workspace folder: layout, single-instance lock and path helpers
//! (data-model.md §1, contracts/project-format.md rules 6 and 8).
//!
//! ```text
//! <workspace>/
//! ├── workspace.lock      PID of the running instance (removed on drop)
//! ├── settings.json
//! ├── toon.db             (+ -wal / -shm while open)
//! ├── logs/
//! └── series/<slug>-<id8>/episodes/<slug>-<id8>/…
//! ```
//!
//! Only one application instance may use a workspace at a time. The lock file holds the PID of
//! its owner; a lock whose PID no longer runs (crash, power cut) is taken over with a warning.
//! A PID that was recycled by an unrelated process looks alive: the error then names the lock
//! file so that the user can delete it.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use directories::UserDirs;
use tc_domain::AppSettings;

use crate::paths::{self, PathError, is_safe_folder_name};
use crate::settings::{self, SETTINGS_FILE, SettingsError};

/// Name of the default workspace folder, created under the user's home.
pub const DEFAULT_DIR_NAME: &str = "ToonCreator";
/// Lock file at the workspace root.
pub const LOCK_FILE: &str = "workspace.lock";
/// SQLite database at the workspace root.
pub const DB_FILE: &str = "toon.db";
/// Folder holding every series.
pub const SERIES_DIR: &str = "series";
/// Folder of the episodes of a series.
pub const EPISODES_DIR: &str = "episodes";
/// Folder of the log files.
pub const LOGS_DIR: &str = "logs";

/// Failure to open or use a workspace.
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    /// The user's home directory is unknown (needed for the default workspace and `~`).
    #[error("cannot determine the home directory")]
    NoHomeDir,
    /// Another instance of the application uses this workspace.
    #[error(
        "the workspace is already in use by another instance (process {pid}); if no other \
         Toon Creator is running, delete {}",
        .lock.display()
    )]
    Locked {
        /// PID written in the lock file.
        pid: u32,
        /// The lock file.
        lock: PathBuf,
    },
    /// A file system operation failed.
    #[error("{path}: {source}")]
    Io {
        /// What was being accessed.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// A folder name or path was refused.
    #[error(transparent)]
    Path(#[from] PathError),
    /// `settings.json` could not be read or written.
    #[error(transparent)]
    Settings(#[from] SettingsError),
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> WorkspaceError + '_ {
    move |source| WorkspaceError::Io {
        path: path.to_owned(),
        source,
    }
}

/// `<home>/ToonCreator`, or [`WorkspaceError::NoHomeDir`].
pub fn default_workspace_dir() -> Result<PathBuf, WorkspaceError> {
    UserDirs::new()
        .map(|dirs| dirs.home_dir().join(DEFAULT_DIR_NAME))
        .ok_or(WorkspaceError::NoHomeDir)
}

/// Expands a leading `~` (`~`, `~/x`) to the home directory; other paths are returned as they are.
/// This is how `AppSettings.workspace_dir` (default `~/ToonCreator`) becomes a real folder.
pub fn expand_home(path: &str) -> Result<PathBuf, WorkspaceError> {
    let rest = match path {
        "~" => "",
        _ => match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
            Some(rest) => rest,
            None => return Ok(PathBuf::from(path)),
        },
    };
    let home = UserDirs::new().ok_or(WorkspaceError::NoHomeDir)?;
    Ok(if rest.is_empty() {
        home.home_dir().to_owned()
    } else {
        home.home_dir().join(rest)
    })
}

/// The workspace folder that `settings` designates (`~` expanded).
pub fn workspace_dir_from_settings(settings: &AppSettings) -> Result<PathBuf, WorkspaceError> {
    expand_home(&settings.workspace_dir)
}

/// An open workspace. Holds the single-instance lock until dropped.
#[derive(Debug)]
pub struct Workspace {
    root: PathBuf,
    // Never read: releases the lock file when the workspace is dropped.
    _lock: LockGuard,
    took_over_stale_lock: bool,
}

impl Workspace {
    /// Opens the workspace at `dir`, creating the folder and its `series/` and `logs/` folders if
    /// needed, and takes the single-instance lock.
    ///
    /// # Errors
    ///
    /// [`WorkspaceError::Locked`] when another live instance holds the lock.
    pub fn open_or_create(dir: impl AsRef<Path>) -> Result<Self, WorkspaceError> {
        let root = dir.as_ref().to_owned();
        fs::create_dir_all(&root).map_err(io_error(&root))?;
        let (lock, took_over_stale_lock) = LockGuard::acquire(root.join(LOCK_FILE))?;
        let workspace = Self {
            root,
            _lock: lock,
            took_over_stale_lock,
        };
        for dir in [workspace.series_root(), workspace.logs_dir()] {
            fs::create_dir_all(&dir).map_err(io_error(&dir))?;
        }
        Ok(workspace)
    }

    /// Opens the default workspace (`~/ToonCreator`).
    pub fn open_default() -> Result<Self, WorkspaceError> {
        Self::open_or_create(default_workspace_dir()?)
    }

    /// The workspace folder, as given to [`Workspace::open_or_create`].
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `true` when a lock left behind by a dead process was taken over while opening.
    #[must_use]
    pub fn took_over_stale_lock(&self) -> bool {
        self.took_over_stale_lock
    }

    /// `<root>/toon.db`.
    #[must_use]
    pub fn db_path(&self) -> PathBuf {
        self.root.join(DB_FILE)
    }

    /// `<root>/settings.json`.
    #[must_use]
    pub fn settings_path(&self) -> PathBuf {
        self.root.join(SETTINGS_FILE)
    }

    /// `<root>/logs`.
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join(LOGS_DIR)
    }

    /// `<root>/series`.
    #[must_use]
    pub fn series_root(&self) -> PathBuf {
        self.root.join(SERIES_DIR)
    }

    /// `<root>/series/<series_folder>`; `series_folder` is a `<slug>-<id8>` folder name.
    ///
    /// # Errors
    ///
    /// [`PathError`] when `series_folder` is not a single plain folder name (`..`, separators…).
    pub fn series_dir(&self, series_folder: &str) -> Result<PathBuf, PathError> {
        Ok(self.series_root().join(single_folder(series_folder)?))
    }

    /// `<root>/series/<series_folder>/episodes`.
    pub fn episodes_root(&self, series_folder: &str) -> Result<PathBuf, PathError> {
        Ok(self.series_dir(series_folder)?.join(EPISODES_DIR))
    }

    /// `<root>/series/<series_folder>/episodes/<episode_folder>`.
    pub fn episode_dir(
        &self,
        series_folder: &str,
        episode_folder: &str,
    ) -> Result<PathBuf, PathError> {
        Ok(self
            .episodes_root(series_folder)?
            .join(single_folder(episode_folder)?))
    }

    /// Resolves a relative path found in a JSON document stored in `base_dir`, refusing anything
    /// that leaves the workspace (see [`paths::resolve_in_workspace`]).
    pub fn resolve_asset(&self, base_dir: &Path, relative: &str) -> Result<PathBuf, PathError> {
        paths::resolve_in_workspace(&self.root, base_dir, relative)
    }

    /// Reads `settings.json` (defaults when the file does not exist yet).
    pub fn load_settings(&self) -> Result<AppSettings, SettingsError> {
        settings::load_settings(&self.settings_path())
    }

    /// Validates and atomically writes `settings.json`.
    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), SettingsError> {
        settings::save_settings(&self.settings_path(), settings)
    }
}

fn single_folder(name: &str) -> Result<&str, PathError> {
    if is_safe_folder_name(name) {
        Ok(name)
    } else {
        Err(PathError::Invalid {
            path: name.to_owned(),
            reason: "not a single folder name",
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Single-instance lock
// ---------------------------------------------------------------------------------------------

/// Owns `workspace.lock`; removes it on drop (only if it still holds our PID).
#[derive(Debug)]
struct LockGuard {
    path: PathBuf,
}

/// What the lock file contains.
#[derive(Debug, PartialEq, Eq)]
enum LockContent {
    Missing,
    Pid(u32),
    Garbage,
}

impl LockGuard {
    /// Creates the lock file with our PID. A lock owned by a dead process (or an unreadable one)
    /// is taken over; a lock owned by a live process gives [`WorkspaceError::Locked`].
    fn acquire(path: PathBuf) -> Result<(Self, bool), WorkspaceError> {
        let mut took_over = false;
        // A few rounds: the file can vanish, or another instance can win the take-over race.
        for _ in 0..4 {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let written =
                        writeln!(file, "{}", std::process::id()).and_then(|()| file.sync_all());
                    if let Err(source) = written {
                        drop(file);
                        let _ = fs::remove_file(&path);
                        return Err(WorkspaceError::Io { path, source });
                    }
                    return Ok((Self { path }, took_over));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match read_lock(&path) {
                        LockContent::Missing => {}
                        LockContent::Pid(pid) if process_is_alive(pid) => {
                            return Err(WorkspaceError::Locked { pid, lock: path });
                        }
                        stale => {
                            tracing::warn!(
                                lock = %path.display(),
                                owner = ?stale,
                                "workspace lock left by a process that is no longer running: taking it over"
                            );
                            // Re-read right before removing: a concurrent take-over may have
                            // replaced the stale lock by a live one in the meantime.
                            if read_lock(&path) == stale {
                                match fs::remove_file(&path) {
                                    Ok(()) => took_over = true,
                                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                                    Err(source) => {
                                        return Err(WorkspaceError::Io { path, source });
                                    }
                                }
                            }
                        }
                    }
                }
                Err(source) => return Err(WorkspaceError::Io { path, source }),
            }
        }
        Err(WorkspaceError::Io {
            source: io::Error::other("could not take the workspace lock (concurrent instances)"),
            path,
        })
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if read_lock(&self.path) == LockContent::Pid(std::process::id()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Reads the PID of a lock file. A file that is empty or not a PID is retried briefly (its owner
/// may be between creating and writing it) before being reported as garbage.
fn read_lock(path: &Path) -> LockContent {
    for attempt in 0..5 {
        match fs::read_to_string(path) {
            Ok(text) => {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    return LockContent::Pid(pid);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return LockContent::Missing;
            }
            Err(_) => {}
        }
        if attempt < 4 {
            thread::sleep(Duration::from_millis(25));
        }
    }
    LockContent::Garbage
}

/// Whether a process with this PID exists. Without `unsafe` and without extra dependencies:
/// `/proc` on Linux, `kill -0` on other unixes, `tasklist` on Windows. Where it cannot be
/// determined the process is assumed to be alive (never steal a lock by mistake).
fn process_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    platform_process_is_alive(pid)
}

#[cfg(target_os = "linux")]
fn platform_process_is_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn platform_process_is_alive(pid: u32) -> bool {
    use std::process::{Command, Stdio};
    match Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .output()
    {
        Ok(output) => {
            // `kill -0` fails with "Operation not permitted" for a live process of another user.
            output.status.success()
                || String::from_utf8_lossy(&output.stderr)
                    .to_lowercase()
                    .contains("not permitted")
        }
        Err(_) => true,
    }
}

#[cfg(windows)]
fn platform_process_is_alive(pid: u32) -> bool {
    use std::process::Command;
    match Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
    {
        Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\"")),
        Err(_) => true,
    }
}

#[cfg(not(any(unix, windows)))]
fn platform_process_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_domain::UiLanguage;

    /// A PID that cannot belong to a running process (above any `pid_max`).
    const DEAD_PID: u32 = 4_000_000_000;

    fn workdir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn open_or_create_builds_the_layout() {
        let tmp = workdir();
        let root = tmp.path().join("deep").join("ToonCreator");
        let ws = Workspace::open_or_create(&root).unwrap();
        assert_eq!(ws.root(), root);
        assert!(root.join("series").is_dir());
        assert!(root.join("logs").is_dir());
        assert!(root.join("workspace.lock").is_file());
        assert!(!ws.took_over_stale_lock());
        assert_eq!(ws.db_path(), root.join("toon.db"));
        assert_eq!(ws.settings_path(), root.join("settings.json"));
        assert_eq!(ws.logs_dir(), root.join("logs"));
        assert_eq!(ws.series_root(), root.join("series"));
    }

    #[test]
    fn folder_helpers() {
        let tmp = workdir();
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        let series = ws.series_dir("mr-lonely-0193b2c4").unwrap();
        assert_eq!(series, tmp.path().join("series").join("mr-lonely-0193b2c4"));
        assert_eq!(
            ws.episodes_root("mr-lonely-0193b2c4").unwrap(),
            series.join("episodes")
        );
        assert_eq!(
            ws.episode_dir("mr-lonely-0193b2c4", "le-telephone-rose-0193b2c4")
                .unwrap(),
            series.join("episodes").join("le-telephone-rose-0193b2c4")
        );
        for bad in ["", "..", "a/b", "../x", "/abs"] {
            assert!(ws.series_dir(bad).is_err(), "{bad:?}");
            assert!(ws.episode_dir("ok-12345678", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn reopening_an_existing_workspace_keeps_its_content() {
        let tmp = workdir();
        {
            let ws = Workspace::open_or_create(tmp.path()).unwrap();
            fs::create_dir_all(ws.series_dir("a-12345678").unwrap()).unwrap();
        }
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        assert!(ws.series_dir("a-12345678").unwrap().is_dir());
    }

    #[test]
    fn lock_contains_our_pid_and_is_released_on_drop() {
        let tmp = workdir();
        let lock = tmp.path().join("workspace.lock");
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        let text = fs::read_to_string(&lock).unwrap();
        assert_eq!(text.trim().parse::<u32>().unwrap(), std::process::id());
        drop(ws);
        assert!(!lock.exists());
        // The workspace can be opened again right away.
        drop(Workspace::open_or_create(tmp.path()).unwrap());
    }

    #[test]
    fn a_second_instance_is_refused_while_the_first_is_alive() {
        let tmp = workdir();
        let first = Workspace::open_or_create(tmp.path()).unwrap();
        let error = Workspace::open_or_create(tmp.path()).unwrap_err();
        match error {
            WorkspaceError::Locked { pid, lock } => {
                assert_eq!(pid, std::process::id());
                assert_eq!(lock, tmp.path().join("workspace.lock"));
            }
            other => panic!("unexpected {other:?}"),
        }
        // The refused attempt must not have removed the first instance's lock.
        assert!(tmp.path().join("workspace.lock").is_file());
        drop(first);
        assert!(!tmp.path().join("workspace.lock").exists());
    }

    #[test]
    fn locked_error_message_names_the_lock_file() {
        let tmp = workdir();
        let _first = Workspace::open_or_create(tmp.path()).unwrap();
        let message = Workspace::open_or_create(tmp.path())
            .unwrap_err()
            .to_string();
        assert!(message.contains("workspace.lock"), "{message}");
        assert!(
            message.contains(&std::process::id().to_string()),
            "{message}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_lock_owned_by_a_dead_process_is_taken_over() {
        let tmp = workdir();
        let lock = tmp.path().join("workspace.lock");
        fs::write(&lock, format!("{DEAD_PID}\n")).unwrap();
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        assert!(ws.took_over_stale_lock());
        let text = fs::read_to_string(&lock).unwrap();
        assert_eq!(text.trim().parse::<u32>().unwrap(), std::process::id());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_garbage_lock_is_taken_over() {
        let tmp = workdir();
        fs::write(tmp.path().join("workspace.lock"), "not a pid").unwrap();
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        assert!(ws.took_over_stale_lock());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_lock_owned_by_another_live_process_is_respected() {
        // PID 1 always exists on Linux.
        let tmp = workdir();
        let lock = tmp.path().join("workspace.lock");
        fs::write(&lock, "1\n").unwrap();
        let error = Workspace::open_or_create(tmp.path()).unwrap_err();
        assert!(
            matches!(error, WorkspaceError::Locked { pid: 1, .. }),
            "{error:?}"
        );
        assert_eq!(fs::read_to_string(&lock).unwrap(), "1\n");
    }

    #[test]
    fn dropping_does_not_remove_a_lock_owned_by_someone_else() {
        let tmp = workdir();
        let lock = tmp.path().join("workspace.lock");
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        fs::write(&lock, format!("{DEAD_PID}\n")).unwrap();
        drop(ws);
        assert!(lock.exists());
    }

    #[test]
    fn process_liveness() {
        assert!(process_is_alive(std::process::id()));
        assert!(!process_is_alive(0));
        #[cfg(target_os = "linux")]
        {
            assert!(process_is_alive(1));
            assert!(!process_is_alive(DEAD_PID));
        }
    }

    #[test]
    fn settings_round_trip_through_the_workspace() {
        let tmp = workdir();
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        assert_eq!(ws.load_settings().unwrap(), AppSettings::default());
        let settings = AppSettings {
            ui_language: UiLanguage::En,
            ..AppSettings::default()
        };
        ws.save_settings(&settings).unwrap();
        assert!(ws.settings_path().is_file());
        assert_eq!(ws.load_settings().unwrap(), settings);
    }

    #[test]
    fn resolve_asset_stays_inside_the_workspace() {
        let tmp = workdir();
        let ws = Workspace::open_or_create(tmp.path()).unwrap();
        let series = ws.series_dir("a-12345678").unwrap();
        fs::create_dir_all(&series).unwrap();
        let ok = ws
            .resolve_asset(&series, "characters/x/ref-01.png")
            .unwrap();
        assert!(ok.ends_with("series/a-12345678/characters/x/ref-01.png"));
        assert!(ws.resolve_asset(&series, "../b-87654321/x.png").is_err());
        assert!(ws.resolve_asset(&series, "/etc/passwd").is_err());
    }

    #[test]
    fn default_dir_is_toon_creator_under_the_home() {
        if let Ok(dir) = default_workspace_dir() {
            assert!(dir.ends_with("ToonCreator"));
            assert_eq!(expand_home("~/ToonCreator").unwrap(), dir);
            assert_eq!(
                workspace_dir_from_settings(&AppSettings::default()).unwrap(),
                dir
            );
            assert_eq!(expand_home("~").unwrap(), dir.parent().unwrap());
        }
    }

    #[test]
    fn expand_home_leaves_other_paths_alone() {
        assert_eq!(expand_home("/data/x").unwrap(), PathBuf::from("/data/x"));
        assert_eq!(expand_home("rel/x").unwrap(), PathBuf::from("rel/x"));
        assert_eq!(expand_home("~other/x").unwrap(), PathBuf::from("~other/x"));
    }
}
