//! The secrets audit (SC-006) and the fake API keys the tests use.
//!
//! API keys live only in the keychain. After an end-to-end run, [`secrets_audit`] walks a whole
//! directory (workspace, logs, exports) and fails when the value of a test key appears anywhere:
//! in a file's content (binary-safe, so media and the SQLite database are covered) or in a file or
//! folder name. Findings carry the path and the index of the needle, never the secret itself, so
//! a failing audit does not leak the (fake) key into the test output either.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use tc_secrets::{ENV_TEST_KEY_PREFIX, MemoryStore};

/// Fake fal key (`id:secret` shape).
pub const TEST_FAL_KEY: &str = "test-fal-key:secret";
/// Fake OpenRouter key (`sk-or-v1-` prefix).
pub const TEST_OPENROUTER_KEY: &str = "sk-or-v1-test0123456789abcdef0123456789abcdef";
/// Fake ElevenLabs key.
pub const TEST_ELEVENLABS_KEY: &str = "test-el-key";

/// Bytes read at a time while scanning a file.
const SCAN_CHUNK_BYTES: usize = 64 * 1024;

/// The three fake provider keys used across the tests. None of them is a real credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestKeys {
    /// fal.ai key.
    pub fal: &'static str,
    /// OpenRouter key.
    pub openrouter: &'static str,
    /// ElevenLabs key.
    pub elevenlabs: &'static str,
}

/// The fake keys of the tests.
pub fn test_keys() -> TestKeys {
    TestKeys {
        fal: TEST_FAL_KEY,
        openrouter: TEST_OPENROUTER_KEY,
        elevenlabs: TEST_ELEVENLABS_KEY,
    }
}

impl TestKeys {
    /// The three values, e.g. as the needles of [`secrets_audit`].
    pub fn all(&self) -> [&'static str; 3] {
        [self.fal, self.openrouter, self.elevenlabs]
    }

    /// `(provider id, key)` pairs, e.g. to preload a secret store.
    pub fn by_provider(&self) -> [(&'static str, &'static str); 3] {
        [
            ("fal", self.fal),
            ("openrouter", self.openrouter),
            ("elevenlabs", self.elevenlabs),
        ]
    }

    /// The `TOON_TEST_KEY_<PROVIDER>` environment variables that make
    /// `tc_secrets::from_env()` serve these keys from memory (together with
    /// `TOON_SECRET_STORE=memory`).
    pub fn env_pairs(&self) -> Vec<(String, String)> {
        self.by_provider()
            .into_iter()
            .map(|(provider, key)| {
                let name = provider.to_ascii_uppercase().replace('-', "_");
                (format!("{ENV_TEST_KEY_PREFIX}{name}"), key.to_owned())
            })
            .collect()
    }
}

/// An in-memory secret store holding the three fake keys.
pub fn test_secret_store() -> MemoryStore {
    MemoryStore::with_keys(test_keys().by_provider())
}

/// One place where a needle was found. The secret itself is deliberately not stored.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    /// The file or folder whose content or name contains the needle.
    pub path: PathBuf,
    /// Index of the needle in the slice given to [`secrets_audit`].
    pub needle_index: usize,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: contains secret #{} (value not shown)",
            self.path.display(),
            self.needle_index
        )
    }
}

