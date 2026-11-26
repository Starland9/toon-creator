//! The ffmpeg recipes of research.md §R5 as pure argument builders (no process is started, so
//! every one of them is unit-tested without ffmpeg), plus [`run_ffmpeg`], the one place where a
//! process is spawned.
//!
//! The pipeline they serve (see [`crate::render`]):
//! 1. [`normalize_args`]: each timeline segment becomes a silent 30 fps `yuv420p` clip of the
//!    output size (cached);
//! 2. [`mix_args`]: voices, effects, branding audio and music become one stereo 48 kHz WAV;
//! 3. [`loudnorm_measure_args`] / [`loudnorm_apply_args`]: that WAV is brought to the loudness
//!    target;
//! 4. [`video_args`]: the segments are concatenated, subtitles and logo are burnt in and the
//!    result is encoded to H.264;
//! 5. [`mux_args`]: video and audio are muxed into the final MP4.
//!
//! Only LGPL-compatible filters are used (`gblur` for the blurred card background, never
//! `boxblur`, `eq`, ...) so that an LGPL ffmpeg build stays an option (research.md §R5).

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tc_domain::LogoPosition;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::probe::FfmpegTools;
use crate::progress::{CancelToken, ProgressParser};
use crate::render::RenderError;
use crate::timeline::{LogoOverlay, Timeline};

/// Frame rate of every output.
pub const FPS: u32 = 30;

/// Sample rate of every audio intermediate and of the output.
pub const SAMPLE_RATE: u32 = 48_000;

/// True-peak ceiling of the loudness normalization, in dBTP.
pub const TRUE_PEAK_DB: f64 = -1.5;

/// Loudness range target of the loudness normalization, in LU.
pub const LOUDNESS_RANGE_LU: f64 = 11.0;

/// Width of the reference canvas the safe zone is expressed in (the ASS `PlayRes`).
const REFERENCE_WIDTH: f64 = 1080.0;

/// Safe zone of TikTok on the 1080x1920 canvas (research.md §R5): the left, right, top and bottom
/// edges of the box that the app's interface does not cover.
const SAFE_LEFT: f64 = 120.0;
const SAFE_RIGHT: f64 = 900.0;
const SAFE_TOP: f64 = 240.0;
const SAFE_BOTTOM: f64 = 1260.0;

/// Ducking of the music under the voices (research.md §R5).
const DUCKING: &str = "sidechaincompress=threshold=.05:ratio=8:attack=20:release=400";

/// Peak ceiling of the mix before loudness normalization (linear). `level=0` turns the limiter's
/// own input normalization off: it must only limit, never change the balance of the mix.
const LIMITER: &str = "alimiter=limit=0.95:level=0";

/// Every input is brought to this before mixing.
const STEREO_48K: &str = "aresample=48000,aformat=channel_layouts=stereo";

/// Holds the last frame forever; the output length is then fixed by `-frames:v`.
const HOLD_LAST_FRAME: &str = "tpad=stop_mode=clone:stop=-1";

/// The output a render produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RenderProfile {
    /// 1080x1920, `libx264 -crf 18 -preset medium`: the file to publish.
    #[default]
    Final,
    /// 540x960, `-preset ultrafast -crf 28`: a fast preview in the app.
    Preview,
}

/// x264 settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoEncode {
    /// x264 preset.
    pub preset: &'static str,
    /// Constant rate factor.
    pub crf: u8,
}

impl RenderProfile {
    /// Frame width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        match self {
            Self::Final => 1080,
            Self::Preview => 540,
        }
    }

    /// Frame height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        match self {
            Self::Final => 1920,
            Self::Preview => 960,
        }
    }

    /// Settings of the final video encode.
    #[must_use]
    pub const fn encode(self) -> VideoEncode {
        match self {
            Self::Final => VideoEncode {
                preset: "medium",
                crf: 18,
            },
            Self::Preview => VideoEncode {
                preset: "ultrafast",
                crf: 28,
            },
        }
    }

    /// Settings of the cached normalized segments (encoded once, so quality over speed).
    #[must_use]
    pub const fn segment_encode(self) -> VideoEncode {
        match self {
            Self::Final => VideoEncode {
                preset: "fast",
                crf: 18,
            },
            Self::Preview => self.encode(),
        }
    }

    /// AAC bitrate of the output.
    #[must_use]
    pub const fn audio_bitrate(self) -> &'static str {
        match self {
            Self::Final => "192k",
            Self::Preview => "128k",
        }
    }

    /// Size of this profile relative to the 1080-wide reference canvas.
    fn scale(self) -> f64 {
        f64::from(self.width()) / REFERENCE_WIDTH
    }
}

/// A number as ffmpeg expects it: at most three decimals, no trailing zeros, never `-0`.
fn num(value: f64) -> String {
    let value = if value.is_finite() { value } else { 0.0 };
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// Whole milliseconds, for `adelay`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn millis(seconds: f64) -> u64 {
    if seconds.is_finite() && seconds > 0.0 {
        (seconds * 1000.0).round() as u64
    } else {
        0
    }
}

fn strings<const N: usize>(items: [&str; N]) -> Vec<String> {
    items.into_iter().map(str::to_owned).collect()
}

fn path_arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Arguments every invocation starts with. Warnings and errors only, no stats line (progress
/// goes through `-progress pipe:1` when wanted), never reads stdin, overwrites its output.
fn base_args() -> Vec<String> {
    strings([
        "-hide_banner",
        "-nostdin",
        "-y",
        "-loglevel",
        "warning",
        "-nostats",
    ])
}

// ---------------------------------------------------------------------------------------------
// 1. Normalizing a segment
// ---------------------------------------------------------------------------------------------

/// What a timeline segment is made from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NormalizeInput {
    /// A video clip: the part starting at `in_s` and lasting `duration_s` (the sound is dropped).
    Clip {
        /// Start of the used part in the clip.
        in_s: f64,
        /// Length of the used part.
        duration_s: f64,
    },
    /// A still image (intro, end card), shown on a blurred copy of itself.
    Still,
    /// A short video (intro, end card), shown on a blurred copy of itself like a still image:
    /// read from its start, cut after `duration_s` (the segment duration) when longer, its last
    /// frame held when shorter; its sound is dropped.
    FittedClip {
        /// Length of the segment: the clip is cut after it.
        duration_s: f64,
    },
}

/// `scale`+`crop` filling the whole frame (the excess is cut off, centred).
fn cover(profile: RenderProfile) -> String {
    let (w, h) = (profile.width(), profile.height());
    format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")
}

/// The picture of a branding card, from `[0:v]` (after `prefix`) to `[v]`: the media fitted inside
/// the frame over a Gaussian-blurred copy of itself scaled to cover the frame (`gblur`, LGPL; the
/// sigma follows the profile), the last frame held for as long as the output asks.
///
/// The hold comes last, so a held frame is filtered once, not once per frame.
fn fitted_over_blur(prefix: &str, profile: RenderProfile) -> String {
    let (w, h) = (profile.width(), profile.height());
    let sigma = num(40.0 * profile.scale());
    format!(
        "[0:v]{prefix}split=2[a][b];\
         [a]{cover},gblur=sigma={sigma}[bg];\
         [b]scale={w}:{h}:force_original_aspect_ratio=decrease[fg];\
         [bg][fg]overlay=(W-w)/2:(H-h)/2,setsar=1,format=yuv420p,{HOLD_LAST_FRAME}[v]",
        cover = cover(profile),
    )
}

