//! The renderer: turns a [`Timeline`] and its media into the final MP4 with ffmpeg.
//!
//! [`render`] runs the recipe of research.md §R5 step by step (see [`crate::ffmpeg`] for the
//! exact arguments):
//!
//! 1. every segment is *normalized* to a silent 30 fps clip of the output size, cached in
//!    `render_dir` under a name derived from the BLAKE3 of the source file and of the recipe, so
//!    a later render only redoes the segments whose media or parameters changed (a subtitle
//!    edit redoes none);
//! 2. voices, effects, branding audio and music are mixed (the music ducked by the voices and
//!    muted during the branding) and brought to the loudness target;
//! 3. the segments are concatenated, subtitles and logo burnt in, and the video encoded;
//! 4. video and audio are muxed into `<output>.part.mp4`, which is then renamed to `output`, so
//!    the output either is complete or does not exist.
//!
//! All work files of a run carry a unique prefix and are removed when it ends, however it ends
//! (success, error, cancellation, or the future being dropped); only the segment cache stays.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tc_domain::SubtitlePreset;

pub use crate::ffmpeg::RenderProfile;
use crate::ffmpeg::{
    FPS, MediaRoot, NormalizeInput, SubtitleBurn, loudnorm_apply_args, loudnorm_measure_args,
    mix_args, mux_args, normalize_args, parse_loudnorm_json, run_ffmpeg, video_args,
    video_filtergraph,
};
use crate::probe::{FfmpegTools, ProbeError, probe};
use crate::progress::{CancelToken, RenderProgress, fraction};
use crate::subtitles::write_ass;
use crate::timeline::{Segment, SegmentKind, Timeline};

/// Everything a render needs.
#[derive(Debug, Clone)]
pub struct RenderJob {
    /// The located ffmpeg and ffprobe.
    pub tools: FfmpegTools,
    /// What to render.
    pub timeline: Timeline,
    /// Folder the shot videos, voices, effects and music of the timeline are relative to.
    pub episode_dir: PathBuf,
    /// Folder the branding media (images, videos), audio and logo of the timeline are relative to.
    pub series_dir: PathBuf,
    /// Cache of normalized segments (the episode's `render/` folder); created if missing. Work
    /// files of the run live here too, until it ends.
    pub render_dir: PathBuf,
    /// Folder with the subtitle font files (`.ttf`/`.otf`), `None` to use the system fonts.
    pub fonts_dir: Option<PathBuf>,
    /// Font family of the subtitles.
    pub font_family: String,
    /// Look of the subtitles.
    pub subtitle_preset: SubtitlePreset,
    /// Integrated loudness to reach, in LUFS (-14 for TikTok).
    pub loudness_target_lufs: f64,
    /// Final export or fast preview.
    pub profile: RenderProfile,
    /// The MP4 to write (replaced atomically if it exists).
    pub output: PathBuf,
}

/// A finished render.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOutput {
    /// The MP4 written (the job's `output`, made absolute).
    pub path: PathBuf,
    /// Its duration in seconds, as probed.
    pub duration_s: f64,
}

/// Why a render failed.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// The timeline has no segment or no duration.
    #[error("the timeline has nothing to render")]
    EmptyTimeline,
    /// A media file of the timeline does not exist.
    #[error("media file not found: {}", .path.display())]
    MissingInput {
        /// The file, resolved against the episode or series folder.
        path: PathBuf,
    },
    /// ffmpeg lacks libass (subtitles) or the output cannot be probed.
    #[error(transparent)]
    Probe(#[from] ProbeError),
    /// ffmpeg cannot be started.
    #[error("cannot run {program}: {source}")]
    Spawn {
        /// The program.
        program: String,
        /// The OS error.
        #[source]
        source: io::Error,
    },
    /// ffmpeg ran and failed.
    #[error("ffmpeg failed during {step} ({status}): {stderr}")]
    Ffmpeg {
        /// The step of the render.
        step: &'static str,
        /// The exit status.
        status: String,
        /// The end of its stderr.
        stderr: String,
    },
    /// A file or folder of the render could not be read or written.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The OS error.
        #[source]
        source: io::Error,
    },
    /// The caller cancelled the render; no output was written.
    #[error("the render was cancelled")]
    Cancelled,
}

