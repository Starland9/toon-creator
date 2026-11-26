//! Real-ffmpeg tests of the renderer (T056): generated media laid out like an episode folder
//! (shots, voices, sound effects, music) and a series folder (intro, end card, jingle, logo) are
//! assembled by [`render`] and the resulting MP4 is inspected with ffprobe and `ebur128`.
//! Clips are 1-3 s long to keep the suite fast; tests skip cleanly when ffmpeg is missing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use tc_domain::{LogoPosition, SubtitlePreset};
use tc_render::probe::{FfmpegTools, locate, probe};
use tc_render::progress::{CancelToken, RenderProgress};
use tc_render::render::{RenderError, RenderJob, RenderProfile, render};
use tc_render::timeline::{
    AudioClipRef, BrandingAudioEvent, LogoOverlay, MusicBed, Segment, SegmentKind, SfxEvent,
    SubtitleChunk, SubtitleWord, Timeline, VoiceEvent,
};
use tc_testkit::media::{AudioFormat, make_audio, make_png, make_video};
use tc_testkit::require_ffmpeg;

const SHOT_1: &str = "0193b2c4-0000-7000-8000-0000000000a1";
const SHOT_2: &str = "0193b2c4-0000-7000-8000-0000000000a2";
const SHOT_3: &str = "0193b2c4-0000-7000-8000-0000000000a3";
const CUE: &str = "0193b2c4-0000-7000-8000-0000000000c1";

/// An episode folder and a series folder full of generated media, and the timeline over them:
///
/// ```text
/// 0-2 s shot 1 (1080x1920)   2-3 s intro (square image)   3-5 s shot 2 (1920x1080, cropped)
/// 5-7 s shot 3 (1 s clip + 1 s hold)                        7-8 s end card (1080x1920 image)
/// ```
struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    episode: PathBuf,
    series: PathBuf,
    timeline: Timeline,
}

impl Fixture {
    fn job(&self, profile: RenderProfile, tools: &FfmpegTools, output: &str) -> RenderJob {
        RenderJob {
            tools: tools.clone(),
            timeline: self.timeline.clone(),
            episode_dir: self.episode.clone(),
            series_dir: self.series.clone(),
            render_dir: self.episode.join("render"),
            fonts_dir: None,
            font_family: "DejaVu Sans".to_owned(),
            subtitle_preset: SubtitlePreset::TikTokBold,
            loudness_target_lufs: -14.0,
            profile,
            output: self.root.join(output),
        }
    }
}

