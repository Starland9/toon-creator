//! Episodes on disk: `series/<…>/episodes/<slug>-<id8>/episode.json` and its folders
//! (data-model.md §1, contracts/project-format.md).
//!
//! ```text
//! episodes/<slug>-<id8>/
//! ├── episode.json
//! ├── takes/<shotId>/<kind>-<takeId>.<ext>
//! ├── media/        imported or generated music and sound effects
//! ├── render/       render intermediates (disposable)
//! └── exports/      <YYYYMMDD-HHMMSS>/{episode.mp4, cover.png, publication.txt}
//! ```
//!
//! Same rules as [`crate::series_repo`]: the folder name is fixed at creation, documents are
//! written atomically, a newer schema version is refused without touching the file, an older one
//! is migrated in memory and backed up on the next save, and asset paths are checked on load.
//! The repository does not validate the episode against the domain rules (a script being edited
//! is legitimately incomplete); the engine does, and serializes writes per episode
//! (contracts rule 8).

use std::borrow::Cow;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use tc_domain::{
    AssetPath, Episode, EpisodeId, EpisodeStage, MediaRef, SchemaVersion, ShotId, Timestamp,
};

use crate::document::{
    DocumentKind, Listing, MigrationStep, check_assets, create_dirs, create_new_dir, locate,
    read_document, subfolders, write_document,
};
use crate::error::StoreError;
use crate::paths::folder_name;
use crate::series_repo::{SERIES_FILE, SeriesHandle};
use crate::workspace::Workspace;

/// File name of an episode document.
pub const EPISODE_FILE: &str = "episode.json";

/// Version 0 never shipped: its upgrade is the identity (see `series_repo`).
fn upgrade_v0_to_v1(document: Value) -> Result<Value, String> {
    Ok(document)
}

const STEPS: &[MigrationStep] = &[upgrade_v0_to_v1];
const KIND: DocumentKind = DocumentKind { steps: STEPS };
const _: () = assert!(
    KIND.is_complete(),
    "SchemaVersion::CURRENT was bumped: add the migration step of episode.json"
);

/// An episode found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeHandle {
    /// The episode id.
    pub id: EpisodeId,
    /// The `<slug>-<id8>` folder name under the series' `episodes/`.
    pub folder: String,
    /// The absolute folder.
    pub dir: PathBuf,
}

impl EpisodeHandle {
    /// `<dir>/episode.json`.
    #[must_use]
    pub fn document_path(&self) -> PathBuf {
        self.dir.join(EPISODE_FILE)
    }

    /// `<dir>/takes/<shotId>`: the takes of a shot.
    #[must_use]
    pub fn takes_dir(&self, shot: ShotId) -> PathBuf {
        self.dir.join("takes").join(shot.to_string())
    }

    /// `<dir>/media`: music and sound effects of the episode.
    #[must_use]
    pub fn media_dir(&self) -> PathBuf {
        self.dir.join("media")
    }

    /// `<dir>/render`: render intermediates.
    #[must_use]
    pub fn render_dir(&self) -> PathBuf {
        self.dir.join("render")
    }

    /// `<dir>/exports`.
    #[must_use]
    pub fn exports_dir(&self) -> PathBuf {
        self.dir.join("exports")
    }
}

/// One line of the episode list of a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeSummary {
    /// The episode id.
    pub id: EpisodeId,
    /// The episode title.
    pub title: String,
    /// The folder name under `episodes/`.
    pub folder: String,
    /// Where the episode is in the pipeline.
    pub stage: EpisodeStage,
    /// The short summary kept as light memory of the series (may be empty).
    pub summary: String,
    /// When the episode was created.
    pub created_at: Timestamp,
    /// When the episode was last saved.
    pub updated_at: Timestamp,
}

/// Reads and writes the episodes of a workspace.
#[derive(Debug, Clone, Copy)]
pub struct EpisodeRepo<'a> {
    workspace: &'a Workspace,
}

impl<'a> EpisodeRepo<'a> {
    /// A repository over `workspace`.
    #[must_use]
    pub fn new(workspace: &'a Workspace) -> Self {
        Self { workspace }
    }

