//! Request fingerprints and the content cache (data-model.md §6, constitution III: an identical
//! request is never paid twice).
//!
//! # The fingerprint
//!
//! [`fingerprint`] is the BLAKE3 digest of the **canonical JSON** of the request:
//!
//! ```text
//! { "capability", "inputs": [BLAKE3 of the content of each input file, in order],
//!   "model", "params", "provider", "text" }
//! ```
//!
//! The canonical form has recursively sorted keys (byte order), no whitespace, and numbers
//! without a useless fraction (`5.0` is written `5`). File **paths never enter it**, only the
//! content hashes: the same image under another name or in another folder is the same request.
//! The text is `null` when there is none (an empty text is a different request).
//!
//! The format is persisted (every cached result is keyed by it): changing it orphans every cache
//! entry of every user, so a test pins it.
//!
//! # The cache
//!
//! The `cache` table maps a fingerprint to a file of the workspace (the file of the take that was
//! paid for) and its media metadata. A hit is copied into the episode as a new `Take` of origin
//! `CacheHit` with a cost of zero ([`Engine::materialize_cache_hit`]). An entry whose file is gone
//! is a miss: the result is generated, and paid for, again rather than served from nothing.

use std::fs::{self, File};
use std::io;
use std::path::Path;

use serde_json::{Number, Value};
use tc_domain::{
    AssetPath, Capability, Fingerprint, MediaMeta, ProviderId, Take, TakeId, TakeKind, TakeOrigin,
    now,
};
use tc_providers::LocalFile;
use tc_store::atomic::write_atomic_with;
use tc_store::db::CacheEntry;
use tc_store::resolve_in_workspace;

use crate::engine::Engine;
use crate::error::{AppError, AppErrorKind};

/// Largest integer a `f64` represents exactly (2^53): below it, an integral float is written as an
/// integer.
const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

// ---------------------------------------------------------------------------------------------
// Fingerprint
// ---------------------------------------------------------------------------------------------

/// The canonical JSON text of a request: the exact bytes that [`fingerprint`] hashes.
///
/// `params` is the request's parameters after merging the model defaults and the parameter map;
/// `input_files` are the files sent to the model (reference images, clip, voice track), in the
/// order they are sent; `text` is the prompt or the text to speak.
#[must_use]
pub fn canonical_request(
    provider: &ProviderId,
    model: &str,
    capability: Capability,
    params: &Value,
    input_files: &[LocalFile],
    text: Option<&str>,
) -> String {
    let inputs = input_files
        .iter()
        .map(|file| Value::String(file.blake3.to_ascii_lowercase()))
        .collect();
    let mut request = serde_json::Map::new();
    request.insert("provider".into(), Value::String(provider.as_str().into()));
    request.insert("model".into(), Value::String(model.into()));
    request.insert(
        "capability".into(),
        Value::String(capability.as_str().into()),
    );
    request.insert("params".into(), params.clone());
    request.insert("inputs".into(), Value::Array(inputs));
    request.insert("text".into(), text.map_or(Value::Null, Value::from));
    canonical_json(&Value::Object(request))
}

/// The fingerprint of a request: BLAKE3 of [`canonical_request`], as 64 lowercase hex characters.
#[must_use]
pub fn fingerprint(
    provider: &ProviderId,
    model: &str,
    capability: Capability,
    params: &Value,
    input_files: &[LocalFile],
    text: Option<&str>,
) -> Fingerprint {
    let canonical = canonical_request(provider, model, capability, params, input_files, text);
    let digest = blake3::hash(canonical.as_bytes());
    Fingerprint::from_hex(digest.to_hex().to_string())
        .expect("a BLAKE3 digest is 64 lowercase hexadecimal characters")
}

/// Compact JSON with object keys sorted (byte order) at every level. Independent of the order
/// the keys were inserted in, whatever the features of `serde_json` are.
#[must_use]
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => write_number(number, out),
        // `Display` of a string `Value` is its JSON literal, quotes and escapes included.
        Value::String(text) => out.push_str(&Value::String(text.clone()).to_string()),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            out.push('{');
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(item, out);
            }
            out.push('}');
        }
    }
}

/// Integers as integers, integral floats (`5.0`) as integers too, other floats in their shortest
/// round-trip form.
#[allow(clippy::cast_possible_truncation)] // guarded: |f| < 2^53 and integral
fn write_number(number: &Number, out: &mut String) {
    if let Some(float) = number.as_f64()
        && number.as_i64().is_none()
        && number.as_u64().is_none()
        && float.is_finite()
        && float.fract() == 0.0
        && float.abs() < MAX_EXACT_INTEGER
    {
        out.push_str(&(float as i64).to_string());
    } else {
        out.push_str(&number.to_string());
    }
}