/// Renders `job.timeline` to `job.output`.
///
/// `progress` is called, in this order, with [`RenderProgress::Normalizing`] (only for the
/// segments not in the cache), `Mixing`, `Loudness`, `Encoding` (0 to 1) and `Done`. Cancelling
/// `cancel` stops the running ffmpeg process, removes every partial file and returns
/// [`RenderError::Cancelled`].
///
/// # Errors
///
/// See [`RenderError`]; nothing is written to `job.output` unless the render succeeded.
pub async fn render(
    job: RenderJob,
    progress: impl Fn(RenderProgress) + Send + Sync,
    cancel: CancelToken,
) -> Result<RenderOutput, RenderError> {
    let progress: &(dyn Fn(RenderProgress) + Send + Sync) = &progress;
    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled);
    }
    let job = resolve_paths(job)?;
    check_inputs(&job)?;
    let burn_subtitles = has_subtitles(&job.timeline);
    if burn_subtitles {
        job.tools.require_libass()?;
    }
    create_dir(&job.render_dir).await?;
    remove_stale_work_files(&job.render_dir).await;
    if let Some(parent) = job.output.parent() {
        create_dir(parent).await?;
    }
    let mut scratch = Scratch::new(&job.render_dir);
    let total_s = job.timeline.total_duration_s;

    // 1. Segments.
    let frames = segment_frames(&job.timeline);
    let n = job.timeline.segments.len();
    let mut segment_files = Vec::with_capacity(n);
    for (i, (segment, frames)) in job.timeline.segments.iter().zip(&frames).enumerate() {
        let name = normalize_segment(
            &job,
            segment,
            *frames,
            (i, n),
            &mut scratch,
            progress,
            &cancel,
        )
        .await?;
        segment_files.push(name);
    }

    // 2. Audio.
    progress(RenderProgress::Mixing);
    let mix = scratch.name("mix.wav");
    let args = mix_args(
        &job.timeline,
        &job.episode_dir,
        &job.series_dir,
        &job.render_dir.join(&mix),
    );
    run_ffmpeg(&job.tools, &job.render_dir, &args, "mixing", &cancel, None).await?;
    progress(RenderProgress::Loudness);
    let audio = normalize_loudness(&job, &mix, &mut scratch, &cancel).await?;

    // 3. Video.
    let burn = if burn_subtitles {
        Some(prepare_subtitles(&job, &mut scratch).await?)
    } else {
        None
    };
    let logo = job
        .timeline
        .logo
        .as_ref()
        .filter(|l| !l.visible_ranges.is_empty());
    let logo_image = logo.map(|l| job.series_dir.join(&l.image));
    let graph = video_filtergraph(n, burn.as_ref(), logo, job.profile);
    let video = scratch.name("video.mp4");
    let args = video_args(
        &segment_files,
        logo_image.as_deref(),
        &graph,
        frames.iter().sum(),
        job.profile,
        &video,
    );
    progress(RenderProgress::Encoding { progress: 0.0 });
    // Never report 100 % before the file is complete.
    let on_position = |position_s: f64| {
        progress(RenderProgress::Encoding {
            progress: fraction(position_s, total_s).min(0.99),
        });
    };
    run_ffmpeg(
        &job.tools,
        &job.render_dir,
        &args,
        "encoding",
        &cancel,
        Some(&on_position),
    )
    .await?;

    // 4. Mux, then publish atomically.
    let part = part_path(&job.output);
    scratch.track(part.clone());
    let args = mux_args(&video, &audio, &part, job.profile);
    run_ffmpeg(&job.tools, &job.render_dir, &args, "muxing", &cancel, None).await?;
    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled);
    }
    progress(RenderProgress::Encoding { progress: 1.0 });
    tokio::fs::rename(&part, &job.output)
        .await
        .map_err(|source| io_error(format!("cannot write {}", job.output.display()), source))?;
    scratch.forget(&part);

    let info = probe(&job.tools, &job.output).await?;
    let duration_s = info.meta.duration_s.map_or(total_s, f64::from);
    progress(RenderProgress::Done);
    Ok(RenderOutput {
        path: job.output,
        duration_s,
    })
}

