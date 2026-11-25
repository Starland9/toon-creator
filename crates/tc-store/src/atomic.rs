//! Atomic file writes (contracts/project-format.md rule 2).
//!
//! A file is never written in place: the content goes to `<name>.tmp-<uuid>` in the **same
//! directory**, is flushed to disk (`fsync`), then renamed over the final name. On unix the
//! directory is fsynced too so that the rename itself survives a power cut. A reader therefore
//! sees either the old complete file or the new complete file, never a torn one.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use serde::Serialize;
use uuid::Uuid;

/// Failure of [`write_json_atomic`].
#[derive(Debug, thiserror::Error)]
pub enum AtomicWriteError {
    /// The value could not be turned into JSON.
    #[error("cannot serialize JSON: {0}")]
    Serialize(#[from] serde_json::Error),
    /// The file could not be written.
    #[error("cannot write file: {0}")]
    Io(#[from] io::Error),
}

/// Writes `contents` to `path` atomically. The parent directory must exist.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomic_with(path, |file| file.write_all(contents))
}

/// Like [`write_atomic`], but the caller streams the content (downloads, large copies) into the
/// temporary file. If `write` fails, the final file is left untouched and the temporary file is
/// removed.
pub fn write_atomic_with<F>(path: &Path, write: F) -> io::Result<()>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut tmp_name: OsString = name.to_owned();
    tmp_name.push(format!(".tmp-{}", Uuid::now_v7().simple()));
    let tmp = parent.join(tmp_name);

    let written = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        write(&mut file)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if let Err(error) = written {
        // Best effort: the temporary file is garbage whatever happened.
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    sync_dir(parent)
}

/// Serializes `value` as indented JSON (2 spaces, trailing newline, contracts rule 1).
pub fn json_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Serializes `value` as indented JSON and writes it atomically to `path`.
pub fn write_json_atomic<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
) -> Result<(), AtomicWriteError> {
    let bytes = json_bytes(value)?;
    write_atomic(path, &bytes)?;
    Ok(())
}

/// Flushes the directory entry of a renamed file (unix only; Windows has no equivalent).
#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    match File::open(dir).and_then(|handle| handle.sync_all()) {
        // Some filesystems refuse to fsync a directory: nothing more can be done there.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            Ok(())
        }
        other => other,
    }
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn creates_a_new_file_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("series.json");
        write_atomic(&path, b"hello").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        assert_eq!(entries(dir.path()), ["series.json"]);
    }

    #[test]
    fn replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        fs::write(&path, "old content that is longer").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(entries(dir.path()), ["a.json"]);
    }

    #[test]
    fn a_failing_writer_keeps_the_old_file_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        fs::write(&path, "precious").unwrap();
        let result = write_atomic_with(&path, |file| {
            file.write_all(b"half of the new con")?;
            Err(io::Error::other("disk full"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "precious");
        assert_eq!(entries(dir.path()), ["a.json"]);
    }

    #[test]
    fn a_failing_writer_does_not_create_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.bin");
        let result = write_atomic_with(&path, |_| Err(io::Error::other("boom")));
        assert!(result.is_err());
        assert!(entries(dir.path()).is_empty());
    }

    #[test]
    fn temporary_file_lives_in_the_same_directory_during_the_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("episode.json");
        write_atomic_with(&path, |file| {
            let during = entries(dir.path());
            assert_eq!(during.len(), 1);
            assert!(during[0].starts_with("episode.json.tmp-"), "{during:?}");
            file.write_all(b"x")
        })
        .unwrap();
        assert_eq!(entries(dir.path()), ["episode.json"]);
    }

    #[test]
    fn missing_parent_directory_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope").join("a.json");
        assert!(write_atomic(&path, b"x").is_err());
    }

    #[test]
    fn path_without_file_name_is_rejected() {
        let error = write_atomic(Path::new("/"), b"x").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn json_is_indented_with_two_spaces_and_ends_with_a_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        write_json_atomic(&path, &json!({"schemaVersion": 1, "tags": ["a"]})).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "{\n  \"schemaVersion\": 1,\n  \"tags\": [\n    \"a\"\n  ]\n}\n"
        );
    }

    #[test]
    fn concurrent_writers_never_leave_a_torn_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("race.json");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let body = format!("{i}").repeat(10_000);
                    for _ in 0..20 {
                        write_atomic(&path, body.as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.len(), 10_000);
        assert!(text.bytes().all(|b| b == text.as_bytes()[0]));
        assert_eq!(entries(dir.path()), ["race.json"]);
    }
}
