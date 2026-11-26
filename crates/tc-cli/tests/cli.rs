//! T062: the `toon` command line (US6, FR-039, contracts/cli.md).
//!
//! Every test spawns the real `toon` binary (assert_cmd) against a temporary workspace, with the
//! in-memory secret store (`TOON_SECRET_STORE=memory`, keys from `TOON_TEST_KEY_*`) and the three
//! fake provider servers of the test kit (`TOON_*_BASE_URL`): **no paid call is possible**.
//! The renders are real (ffmpeg), checked with ffprobe.
//!
//! Written before the implementation.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use assert_cmd::Command;
use serde_json::{Value, json};
use tc_domain::{CharacterId, EpisodeId, EpisodeStage, Series, SeriesId, UsdMicros};
use tc_render::probe::{locate, probe};
use tc_store::Db;
use tc_store::db::NewLedgerEntry;
use tc_testkit::audit::{secrets_audit, test_keys};
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::media::{AudioFormat, make_audio, make_png, make_video};
use tc_testkit::mock::tts_with_timestamps_body;
use tc_testkit::mock::{MockProvider, MockProviders};
use tc_testkit::require_ffmpeg;
use wiremock::matchers::{body_partial_json, header_exists, method, path, path_regex};
use wiremock::{Mock, ResponseTemplate};

/// The exit codes of contracts/cli.md.
const OK: i32 = 0;
const USAGE: i32 = 1;
const BUSINESS: i32 = 2;
const PROVIDER: i32 = 3;
const FFMPEG: i32 = 4;

/// The endpoints of the default models of the catalog (fal), where the fake queue answers.
const IMAGE_ENDPOINT: &str = "fal-ai/nano-banana-pro/edit";
const VIDEO_ENDPOINT: &str = "kling/v4/image-to-video";
const LIPSYNC_ENDPOINT: &str = "fal-ai/kling-video/lipsync/audio-to-video";

// ------------------------------------------------------------------------------------ helpers

/// A temporary workspace, the fake providers, and a way to run `toon` against both.
struct Env {
    tmp: tempfile::TempDir,
    mocks: MockProviders,
}

impl Env {
    async fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
            mocks: MockProviders::start().await,
        }
    }

    fn workspace(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }

    /// Writes the sample series (with its media) where the store expects it.
    fn add_series(&self) -> TestSeries {
        let series = TestSeries::mr_lonely();
        let dir = self.workspace().join("series").join(series.folder_name());
        series.write_to(&dir).unwrap();
        series
    }

    /// Writes `episode` (with its media) in the folder of `series`; returns the folder.
    fn add_episode(&self, series: &TestSeries, episode: &TestEpisode) -> PathBuf {
        let dir = self
            .workspace()
            .join("series")
            .join(series.folder_name())
            .join("episodes")
            .join(episode.folder_name());
        episode.write_to(&dir).unwrap();
        dir
    }

    /// `toon --workspace <ws> <args>` with the test environment: memory secret store holding the
    /// three fake keys, the fake servers, fast polling, the bundled fonts.
    fn toon(&self, args: &[&str]) -> Command {
        let mut command = Command::cargo_bin("toon").unwrap();
        command
            .arg("--workspace")
            .arg(self.workspace())
            .args(args)
            .env_remove("RUST_LOG")
            .env("TOON_SECRET_STORE", "memory")
            .env("TOON_JOB_POLL_MS", "20")
            .env("TOON_FONTS_DIR", fonts_dir())
            .envs(test_keys().env_pairs())
            .envs(self.mocks.env_vars())
            .timeout(Duration::from_secs(120));
        command
    }

    /// The same, without any API key.
    fn toon_without_keys(&self, args: &[&str]) -> Command {
        let mut command = Command::cargo_bin("toon").unwrap();
        command
            .arg("--workspace")
            .arg(self.workspace())
            .args(args)
            .env_remove("RUST_LOG")
            .env("TOON_SECRET_STORE", "memory")
            .env("TOON_JOB_POLL_MS", "20")
            .envs(self.mocks.env_vars())
            .timeout(Duration::from_secs(120));
        command
    }

    /// Makes the fake services able to serve the whole pipeline of `episode`: a voice per line
    /// (OpenRouter is not needed once the script exists), key images, silent and lip-synced
    /// clips.
    async fn mount_media_services(&self, episode: &TestEpisode) {
        let media = self.tmp.path().join("fake-media");
        fs::create_dir_all(&media).unwrap();
        let elevenlabs = self.mocks.server(MockProvider::ElevenLabs);
        for (index, shot) in episode.episode.shots().iter().enumerate() {
            let Some(line) = &shot.line else { continue };
            let voice = make_audio(&media, &format!("voice-{index}"), 1.5, AudioFormat::Mp3);
            let audio = fs::read(voice).unwrap();
            Mock::given(method("POST"))
                .and(path_regex(r"^/v1/text-to-speech/[^/]+/with-timestamps$"))
                .and(header_exists("xi-api-key"))
                .and(body_partial_json(json!({ "text": line.text })))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(tts_with_timestamps_body(&audio, &line.text)),
                )
                .mount(elevenlabs)
                .await;
        }
        self.mocks.mount_fal_upload_ok().await;
        let picture = make_png(&media, "picture", 360, 640, [200, 60, 90]);
        let silent = make_video(&media, "silent", 3.0, 360, 640, false);
        let synced = make_video(&media, "synced", 3.0, 360, 640, true);
        self.mocks
            .mount_media_file("/out/picture.png", fs::read(picture).unwrap())
            .await;
        self.mocks
            .mount_media_file("/out/silent.mp4", fs::read(silent).unwrap())
            .await;
        self.mocks
            .mount_media_file("/out/synced.mp4", fs::read(synced).unwrap())
            .await;
        let image = json!({"images": [{"url": self.mocks.media_url("/out/picture.png")}]});
        let clip = json!({"video": {"url": self.mocks.media_url("/out/silent.mp4")}});
        let lipsync = json!({"video": {"url": self.mocks.media_url("/out/synced.mp4")}});
        self.mocks
            .mount_fal_queue_success(IMAGE_ENDPOINT, image)
            .await;
        self.mocks
            .mount_fal_queue_success(VIDEO_ENDPOINT, clip)
            .await;
        self.mocks
            .mount_fal_queue_success(LIPSYNC_ENDPOINT, lipsync)
            .await;
    }

    /// How many generations were submitted to the fal queue endpoint.
    async fn fal_submits(&self, endpoint: &str) -> usize {
        self.mocks
            .received_count(MockProvider::Fal, "POST", &format!("^/{endpoint}$"))
            .await
    }

    /// How many requests reached the fake servers, all of them.
    async fn requests_received(&self) -> usize {
        let mut total = 0;
        for provider in MockProvider::ALL {
            total += self
                .mocks
                .server(provider)
                .received_requests()
                .await
                .expect("request recording is enabled")
                .len();
        }
        total
    }

    fn episode_json(&self, series: &TestSeries, episode: &TestEpisode) -> Value {
        let path = self
            .workspace()
            .join("series")
            .join(series.folder_name())
            .join("episodes")
            .join(episode.folder_name())
            .join("episode.json");
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }
}

