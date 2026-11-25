//! T040: the script prompts (system + user + instantiated JSON schema) are snapshot-tested, so
//! every change to the wording that is sent to the model shows up in review, and the parsing of
//! the model's answer is tested against the OpenRouter fixture and hand-made broken variants.

mod prompt_support;

use prompt_support::{
    BLEU_ID, MR_LONELY_ID, SALON_ID, bleu_id, fixture_script_json, mr_lonely, mr_lonely_id,
    salon_id, text_spec,
};
use serde_json::{Value, json};
use tc_domain::{Capability, CharacterId, Framing, LanguageTag, Line, SetLocation, Shot};
use tc_engine::prompts::{PromptError, ScriptWarning, build_script_request, parse_script_output};

const UNKNOWN_ID: &str = "0193b2c4-7a10-7000-8000-0000000000ff";

fn summaries() -> Vec<String> {
    vec![
        "Mr Lonely découvre que son téléphone rose sonne dans le vide ; Bleu s'en moque."
            .to_owned(),
        "Le fauteuil orange disparaît et Mr Lonely refuse de s'asseoir ailleurs.".to_owned(),
    ]
}

fn texts(json: &Value, key: &str) -> Vec<String> {
    json[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

// -------------------------------------------------------------------------------------------------
// Request: snapshots
// -------------------------------------------------------------------------------------------------

#[test]
fn french_request_for_mr_lonely_with_two_recent_summaries() {
    let (series, episode) = mr_lonely();
    let request = build_script_request(&series, &episode, &summaries(), &text_spec()).unwrap();

    insta::assert_snapshot!("script_system_fr", request.system);
    insta::assert_snapshot!("script_user_fr", request.user);
    insta::assert_json_snapshot!("script_schema_fr", request.json_schema);
    assert_eq!(request.schema_name, "episode_script");
    assert_eq!(request.max_output_tokens, 8000);
}

#[test]
fn english_series_gets_the_english_template() {
    let (mut series, mut episode) = mr_lonely();
    series.language = LanguageTag::new("en-US").unwrap();
    series.bible = "Mr Lonely is a world-weary fifty-something living alone in a 70s living room \
                    with a yellow curtain. Bleu the sarcastic budgie makes everything worse. \
                    Register: absurd comedy, short deadpan sentences."
        .to_owned();
    series.style.prompt = "2D cartoon, thick black outlines, flat vivid colours.".to_owned();
    series.characters[0].description =
        "Fifty-something in a blue dressing gown, droopy moustache, tired eyes.".to_owned();
    series.characters[1].description =
        "Sarcastic blue budgie perched on the back of the orange armchair.".to_owned();
    series.sets[0].name = "Living room with the yellow curtain".to_owned();
    series.sets[0].description =
        "70s living room, mustard-yellow curtain, orange armchair, pink phone on the side table."
            .to_owned();
    episode.idea =
        "Mr Lonely finds out his pink phone is the talk of the neighbourhood.".to_owned();
    episode.tone = "deadpan".to_owned();
    episode.target_duration = tc_domain::TargetDuration {
        min_s: 30,
        max_s: 45,
    };
    let request = build_script_request(
        &series,
        &episode,
        &["Mr Lonely refuses to sit down.".to_owned()],
        &text_spec(),
    )
    .unwrap();

    insta::assert_snapshot!("script_system_en", request.system);
    insta::assert_snapshot!("script_user_en", request.user);
}

#[test]
fn a_language_without_template_gets_english_rules_and_names_the_language() {
    let (mut series, episode) = mr_lonely();
    series.language = LanguageTag::new("es-ES").unwrap();
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    assert!(request.system.contains("es-ES"), "{}", request.system);
    assert!(request.system.contains("Rules"), "{}", request.system);
}

// -------------------------------------------------------------------------------------------------
// Request: content rules
// -------------------------------------------------------------------------------------------------

#[test]
fn schema_enums_hold_the_cast_and_set_ids() {
    let (series, episode) = mr_lonely();
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    let schema = &request.json_schema;
    let shot = &schema["properties"]["shots"]["items"]["properties"];

    assert_eq!(
        texts(&shot["charactersPresent"]["items"], "enum"),
        [MR_LONELY_ID, BLEU_ID]
    );
    assert_eq!(
        texts(&shot["line"]["properties"]["speakerId"], "enum"),
        [MR_LONELY_ID, BLEU_ID]
    );
    assert_eq!(shot["setId"]["enum"], json!([SALON_ID, null]));
    assert_eq!(shot["setId"]["type"], json!(["string", "null"]));
    let text = schema.to_string();
    assert!(
        !text.contains("{{CAST_IDS}}") && !text.contains("{{SET_IDS}}"),
        "a placeholder is left in the schema"
    );
}

#[test]
fn a_series_without_sets_forces_a_null_set_id() {
    let (mut series, episode) = mr_lonely();
    series.sets.clear();
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    let set_id = &request.json_schema["properties"]["shots"]["items"]["properties"]["setId"];
    assert_eq!(set_id["enum"], json!([null]));
    assert_eq!(set_id["type"], json!("null"));
    assert!(
        request.user.contains("setId"),
        "the user message must say that setId is always null: {}",
        request.user
    );
}

#[test]
fn only_the_cast_of_the_episode_is_offered() {
    let (series, mut episode) = mr_lonely();
    episode.cast = vec![bleu_id()];
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    let shot = &request.json_schema["properties"]["shots"]["items"]["properties"];
    assert_eq!(
        texts(&shot["charactersPresent"]["items"], "enum"),
        [BLEU_ID]
    );
    assert!(request.user.contains(BLEU_ID));
    assert!(!request.user.contains(MR_LONELY_ID), "{}", request.user);
}

#[test]
fn the_bible_style_idea_and_tone_are_passed_verbatim() {
    let (series, episode) = mr_lonely();
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    assert!(request.system.contains(&series.bible));
    assert!(request.system.contains(&series.style.prompt));
    assert!(request.user.contains(&episode.idea));
    assert!(request.user.contains(&episode.tone));
    for character in &series.characters {
        assert!(request.user.contains(&character.name));
        assert!(request.user.contains(&character.description));
    }
    assert!(request.user.contains(&series.sets[0].description));
}

#[test]
fn only_the_last_ten_summaries_are_sent_and_blank_ones_are_skipped() {
    let (series, episode) = mr_lonely();
    let mut all: Vec<String> = (1..=12).map(|n| format!("Résumé numéro {n:02}.")).collect();
    all.insert(5, "   ".to_owned());
    let request = build_script_request(&series, &episode, &all, &text_spec()).unwrap();
    assert!(!request.system.contains("Résumé numéro 01."));
    assert!(!request.system.contains("Résumé numéro 02."));
    assert!(request.system.contains("Résumé numéro 03."));
    assert!(request.system.contains("Résumé numéro 12."));
}

#[test]
fn the_first_episode_of_a_series_says_so() {
    let (series, episode) = mr_lonely();
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    assert!(
        request.system.contains("premier épisode"),
        "{}",
        request.system
    );
}

#[test]
fn the_shot_count_guidance_follows_the_duration_window() {
    let (series, mut episode) = mr_lonely();
    episode.target_duration = tc_domain::TargetDuration {
        min_s: 60,
        max_s: 90,
    };
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    // 60 s / 6 s = 10 shots at least, 90 s / 3 s = 30 at most, 75 s / 4.5 s = about 17.
    assert!(
        request.system.contains("environ 17 plans (entre 10 et 30"),
        "{}",
        request.system
    );
}

#[test]
fn the_embedded_schema_is_strict_mode_compatible() {
    // research.md R2: every property required, no additional properties, no `pattern`.
    let (series, episode) = mr_lonely();
    let request = build_script_request(&series, &episode, &[], &text_spec()).unwrap();
    fn check(value: &Value, path: &str) {
        match value {
            Value::Object(map) => {
                assert!(
                    !map.contains_key("pattern"),
                    "{path}: `pattern` is not allowed"
                );
                if let Some(properties) = map.get("properties") {
                    assert_eq!(map["additionalProperties"], json!(false), "{path}");
                    let mut declared: Vec<_> = properties.as_object().unwrap().keys().collect();
                    let mut required: Vec<_> = map["required"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap().to_owned())
                        .collect();
                    declared.sort();
                    required.sort();
                    assert_eq!(declared, required.iter().collect::<Vec<_>>(), "{path}");
                }
                for (key, child) in map {
                    check(child, &format!("{path}/{key}"));
                }
            }
            Value::Array(items) => {
                for (i, child) in items.iter().enumerate() {
                    check(child, &format!("{path}[{i}]"));
                }
            }
            _ => {}
        }
    }
    check(&request.json_schema, "");
}

#[test]
fn an_episode_without_cast_is_refused() {
    let (series, mut episode) = mr_lonely();
    episode.cast.clear();
    assert_eq!(
        build_script_request(&series, &episode, &[], &text_spec()).unwrap_err(),
        PromptError::EmptyCast
    );
}

#[test]
fn a_cast_member_missing_from_the_series_is_refused() {
    let (series, mut episode) = mr_lonely();
    let stranger = CharacterId::new();
    episode.cast.push(stranger);
    assert_eq!(
        build_script_request(&series, &episode, &[], &text_spec()).unwrap_err(),
        PromptError::CastMemberNotInSeries { id: stranger }
    );
}

#[test]
fn a_model_that_is_not_a_text_model_is_refused() {
    let (series, episode) = mr_lonely();
    let image = prompt_support::image_spec(None);
    assert_eq!(
        build_script_request(&series, &episode, &[], &image).unwrap_err(),
        PromptError::WrongCapability {
            expected: Capability::Text,
            found: Capability::Image
        }
    );
}

// -------------------------------------------------------------------------------------------------
// Parsing the answer
// -------------------------------------------------------------------------------------------------

#[test]
fn the_openrouter_fixture_parses_into_a_script() {
    let (series, episode) = mr_lonely();
    let parsed = parse_script_output(&fixture_script_json(), &series, &episode).unwrap();

    assert_eq!(parsed.title, "Le téléphone rose");
    assert!(parsed.logline.starts_with("Mr Lonely découvre"));
    assert!(parsed.summary.starts_with("Le téléphone rose sonne encore"));
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert_eq!(parsed.shots.len(), 5);

    let first = &parsed.shots[0];
    assert_eq!(first.framing, Framing::Medium);
    assert_eq!(
        first.camera_motion.as_deref(),
        Some("léger travelling avant")
    );
    assert_eq!(first.set_id, Some(salon_id()));
    assert_eq!(first.characters_present, [mr_lonely_id(), bleu_id()]);
    let line = first.line.as_ref().unwrap();
    assert_eq!(line.speaker, mr_lonely_id());
    assert_eq!(
        line.text,
        "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?"
    );
    assert_eq!(line.emotion, "blasé");
    assert!(!line.off_screen);
    assert!((first.planned_duration_s - line.estimated_duration_s()).abs() < 1e-6);

    let silent = &parsed.shots[2];
    assert!(silent.line.is_none());
    assert!(silent.characters_present.is_empty());
    assert!((silent.planned_duration_s - 3.0).abs() < 1e-6);

    // Fresh, distinct shot ids; no take yet.
    let ids: std::collections::HashSet<_> = parsed.shots.iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), 5);
    assert!(parsed.shots.iter().all(|s| s.takes.voice.is_empty()));

    assert_eq!(
        parsed.publication.caption,
        "Quand ton téléphone rose est ton seul ami 📞"
    );
    assert_eq!(
        parsed.publication.hashtags,
        ["#MrLonely", "#humour", "#dessinanime"]
    );
    assert!(parsed.publication.ai_label_reminder);
}

