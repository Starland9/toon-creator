//! T020: the engine core. Opening a workspace, the per-episode lock, `with_episode`, provider keys,
//! catalog and ffmpeg discovery. Written before the implementation.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{TestEnv, config, create_series_with_episode, open_env, provider};
use secrecy::ExposeSecret;
use tc_domain::{AppSettings, EpisodeId, UsdMicros};
use tc_engine::{AppError, AppErrorKind, Engine, EngineEvent, RecordingSink};
use tc_secrets::{MemoryStore, SecretStore as _};
use tc_store::{EpisodeRepo, SeriesRepo};

const CAP: UsdMicros = UsdMicros::from_dollars(25);

// ------------------------------------------------------------------------------------ opening

#[tokio::test]
async fn open_creates_the_workspace_with_its_database_and_lock() {
    let env = open_env().await;
    let dir = env.workspace_dir();
    assert!(dir.join("toon.db").is_file());
    assert!(dir.join("workspace.lock").is_file());
    assert!(dir.join("series").is_dir());
    assert_eq!(env.engine.workspace().root(), dir);
    assert_eq!(env.engine.workspace_root(), dir);
}

#[tokio::test]
async fn open_loads_the_settings_of_the_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("ws");
    std::fs::create_dir_all(&dir).unwrap();
    let saved = AppSettings {
        default_budget_cap: UsdMicros::new(7_000_000),
        max_concurrent_jobs_per_provider: 2,
        ..AppSettings::with_workspace_dir(dir.display().to_string())
    };
    tc_store::save_settings(&dir.join("settings.json"), &saved).unwrap();

    let engine = Engine::open(config(
        dir,
        Arc::new(MemoryStore::new()),
        Arc::new(RecordingSink::new()),
    ))
    .await
    .unwrap();
    let settings = engine.settings();
    assert_eq!(settings.default_budget_cap, UsdMicros::new(7_000_000));
    assert_eq!(settings.max_concurrent_jobs_per_provider, 2);
}

#[tokio::test]
async fn a_second_engine_on_the_same_workspace_is_refused_until_the_first_is_dropped() {
    let env = open_env().await;
    let again = Engine::open(config(
        env.workspace_dir(),
        env.secrets.clone(),
        env.sink.clone(),
    ))
    .await;
    let error = again.expect_err("the workspace is locked");
    assert_eq!(error.kind, AppErrorKind::Conflict);
    assert_eq!(error.i18n_key, "errors.workspaceLocked");

    let TestEnv {
        engine,
        secrets,
        sink,
        tmp,
    } = env;
    let dir = tmp.path().join("workspace");
    drop(engine);
    Engine::open(config(dir, secrets, sink))
        .await
        .expect("the lock is released when the engine is dropped");
}

#[tokio::test]
async fn the_embedded_catalog_is_loaded_and_the_override_is_merged_with_its_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("ws");
    std::fs::create_dir_all(&dir).unwrap();
    // One valid model added, one invalid entry (unknown capability) that must only warn.
    std::fs::write(
        dir.join("catalog.override.json"),
        r#"{
          "catalogVersion": 1, "updatedAt": "2026-11-25", "defaults": {},
          "models": [
            {"provider": "fal", "modelId": "mine/new-video", "capability": "Video",
             "displayName": "Mine", "pricing": {"kind": "PerRequest", "usdMicros": 1000000}},
            {"provider": "fal", "modelId": "mine/broken", "capability": "Hologram",
             "displayName": "Broken", "pricing": {"kind": "PerRequest", "usdMicros": 1}}
          ]
        }"#,
    )
    .unwrap();
    let engine = Engine::open(config(
        dir,
        Arc::new(MemoryStore::new()),
        Arc::new(RecordingSink::new()),
    ))
    .await
    .unwrap();

    let catalog = engine.catalog();
    assert!(
        catalog
            .models()
            .iter()
            .any(|m| m.model_id == "mine/new-video"),
        "the override is merged"
    );
    assert!(
        catalog
            .models()
            .iter()
            .any(|m| m.provider.as_str() == "openrouter"),
        "the embedded catalog is there"
    );
    assert!(!catalog.models().iter().any(|m| m.model_id == "mine/broken"));
    let warnings = engine.catalog_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].to_string().contains("mine/broken"),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn an_explicit_catalog_override_path_replaces_the_default_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("ws");
    std::fs::create_dir_all(&dir).unwrap();
    let elsewhere = tmp.path().join("my-catalog.json");
    std::fs::write(
        &elsewhere,
        r#"{"catalogVersion": 1, "updatedAt": "2026-11-25", "defaults": {}, "models": [
          {"provider": "fal", "modelId": "elsewhere/model", "capability": "Image",
           "displayName": "E", "pricing": {"kind": "PerRequest", "usdMicros": 5}}]}"#,
    )
    .unwrap();
    let mut cfg = config(
        dir,
        Arc::new(MemoryStore::new()),
        Arc::new(RecordingSink::new()),
    );
    cfg.catalog_override = Some(elsewhere);
    let engine = Engine::open(cfg).await.unwrap();
    assert!(
        engine
            .catalog()
            .models()
            .iter()
            .any(|m| m.model_id == "elsewhere/model")
    );
}

