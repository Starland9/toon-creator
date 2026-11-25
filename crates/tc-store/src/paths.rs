//! Folder names and path safety (contracts/project-format.md rules 4 and 6).
//!
//! * [`slugify`] / [`folder_name`] build the `<slug>-<id8>` folder names.
//! * [`resolve_in_workspace`] turns a relative path read from a JSON document into a real path,
//!   refusing absolute paths, `..` segments and symbolic links that lead outside the workspace.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Maximum length of the slug part of a folder name.
pub const MAX_SLUG_LEN: usize = 40;

/// Slug used when a title has no ASCII letter or digit at all.
pub const FALLBACK_SLUG: &str = "untitled";

/// Lowercase non-ASCII letters mapped to one ASCII replacement (accents, Latin extensions).
/// Characters absent from the table (and from the ligature list) act as word separators.
const FOLD_GROUPS: &[(&str, &str)] = &[
    ("àáâãäåāăąǎ", "a"),
    ("çćĉċč", "c"),
    ("ďđð", "d"),
    ("èéêëēĕėęě", "e"),
    ("ĝğġģ", "g"),
    ("ĥħ", "h"),
    ("ìíîïĩīĭįıǐ", "i"),
    ("ĵ", "j"),
    ("ķĸ", "k"),
    ("ĺļľŀł", "l"),
    ("ñńņňŉŋ", "n"),
    ("òóôõöøōŏőǒ", "o"),
    ("ŕŗř", "r"),
    ("śŝşš", "s"),
    ("ţťŧ", "t"),
    ("ùúûüũūŭůűųǔ", "u"),
    ("ŵ", "w"),
    ("ýÿŷ", "y"),
    ("źżž", "z"),
    ("æ", "ae"),
    ("œ", "oe"),
    ("ß", "ss"),
    ("þ", "th"),
    ("ĳ", "ij"),
];

fn fold_char(c: char) -> Option<&'static str> {
    FOLD_GROUPS
        .iter()
        .find(|(chars, _)| chars.contains(c))
        .map(|(_, replacement)| *replacement)
}

/// Lowercases `input` and replaces accented letters by their ASCII base letter. Combining marks
/// are dropped; any other non-ASCII character becomes a space.
fn fold_to_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars().flat_map(char::to_lowercase) {
        if c.is_ascii() {
            out.push(c);
        } else if ('\u{0300}'..='\u{036f}').contains(&c) {
            // Combining diacritical mark (decomposed input such as `e` + U+0301): dropped.
        } else if let Some(replacement) = fold_char(c) {
            out.push_str(replacement);
        } else {
            out.push(' ');
        }
    }
    out
}

/// Turns a human title into a folder slug: ASCII, lowercase, `[a-z0-9-]`, at most
/// [`MAX_SLUG_LEN`] characters, no leading/trailing/double dash.
///
/// `"Épisode à l'école"` gives `"episode-a-l-ecole"`. A title without any usable character gives
/// [`FALLBACK_SLUG`].
#[must_use]
pub fn slugify(input: &str) -> String {
    let mut slug = String::new();
    let mut pending_dash = false;
    for c in fold_to_ascii(input).chars() {
        if c.is_ascii_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.push(c);
        } else {
            pending_dash = true;
        }
    }
    // Pure ASCII: truncating on a byte index is safe.
    slug.truncate(MAX_SLUG_LEN);
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        FALLBACK_SLUG.to_owned()
    } else {
        slug
    }
}

/// The `<slug>-<id8>` folder name of a series or an episode (`short_id` is `Id::short()`).
///
/// Renaming a series does not rename its folder, so this is only called at creation.
#[must_use]
pub fn folder_name(title: &str, short_id: &str) -> String {
    format!("{}-{short_id}", slugify(title))
}