// ---------------------------------------------------------------------------------------------
// The cache
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// The cached result of a request, if its file is still there. A row whose file is missing is
    /// a miss (the row is replaced by the next [`cache_store`](Self::cache_store)).
    pub async fn cache_lookup(&self, fp: &Fingerprint) -> Result<Option<CacheEntry>, AppError> {
        let root = self.workspace_root().to_owned();
        let fp = fp.clone();
        self.blocking_db(move |db| {
            let Some(entry) = db.cache_get(&fp)? else {
                return Ok(None);
            };
            match resolve_in_workspace(&root, &root, entry.file_path.as_str()) {
                Ok(path) if path.is_file() => Ok(Some(entry)),
                Ok(path) => {
                    tracing::debug!(file = %path.display(), "cached file is gone: cache miss");
                    Ok(None)
                }
                Err(error) => {
                    tracing::warn!(%error, "cached file path is not usable: cache miss");
                    Ok(None)
                }
            }
        })
        .await
    }

    /// Records `file` (a file **inside the workspace**, typically the take that was just paid
    /// for) as the result of the request `fp`, replacing any previous entry of that fingerprint.
    /// `media` is kept as JSON so that a hit gets the same duration, size and word timings.
    ///
    /// # Errors
    ///
    /// `Validation` (`errors.invalidPath`) when the file is outside the workspace, `NotFound` when
    /// it does not exist.
    pub async fn cache_store(
        &self,
        fp: &Fingerprint,
        capability: Capability,
        file: &Path,
        media: &MediaMeta,
    ) -> Result<CacheEntry, AppError> {
        let root = self.workspace_root().to_owned();
        let file = file.to_owned();
        let fp = fp.clone();
        let media_json = serde_json::to_string(media)
            .map_err(|e| AppError::internal(format!("cannot serialize the media metadata: {e}")))?;
        self.blocking_db(move |db| {
            let file_path = workspace_relative(&root, &file)?;
            let entry = CacheEntry {
                fingerprint: fp,
                capability,
                file_path,
                media_json,
                created_at: now(),
            };
            db.cache_put(&entry)?;
            Ok(entry)
        })
        .await
    }

    /// Turns a cache hit into a take: copies the cached file into `dest_dir` as
    /// `<kind>-<takeId>.<ext>` and returns the `Take` (origin `CacheHit`, cost zero, the media
    /// metadata of the original). The caller adds it to the shot and makes it active.
    ///
    /// `relative_to` is the folder of the `episode.json` that will hold the take: `Take.file` is
    /// the path of the copy relative to it (`takes/<shotId>/keyframe-<takeId>.png`), so
    /// `dest_dir` must be inside it. `Take.model` is left empty: the cache does not know it.
    ///
    /// # Errors
    ///
    /// `Validation` when `kind` does not match the capability of the entry or `dest_dir` is not
    /// inside `relative_to` (nothing is created); `NotFound` when the cached file vanished.
    pub async fn materialize_cache_hit(
        &self,
        entry: &CacheEntry,
        dest_dir: &Path,
        relative_to: &Path,
        kind: TakeKind,
    ) -> Result<Take, AppError> {
        if kind.capability() != entry.capability {
            return Err(AppError::new(
                AppErrorKind::Validation,
                format!(
                    "a cached {} result cannot become a {kind:?} take",
                    entry.capability
                ),
                "errors.takeKindMismatch",
            )
            .with_param("capability", entry.capability.as_str())
            .with_param("kind", format!("{kind:?}")));
        }

        let take_id = TakeId::new();
        let mut file_name = format!("{}-{take_id}", kind_slug(kind));
        if let Some(extension) = entry.file_path.extension_lowercase() {
            file_name.push('.');
            file_name.push_str(&extension);
        }
        let destination = dest_dir.join(&file_name);
        let relative = relative_asset_path(&destination, relative_to)?;
        let source = resolve_in_workspace(
            self.workspace_root(),
            self.workspace_root(),
            entry.file_path.as_str(),
        )?;

        let copy_destination = destination.clone();
        let copy_dir = dest_dir.to_owned();
        tokio::task::spawn_blocking(move || copy_file(&source, &copy_dir, &copy_destination))
            .await??;

        let media = serde_json::from_str::<MediaMeta>(&entry.media_json).unwrap_or_else(|error| {
            tracing::warn!(%error, "unreadable media metadata in the cache: using none");
            MediaMeta::default()
        });
        let mut take = Take::new(
            kind,
            relative,
            TakeOrigin::CacheHit {
                from_fingerprint: entry.fingerprint.clone(),
            },
        );
        take.id = take_id;
        take.fingerprint = Some(entry.fingerprint.clone());
        take.media = media;
        Ok(take)
    }
}

