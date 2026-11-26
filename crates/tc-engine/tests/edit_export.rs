//! T059: the editing service (US6): the timeline, the editing decisions, music and sound
//! effects (imported or generated), the preview and export renders, the cover.
//!
//! Everything runs against a temporary workspace holding a real episode ("Mr Lonely Comedy",
//! three shots, short clips made by ffmpeg `lavfi`) and scripted fake providers: **no paid call is
//! possible**, and the tests that matter for the money (scenario 4, FR-035, SC-007) assert that
//! the providers were never called and that the ledger stays empty. The renders are real
//! (ffmpeg), checked with ffprobe.
//!
//! Written before the implementation.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::jobs::{TEST_KEY, fast_timing};
use secrecy::SecretString;
use tc_domain::{
    AssetPath, BrandingEnabled, Capability, Episode, EpisodeStage, MediaRef, ModelRef, MusicTrack,
    ProviderId, Series, SfxCue, ShotId, Take, TakeId, TakeKind, TakeOrigin, Trim, UsdMicros,
};
use tc_engine::{
    AppError, AppErrorKind, CATALOG_OVERRIDE_FILE, CoverPatch, EditPatch, Engine, EngineConfig,
    EngineEvent, ExportOptions, NonCommercialShot, NonCommercialUse, RecordingSink, RenderId,
    SubtitlePatch, register_edit_handlers,
};
use tc_providers::fake::FakeAdapter;
use tc_providers::{GenOutput, MediaPayload, ProviderRegistry, Submission};
use tc_render::probe::{ProbeInfo, probe};
use tc_render::timeline::SegmentKind;
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::db::JobState;
use tc_testkit::audit::secrets_audit;
use tc_testkit::builders::{TestEpisode, TestSeries};
use tc_testkit::media::{AudioFormat, make_audio};
use tc_testkit::require_ffmpeg;

// ------------------------------------------------------------------------------------ helpers

/// How long a test waits for something that must happen.
const PATIENCE: Duration = Duration::from_secs(180);

/// The bundled fonts of the application, the way the shell hands them to the engine.
fn fonts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/resources/fonts")
}

fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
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

fn assert_violation(error: &AppError, path: &str, code: &str) {
    assert_eq!(error.kind, AppErrorKind::Validation, "{error:?}");
    assert!(
        violations(error).contains(&(path.to_owned(), code.to_owned())),
        "expected {path}: {code} in {:?}",
        violations(error)
    );
}

/// How a finished render ended, as announced to the UI.
#[derive(Debug, Clone)]
enum Outcome {
    Done {
        output_path: String,
        publication_path: Option<String>,
    },
    Failed(AppError),
}

/// An engine over a temporary workspace with a series and an episode at stage `Assembly`
/// (every shot has its final video), two scripted providers and a recording event sink.
struct Env {
    engine: Arc<Engine>,
    sink: Arc<RecordingSink>,
    /// Serves `Image`, `Video`, `LipSync`, `Music` and `Sfx`.
    fal: Arc<FakeAdapter>,
    /// Serves `Voice`, `Music` and `Sfx`.
    eleven: Arc<FakeAdapter>,
    series: Series,
    episode: Episode,
    tmp: tempfile::TempDir,
}

impl Env {
    /// Three shots, with the branding of the series.
    async fn new() -> Self {
        Self::build(3, true).await
    }

    /// Three shots, no intro, end card or logo: a shorter video to render.
    async fn plain() -> Self {
        Self::build(3, false).await
    }

    async fn build(shots: usize, branding: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemoryStore::new());
        for id in ["fal", "elevenlabs"] {
            secrets.set(id, SecretString::from(TEST_KEY)).await.unwrap();
        }
        let sink = Arc::new(RecordingSink::new());
        let fal = Arc::new(FakeAdapter::new(
            provider("fal"),
            &[
                Capability::Image,
                Capability::Video,
                Capability::LipSync,
                Capability::Music,
                Capability::Sfx,
            ],
        ));
        let eleven = Arc::new(FakeAdapter::new(
            provider("elevenlabs"),
            &[Capability::Voice, Capability::Music, Capability::Sfx],
        ));
        let mut registry = ProviderRegistry::new();
        registry.register(fal.clone());
        registry.register(eleven.clone());
        let engine = Engine::open(EngineConfig {
            workspace_dir: tmp.path().join("workspace"),
            secret_store: secrets.clone(),
            registry,
            event_sink: sink.clone(),
            catalog_override: None,
        })
        .await
        .unwrap();
        engine.set_job_timing(fast_timing());
        engine.set_fonts_dir(fonts_dir());
        register_edit_handlers(&engine);

        // The series and the episode, with their real media, written the way the store lays
        // them out and read back through the repositories.
        let test_series = TestSeries::mr_lonely();
        let series_dir = engine
            .workspace()
            .series_dir(&test_series.folder_name())
            .unwrap();
        test_series.write_to(&series_dir).unwrap();
        let series = test_series.series.clone();
        let mut test_episode = TestEpisode::videos_ready(&series, shots);
        if !branding {
            test_episode.episode.edit.branding_enabled = BrandingEnabled {
                logo: false,
                intro: false,
                end_card: false,
            };
        }
        let episode_dir = engine
            .workspace()
            .episode_dir(&test_series.folder_name(), &test_episode.folder_name())
            .unwrap();
        test_episode.write_to(&episode_dir).unwrap();
        let episode = test_episode.episode.clone();
        assert_eq!(
            engine.load_episode(series.id, episode.id).unwrap().stage,
            EpisodeStage::Assembly
        );

