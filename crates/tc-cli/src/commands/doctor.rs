//! `toon doctor`: is this machine ready?
//!
//! It checks ffmpeg and ffprobe (version 6 or newer, libass for the subtitles), the keychain
//! (without printing any key: only which services have one; the local voice service needs none), the workspace folder and whether
//! another instance holds it, and the model catalog. It does not open the engine, so that it
//! also works while the application runs. Exit code `4` when ffmpeg cannot be used.

use std::path::Path;

use serde_json::{Value, json};
use tc_catalog::Catalog;
use tc_engine::providers::needs_key;
use tc_render::probe::{self, ProbeError};
use tc_secrets::ENV_SECRET_STORE;
use tc_store::settings::SETTINGS_FILE;
use tc_store::workspace::WorkspaceError;
use tc_store::{Workspace, load_settings};

use crate::error::{CliError, EXIT_FFMPEG, EXIT_OK};
use crate::output::Outcome;
use crate::session::{catalog_override_path, workspace_dir};

pub async fn run(workspace: Option<&Path>) -> Result<Outcome, CliError> {
    let dir = workspace_dir(workspace)?;
    let mut warnings: Vec<String> = Vec::new();
    let mut lines: Vec<(&str, String)> = Vec::new();

    // ffmpeg and ffprobe, where the settings say (else in PATH).
    let explicit = match load_settings(&dir.join(SETTINGS_FILE)) {
        Ok(settings) => settings.ffmpeg_path,
        Err(error) => {
            warnings.push(format!("settings.json cannot be read: {error}"));
            None
        }
    };
    let tools = probe::locate(explicit.as_deref().map(Path::new)).await;
    let ffmpeg_ok = tools.as_ref().is_ok_and(|tools| tools.has_libass);
    let ffmpeg = match &tools {
        Ok(tools) => {
            lines.push((
                "ffmpeg",
                format!("{} (version {})", tools.ffmpeg.display(), tools.version),
            ));
            lines.push(("ffprobe", tools.ffprobe.display().to_string()));
            let libass = if tools.has_libass {
                "yes".to_owned()
            } else {
                format!("NO - {}", ProbeError::NoLibass)
            };
            lines.push(("libass", libass));
            json!({
                "found": true,
                "ffmpeg": tools.ffmpeg.display().to_string(),
                "ffprobe": tools.ffprobe.display().to_string(),
                "version": tools.version,
                "libass": tools.has_libass,
                "error": (!tools.has_libass).then(|| ProbeError::NoLibass.to_string()),
            })
        }
        Err(error) => {
            lines.push(("ffmpeg", format!("UNUSABLE - {error}")));
            json!({
                "found": false,
                "ffmpeg": null,
                "ffprobe": null,
                "version": null,
                "libass": false,
                "error": error.to_string(),
            })
        }
    };

    // The model catalog, the services it names, and whether the keychain answers.
    let (catalog, catalog_warnings) = Catalog::load_embedded(Some(&catalog_override_path(&dir)));
    let memory = std::env::var(ENV_SECRET_STORE)
        .is_ok_and(|value| value.trim().eq_ignore_ascii_case("memory"));
    let backend = if memory { "memory" } else { "system" };
    let store = tc_secrets::from_env();
    // `None`: a service of the machine, which needs no key (the keychain is not asked about it).
    let mut services: Vec<(String, Option<bool>)> = Vec::new();
    let mut keychain_error = None;
    for provider in catalog.providers() {
        if !needs_key(provider) {
            services.push((provider.to_string(), None));
            continue;
        }
        match store.get(provider.as_str()).await {
            Ok(key) => services.push((provider.to_string(), Some(key.is_some()))),
            Err(error) => {
                keychain_error = Some(error.to_string());
                break;
            }
        }
    }
    match &keychain_error {
        None => lines.push(("keychain", format!("available ({backend})"))),
        Some(error) => {
            lines.push(("keychain", format!("UNAVAILABLE ({backend}) - {error}")));
            warnings.push(format!("the API keys cannot be stored: {error}"));
        }
    }

    // The workspace folder and its single-instance lock.
    let (lock, lock_text) = lock_state(&dir);
    lines.push(("workspace", format!("{} ({lock_text})", dir.display())));
    if lock["state"] == "held" {
        warnings.push("another instance holds the workspace: close it to use the commands".into());
    }

    let catalog_line = format!(
        "{} models, {} warning(s)",
        catalog.models().len(),
        catalog_warnings.len()
    );
    lines.push(("catalog", catalog_line));
    for warning in &catalog_warnings {
        warnings.push(format!("catalog: {warning}"));
    }
    if !services.is_empty() {
        let list = services
            .iter()
            .map(|(provider, connected)| match connected {
                Some(true) => format!("{provider} connected"),
                Some(false) => format!("{provider} not connected"),
                None => format!("{provider} local service (no key)"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(("services", list));
    }

    let json = json!({
        "ok": ffmpeg_ok,
        "ffmpeg": ffmpeg,
        "keychain": {
            "backend": backend,
            "available": keychain_error.is_none(),
            "error": keychain_error,
        },
        "workspace": { "path": dir.display().to_string(), "lock": lock },
        "catalog": {
            "models": catalog.models().len(),
            "warnings": catalog_warnings.len(),
        },
        "services": services
            .iter()
            .map(|(provider, connected)| {
                json!({ "provider": provider, "needsKey": connected.is_some(), "connected": connected })
            })
            .collect::<Vec<Value>>(),
        "warnings": warnings,
    });

    let mut text = String::new();
    for (name, value) in &lines {
        text.push_str(&format!("{:<10} {value}\n", format!("{name}:")));
    }
    for warning in &warnings {
        text.push_str(&format!("warning: {warning}\n"));
    }
    text.push_str(if ffmpeg_ok {
        "ready\n"
    } else {
        "not ready: install ffmpeg 6 or newer with libass (or set its path in the settings)\n"
    });
    let code = if ffmpeg_ok { EXIT_OK } else { EXIT_FFMPEG };
    Ok(Outcome::with_code(code, json, text))
}

/// Whether the workspace is free, held by a running instance, or not created yet; and a phrase
/// for it. Taking and releasing the lock is how the application itself finds out.
fn lock_state(dir: &Path) -> (Value, String) {
    if !dir.exists() {
        return (json!({ "state": "none" }), "does not exist yet".to_owned());
    }
    match Workspace::open_or_create(dir) {
        // The lock is released as the workspace is dropped.
        Ok(_) => (json!({ "state": "free" }), "free".to_owned()),
        Err(WorkspaceError::Locked { pid, .. }) => (
            json!({ "state": "held", "pid": pid }),
            format!("in use by process {pid}"),
        ),
        Err(error) => (
            json!({ "state": "error", "error": error.to_string() }),
            format!("not usable: {error}"),
        ),
    }
}
