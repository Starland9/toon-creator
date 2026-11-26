//! T041: the script pipeline (US3). Creating an episode launches the script, the script is edited,
//! validated (the storyboard hook is called), unlocked (dependents become stale), and the cost of
//! the whole episode is estimated again after every change. Everything runs against a temporary
//! workspace, a wiremock OpenRouter and an in-memory keychain: nothing is paid (constitution IV).
//! Written before the implementation.
//!
//! Scenarios 1-4 of US3 are named in the tests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::SecretString;
use serde_json::{Value, json};
use tc_catalog::{EstimateInput, estimate};
use tc_domain::{
    AssetPath, BackgroundMusic, Capability, Character, Episode, EpisodeId, EpisodeStage, Framing,
    LanguageTag, MediaRef, MusicOrigin, Publication, Script, Series, SeriesId, Shot, ShotId,
    TakeKind, TargetDuration, UsdMicros,
};
use tc_engine::RecordingSink;
use tc_engine::pipeline::{EpisodeDraft, StageHook, StageHookHandler, register_pipeline_handlers};
use tc_engine::{
    AppError, AppErrorKind, BudgetGuard, Engine, EngineConfig, EngineEvent, JobTiming,
};
use tc_providers::params::effective_duration_s;
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::db::{JobFilter, JobRecord, JobState};
use tc_store::{EpisodeRepo, SeriesRepo};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::mock::{CHAT_COST_USD, MockProvider, MockProviders};
use wiremock::MockServer;

const PATIENCE: Duration = Duration::from_secs(20);
const TEST_KEY: &str = "sk-test-pipeline-script-0123456789";

// ------------------------------------------------------------------------------------ helpers

fn fast_timing() -> JobTiming {
    JobTiming {
        poll_fast: Duration::from_millis(5),
        poll_slow: Duration::from_millis(10),
        fast_window: Duration::from_millis(40),
        backoff_base: Duration::from_millis(5),
        max_attempts: 4,
        download_retries: 3,
        max_wait_cap: None,
    }
}

/// An engine over a temporary workspace with Mr Lonely's series, the mocked providers and
/// the pipeline handlers registered (the queue is running).
struct Env {
    engine: Arc<Engine>,
    sink: Arc<RecordingSink>,
    mocks: MockProviders,
    series: Series,
    titles: AtomicUsize,
    _tmp: tempfile::TempDir,
}

impl Env {
    /// OpenRouter connected, one background music.
    async fn new() -> Self {
        Self::build(true, 1).await
    }

    async fn build(connected: bool, music_tracks: usize) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::new());
        if connected {
            secrets
                .set("openrouter", SecretString::from(TEST_KEY))
                .await
                .unwrap();
        }
        let sink = Arc::new(RecordingSink::new());
        let mocks = MockProviders::start().await;
        let engine = Engine::open(EngineConfig {
            workspace_dir: tmp.path().join("workspace"),
            secret_store: secrets,
            registry: mocks.registry(),
            event_sink: sink.clone(),
            catalog_override: None,
        })
        .await
        .unwrap();
        engine.set_job_timing(fast_timing());
        register_pipeline_handlers(&engine);

        let mut series = TestSeries::mr_lonely().series;
        series.background_music.truncate(music_tracks);
        for n in series.background_music.len() + 1..=music_tracks {
            series.background_music.push(BackgroundMusic {
                file: AssetPath::new(format!("music/music-{n:02}.mp3")).unwrap(),
                title: format!("Musique {n}"),
                origin: MusicOrigin::Imported {
                    rights_confirmed: true,
                },
            });
        }
        let handle = SeriesRepo::new(engine.workspace()).create(&series).unwrap();
        for music in &series.background_music {
            std::fs::write(
                handle.dir.join(music.file.as_path()),
                format!("fake audio {}", music.title),
            )
            .unwrap();
        }
        engine.start_jobs().await.unwrap();
        Self {
            engine,
            sink,
            mocks,
            series,
            titles: AtomicUsize::new(0),
            _tmp: tmp,
        }
    }

    fn openrouter(&self) -> &MockServer {
        self.mocks.server(MockProvider::OpenRouter)
    }

    fn cast(&self) -> Vec<tc_domain::CharacterId> {
        self.series.characters.iter().map(|c| c.id).collect()
    }

    fn draft(&self) -> EpisodeDraft {
        EpisodeDraft {
            title: "Le téléphone rose".to_owned(),
            idea: "Mr Lonely découvre que son téléphone rose attire tous les regards.".to_owned(),
            tone: "comique absurde".to_owned(),
            target_duration: TargetDuration {
                min_s: 15,
                max_s: 30,
            },
            cast: self.cast(),
        }
    }

    fn repo(&self) -> EpisodeRepo<'_> {
        EpisodeRepo::new(self.engine.workspace())
    }

    /// Stores an episode directly (no job): a script draft of `n` shots.
    fn store_draft(&self, n_shots: usize) -> Episode {
        let mut episode = self.fresh(TestEpisode::script_draft(&self.series, n_shots).episode);
        // Like a created episode: it has the first track of the series music.
        episode.edit.music = Some(tc_domain::MusicTrack::new(MediaRef::Asset {
            path: AssetPath::new("media/series-music-01.mp3").unwrap(),
        }));
        self.store(&episode);
        episode
    }

    /// `episode` with a title of its own: the folder of an episode is named after its title and
    /// the start of its id, which two episodes made in the same minute would share.
    fn fresh(&self, mut episode: Episode) -> Episode {
        let n = self.titles.fetch_add(1, Ordering::SeqCst);
        episode.title = format!("Épisode de test {n}");
        episode
    }

    fn store(&self, episode: &Episode) {
        let handle = SeriesRepo::new(self.engine.workspace())
            .find(self.series.id)
            .unwrap();
        self.repo().create(&handle, episode).unwrap();
    }

    fn load(&self, id: EpisodeId) -> Episode {
        self.engine.load_episode(self.series.id, id).unwrap()
    }

    fn jobs_of(&self, id: EpisodeId) -> Vec<JobRecord> {
        self.engine.db().list_jobs(&JobFilter::episode(id)).unwrap()
    }

    async fn update(&self, id: EpisodeId, edit: impl FnOnce(&mut Script)) -> Episode {
        self.try_update(id, edit).await.unwrap()
    }

    async fn try_update(
        &self,
        id: EpisodeId,
        edit: impl FnOnce(&mut Script),
    ) -> Result<Episode, AppError> {
        let episode = self.load(id);
        let mut script = episode.script.clone().expect("a script");
        edit(&mut script);
        self.engine
            .script_update(self.series.id, id, script, episode.publication, None)
            .await
    }

    /// Waits for the stage `ScriptDraft` (the script job was applied).
    async fn wait_for_script(&self, id: EpisodeId) -> Episode {
        eventually("the script", || {
            let episode = self.load(id);
            (episode.stage == EpisodeStage::ScriptDraft).then_some(episode)
        })
        .await
    }

    async fn wait_for_job(&self, id: EpisodeId, state: JobState) -> JobRecord {
        eventually(&format!("a {state} job"), || {
            self.jobs_of(id).into_iter().find(|job| job.state == state)
        })
        .await
    }

    /// The bodies of the requests OpenRouter received.
    async fn chat_requests(&self) -> Vec<Value> {
        self.openrouter()
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with("/chat/completions"))
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect()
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

