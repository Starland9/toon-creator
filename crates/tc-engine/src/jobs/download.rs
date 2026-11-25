//! Downloading the media of a result, and everything done once they are on disk (contracts/
//! provider-adapter.md §6).
//!
//! * A medium is fetched **without any credential** to `<name>.<ext>.part`, checked (not empty,
//!   at most 2 GB, a real medium: its first bytes decide the extension, not the server), then
//!   renamed. A crash never leaves a half-written take under its final name.
//! * The result of the provider is already persisted in `jobs.remote_json` when this runs, so a
//!   failed download is retried (3 times, growing delays) and never costs anything again.
//! * Once the files are there: the take is built, the ledger row written (once per job, even if
//!   this code runs again after a crash), the result cached, the completion handler called, and
//!   only then is the job `succeeded`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tc_domain::{
    AssetPath, MediaMeta, ModelRef, Take, TakeCost, TakeKind, TakeOrigin, UsdMicros, now,
};
use tc_providers::http::{CallKind, classify_transport_error, send_classified};
use tc_providers::types::sniff_mime;
use tc_store::EpisodeHandle;
use tc_store::db::{JobPatch, JobRecord, JobState, NewLedgerEntry};
use tokio::io::AsyncWriteExt;

use super::worker::Step;
use super::{JobContext, JobFailure, JobResult, RemoteState, StoredJob, StoredMedia, StoredResult};
use crate::cache::{kind_slug, relative_asset_path};
use crate::engine::Engine;
use crate::error::AppError;

/// Largest medium accepted: 2 GB.
const MAX_MEDIA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Total time allowed to one download attempt (a long clip on a slow line).
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Bytes read before the type of a download is decided.
const SNIFF_LEN: usize = 32;

/// Why one download attempt failed.
#[derive(Debug)]
struct DownloadError {
    message: String,
    /// `false` for a refusal that trying again cannot fix (404, not a medium, too big).
    retryable: bool,
}

impl DownloadError {
    fn retryable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }

    fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

/// `<kind>-<takeId>` (`keyframe-0193…`), the stem of the files of a result.
pub(super) fn file_stem(kind: TakeKind, take_id: tc_domain::TakeId, index: usize) -> String {
    let stem = format!("{}-{take_id}", kind_slug(kind));
    if index == 0 {
        stem
    } else {
        format!("{stem}-{index}")
    }
}

/// The extension of a medium type.
fn extension_of(mime: &str) -> Option<&'static str> {
    Some(match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        _ => return None,
    })
}

/// Decides what a downloaded (or received) file is: its real type, by magic bytes first, then by
/// what the server said, then by the URL. `None` when it is clearly not a medium (a page, JSON).
fn decide_extension(
    head: &[u8],
    declared_mime: Option<&str>,
    url_extension: Option<&str>,
) -> Option<&'static str> {
    if let Some(extension) = extension_of(sniff_mime(head, None)) {
        return Some(extension);
    }
    let declared = declared_mime
        .map(|mime| {
            mime.split(';')
                .next()
                .unwrap_or(mime)
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    if let Some(extension) = extension_of(&declared) {
        return Some(extension);
    }
    let not_a_medium = declared.starts_with("text/")
        || declared == "application/json"
        || declared == "application/xml";
    if not_a_medium {
        return None;
    }
    if let Some(extension) =
        url_extension.and_then(|extension| extension_of(sniff_mime(&[], Some(extension))))
    {
        return Some(extension);
    }
    // Unknown binary: kept, as what the provider sent.
    Some("bin")
}

/// The extension of the path of a URL (`.../clip.mp4?token=…` gives `mp4`).
fn url_extension(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let name = path.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    (extension.len() <= 5 && extension.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| extension.to_ascii_lowercase())
}

/// An existing complete file of this result (a previous run finished it before the crash).
fn existing_file(dir: &Path, stem: &str) -> Option<PathBuf> {
    let prefix = format!("{stem}.");
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let finished = name.starts_with(&prefix) && !name.ends_with(".part");
        let usable = entry
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() > 0);
        (finished && usable).then(|| entry.path())
    })
}

