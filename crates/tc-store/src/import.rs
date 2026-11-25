//! Import of user media into the workspace (contracts/project-format.md rule 5).
//!
//! Imported files are **copied** (a project never refers to a file outside the workspace) under a
//! name chosen by the application. The real type of the file is checked from its **magic bytes**,
//! never from its extension; the extension of the copy comes from the detected type, in
//! lowercase (`photo.PNG` that is really a JPEG becomes `ref-01.jpg`). Size limits follow
//! data-model.md: 20 MiB per reference image, 200 MiB per audio file, 500 MiB per imported video
//! clip.
//!
//! ```text
//! kind    formats (magic bytes)                                           stored as
//! Image   PNG, JPEG, WebP                                                 png jpg webp
//! Audio   MP3 (frame sync or ID3 tag), WAV, M4A (ISO BMFF `ftyp`)        mp3 wav m4a
//! Video   MP4 (`ftyp`), MOV (`ftyp qt`), WebM (EBML, doctype `webm`)      mp4 mov webm
//! ```
//!
//! A file is never overwritten: if the name is taken, `-2`, `-3`… is appended to the stem. The
//! copy is streamed through [`write_atomic_with`] (temporary file in the destination folder, then
//! rename), so an interrupted import leaves nothing behind. Only the single-instance workspace
//! lock and the per-episode lock of the engine protect against two imports choosing the same
//! name at the same moment.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use tc_domain::AssetPath;

use crate::atomic::write_atomic_with;
use crate::paths::is_safe_folder_name;

/// Largest reference image (data-model.md `Character.referenceImages`).
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Largest imported audio file.
pub const MAX_AUDIO_BYTES: u64 = 200 * 1024 * 1024;
/// Largest imported video clip (data-model.md `Take.origin`).
pub const MAX_VIDEO_BYTES: u64 = 500 * 1024 * 1024;

/// How many bytes at the start of a file are enough to recognise every supported format (the
/// EBML header of a WebM file holds its doctype within its first 40 bytes).
const HEAD_LEN: usize = 64;
const COPY_BUFFER_LEN: usize = 64 * 1024;

/// What the user is importing: decides the accepted formats and the size limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportKind {
    /// Reference, style, logo or key images.
    Image,
    /// Music, sound effects, voice samples.
    Audio,
    /// A video clip standing in for a generated one.
    Video,
}

impl ImportKind {
    /// The size limit of this kind, in bytes.
    #[must_use]
    pub const fn max_bytes(self) -> u64 {
        match self {
            Self::Image => MAX_IMAGE_BYTES,
            Self::Audio => MAX_AUDIO_BYTES,
            Self::Video => MAX_VIDEO_BYTES,
        }
    }

    /// Whether a file of this `format` can be imported as this kind. An ISO BMFF file without
    /// the `M4A ` brand (`isom`, `mp42`…) cannot be told from an audio-only MP4 by its header,
    /// so it is accepted both as video and as audio.
    #[must_use]
    pub const fn accepts(self, format: MediaFormat) -> bool {
        use MediaFormat::{Jpeg, M4a, Mov, Mp3, Mp4, Png, Wav, WebM, WebP};
        matches!(
            (self, format),
            (Self::Image, Png | Jpeg | WebP)
                | (Self::Audio, Mp3 | Wav | M4a | Mp4)
                | (Self::Video, Mp4 | Mov | WebM)
        )
    }

    /// The extension of the copy: that of the format, except that an ISO BMFF file imported as
    /// audio is stored as `.m4a`.
    fn extension(self, format: MediaFormat) -> &'static str {
        match (self, format) {
            (Self::Audio, MediaFormat::Mp4) => MediaFormat::M4a.extension(),
            _ => format.extension(),
        }
    }
}

/// A file format recognised by its magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaFormat {
    /// PNG image.
    Png,
    /// JPEG image.
    Jpeg,
    /// WebP image.
    WebP,
    /// MPEG audio layer I-III, bare or with an ID3v2 tag.
    Mp3,
    /// RIFF WAVE audio.
    Wav,
    /// MPEG-4 audio (`M4A `, `M4B `, `M4P ` brands).
    M4a,
    /// MPEG-4 container (any other ISO BMFF brand that is not a still image).
    Mp4,
    /// QuickTime movie (`qt  ` brand).
    Mov,
    /// WebM (Matroska with the `webm` doctype; plain Matroska is not accepted).
    WebM,
}