        Self {
            engine,
            sink,
            fal,
            eleven,
            series,
            episode,
            tmp,
        }
    }

    fn series_id(&self) -> tc_domain::SeriesId {
        self.series.id
    }

    fn episode_id(&self) -> tc_domain::EpisodeId {
        self.episode.id
    }

    fn shot(&self, index: usize) -> ShotId {
        self.episode.script.as_ref().unwrap().shots[index].id
    }

    fn on_disk(&self) -> Episode {
        self.engine
            .load_episode(self.series_id(), self.episode_id())
            .unwrap()
    }

    fn episode_dir(&self) -> PathBuf {
        self.engine
            .locate_episode(self.series_id(), self.episode_id())
            .unwrap()
            .1
            .dir
    }

    /// A workspace-relative path announced by an event, made absolute.
    fn absolute(&self, relative: &str) -> PathBuf {
        assert!(
            !relative.starts_with('/') && !relative.contains('\\'),
            "a workspace-relative path with `/` separators, got {relative}"
        );
        self.engine.workspace_root().join(relative)
    }

    async fn edit(&self, patch: EditPatch) -> Result<Episode, AppError> {
        self.engine
            .edit_update(self.series_id(), self.episode_id(), patch)
            .await
    }

    /// Changes the episode on disk directly (what other steps of the pipeline do).
    async fn tweak(&self, change: impl FnOnce(&mut Episode) + Send) {
        self.engine
            .with_episode(self.series_id(), self.episode_id(), |_, episode| {
                change(episode);
                Ok(())
            })
            .await
            .unwrap();
    }

    /// Waits until the render ended, and says how.
    async fn finished(&self, id: RenderId) -> Outcome {
        let started = Instant::now();
        loop {
            for event in self.sink.events() {
                match event {
                    EngineEvent::RenderDone {
                        render_id,
                        output_path,
                        publication_path,
                    } if render_id == id => {
                        return Outcome::Done {
                            output_path,
                            publication_path,
                        };
                    }
                    EngineEvent::RenderFailed { render_id, error } if render_id == id => {
                        return Outcome::Failed(error);
                    }
                    _ => {}
                }
            }
            assert!(started.elapsed() < PATIENCE, "the render {id} never ended");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits for a render that must succeed: `(output, publication)`, absolute.
    async fn done(&self, id: RenderId) -> (PathBuf, Option<PathBuf>) {
        match self.finished(id).await {
            Outcome::Done {
                output_path,
                publication_path,
            } => (
                self.absolute(&output_path),
                publication_path.map(|path| self.absolute(&path)),
            ),
            Outcome::Failed(error) => panic!("the render failed: {error:?}"),
        }
    }

    /// The progress events of a render, in order: `(phase, progress)`.
    fn progress(&self, id: RenderId) -> Vec<(String, f32)> {
        self.sink
            .events()
            .into_iter()
            .filter_map(|event| match event {
                EngineEvent::RenderProgress {
                    render_id,
                    phase,
                    progress,
                } if render_id == id => Some((phase, progress)),
                _ => None,
            })
            .collect()
    }

    async fn probe(&self, file: &Path) -> ProbeInfo {
        let tools = self.engine.require_ffmpeg().unwrap();
        probe(&tools, file).await.unwrap()
    }

    /// Nothing was asked of a provider, nothing was spent, nothing is held (FR-035, SC-007).
    fn assert_nothing_paid(&self) {
        for (name, fake) in [("fal", &self.fal), ("elevenlabs", &self.eleven)] {
            assert_eq!(fake.submit_calls(), 0, "{name} was asked to generate");
            assert_eq!(fake.poll_calls(), 0, "{name} was polled");
            assert_eq!(fake.cancel_calls(), 0, "{name} was asked to cancel");
        }
        assert!(
            self.engine
                .db()
                .entries_for_episode(self.episode_id())
                .unwrap()
                .is_empty(),
            "the ledger must stay empty"
        );
        assert_eq!(
            self.engine
                .db()
                .reserved_for_episode(self.episode_id())
                .unwrap(),
            UsdMicros::ZERO
        );
    }

    /// A real MP3 of `secs` seconds outside the workspace: what the user picks in a dialog.
    fn user_audio(&self, name: &str, secs: f32) -> PathBuf {
        let inbox = self.tmp.path().join("inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        make_audio(&inbox, name, secs, AudioFormat::Mp3)
    }

    /// Scripts both providers to answer the next music or sound-effect request with `bytes`.
    fn script_audio(&self, bytes: Vec<u8>) {
        for fake in [&self.fal, &self.eleven] {
            fake.push_submit(Ok(Submission::Completed(GenOutput {
                media: vec![MediaPayload::Bytes {
                    bytes: bytes.clone(),
                    mime: "audio/mpeg".to_owned(),
                }],
                ..GenOutput::default()
            })));
        }
    }

    fn generated_calls(&self) -> usize {
        self.fal.submit_calls() + self.eleven.submit_calls()
    }

    async fn wait_job(&self, id: tc_domain::JobId, state: JobState) {
        let started = Instant::now();
        loop {
            let job = self.engine.db().get_job(id).unwrap().unwrap();
            if job.state == state {
                return;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "the job never reached {state}: {job:#?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

fn media_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("media"))
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn exports(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("exports"))
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

// ----------------------------------------------------------------------------- timeline_get

#[tokio::test]
async fn the_timeline_of_an_episode_with_all_its_videos_lists_every_segment() {
    require_ffmpeg!();
    let env = Env::new().await;

    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();

    // Three shots, and the intro (after the first shot) and the end card of the series.
    assert_eq!(timeline.segments.len(), 5);
    let shot_segments: Vec<_> = timeline
        .segments
        .iter()
        .filter_map(|segment| match &segment.kind {
            SegmentKind::Shot { shot_id, .. } => Some(*shot_id),
            _ => None,
        })
        .collect();
    assert_eq!(shot_segments, vec![env.shot(0), env.shot(1), env.shot(2)]);
    assert!(matches!(
        timeline.segments[1].kind,
        SegmentKind::Intro { .. }
    ));
    assert!(matches!(
        timeline.segments[4].kind,
        SegmentKind::EndCard { .. }
    ));
    // Two lines are spoken (the third shot is silent), with their subtitles.
    assert_eq!(timeline.voice_events.len(), 2);
    assert!(!timeline.subtitles.is_empty());
    let total: f64 = timeline.segments.iter().map(|s| s.duration_s).sum();
    assert!((timeline.total_duration_s - total).abs() < 1e-6);
    // The timeline goes to the UI as JSON.
    let json = serde_json::to_value(&timeline).unwrap();
    assert!(json["segments"].is_array() && json["totalDurationS"].is_number());
    env.assert_nothing_paid();
}

#[tokio::test]
async fn a_shot_without_its_video_is_named_by_its_position() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let missing = env.shot(1);
    env.tweak(|episode| {
        let shot = episode.shot_mut(missing).unwrap();
        shot.active.set(TakeKind::Video, None);
        shot.active.set(TakeKind::LipSync, None);
    })
    .await;

    let error = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.timeline.missingVideo");
    assert_eq!(error.params["shotIndex"], 1, "0-based position of the shot");
    assert_eq!(error.params["shotId"], missing.to_string());
}

#[tokio::test]
async fn a_missing_episode_is_not_found() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let error = env
        .engine
        .timeline_get(env.series_id(), tc_domain::EpisodeId::new())
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

// ------------------------------------------------------------------------------ edit_update

#[tokio::test]
async fn trim_subtitle_and_volumes_are_saved_and_change_the_timeline_for_free() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let first = env.shot(0);
    let patch = EditPatch {
        voice_volume_db: Some(-3.0),
        sfx_volume_db: Some(-8.0),
        loudness_target_lufs: Some(-16.0),
        subtitles: SubtitlePatch {
            max_words_per_chunk: Some(2),
            overrides: [(first, Some("  Texte corrigé à la main  ".to_owned()))].into(),
            ..SubtitlePatch::default()
        },
        shot_trims: [(
            first,
            Trim {
                in_s: 0.2,
                out_s: Some(0.8),
            },
        )]
        .into(),
        ..EditPatch::default()
    };

    let updated = env.edit(patch).await.unwrap();

    assert_eq!(
        updated,
        env.on_disk(),
        "the returned episode is the saved one"
    );
    assert_eq!(updated.edit.voice_volume_db, -3.0);
    assert_eq!(updated.edit.sfx_volume_db, -8.0);
    assert_eq!(updated.edit.loudness_target_lufs, -16.0);
    assert_eq!(updated.edit.subtitles.max_words_per_chunk, 2);
    assert_eq!(
        updated
            .edit
            .subtitles
            .overrides
            .get(&first)
            .map(String::as_str),
        Some("Texte corrigé à la main"),
        "the corrected text is trimmed"
    );
    assert_eq!(
        updated.shot(first).unwrap().trim,
        Trim {
            in_s: 0.2,
            out_s: Some(0.8)
        }
    );
    assert_eq!(updated.stage, EpisodeStage::Assembly);

    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let trimmed = timeline
        .segments
        .iter()
        .find_map(|segment| match &segment.kind {
            SegmentKind::Shot {
                shot_id,
                source_in_s,
                source_duration_s,
                ..
            } if *shot_id == first => Some((*source_in_s, *source_duration_s)),
            _ => None,
        })
        .unwrap();
    assert!((trimmed.0 - 0.2).abs() < 1e-6 && (trimmed.1 - 0.6).abs() < 1e-6);
    assert!((timeline.voice_events[0].gain_db + 3.0).abs() < 1e-6);
    let words: Vec<_> = timeline
        .subtitles
        .iter()
        .filter(|chunk| chunk.shot_id == first)
        .collect();
    let spoken: Vec<&str> = words
        .iter()
        .flat_map(|chunk| chunk.words.iter().map(|word| word.text.as_str()))
        .collect();
    assert_eq!(spoken, ["Texte", "corrigé", "à", "la", "main"]);
    assert!(words.iter().all(|chunk| chunk.words.len() <= 2));
    env.assert_nothing_paid();
}

#[tokio::test]
async fn a_blank_correction_removes_it_and_a_null_music_removes_the_music() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let first = env.shot(0);
    let correct = |text: Option<&str>| EditPatch {
        subtitles: SubtitlePatch {
            overrides: [(first, text.map(str::to_owned))].into(),
            ..SubtitlePatch::default()
        },
        ..EditPatch::default()
    };

    for blank in [None, Some("   ")] {
        env.edit(correct(Some("à la main"))).await.unwrap();
        assert_eq!(env.on_disk().edit.subtitles.overrides.len(), 1);
        env.edit(correct(blank)).await.unwrap();
        assert!(env.on_disk().edit.subtitles.overrides.is_empty());
    }

    // Music: give it one, then take it away with an explicit `null`.
    let file = env.user_audio("theme", 2.0);
    env.engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &file,
            true,
        )
        .await
        .unwrap();
    assert!(env.on_disk().edit.music.is_some());
    // An absent `music` leaves it alone, an explicit `null` removes it.
    let patch: EditPatch = serde_json::from_str(r#"{"voiceVolumeDb": -1.0}"#).unwrap();
    assert_eq!(patch.music, None);
    assert!(env.edit(patch).await.unwrap().edit.music.is_some());
    let patch: EditPatch = serde_json::from_str(r#"{"music": null}"#).unwrap();
    assert_eq!(patch.music, Some(None));
    assert_eq!(env.edit(patch).await.unwrap().edit.music, None);
}

#[tokio::test]
async fn an_invalid_patch_is_refused_whole_and_nothing_is_written() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let first = env.shot(0);
    let before = std::fs::read(env.episode_dir().join("episode.json")).unwrap();

    // A trim that ends before it starts, a corrupted volume, an unknown shot, a too long
    // correction, a cover on a shot that does not exist.
    let ghost = ShotId::new();
    let error = env
        .edit(EditPatch {
            voice_volume_db: Some(f32::NAN),
            sfx_volume_db: Some(500.0),
            loudness_target_lufs: Some(3.0),
            subtitles: SubtitlePatch {
                max_words_per_chunk: Some(0),
                overrides: [(first, Some("x".repeat(401)))].into(),
                ..SubtitlePatch::default()
            },
            cover: CoverPatch {
                shot_id: Some(Some(ghost)),
                title: Some(Some("t".repeat(61))),
            },
            shot_trims: [
                (
                    first,
                    Trim {
                        in_s: 0.5,
                        out_s: Some(0.2),
                    },
                ),
                (ghost, Trim::default()),
            ]
            .into(),
            ..EditPatch::default()
        })
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Validation);
    let override_path = format!("edit.subtitles.overrides.{first}");
    for (path, code) in [
        ("edit.voiceVolumeDb", "voiceVolumeDb.outOfRange"),
        ("edit.sfxVolumeDb", "sfxVolumeDb.outOfRange"),
        ("edit.loudnessTargetLufs", "loudnessTargetLufs.outOfRange"),
        (
            "edit.subtitles.maxWordsPerChunk",
            "maxWordsPerChunk.outOfRange",
        ),
        (override_path.as_str(), "text.tooLong"),
        ("edit.cover.shotId", "shotId.unknown"),
        ("edit.cover.title", "title.tooLong"),
        ("script.shots[0].trim.outS", "outS.outOfRange"),
    ] {
        assert!(
            violations(&error).contains(&(path.to_owned(), code.to_owned())),
            "expected {path}: {code} in {:?}",
            violations(&error)
        );
    }
    assert!(
        violations(&error)
            .iter()
            .any(|(path, code)| path.starts_with("shotTrims") && code == "shotId.unknown"),
        "{:?}",
        violations(&error)
    );
    let after = std::fs::read(env.episode_dir().join("episode.json")).unwrap();
    assert_eq!(before, after, "a refused patch changes nothing");
}

#[tokio::test]
async fn a_trim_that_leaves_nothing_of_the_clip_is_refused() {
    require_ffmpeg!();
    let env = Env::plain().await;
    // The clips last one second.
    let error = env
        .edit(EditPatch {
            shot_trims: [(
                env.shot(0),
                Trim {
                    in_s: 4.0,
                    out_s: None,
                },
            )]
            .into(),
            ..EditPatch::default()
        })
        .await
        .unwrap_err();
    assert_violation(&error, "script.shots[0].trim.inS", "inS.outOfRange");
}

#[tokio::test]
async fn music_and_sound_effects_must_point_to_a_file_of_the_episode() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let ghost_file = MediaRef::Asset {
        path: AssetPath::new("media/ghost.mp3").unwrap(),
    };
    let error = env
        .edit(EditPatch {
            music: Some(Some(MusicTrack::new(ghost_file.clone()))),
            sfx_cues: [(env.shot(0), vec![SfxCue::new(ghost_file, 0.5)])].into(),
            ..EditPatch::default()
        })
        .await
        .unwrap_err();
    assert_violation(&error, "edit.music.media", "media.missing");
    assert_violation(&error, "script.shots[0].sfx[0].asset", "media.missing");

    // A take that is not in the episode.
    let error = env
        .edit(EditPatch {
            music: Some(Some(MusicTrack::new(MediaRef::Take {
                take_id: tc_domain::TakeId::new(),
            }))),
            ..EditPatch::default()
        })
        .await
        .unwrap_err();
    assert_violation(&error, "edit.music.media", "media.unknown");
}