#[tokio::test]
async fn a_missing_ffmpeg_does_not_prevent_opening_and_is_reported_for_doctor() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("ws");
    std::fs::create_dir_all(&dir).unwrap();
    let missing = tmp.path().join("no-such-dir").join("ffmpeg");
    let saved = AppSettings {
        ffmpeg_path: Some(missing.display().to_string()),
        ..AppSettings::with_workspace_dir(dir.display().to_string())
    };
    tc_store::save_settings(&dir.join("settings.json"), &saved).unwrap();

    let engine = Engine::open(config(
        dir,
        Arc::new(MemoryStore::new()),
        Arc::new(RecordingSink::new()),
    ))
    .await
    .expect("ffmpeg is optional at startup");
    assert!(engine.ffmpeg().is_none());
    let error = engine.ffmpeg_error().expect("the reason is kept");
    assert_eq!(error.kind, AppErrorKind::FfmpegMissing);
    let required = engine.require_ffmpeg().expect_err("no ffmpeg");
    assert_eq!(required.kind, AppErrorKind::FfmpegMissing);
}

#[tokio::test]
async fn the_installed_ffmpeg_is_located_at_startup() {
    tc_testkit::require_ffmpeg!();
    let env = open_env().await;
    let tools = env.engine.ffmpeg().expect("ffmpeg is installed");
    assert!(tools.version.chars().next().is_some());
    assert!(env.engine.ffmpeg_error().is_none());
    assert!(env.engine.require_ffmpeg().is_ok());
}

// ---------------------------------------------------------------------------------- settings

#[tokio::test]
async fn update_settings_validates_persists_and_returns_the_new_settings() {
    let env = open_env().await;
    let updated = env
        .engine
        .update_settings(|s| s.default_budget_cap = UsdMicros::new(3_000_000))
        .unwrap();
    assert_eq!(updated.default_budget_cap, UsdMicros::new(3_000_000));
    assert_eq!(
        env.engine.settings().default_budget_cap,
        UsdMicros::new(3_000_000)
    );
    let on_disk = tc_store::load_settings(&env.workspace_dir().join("settings.json")).unwrap();
    assert_eq!(on_disk.default_budget_cap, UsdMicros::new(3_000_000));

    let refused = env
        .engine
        .update_settings(|s| s.max_concurrent_jobs_per_provider = 0)
        .expect_err("0 concurrent jobs is invalid");
    assert_eq!(refused.kind, AppErrorKind::Validation);
    assert_eq!(
        env.engine.settings().max_concurrent_jobs_per_provider,
        3,
        "the refused change is not applied"
    );
}

// ------------------------------------------------------------------------------ provider keys

#[tokio::test]
async fn provider_key_returns_the_stored_key_and_registers_it_for_redaction() {
    let env = open_env().await;
    env.secrets
        .set(
            "fal",
            secrecy::SecretString::from("zz-plain-engine-test-secret-42"),
        )
        .await
        .unwrap();
    let key = env.engine.provider_key(&provider("fal")).await.unwrap();
    assert_eq!(key.expose_secret(), "zz-plain-engine-test-secret-42");

    // From now on the exact value is masked everywhere, whatever its shape.
    let error = AppError::new(
        AppErrorKind::Internal,
        "the request failed: zz-plain-engine-test-secret-42 was echoed",
        "errors.internal",
    );
    assert!(!error.message.contains("zz-plain-engine-test-secret-42"));
    assert!(error.message.contains("[REDACTED]"));
}

#[tokio::test]
async fn provider_key_without_a_key_is_provider_not_connected() {
    let env = open_env().await;
    let error = env
        .engine
        .provider_key(&provider("elevenlabs"))
        .await
        .expect_err("no key stored");
    assert_eq!(error.kind, AppErrorKind::ProviderNotConnected);
    assert_eq!(error.i18n_key, "errors.providerNotConnected");
    assert_eq!(error.params["provider"], "elevenlabs");
}

// ---------------------------------------------------------------------------- episode lock