/// The file written while rendering, renamed to `output` when complete: `final.mp4` ->
/// `final.part.mp4`.
#[must_use]
pub fn part_path(output: &Path) -> PathBuf {
    output.with_extension("part.mp4")
}

/// Number of frames of each segment. Boundaries are rounded to the frame grid on the timeline
/// clock (not per segment), so the rounding errors never add up: the video ends within half a
/// frame of `total_duration_s` whatever the number of segments.
#[must_use]
pub fn segment_frames(timeline: &Timeline) -> Vec<u32> {
    let fps = f64::from(FPS);
    timeline
        .segments
        .iter()
        .map(|segment| {
            let frames = (segment.end_s() * fps).round() - (segment.start_s * fps).round();
            to_frames(frames.max(1.0))
        })
        .collect()
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn to_frames(frames: f64) -> u32 {
    frames as u32
}

/// Name of the cache file of a normalized segment: a BLAKE3 of the source file's content and of
/// the whole ffmpeg recipe (everything but the file paths), shortened to 128 bits.
#[must_use]
pub fn cache_key(source_hash: &str, recipe: &[String]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"toon-creator/normalized-segment/v1\0");
    hasher.update(source_hash.as_bytes());
    hasher.update(&[0]);
    for arg in recipe {
        hasher.update(arg.as_bytes());
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex()[..32].to_owned()
}

// ---------------------------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------------------------

/// How a segment is made and from which file: the recipe input, the folder the file is relative
/// to and the file. A branding video ends up cut or held to the duration of the segment.
fn segment_source(segment: &Segment) -> (NormalizeInput, MediaRoot, &Path) {
    match &segment.kind {
        SegmentKind::Shot {
            video,
            source_in_s,
            source_duration_s,
            ..
        } => (
            NormalizeInput::Clip {
                in_s: *source_in_s,
                duration_s: *source_duration_s,
            },
            MediaRoot::Episode,
            video,
        ),
        SegmentKind::Intro { media, video, .. } | SegmentKind::EndCard { media, video, .. } => (
            if *video {
                NormalizeInput::FittedClip {
                    duration_s: segment.duration_s,
                }
            } else {
                NormalizeInput::Still
            },
            MediaRoot::Series,
            media,
        ),
    }
}

/// Normalizes one segment unless the cache has it; returns its file name in `render_dir`.
async fn normalize_segment(
    job: &RenderJob,
    segment: &Segment,
    frames: u32,
    (i, n): (usize, usize),
    scratch: &mut Scratch,
    progress: &(dyn Fn(RenderProgress) + Send + Sync),
    cancel: &CancelToken,
) -> Result<String, RenderError> {
    let (input, root, file) = segment_source(segment);
    let source = match root {
        MediaRoot::Episode => job.episode_dir.join(file),
        MediaRoot::Series => job.series_dir.join(file),
    };
    let recipe = normalize_args(
        &input,
        frames,
        job.profile,
        Path::new("<input>"),
        Path::new("<output>"),
    );
    let key = cache_key(&hash_file(&source).await?, &recipe);
    let name = format!("seg-{key}.mp4");
    let cached = job.render_dir.join(&name);
    if tokio::fs::try_exists(&cached).await.unwrap_or(false) {
        return Ok(name);
    }

    progress(RenderProgress::Normalizing { i, n });
    let part = scratch.name(&format!("seg-{key}.part.mp4"));
    let args = normalize_args(
        &input,
        frames,
        job.profile,
        &source,
        &job.render_dir.join(&part),
    );
    run_ffmpeg(
        &job.tools,
        &job.render_dir,
        &args,
        "normalizing a segment",
        cancel,
        None,
    )
    .await?;
    tokio::fs::rename(job.render_dir.join(&part), &cached)
        .await
        .map_err(|source| io_error(format!("cannot cache {name}"), source))?;
    Ok(name)
}

/// Brings the mix to the loudness target (two `loudnorm` passes: measure, then a linear gain);
/// returns the file name of the result.
///
/// The mix itself is returned, untouched, when it is silent (`loudnorm` turns silence into NaN)
/// or when the measurement cannot be read (better an unnormalized episode than a failed one).
async fn normalize_loudness(
    job: &RenderJob,
    mix: &str,
    scratch: &mut Scratch,
    cancel: &CancelToken,
) -> Result<String, RenderError> {
    let target = job.loudness_target_lufs;
    let args = loudnorm_measure_args(Path::new(mix), target);
    let stderr = run_ffmpeg(
        &job.tools,
        &job.render_dir,
        &args,
        "measuring the loudness",
        cancel,
        None,
    )
    .await?;
    let measured = match parse_loudnorm_json(&stderr) {
        Some(m) if m.is_silent() => {
            tracing::warn!("the mix is silent: loudness normalization skipped");
            return Ok(mix.to_owned());
        }
        Some(m) => m,
        None => {
            tracing::warn!(
                "the loudnorm measurement is unreadable: loudness normalization skipped"
            );
            return Ok(mix.to_owned());
        }
    };
    let audio = scratch.name("audio.wav");
    let args = loudnorm_apply_args(
        Path::new(mix),
        &job.render_dir.join(&audio),
        target,
        &measured,
    );
    run_ffmpeg(
        &job.tools,
        &job.render_dir,
        &args,
        "normalizing the loudness",
        cancel,
        None,
    )
    .await?;
    Ok(audio)
}

/// Writes the ASS file and a private copy of the fonts into `render_dir`, so that ffmpeg can
/// reach both with plain relative names.
async fn prepare_subtitles(
    job: &RenderJob,
    scratch: &mut Scratch,
) -> Result<SubtitleBurn, RenderError> {
    let ass = scratch.name("subs.ass");
    let text = write_ass(
        &job.timeline.subtitles,
        job.subtitle_preset,
        &job.font_family,
    );
    tokio::fs::write(job.render_dir.join(&ass), text)
        .await
        .map_err(|source| io_error(format!("cannot write {ass}"), source))?;

    let mut fonts_dir = None;
    if let Some(source) = &job.fonts_dir {
        let copy = scratch.name("fonts");
        match copy_fonts(source, &job.render_dir.join(&copy)).await {
            Ok(()) => fonts_dir = Some(copy),
            // The subtitles are still burnt, in a system font.
            Err(e) => tracing::warn!(
                fonts = %source.display(),
                "cannot use the fonts folder, falling back to system fonts: {e}"
            ),
        }
    }
    Ok(SubtitleBurn { ass, fonts_dir })
}

/// Copies the font files (not recursively) of `from` into the new folder `to`.
pub(crate) async fn copy_fonts(from: &Path, to: &Path) -> io::Result<()> {
    let mut entries = tokio::fs::read_dir(from).await?;
    tokio::fs::create_dir_all(to).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let is_font = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["ttf", "otf", "ttc", "otc"].contains(&e.to_ascii_lowercase().as_str())
        });
        if is_font && entry.file_type().await?.is_file() {
            tokio::fs::copy(&path, to.join(entry.file_name())).await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn io_error(context: String, source: io::Error) -> RenderError {
    RenderError::Io { context, source }
}

async fn create_dir(path: &Path) -> Result<(), RenderError> {
    tokio::fs::create_dir_all(path)
        .await
        .map_err(|source| io_error(format!("cannot create {}", path.display()), source))
}

/// Makes every path absolute: ffmpeg runs in `render_dir`, where a relative path would point
/// somewhere else.
fn resolve_paths(mut job: RenderJob) -> Result<RenderJob, RenderError> {
    let absolute = |path: &Path| {
        std::path::absolute(path)
            .map_err(|source| io_error(format!("cannot resolve {}", path.display()), source))
    };
    job.episode_dir = absolute(&job.episode_dir)?;
    job.series_dir = absolute(&job.series_dir)?;
    job.render_dir = absolute(&job.render_dir)?;
    job.output = absolute(&job.output)?;
    job.fonts_dir = job.fonts_dir.as_deref().map(absolute).transpose()?;
    Ok(job)
}

/// Fails before anything runs when the timeline is empty or a media file is missing.
fn check_inputs(job: &RenderJob) -> Result<(), RenderError> {
    let t = &job.timeline;
    if t.segments.is_empty() || t.total_duration_s <= 0.0 {
        return Err(RenderError::EmptyTimeline);
    }
    let episode = |file: &Path| job.episode_dir.join(file);
    let series = |file: &Path| job.series_dir.join(file);
    let mut files: Vec<PathBuf> = Vec::new();
    for segment in &t.segments {
        let (_, root, file) = segment_source(segment);
        files.push(match root {
            MediaRoot::Episode => episode(file),
            MediaRoot::Series => series(file),
        });
    }
    files.extend(t.voice_events.iter().map(|e| episode(&e.file)));
    files.extend(t.sfx_events.iter().map(|e| episode(&e.file)));
    files.extend(t.branding_audio_events.iter().map(|e| series(&e.file)));
    files.extend(t.music.iter().map(|m| episode(&m.file)));
    files.extend(
        t.logo
            .iter()
            .filter(|l| !l.visible_ranges.is_empty())
            .map(|l| series(&l.image)),
    );
    match files.into_iter().find(|path| !path.is_file()) {
        Some(path) => Err(RenderError::MissingInput { path }),
        None => Ok(()),
    }
}

/// Whether any subtitle word is displayable (libass is only needed then).
fn has_subtitles(timeline: &Timeline) -> bool {
    timeline
        .subtitles
        .iter()
        .any(|chunk| chunk.words.iter().any(|w| !w.text.trim().is_empty()))
}

/// BLAKE3 of a file's content, as hex.
async fn hash_file(path: &Path) -> Result<String, RenderError> {
    let file = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> io::Result<String> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(std::fs::File::open(&file)?)?;
        Ok(hasher.finalize().to_hex().to_string())
    })
    .await
    .unwrap_or_else(|e| Err(io::Error::other(e)))
    .map_err(|source| io_error(format!("cannot read {}", path.display()), source))
}

