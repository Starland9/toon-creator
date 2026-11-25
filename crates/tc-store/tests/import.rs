//! Media import (contracts/project-format.md rule 5; size limits of data-model.md).
//!
//! Written before the implementation (T016): the types and functions used here are the public
//! contract of `tc_store::import`.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use tc_store::{
    ImportError, ImportKind, MediaFormat, detect_format, import_file, import_file_with_limit,
    import_numbered, next_numbered_name, next_numbered_stem,
};

// ------------------------------------------------------------------------------------ helpers

fn repo_assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

/// Copies the real character images of the repository into a fresh folder and returns them
/// sorted (the repository assets are only read, never modified).
fn copied_character_images(into: &Path) -> Vec<PathBuf> {
    let mut copies = Vec::new();
    let mut sources: Vec<_> = fs::read_dir(repo_assets().join("characters"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg"))
        .collect();
    sources.sort();
    for source in sources {
        let copy = into.join(source.file_name().unwrap());
        fs::copy(&source, &copy).unwrap();
        copies.push(copy);
    }
    copies
}

fn padded(mut head: Vec<u8>) -> Vec<u8> {
    head.resize(head.len() + 128, 0);
    head
}

fn png() -> Vec<u8> {
    padded(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec())
}

fn jpeg() -> Vec<u8> {
    padded(b"\xFF\xD8\xFF\xE0\0\x10JFIF\0".to_vec())
}

fn riff(form: &[u8; 4]) -> Vec<u8> {
    let mut v = b"RIFF\x24\0\0\0".to_vec();
    v.extend_from_slice(form);
    padded(v)
}

fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
    let mut v = b"\0\0\0\x18ftyp".to_vec();
    v.extend_from_slice(brand);
    v.extend_from_slice(b"\0\0\0\0isomiso2");
    padded(v)
}

fn webm(doctype: &str) -> Vec<u8> {
    let mut v = b"\x1A\x45\xDF\xA3\x9F\x42\x86\x81\x01\x42\xF7\x81\x01\x42\xF2\x81\x04".to_vec();
    v.extend_from_slice(b"\x42\xF3\x81\x08\x42\x82");
    v.push(0x80 | u8::try_from(doctype.len()).unwrap());
    v.extend_from_slice(doctype.as_bytes());
    padded(v)
}

fn mp3_frame() -> Vec<u8> {
    padded(vec![0xFF, 0xFB, 0x90, 0x00])
}

fn id3() -> Vec<u8> {
    padded(b"ID3\x04\0\0\0\0\0\x10".to_vec())
}

fn write(path: &Path, bytes: &[u8]) -> PathBuf {
    fs::write(path, bytes).unwrap();
    path.to_owned()
}

/// A sparse file: `head` followed by zeros up to `len` bytes, without writing them.
fn sparse(path: &Path, head: &[u8], len: u64) -> PathBuf {
    let mut file = File::create(path).unwrap();
    file.write_all(head).unwrap();
    file.set_len(len).unwrap();
    path.to_owned()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

// --------------------------------------------------------------------------- magic bytes

#[test]
fn magic_bytes_identify_every_supported_format() {
    let cases = [
        (png(), MediaFormat::Png),
        (jpeg(), MediaFormat::Jpeg),
        (riff(b"WEBP"), MediaFormat::WebP),
        (riff(b"WAVE"), MediaFormat::Wav),
        (mp3_frame(), MediaFormat::Mp3),
        (id3(), MediaFormat::Mp3),
        (ftyp(b"M4A "), MediaFormat::M4a),
        (ftyp(b"M4B "), MediaFormat::M4a),
        (ftyp(b"isom"), MediaFormat::Mp4),
        (ftyp(b"mp42"), MediaFormat::Mp4),
        (ftyp(b"qt  "), MediaFormat::Mov),
        (webm("webm"), MediaFormat::WebM),
    ];
    for (bytes, expected) in cases {
        assert_eq!(detect_format(&bytes), Some(expected), "{expected:?}");
    }
}

#[test]
fn extensions_come_from_the_detected_format() {
    let extensions = [
        (MediaFormat::Png, "png"),
        (MediaFormat::Jpeg, "jpg"),
        (MediaFormat::WebP, "webp"),
        (MediaFormat::Mp3, "mp3"),
        (MediaFormat::Wav, "wav"),
        (MediaFormat::M4a, "m4a"),
        (MediaFormat::Mp4, "mp4"),
        (MediaFormat::Mov, "mov"),
        (MediaFormat::WebM, "webm"),
    ];
    for (format, ext) in extensions {
        assert_eq!(format.extension(), ext);
    }
}

#[test]
fn look_alikes_and_unsupported_containers_are_not_recognised() {
    let nothing: [(&str, Vec<u8>); 15] = [
        ("empty", Vec::new()),
        (
            "text",
            b"this is not a media file at all, just text".to_vec(),
        ),
        ("truncated png", b"\x89PNG".to_vec()),
        ("gif", padded(b"GIF89a".to_vec())),
        ("pdf", padded(b"%PDF-1.7".to_vec())),
        ("zip", padded(b"PK\x03\x04".to_vec())),
        ("avi", riff(b"AVI ")),
        ("matroska", webm("matroska")),
        ("heic photo", ftyp(b"heic")),
        ("avif photo", ftyp(b"avif")),
        (
            "text starting with ID3",
            b"ID3 tags are fun, said nobody".to_vec(),
        ),
        ("jpeg-ish", padded(b"\xFF\xD8\x00\x00".to_vec())),
        ("invalid mpeg bitrate", padded(vec![0xFF, 0xFF, 0xFF, 0xFF])),
        ("adts aac", padded(vec![0xFF, 0xF1, 0x50, 0x80])),
        (
            "text mentioning ftyp",
            b"the word ftyp is not at offset 4".to_vec(),
        ),
    ];
    for (what, bytes) in nothing {
        assert_eq!(detect_format(&bytes), None, "{what}");
    }
}

#[test]
fn each_kind_accepts_only_its_own_formats() {
    use ImportKind::{Audio, Image, Video};
    use MediaFormat::*;
    for format in [Png, Jpeg, WebP] {
        assert!(Image.accepts(format) && !Audio.accepts(format) && !Video.accepts(format));
    }
    for format in [Mp3, Wav, M4a, Mp4] {
        assert!(
            Audio.accepts(format) && !Image.accepts(format),
            "{format:?}"
        );
    }
    for format in [Mp4, Mov, WebM] {
        assert!(
            Video.accepts(format) && !Image.accepts(format),
            "{format:?}"
        );
    }
    assert!(!Video.accepts(M4a) && !Video.accepts(Mp3) && !Video.accepts(Wav));
    assert!(!Audio.accepts(Mov) && !Audio.accepts(WebM));
}

#[test]
fn size_limits_follow_the_data_model() {
    assert_eq!(ImportKind::Image.max_bytes(), 20 * 1024 * 1024);
    assert_eq!(ImportKind::Audio.max_bytes(), 200 * 1024 * 1024);
    assert_eq!(ImportKind::Video.max_bytes(), 500 * 1024 * 1024);
}

// ------------------------------------------------------------------- importing real files

#[test]
fn imports_the_real_character_images_as_numbered_jpegs() {
    let tmp = tempfile::tempdir().unwrap();
    let sources = copied_character_images(&tmp.path().join_dir("src"));
    assert!(sources.len() >= 9, "repository assets/characters changed?");
    let dest = tmp.path().join("series/characters/c1");

    for (i, source) in sources.iter().enumerate() {
        let original = fs::read(source).unwrap();
        let imported = import_numbered(source, &dest, "ref", ImportKind::Image).unwrap();
        let expected_name = format!("ref-{:02}.jpg", i + 1);
        assert_eq!(imported.rel.as_str(), expected_name);
        assert_eq!(imported.ext, "jpg");
        assert_eq!(imported.abs, dest.join(&expected_name));
        assert_eq!(imported.bytes, original.len() as u64);
        assert_eq!(
            imported.blake3,
            blake3::hash(&original).to_hex().to_string()
        );
        assert_eq!(fs::read(&imported.abs).unwrap(), original);
        // The source is copied, never moved.
        assert_eq!(fs::read(source).unwrap(), original);
    }
    // Only the imported files: no temporary file is left behind.
    assert_eq!(names(&dest).len(), sources.len());
    assert!(names(&dest).iter().all(|n| n.ends_with(".jpg")));
}

#[test]
fn imports_the_real_mp3_with_an_id3_header_and_cover_art() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("generic.mp3");
    fs::copy(repo_assets().join("sounds/generic.mp3"), &source).unwrap();
    let original = fs::read(&source).unwrap();
    assert_eq!(&original[..3], b"ID3");

    let dest = tmp.path().join("music");
    let imported = import_numbered(&source, &dest, "music", ImportKind::Audio).unwrap();
    assert_eq!(imported.rel.as_str(), "music-01.mp3");
    assert_eq!(imported.ext, "mp3");
    assert_eq!(imported.bytes, original.len() as u64);
    assert_eq!(fs::read(&imported.abs).unwrap(), original);
    assert_eq!(
        imported.blake3,
        blake3::hash(&original).to_hex().to_string()
    );
}

#[test]
fn extension_is_normalised_from_the_detected_type() {
    let tmp = tempfile::tempdir().unwrap();
    // A JPEG named `.PNG` and a PNG named `.JPEG`: the content decides, in lowercase.
    let a = write(&tmp.path().join("PHOTO.PNG"), &jpeg());
    let b = write(&tmp.path().join("shot.JPEG"), &png());
    let dest = tmp.path().join("out");
    assert_eq!(
        import_file(&a, &dest, "a", ImportKind::Image)
            .unwrap()
            .rel
            .as_str(),
        "a.jpg"
    );
    assert_eq!(
        import_file(&b, &dest, "b", ImportKind::Image)
            .unwrap()
            .rel
            .as_str(),
        "b.png"
    );
}

#[test]
fn imports_each_container_with_its_own_extension() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out");
    let cases = [
        (riff(b"WEBP"), ImportKind::Image, "webp"),
        (riff(b"WAVE"), ImportKind::Audio, "wav"),
        (mp3_frame(), ImportKind::Audio, "mp3"),
        (ftyp(b"M4A "), ImportKind::Audio, "m4a"),
        // An audio-only MP4 has no `M4A ` brand: accepted as audio, stored as `.m4a`.
        (ftyp(b"mp42"), ImportKind::Audio, "m4a"),
        (ftyp(b"isom"), ImportKind::Video, "mp4"),
        (ftyp(b"qt  "), ImportKind::Video, "mov"),
        (webm("webm"), ImportKind::Video, "webm"),
    ];
    for (i, (bytes, kind, ext)) in cases.into_iter().enumerate() {
        let src = write(&tmp.path().join(format!("in-{i}.bin")), &bytes);
        let imported = import_file(&src, &dest, &format!("f{i}"), kind).unwrap();
        assert_eq!(imported.ext, ext, "case {i}");
        assert_eq!(imported.rel.as_str(), format!("f{i}.{ext}"));
    }
}

