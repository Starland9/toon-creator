//! The cover image `cover.png` (FR-034a): 1080x1920, the active key image of the chosen shot
//! (by default the first shot that has one) with the title in big letters in the TikTok safe
//! zone. Nothing here calls a paid service: it is one ffmpeg run on a local file.
//!
//! # Look
//!
//! - the key image is scaled to cover the frame and cropped on its centre (`scale` increase +
//!   `crop`), whatever its shape;
//! - behind the title, a dark band feathered at both ends (a `drawbox` on a transparent layer,
//!   softened with `gblur`, then overlaid) keeps the text readable on any picture without
//!   hiding it; only LGPL-compatible filters are used (research.md §R5: `gblur`, never
//!   `boxblur`, and no `geq`);
//! - the title is drawn by libass from a small ASS file (the `ass` filter), in the cartoon font:
//!   white, bold, with a thick black outline, centred in the safe-zone box x 120-900 / y 240-1260
//!   and anchored at its upper-middle part (y 330). Like for the subtitles, ffmpeg runs in the
//!   work folder with relative names for the ASS file and the fonts (no path escaping).
//!
//! # Fitting the title
//!
//! [`layout_title`] chooses the biggest of a few font sizes for which the title wraps on at most
//! three lines, and balances the lines. It cannot measure glyphs (that would need the font), so
//! it assumes a conservative average glyph width; libass still wraps inside the margins, which
//! are inset by the outline and the shadow, so **no pixel can leave the safe zone** even with a
//! font wider than expected (at worst a fourth line appears). A title too long for three lines
//! at the smallest size is cut with an ellipsis.
//!
//! The PNG is rendered to `cover.part.png` and renamed, so `cover.png` is either the previous
//! cover or the new one, never a half-written file.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tc_domain::{Episode, ShotId, TakeKind};

use crate::ffmpeg::{SubtitleBurn, run_ffmpeg};
use crate::probe::FfmpegTools;
use crate::progress::CancelToken;
use crate::render::{RenderError, copy_fonts};
use crate::subtitles::{PLAY_RES_X, PLAY_RES_Y, escape_text, format_time, style_font};

/// Width of the cover.
pub const OUTPUT_WIDTH: u32 = PLAY_RES_X;
/// Height of the cover.
pub const OUTPUT_HEIGHT: u32 = PLAY_RES_Y;

/// The safe zone of research.md §R5 (x 120-900, y 240-1260): the title stays inside.
const SAFE_LEFT: u32 = 120;
const SAFE_RIGHT: u32 = 900;
const SAFE_WIDTH: u32 = SAFE_RIGHT - SAFE_LEFT;

/// Top of the title block (upper-middle of the frame, inside the safe zone).
const TITLE_TOP: u32 = 330;
/// The title wraps on at most this many lines.
const MAX_LINES: usize = 3;
/// Font sizes tried from the biggest, in ASS units of the 1080x1920 canvas.
const FONT_SIZES: [u32; 9] = [132, 116, 102, 90, 80, 70, 62, 54, 48];
/// Assumed average width of a glyph, as a percentage of the font size. Measured on the bundled
/// cartoon font (about 40) and on a wide system font such as DejaVu Sans Bold (about 47).
const GLYPH_WIDTH_PERCENT: u32 = 46;
/// How long the title "is shown" in the ASS file: only the first frame is rendered.
const SHOWN_S: f64 = 10.0;

/// The band behind the title: from `SCRIM_TOP`, `SCRIM_HEIGHT` tall, `SCRIM_ALPHA` black,
/// feathered by a Gaussian blur of `SCRIM_SIGMA` pixels.
const SCRIM_TOP: u32 = 260;
const SCRIM_HEIGHT: u32 = 680;
const SCRIM_ALPHA: &str = "0.55";
const SCRIM_SIGMA: u32 = 60;