fn dir(path: PathBuf) -> PathBuf {
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn rel(root: &Path, file: &Path) -> PathBuf {
    file.strip_prefix(root).unwrap().to_path_buf()
}

fn word(text: &str, start_s: f64, end_s: f64) -> SubtitleWord {
    SubtitleWord {
        text: text.to_owned(),
        start_s,
        end_s,
    }
}

fn shot(id: &str, video: PathBuf, source_s: f64, extend_s: f64, start_s: f64) -> Segment {
    Segment {
        start_s,
        duration_s: source_s + extend_s,
        kind: SegmentKind::Shot {
            shot_id: id.parse().unwrap(),
            video,
            source_in_s: 0.0,
            source_duration_s: source_s,
            needs_extend_s: extend_s,
            strip_audio: true,
        },
    }
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let episode = dir(root.join("episode"));
    let series = dir(root.join("series"));

    let shots = dir(episode.join("shots"));
    let shot1 = make_video(&shots, "shot1", 2.0, 1080, 1920, true);
    let shot2 = make_video(&shots, "shot2", 2.0, 1920, 1080, false);
    let shot3 = make_video(&shots, "shot3", 1.0, 540, 960, true);
    let voices = dir(episode.join("voices"));
    let voice1 = make_audio(&voices, "v1", 1.2, AudioFormat::Wav);
    let voice2 = make_audio(&voices, "v2", 1.0, AudioFormat::Mp3);
    let voice3 = make_audio(&voices, "v3", 1.5, AudioFormat::Wav);
    let boom = make_audio(&dir(episode.join("sfx")), "boom", 0.5, AudioFormat::Mp3);
    // Shorter than the video: the bed must loop.
    let bed = make_audio(&dir(episode.join("music")), "bed", 3.0, AudioFormat::Mp3);

    let branding = dir(series.join("branding"));
    let intro = make_png(&branding, "intro", 800, 800, [200, 60, 60]);
    let end = make_png(&branding, "end", 1080, 1920, [40, 80, 200]);
    let logo = make_png(&branding, "logo", 240, 120, [250, 250, 250]);
    let jingle = make_audio(&branding, "jingle", 1.5, AudioFormat::Wav);

    let jingle_ref = AudioClipRef {
        file: rel(&series, &jingle),
        in_s: 0.0,
        out_s: 1.0,
        fade_out_s: 0.3,
    };
    let jingle_event = |at_s: f64| BrandingAudioEvent {
        file: rel(&series, &jingle),
        at_s,
        in_s: 0.0,
        duration_s: 1.0,
        fade_out_s: 0.3,
    };

    let timeline = Timeline {
        segments: vec![
            shot(SHOT_1, rel(&episode, &shot1), 2.0, 0.0, 0.0),
            Segment {
                start_s: 2.0,
                duration_s: 1.0,
                kind: SegmentKind::Intro {
                    media: rel(&series, &intro),
                    video: false,
                    audio: Some(jingle_ref.clone()),
                },
            },
            shot(SHOT_2, rel(&episode, &shot2), 2.0, 0.0, 3.0),
            shot(SHOT_3, rel(&episode, &shot3), 1.0, 1.0, 5.0),
            Segment {
                start_s: 7.0,
                duration_s: 1.0,
                kind: SegmentKind::EndCard {
                    media: rel(&series, &end),
                    video: false,
                    audio: Some(jingle_ref),
                },
            },
        ],
        voice_events: vec![
            VoiceEvent {
                shot_id: SHOT_1.parse().unwrap(),
                file: rel(&episode, &voice1),
                at_s: 0.25,
                duration_s: 1.2,
                gain_db: 0.0,
            },
            VoiceEvent {
                shot_id: SHOT_2.parse().unwrap(),
                file: rel(&episode, &voice2),
                at_s: 3.25,
                duration_s: 1.0,
                gain_db: -2.0,
            },
            VoiceEvent {
                shot_id: SHOT_3.parse().unwrap(),
                file: rel(&episode, &voice3),
                at_s: 5.25,
                duration_s: 1.5,
                gain_db: 0.0,
            },
        ],
        sfx_events: vec![SfxEvent {
            shot_id: SHOT_1.parse().unwrap(),
            cue_id: CUE.parse().unwrap(),
            file: rel(&episode, &boom),
            at_s: 1.0,
            gain_db: -6.0,
        }],
        branding_audio_events: vec![jingle_event(2.0), jingle_event(7.0)],
        music: Some(MusicBed {
            file: rel(&episode, &bed),
            gain_db: -14.0,
            ducking: true,
            start_offset_s: 0.5,
            mute_ranges: vec![(2.0, 3.0), (7.0, 8.0)],
        }),
        subtitles: vec![
            SubtitleChunk {
                shot_id: SHOT_1.parse().unwrap(),
                start_s: 0.25,
                end_s: 1.45,
                words: vec![word("Bonjour", 0.25, 0.7), word("tout", 0.75, 1.0)],
            },
            SubtitleChunk {
                shot_id: SHOT_2.parse().unwrap(),
                start_s: 3.25,
                end_s: 4.25,
                words: vec![word("le", 3.25, 3.6), word("monde", 3.6, 4.25)],
            },
        ],
        logo: Some(LogoOverlay {
            image: rel(&series, &logo),
            position: LogoPosition::TopLeft,
            opacity: 0.85,
            width_pct: 18.0,
            visible_ranges: vec![(0.0, 2.0), (3.0, 7.0)],
        }),
        total_duration_s: 8.0,
    };

    Fixture {
        _tmp: tmp,
        root,
        episode,
        series,
        timeline,
    }
}

async fn tools() -> FfmpegTools {
    locate(None).await.expect("ffmpeg and ffprobe on PATH")
}

/// Collects every progress event of a render.
#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<RenderProgress>>>);

impl Events {
    fn callback(&self) -> impl Fn(RenderProgress) + Send + Sync + 'static {
        let events = Arc::clone(&self.0);
        move |p| events.lock().unwrap().push(p)
    }

    fn all(&self) -> Vec<RenderProgress> {
        self.0.lock().unwrap().clone()
    }

    fn normalizations(&self) -> usize {
        self.all()
            .iter()
            .filter(|p| matches!(p, RenderProgress::Normalizing { .. }))
            .count()
    }
}

