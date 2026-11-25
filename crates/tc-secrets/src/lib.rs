//! Secret storage of Toon Creator (BYOK API keys).
//!
//! Defines the [`SecretStore`] trait over `secrecy::SecretString`, with a [`KeyringStore`] backed
//! by the operating system keychain and an in-memory [`MemoryStore`] for tests and CI. Secrets
//! never reach a file, a log, an error message or a `Debug` output.
//!
//! Provider ids are plain `&str` here (the keychain account is the provider id, e.g.
//! `"openrouter"`, `"fal"`, `"elevenlabs"`); this crate does not depend on the domain types.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use thiserror::Error;

/// Keychain service name under which every key is stored (the account is the provider id).
pub const KEYRING_SERVICE: &str = "toon-creator";
/// Environment variable selecting the backend: `memory` for [`MemoryStore`], anything else (or
/// unset) for [`KeyringStore`].
pub const ENV_SECRET_STORE: &str = "TOON_SECRET_STORE";
/// Prefix of the environment variables that preload a [`MemoryStore`]:
/// `TOON_TEST_KEY_<PROVIDER>` (provider id uppercased, `-` replaced by `_`).
pub const ENV_TEST_KEY_PREFIX: &str = "TOON_TEST_KEY_";

/// Failure of a secret store. Messages never contain secret values.
#[derive(Debug, Error)]
pub enum SecretStoreError {
    /// The OS keychain cannot be used at all (no Secret Service / D-Bus session, locked store,
    /// unsupported platform...). The detail explains why, in plain words.
    #[error("the system keychain is unavailable: {0}")]
    Unavailable(String),
    /// Any other failure of the backend (corrupted entry, invalid account name, internal error).
    #[error("secret store error: {0}")]
    Backend(String),
}

/// Storage of API keys, one per provider id. Object safe: use it as `Arc<dyn SecretStore>`.
#[async_trait]
pub trait SecretStore: Send + Sync {
    /// The key stored for `provider`, or `None` when there is none.
    async fn get(&self, provider: &str) -> Result<Option<SecretString>, SecretStoreError>;
    /// Stores (or replaces) the key of `provider`.
    async fn set(&self, provider: &str, key: SecretString) -> Result<(), SecretStoreError>;
    /// Removes the key of `provider`; succeeds when there was none.
    async fn delete(&self, provider: &str) -> Result<(), SecretStoreError>;
}

