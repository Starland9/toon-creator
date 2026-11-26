//! The storyboard step and the choices around it (US4): generating the voices and the key images
//! of the shots, regenerating one element, choosing between takes, importing one's own image or
//! clip, validating the storyboard (the second pause), and raising the spending cap; then the
//! video step (US5): [`video_generate`] launches (or resumes) the clips and the lip-syncs.
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic is
//! tested without a window (`cargo test -p toon-creator-app`).
//!
//! **Money (constitution III).** Nothing here decides what may be spent: the engine estimates,
//! checks the cap of the episode, refuses with `BudgetExceeded` (announcing `budget://blocked`)
//! and serves an identical request from the cache. The screen shows [`storyboard_estimate`] and
//! the estimate of [`element_regenerate`] **before** anything is billed, and
//! [`storyboard_validate`] refuses a confirmation below the video estimate.
//!
//! **What differs from the table of the contract.**
//!
//! * [`storyboard_validate`] returns the episode **and** `nextStep`, the error of the step the
//!   validation launches (the video step), `null` when it started: the validation stands either
//!   way, like [`script_validate`](super::episode::script_validate);
//! * [`video_generate`] rejects like [`storyboard_generate`] when a job is refused (the cap, a key
//!   that is missing...): the `launched` parameter of the error names the jobs that were queued
//!   before the refusal, and the UI calls it again to resume;
//! * [`element_regenerate`] returns `jobId` as `null` when the request was a cache hit, with the
//!   take it created in `cacheHitTake` (free, already in the shot);
//! * [`storyboard_estimate`], [`element_estimate`] and [`episode_folder`] are added: the first is
//!   what the confirmation of the second pause shows (the cost of the video and the lip-sync that
//!   are left), the second is what the regeneration dialog shows **before** it launches one
//!   (constitution III: no paid generation without its estimate first), the third is the folder
//!   the take files (relative to the episode) are under, to build their URLs.
//!
//! **Files.** An import takes the **absolute path** the native file dialog gave to the UI; the
//! engine copies the file into the shot.

use std::path::Path;

use tauri::State;
use tc_catalog::{EstimateInput, ModelSpec, estimate};
use tc_domain::{
    Capability, Episode, EpisodeId, JobId, ModelRef, Series, SeriesId, Shot, ShotId, TakeId,
    TakeKind, UsdMicros,
};
use tc_engine::prompts::build_keyframe_request_with_override;
use tc_engine::{AppError, AppErrorKind, Engine};
use tc_providers::params::effective_duration_s;
use tc_store::workspace::{EPISODES_DIR, SERIES_DIR};
use tc_store::{EpisodeRepo, SeriesRepo};

use crate::dto::{RegenerateOutcomeDto, StoryboardValidationDto};
use crate::error::CommandError;
use crate::state::Shell;

// ------------------------------------------------------------------------------------ commands

/// Queues the voice of every line and the key image of every shot that has none (idempotent: what
/// is current, or already in the queue, is left alone, so it also starts again what the cap or a
/// missing key had stopped). Returns the jobs it queued.
#[tauri::command]
#[specta::specta]
pub async fn storyboard_generate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Vec<JobId>, CommandError> {
    let engine = shell.engine()?;
    Ok(generate_storyboard(&engine, series_id, episode_id).await?)
}

/// Launches the video step (US5): a clip for every shot that has none, then, as each clip
/// arrives, the lip-sync of the shots whose line is spoken on screen. Idempotent: what is current,
/// or already in the queue, is left alone, so it is also how the user **resumes** after raising
/// the cap, topping up an account or connecting a service. Returns the jobs it queued; when the
/// cap (or anything else) refuses a job it rejects, and the `launched` parameter of the error
/// names the jobs that were queued before the refusal (they run).
#[tauri::command]
#[specta::specta]
pub async fn video_generate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Vec<JobId>, CommandError> {
    let engine = shell.engine()?;
    Ok(generate_video(&engine, series_id, episode_id).await?)
}

/// What the video and the lip-sync of the shots that are left will cost: the amount the user
/// confirms to validate the storyboard. Free; recomputed at every call.
#[tauri::command]
#[specta::specta]
pub async fn storyboard_estimate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<UsdMicros, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_storyboard(&engine, series_id, episode_id).await?)
}

/// What making a new voice, key image, clip or lip-sync of a shot would cost: the number the
/// regeneration dialog shows before the user confirms. Free, and the same figure
/// `element_regenerate` then returns.
/// `prompt_override` is the text to say (it changes the price of a voice); `model_override` the
/// model to use instead of the default one.
#[tauri::command]
#[specta::specta]
pub async fn element_estimate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    prompt_override: Option<String>,
    model_override: Option<ModelRef>,
) -> Result<UsdMicros, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_element(
        &engine,
        series_id,
        episode_id,
        shot_id,
        kind,
        prompt_override,
        model_override,
    )
    .await?)
}

/// Validates the storyboard (the second pause): every shot needs its voice and its key image, and
/// `confirm_cost_usd_micros` must cover the estimate of the video step. The video step then
/// starts by itself; `nextStep` tells why it could not.
#[tauri::command]
#[specta::specta]
pub async fn storyboard_validate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    confirm_cost_usd_micros: UsdMicros,
) -> Result<StoryboardValidationDto, CommandError> {
    let engine = shell.engine()?;
    Ok(validate_storyboard(&engine, series_id, episode_id, confirm_cost_usd_micros).await?)
}