#[tokio::test]
async fn sound_effect_cues_replace_those_of_the_shot() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let file = env.user_audio("door", 0.5);
    let imported = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Sfx,
            &file,
            true,
        )
        .await
        .unwrap();
    let asset = MediaRef::Asset {
        path: imported.asset.clone(),
    };
    let first = env.shot(0);
    let cue = SfxCue::new(asset.clone(), 0.4);
    let updated = env
        .edit(EditPatch {
            sfx_cues: [(first, vec![cue.clone()])].into(),
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert_eq!(updated.shot(first).unwrap().sfx, vec![cue.clone()]);

    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    assert_eq!(timeline.sfx_events.len(), 1);
    assert_eq!(timeline.sfx_events[0].cue_id, cue.id);

    // An empty list removes them.
    let updated = env
        .edit(EditPatch {
            sfx_cues: [(first, Vec::new())].into(),
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert!(updated.shot(first).unwrap().sfx.is_empty());
}

#[tokio::test]
async fn editing_is_allowed_from_assembly_only() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.tweak(|episode| episode.stage = EpisodeStage::StoryboardValidated)
        .await;
    let error = env
        .edit(EditPatch {
            voice_volume_db: Some(-2.0),
            ..EditPatch::default()
        })
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert_eq!(env.on_disk().edit.voice_volume_db, 0.0);
}

#[tokio::test]
async fn editing_an_exported_episode_asks_for_a_new_export() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.tweak(|episode| episode.stage = EpisodeStage::Exported)
        .await;

    // Nothing changes: the export is still the current one.
    let same = env.edit(EditPatch::default()).await.unwrap();
    assert_eq!(same.stage, EpisodeStage::Exported);
    let same = env
        .edit(EditPatch {
            voice_volume_db: Some(0.0),
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert_eq!(same.stage, EpisodeStage::Exported, "same value, same video");

    // A real change: the video on disk is out of date, the UI offers to export again.
    let changed = env
        .edit(EditPatch {
            voice_volume_db: Some(-2.0),
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert_eq!(changed.stage, EpisodeStage::Assembly);
    assert_eq!(env.on_disk().stage, EpisodeStage::Assembly);
}

#[tokio::test]
async fn an_edit_announces_the_change_to_the_ui() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.sink.take();
    env.edit(EditPatch {
        sfx_volume_db: Some(-9.0),
        ..EditPatch::default()
    })
    .await
    .unwrap();
    assert!(env.sink.events().contains(&EngineEvent::EpisodeUpdated {
        series_id: env.series_id(),
        episode_id: env.episode_id(),
    }));
}

// ---------------------------------------------------------------------------- media_import

#[tokio::test]
async fn music_cannot_be_imported_without_the_rights() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let file = env.user_audio("theme", 2.0);

    let error = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &file,
            false,
        )
        .await
        .unwrap_err();

    assert_violation(&error, "rightsConfirmed", "rights.required");
    assert!(
        media_files(&env.episode_dir()).is_empty(),
        "nothing was copied"
    );
    assert_eq!(env.on_disk().edit.music, None);
}

#[tokio::test]
async fn imported_music_becomes_the_music_of_the_episode() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let file = env.user_audio("theme", 2.0);

    let imported = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &file,
            true,
        )
        .await
        .unwrap();

    assert_eq!(imported.asset.as_str(), "media/music-01.mp3");
    assert!(env.episode_dir().join("media/music-01.mp3").is_file());
    assert!(file.is_file(), "the file of the user is copied, not moved");
    let music = env.on_disk().edit.music.unwrap();
    assert_eq!(
        music.media,
        MediaRef::Asset {
            path: imported.asset.clone()
        }
    );
    assert_eq!(music.volume_db, -14.0);
    assert!(music.ducking);
    assert_eq!(imported.episode.edit.music, Some(music));

    // The next import is a new file: the previous music stays on disk.
    let other = env.user_audio("other", 1.0);
    let second = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &other,
            true,
        )
        .await
        .unwrap();
    assert_eq!(second.asset.as_str(), "media/music-02.mp3");
    assert_eq!(media_files(&env.episode_dir()).len(), 2);

    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    assert!(timeline.music.unwrap().file.ends_with("media/music-02.mp3"));
    env.assert_nothing_paid();
}