/// The script the mocked model answers: five shots (four lines, one silent shot) written for the
/// cast of `series`, in the shape of `contracts/script.schema.json`.
fn model_script(series: &Series) -> Value {
    let (lonely, bleu) = (series.characters[0].id, series.characters[1].id);
    let salon = series.sets[0].id;
    let shot =
        |description: &str, framing: &str, present: &[tc_domain::CharacterId], line: Value| {
            json!({
                "visualDescription": description,
                "framing": framing,
                "cameraMotion": null,
                "setId": salon,
                "charactersPresent": present,
                "line": line,
                "silentDurationS": if line.is_null() { json!(3.0) } else { Value::Null },
            })
        };
    let say = |who: tc_domain::CharacterId, text: &str, emotion: &str| json!({"speakerId": who, "text": text, "emotion": emotion, "offScreen": false});
    json!({
        "title": "Un titre du modèle",
        "logline": "Mr Lonely assume son téléphone rose.",
        "summary": "Le téléphone rose sonne, la perruche se moque du fauteuil orange.",
        "shots": [
            shot("Mr Lonely fixe son téléphone rose.", "Medium", &[lonely, bleu],
                say(lonely, "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?", "blasé")),
            shot("Bleu penche la tête, moqueuse.", "CloseUp", &[bleu],
                say(bleu, "Il est surtout en train d'assumer le fauteuil orange.", "sarcastique")),
            shot("Le téléphone vibre seul sur le guéridon.", "Insert", &[], Value::Null),
            shot("Mr Lonely décroche puis raccroche.", "Wide", &[lonely],
                say(lonely, "Le téléphone sonne depuis vingt minutes, personne ne décroche.", "las")),
            shot("Mr Lonely lève l'index vers la perruche.", "OverShoulder", &[lonely, bleu],
                say(lonely, "Chut, Bleu. Le silence, c'est mon dernier ami.", "mélancolique")),
        ],
        "publication": {
            "caption": "Quand ton téléphone rose est ton seul ami",
            "hashtags": ["#MrLonely", "#humour", "#dessinanime"],
        },
    })
}

fn chars(text: &str) -> i64 {
    i64::try_from(text.chars().count()).unwrap()
}

/// Records the calls of the `ScriptValidated` hook.
#[derive(Default)]
struct RecordingHook {
    calls: Mutex<Vec<(SeriesId, EpisodeId)>>,
    fail: bool,
}

#[async_trait]
impl StageHookHandler for RecordingHook {
    async fn run(
        &self,
        engine: &Engine,
        series_id: SeriesId,
        episode_id: EpisodeId,
    ) -> Result<(), AppError> {
        // The episode is already saved as validated when the hook runs.
        let stage = engine.load_episode(series_id, episode_id).unwrap().stage;
        assert_eq!(stage, EpisodeStage::ScriptValidated);
        self.calls.lock().unwrap().push((series_id, episode_id));
        if self.fail {
            Err(AppError::new(
                AppErrorKind::Provider,
                "the storyboard cannot start",
                "errors.test",
            ))
        } else {
            Ok(())
        }
    }
}

