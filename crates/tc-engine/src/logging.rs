//! Logging: the `tracing` setup shared by the desktop shell and the CLI (T068).
//!
//! * A **daily rotating file**, `<workspace>/logs/toon-creator.log.<date>`, written by a
//!   background thread (the app never waits for the disk). At most [`MAX_LOG_FILES`] files are
//!   kept: the oldest are deleted when logging starts and at each rotation.
//! * The **terminal** (stderr), compact format.
//! * One **filter**: `RUST_LOG` when set, [`DEFAULT_FILTER`] otherwise.
//!
//! **Every line is redacted before it is written** (constitution II): both the file and the
//! terminal go through [`RedactingMakeWriter`], which masks the registered API keys and the
//! key-like patterns (`Authorization` headers, `key=` parameters...) with
//! [`tc_providers::redact::redact`]. It sits *behind* the formatter, so it also covers fields,
//! error messages and anything a dependency logs. Colours are off on the terminal on purpose:
//! escape codes around a field name would hide `key=value` from the patterns.
//!
//! The global subscriber can be installed once per process: [`init_logging`] does that (the second
//! call returns an error instead of panicking). [`build_dispatch`] builds the same setup without
//! installing it, for tests that use [`tracing::dispatcher::with_default`].

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use tc_providers::redact::redact;
use tracing::{Dispatch, Metadata};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::{self, MakeWriter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, Registry};

use crate::error::{AppError, AppErrorKind};

/// The filter used when `RUST_LOG` is not set: `info` for everything, `debug` for our own crates
/// (`tc_engine`, `tc_providers`, `tc_store`...).
pub const DEFAULT_FILTER: &str = "info,tc_=debug";

/// Start of the name of the log files: `toon-creator.log.2026-11-26`.
pub const LOG_FILE_PREFIX: &str = "toon-creator.log";

/// Number of daily log files kept in the logs folder.
pub const MAX_LOG_FILES: usize = 14;

/// Set once the global subscriber is ours: a second [`init_logging`] is refused up front, before
/// it opens any file.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Keeps the log file writer alive. Hold it for the whole life of the process: dropping it
/// flushes what is pending and stops the writer thread, after which the file no longer receives
/// anything.
#[must_use = "dropping the guard stops the log file writer"]
#[derive(Debug)]
pub struct LoggingGuard {
    _file: WorkerGuard,
}

/// Installs the global `tracing` subscriber: a daily rotating file in `logs_dir` (normally
/// `Engine::logs_dir()`) and the terminal, all lines redacted.
///
/// `level_env` is the value of `RUST_LOG` (`None` when unset, e.g.
/// `std::env::var("RUST_LOG").ok().as_deref()`). A blank value means the default; a value that
/// does not parse falls back to the default and a warning says so in the log.
///
/// # Errors
///
/// * `Io` when the log file cannot be opened.
/// * `Internal` when logging is already initialised: the global subscriber can only be set once
///   per process, so the second call changes nothing (and creates no file).
pub fn init_logging(logs_dir: &Path, level_env: Option<&str>) -> Result<LoggingGuard, AppError> {
    if INSTALLED.load(Ordering::SeqCst) {
        return Err(already_initialised());
    }
    let (dispatch, guard) = build_dispatch(logs_dir, level_env)?;
    dispatch.try_init().map_err(|_| already_initialised())?;
    INSTALLED.store(true, Ordering::SeqCst);
    Ok(guard)
}