/// Integrated loudness of the audio of `path` in LUFS, measured with `ebur128`.
fn loudness_lufs(path: &Path) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(path)
        .args(["-vn", "-af", "ebur128=peak=true", "-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let summary = stderr
        .rsplit_once("Summary:")
        .unwrap_or_else(|| panic!("no ebur128 summary in: {stderr}"))
        .1;
    let line = summary
        .lines()
        .find(|l| l.trim_start().starts_with("I:"))
        .unwrap_or_else(|| panic!("no integrated loudness in: {summary}"));
    line.trim_start()
        .trim_start_matches("I:")
        .trim()
        .trim_end_matches("LUFS")
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("cannot parse `{line}`: {e}"))
}

/// Waits (briefly) until no process mentions `root` on its command line: ffmpeg runs with the
/// absolute path of at least one fixture file, so a leftover ffmpeg would show up here.
#[cfg(unix)]
fn assert_no_ffmpeg_running_on(root: &Path) {
    let pattern = root.to_string_lossy().into_owned();
    for _ in 0..40 {
        let running = Command::new("pgrep")
            .args(["-f", &pattern])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !running {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("an ffmpeg process is still running on {pattern}");
}

#[cfg(not(unix))]
fn assert_no_ffmpeg_running_on(_root: &Path) {}

fn partial_files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.to_string_lossy().ends_with(".part.mp4"))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn final_render_is_1080x1920_h264_aac_with_the_timeline_duration_and_14_lufs() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let events = Events::default();

    let out = render(
        fx.job(RenderProfile::Final, &tools, "final.mp4"),
        events.callback(),
        CancelToken::new(),
    )
    .await
    .expect("render succeeds");

    assert_eq!(out.path, fx.root.join("final.mp4"));
    assert!(out.path.is_file());
    assert!(
        (out.duration_s - fx.timeline.total_duration_s).abs() <= 0.15,
        "reported duration {}",
        out.duration_s
    );
    let info = probe(&tools, &out.path).await.unwrap();
    assert_eq!(info.meta.width, Some(1080));
    assert_eq!(info.meta.height, Some(1920));
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert!(info.has_audio);
    assert!((f64::from(info.fps.unwrap()) - 30.0).abs() < 0.01);
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!(
        (duration - fx.timeline.total_duration_s).abs() <= 0.15,
        "duration {duration}"
    );
    let lufs = loudness_lufs(&out.path);
    assert!((lufs + 14.0).abs() <= 1.5, "loudness {lufs} LUFS");

    // Nothing but the final file is left next to the output.
    assert!(partial_files(&fx.root).is_empty());

    // Progress: every segment normalized, then mixing, loudness, encoding 0..=1, done.
    let all = events.all();
    assert_eq!(events.normalizations(), 5);
    let first = |pred: &dyn Fn(&RenderProgress) -> bool| all.iter().position(pred).unwrap();
    let last_norm = all
        .iter()
        .rposition(|p| matches!(p, RenderProgress::Normalizing { .. }))
        .unwrap();
    let mixing = first(&|p| matches!(p, RenderProgress::Mixing));
    let loudness = first(&|p| matches!(p, RenderProgress::Loudness));
    let encoding = first(&|p| matches!(p, RenderProgress::Encoding { .. }));
    assert!(last_norm < mixing && mixing < loudness && loudness < encoding);
    assert_eq!(all.last(), Some(&RenderProgress::Done));
    let mut previous = 0.0;
    for p in &all {
        if let RenderProgress::Encoding { progress } = p {
            assert!((0.0..=1.0).contains(progress), "progress {progress}");
            assert!(*progress >= previous, "progress went backwards");
            previous = *progress;
        }
    }
    assert!((previous - 1.0).abs() < f64::EPSILON, "encoding ends at 1");
}

