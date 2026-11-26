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
//! [`ProviderInfoDto`] mirrors the engine's `ProviderInfo` (the services of the settings screen)
//! the same way, under the name of the contract (`ProviderInfo`).
//!
//! Amounts are [`UsdMicros`], exported as `number`; dates are ISO-8601 strings.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Number;
use tc_domain::{
    AssetPath, Capability, ConnectionStatus, Episode, EpisodeId, EpisodeStage, JobId, ProviderId,
    SeriesId, ShotId, Take, TakeId, Timestamp, UsdMicros,
};
use tc_engine::EngineEvent;
use tc_providers::AccountStatus;

use crate::error::CommandError;

/// Identifier of a preview or export render (`render://*` events, `render_cancel`): a UUID string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct RenderId(String);

impl RenderId {
    /// The id as the engine writes it (a hyphenated UUID).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<tc_engine::RenderId> for RenderId {
    fn from(id: tc_engine::RenderId) -> Self {
        Self(id.to_string())
    }
}

/// Where a job is. `needs_attention`: the billing outcome is unknown and the user must decide.
/// Also read from the UI: `jobs_list` filters by state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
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

impl From<JobState> for tc_store::db::JobState {
    fn from(state: JobState) -> Self {
        match state {
            JobState::Queued => Self::Queued,
            JobState::Submitting => Self::Submitting,
            JobState::Submitted => Self::Submitted,
            JobState::Running => Self::Running,
            JobState::Downloading => Self::Downloading,
            JobState::Succeeded => Self::Succeeded,
            JobState::Failed => Self::Failed,
            JobState::Cancelled => Self::Cancelled,
            JobState::NeedsAttention => Self::NeedsAttention,
        }
    }
}

/// What the UI needs to know about a job (`job://updated`, `jobs_list`, `job_cancel`,
/// `job_resolve_ambiguous`).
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

/// What a key check says about the account behind it (shown once, right after the check).
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccount {
    /// Name or label of the key / account.
    pub label: Option<String>,
    /// Remaining credit, when the provider says it.
    pub credit_usd: Option<UsdMicros>,
    /// Any other useful detail (plan, quota used...).
    pub detail: Option<String>,
}

impl From<AccountStatus> for ProviderAccount {
    fn from(account: AccountStatus) -> Self {
        Self {
            label: account.label,
            credit_usd: account.credit_usd,
            detail: account.detail,
        }
    }
}

