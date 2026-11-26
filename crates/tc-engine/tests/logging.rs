//! T068: the `tracing` setup. Every log line goes through secret redaction before it reaches the
//! rotating file or the terminal (constitution II), checked with the secrets audit. Written before
//! the implementation.

mod common;

use std::fs;
use std::path::Path;

use common::open_env;
use tc_engine::AppErrorKind;
use tc_engine::logging::{
    DEFAULT_FILTER, LOG_FILE_PREFIX, MAX_LOG_FILES, build_dispatch, init_logging,
};
use tc_providers::redact::register_secret;
use tc_testkit::audit::{secrets_audit, test_keys};
use tracing::dispatcher::with_default;

/// A bearer token shaped like an OpenRouter key that is registered nowhere: only the patterns can
/// catch it.
const UNREGISTERED_BEARER: &str = "sk-or-v1-unregistered0123456789abcdef0123456789";

/// The content of every log file in `dir` (rotated files are named `toon-creator.log.<date>`).
fn read_logs(dir: &Path) -> String {
    let mut text = String::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(LOG_FILE_PREFIX)
        {
            text.push_str(&fs::read_to_string(entry.path()).unwrap());
        }
    }
    text
}

fn log_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(LOG_FILE_PREFIX))
        .collect();
    names.sort();
    names
}

fn register_test_keys() {
    for key in test_keys().all() {
        register_secret(key);
    }
}

// ------------------------------------------------------------------------------ the log file

#[test]
fn events_are_written_to_a_daily_file_in_the_logs_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("logs");
    let (dispatch, guard) = build_dispatch(&logs, None).unwrap();

    with_default(&dispatch, || {
        tracing::info!("workspace opened");
    });
    drop(guard);

    let files = log_files(&logs);
    assert_eq!(files.len(), 1, "one log file for today: {files:?}");
    assert!(
        files[0].starts_with("toon-creator.log"),
        "unexpected log file name {}",
        files[0]
    );
    assert!(read_logs(&logs).contains("workspace opened"));
}

#[test]
fn the_logs_folder_is_created_when_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("not").join("there").join("logs");
    let (dispatch, guard) = build_dispatch(&logs, None).unwrap();
    with_default(&dispatch, || tracing::info!("hello"));
    drop(guard);
    assert!(read_logs(&logs).contains("hello"));
}

// ----------------------------------------------------------------------------- redaction

#[test]
fn secrets_never_reach_the_log_file() {
    register_test_keys();
    let keys = test_keys();
    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("logs");
    let (dispatch, guard) = build_dispatch(&logs, Some("debug")).unwrap();

    with_default(&dispatch, || {
        // A registered key, whatever its shape.
        tracing::info!("connecting to fal with {}", keys.fal);
        tracing::warn!("elevenlabs said no to {}", keys.elevenlabs);
        // An authorization header echoed by a provider error.
        tracing::error!(
            "request failed: Authorization: Bearer {} (HTTP 401)",
            keys.openrouter
        );
        // Keys the registry has never seen: caught by the patterns.
        tracing::error!("retrying with Authorization: Bearer {UNREGISTERED_BEARER}");
        // Structured fields and URL parameters.
        tracing::debug!(api_key = keys.openrouter, "field with a key");
        tracing::debug!(
            url = "https://example.test/v1/run?token=abcd1234wxyz",
            "polling"
        );
    });
    drop(guard);

    let logs_text = read_logs(&logs);
    assert!(
        logs_text.contains("[REDACTED]"),
        "no redaction marker in:\n{logs_text}"
    );
    // The surrounding text is still readable.
    assert!(logs_text.contains("connecting to fal with"));
    assert!(logs_text.contains("(HTTP 401)"));
    assert!(logs_text.contains("polling"));

    let mut needles = keys.all().to_vec();
    needles.push(UNREGISTERED_BEARER);
    needles.push("abcd1234wxyz");
    if let Err(findings) = secrets_audit(&logs, &needles) {
        let list: Vec<String> = findings.iter().map(ToString::to_string).collect();
        panic!("secrets leaked into the log file:\n{}", list.join("\n"));
    }
}

// ---------------------------------------------------------------------------------- filter

