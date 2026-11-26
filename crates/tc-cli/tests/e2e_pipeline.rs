//! T067: the whole pipeline, end to end, through the real `toon` binary (SC-005, SC-006, SC-007,
//! SC-008).
//!
//! One scenario against the three fake provider servers of the test kit and real ffmpeg:
//!
//! 1. the sample series and an idea are written to a temporary workspace;
//! 2. `run --until script` (the mocked model writes a script for the cast);
//! 3. `run --until storyboard --yes` (a voice per line, a key image per shot);
//! 4. **SC-005**: `run --until video --yes` is started, killed with SIGKILL while some clips are
//!    at the provider, and started again: it reaches the assembly and no clip that had a
//!    provider handle before the crash was submitted (or paid) a second time;
//! 5. **SC-007**: running it again buys nothing;
//! 6. **SC-008**: `render` makes a 1080x1920 H.264 + AAC video as long as the timeline, a cover
//!    and the publication text, and calls no service;
//! 7. **SC-006**: no API key is anywhere in the workspace (database, episode, logs, exports),
//!    in the copy of the video, in anything the program printed, nor sent to another
//!    provider.
//!
//! The fake services answer from memory and the polling interval is 20 ms, so the whole scenario
//! takes a few seconds. Nothing here can reach a paid service.

mod common;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tc_domain::{AppSettings, Capability, EpisodeId, EpisodeStage, Series, TakeKind};
use tc_render::probe::{locate, probe};
use tc_render::timeline::build_timeline;
use tc_store::Db;
use tc_store::db::{JobFilter, JobRecord, JobState};
use tc_testkit::audit::{secrets_audit, test_keys};
use tc_testkit::builders::TestEpisode;
use tc_testkit::mock::MockProvider;
use tc_testkit::require_ffmpeg;
use wiremock::{Match, Mock, Request, ResponseTemplate};

use common::*;

/// How long the test waits for something that should take milliseconds, before it fails.
const PATIENCE: Duration = Duration::from_secs(60);

// ------------------------------------------------------------------------------------ helpers

/// Runs `toon` commands on the workspace of the test and keeps everything they printed.
struct Session<'a> {
    env: &'a Env,
    series_id: String,
    episode_id: String,
    printed: Vec<Output>,
}

impl Session<'_> {
    /// `toon --json <args>`: it must succeed (exit code 0) and must not print a key; returns the
    /// JSON report.
    async fn json(&mut self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let output = run(self.env.toon(&all)).await;
        assert_eq!(
            code(&output),
            OK,
            "`toon {args:?}` failed:\n{}\n{}",
            stdout(&output),
            stderr(&output)
        );
        assert_no_key_printed(&output);
        let report = json_of(&output);
        self.printed.push(output);
        report
    }

    /// `toon --json run <series> <episode> --until <until> [--yes]`.
    async fn run_until(&mut self, until: &str, yes: bool) -> Value {
        let (series, episode) = (self.series_id.clone(), self.episode_id.clone());
        let mut args = vec!["run", &series, &episode, "--until", until];
        if yes {
            args.push("--yes");
        }
        self.json(&args).await
    }
}

/// Kills the process it holds when dropped: a failing test must not leave a `toon` polling the
/// fake servers.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// While held, every status poll of a fal job answers « still running »: a clip stays at the
/// provider for as long as the test wants, which makes the moment of the crash deterministic.
struct HoldPolls(Arc<AtomicBool>);

impl Match for HoldPolls {
    fn matches(&self, request: &Request) -> bool {
        self.0.load(Ordering::SeqCst)
            && request.method.as_str() == "GET"
            && request.url.path().ends_with("/status")
    }
}

/// Everything the program paid for (or could have paid for), as the fake servers saw it.
#[derive(Debug, PartialEq, Eq)]
struct Paid {
    script: usize,
    voices: usize,
    images: usize,
    clips: usize,
    lip_syncs: usize,
}

impl Paid {
    async fn of(env: &Env) -> Self {
        Self {
            script: env
                .mocks
                .received_count(MockProvider::OpenRouter, "POST", "/chat/completions$")
                .await,
            voices: env
                .mocks
                .received_count(MockProvider::ElevenLabs, "POST", "/with-timestamps$")
                .await,
            images: env.fal_submits(IMAGE_ENDPOINT).await,
            clips: env.fal_submits(VIDEO_ENDPOINT).await,
            lip_syncs: env.fal_submits(LIPSYNC_ENDPOINT).await,
        }
    }
}

fn load<T: serde::de::DeserializeOwned>(file: &Path) -> T {
    let text = fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
}

/// The provider handle of a job that was submitted (`remoteJson` of the row).
fn request_id_of(job: &JobRecord) -> Option<String> {
    let remote: Value = serde_json::from_str(job.remote_json.as_deref()?).ok()?;
    remote["handle"]["requestId"]
        .as_str()
        .or_else(|| remote["requestId"].as_str())
        .map(str::to_owned)
}

