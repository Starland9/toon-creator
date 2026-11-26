//! The persisted generation job queue (data-model.md §6, constitution III and VI).
//!
//! A generation is a **job**: a row of the `jobs` table that survives a crash. The row, not the
//! memory of a worker, is the truth: every step of a job is a guarded state change
//! (`Db::update_job_state` with the expected states) written to disk **before** the action it
//! announces, so that after a restart [`Engine::start_jobs`](crate::Engine::start_jobs) knows exactly what may have happened.
//!
//! ```text
//! queued ─▶ submitting ─▶ submitted ─▶ running ─▶ downloading ─▶ succeeded
//!   │            │             └───────────┴──────▶ failed / cancelled
//!   │            └▶ needs_attention  (outcome unknown: may have been billed)
//!   └▶ cancelled        transient error before/while sending: back to queued, 2^n s, max 4
//! ```
//!
//! # Modules
//!
//! * `queue`: [`Engine::enqueue`](crate::Engine::enqueue) (validate, fingerprint, cache, estimate, budget,
//!   insert), [`Engine::cancel_job`](crate::Engine::cancel_job), [`Engine::resolve_ambiguous`](crate::Engine::resolve_ambiguous).
//! * `worker`: the dispatcher and the per-job loop (submit, poll, retry), one provider semaphore
//!   each.
//! * `download`: atomic download of the media, the take, the ledger row, the cache entry.
//! * `recovery`: [`Engine::start_jobs`](crate::Engine::start_jobs) and [`Engine::stop_jobs`](crate::Engine::stop_jobs).
//! * `handler`: [`JobCompletionHandler`], what is done with a result, per [`JobTarget`].
//!
//! # Money rules enforced here
//!
//! * a job is inserted only after the budget check, under the episode lock (the insertion is what
//!   reserves the money);
//! * the provider is called **once** per paid generation: once the provider's handle (or result)
//!   is in `jobs.remote_json`, a restart only polls and downloads, it never submits again;
//! * an ambiguous submission (`Ambiguous`, or a restart while `submitting`) is never retried
//!   automatically: the job waits in `needs_attention` for the user ([`ResolveAction`]);
//! * the ledger row is written once per job (re-running a download never counts it twice) before
//!   the job leaves `downloading`, then the result enters the cache.
//!
//! # Files
//!
//! Media are downloaded to `<episode>/takes/<shotId>/<kind>-<takeId>.<ext>.part`, checked
//! (size, real type) and renamed (contracts/provider-adapter.md §6). A job's file is named from
//! the `takeId` allocated when the provider's result is first persisted, so a re-download after a
//! crash lands on the same name.
//!
//! # Where the target of a job is stored
//!
//! The `jobs` table has no column for what a result is for, so `request_json` holds a
//! [`StoredJob`] (`{ target, request, promptOverride }`) instead of the bare request; it never
//! contains a secret (the key is read from the keychain at call time).

mod download;
mod handler;
mod queue;
mod recovery;
mod worker;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tc_catalog::EstimateInput;
use tc_domain::{
    Capability, EpisodeId, Fingerprint, JobId, ModelRef, ProviderId, SeriesId, ShotId, Take,
    TakeCost, TakeId, TakeKind, UsdMicros, WordTiming,
};
use tc_providers::{GenRequest, HttpClient, RemoteHandle};
use tc_store::EpisodeHandle;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use crate::error::AppError;

pub use handler::{JobCompletionHandler, ShotTakeHandler};
pub use worker::DbUploadCache;

// ---------------------------------------------------------------------------------------------
// What a job is for
// ---------------------------------------------------------------------------------------------

/// What the result of a job becomes. Serialized in `jobs.request_json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum JobTarget {
    /// A new take of one element of a shot (voice, key image, video, lip-sync), stored in
    /// `takes/<shotId>/`.
    ShotTake {
        /// The shot.
        shot_id: ShotId,
        /// Which element of the shot.
        kind: TakeKind,
    },
    /// The script of the episode (a `Text` job: the answer is JSON, there is no file).
    EpisodeScript,
    /// Music or a sound effect of the episode, stored in `media/`.
    EpisodeMedia {
        /// `Music` or `Sfx`.
        kind: TakeKind,
        /// For a sound effect: the shot it is placed on (the completion handler adds the cue
        /// there). Absent for music, and for a sound effect that is only stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shot_id: Option<ShotId>,
        /// For a sound effect: where the cue starts inside the shot, in seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at_s: Option<f32>,
    },
}

