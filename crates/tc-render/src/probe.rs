//! Locating ffmpeg / ffprobe and probing media files.
//!
//! ffmpeg is always an external process (research.md §R5): [`locate`] finds the binaries (an
//! explicit path from the settings, else `PATH`), checks that the version is at least 6 and
//! whether the `ass` and `subtitles` filters (libass) exist, and [`probe`] reads the technical
//! metadata of a media file with `ffprobe -print_format json`.
//!
//! Every external command runs through `tokio::process` with a 30 s timeout; a command that
//! overruns is killed.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::Value;
use tc_domain::MediaMeta;
use tokio::process::Command;

/// Oldest supported ffmpeg major version.
pub const MIN_FFMPEG_MAJOR: u32 = 6;

/// Maximum duration of one external command.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Why ffmpeg could not be located or a file could not be probed.
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    /// `ffmpeg` or `ffprobe` does not exist (or is not executable).
    #[error("{program} not found ({location})")]
    NotFound {
        /// The missing program (`ffmpeg` or `ffprobe`).
        program: &'static str,
        /// Where it was looked for: the explicit path or `PATH`.
        location: String,
    },
    /// ffmpeg is older than [`MIN_FFMPEG_MAJOR`].
    #[error("ffmpeg {found} is too old: version {MIN_FFMPEG_MAJOR} or newer is required")]
    TooOld {
        /// The version string reported by `ffmpeg -version`.
        found: String,
    },
    /// ffmpeg lacks libass (the `ass` and `subtitles` filters), so subtitles cannot be burnt in.
    /// [`locate`] never returns this (it only sets `has_libass = false`); render steps that need
    /// subtitles use [`FfmpegTools::require_libass`].
    #[error("this ffmpeg was built without libass (no `ass` / `subtitles` filter)")]
    NoLibass,
    /// A command could not be run, exited with an error, or printed something unusable.
    #[error("{program} failed: {message}")]
    Exec {
        /// The program that failed.
        program: String,
        /// What went wrong (spawn error, exit status with stderr, unreadable output).
        message: String,
    },
    /// A command ran longer than the 30 s limit and was killed.
    #[error("{program} did not finish within {} s", COMMAND_TIMEOUT.as_secs())]
    Timeout {
        /// The program that was killed.
        program: String,
    },
}

/// Located ffmpeg tooling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegTools {
    /// Path of the `ffmpeg` binary.
    pub ffmpeg: PathBuf,
    /// Path of the `ffprobe` binary.
    pub ffprobe: PathBuf,
    /// Version string of ffmpeg, e.g. `6.1.1-3ubuntu5`.
    pub version: String,
    /// Whether both the `ass` and `subtitles` filters are available (libass). When `false`, the
    /// tools are still usable but subtitles cannot be burnt in.
    pub has_libass: bool,
}

impl FfmpegTools {
    /// `Ok` when libass is available, [`ProbeError::NoLibass`] otherwise.
    pub fn require_libass(&self) -> Result<(), ProbeError> {
        if self.has_libass {
            Ok(())
        } else {
            Err(ProbeError::NoLibass)
        }
    }
}

/// Technical description of a media file, as reported by ffprobe.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProbeInfo {
    /// Duration and dimensions (width/height of the first video stream). The duration is absent
    /// for still images, which have none.
    pub meta: MediaMeta,
    /// The file has a video stream (a still image counts; cover art attached to an audio file
    /// does not).
    pub has_video: bool,
    /// The file has an audio stream.
    pub has_audio: bool,
    /// Codec name of the first video stream (`h264`, `png`, …).
    pub video_codec: Option<String>,
    /// Codec name of the first audio stream (`aac`, `mp3`, …).
    pub audio_codec: Option<String>,
    /// Average frame rate of the first video stream, as reported (a still image reports its
    /// nominal rate).
    pub fps: Option<f32>,
}