/// Writes bytes received from a synchronous provider as `<stem>.<ext>`, atomically. They exist
/// nowhere else, so this happens before the job is marked `downloading`.
pub(super) async fn write_received_bytes(
    dir: &Path,
    stem: &str,
    bytes: Vec<u8>,
    mime: &str,
) -> Result<String, AppError> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_MEDIA_BYTES {
        return Err(AppError::internal(format!(
            "the provider returned {} bytes of media",
            bytes.len()
        )));
    }
    let head = &bytes[..bytes.len().min(SNIFF_LEN)];
    let extension = decide_extension(head, Some(mime), None).unwrap_or("bin");
    let name = format!("{stem}.{extension}");
    let path = dir.join(&name);
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || -> Result<(), AppError> {
        std::fs::create_dir_all(&dir).map_err(|e| AppError::io(&dir, &e))?;
        tc_store::write_atomic(&path, &bytes).map_err(|e| AppError::io(&path, &e))
    })
    .await??;
    Ok(name)
}

impl Engine {
    /// Downloads `url` into `dir` as `<stem>.<ext>`, retrying as the timing says. Returns the
    /// final path, or the message of the last failure.
    async fn download_media(&self, url: &str, dir: &Path, stem: &str) -> Result<PathBuf, String> {
        let timing = self.jobs.timing();
        if let Some(done) = existing_file(dir, stem) {
            return Ok(done); // finished before a crash
        }
        let mut retries = 0_u32;
        loop {
            match self.download_once(url, dir, stem).await {
                Ok(path) => return Ok(path),
                Err(error) if error.retryable && retries < timing.download_retries => {
                    tracing::warn!(error = %error.message, retries, "download failed, retrying");
                    retries += 1;
                    let delay = timing.backoff_base * 2_u32.saturating_pow(retries.min(10));
                    tokio::time::sleep(delay).await;
                }
                Err(error) => return Err(error.message),
            }
        }
    }

    async fn download_once(
        &self,
        url: &str,
        dir: &Path,
        stem: &str,
    ) -> Result<PathBuf, DownloadError> {
        let mut response = send_classified(
            self.jobs.downloads().get(url, DOWNLOAD_TIMEOUT),
            CallKind::Free,
        )
        .await
        .map_err(|e| DownloadError::retryable(e.message))?;

        let status = response.status();
        if !status.is_success() {
            let message = format!("the download was refused: HTTP {}", status.as_u16());
            // A missing or forbidden link will not come back; a busy or failing server may.
            let transient = status.is_server_error() || matches!(status.as_u16(), 408 | 429);
            return Err(if transient {
                DownloadError::retryable(message)
            } else {
                DownloadError::permanent(message)
            });
        }
        let expected = response.content_length();
        if expected.is_some_and(|length| length > MAX_MEDIA_BYTES) {
            return Err(DownloadError::permanent("the file is larger than 2 GB"));
        }
        let declared = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);