/// Arguments turning `source` into `output`: exactly `frames` frames of the profile's size at
/// 30 fps, `yuv420p`, no audio.
///
/// - a clip is scaled to cover the frame and centre-cropped; if it has fewer frames than needed
///   its last frame is held (`tpad` clone), and it is cut after `frames` otherwise;
/// - a still image is fitted inside the frame over a Gaussian-blurred copy of itself scaled to
///   cover the frame, and held for the whole segment (the image is filtered once);
/// - a branding video ([`NormalizeInput::FittedClip`]) gets the same picture as a still, frame
///   by frame: it is resampled to 30 fps, cut at the segment duration when longer and its last
///   frame is held when shorter.
#[must_use]
pub fn normalize_args(
    input: &NormalizeInput,
    frames: u32,
    profile: RenderProfile,
    source: &Path,
    output: &Path,
) -> Vec<String> {
    let mut args = base_args();
    match input {
        NormalizeInput::Clip { in_s, duration_s } => {
            if *in_s > 0.0 {
                args.extend(["-ss".to_owned(), num(*in_s)]);
            }
            args.extend(["-t".to_owned(), num(*duration_s)]);
            args.extend(["-i".to_owned(), path_arg(source)]);
            args.extend([
                "-vf".to_owned(),
                format!(
                    "{},setsar=1,fps={FPS},format=yuv420p,{HOLD_LAST_FRAME}",
                    cover(profile)
                ),
            ]);
        }
        NormalizeInput::Still => {
            args.extend(["-framerate".to_owned(), FPS.to_string()]);
            args.extend(["-i".to_owned(), path_arg(source)]);
            args.extend([
                "-filter_complex".to_owned(),
                fitted_over_blur("", profile),
                "-map".to_owned(),
                "[v]".to_owned(),
            ]);
        }
        NormalizeInput::FittedClip { duration_s } => {
            args.extend(["-t".to_owned(), num(*duration_s)]);
            args.extend(["-i".to_owned(), path_arg(source)]);
            args.extend([
                "-filter_complex".to_owned(),
                fitted_over_blur(&format!("fps={FPS},"), profile),
                "-map".to_owned(),
                "[v]".to_owned(),
            ]);
        }
    }
    let encode = profile.segment_encode();
    args.extend(["-an".to_owned(), "-frames:v".to_owned(), frames.to_string()]);
    args.extend(strings(["-c:v", "libx264", "-preset"]));
    args.extend([
        encode.preset.to_owned(),
        "-crf".to_owned(),
        encode.crf.to_string(),
        "-r".to_owned(),
        FPS.to_string(),
        "-pix_fmt".to_owned(),
        "yuv420p".to_owned(),
        path_arg(output),
    ]);
    args
}

// ---------------------------------------------------------------------------------------------
// 2. Mixing the audio
// ---------------------------------------------------------------------------------------------

/// The folder a timeline media path is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaRoot {
    /// The episode folder (shot videos, voices, effects, music).
    Episode,
    /// The series folder (branding images, videos and audio, logo).
    Series,
}

/// One audio input of the mix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixInput {
    /// Folder `file` is relative to.
    pub root: MediaRoot,
    /// The file, as stored in the timeline.
    pub file: PathBuf,
    /// The file repeats endlessly (the music bed, whatever its length).
    pub looped: bool,
}

/// The inputs of [`mix_filtergraph`], in the order its `[N:a]` labels refer to them: the voices,
/// the sound effects, the branding audio, then the music.
#[must_use]
pub fn mix_inputs(timeline: &Timeline) -> Vec<MixInput> {
    let input = |root, file: &Path, looped| MixInput {
        root,
        file: file.to_path_buf(),
        looped,
    };
    let mut inputs = Vec::new();
    inputs.extend(
        timeline
            .voice_events
            .iter()
            .map(|e| input(MediaRoot::Episode, &e.file, false)),
    );
    inputs.extend(
        timeline
            .sfx_events
            .iter()
            .map(|e| input(MediaRoot::Episode, &e.file, false)),
    );
    inputs.extend(
        timeline
            .branding_audio_events
            .iter()
            .map(|e| input(MediaRoot::Series, &e.file, false)),
    );
    inputs.extend(
        timeline
            .music
            .iter()
            .map(|m| input(MediaRoot::Episode, &m.file, true)),
    );
    inputs
}

/// `volume=<gain>dB,` or nothing for 0 dB.
fn gain(db: f64) -> String {
    if db.abs() < 1e-9 {
        String::new()
    } else {
        format!("volume={}dB,", num(db))
    }
}

/// `adelay` placing a stream `at_s` seconds into the mix (both channels), nothing at 0.
fn delay(at_s: f64) -> String {
    match millis(at_s) {
        0 => "anull".to_owned(),
        ms => format!("adelay={ms}:all=1"),
    }
}

/// `between(t,a,b)` terms joined with `+` (true when `t` is inside any range).
fn between_ranges(ranges: &[(f64, f64)]) -> String {
    ranges
        .iter()
        .map(|(a, b)| format!("between(t,{},{})", num(*a), num(*b)))
        .collect::<Vec<_>>()
        .join("+")
}