/// Everything a cover render needs.
#[derive(Debug, Clone)]
pub struct CoverJob {
    /// The key image (PNG, JPEG or WebP, any size).
    pub keyframe: PathBuf,
    /// The title; blank = no title (and no scrim).
    pub title: String,
    /// Font family of the title.
    pub font_family: String,
    /// Folder with the font files (`.ttf`/`.otf`), `None` to use the system fonts.
    pub fonts_dir: Option<PathBuf>,
    /// The PNG to write (`exports/<timestamp>/cover.png`); its folder is created if missing, an
    /// existing file is replaced atomically.
    pub output: PathBuf,
    /// Folder for the work files of the run (the episode's `render/` folder); created if
    /// missing, left empty afterwards.
    pub work_dir: PathBuf,
}

// ---------------------------------------------------------------------------------------------
// Which shot, which title
// ---------------------------------------------------------------------------------------------

/// The shot whose key image is the cover: the one the creator chose
/// (`edit.cover.shotId`) when it is still in the script, otherwise the first shot with an active
/// key image. A chosen shot without key image is kept: the export then reports it instead of
/// silently using another picture.
#[must_use]
pub fn default_cover_shot(episode: &Episode) -> Option<ShotId> {
    let shots = &episode.script.as_ref()?.shots;
    if let Some(chosen) = episode.edit.cover.shot_id
        && shots.iter().any(|shot| shot.id == chosen)
    {
        return Some(chosen);
    }
    shots
        .iter()
        .find(|shot| shot.active_take(TakeKind::Keyframe).is_some())
        .map(|shot| shot.id)
}

/// The cover title: the text the creator typed (`edit.cover.title`) unless it is blank,
/// otherwise the episode title.
#[must_use]
pub fn cover_title(episode: &Episode) -> &str {
    episode
        .edit
        .cover
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| episode.title.trim())
}

// ---------------------------------------------------------------------------------------------
// Fitting the title in the safe zone
// ---------------------------------------------------------------------------------------------

/// The title cut into lines, and the font size they were fitted for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleLayout {
    /// Font size, in ASS units.
    pub font_size: u32,
    /// The lines, at most three; empty for a blank title.
    pub lines: Vec<String>,
}

/// Thickness of the black outline.
fn outline_px(size: u32) -> u32 {
    (size / 10).max(4)
}

/// Offset of the shadow (down and right).
fn shadow_px(size: u32) -> u32 {
    (size / 20).max(2)
}

/// Left margin of the text area: the outline of a full line stays inside the safe zone.
fn margin_left(size: u32) -> u32 {
    SAFE_LEFT + outline_px(size)
}

/// Right margin of the text area: outline and shadow of a full line stay inside the safe zone.
fn margin_right(size: u32) -> u32 {
    (OUTPUT_WIDTH - SAFE_RIGHT) + outline_px(size) + shadow_px(size)
}

/// How many characters of average width fit on a line at `size`.
fn capacity(size: u32) -> usize {
    let width = SAFE_WIDTH.saturating_sub(2 * outline_px(size) + shadow_px(size));
    let glyph = (size * GLYPH_WIDTH_PERCENT).max(1);
    usize::try_from((width * 100 / glyph).max(1)).unwrap_or(1)
}

/// Greedy word wrap on `capacity` characters per line; a word longer than a line is cut into
/// pieces of at most `capacity` characters.
fn wrap(words: &[&str], capacity: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_len = 0;
    for word in words {
        let chars: Vec<char> = word.chars().collect();
        for piece in chars.chunks(capacity.max(1)) {
            let piece_len = piece.len();
            if current_len > 0 && current_len + 1 + piece_len > capacity {
                lines.push(std::mem::take(&mut current));
                current_len = 0;
            }
            if current_len > 0 {
                current.push(' ');
                current_len += 1;
            }
            current.extend(piece);
            current_len += piece_len;
        }
    }
    if current_len > 0 {
        lines.push(current);
    }
    lines
}

