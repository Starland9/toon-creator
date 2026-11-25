//! Persistence of Toon Creator.
//!
//! Manages the workspace folder, `settings.json`, and the readable series and episode JSON
//! documents (atomic writes, schema versions, migrations), media import, and the SQLite
//! database `toon.db` holding the job queue, the spending ledger and the content-hash cache.

pub mod atomic;
pub mod db;
mod document;
pub mod episode_repo;
pub mod error;
pub mod import;
pub mod paths;
pub mod series_repo;
pub mod settings;
pub mod workspace;

pub use atomic::{AtomicWriteError, write_atomic, write_json_atomic};
pub use db::{Db, DbError};
pub use document::{ListWarning, Listing};
pub use episode_repo::{
    EPISODE_FILE, EpisodeHandle, EpisodeRepo, EpisodeSummary, episode_asset_paths,
};
pub use error::StoreError;
pub use import::{
    ImportError, ImportKind, ImportedFile, MediaFormat, detect_format, import_file,
    import_file_with_limit, import_numbered, next_numbered_name, next_numbered_stem,
};
pub use paths::{PathError, folder_name, resolve_in_workspace, slugify};
pub use series_repo::{SERIES_FILE, SeriesHandle, SeriesRepo, SeriesSummary, series_asset_paths};
pub use settings::{SettingsError, load_settings, save_settings};
pub use workspace::{Workspace, WorkspaceError};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-store");
    }
}
