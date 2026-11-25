//! T046: the key image prompt and the choice of reference images are snapshot-tested; the order
//! of the references (characters round-robin, then set, then style) and their truncation to the
//! model's `maxRefImages` are tested on a synthetic series.

mod prompt_support;

use std::path::PathBuf;

use prompt_support::{asset, bleu_id, image_spec, mr_lonely, mr_lonely_id, salon_id, text_spec};
use tc_domain::{
    AssetPath, Capability, Character, CharacterId, Episode, Framing, LanguageTag, Series, SetId,
    SetLocation, Shot, UsdMicros,
};
use tc_engine::prompts::{
    PromptError, RefKind, build_keyframe_request, build_keyframe_request_with_override,
    build_video_prompt,
};

fn resolve(path: &AssetPath) -> PathBuf {
    PathBuf::from("/ws/series").join(path.as_path())
}

/// A readable rendering of the references, for snapshots.
fn render_refs(refs: &[tc_engine::prompts::RefSource]) -> String {
    refs.iter()
        .map(|r| format!("{:?} {} -> {}", r.kind, r.asset, r.path.display()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn assets(refs: &[tc_engine::prompts::RefSource]) -> Vec<&str> {
    refs.iter().map(|r| r.asset.as_str()).collect()
}

fn mr_lonely_shot() -> Shot {
    let mut shot = Shot::new(
        "Mr Lonely, en peignoir bleu, fixe son téléphone rose qui sonne sur le guéridon ; \
         Bleu, perchée sur le fauteuil orange, le regarde de travers.",
        Framing::Medium,
    );
    shot.camera_motion = Some("léger travelling avant".to_owned());
    shot.set_id = Some(salon_id());
    shot.characters_present = vec![mr_lonely_id(), bleu_id()];
    shot
}

/// Alice (3 images), Bob (2 images), a set (2 images), a style (2 images).
struct Synthetic {
    series: Series,
    episode: Episode,
    shot: Shot,
}

fn synthetic() -> Synthetic {
    let mut series = Series::new("Test", LanguageTag::default());
    series.style.prompt = "Aquarelle douce.".to_owned();
    series.style.images = vec![asset("style/y1.png"), asset("style/y2.png")];

    let mut alice = Character::new("Alice", "Une dame en rouge. Elle adore les hérissons.");
    alice.reference_images = vec![
        asset("alice/a1.png"),
        asset("alice/a2.png"),
        asset("alice/a3.png"),
    ];
    let mut bob = Character::new("Bob", "Un grand barbu.");
    bob.reference_images = vec![asset("bob/b1.png"), asset("bob/b2.png")];
    let mut cuisine = SetLocation::new("Cuisine", "Une cuisine carrelée.");
    cuisine.reference_images = vec![asset("sets/s1.png"), asset("sets/s2.png")];

    let episode = Episode::new(
        series.id,
        "Titre",
        "Idée",
        vec![alice.id, bob.id],
        UsdMicros::from_dollars(25),
    );
    let mut shot = Shot::new("Alice tend une tasse à Bob.", Framing::CloseUp);
    shot.set_id = Some(cuisine.id);
    shot.characters_present = vec![alice.id, bob.id];
    series.characters = vec![alice, bob];
    series.sets = vec![cuisine];
    Synthetic {
        series,
        episode,
        shot,
    }
}

// -------------------------------------------------------------------------------------------------
// Snapshots
// -------------------------------------------------------------------------------------------------

#[test]
fn french_keyframe_request_for_mr_lonely() {
    let (series, episode) = mr_lonely();
    let shot = mr_lonely_shot();
    let request =
        build_keyframe_request(&series, &episode, &shot, &image_spec(None), resolve).unwrap();

    insta::assert_snapshot!("keyframe_prompt_fr", request.image.prompt);
    insta::assert_snapshot!("keyframe_refs_fr", render_refs(&request.references));
    assert_eq!(request.image.aspect_ratio, "9:16");
    assert_eq!(request.image.seed, None);
    assert!(
        request.image.references.is_empty(),
        "files are read by to_image_request"
    );
}

#[test]
fn english_series_gets_english_labels() {
    let (mut series, mut episode) = mr_lonely();
    series.language = LanguageTag::new("en-GB").unwrap();
    series.style.prompt = "2D cartoon, thick black outlines, flat vivid colours.".to_owned();
    series.characters[0].description =
        "Fifty-something in a blue dressing gown, droopy moustache.".to_owned();
    series.characters[1].description = "Sarcastic blue budgie.".to_owned();
    series.sets[0].name = "Living room with the yellow curtain".to_owned();
    series.sets[0].description = "70s living room, mustard curtain.".to_owned();
    episode.cast = vec![mr_lonely_id(), bleu_id()];
    let mut shot = mr_lonely_shot();
    shot.visual_description =
        "Mr Lonely stares at the pink phone ringing on the side table.".to_owned();
    shot.camera_motion = None;
    shot.framing = Framing::OverShoulder;
    let request =
        build_keyframe_request(&series, &episode, &shot, &image_spec(None), resolve).unwrap();
    insta::assert_snapshot!("keyframe_prompt_en", request.image.prompt);
}

#[test]
fn a_shot_without_set_nor_characters_has_neither_section() {
    let (series, episode) = mr_lonely();
    let mut shot = Shot::new(
        "Le téléphone rose vibre seul sur le guéridon.",
        Framing::Insert,
    );
    shot.characters_present.clear();
    let request =
        build_keyframe_request(&series, &episode, &shot, &image_spec(None), resolve).unwrap();
    insta::assert_snapshot!("keyframe_prompt_insert_fr", request.image.prompt);
    // Only the style references remain.
    assert!(request.references.iter().all(|r| r.kind == RefKind::Style));
}

#[test]
fn video_prompts_are_short_motion_prompts() {
    let (series, _) = mr_lonely();
    let shot = mr_lonely_shot();
    insta::assert_snapshot!("video_prompt_fr", build_video_prompt(&series, &shot));

    let mut still = shot.clone();
    still.camera_motion = None;
    insta::assert_snapshot!(
        "video_prompt_fr_no_camera",
        build_video_prompt(&series, &still)
    );

    let mut english = series.clone();
    english.language = LanguageTag::new("en-US").unwrap();
    let mut english_shot = shot.clone();
    english_shot.visual_description =
        "Mr Lonely stares at the pink phone ringing on the side table".to_owned();
    english_shot.camera_motion = Some("slight push-in".to_owned());
    insta::assert_snapshot!(
        "video_prompt_en",
        build_video_prompt(&english, &english_shot)
    );
}

// -------------------------------------------------------------------------------------------------
// Content rules
// -------------------------------------------------------------------------------------------------

#[test]
fn the_prompt_uses_the_series_style_and_not_a_hardcoded_one() {
    let s = synthetic();
    let request =
        build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(None), resolve).unwrap();
    let prompt = &request.image.prompt;
    assert!(prompt.contains("Aquarelle douce."), "{prompt}");
    assert!(prompt.contains("9:16"), "{prompt}");
    assert!(
        !prompt.contains("contours noirs"),
        "no series-specific style in the code: {prompt}"
    );
    assert!(prompt.contains("gros plan"), "{prompt}");
    assert!(prompt.contains("Alice") && prompt.contains("Bob") && prompt.contains("Cuisine"));
}

#[test]
fn characters_are_described_by_a_short_look() {
    let mut s = synthetic();
    s.series.characters[0].description = "Une dame en rouge.\nElle adore les hérissons.".to_owned();
    let request =
        build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(None), resolve).unwrap();
    assert!(
        request
            .image
            .prompt
            .contains("Alice (Une dame en rouge. Elle adore les hérissons)"),
        "{}",
        request.image.prompt
    );

    // A very long description is cut at a word boundary, so that the prompt stays focused.
    s.series.characters[1].description = "mot ".repeat(100);
    let request =
        build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(None), resolve).unwrap();
    let bob = request
        .image
        .prompt
        .split("Bob (")
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .unwrap();
    assert!(bob.chars().count() <= 201, "{bob}");
    assert!(bob.ends_with("mot…"), "{bob}");
}