        // The first bytes decide what the file is (and so its name).
        let mut head: Vec<u8> = Vec::new();
        let mut finished = false;
        while head.len() < SNIFF_LEN {
            match response.chunk().await.map_err(|e| {
                DownloadError::retryable(classify_transport_error(e, CallKind::Free).message)
            })? {
                Some(chunk) => head.extend_from_slice(&chunk),
                None => {
                    finished = true;
                    break;
                }
            }
        }
        if head.is_empty() {
            return Err(DownloadError::retryable("the downloaded file is empty"));
        }
        let extension = decide_extension(
            &head[..head.len().min(SNIFF_LEN)],
            declared.as_deref(),
            url_extension(url).as_deref(),
        )
        .ok_or_else(|| {
            DownloadError::permanent(format!(
                "the link did not return a medium (content type {})",
                declared.as_deref().unwrap_or("unknown")
            ))
        })?;

        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| DownloadError::permanent(format!("{}: {e}", dir.display())))?;
        let final_path = dir.join(format!("{stem}.{extension}"));
        let part_path = dir.join(format!("{stem}.{extension}.part"));

        let written: Result<(), DownloadError> = async {
            let io_error = |e: std::io::Error| {
                DownloadError::permanent(format!("{}: {e}", part_path.display()))
            };
            let mut file = tokio::fs::File::create(&part_path)
                .await
                .map_err(io_error)?;
            let mut total = head.len() as u64;
            file.write_all(&head).await.map_err(io_error)?;
            while !finished {
                let chunk = response.chunk().await.map_err(|e| {
                    DownloadError::retryable(classify_transport_error(e, CallKind::Free).message)
                })?;
                match chunk {
                    Some(chunk) => {
                        total += chunk.len() as u64;
                        if total > MAX_MEDIA_BYTES {
                            return Err(DownloadError::permanent("the file is larger than 2 GB"));
                        }
                        file.write_all(&chunk).await.map_err(io_error)?;
                    }
                    None => finished = true,
                }
            }
            if let Some(length) = expected.filter(|length| *length != total) {
                return Err(DownloadError::retryable(format!(
                    "the download was cut short: {total} of {length} bytes"
                )));
            }
            file.flush().await.map_err(io_error)?;
            file.sync_all().await.map_err(io_error)?;
            Ok(())
        }
        .await;
        match written {
            Ok(()) => {
                if let Err(e) = tokio::fs::rename(&part_path, &final_path).await {
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err(DownloadError::permanent(format!(
                        "{}: {e}",
                        final_path.display()
                    )));
                }
                sync_dir(dir).await;
                Ok(final_path)
            }
            Err(error) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                Err(error)
            }
        }
    }

    // ---------------------------------------------------------------------------- the step

    /// `downloading`: fetch the media of the saved answer, then account for the money, cache,
    /// hand the result over and finish the job.
    pub(super) async fn step_download(&self, job: JobRecord) -> Result<Step, AppError> {
        let remote = job.remote_json.as_deref().and_then(RemoteState::parse);
        let result = remote.as_ref().and_then(|state| state.result.clone());
        let Some(result) = result else {
            // The answer of the provider was not saved: ask for it again, never submit again.
            if remote.is_some_and(|state| state.handle.is_some()) {
                let Some(job) = self
                    .transition(
                        job.id,
                        &[JobState::Downloading],
                        JobState::Running,
                        JobPatch::none(),
                    )
                    .await?
                else {
                    return Ok(Step::Done);
                };
                return self.step_poll(job).await;
            }
            return self
                .needs_attention(
                    &job,
                    &[JobState::Downloading],
                    "unknown",
                    "the job was downloading but neither the provider's handle nor its answer were saved",
                )
                .await;
        };
        let Ok(stored) = serde_json::from_str::<StoredJob>(&job.request_json) else {
            return self
                .needs_attention(
                    &job,
                    &[JobState::Downloading],
                    "internal",
                    "the request of the job is unreadable",
                )
                .await;
        };
        let context = self.context_for(&job, &stored);

        // Where the files go.
        let (episode, files) = match self.fetch_files(&job, &stored, &result).await {
            Ok(fetched) => fetched,
            Err(message) => {
                return self
                    .fail_after_payment(&job, &context, &result, "download", &message)
                    .await;
            }
        };

        // The take.
        let mut take = None;
        let mut meta = MediaMeta::default();
        if let (Some(kind), Some(first), Some(episode)) =
            (stored.target.take_kind(), files.first(), episode.as_ref())
        {
            meta = self.probe_meta(first).await;
            if result.word_timings.is_some() {
                meta.word_timings.clone_from(&result.word_timings);
            }
            let file = relative_asset_path(first, &episode.dir)?;
            take = Some(build_take(&job, &stored, &result, kind, file, meta.clone()));
        } else if stored.target.take_kind().is_some() {
            return self
                .fail_after_payment(
                    &job,
                    &context,
                    &result,
                    "no_media",
                    "the provider finished without returning any media",
                )
                .await;
        }

        // The money, then the cache, then the owner of the result.
        self.record_spending(&job, result.reported_cost).await?;
        if let Some(first) = files.first()
            && let Err(error) = self
                .cache_store(&job.fingerprint, job.capability, first, &meta)
                .await
        {
            tracing::warn!(%error, "the result could not be cached");
        }
        let outcome = JobResult {
            take: take.clone(),
            files,
            json: result.json.clone(),
            word_timings: result.word_timings.clone(),
            cost: TakeCost {
                estimated: job.estimated,
                actual: result.reported_cost,
            },
            raw_usage: result.raw_usage.clone(),
        };
        match self.jobs.handler(stored.target.kind()) {
            Some(handler) => {
                if let Err(error) = handler.on_success(self, &context, outcome).await {
                    let failure = JobFailure {
                        kind: "handler".to_owned(),
                        message: error.message.clone(),
                    };
                    tracing::error!(%error, "the result of a paid job could not be attached");
                    return self
                        .finish_failed(
                            &job,
                            &[JobState::Downloading],
                            &context,
                            failure,
                            result.reported_cost,
                        )
                        .await;
                }
            }
            None => tracing::warn!(
                target = ?stored.target.kind(),
                "no handler registered for this kind of job: the result stays on disk and in the cache"
            ),
        }

        let mut patch = JobPatch::none().clearing_error();
        if let Some(take) = &take {
            patch = patch.with_result_take(take.id);
        }
        if let Some(actual) = result.reported_cost {
            patch = patch.with_actual(actual);
        }
        self.transition(job.id, &[JobState::Downloading], JobState::Succeeded, patch)
            .await?;
        Ok(Step::Done)
    }

    /// Downloads (or finds) every file of the answer. `Err` is the message of the last failure.
    async fn fetch_files(
        &self,
        job: &JobRecord,
        stored: &StoredJob,
        result: &StoredResult,
    ) -> Result<(Option<EpisodeHandle>, Vec<PathBuf>), String> {
        let Some(kind) = stored.target.take_kind() else {
            return Ok((None, Vec::new())); // an answer without a file (the script)
        };
        let (_, episode) = self
            .locate_episode(job.series_id, job.episode_id)
            .map_err(|e| e.message)?;
        let Some(dir) = stored.target.output_dir(&episode) else {
            return Ok((Some(episode), Vec::new()));
        };
        let mut files = Vec::new();
        for (index, media) in result.media.iter().enumerate() {
            let stem = file_stem(kind, result.take_id, index);
            match media {
                StoredMedia::File { name } => {
                    let path = dir.join(name);
                    if !path.is_file() {
                        return Err(format!("the received file {name} is missing"));
                    }
                    files.push(path);
                }
                StoredMedia::Url { url } => {
                    files.push(self.download_media(url, &dir, &stem).await?)
                }
            }
        }
        Ok((Some(episode), files))
    }

    /// The technical metadata of a file, when ffprobe is available (and the file is a medium).
    async fn probe_meta(&self, file: &Path) -> MediaMeta {
        let Some(tools) = self.ffmpeg() else {
            return MediaMeta::default();
        };
        match tc_render::probe::probe(&tools, file).await {
            Ok(info) => info.meta,
            Err(error) => {
                tracing::debug!(%error, file = %file.display(), "no metadata for the file");
                MediaMeta::default()
            }
        }
    }

    /// Writes the ledger row of a generation that was billed. Once per job: a job that goes
    /// through this again after a crash does not count twice.
    async fn record_spending(
        &self,
        job: &JobRecord,
        reported: Option<UsdMicros>,
    ) -> Result<(), AppError> {
        let job = job.clone();
        self.blocking_db(move |db| {
            let already = db
                .entries_for_episode(job.episode_id)?
                .iter()
                .any(|entry| entry.job_id == job.id);
            if !already {
                db.insert_entry(&NewLedgerEntry {
                    job_id: job.id,
                    episode_id: job.episode_id,
                    series_id: job.series_id,
                    capability: job.capability,
                    provider: job.provider.clone(),
                    model: job.model.clone(),
                    estimated: job.estimated,
                    actual: reported,
                    created_at: now(),
                })?;
            }
            Ok(())
        })
        .await
    }

    /// The generation was billed but its result cannot be used (the download never worked, there
    /// was no media): the spending is recorded, the job fails, the answer stays in `remote_json`.
    async fn fail_after_payment(
        &self,
        job: &JobRecord,
        context: &JobContext,
        result: &StoredResult,
        kind: &str,
        message: &str,
    ) -> Result<Step, AppError> {
        self.record_spending(job, result.reported_cost).await?;
        let failure = JobFailure {
            kind: kind.to_owned(),
            message: tc_providers::redact::redact(message),
        };
        self.finish_failed(
            job,
            &[JobState::Downloading],
            context,
            failure,
            result.reported_cost,
        )
        .await
    }
}

/// Builds the take of a finished generation.
fn build_take(
    job: &JobRecord,
    stored: &StoredJob,
    result: &StoredResult,
    kind: TakeKind,
    file: AssetPath,
    media: MediaMeta,
) -> Take {
    let mut take = Take::new(kind, file, TakeOrigin::Generated { job_id: job.id });
    take.id = result.take_id;
    take.model = Some(ModelRef::new(job.provider.clone(), job.model.clone()));
    take.prompt_override.clone_from(&stored.prompt_override);
    take.fingerprint = Some(job.fingerprint.clone());
    take.cost = TakeCost {
        estimated: job.estimated,
        actual: result.reported_cost,
    };
    take.media = media;
    take
}

/// Flushes the folder entry of a renamed file (unix; best effort).
async fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        let dir = dir.to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            std::fs::File::open(dir).and_then(|handle| handle.sync_all())
        })
        .await;
    }
    #[cfg(not(unix))]
    let _ = dir;
}