impl MediaFormat {
    /// The lowercase extension of this format.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::M4a => "m4a",
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::WebM => "webm",
        }
    }
}

/// Recognises a supported format from the first bytes of a file (the first 64 bytes
/// when the file is that long). `None` for anything else, including truncated headers.
#[must_use]
pub fn detect_format(head: &[u8]) -> Option<MediaFormat> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(MediaFormat::Png);
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(MediaFormat::Jpeg);
    }
    if head.len() >= 12 && head.starts_with(b"RIFF") {
        return match &head[8..12] {
            b"WEBP" => Some(MediaFormat::WebP),
            b"WAVE" => Some(MediaFormat::Wav),
            _ => None,
        };
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return iso_bmff_format(&head[8..12]);
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        // EBML: WebM and Matroska differ by the doctype string of the EBML header.
        let header = &head[4..head.len().min(HEAD_LEN)];
        return header
            .windows(4)
            .any(|window| window == b"webm")
            .then_some(MediaFormat::WebM);
    }
    (is_id3_header(head) || is_mpeg_frame_header(head)).then_some(MediaFormat::Mp3)
}

/// The format of an ISO base media file from its major brand.
fn iso_bmff_format(brand: &[u8]) -> Option<MediaFormat> {
    match brand {
        b"M4A " | b"M4B " | b"M4P " => Some(MediaFormat::M4a),
        b"qt  " => Some(MediaFormat::Mov),
        // Still images share the container (HEIC photos from phones, AVIF).
        b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" | b"hevm" | b"hevs" | b"mif1"
        | b"msf1" | b"avif" | b"avis" => None,
        _ => Some(MediaFormat::Mp4),
    }
}

/// `ID3` + version 2.2-2.4 + sync-safe size (each of the 4 size bytes below 0x80).
fn is_id3_header(head: &[u8]) -> bool {
    head.len() >= 10
        && head.starts_with(b"ID3")
        && (2..=4).contains(&head[3])
        && head[4] != 0xFF
        && head[6..10].iter().all(|b| *b < 0x80)
}

/// An MPEG audio frame header: 11 sync bits, a real version and layer (ADTS AAC has layer 00),
/// and a real bitrate and sample-rate index.
fn is_mpeg_frame_header(head: &[u8]) -> bool {
    let [first, second, third, ..] = *head else {
        return false;
    };
    first == 0xFF
        && second & 0xE0 == 0xE0
        && (second >> 3) & 0b11 != 0b01
        && (second >> 1) & 0b11 != 0b00
        && third >> 4 != 0xF
        && (third >> 2) & 0b11 != 0b11
}

/// Failure to import a file.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// The source or the destination could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// What was being accessed.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// The source is not a regular file (a folder, a device…).
    #[error("{0} is not a file")]
    NotAFile(PathBuf),
    /// The content is not one of the formats allowed for this kind of import.
    #[error("not a supported {kind:?} file (detected: {detected:?})")]
    UnsupportedFormat {
        /// What was being imported.
        kind: ImportKind,
        /// What the magic bytes say, when they say something known (an MP3 given as an image).
        detected: Option<MediaFormat>,
    },
    /// The file is larger than the limit of its kind.
    #[error("file is {bytes} bytes, the limit is {max} bytes")]
    TooLarge {
        /// Size of the file (at least the limit plus one when it grew during the copy).
        bytes: u64,
        /// The limit.
        max: u64,
    },
    /// The destination name is empty or has a separator, a dot or another unsafe character.
    #[error("invalid file name {0:?}")]
    InvalidStem(String),
    /// The imported file is not inside the folder it is asked to be relative to.
    #[error("{file} is not inside {base}")]
    NotUnder {
        /// The imported file.
        file: PathBuf,
        /// The folder that was expected to contain it.
        base: PathBuf,
    },
}