#[tokio::test]
async fn an_imported_sound_effect_is_returned_to_be_placed_and_changes_no_music() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let file = env.user_audio("door", 0.5);

    let imported = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Sfx,
            &file,
            true,
        )
        .await
        .unwrap();

    assert_eq!(imported.asset.as_str(), "media/sfx-01.mp3");
    assert!(env.episode_dir().join(imported.asset.as_str()).is_file());
    assert_eq!(env.on_disk().edit.music, None);
    assert!(
        env.on_disk().shots().iter().all(|shot| shot.sfx.is_empty()),
        "the UI places the cue"
    );

    // The rights are asked for sound effects too.
    let error = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Sfx,
            &file,
            false,
        )
        .await
        .unwrap_err();
    assert_violation(&error, "rightsConfirmed", "rights.required");
}

#[tokio::test]
async fn a_file_that_is_not_audio_and_another_kind_are_refused() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let text = env.tmp.path().join("notes.mp3");
    std::fs::write(&text, "this is not a sound").unwrap();
    let error = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &text,
            true,
        )
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.unsupportedMedia");
    assert!(media_files(&env.episode_dir()).is_empty());

    let file = env.user_audio("theme", 1.0);
    let error = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Voice,
            &file,
            true,
        )
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.media.kindNotSupported");

    let error = env
        .engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &env.tmp.path().join("missing.mp3"),
            true,
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

// ------------------------------------------------------------- music_generate, sfx_generate

#[tokio::test]
async fn generated_music_is_a_paid_job_that_becomes_the_music_when_it_completes() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let audio = std::fs::read(env.user_audio("generated", 3.0)).unwrap();
    env.script_audio(audio.clone());

    let generation = env
        .engine
        .music_generate(
            env.series_id(),
            env.episode_id(),
            "  un thème jazzy et léger  ",
            20.0,
        )
        .await
        .unwrap();

    // The cost is announced, and held, before anything runs.
    let job_id = generation.job_id.expect("a job");
    assert!(generation.estimate > UsdMicros::ZERO);
    let job = env.engine.db().get_job(job_id).unwrap().unwrap();
    assert_eq!(job.estimated, generation.estimate);
    assert_eq!(job.capability, Capability::Music);
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(
        env.generated_calls(),
        0,
        "nothing runs before the queue starts"
    );

    env.engine.start_jobs().await.unwrap();
    env.wait_job(job_id, JobState::Succeeded).await;

    assert_eq!(env.generated_calls(), 1, "paid once");
    let episode = env.on_disk();
    let music = episode.edit.music.expect("the music of the episode");
    let MediaRef::Asset { path } = &music.media else {
        panic!("a generated music is a file of media/: {music:?}");
    };
    assert!(path.as_str().starts_with("media/music-"), "{path}");
    assert_eq!(
        std::fs::read(env.episode_dir().join(path.as_str())).unwrap(),
        audio
    );
    assert_eq!(music.volume_db, -14.0);
    assert!(music.ducking);
    let ledger = env
        .engine
        .db()
        .entries_for_episode(env.episode_id())
        .unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].capability, Capability::Music);

    // The prompt reached the provider, trimmed, as an instrumental.
    let submitted: Vec<_> = env
        .fal
        .submitted()
        .into_iter()
        .chain(env.eleven.submitted())
        .collect();
    let tc_providers::GenRequest::Music(request) = &submitted[0].1 else {
        panic!("a music request, got {:?}", submitted[0].1);
    };
    assert_eq!(request.prompt, "un thème jazzy et léger");
    assert!(request.instrumental);
    assert!((request.duration_s - 20.0).abs() < f32::EPSILON);
}

#[tokio::test]
async fn a_generated_sound_effect_is_placed_on_its_shot_when_it_completes() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.script_audio(std::fs::read(env.user_audio("boom", 1.0)).unwrap());
    let shot = env.shot(1);

    let generation = env
        .engine
        .sfx_generate(
            env.series_id(),
            env.episode_id(),
            shot,
            "une porte qui claque",
            1.5,
            0.75,
        )
        .await
        .unwrap();
    let job_id = generation.job_id.unwrap();
    assert!(generation.estimate > UsdMicros::ZERO);
    let job = env.engine.db().get_job(job_id).unwrap().unwrap();
    assert_eq!(job.shot_id, Some(shot), "the job says which shot it is for");

    env.engine.start_jobs().await.unwrap();
    env.wait_job(job_id, JobState::Succeeded).await;

    let episode = env.on_disk();
    let cues = &episode.shot(shot).unwrap().sfx;
    assert_eq!(cues.len(), 1, "{cues:?}");
    assert!((cues[0].at_s - 0.75).abs() < 1e-6);
    let MediaRef::Asset { path } = &cues[0].asset else {
        panic!("a generated sound is a file of media/: {:?}", cues[0].asset);
    };
    assert!(path.as_str().starts_with("media/sfx-"), "{path}");
    assert!(env.episode_dir().join(path.as_str()).is_file());
    assert_eq!(episode.edit.music, None, "music is untouched");
    assert!(
        episode
            .shots()
            .iter()
            .filter(|s| s.id != shot)
            .all(|s| s.sfx.is_empty()),
        "only that shot gets the cue"
    );
    // It is on the timeline of the video.
    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    assert_eq!(timeline.sfx_events.len(), 1);
}