#[tokio::test]
async fn the_episode_lock_excludes_the_same_episode_but_not_another_one() {
    let env = open_env().await;
    let (a, b) = (EpisodeId::new(), EpisodeId::new());
    let guard_a = env.engine.episode_lock(a).await;

    let second_on_a =
        tokio::time::timeout(Duration::from_millis(100), env.engine.episode_lock(a)).await;
    assert!(second_on_a.is_err(), "the same episode must wait");

    let on_b = tokio::time::timeout(Duration::from_millis(500), env.engine.episode_lock(b)).await;
    assert!(on_b.is_ok(), "another episode is independent");

    drop(guard_a);
    let after_release =
        tokio::time::timeout(Duration::from_millis(500), env.engine.episode_lock(a)).await;
    assert!(after_release.is_ok(), "released locks can be taken again");
}

// -------------------------------------------------------------------------------- with_episode

#[tokio::test]
async fn with_episode_loads_runs_saves_and_announces_the_change() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, CAP);

    let seen_series_name = env
        .engine
        .with_episode(series.id, episode.id, |loaded_series, ep| {
            ep.tone = "comique absurde".to_owned();
            Ok(loaded_series.name.clone())
        })
        .await
        .unwrap();
    assert_eq!(seen_series_name, "Mr Lonely Comedy");

    let reloaded = env.engine.load_episode(series.id, episode.id).unwrap();
    assert_eq!(reloaded.tone, "comique absurde");
    assert!(reloaded.updated_at >= episode.updated_at);
    assert_eq!(
        env.sink.events(),
        vec![EngineEvent::EpisodeUpdated {
            series_id: series.id,
            episode_id: episode.id
        }]
    );
}

#[tokio::test]
async fn with_episode_does_not_save_nor_announce_when_the_closure_fails() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, CAP);

    let error = env
        .engine
        .with_episode(series.id, episode.id, |_, ep| -> Result<(), AppError> {
            ep.title = "changed but refused".to_owned();
            Err(AppError::new(
                AppErrorKind::Conflict,
                "nope",
                "errors.conflict",
            ))
        })
        .await
        .expect_err("the closure's error is returned");
    assert_eq!(error.kind, AppErrorKind::Conflict);

    let reloaded = env.engine.load_episode(series.id, episode.id).unwrap();
    assert_eq!(reloaded.title, episode.title);
    assert!(env.sink.events().is_empty());
}

#[tokio::test]
async fn with_episode_reports_unknown_episodes_and_series_as_not_found() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, CAP);

    let unknown_episode = env
        .engine
        .with_episode(series.id, EpisodeId::new(), |_, _| Ok(()))
        .await
        .err()
        .unwrap();
    assert_eq!(unknown_episode.kind, AppErrorKind::NotFound);

    let unknown_series = env
        .engine
        .with_episode(tc_domain::SeriesId::new(), episode.id, |_, _| Ok(()))
        .await
        .err()
        .unwrap();
    assert_eq!(unknown_series.kind, AppErrorKind::NotFound);
    assert!(env.sink.events().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_with_episode_calls_never_lose_an_update() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, CAP);

    let mut tasks = Vec::new();
    for _ in 0..16 {
        let engine = env.engine.clone();
        let (series_id, episode_id) = (series.id, episode.id);
        tasks.push(tokio::spawn(async move {
            engine
                .with_episode(series_id, episode_id, |_, ep| {
                    ep.tone.push('x');
                    Ok(())
                })
                .await
                .unwrap();
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    let reloaded = env.engine.load_episode(series.id, episode.id).unwrap();
    assert_eq!(reloaded.tone, "x".repeat(16));
    assert_eq!(env.sink.events().len(), 16);
}

#[tokio::test]
async fn a_newer_schema_episode_is_not_overwritten_by_with_episode() {
    let env = open_env().await;
    let (series, episode) = create_series_with_episode(&env.engine, CAP);
    let handle = SeriesRepo::new(env.engine.workspace())
        .find(series.id)
        .unwrap();
    let episode_handle = EpisodeRepo::new(env.engine.workspace())
        .find(&handle, episode.id)
        .unwrap();
    let path = episode_handle.document_path();
    let mut document: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    document["schemaVersion"] = serde_json::json!(99);
    let newer = serde_json::to_string_pretty(&document).unwrap();
    std::fs::write(&path, &newer).unwrap();

    let error = env
        .engine
        .with_episode(series.id, episode.id, |_, ep| {
            ep.tone = "x".into();
            Ok(())
        })
        .await
        .expect_err("refused");
    assert_eq!(error.i18n_key, "errors.unsupportedSchema");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), newer, "untouched");
}