    fn episodes_root(&self, series: &SeriesHandle) -> Result<PathBuf, StoreError> {
        self.workspace
            .episodes_root(&series.folder)
            .map_err(|e| StoreError::invalid_path(&series.folder, e))
    }

    fn dir_of(&self, series: &SeriesHandle, folder: &str) -> Result<PathBuf, StoreError> {
        self.workspace
            .episode_dir(&series.folder, folder)
            .map_err(|e| StoreError::invalid_path(folder, e))
    }

    fn check_series(series: &SeriesHandle, episode: &Episode) -> Result<(), StoreError> {
        if episode.series_id == series.id {
            Ok(())
        } else {
            Err(StoreError::SeriesMismatch {
                expected: series.id,
                found: episode.series_id,
            })
        }
    }

    /// Creates the folder of a new episode (`<slug>-<id8>`, `takes/<shotId>/`, `media/`,
    /// `render/`, `exports/`) and writes `episode.json`. Dates are kept as given.
    ///
    /// # Errors
    ///
    /// * [`StoreError::SeriesMismatch`] when `episode.series_id` is not `series`;
    /// * [`StoreError::NotFound`] when the series folder does not exist;
    /// * [`StoreError::AlreadyExists`] when the episode folder exists (nothing is modified).
    pub fn create(
        &self,
        series: &SeriesHandle,
        episode: &Episode,
    ) -> Result<EpisodeHandle, StoreError> {
        Self::check_series(series, episode)?;
        let root = self.episodes_root(series)?;
        if !self
            .workspace
            .series_dir(&series.folder)
            .map_err(|e| StoreError::invalid_path(&series.folder, e))?
            .join(SERIES_FILE)
            .is_file()
        {
            return Err(StoreError::NotFound {
                what: format!("series folder {}", series.folder),
            });
        }
        create_dirs([root.clone()])?;
        let folder = folder_name(&episode.title, &episode.id.short());
        let dir = self.dir_of(series, &folder)?;
        create_new_dir(&dir)?;
        let handle = EpisodeHandle {
            id: episode.id,
            folder,
            dir,
        };
        let written = ensure_layout(&handle, episode)
            .and_then(|()| write_document(&handle.document_path(), &*current(episode)));
        if let Err(error) = written {
            // The folder was created by this call and holds nothing of value yet.
            let _ = fs::remove_dir_all(&handle.dir);
            return Err(error);
        }
        Ok(handle)
    }

    /// The episodes of `series`, oldest first (by creation date). A folder that cannot be read is
    /// skipped and reported in [`Listing::warnings`].
    pub fn list(&self, series: &SeriesHandle) -> Result<Listing<EpisodeSummary>, StoreError> {
        let folders = subfolders(&self.episodes_root(series)?)?;
        let mut listing = Listing::collect("episode", folders, |folder| {
            let episode = self.load(series, folder)?;
            Ok(EpisodeSummary {
                id: episode.id,
                title: episode.title,
                folder: folder.to_owned(),
                stage: episode.stage,
                summary: episode.summary,
                created_at: episode.created_at,
                updated_at: episode.updated_at,
            })
        });
        listing
            .items
            .sort_by(|a, b| (a.created_at, a.id).cmp(&(b.created_at, b.id)));
        Ok(listing)
    }

    /// The `summary` of the `n` most recently created episodes of `series` that have one, newest
    /// first. Episodes with a blank summary (not scripted yet) are skipped, so the result is what
    /// the script prompt can use as the light memory of the series.
    pub fn recent_summaries(
        &self,
        series: &SeriesHandle,
        n: usize,
    ) -> Result<Vec<String>, StoreError> {
        let mut episodes = self.list(series)?.items;
        episodes.reverse();
        Ok(episodes
            .into_iter()
            .filter(|e| !e.summary.trim().is_empty())
            .take(n)
            .map(|e| e.summary)
            .collect())
    }

