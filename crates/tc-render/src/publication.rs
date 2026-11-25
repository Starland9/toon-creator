//! `publication.txt`: what the creator pastes into TikTok when publishing (FR-034).
//!
//! The file has three blocks separated by a blank line: the caption, the hashtags on one line,
//! and a reminder to turn on TikTok's « AI-generated content » label, in French when the series
//! language is French and in English otherwise. UTF-8, `\n` line breaks, one trailing newline.
//! The reminder is a constant of the export: it is written whatever `aiLabelReminder` says.

use std::io;
use std::path::{Path, PathBuf};

use tc_domain::{LanguageTag, Publication};

use crate::render::RenderError;

/// Name of the file in the export folder.
pub const FILE_NAME: &str = "publication.txt";

const REMINDER_FR: &str =
    "Pense à activer l'étiquette « Contenu généré par IA » dans TikTok avant de publier.";
const REMINDER_EN: &str =
    "Remember to turn on TikTok's 'AI-generated content' label before posting.";

/// The reminder in the series language (`fr*` gets French, every other language English).
fn reminder(language: &LanguageTag) -> &'static str {
    if language.primary_language().eq_ignore_ascii_case("fr") {
        REMINDER_FR
    } else {
        REMINDER_EN
    }
}

/// The caption with Unix line breaks, no trailing spaces and no blank line around it.
fn clean_caption(caption: &str) -> String {
    let lines: Vec<&str> = caption.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// The text of `publication.txt`.
///
/// An empty caption is replaced by `episode_title`; without hashtags the hashtag block is left
/// out (no empty paragraph).
#[must_use]
pub fn publication_text(
    publication: &Publication,
    language: &LanguageTag,
    episode_title: &str,
) -> String {
    let mut caption = clean_caption(&publication.caption);
    if caption.is_empty() {
        caption = episode_title.trim().to_owned();
    }
    let hashtags = publication
        .hashtags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let mut blocks = Vec::with_capacity(3);
    if !caption.is_empty() {
        blocks.push(caption);
    }
    if !hashtags.is_empty() {
        blocks.push(hashtags);
    }
    blocks.push(reminder(language).to_owned());
    let mut text = blocks.join("\n\n");
    text.push('\n');
    text
}

/// Writes [`publication_text`] to `dir/publication.txt` (the folder is created if needed) and
/// returns its path. The file is written under a temporary name and renamed, so a previous
/// version is replaced whole or not at all.
///
/// # Errors
///
/// [`RenderError::Io`] when the folder or the file cannot be written.
pub fn write_publication(
    dir: &Path,
    publication: &Publication,
    language: &LanguageTag,
    episode_title: &str,
) -> Result<PathBuf, RenderError> {
    let text = publication_text(publication, language, episode_title);
    let path = dir.join(FILE_NAME);
    let part = dir.join(format!("{FILE_NAME}.part"));
    let io_error = |context: String, source: io::Error| RenderError::Io { context, source };

    std::fs::create_dir_all(dir)
        .map_err(|e| io_error(format!("cannot create {}", dir.display()), e))?;
    let written = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &path));
    if let Err(source) = written {
        let _ = std::fs::remove_file(&part);
        return Err(io_error(format!("cannot write {}", path.display()), source));
    }
    Ok(path)
}