/// Builds the subscriber of [`init_logging`] without installing it. Run code under it with
/// [`tracing::dispatcher::with_default`]; drop the guard to flush the file.
///
/// # Errors
///
/// `Io` when the log file cannot be opened.
pub fn build_dispatch(
    logs_dir: &Path,
    level_env: Option<&str>,
) -> Result<(Dispatch, LoggingGuard), AppError> {
    let (filter, filter_warning) = parse_filter(level_env);
    // The appender prunes old files at start-up: the folder must exist first, or it prints
    // "Error reading the log directory" on a fresh workspace.
    std::fs::create_dir_all(logs_dir).map_err(|error| {
        AppError::new(
            AppErrorKind::Io,
            format!("cannot create {}: {error}", logs_dir.display()),
            "errors.io",
        )
        .with_param("path", logs_dir.display().to_string())
    })?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(logs_dir)
        .map_err(|error| {
            AppError::new(
                AppErrorKind::Io,
                format!(
                    "cannot open the log file in {}: {error}",
                    logs_dir.display()
                ),
                "errors.io",
            )
            .with_param("path", logs_dir.display().to_string())
        })?;
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let dispatch = assemble(file_writer, io::stderr, filter);
    if let Some(warning) = filter_warning {
        tracing::dispatcher::with_default(&dispatch, || tracing::warn!("{warning}"));
    }
    Ok((dispatch, LoggingGuard { _file: guard }))
}

/// The subscriber: the filter, the file layer and the stderr layer, each behind the redaction.
fn assemble<F, E>(file_writer: F, stderr_writer: E, filter: EnvFilter) -> Dispatch
where
    F: for<'w> MakeWriter<'w> + Send + Sync + 'static,
    E: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_writer(RedactingMakeWriter::new(file_writer));
    let stderr_layer = fmt::layer()
        .compact()
        .with_ansi(false)
        .with_writer(RedactingMakeWriter::new(stderr_writer));
    Dispatch::new(
        Registry::default()
            .with(filter)
            .with(file_layer.boxed())
            .with(stderr_layer.boxed()),
    )
}

/// The filter for `level_env`, and what to warn about when it had to be replaced.
fn parse_filter(level_env: Option<&str>) -> (EnvFilter, Option<String>) {
    let default = || EnvFilter::new(DEFAULT_FILTER);
    match level_env.map(str::trim) {
        None | Some("") => (default(), None),
        Some(spec) => match EnvFilter::try_new(spec) {
            Ok(filter) => (filter, None),
            Err(error) => (
                default(),
                Some(format!(
                    "invalid log filter {spec:?} ({error}); using the default {DEFAULT_FILTER:?}"
                )),
            ),
        },
    }
}

fn already_initialised() -> AppError {
    AppError::internal("logging is already initialised: the global subscriber is set once")
}

// ------------------------------------------------------------------------------- redaction

/// A [`MakeWriter`] whose writers mask the secrets of every line before passing it to `inner`.
#[derive(Debug, Clone)]
pub struct RedactingMakeWriter<M> {
    inner: M,
}

impl<M> RedactingMakeWriter<M> {
    /// Wraps `inner`.
    pub fn new(inner: M) -> Self {
        Self { inner }
    }
}

impl<'a, M> MakeWriter<'a> for RedactingMakeWriter<M>
where
    M: MakeWriter<'a>,
{
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter::new(self.inner.make_writer())
    }

    fn make_writer_for(&'a self, meta: &Metadata<'_>) -> Self::Writer {
        RedactingWriter::new(self.inner.make_writer_for(meta))
    }
}

/// Writer that holds back each line until it is complete, then writes it redacted. A secret
/// split across two `write` calls is therefore still caught, and a partial last line is written
/// (redacted) on `flush` or when the writer is dropped.
#[derive(Debug)]
pub struct RedactingWriter<W: Write> {
    inner: W,
    /// Bytes received and not yet written: complete lines are written right away, so this holds
    /// at most one partial line.
    pending: Vec<u8>,
}

