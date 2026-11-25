//! Persistence of Toon Creator.
//!
//! Manages the workspace folder, `settings.json`, and the readable series and episode JSON
//! documents (atomic writes, schema versions, migrations), media import, and the SQLite
//! database `toon.db` holding the job queue, the spending ledger and the content-hash cache.

pub mod atomic;
pub mod db;
pub mod paths;
pub mod settings;
pub mod workspace;

pub use atomic::{AtomicWriteError, write_atomic, write_json_atomic};
pub use db::{Db, DbError};
pub use paths::{PathError, folder_name, resolve_in_workspace, slugify};
pub use settings::{SettingsError, load_settings, save_settings};
pub use workspace::{Workspace, WorkspaceError};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-store");
    }
}