/// [`wrap`], then the narrowest width that still gives the same number of lines: the lines come
/// out about equally long instead of leaving a stub on the last one.
fn balanced(words: &[&str], capacity: usize) -> Vec<String> {
    let greedy = wrap(words, capacity);
    let count = greedy.len();
    if count < 2 {
        return greedy;
    }
    let total: usize = words.iter().map(|w| w.chars().count()).sum::<usize>() + words.len() - 1;
    for width in total.div_ceil(count).max(1)..capacity {
        let lines = wrap(words, width);
        if lines.len() == count {
            return lines;
        }
    }
    greedy
}

/// Cuts `title` into at most three lines and picks the biggest font size at which they fit the
/// safe-zone box (see the module documentation). Whitespace is collapsed; a blank title gives no
/// line.
#[must_use]
pub fn layout_title(title: &str) -> TitleLayout {
    let words: Vec<&str> = title.split_whitespace().collect();
    if words.is_empty() {
        return TitleLayout {
            font_size: FONT_SIZES[0],
            lines: Vec::new(),
        };
    }
    for size in FONT_SIZES {
        if wrap(&words, capacity(size)).len() <= MAX_LINES {
            return TitleLayout {
                font_size: size,
                lines: balanced(&words, capacity(size)),
            };
        }
    }

    // Too long even at the smallest size: keep three lines and end the last with an ellipsis.
    let size = FONT_SIZES[FONT_SIZES.len() - 1];
    let width = capacity(size);
    let mut lines = wrap(&words, width);
    lines.truncate(MAX_LINES);
    if let Some(last) = lines.last_mut() {
        let kept: String = last.chars().take(width.saturating_sub(1)).collect();
        *last = format!("{}…", kept.trim_end());
    }
    TitleLayout {
        font_size: size,
        lines,
    }
}

// ---------------------------------------------------------------------------------------------
// The ASS file and the ffmpeg arguments
// ---------------------------------------------------------------------------------------------

/// The ASS file that draws the title: one `Dialogue` with the lines joined by `\N`, in a
/// `Cover` style (white, bold, black outline, top centre) whose margins are the safe-zone box
/// inset by the outline and shadow. A layout without line gives a file without `Dialogue`.
#[must_use]
pub fn cover_ass(layout: &TitleLayout, font_family: &str) -> String {
    let size = layout.font_size;
    let mut ass = format!(
        "[Script Info]\n\
         ; Generated by Toon Creator\n\
         ScriptType: v4.00+\n\
         PlayResX: {PLAY_RES_X}\n\
         PlayResY: {PLAY_RES_Y}\n\
         ScaledBorderAndShadow: yes\n\
         WrapStyle: 0\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Cover,{font},{size},&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,{outline},{shadow},8,{ml},{mr},{mv},1\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        font = style_font(font_family),
        outline = outline_px(size),
        shadow = shadow_px(size),
        ml = margin_left(size),
        mr = margin_right(size),
        mv = TITLE_TOP,
    );
    if !layout.lines.is_empty() {
        let text = layout
            .lines
            .iter()
            .map(|line| escape_text(line))
            .collect::<Vec<_>>()
            .join("\\N");
        ass.push_str(&format!(
            "Dialogue: 0,{},{},Cover,,0,0,0,,{text}\n",
            format_time(0.0),
            format_time(SHOWN_S),
        ));
    }
    ass
}

/// `scale`+`crop` filling the whole cover (the excess is cut off, centred).
fn fill_frame() -> String {
    format!(
        "scale={OUTPUT_WIDTH}:{OUTPUT_HEIGHT}:force_original_aspect_ratio=increase:flags=lanczos,\
         crop={OUTPUT_WIDTH}:{OUTPUT_HEIGHT},setsar=1"
    )
}

