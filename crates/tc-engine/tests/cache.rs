//! T021: request fingerprints and the content cache (constitution III: an identical request is
//! never paid twice). Written before the implementation.

mod common;

use std::fs;

use common::{create_series_with_episode, open_env, provider};
use serde_json::json;
use tc_domain::{
    Capability, MediaMeta, ShotId, TakeCost, TakeKind, TakeOrigin, UsdMicros, WordTiming,
};
use tc_engine::AppErrorKind;
use tc_engine::cache::{canonical_request, fingerprint};
use tc_providers::LocalFile;
use tc_store::{EpisodeHandle, EpisodeRepo, SeriesRepo};

const CAP: UsdMicros = UsdMicros::from_dollars(25);

fn local_file(blake3: &str) -> LocalFile {
    LocalFile {
        path: "/somewhere/else.png".into(),
        blake3: blake3.to_owned(),
        mime: "image/png".into(),
    }
}

fn fp(params: &serde_json::Value, inputs: &[LocalFile], text: Option<&str>) -> String {
    fingerprint(
        &provider("fal"),
        "kling/v4/image-to-video",
        Capability::Video,
        params,
        inputs,
        text,
    )
    .to_string()
}

// ------------------------------------------------------------------------------ fingerprint

#[test]
fn the_canonical_form_has_sorted_keys_no_whitespace_and_only_content_hashes() {
    let params = json!({"b": 2, "a": {"y": 1, "x": [3, {"k": true, "c": null}]}, "d": 5.0});
    let input = LocalFile {
        path: "/home/someone/private/ref.png".into(),
        blake3: "ab".repeat(32),
        mime: "image/png".into(),
    };
    let canonical = canonical_request(
        &provider("fal"),
        "kling/v4/image-to-video",
        Capability::Video,
        &params,
        std::slice::from_ref(&input),
        Some("héllo \"x\""),
    );
    let expected = format!(
        concat!(
            r#"{{"capability":"Video","inputs":["{hash}"],"model":"kling/v4/image-to-video","#,
            r#""params":{{"a":{{"x":[3,{{"c":null,"k":true}}],"y":1}},"b":2,"d":5}},"#,
            r#""provider":"fal","text":"héllo \"x\""}}"#
        ),
        hash = "ab".repeat(32)
    );
    assert_eq!(canonical, expected);
    assert!(
        !canonical.contains("/home/someone"),
        "paths never enter the fingerprint"
    );

    // The fingerprint is exactly the BLAKE3 of that text (the format is persisted in `cache`).
    let fingerprint = fingerprint(
        &provider("fal"),
        "kling/v4/image-to-video",
        Capability::Video,
        &params,
        &[input],
        Some("héllo \"x\""),
    );
    assert_eq!(
        fingerprint.as_str(),
        blake3::hash(expected.as_bytes()).to_hex().as_str()
    );
    assert_eq!(fingerprint.as_str().len(), 64);
}

#[test]
fn without_text_the_text_is_null_and_an_empty_text_is_different() {
    let none = fp(&json!({}), &[], None);
    let empty = fp(&json!({}), &[], Some(""));
    assert_ne!(none, empty);
    assert!(
        canonical_request(
            &provider("fal"),
            "m",
            Capability::Image,
            &json!({}),
            &[],
            None
        )
        .contains(r#""text":null"#)
    );
}

#[test]
fn key_order_does_not_change_the_fingerprint() {
    let one = json!({"duration": 5, "resolution": "720p", "nested": {"a": 1, "b": [1, 2]}});
    let other: serde_json::Value = serde_json::from_str(
        r#"{"nested": {"b": [1, 2], "a": 1}, "resolution": "720p", "duration": 5}"#,
    )
    .unwrap();
    assert_eq!(fp(&one, &[], Some("p")), fp(&other, &[], Some("p")));
}

#[test]
fn array_order_does_matter() {
    // Reference images are ordered: swapping them is a different request.
    let (a, b) = (local_file(&"11".repeat(32)), local_file(&"22".repeat(32)));
    assert_ne!(
        fp(&json!({}), &[a.clone(), b.clone()], None),
        fp(&json!({}), &[b, a], None)
    );
    assert_ne!(
        fp(&json!({"x": [1, 2]}), &[], None),
        fp(&json!({"x": [2, 1]}), &[], None)
    );
}

#[test]
fn integral_floats_and_integers_are_the_same_number() {
    assert_eq!(
        fp(&json!({"durationS": 5.0}), &[], None),
        fp(&json!({"durationS": 5}), &[], None)
    );
    assert_ne!(
        fp(&json!({"durationS": 5.5}), &[], None),
        fp(&json!({"durationS": 5}), &[], None)
    );
}

#[test]
fn the_same_content_under_another_path_has_the_same_fingerprint() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("a")).unwrap();
    fs::create_dir_all(tmp.path().join("b/deeper")).unwrap();
    let one = tmp.path().join("a/ref-01.png");
    let other = tmp.path().join("b/deeper/another-name.png");
    fs::write(&one, b"the very same bytes").unwrap();
    fs::write(&other, b"the very same bytes").unwrap();
    let different = tmp.path().join("a/ref-02.png");
    fs::write(&different, b"other bytes").unwrap();

    let (one, other, different) = (
        LocalFile::from_path(&one).unwrap(),
        LocalFile::from_path(&other).unwrap(),
        LocalFile::from_path(&different).unwrap(),
    );
    assert_ne!(one.path, other.path);
    let params = json!({"aspectRatio": "9:16"});
    assert_eq!(
        fp(&params, std::slice::from_ref(&one), Some("p")),
        fp(&params, &[other], Some("p"))
    );
    assert_ne!(
        fp(&params, &[one], Some("p")),
        fp(&params, &[different], Some("p")),
        "different content is a different request"
    );
}