    /// Finds the folder of the episode `id` in `series`.
    ///
    /// # Errors
    ///
    /// [`StoreError::NotFound`] when no folder holds this episode.
    pub fn find(&self, series: &SeriesHandle, id: EpisodeId) -> Result<EpisodeHandle, StoreError> {
        let root = self.episodes_root(series)?;
        match locate(&root, EPISODE_FILE, *id.as_uuid(), &id.short())? {
            Some(folder) => Ok(EpisodeHandle {
                id,
                dir: root.join(&folder),
                folder,
            }),
            None => Err(StoreError::NotFound {
                what: format!("episode {id}"),
            }),
        }
    }

    /// Loads the episode stored in `folder` (same errors as `SeriesRepo::load`; asset paths
    /// are relative to the episode folder).
    pub fn load(&self, series: &SeriesHandle, folder: &str) -> Result<Episode, StoreError> {
        let dir = self.dir_of(series, folder)?;
        let path = dir.join(EPISODE_FILE);
        let episode: Episode = read_document(&path, &KIND)?;
        check_assets(self.workspace, &path, &dir, episode_asset_paths(&episode))?;
        Ok(episode)
    }

    /// Loads the episode `id` of `series` wherever its folder is.
    pub fn load_by_id(&self, series: &SeriesHandle, id: EpisodeId) -> Result<Episode, StoreError> {
        self.load(series, &self.find(series, id)?.folder)
    }

    /// Writes `episode` back to its folder: stamps `updated_at` (also in the caller's copy),
    /// writes `episode.json` atomically and creates the `takes/<shotId>/` folders of new shots.
    /// The folder is never renamed. An older file is first copied to `episode.json.bak-v<N>`; a
    /// file from a newer version is refused and left untouched.
    ///
    /// # Errors
    ///
    /// * [`StoreError::SeriesMismatch`] when `episode.series_id` is not `series`;
    /// * [`StoreError::NotFound`] when the episode was never created.
    pub fn save(
        &self,
        series: &SeriesHandle,
        episode: &mut Episode,
    ) -> Result<EpisodeHandle, StoreError> {
        Self::check_series(series, episode)?;
        let handle = self.find(series, episode.id)?;
        let previous = episode.updated_at;
        episode.schema_version = SchemaVersion::CURRENT;
        episode.touch();
        if let Err(error) = write_document(&handle.document_path(), &*episode) {
            episode.updated_at = previous;
            return Err(error);
        }
        ensure_layout(&handle, episode)?;
        Ok(handle)
    }
}

/// `episode` with the current schema version, which is what a new document always carries.
fn current(episode: &Episode) -> Cow<'_, Episode> {
    if episode.schema_version == SchemaVersion::CURRENT {
        Cow::Borrowed(episode)
    } else {
        let mut copy = episode.clone();
        copy.schema_version = SchemaVersion::CURRENT;
        Cow::Owned(copy)
    }
}

/// Creates the folders of data-model.md §1 for `episode` (idempotent).
fn ensure_layout(handle: &EpisodeHandle, episode: &Episode) -> Result<(), StoreError> {
    let fixed = [
        handle.media_dir(),
        handle.render_dir(),
        handle.exports_dir(),
        handle.dir.join("takes"),
    ];
    let shots = episode.shots().iter().map(|shot| handle.takes_dir(shot.id));
    create_dirs(fixed.into_iter().chain(shots))
}

/// Every asset path that `episode.json` refers to (relative to the episode folder): the file of
/// every take, sound-effect cue assets and the music track.
///
/// The load-time path check (rule 4) sees exactly these paths; a test keeps this list in step
/// with the domain types.
#[must_use]
pub fn episode_asset_paths(episode: &Episode) -> Vec<&AssetPath> {
    let mut paths = Vec::new();
    for shot in episode.shots() {
        let takes = &shot.takes;
        paths.extend(
            [&takes.voice, &takes.keyframe, &takes.video, &takes.lipsync]
                .into_iter()
                .flatten()
                .map(|take| &take.file),
        );
        paths.extend(shot.sfx.iter().filter_map(|cue| media_path(&cue.asset)));
    }
    if let Some(music) = &episode.edit.music {
        paths.extend(media_path(&music.media));
    }
    paths
}

fn media_path(media: &MediaRef) -> Option<&AssetPath> {
    match media {
        MediaRef::Asset { path } => Some(path),
        MediaRef::Take { .. } => None,
    }
}