/// The filtergraph, ending at `[v]` (an opaque `rgb24` picture). Without `burn` it only fills
/// the frame; with it, the scrim goes under the title and libass draws the title.
fn cover_filtergraph(burn: Option<&SubtitleBurn>) -> String {
    let Some(burn) = burn else {
        return format!("[0:v]{},format=rgb24[v]", fill_frame());
    };
    let fonts = burn
        .fonts_dir
        .as_ref()
        .map_or_else(String::new, |dir| format!(":fontsdir={dir}"));
    format!(
        "[0:v]{fill},format=rgba[bg];\
         color=c=black@0:s={OUTPUT_WIDTH}x{OUTPUT_HEIGHT}:r=1:d=1,format=rgba,\
         drawbox=x=0:y={SCRIM_TOP}:w={OUTPUT_WIDTH}:h={SCRIM_HEIGHT}:color=black@{SCRIM_ALPHA}:t=fill:replace=1,\
         gblur=sigma={SCRIM_SIGMA}[scrim];\
         [bg][scrim]overlay=shortest=1:format=auto[shaded];\
         [shaded]ass={ass}{fonts},format=rgb24[v]",
        fill = fill_frame(),
        ass = burn.ass,
    )
}

/// Arguments writing the cover: one PNG frame from `keyframe` to `output` (both absolute; the
/// ASS file and the fonts named in `burn` are relative to the folder ffmpeg runs in).
fn cover_args(keyframe: &Path, output: &Path, burn: Option<&SubtitleBurn>) -> Vec<String> {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    [
        "-hide_banner",
        "-nostdin",
        "-y",
        "-loglevel",
        "warning",
        "-nostats",
        "-i",
        &text(keyframe),
        "-filter_complex",
        &cover_filtergraph(burn),
        "-map",
        "[v]",
        "-frames:v",
        "1",
        "-c:v",
        "png",
        "-f",
        "image2",
        "-update",
        "1",
        &text(output),
    ]
    .map(str::to_owned)
    .to_vec()
}

// ---------------------------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------------------------

/// The work files of one run: unique names in the work folder (`run<pid>-<n>.cover.*`, the
/// pattern the renderer's stale-file cleanup knows), all removed on drop however the run ends.
struct WorkFiles {
    dir: PathBuf,
    tag: String,
    paths: Vec<PathBuf>,
}

impl WorkFiles {
    fn new(dir: &Path) -> Self {
        static RUNS: AtomicU64 = AtomicU64::new(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        Self {
            dir: dir.to_path_buf(),
            tag: format!("run{}-{run}", std::process::id()),
            paths: Vec::new(),
        }
    }

    /// A work file, as a name relative to the work folder.
    fn name(&mut self, suffix: &str) -> String {
        let name = format!("{}.{suffix}", self.tag);
        self.paths.push(self.dir.join(&name));
        name
    }

    /// Also removes `path` (outside the work folder) on drop.
    fn track(&mut self, path: PathBuf) {
        self.paths.push(path);
    }

    /// `path` was moved into place: leave it alone.
    fn forget(&mut self, path: &Path) {
        self.paths.retain(|p| p != path);
    }
}

impl Drop for WorkFiles {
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

fn io_error(context: String, source: io::Error) -> RenderError {
    RenderError::Io { context, source }
}

fn absolute(path: &Path) -> Result<PathBuf, RenderError> {
    std::path::absolute(path)
        .map_err(|source| io_error(format!("cannot resolve {}", path.display()), source))
}

/// Writes the ASS file and a private copy of the fonts into the work folder.
async fn prepare_title(
    job: &CoverJob,
    work_dir: &Path,
    layout: &TitleLayout,
    files: &mut WorkFiles,
) -> Result<SubtitleBurn, RenderError> {
    let ass = files.name("cover.ass");
    tokio::fs::write(work_dir.join(&ass), cover_ass(layout, &job.font_family))
        .await
        .map_err(|source| io_error(format!("cannot write {ass}"), source))?;

    let mut fonts_dir = None;
    if let Some(source) = &job.fonts_dir {
        let copy = files.name("cover-fonts");
        match copy_fonts(&absolute(source)?, &work_dir.join(&copy)).await {
            Ok(()) => fonts_dir = Some(copy),
            // The title is still drawn, in a system font.
            Err(e) => tracing::warn!(
                fonts = %source.display(),
                "cannot use the fonts folder, falling back to system fonts: {e}"
            ),
        }
    }
    Ok(SubtitleBurn { ass, fonts_dir })
}

/// Renders the cover to `job.output` (a `.png` path) and returns its absolute path.
///
/// # Errors
///
/// [`RenderError::MissingInput`] when the key image does not exist, [`RenderError::Probe`] when a
/// title must be drawn but this ffmpeg has no libass, [`RenderError::Ffmpeg`] /
/// [`RenderError::Spawn`] when ffmpeg fails (an unreadable key image, for instance) and
/// [`RenderError::Io`] for the files. The previous cover, if any, is left untouched on error.
pub async fn render_cover(tools: &FfmpegTools, job: CoverJob) -> Result<PathBuf, RenderError> {
    if !job.keyframe.is_file() {
        return Err(RenderError::MissingInput { path: job.keyframe });
    }
    let layout = layout_title(&job.title);
    let titled = !layout.lines.is_empty();
    if titled {
        tools.require_libass()?;
    }

    // ffmpeg runs in the work folder: everything it is given outside the filtergraph is absolute.
    let keyframe = absolute(&job.keyframe)?;
    let output = absolute(&job.output)?;
    let work_dir = absolute(&job.work_dir)?;
    for dir in [Some(work_dir.as_path()), output.parent()]
        .into_iter()
        .flatten()
    {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|source| io_error(format!("cannot create {}", dir.display()), source))?;
    }