/// Finds ffmpeg and ffprobe and checks them.
///
/// `explicit` is `AppSettings.ffmpeg_path`: the path of the `ffmpeg` binary (or of the folder
/// holding it); `ffprobe` is expected next to it, else searched in `PATH`. Without `explicit`,
/// both are searched in `PATH`.
///
/// # Errors
///
/// [`ProbeError::NotFound`] when a binary is missing, [`ProbeError::TooOld`] when ffmpeg is older
/// than version 6, [`ProbeError::Exec`] / [`ProbeError::Timeout`] when ffmpeg cannot be queried.
/// Missing libass is not an error: `has_libass` is `false` and a warning is logged.
pub async fn locate(explicit: Option<&Path>) -> Result<FfmpegTools, ProbeError> {
    let (ffmpeg, ffprobe) = match explicit {
        Some(path) => resolve_explicit(path)?,
        None => (
            find_in_path("ffmpeg").ok_or_else(|| not_found("ffmpeg", "PATH"))?,
            find_in_path("ffprobe").ok_or_else(|| not_found("ffprobe", "PATH"))?,
        ),
    };

    let output = run(&ffmpeg, ["-version"]).await?;
    let version = check_version(&String::from_utf8_lossy(&output.stdout))?;

    let output = run(&ffmpeg, ["-hide_banner", "-filters"]).await?;
    let has_libass = has_libass_filters(&String::from_utf8_lossy(&output.stdout));
    if !has_libass {
        tracing::warn!(ffmpeg = %ffmpeg.display(), "ffmpeg has no libass: subtitles cannot be burnt in");
    }

    Ok(FfmpegTools {
        ffmpeg,
        ffprobe,
        version,
        has_libass,
    })
}

/// Probes a media file with `ffprobe -print_format json`.
///
/// # Errors
///
/// [`ProbeError::Exec`] when the file is missing, is not a media file, or has neither a video nor
/// an audio stream; [`ProbeError::Timeout`] after 30 s.
pub async fn probe(tools: &FfmpegTools, path: &Path) -> Result<ProbeInfo, ProbeError> {
    // `file:` stops ffprobe from reading a name such as `a:b.mp4` as a protocol.
    let mut input = OsString::from("file:");
    input.push(path);
    let output = run(
        &tools.ffprobe,
        [
            OsStr::new("-v"),
            OsStr::new("error"),
            OsStr::new("-print_format"),
            OsStr::new("json"),
            OsStr::new("-show_format"),
            OsStr::new("-show_streams"),
            OsStr::new("-i"),
            &input,
        ],
    )
    .await?;
    parse_probe_json(&output.stdout).map_err(|message| ProbeError::Exec {
        program: program_name(&tools.ffprobe),
        message: format!("{}: {message}", path.display()),
    })
}

/// Synchronous [`probe`] for callers outside an async runtime (it builds a small runtime of its
/// own).
///
/// # Panics
///
/// Panics when called from inside a tokio runtime; use [`probe`] there.
///
/// # Errors
///
/// Same as [`probe`].
pub fn probe_blocking(tools: &FfmpegTools, path: &Path) -> Result<ProbeInfo, ProbeError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ProbeError::Exec {
            program: program_name(&tools.ffprobe),
            message: format!("cannot start an async runtime: {e}"),
        })?;
    runtime.block_on(probe(tools, path))
}

// ---------------------------------------------------------------------------------------------
// Locating binaries
// ---------------------------------------------------------------------------------------------

fn not_found(program: &'static str, location: &str) -> ProbeError {
    ProbeError::NotFound {
        program,
        location: location.to_owned(),
    }
}

/// `ffmpeg` -> `ffmpeg.exe` on Windows.
fn exe_name(base: &str) -> String {
    format!("{base}{}", std::env::consts::EXE_SUFFIX)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// First executable `name` in the `PATH` directories (like `which`).
fn find_in_path(name: &str) -> Option<PathBuf> {
    let file = exe_name(name);
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(&file))
        .find(|candidate| is_executable_file(candidate))
}

/// `(ffmpeg, ffprobe)` from the settings path: the binary itself or the folder holding it, with
/// `ffprobe` beside it or else in `PATH`.
fn resolve_explicit(explicit: &Path) -> Result<(PathBuf, PathBuf), ProbeError> {
    let ffmpeg = if explicit.is_dir() {
        explicit.join(exe_name("ffmpeg"))
    } else {
        explicit.to_path_buf()
    };
    if !is_executable_file(&ffmpeg) {
        return Err(not_found("ffmpeg", &explicit.display().to_string()));
    }
    let beside = ffmpeg.with_file_name(exe_name("ffprobe"));
    let ffprobe = if is_executable_file(&beside) {
        beside
    } else {
        find_in_path("ffprobe").ok_or_else(|| {
            not_found(
                "ffprobe",
                &format!("next to {} or in PATH", ffmpeg.display()),
            )
        })?
    };
    Ok((ffmpeg, ffprobe))
}

