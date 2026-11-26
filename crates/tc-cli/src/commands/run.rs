//! `toon run <SERIES_ID> <EPISODE_ID> --until <script|storyboard|video> [--yes]`: advances the
//! pipeline of an episode, the way the interface does, and stops where the interface would wait
//! for the user.
//!
//! ```text
//! Idea ──script──▶ ScriptDraft ──(pause 1: --yes validates the script)──▶ ScriptValidated
//!   voices, then key images ──storyboard──▶ (pause 2: --yes confirms the cost of the video step)
//!   ──▶ StoryboardValidated ──clips, lip-sync──video──▶ Assembly
//! ```
//!
//! Without `--yes` the command stops at a pause with exit code `0` and says which one. With
//! `--yes` it validates the script, and confirms the estimate of the video step (printed first)
//! to validate the storyboard: the spending cap of the episode still applies to every
//! generation. Everything is idempotent: running the command again resumes where the previous
//! run stopped and never pays twice for the same thing.
//!
//! While it waits (polling the episode and its jobs every 200 ms, up to `--timeout`), a job that
//! fails, or whose outcome is unknown, ends the command with exit code `3`; a refusal of the
//! engine (budget, validation, a locked step) with `2`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tc_domain::{
    Episode, EpisodeId, EpisodeStage, JobId, SeriesId, TakeKind, TakeOrigin, UsdMicros,
};
use tc_engine::pipeline::register_pipeline_handlers;
use tc_engine::{AppError, AppErrorKind, Engine, JobDto, register_edit_handlers};
use tc_store::db::{JobFilter, JobRecord, JobState};

use crate::cli::Until;
use crate::error::CliError;
use crate::output::{Outcome, progress, to_json, usd};
use crate::session::open_engine;

/// How often the episode and its jobs are looked at.
const POLL: Duration = Duration::from_millis(200);
/// Polls without any generation in progress before the pipeline is asked to queue what is
/// missing (a follow-up that the cap or a missing key had refused).
const IDLE_POLLS_BEFORE_KICK: u32 = 3;
/// Fruitless kicks before the command gives up: nothing is running and nothing can be queued.
const FRUITLESS_KICKS: u32 = 2;

/// What the command line asks for.
pub struct Request {
    pub series_id: SeriesId,
    pub episode_id: EpisodeId,
    pub until: Until,
    pub yes: bool,
    pub timeout: Duration,
}

pub async fn run(workspace: Option<&Path>, request: Request) -> Result<Outcome, CliError> {
    let (engine, _) = open_engine(workspace).await?;
    // Before anything starts: a wrong id is a usage error, not a half-run.
    engine.locate_episode(request.series_id, request.episode_id)?;

    register_pipeline_handlers(&engine);
    register_edit_handlers(&engine);
    let recovery = engine.start_jobs().await?;
    if recovery.needs_attention > 0 {
        progress(&format!(
            "warning: {} generation(s) were interrupted while being sent and may have been billed: \
             they wait for your decision in the application",
            recovery.needs_attention
        ));
    }
    let result = Run::new(&engine, &request).drive().await;
    // Like a crash would, but on purpose: every job keeps its state and a later run resumes it.
    engine.stop_jobs().await;
    result
}

/// A moment where the pipeline waits for the user.
enum Pause {
    /// The script is written; validating it starts the voices and key images.
    ScriptValidation,
    /// The storyboard is complete; validating it needs the cost of the video step confirmed.
    VideoCost(UsdMicros),
}

/// What the pipeline is waiting for (and which operation resumes it).
#[derive(Clone, Copy)]
enum Phase {
    Script,
    Storyboard,
    Video,
}

struct Run<'a> {
    engine: &'a Arc<Engine>,
    request: &'a Request,
    deadline: Instant,
    /// The jobs of the episode that had failed before this run: they are not this run's news.
    known_failures: HashSet<JobId>,
}

impl<'a> Run<'a> {
    fn new(engine: &'a Arc<Engine>, request: &'a Request) -> Self {
        Self {
            engine,
            request,
            deadline: Instant::now() + request.timeout,
            known_failures: HashSet::new(),
        }
    }

    fn ids(&self) -> (SeriesId, EpisodeId) {
        (self.request.series_id, self.request.episode_id)
    }

