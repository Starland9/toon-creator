//! Helpers shared by the integration tests of the `toon` binary (`cli.rs`, `e2e_pipeline.rs`).
//!
//! A temporary workspace, the three fake provider servers of the test kit, and a way to run the
//! real `toon` binary against both with the in-memory secret store: **no paid call is possible**.

// Each test crate uses its own part of this module.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use assert_cmd::Command;
use serde_json::{Value, json};
use tc_domain::{CharacterId, Series};
use tc_testkit::audit::test_keys;
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::media::{AudioFormat, make_audio, make_png, make_video};
use tc_testkit::mock::tts_with_timestamps_body;
use tc_testkit::mock::{MockProvider, MockProviders};
use wiremock::matchers::{body_partial_json, header_exists, method, path_regex};
use wiremock::{Mock, ResponseTemplate};

/// The exit codes of contracts/cli.md.
/// Where the local voice service is said to be in these tests: nothing listens there (the
/// discard port), so that no test can reach the real service on `http://127.0.0.1:8767`.
pub const UNUSED_VOIX_URL: &str = "http://127.0.0.1:9";

pub const OK: i32 = 0;
pub const USAGE: i32 = 1;
pub const BUSINESS: i32 = 2;
pub const PROVIDER: i32 = 3;
pub const FFMPEG: i32 = 4;

/// The endpoints of the default models of the catalog (fal), where the fake queue answers.
pub const IMAGE_ENDPOINT: &str = "fal-ai/nano-banana-pro/edit";
pub const VIDEO_ENDPOINT: &str = "kling/v4/image-to-video";
pub const LIPSYNC_ENDPOINT: &str = "fal-ai/kling-video/lipsync/audio-to-video";

// ------------------------------------------------------------------------------------ helpers

/// A temporary workspace, the fake providers, and a way to run `toon` against both.
pub struct Env {
    pub tmp: tempfile::TempDir,
    pub mocks: MockProviders,
}

impl Env {
    pub async fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
            mocks: MockProviders::start().await,
        }
    }

    pub fn workspace(&self) -> PathBuf {
        self.tmp.path().join("workspace")
    }

    /// Writes the sample series (with its media) where the store expects it.
    pub fn add_series(&self) -> TestSeries {
        let series = TestSeries::mr_lonely();
        let dir = self.workspace().join("series").join(series.folder_name());
        series.write_to(&dir).unwrap();
        series
    }

    /// Writes `episode` (with its media) in the folder of `series`; returns the folder.
    pub fn add_episode(&self, series: &TestSeries, episode: &TestEpisode) -> PathBuf {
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
    pub fn toon(&self, args: &[&str]) -> Command {
        let mut command = Command::from_std(self.toon_process(args));
        command.timeout(Duration::from_secs(120));
        command
    }

    /// The same as a plain process, for a test that has to start it and keep it running (or
    /// kill it).
    pub fn toon_process(&self, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_toon"));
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
            // The local voice service: an address where nothing listens, never the real one.
            .env("TOON_VOIX_BASE_URL", UNUSED_VOIX_URL);
        command
    }

    /// The same, without any API key.
    pub fn toon_without_keys(&self, args: &[&str]) -> Command {
        let mut command = Command::cargo_bin("toon").unwrap();
        command
            .arg("--workspace")
            .arg(self.workspace())
            .args(args)
            .env_remove("RUST_LOG")
            .env("TOON_SECRET_STORE", "memory")
            .env("TOON_JOB_POLL_MS", "20")
            .envs(self.mocks.env_vars())
            .env("TOON_VOIX_BASE_URL", UNUSED_VOIX_URL)
            .timeout(Duration::from_secs(120));
        command
    }

    /// Makes the fake services able to serve the whole pipeline of `episode`: a voice per line
    /// (OpenRouter is not needed once the script exists), key images, silent and lip-synced
    /// clips.
    pub async fn mount_media_services(&self, episode: &TestEpisode) {
        let lines: Vec<String> = episode
            .episode
            .shots()
            .iter()
            .filter_map(|shot| shot.line.as_ref().map(|line| line.text.clone()))
            .collect();
        self.mount_media_services_for_lines(&lines).await;
    }

    /// The same for a script that does not exist yet: `lines` are the texts that will be spoken
    /// (each is answered with its own 1.5 s voice).
    pub async fn mount_media_services_for_lines(&self, lines: &[String]) {
        let media = self.tmp.path().join("fake-media");
        fs::create_dir_all(&media).unwrap();
        let elevenlabs = self.mocks.server(MockProvider::ElevenLabs);
        for (index, text) in lines.iter().enumerate() {
            let voice = make_audio(&media, &format!("voice-{index}"), 1.5, AudioFormat::Mp3);
            let audio = fs::read(voice).unwrap();
            Mock::given(method("POST"))
                .and(path_regex(r"^/v1/text-to-speech/[^/]+/with-timestamps$"))
                .and(header_exists("xi-api-key"))
                .and(body_partial_json(json!({ "text": text })))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(tts_with_timestamps_body(&audio, text)),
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
    pub async fn fal_submits(&self, endpoint: &str) -> usize {
        self.mocks
            .received_count(MockProvider::Fal, "POST", &format!("^/{endpoint}$"))
            .await
    }

    /// How many requests reached the fake servers, all of them.
    pub async fn requests_received(&self) -> usize {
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

    pub fn episode_json(&self, series: &TestSeries, episode: &TestEpisode) -> Value {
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
pub fn fonts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/resources/fonts")
}

/// Runs the command without blocking the runtime that serves the fake servers.
pub async fn run(mut command: Command) -> Output {
    tokio::task::spawn_blocking(move || command.output().expect("toon could not be started"))
        .await
        .unwrap()
}

pub fn code(output: &Output) -> i32 {
    output.status.code().expect("toon was killed by a signal")
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The JSON printed by `--json`; fails with the whole output when it is not JSON.
pub fn json_of(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}\nstderr: {}",
            stdout(output),
            stderr(output)
        )
    })
}

/// No fake API key appears in what the program printed.
pub fn assert_no_key_printed(output: &Output) {
    let printed = format!("{}{}", stdout(output), stderr(output));
    for key in test_keys().all() {
        assert!(!printed.contains(key), "a key was printed: {printed}");
    }
}

pub fn ids(series: &TestSeries, episode: &TestEpisode) -> (String, String) {
    (series.series.id.to_string(), episode.episode.id.to_string())
}

/// The script the mocked model answers (shape of `contracts/script.schema.json`): four shots,
/// one of them silent, written for the cast of `series`.
pub fn model_script(series: &Series) -> Value {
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