#[test]
fn a_parsed_script_validates_against_the_series() {
    let (series, mut episode) = mr_lonely();
    let parsed = parse_script_output(&fixture_script_json(), &series, &episode).unwrap();
    episode.title = parsed.title;
    episode.summary = parsed.summary;
    episode.publication = parsed.publication;
    episode.script = Some(tc_domain::Script {
        shots: parsed.shots,
    });
    let errors = episode.validate_against_series(&series);
    assert!(errors.is_ok(), "{errors:?}");
}

#[test]
fn an_unknown_speaker_is_an_error() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][1]["line"]["speakerId"] = json!(UNKNOWN_ID);
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::UnknownCharacter { at, id }
            if at == "shots[1].line.speakerId" && id == UNKNOWN_ID),
        "{error:?}"
    );
}

#[test]
fn a_speaker_outside_the_episode_cast_is_unknown() {
    let (series, mut episode) = mr_lonely();
    episode.cast = vec![mr_lonely_id()]; // Bleu exists in the series but is not in this episode
    let error = parse_script_output(&fixture_script_json(), &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::UnknownCharacter { id, .. } if id == BLEU_ID),
        "{error:?}"
    );
}

#[test]
fn an_unknown_character_present_is_an_error() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][2]["charactersPresent"] = json!([UNKNOWN_ID]);
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::UnknownCharacter { at, .. }
            if at == "shots[2].charactersPresent[0]"),
        "{error:?}"
    );
}

