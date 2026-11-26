//! The model catalog of an engine, which can be loaded again while the application runs (US8,
//! SC-009): [`Engine::reload_catalog`] reads `<workspace>/catalog.override.json` again and the
//! next call of [`Engine::catalog`] sees the result.
//!
//! # Why a chain of generations
//!
//! [`Engine::catalog`] has always returned `&Catalog`, and the pipeline, the job runner and the
//! tests hold on to what it gives (`let model = engine.catalog().get(..)?;` then use `model`
//! further down, or return a reference out of a closure). Returning a guard (an `Arc<Catalog>`)
//! would break every one of those call sites. So a reload does not replace the catalog: it
//! **appends** a new generation after the current one, and readers always take the last one.
//!
//! * a reader is never blocked and never sees a half-built catalog: a generation is complete
//!   before it is linked (`OnceLock` publishes it with release/acquire ordering);
//! * a reference taken before a reload stays valid (it points to the generation it was taken
//!   from, which lives as long as the engine) and is consistent: one catalog, not a mix;
//! * a reload that finds exactly what is already loaded appends nothing, so only a real change
//!   of the file costs memory (a few tens of kilobytes, freed when the engine is dropped).
//!
//! Finding the last generation walks the chain: its length is the number of times the file really
//! changed during this run, i.e. a handful.
//!
//! # What a reload means
//!
//! The same as at startup: the embedded catalog, with the override merged on top. A missing
//! override file is normal (the embedded catalog alone); an unreadable or malformed one is
//! reported as a warning and ignored as a whole, and an invalid entry is reported and ignored on
//! its own. Nothing a reload finds can make the catalog empty or unusable.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use tc_catalog::{Catalog, CatalogWarning};

use crate::engine::Engine;

/// One load of the catalog: what it contains, what was wrong in the files, and the load that
/// replaced it, if there is one.
struct Generation {
    catalog: Catalog,
    warnings: Vec<CatalogWarning>,
    next: OnceLock<Box<Generation>>,
}

impl Generation {
    fn new(catalog: Catalog, warnings: Vec<CatalogWarning>) -> Self {
        for warning in &warnings {
            tracing::warn!(%warning, "model catalog");
        }
        Self {
            catalog,
            warnings,
            next: OnceLock::new(),
        }
    }
}

/// The catalog of an engine and where its override file is.
pub(crate) struct CatalogStore {
    first: Generation,
    override_path: PathBuf,
    /// Held while a reload builds and links a generation: there is one writer at a time (readers
    /// never take it).
    reloading: Mutex<()>,
}

impl CatalogStore {
    /// Loads the embedded catalog with the override file at `override_path` (which may not
    /// exist).
    pub(crate) fn load(override_path: PathBuf) -> Self {
        let (catalog, warnings) = Catalog::load_embedded(Some(&override_path));
        Self {
            first: Generation::new(catalog, warnings),
            override_path,
            reloading: Mutex::new(()),
        }
    }

    fn latest(&self) -> &Generation {
        let mut current = &self.first;
        while let Some(next) = current.next.get() {
            current = next;
        }
        current
    }

    /// The current catalog.
    pub(crate) fn catalog(&self) -> &Catalog {
        &self.latest().catalog
    }

    /// The problems found by the last load.
    pub(crate) fn warnings(&self) -> &[CatalogWarning] {
        &self.latest().warnings
    }

    /// Loads the files again; the result becomes the current catalog. Returns its warnings.
    pub(crate) fn reload(&self) -> Vec<CatalogWarning> {
        let _one_at_a_time = self
            .reloading
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (catalog, warnings) = Catalog::load_embedded(Some(&self.override_path));
        let latest = self.latest();
        if latest.catalog != catalog || latest.warnings != warnings {
            // Nobody else links a generation while the lock is held, so this cannot find
            // `next` already set.
            let linked = latest
                .next
                .set(Box::new(Generation::new(catalog, warnings.clone())));
            debug_assert!(linked.is_ok(), "two reloads linked a generation at once");
        }
        warnings
    }
}

impl Engine {
    /// Loads `<workspace>/catalog.override.json` again and merges it with the embedded catalog
    /// (US8, SC-009): a model added to the file is listed by
    /// [`catalog_for`](Self::catalog_for) (once its service is connected) and can be used for
    /// generations, with no restart and no change to the pipeline.
    ///
    /// Returns the problems found, which [`catalog_warnings`](Self::catalog_warnings) keeps
    /// showing until the next reload. An invalid entry is ignored on its own; a malformed file is
    /// ignored as a whole, which leaves the embedded catalog; a missing file is normal. Never
    /// fails.
    ///
    /// The swap is atomic: a concurrent reader sees the catalog from before the reload or the
    /// one from after, never a mix. A job already in the queue for a model that the new file no
    /// longer has is not lost: the worker reports it as needing attention
    /// (`model_unavailable`) instead of calling the provider.
    pub fn reload_catalog(&self) -> Vec<CatalogWarning> {
        let warnings = self.catalog_store.reload();
        tracing::info!(
            models = self.catalog().models().len(),
            warnings = warnings.len(),
            "the model catalog was loaded again"
        );
        warnings
    }
}
