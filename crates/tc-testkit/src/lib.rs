//! Development-only test helpers for Toon Creator (never a runtime dependency).
//!
//! Provides ready-made wiremock fake servers per provider, synthetic media generated with ffmpeg
//! `lavfi`, sample series and episodes, and the secrets audit used to prove that no key leaks
//! into the workspace, the logs or the exports.

pub mod audit;
pub mod builders;
pub mod fixtures;
pub mod media;
pub mod mock;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-testkit");
    }
}