#[test]
fn an_unknown_set_is_an_error() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][3]["setId"] = json!(UNKNOWN_ID);
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::UnknownSet { at, id }
            if at == "shots[3].setId" && id == UNKNOWN_ID),
        "{error:?}"
    );
}

#[test]
fn a_set_id_in_a_series_without_sets_is_an_error() {
    let (mut series, episode) = mr_lonely();
    series.sets = Vec::<SetLocation>::new();
    let error = parse_script_output(&fixture_script_json(), &series, &episode).unwrap_err();
    assert!(matches!(error, PromptError::UnknownSet { .. }), "{error:?}");
}

#[test]
fn an_on_screen_speaker_must_be_present() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][1]["charactersPresent"] = json!([MR_LONELY_ID]); // Bleu speaks but is absent
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::SpeakerNotPresent { at } if at == "shots[1].line.speakerId"),
        "{error:?}"
    );
}

#[test]
fn an_off_screen_speaker_need_not_be_present() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][1]["charactersPresent"] = json!([MR_LONELY_ID]);
    script["shots"][1]["line"]["offScreen"] = json!(true);
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert!(parsed.shots[1].line.as_ref().unwrap().off_screen);
}

#[test]
fn a_line_longer_than_ten_seconds_is_kept_with_a_warning() {
    let (series, episode) = mr_lonely();
    let long = "Il était une fois un téléphone rose qui sonnait sans que personne ne réponde jamais, \
                et le salon entier retenait son souffle devant tant de patience inutile.";
    assert!(long.chars().count() > 141);
    let mut script = fixture_script_json();
    script["shots"][3]["line"]["text"] = json!(long);
    let parsed = parse_script_output(&script, &series, &episode).unwrap();

    let long_shot = &parsed.shots[3];
    let expected = Line::new(mr_lonely_id(), long, "").estimated_duration_s();
    assert!(expected > 10.0);
    assert_eq!(long_shot.line.as_ref().unwrap().text, long);
    assert!((long_shot.planned_duration_s - expected).abs() < 1e-6);
    assert_eq!(
        parsed.warnings,
        [ScriptWarning::LineTooLong {
            shot_id: long_shot.id,
            shot_index: 3,
            estimated_duration_s: expected,
        }]
    );
}

