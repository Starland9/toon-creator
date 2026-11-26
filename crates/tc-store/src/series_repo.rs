//! Series on disk: `series/<slug>-<id8>/series.json` and its folders (data-model.md §1,
//! contracts/project-format.md).
//!
//! ```text
//! series/<slug>-<id8>/
//! ├── series.json
//! ├── characters/<characterId>/            reference images `ref-NN.<ext>`
//! │   └── voice-samples/                   cloning samples
//! ├── sets/<setId>/                        decor reference images
//! ├── branding/  style/  music/
//! └── episodes/                            see [`crate::episode_repo`]
//! ```
//!
//! The folder name is built once, at creation, and never changes (rule 6): renaming a series only
//! changes `series.json`. A series is found again by its id (the folder name ends with the first
//! 8 characters of the id; a folder renamed by hand is still found by scanning).
//!
//! The repository does not validate the documents against the domain rules
//! (`Series::validate`): a series being built in the UI is legitimately incomplete (a character
//! without a reference image yet). Callers validate where it matters, before a generation.

use std::borrow::Cow;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use tc_domain::{
    AssetPath, CharacterId, SchemaVersion, Series, SeriesId, SetId, Timestamp, VoiceAssignment,
    VoiceOrigin,
};

use crate::document::{
    DocumentKind, Listing, MigrationStep, check_assets, count_documents, create_dirs,
    create_new_dir, locate, read_document, subfolders, write_document,
};
use crate::episode_repo::EPISODE_FILE;
use crate::error::StoreError;
use crate::paths::folder_name;
use crate::workspace::Workspace;

/// File name of a series document.
pub const SERIES_FILE: &str = "series.json";

/// Version 0 never shipped: its upgrade is the identity. The step exists so that the migration
/// path (in-memory upgrade, `series.json.bak-v0` on the next save) is exercised by tests and ready
/// for the first real schema change, which adds its step here.
fn upgrade_v0_to_v1(document: Value) -> Result<Value, String> {
    Ok(document)
}

const STEPS: &[MigrationStep] = &[upgrade_v0_to_v1];
const KIND: DocumentKind = DocumentKind { steps: STEPS };
const _: () = assert!(
    KIND.is_complete(),
    "SchemaVersion::CURRENT was bumped: add the migration step of series.json"
);

/// A series found on disk: its id, its folder name and the absolute path of its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesHandle {
    /// The series id.
    pub id: SeriesId,
    /// The `<slug>-<id8>` folder name under `series/`.
    pub folder: String,
    /// The absolute folder.
    pub dir: PathBuf,
}

impl SeriesHandle {
    /// `<dir>/series.json`.
    #[must_use]
    pub fn document_path(&self) -> PathBuf {
        self.dir.join(SERIES_FILE)
    }

    /// `<dir>/characters/<characterId>`: the reference images of a character.
    #[must_use]
    pub fn character_dir(&self, id: CharacterId) -> PathBuf {
        self.dir.join("characters").join(id.to_string())
    }

    /// `<dir>/characters/<characterId>/voice-samples`: the voice cloning samples.
    #[must_use]
    pub fn voice_samples_dir(&self, id: CharacterId) -> PathBuf {
        self.character_dir(id).join("voice-samples")
    }

    /// `<dir>/sets/<setId>`: the reference images of a set.
    #[must_use]
    pub fn set_dir(&self, id: SetId) -> PathBuf {
        self.dir.join("sets").join(id.to_string())
    }

    /// `<dir>/branding`: logo, intro, end card and branding audio.
    #[must_use]
    pub fn branding_dir(&self) -> PathBuf {
        self.dir.join("branding")
    }

    /// `<dir>/style`: the visual style images.
    #[must_use]
    pub fn style_dir(&self) -> PathBuf {
        self.dir.join("style")
    }

    /// `<dir>/music`: the background music of the series.
    #[must_use]
    pub fn music_dir(&self) -> PathBuf {
        self.dir.join("music")
    }