// ---------------------------------------------------------------------------- rejections

#[test]
fn a_png_that_is_really_text_is_rejected_and_nothing_is_created() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = write(&tmp.path().join("cute.png"), b"not an image, just text\n");
    let dest = tmp.path().join("series/characters/c1");
    let error = import_file(&fake, &dest, "ref-01", ImportKind::Image).unwrap_err();
    assert!(
        matches!(
            error,
            ImportError::UnsupportedFormat {
                kind: ImportKind::Image,
                detected: None
            }
        ),
        "{error:?}"
    );
    assert!(
        !dest.exists(),
        "a rejected file must not even create the folder"
    );
}

#[test]
fn a_file_of_the_wrong_kind_is_rejected_and_reports_what_it_is() {
    let tmp = tempfile::tempdir().unwrap();
    let mp3 = write(&tmp.path().join("a.png"), &mp3_frame());
    let image = write(&tmp.path().join("b.mp3"), &png());
    let m4a = write(&tmp.path().join("c.mp4"), &ftyp(b"M4A "));
    let wav = write(&tmp.path().join("d.mp4"), &riff(b"WAVE"));
    let dest = tmp.path().join("out");

    let rejected = |src: &Path, kind| import_file(src, &dest, "x", kind).unwrap_err();
    assert!(matches!(
        rejected(&mp3, ImportKind::Image),
        ImportError::UnsupportedFormat {
            detected: Some(MediaFormat::Mp3),
            ..
        }
    ));
    assert!(matches!(
        rejected(&image, ImportKind::Audio),
        ImportError::UnsupportedFormat {
            detected: Some(MediaFormat::Png),
            ..
        }
    ));
    assert!(matches!(
        rejected(&m4a, ImportKind::Video),
        ImportError::UnsupportedFormat {
            detected: Some(MediaFormat::M4a),
            ..
        }
    ));
    assert!(matches!(
        rejected(&wav, ImportKind::Video),
        ImportError::UnsupportedFormat {
            detected: Some(MediaFormat::Wav),
            ..
        }
    ));
    assert!(!dest.exists());
}