/// A rejected path.
#[derive(Debug, thiserror::Error)]
pub enum PathError {
    /// Nothing to resolve.
    #[error("empty path")]
    Empty,
    /// Absolute path (or drive prefix).
    #[error("absolute path {0:?} is not allowed")]
    Absolute(String),
    /// A `..` segment.
    #[error("path {0:?} contains a `..` segment")]
    ParentDir(String),
    /// Any other malformed path.
    #[error("invalid path {path:?}: {reason}")]
    Invalid {
        /// The rejected path.
        path: String,
        /// Why it was rejected.
        reason: &'static str,
    },
    /// The path (after resolving symbolic links) leaves the workspace.
    #[error("path {0:?} resolves outside the workspace")]
    OutsideWorkspace(PathBuf),
    /// The file system could not be inspected.
    #[error("cannot resolve path: {0}")]
    Io(#[from] io::Error),
}

fn invalid(path: &str, reason: &'static str) -> PathError {
    PathError::Invalid {
        path: path.to_owned(),
        reason,
    }
}

/// Checks one path segment (a file or folder name).
fn check_segment(whole: &str, segment: &str) -> Result<(), PathError> {
    match segment {
        "" => Err(invalid(whole, "empty segment")),
        "." => Err(invalid(whole, "contains a `.` segment")),
        ".." => Err(PathError::ParentDir(whole.to_owned())),
        _ if segment.contains('\\') => Err(invalid(whole, "contains a backslash")),
        _ if segment.contains(':') => Err(invalid(whole, "contains `:`")),
        _ if segment.chars().any(char::is_control) => {
            Err(invalid(whole, "contains a control character"))
        }
        _ => Ok(()),
    }
}

/// `true` when `name` can be used as a single folder name under the workspace (no separator,
/// no `.`/`..`, no drive prefix, no control character).
#[must_use]
pub fn is_safe_folder_name(name: &str) -> bool {
    !name.contains('/') && check_segment(name, name).is_ok()
}

/// Validates a relative `/`-separated path (the syntax of `AssetPath`) and returns it as a
/// `PathBuf` made of plain segments only.
fn validate_relative(relative: &str) -> Result<PathBuf, PathError> {
    if relative.is_empty() {
        return Err(PathError::Empty);
    }
    let bytes = relative.as_bytes();
    let drive_prefix = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if relative.starts_with('/') || relative.starts_with('\\') || drive_prefix {
        return Err(PathError::Absolute(relative.to_owned()));
    }
    let mut path = PathBuf::new();
    for segment in relative.split('/') {
        check_segment(relative, segment)?;
        path.push(segment);
    }
    Ok(path)
}

/// Canonicalizes the longest existing prefix of `path` (following symbolic links) and appends
/// the not-yet-existing remainder, so that a file about to be created is checked too.
fn resolve_existing_prefix(path: &Path) -> Result<PathBuf, PathError> {
    let mut existing = path;
    let mut missing: Vec<OsString> = Vec::new();
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
                    return Err(PathError::Io(error));
                };
                missing.push(name.to_owned());
                existing = parent;
            }
            Err(error) => return Err(PathError::Io(error)),
        }
    }
    let mut resolved = match existing.canonicalize() {
        Ok(resolved) => resolved,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // The entry exists but its target does not: a dangling symbolic link.
            return Err(invalid(
                &existing.to_string_lossy(),
                "dangling symbolic link",
            ));
        }
        Err(error) => return Err(PathError::Io(error)),
    };
    resolved.extend(missing.into_iter().rev());
    Ok(resolved)
}