#[test]
fn a_line_of_exactly_ten_seconds_is_fine() {
    let (series, episode) = mr_lonely();
    let text = "a".repeat(141); // 141 / 15 + 0.6 = 10.0
    let mut script = fixture_script_json();
    script["shots"][0]["line"]["text"] = json!(text);
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
}

#[test]
fn an_empty_or_huge_line_is_an_error() {
    let (series, episode) = mr_lonely();
    for text in ["", "   ", &"a".repeat(401)] {
        let mut script = fixture_script_json();
        script["shots"][0]["line"]["text"] = json!(text);
        let error = parse_script_output(&script, &series, &episode).unwrap_err();
        assert!(
            matches!(&error, PromptError::InvalidField { at, .. } if at == "shots[0].line.text"),
            "{text:?}: {error:?}"
        );
    }
}

#[test]
fn silent_durations_are_clamped_to_two_to_six_seconds() {
    let (series, episode) = mr_lonely();
    for (given, expected) in [
        (json!(1.0), 2.0),
        (json!(4.5), 4.5),
        (json!(9.0), 6.0),
        (json!(null), 3.0),
    ] {
        let mut script = fixture_script_json();
        script["shots"][2]["silentDurationS"] = given.clone();
        let parsed = parse_script_output(&script, &series, &episode).unwrap();
        assert!(
            (parsed.shots[2].planned_duration_s - expected).abs() < 1e-6,
            "{given}: {}",
            parsed.shots[2].planned_duration_s
        );
    }
}

#[test]
fn a_silent_duration_on_a_shot_with_a_line_is_ignored() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][0]["silentDurationS"] = json!(6.0);
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    let first = &parsed.shots[0];
    assert!(
        (first.planned_duration_s - first.line.as_ref().unwrap().estimated_duration_s()).abs()
            < 1e-6
    );
}

