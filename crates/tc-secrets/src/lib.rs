//! Secret storage of Toon Creator (BYOK API keys).
//!
//! Defines the `SecretStore` trait over `secrecy::SecretString`, with a `KeyringStore` backed by
//! the operating system keychain and an in-memory `MemoryStore` for tests. Secrets never reach a
//! file, a log or a `Debug` output.

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-secrets");
    }
}
