//! Tests of the cover image (T057, FR-034a): real ffmpeg on generated key images. The title is
//! compared with a render of the same key image without title, so the checks look at the text
//! pixels only, whatever the scrim or the picture is.

use std::path::{Path, PathBuf};
use std::process::Command;

use tc_domain::{
    AssetPath, CharacterId, Episode, Framing, JobId, Script, Shot, ShotId, Take, TakeKind,
    TakeOrigin, UsdMicros,
};
use tc_render::cover::{
    CoverJob, OUTPUT_HEIGHT, OUTPUT_WIDTH, cover_ass, cover_title, default_cover_shot,
    layout_title, render_cover,
};
use tc_render::probe::{FfmpegTools, locate, probe};
use tc_render::render::RenderError;
use tc_testkit::media::make_png;
use tc_testkit::require_ffmpeg;

const WIDTH: usize = OUTPUT_WIDTH as usize;
const HEIGHT: usize = OUTPUT_HEIGHT as usize;

/// The safe zone of research.md section R5: x 120-900, y 240-1260.
const SAFE_X: (usize, usize) = (120, 900);
const SAFE_Y: (usize, usize) = (240, 1260);

const SIXTY: &str = "Le lapin qui avait tellement peur des carottes de son voisin";

async fn tools() -> FfmpegTools {
    locate(None).await.expect("ffmpeg and ffprobe on PATH")
}

/// The bundled cartoon font, so that the tests draw with the font of the app.
fn fonts_dir() -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/resources/fonts");
    dir.is_dir().then_some(dir)
}

struct Workspace {
    tmp: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Self {
        Self {
            tmp: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn job(&self, keyframe: &Path, title: &str, output: &str) -> CoverJob {
        CoverJob {
            keyframe: keyframe.to_path_buf(),
            title: title.to_owned(),
            font_family: "Luckiest Guy".to_owned(),
            fonts_dir: fonts_dir(),
            output: self.path(output),
            work_dir: self.path("work"),
        }
    }

    fn png(&self, name: &str, w: u32, h: u32, rgb: [u8; 3]) -> PathBuf {
        make_png(self.tmp.path(), name, w, h, rgb)
    }
}

/// The RGB pixels of an image (`WIDTH * HEIGHT * 3` bytes).
fn pixels(image: &Path) -> Vec<u8> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(image)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout.len(), WIDTH * HEIGHT * 3);
    out.stdout
}

fn pixel(raw: &[u8], x: usize, y: usize) -> [u8; 3] {
    let at = (y * WIDTH + x) * 3;
    [raw[at], raw[at + 1], raw[at + 2]]
}

