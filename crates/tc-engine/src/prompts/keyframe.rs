//! The key image prompt and its reference images (FR-016), and the motion prompt of the video
//! step (FR-017).
//!
//! A key image is drawn from the shot's visual description in the style of the series, with the
//! reference images of the characters on screen and of the set so that they stay recognisable
//! from one shot to the next. Which references are sent, and in which order, matters because a
//! model accepts a limited number of them (`limits.maxRefImages`): the characters come first
//! (the first image of each of them before the second image of any), then the set, then the style.
//!
//! The builders are pure: they only compute paths with the caller's `resolve` function.
//! [`KeyframeRequest::to_image_request`] is the one place that reads the files (to hash them).

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;

use tc_catalog::ModelSpec;
use tc_domain::{
    AssetPath, Capability, Character, CharacterId, Episode, Framing, Series, SetId, SetLocation,
    Shot,
};
use tc_providers::{ImageRequest, LocalFile};

use super::{PromptError, PromptLang, truncate_chars};

/// Key images are vertical (research.md R4).
const ASPECT_RATIO: &str = "9:16";
/// References sent when the catalog states no limit.
const DEFAULT_MAX_REF_IMAGES: usize = 4;
/// A character or a set is described in the prompt by its first characters only: the reference
/// images carry the look.
const SHORT_DESCRIPTION_MAX: usize = 200;

/// Whose image a reference is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    /// A reference image of a character on screen.
    Character(CharacterId),
    /// A reference image of the set of the shot.
    Set(SetId),
    /// A style image of the series.
    Style,
}

/// One reference image: what it is, its path in the series folder, and where to read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefSource {
    /// Whose image it is.
    pub kind: RefKind,
    /// The path stored in `series.json` (relative to the series folder).
    pub asset: AssetPath,
    /// Where the file is, as given by the `resolve` function of the caller.
    pub path: PathBuf,
}

/// A key image request, before the reference files are read.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyframeRequest {
    /// The prompt, the aspect ratio (`9:16`) and no seed. Its `references` are **empty**: use
    /// [`to_image_request`](Self::to_image_request) to read the files.
    pub image: ImageRequest,
    /// The references, in the order they are sent, already truncated to the model's limit.
    pub references: Vec<RefSource>,
}

impl KeyframeRequest {
    /// The [`ImageRequest`] ready for the job queue: `image` with `references` filled from the
    /// files of [`references`](Self::references) (content hash and media type).
    ///
    /// Blocking I/O: call it from `spawn_blocking` in async code.
    ///
    /// # Errors
    /// A reference file cannot be read (the error names the file): a shorter list of references
    /// would silently change the picture, so nothing is skipped.
    pub fn to_image_request(&self) -> io::Result<ImageRequest> {
        let mut image = self.image.clone();
        image.references = self
            .references
            .iter()
            .map(|r| {
                LocalFile::from_path(&r.path)
                    .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", r.path.display())))
            })
            .collect::<io::Result<_>>()?;
        Ok(image)
    }
}

/// Builds the key image request of `shot` (see [`build_keyframe_request_with_override`]).
///
/// # Errors
/// See [`build_keyframe_request_with_override`].
pub fn build_keyframe_request(
    series: &Series,
    episode: &Episode,
    shot: &Shot,
    spec: &ModelSpec,
    resolve: impl Fn(&AssetPath) -> PathBuf,
) -> Result<KeyframeRequest, PromptError> {
    build_keyframe_request_with_override(series, episode, shot, spec, None, resolve)
}

/// Builds the key image request of `shot`, with `prompt_override` (the text the user edited, see
/// `Take.promptOverride`) in place of the shot's visual description when it is not blank.
///
/// The prompt is, in the language of the series: the style of the series, the scene, the
/// framing in plain words, the camera movement, the characters on screen with a short look, the
/// set, and a closing line asking for a vertical 9:16 image in the style of the references.
///
/// `spec` is the image model: its `limits.maxRefImages` (4 when absent) bounds the references,
/// which are ordered as described in the module documentation. `resolve` maps an asset path of
/// the series to a file path.
///
/// # Errors
/// [`PromptError::WrongCapability`] when `spec` is not an image model;
/// [`PromptError::UnknownCharacter`] when a character of the shot is not in the series or not in
/// the episode cast; [`PromptError::UnknownSet`] when the set of the shot is not in the series.
pub fn build_keyframe_request_with_override(
    series: &Series,
    episode: &Episode,
    shot: &Shot,
    spec: &ModelSpec,
    prompt_override: Option<&str>,
    resolve: impl Fn(&AssetPath) -> PathBuf,
) -> Result<KeyframeRequest, PromptError> {
    if spec.capability != Capability::Image {
        return Err(PromptError::WrongCapability {
            expected: Capability::Image,
            found: spec.capability,
        });
    }
    let characters = characters_on_screen(series, episode, shot)?;
    let set = set_of(series, shot)?;
    let limit = spec
        .limits
        .max_ref_images
        .map_or(DEFAULT_MAX_REF_IMAGES, |n| n as usize);

    let scene = prompt_override
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| shot.visual_description.trim());
    let prompt = keyframe_prompt(series, shot, scene, &characters, set);
    let references = reference_sources(series, &characters, set, limit, &resolve);
    Ok(KeyframeRequest {
        image: ImageRequest {
            prompt,
            references: Vec::new(),
            aspect_ratio: ASPECT_RATIO.to_owned(),
            seed: None,
        },
        references,
    })
}