#[tokio::test]
async fn generating_media_needs_a_valid_request_and_a_stage_that_allows_it() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let (series, episode) = (env.series_id(), env.episode_id());

    let error = env
        .engine
        .music_generate(series, episode, "   ", 20.0)
        .await
        .unwrap_err();
    assert_violation(&error, "prompt", "prompt.empty");
    for bad in [0.0, -1.0, f32::NAN, 100_000.0] {
        let error = env
            .engine
            .music_generate(series, episode, "un thème", bad)
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{bad}: {error:?}");
        assert!(
            violations(&error)
                .iter()
                .any(|(path, _)| path == "durationS"),
            "{bad}: {:?}",
            violations(&error)
        );
    }
    let error = env
        .engine
        .sfx_generate(series, episode, ShotId::new(), "boum", 1.0, 0.0)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    let error = env
        .engine
        .sfx_generate(series, episode, env.shot(0), "boum", 1.0, -0.5)
        .await
        .unwrap_err();
    assert_violation(&error, "atS", "atS.outOfRange");

    env.tweak(|episode| episode.stage = EpisodeStage::ScriptDraft)
        .await;
    let error = env
        .engine
        .music_generate(series, episode, "un thème", 20.0)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    let error = env
        .engine
        .sfx_generate(series, episode, env.shot(0), "boum", 1.0, 0.0)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    let file = env.user_audio("theme", 1.0);
    let error = env
        .engine
        .media_import(series, episode, TakeKind::Music, &file, true)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
    assert!(media_files(&env.episode_dir()).is_empty());

    env.assert_nothing_paid();
    assert!(
        env.engine
            .db()
            .list_jobs(&tc_store::db::JobFilter::episode(episode))
            .unwrap()
            .is_empty(),
        "a refused request queues nothing"
    );
}

#[tokio::test]
async fn the_cost_of_generated_media_is_shown_before_anything_is_queued() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let (series, episode) = (env.series_id(), env.episode_id());

    let music = env
        .engine
        .media_estimate(series, episode, TakeKind::Music, 20.0)
        .await
        .unwrap();
    let sfx = env
        .engine
        .media_estimate(series, episode, TakeKind::Sfx, 2.0)
        .await
        .unwrap();
    assert!(music > UsdMicros::ZERO && sfx > UsdMicros::ZERO);
    // Asking is free: nothing is queued, held or paid.
    assert!(
        env.engine
            .db()
            .list_jobs(&tc_store::db::JobFilter::episode(episode))
            .unwrap()
            .is_empty()
    );
    env.assert_nothing_paid();

    // It is exactly what the generation then holds against the cap.
    let generation = env
        .engine
        .music_generate(series, episode, "un thème", 20.0)
        .await
        .unwrap();
    assert_eq!(generation.estimate, music);
    let generation = env
        .engine
        .sfx_generate(series, episode, env.shot(0), "boum", 2.0, 0.0)
        .await
        .unwrap();
    assert_eq!(generation.estimate, sfx);

    // What cannot be generated cannot be estimated either.
    let error = env
        .engine
        .media_estimate(series, episode, TakeKind::Video, 2.0)
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.media.kindNotSupported");
    for bad in [0.0, f32::NAN, 100_000.0] {
        let error = env
            .engine
            .media_estimate(series, episode, TakeKind::Music, bad)
            .await
            .unwrap_err();
        assert!(
            violations(&error)
                .iter()
                .any(|(path, _)| path == "durationS"),
            "{bad}: {:?}",
            violations(&error)
        );
    }
    env.tweak(|episode| episode.stage = EpisodeStage::ScriptDraft)
        .await;
    let error = env
        .engine
        .media_estimate(series, episode, TakeKind::Music, 20.0)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::StageLocked);
}

#[tokio::test]
async fn asking_again_for_the_same_music_is_free_and_calls_no_provider() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.script_audio(std::fs::read(env.user_audio("generated", 3.0)).unwrap());
    let first = env
        .engine
        .music_generate(env.series_id(), env.episode_id(), "un thème jazzy", 20.0)
        .await
        .unwrap();
    env.engine.start_jobs().await.unwrap();
    env.wait_job(first.job_id.unwrap(), JobState::Succeeded)
        .await;
    assert_eq!(env.generated_calls(), 1);

    // Another music in between, then the same request again: served by the cache.
    let file = env.user_audio("other", 1.0);
    env.engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &file,
            true,
        )
        .await
        .unwrap();
    let again = env
        .engine
        .music_generate(env.series_id(), env.episode_id(), "un thème jazzy", 20.0)
        .await
        .unwrap();

    assert_eq!(again.job_id, None, "no job: nothing to pay");
    assert_eq!(again.estimate, first.estimate, "what it would have cost");
    assert_eq!(env.generated_calls(), 1, "the provider was not asked again");
    assert_eq!(
        env.engine
            .db()
            .entries_for_episode(env.episode_id())
            .unwrap()
            .len(),
        1,
        "paid once"
    );
    let music = env.on_disk().edit.music.expect("the music is back");
    let MediaRef::Asset { path } = &music.media else {
        panic!("{music:?}");
    };
    assert!(path.as_str().starts_with("media/music-"), "{path}");
    assert!(env.episode_dir().join(path.as_str()).is_file());
}

#[tokio::test]
async fn generating_music_respects_the_budget_cap() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.tweak(|episode| episode.budget_cap = UsdMicros::new(1))
        .await;

    let error = env
        .engine
        .music_generate(env.series_id(), env.episode_id(), "un thème", 20.0)
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::BudgetExceeded);
    assert_eq!(env.generated_calls(), 0);
}

// ------------------------------------------------------------------- preview and export

#[tokio::test]
async fn the_preview_is_a_fast_540_by_960_video_that_leaves_the_stage_alone() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.tweak(|episode| episode.stage = EpisodeStage::Exported)
        .await;
    env.sink.take();

    let id = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let (output, publication) = env.done(id).await;

    assert_eq!(output, env.episode_dir().join("render/preview.mp4"));
    assert_eq!(publication, None, "a preview has no publication text");
    let info = env.probe(&output).await;
    assert_eq!((info.meta.width, info.meta.height), (Some(540), Some(960)));
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert!(info.has_audio);
    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!(
        (duration - timeline.total_duration_s).abs() < 0.15,
        "{duration} vs {}",
        timeline.total_duration_s
    );
    assert_eq!(
        env.on_disk().stage,
        EpisodeStage::Exported,
        "a preview is not an edit"
    );
    assert!(exports(&env.episode_dir()).is_empty(), "no export folder");
    env.assert_nothing_paid();

    // The UI saw it advance, in order, from the start to the end.
    let progress = env.progress(id);
    assert!(progress.len() >= 3, "{progress:?}");
    assert!(
        progress.windows(2).all(|pair| pair[0].1 <= pair[1].1),
        "progress never goes backwards: {progress:?}"
    );
    assert!(progress.iter().all(|(_, p)| (0.0..=1.0).contains(p)));
    let phases: Vec<&str> = progress.iter().map(|(phase, _)| phase.as_str()).collect();
    assert!(phases.contains(&"encode"), "{phases:?}");
    assert!(
        !env.sink
            .events()
            .iter()
            .any(|event| matches!(event, EngineEvent::RenderFailed { .. }))
    );
}

