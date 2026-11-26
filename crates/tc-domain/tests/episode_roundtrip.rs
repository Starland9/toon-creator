//! Round-trip tests of the on-disk JSON formats (contracts/project-format.md).

use serde_json::Value;
use tc_domain::{Episode, EpisodeStage, Series};

const EXAMPLE: &str = include_str!("fixtures/episode_example.json");
const FULL: &str = include_str!("fixtures/episode_full.json");
const SERIES: &str = include_str!("fixtures/series_full.json");

/// Serializes through text, exactly as `tc-store` writes files (so `f32` fields print their
/// shortest representation: `4.2`, not `4.199999809265137`).
fn through_text<T: serde::Serialize>(value: &T) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Structural equality where `0` and `0.0` are the same number.
fn assert_equivalent(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Number(a), Value::Number(e)) => {
            assert_eq!(a.as_f64(), e.as_f64(), "number at {path}");
        }
        (Value::Object(a), Value::Object(e)) => {
            let keys = |m: &serde_json::Map<String, Value>| {
                m.keys().cloned().collect::<std::collections::BTreeSet<_>>()
            };
            assert_eq!(keys(a), keys(e), "keys at {path}");
            for (k, v) in e {
                assert_equivalent(&a[k], v, &format!("{path}.{k}"));
            }
        }
        (Value::Array(a), Value::Array(e)) => {
            assert_eq!(a.len(), e.len(), "length at {path}");
            for (i, (x, y)) in a.iter().zip(e).enumerate() {
                assert_equivalent(x, y, &format!("{path}[{i}]"));
            }
        }
        _ => assert_eq!(actual, expected, "value at {path}"),
    }
}

#[test]
fn contract_example_deserializes_and_serializes_back_to_an_equivalent_value() {
    let episode: Episode = serde_json::from_str(EXAMPLE).unwrap();
    assert_eq!(episode.stage, EpisodeStage::ScriptDraft);
    assert_eq!(episode.title, "Le téléphone rose");
    assert_eq!(episode.shots().len(), 1);
    assert_eq!(episode.shots()[0].planned_duration_s, 4.2);
    assert_eq!(episode.validate(), Ok(()));

    // The example of project-format.md predates `summary` and `edit.cover`: both are filled with
    // their defaults when reading, and written back.
    let mut expected: Value = serde_json::from_str(EXAMPLE).unwrap();
    expected["summary"] = Value::String(String::new());
    expected["edit"]["cover"] = serde_json::json!({ "shotId": null, "title": null });

    assert_equivalent(&through_text(&episode), &expected, "$");
}

#[test]
fn contract_example_is_stable_after_a_second_round_trip() {
    let first: Episode = serde_json::from_str(EXAMPLE).unwrap();
    let second: Episode = serde_json::from_value(through_text(&first)).unwrap();
    assert_eq!(first, second);
}

#[test]
fn full_episode_round_trips_exactly() {
    let episode: Episode = serde_json::from_str(FULL).unwrap();
    assert_eq!(episode.stage, EpisodeStage::StoryboardValidated);
    assert_eq!(episode.shots().len(), 2);
    assert_eq!(episode.shots()[0].takes.voice.len(), 1);
    assert_eq!(episode.shots()[0].takes.keyframe.len(), 2);
    assert!(episode.shots()[0].stale.keyframe);
    assert_eq!(episode.validate(), Ok(()));

    let expected: Value = serde_json::from_str(FULL).unwrap();
    assert_equivalent(&through_text(&episode), &expected, "$");
}

#[test]
fn full_series_round_trips_exactly() {
    let series: Series = serde_json::from_str(SERIES).unwrap();
    assert_eq!(series.characters.len(), 3);
    assert_eq!(series.background_music.len(), 2);
    assert_eq!(series.validate(), Ok(()));

    // The fixture predates the `media` key of the intro and of the end card (it still says
    // `image`, which is read as a legacy alias): both are written back as `media`. The logo keeps
    // `image`.
    let mut expected: Value = serde_json::from_str(SERIES).unwrap();
    for slot in ["intro", "endCard"] {
        let card = expected["branding"][slot].as_object_mut().unwrap();
        let image = card.remove("image").expect("legacy key in the fixture");
        card.insert("media".to_owned(), image);
    }
    assert_equivalent(&through_text(&series), &expected, "$");
}

#[test]
fn full_episode_is_consistent_with_the_full_series() {
    let series: Series = serde_json::from_str(SERIES).unwrap();
    let mut episode: Episode = serde_json::from_str(FULL).unwrap();
    assert_eq!(episode.validate_against_series(&series), Ok(()));
    episode.series_id = tc_domain::SeriesId::new();
    assert!(episode.validate_against_series(&series).is_err());
}

#[test]
fn hostile_paths_are_rejected_when_reading() {
    let mut value: Value = serde_json::from_str(EXAMPLE).unwrap();
    value["script"]["shots"][0]["takes"]["voice"] = serde_json::json!([{
        "id": "0193b2c4-0000-7000-8000-0000000001a1",
        "kind": "Voice",
        "file": "../../etc/passwd",
        "origin": {"kind": "Generated", "jobId": "0193b2c4-0000-7000-8000-0000000002a1"},
        "createdAt": "2026-11-25T22:00:00Z"
    }]);
    let err = serde_json::from_value::<Episode>(value.clone()).unwrap_err();
    assert!(err.to_string().contains("invalid asset path"), "{err}");

    // the same take with a clean path is accepted (so the failure above is about the path only)
    value["script"]["shots"][0]["takes"]["voice"][0]["file"] = "takes/s/voice.mp3".into();
    assert!(serde_json::from_value::<Episode>(value).is_ok());
}