/// In-memory store for tests and CI (no keychain needed). Nothing is ever written to disk.
#[derive(Default)]
pub struct MemoryStore {
    keys: Mutex<HashMap<String, SecretString>>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// A store preloaded with `(provider, key)` pairs.
    pub fn with_keys<I, P, K>(keys: I) -> Self
    where
        I: IntoIterator<Item = (P, K)>,
        P: Into<String>,
        K: Into<String>,
    {
        let map = keys
            .into_iter()
            .map(|(provider, key)| (provider.into(), SecretString::from(key.into())))
            .collect();
        Self {
            keys: Mutex::new(map),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, SecretString>> {
        // The map stays consistent even if a holder panicked, so a poisoned lock is still usable.
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl std::fmt::Debug for MemoryStore {
    /// Lists the provider ids that have a key, never the keys themselves.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut providers: Vec<String> = self.lock().keys().cloned().collect();
        providers.sort();
        f.debug_struct("MemoryStore")
            .field("providers", &providers)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl SecretStore for MemoryStore {
    async fn get(&self, provider: &str) -> Result<Option<SecretString>, SecretStoreError> {
        Ok(self.lock().get(provider).cloned())
    }

    async fn set(&self, provider: &str, key: SecretString) -> Result<(), SecretStoreError> {
        self.lock().insert(provider.to_owned(), key);
        Ok(())
    }

    async fn delete(&self, provider: &str) -> Result<(), SecretStoreError> {
        self.lock().remove(provider);
        Ok(())
    }
}

/// Store backed by the operating system keychain (Secret Service on Linux, Keychain on macOS,
/// Credential Manager on Windows) through the `keyring` crate. Blocking keychain calls run on
/// tokio's blocking pool.
#[derive(Debug, Clone)]
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    /// Store using the production service name [`KEYRING_SERVICE`].
    pub fn new() -> Self {
        Self::with_service(KEYRING_SERVICE)
    }

    /// Store using a custom keychain service name (used by tests to stay out of the real one).
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// Runs `op` on the entry of `provider` on the blocking pool.
    async fn with_entry<T, F>(&self, provider: &str, op: F) -> Result<T, SecretStoreError>
    where
        T: Send + 'static,
        F: FnOnce(keyring::Entry) -> Result<T, keyring::Error> + Send + 'static,
    {
        let service = self.service.clone();
        let account = provider.to_owned();
        tokio::task::spawn_blocking(move || {
            keyring::Entry::new(&service, &account)
                .and_then(op)
                .map_err(map_keyring_error)
        })
        .await
        .map_err(|_| SecretStoreError::Backend("the keychain task did not complete".to_owned()))?
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SecretStore for KeyringStore {
    async fn get(&self, provider: &str) -> Result<Option<SecretString>, SecretStoreError> {
        self.with_entry(provider, |entry| match entry.get_password() {
            Ok(password) => Ok(Some(SecretString::from(password))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err),
        })
        .await
    }

    async fn set(&self, provider: &str, key: SecretString) -> Result<(), SecretStoreError> {
        self.with_entry(provider, move |entry| {
            entry.set_password(key.expose_secret())
        })
        .await
    }

    async fn delete(&self, provider: &str) -> Result<(), SecretStoreError> {
        self.with_entry(provider, |entry| match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err),
        })
        .await
    }
}

/// Maps a keyring error to a [`SecretStoreError`]. Only fixed text and platform error messages
/// are used: the raw bytes carried by `BadEncoding` / `BadDataFormat` are never copied.
fn map_keyring_error(err: keyring::Error) -> SecretStoreError {
    use keyring::Error as E;
    match err {
        E::NoDefaultStore => SecretStoreError::Unavailable(
            "no credential store could be initialised (on Linux, start a Secret Service such as \
             gnome-keyring)"
                .to_owned(),
        ),
        E::PlatformFailure(e) => SecretStoreError::Unavailable(format!("platform failure: {e}")),
        E::NoStorageAccess(e) => {
            SecretStoreError::Unavailable(format!("the keychain cannot be accessed: {e}"))
        }
        E::NoEntry => SecretStoreError::Backend("no matching credential".to_owned()),
        E::BadEncoding(_) => SecretStoreError::Backend("the stored value is not UTF-8".to_owned()),
        E::BadDataFormat(_, e) => {
            SecretStoreError::Backend(format!("the stored value is malformed: {e}"))
        }
        E::BadStoreFormat(reason) => {
            SecretStoreError::Backend(format!("the keychain data is malformed: {reason}"))
        }
        E::TooLong(name, max) => SecretStoreError::Backend(format!(
            "'{name}' is longer than the platform limit of {max} characters"
        )),
        E::Invalid(attribute, reason) => {
            SecretStoreError::Backend(format!("'{attribute}' is invalid: {reason}"))
        }
        E::Ambiguous(entries) => {
            SecretStoreError::Backend(format!("{} credentials match this entry", entries.len()))
        }
        E::NotSupportedByStore(what) => {
            SecretStoreError::Backend(format!("operation not supported by the keychain: {what}"))
        }
        _ => SecretStoreError::Backend("unknown keychain error".to_owned()),
    }
}

/// The store selected by the environment: a [`MemoryStore`] preloaded from
/// `TOON_TEST_KEY_<PROVIDER>` when `TOON_SECRET_STORE=memory`, otherwise a [`KeyringStore`].
pub fn from_env() -> Arc<dyn SecretStore> {
    store_from_vars(std::env::vars())
}

/// [`from_env`] over an explicit list of variables (testable without touching the process
/// environment).
fn store_from_vars<I>(vars: I) -> Arc<dyn SecretStore>
where
    I: IntoIterator<Item = (String, String)>,
{
    let vars: Vec<(String, String)> = vars.into_iter().collect();
    let memory = vars.iter().any(|(name, value)| {
        name == ENV_SECRET_STORE && value.trim().eq_ignore_ascii_case("memory")
    });
    if !memory {
        return Arc::new(KeyringStore::new());
    }
    // Provider ids match `[a-z0-9-]+`, so `_` in the variable name can only stand for `-`.
    let preload = vars.into_iter().filter_map(|(name, value)| {
        let suffix = name.strip_prefix(ENV_TEST_KEY_PREFIX)?;
        if suffix.is_empty() || value.is_empty() {
            return None;
        }
        Some((suffix.to_ascii_lowercase().replace('_', "-"), value))
    });
    Arc::new(MemoryStore::with_keys(preload))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(s: &str) -> SecretString {
        SecretString::from(s)
    }

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[tokio::test]
    async fn memory_set_get_delete_roundtrip() {
        let store = MemoryStore::new();
        assert!(store.get("fal").await.unwrap().is_none());

        store.set("fal", secret("key-one")).await.unwrap();
        let got = store.get("fal").await.unwrap().expect("key present");
        assert_eq!(got.expose_secret(), "key-one");

        store.delete("fal").await.unwrap();
        assert!(store.get("fal").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn memory_set_overwrites_and_providers_are_independent() {
        let store = MemoryStore::new();
        store.set("fal", secret("a")).await.unwrap();
        store.set("elevenlabs", secret("b")).await.unwrap();
        store.set("fal", secret("c")).await.unwrap();
        assert_eq!(
            store.get("fal").await.unwrap().unwrap().expose_secret(),
            "c"
        );
        assert_eq!(
            store
                .get("elevenlabs")
                .await
                .unwrap()
                .unwrap()
                .expose_secret(),
            "b"
        );
    }

    #[tokio::test]
    async fn memory_delete_of_missing_key_is_ok() {
        let store = MemoryStore::new();
        store.delete("openrouter").await.unwrap();
        store.delete("openrouter").await.unwrap();
    }

    #[tokio::test]
    async fn store_is_usable_as_trait_object() {
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::new());
        store.set("fal", secret("k")).await.unwrap();
        let shared = Arc::clone(&store);
        let got = tokio::spawn(async move { shared.get("fal").await })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.unwrap().expose_secret(), "k");
    }

    #[tokio::test]
    async fn debug_output_never_contains_a_secret() {
        let store = MemoryStore::with_keys([("fal", "super-secret-value")]);
        let rendered = format!("{store:?}");
        assert!(!rendered.contains("super-secret-value"), "{rendered}");

        let key = store.get("fal").await.unwrap().unwrap();
        assert!(!format!("{key:?}").contains("super-secret-value"));
        let keyring = KeyringStore::new();
        assert!(!format!("{keyring:?}").contains("super-secret-value"));
    }

    #[tokio::test]
    async fn env_memory_store_preloads_test_keys() {
        let store = store_from_vars(vars(&[
            ("TOON_SECRET_STORE", "memory"),
            ("TOON_TEST_KEY_FAL", "fal-key"),
            ("TOON_TEST_KEY_OPENROUTER", "or-key"),
            ("TOON_TEST_KEY_EVEN_LABS", "dash-key"),
            ("TOON_TEST_KEY_EMPTY", ""),
            ("UNRELATED", "nope"),
        ]));
        assert_eq!(
            store.get("fal").await.unwrap().unwrap().expose_secret(),
            "fal-key"
        );
        assert_eq!(
            store
                .get("openrouter")
                .await
                .unwrap()
                .unwrap()
                .expose_secret(),
            "or-key"
        );
        // `_` in the variable name stands for `-` in the provider id.
        assert_eq!(
            store
                .get("even-labs")
                .await
                .unwrap()
                .unwrap()
                .expose_secret(),
            "dash-key"
        );
        assert!(store.get("empty").await.unwrap().is_none());
        assert!(store.get("elevenlabs").await.unwrap().is_none());
        assert!(store.get("unrelated").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn env_memory_store_ignores_test_keys_unless_memory_selected() {
        // Without TOON_SECRET_STORE=memory the keyring backend is chosen and the test keys are
        // never copied anywhere; we only check that building it does not touch the keychain.
        let store = store_from_vars(vars(&[("TOON_TEST_KEY_FAL", "fal-key")]));
        drop(store);
    }

    #[test]
    fn keyring_errors_map_without_leaking_bytes() {
        let unavailable = [
            keyring::Error::NoDefaultStore,
            keyring::Error::PlatformFailure("dbus down".into()),
            keyring::Error::NoStorageAccess("locked".into()),
        ];
        for err in unavailable {
            assert!(
                matches!(map_keyring_error(err), SecretStoreError::Unavailable(_)),
                "expected Unavailable"
            );
        }

        let bad = map_keyring_error(keyring::Error::BadEncoding(b"leaky-bytes".to_vec()));
        assert!(matches!(bad, SecretStoreError::Backend(_)));
        assert!(!bad.to_string().contains("leaky-bytes"));

        let bad = map_keyring_error(keyring::Error::BadDataFormat(
            b"leaky-bytes".to_vec(),
            "oops".into(),
        ));
        assert!(!bad.to_string().contains("leaky-bytes"));
    }

    /// Talks to the real OS keychain (needs a running Secret Service / Keychain / Credential
    /// Manager and may prompt the user): `cargo test -p tc-secrets -- --ignored`.
    #[tokio::test]
    #[ignore = "uses the real OS keychain"]
    async fn keyring_store_roundtrip() {
        let service = format!("toon-creator-test-{}", std::process::id());
        let store = KeyringStore::with_service(service);
        let provider = "test-provider";

        store.delete(provider).await.unwrap();
        assert!(store.get(provider).await.unwrap().is_none());

        store.set(provider, secret("keychain-value")).await.unwrap();
        let got = store.get(provider).await.unwrap().expect("key present");
        assert_eq!(got.expose_secret(), "keychain-value");

        store.delete(provider).await.unwrap();
        assert!(store.get(provider).await.unwrap().is_none());
        // Deleting again is not an error.
        store.delete(provider).await.unwrap();
    }
}