/// Work files left by a run that was killed outright (crash, power loss) are removed once they
/// are this old; a live run's files are far younger.
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether `name` is a work file of some run: `run<pid>-<n>.<what>`.
fn is_work_file_name(name: &str) -> bool {
    name.strip_prefix("run")
        .and_then(|rest| rest.split_once('.'))
        .and_then(|(tag, _)| tag.split_once('-'))
        .is_some_and(|(pid, run)| pid.parse::<u32>().is_ok() && run.parse::<u64>().is_ok())
}

/// Best-effort removal of the stale work files of earlier runs from `dir`.
async fn remove_stale_work_files(dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if !entry.file_name().to_str().is_some_and(is_work_file_name) {
            continue;
        }
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        let stale = meta
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STALE_AFTER);
        if stale {
            let _ = if meta.is_dir() {
                tokio::fs::remove_dir_all(entry.path()).await
            } else {
                tokio::fs::remove_file(entry.path()).await
            };
        }
    }
}

/// The work files of one run: unique names in `render_dir`, all removed on drop (success,
/// error, cancellation, or the render future being dropped). Removing is best effort.
struct Scratch {
    dir: PathBuf,
    tag: String,
    paths: Vec<PathBuf>,
}

impl Scratch {
    fn new(dir: &Path) -> Self {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        Self {
            dir: dir.to_path_buf(),
            tag: format!("run{}-{run}", std::process::id()),
            paths: Vec::new(),
        }
    }