    async fn drive(mut self) -> Result<Outcome, CliError> {
        let (series_id, episode_id) = self.ids();
        let (until, yes) = (self.request.until, self.request.yes);
        self.known_failures = self.failed_jobs()?.iter().map(|job| job.id).collect();
        let mut episode = self.episode()?;

        // The script.
        if episode.stage == EpisodeStage::Idea {
            progress("script: writing it");
            self.engine
                .script_generate(series_id, episode_id, None)
                .await?;
            episode = self
                .wait("the script", Phase::Script, |episode| {
                    episode.stage >= EpisodeStage::ScriptDraft
                })
                .await?;
        }
        if until == Until::Script {
            return self.finish(&episode, None).await;
        }

        // First pause: the script is validated, which launches the voices and key images.
        match episode.stage {
            EpisodeStage::ScriptDraft => {
                if !yes {
                    return self.finish(&episode, Some(Pause::ScriptValidation)).await;
                }
                progress("script: validated");
                let validation = self.engine.script_validate(series_id, episode_id).await?;
                validation.next_step?;
                episode = self.episode()?;
            }
            EpisodeStage::ScriptValidated => {
                // Resumed: whatever is still missing is queued (nothing is queued twice).
                self.engine
                    .storyboard_generate(series_id, episode_id)
                    .await?;
            }
            _ => {}
        }

        // The storyboard: a voice per line, a key image per shot.
        if episode.stage == EpisodeStage::ScriptValidated {
            episode = self
                .wait(
                    "the voices and key images",
                    Phase::Storyboard,
                    storyboard_complete,
                )
                .await?;
        }
        if until == Until::Storyboard {
            return self.finish(&episode, None).await;
        }

        // Second pause: the cost of the video step is confirmed, which launches the clips.
        match episode.stage {
            EpisodeStage::ScriptValidated => {
                let estimate = self
                    .engine
                    .storyboard_estimate(series_id, episode_id)
                    .await?;
                if !yes {
                    return self
                        .finish(&episode, Some(Pause::VideoCost(estimate)))
                        .await;
                }
                progress(&format!(
                    "storyboard: validated, video step confirmed at {}",
                    usd(estimate)
                ));
                let validation = self
                    .engine
                    .storyboard_validate(series_id, episode_id, estimate)
                    .await?;
                validation.next_step?;
            }
            EpisodeStage::StoryboardValidated => {
                self.engine.video_generate(series_id, episode_id).await?;
            }
            _ => {}
        }

        // The videos.
        let episode = self.episode()?;
        let episode = if episode.stage < EpisodeStage::Assembly {
            self.wait("the videos", Phase::Video, |episode| {
                episode.stage >= EpisodeStage::Assembly
            })
            .await?
        } else {
            episode
        };
        self.finish(&episode, None).await
    }

    fn episode(&self) -> Result<Episode, AppError> {
        let (series_id, episode_id) = self.ids();
        self.engine.load_episode(series_id, episode_id)
    }

    /// Waits until `done` holds for the episode. Ends early with the failure of a job, the
    /// timeout, Ctrl-C, or when nothing is running and nothing can be queued any more.
    async fn wait(
        &self,
        what: &str,
        phase: Phase,
        done: impl Fn(&Episode) -> bool,
    ) -> Result<Episode, CliError> {
        let mut idle_polls = 0;
        let mut fruitless_kicks = 0;
        loop {
            let episode = self.episode()?;
            if done(&episode) {
                return Ok(episode);
            }
            if let Some(job) = self
                .failed_jobs()?
                .into_iter()
                .find(|job| !self.known_failures.contains(&job.id))
            {
                return Err(job_error(&job).into());
            }
            if self.generations_in_progress()? {
                idle_polls = 0;
                fruitless_kicks = 0;
            } else {
                idle_polls += 1;
            }
            if idle_polls >= IDLE_POLLS_BEFORE_KICK {
                idle_polls = 0;
                // A follow-up that was refused (the cap, a key) says so here.
                if self.kick(phase).await? == 0 {
                    fruitless_kicks += 1;
                }
                if fruitless_kicks >= FRUITLESS_KICKS {
                    return Err(AppError::new(
                        AppErrorKind::Internal,
                        format!(
                            "waiting for {what}, but no generation is running and none can be \
                             queued (a generation that needs your decision? check the application)"
                        ),
                        "errors.run.stuck",
                    )
                    .into());
                }
            }
            if Instant::now() >= self.deadline {
                return Err(AppError::new(
                    AppErrorKind::Provider,
                    format!(
                        "timed out after {} s waiting for {what}; the generations keep their \
                         state: run the command again to resume",
                        self.request.timeout.as_secs()
                    ),
                    "errors.run.timeout",
                )
                .into());
            }
            tokio::select! {
                () = tokio::time::sleep(POLL) => {}
                _ = tokio::signal::ctrl_c() => return Err(CliError::Interrupted),
            }
        }
    }

    /// Asks the step to queue what is missing; how many jobs it queued.
    async fn kick(&self, phase: Phase) -> Result<usize, AppError> {
        let (series_id, episode_id) = self.ids();
        match phase {
            // Writing the script again would be paid again: the script job is the only way.
            Phase::Script => Ok(0),
            Phase::Storyboard => Ok(self
                .engine
                .storyboard_generate(series_id, episode_id)
                .await?
                .len()),
            Phase::Video => Ok(self
                .engine
                .video_generate(series_id, episode_id)
                .await?
                .len()),
        }
    }