#[test]
fn any_difference_in_provider_model_capability_params_inputs_or_text_changes_it() {
    let base_params = json!({"durationS": 5, "resolution": "720p"});
    let input = [local_file(&"cd".repeat(32))];
    let base = fingerprint(
        &provider("fal"),
        "m/one",
        Capability::Video,
        &base_params,
        &input,
        Some("prompt"),
    );
    let variants = [
        fingerprint(
            &provider("other"),
            "m/one",
            Capability::Video,
            &base_params,
            &input,
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/two",
            Capability::Video,
            &base_params,
            &input,
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Image,
            &base_params,
            &input,
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Video,
            &json!({"durationS": 6, "resolution": "720p"}),
            &input,
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Video,
            &json!({"durationS": 5, "resolution": "720p", "seed": 1}),
            &input,
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Video,
            &base_params,
            &[],
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Video,
            &base_params,
            &[local_file(&"ee".repeat(32))],
            Some("prompt"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Video,
            &base_params,
            &input,
            Some("prompt!"),
        ),
        fingerprint(
            &provider("fal"),
            "m/one",
            Capability::Video,
            &base_params,
            &input,
            None,
        ),
    ];
    for (i, variant) in variants.iter().enumerate() {
        assert_ne!(*variant, base, "variant {i} must differ");
    }
    let unique: std::collections::BTreeSet<_> = variants.iter().map(|v| v.to_string()).collect();
    assert_eq!(
        unique.len(),
        variants.len(),
        "variants differ from each other too"
    );
}

#[test]
fn a_fingerprint_is_stable_across_runs() {
    // Locks the format: if this changes, every cached result of every user is orphaned.
    let value = fingerprint(
        &provider("elevenlabs"),
        "eleven_multilingual_v2",
        Capability::Voice,
        &json!({"stability": 0.5, "speed": 1}),
        &[],
        Some("Bonjour"),
    );
    let canonical = r#"{"capability":"Voice","inputs":[],"model":"eleven_multilingual_v2","params":{"speed":1,"stability":0.5},"provider":"elevenlabs","text":"Bonjour"}"#;
    assert_eq!(
        value.as_str(),
        blake3::hash(canonical.as_bytes()).to_hex().as_str()
    );
}

// --------------------------------------------------------------------------------- the cache

struct Fixture {
    env: common::TestEnv,
    episode: EpisodeHandle,
}

async fn fixture() -> Fixture {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, CAP);
    let series_handle = SeriesRepo::new(env.engine.workspace())
        .find(series.id)
        .unwrap();
    let episode = EpisodeRepo::new(env.engine.workspace())
        .find(&series_handle, episode.id)
        .unwrap();
    Fixture { env, episode }
}

fn write_take_file(
    fixture: &Fixture,
    shot: ShotId,
    name: &str,
    bytes: &[u8],
) -> std::path::PathBuf {
    let dir = fixture.episode.takes_dir(shot);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, bytes).unwrap();
    path
}

fn some_fingerprint(text: &str) -> tc_domain::Fingerprint {
    fingerprint(
        &provider("fal"),
        "m",
        Capability::Image,
        &json!({}),
        &[],
        Some(text),
    )
}