/// The characters of the shot, in the shot's order, without duplicates.
fn characters_on_screen<'a>(
    series: &'a Series,
    episode: &Episode,
    shot: &Shot,
) -> Result<Vec<&'a Character>, PromptError> {
    let mut seen = HashSet::new();
    let mut characters = Vec::new();
    for (i, id) in shot.characters_present.iter().enumerate() {
        let character = series
            .character(*id)
            .filter(|_| episode.cast.contains(id))
            .ok_or_else(|| PromptError::UnknownCharacter {
                at: format!("shot {}: charactersPresent[{i}]", shot.id),
                id: id.to_string(),
            })?;
        if seen.insert(*id) {
            characters.push(character);
        }
    }
    Ok(characters)
}

fn set_of<'a>(series: &'a Series, shot: &Shot) -> Result<Option<&'a SetLocation>, PromptError> {
    shot.set_id
        .map(|id| {
            series.set(id).ok_or_else(|| PromptError::UnknownSet {
                at: format!("shot {}: setId", shot.id),
                id: id.to_string(),
            })
        })
        .transpose()
}

/// Character images round-robin (first images first), then the set, then the style, cut to
/// `limit`.
fn reference_sources(
    series: &Series,
    characters: &[&Character],
    set: Option<&SetLocation>,
    limit: usize,
    resolve: &impl Fn(&AssetPath) -> PathBuf,
) -> Vec<RefSource> {
    let source = |kind: RefKind, asset: &AssetPath| RefSource {
        kind,
        path: resolve(asset),
        asset: asset.clone(),
    };
    let rounds = characters
        .iter()
        .map(|c| c.reference_images.len())
        .max()
        .unwrap_or(0);
    let mut references = Vec::new();
    for round in 0..rounds {
        for character in characters {
            if let Some(asset) = character.reference_images.get(round) {
                references.push(source(RefKind::Character(character.id), asset));
            }
        }
    }
    if let Some(set) = set {
        references.extend(
            set.reference_images
                .iter()
                .map(|asset| source(RefKind::Set(set.id), asset)),
        );
    }
    references.extend(
        series
            .style
            .images
            .iter()
            .map(|asset| source(RefKind::Style, asset)),
    );
    references.truncate(limit);
    references
}

// -------------------------------------------------------------------------------------------------
// Wording
// -------------------------------------------------------------------------------------------------

/// The words of a prompt in one language.
struct Words {
    style: &'static str,
    scene: &'static str,
    framing: &'static str,
    camera: &'static str,
    characters: &'static str,
    set: &'static str,
    closing: &'static str,
}

const WORDS_FR: Words = Words {
    style: "Style :",
    scene: "Scène :",
    framing: "Cadrage :",
    camera: "Mouvement de caméra prévu :",
    characters: "Personnages présents :",
    set: "Décor :",
    closing: "Image verticale 9:16, même style graphique que les images de référence, sans texte, \
              sans bulle ni sous-titre dans l'image.",
};

const WORDS_EN: Words = Words {
    style: "Style:",
    scene: "Scene:",
    framing: "Framing:",
    camera: "Planned camera movement:",
    characters: "Characters present:",
    set: "Set:",
    closing: "Vertical 9:16 image, same graphic style as the reference images, with no text, \
              speech bubble or caption in the image.",
};

fn words(lang: PromptLang) -> &'static Words {
    match lang {
        PromptLang::Fr => &WORDS_FR,
        PromptLang::En => &WORDS_EN,
    }
}

/// The framing in plain words.
fn framing_words(lang: PromptLang, framing: Framing) -> &'static str {
    match (lang, framing) {
        (PromptLang::Fr, Framing::Wide) => "plan large",
        (PromptLang::Fr, Framing::Medium) => "plan moyen",
        (PromptLang::Fr, Framing::CloseUp) => "gros plan",
        (PromptLang::Fr, Framing::OverShoulder) => "plan par-dessus l'épaule",
        (PromptLang::Fr, Framing::Insert) => "plan d'insert sur un détail",
        (PromptLang::En, Framing::Wide) => "wide shot",
        (PromptLang::En, Framing::Medium) => "medium shot",
        (PromptLang::En, Framing::CloseUp) => "close-up",
        (PromptLang::En, Framing::OverShoulder) => "over-the-shoulder shot",
        (PromptLang::En, Framing::Insert) => "insert shot on a detail",
    }
}