/// Scans every file under `root` (recursively, hidden files included) and every file and folder
/// name for each of the `needles`.
///
/// * Content is searched byte for byte, so binary files are covered, including matches that
///   straddle the internal read buffer.
/// * Symbolic links are not followed (their own name is checked): a link cannot make the audit
///   loop or wander outside the tree.
/// * Empty needles are ignored.
/// * `root` may also be a single file (only its content is scanned).
/// * Findings are sorted by path, then needle; a path/needle pair is reported once.
///
/// # Panics
/// When `root` does not exist or something under it cannot be read: an audit that could not look
/// must not pass.
pub fn secrets_audit(root: &Path, needles: &[&str]) -> Result<(), Vec<Finding>> {
    let needles: Vec<(usize, &[u8])> = needles
        .iter()
        .enumerate()
        .filter(|(_, needle)| !needle.is_empty())
        .map(|(index, needle)| (index, needle.as_bytes()))
        .collect();
    let root_meta = fs::metadata(root).unwrap_or_else(|e| {
        panic!(
            "secrets_audit: {} does not exist or cannot be read: {e}",
            root.display()
        )
    });

    let mut findings = Vec::new();
    if root_meta.is_file() {
        record(&mut findings, root, scan_content(root, &needles, &[]));
    } else {
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in read_dir_or_panic(&dir) {
                let path = entry.path();
                let name_hits = needles_in(entry.file_name().as_encoded_bytes(), &needles);
                let file_type = entry.file_type().unwrap_or_else(|e| {
                    panic!("secrets_audit: cannot inspect {}: {e}", path.display())
                });
                if file_type.is_dir() {
                    pending.push(path.clone());
                } else if file_type.is_file() {
                    record(
                        &mut findings,
                        &path,
                        scan_content(&path, &needles, &name_hits),
                    );
                }
                record(&mut findings, &path, name_hits);
            }
        }
    }

    findings.sort();
    if findings.is_empty() {
        Ok(())
    } else {
        Err(findings)
    }
}

fn record(findings: &mut Vec<Finding>, path: &Path, needle_indexes: Vec<usize>) {
    findings.extend(needle_indexes.into_iter().map(|needle_index| Finding {
        path: path.to_path_buf(),
        needle_index,
    }));
}

fn read_dir_or_panic(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    let display = dir.display().to_string();
    fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("secrets_audit: cannot list {display}: {e}"))
        .map(move |entry| {
            entry.unwrap_or_else(|e| panic!("secrets_audit: cannot list {display}: {e}"))
        })
}