#[tokio::test(flavor = "multi_thread")]
async fn preview_is_540x960_and_a_subtitle_change_reuses_the_cached_segments() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let render_dir = fx.episode.join("render");

    let first = Events::default();
    let out = render(
        fx.job(RenderProfile::Preview, &tools, "preview.mp4"),
        first.callback(),
        CancelToken::new(),
    )
    .await
    .expect("preview renders");
    let info = probe(&tools, &out.path).await.unwrap();
    assert_eq!(info.meta.width, Some(540));
    assert_eq!(info.meta.height, Some(960));
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!(
        (duration - fx.timeline.total_duration_s).abs() <= 0.15,
        "duration {duration}"
    );
    assert_eq!(first.normalizations(), 5);
    let cached = |dir: &Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("seg-"))
            .count()
    };
    assert_eq!(cached(&render_dir), 5);

    // A subtitle edit changes nothing the segments depend on.
    let mut edited = fx.job(RenderProfile::Preview, &tools, "preview2.mp4");
    edited.timeline.subtitles[0].words[0].text = "Salut".to_owned();
    let second = Events::default();
    render(edited, second.callback(), CancelToken::new())
        .await
        .expect("second preview renders");
    assert_eq!(second.normalizations(), 0, "segments come from the cache");
    assert_eq!(cached(&render_dir), 5);

    // Trimming one shot re-normalizes that shot only.
    let mut trimmed = fx.job(RenderProfile::Preview, &tools, "preview.mp4");
    if let SegmentKind::Shot { source_in_s, .. } = &mut trimmed.timeline.segments[2].kind {
        *source_in_s = 0.5;
    }
    let third = Events::default();
    render(trimmed, third.callback(), CancelToken::new())
        .await
        .expect("third preview renders");
    assert_eq!(third.normalizations(), 1);
    assert_eq!(
        third
            .all()
            .into_iter()
            .find(|p| matches!(p, RenderProgress::Normalizing { .. })),
        Some(RenderProgress::Normalizing { i: 2, n: 5 })
    );

    // The work files of every run are gone; only the cache and the outputs remain.
    let leftovers: Vec<_> = std::fs::read_dir(&render_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("seg-"))
        .collect();
    assert!(leftovers.is_empty(), "work files left: {leftovers:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bare_timeline_still_gets_a_silent_aac_track() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let mut job = fx.job(RenderProfile::Preview, &tools, "bare.mp4");
    let first = job.timeline.segments[0].clone();
    job.timeline = Timeline {
        segments: vec![first],
        voice_events: vec![],
        sfx_events: vec![],
        branding_audio_events: vec![],
        music: None,
        subtitles: vec![],
        logo: None,
        total_duration_s: 2.0,
    };
    // No subtitles: libass is not needed.
    job.tools.has_libass = false;

    let out = render(job, |_| {}, CancelToken::new())
        .await
        .expect("bare render succeeds");
    let info = probe(&tools, &out.path).await.unwrap();
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!(info.meta.width, Some(540));
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!((duration - 2.0).abs() <= 0.15, "duration {duration}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_before_the_start_returns_cancelled_and_writes_nothing() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let token = CancelToken::new();
    token.cancel();

    let result = render(
        fx.job(RenderProfile::Preview, &tools, "never.mp4"),
        |_| {},
        token,
    )
    .await;

    assert!(matches!(result, Err(RenderError::Cancelled)), "{result:?}");
    assert!(!fx.root.join("never.mp4").exists());
    assert!(partial_files(&fx.root).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_while_encoding_kills_ffmpeg_and_removes_the_partial_output() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let token = CancelToken::new();
    let cancel = token.clone();
    let seen_encoding = Arc::new(Mutex::new(false));
    let seen = Arc::clone(&seen_encoding);

    let result = render(
        fx.job(RenderProfile::Final, &tools, "cancelled.mp4"),
        move |p| {
            if matches!(p, RenderProgress::Encoding { progress } if progress > 0.0) {
                *seen.lock().unwrap() = true;
                cancel.cancel();
            }
        },
        token,
    )
    .await;

    assert!(matches!(result, Err(RenderError::Cancelled)), "{result:?}");
    assert!(*seen_encoding.lock().unwrap(), "the encode had started");
    assert_no_ffmpeg_running_on(&fx.root);
    assert!(!fx.root.join("cancelled.mp4").exists());
    assert!(partial_files(&fx.root).is_empty());
    let render_dir = fx.episode.join("render");
    let stray: Vec<_> = std::fs::read_dir(&render_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("seg-") || name.contains(".part"))
        .collect();
    assert!(stray.is_empty(), "work files left: {stray:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_input_is_reported_before_anything_runs() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    std::fs::remove_file(fx.episode.join("shots/shot2.mp4")).unwrap();
    let events = Events::default();

    let result = render(
        fx.job(RenderProfile::Preview, &tools, "missing.mp4"),
        events.callback(),
        CancelToken::new(),
    )
    .await;

    match result {
        Err(RenderError::MissingInput { path }) => assert!(path.ends_with("shots/shot2.mp4")),
        other => panic!("expected MissingInput, got {other:?}"),
    }
    assert!(events.all().is_empty(), "nothing started");
    assert!(!fx.root.join("missing.mp4").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_render_kills_ffmpeg_and_cleans_up() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let started_tx = Mutex::new(Some(started_tx));
    let job = fx.job(RenderProfile::Final, &tools, "aborted.mp4");

    let task = tokio::spawn(render(
        job,
        move |p| {
            if matches!(p, RenderProgress::Encoding { progress } if progress > 0.0)
                && let Some(tx) = started_tx.lock().unwrap().take()
            {
                let _ = tx.send(());
            }
        },
        CancelToken::new(),
    ));
    started_rx.await.expect("the encode started");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());

    assert_no_ffmpeg_running_on(&fx.root);
    assert!(!fx.root.join("aborted.mp4").exists());
    assert!(partial_files(&fx.root).is_empty());
    let stray: Vec<_> = std::fs::read_dir(fx.episode.join("render"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("seg-"))
        .collect();
    assert!(stray.is_empty(), "work files left: {stray:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_renders_can_share_the_cache_folder_at_once() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;

    let (a, b) = tokio::join!(
        render(
            fx.job(RenderProfile::Preview, &tools, "a.mp4"),
            |_| {},
            CancelToken::new()
        ),
        render(
            fx.job(RenderProfile::Preview, &tools, "b.mp4"),
            |_| {},
            CancelToken::new()
        ),
    );

    for out in [a.expect("first render"), b.expect("second render")] {
        let info = probe(&tools, &out.path).await.unwrap();
        assert_eq!(info.meta.width, Some(540));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    }
    let leftovers: Vec<_> = std::fs::read_dir(fx.episode.join("render"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("seg-") || name.contains(".part"))
        .collect();
    assert!(leftovers.is_empty(), "work files left: {leftovers:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fonts_folder_is_used_and_not_left_behind() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let fonts = dir(fx.root.join("fonts"));
    // Any font file: the system's DejaVu if present, else the folder only holds a non-font file
    // (the copy then has nothing to offer and the system fonts are used).
    let system_font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf");
    if system_font.is_file() {
        std::fs::copy(system_font, fonts.join("DejaVuSans-Bold.ttf")).unwrap();
    }
    std::fs::write(fonts.join("OFL.txt"), "licence").unwrap();
    let mut job = fx.job(RenderProfile::Preview, &tools, "fonts.mp4");
    job.fonts_dir = Some(fonts);

    let out = render(job, |_| {}, CancelToken::new())
        .await
        .expect("render with a fonts folder");

    assert!(out.path.is_file());
    let leftovers: Vec<_> = std::fs::read_dir(fx.episode.join("render"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("seg-"))
        .collect();
    assert!(leftovers.is_empty(), "work files left: {leftovers:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_need_libass_but_a_timeline_without_them_does_not() {
    require_ffmpeg!();
    let fx = fixture();
    let tools = tools().await;
    let mut job = fx.job(RenderProfile::Preview, &tools, "nolibass.mp4");
    job.tools.has_libass = false;

    let result = render(job, |_| {}, CancelToken::new()).await;

    assert!(
        matches!(
            result,
            Err(RenderError::Probe(tc_render::probe::ProbeError::NoLibass))
        ),
        "{result:?}"
    );
    assert!(!fx.root.join("nolibass.mp4").exists());
}

// ---------------------------------------------------------------------------------------------
// Branding videos (FR-008c): an intro or an end card that is a short clip, not an image
// ---------------------------------------------------------------------------------------------

/// Number of video frames of `path`, decoded and counted.
fn frame_count(path: &Path) -> u32 {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("cannot count the frames: {e}"))
}

/// The frame shown `at_s` seconds into `path`, as 54x96 grey pixels.
fn grey_frame(path: &Path, at_s: f64) -> Vec<u8> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &at_s.to_string(), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-vf", "scale=54:96", "-pix_fmt", "gray"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .expect("ffmpeg runs");
    assert_eq!(out.stdout.len(), 54 * 96, "one grey frame at {at_s} s");
    out.stdout
}

/// Mean absolute difference of two grey frames, on a 0..=255 scale.
fn frame_difference(a: &[u8], b: &[u8]) -> f64 {
    let total: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    total as f64 / a.len() as f64
}

/// Mean grey level of the rows `from..to` (of 96) of a grey frame.
fn mean_grey(frame: &[u8], from: usize, to: usize) -> f64 {
    let rows = &frame[from * 54..to * 54];
    rows.iter().map(|v| f64::from(*v)).sum::<f64>() / rows.len() as f64
}

/// Highest sample level, in dB, of `len_s` seconds of the audio of `path` from `start_s`
/// (`volumedetect`).
fn max_volume_db(path: &Path, start_s: f64, len_s: f64) -> f64 {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-ss", &start_s.to_string()])
        .args(["-t", &len_s.to_string(), "-i"])
        .arg(path)
        .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find(|l| l.contains("max_volume:"))
        .unwrap_or_else(|| panic!("no max_volume in: {stderr}"));
    line.rsplit_once("max_volume:")
        .unwrap()
        .1
        .trim()
        .trim_end_matches("dB")
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("cannot parse `{line}`: {e}"))
}

/// One shot (2 s, 1080x1920, silent) and one branding video of `video_s` seconds (1280x720, with
/// a 440 Hz sound of its own) shown for `segment_s` seconds: first as the intro, or last as the end
/// card. `jingle` adds a 1 s branding audio at the start of the branding segment.
fn branding_video_fixture(video_s: f32, segment_s: f64, end_card: bool, jingle: bool) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let episode = dir(root.join("episode"));
    let series = dir(root.join("series"));
    let shot_file = make_video(&dir(episode.join("shots")), "shot", 2.0, 1080, 1920, false);
    let branding = dir(series.join("branding"));
    let clip = make_video(&branding, "clip", video_s, 1280, 720, true);
    let jingle_file = make_audio(&branding, "jingle", 1.0, AudioFormat::Wav);

    let (shot_at, branding_at) = if end_card {
        (0.0, 2.0)
    } else {
        (segment_s, 0.0)
    };
    let (media, video) = (rel(&series, &clip), true);
    let audio = jingle.then(|| AudioClipRef {
        file: rel(&series, &jingle_file),
        in_s: 0.0,
        out_s: 1.0,
        fade_out_s: 0.3,
    });
    let card = Segment {
        start_s: branding_at,
        duration_s: segment_s,
        kind: if end_card {
            SegmentKind::EndCard {
                media,
                video,
                audio: audio.clone(),
            }
        } else {
            SegmentKind::Intro {
                media,
                video,
                audio: audio.clone(),
            }
        },
    };
    let shot = shot(SHOT_1, rel(&episode, &shot_file), 2.0, 0.0, shot_at);
    let segments = if end_card {
        vec![shot, card]
    } else {
        vec![card, shot]
    };
    let timeline = Timeline {
        segments,
        voice_events: vec![],
        sfx_events: vec![],
        branding_audio_events: audio
            .iter()
            .map(|a| BrandingAudioEvent {
                file: a.file.clone(),
                at_s: branding_at,
                in_s: 0.0,
                duration_s: 1.0,
                fade_out_s: 0.3,
            })
            .collect(),
        music: None,
        subtitles: vec![],
        logo: None,
        total_duration_s: 2.0 + segment_s,
    };
    Fixture {
        _tmp: tmp,
        root,
        episode,
        series,
        timeline,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_intro_video_sits_on_a_blur_holds_its_last_frame_and_loses_its_sound() {
    require_ffmpeg!();
    // A 2 s landscape clip in a 3 s intro, then a 2 s shot: 150 frames in all.
    let fx = branding_video_fixture(2.0, 3.0, false, false);
    let tools = tools().await;

    let out = render(
        fx.job(RenderProfile::Final, &tools, "intro-video.mp4"),
        |_| {},
        CancelToken::new(),
    )
    .await
    .expect("render succeeds");

    let info = probe(&tools, &out.path).await.unwrap();
    assert_eq!(info.meta.width, Some(1080));
    assert_eq!(info.meta.height, Some(1920));
    assert!((f64::from(info.fps.unwrap()) - 30.0).abs() < 0.01);
    assert_eq!(frame_count(&out.path), 150);
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!((duration - 5.0).abs() <= 0.05, "duration {duration}");

    // The clip plays, then its last frame stays for the rest of the intro.
    let playing = frame_difference(&grey_frame(&out.path, 0.3), &grey_frame(&out.path, 1.5));
    assert!(playing > 1.0, "the clip moves ({playing})");
    let held = frame_difference(&grey_frame(&out.path, 2.3), &grey_frame(&out.path, 2.9));
    assert!(held < 0.1, "the last frame is held ({held})");

    // Fitted in the middle of the frame, over a blurred copy of itself (not black bars).
    let frame = grey_frame(&out.path, 1.0);
    let bars = mean_grey(&frame, 0, 20);
    assert!(bars > 20.0, "the blurred copy fills the top ({bars})");
    assert!(mean_grey(&frame, 76, 96) > 20.0, "and the bottom");

    // The sound of the clip is gone: with no branding audio the whole video is silent.
    let loudest = max_volume_db(&out.path, 0.0, 5.0);
    assert!(
        loudest < -60.0,
        "the clip's own sound is audible ({loudest} dB)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_end_card_video_is_cut_and_only_the_branding_audio_is_heard() {
    require_ffmpeg!();
    // A 5 s clip in a 3 s end card after a 2 s shot, with a 1 s jingle at the card's start.
    let fx = branding_video_fixture(5.0, 3.0, true, true);
    let tools = tools().await;

    let out = render(
        fx.job(RenderProfile::Final, &tools, "endcard-video.mp4"),
        |_| {},
        CancelToken::new(),
    )
    .await
    .expect("render succeeds");

    let info = probe(&tools, &out.path).await.unwrap();
    assert_eq!(info.meta.width, Some(1080));
    assert_eq!(info.meta.height, Some(1920));
    assert!((f64::from(info.fps.unwrap()) - 30.0).abs() < 0.01);
    assert_eq!(frame_count(&out.path), 150);
    let duration = f64::from(info.meta.duration_s.unwrap());
    assert!((duration - 5.0).abs() <= 0.05, "duration {duration}");

    // The clip is cut, not held: it still moves right up to the end of the card.
    let moving = frame_difference(&grey_frame(&out.path, 4.5), &grey_frame(&out.path, 4.9));
    assert!(moving > 1.0, "the clip plays until the cut ({moving})");

    // Only the jingle is heard: the clip's own 440 Hz sound would fill the 3 s of the card.
    let jingle = max_volume_db(&out.path, 2.0, 1.0);
    assert!(jingle > -30.0, "the jingle is audible ({jingle} dB)");
    let after = max_volume_db(&out.path, 3.4, 1.6);
    assert!(
        after < -60.0,
        "the clip's own sound is audible ({after} dB)"
    );
    let before = max_volume_db(&out.path, 0.0, 1.9);
    assert!(before < -60.0, "the shot is silent ({before} dB)");
}
