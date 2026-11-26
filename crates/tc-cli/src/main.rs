//! `toon`: command line entry point of Toon Creator.

use std::process::ExitCode;

use clap::Parser;
use tc_cli::Cli;
use tc_cli::error::{EXIT_OK, EXIT_USAGE};
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    // `--help` and `--version` are successes; any other refusal of the arguments is a usage
    // error (clap would exit with 2, which the contract keeps for business errors).
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = if error.use_stderr() {
                EXIT_USAGE
            } else {
                EXIT_OK
            };
            // Nothing sensible to do when stdout or stderr is closed.
            let _ = error.print();
            return ExitCode::from(code);
        }
    };

    // Logs go to stderr (never to stdout, which carries the result); `RUST_LOG` changes them.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .try_init();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: cannot start the async runtime: {error}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let code = runtime.block_on(tc_cli::run(cli));
    // Dropping the runtime ends the tasks that still hold the engine, which releases the lock of
    // the workspace before the process exits.
    drop(runtime);
    ExitCode::from(code)
}