// ---------------------------------------------------------------------------------------------
// Version and filters
// ---------------------------------------------------------------------------------------------

/// Version token of the first line of `ffmpeg -version` (`ffmpeg version 6.1.1-3ubuntu5 …`).
fn version_token(version_output: &str) -> Option<&str> {
    version_output
        .lines()
        .next()?
        .strip_prefix("ffmpeg version ")?
        .split_whitespace()
        .next()
}

/// Major version of a version token: `6.1.1-3ubuntu5` -> 6, `n7.0` -> 7.
fn major_version(token: &str) -> Option<u32> {
    let token = token.strip_prefix('n').unwrap_or(token);
    let digits: String = token.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Checks the output of `ffmpeg -version` and returns the version token.
///
/// Development builds (`N-12345-gabcdef`, `git-…`) carry no release number: they are accepted,
/// being at least as recent as the latest release they were built from.
fn check_version(version_output: &str) -> Result<String, ProbeError> {
    let token = version_token(version_output).ok_or_else(|| ProbeError::Exec {
        program: "ffmpeg".to_owned(),
        message: format!(
            "unrecognised `-version` output: {:?}",
            version_output.lines().next().unwrap_or_default()
        ),
    })?;
    match major_version(token) {
        Some(major) if major >= MIN_FFMPEG_MAJOR => Ok(token.to_owned()),
        Some(_) => Err(ProbeError::TooOld {
            found: token.to_owned(),
        }),
        None if token.starts_with("N-") || token.starts_with("git-") => Ok(token.to_owned()),
        None => Err(ProbeError::Exec {
            program: "ffmpeg".to_owned(),
            message: format!("unrecognised version {token:?}"),
        }),
    }
}

/// Whether the output of `ffmpeg -filters` lists both the `ass` and `subtitles` filters
/// (lines look like ` T.C ass               V->V       Render ASS subtitles …`).
fn has_libass_filters(filters_output: &str) -> bool {
    let (mut ass, mut subtitles) = (false, false);
    for name in filters_output
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
    {
        ass |= name == "ass";
        subtitles |= name == "subtitles";
    }
    ass && subtitles
}

// ---------------------------------------------------------------------------------------------
// ffprobe output
// ---------------------------------------------------------------------------------------------

/// A JSON number, or a number written as a string (ffprobe prints most values as strings).
fn as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_u32(value: &Value) -> Option<u32> {
    match value {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A duration in seconds: finite and not negative.
fn as_duration(value: &Value) -> Option<f32> {
    as_f64(value)
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| d as f32)
}

/// `30/1` or `30000/1001` -> frames per second; `0/0` -> `None`.
fn parse_rate(rate: &str) -> Option<f32> {
    let value = match rate.split_once('/') {
        Some((num, den)) => {
            let (num, den) = (
                num.trim().parse::<f64>().ok()?,
                den.trim().parse::<f64>().ok()?,
            );
            if den == 0.0 {
                return None;
            }
            num / den
        }
        None => rate.trim().parse::<f64>().ok()?,
    };
    (value.is_finite() && value > 0.0).then_some(value as f32)
}

fn codec_type(stream: &Value) -> Option<&str> {
    stream["codec_type"].as_str()
}

/// Cover art embedded in an audio file shows up as a video stream; it is not video.
fn is_attached_picture(stream: &Value) -> bool {
    as_u32(&stream["disposition"]["attached_pic"]) == Some(1)
}

fn parse_probe_json(stdout: &[u8]) -> Result<ProbeInfo, String> {
    let root: Value =
        serde_json::from_slice(stdout).map_err(|e| format!("unreadable ffprobe output: {e}"))?;
    let streams = root["streams"].as_array().map_or(&[][..], Vec::as_slice);

    let video = streams
        .iter()
        .find(|s| codec_type(s) == Some("video") && !is_attached_picture(s));
    let audio = streams.iter().find(|s| codec_type(s) == Some("audio"));
    if video.is_none() && audio.is_none() {
        return Err("no audio or video stream".to_owned());
    }

    // The container duration, else the longest stream duration.
    let duration_s = as_duration(&root["format"]["duration"]).or_else(|| {
        streams
            .iter()
            .filter_map(|s| as_duration(&s["duration"]))
            .max_by(f32::total_cmp)
    });
    let codec = |stream: Option<&Value>| {
        stream
            .and_then(|s| s["codec_name"].as_str())
            .map(str::to_owned)
    };
    let fps = video.and_then(|s| {
        ["avg_frame_rate", "r_frame_rate"]
            .iter()
            .find_map(|key| s[*key].as_str().and_then(parse_rate))
    });

    Ok(ProbeInfo {
        meta: MediaMeta {
            duration_s,
            width: video.and_then(|s| as_u32(&s["width"])).filter(|w| *w > 0),
            height: video.and_then(|s| as_u32(&s["height"])).filter(|h| *h > 0),
            word_timings: None,
        },
        has_video: video.is_some(),
        has_audio: audio.is_some(),
        video_codec: codec(video),
        audio_codec: codec(audio),
        fps,
    })
}

// ---------------------------------------------------------------------------------------------
// Running commands
// ---------------------------------------------------------------------------------------------

fn program_name(program: &Path) -> String {
    program
        .file_name()
        .unwrap_or(program.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Runs `program` with `args` (30 s timeout, killed on overrun) and returns its output when it
/// exits successfully.
async fn run<I, S>(program: &Path, args: I) -> Result<Output, ProbeError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let name = program_name(program);
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    let output = match tokio::time::timeout(COMMAND_TIMEOUT, command.output()).await {
        Err(_elapsed) => return Err(ProbeError::Timeout { program: name }),
        Ok(Err(e)) if e.kind() == io::ErrorKind::NotFound => {
            return Err(ProbeError::NotFound {
                program: if name.starts_with("ffprobe") {
                    "ffprobe"
                } else {
                    "ffmpeg"
                },
                location: program.display().to_string(),
            });
        }
        Ok(Err(e)) => {
            return Err(ProbeError::Exec {
                program: name,
                message: format!("cannot run it: {e}"),
            });
        }
        Ok(Ok(output)) => output,
    };
    if output.status.success() {
        Ok(output)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        Err(ProbeError::Exec {
            program: name,
            message: if detail.is_empty() {
                output.status.to_string()
            } else {
                format!("{}: {detail}", output.status)
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_testkit::media::{AudioFormat, make_audio, make_png, make_video};
    use tc_testkit::require_ffmpeg;

    const FILTERS: &str = "Filters:\n  T.. = Timeline support\n  .S. = Slice threading\n  ..C = Command support\n  A = Audio input/output\n  V = Video input/output\n  N = Dynamic number and/or type of input/output\n  | = Source or sink filter\n ... abench            A->A       Benchmark part of a filtergraph.\n T.C ass               V->V       Render ASS subtitles onto input video using the libass library.\n ... subtitles         V->V       Render text subtitles onto input video using the libass library.\n";

    #[test]
    fn version_token_and_major_from_real_and_unusual_banners() {
        let banner = "ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers\nbuilt with gcc 13\n";
        assert_eq!(version_token(banner), Some("6.1.1-3ubuntu5"));
        assert_eq!(major_version("6.1.1-3ubuntu5"), Some(6));
        assert_eq!(major_version("n7.0"), Some(7));
        assert_eq!(major_version("10.2"), Some(10));
        assert_eq!(major_version("N-113456-gabcdef"), None);
        assert_eq!(version_token("not ffmpeg at all"), None);
        assert_eq!(version_token(""), None);
    }

    #[test]
    fn check_version_enforces_the_minimum_major() {
        let ok = |v: &str| check_version(&format!("ffmpeg version {v} Copyright (c)"));
        assert_eq!(ok("6.0").unwrap(), "6.0");
        assert_eq!(ok("6.1.1-3ubuntu5").unwrap(), "6.1.1-3ubuntu5");
        assert_eq!(ok("n7.1.2").unwrap(), "n7.1.2");
        assert_eq!(ok("N-113456-gabcdef").unwrap(), "N-113456-gabcdef");
        assert!(matches!(
            ok("5.1.4-0+deb12u1"),
            Err(ProbeError::TooOld { found }) if found == "5.1.4-0+deb12u1"
        ));
        assert!(matches!(ok("4.4.2"), Err(ProbeError::TooOld { .. })));
        assert!(matches!(ok("weird"), Err(ProbeError::Exec { .. })));
        assert!(matches!(
            check_version("garbage"),
            Err(ProbeError::Exec { .. })
        ));
    }

    #[test]
    fn libass_needs_both_filters() {
        assert!(has_libass_filters(FILTERS));
        let only_ass = FILTERS.replace(" subtitles ", " subtitled ");
        assert!(!has_libass_filters(&only_ass));
        let only_subtitles = FILTERS.replace(" ass ", " asx ");
        assert!(!has_libass_filters(&only_subtitles));
        // Description text mentioning the names must not count.
        assert!(!has_libass_filters(
            " ... foo   V->V   Render ass subtitles\n"
        ));
        assert!(!has_libass_filters(""));
    }

    #[test]
    fn require_libass_reports_no_libass() {
        let mut tools = FfmpegTools {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            version: "6.1.1".into(),
            has_libass: true,
        };
        assert!(tools.require_libass().is_ok());
        tools.has_libass = false;
        assert!(matches!(tools.require_libass(), Err(ProbeError::NoLibass)));
    }

    #[test]
    fn frame_rates() {
        assert_eq!(parse_rate("30/1"), Some(30.0));
        assert!((parse_rate("30000/1001").unwrap() - 29.97).abs() < 0.01);
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("25"), Some(25.0));
        assert_eq!(parse_rate("n/a"), None);
    }

    #[test]
    fn parses_ffprobe_json_with_string_and_number_values() {
        let json = br#"{
            "streams": [
                {"codec_type":"video","codec_name":"h264","width":1080,"height":"1920",
                 "avg_frame_rate":"30/1","duration":"2.000000","disposition":{"attached_pic":0}},
                {"codec_type":"audio","codec_name":"aac","duration":"2.010000"}
            ],
            "format": {"duration":"2.011000"}
        }"#;
        let info = parse_probe_json(json).unwrap();
        assert_eq!(info.meta.width, Some(1080));
        assert_eq!(info.meta.height, Some(1920));
        assert!((info.meta.duration_s.unwrap() - 2.011).abs() < 1e-3);
        assert!(info.has_video && info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("h264"));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.fps, Some(30.0));
    }

    #[test]
    fn duration_falls_back_to_the_longest_stream() {
        let json = br#"{"streams":[
            {"codec_type":"audio","codec_name":"opus","duration":"1.5"},
            {"codec_type":"video","codec_name":"vp9","width":8,"height":8,"duration":"2.5"}
        ],"format":{}}"#;
        let info = parse_probe_json(json).unwrap();
        assert_eq!(info.meta.duration_s, Some(2.5));
    }

    #[test]
    fn cover_art_is_not_video() {
        let json = br#"{"streams":[
            {"codec_type":"audio","codec_name":"mp3"},
            {"codec_type":"video","codec_name":"mjpeg","width":500,"height":500,
             "disposition":{"attached_pic":1}}
        ],"format":{"duration":"3.0"}}"#;
        let info = parse_probe_json(json).unwrap();
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.meta.width, None);
    }

    #[test]
    fn no_streams_or_garbage_is_an_error() {
        assert!(parse_probe_json(br#"{"streams":[],"format":{}}"#).is_err());
        assert!(parse_probe_json(b"{\n\n}").is_err());
        assert!(parse_probe_json(b"not json").is_err());
    }

    #[test]
    fn finds_executables_in_path_only() {
        // `sh` exists on every unix box; a made-up name does not.
        #[cfg(unix)]
        assert!(find_in_path("sh").is_some());
        assert!(find_in_path("definitely-not-a-real-program-xyz").is_none());
    }

    #[tokio::test]
    async fn locate_finds_the_system_ffmpeg() {
        require_ffmpeg!();
        let tools = locate(None).await.unwrap();
        assert!(tools.ffmpeg.is_file());
        assert!(tools.ffprobe.is_file());
        assert!(
            major_version(&tools.version).is_some_and(|m| m >= MIN_FFMPEG_MAJOR),
            "version {}",
            tools.version
        );
        assert!(tools.has_libass, "the dev machine ffmpeg ships libass");
        assert!(tools.require_libass().is_ok());
    }

    #[tokio::test]
    async fn locate_accepts_an_explicit_binary_or_folder() {
        require_ffmpeg!();
        let found = locate(None).await.unwrap();
        let by_file = locate(Some(&found.ffmpeg)).await.unwrap();
        assert_eq!(by_file, found);
        let folder = found.ffmpeg.parent().unwrap();
        let by_folder = locate(Some(folder)).await.unwrap();
        assert_eq!(by_folder.ffmpeg, found.ffmpeg);
        assert_eq!(by_folder.version, found.version);
    }

    #[tokio::test]
    async fn locate_with_a_bogus_path_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        for bogus in [
            dir.path().join("no-such-ffmpeg"),
            dir.path().to_path_buf(), // a folder without ffmpeg in it
            PathBuf::new(),
        ] {
            let err = locate(Some(&bogus)).await.unwrap_err();
            assert!(
                matches!(
                    err,
                    ProbeError::NotFound {
                        program: "ffmpeg",
                        ..
                    }
                ),
                "{bogus:?}: {err}"
            );
        }
        // A file that is not executable is not an ffmpeg either.
        let plain = dir.path().join("ffmpeg");
        std::fs::write(&plain, "not a program").unwrap();
        #[cfg(unix)]
        assert!(matches!(
            locate(Some(&plain)).await,
            Err(ProbeError::NotFound { .. })
        ));
    }

    async fn tools() -> FfmpegTools {
        locate(None).await.expect("ffmpeg is installed")
    }

    #[tokio::test]
    async fn probes_a_portrait_video_with_audio() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_video(dir.path(), "clip", 2.0, 1080, 1920, true);
        let info = probe(&tools().await, &path).await.unwrap();
        assert_eq!(info.meta.width, Some(1080));
        assert_eq!(info.meta.height, Some(1920));
        let duration = info.meta.duration_s.expect("duration");
        assert!((duration - 2.0).abs() <= 0.1, "duration {duration}");
        assert!(info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("h264"));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert!((info.fps.expect("fps") - 30.0).abs() < 0.01);
        assert!(info.meta.word_timings.is_none());
    }

    #[tokio::test]
    async fn probes_a_silent_video() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_video(dir.path(), "silent", 1.0, 320, 568, false);
        let info = probe(&tools().await, &path).await.unwrap();
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.audio_codec, None);
    }

    #[tokio::test]
    async fn probes_an_audio_only_mp3() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_audio(dir.path(), "tone", 3.0, AudioFormat::Mp3);
        let info = probe(&tools().await, &path).await.unwrap();
        let duration = info.meta.duration_s.expect("duration");
        assert!((duration - 3.0).abs() <= 0.1, "duration {duration}");
        assert!(info.has_audio);
        assert!(!info.has_video);
        assert_eq!(info.meta.width, None);
        assert_eq!(info.meta.height, None);
        assert_eq!(info.audio_codec.as_deref(), Some("mp3"));
        assert_eq!(info.video_codec, None);
        assert_eq!(info.fps, None);
    }

    #[tokio::test]
    async fn probes_a_png() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_png(dir.path(), "frame", 512, 512, [200, 30, 30]);
        let info = probe(&tools().await, &path).await.unwrap();
        assert_eq!(info.meta.width, Some(512));
        assert_eq!(info.meta.height, Some(512));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("png"));
    }

    #[tokio::test]
    async fn a_non_media_file_is_an_error() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.mp4");
        std::fs::write(&path, "this is not a video").unwrap();
        let err = probe(&tools().await, &path).await.unwrap_err();
        assert!(
            matches!(&err, ProbeError::Exec { program, .. } if program == "ffprobe"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_missing_file_is_an_error() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let err = probe(&tools().await, &dir.path().join("gone.mp4"))
            .await
            .unwrap_err();
        assert!(matches!(err, ProbeError::Exec { .. }), "{err}");
    }

    #[tokio::test]
    async fn a_name_that_looks_like_a_protocol_is_still_a_file() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_png(dir.path(), "a:b", 16, 16, [1, 2, 3]);
        let info = probe(&tools().await, &path).await.unwrap();
        assert_eq!(info.meta.width, Some(16));
    }

    #[test]
    fn probe_blocking_works_outside_a_runtime() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_audio(dir.path(), "tone", 1.0, AudioFormat::Wav);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let tools = runtime.block_on(locate(None)).unwrap();
        drop(runtime);
        let info = probe_blocking(&tools, &path).unwrap();
        assert!(info.has_audio);
        assert!((info.meta.duration_s.unwrap() - 1.0).abs() <= 0.1);
    }
}
