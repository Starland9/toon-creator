//! Model catalog of Toon Creator: models and prices as data, not code.
//!
//! Loads and validates the embedded catalog (`catalog/models.json`) merged with an optional
//! workspace override, ignoring invalid entries with a warning, resolves the default model per
//! capability, and turns a model's `Pricing` into an estimated cost in `UsdMicros`.

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds_and_tests_run() {
        assert_eq!(env!("CARGO_PKG_NAME"), "tc-catalog");
    }
}