/// The filtergraph mixing every audio source of the timeline into the `[mix]` label.
///
/// - a silent base of the full duration guarantees an audio track of the right length even for a
///   timeline without any sound;
/// - each voice is placed with `adelay` and they form one bus, padded to the full duration;
/// - when the music `ducking` is on (and there is a voice), that bus is the key of a
///   `sidechaincompress` on the music (music first, key second);
/// - the music is muted with `volume=0:enable=between(...)` on its mute ranges;
/// - everything is summed with `amix normalize=0` and limited with `alimiter`.
///
/// Input `[N:a]` is the `N`th entry of [`mix_inputs`].
#[must_use]
pub fn mix_filtergraph(timeline: &Timeline) -> String {
    let total = num(timeline.total_duration_s);
    let mut stages = vec![format!(
        "anullsrc=r={SAMPLE_RATE}:cl=stereo:d={total}[base]"
    )];
    let mut sum = vec!["[base]".to_owned()];
    let mut next = 0_usize;
    let mut take_input = || {
        next += 1;
        next - 1
    };

    // Voices: one bus.
    let voice_labels: Vec<String> = timeline
        .voice_events
        .iter()
        .enumerate()
        .map(|(k, v)| {
            let i = take_input();
            stages.push(format!(
                "[{i}:a]{STEREO_48K},{}{}[v{k}]",
                gain(v.gain_db),
                delay(v.at_s)
            ));
            format!("[v{k}]")
        })
        .collect();
    let has_voice = !voice_labels.is_empty();
    let ducking_wanted = timeline.music.as_ref().is_some_and(|m| m.ducking);
    if has_voice {
        let join = if let [only] = voice_labels.as_slice() {
            format!("{only}anull[bus]")
        } else {
            format!(
                "{}amix=inputs={}:normalize=0:duration=longest:dropout_transition=0[bus]",
                voice_labels.concat(),
                voice_labels.len()
            )
        };
        stages.push(join);
        if ducking_wanted {
            stages.push(format!("[bus]apad=whole_dur={total},asplit[vm][vs]"));
        } else {
            stages.push(format!("[bus]apad=whole_dur={total}[vm]"));
        }
        sum.push("[vm]".to_owned());
    }

    // Sound effects.
    for (k, x) in timeline.sfx_events.iter().enumerate() {
        let i = take_input();
        stages.push(format!(
            "[{i}:a]{STEREO_48K},{}{}[x{k}]",
            gain(x.gain_db),
            delay(x.at_s)
        ));
        sum.push(format!("[x{k}]"));
    }

    // Branding audio: the excerpt, faded out, placed at the start of its segment.
    for (k, b) in timeline.branding_audio_events.iter().enumerate() {
        let i = take_input();
        let fade = b.fade_out_s.min(b.duration_s);
        let fade = if fade > 0.0 {
            format!(
                ",afade=t=out:st={}:d={}",
                num((b.duration_s - fade).max(0.0)),
                num(fade)
            )
        } else {
            String::new()
        };
        stages.push(format!(
            "[{i}:a]atrim=start={}:duration={},asetpts=PTS-STARTPTS,{STEREO_48K}{fade},{}[b{k}]",
            num(b.in_s.max(0.0)),
            num(b.duration_s),
            delay(b.at_s)
        ));
        sum.push(format!("[b{k}]"));
    }

    // Music bed: gain, cut to the video, ducked by the voices, muted over the branding.
    if let Some(music) = &timeline.music {
        let i = take_input();
        let start = music.start_offset_s.max(0.0);
        stages.push(format!(
            "[{i}:a]{STEREO_48K},{}atrim=start={}:duration={total},asetpts=PTS-STARTPTS[m]",
            gain(music.gain_db),
            num(start)
        ));
        let mut current = "[m]";
        if music.ducking && has_voice {
            stages.push(format!("[m][vs]{DUCKING}[md]"));
            current = "[md]";
        }
        if music.mute_ranges.is_empty() {
            sum.push(current.to_owned());
        } else {
            stages.push(format!(
                "{current}volume=0:enable='{}'[mm]",
                between_ranges(&music.mute_ranges)
            ));
            sum.push("[mm]".to_owned());
        }
    }

    stages.push(format!(
        "{}amix=inputs={}:normalize=0:duration=longest:dropout_transition=0,{LIMITER}[mix]",
        sum.concat(),
        sum.len()
    ));
    stages.join(";")
}

/// Arguments writing the mix of `timeline` to `output` (a 48 kHz stereo float WAV, exactly
/// `total_duration_s` long). `episode_dir` and `series_dir` resolve the inputs.
#[must_use]
pub fn mix_args(
    timeline: &Timeline,
    episode_dir: &Path,
    series_dir: &Path,
    output: &Path,
) -> Vec<String> {
    let mut args = base_args();
    for input in mix_inputs(timeline) {
        let root = match input.root {
            MediaRoot::Episode => episode_dir,
            MediaRoot::Series => series_dir,
        };
        if input.looped {
            args.extend(strings(["-stream_loop", "-1"]));
        }
        args.extend(["-i".to_owned(), path_arg(&root.join(&input.file))]);
    }
    args.extend([
        "-filter_complex".to_owned(),
        mix_filtergraph(timeline),
        "-map".to_owned(),
        "[mix]".to_owned(),
        "-t".to_owned(),
        num(timeline.total_duration_s),
        "-c:a".to_owned(),
        "pcm_f32le".to_owned(),
        "-ar".to_owned(),
        SAMPLE_RATE.to_string(),
        "-ac".to_owned(),
        "2".to_owned(),
        path_arg(output),
    ]);
    args
}

// ---------------------------------------------------------------------------------------------
// 3. Loudness
// ---------------------------------------------------------------------------------------------

/// What the first `loudnorm` pass measured (EBU R128, values of the `print_format=json` block).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// Integrated loudness, LUFS (`-inf` for silence).
    pub input_i: f64,
    /// True peak, dBTP.
    pub input_tp: f64,
    /// Loudness range, LU.
    pub input_lra: f64,
    /// Gating threshold, LUFS.
    pub input_thresh: f64,
    /// Offset `loudnorm` computed for the target.
    pub target_offset: f64,
}

impl Measured {
    /// Nothing audible to normalize (`loudnorm` rejects `-inf` and would only amplify noise).
    #[must_use]
    pub fn is_silent(&self) -> bool {
        !self.input_i.is_finite() || self.input_i < -70.0
    }
}

fn loudnorm_target(target_lufs: f64) -> String {
    format!(
        "loudnorm=I={}:TP={}:LRA={}",
        num(target_lufs),
        num(TRUE_PEAK_DB),
        num(LOUDNESS_RANGE_LU)
    )
}

/// First `loudnorm` pass: analysis only, the JSON block goes to stderr (at `info` level).
#[must_use]
pub fn loudnorm_measure_args(mix: &Path, target_lufs: f64) -> Vec<String> {
    let mut args = strings(["-hide_banner", "-nostdin", "-y", "-nostats"]);
    args.extend(strings(["-loglevel", "info", "-i"]));
    args.push(path_arg(mix));
    args.extend([
        "-af".to_owned(),
        format!("{}:print_format=json", loudnorm_target(target_lufs)),
        "-f".to_owned(),
        "null".to_owned(),
        "-".to_owned(),
    ]);
    args
}

/// Second pass: normalizes `mix` into `output` with the gain computed from `measured` (linear,
/// so the dynamics are untouched). `loudnorm` works at 192 kHz, so `aresample` brings the result
/// back to 48 kHz.
#[must_use]
pub fn loudnorm_apply_args(
    mix: &Path,
    output: &Path,
    target_lufs: f64,
    measured: &Measured,
) -> Vec<String> {
    let filter = format!(
        "{}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true,\
         aresample={SAMPLE_RATE}",
        loudnorm_target(target_lufs),
        num(measured.input_i),
        num(measured.input_tp),
        num(measured.input_lra),
        num(measured.input_thresh),
        num(measured.target_offset),
    );
    let mut args = base_args();
    args.extend(["-i".to_owned(), path_arg(mix)]);
    args.extend([
        "-af".to_owned(),
        filter,
        "-c:a".to_owned(),
        "pcm_f32le".to_owned(),
        "-ar".to_owned(),
        SAMPLE_RATE.to_string(),
        "-ac".to_owned(),
        "2".to_owned(),
        path_arg(output),
    ]);
    args
}

/// Reads the last `{...}` block of the stderr of the first `loudnorm` pass.
#[must_use]
pub fn parse_loudnorm_json(stderr: &str) -> Option<Measured> {
    let end = stderr.rfind('}')?;
    let start = stderr[..end].rfind('{')?;
    let json: serde_json::Value = serde_json::from_str(&stderr[start..=end]).ok()?;
    let field = |name: &str| -> Option<f64> { json.get(name)?.as_str()?.trim().parse().ok() };
    Some(Measured {
        input_i: field("input_i")?,
        input_tp: field("input_tp")?,
        input_lra: field("input_lra")?,
        input_thresh: field("input_thresh")?,
        target_offset: field("target_offset")?,
    })
}