/// The bundled fonts of the application.
fn fonts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/resources/fonts")
}

/// Runs the command without blocking the runtime that serves the fake servers.
async fn run(mut command: Command) -> Output {
    tokio::task::spawn_blocking(move || command.output().expect("toon could not be started"))
        .await
        .unwrap()
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("toon was killed by a signal")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The JSON printed by `--json`; fails with the whole output when it is not JSON.
fn json_of(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}\nstderr: {}",
            stdout(output),
            stderr(output)
        )
    })
}

/// No fake API key appears in what the program printed.
fn assert_no_key_printed(output: &Output) {
    let printed = format!("{}{}", stdout(output), stderr(output));
    for key in test_keys().all() {
        assert!(!printed.contains(key), "a key was printed: {printed}");
    }
}

fn ids(series: &TestSeries, episode: &TestEpisode) -> (String, String) {
    (series.series.id.to_string(), episode.episode.id.to_string())
}

/// The script the mocked model answers (shape of `contracts/script.schema.json`): four shots,
/// one of them silent, written for the cast of `series`.
fn model_script(series: &Series) -> Value {
    let (lonely, bleu) = (series.characters[0].id, series.characters[1].id);
    let salon = series.sets[0].id;
    let shot = |description: &str, framing: &str, present: &[CharacterId], line: Value| {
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
    let say = |who: CharacterId, text: &str, emotion: &str| json!({"speakerId": who, "text": text, "emotion": emotion, "offScreen": false});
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
            shot("Mr Lonely lève l'index vers la perruche.", "OverShoulder", &[lonely, bleu],
                say(lonely, "Chut, Bleu. Le silence, c'est mon dernier ami.", "mélancolique")),
        ],
        "publication": {
            "caption": "Quand ton téléphone rose est ton seul ami",
            "hashtags": ["#MrLonely", "#humour", "#dessinanime"],
        },
    })
}

// -------------------------------------------------------------------------------------- doctor