fn video_jobs(db: &Db, episode_id: EpisodeId) -> Vec<JobRecord> {
    db.list_jobs(&JobFilter::episode(episode_id))
        .unwrap()
        .into_iter()
        .filter(|job| job.capability == Capability::Video)
        .collect()
}

/// Waits until `expected` clips are at the provider (submitted, with their handle saved) and none
/// is being sent: the state a crash must be able to resume from. Fails when the process ends
/// first.
async fn wait_for_clips_at_the_provider(
    db: &Db,
    episode_id: EpisodeId,
    child: &mut KillOnDrop,
    expected: usize,
) -> Vec<(JobRecord, String)> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            panic!("toon ended ({status}) before the clips were at the provider");
        }
        let jobs = video_jobs(db, episode_id);
        let sending = jobs.iter().any(|job| job.state == JobState::Submitting);
        let at_provider: Vec<(JobRecord, String)> = jobs
            .into_iter()
            .filter(|job| matches!(job.state, JobState::Submitted | JobState::Running))
            .filter_map(|job| {
                let request_id = request_id_of(&job)?;
                Some((job, request_id))
            })
            .collect();
        if !sending && at_provider.len() >= expected {
            return at_provider;
        }
        assert!(
            start.elapsed() < PATIENCE,
            "no clip reached the provider: {} at the provider, {expected} expected",
            at_provider.len()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The width and height written in the header of a PNG file.
fn png_size(file: &Path) -> (u32, u32) {
    let bytes = fs::read(file).unwrap();
    assert!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "{} is not a PNG",
        file.display()
    );
    let number = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

/// A key is sent to the service it belongs to, and to no other (constitution II): the three
/// fake servers saw their own key, and only their own.
async fn assert_each_key_went_only_to_its_provider(env: &Env) {
    let keys = test_keys();
    let owners = [
        (MockProvider::Fal, keys.fal),
        (MockProvider::OpenRouter, keys.openrouter),
        (MockProvider::ElevenLabs, keys.elevenlabs),
    ];
    for (provider, own_key) in owners {
        let requests = env
            .mocks
            .server(provider)
            .received_requests()
            .await
            .expect("request recording is enabled");
        let seen: Vec<String> = requests
            .iter()
            .map(|request| {
                let headers: Vec<String> = request
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        format!("{name}: {}", String::from_utf8_lossy(value.as_bytes()))
                    })
                    .collect();
                format!(
                    "{} {} {} {}",
                    request.method,
                    request.url,
                    headers.join("\n"),
                    String::from_utf8_lossy(&request.body)
                )
            })
            .collect();
        assert!(
            seen.iter().any(|request| request.contains(own_key)),
            "the key of {} was never used: the audit would prove nothing",
            provider.id()
        );
        for (other, other_key) in owners {
            if other == provider {
                continue;
            }
            assert!(
                seen.iter().all(|request| !request.contains(other_key)),
                "a request to {} carries the key of {}",
                provider.id(),
                other.id()
            );
        }
    }
}

// ------------------------------------------------------------------------------------ the test