// ---------------------------------------------------------------------------------------------
// 4. The video pass: concat, subtitles, logo, encode
// ---------------------------------------------------------------------------------------------

/// Files of the subtitle burn, relative to the folder ffmpeg runs in (so that the filtergraph
/// needs no path escaping).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleBurn {
    /// The ASS file.
    pub ass: String,
    /// Folder holding the fonts, `None` to rely on the system fonts.
    pub fonts_dir: Option<String>,
}

/// Half a frame: the logo ranges are shifted by it so that a range aligned on the frame grid
/// selects exactly its frames (a frame at `t == end` belongs to the next segment).
const HALF_FRAME_S: f64 = 0.5 / FPS as f64;

/// Where the logo goes: its top-left corner in the output, as `overlay` expressions. The logo
/// stays inside the safe zone of research.md §R5 whatever its corner (`w`/`h` are the logo's own
/// size).
#[must_use]
pub fn logo_position(position: LogoPosition, profile: RenderProfile) -> (String, String) {
    let s = profile.scale();
    let left = num(SAFE_LEFT * s);
    let right = format!("{}-w", num(SAFE_RIGHT * s));
    let top = num(SAFE_TOP * s);
    let bottom = format!("{}-h", num(SAFE_BOTTOM * s));
    match position {
        LogoPosition::TopLeft => (left, top),
        LogoPosition::TopRight => (right, top),
        LogoPosition::BottomLeft => (left, bottom),
        LogoPosition::BottomRight => (right, bottom),
    }
}

/// The filtergraph of the video pass, ending at the `[vout]` label.
///
/// `[0:v]..[n-1:v]` are the normalized segments; the logo image, when there is one with visible
/// ranges, is input `[n:v]`.
#[must_use]
pub fn video_filtergraph(
    segments: usize,
    subtitles: Option<&SubtitleBurn>,
    logo: Option<&LogoOverlay>,
    profile: RenderProfile,
) -> String {
    let inputs: String = (0..segments).map(|i| format!("[{i}:v]")).collect();
    let mut stages = vec![format!("{inputs}concat=n={segments}:v=1:a=0[vc]")];
    let mut current = "vc";
    if let Some(burn) = subtitles {
        let fonts = burn
            .fonts_dir
            .as_ref()
            .map_or_else(String::new, |dir| format!(":fontsdir={dir}"));
        stages.push(format!("[{current}]ass={}{fonts}[vs]", burn.ass));
        current = "vs";
    }
    if let Some(logo) = logo.filter(|l| !l.visible_ranges.is_empty()) {
        let width = (f64::from(profile.width()) * logo.width_pct / 100.0)
            .round()
            .max(2.0);
        let (x, y) = logo_position(logo.position, profile);
        let enable = logo
            .visible_ranges
            .iter()
            .map(|(a, b)| {
                format!(
                    "between(t,{},{})",
                    num((a - HALF_FRAME_S).max(0.0)),
                    num((b - HALF_FRAME_S).max(0.0))
                )
            })
            .collect::<Vec<_>>()
            .join("+");
        stages.push(format!(
            "[{segments}:v]format=rgba,scale={}:-1,colorchannelmixer=aa={}[lg]",
            num(width),
            num(logo.opacity.clamp(0.0, 1.0)),
        ));
        stages.push(format!(
            "[{current}][lg]overlay=x={x}:y={y}:shortest=1:enable='{enable}'[vo]"
        ));
        current = "vo";
    }
    stages.push(format!("[{current}]null[vout]"));
    stages.join(";")
}

/// Arguments of the video pass: concatenates `segments` (file names, relative to the folder
/// ffmpeg runs in), burns in the subtitles and the logo (`logo_image` is the logo file, present
/// exactly when `graph` was built with a logo) and encodes `frames` frames of H.264 into
/// `output`. Progress goes to stdout (`-progress pipe:1`).
#[must_use]
pub fn video_args(
    segments: &[String],
    logo_image: Option<&Path>,
    graph: &str,
    frames: u32,
    profile: RenderProfile,
    output: &str,
) -> Vec<String> {
    let mut args = base_args();
    args.extend(strings(["-progress", "pipe:1"]));
    for segment in segments {
        args.extend(["-i".to_owned(), segment.clone()]);
    }
    if let Some(logo) = logo_image {
        args.extend(["-loop".to_owned(), "1".to_owned()]);
        args.extend(["-framerate".to_owned(), FPS.to_string()]);
        args.extend(["-i".to_owned(), path_arg(logo)]);
    }
    let encode = profile.encode();
    args.extend([
        "-filter_complex".to_owned(),
        graph.to_owned(),
        "-map".to_owned(),
        "[vout]".to_owned(),
        "-an".to_owned(),
        "-frames:v".to_owned(),
        frames.to_string(),
        "-c:v".to_owned(),
        "libx264".to_owned(),
        "-preset".to_owned(),
        encode.preset.to_owned(),
        "-crf".to_owned(),
        encode.crf.to_string(),
        "-r".to_owned(),
        FPS.to_string(),
        "-pix_fmt".to_owned(),
        "yuv420p".to_owned(),
        output.to_owned(),
    ]);
    args
}

// ---------------------------------------------------------------------------------------------
// 5. Final mux
// ---------------------------------------------------------------------------------------------

/// Arguments muxing the encoded video (copied) with the audio (AAC) into `output`, ready for
/// streaming (`+faststart`).
#[must_use]
pub fn mux_args(video: &str, audio: &str, output: &Path, profile: RenderProfile) -> Vec<String> {
    let mut args = base_args();
    args.extend(["-i".to_owned(), video.to_owned()]);
    args.extend(["-i".to_owned(), audio.to_owned()]);
    args.extend(strings([
        "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a",
    ]));
    args.extend([
        profile.audio_bitrate().to_owned(),
        "-ar".to_owned(),
        SAMPLE_RATE.to_string(),
        "-ac".to_owned(),
        "2".to_owned(),
        "-shortest".to_owned(),
        "-movflags".to_owned(),
        "+faststart".to_owned(),
        path_arg(output),
    ]);
    args
}

// ---------------------------------------------------------------------------------------------
// Running ffmpeg
// ---------------------------------------------------------------------------------------------

/// How much of stderr is kept (the end, where errors and the `loudnorm` JSON are).
const STDERR_KEEP: usize = 64 * 1024;

/// How much of stderr goes into an error message.
const STDERR_IN_ERROR: usize = 2000;

