//! Shared fixtures of the prompt tests: the testkit's « Mr Lonely Comedy » series with **fixed
//! ids** (the testkit generates fresh UUIDs, which would make snapshots unstable), the model
//! specs the builders expect, and the scripted answer of the OpenRouter fixture.

#![allow(dead_code)] // each test file uses a different subset

use serde_json::{Value, json};
use tc_catalog::ModelSpec;
use tc_domain::{AssetPath, CharacterId, Episode, Series, SetId};
use tc_testkit::builders::{TestEpisode, TestSeries};

/// Ids used by `crates/tc-providers/tests/fixtures/openrouter/chat_script_ok.json`.
pub const MR_LONELY_ID: &str = "0193b2c4-7a10-7000-8000-000000000001";
pub const BLEU_ID: &str = "0193b2c4-7a10-7000-8000-000000000002";
pub const SALON_ID: &str = "0193b2c4-7a10-7000-8000-000000000010";

/// The body of the OpenRouter fixture (an assistant message whose content is the script JSON).
const CHAT_SCRIPT_OK: &str =
    include_str!("../../../tc-providers/tests/fixtures/openrouter/chat_script_ok.json");

pub fn mr_lonely_id() -> CharacterId {
    MR_LONELY_ID.parse().unwrap()
}

pub fn bleu_id() -> CharacterId {
    BLEU_ID.parse().unwrap()
}

pub fn salon_id() -> SetId {
    SALON_ID.parse().unwrap()
}

pub fn asset(path: &str) -> AssetPath {
    AssetPath::new(path).unwrap()
}

/// The testkit series and its idea-stage episode, with the fixed ids above (and the reference
/// image paths that embed them): Mr Lonely, Bleu, the « Salon au rideau jaune », one style image.
pub fn mr_lonely() -> (Series, Episode) {
    let mut series = TestSeries::mr_lonely().series;
    series.characters[0].id = mr_lonely_id();
    series.characters[1].id = bleu_id();
    series.sets[0].id = salon_id();
    for character in &mut series.characters {
        character.reference_images =
            vec![asset(&format!("characters/{}/ref-01.png", character.id))];
    }
    series.sets[0].reference_images =
        vec![asset(&format!("sets/{}/ref-01.png", series.sets[0].id))];
    let episode = TestEpisode::idea(&series).episode;
    (series, episode)
}

/// The script JSON the OpenRouter fixture answers with (ids of Mr Lonely, Bleu and the salon).
pub fn fixture_script_json() -> Value {
    let envelope: Value = serde_json::from_str(CHAT_SCRIPT_OK).unwrap();
    let content = envelope["choices"][0]["message"]["content"]
        .as_str()
        .unwrap();
    serde_json::from_str(content).unwrap()
}

/// A catalog entry built from JSON, as the catalog loader would.
fn model(capability: &str, limits: Value) -> ModelSpec {
    serde_json::from_value(json!({
        "provider": "test",
        "modelId": format!("test/{}", capability.to_lowercase()),
        "capability": capability,
        "displayName": "Test model",
        "pricing": { "kind": "PerRequest", "usdMicros": 1000 },
        "limits": limits,
    }))
    .unwrap()
}

/// A text model.
pub fn text_spec() -> ModelSpec {
    model("Text", json!({}))
}

/// An image model with the given `limits.maxRefImages` (absent when `None`).
pub fn image_spec(max_ref_images: Option<u32>) -> ModelSpec {
    let limits = max_ref_images.map_or_else(|| json!({}), |n| json!({ "maxRefImages": n }));
    model("Image", limits)
}