/// Makes a new take of one element of one shot (a voice, a key image, a clip, a lip-sync): the
/// previous takes stay. `prompt_override` replaces the prompt (or the spoken text, for a voice),
/// `model_override` picks another model. Only that element is billed; the estimate is returned.
#[tauri::command]
#[specta::specta]
pub async fn element_regenerate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    prompt_override: Option<String>,
    model_override: Option<ModelRef>,
) -> Result<RegenerateOutcomeDto, CommandError> {
    let engine = shell.engine()?;
    Ok(regenerate_element(
        &engine,
        series_id,
        episode_id,
        shot_id,
        kind,
        prompt_override,
        model_override,
    )
    .await?)
}

/// Makes `take_id` the take in use for `kind` in the shot.
#[tauri::command]
#[specta::specta]
pub async fn take_select(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    take_id: TakeId,
) -> Result<Episode, CommandError> {
    let engine = shell.engine()?;
    Ok(select_take(&engine, series_id, episode_id, shot_id, kind, take_id).await?)
}

/// Copies the user's own key image or clip into the shot: free, and at once the take in use. A
/// clip replaces the video step of the shot. `path` is absolute.
#[tauri::command]
#[specta::specta]
pub async fn take_import(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    path: String,
) -> Result<Episode, CommandError> {
    let engine = shell.engine()?;
    Ok(import_take(&engine, series_id, episode_id, shot_id, kind, &path).await?)
}

/// Raises (or changes) the spending cap of the episode: the explicit action that unblocks a
/// generation the cap refused.
#[tauri::command]
#[specta::specta]
pub async fn budget_raise(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    new_cap: UsdMicros,
) -> Result<Episode, CommandError> {
    let engine = shell.engine()?;
    Ok(raise_episode_budget(&engine, series_id, episode_id, new_cap).await?)
}