#[tokio::test]
async fn a_cache_miss_is_none() {
    let f = fixture().await;
    assert_eq!(
        f.env
            .engine
            .cache_lookup(&some_fingerprint("never"))
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn stored_results_are_found_again_with_a_workspace_relative_path() {
    let f = fixture().await;
    let shot = ShotId::new();
    let file = write_take_file(&f, shot, "keyframe-abc.png", b"PNG bytes");
    let meta = MediaMeta {
        width: Some(1080),
        height: Some(1920),
        ..MediaMeta::default()
    };
    let key = some_fingerprint("stored");

    let stored = f
        .env
        .engine
        .cache_store(&key, Capability::Image, &file, &meta)
        .await
        .unwrap();
    assert_eq!(stored.fingerprint, key);
    assert_eq!(stored.capability, Capability::Image);
    let relative = stored.file_path.as_str();
    assert!(!relative.starts_with('/'), "{relative}");
    assert!(
        relative.starts_with("series/") && relative.ends_with("/keyframe-abc.png"),
        "{relative}"
    );
    assert!(f.env.workspace_dir().join(relative).is_file());

    let found = f
        .env
        .engine
        .cache_lookup(&key)
        .await
        .unwrap()
        .expect("a hit");
    assert_eq!(found, stored);
    let stored_meta: MediaMeta = serde_json::from_str(&found.media_json).unwrap();
    assert_eq!(stored_meta, meta);
}

#[tokio::test]
async fn a_cached_file_that_went_missing_is_a_miss() {
    let f = fixture().await;
    let file = write_take_file(&f, ShotId::new(), "keyframe-gone.png", b"bytes");
    let key = some_fingerprint("gone");
    f.env
        .engine
        .cache_store(&key, Capability::Image, &file, &MediaMeta::default())
        .await
        .unwrap();
    assert!(f.env.engine.cache_lookup(&key).await.unwrap().is_some());

    fs::remove_file(&file).unwrap();
    assert_eq!(
        f.env.engine.cache_lookup(&key).await.unwrap(),
        None,
        "the result must be generated (and paid) again, never served from a missing file"
    );
}

#[tokio::test]
async fn storing_again_replaces_the_entry() {
    let f = fixture().await;
    let key = some_fingerprint("twice");
    let first = write_take_file(&f, ShotId::new(), "keyframe-1.png", b"one");
    let second = write_take_file(&f, ShotId::new(), "keyframe-2.png", b"two");
    for file in [&first, &second] {
        f.env
            .engine
            .cache_store(&key, Capability::Image, file, &MediaMeta::default())
            .await
            .unwrap();
    }
    let found = f.env.engine.cache_lookup(&key).await.unwrap().unwrap();
    assert!(found.file_path.as_str().ends_with("keyframe-2.png"));
}

#[tokio::test]
async fn only_files_inside_the_workspace_can_be_cached() {
    let f = fixture().await;
    let outside = f.env.tmp.path().join("outside.png");
    fs::write(&outside, b"not in the workspace").unwrap();
    let error = f
        .env
        .engine
        .cache_store(
            &some_fingerprint("outside"),
            Capability::Image,
            &outside,
            &MediaMeta::default(),
        )
        .await
        .expect_err("refused");
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(error.i18n_key, "errors.invalidPath");

    let missing = f.env.workspace_dir().join("series/nope.png");
    let error = f
        .env
        .engine
        .cache_store(
            &some_fingerprint("missing"),
            Capability::Image,
            &missing,
            &MediaMeta::default(),
        )
        .await
        .expect_err("refused");
    assert!(
        matches!(error.kind, AppErrorKind::NotFound | AppErrorKind::Io),
        "{error:?}"
    );
    assert_eq!(
        f.env
            .engine
            .cache_lookup(&some_fingerprint("missing"))
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_cache_hit_becomes_a_zero_cost_take_with_a_copied_file() {
    let f = fixture().await;
    let source_shot = ShotId::new();
    let source = write_take_file(
        &f,
        source_shot,
        "keyframe-orig.png",
        b"expensive image bytes",
    );
    let key = some_fingerprint("hit");
    let meta = MediaMeta {
        width: Some(1080),
        height: Some(1920),
        ..MediaMeta::default()
    };
    let entry = f
        .env
        .engine
        .cache_store(&key, Capability::Image, &source, &meta)
        .await
        .unwrap();

    let other_shot = ShotId::new();
    let dest_dir = f.episode.takes_dir(other_shot);
    let take = f
        .env
        .engine
        .materialize_cache_hit(&entry, &dest_dir, &f.episode.dir, TakeKind::Keyframe)
        .await
        .unwrap();

    assert_eq!(take.kind, TakeKind::Keyframe);
    assert_eq!(
        take.origin,
        TakeOrigin::CacheHit {
            from_fingerprint: key.clone()
        }
    );
    assert_eq!(take.cost, TakeCost::ZERO, "a cache hit costs nothing");
    assert_eq!(take.fingerprint, Some(key));
    assert_eq!(take.media, meta);
    assert_eq!(
        take.model, None,
        "the caller knows the model, the cache does not"
    );
    assert!(take.validate().is_ok(), "{:?}", take.validate());

    let expected_prefix = format!("takes/{other_shot}/keyframe-{}", take.id);
    assert!(
        take.file.as_str().starts_with(&expected_prefix) && take.file.as_str().ends_with(".png"),
        "{} should start with {expected_prefix}",
        take.file
    );
    let copy = f.episode.dir.join(take.file.as_str());
    assert_eq!(fs::read(&copy).unwrap(), b"expensive image bytes");
    assert!(
        source.is_file(),
        "the cached file stays where it is: it is copied, not moved"
    );
    assert_ne!(copy, source);
}

#[tokio::test]
async fn word_timings_survive_a_voice_cache_hit() {
    let f = fixture().await;
    let source = write_take_file(&f, ShotId::new(), "voice-orig.mp3", b"mp3 bytes");
    let meta = MediaMeta {
        duration_s: Some(1.5),
        word_timings: Some(vec![
            WordTiming {
                word: "Bonjour".into(),
                start_s: 0.0,
                end_s: 0.6,
            },
            WordTiming {
                word: "tout".into(),
                start_s: 0.7,
                end_s: 0.9,
            },
        ]),
        ..MediaMeta::default()
    };
    let key = fingerprint(
        &provider("elevenlabs"),
        "v",
        Capability::Voice,
        &json!({}),
        &[],
        Some("Bonjour tout"),
    );
    let entry = f
        .env
        .engine
        .cache_store(&key, Capability::Voice, &source, &meta)
        .await
        .unwrap();
    let dest = f.episode.takes_dir(ShotId::new());
    let take = f
        .env
        .engine
        .materialize_cache_hit(&entry, &dest, &f.episode.dir, TakeKind::Voice)
        .await
        .unwrap();
    assert_eq!(take.media, meta);
    assert!(take.file.file_name().starts_with("voice-"));
    assert_eq!(take.file.extension_lowercase().as_deref(), Some("mp3"));
}

#[tokio::test]
async fn a_cache_entry_cannot_become_a_take_of_the_wrong_kind() {
    let f = fixture().await;
    let source = write_take_file(&f, ShotId::new(), "keyframe-x.png", b"png");
    let entry = f
        .env
        .engine
        .cache_store(
            &some_fingerprint("kind"),
            Capability::Image,
            &source,
            &MediaMeta::default(),
        )
        .await
        .unwrap();
    let dest = f.episode.takes_dir(ShotId::new());
    let error = f
        .env
        .engine
        .materialize_cache_hit(&entry, &dest, &f.episode.dir, TakeKind::Video)
        .await
        .expect_err("an image is not a video");
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert!(
        !dest.exists() || fs::read_dir(&dest).unwrap().next().is_none(),
        "nothing was copied"
    );
}

#[tokio::test]
async fn materializing_fails_cleanly_when_the_cached_file_disappeared() {
    let f = fixture().await;
    let source = write_take_file(&f, ShotId::new(), "keyframe-y.png", b"png");
    let entry = f
        .env
        .engine
        .cache_store(
            &some_fingerprint("vanish"),
            Capability::Image,
            &source,
            &MediaMeta::default(),
        )
        .await
        .unwrap();
    fs::remove_file(&source).unwrap();
    let dest = f.episode.takes_dir(ShotId::new());
    let error = f
        .env
        .engine
        .materialize_cache_hit(&entry, &dest, &f.episode.dir, TakeKind::Keyframe)
        .await
        .expect_err("the file is gone");
    assert!(
        matches!(error.kind, AppErrorKind::NotFound | AppErrorKind::Io),
        "{error:?}"
    );
}

#[tokio::test]
async fn the_destination_must_be_inside_the_folder_the_take_is_relative_to() {
    let f = fixture().await;
    let source = write_take_file(&f, ShotId::new(), "keyframe-z.png", b"png");
    let entry = f
        .env
        .engine
        .cache_store(
            &some_fingerprint("scope"),
            Capability::Image,
            &source,
            &MediaMeta::default(),
        )
        .await
        .unwrap();
    let elsewhere = f.env.workspace_dir().join("series/not-the-episode");
    let error = f
        .env
        .engine
        .materialize_cache_hit(&entry, &elsewhere, &f.episode.dir, TakeKind::Keyframe)
        .await
        .expect_err("refused");
    assert!(
        matches!(
            error.kind,
            AppErrorKind::Validation | AppErrorKind::Internal
        ),
        "{error:?}"
    );
    assert!(!elsewhere.exists());
}