#[test]
fn empty_files_directories_and_missing_files_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out");
    let empty = write(&tmp.path().join("empty.png"), b"");
    assert!(matches!(
        import_file(&empty, &dest, "x", ImportKind::Image),
        Err(ImportError::UnsupportedFormat { detected: None, .. })
    ));
    assert!(matches!(
        import_file(tmp.path(), &dest, "x", ImportKind::Image),
        Err(ImportError::NotAFile(_))
    ));
    assert!(matches!(
        import_file(
            &tmp.path().join("missing.png"),
            &dest,
            "x",
            ImportKind::Image
        ),
        Err(ImportError::Io { .. })
    ));
    assert!(!dest.exists());
}

#[test]
fn oversized_files_are_rejected_before_any_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out");
    let cases = [
        (png(), ImportKind::Image),
        (mp3_frame(), ImportKind::Audio),
        (ftyp(b"isom"), ImportKind::Video),
    ];
    for (i, (head, kind)) in cases.into_iter().enumerate() {
        let too_big = kind.max_bytes() + 1;
        let src = sparse(&tmp.path().join(format!("big-{i}")), &head, too_big);
        let error = import_file(&src, &dest, "x", kind).unwrap_err();
        match error {
            ImportError::TooLarge { bytes, max } => {
                assert_eq!((bytes, max), (too_big, kind.max_bytes()), "{kind:?}");
            }
            other => panic!("{kind:?}: expected TooLarge, got {other:?}"),
        }
    }
    assert!(!dest.exists());
}