/// Indexes of the needles contained in `haystack`.
fn needles_in(haystack: &[u8], needles: &[(usize, &[u8])]) -> Vec<usize> {
    needles
        .iter()
        .filter(|(_, needle)| contains(haystack, needle))
        .map(|(index, _)| *index)
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Indexes of the needles found in the content of `path`, except those in `skip` (already
/// reported for this entry). Reads in chunks, keeping the last `longest needle - 1` bytes of each
/// chunk so a match cannot hide on a boundary.
fn scan_content(path: &Path, needles: &[(usize, &[u8])], skip: &[usize]) -> Vec<usize> {
    let wanted: Vec<(usize, &[u8])> = needles
        .iter()
        .filter(|(index, _)| !skip.contains(index))
        .copied()
        .collect();
    let Some(longest) = wanted.iter().map(|(_, needle)| needle.len()).max() else {
        return Vec::new();
    };
    let mut file = fs::File::open(path)
        .unwrap_or_else(|e| panic!("secrets_audit: cannot open {}: {e}", path.display()));
    let mut found: Vec<usize> = Vec::new();
    let mut chunk = vec![0_u8; SCAN_CHUNK_BYTES];
    let mut window: Vec<u8> = Vec::with_capacity(SCAN_CHUNK_BYTES + longest);
    loop {
        let read = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => panic!("secrets_audit: cannot read {}: {e}", path.display()),
        };
        window.extend_from_slice(&chunk[..read]);
        for (index, needle) in &wanted {
            if !found.contains(index) && contains(&window, needle) {
                found.push(*index);
            }
        }
        let excess = window.len().saturating_sub(longest - 1);
        window.drain(..excess);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tc_secrets::SecretStore;

    const KEY: &str = "sk-or-v1-planted-0123456789abcdef";
    const OTHER: &str = "test-el-key-planted";

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("series/mr-lonely/episodes/e1/takes")).unwrap();
        fs::write(dir.path().join("settings.json"), r#"{"schemaVersion":1}"#).unwrap();
        fs::write(
            dir.path()
                .join("series/mr-lonely/episodes/e1/takes/clip.bin"),
            [0_u8, 159, 146, 150, 255, 254, 0, 1, 2],
        )
        .unwrap();
        dir
    }

    fn names(findings: &[Finding], root: &Path) -> Vec<(String, usize)> {
        findings
            .iter()
            .map(|f| {
                let relative = f.path.strip_prefix(root).unwrap_or(&f.path);
                (
                    relative.to_string_lossy().replace('\\', "/"),
                    f.needle_index,
                )
            })
            .collect()
    }

    #[test]
    fn a_clean_tree_passes() {
        let dir = tree();
        assert_eq!(secrets_audit(dir.path(), &[KEY, OTHER]), Ok(()));
    }

    #[test]
    fn an_empty_directory_and_no_needle_pass() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(secrets_audit(dir.path(), &[KEY]), Ok(()));
        let dir = tree();
        assert_eq!(secrets_audit(dir.path(), &[]), Ok(()));
    }

    #[test]
    fn a_key_in_a_nested_file_is_found_with_its_needle_index() {
        let dir = tree();
        let nested = dir.path().join("series/mr-lonely/episodes/e1/job.log");
        fs::write(
            &nested,
            format!("POST /x\nAuthorization: Bearer {KEY}\nok\n"),
        )
        .unwrap();

        let findings = secrets_audit(dir.path(), &[OTHER, KEY]).unwrap_err();

        assert_eq!(
            names(&findings, dir.path()),
            [("series/mr-lonely/episodes/e1/job.log".to_owned(), 1)]
        );
    }

    #[test]
    fn a_key_inside_binary_data_is_found() {
        let dir = tree();
        let mut blob = vec![0_u8, 255, 254, 0, 128];
        blob.extend_from_slice(KEY.as_bytes());
        blob.extend_from_slice(&[0, 0, 159, 146, 150]);
        fs::write(dir.path().join("series/export.mp4"), blob).unwrap();

        let findings = secrets_audit(dir.path(), &[KEY]).unwrap_err();

        assert_eq!(
            names(&findings, dir.path()),
            [("series/export.mp4".to_owned(), 0)]
        );
    }

    #[test]
    fn a_key_in_a_file_name_is_found() {
        let dir = tree();
        fs::write(dir.path().join(format!("export-{KEY}.txt")), "harmless").unwrap();

        let findings = secrets_audit(dir.path(), &[KEY]).unwrap_err();

        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].needle_index, 0);
        assert!(findings[0].path.ends_with(format!("export-{KEY}.txt")));
    }

    #[test]
    fn a_key_in_a_directory_name_is_found() {
        let dir = tree();
        fs::create_dir_all(dir.path().join(format!("cache/{OTHER}"))).unwrap();
        fs::write(
            dir.path().join(format!("cache/{OTHER}/inner.txt")),
            "harmless",
        )
        .unwrap();

        let findings = secrets_audit(dir.path(), &[KEY, OTHER]).unwrap_err();

        assert_eq!(
            names(&findings, dir.path()),
            [(format!("cache/{OTHER}"), 1)],
            "the folder is reported once, its harmless content is not"
        );
    }

    #[test]
    fn a_hidden_file_is_scanned_too() {
        let dir = tree();
        fs::write(dir.path().join(".env"), format!("FAL_KEY={KEY}\n")).unwrap();
        let findings = secrets_audit(dir.path(), &[KEY]).unwrap_err();
        assert_eq!(names(&findings, dir.path()), [(".env".to_owned(), 0)]);
    }

    #[test]
    fn every_needle_and_every_file_is_reported_in_a_stable_order() {
        let dir = tree();
        fs::write(dir.path().join("b.txt"), format!("{OTHER} and {KEY}")).unwrap();
        fs::write(dir.path().join("a.txt"), KEY).unwrap();

        let findings = secrets_audit(dir.path(), &[KEY, OTHER]).unwrap_err();

        assert_eq!(
            names(&findings, dir.path()),
            [
                ("a.txt".to_owned(), 0),
                ("b.txt".to_owned(), 0),
                ("b.txt".to_owned(), 1)
            ]
        );
    }

    #[test]
    fn a_name_and_content_match_of_the_same_needle_is_reported_once() {
        let dir = tree();
        fs::write(dir.path().join(format!("{KEY}.txt")), KEY).unwrap();
        let findings = secrets_audit(dir.path(), &[KEY]).unwrap_err();
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn a_key_straddling_the_read_buffer_boundary_is_found() {
        let dir = tree();
        for shift in [0, 1, KEY.len() / 2, KEY.len() - 1, KEY.len()] {
            let mut data = vec![b'.'; SCAN_CHUNK_BYTES - shift];
            data.extend_from_slice(KEY.as_bytes());
            data.extend(std::iter::repeat_n(b'.', 3 * SCAN_CHUNK_BYTES));
            let file = dir.path().join(format!("big-{shift}.dat"));
            fs::write(&file, data).unwrap();

            let findings = secrets_audit(&file, &[KEY]).unwrap_err();

            assert_eq!(findings.len(), 1, "shift {shift}");
            fs::remove_file(&file).unwrap();
        }
    }

    #[test]
    fn an_empty_needle_matches_nothing() {
        let dir = tree();
        assert_eq!(secrets_audit(dir.path(), &[""]), Ok(()));
    }

    #[test]
    fn findings_never_print_the_secret() {
        let dir = tree();
        fs::write(dir.path().join("leak.txt"), KEY).unwrap();
        let findings = secrets_audit(dir.path(), &[KEY]).unwrap_err();
        let shown = format!("{findings:?} / {}", findings[0]);
        assert!(!shown.contains(KEY), "{shown}");
        assert!(shown.contains("leak.txt"), "{shown}");
    }

    #[test]
    #[should_panic(expected = "does not exist")]
    fn auditing_a_missing_directory_panics_instead_of_passing_vacuously() {
        let dir = tempfile::tempdir().unwrap();
        let _ = secrets_audit(&dir.path().join("typo"), &[KEY]);
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_followed() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), KEY).unwrap();
        let dir = tree();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link-out")).unwrap();
        // A link back to the root would loop forever if followed.
        std::os::unix::fs::symlink(dir.path(), dir.path().join("series/loop")).unwrap();

        assert_eq!(secrets_audit(dir.path(), &[KEY]), Ok(()));
    }

    #[test]
    fn the_three_test_keys_have_the_expected_shapes() {
        let keys = test_keys();
        assert_eq!(keys.fal, "test-fal-key:secret");
        assert!(
            keys.openrouter.starts_with("sk-or-v1-test"),
            "{}",
            keys.openrouter
        );
        assert_eq!(keys.elevenlabs, "test-el-key");
        assert_eq!(keys.all(), [keys.fal, keys.openrouter, keys.elevenlabs]);
        assert_eq!(
            keys.by_provider(),
            [
                ("fal", keys.fal),
                ("openrouter", keys.openrouter),
                ("elevenlabs", keys.elevenlabs)
            ]
        );
    }

    #[test]
    fn env_pairs_follow_the_secret_store_convention() {
        let keys = test_keys();
        assert_eq!(
            keys.env_pairs(),
            [
                ("TOON_TEST_KEY_FAL".to_owned(), keys.fal.to_owned()),
                (
                    "TOON_TEST_KEY_OPENROUTER".to_owned(),
                    keys.openrouter.to_owned()
                ),
                (
                    "TOON_TEST_KEY_ELEVENLABS".to_owned(),
                    keys.elevenlabs.to_owned()
                ),
            ]
        );
        for (name, _) in keys.env_pairs() {
            assert!(name.starts_with(tc_secrets::ENV_TEST_KEY_PREFIX), "{name}");
        }
    }

    #[tokio::test]
    async fn the_test_secret_store_holds_the_three_keys() {
        use secrecy::ExposeSecret;
        let store = test_secret_store();
        let keys = test_keys();
        for (provider, key) in keys.by_provider() {
            let stored = store.get(provider).await.unwrap().expect("a key");
            assert_eq!(stored.expose_secret(), key);
        }
    }
}