/// Runs ffmpeg with `args` in `cwd` and returns what it printed on stderr (the last 64 KiB).
///
/// `on_position` receives the position reached in the output, in seconds, whenever ffmpeg
/// reports progress (the call must have `-progress pipe:1` in `args`). When `cancel` fires the
/// process is killed and [`RenderError::Cancelled`] returned; dropping the future kills it too.
///
/// # Errors
///
/// [`RenderError::Cancelled`], [`RenderError::Spawn`] when ffmpeg cannot start,
/// [`RenderError::Ffmpeg`] when it exits with an error.
pub async fn run_ffmpeg(
    tools: &FfmpegTools,
    cwd: &Path,
    args: &[String],
    step: &'static str,
    cancel: &CancelToken,
    on_position: Option<&(dyn Fn(f64) + Send + Sync)>,
) -> Result<String, RenderError> {
    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled);
    }
    let mut child = Command::new(&tools.ffmpeg)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|source| RenderError::Spawn {
            program: tools.ffmpeg.display().to_string(),
            source,
        })?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let stderr_task = tokio::spawn(async move {
        let mut kept: Vec<u8> = Vec::new();
        let mut chunk = [0_u8; 8192];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            kept.extend_from_slice(&chunk[..n]);
            if kept.len() > 2 * STDERR_KEEP {
                kept.drain(..kept.len() - STDERR_KEEP);
            }
        }
        let start = kept.len().saturating_sub(STDERR_KEEP);
        String::from_utf8_lossy(&kept[start..]).into_owned()
    });

    let finished = async {
        let mut lines = BufReader::new(stdout).lines();
        let mut parser = ProgressParser::default();
        while let Ok(Some(line)) = lines.next_line().await {
            if let (Some(position), Some(callback)) = (parser.feed(&line), on_position) {
                callback(position);
            }
        }
        child.wait().await
    };
    let outcome = tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        status = finished => Some(status),
    };

    let Some(status) = outcome else {
        // The process may already be gone; either way nothing is left running.
        let _ = child.kill().await;
        stderr_task.abort();
        return Err(RenderError::Cancelled);
    };
    let stderr = stderr_task.await.unwrap_or_default();
    match status {
        Ok(status) if status.success() => Ok(stderr),
        Ok(status) => Err(RenderError::Ffmpeg {
            step,
            status: status.to_string(),
            stderr: tail(&stderr, STDERR_IN_ERROR),
        }),
        Err(source) => Err(RenderError::Spawn {
            program: tools.ffmpeg.display().to_string(),
            source,
        }),
    }
}