#[tokio::test]
async fn the_export_produces_the_video_the_cover_and_the_publication_text() {
    require_ffmpeg!();
    let env = Env::new().await;
    env.sink.take();

    let id = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let (video, publication) = env.done(id).await;
    let publication = publication.expect("an export announces its publication text");

    // `exports/<YYYYMMDD-HHMMSS>/{episode.mp4, cover.png, publication.txt}`.
    let folders = exports(&env.episode_dir());
    assert_eq!(folders.len(), 1, "{folders:?}");
    let folder = env.episode_dir().join("exports").join(&folders[0]);
    let stamp = folders[0].as_bytes();
    assert!(
        stamp.len() == 15
            && stamp[8] == b'-'
            && stamp
                .iter()
                .enumerate()
                .all(|(i, b)| i == 8 || b.is_ascii_digit()),
        "{}",
        folders[0]
    );
    assert_eq!(video, folder.join("episode.mp4"));
    assert_eq!(publication, folder.join("publication.txt"));

    // The video: 1080x1920, H.264 + AAC, as long as the timeline (SC-008).
    let info = env.probe(&video).await;
    assert_eq!(
        (info.meta.width, info.meta.height),
        (Some(1080), Some(1920))
    );
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!(
        (duration - timeline.total_duration_s).abs() < 0.15,
        "{duration} vs {}",
        timeline.total_duration_s
    );

    // The cover (FR-034a).
    let cover = env.probe(&folder.join("cover.png")).await;
    assert_eq!(
        (cover.meta.width, cover.meta.height),
        (Some(1080), Some(1920))
    );
    assert_eq!(cover.video_codec.as_deref(), Some("png"));

    // The publication text: the caption, the hashtags and the AI label reminder.
    let text = std::fs::read_to_string(&publication).unwrap();
    assert!(text.contains("Le rose, c'est une attitude"), "{text}");
    assert!(text.contains("#humour #cartoon"), "{text}");
    assert!(text.contains("Contenu généré par IA"), "{text}");

    // The stage moves on, and the UI is told before it is told the render is done.
    assert_eq!(env.on_disk().stage, EpisodeStage::Exported);
    let events = env.sink.events();
    let updated = events
        .iter()
        .position(|event| matches!(event, EngineEvent::EpisodeUpdated { .. }))
        .expect("episode://updated");
    let done = events
        .iter()
        .position(|event| matches!(event, EngineEvent::RenderDone { .. }))
        .expect("render://done");
    assert!(updated < done);
    let progress = env.progress(id);
    assert!(
        progress.windows(2).all(|pair| pair[0].1 <= pair[1].1),
        "{progress:?}"
    );
    env.assert_nothing_paid();
    // SC-006: no key in the workspace, exports included.
    secrets_audit(env.engine.workspace_root(), &[TEST_KEY]).expect("no key in the workspace");
}

#[tokio::test]
async fn re_exporting_after_a_trim_a_subtitle_and_a_music_change_calls_no_provider() {
    require_ffmpeg!();
    // Scenario 4 and SC-007: editing and exporting again costs nothing and asks nothing.
    let env = Env::plain().await;
    let first = env.shot(0);
    let id = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let (first_video, _) = env.done(id).await;
    assert_eq!(env.on_disk().stage, EpisodeStage::Exported);

    // Cut the start of a shot, correct a subtitle, add the music of the user, change a volume.
    let file = env.user_audio("theme", 2.0);
    env.engine
        .media_import(
            env.series_id(),
            env.episode_id(),
            TakeKind::Music,
            &file,
            true,
        )
        .await
        .unwrap();
    let edited = env
        .edit(EditPatch {
            shot_trims: [(
                first,
                Trim {
                    in_s: 0.3,
                    out_s: None,
                },
            )]
            .into(),
            subtitles: SubtitlePatch {
                overrides: [(first, Some("Texte corrigé".to_owned()))].into(),
                ..SubtitlePatch::default()
            },
            voice_volume_db: Some(-2.0),
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert_eq!(
        edited.stage,
        EpisodeStage::Assembly,
        "the export on disk is out of date"
    );

    let id = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let (second_video, publication) = env.done(id).await;

    assert_ne!(
        first_video, second_video,
        "a new export, the old one is kept"
    );
    assert!(first_video.is_file() && second_video.is_file());
    assert!(publication.unwrap().is_file());
    assert_eq!(exports(&env.episode_dir()).len(), 2);
    assert_eq!(env.on_disk().stage, EpisodeStage::Exported);
    let info = env.probe(&second_video).await;
    assert_eq!(
        (info.meta.width, info.meta.height),
        (Some(1080), Some(1920))
    );
    env.assert_nothing_paid();
}

#[tokio::test]
async fn a_second_render_of_the_same_episode_is_refused_while_one_runs() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let first = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .unwrap();

    for attempt in 0..2 {
        let error = if attempt == 0 {
            env.engine
                .export_render(env.series_id(), env.episode_id())
                .await
        } else {
            env.engine
                .preview_render(env.series_id(), env.episode_id())
                .await
        }
        .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Conflict, "{error:?}");
        assert_eq!(error.i18n_key, "errors.render.inProgress");
        assert_eq!(error.params["renderId"], first.to_string());
    }
    assert!(
        exports(&env.episode_dir()).is_empty(),
        "the refused export left nothing"
    );

    // Once the first one ended, a new one can start.
    env.done(first).await;
    let again = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    assert_ne!(again, first);
    env.done(again).await;
}

#[tokio::test]
async fn a_failed_export_leaves_no_folder_and_frees_the_episode() {
    require_ffmpeg!();
    let env = Env::plain().await;
    // A clip that disappeared from the disk after the script was validated.
    let timeline = env
        .engine
        .timeline_get(env.series_id(), env.episode_id())
        .await
        .unwrap();
    let SegmentKind::Shot { video, .. } = &timeline.segments[1].kind else {
        panic!("a shot");
    };
    std::fs::remove_file(env.episode_dir().join(video)).unwrap();

    let id = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap();

    match env.finished(id).await {
        Outcome::Failed(error) => {
            assert_eq!(error.i18n_key, "errors.render.missingInput", "{error:?}");
            assert_eq!(error.kind, AppErrorKind::NotFound);
        }
        Outcome::Done { output_path, .. } => panic!("it cannot have worked: {output_path}"),
    }
    assert!(exports(&env.episode_dir()).is_empty(), "no half export");
    assert_eq!(env.on_disk().stage, EpisodeStage::Assembly);
    env.assert_nothing_paid();
    // The episode is free again: another attempt is not refused as "in progress" (it fails
    // for the same missing clip, the way a render does).
    let id = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .expect("the episode is not busy any more");
    assert!(matches!(env.finished(id).await, Outcome::Failed(_)));
}