    let mut files = WorkFiles::new(&work_dir);
    let burn = if titled {
        Some(prepare_title(&job, &work_dir, &layout, &mut files).await?)
    } else {
        None
    };
    let part = output.with_extension("part.png");
    files.track(part.clone());
    let args = cover_args(&keyframe, &part, burn.as_ref());
    run_ffmpeg(tools, &work_dir, &args, "cover", &CancelToken::new(), None).await?;

    tokio::fs::rename(&part, &output)
        .await
        .map_err(|source| io_error(format!("cannot write {}", output.display()), source))?;
    files.forget(&part);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(words: &[&str], capacity: usize) -> Vec<String> {
        wrap(words, capacity)
    }

    #[test]
    fn a_greedy_wrap_fills_each_line() {
        assert_eq!(lines(&["aa", "bb", "cc"], 5), ["aa bb", "cc"]);
        assert_eq!(lines(&["aa", "bb", "cc"], 8), ["aa bb cc"]);
        assert_eq!(lines(&["aa", "bb", "cc"], 2), ["aa", "bb", "cc"]);
        assert!(lines(&[], 10).is_empty());
    }

    #[test]
    fn a_word_longer_than_a_line_is_cut_into_line_sized_pieces() {
        assert_eq!(lines(&["abcdefghij"], 4), ["abcd", "efgh", "ij"]);
        assert_eq!(
            lines(&["ab", "abcdefg", "cd"], 4),
            ["ab", "abcd", "efg", "cd"]
        );
    }

    #[test]
    fn lines_are_measured_in_characters_not_bytes() {
        assert_eq!(lines(&["éééé", "éé"], 7), ["éééé éé"]);
        assert_eq!(lines(&["🥕🥕🥕🥕🥕"], 3), ["🥕🥕🥕", "🥕🥕"]);
    }

    #[test]
    fn balancing_evens_out_the_lines_without_adding_one() {
        let words = ["aa", "bb", "cc", "dd", "ee", "ff"];
        assert_eq!(lines(&words, 11), ["aa bb cc dd", "ee ff"]);
        assert_eq!(balanced(&words, 11), ["aa bb cc", "dd ee ff"]);
        // Already balanced, or a single line: unchanged.
        assert_eq!(balanced(&["aa", "bb"], 11), ["aa bb"]);
        assert!(balanced(&[], 11).is_empty());
    }

    #[test]
    fn a_short_title_is_one_line_at_the_biggest_size() {
        let layout = layout_title("Le lapin");
        assert_eq!(layout.font_size, FONT_SIZES[0]);
        assert_eq!(layout.lines, ["Le lapin"]);
    }