#[tokio::test]
async fn doctor_reports_ffmpeg_keychain_workspace_and_catalog() {
    require_ffmpeg!();
    let env = Env::new().await;
    // A workspace that does not exist yet is reported, not created.
    let output = run(env.toon(&["--json", "doctor"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    assert_eq!(json_of(&output)["workspace"]["lock"]["state"], "none");
    assert!(!env.workspace().exists());

    fs::create_dir_all(env.workspace()).unwrap();
    let output = run(env.toon(&["--json", "doctor"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["ffmpeg"]["found"], true);
    assert_eq!(report["ffmpeg"]["libass"], true);
    assert!(
        report["ffmpeg"]["version"]
            .as_str()
            .is_some_and(|v| !v.is_empty())
    );
    assert!(report["ffmpeg"]["ffmpeg"].is_string());
    assert!(report["ffmpeg"]["ffprobe"].is_string());
    assert_eq!(report["keychain"]["backend"], "memory");
    assert_eq!(report["keychain"]["available"], true);
    assert_eq!(
        report["workspace"]["path"],
        env.workspace().display().to_string()
    );
    assert_eq!(report["workspace"]["lock"]["state"], "free");
    assert_eq!(report["catalog"]["warnings"], 0);
    assert!(report["catalog"]["models"].as_u64().unwrap() > 0);
    assert_no_key_printed(&output);
}

#[tokio::test]
async fn doctor_prints_a_readable_report_by_default() {
    require_ffmpeg!();
    let env = Env::new().await;
    let output = run(env.toon(&["doctor"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let text = stdout(&output);
    for expected in [
        "ffmpeg",
        "ffprobe",
        "libass",
        "keychain",
        "workspace",
        "catalog",
    ] {
        assert!(text.contains(expected), "no `{expected}` in:\n{text}");
    }
}

#[tokio::test]
async fn doctor_exits_4_when_ffmpeg_is_missing() {
    let env = Env::new().await;
    let empty = tempfile::tempdir().unwrap();
    let mut command = env.toon(&["--json", "doctor"]);
    command.env("PATH", empty.path());
    let output = run(command).await;
    assert_eq!(code(&output), FFMPEG, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["ok"], false);
    assert_eq!(report["ffmpeg"]["found"], false);
    assert!(
        report["ffmpeg"]["error"]
            .as_str()
            .is_some_and(|e| !e.is_empty())
    );
}

#[tokio::test]
async fn doctor_shows_that_another_instance_holds_the_workspace() {
    require_ffmpeg!();
    let env = Env::new().await;
    fs::create_dir_all(env.workspace()).unwrap();
    // The lock of a live process: this test.
    fs::write(
        env.workspace().join("workspace.lock"),
        std::process::id().to_string(),
    )
    .unwrap();
    let output = run(env.toon(&["--json", "doctor"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["workspace"]["lock"]["state"], "held", "{report}");
    assert_eq!(
        report["workspace"]["lock"]["pid"],
        u64::from(std::process::id())
    );
}

// -------------------------------------------------------------------------------------- catalog

#[tokio::test]
async fn catalog_list_shows_every_model_with_its_price() {
    let env = Env::new().await;
    let output = run(env.toon(&["--json", "catalog", "list"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let listing = json_of(&output);
    let models = listing["models"].as_array().unwrap();
    assert!(!models.is_empty());
    for model in models {
        for field in ["provider", "model", "capability", "price"] {
            assert!(
                model[field].as_str().is_some_and(|v| !v.is_empty()),
                "no {field} in {model}"
            );
        }
    }
    let providers: Vec<&str> = models
        .iter()
        .map(|m| m["provider"].as_str().unwrap())
        .collect();
    for expected in ["fal", "openrouter", "elevenlabs"] {
        assert!(providers.contains(&expected), "no {expected} model");
    }

    // The table form has a header and a line per model.
    let output = run(env.toon(&["catalog", "list"])).await;
    assert_eq!(code(&output), OK);
    let text = stdout(&output);
    let first = text.lines().next().unwrap().to_uppercase();
    for column in ["PROVIDER", "MODEL", "CAPABILITY", "PRICE"] {
        assert!(first.contains(column), "no {column} column in: {first}");
    }
    assert!(text.lines().count() > models.len());
}

#[tokio::test]
async fn catalog_list_filters_by_capability() {
    let env = Env::new().await;
    let output = run(env.toon(&["--json", "catalog", "list", "--capability", "Video"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let models = json_of(&output)["models"].as_array().unwrap().clone();
    assert!(!models.is_empty());
    assert!(models.iter().all(|m| m["capability"] == "Video"));

    // Case does not matter.
    let output = run(env.toon(&["--json", "catalog", "list", "--capability", "lipsync"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let models = json_of(&output)["models"].as_array().unwrap().clone();
    assert!(!models.is_empty());
    assert!(models.iter().all(|m| m["capability"] == "LipSync"));

    let output = run(env.toon(&["catalog", "list", "--capability", "teleportation"])).await;
    assert_eq!(code(&output), USAGE);
}

#[tokio::test]
async fn catalog_list_shows_the_models_of_the_workspace_override_and_warns_about_bad_ones() {
    let env = Env::new().await;
    fs::create_dir_all(env.workspace()).unwrap();
    let override_file = json!({
        "catalogVersion": 1,
        "models": [
            {
                "provider": "fal", "modelId": "acme/fictional-video", "capability": "Video",
                "displayName": "Fictional video",
                "pricing": { "kind": "PerSecond", "usdMicrosPerSecond": 123456 }
            },
            {
                "provider": "fal", "modelId": "acme/broken", "capability": "Video",
                "displayName": "Broken",
                "pricing": { "kind": "PerSecond", "usdMicrosPerSecond": -5 }
            }
        ]
    });
    fs::write(
        env.workspace().join("catalog.override.json"),
        override_file.to_string(),
    )
    .unwrap();
    let output = run(env.toon(&["--json", "catalog", "list"])).await;
    // A bad entry is a warning, never a crash.
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let listing = json_of(&output);
    let models = listing["models"].as_array().unwrap();
    assert!(models.iter().any(|m| m["model"] == "acme/fictional-video"));
    assert!(!models.iter().any(|m| m["model"] == "acme/broken"));
    let warnings = listing["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0]["entry"]
            .as_str()
            .unwrap()
            .contains("acme/broken")
    );
}

/// The embedded catalog as JSON, to derive test files from.
fn embedded_catalog() -> Value {
    serde_json::from_str(
        &fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog/models.json"),
        )
        .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn catalog_check_accepts_a_valid_file() {
    let env = Env::new().await;
    let file = env.tmp.path().join("catalog.json");
    fs::write(&file, embedded_catalog().to_string()).unwrap();
    let output = run(env.toon(&["--json", "catalog", "check", file.to_str().unwrap()])).await;
    assert_eq!(code(&output), OK, "{}{}", stdout(&output), stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["ok"], true);
    assert_eq!(report["warnings"], json!([]));
    assert!(report["models"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn catalog_check_lists_the_ignored_entries_and_exits_2() {
    let env = Env::new().await;
    let mut catalog = embedded_catalog();
    catalog["models"].as_array_mut().unwrap().push(json!({
        "provider": "fal", "modelId": "acme/negative", "capability": "Video",
        "displayName": "Negative price",
        "pricing": { "kind": "PerSecond", "usdMicrosPerSecond": -1 }
    }));
    catalog["models"].as_array_mut().unwrap().push(json!({
        "provider": "fal", "modelId": "acme/odd", "capability": "Teleportation",
        "displayName": "Unknown capability",
        "pricing": { "kind": "PerSecond", "usdMicrosPerSecond": 1 }
    }));
    let file = env.tmp.path().join("bad.json");
    fs::write(&file, catalog.to_string()).unwrap();

    let output = run(env.toon(&["--json", "catalog", "check", file.to_str().unwrap()])).await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["ok"], false);
    let warnings = report["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    let entries: Vec<&str> = warnings
        .iter()
        .map(|w| w["entry"].as_str().unwrap())
        .collect();
    assert!(entries.iter().any(|e| e.contains("acme/negative")));
    assert!(entries.iter().any(|e| e.contains("acme/odd")));

    // The human form says why too.
    let output = run(env.toon(&["catalog", "check", file.to_str().unwrap()])).await;
    assert_eq!(code(&output), BUSINESS);
    let text = stdout(&output);
    assert!(
        text.contains("acme/negative") && text.contains("acme/odd"),
        "{text}"
    );
}

#[tokio::test]
async fn catalog_check_rejects_a_file_that_is_not_json_or_does_not_exist() {
    let env = Env::new().await;
    let broken = env.tmp.path().join("broken.json");
    fs::write(&broken, "{ this is not json").unwrap();
    let output = run(env.toon(&["catalog", "check", broken.to_str().unwrap()])).await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));

    let missing = env.tmp.path().join("nowhere.json");
    let output = run(env.toon(&["catalog", "check", missing.to_str().unwrap()])).await;
    assert_eq!(code(&output), USAGE, "{}", stderr(&output));
}

#[tokio::test]
async fn catalog_check_without_a_file_checks_the_embedded_catalog_and_the_override() {
    let env = Env::new().await;
    let output = run(env.toon(&["--json", "catalog", "check"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    assert_eq!(json_of(&output)["ok"], true);

    fs::create_dir_all(env.workspace()).unwrap();
    fs::write(env.workspace().join("catalog.override.json"), "[]").unwrap();
    let output = run(env.toon(&["--json", "catalog", "check"])).await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));
}

// ------------------------------------------------------------------------- estimate and ledger

#[tokio::test]
async fn estimate_prints_what_the_rest_of_the_episode_costs() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::script_draft(&series.series, 3);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon(&["--json", "estimate", &series_id, &episode_id])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["episodeId"], episode_id.as_str());
    let by_capability = report["byCapability"].as_object().unwrap();
    let sum: i64 = by_capability.values().map(|v| v.as_i64().unwrap()).sum();
    assert_eq!(report["total"].as_i64().unwrap(), sum);
    assert!(
        sum > 0,
        "a script draft still has voices, images, videos to pay"
    );
    assert_eq!(report["spent"], 0);
    assert_eq!(report["reserved"], 0);
    assert_eq!(report["cap"], UsdMicros::from_dollars(25).micros());
    assert_eq!(
        report["remaining"].as_i64().unwrap(),
        UsdMicros::from_dollars(25).micros() - sum
    );

    let output = run(env.toon(&["estimate", &series_id, &episode_id])).await;
    assert_eq!(code(&output), OK);
    let text = stdout(&output);
    for expected in ["Video", "Voice", "total", "cap"] {
        assert!(text.contains(expected), "no `{expected}` in:\n{text}");
    }
    assert_eq!(
        env.requests_received().await,
        0,
        "an estimate calls nothing"
    );
}

#[tokio::test]
async fn ledger_sums_the_spending_of_the_episode() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::videos_ready(&series.series, 2);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    // Three rows written by "an earlier run".
    fs::create_dir_all(env.workspace()).unwrap();
    {
        let db = Db::open(&env.workspace().join("toon.db")).unwrap();
        let row = |capability: &str, provider: &str, estimated: i64, actual: Option<i64>| {
            NewLedgerEntry {
                job_id: tc_domain::JobId::new(),
                episode_id: episode.episode.id,
                series_id: series.series.id,
                capability: capability.parse().unwrap(),
                provider: tc_domain::ProviderId::new(provider).unwrap(),
                model: "some/model".to_owned(),
                estimated: UsdMicros::new(estimated),
                actual: actual.map(UsdMicros::new),
                created_at: tc_domain::now(),
            }
        };
        db.insert_entry(&row("Voice", "elevenlabs", 20_000, Some(18_000)))
            .unwrap();
        db.insert_entry(&row("Image", "fal", 150_000, None))
            .unwrap();
        db.insert_entry(&row("Video", "fal", 500_000, Some(550_000)))
            .unwrap();
    }

    // The episode id alone is enough: the series is found.
    let output = run(env.toon(&["--json", "ledger", &episode_id])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["seriesId"], series_id.as_str());
    assert_eq!(report["episodeId"], episode_id.as_str());
    assert_eq!(report["entries"].as_array().unwrap().len(), 3);
    assert_eq!(report["totalEstimated"], 670_000);
    // Actual when known, else the estimate: 18 000 + 150 000 + 550 000.
    assert_eq!(report["totalActualOrEstimated"], 718_000);
    assert_eq!(
        report["byCapability"]["Video"]["actualOrEstimated"],
        550_000
    );
    assert_eq!(report["byProvider"]["fal"]["count"], 2);
    let lines: i64 = report["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            e["actual"]
                .as_i64()
                .unwrap_or_else(|| e["estimated"].as_i64().unwrap())
        })
        .sum();
    assert_eq!(lines, 718_000, "the total is the sum of the lines");

    let output = run(env.toon(&["ledger", &episode_id])).await;
    assert_eq!(code(&output), OK);
    let text = stdout(&output);
    for expected in ["Voice", "Image", "Video", "total"] {
        assert!(text.contains(expected), "no `{expected}` in:\n{text}");
    }
}

#[tokio::test]
async fn ledger_of_an_episode_that_does_not_exist_is_a_usage_error() {
    let env = Env::new().await;
    let output = run(env.toon(&["ledger", &EpisodeId::new().to_string()])).await;
    assert_eq!(code(&output), USAGE, "{}", stderr(&output));
    assert!(stderr(&output).contains("not found"), "{}", stderr(&output));
}

// --------------------------------------------------------------------------------------- render

#[tokio::test]
async fn render_exports_the_active_takes_without_calling_any_provider() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::videos_ready(&series.series, 3);
    let episode_dir = env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);
    let out = env.tmp.path().join("out").join("ep.mp4");

    let output = run(env.toon(&[
        "--json",
        "render",
        &series_id,
        &episode_id,
        "--out",
        out.to_str().unwrap(),
    ]))
    .await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["profile"], "export");

    // The video was copied where asked, and the export is complete in the episode folder.
    assert_eq!(report["out"], out.display().to_string());
    assert!(out.is_file());
    let exported = PathBuf::from(report["video"].as_str().unwrap());
    assert!(
        exported.starts_with(episode_dir.join("exports")),
        "{exported:?}"
    );
    assert!(exported.is_file());
    let export_dir = exported.parent().unwrap();
    assert!(export_dir.join("cover.png").is_file());
    assert!(export_dir.join("publication.txt").is_file());
    assert_eq!(
        PathBuf::from(report["cover"].as_str().unwrap()),
        export_dir.join("cover.png")
    );
    assert_eq!(
        PathBuf::from(report["publication"].as_str().unwrap()),
        export_dir.join("publication.txt")
    );

    // 1080x1920, H.264 + AAC.
    let tools = locate(None).await.unwrap();
    let info = probe(&tools, &out).await.unwrap();
    assert_eq!(info.meta.width, Some(1080));
    assert_eq!(info.meta.height, Some(1920));
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));

    // The export moved the episode on, and nothing was bought.
    assert_eq!(
        env.episode_json(&series, &episode)["stage"],
        json!(EpisodeStage::Exported)
    );
    assert_eq!(
        env.requests_received().await,
        0,
        "a render calls no service"
    );
    assert_no_key_printed(&output);
    assert!(
        stderr(&output).to_lowercase().contains("render"),
        "progress goes to stderr: {}",
        stderr(&output)
    );
}

#[tokio::test]
async fn render_preview_makes_the_small_fast_video_and_keeps_the_stage() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::videos_ready(&series.series, 2);
    let episode_dir = env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon(&["--json", "render", &series_id, &episode_id, "--preview"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["profile"], "preview");
    let video = PathBuf::from(report["video"].as_str().unwrap());
    assert_eq!(video, episode_dir.join("render").join("preview.mp4"));
    let tools = locate(None).await.unwrap();
    let info = probe(&tools, &video).await.unwrap();
    assert_eq!(info.meta.width, Some(540));
    assert_eq!(info.meta.height, Some(960));
    assert_eq!(
        env.episode_json(&series, &episode)["stage"],
        json!(EpisodeStage::Assembly)
    );
    // No export folder was made.
    let exports = episode_dir.join("exports");
    assert!(!exports.exists() || fs::read_dir(exports).unwrap().next().is_none());
    assert_eq!(env.requests_received().await, 0);
}

#[tokio::test]
async fn render_of_an_episode_that_is_not_assembled_exits_2() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::script_draft(&series.series, 3);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon(&["--json", "render", &series_id, &episode_id])).await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));
    let error = json_of(&output)["error"].clone();
    assert_eq!(error["kind"], "StageLocked", "{error}");
    assert_eq!(env.requests_received().await, 0);
}

#[tokio::test]
async fn render_exits_2_when_a_shot_has_no_final_video() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let mut episode = TestEpisode::videos_ready(&series.series, 3);
    {
        let shot = &mut episode.episode.script.as_mut().unwrap().shots[1];
        shot.active.video = None;
        shot.active.lipsync = None;
    }
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon(&["--json", "render", &series_id, &episode_id])).await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));
    let error = json_of(&output)["error"].clone();
    assert_eq!(error["i18nKey"], "errors.timeline.missingVideo", "{error}");
    assert_eq!(error["params"]["shotIndex"], 1);
    assert_eq!(env.requests_received().await, 0);

    // The human form names the problem on stderr.
    let output = run(env.toon(&["render", &series_id, &episode_id])).await;
    assert_eq!(code(&output), BUSINESS);
    assert!(stderr(&output).contains("video"), "{}", stderr(&output));
}

#[tokio::test]
async fn render_exits_4_when_ffmpeg_is_missing() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::videos_ready(&series.series, 2);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let empty = tempfile::tempdir().unwrap();
    let mut command = env.toon(&["--json", "render", &series_id, &episode_id]);
    command.env("PATH", empty.path());
    let output = run(command).await;
    assert_eq!(code(&output), FFMPEG, "{}", stderr(&output));
    assert_eq!(json_of(&output)["error"]["kind"], "FfmpegMissing");
}

// ------------------------------------------------------------------------------------------ run

#[tokio::test]
async fn run_until_script_writes_the_script_with_the_mocked_model() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::idea(&series.series);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);
    env.mocks
        .mount_openrouter_chat_json(model_script(&series.series))
        .await;

    let output = run(env.toon(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "script",
    ]))
    .await;
    assert_eq!(code(&output), OK, "{}{}", stdout(&output), stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["stage"], "ScriptDraft");
    assert_eq!(report["reached"], true);
    assert_eq!(report["pause"], Value::Null);
    assert!(report["spent"].as_i64().unwrap() > 0);

    let saved = env.episode_json(&series, &episode);
    assert_eq!(saved["stage"], "ScriptDraft");
    assert_eq!(saved["script"]["shots"].as_array().unwrap().len(), 4);
    assert_eq!(
        env.mocks
            .received_count(MockProvider::OpenRouter, "POST", "/chat/completions$")
            .await,
        1,
        "the script is paid once"
    );

    // Nothing leaked into the workspace or the output (SC-006).
    assert_no_key_printed(&output);
    secrets_audit(&env.workspace(), &test_keys().all()).unwrap();

    // Running it again does not pay again: the script is already there.
    let output = run(env.toon(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "script",
    ]))
    .await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    assert_eq!(json_of(&output)["reached"], true);
    assert_eq!(
        env.mocks
            .received_count(MockProvider::OpenRouter, "POST", "/chat/completions$")
            .await,
        1
    );
}