/// A file copied into the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedFile {
    /// The file name, as a path **relative to the destination folder** (`ref-01.png`). Use
    /// [`ImportedFile::rel_to`] for the path to store in `series.json` or `episode.json`.
    pub rel: AssetPath,
    /// The absolute path of the copy.
    pub abs: PathBuf,
    /// Size in bytes.
    pub bytes: u64,
    /// Hex BLAKE3 digest of the content.
    pub blake3: String,
    /// Lowercase extension of the copy, from the detected type.
    pub ext: String,
}

impl ImportedFile {
    /// The path of the copy relative to `base_dir`, the folder of the JSON document that will
    /// refer to it (`characters/<id>/ref-01.png` for `series.json`).
    ///
    /// # Errors
    ///
    /// [`ImportError::NotUnder`] when the copy is not inside `base_dir`.
    pub fn rel_to(&self, base_dir: &Path) -> Result<AssetPath, ImportError> {
        let not_under = || ImportError::NotUnder {
            file: self.abs.clone(),
            base: base_dir.to_owned(),
        };
        let relative = self.abs.strip_prefix(base_dir).map_err(|_| not_under())?;
        let segments: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
        let joined = segments.ok_or_else(not_under)?.join("/");
        AssetPath::new(joined).map_err(|_| not_under())
    }
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ImportError + '_ {
    move |source| ImportError::Io {
        path: path.to_owned(),
        source,
    }
}

fn check_stem(stem: &str) -> Result<(), ImportError> {
    if is_safe_folder_name(stem) && !stem.contains('.') {
        Ok(())
    } else {
        Err(ImportError::InvalidStem(stem.to_owned()))
    }
}

/// Copies `src` to `<dest_dir>/<stem>.<ext>` (creating `dest_dir` if needed), after checking its
/// real type and size for `kind`. If the name is taken, `<stem>-2.<ext>`, `<stem>-3.<ext>`… is
/// used: an existing file is never overwritten. The source is left untouched.
///
/// # Errors
///
/// [`ImportError::UnsupportedFormat`], [`ImportError::TooLarge`] (both before anything is
/// created), [`ImportError::NotAFile`], [`ImportError::InvalidStem`] and [`ImportError::Io`].
pub fn import_file(
    src: &Path,
    dest_dir: &Path,
    stem: &str,
    kind: ImportKind,
) -> Result<ImportedFile, ImportError> {
    import_file_with_limit(src, dest_dir, stem, kind, kind.max_bytes())
}

/// [`import_file`] with an explicit size limit (tests use small ones).
pub fn import_file_with_limit(
    src: &Path,
    dest_dir: &Path,
    stem: &str,
    kind: ImportKind,
    max_bytes: u64,
) -> Result<ImportedFile, ImportError> {
    check_stem(stem)?;
    let metadata = fs::metadata(src).map_err(io_error(src))?;
    if !metadata.is_file() {
        return Err(ImportError::NotAFile(src.to_owned()));
    }
    let mut source = File::open(src).map_err(io_error(src))?;
    let mut head = Vec::with_capacity(HEAD_LEN);
    (&mut source)
        .take(HEAD_LEN as u64)
        .read_to_end(&mut head)
        .map_err(io_error(src))?;
    let detected = detect_format(&head);
    let Some(format) = detected.filter(|format| kind.accepts(*format)) else {
        return Err(ImportError::UnsupportedFormat { kind, detected });
    };
    if metadata.len() > max_bytes {
        return Err(ImportError::TooLarge {
            bytes: metadata.len(),
            max: max_bytes,
        });
    }

    let ext = kind.extension(format);
    fs::create_dir_all(dest_dir).map_err(io_error(dest_dir))?;
    let dest = free_path(dest_dir, stem, ext).map_err(io_error(dest_dir))?;
    source.seek(SeekFrom::Start(0)).map_err(io_error(src))?;

    let mut copy = Streamed::default();
    if let Err(source_error) = write_atomic_with(&dest, |out| copy.run(&mut source, out, max_bytes))
    {
        return Err(if copy.exceeded {
            // The file grew while it was being copied.
            ImportError::TooLarge {
                bytes: copy.bytes,
                max: max_bytes,
            }
        } else {
            ImportError::Io {
                path: dest,
                source: source_error,
            }
        });
    }

    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    Ok(ImportedFile {
        rel: AssetPath::new(file_name).map_err(|_| ImportError::InvalidStem(stem.to_owned()))?,
        abs: dest,
        bytes: copy.bytes,
        blake3: copy.hasher.finalize().to_hex().to_string(),
        ext: ext.to_owned(),
    })
}