#[tokio::test]
async fn cancelling_an_export_stops_it_and_leaves_no_output() {
    require_ffmpeg!();
    let env = Env::new().await;
    let id = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap();

    assert!(
        env.engine.render_cancel(id),
        "a running render is cancelled"
    );

    match env.finished(id).await {
        Outcome::Failed(error) => {
            assert_eq!(error.i18n_key, "errors.render.cancelled", "{error:?}");
        }
        Outcome::Done { output_path, .. } => panic!("cancelled, but it finished: {output_path}"),
    }
    assert!(
        exports(&env.episode_dir()).is_empty(),
        "no export folder: {:?}",
        exports(&env.episode_dir())
    );
    assert_eq!(env.on_disk().stage, EpisodeStage::Assembly, "not exported");
    assert!(
        !env.engine.render_cancel(id),
        "a render that ended cannot be cancelled again"
    );
    assert!(!env.engine.render_cancel(RenderId::new()), "unknown render");
    env.assert_nothing_paid();

    // The episode can be rendered again.
    let id = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    env.done(id).await;
}

#[tokio::test]
async fn nothing_is_rendered_before_assembly_or_without_the_videos() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.tweak(|episode| episode.stage = EpisodeStage::StoryboardValidated)
        .await;
    for preview in [true, false] {
        let result = if preview {
            env.engine
                .preview_render(env.series_id(), env.episode_id())
                .await
        } else {
            env.engine
                .export_render(env.series_id(), env.episode_id())
                .await
        };
        assert_eq!(result.unwrap_err().kind, AppErrorKind::StageLocked);
    }

    // At the right stage, a shot without its video is named, before anything starts.
    let missing = env.shot(2);
    env.tweak(move |episode| {
        episode.stage = EpisodeStage::Assembly;
        episode
            .shot_mut(missing)
            .unwrap()
            .active
            .set(TakeKind::Video, None);
    })
    .await;
    let error = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.timeline.missingVideo");
    assert_eq!(error.params["shotIndex"], 2);
    assert!(exports(&env.episode_dir()).is_empty());
    // The refused attempt did not keep the episode busy.
    env.tweak(move |episode| {
        let shot = episode.shot_mut(missing).unwrap();
        let id = shot.takes_of(TakeKind::Video)[0].id;
        shot.active.set(TakeKind::Video, Some(id));
    })
    .await;
    let id = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    env.done(id).await;
}

#[tokio::test]
async fn an_export_without_a_key_image_for_the_cover_is_refused_up_front() {
    require_ffmpeg!();
    let env = Env::plain().await;
    env.tweak(|episode| {
        for shot in &mut episode.script.as_mut().unwrap().shots {
            shot.active.set(TakeKind::Keyframe, None);
        }
    })
    .await;

    let error = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap_err();

    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.cover.noKeyframe");
    assert!(exports(&env.episode_dir()).is_empty());
    assert_eq!(env.on_disk().stage, EpisodeStage::Assembly);
}

// ------------------------------------------------------- non-commercial models (T081, FR-041)

/// Points the active take of `kind` of the shots `at` to the model `provider_id/model`.
async fn set_model(env: &Env, kind: TakeKind, at: &[usize], provider_id: &str, model: &str) {
    let shots: Vec<ShotId> = at.iter().map(|&index| env.shot(index)).collect();
    let model = ModelRef::new(provider(provider_id), model);
    env.tweak(move |episode| {
        for id in shots {
            let shot = episode.shot_mut(id).unwrap();
            let active = shot.active.get(kind).expect("an active take");
            shot.takes
                .list_mut(kind)
                .unwrap()
                .iter_mut()
                .find(|take| take.id == active)
                .unwrap()
                .model = Some(model.clone());
        }
    })
    .await;
}

fn options(acknowledged: bool) -> ExportOptions {
    ExportOptions {
        acknowledge_noncommercial: acknowledged,
    }
}

fn used(env: &Env, indexes: &[usize]) -> Vec<NonCommercialShot> {
    indexes
        .iter()
        .map(|&index| NonCommercialShot {
            shot_id: env.shot(index),
            index: u32::try_from(index).unwrap(),
        })
        .collect()
}

fn query(env: &Env) -> Vec<NonCommercialUse> {
    env.engine
        .episode_noncommercial_models(env.series_id(), env.episode_id())
        .unwrap()
}

#[tokio::test]
async fn the_active_voices_of_a_non_commercial_model_are_listed_with_their_licence() {
    require_ffmpeg!();
    let env = Env::plain().await;
    // Shots 0 and 1 speak (the third is silent): Voxtral says the first, Ming the second.
    set_model(&env, TakeKind::Voice, &[0], "voix", "voxtral").await;
    set_model(&env, TakeKind::Voice, &[1], "voix", "ming").await;

    let listed = query(&env);

    assert_eq!(listed.len(), 1, "{listed:?}");
    let voxtral = &listed[0];
    assert_eq!(voxtral.model, "voix/voxtral");
    assert_eq!(voxtral.license, "CC BY-NC 4.0");
    assert_eq!(voxtral.capability, Capability::Voice);
    assert!(!voxtral.display_name.is_empty());
    assert_eq!(voxtral.shots, used(&env, &[0]));

    // Both voices of Voxtral: both shots, in script order.
    set_model(&env, TakeKind::Voice, &[1], "voix", "voxtral").await;
    let listed = query(&env);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].shots, used(&env, &[0, 1]));

    // It goes to the UI as JSON.
    let json = serde_json::to_value(&listed).unwrap();
    assert_eq!(json[0]["model"], "voix/voxtral");
    assert_eq!(json[0]["license"], "CC BY-NC 4.0");
    assert_eq!(json[0]["capability"], "Voice");
    assert_eq!(json[0]["shots"][1]["index"], 1);
    assert!(json[0]["shots"][0]["shotId"].is_string());
    assert!(json[0]["displayName"].is_string());
    env.assert_nothing_paid();
}

#[tokio::test]
async fn commercial_unknown_and_inactive_models_are_not_listed() {
    require_ffmpeg!();
    let env = Env::plain().await;
    // The voices of the fixture come from a model the catalog does not know: nothing to report.
    assert_eq!(query(&env), Vec::new());

    // Ming (MIT) and ElevenLabs are commercial.
    set_model(&env, TakeKind::Voice, &[0], "voix", "ming").await;
    set_model(&env, TakeKind::Voice, &[1], "elevenlabs", "eleven_v3").await;
    assert_eq!(query(&env), Vec::new());

    // A model removed from the catalog since is not listed (it cannot be judged).
    set_model(&env, TakeKind::Voice, &[0], "voix", "voxtral-gone").await;
    assert_eq!(query(&env), Vec::new());

    // A Voxtral take that is not the active one is not what the export uses.
    let first = env.shot(0);
    env.tweak(move |episode| {
        let shot = episode.shot_mut(first).unwrap();
        let mut spare: Take = shot.active_take(TakeKind::Voice).unwrap().clone();
        spare.id = TakeId::new();
        spare.origin = TakeOrigin::Imported;
        spare.model = Some(ModelRef::new(ProviderId::new("voix").unwrap(), "voxtral"));
        shot.takes.voice.push(spare);
    })
    .await;
    assert_eq!(query(&env), Vec::new());
    env.assert_nothing_paid();
}