#[tokio::test]
async fn run_until_storyboard_without_yes_stops_at_the_script_validation() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::script_draft(&series.series, 3);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon(&["run", &series_id, &episode_id, "--until", "storyboard"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    assert!(
        stdout(&output).contains("pause: validate the script with --yes"),
        "{}",
        stdout(&output)
    );

    let output = run(env.toon(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "storyboard",
    ]))
    .await;
    assert_eq!(code(&output), OK);
    let report = json_of(&output);
    assert_eq!(report["pause"], "script");
    assert_eq!(report["reached"], false);
    assert_eq!(report["stage"], "ScriptDraft");

    // The episode was not touched and nothing was bought.
    assert_eq!(env.episode_json(&series, &episode)["stage"], "ScriptDraft");
    assert_eq!(env.requests_received().await, 0);
}

#[tokio::test]
async fn run_until_video_without_yes_shows_the_cost_and_waits_for_confirmation() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::storyboard_ready(&series.series, 3);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    // `--until storyboard --yes` on a finished storyboard has nothing left to make.
    let output = run(env.toon(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "storyboard",
        "--yes",
    ]))
    .await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["reached"], true);
    assert_eq!(report["stage"], "ScriptValidated");

    let output =
        run(env.toon(&["--json", "run", &series_id, &episode_id, "--until", "video"])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["pause"], "storyboard");
    assert_eq!(report["reached"], false);
    assert!(report["videoEstimate"].as_i64().unwrap() > 0);
    assert_eq!(report["stage"], "ScriptValidated");

    let output = run(env.toon(&["run", &series_id, &episode_id, "--until", "video"])).await;
    assert_eq!(code(&output), OK);
    let text = stdout(&output);
    assert!(text.contains("pause: confirm the video cost"), "{text}");
    assert!(text.contains("--yes"), "{text}");

    assert_eq!(
        env.episode_json(&series, &episode)["stage"],
        "ScriptValidated"
    );
    assert_eq!(
        env.requests_received().await,
        0,
        "nothing is bought without --yes"
    );
}