    /// `<dir>/episodes`.
    #[must_use]
    pub fn episodes_dir(&self) -> PathBuf {
        self.dir.join("episodes")
    }
}

/// One line of the series list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesSummary {
    /// The series id.
    pub id: SeriesId,
    /// The series name.
    pub name: String,
    /// The folder name under `series/`.
    pub folder: String,
    /// When the series was last saved.
    pub updated_at: Timestamp,
    /// Number of episodes on disk.
    pub episode_count: usize,
}

/// Reads and writes the series of a workspace.
#[derive(Debug, Clone, Copy)]
pub struct SeriesRepo<'a> {
    workspace: &'a Workspace,
}

impl<'a> SeriesRepo<'a> {
    /// A repository over `workspace`.
    #[must_use]
    pub fn new(workspace: &'a Workspace) -> Self {
        Self { workspace }
    }

    fn dir_of(&self, folder: &str) -> Result<PathBuf, StoreError> {
        self.workspace
            .series_dir(folder)
            .map_err(|e| StoreError::invalid_path(folder, e))
    }

    /// Creates the folder of a new series (`<slug>-<id8>` and the layout of data-model.md §1) and
    /// writes `series.json`. `created_at`/`updated_at` are kept as given.
    ///
    /// # Errors
    ///
    /// [`StoreError::AlreadyExists`] when the folder exists (nothing is modified).
    pub fn create(&self, series: &Series) -> Result<SeriesHandle, StoreError> {
        let folder = folder_name(&series.name, &series.id.short());
        let dir = self.dir_of(&folder)?;
        create_new_dir(&dir)?;
        let handle = SeriesHandle {
            id: series.id,
            folder,
            dir,
        };
        let written = ensure_layout(&handle, series)
            .and_then(|()| write_document(&handle.document_path(), &*current(series)));
        if let Err(error) = written {
            // The folder was created by this call and holds nothing of value yet.
            let _ = fs::remove_dir_all(&handle.dir);
            return Err(error);
        }
        Ok(handle)
    }

    /// The series of the workspace, sorted by name (case-insensitive). A folder that cannot be
    /// read (damaged JSON, newer schema, missing `series.json`…) is skipped and reported in
    /// [`Listing::warnings`].
    pub fn list(&self) -> Result<Listing<SeriesSummary>, StoreError> {
        let folders = subfolders(&self.workspace.series_root())?;
        let mut listing = Listing::collect("series", folders, |folder| self.summarize(folder));
        listing
            .items
            .sort_by(|a, b| (a.name.to_lowercase(), a.id).cmp(&(b.name.to_lowercase(), b.id)));
        Ok(listing)
    }

    fn summarize(&self, folder: &str) -> Result<SeriesSummary, StoreError> {
        let series = self.load(folder)?;
        let episodes = self
            .workspace
            .episodes_root(folder)
            .map_err(|e| StoreError::invalid_path(folder, e))?;
        Ok(SeriesSummary {
            id: series.id,
            name: series.name,
            folder: folder.to_owned(),
            updated_at: series.updated_at,
            episode_count: count_documents(&episodes, EPISODE_FILE)?,
        })
    }

    /// Finds the folder of the series `id`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] when no folder holds this series.
    pub fn find(&self, id: SeriesId) -> Result<SeriesHandle, StoreError> {
        let root = self.workspace.series_root();
        match locate(&root, SERIES_FILE, *id.as_uuid(), &id.short())? {
            Some(folder) => Ok(SeriesHandle {
                id,
                dir: root.join(&folder),
                folder,
            }),
            None => Err(StoreError::NotFound {
                what: format!("series {id}"),
            }),
        }
    }

