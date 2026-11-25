//! Tests of `publication.txt` (T057, FR-034): the exact text is what the creator copies into
//! TikTok, so the French and English versions are snapshots.

use tc_domain::{LanguageTag, Publication};
use tc_render::publication::{FILE_NAME, publication_text, write_publication};

fn publication() -> Publication {
    Publication {
        caption: "Le lapin qui avait peur des carottes 🥕 Regardez jusqu'à la fin !".to_owned(),
        hashtags: vec![
            "#dessinanime".to_owned(),
            "#lapin".to_owned(),
            "#humour".to_owned(),
        ],
        ai_label_reminder: true,
    }
}

fn language(tag: &str) -> LanguageTag {
    LanguageTag::new(tag).unwrap()
}

#[test]
fn french_publication() {
    insta::assert_snapshot!(publication_text(
        &publication(),
        &language("fr-FR"),
        "Le lapin"
    ));
}

#[test]
fn english_publication() {
    insta::assert_snapshot!(publication_text(
        &publication(),
        &language("en-US"),
        "The rabbit"
    ));
}

#[test]
fn the_reminder_follows_the_primary_language_of_the_series() {
    let french =
        "Pense à activer l'étiquette « Contenu généré par IA » dans TikTok avant de publier.";
    let english = "Remember to turn on TikTok's 'AI-generated content' label before posting.";
    for tag in ["fr-FR", "fr-CA", "fr"] {
        let text = publication_text(&publication(), &language(tag), "t");
        assert!(text.ends_with(&format!("{french}\n")), "{tag}: {text}");
    }
    // Any other language gets the English reminder.
    for tag in ["en-US", "en-GB", "es-ES", "de-DE"] {
        let text = publication_text(&publication(), &language(tag), "t");
        assert!(text.ends_with(&format!("{english}\n")), "{tag}: {text}");
    }
}

#[test]
fn the_text_is_caption_hashtags_and_reminder_separated_by_blank_lines() {
    let text = publication_text(&publication(), &language("en-US"), "t");
    let blocks: Vec<&str> = text.trim_end_matches('\n').split("\n\n").collect();
    assert_eq!(blocks.len(), 3, "{text:?}");
    assert_eq!(
        blocks[0],
        "Le lapin qui avait peur des carottes 🥕 Regardez jusqu'à la fin !"
    );
    // Hashtags on one line, separated by single spaces.
    assert_eq!(blocks[1], "#dessinanime #lapin #humour");
    assert!(blocks[2].starts_with("Remember"));
    assert!(text.ends_with('\n') && !text.ends_with("\n\n"));
}

#[test]
fn without_hashtags_there_is_no_empty_hashtag_block() {
    let mut publication = publication();
    publication.hashtags.clear();
    let text = publication_text(&publication, &language("en-US"), "t");
    let blocks: Vec<&str> = text.trim_end_matches('\n').split("\n\n").collect();
    assert_eq!(blocks.len(), 2, "{text:?}");
    assert!(!text.contains("\n\n\n"));
}

#[test]
fn an_empty_caption_falls_back_to_the_episode_title() {
    let publication = Publication {
        caption: "  \n ".to_owned(),
        hashtags: vec!["#a".to_owned()],
        ai_label_reminder: true,
    };
    let text = publication_text(&publication, &language("fr-FR"), "  Le lapin  ");
    assert!(text.starts_with("Le lapin\n\n#a\n\n"), "{text:?}");
}

#[test]
fn the_reminder_is_always_there() {
    // The reminder is a constant of the export (FR-034), whatever the stored flag says.
    let mut publication = publication();
    publication.ai_label_reminder = false;
    let text = publication_text(&publication, &language("en-US"), "t");
    assert!(text.contains("AI-generated content"), "{text}");
}

#[test]
fn line_breaks_are_unix_and_the_caption_keeps_its_own_lines() {
    let publication = Publication {
        caption: "Ligne 1\r\nLigne 2\r\n\r\nLigne 4  \n".to_owned(),
        hashtags: Vec::new(),
        ai_label_reminder: true,
    };
    let text = publication_text(&publication, &language("fr-FR"), "t");
    assert!(!text.contains('\r'), "{text:?}");
    assert!(
        text.starts_with("Ligne 1\nLigne 2\n\nLigne 4\n\nPense"),
        "{text:?}"
    );
}

#[test]
fn the_file_is_written_in_the_export_folder() {
    let tmp = tempfile::tempdir().unwrap();
    // The export folder does not exist yet.
    let dir = tmp.path().join("exports").join("20261126-101500");
    let path = write_publication(&dir, &publication(), &language("fr-FR"), "Le lapin").unwrap();
    assert_eq!(path, dir.join("publication.txt"));
    assert_eq!(FILE_NAME, "publication.txt");
    let on_disk = std::fs::read(&path).unwrap();
    assert_eq!(
        String::from_utf8(on_disk).unwrap(),
        publication_text(&publication(), &language("fr-FR"), "Le lapin")
    );
    // Nothing else was left in the folder.
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["publication.txt"]);
}

#[test]
fn writing_again_replaces_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    write_publication(tmp.path(), &publication(), &language("fr-FR"), "t").unwrap();
    let mut changed = publication();
    changed.caption = "Nouvelle légende".to_owned();
    let path = write_publication(tmp.path(), &changed, &language("fr-FR"), "t").unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.starts_with("Nouvelle légende\n"), "{text}");
}

#[test]
fn an_unwritable_folder_is_an_io_error() {
    let tmp = tempfile::tempdir().unwrap();
    // A file where the folder should be.
    let blocker = tmp.path().join("exports");
    std::fs::write(&blocker, b"x").unwrap();
    let err = write_publication(&blocker, &publication(), &language("fr-FR"), "t").unwrap_err();
    assert!(
        matches!(err, tc_render::render::RenderError::Io { .. }),
        "{err:?}"
    );
}