/// The kind of a [`JobTarget`], without its data: the key of the completion handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetKind {
    /// [`JobTarget::ShotTake`].
    ShotTake,
    /// [`JobTarget::EpisodeScript`].
    EpisodeScript,
    /// [`JobTarget::EpisodeMedia`].
    EpisodeMedia,
}

impl JobTarget {
    /// The key under which the completion handler of this target is registered.
    #[must_use]
    pub const fn kind(&self) -> TargetKind {
        match self {
            Self::ShotTake { .. } => TargetKind::ShotTake,
            Self::EpisodeScript => TargetKind::EpisodeScript,
            Self::EpisodeMedia { .. } => TargetKind::EpisodeMedia,
        }
    }

    /// The shot concerned, if any (`jobs.shot_id`).
    #[must_use]
    pub const fn shot_id(&self) -> Option<ShotId> {
        match self {
            Self::ShotTake { shot_id, .. } => Some(*shot_id),
            Self::EpisodeMedia { shot_id, .. } => *shot_id,
            Self::EpisodeScript => None,
        }
    }

    /// The kind of take (file) this target produces; `None` for the script.
    #[must_use]
    pub const fn take_kind(&self) -> Option<TakeKind> {
        match self {
            Self::ShotTake { kind, .. } | Self::EpisodeMedia { kind, .. } => Some(*kind),
            Self::EpisodeScript => None,
        }
    }

    /// Whether `capability` can produce this target.
    #[must_use]
    pub fn accepts(&self, capability: Capability) -> bool {
        match self {
            Self::ShotTake { kind, .. } => {
                matches!(
                    kind,
                    TakeKind::Voice | TakeKind::Keyframe | TakeKind::Video | TakeKind::LipSync
                ) && kind.capability() == capability
            }
            Self::EpisodeScript => capability == Capability::Text,
            Self::EpisodeMedia { kind, .. } => {
                matches!(kind, TakeKind::Music | TakeKind::Sfx) && kind.capability() == capability
            }
        }
    }

    /// Where the files of this target go; `None` when it has none.
    pub(crate) fn output_dir(&self, episode: &EpisodeHandle) -> Option<PathBuf> {
        match self {
            Self::ShotTake { shot_id, .. } => Some(episode.takes_dir(*shot_id)),
            Self::EpisodeMedia { .. } => Some(episode.media_dir()),
            Self::EpisodeScript => None,
        }
    }
}

/// Everything [`Engine::enqueue`](crate::Engine::enqueue) needs to create a job. Nothing in it is a secret.
#[derive(Debug, Clone)]
pub struct JobSpec {
    /// The series of the episode.
    pub series_id: SeriesId,
    /// The episode that pays (its budget cap applies).
    pub episode_id: EpisodeId,
    /// What the result is for.
    pub target: JobTarget,
    /// The model to use; must be in the catalog.
    pub model: ModelRef,
    /// The generic request. Its capability must be the one of the model and of the target.
    pub request: GenRequest,
    /// The size of the request, for the cost estimate.
    pub estimate_input: EstimateInput,
    /// The prompt the user edited for this take, kept on the resulting take.
    pub prompt_override: Option<String>,
}

/// What [`Engine::enqueue`](crate::Engine::enqueue) did.
#[derive(Debug, Clone, PartialEq)]
pub struct EnqueueOutcome {
    /// The job, unless the request was a cache hit (nothing to run).
    pub job_id: Option<JobId>,
    /// The take created from the cache (cost 0), when the request was a cache hit with a take
    /// target. It has already been handed to the completion handler.
    pub cache_hit_take: Option<Take>,
    /// The estimate of the request: what a miss costs (also reported on a cache hit, which is
    /// free: it only tells what was saved).
    pub estimate: UsdMicros,
    /// An identical request of the same target was already queued or running (or waits for the
    /// user): no second job was created, `job_id` is the existing one.
    pub already_in_progress: bool,
}