#[tokio::test]
async fn run_exits_2_when_the_budget_does_not_allow_the_generation() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let mut episode = TestEpisode::idea(&series.series);
    episode.episode.budget_cap = UsdMicros::ZERO;
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);
    env.mocks
        .mount_openrouter_chat_json(model_script(&series.series))
        .await;

    let output = run(env.toon(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "script",
    ]))
    .await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));
    assert_eq!(json_of(&output)["error"]["kind"], "BudgetExceeded");
    assert_eq!(
        env.requests_received().await,
        0,
        "the cap stops the request"
    );
}

#[tokio::test]
async fn run_exits_2_when_the_service_is_not_connected() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::idea(&series.series);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon_without_keys(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "script",
    ]))
    .await;
    assert_eq!(code(&output), BUSINESS, "{}", stderr(&output));
    assert_eq!(json_of(&output)["error"]["kind"], "ProviderNotConnected");
}

#[tokio::test]
async fn run_exits_3_when_the_provider_fails_and_never_prints_the_key() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::idea(&series.series);
    env.add_episode(&series, &episode);
    let (series_id, episode_id) = ids(&series, &episode);
    // The provider refuses the key, and (badly) quotes it back.
    Mock::given(method("POST"))
        .and(path("/api/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "error": {
                "code": 401,
                "message": format!("Invalid API key {}", test_keys().openrouter)
            }
        })))
        .mount(env.mocks.server(MockProvider::OpenRouter))
        .await;

    let output = run(env.toon(&["run", &series_id, &episode_id, "--until", "script"])).await;
    assert_eq!(
        code(&output),
        PROVIDER,
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    assert!(
        stderr(&output).to_lowercase().contains("key"),
        "the reason is printed: {}",
        stderr(&output)
    );
    assert_no_key_printed(&output);

    let output = run(env.toon(&[
        "--json",
        "run",
        &series_id,
        &episode_id,
        "--until",
        "script",
    ]))
    .await;
    assert_eq!(code(&output), PROVIDER);
    assert_eq!(json_of(&output)["error"]["kind"], "Provider");
    assert_no_key_printed(&output);
    assert_eq!(env.episode_json(&series, &episode)["stage"], "Idea");
    secrets_audit(&env.workspace(), &test_keys().all()).unwrap();
}