    #[test]
    fn whitespace_is_collapsed_and_a_blank_title_has_no_line() {
        assert_eq!(layout_title("  Le \n lapin\t ").lines, ["Le lapin"]);
        assert!(layout_title(" \t\n ").lines.is_empty());
        assert!(layout_title("").lines.is_empty());
    }

    #[test]
    fn a_long_title_wraps_on_at_most_three_lines_that_fit_the_box() {
        let title = "Le lapin qui avait tellement peur des carottes de son voisin";
        assert_eq!(title.chars().count(), 60);
        let layout = layout_title(title);
        assert!(
            layout.lines.len() <= 3 && layout.lines.len() >= 2,
            "{layout:?}"
        );
        assert!(
            layout.font_size < FONT_SIZES[0],
            "a long title is set smaller"
        );
        for line in &layout.lines {
            assert!(
                line.chars().count() <= capacity(layout.font_size),
                "{line:?}"
            );
        }
        // Every word is still there, in order.
        assert_eq!(layout.lines.join(" "), title);
    }

    #[test]
    fn the_biggest_size_that_fits_three_lines_is_chosen() {
        let title = "Le lapin qui avait tellement peur des carottes de son voisin";
        let layout = layout_title(title);
        let words: Vec<&str> = title.split_whitespace().collect();
        let size_index = FONT_SIZES
            .iter()
            .position(|s| *s == layout.font_size)
            .unwrap();
        if size_index > 0 {
            let bigger = FONT_SIZES[size_index - 1];
            assert!(
                wrap(&words, capacity(bigger)).len() > 3,
                "{bigger} would have fitted"
            );
        }
    }

    #[test]
    fn sizes_never_grow_with_the_title() {
        let mut previous = u32::MAX;
        for length in [1, 5, 10, 15, 20, 30, 40, 50, 60] {
            let title = vec!["abcd"; length].join(" ");
            let title: String = title.chars().take(length).collect();
            let size = layout_title(&title).font_size;
            assert!(size <= previous, "{length} chars: {size} > {previous}");
            previous = size;
        }
    }

    #[test]
    fn a_title_that_cannot_fit_is_cut_with_an_ellipsis_on_the_third_line() {
        let title = "mot ".repeat(60);
        let layout = layout_title(&title);
        assert_eq!(layout.font_size, *FONT_SIZES.last().unwrap());
        assert_eq!(layout.lines.len(), 3);
        let last = layout.lines.last().unwrap();
        assert!(last.ends_with('…'), "{last:?}");
        for line in &layout.lines {
            assert!(
                line.chars().count() <= capacity(layout.font_size),
                "{line:?}"
            );
        }
    }

    #[test]
    fn an_unbreakable_word_is_cut_rather_than_overflowing() {
        let layout = layout_title("Supercalifragilisticexpialidocious-et-encore-plus-long-que-ça");
        assert!(layout.lines.len() <= 3, "{layout:?}");
        for line in &layout.lines {
            assert!(
                line.chars().count() <= capacity(layout.font_size),
                "{line:?}"
            );
        }
    }

    #[test]
    fn text_outline_and_shadow_stay_inside_the_safe_zone_at_every_size() {
        for size in FONT_SIZES {
            assert!(capacity(size) >= 1);
            assert!(margin_left(size) >= SAFE_LEFT + outline_px(size), "{size}");
            let right_edge = OUTPUT_WIDTH - margin_right(size);
            assert!(
                right_edge + outline_px(size) + shadow_px(size) <= SAFE_RIGHT,
                "{size}: text area ends at {right_edge}"
            );
        }
    }

