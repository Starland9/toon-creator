//! Library half of the `toon` command line for Toon Creator.
//!
//! The CLI drives the core without the GUI (doctor, catalog, estimate, render, ledger, run) for
//! automation and end-to-end tests (contracts/cli.md). The commands live in [`commands`] so they
//! can be unit tested; the `toon` binary in `main.rs` only parses the arguments and calls
//! [`run`].
//!
//! * [`cli`]: the arguments (clap).
//! * [`error`]: [`CliError`] and the exit codes `0`..`4`.
//! * [`output`]: [`Outcome`], and the text and JSON printing (results on stdout, progress and
//!   errors on stderr).
//! * `session`: the workspace folder and the engine over it.

pub mod cli;
mod commands;
pub mod error;
pub mod output;
pub mod session;

pub use cli::Cli;
pub use error::CliError;
pub use output::Outcome;

/// Runs the command and prints its result; the exit code of the process.
pub async fn run(cli: Cli) -> u8 {
    let json = cli.json;
    match commands::dispatch(&cli).await {
        Ok(outcome) => {
            output::print_outcome(&outcome, json);
            outcome.code
        }
        Err(error) => {
            output::print_error(&error, json);
            error.exit_code()
        }
    }
}
