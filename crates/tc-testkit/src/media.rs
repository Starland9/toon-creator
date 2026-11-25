//! Synthetic media for tests, generated with the system `ffmpeg` (lavfi sources).
//!
//! Every generator writes a real, valid file into the directory it is given and returns its
//! path, so render, probe and import tests run on genuine MP4 / MP3 / WAV / PNG files without
//! any binary fixture committed to the repository. Generators panic with a readable message when
//! ffmpeg fails (this is test-only code); call [`ffmpeg_available`] (or the [`require_ffmpeg!`]
//! macro) first to skip a test cleanly on a machine without ffmpeg.
//!
//! The `name` argument is a file stem: the right extension (`.mp4`, `.mp3`, `.wav`, `.png`) is
//! appended unless `name` already ends with it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Audio container/codec produced by [`make_audio`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    /// MP3 (libmp3lame, 128 kbit/s).
    Mp3,
    /// WAV (PCM signed 16-bit little-endian).
    Wav,
}

impl AudioFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }
}

/// Skips the current test (early `return`) with a clear message when ffmpeg or ffprobe is
/// missing from `PATH`. Use at the top of any test that needs real media.
#[macro_export]
macro_rules! require_ffmpeg {
    () => {
        if !$crate::media::ffmpeg_available() {
            eprintln!("SKIPPED: ffmpeg and ffprobe must be installed and on PATH for this test");
            return;
        }
    };
}

/// `true` when both `ffmpeg` and `ffprobe` can be run from `PATH` (checked once per process).
pub fn ffmpeg_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| runs_ok("ffmpeg") && runs_ok("ffprobe"))
}

fn runs_ok(program: &str) -> bool {
    Command::new(program)
        .arg("-version")
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Generates an H.264 MP4 of `secs` seconds and `w`x`h` pixels (lavfi `testsrc2`, 30 fps,
/// yuv420p). With `with_audio`, a 440 Hz sine AAC track of the same duration is muxed in.
///
/// `w` and `h` must be even (yuv420p).
pub fn make_video(dir: &Path, name: &str, secs: f32, w: u32, h: u32, with_audio: bool) -> PathBuf {
    assert!(
        w.is_multiple_of(2) && h.is_multiple_of(2) && w > 0 && h > 0,
        "make_video: yuv420p needs even, non-zero dimensions (got {w}x{h})"
    );
    let out = output_path(dir, name, "mp4");
    let mut ffmpeg = ffmpeg_command();
    ffmpeg.args(["-f", "lavfi", "-i"]);
    ffmpeg.arg(format!("testsrc2=size={w}x{h}:rate=30:duration={secs}"));
    if with_audio {
        ffmpeg.args(["-f", "lavfi", "-i"]);
        ffmpeg.arg(format!(
            "sine=frequency=440:sample_rate=44100:duration={secs}"
        ));
    }
    ffmpeg.args([
        "-t",
        &secs.to_string(),
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
    ]);
    if with_audio {
        ffmpeg.args(["-c:a", "aac", "-b:a", "128k"]);
    }
    ffmpeg.args(["-movflags", "+faststart"]);
    run(ffmpeg, &out)
}

/// Generates a mono 44.1 kHz 440 Hz sine tone of `secs` seconds in the given format.
pub fn make_audio(dir: &Path, name: &str, secs: f32, format: AudioFormat) -> PathBuf {
    let out = output_path(dir, name, format.extension());
    let mut ffmpeg = ffmpeg_command();
    ffmpeg.args(["-f", "lavfi", "-i"]);
    ffmpeg.arg(format!(
        "sine=frequency=440:sample_rate=44100:duration={secs}"
    ));
    ffmpeg.args(["-t", &secs.to_string()]);
    match format {
        AudioFormat::Mp3 => ffmpeg.args(["-c:a", "libmp3lame", "-b:a", "128k"]),
        AudioFormat::Wav => ffmpeg.args(["-c:a", "pcm_s16le"]),
    };
    run(ffmpeg, &out)
}

/// Generates a solid-colour PNG of `w`x`h` pixels filled with `rgb`.
pub fn make_png(dir: &Path, name: &str, w: u32, h: u32, rgb: [u8; 3]) -> PathBuf {
    assert!(w > 0 && h > 0, "make_png: dimensions must be non-zero");
    let out = output_path(dir, name, "png");
    let [r, g, b] = rgb;
    let mut ffmpeg = ffmpeg_command();
    ffmpeg.args(["-f", "lavfi", "-i"]);
    ffmpeg.arg(format!(
        "color=c=0x{r:02x}{g:02x}{b:02x}:size={w}x{h}:rate=1:duration=1,format=rgb24"
    ));
    ffmpeg.args(["-frames:v", "1", "-c:v", "png"]);
    run(ffmpeg, &out)
}

/// `dir/name` with `ext` appended unless `name` already ends with `.ext`.
fn output_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let suffix = format!(".{ext}");
    if name.ends_with(&suffix) {
        dir.join(name)
    } else {
        dir.join(format!("{name}{suffix}"))
    }
}

/// `ffmpeg -y -hide_banner -loglevel error`, ready for the input and codec arguments.
fn ffmpeg_command() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-nostdin"]);
    cmd
}

