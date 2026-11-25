//! Pure domain types of Toon Creator, with no I/O and no dependency on any provider.
//!
//! Holds the identifiers (UUID v7 newtypes), money (`UsdMicros`), series, characters, sets,
//! branding, episodes, shots, lines and takes, and the `EpisodeStage` state machine, together
//! with their validation rules. Everything here is serializable (camelCase JSON) and testable
//! without a GUI, a network or a database.

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-domain");
    }
}