#[test]
fn a_prompt_override_replaces_the_description_only() {
    let s = synthetic();
    let request = build_keyframe_request_with_override(
        &s.series,
        &s.episode,
        &s.shot,
        &image_spec(None),
        Some("Alice renverse la tasse sur Bob."),
        resolve,
    )
    .unwrap();
    let prompt = &request.image.prompt;
    assert!(
        prompt.contains("Alice renverse la tasse sur Bob."),
        "{prompt}"
    );
    assert!(!prompt.contains("Alice tend une tasse à Bob."), "{prompt}");
    assert!(
        prompt.contains("Aquarelle douce.")
            && prompt.contains("Cuisine")
            && prompt.contains("gros plan")
    );

    // A blank override is no override.
    let blank = build_keyframe_request_with_override(
        &s.series,
        &s.episode,
        &s.shot,
        &image_spec(None),
        Some("   "),
        resolve,
    )
    .unwrap();
    assert!(blank.image.prompt.contains("Alice tend une tasse à Bob."));
}

// -------------------------------------------------------------------------------------------------
// References
// -------------------------------------------------------------------------------------------------

#[test]
fn references_are_characters_round_robin_then_set_then_style() {
    let s = synthetic();
    let request = build_keyframe_request(
        &s.series,
        &s.episode,
        &s.shot,
        &image_spec(Some(20)),
        resolve,
    )
    .unwrap();
    assert_eq!(
        assets(&request.references),
        [
            "alice/a1.png",
            "bob/b1.png",
            "alice/a2.png",
            "bob/b2.png",
            "alice/a3.png",
            "sets/s1.png",
            "sets/s2.png",
            "style/y1.png",
            "style/y2.png",
        ]
    );
    let kinds: Vec<_> = request.references.iter().map(|r| r.kind.clone()).collect();
    assert_eq!(kinds[0], RefKind::Character(s.series.characters[0].id));
    assert_eq!(kinds[1], RefKind::Character(s.series.characters[1].id));
    assert_eq!(kinds[5], RefKind::Set(s.series.sets[0].id));
    assert_eq!(kinds[8], RefKind::Style);
    assert_eq!(
        request.references[0].path,
        PathBuf::from("/ws/series/alice/a1.png")
    );
}

