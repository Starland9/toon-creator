//! Recorded provider answers, shared with the adapter tests.
//!
//! The fixtures live next to the adapters they exercise, in
//! `crates/tc-providers/tests/fixtures/<provider>/` (`openrouter`, `elevenlabs`, `fal`); this
//! module reads them from there so that the mock servers of [`crate::mock`] and the adapter
//! tests answer with exactly the same bodies. Loaders panic with the full path when a fixture is
//! missing or malformed (this is test-only code).

use std::path::PathBuf;

/// `crates/tc-providers/tests/fixtures`, resolved from this crate's manifest directory.
pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tc-providers")
        .join("tests")
        .join("fixtures")
}

/// Path of the fixture `name` of `provider` (`fixture_path("fal", "pricing_ok.json")`).
pub fn fixture_path(provider: &str, name: &str) -> PathBuf {
    fixtures_dir().join(provider).join(name)
}

/// The raw bytes of a fixture (JSON or binary).
///
/// # Panics
/// When the file cannot be read.
pub fn load_fixture_bytes(provider: &str, name: &str) -> Vec<u8> {
    let path = fixture_path(provider, name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read fixture {}: {e}", path.display()))
}

/// A JSON fixture, parsed.
///
/// # Panics
/// When the file cannot be read or is not valid JSON.
pub fn load_fixture(provider: &str, name: &str) -> serde_json::Value {
    serde_json::from_slice(&load_fixture_bytes(provider, name)).unwrap_or_else(|e| {
        panic!(
            "fixture {} is not valid JSON: {e}",
            fixture_path(provider, name).display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn loads_a_json_fixture() {
        let key = load_fixture("openrouter", "key_ok.json");
        assert_eq!(key["data"]["label"], "Toon Creator");
        let pricing = load_fixture("fal", "pricing_ok.json");
        assert_eq!(
            pricing["prices"][0]["endpoint_id"],
            "fal-ai/nano-banana-pro/edit"
        );
    }

    #[test]
    fn bytes_are_the_file_content_verbatim() {
        let bytes = load_fixture_bytes("elevenlabs", "subscription_ok.json");
        let on_disk = std::fs::read(fixture_path("elevenlabs", "subscription_ok.json")).unwrap();
        assert_eq!(bytes, on_disk);
        assert!(serde_json::from_slice::<Value>(&bytes).is_ok());
    }

    #[test]
    fn fixture_path_points_into_the_providers_crate() {
        let path = fixture_path("elevenlabs", "voices_page1.json");
        assert!(
            path.ends_with("tc-providers/tests/fixtures/elevenlabs/voices_page1.json"),
            "{}",
            path.display()
        );
        assert!(path.is_file());
    }

    #[test]
    fn every_json_fixture_of_the_providers_crate_parses() {
        let mut count = 0;
        for provider in ["openrouter", "elevenlabs", "fal"] {
            let dir = fixtures_dir().join(provider);
            for entry in std::fs::read_dir(&dir).unwrap() {
                let name = entry.unwrap().file_name().into_string().unwrap();
                if name.ends_with(".json") {
                    let _ = load_fixture(provider, &name);
                    count += 1;
                }
            }
        }
        assert!(count >= 10, "only {count} fixtures found");
    }

    #[test]
    #[should_panic(expected = "no_such_fixture.json")]
    fn a_missing_fixture_panics_with_its_path() {
        let _ = load_fixture("fal", "no_such_fixture.json");
    }
}
