//! Library half of the `toon` command line for Toon Creator.
//!
//! The CLI drives the core without the GUI (doctor, catalog, estimate, render, ledger, run) for
//! automation and end-to-end tests. Command implementations live here so they can be unit
//! tested; the `toon` binary in `main.rs` only parses arguments and delegates.

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-cli");
    }
}
