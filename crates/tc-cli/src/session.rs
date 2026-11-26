//! What every command that works on a workspace needs: the folder, the engine, and the sink that
//! shows what the engine does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tc_catalog::Catalog;
use tc_domain::JobId;
use tc_engine::{
    AppError, CATALOG_OVERRIDE_FILE, Engine, EngineConfig, EngineEvent, EventSink, JobTiming,
};
use tc_providers::voix::VoixConfig;
use tc_providers::{default_registry_for, register_voix};
use tc_store::db::JobState;
use tc_store::workspace::{default_workspace_dir, expand_home};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::output::{progress, usd};

/// Environment variable: polling interval of the generations, in milliseconds (tests only).
pub const ENV_JOB_POLL_MS: &str = "TOON_JOB_POLL_MS";
/// Environment variable: the folder of the cartoon fonts (`resources/fonts` of the application).
pub const ENV_FONTS_DIR: &str = "TOON_FONTS_DIR";

/// The workspace folder: `--workspace` (a leading `~` is expanded), else `~/ToonCreator`; always
/// absolute.
///
/// # Errors
///
/// `Io` when the home folder is unknown or the current folder cannot be read.
pub fn workspace_dir(argument: Option<&Path>) -> Result<PathBuf, AppError> {
    let chosen = match argument {
        Some(path) => match path.to_str() {
            Some(text) => expand_home(text)?,
            None => path.to_owned(),
        },
        None => default_workspace_dir()?,
    };
    Ok(std::path::absolute(&chosen).unwrap_or(chosen))
}

/// `<workspace>/catalog.override.json`.
#[must_use]
pub fn catalog_override_path(workspace: &Path) -> PathBuf {
    workspace.join(CATALOG_OVERRIDE_FILE)
}

/// The renders end here: `RenderDone` and `RenderFailed` events.
pub type RenderEvents = UnboundedReceiver<EngineEvent>;

/// Opens the engine over the workspace, with the keys of the keychain (or of the environment, see
/// `TOON_SECRET_STORE`), the services at their real addresses (or the fake servers of
/// `TOON_*_BASE_URL`), and a sink that prints the progress on stderr.
///
/// # Errors
///
/// What [`Engine::open`] reports: `Conflict` when another instance uses the workspace, `Io` when
/// a file of the workspace cannot be used.
pub async fn open_engine(
    workspace: Option<&Path>,
) -> Result<(Arc<Engine>, RenderEvents), AppError> {
    let workspace_dir = workspace_dir(workspace)?;
    // The registry needs a model of the catalog to check the keys of fal.
    let (catalog, _) = Catalog::load_embedded(Some(&catalog_override_path(&workspace_dir)));
    let (sender, receiver) = unbounded_channel();
    // The local voice service needs no key: at the address of `TOON_VOIX_BASE_URL`, else the
    // default one. The engine puts the address of the settings (`providers.voix.baseUrl`) on top.
    let mut registry = default_registry_for(&catalog);
    register_voix(&mut registry, VoixConfig::from_env());
    let engine = Engine::open(EngineConfig {
        workspace_dir,
        secret_store: tc_secrets::from_env(),
        registry,
        event_sink: Arc::new(CliSink::new(sender)),
        catalog_override: None,
    })
    .await?;
    if let Some(fonts) = std::env::var_os(ENV_FONTS_DIR) {
        engine.set_fonts_dir(PathBuf::from(fonts));
    }
    if let Some(timing) = job_timing_from_env() {
        engine.set_job_timing(timing);
    }
    Ok((engine, receiver))
}

/// The polling interval of `TOON_JOB_POLL_MS`, when it is set to a positive number.
fn job_timing_from_env() -> Option<JobTiming> {
    poll_timing(&std::env::var(ENV_JOB_POLL_MS).ok()?)
}

/// The delays of the queue with `text` milliseconds between two polls (the other delays are the
/// specification's).
fn poll_timing(text: &str) -> Option<JobTiming> {
    let milliseconds: u64 = text.trim().parse().ok().filter(|ms| *ms > 0)?;
    let interval = Duration::from_millis(milliseconds);
    Some(JobTiming {
        poll_fast: interval,
        poll_slow: interval,
        ..JobTiming::default()
    })
}

/// Shows what the engine does on stderr, and hands the end of a render to the command that
/// waits for it.
pub struct CliSink {
    ends: UnboundedSender<EngineEvent>,
    shown: Mutex<Shown>,
}

/// What was already printed, so that a line is printed once.
#[derive(Default)]
struct Shown {
    jobs: HashMap<JobId, JobState>,
    render_phase: String,
    render_percent: i32,
}

impl CliSink {
    fn new(ends: UnboundedSender<EngineEvent>) -> Self {
        Self {
            ends,
            shown: Mutex::new(Shown::default()),
        }
    }
}

impl EventSink for CliSink {
    fn emit(&self, event: EngineEvent) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        match &event {
            EngineEvent::JobUpdated(job) => {
                if shown.jobs.insert(job.id, job.state) != Some(job.state) {
                    let detail = job
                        .error_message
                        .as_deref()
                        .map(|message| format!(": {message}"))
                        .unwrap_or_default();
                    progress(&format!(
                        "job {} {}/{}: {}{detail}",
                        job.capability, job.provider, job.model, job.state
                    ));
                }
            }
            EngineEvent::BudgetBlocked {
                cap,
                spent,
                reserved,
                estimate,
                ..
            } => progress(&format!(
                "budget: a generation of {} was refused (cap {}, spent {}, held {})",
                usd(*estimate),
                usd(*cap),
                usd(*spent),
                usd(*reserved)
            )),
            #[allow(clippy::cast_possible_truncation)]
            EngineEvent::RenderProgress {
                phase, progress: p, ..
            } => {
                let percent = (p * 100.0).round() as i32;
                // A line per phase, then one per ten percent.
                if shown.render_phase != *phase || percent >= shown.render_percent + 10 {
                    shown.render_phase.clone_from(phase);
                    shown.render_percent = percent;
                    progress(&format!("render {phase}: {percent}%"));
                }
            }
            EngineEvent::RenderDone { .. } | EngineEvent::RenderFailed { .. } => {
                // The receiver is gone when the command no longer waits: nothing to tell.
                let _ = self.ends.send(event);
            }
            EngineEvent::EpisodeUpdated { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_polling_interval_comes_from_a_positive_number_of_milliseconds() {
        let timing = poll_timing(" 25 ").unwrap();
        assert_eq!(timing.poll_fast, Duration::from_millis(25));
        assert_eq!(timing.poll_slow, Duration::from_millis(25));
        // The rest is the specification.
        assert_eq!(timing.max_attempts, JobTiming::default().max_attempts);
        assert!(poll_timing("0").is_none());
        assert!(poll_timing("fast").is_none());
        assert!(poll_timing("").is_none());
    }

    #[test]
    fn the_workspace_is_an_absolute_path() {
        let dir = workspace_dir(Some(Path::new("some/where"))).unwrap();
        assert!(dir.is_absolute());
        assert!(dir.ends_with("some/where"));
        let explicit = workspace_dir(Some(Path::new("/srv/toon"))).unwrap();
        assert_eq!(explicit, Path::new("/srv/toon"));
    }
}