impl<W: Write> RedactingWriter<W> {
    /// Wraps `inner`.
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            pending: Vec::new(),
        }
    }

    /// Writes the first `len` pending bytes, redacted, in one call.
    fn write_pending(&mut self, len: usize) -> io::Result<()> {
        if len == 0 {
            return Ok(());
        }
        let chunk: Vec<u8> = self.pending.drain(..len).collect();
        // Log lines are UTF-8; anything else is replaced rather than written unmasked.
        let redacted = redact(&String::from_utf8_lossy(&chunk));
        self.inner.write_all(redacted.as_bytes())
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buf);
        // A newline byte never occurs inside a multi-byte UTF-8 character: cutting after the
        // last one never splits a character.
        if let Some(last_newline) = self.pending.iter().rposition(|&byte| byte == b'\n') {
            self.write_pending(last_newline + 1)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.write_pending(self.pending.len())?;
        self.inner.flush()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        // Nothing can be reported from here; the line is best effort.
        let _ = self.write_pending(self.pending.len());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tc_providers::redact::register_secret;

    use super::*;

    /// An in-memory sink that is also a [`MakeWriter`] (cloning shares the buffer).
    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);

    impl SharedBuf {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for SharedBuf {
        type Writer = SharedBuf;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    #[test]
    fn a_secret_split_across_two_writes_is_still_masked() {
        let sink = SharedBuf::default();
        let mut writer = RedactingWriter::new(sink.clone());
        writer.write_all(b"Authorization: Bear").unwrap();
        writer
            .write_all(b"er sk-or-v1-splitsecret0123456789ab")
            .unwrap();
        writer
            .write_all(b"cdef0123456789 end\nnext line\n")
            .unwrap();
        drop(writer);

        let text = sink.text();
        assert!(text.contains("[REDACTED]"), "{text}");
        assert!(!text.contains("splitsecret"), "{text}");
        assert!(text.contains("next line\n"), "{text}");
    }

    #[test]
    fn a_partial_last_line_is_written_redacted_on_flush_and_on_drop() {
        register_secret("unit-test-registered-secret-42");

        let sink = SharedBuf::default();
        let mut writer = RedactingWriter::new(sink.clone());
        writer
            .write_all(b"no newline unit-test-registered-secret-42")
            .unwrap();
        assert_eq!(sink.text(), "", "an unfinished line is held back");
        writer.flush().unwrap();
        assert_eq!(sink.text(), "no newline [REDACTED]");

        let sink = SharedBuf::default();
        let mut writer = RedactingWriter::new(sink.clone());
        writer
            .write_all(b"tail unit-test-registered-secret-42")
            .unwrap();
        drop(writer);
        assert_eq!(sink.text(), "tail [REDACTED]");
    }

    #[test]
    fn multi_byte_text_survives_redaction() {
        let sink = SharedBuf::default();
        let mut writer = RedactingWriter::new(sink.clone());
        writer
            .write_all("épisode « Le téléphone rose » 🎬\n".as_bytes())
            .unwrap();
        drop(writer);
        assert_eq!(sink.text(), "épisode « Le téléphone rose » 🎬\n");
    }

    #[test]
    fn the_file_and_the_terminal_both_redact() {
        register_secret("unit-test-layer-secret-77");
        let file = SharedBuf::default();
        let terminal = SharedBuf::default();
        let dispatch = assemble(file.clone(), terminal.clone(), EnvFilter::new("info"));

        tracing::dispatcher::with_default(&dispatch, || {
            tracing::info!("message with unit-test-layer-secret-77 inside");
            tracing::error!(token = "unit-test-layer-secret-77", "field");
            tracing::warn!("Authorization: Bearer sk-or-v1-layerbearer0123456789abcdef0123");
        });

        for (name, sink) in [("file", &file), ("terminal", &terminal)] {
            let text = sink.text();
            assert!(text.contains("[REDACTED]"), "{name}: {text}");
            assert!(
                !text.contains("unit-test-layer-secret-77"),
                "{name}: {text}"
            );
            assert!(!text.contains("layerbearer"), "{name}: {text}");
            assert!(text.contains("message with"), "{name}: {text}");
        }
    }

    #[test]
    fn the_guard_can_live_in_the_shell_state() {
        // `tauri::Manager::manage` needs `Send + Sync + 'static`.
        fn assert_state<T: Send + Sync + 'static>() {}
        assert_state::<LoggingGuard>();
    }

    #[test]
    fn the_terminal_output_has_no_colour_codes() {
        let terminal = SharedBuf::default();
        let dispatch = assemble(
            SharedBuf::default(),
            terminal.clone(),
            EnvFilter::new("info"),
        );
        tracing::dispatcher::with_default(&dispatch, || tracing::info!(key = "v", "plain"));
        assert!(!terminal.text().contains('\u{1b}'), "{:?}", terminal.text());
    }
}