#[tokio::test]
async fn pipeline_survives_a_crash_never_pays_twice_renders_and_leaks_no_key() {
    require_ffmpeg!();
    let env = Env::new().await;
    let series = env.add_series();
    let episode = TestEpisode::idea(&series.series);
    let episode_dir = env.add_episode(&series, &episode);
    let series_dir = episode_dir.parent().unwrap().parent().unwrap().to_owned();
    let (series_id, episode_id) = ids(&series, &episode);
    let episode_uuid = episode.episode.id;

    // What the fake services will answer: a script for the cast, a voice per line, key images,
    // silent clips, lip-synced clips.
    let script = model_script(&series.series);
    let lines: Vec<String> = script["shots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|shot| shot["line"]["text"].as_str().map(str::to_owned))
        .collect();
    env.mocks.mount_openrouter_chat_json(script.clone()).await;
    env.mount_media_services_for_lines(&lines).await;
    let hold = Arc::new(AtomicBool::new(false));
    Mock::given(HoldPolls(Arc::clone(&hold)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "IN_PROGRESS"})))
        .with_priority(1)
        .mount(env.mocks.server(MockProvider::Fal))
        .await;

    let mut session = Session {
        env: &env,
        series_id,
        episode_id,
        printed: Vec::new(),
    };

    // ---- 1-2. The script ----------------------------------------------------------------------
    let report = session.run_until("script", false).await;
    assert_eq!(report["stage"], "ScriptDraft", "{report}");
    assert_eq!(report["reached"], true, "{report}");
    assert_eq!(
        load::<Value>(&episode_dir.join("episode.json"))["stage"],
        "ScriptDraft"
    );

    // ---- 3. The storyboard: a voice per line, a key image per shot ------------------------------
    let report = session.run_until("storyboard", true).await;
    assert_eq!(report["reached"], true, "{report}");
    let saved: tc_domain::Episode = load(&episode_dir.join("episode.json"));
    let shots = saved.shots();
    let on_screen_lines = shots.iter().filter(|shot| shot.needs_lipsync()).count();
    assert_eq!(
        (shots.len(), lines.len(), on_screen_lines),
        (4, 3, 3),
        "the scenario: four shots, three of them spoken by someone on screen"
    );
    for shot in shots {
        let keyframe = shot
            .active_take(TakeKind::Keyframe)
            .unwrap_or_else(|| panic!("no key image for the shot {}", shot.id));
        assert!(episode_dir.join(keyframe.file.as_path()).is_file());
        assert_eq!(
            shot.active_take(TakeKind::Voice).is_some(),
            shot.line.is_some(),
            "a voice take exactly for the shots that have a line"
        );
        if let Some(voice) = shot.active_take(TakeKind::Voice) {
            assert!(episode_dir.join(voice.file.as_path()).is_file());
        }
    }
    assert_eq!(
        Paid::of(&env).await,
        Paid {
            script: 1,
            voices: 3,
            images: 4,
            clips: 0,
            lip_syncs: 0,
        },
        "the script, the voices and the images are paid once; no clip before the confirmation"
    );

    // ---- 4. SC-005: the application is killed while clips are at the provider -------------------
    hold.store(true, Ordering::SeqCst);
    let captured = env.tmp.path().join("captured-output");
    fs::create_dir_all(&captured).unwrap();
    let mut doomed = env.toon_process(&[
        "--json",
        "run",
        &session.series_id,
        &session.episode_id,
        "--until",
        "video",
        "--yes",
    ]);
    doomed
        .stdout(Stdio::from(
            File::create(captured.join("killed.stdout")).unwrap(),
        ))
        .stderr(Stdio::from(
            File::create(captured.join("killed.stderr")).unwrap(),
        ));
    let mut doomed = KillOnDrop(doomed.spawn().expect("toon could not be started"));

    let db = Db::open(&env.workspace().join("toon.db")).unwrap();
    // The provider takes `maxConcurrentJobsPerProvider` clips at once; the others wait.
    let first_wave = shots
        .len()
        .min(usize::from(AppSettings::DEFAULT_MAX_CONCURRENT_JOBS));
    assert!(first_wave < shots.len(), "some clip must still be waiting");
    let in_flight =
        wait_for_clips_at_the_provider(&db, episode_uuid, &mut doomed, first_wave).await;
    assert_eq!(
        env.fal_submits(VIDEO_ENDPOINT).await,
        in_flight.len(),
        "the provider has been asked for exactly the clips that have a handle"
    );

    doomed.0.kill().expect("SIGKILL");
    doomed.0.wait().unwrap();
    // The crash left the state of every job as it was: sent, with their handle.
    for (job, request_id) in &in_flight {
        let after = db.get_job(job.id).unwrap().unwrap();
        assert!(
            matches!(after.state, JobState::Submitted | JobState::Running),
            "{:?}",
            after.state
        );
        assert_eq!(request_id_of(&after).as_ref(), Some(request_id));
    }

    // The next run recovers: it resumes what is at the provider and sends the rest.
    hold.store(false, Ordering::SeqCst);
    let report = session.run_until("video", true).await;
    assert_eq!(report["reached"], true, "{report}");
    assert_eq!(report["stage"], "Assembly", "{report}");
    let saved: tc_domain::Episode = load(&episode_dir.join("episode.json"));
    assert!(saved.all_final_videos_ready());

    let paid = Paid::of(&env).await;
    assert_eq!(
        paid,
        Paid {
            script: 1,
            voices: 3,
            images: 4,
            clips: shots.len(),
            lip_syncs: on_screen_lines,
        },
        "one clip per shot and one lip-sync per spoken shot, crash or not"
    );
    let fal_requests = env
        .mocks
        .server(MockProvider::Fal)
        .received_requests()
        .await
        .unwrap();
    for (job, request_id) in &in_flight {
        // Still the same generation, finished: its result was fetched with the saved handle...
        let finished = db.get_job(job.id).unwrap().unwrap();
        assert_eq!(finished.state, JobState::Succeeded, "{finished:?}");
        assert_eq!(finished.attempts, 1, "submitted once");
        let result_url = format!("/requests/{request_id}");
        assert!(
            fal_requests
                .iter()
                .any(|r| r.method.as_str() == "GET" && r.url.path().ends_with(&result_url)),
            "the result of {request_id} was never read after the restart"
        );
    }
    // ... and nothing is left half done or unknown.
    let stuck = db
        .list_jobs(&JobFilter::episode(episode_uuid).in_states(&[
            JobState::Failed,
            JobState::NeedsAttention,
            JobState::Cancelled,
        ]))
        .unwrap();
    assert!(stuck.is_empty(), "{stuck:?}");
    // Every generation was recorded once in the ledger: 1 script, 3 voices, 4 images, 4 clips,
    // 3 lip-syncs.
    let ledger = session.json(&["ledger", &session.episode_id.clone()]).await;
    assert_eq!(ledger["entries"].as_array().unwrap().len(), 15, "{ledger}");
    for (capability, count) in [
        ("Text", 1),
        ("Voice", 3),
        ("Image", 4),
        ("Video", 4),
        ("LipSync", 3),
    ] {
        assert_eq!(
            ledger["byCapability"][capability]["count"], count,
            "{capability}: {ledger}"
        );
    }

    // ---- 5. SC-007: running it again buys nothing ----------------------------------------------
    let requests_before = env.requests_received().await;
    for (until, yes) in [("video", true), ("storyboard", true), ("script", false)] {
        let report = session.run_until(until, yes).await;
        assert_eq!(report["reached"], true, "{until}: {report}");
        assert_eq!(report["stage"], "Assembly", "{until}: {report}");
    }
    assert_eq!(Paid::of(&env).await, paid, "nothing was submitted again");
    assert_eq!(
        env.requests_received().await,
        requests_before,
        "not a single request to any service"
    );

    // ---- 6. SC-008: the render --------------------------------------------------------------
    let out_dir = env.tmp.path().join("out");
    let final_video = out_dir.join("final.mp4");
    let report = session
        .json(&[
            "render",
            &session.series_id.clone(),
            &session.episode_id.clone(),
            "--out",
            final_video.to_str().unwrap(),
        ])
        .await;
    assert_eq!(report["profile"], "export", "{report}");
    assert_eq!(
        env.requests_received().await,
        requests_before,
        "a render calls no service"
    );
    assert_eq!(
        load::<Value>(&episode_dir.join("episode.json"))["stage"],
        json!(EpisodeStage::Exported)
    );

    let tools = locate(None).await.unwrap();
    let info = probe(&tools, &final_video).await.unwrap();
    assert_eq!(
        (info.meta.width, info.meta.height),
        (Some(1080), Some(1920))
    );
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    // As long as the timeline: the clips, the intro and the end card of the series.
    let series_on_disk: Series = load(&series_dir.join("series.json"));
    let episode_on_disk: tc_domain::Episode = load(&episode_dir.join("episode.json"));
    let timeline = build_timeline(&series_on_disk, &episode_on_disk).unwrap();
    assert!(
        timeline.segments.iter().any(|s| s.kind.is_branding()),
        "the sample series has an intro and an end card"
    );
    let duration = f64::from(info.meta.duration_s.expect("a video has a duration"));
    assert!(
        (duration - timeline.total_duration_s).abs() <= 0.15,
        "the video lasts {duration} s, the timeline {} s",
        timeline.total_duration_s
    );

    // The export folder of the episode holds the same video, the cover and the publication text.
    let exported = PathBuf::from(report["video"].as_str().unwrap());
    assert!(
        exported.starts_with(episode_dir.join("exports")),
        "{exported:?}"
    );
    assert_eq!(
        fs::read(&exported).unwrap(),
        fs::read(&final_video).unwrap(),
        "--out is a copy of the export"
    );
    let cover = exported.with_file_name("cover.png");
    assert!(cover.is_file());
    assert_eq!(png_size(&cover), (1080, 1920));
    let publication = exported.with_file_name("publication.txt");
    let publication_text = fs::read_to_string(&publication).unwrap();
    assert!(
        publication_text.contains("Quand ton téléphone rose est ton seul ami"),
        "{publication_text}"
    );
    assert!(publication_text.contains("#MrLonely"), "{publication_text}");

    // ---- 7. SC-006: no key anywhere --------------------------------------------------------
    // The fake keys were really used, each only by its own provider.
    assert_each_key_went_only_to_its_provider(&env).await;
    // What the killed process printed before it died is checked like the rest.
    for output in ["killed.stdout", "killed.stderr"] {
        assert!(captured.join(output).is_file());
    }
    for output in &session.printed {
        assert_no_key_printed(output);
    }
    drop(db);
    let keys = test_keys().all();
    for (what, root) in [
        ("the workspace", env.workspace()),
        ("the copy of the video", out_dir),
        ("the output of the killed process", captured),
    ] {
        if let Err(findings) = secrets_audit(&root, &keys) {
            let list: Vec<String> = findings.iter().map(ToString::to_string).collect();
            panic!("a key leaked into {what}:\n{}", list.join("\n"));
        }
    }
}