    #[test]
    fn the_ass_style_is_big_bold_white_with_a_thick_black_outline() {
        let layout = TitleLayout {
            font_size: 100,
            lines: vec!["Le lapin".to_owned(), "qui {rit}".to_owned()],
        };
        let ass = cover_ass(&layout, "Luckiest Guy");
        assert!(ass.contains("PlayResX: 1080\nPlayResY: 1920\n"));
        let style = ass
            .lines()
            .find(|l| l.starts_with("Style: Cover,"))
            .unwrap();
        let fields: Vec<&str> = style["Style: ".len()..].split(',').collect();
        assert_eq!(fields[1], "Luckiest Guy");
        assert_eq!(fields[2], "100");
        assert_eq!(fields[3], "&H00FFFFFF", "white fill");
        assert_eq!(fields[5], "&H00000000", "black outline");
        assert_eq!(fields[7], "-1", "bold");
        assert_eq!(fields[16], "10", "outline: a tenth of the size");
        assert_eq!(fields[18], "8", "top centre");
        let dialogue = ass.lines().find(|l| l.starts_with("Dialogue:")).unwrap();
        assert!(
            dialogue.ends_with(",,Le lapin\\Nqui \\{rit\\}"),
            "{dialogue}"
        );
    }

    #[test]
    fn a_layout_without_line_has_no_dialogue() {
        let ass = cover_ass(&layout_title(""), "Luckiest Guy");
        assert!(!ass.contains("Dialogue:"));
    }

    fn burn() -> SubtitleBurn {
        SubtitleBurn {
            ass: "run1-0.cover.ass".to_owned(),
            fonts_dir: Some("run1-0.cover-fonts".to_owned()),
        }
    }

    #[test]
    fn only_lgpl_filters_are_used() {
        let graph = cover_filtergraph(Some(&burn()));
        for gpl_only in [
            "eq=",
            "boxblur",
            "hqdn3d",
            "cropdetect",
            "delogo",
            "colormatrix",
            "mpdecimate",
            "geq",
        ] {
            assert!(!graph.contains(gpl_only), "{gpl_only} in {graph}");
        }
        assert!(graph.contains("gblur="), "{graph}");
        assert!(graph.contains("drawbox="), "{graph}");
        assert!(
            graph.contains("scale=1080:1920:force_original_aspect_ratio=increase"),
            "{graph}"
        );
        assert!(graph.contains("crop=1080:1920"), "{graph}");
    }

    #[test]
    fn the_title_is_burnt_with_relative_names_after_the_scrim() {
        let graph = cover_filtergraph(Some(&burn()));
        assert!(
            graph.contains("ass=run1-0.cover.ass:fontsdir=run1-0.cover-fonts"),
            "{graph}"
        );
        assert!(
            graph.find("overlay").unwrap() < graph.find("ass=").unwrap(),
            "{graph}"
        );
        assert!(graph.ends_with("[v]"), "{graph}");
        let no_fonts = cover_filtergraph(Some(&SubtitleBurn {
            fonts_dir: None,
            ..burn()
        }));
        assert!(
            no_fonts.contains("ass=run1-0.cover.ass[")
                || no_fonts.contains("ass=run1-0.cover.ass,"),
            "{no_fonts}"
        );
        assert!(!no_fonts.contains("fontsdir"));
    }

    #[test]
    fn without_a_title_there_is_neither_scrim_nor_subtitles() {
        let graph = cover_filtergraph(None);
        assert!(
            !graph.contains("ass=") && !graph.contains("gblur") && !graph.contains("drawbox"),
            "{graph}"
        );
        assert!(
            graph.contains("scale=") && graph.ends_with("[v]"),
            "{graph}"
        );
    }

    #[test]
    fn the_arguments_write_one_png_frame() {
        let args = cover_args(
            Path::new("/k/key.png"),
            Path::new("/o/cover.part.png"),
            Some(&burn()),
        );
        let at = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .unwrap_or_else(|| panic!("{flag} in {args:?}"))
        };
        assert_eq!(args[at("-i") + 1], "/k/key.png");
        assert_eq!(args[at("-frames:v") + 1], "1");
        assert_eq!(args[at("-update") + 1], "1");
        assert_eq!(args[at("-map") + 1], "[v]");
        assert_eq!(args.last().unwrap(), "/o/cover.part.png");
        assert!(args.contains(&"-y".to_owned()) && args.contains(&"-nostdin".to_owned()));
    }
}