fn keyframe_prompt(
    series: &Series,
    shot: &Shot,
    scene: &str,
    characters: &[&Character],
    set: Option<&SetLocation>,
) -> String {
    let lang = PromptLang::of(&series.language);
    let w = words(lang);
    let mut lines: Vec<String> = Vec::new();
    let style = series.style.prompt.trim();
    if !style.is_empty() {
        lines.push(format!("{} {style}", w.style));
    }
    lines.push(format!("{} {scene}", w.scene));
    lines.push(format!(
        "{} {}.",
        w.framing,
        framing_words(lang, shot.framing)
    ));
    if let Some(motion) = non_blank(shot.camera_motion.as_deref()) {
        lines.push(format!("{} {motion}.", w.camera));
    }
    if !characters.is_empty() {
        let list: Vec<String> = characters
            .iter()
            .map(|c| describe(&c.name, &c.description))
            .collect();
        lines.push(format!("{} {}.", w.characters, list.join(", ")));
    }
    if let Some(set) = set {
        let description = short(&set.description);
        lines.push(if description.is_empty() {
            format!("{} {}.", w.set, set.name)
        } else {
            format!("{} {} ({description}).", w.set, set.name)
        });
    }
    lines.push(w.closing.to_owned());
    lines.join("\n")
}

/// `Name (short look)`, or just the name when there is no description.
fn describe(name: &str, description: &str) -> String {
    let look = short(description);
    if look.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({look})")
    }
}

/// The first [`SHORT_DESCRIPTION_MAX`] characters of a description, on a word boundary (with a
/// `…` when cut), whitespace collapsed and trailing punctuation removed.
fn short(description: &str) -> String {
    let flat = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let (cut, was_cut) = truncate_chars(&flat, SHORT_DESCRIPTION_MAX);
    if !was_cut {
        return strip_end_punctuation(&flat).to_owned();
    }
    let at_word = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{}…", strip_end_punctuation(at_word))
}

fn strip_end_punctuation(text: &str) -> &str {
    text.trim_end_matches(['.', ',', ';', ':', ' '])
}

fn non_blank(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

// -------------------------------------------------------------------------------------------------
// Video
// -------------------------------------------------------------------------------------------------

/// The motion prompt of the image-to-video step: what happens in the shot, the camera movement,
/// and a reminder that the clip is smooth 2D cartoon animation without any text on screen.
///
/// The picture itself (characters, set, style) comes from the key image, so none of that is
/// repeated. The text follows the language of the series.
#[must_use]
pub fn build_video_prompt(series: &Series, shot: &Shot) -> String {
    let lang = PromptLang::of(&series.language);
    let mut sentences = vec![sentence(&shot.visual_description)];
    match lang {
        PromptLang::Fr => {
            if let Some(motion) = non_blank(shot.camera_motion.as_deref()) {
                sentences.push(format!(
                    "Mouvement de caméra : {}.",
                    strip_end_punctuation(motion)
                ));
            }
            sentences.push("Animation cartoon 2D fluide, pas de texte à l'écran.".to_owned());
        }
        PromptLang::En => {
            if let Some(motion) = non_blank(shot.camera_motion.as_deref()) {
                sentences.push(format!(
                    "Camera movement: {}.",
                    strip_end_punctuation(motion)
                ));
            }
            sentences.push("Smooth 2D cartoon animation, no on-screen text.".to_owned());
        }
    }
    sentences.join(" ")
}

/// `text` trimmed and ended by a full stop when it has no final punctuation.
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?', '…']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_descriptions_are_kept_whole_without_their_final_stop() {
        assert_eq!(short("Une dame en rouge."), "Une dame en rouge");
        assert_eq!(short("  Un   grand\nbarbu ;  "), "Un grand barbu");
        assert_eq!(short(""), "");
    }

    #[test]
    fn long_descriptions_are_cut_on_a_word_boundary() {
        let long = "mot ".repeat(100);
        let cut = short(&long);
        assert!(cut.ends_with("mot…"), "{cut}");
        assert!(cut.chars().count() <= SHORT_DESCRIPTION_MAX + 1);
        // No space to cut at: the characters are cut as they are.
        let solid = "x".repeat(300);
        assert_eq!(short(&solid).chars().count(), SHORT_DESCRIPTION_MAX + 1);
    }

    #[test]
    fn sentences_get_a_final_stop_only_when_they_lack_one() {
        assert_eq!(sentence("Il rit"), "Il rit.");
        assert_eq!(sentence(" Il rit ! "), "Il rit !");
        assert_eq!(sentence("Il rit…"), "Il rit…");
    }
}