/// Resolves `relative` (read from a JSON document living in `base_dir`) to a real path, **inside
/// `root`** (the workspace folder, which must exist).
///
/// Rejected with [`PathError`]: empty or absolute paths, `.`/`..`/empty segments, backslashes,
/// `:` and control characters, and any path which, once symbolic links are followed, does not
/// stay under `root`. The target does not have to exist (so a file about to be written can be
/// checked), but every existing component is resolved. The returned path is canonical.
pub fn resolve_in_workspace(
    root: &Path,
    base_dir: &Path,
    relative: &str,
) -> Result<PathBuf, PathError> {
    let relative = validate_relative(relative)?;
    let root = root.canonicalize()?;
    let resolved = resolve_existing_prefix(&base_dir.join(relative))?;
    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err(PathError::OutsideWorkspace(resolved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------------------ slugs

    #[test]
    fn slug_folds_accents_and_apostrophes() {
        assert_eq!(slugify("Épisode à l'école"), "episode-a-l-ecole");
        assert_eq!(slugify("Le téléphone rose"), "le-telephone-rose");
        assert_eq!(slugify("Crème brûlée & garçon"), "creme-brulee-garcon");
        assert_eq!(slugify("Œuvre d'Æsop, Straße"), "oeuvre-d-aesop-strasse");
        assert_eq!(slugify("Łódź Ñandú"), "lodz-nandu");
    }

    #[test]
    fn slug_handles_decomposed_accents_and_typographic_quotes() {
        // `e` + combining acute, and a right single quotation mark.
        assert_eq!(
            slugify("E\u{0301}cole d\u{2019}e\u{0301}te\u{0301}"),
            "ecole-d-ete"
        );
    }

    #[test]
    fn slug_alphabet_and_dashes() {
        assert_eq!(slugify("  Mr   Lonely --- Comedy!!  "), "mr-lonely-comedy");
        assert_eq!(slugify("UPPER_lower 123"), "upper-lower-123");
        assert_eq!(slugify("--x--"), "x");
        for title in [
            "Épisode 1 : le début",
            "a/b\\c",
            "../../etc/passwd",
            "😀 smile 😀",
        ] {
            let slug = slugify(title);
            assert!(
                slug.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "{slug}"
            );
            assert!(!slug.starts_with('-') && !slug.ends_with('-') && !slug.contains("--"));
        }
        assert_eq!(slugify("../../etc/passwd"), "etc-passwd");
    }

    #[test]
    fn slug_is_truncated_to_forty_characters_without_trailing_dash() {
        let long = "a".repeat(100);
        assert_eq!(slugify(&long).len(), MAX_SLUG_LEN);
        // The 40th character is a separator: no trailing dash is left behind.
        let title = format!("{} suffix", "b".repeat(39));
        assert_eq!(slugify(&title), "b".repeat(39));
        let title = "word ".repeat(20);
        let slug = slugify(&title);
        assert!(slug.len() <= MAX_SLUG_LEN && !slug.ends_with('-'), "{slug}");
    }

    #[test]
    fn slug_of_nothing_usable_falls_back() {
        assert_eq!(slugify(""), FALLBACK_SLUG);
        assert_eq!(slugify("   "), FALLBACK_SLUG);
        assert_eq!(slugify("日本語"), FALLBACK_SLUG);
        assert_eq!(slugify("---"), FALLBACK_SLUG);
    }

    #[test]
    fn folder_name_is_slug_dash_id8() {
        assert_eq!(
            folder_name("Le téléphone rose", "0193b2c4"),
            "le-telephone-rose-0193b2c4"
        );
        assert_eq!(folder_name("", "0193b2c4"), "untitled-0193b2c4");
    }

    #[test]
    fn safe_folder_names() {
        assert!(is_safe_folder_name("mr-lonely-0193b2c4"));
        assert!(is_safe_folder_name("Name With Spaces"));
        for bad in ["", ".", "..", "a/b", "a\\b", "C:", "x\0y", "../x"] {
            assert!(!is_safe_folder_name(bad), "{bad:?}");
        }
    }

    // ------------------------------------------------------- path resolution

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        base: PathBuf,
        outside: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let canonical = tmp.path().canonicalize().unwrap();
        let root = canonical.join("workspace");
        let base = root.join("series").join("show-0193b2c4");
        let outside = canonical.join("outside");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "secret").unwrap();
        fs::create_dir_all(base.join("characters")).unwrap();
        fs::write(base.join("characters").join("ref-01.png"), b"png").unwrap();
        Fixture {
            _tmp: tmp,
            root,
            base,
            outside,
        }
    }

    #[test]
    fn resolves_existing_and_not_yet_existing_files() {
        let f = fixture();
        let existing = resolve_in_workspace(&f.root, &f.base, "characters/ref-01.png").unwrap();
        assert_eq!(existing, f.base.join("characters").join("ref-01.png"));
        let future = resolve_in_workspace(&f.root, &f.base, "characters/new/ref-02.png").unwrap();
        assert_eq!(
            future,
            f.base.join("characters").join("new").join("ref-02.png")
        );
    }

    #[test]
    fn rejects_absolute_paths() {
        let f = fixture();
        for bad in ["/etc/passwd", "\\windows\\system32", "C:\\x", "C:/x"] {
            assert!(
                matches!(
                    resolve_in_workspace(&f.root, &f.base, bad),
                    Err(PathError::Absolute(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_parent_segments_even_when_they_stay_inside() {
        let f = fixture();
        for bad in ["../x.png", "characters/../../x.png", "a/../b", ".."] {
            assert!(
                matches!(
                    resolve_in_workspace(&f.root, &f.base, bad),
                    Err(PathError::ParentDir(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_malformed_paths() {
        let f = fixture();
        assert!(matches!(
            resolve_in_workspace(&f.root, &f.base, ""),
            Err(PathError::Empty)
        ));
        for bad in ["a//b", "a/", "./a", "a/./b", "a\\b", "x/a:b", "a\nb"] {
            assert!(
                matches!(
                    resolve_in_workspace(&f.root, &f.base, bad),
                    Err(PathError::Invalid { .. })
                ),
                "{bad:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_leaving_the_workspace() {
        use std::os::unix::fs::symlink;
        let f = fixture();
        // A link to a file outside.
        symlink(f.outside.join("secret.txt"), f.base.join("leak.txt")).unwrap();
        // A link to a folder outside.
        symlink(&f.outside, f.base.join("linkdir")).unwrap();

        assert!(matches!(
            resolve_in_workspace(&f.root, &f.base, "leak.txt"),
            Err(PathError::OutsideWorkspace(_))
        ));
        assert!(matches!(
            resolve_in_workspace(&f.root, &f.base, "linkdir/secret.txt"),
            Err(PathError::OutsideWorkspace(_))
        ));
        // The file does not exist yet, but its folder is a link to the outside.
        assert!(matches!(
            resolve_in_workspace(&f.root, &f.base, "linkdir/new.png"),
            Err(PathError::OutsideWorkspace(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn accepts_symlinks_staying_inside_the_workspace() {
        use std::os::unix::fs::symlink;
        let f = fixture();
        symlink(
            f.base.join("characters").join("ref-01.png"),
            f.base.join("alias.png"),
        )
        .unwrap();
        let resolved = resolve_in_workspace(&f.root, &f.base, "alias.png").unwrap();
        assert_eq!(resolved, f.base.join("characters").join("ref-01.png"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_dangling_symlinks() {
        use std::os::unix::fs::symlink;
        let f = fixture();
        symlink(f.outside.join("does-not-exist"), f.base.join("dangling")).unwrap();
        assert!(matches!(
            resolve_in_workspace(&f.root, &f.base, "dangling"),
            Err(PathError::Invalid { .. })
        ));
    }

    #[test]
    fn a_base_dir_outside_the_workspace_is_rejected() {
        let f = fixture();
        assert!(matches!(
            resolve_in_workspace(&f.root, &f.outside, "secret.txt"),
            Err(PathError::OutsideWorkspace(_))
        ));
    }

    #[test]
    fn missing_root_is_an_io_error() {
        let f = fixture();
        let missing = f.root.join("nope");
        assert!(matches!(
            resolve_in_workspace(&missing, &f.base, "a.png"),
            Err(PathError::Io(_))
        ));
    }
}