#[tokio::test]
async fn run_with_yes_goes_from_the_script_to_the_assembly_and_never_pays_twice() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    // A script draft of three shots: two lines (lip-synced), one silent shot.
    let episode = TestEpisode::script_draft(&series.series, 3);
    env.add_episode(&series, &episode);
    env.mount_media_services(&episode).await;
    let (series_id, episode_id) = ids(&series, &episode);
    let run_until = |until: &'static str, yes: bool| {
        let mut args = vec!["--json", "run", &series_id, &episode_id, "--until", until];
        if yes {
            args.push("--yes");
        }
        env.toon(&args)
    };

    // The script is validated and the voices and key images are made: the second pause.
    let output = run(run_until("storyboard", true)).await;
    assert_eq!(code(&output), OK, "{}{}", stdout(&output), stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["reached"], true, "{report}");
    assert_eq!(report["stage"], "ScriptValidated");
    let saved = env.episode_json(&series, &episode);
    for shot in saved["script"]["shots"].as_array().unwrap() {
        assert!(shot["active"]["keyframe"].is_string(), "{shot}");
        assert_eq!(
            shot["active"]["voice"].is_string(),
            shot["line"].is_object()
        );
    }
    assert_eq!(env.fal_submits(IMAGE_ENDPOINT).await, 3);
    assert_eq!(
        env.fal_submits(VIDEO_ENDPOINT).await,
        0,
        "not before the confirmation"
    );
    assert!(report["spent"].as_i64().unwrap() > 0);

    // Without --yes the cost of the video step is shown and nothing more is bought.
    let output = run(run_until("video", false)).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["pause"], "storyboard");
    assert!(report["videoEstimate"].as_i64().unwrap() > 0);
    assert_eq!(env.fal_submits(VIDEO_ENDPOINT).await, 0);

    // With --yes the estimate is confirmed, the clips and lip-syncs are made, the episode is
    // assembled.
    let output = run(run_until("video", true)).await;
    assert_eq!(code(&output), OK, "{}{}", stdout(&output), stderr(&output));
    let report = json_of(&output);
    assert_eq!(report["reached"], true, "{report}");
    assert_eq!(report["stage"], "Assembly");
    assert_eq!(env.fal_submits(VIDEO_ENDPOINT).await, 3);
    assert_eq!(env.fal_submits(LIPSYNC_ENDPOINT).await, 2);

    // Running it again resumes nothing and buys nothing.
    let before = env.requests_received().await;
    let output = run(run_until("video", true)).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    assert_eq!(json_of(&output)["reached"], true);
    assert_eq!(env.requests_received().await, before);

    // The ledger holds one line per generation: 2 voices, 3 images, 3 clips, 2 lip-syncs.
    let output = run(env.toon(&["--json", "ledger", &episode_id])).await;
    assert_eq!(code(&output), OK, "{}", stderr(&output));
    let ledger = json_of(&output);
    assert_eq!(ledger["entries"].as_array().unwrap().len(), 10);
    assert_eq!(ledger["byCapability"]["Voice"]["count"], 2);
    assert_eq!(ledger["byCapability"]["LipSync"]["count"], 2);
    assert!(ledger["totalActualOrEstimated"].as_i64().unwrap() > 0);
    secrets_audit(&env.workspace(), &test_keys().all()).unwrap();
}