/// The last `max` characters of `text`, once trimmed.
fn tail(text: &str, max: usize) -> String {
    let text = text.trim();
    let skipped = text.chars().count().saturating_sub(max);
    text.chars().skip(skipped).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{
        AudioClipRef, BrandingAudioEvent, MusicBed, Segment, SegmentKind, SfxEvent, VoiceEvent,
    };

    fn contains_seq(args: &[String], seq: &[&str]) -> bool {
        args.windows(seq.len())
            .any(|w| w.iter().zip(seq).all(|(a, b)| a == b))
    }

    fn value_of<'a>(args: &'a [String], flag: &str) -> &'a str {
        let i = args.iter().position(|a| a == flag).unwrap();
        &args[i + 1]
    }

    // --- profile and numbers -------------------------------------------------------------

    #[test]
    fn profiles_have_the_documented_geometry_and_encoder_settings() {
        assert_eq!(
            (RenderProfile::Final.width(), RenderProfile::Final.height()),
            (1080, 1920)
        );
        assert_eq!(
            (
                RenderProfile::Preview.width(),
                RenderProfile::Preview.height()
            ),
            (540, 960)
        );
        assert_eq!(RenderProfile::Final.encode().preset, "medium");
        assert_eq!(RenderProfile::Final.encode().crf, 18);
        assert_eq!(RenderProfile::Preview.encode().preset, "ultrafast");
        assert_eq!(RenderProfile::Preview.encode().crf, 28);
    }

    #[test]
    fn numbers_are_short_and_never_negative_zero() {
        assert_eq!(num(2.0), "2");
        assert_eq!(num(100.0), "100");
        assert_eq!(num(0.25), "0.25");
        assert_eq!(num(-14.0), "-14");
        assert_eq!(num(-0.0001), "0");
        assert_eq!(num(1.0 / 3.0), "0.333");
        assert_eq!(num(f64::NAN), "0");
        assert_eq!(num(f64::NEG_INFINITY), "0");
    }

    // --- normalize -----------------------------------------------------------------------

    #[test]
    fn a_clip_is_scaled_cropped_resampled_and_held() {
        let args = normalize_args(
            &NormalizeInput::Clip {
                in_s: 0.5,
                duration_s: 2.0,
            },
            75,
            RenderProfile::Final,
            Path::new("/ep/shot.mp4"),
            Path::new("seg.part.mp4"),
        );
        assert!(contains_seq(
            &args,
            &["-ss", "0.5", "-t", "2", "-i", "/ep/shot.mp4"]
        ));
        assert_eq!(
            value_of(&args, "-vf"),
            "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,setsar=1,\
             fps=30,format=yuv420p,tpad=stop_mode=clone:stop=-1"
        );
        assert!(args.contains(&"-an".to_owned()));
        assert_eq!(value_of(&args, "-frames:v"), "75");
        assert_eq!(value_of(&args, "-crf"), "18");
        assert_eq!(value_of(&args, "-r"), "30");
        assert_eq!(value_of(&args, "-pix_fmt"), "yuv420p");
        assert_eq!(args.last().unwrap(), "seg.part.mp4");
    }

    #[test]
    fn a_clip_from_the_start_has_no_seek() {
        let args = normalize_args(
            &NormalizeInput::Clip {
                in_s: 0.0,
                duration_s: 1.0,
            },
            30,
            RenderProfile::Final,
            Path::new("a.mp4"),
            Path::new("b.mp4"),
        );
        assert!(!args.contains(&"-ss".to_owned()));
    }

    #[test]
    fn the_preview_profile_normalizes_to_540x960_ultrafast() {
        let args = normalize_args(
            &NormalizeInput::Clip {
                in_s: 0.0,
                duration_s: 1.0,
            },
            30,
            RenderProfile::Preview,
            Path::new("a.mp4"),
            Path::new("b.mp4"),
        );
        assert!(value_of(&args, "-vf").starts_with("scale=540:960:"));
        assert!(value_of(&args, "-vf").contains("crop=540:960"));
        assert_eq!(value_of(&args, "-preset"), "ultrafast");
        assert_eq!(value_of(&args, "-crf"), "28");
    }

    #[test]
    fn a_still_sits_on_a_blurred_copy_with_an_lgpl_filter() {
        let args = normalize_args(
            &NormalizeInput::Still,
            45,
            RenderProfile::Final,
            Path::new("/series/intro.png"),
            Path::new("o.mp4"),
        );
        let graph = value_of(&args, "-filter_complex");
        assert!(graph.contains("gblur=sigma=40"));
        assert!(!graph.contains("boxblur"));
        assert!(graph.contains("scale=1080:1920:force_original_aspect_ratio=decrease"));
        assert!(
            graph.contains("scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920")
        );
        assert!(graph.contains("overlay=(W-w)/2:(H-h)/2"));
        assert!(graph.ends_with("[v]"));
        assert_eq!(value_of(&args, "-map"), "[v]");
        assert!(contains_seq(
            &args,
            &["-framerate", "30", "-i", "/series/intro.png"]
        ));
        assert_eq!(value_of(&args, "-frames:v"), "45");
    }

    #[test]
    fn a_video_branding_clip_sits_on_a_blurred_copy_like_a_still() {
        let args = normalize_args(
            &NormalizeInput::FittedClip { duration_s: 3.0 },
            90,
            RenderProfile::Final,
            Path::new("/series/intro.mp4"),
            Path::new("o.mp4"),
        );
        // The file is read as a video, cut at the segment duration: no image-sequence options.
        assert!(contains_seq(&args, &["-t", "3", "-i", "/series/intro.mp4"]));
        assert!(!args.contains(&"-framerate".to_owned()));
        assert!(!args.contains(&"-loop".to_owned()));
        assert!(!args.contains(&"-ss".to_owned()));
        // Same look as a still (fit over a Gaussian-blurred cover copy, LGPL `gblur`), on a
        // 30 fps clock, the last frame held when the clip is shorter than the segment.
        let graph = value_of(&args, "-filter_complex");
        assert_eq!(
            graph,
            "[0:v]fps=30,split=2[a][b];\
             [a]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,\
             gblur=sigma=40[bg];\
             [b]scale=1080:1920:force_original_aspect_ratio=decrease[fg];\
             [bg][fg]overlay=(W-w)/2:(H-h)/2,setsar=1,format=yuv420p,\
             tpad=stop_mode=clone:stop=-1[v]"
        );
        assert!(!graph.contains("boxblur"));
        assert_eq!(value_of(&args, "-map"), "[v]");
        // Its own sound never gets through, and the length is exact.
        assert!(args.contains(&"-an".to_owned()));
        assert_eq!(value_of(&args, "-frames:v"), "90");
        assert_eq!(value_of(&args, "-r"), "30");
        assert_eq!(value_of(&args, "-pix_fmt"), "yuv420p");
        assert_eq!(args.last().unwrap(), "o.mp4");
    }

    #[test]
    fn a_video_branding_clip_and_a_still_share_the_same_picture_graph() {
        let still = normalize_args(
            &NormalizeInput::Still,
            45,
            RenderProfile::Final,
            Path::new("a.png"),
            Path::new("o.mp4"),
        );
        let clip = normalize_args(
            &NormalizeInput::FittedClip { duration_s: 1.5 },
            45,
            RenderProfile::Final,
            Path::new("a.mp4"),
            Path::new("o.mp4"),
        );
        // Only the frame clock differs: everything after the split is the same.
        let after_split = |args: &[String]| {
            let graph = value_of(args, "-filter_complex");
            graph[graph.find("[a][b]").unwrap()..].to_owned()
        };
        assert_eq!(after_split(&still), after_split(&clip));
        assert!(
            value_of(&still, "-filter_complex").starts_with("[0:v]split=2[a][b];"),
            "a still is not resampled"
        );
    }

    #[test]
    fn the_blur_of_a_video_branding_clip_follows_the_profile() {
        let args = normalize_args(
            &NormalizeInput::FittedClip { duration_s: 2.0 },
            60,
            RenderProfile::Preview,
            Path::new("a.mov"),
            Path::new("o.mp4"),
        );
        let graph = value_of(&args, "-filter_complex");
        assert!(graph.contains("gblur=sigma=20"));
        assert!(graph.contains("scale=540:960:force_original_aspect_ratio=increase,crop=540:960"));
        assert!(graph.contains("scale=540:960:force_original_aspect_ratio=decrease"));
        assert_eq!(value_of(&args, "-preset"), "ultrafast");
        assert_eq!(value_of(&args, "-crf"), "28");
    }

    #[test]
    fn a_still_keeps_its_image_input_arguments() {
        let args = normalize_args(
            &NormalizeInput::Still,
            45,
            RenderProfile::Final,
            Path::new("/series/intro.png"),
            Path::new("o.mp4"),
        );
        assert!(!args.contains(&"-t".to_owned()));
        assert!(!args.contains(&"-loop".to_owned()));
        assert!(args.contains(&"-an".to_owned()));
    }

    // --- mix -----------------------------------------------------------------------------

    fn timeline() -> Timeline {
        Timeline {
            segments: vec![Segment {
                start_s: 0.0,
                duration_s: 10.0,
                kind: SegmentKind::Intro {
                    media: PathBuf::from("i.png"),
                    video: false,
                    audio: Some(AudioClipRef {
                        file: PathBuf::from("j.wav"),
                        in_s: 0.0,
                        out_s: 1.0,
                        fade_out_s: 0.3,
                    }),
                },
            }],
            voice_events: vec![
                VoiceEvent {
                    shot_id: "0193b2c4-0000-7000-8000-0000000000a1".parse().unwrap(),
                    file: PathBuf::from("voices/a.mp3"),
                    at_s: 0.25,
                    duration_s: 1.0,
                    gain_db: 0.0,
                },
                VoiceEvent {
                    shot_id: "0193b2c4-0000-7000-8000-0000000000a2".parse().unwrap(),
                    file: PathBuf::from("voices/b.mp3"),
                    at_s: 4.5,
                    duration_s: 1.0,
                    gain_db: -3.0,
                },
            ],
            sfx_events: vec![SfxEvent {
                shot_id: "0193b2c4-0000-7000-8000-0000000000a1".parse().unwrap(),
                cue_id: "0193b2c4-0000-7000-8000-0000000000c1".parse().unwrap(),
                file: PathBuf::from("sfx/boom.mp3"),
                at_s: 1.5,
                gain_db: -6.0,
            }],
            branding_audio_events: vec![BrandingAudioEvent {
                file: PathBuf::from("branding/j.wav"),
                at_s: 8.0,
                in_s: 0.5,
                duration_s: 2.0,
                fade_out_s: 0.5,
            }],
            music: Some(MusicBed {
                file: PathBuf::from("music/bed.mp3"),
                gain_db: -14.0,
                ducking: true,
                start_offset_s: 2.0,
                mute_ranges: vec![(3.0, 4.0), (8.0, 10.0)],
            }),
            subtitles: vec![],
            logo: None,
            total_duration_s: 10.0,
        }
    }

    fn empty_timeline(total: f64) -> Timeline {
        Timeline {
            voice_events: vec![],
            sfx_events: vec![],
            branding_audio_events: vec![],
            music: None,
            total_duration_s: total,
            ..timeline()
        }
    }

    #[test]
    fn inputs_are_voices_then_sfx_then_branding_then_looped_music() {
        let inputs = mix_inputs(&timeline());
        let files: Vec<_> = inputs.iter().map(|i| i.file.to_str().unwrap()).collect();
        assert_eq!(
            files,
            [
                "voices/a.mp3",
                "voices/b.mp3",
                "sfx/boom.mp3",
                "branding/j.wav",
                "music/bed.mp3"
            ]
        );
        let roots: Vec<_> = inputs.iter().map(|i| i.root).collect();
        assert_eq!(
            roots,
            [
                MediaRoot::Episode,
                MediaRoot::Episode,
                MediaRoot::Episode,
                MediaRoot::Series,
                MediaRoot::Episode
            ]
        );
        assert_eq!(
            inputs.iter().map(|i| i.looped).collect::<Vec<_>>(),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn the_mix_places_every_source_with_adelay_in_milliseconds() {
        let graph = mix_filtergraph(&timeline());
        assert!(graph.starts_with("anullsrc=r=48000:cl=stereo:d=10[base]"));
        assert!(graph.contains(&format!("[0:a]{STEREO_48K},adelay=250:all=1[v0]")));
        assert!(graph.contains(&format!(
            "[1:a]{STEREO_48K},volume=-3dB,adelay=4500:all=1[v1]"
        )));
        assert!(graph.contains(&format!(
            "[2:a]{STEREO_48K},volume=-6dB,adelay=1500:all=1[x0]"
        )));
        assert!(graph.contains(
            "[v0][v1]amix=inputs=2:normalize=0:duration=longest:dropout_transition=0[bus]"
        ));
        assert!(graph.contains("[bus]apad=whole_dur=10,asplit[vm][vs]"));
    }

    #[test]
    fn branding_audio_is_cut_faded_and_delayed() {
        let graph = mix_filtergraph(&timeline());
        assert!(graph.contains(&format!(
            "[3:a]atrim=start=0.5:duration=2,asetpts=PTS-STARTPTS,{STEREO_48K},\
             afade=t=out:st=1.5:d=0.5,adelay=8000:all=1[b0]"
        )));
    }

    #[test]
    fn the_music_is_ducked_by_the_voice_bus_then_muted_on_its_ranges() {
        let graph = mix_filtergraph(&timeline());
        assert!(graph.contains(&format!(
            "[4:a]{STEREO_48K},volume=-14dB,atrim=start=2:duration=10,asetpts=PTS-STARTPTS[m]"
        )));
        // Music first, key second.
        assert!(
            graph.contains(
                "[m][vs]sidechaincompress=threshold=.05:ratio=8:attack=20:release=400[md]"
            )
        );
        assert!(graph.contains("[md]volume=0:enable='between(t,3,4)+between(t,8,10)'[mm]"));
        assert!(graph.ends_with(
            "[base][vm][x0][b0][mm]amix=inputs=5:normalize=0:duration=longest:\
             dropout_transition=0,alimiter=limit=0.95:level=0[mix]"
        ));
    }

    #[test]
    fn without_ducking_the_voice_bus_is_not_split() {
        let mut t = timeline();
        t.music.as_mut().unwrap().ducking = false;
        let graph = mix_filtergraph(&t);
        assert!(!graph.contains("sidechaincompress"));
        assert!(!graph.contains("asplit"));
        assert!(graph.contains("[bus]apad=whole_dur=10[vm]"));
        assert!(graph.contains("[m]volume=0:enable="));
    }

    #[test]
    fn ducking_without_any_voice_has_nothing_to_key_on() {
        let mut t = timeline();
        t.voice_events.clear();
        let graph = mix_filtergraph(&t);
        assert!(!graph.contains("sidechaincompress"));
        assert!(!graph.contains("[bus]"));
        // Inputs shift: sfx is now 0, branding 1, music 2.
        assert!(graph.contains("[2:a]"));
        assert!(!graph.contains("[4:a]"));
    }

    #[test]
    fn music_without_mute_ranges_goes_straight_to_the_sum() {
        let mut t = timeline();
        t.music.as_mut().unwrap().mute_ranges.clear();
        let graph = mix_filtergraph(&t);
        assert!(!graph.contains("[mm]"));
        assert!(graph.contains("[base][vm][x0][b0][md]amix=inputs=5"));
    }

    #[test]
    fn a_single_voice_needs_no_voice_amix() {
        let mut t = timeline();
        t.voice_events.truncate(1);
        let graph = mix_filtergraph(&t);
        assert!(graph.contains("[v0]anull[bus]"));
        assert!(!graph.contains("inputs=1"));
    }

    #[test]
    fn a_silent_timeline_is_just_the_silent_base() {
        let graph = mix_filtergraph(&empty_timeline(7.5));
        assert_eq!(
            graph,
            "anullsrc=r=48000:cl=stereo:d=7.5[base];\
             [base]amix=inputs=1:normalize=0:duration=longest:dropout_transition=0,\
             alimiter=limit=0.95:level=0[mix]"
        );
        assert!(mix_inputs(&empty_timeline(7.5)).is_empty());
    }

    #[test]
    fn every_input_label_of_the_graph_exists() {
        let t = timeline();
        let graph = mix_filtergraph(&t);
        let n = mix_inputs(&t).len();
        for i in 0..n {
            assert!(graph.contains(&format!("[{i}:a]")), "input {i} unused");
        }
        assert!(!graph.contains(&format!("[{n}:a]")));
    }

    #[test]
    fn mix_args_resolve_roots_and_loop_the_music() {
        let args = mix_args(
            &timeline(),
            Path::new("/ep"),
            Path::new("/series"),
            Path::new("mix.wav"),
        );
        assert!(contains_seq(
            &args,
            &["-i", "/ep/voices/a.mp3", "-i", "/ep/voices/b.mp3"]
        ));
        assert!(contains_seq(&args, &["-i", "/series/branding/j.wav"]));
        assert!(contains_seq(
            &args,
            &["-stream_loop", "-1", "-i", "/ep/music/bed.mp3"]
        ));
        assert_eq!(value_of(&args, "-map"), "[mix]");
        assert_eq!(value_of(&args, "-t"), "10");
        assert_eq!(value_of(&args, "-c:a"), "pcm_f32le");
        assert_eq!(args.last().unwrap(), "mix.wav");
    }

    // --- loudness ------------------------------------------------------------------------

    #[test]
    fn measure_args_print_json_at_info_level() {
        let args = loudnorm_measure_args(Path::new("mix.wav"), -14.0);
        assert!(contains_seq(&args, &["-loglevel", "info"]));
        assert_eq!(
            value_of(&args, "-af"),
            "loudnorm=I=-14:TP=-1.5:LRA=11:print_format=json"
        );
        assert!(contains_seq(&args, &["-f", "null", "-"]));
    }

    #[test]
    fn apply_args_feed_the_measurement_back_linearly_and_resample() {
        let measured = Measured {
            input_i: -23.5,
            input_tp: -4.25,
            input_lra: 3.1,
            input_thresh: -34.0,
            target_offset: 0.4,
        };
        let args = loudnorm_apply_args(
            Path::new("mix.wav"),
            Path::new("audio.wav"),
            -14.0,
            &measured,
        );
        assert_eq!(
            value_of(&args, "-af"),
            "loudnorm=I=-14:TP=-1.5:LRA=11:measured_I=-23.5:measured_TP=-4.25:measured_LRA=3.1:\
             measured_thresh=-34:offset=0.4:linear=true,aresample=48000"
        );
        assert_eq!(args.last().unwrap(), "audio.wav");
    }

    const LOUDNORM_STDERR: &str = r#"[Parsed_loudnorm_0 @ 0x55d0c8a4b6c0]
{
	"input_i" : "-27.61",
	"input_tp" : "-14.24",
	"input_lra" : "18.06",
	"input_thresh" : "-39.20",
	"output_i" : "-16.58",
	"output_tp" : "-5.41",
	"output_lra" : "14.20",
	"output_thresh" : "-27.01",
	"normalization_type" : "dynamic",
	"target_offset" : "0.58"
}
"#;

    #[test]
    fn the_last_json_block_of_stderr_is_the_measurement() {
        let noisy = format!("Input #0 ... {{not json}}\nsome warning\n{LOUDNORM_STDERR}");
        let m = parse_loudnorm_json(&noisy).unwrap();
        assert_eq!(
            m,
            Measured {
                input_i: -27.61,
                input_tp: -14.24,
                input_lra: 18.06,
                input_thresh: -39.20,
                target_offset: 0.58,
            }
        );
        assert!(!m.is_silent());
    }

    #[test]
    fn silence_is_reported_as_negative_infinity() {
        let silent = LOUDNORM_STDERR
            .replace("-27.61", "-inf")
            .replace("-39.20", "-inf");
        let m = parse_loudnorm_json(&silent).unwrap();
        assert!(m.input_i.is_infinite());
        assert!(m.is_silent());
    }

    #[test]
    fn a_missing_or_broken_block_is_none() {
        assert!(parse_loudnorm_json("").is_none());
        assert!(parse_loudnorm_json("no json here").is_none());
        assert!(parse_loudnorm_json("{\"input_i\": \"-20\"}").is_none());
        assert!(parse_loudnorm_json("}{").is_none());
    }

    // --- video pass ----------------------------------------------------------------------

    fn logo(position: LogoPosition, ranges: Vec<(f64, f64)>) -> LogoOverlay {
        LogoOverlay {
            image: PathBuf::from("branding/logo.png"),
            position,
            opacity: 0.85,
            width_pct: 18.0,
            visible_ranges: ranges,
        }
    }

    #[test]
    fn the_graph_concats_burns_subtitles_and_overlays_the_logo_on_its_ranges() {
        let burn = SubtitleBurn {
            ass: "run1.subs.ass".to_owned(),
            fonts_dir: Some("run1.fonts".to_owned()),
        };
        let graph = video_filtergraph(
            3,
            Some(&burn),
            Some(&logo(LogoPosition::TopLeft, vec![(0.0, 2.0), (3.0, 7.0)])),
            RenderProfile::Final,
        );
        assert_eq!(
            graph,
            "[0:v][1:v][2:v]concat=n=3:v=1:a=0[vc];\
             [vc]ass=run1.subs.ass:fontsdir=run1.fonts[vs];\
             [3:v]format=rgba,scale=194:-1,colorchannelmixer=aa=0.85[lg];\
             [vs][lg]overlay=x=120:y=240:shortest=1:\
             enable='between(t,0,1.983)+between(t,2.983,6.983)'[vo];\
             [vo]null[vout]"
        );
    }

    #[test]
    fn subtitles_without_a_fonts_dir_use_the_system_fonts() {
        let burn = SubtitleBurn {
            ass: "s.ass".to_owned(),
            fonts_dir: None,
        };
        let graph = video_filtergraph(1, Some(&burn), None, RenderProfile::Final);
        assert!(graph.contains("[vc]ass=s.ass[vs]"));
        assert!(!graph.contains("fontsdir"));
        assert!(graph.ends_with("[vs]null[vout]"));
    }

    #[test]
    fn without_subtitles_or_logo_the_graph_is_only_the_concat() {
        let graph = video_filtergraph(2, None, None, RenderProfile::Final);
        assert_eq!(graph, "[0:v][1:v]concat=n=2:v=1:a=0[vc];[vc]null[vout]");
    }

    #[test]
    fn a_logo_without_visible_ranges_is_not_overlaid() {
        let graph = video_filtergraph(
            2,
            None,
            Some(&logo(LogoPosition::TopLeft, vec![])),
            RenderProfile::Final,
        );
        assert!(!graph.contains("overlay"));
    }

    #[test]
    fn the_logo_stays_in_the_safe_zone_in_every_corner() {
        let at = |p| logo_position(p, RenderProfile::Final);
        assert_eq!(at(LogoPosition::TopLeft), ("120".into(), "240".into()));
        assert_eq!(at(LogoPosition::TopRight), ("900-w".into(), "240".into()));
        assert_eq!(
            at(LogoPosition::BottomLeft),
            ("120".into(), "1260-h".into())
        );
        assert_eq!(
            at(LogoPosition::BottomRight),
            ("900-w".into(), "1260-h".into())
        );
        // The preview is the same layout at half size.
        assert_eq!(
            logo_position(LogoPosition::TopRight, RenderProfile::Preview),
            ("450-w".into(), "120".into())
        );
    }

    #[test]
    fn the_logo_scales_with_the_profile() {
        let graph = video_filtergraph(
            1,
            None,
            Some(&logo(LogoPosition::TopLeft, vec![(0.0, 1.0)])),
            RenderProfile::Preview,
        );
        assert!(graph.contains("scale=97:-1"), "{graph}");
        assert!(graph.contains("overlay=x=60:y=120"), "{graph}");
    }

    #[test]
    fn video_args_loop_the_logo_and_report_progress() {
        let segments = vec!["seg-a.mp4".to_owned(), "seg-b.mp4".to_owned()];
        let args = video_args(
            &segments,
            Some(Path::new("/series/logo.png")),
            "GRAPH",
            240,
            RenderProfile::Final,
            "run1.video.mp4",
        );
        assert!(contains_seq(&args, &["-progress", "pipe:1"]));
        assert!(contains_seq(&args, &["-i", "seg-a.mp4", "-i", "seg-b.mp4"]));
        assert!(contains_seq(
            &args,
            &["-loop", "1", "-framerate", "30", "-i", "/series/logo.png"]
        ));
        assert_eq!(value_of(&args, "-filter_complex"), "GRAPH");
        assert_eq!(value_of(&args, "-map"), "[vout]");
        assert_eq!(value_of(&args, "-frames:v"), "240");
        assert_eq!(value_of(&args, "-preset"), "medium");
        assert_eq!(value_of(&args, "-crf"), "18");
        assert_eq!(args.last().unwrap(), "run1.video.mp4");
    }

    #[test]
    fn video_args_without_logo_have_no_loop_input() {
        let args = video_args(
            &["a.mp4".to_owned()],
            None,
            "G",
            30,
            RenderProfile::Preview,
            "o.mp4",
        );
        assert!(!args.contains(&"-loop".to_owned()));
        assert_eq!(value_of(&args, "-preset"), "ultrafast");
    }

    // --- mux -----------------------------------------------------------------------------

    #[test]
    fn the_mux_copies_the_video_and_encodes_aac_for_streaming() {
        let args = mux_args(
            "v.mp4",
            "a.wav",
            Path::new("/out/final.part.mp4"),
            RenderProfile::Final,
        );
        assert!(contains_seq(&args, &["-i", "v.mp4", "-i", "a.wav"]));
        assert!(contains_seq(
            &args,
            &["-map", "0:v", "-map", "1:a", "-c:v", "copy"]
        ));
        assert!(contains_seq(
            &args,
            &["-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2"]
        ));
        assert!(contains_seq(
            &args,
            &["-shortest", "-movflags", "+faststart"]
        ));
        assert_eq!(args.last().unwrap(), "/out/final.part.mp4");
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail("  abcdef  ", 3), "def");
        assert_eq!(tail("ab", 10), "ab");
    }
}