#[tokio::test]
async fn any_active_take_of_a_non_commercial_model_is_listed_not_only_voices() {
    require_ffmpeg!();
    let env = Env::plain().await;
    // The catalog of the user says that a video model has a research-only licence.
    std::fs::write(
        env.engine.workspace_root().join(CATALOG_OVERRIDE_FILE),
        serde_json::json!({
            "catalogVersion": 1,
            "updatedAt": "2026-11-26",
            "defaults": {},
            "models": [{
                "provider": "fal",
                "modelId": "fal-ai/research-video",
                "capability": "Video",
                "displayName": "Research video",
                "pricing": {"kind": "PerSecond", "usdMicrosPerSecond": 1000},
                "license": {"name": "Research only", "commercialUse": false},
                "outputPath": "video.url"
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert!(env.engine.reload_catalog().is_empty());
    set_model(
        &env,
        TakeKind::Video,
        &[2, 0],
        "fal",
        "fal-ai/research-video",
    )
    .await;
    set_model(&env, TakeKind::Voice, &[1], "voix", "voxtral").await;

    let listed = query(&env);

    let models: Vec<&str> = listed.iter().map(|item| item.model.as_str()).collect();
    assert_eq!(models, ["fal/fal-ai/research-video", "voix/voxtral"]);
    assert_eq!(listed[0].license, "Research only");
    assert_eq!(listed[0].capability, Capability::Video);
    assert_eq!(listed[0].shots, used(&env, &[0, 2]));
    assert_eq!(listed[1].shots, used(&env, &[1]));
}

#[tokio::test]
async fn the_list_of_a_missing_episode_is_not_found() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let error = env
        .engine
        .episode_noncommercial_models(env.series_id(), tc_domain::EpisodeId::new())
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn an_export_with_a_non_commercial_voice_is_refused_without_confirmation() {
    require_ffmpeg!();
    let env = Env::plain().await;
    set_model(&env, TakeKind::Voice, &[0, 1], "voix", "voxtral").await;
    env.sink.take();

    // Neither the plain call nor an explicit "no" starts anything.
    let plain = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap_err();
    let explicit = env
        .engine
        .export_render_with(env.series_id(), env.episode_id(), options(false))
        .await
        .unwrap_err();

    for error in [&plain, &explicit] {
        assert_eq!(error.kind, AppErrorKind::Validation, "{error:?}");
        assert_eq!(error.i18n_key, "errors.noncommercialExport");
        let models = error.params["models"].as_str().unwrap();
        assert!(
            models.contains("voix/voxtral") && models.contains("CC BY-NC 4.0"),
            "{models}"
        );
        assert_eq!(error.params["uses"][0]["model"], "voix/voxtral");
        assert_eq!(error.params["uses"][0]["license"], "CC BY-NC 4.0");
        assert_eq!(
            error.params["uses"][0]["shots"].as_array().unwrap().len(),
            2
        );
    }
    // Nothing was written, nothing was announced, the stage is unchanged.
    assert!(exports(&env.episode_dir()).is_empty());
    assert_eq!(env.on_disk().stage, EpisodeStage::Assembly);
    assert!(
        env.sink
            .events()
            .iter()
            .all(|event| !matches!(event, EngineEvent::RenderProgress { .. }))
    );
    env.assert_nothing_paid();

    // Only exports are asked to confirm: the preview is free and goes on, and the refusal did
    // not keep the episode busy.
    let preview = env
        .engine
        .preview_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    env.done(preview).await;
    env.assert_nothing_paid();
}

#[tokio::test]
async fn a_confirmed_export_with_a_non_commercial_voice_goes_through_for_free() {
    require_ffmpeg!();
    let env = Env::plain().await;
    set_model(&env, TakeKind::Voice, &[0], "voix", "voxtral").await;

    let id = env
        .engine
        .export_render_with(env.series_id(), env.episode_id(), options(true))
        .await
        .unwrap();
    let (video, publication) = env.done(id).await;

    assert!(video.exists());
    assert!(publication.expect("publication text").exists());
    assert_eq!(exports(&env.episode_dir()).len(), 1);
    assert_eq!(env.on_disk().stage, EpisodeStage::Exported);
    env.assert_nothing_paid();
}

#[tokio::test]
async fn an_export_without_non_commercial_model_needs_no_confirmation() {
    require_ffmpeg!();
    let env = Env::plain().await;
    set_model(&env, TakeKind::Voice, &[0, 1], "voix", "ming").await;
    assert_eq!(query(&env), Vec::new());

    // As before: the plain call works, and so does a confirmation nobody needed.
    let first = env
        .engine
        .export_render(env.series_id(), env.episode_id())
        .await
        .unwrap();
    env.done(first).await;
    let second = env
        .engine
        .export_render_with(env.series_id(), env.episode_id(), options(true))
        .await
        .unwrap();
    env.done(second).await;

    assert_eq!(exports(&env.episode_dir()).len(), 2);
    env.assert_nothing_paid();
}

// ------------------------------------------------------------------------------ the cover

#[tokio::test]
async fn the_cover_preview_is_a_free_1080_by_1920_image_of_the_chosen_shot() {
    require_ffmpeg!();
    let env = Env::plain().await;

    let default = env
        .engine
        .cover_preview(env.series_id(), env.episode_id(), None, None)
        .await
        .unwrap();
    let chosen = env
        .engine
        .cover_preview(
            env.series_id(),
            env.episode_id(),
            Some(env.shot(2)),
            Some("Un autre titre".to_owned()),
        )
        .await
        .unwrap();

    assert_eq!(default, chosen, "always the same file, replaced");
    assert!(default.ends_with("/render/cover-preview.png"), "{default}");
    let image = env.absolute(&default);
    let info = env.probe(&image).await;
    assert_eq!(
        (info.meta.width, info.meta.height),
        (Some(1080), Some(1920))
    );
    // A preview is not a decision: the episode is untouched.
    assert_eq!(env.on_disk(), env.episode);
    env.assert_nothing_paid();

    // The cover shot and the title are decisions only once saved with `edit_update`.
    let updated = env
        .edit(EditPatch {
            cover: CoverPatch {
                shot_id: Some(Some(env.shot(1))),
                title: Some(Some("Le rose, c'est beau".to_owned())),
            },
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert_eq!(updated.edit.cover.shot_id, Some(env.shot(1)));
    assert_eq!(
        updated.edit.cover.title.as_deref(),
        Some("Le rose, c'est beau")
    );
    let updated = env
        .edit(EditPatch {
            cover: CoverPatch {
                shot_id: Some(None),
                title: Some(Some("   ".to_owned())),
            },
            ..EditPatch::default()
        })
        .await
        .unwrap();
    assert_eq!(updated.edit.cover.shot_id, None, "back to the first shot");
    assert_eq!(
        updated.edit.cover.title, None,
        "back to the title of the episode"
    );
}

#[tokio::test]
async fn the_cover_preview_refuses_what_it_cannot_draw() {
    require_ffmpeg!();
    let env = Env::plain().await;
    let (series, episode) = (env.series_id(), env.episode_id());

    let error = env
        .engine
        .cover_preview(series, episode, Some(ShotId::new()), None)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);

    let error = env
        .engine
        .cover_preview(series, episode, None, Some("t".repeat(61)))
        .await
        .unwrap_err();
    assert_violation(&error, "title", "title.tooLong");

    let bare = env.shot(1);
    env.tweak(move |episode| {
        episode
            .shot_mut(bare)
            .unwrap()
            .active
            .set(TakeKind::Keyframe, None)
    })
    .await;
    let error = env
        .engine
        .cover_preview(series, episode, Some(bare), None)
        .await
        .unwrap_err();
    assert_eq!(error.i18n_key, "errors.cover.shotWithoutKeyframe");
}

// ------------------------------------------------------------------------------ the fonts

#[tokio::test]
async fn the_fonts_folder_is_set_by_the_shell() {
    require_ffmpeg!();
    let env = Env::plain().await;
    assert_eq!(env.engine.fonts_dir(), Some(fonts_dir()));
    env.engine.set_fonts_dir(PathBuf::from("/elsewhere/fonts"));
    assert_eq!(
        env.engine.fonts_dir(),
        Some(PathBuf::from("/elsewhere/fonts"))
    );
}