    /// Loads the series stored in `folder`.
    ///
    /// # Errors
    ///
    /// * [`StoreError::NotFound`] without `series.json`;
    /// * [`StoreError::UnsupportedSchema`] when written by a newer version (file untouched);
    /// * [`StoreError::InvalidPath`] when an asset path is absolute, contains `..`, or resolves
    ///   (through symbolic links) outside the workspace;
    /// * [`StoreError::Parse`] for damaged JSON.
    pub fn load(&self, folder: &str) -> Result<Series, StoreError> {
        let dir = self.dir_of(folder)?;
        let path = dir.join(SERIES_FILE);
        let series: Series = read_document(&path, &KIND)?;
        check_assets(self.workspace, &path, &dir, series_asset_paths(&series))?;
        Ok(series)
    }

    /// Loads the series `id` wherever its folder is.
    pub fn load_by_id(&self, id: SeriesId) -> Result<Series, StoreError> {
        self.load(&self.find(id)?.folder)
    }

    /// Writes `series` back to its folder: stamps `updated_at` (also in the caller's copy),
    /// writes `series.json` atomically and creates the folders of new characters and sets. The
    /// folder is never renamed. An older file is first copied to `series.json.bak-v<N>`; a file
    /// from a newer version is refused and left untouched.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] when the series was never created.
    pub fn save(&self, series: &mut Series) -> Result<SeriesHandle, StoreError> {
        let handle = self.find(series.id)?;
        let previous = series.updated_at;
        series.schema_version = SchemaVersion::CURRENT;
        series.touch();
        let written = write_document(&handle.document_path(), &*series);
        if let Err(error) = written {
            series.updated_at = previous;
            return Err(error);
        }
        ensure_layout(&handle, series)?;
        Ok(handle)
    }
}

/// `series` with the current schema version, which is what a new document always carries.
fn current(series: &Series) -> Cow<'_, Series> {
    if series.schema_version == SchemaVersion::CURRENT {
        Cow::Borrowed(series)
    } else {
        let mut copy = series.clone();
        copy.schema_version = SchemaVersion::CURRENT;
        Cow::Owned(copy)
    }
}

/// Creates the folders of data-model.md §1 for `series` (idempotent).
fn ensure_layout(handle: &SeriesHandle, series: &Series) -> Result<(), StoreError> {
    let fixed = [
        handle.branding_dir(),
        handle.style_dir(),
        handle.music_dir(),
        handle.episodes_dir(),
        handle.dir.join("characters"),
        handle.dir.join("sets"),
    ];
    let characters = series
        .characters
        .iter()
        .map(|c| handle.voice_samples_dir(c.id));
    let sets = series.sets.iter().map(|s| handle.set_dir(s.id));
    create_dirs(fixed.into_iter().chain(characters).chain(sets))
}

/// Every asset path that `series.json` refers to (relative to the series folder).
///
/// The load-time path check (rule 4) sees exactly these paths; a test keeps this list in step
/// with the domain types.
#[must_use]
pub fn series_asset_paths(series: &Series) -> Vec<&AssetPath> {
    let mut paths: Vec<&AssetPath> = series.style.images.iter().collect();
    for character in &series.characters {
        paths.extend(&character.reference_images);
        if let Some(VoiceAssignment {
            origin: VoiceOrigin::Cloned { consent },
            ..
        }) = &character.voice
        {
            paths.extend(&consent.sample_files);
        }
    }
    for set in &series.sets {
        paths.extend(&set.reference_images);
    }
    if let Some(branding) = &series.branding {
        paths.extend(branding.logo.iter().map(|logo| &logo.image));
        for card in branding
            .intro
            .iter()
            .map(|i| (&i.media, &i.audio))
            .chain(branding.end_card.iter().map(|e| (&e.media, &e.audio)))
        {
            paths.push(card.0);
            paths.extend(card.1.iter().map(|clip| &clip.file));
        }
        paths.extend(&branding.audio_files);
    }
    paths.extend(series.background_music.iter().map(|music| &music.file));
    paths
}