/// What the user decided about a job in `needs_attention` ([`Engine::resolve_ambiguous`](crate::Engine::resolve_ambiguous)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveAction {
    /// Go on. A job that has a provider handle resumes **polling** (the provider already has the
    /// work: nothing is paid again); a job without one (the submission itself was ambiguous) is
    /// submitted again, which may be billed twice: the explicit decision of the user.
    Retry,
    /// Give up: the job is cancelled (and cancelled at the provider when it has a handle).
    Abandon,
}

/// What [`Engine::start_jobs`](crate::Engine::start_jobs) found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryReport {
    /// Jobs at the provider (`submitted`/`running`) whose polling resumes. Never submitted again.
    pub resumed_polling: usize,
    /// Jobs in `downloading` whose download restarts.
    pub redownloading: usize,
    /// Jobs still `queued`, run normally.
    pub queued: usize,
    /// Jobs found in `submitting` (outcome unknown, maybe billed): moved to `needs_attention`.
    pub needs_attention: usize,
}

/// The delays of the queue. [`Default`] is the specification; tests use milliseconds
/// ([`Engine::set_job_timing`](crate::Engine::set_job_timing)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobTiming {
    /// Interval between two polls during the first [`fast_window`](Self::fast_window) (2 s).
    pub poll_fast: Duration,
    /// Interval between two polls afterwards (5 s).
    pub poll_slow: Duration,
    /// How long the fast interval lasts (30 s).
    pub fast_window: Duration,
    /// After a transient error, the job waits `backoff_base * 2^attempts` (1 s: 2 s, 4 s, 8 s),
    /// or the provider's `Retry-After` when that is longer. The same base spaces the retries of
    /// a download.
    pub backoff_base: Duration,
    /// Submissions after which a job that keeps failing transiently is `failed` (4).
    pub max_attempts: u32,
    /// Retries of a download after the first attempt (3).
    pub download_retries: u32,
    /// Never wait for a provider longer than this, whatever the model's `limits.maxWaitS`
    /// (`None` = use the model's limit; a test sets a few milliseconds).
    pub max_wait_cap: Option<Duration>,
}

impl Default for JobTiming {
    fn default() -> Self {
        Self {
            poll_fast: Duration::from_secs(2),
            poll_slow: Duration::from_secs(5),
            fast_window: Duration::from_secs(30),
            backoff_base: Duration::from_secs(1),
            max_attempts: 4,
            download_retries: 3,
            max_wait_cap: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What is persisted
// ---------------------------------------------------------------------------------------------

/// The content of `jobs.request_json`: the request and what its result is for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredJob {
    /// What the result is for.
    pub target: JobTarget,
    /// The generic request (no secret).
    pub request: GenRequest,
    /// The prompt edited by the user, if any.
    #[serde(default)]
    pub prompt_override: Option<String>,
}

/// The content of `jobs.remote_json`: where the work is at the provider, and, once the provider
/// has answered, the answer. A restart works from this, never from memory.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteState {
    /// The provider's identifiers of a queued job.
    #[serde(default)]
    pub handle: Option<RemoteHandle>,
    /// The provider's finished answer (kept until the job succeeds, so that a failed download is
    /// retried without paying again).
    #[serde(default)]
    pub result: Option<StoredResult>,
}

/// The answer of the provider, as persisted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StoredResult {
    /// The take the media becomes (allocated once, so that its files keep their names).
    pub take_id: TakeId,
    /// The structured answer (`Text`).
    #[serde(default)]
    pub json: Option<Value>,
    /// The media, in the order of the answer.
    #[serde(default)]
    pub media: Vec<StoredMedia>,
    /// Word timings (`Voice`).
    #[serde(default)]
    pub word_timings: Option<Vec<WordTiming>>,
    /// The cost billed, when the provider reports it.
    #[serde(default)]
    pub reported_cost: Option<UsdMicros>,
    /// The provider's usage block.
    #[serde(default)]
    pub raw_usage: Option<Value>,
}

/// One medium of a [`StoredResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StoredMedia {
    /// To download.
    Url {
        /// The provider's URL (no credentials: it is fetched without any header).
        url: String,
    },
    /// Already on disk (the provider sent the bytes), in the output folder of the job.
    File {
        /// The file name.
        name: String,
    },
}