#[test]
fn a_file_exactly_at_the_limit_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out");
    let at_limit = sparse(&tmp.path().join("at"), &png(), 4096);
    let over = sparse(&tmp.path().join("over"), &png(), 4097);

    let imported = import_file_with_limit(&at_limit, &dest, "ok", ImportKind::Image, 4096).unwrap();
    assert_eq!(imported.bytes, 4096);
    assert!(matches!(
        import_file_with_limit(&over, &dest, "no", ImportKind::Image, 4096),
        Err(ImportError::TooLarge {
            bytes: 4097,
            max: 4096
        })
    ));
    assert_eq!(names(&dest), ["ok.png"]);
}

#[test]
fn unsafe_stems_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let src = write(&tmp.path().join("a.png"), &png());
    let dest = tmp.path().join("out");
    for bad in ["", ".", "..", "../x", "a/b", "a\\b", "a.b", "C:x", "a\nb"] {
        assert!(
            matches!(
                import_file(&src, &dest, bad, ImportKind::Image),
                Err(ImportError::InvalidStem(_))
            ),
            "{bad:?}"
        );
    }
    assert!(!dest.exists());
}

// ------------------------------------------------------------------ names and collisions

#[test]
fn numbered_names_count_from_one_with_two_digits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // A folder that does not exist yet behaves like an empty one.
    assert_eq!(
        next_numbered_name(&dir.join("nope"), "ref", "png").unwrap(),
        "ref-01.png"
    );
    assert_eq!(next_numbered_name(dir, "ref", "png").unwrap(), "ref-01.png");
    assert_eq!(next_numbered_stem(dir, "ref").unwrap(), "ref-01");

    fs::write(dir.join("ref-01.png"), b"x").unwrap();
    assert_eq!(next_numbered_name(dir, "ref", "png").unwrap(), "ref-02.png");

    // The number is shared by every extension, and the highest one wins.
    fs::write(dir.join("ref-01.jpg"), b"x").unwrap();
    fs::write(dir.join("ref-03.webp"), b"x").unwrap();
    assert_eq!(next_numbered_name(dir, "ref", "png").unwrap(), "ref-04.png");
    assert_eq!(next_numbered_name(dir, "ref", "jpg").unwrap(), "ref-04.jpg");

    // Other prefixes and malformed names are ignored.
    fs::write(dir.join("reference-09.png"), b"x").unwrap();
    fs::write(dir.join("ref-xx.png"), b"x").unwrap();
    fs::write(dir.join("ref-.png"), b"x").unwrap();
    fs::write(dir.join("ref-05-2.png"), b"x").unwrap();
    assert_eq!(next_numbered_name(dir, "ref", "png").unwrap(), "ref-04.png");
    assert_eq!(
        next_numbered_name(dir, "audio", "mp3").unwrap(),
        "audio-01.mp3"
    );

    fs::write(dir.join("ref-99.png"), b"x").unwrap();
    assert_eq!(
        next_numbered_name(dir, "ref", "png").unwrap(),
        "ref-100.png"
    );
}