/// Bounding box `(x0, y0, x1, y1)` (inclusive) of the text pixels of a cover over a plain
/// keyframe, and how many there are. The scrim behind the title is the same in every column of
/// a row, so a pixel that differs from the first pixel of its row belongs to the text.
fn text_bounds(raw: &[u8]) -> Option<((usize, usize, usize, usize), usize)> {
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    let mut count = 0;
    for y in 0..HEIGHT {
        let reference = pixel(raw, 0, y);
        for x in 1..WIDTH {
            if pixel(raw, x, y) != reference {
                count += 1;
                bounds = Some(match bounds {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    bounds.map(|b| (b, count))
}

/// Renders the cover of `keyframe` with `title`; returns the raw pixels.
async fn render_pixels(ws: &Workspace, keyframe: &Path, title: &str, output: &str) -> Vec<u8> {
    let path = render_cover(&tools().await, ws.job(keyframe, title, output))
        .await
        .unwrap();
    pixels(&path)
}

// ---------------------------------------------------------------------------------------------
// The image
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_portrait_keyframe_gives_a_1080x1920_png() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [90, 140, 200]);
    let tools = tools().await;
    let path = render_cover(
        &tools,
        ws.job(&keyframe, "Le lapin", "exports/20261126/cover.png"),
    )
    .await
    .unwrap();
    assert_eq!(path, ws.path("exports/20261126/cover.png"));
    let info = probe(&tools, &path).await.unwrap();
    assert_eq!(info.video_codec.as_deref(), Some("png"));
    assert_eq!(info.meta.width, Some(1080));
    assert_eq!(info.meta.height, Some(1920));
    // An opaque picture, not a PNG with an alpha channel.
    let pix_fmt = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=pix_fmt",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&pix_fmt.stdout).trim(), "rgb24");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_landscape_keyframe_fills_the_frame_without_bars() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("wide.png", 1920, 1080, [200, 60, 60]);
    let tools = tools().await;
    let path = render_cover(&tools, ws.job(&keyframe, "Le lapin", "cover.png"))
        .await
        .unwrap();
    let info = probe(&tools, &path).await.unwrap();
    assert_eq!(
        (info.meta.width, info.meta.height),
        (Some(1080), Some(1920))
    );
    // Scaled up and cropped: the picture reaches every edge (below the title area the scrim
    // has faded out, so the colour is the keyframe's own).
    let raw = pixels(&path);
    for (x, y) in [
        (2, 1917),
        (540, 1917),
        (1077, 1917),
        (2, 1700),
        (1077, 1700),
    ] {
        let [r, g, b] = pixel(&raw, x, y);
        assert!(
            r.abs_diff(200) <= 3 && g.abs_diff(60) <= 3 && b.abs_diff(60) <= 3,
            "({x}, {y}) is {:?}",
            [r, g, b]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_square_keyframe_is_scaled_up_to_cover() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("square.png", 512, 512, [20, 160, 80]);
    let raw = render_pixels(&ws, &keyframe, "", "cover.png").await;
    let [r, g, b] = pixel(&raw, 3, 1915);
    assert!(r.abs_diff(20) <= 3 && g.abs_diff(160) <= 3 && b.abs_diff(80) <= 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_scrim_darkens_the_title_area_only() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [200, 200, 200]);
    let raw = render_pixels(&ws, &keyframe, "Le lapin", "cover.png").await;
    // x = 60 is left of the safe zone: no text there, only the scrim.
    let luma = |y| u32::from(pixel(&raw, 60, y)[1]);
    // Behind the title (y ~ 600) the picture is clearly darker, at both ends it is untouched.
    assert!(luma(600) < 150, "{}", luma(600));
    assert!(
        luma(600) > 60,
        "the scrim is subtle, not a black box: {}",
        luma(600)
    );
    assert_eq!(luma(2), 200);
    assert_eq!(luma(1915), 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_title_the_keyframe_is_left_as_it_is() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [200, 200, 200]);
    let raw = render_pixels(&ws, &keyframe, "", "cover.png").await;
    assert!(
        raw.iter().all(|c| c.abs_diff(200) <= 1),
        "no scrim, no text"
    );
}

// ---------------------------------------------------------------------------------------------
// The title
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn the_title_is_burnt_in_white_with_a_black_outline() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    let titled = render_pixels(&ws, &keyframe, "Le lapin", "titled.png").await;
    let (_, count) = text_bounds(&titled).expect("the title is drawn");
    assert!(count > 5_000, "only {count} text pixels");
    // The keyframe is mid-gray and the scrim only darkens it: pure white is the text, pure black
    // its outline.
    let white = titled
        .chunks(3)
        .filter(|p| p.iter().all(|c| *c >= 250))
        .count();
    let black = titled
        .chunks(3)
        .filter(|p| p.iter().all(|c| *c <= 5))
        .count();
    assert!(white > 2_000, "white fill: {white}");
    assert!(black > 1_000, "black outline: {black}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_title_stays_inside_the_safe_zone_in_the_upper_middle() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    for title in [
        SIXTY,
        "LE LAPIN QUI AVAIT TELLEMENT PEUR DES CAROTTES",
        "Supercalifragilisticexpialidocious-et-encore-plus-long-que-ça",
        "Un titre vraiment beaucoup trop long pour tenir sur trois lignes de dessin animé, même en petit",
    ] {
        let titled = render_pixels(&ws, &keyframe, title, "titled.png").await;
        let ((x0, y0, x1, y1), _) = text_bounds(&titled).expect("the title is drawn");
        assert!(
            x0 >= SAFE_X.0 && x1 <= SAFE_X.1 && y0 >= SAFE_Y.0 && y1 <= SAFE_Y.1,
            "{title:?} spans x {x0}-{x1}, y {y0}-{y1}"
        );
        assert!(
            y1 < HEIGHT / 2,
            "{title:?} reaches y {y1}: not in the upper half"
        );
    }
}

/// Glyphs far wider than the layout assumes: libass wraps the lines again inside the margins, so
/// the text gets taller (it is no longer in the upper half) but never leaves the safe zone.
#[tokio::test(flavor = "multi_thread")]
async fn very_wide_glyphs_are_wrapped_again_inside_the_safe_zone() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    let title = "WWWW MMMM WWWW MMMM WWWW MMMM";
    let titled = render_pixels(&ws, &keyframe, title, "titled.png").await;
    let ((x0, y0, x1, y1), _) = text_bounds(&titled).expect("the title is drawn");
    assert!(
        x0 >= SAFE_X.0 && x1 <= SAFE_X.1 && y0 >= SAFE_Y.0 && y1 <= SAFE_Y.1,
        "{title:?} spans x {x0}-{x1}, y {y0}-{y1}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_title_is_centred_in_the_safe_zone_box() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    let titled = render_pixels(&ws, &keyframe, "Salut", "titled.png").await;
    let ((x0, _, x1, _), _) = text_bounds(&titled).unwrap();
    let centre = (x0 + x1) / 2;
    assert!(centre.abs_diff(510) <= 12, "centre {centre}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ass_override_codes_in_a_title_are_text_not_commands() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    // Obeyed, this would move the text to the top right corner.
    let titled = render_pixels(
        &ws,
        &keyframe,
        r"{\an9\pos(1070,10)}Léa \N & l'été {x}",
        "t.png",
    )
    .await;
    let ((x0, y0, x1, y1), _) = text_bounds(&titled).unwrap();
    assert!(
        x0 >= SAFE_X.0 && x1 <= SAFE_X.1 && y0 >= SAFE_Y.0 && y1 <= SAFE_Y.1,
        "spans x {x0}-{x1}, y {y0}-{y1}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blank_title_draws_no_text() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    let empty = render_pixels(&ws, &keyframe, "", "a.png").await;
    let blank = render_pixels(&ws, &keyframe, " \t\n ", "b.png").await;
    assert!(empty == blank, "a blank title is the same as none");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_fonts_folder_a_system_font_is_used() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [128, 128, 128]);
    let mut job = ws.job(&keyframe, "Le lapin", "cover.png");
    job.fonts_dir = None;
    let path = render_cover(&tools().await, job).await.unwrap();
    assert!(text_bounds(&pixels(&path)).is_some(), "the title is drawn");
}

// ---------------------------------------------------------------------------------------------
// Failures and files
// ---------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_keyframe_is_an_error_and_nothing_is_written() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let missing = ws.path("takes/absent.png");
    let err = render_cover(
        &tools().await,
        ws.job(&missing, "Le lapin", "exports/cover.png"),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&err, RenderError::MissingInput { path } if path == &missing),
        "{err:?}"
    );
    assert!(!ws.path("exports/cover.png").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_render_keeps_the_previous_cover_and_leaves_no_partial_file() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [90, 140, 200]);
    let tools = tools().await;
    let output = render_cover(&tools, ws.job(&keyframe, "Premier", "cover.png"))
        .await
        .unwrap();
    let before = std::fs::read(&output).unwrap();

    let corrupt = ws.path("corrupt.png");
    std::fs::write(&corrupt, b"this is not an image").unwrap();
    let err = render_cover(&tools, ws.job(&corrupt, "Second", "cover.png"))
        .await
        .unwrap_err();
    assert!(matches!(err, RenderError::Ffmpeg { .. }), "{err:?}");
    assert_eq!(std::fs::read(&output).unwrap(), before);
    let names: Vec<String> = std::fs::read_dir(ws.path(""))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.iter().all(|n| !n.contains(".part")), "{names:?}");
    assert_work_dir_is_clean(&ws);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_existing_cover_is_replaced() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let red = ws.png("red.png", 1080, 1920, [255, 0, 0]);
    let blue = ws.png("blue.png", 1080, 1920, [0, 0, 255]);
    let tools = tools().await;
    render_cover(&tools, ws.job(&red, "", "cover.png"))
        .await
        .unwrap();
    let path = render_cover(&tools, ws.job(&blue, "", "cover.png"))
        .await
        .unwrap();
    assert_eq!(pixel(&pixels(&path), 540, 1900), [0, 0, 255]);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_work_file_is_left_behind() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [90, 140, 200]);
    render_cover(&tools().await, ws.job(&keyframe, "Le lapin", "cover.png"))
        .await
        .unwrap();
    assert!(ws.path("work").is_dir(), "the work folder is created");
    assert_work_dir_is_clean(&ws);
}

fn assert_work_dir_is_clean(ws: &Workspace) {
    let left: Vec<_> = std::fs::read_dir(ws.path("work"))
        .map(|entries| entries.map(|e| e.unwrap().file_name()).collect())
        .unwrap_or_default();
    assert!(left.is_empty(), "work files left: {left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_libass_a_titled_cover_is_refused_before_ffmpeg_runs() {
    require_ffmpeg!();
    let ws = Workspace::new();
    let keyframe = ws.png("key.png", 1080, 1920, [90, 140, 200]);
    let mut tools = tools().await;
    tools.has_libass = false;
    let err = render_cover(&tools, ws.job(&keyframe, "Le lapin", "cover.png"))
        .await
        .unwrap_err();
    assert!(matches!(err, RenderError::Probe(_)), "{err:?}");
    assert!(!ws.path("cover.png").exists());
    // A cover without title needs no libass.
    render_cover(&tools, ws.job(&keyframe, "", "cover.png"))
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------------------------
// The ASS file
// ---------------------------------------------------------------------------------------------

#[test]
fn the_ass_file_of_a_cover_title() {
    insta::assert_snapshot!(cover_ass(
        &layout_title("Le lapin qui avait peur"),
        "Luckiest Guy"
    ));
}

#[test]
fn the_ass_file_of_a_long_title() {
    insta::assert_snapshot!(cover_ass(&layout_title(SIXTY), "Luckiest Guy"));
}

// ---------------------------------------------------------------------------------------------
// Which shot, which title
// ---------------------------------------------------------------------------------------------

fn shot_with_keyframe() -> Shot {
    let mut shot = Shot::new("A kitchen", Framing::Medium);
    let take = Take::new(
        TakeKind::Keyframe,
        AssetPath::new(format!("takes/{}/keyframe-1.png", shot.id)).unwrap(),
        TakeOrigin::Generated {
            job_id: JobId::new(),
        },
    );
    shot.active.keyframe = Some(take.id);
    shot.takes.keyframe.push(take);
    shot
}

fn episode(shots: Vec<Shot>) -> Episode {
    let mut episode = Episode::new(
        "0193b2c4-0000-7000-8000-0000000000e1".parse().unwrap(),
        "Titre de l'épisode",
        "Idée",
        vec![CharacterId::new()],
        UsdMicros::ZERO,
    );
    episode.script = Some(Script { shots });
    episode
}

#[test]
fn the_default_cover_shot_is_the_first_one_with_an_active_keyframe() {
    let without = Shot::new("No image yet", Framing::Wide);
    let first = shot_with_keyframe();
    let second = shot_with_keyframe();
    let (first_id, second_id) = (first.id, second.id);
    let episode = episode(vec![without, first, second]);
    assert_eq!(default_cover_shot(&episode), Some(first_id));
    assert_ne!(default_cover_shot(&episode), Some(second_id));
}

#[test]
fn a_keyframe_that_is_not_active_does_not_count() {
    let mut inactive = shot_with_keyframe();
    inactive.active.keyframe = None;
    let active = shot_with_keyframe();
    let active_id = active.id;
    assert_eq!(
        default_cover_shot(&episode(vec![inactive, active])),
        Some(active_id)
    );
}

#[test]
fn the_chosen_shot_wins_when_it_is_in_the_script() {
    let first = shot_with_keyframe();
    let second = shot_with_keyframe();
    let second_id = second.id;
    let mut episode = episode(vec![first, second]);
    episode.edit.cover.shot_id = Some(second_id);
    assert_eq!(default_cover_shot(&episode), Some(second_id));
}

#[test]
fn a_chosen_shot_that_no_longer_exists_falls_back_to_the_default() {
    let first = shot_with_keyframe();
    let first_id = first.id;
    let mut episode = episode(vec![first]);
    episode.edit.cover.shot_id = Some(ShotId::new());
    assert_eq!(default_cover_shot(&episode), Some(first_id));
}

#[test]
fn there_is_no_cover_shot_without_script_or_keyframe() {
    let mut episode = episode(vec![Shot::new("x", Framing::Wide)]);
    assert_eq!(default_cover_shot(&episode), None);
    episode.script = None;
    assert_eq!(default_cover_shot(&episode), None);
}

#[test]
fn the_cover_title_is_the_chosen_text_or_the_episode_title() {
    let mut episode = episode(vec![]);
    assert_eq!(cover_title(&episode), "Titre de l'épisode");
    episode.edit.cover.title = Some("  Un autre titre ".to_owned());
    assert_eq!(cover_title(&episode), "Un autre titre");
    episode.edit.cover.title = Some("   ".to_owned());
    assert_eq!(cover_title(&episode), "Titre de l'épisode");
}
