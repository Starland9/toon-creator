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

/// Generates a JPEG picture of `w`x`h` pixels filled with `rgb` (baseline mjpeg with a JFIF
/// header, like a photo exported by a phone).
pub fn make_jpg(dir: &Path, name: &str, w: u32, h: u32, rgb: [u8; 3]) -> PathBuf {
    assert!(w > 0 && h > 0, "make_jpg: dimensions must be non-zero");
    let out = output_path(dir, name, "jpg");
    let [r, g, b] = rgb;
    let mut ffmpeg = ffmpeg_command();
    ffmpeg.args(["-f", "lavfi", "-i"]);
    ffmpeg.arg(format!(
        "color=c=0x{r:02x}{g:02x}{b:02x}:size={w}x{h}:rate=1:duration=1"
    ));
    ffmpeg.args(["-frames:v", "1", "-c:v", "mjpeg", "-q:v", "3"]);
    run(ffmpeg, &out)
}

/// Generates an MP3 of `secs` seconds shaped like a song exported by a music app: an ID3v2.3
/// header with title and artist tags and an embedded JPEG cover (attached picture), then a
/// 440 Hz tone at 64 kbit/s.
pub fn make_song_mp3(dir: &Path, name: &str, secs: f32) -> PathBuf {
    let out = output_path(dir, name, "mp3");
    // ffmpeg stops at the end of a generated cover stream: the cover must be a file.
    let staging = tempfile::tempdir().expect("make_song_mp3: temp dir for the cover");
    let cover = make_jpg(staging.path(), "cover", 320, 320, [42, 111, 219]);
    let mut ffmpeg = ffmpeg_command();
    ffmpeg.args(["-f", "lavfi", "-i"]);
    ffmpeg.arg(format!(
        "sine=frequency=440:sample_rate=44100:duration={secs}"
    ));
    ffmpeg.arg("-i").arg(&cover);
    ffmpeg.args([
        "-map",
        "0:a",
        "-map",
        "1:v",
        "-c:a",
        "libmp3lame",
        "-b:a",
        "64k",
        "-c:v",
        "copy",
        "-disposition:v",
        "attached_pic",
        "-id3v2_version",
        "3",
        "-metadata",
        "title=Sample song",
        "-metadata",
        "artist=tc-testkit",
        "-metadata:s:v",
        "title=Album cover",
        "-metadata:s:v",
        "comment=Cover (front)",
    ]);
    run(ffmpeg, &out)
}

/// Number of pictures in [`sample_character_images`].
pub const SAMPLE_IMAGE_COUNT: usize = 9;

/// Duration in seconds of [`sample_song_mp3`] (the length of a typical channel jingle).
pub const SAMPLE_SONG_SECS: f32 = 44.4;

/// Nine distinct JPEG pictures (different colours and sizes) standing for the character
/// drawings a user imports, sorted by name (`character-01.jpg` …).
///
/// They are generated once into a cache folder of the system temp directory and shared by every
/// test and test process, so no personal media has to live in the repository. Tests copy them
/// before use and must never modify them.
pub fn sample_character_images() -> &'static [PathBuf] {
    &samples().images
}

/// A [`SAMPLE_SONG_SECS`] song (see [`make_song_mp3`]) standing for a jingle the user imports.
/// Shared like [`sample_character_images`].
pub fn sample_song_mp3() -> &'static Path {
    &samples().song
}

/// Bump when the generators or the set change: older cache folders are then ignored.
const SAMPLES_VERSION: u32 = 1;
const SAMPLES_DONE: &str = ".complete";
const SAMPLE_COLOURS: [[u8; 3]; SAMPLE_IMAGE_COUNT] = [
    [217, 79, 42],
    [42, 111, 219],
    [245, 197, 24],
    [46, 160, 67],
    [137, 87, 229],
    [230, 90, 160],
    [20, 20, 20],
    [240, 240, 235],
    [0, 150, 160],
];
const SAMPLE_SIZES: [(u32, u32); 3] = [(720, 960), (800, 800), (640, 1136)];

struct Samples {
    images: Vec<PathBuf>,
    song: PathBuf,
}