    /// A work file of this run, as a name relative to the render folder.
    fn name(&mut self, suffix: &str) -> String {
        let name = format!("{}.{suffix}", self.tag);
        self.paths.push(self.dir.join(&name));
        name
    }

    /// Also removes `path` (outside the render folder) on drop.
    fn track(&mut self, path: PathBuf) {
        self.paths.push(path);
    }

    /// `path` was moved into place: leave it alone.
    fn forget(&mut self, path: &Path) {
        self.paths.retain(|p| p != path);
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in &self.paths {
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::NormalizeInput;

    fn segment(start_s: f64, duration_s: f64) -> Segment {
        Segment {
            start_s,
            duration_s,
            kind: SegmentKind::Intro {
                media: PathBuf::from("i.png"),
                video: false,
                audio: None,
            },
        }
    }

    fn branding_segment(duration_s: f64, media: &str, video: bool, end_card: bool) -> Segment {
        let (media, audio) = (PathBuf::from(media), None);
        Segment {
            start_s: 0.0,
            duration_s,
            kind: if end_card {
                SegmentKind::EndCard {
                    media,
                    video,
                    audio,
                }
            } else {
                SegmentKind::Intro {
                    media,
                    video,
                    audio,
                }
            },
        }
    }

    fn timeline(segments: Vec<Segment>) -> Timeline {
        let total = segments.last().map_or(0.0, Segment::end_s);
        Timeline {
            segments,
            voice_events: vec![],
            sfx_events: vec![],
            branding_audio_events: vec![],
            music: None,
            subtitles: vec![],
            logo: None,
            total_duration_s: total,
        }
    }

    #[test]
    fn the_part_file_sits_next_to_the_output() {
        assert_eq!(
            part_path(Path::new("/out/ep1.mp4")),
            PathBuf::from("/out/ep1.part.mp4")
        );
        assert_eq!(part_path(Path::new("ep1")), PathBuf::from("ep1.part.mp4"));
    }

    #[test]
    fn frames_are_rounded_on_the_timeline_clock_so_errors_do_not_add_up() {
        // Ten segments of 0.1 s: 3 frames each, 30 in total.
        let t = timeline((0..10).map(|i| segment(f64::from(i) * 0.1, 0.1)).collect());
        let frames = segment_frames(&t);
        assert_eq!(frames.iter().sum::<u32>(), 30);
        // 1.25 s = 37.5 frames: boundaries at 37.5 -> 38, 75 -> 75.
        let t = timeline(vec![segment(0.0, 1.25), segment(1.25, 1.25)]);
        let frames = segment_frames(&t);
        assert_eq!(frames, vec![38, 37]);
        assert_eq!(frames.iter().sum::<u32>(), 75);
    }

    #[test]
    fn a_tiny_segment_still_gets_a_frame() {
        let t = timeline(vec![segment(0.0, 0.001)]);
        assert_eq!(segment_frames(&t), vec![1]);
    }

    #[test]
    fn a_segment_is_made_from_its_media_in_the_right_folder() {
        for end_card in [false, true] {
            // A picture is filtered once and held.
            let still = branding_segment(3.0, "branding/intro.png", false, end_card);
            assert_eq!(
                segment_source(&still),
                (
                    NormalizeInput::Still,
                    MediaRoot::Series,
                    Path::new("branding/intro.png")
                )
            );
            // A video is read as a video, cut to the segment: its own length does not matter.
            let video = branding_segment(2.5, "branding/intro.mp4", true, end_card);
            assert_eq!(
                segment_source(&video),
                (
                    NormalizeInput::FittedClip { duration_s: 2.5 },
                    MediaRoot::Series,
                    Path::new("branding/intro.mp4")
                )
            );
        }
        let shot = Segment {
            start_s: 0.0,
            duration_s: 4.0,
            kind: SegmentKind::Shot {
                shot_id: "0193b2c4-0000-7000-8000-0000000000a1".parse().unwrap(),
                video: PathBuf::from("takes/a.mp4"),
                source_in_s: 0.5,
                source_duration_s: 3.0,
                needs_extend_s: 1.0,
                strip_audio: true,
            },
        };
        assert_eq!(
            segment_source(&shot),
            (
                NormalizeInput::Clip {
                    in_s: 0.5,
                    duration_s: 3.0
                },
                MediaRoot::Episode,
                Path::new("takes/a.mp4")
            )
        );
    }

    #[test]
    fn a_still_and_a_video_of_the_same_content_do_not_share_a_cache_entry() {
        let recipe = |input: NormalizeInput| {
            normalize_args(
                &input,
                90,
                RenderProfile::Final,
                Path::new("<input>"),
                Path::new("<output>"),
            )
        };
        let still = cache_key("aaaa", &recipe(NormalizeInput::Still));
        let video = cache_key(
            "aaaa",
            &recipe(NormalizeInput::FittedClip { duration_s: 3.0 }),
        );
        let cut = cache_key(
            "aaaa",
            &recipe(NormalizeInput::FittedClip { duration_s: 2.0 }),
        );
        assert_ne!(still, video);
        assert_ne!(video, cut, "the cut is part of the recipe");
    }

    #[test]
    fn the_cache_key_follows_the_content_and_the_recipe_not_the_paths() {
        let recipe = |in_s: f64, path: &str| {
            normalize_args(
                &NormalizeInput::Clip {
                    in_s,
                    duration_s: 2.0,
                },
                60,
                RenderProfile::Final,
                Path::new(path),
                Path::new("<output>"),
            )
        };
        let key = cache_key("aaaa", &recipe(0.0, "<input>"));
        assert_eq!(key.len(), 32);
        assert_eq!(key, cache_key("aaaa", &recipe(0.0, "<input>")));
        assert_ne!(key, cache_key("bbbb", &recipe(0.0, "<input>")), "content");
        assert_ne!(key, cache_key("aaaa", &recipe(0.5, "<input>")), "trim");
        let preview = normalize_args(
            &NormalizeInput::Clip {
                in_s: 0.0,
                duration_s: 2.0,
            },
            60,
            RenderProfile::Preview,
            Path::new("<input>"),
            Path::new("<output>"),
        );
        assert_ne!(key, cache_key("aaaa", &preview), "profile");
    }

    #[test]
    fn scratch_names_are_unique_per_run_and_removed_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let (a_name, b_name);
        {
            let mut a = Scratch::new(dir.path());
            let mut b = Scratch::new(dir.path());
            a_name = a.name("mix.wav");
            b_name = b.name("mix.wav");
            assert_ne!(a_name, b_name);
            std::fs::write(dir.path().join(&a_name), b"x").unwrap();
            let fonts = a.name("fonts");
            std::fs::create_dir(dir.path().join(&fonts)).unwrap();
            std::fs::write(dir.path().join(&fonts).join("f.ttf"), b"x").unwrap();
            let kept = dir.path().join("kept.mp4");
            std::fs::write(&kept, b"x").unwrap();
            a.track(kept.clone());
            a.forget(&kept);
        }
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, vec!["kept.mp4".to_owned()]);
    }

