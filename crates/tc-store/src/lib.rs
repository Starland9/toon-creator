//! Persistence of Toon Creator.
//!
//! Manages the workspace folder, `settings.json`, and the readable series and episode JSON
//! documents (atomic writes, schema versions, migrations), media import, and the SQLite
//! database `toon.db` holding the job queue, the spending ledger and the content-hash cache.

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-store");
    }
}
