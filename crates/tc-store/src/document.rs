//! Plumbing shared by the series and episode repositories: versioned JSON documents, folder
//! listing and lookup by id.
//!
//! # Schema versions (contracts/project-format.md rule 3)
//!
//! * a document with a **higher** `schemaVersion` than [`SchemaVersion::CURRENT`] is refused with
//!   [`StoreError::UnsupportedSchema`], on read and on write: the file is never modified;
//! * a document with a **lower** version is upgraded **in memory** when read, by running the
//!   [`MigrationStep`]s of its [`DocumentKind`]; the file itself is left alone. The next write
//!   first copies the old file to `<file>.bak-v<N>` (kept if it already exists, so the backup is
//!   always the oldest version), then rewrites the document at the current version.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_domain::{AssetPath, SchemaVersion};
use uuid::Uuid;

use crate::atomic::{write_atomic, write_json_atomic};
use crate::error::StoreError;
use crate::workspace::Workspace;

/// Upgrades the JSON of a document by one schema version (`N` → `N + 1`). It receives the whole
/// document and returns it modified; the `schemaVersion` field is updated by the caller.
pub(crate) type MigrationStep = fn(Value) -> Result<Value, String>;

/// A kind of versioned document stored in a folder.
pub(crate) struct DocumentKind {
    /// `steps[n]` upgrades a document of version `n` to version `n + 1`; so there is exactly one
    /// step per version below [`SchemaVersion::CURRENT`] (checked at compile time by the kinds).
    pub steps: &'static [MigrationStep],
}

impl DocumentKind {
    /// Compile-time guard: bumping `SchemaVersion::CURRENT` without adding the migration step.
    pub(crate) const fn is_complete(&self) -> bool {
        self.steps.len() == SchemaVersion::CURRENT.get() as usize
    }
}

/// What every document starts with: just enough to decide how to read it.
#[derive(Deserialize)]
struct VersionProbe {
    #[serde(rename = "schemaVersion", default)]
    schema_version: Option<u64>,
}

fn parse_error(path: &Path, source: serde_json::Error) -> StoreError {
    // `AssetPath` refuses `..`, absolute and malformed paths while deserializing: report those as
    // path errors (rule 4) rather than as generic JSON errors.
    if source.is_data() && source.to_string().starts_with("invalid asset path") {
        StoreError::invalid_path(path.display().to_string(), source)
    } else {
        StoreError::Parse {
            path: path.to_owned(),
            source,
        }
    }
}

/// The version found in `text`, refusing documents newer than this build. A missing
/// `schemaVersion` counts as the current version.
fn checked_version(path: &Path, text: &[u8]) -> Result<u32, StoreError> {
    let supported = SchemaVersion::CURRENT.get();
    let probe: VersionProbe = serde_json::from_slice(text).map_err(|e| parse_error(path, e))?;
    match probe.schema_version {
        None => Ok(supported),
        Some(found) => u32::try_from(found)
            .ok()
            .filter(|found| *found <= supported)
            .ok_or_else(|| StoreError::UnsupportedSchema {
                path: path.to_owned(),
                found,
                supported,
            }),
    }
}

/// Reads and parses the document at `path`, upgrading it in memory if it is older. Never writes.
pub(crate) fn read_document<T: DeserializeOwned>(
    path: &Path,
    kind: &DocumentKind,
) -> Result<T, StoreError> {
    let text = fs::read(path).map_err(|e| StoreError::io(path, e))?;
    let found = checked_version(path, &text)?;
    let current = SchemaVersion::CURRENT.get();
    if found == current {
        // The common case, parsed straight from the text so that errors carry line and column.
        return serde_json::from_slice(&text).map_err(|e| parse_error(path, e));
    }
    let mut value: Value = serde_json::from_slice(&text).map_err(|e| parse_error(path, e))?;
    for from in found..current {
        let step = kind.steps[from as usize];
        value = step(value).map_err(|reason| StoreError::Migration {
            path: path.to_owned(),
            from,
            reason,
        })?;
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("schemaVersion".to_owned(), Value::from(current));
    }
    serde_json::from_value(value).map_err(|e| parse_error(path, e))
}

/// `<file>.bak-v<N>`, next to `path`.
pub(crate) fn backup_path(path: &Path, version: u32) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".bak-v{version}"));
    path.with_file_name(name)
}

