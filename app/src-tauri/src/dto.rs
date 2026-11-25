//! The payloads of the engine's events, mirrored for TypeScript.
//!
//! The engine emits [`tc_engine::EngineEvent`]s, which the bridge ([`crate::events`]) sends to
//! the UI on `job://updated`, `episode://updated`, `budget://blocked` and `render://*`. The
//! engine does not depend on specta, so the shell mirrors the payloads here: same fields, same
//! names, therefore the same JSON, and `specta::Type` so that `bindings.ts` types them (the
//! events themselves are not commands, so `tauri-specta` does not see them: they are registered
//! with `Builder::typ`). The same approach as [`crate::error::CommandError`] for `AppError`.
//!
//! The tests pin the equivalence with the engine's serialization, and [`EventPayload`] is an
//! exhaustive `match` over the engine's events: adding an event to the engine does not compile
//! until its payload is mirrored here.
//!
//! Amounts are [`UsdMicros`], exported as `number`; dates are ISO-8601 strings.

use serde::Serialize;
use specta::Type;
use tc_domain::{
    Capability, EpisodeId, JobId, ProviderId, SeriesId, ShotId, TakeId, Timestamp, UsdMicros,
};
use tc_engine::EngineEvent;

use crate::error::CommandError;

/// Identifier of a preview or export render (`render://*` events, `render_cancel`): a UUID string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Type)]
#[serde(transparent)]
pub struct RenderId(String);

impl From<tc_engine::RenderId> for RenderId {
    fn from(id: tc_engine::RenderId) -> Self {
        Self(id.to_string())
    }
}

/// Where a job is. `needs_attention`: the billing outcome is unknown and the user must decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Waiting for a worker (also: back after a transient error).
    Queued,
    /// The submission request is being sent.
    Submitting,
    /// The provider accepted the job.
    Submitted,
    /// The provider is working on it.
    Running,
    /// The result is being downloaded.
    Downloading,
    /// Done: the result is a take.
    Succeeded,
    /// Definitive failure.
    Failed,
    /// Cancelled by the user.
    Cancelled,
    /// Ambiguous outcome (billing uncertain): never retried automatically.
    NeedsAttention,
}

impl From<tc_store::db::JobState> for JobState {
    fn from(state: tc_store::db::JobState) -> Self {
        use tc_store::db::JobState as Engine;
        match state {
            Engine::Queued => Self::Queued,
            Engine::Submitting => Self::Submitting,
            Engine::Submitted => Self::Submitted,
            Engine::Running => Self::Running,
            Engine::Downloading => Self::Downloading,
            Engine::Succeeded => Self::Succeeded,
            Engine::Failed => Self::Failed,
            Engine::Cancelled => Self::Cancelled,
            Engine::NeedsAttention => Self::NeedsAttention,
        }
    }
}

/// What the UI needs to know about a job (`job://updated`, `jobs_list`).
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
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
    /// Where the job is.
    pub state: JobState,
    /// How many submissions were attempted.
    pub attempts: u32,
    /// Estimated cost.
    pub estimated: UsdMicros,
    /// Actual cost, when known.
    pub actual: Option<UsdMicros>,
    /// Machine code of the last error (`ambiguous`, `no_credit`...).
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

impl From<&tc_engine::JobDto> for JobDto {
    fn from(job: &tc_engine::JobDto) -> Self {
        Self {
            id: job.id,
            episode_id: job.episode_id,
            series_id: job.series_id,
            shot_id: job.shot_id,
            capability: job.capability,
            provider: job.provider.clone(),
            model: job.model.clone(),
            state: job.state.into(),
            attempts: job.attempts,
            estimated: job.estimated,
            actual: job.actual,
            error_kind: job.error_kind.clone(),
            error_message: job.error_message.clone(),
            result_take_id: job.result_take_id,
            created_at: job.created_at,
            updated_at: job.updated_at,
        }
    }
}

/// `episode://updated`: `episode.json` was written, the UI reloads it.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeUpdated {
    /// The series of the episode.
    pub series_id: SeriesId,
    /// The episode.
    pub episode_id: EpisodeId,
}

/// `budget://blocked`: a generation was refused by the spending cap of the episode.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BudgetBlocked {
    /// The episode.
    pub episode_id: EpisodeId,
    /// Its cap.
    pub cap: UsdMicros,
    /// Already spent.
    pub spent: UsdMicros,
    /// Committed to jobs in progress.
    pub reserved: UsdMicros,
    /// What the refused generation would have cost.
    pub estimate: UsdMicros,
}

/// `render://progress`: a render advances.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RenderProgress {
    /// The render.
    pub render_id: RenderId,
    /// What it is doing (`encode`, `mix`...).
    pub phase: String,
    /// Progress of the whole render, from 0 to 1.
    #[specta(type = specta_typescript::Number)]
    pub progress: f32,
}

/// `render://done`: a render finished.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RenderDone {
    /// The render.
    pub render_id: RenderId,
    /// The video produced, relative to the workspace with `/` separators.
    pub output_path: String,
    /// `publication.txt`, for an export.
    pub publication_path: Option<String>,
}

/// `render://failed`: a render failed.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RenderFailed {
    /// The render.
    pub render_id: RenderId,
    /// Why.
    pub error: CommandError,
}

/// The payload of any engine event, as the UI receives it (no `type` tag: the channel says what
/// it is). Only used to keep the mirror exhaustive, hence not exported.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum EventPayload {
    /// `job://updated`.
    JobUpdated(JobDto),
    /// `episode://updated`.
    EpisodeUpdated(EpisodeUpdated),
    /// `budget://blocked`.
    BudgetBlocked(BudgetBlocked),
    /// `render://progress`.
    RenderProgress(RenderProgress),
    /// `render://done`.
    RenderDone(RenderDone),
    /// `render://failed`.
    RenderFailed(RenderFailed),
}