fn samples() -> &'static Samples {
    static SAMPLES: OnceLock<Samples> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let dir = samples_dir();
        Samples {
            images: (1..=SAMPLE_IMAGE_COUNT)
                .map(|n| dir.join(format!("character-{n:02}.jpg")))
                .collect(),
            song: dir.join("song.mp3"),
        }
    })
}

/// The shared cache folder, generated on first use. Test processes may race: each one fills its
/// own staging folder and renames it into place, and a process that loses drops its copy.
fn samples_dir() -> PathBuf {
    let root = std::env::temp_dir();
    let dir = root.join(format!("tc-testkit-samples-v{SAMPLES_VERSION}"));
    if dir.join(SAMPLES_DONE).is_file() {
        return dir;
    }
    let staging = tempfile::Builder::new()
        .prefix("tc-testkit-samples-")
        .tempdir_in(&root)
        .expect("samples: staging folder");
    for (i, rgb) in SAMPLE_COLOURS.iter().enumerate() {
        let (w, h) = SAMPLE_SIZES[i % SAMPLE_SIZES.len()];
        make_jpg(
            staging.path(),
            &format!("character-{:02}", i + 1),
            w,
            h,
            *rgb,
        );
    }
    make_song_mp3(staging.path(), "song", SAMPLE_SONG_SECS);
    std::fs::write(staging.path().join(SAMPLES_DONE), b"").expect("samples: marker");
    let staging = staging.keep();
    if std::fs::rename(&staging, &dir).is_err() {
        // Another test process got there first: keep its copy.
        let _ = std::fs::remove_dir_all(&staging);
        assert!(
            dir.join(SAMPLES_DONE).is_file(),
            "samples: {} is incomplete, delete it",
            dir.display()
        );
    }
    dir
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
    fn jpg_has_requested_size_and_a_jfif_header() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_jpg(dir.path(), "photo", 64, 48, [200, 30, 30]);
        assert_eq!(path, dir.path().join("photo.jpg"));
        assert_eq!(&std::fs::read(&path).unwrap()[..3], b"\xFF\xD8\xFF");
        let p = probe(&path);
        let v = stream(&p, "video").expect("a jpeg is a single video frame");
        assert_eq!(v["codec_name"], "mjpeg");
        assert_eq!(v["width"], 64);
        assert_eq!(v["height"], 48);
    }

    #[test]
    fn song_mp3_has_an_id3_header_a_cover_and_the_requested_duration() {
        require_ffmpeg!();
        let dir = tempfile::tempdir().unwrap();
        let path = make_song_mp3(dir.path(), "song", 3.0);
        assert_eq!(path, dir.path().join("song.mp3"));
        assert_eq!(&std::fs::read(&path).unwrap()[..3], b"ID3");
        let p = probe(&path);
        assert!(
            (duration(&p) - 3.0).abs() <= 0.1,
            "duration {}",
            duration(&p)
        );
        assert_eq!(stream(&p, "audio").expect("audio")["codec_name"], "mp3");
        let cover = stream(&p, "video").expect("cover art");
        assert_eq!(cover["disposition"]["attached_pic"], 1);
        assert_eq!(p["format"]["tags"]["title"], "Sample song");
    }

    #[test]
    fn the_sample_set_is_nine_distinct_sorted_jpegs_and_a_44_s_song() {
        require_ffmpeg!();
        let images = sample_character_images();
        assert_eq!(images.len(), SAMPLE_IMAGE_COUNT);
        assert!(images.windows(2).all(|w| w[0] < w[1]), "sorted by name");
        assert!(
            images
                .iter()
                .all(|p| p.extension().is_some_and(|e| e == "jpg"))
        );
        let mut contents: Vec<Vec<u8>> = images.iter().map(|p| std::fs::read(p).unwrap()).collect();
        contents.sort();
        contents.dedup();
        assert_eq!(contents.len(), SAMPLE_IMAGE_COUNT, "all different");

        let song = sample_song_mp3();
        assert_eq!(&std::fs::read(song).unwrap()[..3], b"ID3");
        let p = probe(song);
        let secs = duration(&p);
        assert!(
            (secs - f64::from(SAMPLE_SONG_SECS)).abs() <= 0.2,
            "duration {secs}"
        );

        // Generated once per process: later calls hand out the same files.
        assert_eq!(sample_character_images().as_ptr(), images.as_ptr());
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