#[test]
fn the_order_of_the_characters_is_the_order_of_the_shot() {
    let mut s = synthetic();
    s.shot.characters_present.reverse(); // Bob, then Alice
    let request = build_keyframe_request(
        &s.series,
        &s.episode,
        &s.shot,
        &image_spec(Some(2)),
        resolve,
    )
    .unwrap();
    assert_eq!(assets(&request.references), ["bob/b1.png", "alice/a1.png"]);
}

#[test]
fn references_are_truncated_to_the_model_limit() {
    let s = synthetic();
    for (limit, expected) in [
        (Some(3), vec!["alice/a1.png", "bob/b1.png", "alice/a2.png"]),
        (
            Some(6),
            vec![
                "alice/a1.png",
                "bob/b1.png",
                "alice/a2.png",
                "bob/b2.png",
                "alice/a3.png",
                "sets/s1.png",
            ],
        ),
        (Some(0), vec![]),
        // No limit in the catalog: 4.
        (
            None,
            vec!["alice/a1.png", "bob/b1.png", "alice/a2.png", "bob/b2.png"],
        ),
    ] {
        let request =
            build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(limit), resolve)
                .unwrap();
        assert_eq!(assets(&request.references), expected, "limit {limit:?}");
    }
}

#[test]
fn a_set_less_shot_still_gets_character_and_style_references() {
    let mut s = synthetic();
    s.shot.set_id = None;
    s.shot.characters_present = vec![s.series.characters[1].id];
    let request = build_keyframe_request(
        &s.series,
        &s.episode,
        &s.shot,
        &image_spec(Some(10)),
        resolve,
    )
    .unwrap();
    assert_eq!(
        assets(&request.references),
        ["bob/b1.png", "bob/b2.png", "style/y1.png", "style/y2.png"]
    );
    assert!(!request.image.prompt.contains("Cuisine"));
    assert!(
        !request.image.prompt.contains("Alice ("),
        "{}",
        request.image.prompt
    );
}

#[test]
fn to_image_request_reads_the_reference_files_in_order() {
    let s = synthetic();
    let dir = tempfile::tempdir().unwrap();
    let write = |relative: &str, bytes: &[u8]| {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    let png = b"\x89PNG\r\n\x1a\nfake image";
    write("alice/a1.png", png);
    write("bob/b1.png", b"\xFF\xD8\xFFfake jpeg");

    let request =
        build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(Some(2)), |p| {
            dir.path().join(p.as_path())
        })
        .unwrap();
    let image = request.to_image_request().unwrap();
    assert_eq!(image.references.len(), 2);
    assert_eq!(image.references[0].path, dir.path().join("alice/a1.png"));
    assert_eq!(image.references[0].mime, "image/png");
    assert_eq!(
        image.references[0].blake3,
        blake3::hash(png).to_hex().to_string()
    );
    assert_eq!(image.references[1].mime, "image/jpeg");
    assert_eq!(image.aspect_ratio, "9:16");

    // A missing file is an I/O error, not a silently shorter list.
    let request =
        build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(Some(3)), |p| {
            dir.path().join(p.as_path())
        })
        .unwrap();
    assert!(request.to_image_request().is_err());
}

// -------------------------------------------------------------------------------------------------
// Errors
// -------------------------------------------------------------------------------------------------

#[test]
fn unknown_characters_and_sets_are_refused() {
    let s = synthetic();

    let mut shot = s.shot.clone();
    let stranger = CharacterId::new();
    shot.characters_present.push(stranger);
    let error = build_keyframe_request(&s.series, &s.episode, &shot, &image_spec(None), resolve)
        .unwrap_err();
    assert!(
        matches!(&error, PromptError::UnknownCharacter { id, .. } if *id == stranger.to_string()),
        "{error:?}"
    );

    let mut shot = s.shot.clone();
    let missing = SetId::new();
    shot.set_id = Some(missing);
    let error = build_keyframe_request(&s.series, &s.episode, &shot, &image_spec(None), resolve)
        .unwrap_err();
    assert!(
        matches!(&error, PromptError::UnknownSet { id, .. } if *id == missing.to_string()),
        "{error:?}"
    );
}

#[test]
fn a_character_outside_the_episode_cast_is_refused() {
    let mut s = synthetic();
    s.episode.cast = vec![s.series.characters[0].id];
    let error = build_keyframe_request(&s.series, &s.episode, &s.shot, &image_spec(None), resolve)
        .unwrap_err();
    assert!(
        matches!(error, PromptError::UnknownCharacter { .. }),
        "{error:?}"
    );
}

#[test]
fn a_model_that_is_not_an_image_model_is_refused() {
    let s = synthetic();
    let error =
        build_keyframe_request(&s.series, &s.episode, &s.shot, &text_spec(), resolve).unwrap_err();
    assert_eq!(
        error,
        PromptError::WrongCapability {
            expected: Capability::Image,
            found: Capability::Text
        }
    );
}