/// A service as the settings screen shows it (`providers_list`, `provider_set_key`,
/// `provider_verify`, `provider_delete_key`). In TypeScript it is `ProviderInfo`, the name of
/// the contract. It never carries the key (constitution II): the engine's type has no such field.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "ProviderInfo", rename_all = "camelCase")]
pub struct ProviderInfoDto {
    /// The service (`"fal"`).
    pub id: ProviderId,
    /// Its name (`"fal.ai"`).
    pub display_name: String,
    /// The steps it can serve.
    pub capabilities: Vec<Capability>,
    /// The service needs an API key. `false` for the local voice service (`voix`): the screen
    /// shows its address and « Verify » instead of a key field.
    pub needs_key: bool,
    /// A key is stored in the keychain (always `false` for a service that needs none).
    pub has_key: bool,
    /// Outcome of the last check (`Unknown` for a service that needs a key and has none).
    pub status: ConnectionStatus,
    /// When the service was last found working.
    pub last_verified_at: Option<Timestamp>,
    /// The address the user chose for a service that runs on the machine; `null` = the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The address that applies when none was chosen (`http://127.0.0.1:8767` for `voix`);
    /// absent for the services of the cloud.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_base_url: Option<String>,
    /// What the check that has just been run says about the account; only present in the answer
    /// of a check that accepted the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<ProviderAccount>,
    /// Why the check that has just been run failed (English, any key masked); only present in the
    /// answer of a check that failed. For `voix` it says to run `voix api on`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

impl From<tc_engine::ProviderInfo> for ProviderInfoDto {
    fn from(info: tc_engine::ProviderInfo) -> Self {
        Self {
            id: info.id,
            display_name: info.display_name,
            capabilities: info.capabilities,
            needs_key: info.needs_key,
            has_key: info.has_key,
            status: info.status,
            last_verified_at: info.last_verified_at,
            base_url: info.base_url,
            default_base_url: info.default_base_url,
            account: info.account.map(ProviderAccount::from),
            last_error: info.last_error,
        }
    }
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

// ------------------------------------------------------------------------- series and voices

/// One line of the series list (`series_list`). In TypeScript it is `SeriesSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "SeriesSummary", rename_all = "camelCase")]
pub struct SeriesSummaryDto {
    /// The series.
    pub id: SeriesId,
    /// Its name.
    pub name: String,
    /// How many episodes it holds.
    pub episode_count: u32,
    /// When it was last saved.
    pub updated_at: Timestamp,
}

impl From<tc_engine::SeriesSummary> for SeriesSummaryDto {
    fn from(summary: tc_engine::SeriesSummary) -> Self {
        Self {
            id: summary.id,
            name: summary.name,
            episode_count: u32::try_from(summary.episode_count).unwrap_or(u32::MAX),
            updated_at: summary.updated_at,
        }
    }
}

/// A voice of the library of a voice service (`voices_list`). In TypeScript it is `VoiceInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "VoiceInfo", rename_all = "camelCase")]
pub struct VoiceInfoDto {
    /// What to give to `voice_preview` and to the voice of a character.
    pub voice_id: String,
    /// Display name.
    pub name: Option<String>,
    /// Labels of the service (gender, accent, age...).
    pub labels: BTreeMap<String, String>,
    /// URL of a short audio sample, when the service gives one (free to play).
    pub preview_url: Option<String>,
    /// Languages the voice is verified for.
    pub languages: Vec<String>,
}

impl From<tc_providers::VoiceInfo> for VoiceInfoDto {
    fn from(voice: tc_providers::VoiceInfo) -> Self {
        Self {
            voice_id: voice.voice_id,
            name: voice.name,
            labels: voice.labels,
            preview_url: voice.preview_url,
            languages: voice.languages,
        }
    }
}

/// One page of voices (`voices_list`). In TypeScript it is `VoicePage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "VoicePage", rename_all = "camelCase")]
pub struct VoicePageDto {
    /// The voices of this page.
    pub voices: Vec<VoiceInfoDto>,
    /// Cursor of the next page, absent on the last one.
    pub next_cursor: Option<String>,
}

impl From<tc_providers::VoicePage> for VoicePageDto {
    fn from(page: tc_providers::VoicePage) -> Self {
        Self {
            voices: page.voices.into_iter().map(Into::into).collect(),
            next_cursor: page.next_cursor,
        }
    }
}

/// A voice speaking a sample sentence (`voice_preview`). In TypeScript it is `VoicePreview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "VoicePreview", rename_all = "camelCase")]
pub struct VoicePreviewDto {
    /// The audio file, relative to the workspace (`previews/voice-<hash>.mp3`).
    pub audio_path: AssetPath,
    /// What this call cost: zero when the same preview was already paid for.
    pub cost: UsdMicros,
    /// The audio came from the cache (nothing was paid).
    pub cached: bool,
}

impl From<tc_engine::VoicePreview> for VoicePreviewDto {
    fn from(preview: tc_engine::VoicePreview) -> Self {
        Self {
            audio_path: preview.audio_path,
            cost: preview.cost,
            cached: preview.cached,
        }
    }
}

// ---------------------------------------------------------------------------------- episodes

/// One line of the episodes of a series (`episode_list`). In TypeScript it is `EpisodeSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "EpisodeSummary", rename_all = "camelCase")]
pub struct EpisodeSummaryDto {
    /// The episode.
    pub id: EpisodeId,
    /// Its title.
    pub title: String,
    /// Where it is in the pipeline.
    pub stage: EpisodeStage,
    /// Its one-sentence summary (empty until the script is written).
    pub summary: String,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it was last saved.
    pub updated_at: Timestamp,
}

impl From<tc_store::EpisodeSummary> for EpisodeSummaryDto {
    fn from(summary: tc_store::EpisodeSummary) -> Self {
        let tc_store::EpisodeSummary {
            id,
            title,
            folder: _,
            stage,
            summary,
            created_at,
            updated_at,
        } = summary;
        Self {
            id,
            title,
            stage,
            summary,
            created_at,
            updated_at,
        }
    }
}

/// What the cost estimate of an episode says (`episode_estimate`). In TypeScript it is
/// `EpisodeEstimate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "EpisodeEstimate", rename_all = "camelCase")]
pub struct EpisodeEstimateDto {
    /// What is still to be generated, by step (every step is there, the free ones at zero).
    pub by_capability: BTreeMap<Capability, UsdMicros>,
    /// The sum of `byCapability`.
    pub total: UsdMicros,
    /// Already spent.
    pub spent: UsdMicros,
    /// Held by the jobs in progress.
    pub reserved: UsdMicros,
    /// The spending cap of the episode.
    pub cap: UsdMicros,
}

impl From<tc_engine::pipeline::EpisodeEstimate> for EpisodeEstimateDto {
    fn from(estimate: tc_engine::pipeline::EpisodeEstimate) -> Self {
        let tc_engine::pipeline::EpisodeEstimate {
            by_capability,
            total,
            spent,
            reserved,
            cap,
        } = estimate;
        Self {
            by_capability,
            total,
            spent,
            reserved,
            cap,
        }
    }
}

/// Something to look at in a script. In TypeScript it is `ScriptWarning`, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "ScriptWarning", tag = "kind")]
pub enum ScriptWarningDto {
    /// The line takes more than the longest shot allows to say (FR-012): split it.
    #[serde(rename_all = "camelCase")]
    LineTooLong {
        /// The shot.
        shot_id: ShotId,
        /// Its position in the script, from 0.
        shot_index: u32,
        /// The estimated duration of the shot, in seconds.
        #[specta(type = Number)]
        estimated_duration_s: f32,
    },
    /// A hashtag of the model was dropped: it is not `#` followed by letters, digits or `_`.
    #[serde(rename_all = "camelCase")]
    InvalidHashtag {
        /// The hashtag as the model wrote it.
        value: String,
    },
    /// The model gave more than 10 hashtags: the last ones were dropped.
    #[serde(rename_all = "camelCase")]
    TooManyHashtags {
        /// How many were dropped.
        dropped: u32,
    },
    /// A text of the model was longer than its limit and was cut.
    #[serde(rename_all = "camelCase")]
    Truncated {
        /// The field (`title`, `shots[2].visualDescription`).
        field: String,
    },
}

impl From<tc_engine::prompts::ScriptWarning> for ScriptWarningDto {
    fn from(warning: tc_engine::prompts::ScriptWarning) -> Self {
        use tc_engine::prompts::ScriptWarning;
        match warning {
            ScriptWarning::LineTooLong {
                shot_id,
                shot_index,
                estimated_duration_s,
            } => Self::LineTooLong {
                shot_id,
                shot_index: u32::try_from(shot_index).unwrap_or(u32::MAX),
                estimated_duration_s,
            },
            ScriptWarning::InvalidHashtag { value } => Self::InvalidHashtag { value },
            ScriptWarning::TooManyHashtags { dropped } => Self::TooManyHashtags {
                dropped: u32::try_from(dropped).unwrap_or(u32::MAX),
            },
            ScriptWarning::Truncated { field } => Self::Truncated { field },
        }
    }
}

/// An episode and what is worth saying about its script (`episode_get`). In TypeScript it is
/// `EpisodeDetail`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "EpisodeDetail", rename_all = "camelCase")]
pub struct EpisodeDetailDto {
    /// The episode, as on disk.
    pub episode: Episode,
    /// The shots whose line is too long for one shot (recomputed at every call).
    pub script_warnings: Vec<ScriptWarningDto>,
}

/// An episode that was created and what became of its script (`episode_create`). In TypeScript it
/// is `EpisodeCreated`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "EpisodeCreated", rename_all = "camelCase")]
pub struct EpisodeCreatedDto {
    /// The episode as created (stage `Idea`): it exists whatever happened to the script.
    pub episode: Episode,
    /// The job that writes the script, `null` when it could not be queued (see `scriptError`).
    pub script_job: Option<JobId>,
    /// Why the script was not launched (service not connected, spending cap...): the user fixes
    /// it, then asks for the script with `script_generate`.
    pub script_error: Option<CommandError>,
}

/// A script that was validated and what became of the next step (`script_validate`). In
/// TypeScript it is `ScriptValidation`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "ScriptValidation", rename_all = "camelCase")]
pub struct ScriptValidationDto {
    /// The episode, validated (stage `ScriptValidated`).
    pub episode: Episode,
    /// Why the storyboard could not start (no voice for a character...), `null` when it did. The
    /// validation stands either way.
    pub next_step: Option<CommandError>,
}

// ---------------------------------------------------------------------------------- storyboard

/// What `element_regenerate` queued (`element_regenerate`). In TypeScript it is
/// `RegenerateOutcome`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "RegenerateOutcome", rename_all = "camelCase")]
pub struct RegenerateOutcomeDto {
    /// The job that makes the new take, `null` when the identical request was served by the cache
    /// (see `cacheHitTake`).
    pub job_id: Option<JobId>,
    /// What the generation costs (what it would have cost, for a cache hit): shown before it is
    /// billed.
    pub estimate: UsdMicros,
    /// The take made from the cache when there is no job: free, already in the shot.
    pub cache_hit_take: Option<Take>,
}

impl From<tc_engine::pipeline::RegenerateOutcome> for RegenerateOutcomeDto {
    fn from(outcome: tc_engine::pipeline::RegenerateOutcome) -> Self {
        let tc_engine::pipeline::RegenerateOutcome {
            job_id,
            estimate,
            cache_hit_take,
        } = outcome;
        Self {
            job_id,
            estimate,
            cache_hit_take,
        }
    }
}

/// A storyboard that was validated and what became of the video step (`storyboard_validate`). In
/// TypeScript it is `StoryboardValidation`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(rename = "StoryboardValidation", rename_all = "camelCase")]
pub struct StoryboardValidationDto {
    /// The episode, validated (stage `StoryboardValidated`).
    pub episode: Episode,
    /// Why the video step could not start (no key image for a shot...), `null` when it did. The
    /// validation stands either way.
    pub next_step: Option<CommandError>,
}

impl From<tc_engine::pipeline::StoryboardValidation> for StoryboardValidationDto {
    fn from(validation: tc_engine::pipeline::StoryboardValidation) -> Self {
        Self {
            episode: validation.episode,
            next_step: validation.next_step.err().map(Into::into),
        }
    }
}

// ------------------------------------------------------------------------------------- export

/// A model with a non-commercial licence whose output an episode uses, and the shots that use it
/// (`episode_noncommercial_models`, FR-041). In TypeScript it is `NonCommercialUse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "NonCommercialUse", rename_all = "camelCase")]
pub struct NonCommercialUseDto {
    /// `provider/modelId` (`voix/voxtral`).
    pub model: String,
    /// The name of the model shown in the choices.
    pub display_name: String,
    /// The name of its licence (`CC BY-NC 4.0`).
    pub license: String,
    /// What the model does (`Voice` for the voices).
    pub capability: Capability,
    /// The shots whose active take comes from this model, in script order.
    pub shots: Vec<NonCommercialShotDto>,
}

/// A shot that uses a model with a non-commercial licence. In TypeScript it is
/// `NonCommercialShot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename = "NonCommercialShot", rename_all = "camelCase")]
pub struct NonCommercialShotDto {
    /// The shot.
    pub shot_id: ShotId,
    /// Its position in the script, from 0: the screens say « plan 1 » for `0`.
    pub index: u32,
}

impl From<tc_engine::NonCommercialUse> for NonCommercialUseDto {
    fn from(used: tc_engine::NonCommercialUse) -> Self {
        let tc_engine::NonCommercialUse {
            model,
            display_name,
            license,
            capability,
            shots,
        } = used;
        Self {
            model,
            display_name,
            license,
            capability,
            shots: shots.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<tc_engine::NonCommercialShot> for NonCommercialShotDto {
    fn from(shot: tc_engine::NonCommercialShot) -> Self {
        let tc_engine::NonCommercialShot { shot_id, index } = shot;
        Self { shot_id, index }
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

    // ----------------------------------------------------------------------------------- providers

    fn engine_provider(account: Option<tc_providers::AccountStatus>) -> tc_engine::ProviderInfo {
        tc_engine::ProviderInfo {
            id: ProviderId::new("fal").expect("provider id"),
            display_name: "fal.ai".to_owned(),
            capabilities: vec![Capability::Image, Capability::Video],
            needs_key: true,
            has_key: true,
            status: tc_domain::ConnectionStatus::Connected,
            last_verified_at: Some(tc_domain::now()),
            base_url: None,
            default_base_url: None,
            account,
            last_error: None,
        }
    }

    #[test]
    fn provider_dto_is_the_engine_provider_info_on_the_wire() {
        let account = tc_providers::AccountStatus {
            label: Some("my key".to_owned()),
            credit_usd: Some(UsdMicros::new(12_500_000)),
            detail: Some("plan: pro".to_owned()),
        };
        for account in [
            None,
            Some(account),
            Some(tc_providers::AccountStatus::default()),
        ] {
            let engine = engine_provider(account);

            let mirrored = ProviderInfoDto::from(engine.clone());

            assert_eq!(wire(&mirrored), wire(&engine));
        }
    }

    #[test]
    fn provider_dto_of_the_local_service_carries_its_address_and_the_reason_of_a_failure() {
        let mut engine = engine_provider(None);
        engine.id = ProviderId::new("voix").expect("provider id");
        engine.needs_key = false;
        engine.has_key = false;
        engine.status = tc_domain::ConnectionStatus::Unreachable;
        engine.base_url = Some("http://192.168.1.20:8767".to_owned());
        engine.default_base_url = Some("http://127.0.0.1:8767".to_owned());
        engine.last_error = Some("start it with `voix api on`".to_owned());

        let json = wire(&ProviderInfoDto::from(engine.clone()));

        assert_eq!(json, wire(&engine));
        assert_eq!(json["needsKey"], false);
        assert_eq!(json["baseUrl"], "http://192.168.1.20:8767");
        assert_eq!(json["defaultBaseUrl"], "http://127.0.0.1:8767");
        assert_eq!(json["lastError"], "start it with `voix api on`");
    }

    #[test]
    fn provider_dto_without_a_key_has_no_account_and_no_date() {
        let mut engine = engine_provider(None);
        engine.has_key = false;
        engine.status = tc_domain::ConnectionStatus::Unknown;
        engine.last_verified_at = None;

        let json = wire(&ProviderInfoDto::from(engine.clone()));

        assert_eq!(json, wire(&engine));
        assert_eq!(json["lastVerifiedAt"], Value::Null);
        assert!(json.get("account").is_none(), "{json}");
    }

    // ------------------------------------------------------------------ non-commercial models

    #[test]
    fn non_commercial_dto_is_the_engine_one_on_the_wire() {
        let engine = vec![
            tc_engine::NonCommercialUse {
                model: "voix/voxtral".to_owned(),
                display_name: "Voxtral local".to_owned(),
                license: "CC BY-NC 4.0".to_owned(),
                capability: Capability::Voice,
                shots: vec![
                    tc_engine::NonCommercialShot {
                        shot_id: ShotId::new(),
                        index: 0,
                    },
                    tc_engine::NonCommercialShot {
                        shot_id: ShotId::new(),
                        index: 4,
                    },
                ],
            },
            tc_engine::NonCommercialUse {
                model: "fal/some-video".to_owned(),
                display_name: "Some video".to_owned(),
                license: "research only".to_owned(),
                capability: Capability::Video,
                shots: Vec::new(),
            },
        ];

        let mirrored: Vec<NonCommercialUseDto> = engine.iter().cloned().map(Into::into).collect();

        assert_eq!(wire(&mirrored), wire(&engine));
        assert_eq!(wire(&mirrored)[0]["shots"][1]["index"], 4);
    }

    // ----------------------------------------------------------------------------------- episodes

    fn engine_estimate() -> tc_engine::pipeline::EpisodeEstimate {
        let mut by_capability = BTreeMap::new();
        for (capability, micros) in [
            (Capability::Text, 12_300),
            (Capability::Voice, 450_000),
            (Capability::Image, 800_000),
            (Capability::Video, 6_000_000),
            (Capability::LipSync, 1_500_000),
            (Capability::Music, 0),
            (Capability::Sfx, 0),
        ] {
            by_capability.insert(capability, UsdMicros::new(micros));
        }
        tc_engine::pipeline::EpisodeEstimate {
            by_capability,
            total: UsdMicros::new(8_762_300),
            spent: UsdMicros::new(12_300),
            reserved: UsdMicros::new(250_000),
            cap: UsdMicros::from_dollars(25),
        }
    }

    #[test]
    fn episode_estimate_dto_is_the_engine_estimate_on_the_wire() {
        let engine = engine_estimate();

        let mirrored = EpisodeEstimateDto::from(engine.clone());

        assert_eq!(wire(&mirrored), wire(&engine));
        assert_eq!(wire(&mirrored)["byCapability"]["LipSync"], json!(1_500_000));
    }

    #[test]
    fn every_script_warning_is_the_engine_warning_on_the_wire() {
        use tc_engine::prompts::ScriptWarning;
        let warnings = [
            ScriptWarning::LineTooLong {
                shot_id: ShotId::new(),
                shot_index: 3,
                estimated_duration_s: 12.5,
            },
            ScriptWarning::InvalidHashtag {
                value: "#pas valide".to_owned(),
            },
            ScriptWarning::TooManyHashtags { dropped: 2 },
            ScriptWarning::Truncated {
                field: "shots[2].visualDescription".to_owned(),
            },
        ];
        for engine in warnings {
            let mirrored = ScriptWarningDto::from(engine.clone());

            assert_eq!(wire(&mirrored), wire(&engine), "{engine:?}");
        }
    }

    #[test]
    fn episode_summary_dto_carries_what_the_list_shows() {
        let now = tc_domain::now();
        let engine = tc_store::EpisodeSummary {
            id: EpisodeId::new(),
            title: "Le téléphone rose".to_owned(),
            folder: "le-telephone-rose-0193b2c4".to_owned(),
            stage: tc_domain::EpisodeStage::ScriptDraft,
            summary: "Un homme et son téléphone.".to_owned(),
            created_at: now,
            updated_at: now,
        };

        let json = wire(&EpisodeSummaryDto::from(engine.clone()));

        assert_eq!(json["id"], json!(engine.id.to_string()));
        assert_eq!(json["title"], json!("Le téléphone rose"));
        assert_eq!(json["stage"], json!("ScriptDraft"));
        assert_eq!(json["summary"], json!("Un homme et son téléphone."));
        assert!(json["createdAt"].is_string() && json["updatedAt"].is_string());
        assert!(
            json.get("folder").is_none(),
            "the folder is not the UI's business"
        );
    }

    // ------------------------------------------------------------------------------- storyboard

    #[test]
    fn regenerate_outcome_dto_is_the_engine_outcome_on_the_wire() {
        use tc_domain::{AssetPath, Take, TakeKind, TakeOrigin};
        let take = Take::new(
            TakeKind::Voice,
            AssetPath::new("takes/s/voice.mp3").expect("path"),
            TakeOrigin::CacheHit {
                from_fingerprint: tc_domain::Fingerprint::from_hex("0".repeat(64))
                    .expect("fingerprint"),
            },
        );
        let outcomes = [
            tc_engine::pipeline::RegenerateOutcome {
                job_id: Some(JobId::new()),
                estimate: UsdMicros::new(150_000),
                cache_hit_take: None,
            },
            tc_engine::pipeline::RegenerateOutcome {
                job_id: None,
                estimate: UsdMicros::new(20_000),
                cache_hit_take: Some(take),
            },
        ];
        for engine in outcomes {
            let mirrored = RegenerateOutcomeDto::from(engine.clone());

            assert_eq!(wire(&mirrored), wire(&engine), "{engine:?}");
        }
    }

    #[test]
    fn storyboard_validation_dto_says_why_the_video_step_did_not_start() {
        let episode = tc_testkit::builders::TestEpisode::idea(
            &tc_testkit::builders::TestSeries::mr_lonely().series,
        )
        .episode;
        let started = tc_engine::pipeline::StoryboardValidation {
            episode: episode.clone(),
            next_step: Ok(()),
        };
        let refused = tc_engine::pipeline::StoryboardValidation {
            episode,
            next_step: Err(AppError::new(
                tc_engine::AppErrorKind::Validation,
                "no keyframe",
                "errors.video.inputMissing",
            )),
        };

        let started = wire(&StoryboardValidationDto::from(started));
        let refused = wire(&StoryboardValidationDto::from(refused));

        assert_eq!(started["nextStep"], Value::Null);
        assert_eq!(
            refused["nextStep"]["i18nKey"],
            json!("errors.video.inputMissing")
        );
        assert_eq!(refused["episode"]["id"], started["episode"]["id"]);
    }

    #[test]
    fn a_job_state_can_be_read_back_from_the_wire() {
        for state in EngineJobState::ALL {
            let name = wire(&state);

            let read: JobState = serde_json::from_value(name).expect("state");

            assert_eq!(EngineJobState::from(read), state);
        }
    }
}