fn violations(error: &AppError) -> Vec<(String, String)> {
    error.params["violations"]
        .as_array()
        .unwrap_or_else(|| panic!("no violations in {error:?}"))
        .iter()
        .map(|v| {
            (
                v["path"].as_str().unwrap().to_owned(),
                v["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn catalog_estimate(engine: &Engine, capability: Capability, input: &EstimateInput) -> UsdMicros {
    estimate(engine.catalog().default_for(capability).unwrap(), input)
}

/// What the video step bills for a clip of `planned_s` seconds with the default video model.
fn video_cost(engine: &Engine, planned_s: f32) -> UsdMicros {
    let spec = engine.catalog().default_for(Capability::Video).unwrap();
    let seconds = effective_duration_s(spec, f64::from(planned_s));
    estimate(spec, &EstimateInput::for_seconds(seconds))
}

// ------------------------------------------------------------------- US3 scenario 1: generation

#[tokio::test]
async fn creating_an_episode_launches_the_script_and_every_line_is_spoken_by_the_cast() {
    let env = Env::new().await;
    env.mocks
        .mount_openrouter_chat_json(model_script(&env.series))
        .await;

    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();

    // The episode exists at once, at stage Idea, and the script job was queued (FR-014).
    let id = created.episode.id;
    assert_eq!(created.episode.stage, EpisodeStage::Idea);
    assert!(created.script_job.is_ok(), "{:?}", created.script_job);
    assert_eq!(created.episode.cast, env.cast());
    assert_eq!(created.episode.tone, "comique absurde");
    assert_eq!(
        created.episode.target_duration,
        TargetDuration {
            min_s: 15,
            max_s: 30
        }
    );
    assert_eq!(
        created.episode.budget_cap,
        env.series.default_budget_cap.unwrap()
    );
    assert!(env.load(id).script.is_none());

    // The job runs, the answer becomes the script, the episode is ready for review.
    let episode = env.wait_for_script(id).await;
    let shots = episode.shots();
    assert_eq!(shots.len(), 5);
    for shot in shots {
        if let Some(line) = &shot.line {
            assert!(episode.cast.contains(&line.speaker), "{line:?}");
            assert!(env.series.character(line.speaker).is_some());
            assert!(shot.characters_present.contains(&line.speaker));
            assert!(
                (shot.planned_duration_s - line.estimated_duration_s()).abs() < 1e-4,
                "the planned duration follows the line"
            );
        } else {
            assert!((shot.planned_duration_s - 3.0).abs() < 1e-4);
        }
        assert!(shot.takes.voice.is_empty() && shot.takes.keyframe.is_empty());
    }
    // The title is the one of the user, the summary and the publication come from the model.
    assert_eq!(episode.title, "Le téléphone rose");
    assert_eq!(
        episode.summary,
        "Le téléphone rose sonne, la perruche se moque du fauteuil orange."
    );
    assert_eq!(
        episode.publication,
        Publication {
            caption: "Quand ton téléphone rose est ton seul ami".to_owned(),
            hashtags: vec![
                "#MrLonely".to_owned(),
                "#humour".to_owned(),
                "#dessinanime".to_owned()
            ],
            ai_label_reminder: true,
        }
    );
    episode.validate_against_series(&env.series).unwrap();

    // The text job is accounted for like any other generation.
    let job = env.wait_for_job(id, JobState::Succeeded).await;
    assert_eq!(job.capability, Capability::Text);
    let usage = BudgetGuard::usage(env.engine.db(), id).unwrap();
    assert_eq!(usage.spent, UsdMicros::from_usd_f64(CHAT_COST_USD));
    assert_eq!(usage.reserved, UsdMicros::ZERO);

    // The UI is told that the episode changed.
    assert!(env.sink.events().iter().any(|event| matches!(
        event,
        EngineEvent::EpisodeUpdated { episode_id, .. } if *episode_id == id
    )));

    // What the model was asked: the idea, the cast ids as the only possible speakers.
    let requests = env.chat_requests().await;
    assert_eq!(requests.len(), 1);
    let body = requests[0].to_string();
    assert!(body.contains("téléphone rose attire tous les regards"));
    for character in &env.series.characters {
        assert!(body.contains(&character.id.to_string()));
    }
}

#[tokio::test]
async fn a_blank_title_is_replaced_by_the_title_of_the_model() {
    let env = Env::new().await;
    env.mocks
        .mount_openrouter_chat_json(model_script(&env.series))
        .await;
    let mut draft = env.draft();
    draft.title = "   ".to_owned();

    let created = env
        .engine
        .episode_create(env.series.id, draft)
        .await
        .unwrap();
    // A provisional title (never empty: data-model rule) is made from the idea.
    assert!(!created.episode.title.trim().is_empty());
    assert!(created.episode.title.chars().count() <= 100);
    assert!(
        created
            .episode
            .idea
            .starts_with(created.episode.title.trim_end_matches('…'))
    );

    let episode = env.wait_for_script(created.episode.id).await;
    assert_eq!(episode.title, "Un titre du modèle");
}

#[tokio::test]
async fn the_budget_cap_comes_from_the_series_then_from_the_settings() {
    let env = Env::new().await;
    // The series has its own default.
    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    assert_eq!(created.episode.budget_cap, UsdMicros::from_dollars(25));

    // Without one, the default of the settings applies.
    let mut other = Series::new("Sans plafond", LanguageTag::default());
    other.characters.push(Character::new("Zed", "Un type."));
    assert!(other.default_budget_cap.is_none());
    SeriesRepo::new(env.engine.workspace())
        .create(&other)
        .unwrap();
    env.engine
        .update_settings(|s| s.default_budget_cap = UsdMicros::from_dollars(7))
        .unwrap();
    let draft = EpisodeDraft {
        cast: vec![other.characters[0].id],
        ..env.draft()
    };
    let created = env.engine.episode_create(other.id, draft).await.unwrap();
    assert_eq!(created.episode.budget_cap, UsdMicros::from_dollars(7));
}

#[tokio::test]
async fn an_invalid_draft_is_refused_with_every_violation_and_nothing_is_created() {
    let env = Env::new().await;
    let draft = EpisodeDraft {
        title: "x".repeat(101),
        idea: "  ".to_owned(),
        tone: String::new(),
        target_duration: TargetDuration {
            min_s: 5,
            max_s: 40,
        },
        cast: Vec::new(),
    };
    let error = env
        .engine
        .episode_create(env.series.id, draft)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    let found = violations(&error);
    for expected in [
        ("title", "title.tooLong"),
        ("idea", "idea.empty"),
        ("cast", "cast.tooFew"),
        ("targetDuration.minS", "minS.outOfRange"),
    ] {
        assert!(
            found.contains(&(expected.0.to_owned(), expected.1.to_owned())),
            "{expected:?} not in {found:?}"
        );
    }

    // A character that is not in the series.
    let stranger = Character::new("Inconnu", "");
    let draft = EpisodeDraft {
        cast: vec![stranger.id],
        ..env.draft()
    };
    let error = env
        .engine
        .episode_create(env.series.id, draft)
        .await
        .unwrap_err();
    assert!(violations(&error).contains(&("cast[0]".to_owned(), "cast.unknown".to_owned())));

    let handle = SeriesRepo::new(env.engine.workspace())
        .find(env.series.id)
        .unwrap();
    assert!(env.repo().list(&handle).unwrap().items.is_empty());
    assert!(
        env.mocks
            .server(MockProvider::OpenRouter)
            .received_requests()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn without_a_text_provider_the_episode_is_created_and_the_error_is_returned() {
    let env = Env::build(false, 1).await;
    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();

    let error = created.script_job.clone().unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    assert_eq!(error.params["provider"], "openrouter");
    let episode = env.load(created.episode.id);
    assert_eq!(episode.stage, EpisodeStage::Idea);
    assert!(env.jobs_of(episode.id).is_empty());

    // Connecting the service later is enough to start the script by hand.
    env.engine
        .secret_store()
        .set("openrouter", SecretString::from(TEST_KEY))
        .await
        .unwrap();
    env.mocks
        .mount_openrouter_chat_json(model_script(&env.series))
        .await;
    env.engine
        .script_generate(env.series.id, episode.id, None)
        .await
        .unwrap();
    env.wait_for_script(episode.id).await;
}

// ---------------------------------------------------------- music rotation (FR-032a, at creation)

#[tokio::test]
async fn the_least_recently_used_series_music_is_given_to_each_new_episode() {
    let env = Env::build(false, 2).await;
    let mut given = Vec::new();
    for n in 1..=4 {
        let draft = EpisodeDraft {
            title: format!("Épisode {n}"),
            ..env.draft()
        };
        let created = env
            .engine
            .episode_create(env.series.id, draft)
            .await
            .unwrap();
        let episode = env.load(created.episode.id);
        let track = episode.edit.music.clone().expect("a music is assigned");
        let MediaRef::Asset { path } = &track.media else {
            panic!("the music is a file of the episode: {track:?}");
        };
        // The file is copied into the episode (a path cannot leave the episode folder), free.
        let copy = env
            .engine
            .locate_episode(env.series.id, episode.id)
            .unwrap()
            .1
            .dir
            .join(path.as_path());
        assert!(path.as_str().starts_with("media/"), "{path}");
        assert!(copy.is_file(), "{}", copy.display());
        assert!(track.ducking);
        assert!((track.volume_db - tc_domain::MusicTrack::DEFAULT_VOLUME_DB).abs() < 1e-6);
        given.push(path.file_name().to_owned());
    }
    // 2 tracks, 4 episodes: 1, 2, 1, 2.
    assert!(given[0].ends_with("music-01.mp3"), "{given:?}");
    assert!(given[1].ends_with("music-02.mp3"), "{given:?}");
    assert_eq!(given[0], given[2], "{given:?}");
    assert_eq!(given[1], given[3], "{given:?}");
    // Nothing was paid for it.
    assert_eq!(
        env.engine
            .db()
            .list_jobs(&JobFilter::state(JobState::Queued))
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn a_track_nobody_uses_comes_first_and_a_series_without_music_gets_none() {
    let env = Env::build(false, 3).await;
    // Episodes that already use track 2 and track 1, in this order (and the user's own music is
    // not a series track).
    let handle = SeriesRepo::new(env.engine.workspace())
        .find(env.series.id)
        .unwrap();
    for (n, file) in [
        (1, "media/series-music-02.mp3"),
        (2, "media/series-music-01.mp3"),
    ] {
        let mut episode = env.fresh(TestEpisode::idea(&env.series).episode);
        episode.created_at += chrono::Duration::seconds(n);
        episode.edit.music = Some(tc_domain::MusicTrack::new(MediaRef::Asset {
            path: AssetPath::new(file).unwrap(),
        }));
        env.repo().create(&handle, &episode).unwrap();
    }
    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    let Some(track) = env.load(created.episode.id).edit.music else {
        panic!("a music is assigned");
    };
    assert_eq!(
        track.media,
        MediaRef::Asset {
            path: AssetPath::new("media/series-music-03.mp3").unwrap()
        },
        "track 3 was never used"
    );

    let env = Env::build(false, 0).await;
    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    assert!(env.load(created.episode.id).edit.music.is_none());
}

// ------------------------------------------------------ continuity: summaries of the last episodes

#[tokio::test]
async fn the_summaries_of_the_previous_episodes_are_sent_to_the_model() {
    let env = Env::new().await;
    env.mocks
        .mount_openrouter_chat_json(model_script(&env.series))
        .await;
    // Twelve earlier episodes with a summary each, and one without.
    for n in 1..=12_i64 {
        let mut episode = env.fresh(TestEpisode::idea(&env.series).episode);
        episode.created_at += chrono::Duration::seconds(n);
        episode.summary = format!("Résumé numéro {n:02}.");
        env.store(&episode);
    }
    let mut unscripted = env.fresh(TestEpisode::idea(&env.series).episode);
    unscripted.created_at += chrono::Duration::seconds(13);
    env.store(&unscripted);

    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    env.wait_for_script(created.episode.id).await;

    let requests = env.chat_requests().await;
    let system = requests[0]["messages"][0]["content"].as_str().unwrap();
    // The last ten, oldest first.
    for n in 3..=12 {
        assert!(system.contains(&format!("Résumé numéro {n:02}.")), "{n}");
    }
    assert!(!system.contains("Résumé numéro 02."));
    assert!(system.find("Résumé numéro 03.").unwrap() < system.find("Résumé numéro 12.").unwrap());

    // Generating again does not feed the model with the summary of the episode itself.
    // (Once the first job is over: an identical request still in progress would be reused.)
    env.wait_for_job(created.episode.id, JobState::Succeeded)
        .await;
    env.engine
        .script_generate(env.series.id, created.episode.id, None)
        .await
        .unwrap();
    eventually("the second answer", || {
        let done = env
            .jobs_of(created.episode.id)
            .iter()
            .filter(|job| job.state == JobState::Succeeded)
            .count();
        (done == 2).then_some(())
    })
    .await;
    let requests = env.chat_requests().await;
    assert_eq!(requests.len(), 2);
    let system = requests[1]["messages"][0]["content"].as_str().unwrap();
    assert!(
        !system.contains("Le téléphone rose sonne, la perruche"),
        "the summary of the episode being written must not be in its own prompt"
    );
}

// --------------------------------------------------------------------- generation: refusals

#[tokio::test]
async fn an_unusable_answer_fails_the_job_and_leaves_the_episode_as_it_was() {
    let env = Env::new().await;
    // A speaker who is not in the cast.
    let mut answer = model_script(&env.series);
    answer["shots"][0]["line"]["speakerId"] = json!(Character::new("Intrus", "").id);
    env.mocks.mount_openrouter_chat_json(answer).await;

    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    let id = created.episode.id;
    let job = env.wait_for_job(id, JobState::Failed).await;

    let message = job.error_message.clone().unwrap();
    assert!(message.contains("speakerId"), "{message}");
    assert!(message.contains("unknown character"), "{message}");
    let episode = env.load(id);
    assert_eq!(episode.stage, EpisodeStage::Idea);
    assert!(episode.script.is_none());
    assert_eq!(episode.summary, "");
    // The answer was paid for: it is in the ledger.
    assert_eq!(
        BudgetGuard::usage(env.engine.db(), id).unwrap().spent,
        UsdMicros::from_usd_f64(CHAT_COST_USD)
    );
}

#[tokio::test]
async fn the_script_cannot_be_generated_once_it_is_validated() {
    let env = Env::new().await;
    let episode = env.store_draft(3);
    env.engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();

    let error = env
        .engine
        .script_generate(env.series.id, episode.id, None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert!(env.jobs_of(episode.id).is_empty());
}

#[tokio::test]
async fn a_script_that_arrives_after_the_validation_is_not_applied() {
    let env = Env::new().await;
    env.mocks
        .mount_openrouter_chat_json(model_script(&env.series))
        .await;
    let episode = env.store_draft(3);
    // The user asks for a new script, then validates the old one before the answer comes.
    env.engine.stop_jobs().await;
    env.engine
        .script_generate(env.series.id, episode.id, None)
        .await
        .unwrap();
    env.engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();
    env.engine.start_jobs().await.unwrap();

    let job = env.wait_for_job(episode.id, JobState::Failed).await;
    assert!(job.error_message.unwrap().contains("validated"));
    let after = env.load(episode.id);
    assert_eq!(after.stage, EpisodeStage::ScriptValidated);
    assert_eq!(
        after.shots(),
        episode.shots(),
        "the validated script is untouched"
    );
}

#[tokio::test]
async fn a_model_override_is_used_and_checked() {
    let env = Env::new().await;
    env.mocks
        .mount_openrouter_chat_json(model_script(&env.series))
        .await;
    let episode = env.store_draft(3);
    let other = env
        .engine
        .catalog()
        .for_capability(Capability::Text)
        .find(|m| Some(m.model_ref()) != env.engine.default_model(Capability::Text))
        .unwrap()
        .model_ref();
    env.engine
        .script_generate(env.series.id, episode.id, Some(other.clone()))
        .await
        .unwrap();
    env.wait_for_job(episode.id, JobState::Succeeded).await;
    assert_eq!(env.chat_requests().await[0]["model"], json!(other.model));

    // A model of another step is refused before anything is queued.
    let voice = env.engine.default_model(Capability::Voice).unwrap();
    let before = env.jobs_of(episode.id).len();
    let error = env
        .engine
        .script_generate(env.series.id, episode.id, Some(voice))
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(env.jobs_of(episode.id).len(), before);
}

// ------------------------------------------- US3 scenario 2: edit the script, the estimate follows

#[tokio::test]
async fn editing_the_script_saves_it_and_recomputes_the_estimate() {
    let env = Env::new().await;
    let episode = env.store_draft(5);
    let id = episode.id;
    let engine = &env.engine;
    let shots = episode.shots().to_vec(); // 0: line, 1: line, 2: silent, 3: line, 4: line
    let spent_before = BudgetGuard::usage(engine.db(), id).unwrap();

    let base = engine.episode_estimate(env.series.id, id).await.unwrap();
    // Voice: every line, at the price of the default voice model.
    let voice: UsdMicros = shots
        .iter()
        .filter_map(|s| s.line.as_ref())
        .map(|l| {
            let chars = u32::try_from(chars(&l.text)).unwrap();
            catalog_estimate(engine, Capability::Voice, &EstimateInput::for_chars(chars))
        })
        .sum();
    assert_eq!(base.by_capability[&Capability::Voice], voice);
    assert!(voice > UsdMicros::ZERO);
    // Images: one per shot.
    assert_eq!(
        base.by_capability[&Capability::Image],
        catalog_estimate(engine, Capability::Image, &EstimateInput::for_images(1, 1))
            .checked_mul(5)
            .unwrap()
    );
    // Video: the duration of every shot, rounded up the way the model bills it.
    let video: UsdMicros = shots
        .iter()
        .map(|s| video_cost(engine, s.planned_duration_s))
        .sum();
    assert_eq!(base.by_capability[&Capability::Video], video);
    assert!(base.by_capability[&Capability::LipSync] > UsdMicros::ZERO);
    // The series has a music: nothing to pay. The script of the draft is already written.
    assert_eq!(base.by_capability[&Capability::Music], UsdMicros::ZERO);
    assert_eq!(base.by_capability[&Capability::Text], UsdMicros::ZERO);
    assert_eq!(base.by_capability[&Capability::Sfx], UsdMicros::ZERO);
    let sum: UsdMicros = base.by_capability.values().copied().sum();
    assert_eq!(base.total, sum);
    assert_eq!(base.cap, UsdMicros::from_dollars(25));
    assert_eq!(
        (base.spent, base.reserved),
        (spent_before.spent, spent_before.reserved)
    );

    // 1. A longer line costs more voice and keeps the shot id; its duration is recomputed.
    let long =
        "Quoi ? Vous n'avez vraiment jamais vu un homme assumer le rose avec autant d'élégance ?";
    let edited = env
        .update(id, |s| {
            s.shots[0].line.as_mut().unwrap().text = long.to_owned()
        })
        .await;
    assert_eq!(edited.shots()[0].id, shots[0].id);
    let line = edited.shots()[0].line.clone().unwrap();
    assert!((edited.shots()[0].planned_duration_s - line.estimated_duration_s()).abs() < 1e-4);
    let after_edit = engine.episode_estimate(env.series.id, id).await.unwrap();
    assert!(after_edit.by_capability[&Capability::Voice] > base.by_capability[&Capability::Voice]);
    assert_eq!(
        after_edit.by_capability[&Capability::Image],
        base.by_capability[&Capability::Image]
    );

    // 2. Adding a silent shot of 3 s: one more image, 3 s more video, nothing else.
    let mut added = Shot::new("Un plan de coupe sur la perruche.", Framing::Insert);
    added.characters_present = vec![env.series.characters[1].id];
    let added_id = added.id;
    env.update(id, |s| s.shots.insert(1, added)).await;
    let with_added = engine.episode_estimate(env.series.id, id).await.unwrap();
    assert_eq!(
        with_added.by_capability[&Capability::Image],
        base.by_capability[&Capability::Image]
            + catalog_estimate(engine, Capability::Image, &EstimateInput::for_images(1, 1))
    );
    assert_eq!(
        with_added.by_capability[&Capability::Video],
        after_edit.by_capability[&Capability::Video] + video_cost(engine, 3.0)
    );
    assert_eq!(
        with_added.by_capability[&Capability::Voice],
        after_edit.by_capability[&Capability::Voice]
    );
    assert_eq!(
        with_added.by_capability[&Capability::LipSync],
        after_edit.by_capability[&Capability::LipSync]
    );
    assert_eq!(env.load(id).shots()[1].id, added_id);

    // 3. Reordering changes nothing to the cost and keeps every id.
    let order_before: Vec<ShotId> = env.load(id).shots().iter().map(|s| s.id).collect();
    env.update(id, |s| s.shots.reverse()).await;
    let reversed: Vec<ShotId> = env.load(id).shots().iter().map(|s| s.id).collect();
    let mut expected = order_before.clone();
    expected.reverse();
    assert_eq!(reversed, expected);
    let reordered = engine.episode_estimate(env.series.id, id).await.unwrap();
    assert_eq!(reordered.by_capability, with_added.by_capability);
    assert_eq!(reordered.total, with_added.total);

    // 4. Deleting the shot with a line: the voice, the image, the video and the lip-sync go down.
    env.update(id, |s| s.shots.retain(|shot| shot.id != shots[3].id))
        .await;
    let deleted = engine.episode_estimate(env.series.id, id).await.unwrap();
    for capability in [
        Capability::Voice,
        Capability::Image,
        Capability::Video,
        Capability::LipSync,
    ] {
        assert!(
            deleted.by_capability[&capability] < reordered.by_capability[&capability],
            "{capability}"
        );
    }
    assert!(deleted.total < reordered.total);
    assert_eq!(env.load(id).shots().len(), 5);
}

#[tokio::test]
async fn the_estimate_without_series_music_and_before_the_script_includes_them() {
    let env = Env::build(false, 0).await;
    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    let estimate = env
        .engine
        .episode_estimate(env.series.id, created.episode.id)
        .await
        .unwrap();
    // No script yet and no job queued (no key): the script is still to pay, and there is no shot.
    assert!(estimate.by_capability[&Capability::Text] > UsdMicros::ZERO);
    for capability in [
        Capability::Voice,
        Capability::Image,
        Capability::Video,
        Capability::LipSync,
    ] {
        assert_eq!(
            estimate.by_capability[&capability],
            UsdMicros::ZERO,
            "{capability}"
        );
    }
    // No series music: a generated one is estimated for the longest target duration.
    assert_eq!(
        estimate.by_capability[&Capability::Music],
        catalog_estimate(
            &env.engine,
            Capability::Music,
            &EstimateInput::for_seconds(30.0)
        )
    );
    assert_eq!(
        estimate.total,
        estimate.by_capability.values().copied().sum()
    );
}

#[tokio::test]
async fn the_estimate_counts_what_is_left_to_do() {
    let env = Env::new().await;
    // Every element exists, current: nothing is left to pay except what is stale.
    let mut episode = env.fresh(TestEpisode::videos_ready(&env.series, 3).episode);
    episode.edit.music = Some(tc_domain::MusicTrack::new(MediaRef::Asset {
        path: AssetPath::new("media/series-music-01.mp3").unwrap(),
    }));
    env.store(&episode);
    let done = env
        .engine
        .episode_estimate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(done.total, UsdMicros::ZERO, "{:?}", done.by_capability);

    // A stale voice must be paid again, and so must the lip-sync that depends on it.
    let id = episode.id;
    env.engine
        .with_episode(env.series.id, id, |_, episode| {
            let shot = &mut episode.script.as_mut().unwrap().shots[0];
            shot.stale.voice = true;
            shot.stale.lipsync = true;
            Ok(())
        })
        .await
        .unwrap();
    let stale = env
        .engine
        .episode_estimate(env.series.id, id)
        .await
        .unwrap();
    assert!(stale.by_capability[&Capability::Voice] > UsdMicros::ZERO);
    assert!(stale.by_capability[&Capability::LipSync] > UsdMicros::ZERO);
    assert_eq!(stale.by_capability[&Capability::Image], UsdMicros::ZERO);
    assert_eq!(stale.by_capability[&Capability::Video], UsdMicros::ZERO);
}

// -------------------------------------------------- script_update: what the engine owns / refuses

#[tokio::test]
async fn an_update_keeps_the_takes_and_ignores_what_the_ui_sends_about_them() {
    let env = Env::new().await;
    let episode = env.fresh(TestEpisode::videos_ready(&env.series, 3).episode);
    env.store(&episode);
    env.engine
        .script_unlock(env.series.id, episode.id)
        .await
        .unwrap();
    let before = env.load(episode.id);

    let edited = env
        .update(episode.id, |script| {
            let shot = &mut script.shots[0];
            shot.takes = Default::default();
            shot.active = Default::default();
            shot.stale.voice = true;
            shot.trim.in_s = 9.0;
            shot.visual_description = "  Mr Lonely, de dos, face au rideau.  ".to_owned();
        })
        .await;

    // A shot with an id the engine does not know is a new shot: whatever it carries as takes is
    // ignored.
    let mut stranger = before.shots()[0].clone();
    stranger.id = ShotId::new();
    let stranger_id = stranger.id;
    assert!(!stranger.takes.voice.is_empty());
    let with_new = env
        .update(episode.id, |script| script.shots.push(stranger))
        .await;
    let new_shot = with_new.shot(stranger_id).unwrap();
    assert!(new_shot.takes.voice.is_empty() && new_shot.takes.keyframe.is_empty());
    assert!(new_shot.takes.video.is_empty() && new_shot.takes.lipsync.is_empty());
    assert_eq!(new_shot.active, Default::default());

    let (old, new) = (&before.shots()[0], &edited.shots()[0]);
    assert_eq!(new.takes, old.takes);
    assert_eq!(new.active, old.active);
    assert_eq!(new.trim, old.trim);
    assert!(!new.stale.voice, "only the engine sets the stale flags");
    assert_eq!(new.visual_description, "Mr Lonely, de dos, face au rideau.");
    // The keyframe depends on the description: it is flagged, the voice is not.
    assert!(new.stale.keyframe && new.stale.video && new.stale.lipsync);
}

#[tokio::test]
async fn an_update_in_another_stage_than_the_draft_is_locked() {
    let env = Env::new().await;
    // Idea: no script to edit yet.
    let idea = env.fresh(TestEpisode::idea(&env.series).episode);
    env.store(&idea);
    let error = env
        .engine
        .script_update(
            env.series.id,
            idea.id,
            Script::default(),
            Publication::default(),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);

    // Validated: locked (scenario 3), and the file is untouched.
    let episode = env.store_draft(3);
    env.engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();
    let before = env.load(episode.id);
    let error = env
        .try_update(episode.id, |s| {
            s.shots[0].visual_description = "autre".to_owned()
        })
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert_eq!(env.load(episode.id), before);
}

#[tokio::test]
async fn an_update_with_invalid_values_is_refused_and_nothing_is_written() {
    let env = Env::new().await;
    let episode = env.store_draft(3);
    let stranger = Character::new("Inconnu", "").id;

    let error = env
        .try_update(episode.id, |s| {
            s.shots[0].line.as_mut().unwrap().text = "x".repeat(401);
            s.shots[1].line.as_mut().unwrap().speaker = stranger;
            s.shots[2].visual_description = "   ".to_owned();
            s.shots[2].characters_present = vec![stranger];
        })
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    let found = violations(&error);
    for expected in [
        "script.shots[0].line.text",
        "script.shots[1].line.speaker",
        "script.shots[2].visualDescription",
        "script.shots[2].charactersPresent[0]",
    ] {
        assert!(
            found.iter().any(|(path, _)| path == expected),
            "{expected} in {found:?}"
        );
    }
    assert_eq!(env.load(episode.id), episode_without_touch(&env, &episode));

    // A set that is not in the series, a bad hashtag, a summary that is too long.
    let error = env
        .try_update(episode.id, |s| {
            s.shots[0].set_id = Some(tc_domain::SetId::new())
        })
        .await
        .unwrap_err();
    assert!(
        violations(&error)
            .iter()
            .any(|(p, c)| p == "script.shots[0].setId" && c == "setId.unknown")
    );

    let current = env.load(episode.id);
    let error = env
        .engine
        .script_update(
            env.series.id,
            episode.id,
            current.script.clone().unwrap(),
            Publication {
                caption: "ok".to_owned(),
                hashtags: vec!["sans-diese".to_owned()],
                ai_label_reminder: false,
            },
            Some("y".repeat(301)),
        )
        .await
        .unwrap_err();
    let found = violations(&error);
    assert!(found.contains(&(
        "publication.hashtags[0]".to_owned(),
        "hashtags.invalid".to_owned()
    )));
    assert!(found.contains(&("summary".to_owned(), "summary.tooLong".to_owned())));
    assert_eq!(env.load(episode.id).publication, episode.publication);
}

/// The episode as stored before the failed update (its `updatedAt` is the one of the file).
fn episode_without_touch(env: &Env, episode: &Episode) -> Episode {
    let mut stored = episode.clone();
    stored.updated_at = env.load(episode.id).updated_at;
    stored
}

#[tokio::test]
async fn the_summary_and_the_publication_are_editable() {
    let env = Env::new().await;
    let episode = env.store_draft(3);
    let current = env.load(episode.id);
    let publication = Publication {
        caption: "Nouvelle légende".to_owned(),
        hashtags: vec!["#un".to_owned(), "#deux".to_owned()],
        ai_label_reminder: false, // a reminder: it stays on
    };
    let updated = env
        .engine
        .script_update(
            env.series.id,
            episode.id,
            current.script.clone().unwrap(),
            publication,
            Some("  Un nouveau résumé.  ".to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(updated.summary, "Un nouveau résumé.");
    assert_eq!(updated.publication.caption, "Nouvelle légende");
    assert_eq!(updated.publication.hashtags, ["#un", "#deux"]);
    assert!(updated.publication.ai_label_reminder);
    assert_eq!(env.load(episode.id), updated);
    // Without a summary the previous one stays.
    let kept = env
        .engine
        .script_update(
            env.series.id,
            episode.id,
            updated.script.clone().unwrap(),
            updated.publication.clone(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(kept.summary, "Un nouveau résumé.");
}

#[tokio::test]
async fn the_duration_of_a_shot_follows_its_line() {
    let env = Env::new().await;
    let episode = env.store_draft(3); // line, line, silent
    let (lonely, bleu) = (env.series.characters[0].id, env.series.characters[1].id);

    let edited = env
        .update(episode.id, |script| {
            // Whatever the UI sends for the duration of a shot with a line is not used...
            script.shots[0].planned_duration_s = 42.0;
            // ...nor is it for a line that changes: the new text sets it.
            script.shots[1].line.as_mut().unwrap().text = "Court.".to_owned();
            script.shots[1].planned_duration_s = 42.0;
            // A silent shot is the user's to set.
            script.shots[2].planned_duration_s = 5.5;
            // A new shot with a line, and a new silent one.
            let mut spoken = Shot::new("Mr Lonely soupire.", Framing::Medium);
            spoken.characters_present = vec![lonely];
            spoken.line = Some(tc_domain::Line::new(lonely, "x".repeat(30), "las"));
            spoken.planned_duration_s = 1.0;
            let mut silent = Shot::new("La perruche attend.", Framing::Wide);
            silent.characters_present = vec![bleu];
            silent.planned_duration_s = 2.0;
            script.shots.push(spoken);
            script.shots.push(silent);
        })
        .await;
    let planned = |i: usize| edited.shots()[i].planned_duration_s;
    assert!((planned(0) - episode.shots()[0].planned_duration_s).abs() < 1e-4);
    assert!((planned(1) - (6.0 / 15.0 + 0.6)).abs() < 1e-4);
    assert!((planned(2) - 5.5).abs() < 1e-4);
    assert!((planned(3) - (30.0 / 15.0 + 0.6)).abs() < 1e-4);
    assert!((planned(4) - 2.0).abs() < 1e-4);

    // A line removed leaves a silent shot of the default length; a line added gets its estimate.
    let edited = env
        .update(episode.id, |script| {
            script.shots[0].line = None;
            script.shots[2].line = Some(tc_domain::Line::new(bleu, "y".repeat(45), "calme"));
            script.shots[2].characters_present = vec![bleu];
        })
        .await;
    assert!((edited.shots()[0].planned_duration_s - Shot::DEFAULT_SILENT_DURATION_S).abs() < 1e-4);
    assert!((edited.shots()[2].planned_duration_s - 3.6).abs() < 1e-4);
}

// ------------------------------------------------- US3 scenario 3: validate, freeze, unlock

#[tokio::test]
async fn validating_freezes_the_script_and_launches_the_next_step() {
    let env = Env::new().await;
    let hook = Arc::new(RecordingHook::default());
    env.engine
        .set_stage_hook(StageHook::ScriptValidated, hook.clone());
    let episode = env.store_draft(3);

    let validation = env
        .engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
    assert!(validation.next_step.is_ok());
    assert_eq!(env.load(episode.id).stage, EpisodeStage::ScriptValidated);
    assert_eq!(
        *hook.calls.lock().unwrap(),
        vec![(env.series.id, episode.id)]
    );

    // Frozen: the edit is refused, generating again too, validating twice too.
    let error = env
        .try_update(episode.id, |s| {
            s.shots[0].visual_description = "autre".to_owned()
        })
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    let error = env
        .engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert_eq!(
        hook.calls.lock().unwrap().len(),
        1,
        "the hook runs once per validation"
    );
}

#[tokio::test]
async fn validating_without_a_hook_is_enough() {
    let env = Env::new().await;
    // `register_pipeline_handlers` also registers the storyboard launch (T047): remove it.
    env.engine.clear_stage_hook(StageHook::ScriptValidated);
    let episode = env.store_draft(3);
    let validation = env
        .engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
    assert!(validation.next_step.is_ok());
}

#[tokio::test]
async fn a_failing_next_step_does_not_undo_the_validation() {
    let env = Env::new().await;
    let hook = Arc::new(RecordingHook {
        fail: true,
        ..RecordingHook::default()
    });
    env.engine
        .set_stage_hook(StageHook::ScriptValidated, hook.clone());
    let episode = env.store_draft(3);

    let validation = env
        .engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
    let error = validation.next_step.unwrap_err();
    assert_eq!(error.i18n_key, "errors.test");
    assert_eq!(env.load(episode.id).stage, EpisodeStage::ScriptValidated);
}

#[tokio::test]
async fn a_script_must_have_a_shot_and_be_valid_to_be_validated() {
    let env = Env::new().await;
    let hook = Arc::new(RecordingHook::default());
    env.engine
        .set_stage_hook(StageHook::ScriptValidated, hook.clone());

    // No script at all (stage Idea): the stage refuses.
    let idea = env.fresh(TestEpisode::idea(&env.series).episode);
    env.store(&idea);
    let error = env
        .engine
        .script_validate(env.series.id, idea.id)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);

    // A draft emptied by the user.
    let episode = env.store_draft(3);
    env.update(episode.id, |s| s.shots.clear()).await;
    let error = env
        .engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert!(
        violations(&error)
            .iter()
            .any(|(path, _)| path == "script.shots")
    );

    // A draft that was damaged outside of the engine (hand edit): the violations are listed.
    let broken = env.store_draft(3);
    env.engine
        .with_episode(env.series.id, broken.id, |_, episode| {
            episode.script.as_mut().unwrap().shots[0].visual_description = String::new();
            Ok(())
        })
        .await
        .unwrap();
    let error = env
        .engine
        .script_validate(env.series.id, broken.id)
        .await
        .unwrap_err();
    assert!(
        violations(&error)
            .iter()
            .any(|(path, _)| path == "script.shots[0].visualDescription")
    );
    assert_eq!(env.load(broken.id).stage, EpisodeStage::ScriptDraft);
    assert!(
        hook.calls.lock().unwrap().is_empty(),
        "nothing was launched"
    );
}

#[tokio::test]
async fn unlocking_reopens_the_script_and_edits_flag_what_must_be_regenerated() {
    let env = Env::new().await;
    // Every element of three shots exists: line / line / silent.
    let episode = env.fresh(TestEpisode::videos_ready(&env.series, 3).episode);
    env.store(&episode);
    let id = episode.id;
    let before = env.load(id);
    assert!(before.shots().iter().all(|s| s.stale == Default::default()));

    let unlocked = env.engine.script_unlock(env.series.id, id).await.unwrap();
    assert_eq!(unlocked.stage, EpisodeStage::ScriptDraft);
    // Unlocking alone flags nothing and keeps every take.
    assert_eq!(unlocked.shots(), before.shots());
    // Unlocking a draft is refused.
    let error = env
        .engine
        .script_unlock(env.series.id, id)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);

    // 0: another line; 1: another picture; 2: another camera move (silent shot).
    let edited = env
        .update(id, |s| {
            s.shots[0].line.as_mut().unwrap().text = "Un tout autre texte, plus court.".to_owned();
            s.shots[1].visual_description =
                "Bleu, de profil, sur le dossier du fauteuil.".to_owned();
            s.shots[2].camera_motion = Some("zoom arrière lent".to_owned());
        })
        .await;
    let flags = |i: usize| {
        let stale = edited.shots()[i].stale;
        (stale.voice, stale.keyframe, stale.video, stale.lipsync)
    };
    assert_eq!(
        flags(0),
        (true, false, false, true),
        "line: voice and lip-sync"
    );
    assert_eq!(
        flags(1),
        (false, true, true, true),
        "picture: image, video and lip-sync"
    );
    assert_eq!(
        flags(2),
        (false, false, true, false),
        "camera move of a silent shot: video only"
    );
    // The takes are all still there, nothing is regenerated.
    assert_eq!(edited.shots()[0].takes, before.shots()[0].takes,);
    assert!(env.jobs_of(id).is_empty());

    // An edit that changes nothing flags nothing more, and a flag is never cleared by an edit.
    let again = env.update(id, |_| {}).await;
    for i in 0..3 {
        assert_eq!(again.shots()[i].stale, edited.shots()[i].stale);
    }
    // The estimate now asks to pay again for exactly what is flagged.
    let estimate = env
        .engine
        .episode_estimate(env.series.id, id)
        .await
        .unwrap();
    assert!(estimate.by_capability[&Capability::Voice] > UsdMicros::ZERO);
    assert!(estimate.by_capability[&Capability::Image] > UsdMicros::ZERO);
    assert!(estimate.by_capability[&Capability::Video] > UsdMicros::ZERO);
    assert!(estimate.by_capability[&Capability::LipSync] > UsdMicros::ZERO);
}

#[tokio::test]
async fn an_element_that_was_never_generated_is_missing_not_stale() {
    let env = Env::new().await;
    // After the storyboard: voices and key images exist, the videos and lip-syncs do not.
    let episode = env.fresh(TestEpisode::storyboard_ready(&env.series, 3).episode);
    env.store(&episode);
    env.engine
        .script_unlock(env.series.id, episode.id)
        .await
        .unwrap();

    let edited = env
        .update(episode.id, |s| {
            s.shots[0].visual_description = "Un autre plan.".to_owned()
        })
        .await;
    let stale = edited.shots()[0].stale;
    assert!(stale.keyframe, "the key image exists and is out of date");
    assert!(
        !stale.video && !stale.lipsync,
        "no video, no lip-sync: nothing to regenerate yet"
    );
    assert!(edited.shots()[0].takes.video.is_empty());
    assert!(edited.shots()[0].takes_of(TakeKind::Keyframe).len() == 1);
}

// ------------------------------------------------------- US3 scenario 4: lines that are too long

#[tokio::test]
async fn a_line_too_long_for_one_shot_is_flagged_when_generated_and_when_edited() {
    let env = Env::new().await;
    // The model writes a 200 characters line (13.9 s): kept, flagged.
    let long: String = "Et là, le téléphone rose se met à sonner si fort que tout l'immeuble tremble, \
                        que le fauteuil orange tressaute, et que la perruche, imperturbable, en profite \
                        pour commenter. Vraiment."
        .to_owned();
    assert!(
        chars(&long) > 150 && chars(&long) <= 400,
        "{}",
        chars(&long)
    );
    let mut answer = model_script(&env.series);
    answer["shots"][3]["line"]["text"] = json!(long);
    env.mocks.mount_openrouter_chat_json(answer).await;

    let created = env
        .engine
        .episode_create(env.series.id, env.draft())
        .await
        .unwrap();
    let episode = env.wait_for_script(created.episode.id).await;
    let long_shot = episode.shots()[3].clone();
    assert_eq!(long_shot.line.as_ref().unwrap().text, long);

    let warnings = env
        .engine
        .script_warnings(env.series.id, episode.id)
        .unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    match &warnings[0] {
        tc_engine::prompts::ScriptWarning::LineTooLong {
            shot_id,
            shot_index,
            estimated_duration_s,
        } => {
            assert_eq!((*shot_id, *shot_index), (long_shot.id, 3));
            assert!(*estimated_duration_s > 10.0, "{estimated_duration_s}");
        }
        other => panic!("{other:?}"),
    }

    // The user shortens it: the warning goes away; makes it long again: it comes back.
    env.update(episode.id, |s| {
        s.shots[3].line.as_mut().unwrap().text =
            "Le téléphone sonne. Personne ne décroche.".to_owned();
    })
    .await;
    assert!(
        env.engine
            .script_warnings(env.series.id, episode.id)
            .unwrap()
            .is_empty()
    );
    env.update(episode.id, |s| {
        s.shots[1].line.as_mut().unwrap().text = long.clone()
    })
    .await;
    let warnings = env
        .engine
        .script_warnings(env.series.id, episode.id)
        .unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(matches!(
        &warnings[0],
        tc_engine::prompts::ScriptWarning::LineTooLong { shot_index: 1, .. }
    ));

    // A flagged script can still be validated: the warning is advice, not an error.
    let validation = env
        .engine
        .script_validate(env.series.id, episode.id)
        .await
        .unwrap();
    assert_eq!(validation.episode.stage, EpisodeStage::ScriptValidated);
}