#[test]
fn the_default_filter_is_info_with_debug_for_the_toon_creator_crates() {
    assert_eq!(DEFAULT_FILTER, "info,tc_=debug");

    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("logs");
    let (dispatch, guard) = build_dispatch(&logs, None).unwrap();
    with_default(&dispatch, || {
        tracing::debug!(target: "tc_engine::jobs", "our debug line");
        tracing::debug!(target: "hyper::client", "their debug line");
        tracing::info!(target: "hyper::client", "their info line");
    });
    drop(guard);

    let text = read_logs(&logs);
    assert!(text.contains("our debug line"), "{text}");
    assert!(text.contains("their info line"), "{text}");
    assert!(!text.contains("their debug line"), "{text}");
}

#[test]
fn rust_log_overrides_the_default_filter() {
    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("logs");
    let (dispatch, guard) = build_dispatch(&logs, Some("error")).unwrap();
    with_default(&dispatch, || {
        tracing::info!("an info line");
        tracing::error!("an error line");
    });
    drop(guard);

    let text = read_logs(&logs);
    assert!(text.contains("an error line"), "{text}");
    assert!(!text.contains("an info line"), "{text}");
}

#[test]
fn a_blank_or_invalid_filter_falls_back_to_the_default_and_says_so() {
    for bad in ["", "   "] {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        let (dispatch, guard) = build_dispatch(&logs, Some(bad)).unwrap();
        with_default(
            &dispatch,
            || tracing::debug!(target: "tc_store::db", "blank debug"),
        );
        drop(guard);
        assert!(read_logs(&logs).contains("blank debug"), "filter {bad:?}");
    }

    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("logs");
    let (dispatch, guard) = build_dispatch(&logs, Some("info,[broken")).unwrap();
    with_default(
        &dispatch,
        || tracing::debug!(target: "tc_store::db", "invalid debug"),
    );
    drop(guard);
    let text = read_logs(&logs);
    assert!(
        text.contains("invalid debug"),
        "default filter applies: {text}"
    );
    assert!(
        text.contains("invalid log filter"),
        "the fallback is announced: {text}"
    );
}

// ---------------------------------------------------------------------------------- rotation

#[test]
fn old_log_files_are_pruned_to_the_last_fourteen() {
    let tmp = tempfile::tempdir().unwrap();
    let logs = tmp.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    for day in 1..=20 {
        fs::write(
            logs.join(format!("{LOG_FILE_PREFIX}.2025-01-{day:02}")),
            "old\n",
        )
        .unwrap();
    }
    fs::write(logs.join("notes.txt"), "not a log").unwrap();

    let (dispatch, guard) = build_dispatch(&logs, None).unwrap();
    with_default(&dispatch, || tracing::info!("today"));
    drop(guard);

    let files = log_files(&logs);
    assert!(
        files.len() <= MAX_LOG_FILES,
        "{} files kept: {files:?}",
        files.len()
    );
    assert!(read_logs(&logs).contains("today"));
    assert!(
        logs.join("notes.txt").is_file(),
        "other files are left alone"
    );
}

// ------------------------------------------------------------------------------- the engine

#[tokio::test]
async fn the_engine_exposes_the_logs_folder_of_its_workspace() {
    let env = open_env().await;
    let logs = env.engine.logs_dir();
    assert_eq!(logs, env.workspace_dir().join("logs"));
    assert!(logs.is_dir());
}

// ---------------------------------------------------------------------------- global install

#[test]
fn the_global_subscriber_is_installed_once_and_a_second_init_fails_without_panicking() {
    register_test_keys();
    let keys = test_keys();
    let tmp = tempfile::tempdir().unwrap();
    let first_dir = tmp.path().join("first");
    let second_dir = tmp.path().join("second");

    let guard = init_logging(&first_dir, Some("info")).expect("the first init succeeds");
    // Goes through the global subscriber (no scoped one on this thread).
    tracing::info!("global line, key {}", keys.fal);

    let second = init_logging(&second_dir, None);
    let error = second.expect_err("a second init must be refused");
    assert_eq!(error.kind, AppErrorKind::Internal);
    assert!(error.message.contains("already"), "{}", error.message);

    // The refused init left nothing behind and the first one keeps working.
    assert!(
        !second_dir.exists() || log_files(&second_dir).is_empty(),
        "the refused init created log files"
    );
    tracing::info!("still logging after the refused init");
    drop(guard);

    let text = read_logs(&first_dir);
    assert!(text.contains("global line"), "{text}");
    assert!(
        text.contains("still logging after the refused init"),
        "{text}"
    );
    if let Err(findings) = secrets_audit(&first_dir, &keys.all()) {
        let list: Vec<String> = findings.iter().map(ToString::to_string).collect();
        panic!("secrets leaked into the global log:\n{}", list.join("\n"));
    }
}