impl RemoteState {
    /// Reads `jobs.remote_json`: a [`RemoteState`], or a bare [`RemoteHandle`] (what the data
    /// model describes). `None` when it is neither.
    #[must_use]
    pub fn parse(remote_json: &str) -> Option<Self> {
        serde_json::from_str::<Self>(remote_json).ok().or_else(|| {
            serde_json::from_str::<RemoteHandle>(remote_json)
                .ok()
                .map(|handle| Self {
                    handle: Some(handle),
                    result: None,
                })
        })
    }

    /// The JSON to store.
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_owned())
    }
}

// ---------------------------------------------------------------------------------------------
// What a completion handler receives
// ---------------------------------------------------------------------------------------------

/// Who a result is for, handed to the [`JobCompletionHandler`].
#[derive(Debug, Clone, PartialEq)]
pub struct JobContext {
    /// The job; `None` for a cache hit (there is no job).
    pub job_id: Option<JobId>,
    /// The series.
    pub series_id: SeriesId,
    /// The episode.
    pub episode_id: EpisodeId,
    /// What the result is for.
    pub target: JobTarget,
    /// The model that produced it.
    pub model: ModelRef,
    /// The fingerprint of the request.
    pub fingerprint: Fingerprint,
}

/// A finished generation, ready to be attached by a [`JobCompletionHandler`].
#[derive(Debug, Clone, PartialEq)]
pub struct JobResult {
    /// The take, for a target that has files in a take (`ShotTake`, `EpisodeMedia`): origin
    /// `Generated` (or `CacheHit`), cost, media metadata and word timings filled.
    pub take: Option<Take>,
    /// Every downloaded file, absolute (the first one is the take's file).
    pub files: Vec<PathBuf>,
    /// The structured answer (`Text`), passed without any file.
    pub json: Option<Value>,
    /// Word timings (`Voice`).
    pub word_timings: Option<Vec<WordTiming>>,
    /// Estimated and actual cost (zero for a cache hit).
    pub cost: TakeCost,
    /// The provider's usage block.
    pub raw_usage: Option<Value>,
}

/// Why a job ended in `failed`, handed to [`JobCompletionHandler::on_failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFailure {
    /// The error kind code (`content_rejected`, `transient`, `download`…).
    pub kind: String,
    /// The readable message, secrets masked.
    pub message: String,
}

// ---------------------------------------------------------------------------------------------
// Runtime state of the queue (inside the Engine)
// ---------------------------------------------------------------------------------------------

/// The in-memory half of the queue: timing, handlers, the wake-up of the dispatcher, the
/// provider gates and the tasks. Nothing in it is needed after a crash.
pub(crate) struct JobRuntime {
    /// The HTTP client of the downloads: it follows redirects anywhere and never carries a key.
    downloads: HttpClient,
    timing: RwLock<JobTiming>,
    handlers: RwLock<HashMap<TargetKind, Arc<dyn JobCompletionHandler>>>,
    /// Wakes the dispatcher (a job was enqueued, resumed, requeued).
    wake: Arc<Notify>,
    /// Jobs a task is working on: the dispatcher never starts a second task for one.
    claimed: Mutex<HashSet<JobId>>,
    /// One gate per provider (`maxConcurrentJobsPerProvider`, or the limit of the service).
    gates: Mutex<HashMap<ProviderId, Arc<Semaphore>>>,
    /// The dispatcher and the job tasks; `None` while the queue is not running.
    tasks: Mutex<Option<JoinSet<()>>>,
}

impl JobRuntime {
    pub(crate) fn new(downloads: HttpClient) -> Self {
        let mut handlers: HashMap<TargetKind, Arc<dyn JobCompletionHandler>> = HashMap::new();
        handlers.insert(TargetKind::ShotTake, Arc::new(ShotTakeHandler));
        Self {
            downloads,
            timing: RwLock::new(JobTiming::default()),
            handlers: RwLock::new(handlers),
            wake: Arc::new(Notify::new()),
            claimed: Mutex::new(HashSet::new()),
            gates: Mutex::new(HashMap::new()),
            tasks: Mutex::new(None),
        }
    }