    fn failed_jobs(&self) -> Result<Vec<JobRecord>, AppError> {
        let filter = JobFilter::episode(self.request.episode_id)
            .in_states(&[JobState::Failed, JobState::NeedsAttention]);
        Ok(self.engine.db().list_jobs(&filter)?)
    }

    fn generations_in_progress(&self) -> Result<bool, AppError> {
        let filter = JobFilter::episode(self.request.episode_id).in_states(&JobState::ACTIVE);
        Ok(!self.engine.db().list_jobs(&filter)?.is_empty())
    }

    /// The result: where the episode is, whether the target was reached or which pause stops it.
    async fn finish(&self, episode: &Episode, pause: Option<Pause>) -> Result<Outcome, CliError> {
        let (series_id, episode_id) = self.ids();
        let until = self.request.until;
        let reached = pause.is_none() && reached(until, episode);
        let (_, spent) = self
            .engine
            .db()
            .sum_for_episode(episode_id)
            .map_err(AppError::from)?;
        // Free, and only information: a failure of the estimate must not hide the result.
        let estimate = self
            .engine
            .episode_estimate(series_id, episode_id)
            .await
            .ok();

        let (pause_name, message, video_estimate) = match &pause {
            Some(Pause::ScriptValidation) => (
                Some("script"),
                Some("pause: validate the script with --yes".to_owned()),
                None,
            ),
            Some(Pause::VideoCost(cost)) => (
                Some("storyboard"),
                Some(format!(
                    "pause: confirm the video cost with --yes (estimated {})",
                    usd(*cost)
                )),
                Some(*cost),
            ),
            None => (None, None, None),
        };

        let mut text = String::new();
        if let Some(message) = &message {
            text.push_str(message);
            text.push('\n');
        }
        text.push_str(&format!(
            "{}: stage {:?}{}\n",
            episode.title,
            episode.stage,
            if reached {
                format!(" ({} reached)", until.as_str())
            } else {
                String::new()
            }
        ));
        text.push_str(&format!("spent {}", usd(spent)));
        if let Some(estimate) = &estimate {
            text.push_str(&format!(
                ", still to pay {} (cap {})",
                usd(estimate.total),
                usd(estimate.cap)
            ));
        }
        text.push('\n');

        let json: Value = json!({
            "seriesId": series_id,
            "episodeId": episode_id,
            "until": until.as_str(),
            "stage": episode.stage,
            "reached": reached,
            "pause": pause_name,
            "message": message,
            "videoEstimate": video_estimate,
            "spent": spent,
            "estimate": match &estimate {
                Some(estimate) => to_json(estimate)?,
                None => Value::Null,
            },
        });
        Ok(Outcome::ok(json, text))
    }
}

/// Whether the episode is where `until` wants it.
fn reached(until: Until, episode: &Episode) -> bool {
    match until {
        Until::Script => episode.stage >= EpisodeStage::ScriptDraft,
        Until::Storyboard => {
            episode.stage >= EpisodeStage::StoryboardValidated
                || (episode.stage == EpisodeStage::ScriptValidated && storyboard_complete(episode))
        }
        Until::Video => episode.stage >= EpisodeStage::Assembly,
    }
}

/// Every shot has a current voice (when it has a line) and a current key image, unless a clip of
/// the user's own stands in for the video of the shot: the rule that lets the storyboard be
/// validated.
fn storyboard_complete(episode: &Episode) -> bool {
    !episode.shots().is_empty()
        && episode.shots().iter().all(|shot| {
            let current = |kind| shot.active_take(kind).is_some() && !shot.stale.get(kind);
            let own_clip = !shot.stale.get(TakeKind::Video)
                && shot
                    .active_take(TakeKind::Video)
                    .is_some_and(|take| take.origin == TakeOrigin::Imported);
            (shot.line.is_none() || current(TakeKind::Voice))
                && (own_clip || current(TakeKind::Keyframe))
        })
}

/// The error of a job that failed, or whose outcome is unknown. The message of the job is masked.
fn job_error(job: &JobRecord) -> AppError {
    let shown = JobDto::from(job);
    let kind = shown.error_kind.unwrap_or_else(|| "unknown".to_owned());
    let reason = shown
        .error_message
        .unwrap_or_else(|| "no reason was recorded".to_owned());
    let outcome = if job.state == JobState::NeedsAttention {
        "has an unknown outcome and may have been billed (decide in the application)"
    } else {
        "failed"
    };
    AppError::new(
        AppErrorKind::Provider,
        format!(
            "the {} generation with {}/{} {outcome} ({kind}): {reason}",
            job.capability, job.provider, job.model
        ),
        "errors.job.failed",
    )
    .with_param("jobId", job.id.to_string())
    .with_param("capability", job.capability.as_str())
    .with_param("provider", job.provider.as_str())
    .with_param("model", job.model.clone())
    .with_param("errorKind", kind)
}
