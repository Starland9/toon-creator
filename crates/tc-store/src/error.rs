//! Errors of the series and episode repositories.

use std::io;
use std::path::{Path, PathBuf};

use tc_domain::SeriesId;

use crate::atomic::AtomicWriteError;

/// Failure to read, write or list a series or an episode.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A file system operation failed.
    #[error("{path}: {source}")]
    Io {
        /// What was being accessed.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// The series, episode or document does not exist.
    #[error("{what} not found")]
    NotFound {
        /// What was looked up (a path or an id).
        what: String,
    },
    /// Creating something that already exists (the existing one is left untouched).
    #[error("{path} already exists")]
    AlreadyExists {
        /// The existing folder.
        path: PathBuf,
    },
    /// The document is not valid JSON for its type (hand-edited or damaged file).
    #[error("{path} is not a valid document: {source}")]
    Parse {
        /// The document.
        path: PathBuf,
        /// The underlying error (carries the line and column).
        source: serde_json::Error,
    },
    /// The document was written by a newer version of the application (contracts rule 3). The
    /// file is left untouched, and never overwritten.
    #[error("{path} has schema version {found}, newer than the supported version {supported}")]
    UnsupportedSchema {
        /// The document (left untouched).
        path: PathBuf,
        /// Version found in the file.
        found: u64,
        /// Highest version this build understands.
        supported: u32,
    },
    /// An upgrade step from an older schema version failed.
    #[error("cannot migrate {path} from schema version {from}: {reason}")]
    Migration {
        /// The document (left untouched).
        path: PathBuf,
        /// Version found in the file.
        from: u32,
        /// Why the step failed.
        reason: String,
    },
    /// A folder name or an asset path is absolute, contains `..`, or (after following symbolic
    /// links) leaves the workspace (contracts rule 4). `path` is the rejected path, or the
    /// document that holds it when only the document is known.
    #[error("invalid path {path:?}: {reason}")]
    InvalidPath {
        /// The rejected path.
        path: String,
        /// Why it was rejected.
        reason: String,
    },
    /// The episode belongs to another series than the one it is written to.
    #[error("the episode belongs to series {found}, not to series {expected}")]
    SeriesMismatch {
        /// The series the episode is stored in.
        expected: SeriesId,
        /// The series named by `Episode.series_id`.
        found: SeriesId,
    },
    /// A document could not be written.
    #[error("cannot write {path}: {source}")]
    Write {
        /// The document.
        path: PathBuf,
        /// The underlying error.
        source: AtomicWriteError,
    },
}

impl StoreError {
    pub(crate) fn io(path: &Path, source: io::Error) -> Self {
        if source.kind() == io::ErrorKind::NotFound {
            Self::NotFound {
                what: path.display().to_string(),
            }
        } else {
            Self::Io {
                path: path.to_owned(),
                source,
            }
        }
    }

    pub(crate) fn invalid_path(path: impl Into<String>, reason: impl ToString) -> Self {
        Self::InvalidPath {
            path: path.into(),
            reason: reason.to_string(),
        }
    }
}
