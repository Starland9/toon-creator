//! Episode and script commands (US3, contracts/tauri-commands.md « Épisodes et pipeline »):
//! creating an episode, reading and editing its script, estimating what the rest of it will cost,
//! validating the script (the first pause) and reopening it.
//!
//! The commands are one-liners over plain functions that take the [`Engine`], so that the logic is
//! tested without a window (`cargo test -p toon-creator-app`).
//!
//! **What differs from the table of the contract.** The engine answers a little more than the
//! contract's `Episode`, and the screens need it:
//!
//! * [`episode_get`] returns the episode **and** `scriptWarnings` (the lines too long for a shot,
//!   FR-012): they are computed by the engine from the episode on disk (the limit depends on the
//!   video model), so the screen has no other source for them;
//! * [`episode_create`] returns the episode and what became of its script: the episode exists
//!   even when the script could not be queued (service not connected, spending cap...), and the
//!   screen says why next to the button that starts it again;
//! * [`script_validate`] returns the episode and `nextStep`, the error of the step the validation
//!   launches (the storyboard: no voice for a character...), `null` when it started. The
//!   validation stands whatever `nextStep` says.
//!
//! **Money.** Nothing here spends without the engine's checks: the spending cap and the cost
//! estimate are the engine's (constitution III). [`episode_estimate`] is free.

use tauri::State;
use tc_domain::{
    CharacterId, Episode, EpisodeId, JobId, ModelRef, Publication, Script, SeriesId, TargetDuration,
};
use tc_engine::pipeline::EpisodeDraft;
use tc_engine::{AppError, Engine};
use tc_store::{EpisodeRepo, SeriesRepo};

use crate::dto::{
    EpisodeCreatedDto, EpisodeDetailDto, EpisodeEstimateDto, EpisodeSummaryDto, ScriptValidationDto,
};
use crate::error::CommandError;
use crate::state::Shell;

// ------------------------------------------------------------------------------------ commands

/// The episodes of a series, oldest first.
#[tauri::command]
#[specta::specta]
pub async fn episode_list(
    shell: State<'_, Shell>,
    series_id: SeriesId,
) -> Result<Vec<EpisodeSummaryDto>, CommandError> {
    let engine = shell.engine()?;
    Ok(list_episodes(&engine, series_id).await?)
}

/// Creates an episode (stage `Idea`) and launches the writing of its script (FR-014). The title
/// may be blank: the script then gives one. The episode exists even when the script could not be
/// queued: `scriptError` says why.
#[tauri::command]
#[specta::specta]
pub async fn episode_create(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    title: String,
    idea: String,
    tone: String,
    target_duration: TargetDuration,
    cast: Vec<CharacterId>,
) -> Result<EpisodeCreatedDto, CommandError> {
    let engine = shell.engine()?;
    let draft = EpisodeDraft {
        title,
        idea,
        tone,
        target_duration,
        cast,
    };
    Ok(create_episode(&engine, series_id, draft).await?)
}

/// One episode, with the warnings about its script.
#[tauri::command]
#[specta::specta]
pub async fn episode_get(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<EpisodeDetailDto, CommandError> {
    let engine = shell.engine()?;
    Ok(get_episode(&engine, series_id, episode_id)?)
}

/// What is left to generate for the episode will cost, step by step, with what was spent and what
/// the jobs in progress hold. Free; recomputed at every call.
#[tauri::command]
#[specta::specta]
pub async fn episode_estimate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<EpisodeEstimateDto, CommandError> {
    let engine = shell.engine()?;
    Ok(estimate_episode(&engine, series_id, episode_id).await?)
}

/// Queues the writing of the script (a text job) and returns it. `model_override` picks another
/// model than the default one for this call.
#[tauri::command]
#[specta::specta]
pub async fn script_generate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    model_override: Option<ModelRef>,
) -> Result<JobId, CommandError> {
    let engine = shell.engine()?;
    Ok(generate_script(&engine, series_id, episode_id, model_override).await?)
}