/// `file` as a workspace-relative `/`-separated path.
fn workspace_relative(root: &Path, file: &Path) -> Result<AssetPath, AppError> {
    let invalid = |reason: &str| {
        AppError::new(
            AppErrorKind::Validation,
            format!("{}: {reason}", file.display()),
            "errors.invalidPath",
        )
        .with_param("path", file.display().to_string())
        .with_param("reason", reason)
    };
    let file_real = file.canonicalize().map_err(|e| AppError::io(file, &e))?;
    let root_real = root.canonicalize().map_err(|e| AppError::io(root, &e))?;
    if !file_real.is_file() {
        return Err(invalid("not a file"));
    }
    let relative = file_real
        .strip_prefix(&root_real)
        .map_err(|_| invalid("outside the workspace"))?;
    let segments: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
    let joined = segments
        .ok_or_else(|| invalid("not valid UTF-8"))?
        .join("/");
    AssetPath::new(joined).map_err(|e| invalid(&e.to_string()))
}

/// `destination` relative to `base`, as an asset path.
pub(crate) fn relative_asset_path(destination: &Path, base: &Path) -> Result<AssetPath, AppError> {
    let invalid = || {
        AppError::new(
            AppErrorKind::Validation,
            format!("{} is not inside {}", destination.display(), base.display()),
            "errors.invalidPath",
        )
        .with_param("path", destination.display().to_string())
    };
    let relative = destination.strip_prefix(base).map_err(|_| invalid())?;
    let segments: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
    AssetPath::new(segments.ok_or_else(invalid)?.join("/")).map_err(|_| invalid())
}

/// Copies `source` to `destination` atomically (a crash never leaves a half-written take).
fn copy_file(source: &Path, dest_dir: &Path, destination: &Path) -> Result<(), AppError> {
    fs::create_dir_all(dest_dir).map_err(|e| AppError::io(dest_dir, &e))?;
    let mut input = File::open(source).map_err(|e| AppError::io(source, &e))?;
    write_atomic_with(destination, |output| {
        io::copy(&mut input, output).map(|_| ())
    })
    .map_err(|e| AppError::io(destination, &e))
}

/// The `<kind>` part of `takes/<shotId>/<kind>-<takeId>.<ext>` (contracts/project-format.md).
pub(crate) const fn kind_slug(kind: TakeKind) -> &'static str {
    match kind {
        TakeKind::Voice => "voice",
        TakeKind::Keyframe => "keyframe",
        TakeKind::Video => "video",
        TakeKind::LipSync => "lipsync",
        TakeKind::Music => "music",
        TakeKind::Sfx => "sfx",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn strings_are_escaped_like_json_and_keys_are_sorted_at_every_level() {
        let value = json!({"b": [1, 2.0, -0.0], "a": {"z": "é\n\u{1}\"", "y": null}});
        assert_eq!(
            canonical_json(&value),
            "{\"a\":{\"y\":null,\"z\":\"é\\n\\u0001\\\"\"},\"b\":[1,2,0]}"
        );
    }

    #[test]
    fn numbers_keep_their_value_and_only_lose_a_useless_fraction() {
        assert_eq!(canonical_json(&json!(0.1)), "0.1");
        assert_eq!(canonical_json(&json!(-3)), "-3");
        assert_eq!(canonical_json(&json!(-3.0)), "-3");
        assert_eq!(canonical_json(&json!(u64::MAX)), "18446744073709551615");
        // Beyond 2^53 a float is no longer an exact integer: left as serde_json prints it.
        let huge = json!(1e300);
        assert_eq!(canonical_json(&huge), huge.to_string());
        let at_limit = json!(9_007_199_254_740_992.0);
        assert_eq!(canonical_json(&at_limit), at_limit.to_string());
    }

    #[test]
    fn the_kind_names_match_the_file_naming_rule_of_the_project_format() {
        let names: Vec<_> = TakeKind::ALL.iter().map(|k| kind_slug(*k)).collect();
        assert_eq!(
            names,
            ["voice", "keyframe", "video", "lipsync", "music", "sfx"]
        );
    }
}
