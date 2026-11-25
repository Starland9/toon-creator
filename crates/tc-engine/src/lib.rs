//! Pipeline engine of Toon Creator: orchestrates generation without any GUI.
//!
//! Provides the pipeline stage rules, prompt building, the `CostEstimator`, the `BudgetGuard`
//! (spending cap enforced in the core), the persisted `JobQueue` with its workers, the BLAKE3
//! content cache, invalidation of stale results, and the events observed by the UI and the CLI.

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-engine");
    }
}