#[test]
fn hashtags_are_normalised_and_the_invalid_ones_dropped_with_a_warning() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["publication"]["hashtags"] = json!([
        "humour",      // gets its #
        "##cartoon",   // one # only
        " #Été_2026 ", // trimmed, accents and digits are fine
        "#mr lonely",  // space: invalid
        "#",           // empty: invalid
        "#fun!",       // punctuation: invalid
        "#HUMOUR",     // duplicate (case-insensitive): dropped silently
    ]);
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert_eq!(
        parsed.publication.hashtags,
        ["#humour", "#cartoon", "#Été_2026"]
    );
    assert_eq!(
        parsed.warnings,
        [
            ScriptWarning::InvalidHashtag {
                value: "#mr lonely".to_owned()
            },
            ScriptWarning::InvalidHashtag {
                value: "#".to_owned()
            },
            ScriptWarning::InvalidHashtag {
                value: "#fun!".to_owned()
            },
        ]
    );
}

#[test]
fn more_than_ten_hashtags_are_cut_with_a_warning() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    let tags: Vec<String> = (1..=13).map(|n| format!("#tag{n}")).collect();
    script["publication"]["hashtags"] = json!(tags);
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert_eq!(parsed.publication.hashtags.len(), 10);
    assert_eq!(parsed.publication.hashtags[9], "#tag10");
    assert_eq!(
        parsed.warnings,
        [ScriptWarning::TooManyHashtags { dropped: 3 }]
    );
    assert!(
        parsed
            .publication
            .hashtags
            .iter()
            .all(|t| t.starts_with('#'))
    );
}

#[test]
fn overlong_title_and_summary_are_cut_with_warnings() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["title"] = json!("T".repeat(130));
    script["summary"] = json!("é".repeat(350));
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert_eq!(parsed.title.chars().count(), 100);
    assert_eq!(parsed.summary.chars().count(), 300);
    assert_eq!(
        parsed.warnings,
        [
            ScriptWarning::Truncated {
                field: "title".to_owned()
            },
            ScriptWarning::Truncated {
                field: "summary".to_owned()
            },
        ]
    );
}

#[test]
fn a_missing_summary_falls_back_to_the_logline() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["summary"] = json!("  ");
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert_eq!(parsed.summary, parsed.logline);
}

#[test]
fn an_empty_title_or_visual_description_is_an_error() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["title"] = json!(" ");
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::InvalidField { at, .. } if at == "title"),
        "{error:?}"
    );

    let mut script = fixture_script_json();
    script["shots"][4]["visualDescription"] = json!("");
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::InvalidField { at, .. } if at == "shots[4].visualDescription"),
        "{error:?}"
    );
}

#[test]
fn the_number_of_shots_must_respect_the_schema() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"].as_array_mut().unwrap().truncate(2);
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::InvalidField { at, .. } if at == "shots"),
        "{error:?}"
    );

    let mut script = fixture_script_json();
    let first = script["shots"][0].clone();
    script["shots"] = json!(vec![first; 41]);
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(&error, PromptError::InvalidField { at, .. } if at == "shots"),
        "{error:?}"
    );
}

#[test]
fn structurally_wrong_output_is_malformed() {
    let (series, episode) = mr_lonely();
    for broken in [
        json!({"title": "x"}),
        json!("not an object"),
        json!({"title": "x", "logline": "y", "summary": "z", "shots": "no", "publication": {}}),
    ] {
        let error = parse_script_output(&broken, &series, &episode).unwrap_err();
        assert!(
            matches!(error, PromptError::MalformedOutput { .. }),
            "{broken}: {error:?}"
        );
    }

    let mut script = fixture_script_json();
    script["shots"][0]["framing"] = json!("Dutch");
    let error = parse_script_output(&script, &series, &episode).unwrap_err();
    assert!(
        matches!(error, PromptError::MalformedOutput { .. }),
        "{error:?}"
    );
}

#[test]
fn a_blank_camera_motion_becomes_none_and_a_missing_nullable_field_is_null() {
    let (series, episode) = mr_lonely();
    let mut script = fixture_script_json();
    script["shots"][0]["cameraMotion"] = json!("  ");
    script["shots"][1].as_object_mut().unwrap().remove("setId");
    let parsed = parse_script_output(&script, &series, &episode).unwrap();
    assert_eq!(parsed.shots[0].camera_motion, None);
    assert_eq!(parsed.shots[1].set_id, None);
}

#[test]
fn the_parsed_shots_are_plain_domain_shots() {
    // Guards the public shape later tasks rely on: `ParsedScript.shots` are `tc_domain::Shot`s.
    let (series, episode) = mr_lonely();
    let parsed = parse_script_output(&fixture_script_json(), &series, &episode).unwrap();
    let shots: &Vec<Shot> = &parsed.shots;
    assert_eq!(shots.len(), 5);
}