#[test]
fn importing_never_overwrites_an_existing_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("branding");
    let first = write(&tmp.path().join("one.png"), &png());
    let mut other = png();
    other.extend_from_slice(b"second");
    let second = write(&tmp.path().join("two.png"), &other);

    let a = import_file(&first, &dest, "logo", ImportKind::Image).unwrap();
    let b = import_file(&second, &dest, "logo", ImportKind::Image).unwrap();
    let c = import_file(&second, &dest, "logo", ImportKind::Image).unwrap();
    assert_eq!(a.rel.as_str(), "logo.png");
    assert_eq!(b.rel.as_str(), "logo-2.png");
    assert_eq!(c.rel.as_str(), "logo-3.png");
    assert_eq!(
        fs::read(&a.abs).unwrap(),
        png(),
        "the first logo is untouched"
    );
    assert_eq!(fs::read(&b.abs).unwrap(), other);
    assert_eq!(names(&dest), ["logo-2.png", "logo-3.png", "logo.png"]);

    // A free name is used even when a higher suffix exists; another extension does not collide.
    fs::remove_file(&a.abs).unwrap();
    let d = import_file(&second, &dest, "logo", ImportKind::Image).unwrap();
    assert_eq!(d.rel.as_str(), "logo.png");
    let jpg = write(&tmp.path().join("three.jpg"), &jpeg());
    assert_eq!(
        import_file(&jpg, &dest, "logo", ImportKind::Image)
            .unwrap()
            .rel
            .as_str(),
        "logo.jpg"
    );
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_counts_as_taken() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    std::os::unix::fs::symlink(tmp.path().join("nowhere"), dest.join("ref-01.png")).unwrap();
    let src = write(&tmp.path().join("a.png"), &png());
    let imported = import_file(&src, &dest, "ref-01", ImportKind::Image).unwrap();
    assert_eq!(imported.rel.as_str(), "ref-01-2.png");
}

#[cfg(unix)]
#[test]
fn a_symlinked_source_is_followed_because_the_user_picked_it() {
    let tmp = tempfile::tempdir().unwrap();
    let real = write(&tmp.path().join("real.png"), &png());
    let link = tmp.path().join("link.png");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let imported =
        import_file(&link, &tmp.path().join("out"), "ref-01", ImportKind::Image).unwrap();
    assert_eq!(fs::read(imported.abs).unwrap(), png());
}

#[test]
fn imported_files_give_their_path_relative_to_the_json_document() {
    let tmp = tempfile::tempdir().unwrap();
    let series_dir = tmp.path().join("series/mr-lonely-0193b2c4");
    let dest = series_dir.join("characters/0193b2c4-0000-7000-8000-0000000000c1");
    let src = write(&tmp.path().join("a.png"), &png());
    let imported = import_numbered(&src, &dest, "ref", ImportKind::Image).unwrap();

    // `rel` is relative to the destination folder; `rel_to` relocates it for a document.
    assert_eq!(imported.rel.as_str(), "ref-01.png");
    let for_series_json = imported.rel_to(&series_dir).unwrap();
    assert_eq!(
        for_series_json.as_str(),
        "characters/0193b2c4-0000-7000-8000-0000000000c1/ref-01.png"
    );
    assert!(imported.rel_to(&tmp.path().join("elsewhere")).is_err());
}

#[test]
fn a_failure_while_copying_leaves_no_temporary_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("out");
    // `dest` exists as a plain file: the folder cannot be created.
    fs::write(&dest, b"in the way").unwrap();
    let src = write(&tmp.path().join("a.png"), &png());
    assert!(import_file(&src, &dest, "x", ImportKind::Image).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"in the way");
}

/// `Path::join` for a folder that must also exist: keeps the test bodies short.
trait JoinDir {
    fn join_dir(&self, name: &str) -> PathBuf;
}

impl JoinDir for Path {
    fn join_dir(&self, name: &str) -> PathBuf {
        let dir = self.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
