//! What the rest of an episode will cost (FR-013, FR-021, constitution III): `episode_estimate`.
//!
//! The estimate is **recomputed from the episode on disk at every call**, so it follows every
//! edit of the script. It covers what is still to be generated, step by step, with the model
//! each step will use (the one chosen for the episode, else the default one):
//!
//! | step | what is estimated |
//! |------|-------------------|
//! | `Text` | the script, until there is one |
//! | `Voice` | the characters of every line |
//! | `Image` | one key image per shot, with the references the real request will carry |
//! | `Video` | the duration of every shot, as the model bills it (clamped, rounded up) |
//! | `LipSync` | the clip of every shot with a line spoken on screen |
//! | `Music` | the longest target duration, unless the episode has a music |
//! | `Sfx` | nothing: sound effects are placed by the user, one by one |
//!
//! An element is **left out** when it needs nothing: it has an active take that is not stale (an
//! imported clip counts, which is why importing one makes the video step of the shot free), or
//! a job for it is already in the queue (its estimate is in [`EpisodeEstimate::reserved`]). So
//! `spent + reserved + total` is what the episode will have cost once everything is generated,
//! to compare with the `cap`.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tc_catalog::{EstimateInput, ModelSpec, estimate};
use tc_domain::{
    Capability, CharacterId, Episode, EpisodeId, SeriesId, Shot, ShotId, TakeKind, UsdMicros,
};
use tc_providers::params::effective_duration_s;
use tc_store::db::{JobFilter, JobRecord, JobState};
use tc_store::{EpisodeRepo, SeriesRepo};

use super::model_spec;
use super::script::text_request;
use crate::budget::BudgetGuard;
use crate::engine::Engine;
use crate::error::AppError;
use crate::jobs::{JobTarget, StoredJob};

/// The jobs that hold money (the states counted in `reserved`).
pub(super) const PENDING: [JobState; 6] = [
    JobState::Queued,
    JobState::Submitting,
    JobState::Submitted,
    JobState::Running,
    JobState::Downloading,
    JobState::NeedsAttention,
];

/// Size of a script request that cannot be built (an episode that is not in a state to be
/// written), in tokens: a rough prompt, so that the estimate is not zero.
const FALLBACK_PROMPT_TOKENS: u32 = 3000;

/// References counted for a key image when the request cannot be built.
const FALLBACK_REFERENCES: u32 = 4;

/// The cost of what is left to generate for an episode (`episode_estimate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeEstimate {
    /// By step. Every capability is there, `Sfx` included (zero).
    pub by_capability: BTreeMap<Capability, UsdMicros>,
    /// The sum of `by_capability`.
    pub total: UsdMicros,
    /// Already spent (the ledger).
    pub spent: UsdMicros,
    /// Held by the jobs in progress.
    pub reserved: UsdMicros,
    /// The spending cap of the episode.
    pub cap: UsdMicros,
}

/// What is already in the queue for an episode.
#[derive(Debug, Default)]
pub(super) struct Pending {
    /// Elements of shots with a job in progress.
    elements: HashSet<(ShotId, TakeKind)>,
    script: bool,
    music: bool,
}

impl Pending {
    pub(super) fn of(jobs: &[JobRecord]) -> Self {
        let mut pending = Self::default();
        for job in jobs {
            let Ok(stored) = serde_json::from_str::<StoredJob>(&job.request_json) else {
                continue;
            };
            match stored.target {
                JobTarget::ShotTake { shot_id, kind } => {
                    pending.elements.insert((shot_id, kind));
                }
                JobTarget::EpisodeScript => pending.script = true,
                JobTarget::EpisodeMedia {
                    kind: TakeKind::Music,
                    ..
                } => pending.music = true,
                JobTarget::EpisodeMedia { .. } => {}
            }
        }
        pending
    }

    /// `kind` of `shot` still has to be generated: no current take, no job for it.
    pub(super) fn needs(&self, shot: &Shot, kind: TakeKind) -> bool {
        let current = shot.active_take(kind).is_some() && !shot.stale.get(kind);
        !current && !self.in_progress(shot.id, kind)
    }

    /// A job for `kind` of the shot is in the queue.
    pub(super) fn in_progress(&self, shot_id: ShotId, kind: TakeKind) -> bool {
        self.elements.contains(&(shot_id, kind))
    }
}