/// The folder of an episode, relative to the workspace (`series/<slug>-<id8>/episodes/<slug>-<id8>`).
/// The files of the takes (`takes/<shotId>/...`) are relative to it: put it in front of one to get
/// the path the media server serves.
#[tauri::command]
#[specta::specta]
pub async fn episode_folder(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<String, CommandError> {
    let engine = shell.engine()?;
    Ok(get_episode_folder(&engine, series_id, episode_id).await?)
}

// ---------------------------------------------------------------------------------- the logic

/// The logic of [`storyboard_generate`].
///
/// # Errors
///
/// See [`Engine::storyboard_generate`]: `StageLocked` before the script is validated,
/// `Validation` (`errors.storyboard.voiceMissing`) when a speaking character has no voice,
/// `ProviderNotConnected`, `BudgetExceeded`.
pub async fn generate_storyboard(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Vec<JobId>, AppError> {
    engine.storyboard_generate(series_id, episode_id).await
}

/// The logic of [`video_generate`].
///
/// # Errors
///
/// See [`Engine::video_generate`]: `StageLocked` before the storyboard is validated,
/// `BudgetExceeded` when the cap refuses a job (`budget://blocked` was emitted, and the error's
/// `launched` parameter lists the jobs queued before the refusal), `ProviderNotConnected`,
/// `Validation` (`errors.video.inputMissing`), `Io`.
pub async fn generate_video(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Vec<JobId>, AppError> {
    engine.video_generate(series_id, episode_id).await
}

/// The logic of [`storyboard_estimate`].
///
/// # Errors
///
/// See [`Engine::storyboard_estimate`].
pub async fn estimate_storyboard(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<UsdMicros, AppError> {
    engine.storyboard_estimate(series_id, episode_id).await
}

/// The logic of [`storyboard_validate`].
///
/// # Errors
///
/// See [`Engine::storyboard_validate`]. A video step that cannot start is not an error: it is in
/// [`StoryboardValidationDto::next_step`].
pub async fn validate_storyboard(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    confirm_cost: UsdMicros,
) -> Result<StoryboardValidationDto, AppError> {
    engine
        .storyboard_validate(series_id, episode_id, confirm_cost)
        .await
        .map(Into::into)
}

/// The logic of [`element_estimate`]: the price list of the catalog (`tc-catalog`'s estimator,
/// the engine's own) applied to the request `element_regenerate` would queue: the characters of
/// the text for a voice, one image with the references the key image request carries, the
/// seconds the video model bills for a clip, and for a lip-sync the seconds of the clip it
/// processes (the one the video model makes of the shot), as the video step estimates them.
///
/// # Errors
///
/// `Validation`: `errors.regenerate.kindNotSupported` (music and sound effects are not elements
/// of a shot), `errors.regenerate.noLine`, `errors.regenerate.noOnScreenLine` and
/// `errors.regenerate.noInstruction` (a lip-sync), `errors.modelUnknown`,
/// `errors.capabilityMismatch`, `errors.voiceModelMismatch`, `errors.noVoiceModel`,
/// `errors.noModel`, `errors.storyboard.voiceMissing`; `NotFound` for the series, the episode or
/// the shot.
pub async fn estimate_element(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    prompt_override: Option<String>,
    model_override: Option<ModelRef>,
) -> Result<UsdMicros, AppError> {
    if !matches!(
        kind,
        TakeKind::Voice | TakeKind::Keyframe | TakeKind::Video | TakeKind::LipSync
    ) {
        return Err(validation(
            format!("{kind:?} is not an element of a shot: it cannot be regenerated here"),
            "errors.regenerate.kindNotSupported",
        )
        .with_param("kind", format!("{kind:?}")));
    }
    let series = engine.load_series(series_id)?;
    let episode = engine.load_episode(series_id, episode_id)?;
    let shot = episode
        .shot(shot_id)
        .ok_or_else(|| AppError::not_found(format!("shot {shot_id}")))?;
    let text_override = prompt_override
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());

    match kind {
        TakeKind::Voice => {
            let (line, voice) = voice_of(&series, shot)?;
            let spec = voice_model(engine, &episode, voice.provider.as_str(), model_override)?;
            let text = text_override.as_deref().unwrap_or(&line.text);
            let chars = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
            Ok(estimate(&spec, &EstimateInput::for_chars(chars)))
        }
        TakeKind::Video => {
            let spec = element_model(engine, &episode, Capability::Video, model_override)?;
            Ok(estimate(&spec, &clip_input(&spec, shot)))
        }
        TakeKind::LipSync => {
            let spec = element_model(engine, &episode, Capability::LipSync, model_override)?;
            if text_override.is_some() {
                return Err(validation(
                    "a lip-sync is made from the clip and the voice: it has no instruction",
                    "errors.regenerate.noInstruction",
                ));
            }
            if !shot.needs_lipsync() {
                return Err(validation(
                    format!("shot {shot_id} has no line spoken on screen: nothing to lip-sync"),
                    "errors.regenerate.noOnScreenLine",
                )
                .with_param("shotId", shot_id.to_string()));
            }
            // The lip-sync processes the clip as the video model makes it (rounded up to its
            // step), whatever the length of the shot.
            let clip_s = element_model(engine, &episode, Capability::Video, None)
                .map_or(f64::from(shot.planned_duration_s), |video| {
                    effective_duration_s(&video, f64::from(shot.planned_duration_s))
                });
            Ok(estimate(
                &spec,
                &EstimateInput::for_seconds(effective_duration_s(&spec, clip_s)),
            ))
        }
        _ => {
            let spec = element_model(engine, &episode, Capability::Image, model_override)?;
            let dir = SeriesRepo::new(engine.workspace()).find(series_id)?.dir;
            let request = build_keyframe_request_with_override(
                &series,
                &episode,
                shot,
                &spec,
                text_override.as_deref(),
                |asset| dir.join(asset.as_path()),
            )
            .map_err(|error| {
                validation(error.to_string(), "errors.referenceImageUnreadable")
                    .with_param("reason", error.to_string())
            })?;
            let references = u32::try_from(request.references.len()).unwrap_or(u32::MAX);
            Ok(estimate(&spec, &EstimateInput::for_images(1, references)))
        }
    }
}

fn validation(message: impl AsRef<str>, key: &str) -> AppError {
    AppError::new(AppErrorKind::Validation, message, key)
}

/// What a clip of `shot` is billed with `spec`: the length of the shot as the model takes it
/// (clamped and rounded up to its step), the same as the video step counts.
fn clip_input(spec: &ModelSpec, shot: &Shot) -> EstimateInput {
    EstimateInput::for_seconds(effective_duration_s(
        spec,
        f64::from(shot.planned_duration_s),
    ))
}

/// The line of the shot and the voice its speaker has.
fn voice_of<'a>(
    series: &'a Series,
    shot: &'a Shot,
) -> Result<(&'a tc_domain::Line, &'a tc_domain::VoiceAssignment), AppError> {
    let line = shot.line.as_ref().ok_or_else(|| {
        validation(
            format!("shot {} has no line: there is no voice to make", shot.id),
            "errors.regenerate.noLine",
        )
        .with_param("shotId", shot.id.to_string())
    })?;
    let character = series.character(line.speaker);
    let voice = character
        .and_then(|character| character.voice.as_ref())
        .ok_or_else(|| {
            let name = character.map_or_else(|| line.speaker.to_string(), |c| c.name.clone());
            validation(
                format!("no voice is chosen for: {name}"),
                "errors.storyboard.voiceMissing",
            )
            .with_param("characters", vec![name])
        })?;
    Ok((line, voice))
}

/// The model asked for (in the catalog, and of the right step), else the one of the episode, else
/// the default one.
fn element_model(
    engine: &Engine,
    episode: &Episode,
    capability: Capability,
    requested: Option<ModelRef>,
) -> Result<ModelSpec, AppError> {
    let catalog = engine.catalog();
    if let Some(requested) = requested {
        let spec = catalog.get(&requested).ok_or_else(|| {
            validation(
                format!(
                    "model {}/{} is not in the catalog",
                    requested.provider, requested.model
                ),
                "errors.modelUnknown",
            )
            .with_param("provider", requested.provider.as_str())
            .with_param("model", requested.model.clone())
        })?;
        if spec.capability != capability {
            return Err(validation(
                format!(
                    "{} is a {} model, a {capability} model is needed",
                    spec.key(),
                    spec.capability
                ),
                "errors.capabilityMismatch",
            )
            .with_param("model", spec.key())
            .with_param("capability", capability.as_str()));
        }
        return Ok(spec.clone());
    }
    episode
        .stage_models
        .get(&capability)
        .and_then(|chosen| catalog.get(chosen))
        .or_else(|| {
            engine
                .default_model(capability)
                .and_then(|model| catalog.get(&model))
        })
        .cloned()
        .ok_or_else(|| {
            validation("the catalog has no model for this step", "errors.noModel")
                .with_param("capability", capability.as_str())
        })
}

/// The voice model for a voice of `provider`: always one of that service (the engine refuses a
/// model of another service for a voice, and falls back to one of the service for the default).
fn voice_model(
    engine: &Engine,
    episode: &Episode,
    provider: &str,
    requested: Option<ModelRef>,
) -> Result<ModelSpec, AppError> {
    if requested.is_some() {
        let spec = element_model(engine, episode, Capability::Voice, requested)?;
        return if spec.provider.as_str() == provider {
            Ok(spec)
        } else {
            Err(validation(
                format!("{} cannot speak with a voice of {provider}", spec.key()),
                "errors.voiceModelMismatch",
            )
            .with_param("model", spec.key())
            .with_param("provider", provider))
        };
    }
    element_model(engine, episode, Capability::Voice, None)
        .ok()
        .filter(|spec| spec.provider.as_str() == provider)
        .or_else(|| {
            engine
                .catalog()
                .for_capability(Capability::Voice)
                .find(|spec| spec.provider.as_str() == provider && !spec.deprecated)
                .cloned()
        })
        .ok_or_else(|| {
            validation(
                format!("the catalog has no voice model for {provider}"),
                "errors.noVoiceModel",
            )
            .with_param("provider", provider)
        })
}

/// The logic of [`element_regenerate`].
///
/// # Errors
///
/// See [`Engine::element_regenerate`].
pub async fn regenerate_element(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    prompt_override: Option<String>,
    model_override: Option<ModelRef>,
) -> Result<RegenerateOutcomeDto, AppError> {
    engine
        .element_regenerate(
            series_id,
            episode_id,
            shot_id,
            kind,
            prompt_override,
            model_override,
        )
        .await
        .map(Into::into)
}

/// The logic of [`take_select`].
///
/// # Errors
///
/// See [`Engine::take_select`].
pub async fn select_take(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    take_id: TakeId,
) -> Result<Episode, AppError> {
    engine
        .take_select(series_id, episode_id, shot_id, kind, take_id)
        .await
}

/// The logic of [`take_import`].
///
/// # Errors
///
/// See [`Engine::take_import`].
pub async fn import_take(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    shot_id: ShotId,
    kind: TakeKind,
    path: &str,
) -> Result<Episode, AppError> {
    engine
        .take_import(series_id, episode_id, shot_id, kind, Path::new(path))
        .await
}

/// The logic of [`budget_raise`].
///
/// # Errors
///
/// See [`Engine::raise_budget`].
pub async fn raise_episode_budget(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    new_cap: UsdMicros,
) -> Result<Episode, AppError> {
    engine.raise_budget(series_id, episode_id, new_cap).await
}

/// The logic of [`episode_folder`].
///
/// # Errors
///
/// `NotFound` when there is no such series or episode in it.
pub async fn get_episode_folder(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<String, AppError> {
    let series = SeriesRepo::new(engine.workspace()).find(series_id)?;
    let episode = EpisodeRepo::new(engine.workspace()).find(&series, episode_id)?;
    Ok(format!(
        "{SERIES_DIR}/{}/{EPISODES_DIR}/{}",
        series.folder, episode.folder
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tc_domain::{
        Capability, EpisodeStage, ShotId, StageAction, TakeKind, TakeOrigin, UsdMicros,
    };
    use tc_engine::{AppErrorKind, EngineEvent};
    use tc_testkit::require_ffmpeg;

    use super::*;
    use crate::commands::episode::estimate_episode;
    use crate::commands::test_bench::{Bench, eventually};

    fn shot_id(episode: &tc_domain::Episode, index: usize) -> ShotId {
        episode.shots()[index].id
    }

    /// A storyboard that was generated through the command, with its voices and key images.
    async fn generated_storyboard(bench: &Bench) -> tc_domain::Episode {
        let episode = bench.store_validated(3);
        bench.say_lines(&episode).await;
        generate_storyboard(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("queued");
        bench.wait_for_storyboard(episode.id).await
    }

    // ------------------------------------------------- US4 scenario 1: voices, then key images

    #[tokio::test]
    async fn generating_the_storyboard_makes_every_voice_and_key_image_once() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_validated(3);
        bench.say_lines(&episode).await;

        let jobs = generate_storyboard(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("queued");

        assert!(!jobs.is_empty());
        let done = bench.wait_for_storyboard(episode.id).await;
        for shot in done.shots() {
            assert!(shot.active_take(TakeKind::Keyframe).is_some());
            assert_eq!(
                shot.active_take(TakeKind::Voice).is_some(),
                shot.line.is_some()
            );
        }
        assert_eq!(bench.billed(episode.id, Capability::Voice), 2);
        assert_eq!(bench.billed(episode.id, Capability::Image), 3);

        // Starting it again only completes what is missing: here nothing.
        let again = generate_storyboard(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("nothing left to make");
        assert_eq!(again, []);
        bench.stop().await;
    }

    #[tokio::test]
    async fn the_storyboard_is_refused_before_the_script_is_validated() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let draft = tc_testkit::builders::TestEpisode::script_draft(&bench.series, 2).episode;
        tc_store::EpisodeRepo::new(bench.engine.workspace())
            .create(
                &tc_store::SeriesRepo::new(bench.engine.workspace())
                    .find(bench.series.id)
                    .expect("series"),
                &draft,
            )
            .expect("episode");

        let error = generate_storyboard(&bench.engine, bench.series.id, draft.id)
            .await
            .expect_err("locked");

        assert_eq!(error.kind, AppErrorKind::StageLocked);
        bench.stop().await;
    }

    // ------------------------------------------------------- US4 scenario 5: the second pause

    #[tokio::test]
    async fn the_storyboard_estimate_is_what_the_video_and_the_lip_sync_will_cost() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_storyboard(3);

        let estimate = estimate_storyboard(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("estimate");

        let whole = estimate_episode(&bench.engine, bench.series.id, episode.id)
            .await
            .expect("episode estimate");
        assert_eq!(
            estimate,
            whole.by_capability[&Capability::Video]
                .saturating_add(whole.by_capability[&Capability::LipSync])
        );
        assert!(estimate > UsdMicros::ZERO);
        bench.stop().await;
    }

    #[tokio::test]
    async fn validating_needs_the_video_cost_confirmed_then_launches_the_video() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        bench.mount_video().await;
        let episode = bench.store_storyboard(3);
        let (series, id) = (bench.series.id, episode.id);
        let estimate = estimate_storyboard(&bench.engine, series, id)
            .await
            .expect("estimate");

        let refused = validate_storyboard(&bench.engine, series, id, UsdMicros::ZERO)
            .await
            .expect_err("the cost was not confirmed");

        assert_eq!(refused.kind, AppErrorKind::Validation);
        assert_eq!(refused.i18n_key, "errors.storyboard.costNotConfirmed");
        assert_eq!(refused.params["estimate"], json!(estimate.micros()));
        assert_eq!(bench.load(id).stage, EpisodeStage::ScriptValidated);
        assert_eq!(bench.jobs_of(id), [], "nothing was launched");

        let validation = validate_storyboard(&bench.engine, series, id, estimate)
            .await
            .expect("validated");

        assert_eq!(validation.episode.stage, EpisodeStage::StoryboardValidated);
        assert_eq!(
            validation.next_step, None,
            "the shell registers the video step"
        );
        eventually("the clips", || {
            bench
                .jobs_of(id)
                .iter()
                .any(|job| job.capability == Capability::Video)
                .then_some(())
        })
        .await;
        eventually("the assembly stage", || {
            (bench.load(id).stage == EpisodeStage::Assembly).then_some(())
        })
        .await;
        bench.stop().await;
    }

    #[tokio::test]
    async fn an_incomplete_storyboard_is_refused_with_what_is_missing() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_storyboard_with(3, |episode| {
            if let Some(shot) = episode.script.as_mut().and_then(|s| s.shots.first_mut()) {
                shot.active.set(TakeKind::Voice, None);
            }
        });

        let error = validate_storyboard(
            &bench.engine,
            bench.series.id,
            episode.id,
            UsdMicros::from_dollars(1_000_000),
        )
        .await
        .expect_err("a voice is missing");

        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(
            error.params["violations"]
                .as_array()
                .expect("violations")
                .iter()
                .any(|v| v["path"] == "script.shots[0].voice" && v["code"] == "voice.missing"),
            "{error:?}"
        );
        assert_eq!(bench.load(episode.id).stage, EpisodeStage::ScriptValidated);
        bench.stop().await;
    }

    // ----------------------------------------- US4 scenarios 2 and 3: regenerate and choose

    #[tokio::test]
    async fn regenerating_one_key_image_bills_only_that_image_and_keeps_the_previous_take() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = generated_storyboard(&bench).await;
        let id = storyboard.id;
        let shot = shot_id(&storyboard, 1);
        let first = storyboard.shots()[1].active.keyframe.expect("a key image");
        let images = bench.billed(id, Capability::Image);
        let voices = bench.billed(id, Capability::Voice);

        let outcome = regenerate_element(
            &bench.engine,
            bench.series.id,
            id,
            shot,
            TakeKind::Keyframe,
            Some("Bleu, l'air furieux".to_owned()),
            None,
        )
        .await
        .expect("queued");

        assert!(outcome.job_id.is_some());
        assert!(outcome.estimate > UsdMicros::ZERO, "the cost is told first");
        assert_eq!(outcome.cache_hit_take, None);
        bench.wait_for_idle(id).await;
        let after = bench.load(id);
        let regenerated = &after.shots()[1];
        assert_eq!(regenerated.takes.keyframe.len(), 2, "the old take is kept");
        assert_eq!(regenerated.active.keyframe, Some(first), "and stays in use");
        assert_eq!(bench.billed(id, Capability::Image), images + 1);
        assert_eq!(bench.billed(id, Capability::Voice), voices, "SC-007");

        // The user picks the new take.
        let second = regenerated
            .takes
            .keyframe
            .iter()
            .find(|take| take.id != first)
            .expect("the new take")
            .id;
        let selected = select_take(
            &bench.engine,
            bench.series.id,
            id,
            shot,
            TakeKind::Keyframe,
            second,
        )
        .await
        .expect("selected");
        assert_eq!(
            selected.shot(shot).expect("shot").active.keyframe,
            Some(second)
        );
        assert_eq!(bench.load(id), selected, "saved");
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_voice_that_was_already_paid_for_is_served_by_the_cache_for_free() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = generated_storyboard(&bench).await;
        let id = storyboard.id;
        let voices = bench.billed(id, Capability::Voice);

        let outcome = regenerate_element(
            &bench.engine,
            bench.series.id,
            id,
            shot_id(&storyboard, 0),
            TakeKind::Voice,
            None,
            None,
        )
        .await
        .expect("served");

        assert_eq!(outcome.job_id, None);
        let take = outcome.cache_hit_take.expect("the cache made the take");
        assert!(matches!(take.origin, TakeOrigin::CacheHit { .. }));
        assert_eq!(bench.billed(id, Capability::Voice), voices);
        assert_eq!(bench.load(id).shots()[0].takes.voice.len(), 2);
        bench.stop().await;
    }

    #[tokio::test]
    async fn only_a_voice_a_key_image_a_clip_or_a_lip_sync_can_be_regenerated_or_selected() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = bench.store_storyboard(2);
        let (series, id, shot) = (bench.series.id, storyboard.id, shot_id(&storyboard, 0));

        let regenerate =
            regenerate_element(&bench.engine, series, id, shot, TakeKind::Music, None, None)
                .await
                .expect_err("not a shot element");
        let select = select_take(
            &bench.engine,
            series,
            id,
            shot,
            TakeKind::Sfx,
            tc_domain::TakeId::new(),
        )
        .await
        .expect_err("not a shot element");

        assert_eq!(regenerate.i18n_key, "errors.regenerate.kindNotSupported");
        assert_eq!(select.i18n_key, "errors.takeSelect.kindNotSupported");
        bench.stop().await;
    }

    // ---------------------------------------------- the estimate shown before a regeneration

    #[tokio::test]
    async fn the_estimate_shown_first_is_what_regenerating_the_element_then_costs() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = generated_storyboard(&bench).await;
        let (series, id) = (bench.series.id, storyboard.id);
        let speaking = shot_id(&storyboard, 0);
        let other_text =
            Some("Un tout autre texte, bien plus long que la réplique d'origine.".to_owned());

        let voice = estimate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Voice,
            other_text.clone(),
            None,
        )
        .await
        .expect("voice estimate");
        let image = estimate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .expect("image estimate");

        assert!(voice > UsdMicros::ZERO && image > UsdMicros::ZERO);
        let voice_run = regenerate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Voice,
            other_text,
            None,
        )
        .await
        .expect("voice");
        let image_run = regenerate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .expect("image");
        assert_eq!(voice, voice_run.estimate);
        assert_eq!(image, image_run.estimate);
        bench.stop().await;
    }

    #[tokio::test]
    async fn an_element_that_cannot_be_estimated_says_why() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = bench.store_storyboard(3);
        let (series, id) = (bench.series.id, storyboard.id);
        let speaking = shot_id(&storyboard, 0);
        let silent = shot_id(&storyboard, 2);
        let image_model = bench
            .engine
            .catalog()
            .default_for(Capability::Image)
            .expect("an image model")
            .model_ref();
        let estimate = |shot, kind, model| {
            estimate_element(&bench.engine, series, id, shot, kind, None, model)
        };

        let music = estimate(speaking, TakeKind::Music, None)
            .await
            .expect_err("music");
        let no_line = estimate(silent, TakeKind::Voice, None)
            .await
            .expect_err("no line");
        let wrong = estimate(speaking, TakeKind::Voice, Some(image_model))
            .await
            .expect_err("an image model cannot speak");
        let unknown = estimate(
            speaking,
            TakeKind::Keyframe,
            Some(ModelRef {
                provider: tc_domain::ProviderId::new("fal").expect("provider"),
                model: "no-such-model".to_owned(),
            }),
        )
        .await
        .expect_err("unknown model");
        let nowhere = estimate_element(
            &bench.engine,
            series,
            id,
            ShotId::new(),
            TakeKind::Keyframe,
            None,
            None,
        )
        .await
        .expect_err("unknown shot");

        assert_eq!(music.i18n_key, "errors.regenerate.kindNotSupported");
        assert_eq!(no_line.i18n_key, "errors.regenerate.noLine");
        assert_eq!(wrong.i18n_key, "errors.capabilityMismatch");
        assert_eq!(unknown.i18n_key, "errors.modelUnknown");
        assert_eq!(nowhere.kind, AppErrorKind::NotFound);
        bench.stop().await;
    }

    // ------------------------------------------------ US4 scenario 4: the user's own media

    #[tokio::test]
    async fn importing_a_key_image_or_a_clip_is_free_and_becomes_the_take_in_use() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = bench.store_storyboard(3);
        let (series, id) = (bench.series.id, storyboard.id);
        let shot = shot_id(&storyboard, 1);
        let picture = bench.png("mine");
        let clip = bench.clip("my-clip");

        let with_image = import_take(
            &bench.engine,
            series,
            id,
            shot,
            TakeKind::Keyframe,
            &picture.to_string_lossy(),
        )
        .await
        .expect("imported");
        let with_clip = import_take(
            &bench.engine,
            series,
            id,
            shot,
            TakeKind::Video,
            &clip.to_string_lossy(),
        )
        .await
        .expect("imported");

        let image = with_image
            .shot(shot)
            .and_then(|s| s.active_take(TakeKind::Keyframe))
            .expect("active key image");
        assert_eq!(image.origin, TakeOrigin::Imported);
        assert_eq!(image.cost.estimated, UsdMicros::ZERO);
        let video = with_clip
            .shot(shot)
            .and_then(|s| s.active_take(TakeKind::Video))
            .expect("active clip");
        assert_eq!(video.origin, TakeOrigin::Imported);
        assert_eq!(bench.jobs_of(id), [], "no job, no money");
        assert_eq!(bench.billed(id, Capability::Image), 0);
        // The key image of the shot before the import is still there to go back to.
        let reread = bench.load(id);
        assert_eq!(reread.shots()[1].takes.keyframe.len(), 2);
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_voice_cannot_be_imported_and_a_file_that_is_not_a_picture_is_refused() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = bench.store_storyboard(2);
        let (series, id, shot) = (bench.series.id, storyboard.id, shot_id(&storyboard, 0));
        let sound = tc_testkit::media::make_audio(
            bench.media_dir(),
            "mine",
            1.0,
            tc_testkit::media::AudioFormat::Mp3,
        );
        let not_a_picture = bench.media_dir().join("notes.png");
        std::fs::write(&not_a_picture, "not a picture").expect("file");

        let voice = import_take(
            &bench.engine,
            series,
            id,
            shot,
            TakeKind::Voice,
            &sound.to_string_lossy(),
        )
        .await
        .expect_err("a voice is not imported");
        let unreadable = import_take(
            &bench.engine,
            series,
            id,
            shot,
            TakeKind::Keyframe,
            &not_a_picture.to_string_lossy(),
        )
        .await
        .expect_err("not a picture");

        assert_eq!(voice.i18n_key, "errors.takeImport.kindNotSupported");
        assert_eq!(unreadable.kind, AppErrorKind::Validation, "{unreadable:?}");
        assert_eq!(bench.load(id).shots()[0].takes.keyframe.len(), 1);
        bench.stop().await;
    }

    // --------------------------------------------------------------------- the spending cap

    #[tokio::test]
    async fn a_generation_over_the_cap_is_refused_and_announced_until_the_cap_is_raised() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_validated_with(3, |episode| {
            episode.budget_cap = UsdMicros::new(1);
        });
        bench.say_lines(&episode).await;
        let (series, id) = (bench.series.id, episode.id);

        let refused = generate_storyboard(&bench.engine, series, id)
            .await
            .expect_err("over the cap");

        assert_eq!(refused.kind, AppErrorKind::BudgetExceeded);
        assert!(
            bench
                .sink
                .events()
                .iter()
                .any(|event| matches!(event, EngineEvent::BudgetBlocked { episode_id, .. } if *episode_id == id)),
            "the UI is told (budget://blocked)"
        );
        assert_eq!(bench.jobs_of(id), []);

        let negative = raise_episode_budget(&bench.engine, series, id, UsdMicros::new(-1))
            .await
            .expect_err("a cap is not negative");
        assert_eq!(negative.kind, AppErrorKind::Validation);

        let raised = raise_episode_budget(&bench.engine, series, id, UsdMicros::from_dollars(25))
            .await
            .expect("raised");
        assert_eq!(raised.budget_cap, UsdMicros::from_dollars(25));
        assert_eq!(bench.load(id).budget_cap, UsdMicros::from_dollars(25));
        generate_storyboard(&bench.engine, series, id)
            .await
            .expect("queued now");
        bench.wait_for_storyboard(id).await;
        bench.stop().await;
    }

    // ------------------------------------------------------------- US5: the video step

    /// A storyboard that was validated (the second pause is passed), without the hook that
    /// launches the video: the test launches it through the command.
    fn validated_storyboard(bench: &Bench, n_shots: usize, cap: Option<UsdMicros>) -> Episode {
        bench.store_storyboard_with(n_shots, |episode| {
            episode
                .apply(StageAction::ValidateStoryboard)
                .expect("storyboard validated");
            if let Some(cap) = cap {
                episode.budget_cap = cap;
            }
        })
    }

    fn jobs_of_capability(bench: &Bench, id: EpisodeId, capability: Capability) -> usize {
        bench
            .jobs_of(id)
            .iter()
            .filter(|job| job.capability == capability)
            .count()
    }

    #[tokio::test]
    async fn generating_the_video_queues_a_clip_per_shot_then_the_lip_syncs_of_those_who_speak() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        bench.mount_video().await;
        let episode = validated_storyboard(&bench, 3, None);
        let (series, id) = (bench.series.id, episode.id);
        let speaking = episode.shots().iter().filter(|s| s.needs_lipsync()).count();
        assert!(speaking > 0 && speaking < 3, "the bench has a silent shot");

        let jobs = generate_video(&bench.engine, series, id)
            .await
            .expect("queued");

        assert_eq!(jobs.len(), 3, "a clip per shot");
        let stored: Vec<String> = bench.jobs_of(id).iter().map(|j| j.id.to_string()).collect();
        for job in &jobs {
            assert!(stored.contains(&job.to_string()), "{job} is in the queue");
        }
        eventually("the assembly stage", || {
            (bench.load(id).stage == EpisodeStage::Assembly).then_some(())
        })
        .await;
        bench.wait_for_idle(id).await;
        assert_eq!(bench.billed(id, Capability::Video), 3);
        assert_eq!(bench.billed(id, Capability::LipSync), speaking);
        for shot in bench.load(id).shots() {
            assert!(shot.active_take(TakeKind::Video).is_some());
            assert_eq!(
                shot.active_take(TakeKind::LipSync).is_some(),
                shot.needs_lipsync()
            );
        }

        // Again: everything is there, nothing is queued, nothing is billed.
        let again = generate_video(&bench.engine, series, id)
            .await
            .expect("nothing left to make");
        assert_eq!(again, []);
        assert_eq!(bench.billed(id, Capability::Video), 3);
        bench.stop().await;
    }

    #[tokio::test]
    async fn the_video_is_refused_before_the_storyboard_is_validated() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let episode = bench.store_storyboard(2);

        let error = generate_video(&bench.engine, bench.series.id, episode.id)
            .await
            .expect_err("the storyboard is not validated");

        assert_eq!(error.kind, AppErrorKind::StageLocked);
        assert_eq!(bench.jobs_of(episode.id), [], "nothing was queued");
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_cap_reached_in_the_middle_names_the_clips_that_were_launched_and_goes_on_once_raised()
     {
        require_ffmpeg!();
        // No runner: what is queued stays queued and holds its reservation.
        let bench = Bench::without_runner().await;
        let episode = validated_storyboard(&bench, 3, None);
        let (series, id) = (bench.series.id, episode.id);
        let first = estimate_element(
            &bench.engine,
            series,
            id,
            shot_id(&episode, 0),
            TakeKind::Video,
            None,
            None,
        )
        .await
        .expect("the price of a clip");
        // The cap lets one clip through, and not the next.
        raise_episode_budget(
            &bench.engine,
            series,
            id,
            first.saturating_add(UsdMicros::new(1)),
        )
        .await
        .expect("cap");

        let refused = generate_video(&bench.engine, series, id)
            .await
            .expect_err("the second clip does not fit");

        assert_eq!(refused.kind, AppErrorKind::BudgetExceeded);
        let launched = refused.params["launched"].as_array().expect("launched");
        assert_eq!(launched.len(), 1, "{refused:?}");
        let queued = bench.jobs_of(id);
        assert_eq!(queued.len(), 1, "nothing after the refusal is created");
        assert_eq!(launched[0], json!(queued[0].id.to_string()));
        assert!(
            bench
                .sink
                .events()
                .iter()
                .any(|event| matches!(event, EngineEvent::BudgetBlocked { episode_id, .. } if *episode_id == id)),
            "the UI is told (budget://blocked)"
        );

        // The user raises the cap: the same command goes on with what is missing.
        raise_episode_budget(&bench.engine, series, id, UsdMicros::from_dollars(25))
            .await
            .expect("raised");
        let rest = generate_video(&bench.engine, series, id)
            .await
            .expect("the rest is queued");
        assert_eq!(rest.len(), 2, "the clip already queued is not asked twice");
        assert_eq!(jobs_of_capability(&bench, id, Capability::Video), 3);
        bench.stop().await;
    }

    #[tokio::test]
    async fn the_estimate_of_a_clip_or_a_lip_sync_is_what_it_then_costs() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = validated_storyboard(&bench, 3, None);
        let (series, id) = (bench.series.id, episode.id);
        let speaking = shot_id(&episode, 0);
        // The lip-sync starts from a clip: the user's own is one, and as the video step is open
        // the import queues the lip-sync of the shot (the job whose price is compared below).
        let clip = bench.clip("mine");
        import_take(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Video,
            &clip.to_string_lossy(),
        )
        .await
        .expect("clip");
        let queued = bench.jobs_of(id);
        let queued_lipsync = queued
            .iter()
            .find(|job| job.capability == Capability::LipSync)
            .expect("the import queued the lip-sync");
        let motion = Some("La caméra tourne lentement autour de lui.".to_owned());

        let video = estimate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Video,
            motion.clone(),
            None,
        )
        .await
        .expect("clip estimate");
        let lipsync = estimate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::LipSync,
            None,
            None,
        )
        .await
        .expect("lip-sync estimate");

        assert!(video > UsdMicros::ZERO);
        assert_eq!(lipsync, queued_lipsync.estimated, "the same price list");
        let video_run = regenerate_element(
            &bench.engine,
            series,
            id,
            speaking,
            TakeKind::Video,
            motion,
            None,
        )
        .await
        .expect("clip");
        assert_eq!(video, video_run.estimate);
        assert!(video_run.job_id.is_some(), "a new clip is a paid request");
        bench.stop().await;
    }

    #[tokio::test]
    async fn a_lip_sync_that_makes_no_sense_is_refused_before_anything_is_billed() {
        require_ffmpeg!();
        let bench = Bench::without_runner().await;
        let episode = validated_storyboard(&bench, 3, None);
        let (series, id) = (bench.series.id, episode.id);
        let (speaking, silent) = (shot_id(&episode, 0), shot_id(&episode, 2));
        let image_model = bench
            .engine
            .catalog()
            .default_for(Capability::Image)
            .expect("an image model")
            .model_ref();
        let estimate = |shot, kind, prompt: Option<&str>, model| {
            estimate_element(
                &bench.engine,
                series,
                id,
                shot,
                kind,
                prompt.map(str::to_owned),
                model,
            )
        };

        let nothing_to_sync = estimate(silent, TakeKind::LipSync, None, None)
            .await
            .expect_err("a silent shot has no lip-sync");
        let instruction = estimate(speaking, TakeKind::LipSync, Some("Plus vite"), None)
            .await
            .expect_err("a lip-sync has no instruction");
        let wrong_model = estimate(speaking, TakeKind::Video, None, Some(image_model))
            .await
            .expect_err("an image model does not animate");

        assert_eq!(nothing_to_sync.i18n_key, "errors.regenerate.noOnScreenLine");
        assert_eq!(instruction.i18n_key, "errors.regenerate.noInstruction");
        assert_eq!(wrong_model.i18n_key, "errors.capabilityMismatch");
        bench.stop().await;
    }

    // -------------------------------------------------------------------------- the folder

    #[tokio::test]
    async fn the_folder_of_an_episode_is_where_the_files_of_its_takes_are() {
        require_ffmpeg!();
        let bench = Bench::new().await;
        let storyboard = bench.store_storyboard(2);

        let folder = get_episode_folder(&bench.engine, bench.series.id, storyboard.id)
            .await
            .expect("folder");

        assert!(folder.starts_with("series/"), "{folder}");
        assert!(folder.contains("/episodes/"), "{folder}");
        let take = storyboard.shots()[0]
            .active_take(TakeKind::Keyframe)
            .expect("key image");
        let file = bench
            .engine
            .workspace_root()
            .join(&folder)
            .join(take.file.as_str());
        assert!(file.is_file(), "{}", file.display());
        let unknown =
            get_episode_folder(&bench.engine, bench.series.id, tc_domain::EpisodeId::new())
                .await
                .expect_err("unknown");
        assert_eq!(unknown.kind, AppErrorKind::NotFound);
        bench.stop().await;
    }
}