/// Saves the script, the publication text and (when given) the summary as the user edited them.
/// Refused with `StageLocked` once the script is validated.
#[tauri::command]
#[specta::specta]
pub async fn script_update(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
    script: Script,
    publication: Publication,
    summary: Option<String>,
) -> Result<Episode, CommandError> {
    let engine = shell.engine()?;
    Ok(update_script(&engine, series_id, episode_id, script, publication, summary).await?)
}

/// Validates the script (the first pause): it is frozen and the storyboard starts. `nextStep`
/// tells why the storyboard could not start, the validation stands anyway.
#[tauri::command]
#[specta::specta]
pub async fn script_validate(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<ScriptValidationDto, CommandError> {
    let engine = shell.engine()?;
    Ok(validate_script(&engine, series_id, episode_id).await?)
}

/// Reopens a validated script for editing. Nothing is regenerated: what depends on the shots the
/// user then changes is flagged « to regenerate ».
#[tauri::command]
#[specta::specta]
pub async fn script_unlock(
    shell: State<'_, Shell>,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Episode, CommandError> {
    let engine = shell.engine()?;
    Ok(unlock_script(&engine, series_id, episode_id).await?)
}

// ---------------------------------------------------------------------------------- the logic

/// The logic of [`episode_list`].
///
/// # Errors
///
/// `NotFound` when there is no such series.
pub async fn list_episodes(
    engine: &Engine,
    series_id: SeriesId,
) -> Result<Vec<EpisodeSummaryDto>, AppError> {
    let series = SeriesRepo::new(engine.workspace()).find(series_id)?;
    // A folder that cannot be read is skipped (and logged by the store): it hides no other.
    let listing = EpisodeRepo::new(engine.workspace()).list(&series)?;
    Ok(listing.items.into_iter().map(Into::into).collect())
}

/// The logic of [`episode_create`].
///
/// # Errors
///
/// See [`Engine::episode_create`]. A script that cannot be queued is not an error: it is in
/// [`EpisodeCreatedDto::script_error`].
pub async fn create_episode(
    engine: &Engine,
    series_id: SeriesId,
    draft: EpisodeDraft,
) -> Result<EpisodeCreatedDto, AppError> {
    let created = engine.episode_create(series_id, draft).await?;
    let (script_job, script_error) = match created.script_job {
        Ok(job) => (Some(job), None),
        Err(error) => (None, Some(error.into())),
    };
    Ok(EpisodeCreatedDto {
        episode: created.episode,
        script_job,
        script_error,
    })
}

/// The logic of [`episode_get`].
///
/// # Errors
///
/// `NotFound`, `Io`.
pub fn get_episode(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<EpisodeDetailDto, AppError> {
    let episode = engine.load_episode(series_id, episode_id)?;
    let script_warnings = engine
        .script_warnings(series_id, episode_id)?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok(EpisodeDetailDto {
        episode,
        script_warnings,
    })
}

/// The logic of [`episode_estimate`].
///
/// # Errors
///
/// See [`Engine::episode_estimate`].
pub async fn estimate_episode(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<EpisodeEstimateDto, AppError> {
    engine
        .episode_estimate(series_id, episode_id)
        .await
        .map(Into::into)
}

/// The logic of [`script_generate`].
///
/// # Errors
///
/// See [`Engine::script_generate`].
pub async fn generate_script(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    model_override: Option<ModelRef>,
) -> Result<JobId, AppError> {
    engine
        .script_generate(series_id, episode_id, model_override)
        .await
}

/// The logic of [`script_update`].
///
/// # Errors
///
/// See [`Engine::script_update`].
pub async fn update_script(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
    script: Script,
    publication: Publication,
    summary: Option<String>,
) -> Result<Episode, AppError> {
    engine
        .script_update(series_id, episode_id, script, publication, summary)
        .await
}

/// The logic of [`script_validate`].
///
/// # Errors
///
/// See [`Engine::script_validate`]. A step that cannot start is not an error: it is in
/// [`ScriptValidationDto::next_step`].
pub async fn validate_script(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<ScriptValidationDto, AppError> {
    let validation = engine.script_validate(series_id, episode_id).await?;
    Ok(ScriptValidationDto {
        episode: validation.episode,
        next_step: validation.next_step.err().map(Into::into),
    })
}

/// The logic of [`script_unlock`].
///
/// # Errors
///
/// See [`Engine::script_unlock`].
pub async fn unlock_script(
    engine: &Engine,
    series_id: SeriesId,
    episode_id: EpisodeId,
) -> Result<Episode, AppError> {
    engine.script_unlock(series_id, episode_id).await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use secrecy::SecretString;
    use serde_json::{Value, json};
    use tc_domain::{
        Capability, CharacterId, EpisodeStage, Framing, Line, Series, Shot, UsdMicros,
    };
    use tc_engine::{AppErrorKind, EngineConfig, JobTiming, NullSink};
    use tc_secrets::{MemoryStore, SecretStore as _};
    use tc_store::db::JobFilter;
    use tc_testkit::audit::test_keys;
    use tc_testkit::builders::{TestAsset, TestEpisode, TestSeries};
    use tc_testkit::mock::{CHAT_COST_USD, MockProviders};
    use tc_testkit::require_ffmpeg;

    use super::*;
    use crate::commands::series::{CharacterPatch, update_character};
    use crate::dto::ScriptWarningDto;
    use crate::state::{start_background, stop_background};

    const PATIENCE: Duration = Duration::from_secs(20);

    fn fast_timing() -> JobTiming {
        JobTiming {
            poll_fast: Duration::from_millis(5),
            poll_slow: Duration::from_millis(10),
            fast_window: Duration::from_millis(40),
            backoff_base: Duration::from_millis(5),
            max_attempts: 2,
            download_retries: 1,
            max_wait_cap: None,
        }
    }

    async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = check() {
                return found;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// An engine over a temporary workspace with Mr Lonely's series, the mocked providers and an
    /// in-memory keychain, started the way the shell starts it (`start_background`).
    struct Env {
        engine: Arc<Engine>,
        mocks: MockProviders,
        secrets: Arc<MemoryStore>,
        series: Series,
        /// The files the series refers to (reference images...): not on disk until asked.
        assets: Vec<TestAsset>,
        _tmp: tempfile::TempDir,
    }

    impl Env {
        /// OpenRouter connected.
        async fn new() -> Self {
            let env = Self::build().await;
            env.connect("openrouter", test_keys().openrouter).await;
            env
        }

        /// No service connected.
        async fn build() -> Self {
            let tmp = tempfile::tempdir().expect("temp dir");
            let mocks = MockProviders::start().await;
            let secrets = Arc::new(MemoryStore::new());
            let engine = Engine::open(EngineConfig {
                workspace_dir: tmp.path().join("workspace"),
                secret_store: secrets.clone(),
                registry: mocks.registry(),
                event_sink: Arc::new(NullSink),
                catalog_override: None,
            })
            .await
            .expect("engine");
            engine.set_job_timing(fast_timing());
            let TestSeries { mut series, assets } = TestSeries::mr_lonely();
            // No music file on disk: the music rotation is not under test here.
            series.background_music.clear();
            SeriesRepo::new(engine.workspace())
                .create(&series)
                .expect("series");
            start_background(&engine).await.expect("jobs");
            Self {
                engine,
                mocks,
                secrets,
                series,
                assets,
                _tmp: tmp,
            }
        }

        /// Writes the reference images of the series (needs ffmpeg), which the key images of the
        /// storyboard are made from.
        fn write_series_assets(&self) {
            let handle = SeriesRepo::new(self.engine.workspace())
                .find(self.series.id)
                .expect("series folder");
            for asset in &self.assets {
                asset.write_into(&handle.dir).expect("asset");
            }
        }

        async fn connect(&self, provider: &str, key: &str) {
            self.secrets
                .set(provider, SecretString::from(key.to_owned()))
                .await
                .expect("store the key");
        }

        fn cast(&self) -> Vec<CharacterId> {
            self.series.characters.iter().map(|c| c.id).collect()
        }

        fn draft(&self) -> EpisodeDraft {
            EpisodeDraft {
                title: "Le téléphone rose".to_owned(),
                idea: "Mr Lonely découvre que son téléphone rose attire tous les regards."
                    .to_owned(),
                tone: "comique absurde".to_owned(),
                target_duration: TargetDuration {
                    min_s: 15,
                    max_s: 30,
                },
                cast: self.cast(),
            }
        }

        /// A script draft of `n` shots, stored without any job.
        fn store_draft(&self, n_shots: usize) -> Episode {
            let mut episode = TestEpisode::script_draft(&self.series, n_shots).episode;
            episode.edit.music = None;
            let handle = SeriesRepo::new(self.engine.workspace())
                .find(self.series.id)
                .expect("series folder");
            EpisodeRepo::new(self.engine.workspace())
                .create(&handle, &episode)
                .expect("episode");
            episode
        }

        fn episode(&self, id: EpisodeId) -> Episode {
            get_episode(&self.engine, self.series.id, id)
                .expect("episode")
                .episode
        }

        async fn wait_for_script(&self, id: EpisodeId) -> Episode {
            eventually("the script", || {
                let episode = self.episode(id);
                (episode.stage == EpisodeStage::ScriptDraft).then_some(episode)
            })
            .await
        }
    }

    /// The script the mocked model answers: three shots (two lines, one silent shot).
    fn model_script(series: &Series) -> Value {
        let (lonely, bleu) = (series.characters[0].id, series.characters[1].id);
        let salon = series.sets[0].id;
        let say = |who: CharacterId, text: &str| json!({"speakerId": who, "text": text, "emotion": "blasé", "offScreen": false});
        let shot = |description: &str, present: &[CharacterId], line: Value| {
            json!({
                "visualDescription": description,
                "framing": "Medium",
                "cameraMotion": null,
                "setId": salon,
                "charactersPresent": present,
                "line": line,
                "silentDurationS": if line.is_null() { json!(3.0) } else { Value::Null },
            })
        };
        json!({
            "title": "Un titre du modèle",
            "logline": "Mr Lonely assume son téléphone rose.",
            "summary": "Le téléphone rose sonne, la perruche se moque du fauteuil orange.",
            "shots": [
                shot("Mr Lonely fixe son téléphone rose.", &[lonely, bleu],
                    say(lonely, "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?")),
                shot("Bleu penche la tête.", &[bleu],
                    say(bleu, "Il est surtout en train d'assumer le fauteuil orange.")),
                shot("Le téléphone vibre seul.", &[], Value::Null),
            ],
            "publication": {
                "caption": "Quand ton téléphone rose est ton seul ami",
                "hashtags": ["#MrLonely", "#humour"],
            },
        })
    }

    fn line_of(episode: &Episode, index: usize) -> Line {
        episode.shots()[index].line.clone().expect("a line")
    }

    // ----------------------------------------------------------- US3 scenario 1: the script

    #[tokio::test]
    async fn creating_an_episode_launches_the_script_and_the_episode_is_listed_and_read() {
        let env = Env::new().await;
        env.mocks
            .mount_openrouter_chat_json(model_script(&env.series))
            .await;
        assert!(
            list_episodes(&env.engine, env.series.id)
                .await
                .expect("list")
                .is_empty()
        );

        let created = create_episode(&env.engine, env.series.id, env.draft())
            .await
            .expect("created");

        let id = created.episode.id;
        assert_eq!(created.episode.stage, EpisodeStage::Idea);
        assert_eq!(created.episode.title, "Le téléphone rose");
        assert!(created.script_job.is_some(), "{:?}", created.script_error);
        assert_eq!(created.script_error, None);

        let episode = env.wait_for_script(id).await;
        assert_eq!(episode.shots().len(), 3);
        assert_eq!(
            episode.summary,
            "Le téléphone rose sonne, la perruche se moque du fauteuil orange."
        );
        let detail = get_episode(&env.engine, env.series.id, id).expect("detail");
        assert_eq!(detail.episode, episode);
        assert_eq!(detail.script_warnings, []);

        let listed = list_episodes(&env.engine, env.series.id)
            .await
            .expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);
        assert_eq!(listed[0].title, "Le téléphone rose");
        assert_eq!(listed[0].stage, EpisodeStage::ScriptDraft);
        assert_eq!(listed[0].summary, episode.summary);
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn an_episode_is_created_even_when_the_script_cannot_start_and_starts_later() {
        let env = Env::build().await;
        env.mocks
            .mount_openrouter_chat_json(model_script(&env.series))
            .await;

        let created = create_episode(&env.engine, env.series.id, env.draft())
            .await
            .expect("the episode exists anyway");

        // Nothing is connected: the reason is reported next to the episode, not as a failure.
        let id = created.episode.id;
        assert_eq!(created.script_job, None);
        let reason = created.script_error.expect("why the script did not start");
        assert_eq!(reason.kind, crate::error::ErrorKind::ProviderNotConnected);
        assert_eq!(reason.i18n_key, "errors.providerNotConnected");
        assert_eq!(
            list_episodes(&env.engine, env.series.id)
                .await
                .expect("list")
                .len(),
            1
        );

        // The user connects the service, then asks for the script.
        env.connect("openrouter", test_keys().openrouter).await;
        generate_script(&env.engine, env.series.id, id, None)
            .await
            .expect("the script is queued");
        let episode = env.wait_for_script(id).await;
        assert_eq!(episode.shots().len(), 3);
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn a_blank_idea_is_refused_with_its_violation() {
        let env = Env::new().await;
        let mut draft = env.draft();
        draft.idea = "   ".to_owned();

        let error = create_episode(&env.engine, env.series.id, draft)
            .await
            .expect_err("refused");

        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(
            error.params["violations"]
                .as_array()
                .expect("violations")
                .iter()
                .any(|v| v["path"] == "idea" && v["code"] == "idea.empty"),
            "{error:?}"
        );
        assert!(
            list_episodes(&env.engine, env.series.id)
                .await
                .expect("list")
                .is_empty()
        );
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn an_unknown_series_or_episode_is_not_found() {
        let env = Env::new().await;
        let draft = env.store_draft(2);

        let series = list_episodes(&env.engine, SeriesId::new())
            .await
            .expect_err("unknown series");
        let episode =
            get_episode(&env.engine, env.series.id, EpisodeId::new()).expect_err("unknown episode");
        let estimate = estimate_episode(&env.engine, env.series.id, EpisodeId::new())
            .await
            .expect_err("unknown episode");

        for error in [series, episode, estimate] {
            assert_eq!(error.kind, AppErrorKind::NotFound, "{error:?}");
        }
        assert!(get_episode(&env.engine, env.series.id, draft.id).is_ok());
        stop_background(&env.engine).await;
    }

    // ------------------------------------------- US3 scenario 2: editing, and the estimate

    #[tokio::test]
    async fn editing_the_script_is_saved_and_the_estimate_is_recomputed() {
        let env = Env::new().await;
        let draft = env.store_draft(3);
        let before = estimate_episode(&env.engine, env.series.id, draft.id)
            .await
            .expect("estimate");
        assert_eq!(before.cap, draft.budget_cap);
        assert_eq!(before.spent, UsdMicros::ZERO);
        assert_eq!(
            before.by_capability.len(),
            Capability::ALL.len(),
            "every step is there"
        );
        let sum = before
            .by_capability
            .values()
            .fold(UsdMicros::ZERO, |sum, cost| sum.saturating_add(*cost));
        assert_eq!(before.total, sum);
        assert!(before.by_capability[&Capability::Video] > UsdMicros::ZERO);
        assert_eq!(
            before.by_capability[&Capability::Text],
            UsdMicros::ZERO,
            "the script exists"
        );

        // A shot is added, a line is rewritten, a shot is removed.
        let stored = env.episode(draft.id);
        let mut script = stored.script.clone().expect("script");
        let mut added = Shot::new("Un plan de plus.", Framing::Wide);
        added.set_id = Some(env.series.sets[0].id);
        script.shots.push(added.clone());
        script.shots[0]
            .line
            .as_mut()
            .expect("line")
            .text
            .push_str(" Vraiment.");
        let removed = script.shots.remove(1).id;
        let mut publication = stored.publication.clone();
        publication.caption = "Une nouvelle légende".to_owned();

        let updated = update_script(
            &env.engine,
            env.series.id,
            draft.id,
            script,
            publication,
            Some("Un nouveau résumé.".to_owned()),
        )
        .await
        .expect("saved");

        // Read back from disk: the changes are really saved.
        let reread = env.episode(draft.id);
        assert_eq!(reread, updated);
        assert_eq!(updated.shots().len(), 3);
        assert!(updated.shots().iter().any(|shot| shot.id == added.id));
        assert!(updated.shots().iter().all(|shot| shot.id != removed));
        assert!(line_of(&updated, 0).text.ends_with("Vraiment."));
        assert_eq!(updated.publication.caption, "Une nouvelle légende");
        assert_eq!(updated.summary, "Un nouveau résumé.");

        // The cost follows: the same estimate is not given twice for a different script.
        let after = estimate_episode(&env.engine, env.series.id, draft.id)
            .await
            .expect("estimate");
        assert_ne!(
            after, before,
            "the estimate was recomputed from the new script"
        );
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn a_script_that_breaks_a_rule_is_refused_whole() {
        let env = Env::new().await;
        let draft = env.store_draft(2);
        let stored = env.episode(draft.id);
        let mut script = stored.script.clone().expect("script");
        script.shots[0].visual_description = "  ".to_owned();
        let mut publication = stored.publication.clone();
        publication.hashtags = vec!["pas de dièse".to_owned()];

        let error = update_script(
            &env.engine,
            env.series.id,
            draft.id,
            script,
            publication,
            None,
        )
        .await
        .expect_err("refused");

        assert_eq!(error.kind, AppErrorKind::Validation);
        let codes: Vec<&str> = error.params["violations"]
            .as_array()
            .expect("violations")
            .iter()
            .filter_map(|v| v["code"].as_str())
            .collect();
        assert!(codes.contains(&"visualDescription.empty"), "{codes:?}");
        assert!(codes.contains(&"hashtags.invalid"), "{codes:?}");
        assert_eq!(env.episode(draft.id), stored, "nothing was written");
        stop_background(&env.engine).await;
    }

    // ----------------------------------------------- US3 scenario 4: the line that is too long

    #[tokio::test]
    async fn a_line_too_long_is_reported_with_the_episode_until_it_is_split() {
        let env = Env::new().await;
        let draft = env.store_draft(3);
        let stored = env.episode(draft.id);
        let mut script = stored.script.clone().expect("script");
        let long = "Un mot de plus. ".repeat(14);
        script.shots[0].line.as_mut().expect("line").text = long.trim().to_owned();
        update_script(
            &env.engine,
            env.series.id,
            draft.id,
            script.clone(),
            stored.publication.clone(),
            None,
        )
        .await
        .expect("saved");

        let detail = get_episode(&env.engine, env.series.id, draft.id).expect("detail");

        let [
            ScriptWarningDto::LineTooLong {
                shot_id,
                shot_index,
                estimated_duration_s,
            },
        ] = detail.script_warnings.as_slice()
        else {
            panic!("one warning expected: {:?}", detail.script_warnings);
        };
        assert_eq!(*shot_id, script.shots[0].id);
        assert_eq!(*shot_index, 0);
        assert!(*estimated_duration_s > 10.0, "{estimated_duration_s}");

        // Splitting the line in two shots (what the screen proposes) clears the warning.
        let text = script.shots[0].line.as_ref().expect("line").text.clone();
        let middle = text.len() / 2;
        let cut = text[..middle].rfind(". ").map_or(middle, |at| at + 1);
        let (first, second) = (text[..cut].trim(), text[cut..].trim());
        let mut second_shot = script.shots[0].clone();
        second_shot.id = tc_domain::ShotId::new();
        script.shots[0].line.as_mut().expect("line").text = first.to_owned();
        second_shot.line.as_mut().expect("line").text = second.to_owned();
        script.shots.insert(1, second_shot);
        update_script(
            &env.engine,
            env.series.id,
            draft.id,
            script,
            stored.publication,
            None,
        )
        .await
        .expect("saved");

        let detail = get_episode(&env.engine, env.series.id, draft.id).expect("detail");
        assert_eq!(detail.script_warnings, []);
        assert_eq!(detail.episode.shots().len(), 4);
        stop_background(&env.engine).await;
    }

    // ----------------------------------------------------- US3 scenario 3: validate, unlock

    #[tokio::test]
    async fn validating_freezes_the_script_and_unlocking_reopens_it() {
        let env = Env::new().await;
        let draft = env.store_draft(3);

        let validation = validate_script(&env.engine, env.series.id, draft.id)
            .await
            .expect("validated");

        assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
        assert_eq!(env.episode(draft.id).stage, EpisodeStage::ScriptValidated);

        // Frozen: an edit is refused with StageLocked.
        let stored = env.episode(draft.id);
        let error = update_script(
            &env.engine,
            env.series.id,
            draft.id,
            stored.script.clone().expect("script"),
            stored.publication.clone(),
            None,
        )
        .await
        .expect_err("locked");
        assert_eq!(error.kind, AppErrorKind::StageLocked);
        assert_eq!(error.i18n_key, "errors.stageLocked");

        let unlocked = unlock_script(&env.engine, env.series.id, draft.id)
            .await
            .expect("unlocked");
        assert_eq!(unlocked.stage, EpisodeStage::ScriptDraft);
        update_script(
            &env.engine,
            env.series.id,
            draft.id,
            unlocked.script.clone().expect("script"),
            unlocked.publication.clone(),
            None,
        )
        .await
        .expect("editable again");

        // An episode that is not validated cannot be unlocked.
        let error = unlock_script(&env.engine, env.series.id, draft.id)
            .await
            .expect_err("not locked");
        assert_eq!(error.kind, AppErrorKind::StageLocked);
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn the_storyboard_that_cannot_start_is_reported_without_undoing_the_validation() {
        let env = Env::new().await;
        let draft = env.store_draft(3);
        // A character that speaks has no voice any more.
        update_character(
            &env.engine,
            env.series.id,
            env.series.characters[0].id,
            CharacterPatch {
                voice: Some(None),
                ..CharacterPatch::default()
            },
        )
        .await
        .expect("voice removed");

        let validation = validate_script(&env.engine, env.series.id, draft.id)
            .await
            .expect("validated");

        assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
        let reason = validation.next_step.expect("the storyboard did not start");
        assert_eq!(reason.i18n_key, "errors.storyboard.voiceMissing");
        assert!(
            reason.params["characters"]
                .as_array()
                .expect("names")
                .iter()
                .any(|name| name == "Mr Lonely"),
            "{reason:?}"
        );
        assert_eq!(env.episode(draft.id).stage, EpisodeStage::ScriptValidated);
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn validating_launches_the_storyboard_because_the_shell_registers_the_pipeline() {
        require_ffmpeg!();
        let env = Env::new().await;
        env.write_series_assets();
        env.connect("elevenlabs", test_keys().elevenlabs).await;
        env.connect("fal", test_keys().fal).await;
        let draft = env.store_draft(3);

        let validation = validate_script(&env.engine, env.series.id, draft.id)
            .await
            .expect("validated");

        assert_eq!(validation.next_step, None, "the storyboard started");
        let jobs = env
            .engine
            .db()
            .list_jobs(&JobFilter::episode(draft.id))
            .expect("jobs");
        assert!(
            jobs.iter().any(|job| job.capability == Capability::Voice),
            "the voices were queued: {jobs:?}"
        );
        stop_background(&env.engine).await;
    }

    #[tokio::test]
    async fn the_script_job_is_accounted_for_in_the_estimate() {
        let env = Env::new().await;
        env.mocks
            .mount_openrouter_chat_json(model_script(&env.series))
            .await;
        let created = create_episode(&env.engine, env.series.id, env.draft())
            .await
            .expect("created");
        let id = created.episode.id;

        env.wait_for_script(id).await;

        // The text job is paid and nothing is left to write: it is spent, no longer estimated.
        let deadline = Instant::now() + PATIENCE;
        let estimate = loop {
            let estimate = estimate_episode(&env.engine, env.series.id, id)
                .await
                .expect("estimate");
            if estimate.spent > UsdMicros::ZERO && estimate.reserved == UsdMicros::ZERO {
                break estimate;
            }
            assert!(
                Instant::now() < deadline,
                "the script was never accounted for"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(estimate.spent, UsdMicros::from_usd_f64(CHAT_COST_USD));
        assert_eq!(estimate.by_capability[&Capability::Text], UsdMicros::ZERO);
        stop_background(&env.engine).await;
    }
}