impl Engine {
    /// The cost of what is left to generate for the episode, step by step, with what was spent
    /// and what is held (see the module documentation). Free: it calls no provider.
    ///
    /// # Errors
    ///
    /// `NotFound`, `Io`.
    pub async fn episode_estimate(
        &self,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<EpisodeEstimate, AppError> {
        let (series_handle, episode_handle) = self.locate_episode(series_id, episode_id)?;
        let series = SeriesRepo::new(self.workspace()).load(&series_handle.folder)?;
        let episode =
            EpisodeRepo::new(self.workspace()).load(&series_handle, &episode_handle.folder)?;
        let (usage, jobs) = self
            .blocking_db(move |db| {
                let usage = BudgetGuard::usage(db, episode_id)?;
                let jobs = db.list_jobs(&JobFilter::episode(episode_id).in_states(&PENDING))?;
                Ok((usage, jobs))
            })
            .await?;
        let pending = Pending::of(&jobs);

        let mut by_capability: BTreeMap<Capability, UsdMicros> = Capability::ALL
            .into_iter()
            .map(|capability| (capability, UsdMicros::ZERO))
            .collect();

        // Text: the script, while there is none and none is being written.
        if episode.script.is_none()
            && !pending.script
            && let Some(spec) = model_spec(self, &episode, Capability::Text)
        {
            let tokens = match text_request(self, &series_handle, &series, &episode, &spec) {
                Ok((_, tokens)) => tokens,
                Err(error) => {
                    tracing::debug!(%error, "the script request cannot be built: a rough size is used");
                    FALLBACK_PROMPT_TOKENS
                }
            };
            by_capability.insert(
                Capability::Text,
                estimate(&spec, &EstimateInput::for_tokens(tokens, None)),
            );
        }

        let steps = Steps::new(self, &episode);
        for shot in episode.shots() {
            for (capability, cost) in steps.shot_costs(self, &series, &episode, shot, &pending) {
                let total = by_capability.entry(capability).or_insert(UsdMicros::ZERO);
                *total = total.saturating_add(cost);
            }
        }

        // Music: a generated one, unless the episode has one (the series' tracks are free).
        if episode.edit.music.is_none()
            && !pending.music
            && let Some(spec) = model_spec(self, &episode, Capability::Music)
        {
            let seconds = effective_duration_s(&spec, f64::from(episode.target_duration.max_s));
            by_capability.insert(
                Capability::Music,
                estimate(&spec, &EstimateInput::for_seconds(seconds)),
            );
        }

        let total = by_capability
            .values()
            .fold(UsdMicros::ZERO, |sum, cost| sum.saturating_add(*cost));
        Ok(EpisodeEstimate {
            by_capability,
            total,
            spent: usage.spent,
            reserved: usage.reserved,
            cap: episode.budget_cap,
        })
    }
}

/// The models of the shot-bound steps of an episode.
struct Steps {
    voice: Option<ModelSpec>,
    image: Option<ModelSpec>,
    video: Option<ModelSpec>,
    lipsync: Option<ModelSpec>,
}

impl Steps {
    fn new(engine: &Engine, episode: &Episode) -> Self {
        let model = |capability| model_spec(engine, episode, capability);
        Self {
            voice: model(Capability::Voice),
            image: model(Capability::Image),
            video: model(Capability::Video),
            lipsync: model(Capability::LipSync),
        }
    }

    /// The model that will speak for `speaker`: the one its voice is bound to, else the one of
    /// the episode. A bound model the catalog does not have cannot be priced: the model of the
    /// episode stands in (the launch itself refuses that voice, `errors.noVoiceModel`).
    fn voice_spec(
        &self,
        engine: &Engine,
        series: &tc_domain::Series,
        speaker: CharacterId,
    ) -> Option<ModelSpec> {
        let voice = series
            .character(speaker)
            .and_then(|character| character.voice.as_ref());
        if let Some(voice) = voice
            && let Some(bound) = voice.model.as_deref()
        {
            match engine.bound_voice_model(&voice.provider, bound) {
                Ok(spec) => return Some(spec),
                Err(error) => tracing::debug!(%error, "the bound voice model cannot be priced"),
            }
        }
        self.voice.clone()
    }

    /// What each step still has to bill for `shot`.
    fn shot_costs(
        &self,
        engine: &Engine,
        series: &tc_domain::Series,
        episode: &Episode,
        shot: &Shot,
        pending: &Pending,
    ) -> Vec<(Capability, UsdMicros)> {
        let mut costs = Vec::new();

        if let Some(line) = &shot.line
            && pending.needs(shot, TakeKind::Voice)
            && let Some(spec) = self.voice_spec(engine, series, line.speaker)
        {
            let chars = u32::try_from(line.text.chars().count()).unwrap_or(u32::MAX);
            costs.push((
                Capability::Voice,
                estimate(&spec, &EstimateInput::for_chars(chars)),
            ));
        }

        if let Some(spec) = &self.image
            && pending.needs(shot, TakeKind::Keyframe)
        {
            costs.push((
                Capability::Image,
                estimate(
                    spec,
                    &EstimateInput::for_images(1, reference_count(series, episode, shot, spec)),
                ),
            ));
        }

        // The clip lasts what the shot lasts, as the model will be asked for it.
        let clip_s = self
            .video
            .as_ref()
            .map_or(f64::from(shot.planned_duration_s), |spec| {
                effective_duration_s(spec, f64::from(shot.planned_duration_s))
            });
        if let Some(spec) = &self.video
            && pending.needs(shot, TakeKind::Video)
        {
            costs.push((
                Capability::Video,
                estimate(spec, &EstimateInput::for_seconds(clip_s)),
            ));
        }

        if let Some(spec) = &self.lipsync
            && shot.needs_lipsync()
            && pending.needs(shot, TakeKind::LipSync)
        {
            costs.push((
                Capability::LipSync,
                estimate(
                    spec,
                    &EstimateInput::for_seconds(effective_duration_s(spec, clip_s)),
                ),
            ));
        }
        costs
    }
}

/// How many reference images the key image of `shot` will carry: what the real request builds
/// (characters, set, style, cut to the model's limit). A shot that cannot be built (an unknown
/// character) is counted with the most the model accepts: an estimate is never too low.
fn reference_count(
    series: &tc_domain::Series,
    episode: &Episode,
    shot: &Shot,
    spec: &ModelSpec,
) -> u32 {
    let request = crate::prompts::build_keyframe_request(series, episode, shot, spec, |asset| {
        PathBuf::from(asset.as_str())
    });
    match request {
        Ok(request) => u32::try_from(request.references.len()).unwrap_or(u32::MAX),
        Err(_) => spec.limits.max_ref_images.unwrap_or(FALLBACK_REFERENCES),
    }
}