    pub(crate) fn timing(&self) -> JobTiming {
        self.timing
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_timing(&self, timing: JobTiming) {
        *self.timing.write().unwrap_or_else(PoisonError::into_inner) = timing;
    }

    pub(crate) fn handler(&self, kind: TargetKind) -> Option<Arc<dyn JobCompletionHandler>> {
        self.handlers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&kind)
            .cloned()
    }

    pub(crate) fn set_handler(&self, kind: TargetKind, handler: Arc<dyn JobCompletionHandler>) {
        self.handlers
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(kind, handler);
    }

    /// Tells the dispatcher that there may be work (a no-op when the queue is not running: the
    /// wake-up is remembered and found by the first scan).
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    /// The gate of `provider`, created with `limit` permits (at least one) on first use.
    pub(crate) fn gate(&self, provider: &ProviderId, limit: usize) -> Arc<Semaphore> {
        self.gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(provider.clone())
            .or_insert_with(|| Arc::new(Semaphore::new(limit.max(1))))
            .clone()
    }

    /// Marks `id` as being worked on; `false` when a task already has it.
    pub(crate) fn claim(&self, id: JobId) -> bool {
        self.claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id)
    }

    pub(crate) fn release(&self, id: JobId) {
        self.claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
    }

    /// Whether a task is working on `id`.
    pub(crate) fn is_claimed(&self, id: JobId) -> bool {
        self.claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
    }

    /// Forgets every claim (the tasks are gone).
    pub(crate) fn clear_claims(&self) {
        self.claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// The wake-up signal, for the dispatcher (which must not hold the engine).
    pub(crate) fn wake_handle(&self) -> Arc<Notify> {
        self.wake.clone()
    }

    pub(crate) fn downloads(&self) -> &HttpClient {
        &self.downloads
    }

    /// Makes the queue "running" (an empty task set); `false` when it already is.
    pub(crate) fn begin(&self) -> bool {
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        if tasks.is_some() {
            return false;
        }
        *tasks = Some(JoinSet::new());
        true
    }

    /// Runs `future` with the queue's tasks; `false` (and nothing runs) when the queue is not
    /// running.
    pub(crate) fn spawn(
        &self,
        future: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> bool {
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        match tasks.as_mut() {
            Some(set) => {
                set.spawn(future);
                true
            }
            None => false,
        }
    }

    /// Collects the tasks that finished (a panicked one is reported).
    pub(crate) fn reap(&self) {
        let mut tasks = self.tasks.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(set) = tasks.as_mut() {
            while let Some(finished) = set.try_join_next() {
                if let Err(error) = finished {
                    tracing::error!(%error, "a job task ended abnormally");
                }
            }
        }
    }

    /// Takes the tasks out: the queue is no longer running.
    pub(crate) fn take_tasks(&self) -> Option<JoinSet<()>> {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// The error of an operation on a job that does not exist.
pub(crate) fn job_not_found(id: JobId) -> AppError {
    AppError::not_found(format!("job {id}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_media_target_stored_before_sound_effects_had_a_shot_still_reads() {
        let old: JobTarget =
            serde_json::from_value(json!({"type": "episodeMedia", "kind": "Music"})).unwrap();
        assert_eq!(
            old,
            JobTarget::EpisodeMedia {
                kind: TakeKind::Music,
                shot_id: None,
                at_s: None,
            }
        );
        assert_eq!(old.shot_id(), None);
    }

    #[test]
    fn a_sound_effect_target_names_its_shot_and_where_the_cue_starts() {
        let shot_id = ShotId::new();
        let target = JobTarget::EpisodeMedia {
            kind: TakeKind::Sfx,
            shot_id: Some(shot_id),
            at_s: Some(0.75),
        };
        assert_eq!(target.shot_id(), Some(shot_id));
        assert!(target.accepts(Capability::Sfx));
        assert!(!target.accepts(Capability::Music));
        let json = serde_json::to_value(&target).unwrap();
        assert_eq!(json["atS"], 0.75);
        assert_eq!(serde_json::from_value::<JobTarget>(json).unwrap(), target);
        // A music target adds nothing to what was stored before.
        let music = serde_json::to_value(JobTarget::EpisodeMedia {
            kind: TakeKind::Music,
            shot_id: None,
            at_s: None,
        })
        .unwrap();
        assert_eq!(music, json!({"type": "episodeMedia", "kind": "Music"}));
    }
}
