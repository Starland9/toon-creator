//! One module per command. Each takes what it needs from the command line and returns an
//! [`Outcome`] (or the error that gives the exit code).

use crate::cli::{CatalogCommand, Cli, Command};
use crate::error::CliError;
use crate::output::Outcome;

mod catalog;
mod doctor;
mod estimate;
mod ledger;
mod render;
mod run;

/// Runs the command the user asked for.
pub async fn dispatch(cli: &Cli) -> Result<Outcome, CliError> {
    let workspace = cli.workspace.as_deref();
    match &cli.command {
        Command::Doctor => doctor::run(workspace).await,
        Command::Catalog(CatalogCommand::Check { file }) => {
            catalog::check(workspace, file.as_deref())
        }
        Command::Catalog(CatalogCommand::List { capability }) => {
            catalog::list(workspace, *capability)
        }
        Command::Estimate {
            series_id,
            episode_id,
        } => estimate::run(workspace, *series_id, *episode_id).await,
        Command::Render {
            series_id,
            episode_id,
            preview,
            out,
        } => render::run(workspace, *series_id, *episode_id, *preview, out.as_deref()).await,
        Command::Ledger { episode_id } => ledger::run(workspace, *episode_id).await,
        Command::Run {
            series_id,
            episode_id,
            until,
            yes,
            timeout,
        } => {
            run::run(
                workspace,
                run::Request {
                    series_id: *series_id,
                    episode_id: *episode_id,
                    until: *until,
                    yes: *yes,
                    timeout: std::time::Duration::from_secs(*timeout),
                },
            )
            .await
        }
    }
}