/// [`import_file`] under the next free numbered name: `<prefix>-01.<ext>`, `<prefix>-02.<ext>`…
/// (see [`next_numbered_stem`]).
pub fn import_numbered(
    src: &Path,
    dest_dir: &Path,
    prefix: &str,
    kind: ImportKind,
) -> Result<ImportedFile, ImportError> {
    check_stem(prefix)?;
    let stem = next_numbered_stem(dest_dir, prefix).map_err(io_error(dest_dir))?;
    import_file(src, dest_dir, &stem, kind)
}

/// The next free numbered stem of `prefix` in `dir`: `ref-01` in an empty folder, `ref-04` when
/// `ref-03.png` is the highest. The number is shared by every extension (`ref-01.jpg` and
/// `ref-01.png` never coexist), and a missing folder counts as empty.
pub fn next_numbered_stem(dir: &Path, prefix: &str) -> io::Result<String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(format!("{prefix}-01"));
        }
        Err(error) => return Err(error),
    };
    let mut highest = 0u32;
    for entry in entries {
        let name = entry?.file_name();
        let number = name
            .to_str()
            .and_then(|name| name.strip_prefix(prefix))
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.split_once('.'))
            .map(|(digits, _extension)| digits)
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|digits| digits.parse::<u32>().ok());
        highest = highest.max(number.unwrap_or(0));
    }
    Ok(format!("{prefix}-{:02}", highest.saturating_add(1)))
}

/// `<prefix>-NN.<ext>`: [`next_numbered_stem`] plus the extension.
pub fn next_numbered_name(dir: &Path, prefix: &str, ext: &str) -> io::Result<String> {
    Ok(format!("{}.{ext}", next_numbered_stem(dir, prefix)?))
}

/// The first of `<stem>.<ext>`, `<stem>-2.<ext>`, `<stem>-3.<ext>`… that does not exist. A
/// dangling symbolic link counts as existing.
fn free_path(dir: &Path, stem: &str, ext: &str) -> io::Result<PathBuf> {
    let taken = |path: &Path| match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    };
    let first = dir.join(format!("{stem}.{ext}"));
    if !taken(&first)? {
        return Ok(first);
    }
    let mut n = 2u32;
    loop {
        let candidate = dir.join(format!("{stem}-{n}.{ext}"));
        if !taken(&candidate)? {
            return Ok(candidate);
        }
        n += 1;
    }
}

/// State of a streamed copy: size, digest, and whether the size limit was hit.
#[derive(Default)]
struct Streamed {
    bytes: u64,
    hasher: blake3::Hasher,
    exceeded: bool,
}

impl Streamed {
    /// Streams `source` into `out`, hashing on the way, and stops past `max_bytes`.
    fn run(&mut self, source: &mut File, out: &mut File, max_bytes: u64) -> io::Result<()> {
        let mut buffer = vec![0u8; COPY_BUFFER_LEN];
        loop {
            let read = match source.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            self.bytes += read as u64;
            if self.bytes > max_bytes {
                self.exceeded = true;
                return Err(io::Error::other("file exceeds the size limit"));
            }
            self.hasher.update(&buffer[..read]);
            out.write_all(&buffer[..read])?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_that_outgrows_the_limit_stops_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("src.bin");
        fs::write(&src_path, vec![7u8; COPY_BUFFER_LEN + 100]).unwrap();
        let mut src = File::open(&src_path).unwrap();
        let mut out = File::create(dir.path().join("out.bin")).unwrap();

        let mut copy = Streamed::default();
        let limit = COPY_BUFFER_LEN as u64 + 50;
        assert!(copy.run(&mut src, &mut out, limit).is_err());
        assert!(copy.exceeded);
        assert!(copy.bytes > limit);

        // Exactly at the limit is fine.
        let mut src = File::open(&src_path).unwrap();
        let mut copy = Streamed::default();
        copy.run(&mut src, &mut out, COPY_BUFFER_LEN as u64 + 100)
            .unwrap();
        assert!(!copy.exceeded);
        assert_eq!(copy.bytes, COPY_BUFFER_LEN as u64 + 100);
    }
}