    #[tokio::test]
    async fn only_font_files_are_copied() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("fonts");
        std::fs::create_dir(&from).unwrap();
        std::fs::write(from.join("A.TTF"), b"a").unwrap();
        std::fs::write(from.join("b.otf"), b"b").unwrap();
        std::fs::write(from.join("LICENSE.txt"), b"c").unwrap();
        std::fs::create_dir(from.join("sub.ttf")).unwrap();
        let to = dir.path().join("copy");
        copy_fonts(&from, &to).await.unwrap();
        let mut copied: Vec<_> = std::fs::read_dir(&to)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        copied.sort();
        assert_eq!(copied, vec!["A.TTF".to_owned(), "b.otf".to_owned()]);
        assert!(
            copy_fonts(&dir.path().join("missing"), &dir.path().join("x"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn hashing_follows_the_content() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        std::fs::write(&a, b"same").unwrap();
        std::fs::write(&b, b"same").unwrap();
        std::fs::write(&c, b"other").unwrap();
        let (ha, hb, hc) = (
            hash_file(&a).await.unwrap(),
            hash_file(&b).await.unwrap(),
            hash_file(&c).await.unwrap(),
        );
        assert_eq!(ha, hb);
        assert_ne!(ha, hc);
        assert!(hash_file(&dir.path().join("missing")).await.is_err());
    }

    #[test]
    fn an_empty_timeline_is_refused() {
        let job = RenderJob {
            tools: FfmpegTools {
                ffmpeg: PathBuf::from("ffmpeg"),
                ffprobe: PathBuf::from("ffprobe"),
                version: "6.1".to_owned(),
                has_libass: true,
            },
            timeline: timeline(vec![]),
            episode_dir: PathBuf::from("/e"),
            series_dir: PathBuf::from("/s"),
            render_dir: PathBuf::from("/r"),
            fonts_dir: None,
            font_family: String::new(),
            subtitle_preset: SubtitlePreset::TikTokBold,
            loudness_target_lufs: -14.0,
            profile: RenderProfile::Final,
            output: PathBuf::from("/o.mp4"),
        };
        assert!(matches!(
            check_inputs(&job),
            Err(RenderError::EmptyTimeline)
        ));
    }

    #[test]
    fn work_files_are_recognized_by_their_run_tag() {
        assert!(is_work_file_name("run4242-0.mix.wav"));
        assert!(is_work_file_name("run4242-17.fonts"));
        assert!(is_work_file_name("run1-2.seg-abc.part.mp4"));
        assert!(!is_work_file_name("seg-0123.mp4"));
        assert!(!is_work_file_name("run-0.mix.wav"));
        assert!(!is_work_file_name("runner-1.x"));
        assert!(!is_work_file_name("run12.mix.wav"));
        assert!(!is_work_file_name("notes.txt"));
    }

    #[tokio::test]
    async fn only_old_work_files_of_dead_runs_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        let write = |name: &str, age: Option<std::time::SystemTime>| {
            let path = dir.path().join(name);
            std::fs::write(&path, b"x").unwrap();
            if let Some(age) = age {
                std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(age)
                    .unwrap();
            }
        };
        write("run1-0.mix.wav", Some(old));
        write("run1-0.video.mp4", None);
        write("seg-abc.mp4", Some(old));
        let old_dir = dir.path().join("run1-1.fonts");
        std::fs::create_dir(&old_dir).unwrap();

        remove_stale_work_files(dir.path()).await;

        let mut left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        // The fresh work file and the old cache entry stay; so does the fresh folder.
        assert_eq!(
            left,
            vec!["run1-0.video.mp4", "run1-1.fonts", "seg-abc.mp4"]
        );
    }

    #[test]
    fn displayable_subtitles_need_a_non_blank_word() {
        use crate::timeline::{SubtitleChunk, SubtitleWord};
        let chunk = |text: &str| SubtitleChunk {
            shot_id: "0193b2c4-0000-7000-8000-0000000000a1".parse().unwrap(),
            start_s: 0.0,
            end_s: 1.0,
            words: vec![SubtitleWord {
                text: text.to_owned(),
                start_s: 0.0,
                end_s: 1.0,
            }],
        };
        let mut t = timeline(vec![segment(0.0, 1.0)]);
        assert!(!has_subtitles(&t));
        t.subtitles = vec![chunk("  ")];
        assert!(!has_subtitles(&t));
        t.subtitles = vec![chunk("hi")];
        assert!(has_subtitles(&t));
    }
}