/// Appends `out` as the output file, runs ffmpeg and returns `out`; panics with ffmpeg's stderr
/// on failure.
fn run(mut ffmpeg: Command, out: &Path) -> PathBuf {
    ffmpeg.arg(out);
    let result = ffmpeg
        .output()
        .unwrap_or_else(|e| panic!("cannot run ffmpeg (is it on PATH?): {e}"));
    assert!(
        result.status.success(),
        "ffmpeg failed for {}: {}",
        out.display(),
        String::from_utf8_lossy(&result.stderr)
    );
    out.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn probe(path: &Path) -> Value {
        let out = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
            ])
            .arg(path)
            .output()
            .expect("ffprobe must run");
        assert!(
            out.status.success(),
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("ffprobe prints JSON")
    }

    fn duration(probe: &Value) -> f64 {
        probe["format"]["duration"]
            .as_str()
            .expect("format.duration")
            .parse()
            .expect("duration is a number")
    }

    fn stream<'a>(probe: &'a Value, kind: &str) -> Option<&'a Value> {
        probe["streams"]
            .as_array()
            .expect("streams array")
            .iter()
            .find(|s| s["codec_type"] == kind)
    }

    #[test]
    fn video_with_audio_has_both_streams_and_requested_shape() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_video(dir.path(), "clip", 2.0, 320, 568, true);
        assert_eq!(path, dir.path().join("clip.mp4"));
        let p = probe(&path);
        assert!(
            (duration(&p) - 2.0).abs() <= 0.1,
            "duration {}",
            duration(&p)
        );
        let v = stream(&p, "video").expect("video stream");
        assert_eq!(v["width"], 320);
        assert_eq!(v["height"], 568);
        assert_eq!(v["codec_name"], "h264");
        let a = stream(&p, "audio").expect("audio stream");
        assert_eq!(a["codec_name"], "aac");
    }

    #[test]
    fn silent_video_has_no_audio_stream() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_video(dir.path(), "silent.mp4", 1.5, 160, 284, false);
        assert_eq!(path, dir.path().join("silent.mp4"));
        let p = probe(&path);
        assert!(
            (duration(&p) - 1.5).abs() <= 0.1,
            "duration {}",
            duration(&p)
        );
        assert!(stream(&p, "video").is_some());
        assert!(stream(&p, "audio").is_none());
    }

    #[test]
    fn audio_mp3_and_wav_have_requested_duration() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        for (format, ext, codec) in [
            (AudioFormat::Mp3, "mp3", "mp3"),
            (AudioFormat::Wav, "wav", "pcm_s16le"),
        ] {
            let path = make_audio(dir.path(), "tone", 1.0, format);
            assert_eq!(path, dir.path().join(format!("tone.{ext}")));
            let p = probe(&path);
            assert!((duration(&p) - 1.0).abs() <= 0.1, "{ext}: {}", duration(&p));
            assert!(stream(&p, "video").is_none());
            let a = stream(&p, "audio").expect("audio stream");
            assert_eq!(a["codec_name"], codec);
        }
    }

    #[test]
    fn png_has_requested_size_and_colour() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_png(dir.path(), "tint", 64, 48, [18, 200, 77]);
        assert_eq!(path, dir.path().join("tint.png"));
        let p = probe(&path);
        let v = stream(&p, "video").expect("png is a single video frame");
        assert_eq!(v["codec_name"], "png");
        assert_eq!(v["width"], 64);
        assert_eq!(v["height"], 48);

        // Decode to raw RGB and check the first pixel (lossless PNG => exact colour).
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .expect("ffmpeg must run");
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 64 * 48 * 3);
        assert_eq!(&out.stdout[..3], &[18, 200, 77]);
    }

    #[test]
    fn extension_is_not_duplicated() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let png = make_png(dir.path(), "a.png", 8, 8, [1, 2, 3]);
        assert_eq!(png, dir.path().join("a.png"));
    }

    #[test]
    fn ffmpeg_available_is_stable() {
        assert_eq!(ffmpeg_available(), ffmpeg_available());
    }
}
