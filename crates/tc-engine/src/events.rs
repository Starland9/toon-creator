//! Events emitted by the engine (contracts/tauri-commands.md « Événements »).
//!
//! The engine never knows who listens: it calls [`EventSink::emit`]. The desktop shell forwards
//! the events to the web UI (`job://updated`, `episode://updated`…, see [`EngineEvent::channel`]),
//! the CLI prints them, and tests keep them in a [`RecordingSink`].
//!
//! `emit` must not block (it is called from workers and while holding locks): a sink that does
//! slow work hands the event to a channel.

use std::fmt;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use tc_domain::{
    Capability, EpisodeId, JobId, ProviderId, SeriesId, ShotId, TakeId, Timestamp, UsdMicros,
};
use tc_providers::redact::redact;
use tc_store::db::{JobRecord, JobState};
use uuid::Uuid;

use crate::error::AppError;

/// Identifier of a preview or export render (`render://*` events, `render_cancel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RenderId(Uuid);

impl RenderId {
    /// A fresh UUID v7 identifier.
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for RenderId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for RenderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.hyphenated(), f)
    }
}

impl FromStr for RenderId {
    type Err = uuid::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(Self)
    }
}

/// What the UI needs to know about a job (`JobDto` of the IPC contract). The request and the
/// provider's handles stay in the database: they are not for display.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobDto {
    /// The job.
    pub id: JobId,
    /// The episode it works for.
    pub episode_id: EpisodeId,
    /// The series of that episode.
    pub series_id: SeriesId,
    /// The shot concerned, if any.
    pub shot_id: Option<ShotId>,
    /// What is generated.
    pub capability: Capability,
    /// The provider.
    pub provider: ProviderId,
    /// The model at that provider.
    pub model: String,
    /// Where the job is (`needs_attention`: the user must decide).
    pub state: JobState,
    /// How many submissions were attempted.
    pub attempts: u32,
    /// Estimated cost.
    pub estimated: UsdMicros,
    /// Actual cost, when known.
    pub actual: Option<UsdMicros>,
    /// Machine code of the last error (`ambiguous`, `no_credit`…).
    pub error_kind: Option<String>,
    /// Readable last error (secrets masked).
    pub error_message: Option<String>,
    /// The take produced, once the job succeeded.
    pub result_take_id: Option<TakeId>,
    /// When the job was created.
    pub created_at: Timestamp,
    /// When the job last changed.
    pub updated_at: Timestamp,
}

impl From<&JobRecord> for JobDto {
    fn from(job: &JobRecord) -> Self {
        Self {
            id: job.id,
            episode_id: job.episode_id,
            series_id: job.series_id,
            shot_id: job.shot_id,
            capability: job.capability,
            provider: job.provider.clone(),
            model: job.model.clone(),
            state: job.state,
            attempts: job.attempts,
            estimated: job.estimated,
            actual: job.actual,
            error_kind: job.error_kind.clone(),
            // Stored masked already; masked again because this goes straight to the screen.
            error_message: job.error_message.as_deref().map(redact),
            result_take_id: job.result_take_id,
            created_at: job.created_at,
            updated_at: job.updated_at,
        }
    }
}

/// Something that happened in the engine. Serialized as `{ "type": "episodeUpdated", … }` with
/// camelCase fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EngineEvent {
    /// A job changed state (`job://updated`).
    JobUpdated(JobDto),
    /// `episode.json` was written (`episode://updated`): the UI reloads it.
    EpisodeUpdated {
        /// The series of the episode.
        series_id: SeriesId,
        /// The episode.
        episode_id: EpisodeId,
    },
    /// A generation was refused by the spending cap (`budget://blocked`).
    BudgetBlocked {
        /// The episode.
        episode_id: EpisodeId,
        /// Its cap.
        cap: UsdMicros,
        /// Already spent.
        spent: UsdMicros,
        /// Committed to jobs in progress.
        reserved: UsdMicros,
        /// What the refused generation would have cost.
        estimate: UsdMicros,
    },
    /// A render advances (`render://progress`).
    RenderProgress {
        /// The render.
        render_id: RenderId,
        /// What it is doing (`encode`, `mix`…).
        phase: String,
        /// Progress of the whole render, from 0 to 1.
        progress: f32,
    },
    /// A render finished (`render://done`).
    RenderDone {
        /// The render.
        render_id: RenderId,
        /// The video produced, relative to the workspace with `/` separators.
        output_path: String,
        /// `publication.txt`, for an export.
        publication_path: Option<String>,
    },
    /// A render failed (`render://failed`).
    RenderFailed {
        /// The render.
        render_id: RenderId,
        /// Why.
        error: AppError,
    },
}

impl EngineEvent {
    /// The name of the event on the UI side (contracts/tauri-commands.md « Événements »).
    #[must_use]
    pub const fn channel(&self) -> &'static str {
        match self {
            Self::JobUpdated(_) => "job://updated",
            Self::EpisodeUpdated { .. } => "episode://updated",
            Self::BudgetBlocked { .. } => "budget://blocked",
            Self::RenderProgress { .. } => "render://progress",
            Self::RenderDone { .. } => "render://done",
            Self::RenderFailed { .. } => "render://failed",
        }
    }
}

/// Receives the events of the engine.
pub trait EventSink: Send + Sync {
    /// Handles one event. Must return quickly and never panic.
    fn emit(&self, event: EngineEvent);
}

/// Drops every event (a CLI command that does not care).
#[derive(Debug, Clone, Copy, Default)]
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _event: EngineEvent) {}
}

/// Keeps every event in memory, in order (tests).
#[derive(Debug, Default)]
pub struct RecordingSink {
    events: Mutex<Vec<EngineEvent>>,
}

impl RecordingSink {
    /// An empty sink.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<EngineEvent>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy of the events received so far, oldest first.
    #[must_use]
    pub fn events(&self) -> Vec<EngineEvent> {
        self.lock().clone()
    }

    /// Removes and returns the events received so far.
    pub fn take(&self) -> Vec<EngineEvent> {
        std::mem::take(&mut *self.lock())
    }
}

impl EventSink for RecordingSink {
    fn emit(&self, event: EngineEvent) {
        self.lock().push(event);
    }
}