/// Atomically writes `value` to `path` as indented JSON, after the version checks and the backup
/// of an older document (see the module documentation).
pub(crate) fn write_document<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    match fs::read(path) {
        Ok(existing) => {
            let found = checked_version(path, &existing)?;
            if found < SchemaVersion::CURRENT.get() {
                let backup = backup_path(path, found);
                if !backup.exists() {
                    write_atomic(&backup, &existing).map_err(|e| StoreError::io(&backup, e))?;
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(StoreError::io(path, error)),
    }
    write_json_atomic(path, value).map_err(|source| StoreError::Write {
        path: path.to_owned(),
        source,
    })
}

/// Refuses asset paths that, once symbolic links are followed, leave the workspace (rule 4).
/// `doc` is the document that holds the paths and `base_dir` its folder.
pub(crate) fn check_assets<'a>(
    workspace: &Workspace,
    doc: &Path,
    base_dir: &Path,
    paths: impl IntoIterator<Item = &'a AssetPath>,
) -> Result<(), StoreError> {
    let unique: BTreeSet<&str> = paths.into_iter().map(AssetPath::as_str).collect();
    for path in unique {
        workspace
            .resolve_asset(base_dir, path)
            .map_err(|e| StoreError::invalid_path(path, format!("in {}: {e}", doc.display())))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Folders
// ---------------------------------------------------------------------------------------------

/// A folder that [`Listing`] could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListWarning {
    /// The folder name.
    pub folder: String,
    /// Why it was skipped.
    pub message: String,
}

/// The readable entries of a folder, plus the folders that had to be skipped. One damaged series
/// or episode never hides the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing<T> {
    /// The entries that could be read.
    pub items: Vec<T>,
    /// The folders that were skipped, sorted by folder name.
    pub warnings: Vec<ListWarning>,
}

impl<T> Listing<T> {
    /// Maps every folder of `folders` with `read`, collecting failures as warnings.
    pub(crate) fn collect(
        kind: &str,
        folders: Vec<String>,
        mut read: impl FnMut(&str) -> Result<T, StoreError>,
    ) -> Self {
        let mut items = Vec::new();
        let mut warnings = Vec::new();
        for folder in folders {
            match read(&folder) {
                Ok(item) => items.push(item),
                Err(error) => {
                    tracing::warn!(%folder, %error, "skipping unreadable {kind} folder");
                    warnings.push(ListWarning {
                        folder,
                        message: error.to_string(),
                    });
                }
            }
        }
        Self { items, warnings }
    }
}

/// The names of the real sub-folders of `root`, sorted. Symbolic links, plain files, hidden
/// folders (`.git`…) and names that are not valid UTF-8 are ignored; a missing `root` gives an empty list.
pub(crate) fn subfolders(root: &Path) -> Result<Vec<String>, StoreError> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(StoreError::io(root, error)),
    };
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| StoreError::io(root, e))?;
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if let (true, Ok(name)) = (is_dir, entry.file_name().into_string())
            && !name.starts_with('.')
        {
            folders.push(name);
        }
    }
    folders.sort();
    Ok(folders)
}

/// How many sub-folders of `root` hold a `file` document.
pub(crate) fn count_documents(root: &Path, file: &str) -> Result<usize, StoreError> {
    Ok(subfolders(root)?
        .iter()
        .filter(|folder| root.join(folder).join(file).is_file())
        .count())
}

/// Finds the folder under `root` whose `file` document has the given `id`.
///
/// Folders are named `<slug>-<id8>` and never renamed, so the folders ending in `-<short_id>` are
/// tried first; the others come next, which also finds a folder renamed by hand. Only the `id`
/// field is read, so documents of any schema version can be located.
pub(crate) fn locate(
    root: &Path,
    file: &str,
    id: Uuid,
    short_id: &str,
) -> Result<Option<String>, StoreError> {
    #[derive(Deserialize)]
    struct IdProbe {
        id: Uuid,
    }
    let suffix = format!("-{short_id}");
    let (likely, others): (Vec<_>, Vec<_>) = subfolders(root)?
        .into_iter()
        .partition(|folder| folder.ends_with(&suffix));
    Ok(likely.into_iter().chain(others).find(|folder| {
        fs::read(root.join(folder).join(file))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<IdProbe>(&bytes).ok())
            .is_some_and(|probe| probe.id == id)
    }))
}

/// Creates the folder `dir` (its parent must exist) and reports an existing one as
/// [`StoreError::AlreadyExists`].
pub(crate) fn create_new_dir(dir: &Path) -> Result<(), StoreError> {
    fs::create_dir(dir).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            StoreError::AlreadyExists {
                path: dir.to_owned(),
            }
        } else {
            StoreError::io(dir, error)
        }
    })
}

/// Creates every folder of `dirs` (and their parents).
pub(crate) fn create_dirs<I>(dirs: I) -> Result<(), StoreError>
where
    I: IntoIterator<Item = PathBuf>,
{
    for dir in dirs {
        fs::create_dir_all(&dir).map_err(|e| StoreError::io(&dir, e))?;
    }
    Ok(())
}