#[tokio::test]
async fn run_exits_3_when_a_generation_of_the_pipeline_fails() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::script_draft(&series.series, 2);
    env.add_episode(&series, &episode);
    // The voice service is out of credit.
    Mock::given(method("POST"))
        .and(path_regex(r"^/v1/text-to-speech/[^/]+/with-timestamps$"))
        .respond_with(ResponseTemplate::new(402).set_body_json(json!({
            "detail": {"status": "quota_exceeded", "message": "You have run out of credits."}
        })))
        .mount(env.mocks.server(MockProvider::ElevenLabs))
        .await;
    let (series_id, episode_id) = ids(&series, &episode);

    let output = run(env.toon(&[
        "run",
        &series_id,
        &episode_id,
        "--until",
        "storyboard",
        "--yes",
    ]))
    .await;
    assert_eq!(
        code(&output),
        PROVIDER,
        "{}{}",
        stdout(&output),
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("Voice"),
        "the failed step is named: {}",
        stderr(&output)
    );
    assert_no_key_printed(&output);
    // The script was validated before the voices failed: running again resumes from there.
    assert_eq!(
        env.episode_json(&series, &episode)["stage"],
        "ScriptValidated"
    );
}

// --------------------------------------------------------------------------------------- usage

#[tokio::test]
async fn usage_errors_exit_1() {
    let env = Env::new().await;
    // Not a UUID, missing arguments, unknown command, unknown value.
    for args in [
        vec!["estimate", "not-a-uuid", "nor-this"],
        vec!["estimate"],
        vec!["frobnicate"],
        vec![
            "run",
            &SeriesId::new().to_string(),
            &EpisodeId::new().to_string(),
            "--until",
            "never",
        ],
    ] {
        let output = run(env.toon(&args)).await;
        assert_eq!(code(&output), USAGE, "{args:?}: {}", stderr(&output));
    }
    // An episode that does not exist is reported as such.
    let output = run(env.toon(&[
        "estimate",
        &SeriesId::new().to_string(),
        &EpisodeId::new().to_string(),
    ]))
    .await;
    assert_eq!(code(&output), USAGE, "{}", stderr(&output));
    assert!(stderr(&output).contains("not found"), "{}", stderr(&output));
}

#[tokio::test]
async fn help_and_version_succeed() {
    let env = Env::new().await;
    for flag in ["--help", "--version"] {
        let output = run(env.toon(&[flag])).await;
        assert_eq!(code(&output), OK, "{flag}: {}", stderr(&output));
        assert!(!stdout(&output).is_empty());
    }
    let output = run(env.toon(&["--help"])).await;
    for command in ["doctor", "catalog", "estimate", "render", "ledger", "run"] {
        assert!(
            stdout(&output).contains(command),
            "no `{command}` in the help"
        );
    }
}
