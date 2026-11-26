//! The command line (contracts/cli.md).

use std::path::PathBuf;
use std::str::FromStr;

use clap::{Parser, Subcommand, ValueEnum};
use tc_domain::{Capability, EpisodeId, SeriesId};

/// Drives Toon Creator without the interface: checks the installation, lists the model catalog,
/// estimates, renders and runs the pipeline of an episode.
///
/// Exit codes: 0 success, 1 usage error, 2 business error (validation, budget, locked step),
/// 3 provider error, 4 ffmpeg missing or failing.
///
/// For tests and development, `TOON_FAL_BASE_URL`, `TOON_OPENROUTER_BASE_URL` and
/// `TOON_ELEVENLABS_BASE_URL` point a service at a fake server; `TOON_SECRET_STORE=memory` keeps
/// the API keys in memory (read from `TOON_TEST_KEY_<PROVIDER>`); `TOON_JOB_POLL_MS` shortens the
/// polling interval of the generations; `TOON_FONTS_DIR` is the folder of the cartoon fonts.
#[derive(Debug, Parser)]
#[command(name = "toon", version, about, max_term_width = 100)]
pub struct Cli {
    /// The workspace folder (default: `~/ToonCreator`).
    #[arg(long, global = true, value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// Print machine-readable JSON instead of text (amounts are micro-dollars).
    #[arg(long, global = true)]
    pub json: bool,

    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// The commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check ffmpeg/ffprobe (version 6 or newer, libass), the keychain and the workspace.
    Doctor,

    /// Inspect the model catalog.
    #[command(subcommand)]
    Catalog(CatalogCommand),

    /// Show what the rest of an episode will cost, step by step.
    Estimate {
        /// The series of the episode.
        series_id: SeriesId,
        /// The episode.
        episode_id: EpisodeId,
    },

    /// Assemble and encode an episode from its active takes. Calls no service.
    Render {
        /// The series of the episode.
        series_id: SeriesId,
        /// The episode.
        episode_id: EpisodeId,
        /// Make the small, fast preview (`render/preview.mp4`) instead of the export.
        #[arg(long)]
        preview: bool,
        /// Copy the video there (an export also keeps its folder: video, cover, publication).
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },

    /// Show what an episode cost.
    Ledger {
        /// The episode (its series is found in the workspace).
        episode_id: EpisodeId,
    },

    /// Advance the pipeline of an episode up to a step, stopping at the pauses.
    Run {
        /// The series of the episode.
        series_id: SeriesId,
        /// The episode.
        episode_id: EpisodeId,
        /// The step to reach.
        #[arg(long, value_enum)]
        until: Until,
        /// Pass the pauses: validate the script, and confirm the cost of the video step.
        #[arg(long)]
        yes: bool,
        /// Give up after this many seconds (the generations keep their state: run again).
        #[arg(long, default_value_t = 1800, value_name = "SECONDS")]
        timeout: u64,
    },
}

/// `toon catalog …`.
#[derive(Debug, Subcommand)]
pub enum CatalogCommand {
    /// Validate a catalog file and list the entries that would be ignored (exit 2 if any).
    /// Without a file: the embedded catalog and the override of the workspace.
    Check {
        /// The file to validate.
        file: Option<PathBuf>,
    },
    /// List the models and their prices.
    List {
        /// Only the models of this step (Text, Image, Video, Voice, LipSync, Music, Sfx).
        #[arg(long, value_parser = parse_capability, value_name = "CAP")]
        capability: Option<Capability>,
    },
}

/// The steps `toon run` can stop at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Until {
    /// The script is written (stage `ScriptDraft`).
    Script,
    /// The voices and key images of every shot are there (the script is validated).
    Storyboard,
    /// Every shot has its final video (stage `Assembly`).
    Video,
}

impl Until {
    /// The name on the command line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Storyboard => "storyboard",
            Self::Video => "video",
        }
    }
}

/// A capability by name, whatever its case (`video`, `LipSync`, `lipsync`).
fn parse_capability(text: &str) -> Result<Capability, String> {
    if let Ok(capability) = Capability::from_str(text) {
        return Ok(capability);
    }
    Capability::ALL
        .into_iter()
        .find(|capability| capability.as_str().eq_ignore_ascii_case(text))
        .ok_or_else(|| {
            format!(
                "`{text}` is not a step (expected one of {})",
                Capability::ALL.map(Capability::as_str).join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_capability_is_found_whatever_its_case() {
        assert_eq!(parse_capability("Video"), Ok(Capability::Video));
        assert_eq!(parse_capability("lipsync"), Ok(Capability::LipSync));
        assert_eq!(parse_capability("SFX"), Ok(Capability::Sfx));
        assert!(parse_capability("teleport").is_err());
    }

    #[test]
    fn the_global_options_can_come_after_the_command() {
        let cli =
            Cli::try_parse_from(["toon", "doctor", "--json", "--workspace", "/tmp/w"]).unwrap();
        assert!(cli.json);
        assert_eq!(
            cli.workspace.as_deref(),
            Some(std::path::Path::new("/tmp/w"))
        );
    }
}