impl From<&EngineEvent> for EventPayload {
    fn from(event: &EngineEvent) -> Self {
        match event {
            EngineEvent::JobUpdated(job) => Self::JobUpdated(job.into()),
            EngineEvent::EpisodeUpdated {
                series_id,
                episode_id,
            } => Self::EpisodeUpdated(EpisodeUpdated {
                series_id: *series_id,
                episode_id: *episode_id,
            }),
            EngineEvent::BudgetBlocked {
                episode_id,
                cap,
                spent,
                reserved,
                estimate,
            } => Self::BudgetBlocked(BudgetBlocked {
                episode_id: *episode_id,
                cap: *cap,
                spent: *spent,
                reserved: *reserved,
                estimate: *estimate,
            }),
            EngineEvent::RenderProgress {
                render_id,
                phase,
                progress,
            } => Self::RenderProgress(RenderProgress {
                render_id: (*render_id).into(),
                phase: phase.clone(),
                progress: *progress,
            }),
            EngineEvent::RenderDone {
                render_id,
                output_path,
                publication_path,
            } => Self::RenderDone(RenderDone {
                render_id: (*render_id).into(),
                output_path: output_path.clone(),
                publication_path: publication_path.clone(),
            }),
            EngineEvent::RenderFailed { render_id, error } => Self::RenderFailed(RenderFailed {
                render_id: (*render_id).into(),
                error: error.into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use tc_domain::{
        Capability, EpisodeId, JobId, ProviderId, SeriesId, ShotId, TakeId, UsdMicros,
    };
    use tc_engine::{AppError, EngineEvent, JobDto as EngineJobDto, RenderId as EngineRenderId};
    use tc_store::db::JobState as EngineJobState;

    use super::*;
    use crate::events::event_payload;

    fn engine_job(state: EngineJobState) -> EngineJobDto {
        let now = tc_domain::now();
        EngineJobDto {
            id: JobId::new(),
            episode_id: EpisodeId::new(),
            series_id: SeriesId::new(),
            shot_id: Some(ShotId::new()),
            capability: Capability::LipSync,
            provider: ProviderId::new("fal").expect("provider id"),
            model: "some-model".to_owned(),
            state,
            attempts: 2,
            estimated: UsdMicros::new(1_500_000),
            actual: Some(UsdMicros::new(1_250_000)),
            error_kind: Some("ambiguous".to_owned()),
            error_message: Some("the request timed out".to_owned()),
            result_take_id: Some(TakeId::new()),
            created_at: now,
            updated_at: now,
        }
    }

    fn wire<T: serde::Serialize>(value: &T) -> Value {
        serde_json::to_value(value).expect("serialize")
    }

    #[test]
    fn job_dto_is_the_engine_job_dto_on_the_wire() {
        for state in EngineJobState::ALL {
            let engine = engine_job(state);

            let mirrored = JobDto::from(&engine);

            assert_eq!(wire(&mirrored), wire(&engine), "{state:?}");
        }
    }

    #[test]
    fn job_dto_keeps_absent_options_as_null() {
        let mut engine = engine_job(EngineJobState::Queued);
        engine.shot_id = None;
        engine.actual = None;
        engine.error_kind = None;
        engine.error_message = None;
        engine.result_take_id = None;

        assert_eq!(wire(&JobDto::from(&engine)), wire(&engine));
    }

    #[test]
    fn every_job_state_keeps_its_wire_name() {
        for state in EngineJobState::ALL {
            assert_eq!(wire(&JobState::from(state)), wire(&state), "{state:?}");
        }
    }

    fn every_engine_event() -> Vec<EngineEvent> {
        let render_id = EngineRenderId::new();
        vec![
            EngineEvent::JobUpdated(engine_job(EngineJobState::Running)),
            EngineEvent::EpisodeUpdated {
                series_id: SeriesId::new(),
                episode_id: EpisodeId::new(),
            },
            EngineEvent::BudgetBlocked {
                episode_id: EpisodeId::new(),
                cap: UsdMicros::from_dollars(25),
                spent: UsdMicros::new(24_000_000),
                reserved: UsdMicros::new(500_000),
                estimate: UsdMicros::new(2_000_000),
            },
            EngineEvent::RenderProgress {
                render_id,
                phase: "encode".to_owned(),
                progress: 0.5,
            },
            EngineEvent::RenderDone {
                render_id,
                output_path: "series/a/episodes/b/exports/final.mp4".to_owned(),
                publication_path: Some("series/a/episodes/b/exports/publication.txt".to_owned()),
            },
            EngineEvent::RenderDone {
                render_id,
                output_path: "series/a/episodes/b/exports/preview.mp4".to_owned(),
                publication_path: None,
            },
            EngineEvent::RenderFailed {
                render_id,
                error: AppError::internal("ffmpeg crashed").with_param("code", 1),
            },
        ]
    }

    #[test]
    fn every_event_payload_is_the_one_the_ui_receives() {
        for event in every_engine_event() {
            let mirrored = EventPayload::from(&event);

            assert_eq!(
                wire(&mirrored),
                event_payload(&event),
                "{}",
                event.channel()
            );
        }
    }

    #[test]
    fn render_id_is_a_plain_string() {
        let id = EngineRenderId::new();

        assert_eq!(wire(&RenderId::from(id)), json!(id.to_string()));
    }
}
