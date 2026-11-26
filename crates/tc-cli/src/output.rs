//! What a command returns and how it is printed: readable text by default, JSON with `--json`.
//!
//! Results go to stdout, progress and errors to stderr, so that `toon --json … > result.json`
//! stays clean. Amounts are printed by [`usd`] (a dollar amount with the precision of the
//! catalog), and are plain integers of micro-dollars in JSON, like everywhere in the engine.

use std::io::Write;

use serde::Serialize;
use serde_json::Value;
use tc_domain::UsdMicros;
use tc_engine::AppError;

use crate::error::{CliError, EXIT_OK};

/// The result of a command.
#[derive(Debug)]
pub struct Outcome {
    /// The exit code (`0` unless the command reports a problem it still describes).
    pub code: u8,
    /// What `--json` prints.
    pub json: Value,
    /// What the default mode prints.
    pub text: String,
}

impl Outcome {
    /// A success.
    #[must_use]
    pub fn ok(json: Value, text: impl Into<String>) -> Self {
        Self {
            code: EXIT_OK,
            json,
            text: text.into(),
        }
    }

    /// A result that is described like a success but ends with `code`.
    #[must_use]
    pub fn with_code(code: u8, json: Value, text: impl Into<String>) -> Self {
        Self {
            code,
            json,
            text: text.into(),
        }
    }
}

/// `value` as JSON.
///
/// # Errors
///
/// `Internal`: the values printed here always serialize.
pub fn to_json(value: &impl Serialize) -> Result<Value, CliError> {
    serde_json::to_value(value).map_err(|error| {
        CliError::App(AppError::internal(format!(
            "the result cannot be printed: {error}"
        )))
    })
}

/// Prints a result on stdout.
pub fn print_outcome(outcome: &Outcome, json: bool) {
    if json {
        write_stdout(&serde_json::to_string_pretty(&outcome.json).unwrap_or_default());
    } else {
        write_stdout(outcome.text.trim_end());
    }
}

/// Prints an error: the message on stderr, and with `--json` the error as JSON on stdout.
pub fn print_error(error: &CliError, json: bool) {
    write_stderr(&format!("error: {}", error.message()));
    if json {
        write_stdout(&serde_json::to_string_pretty(&error.to_json()).unwrap_or_default());
    }
}

/// A line of progress on stderr.
pub fn progress(line: &str) {
    write_stderr(line);
}

fn write_stdout(text: &str) {
    // A closed pipe (`toon … | head`) is not worth a panic.
    let _ = writeln!(std::io::stdout().lock(), "{text}");
}

fn write_stderr(text: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{text}");
}

/// `$0.08`, `$0.0123`, `$25.00`: dollars with at least two and at most six decimals.
#[must_use]
pub fn usd(amount: UsdMicros) -> String {
    let micros = amount.micros();
    let sign = if micros < 0 { "-" } else { "" };
    let magnitude = micros.unsigned_abs();
    let (dollars, fraction) = (magnitude / 1_000_000, magnitude % 1_000_000);
    let mut decimals = format!("{fraction:06}");
    while decimals.len() > 2 && decimals.ends_with('0') {
        decimals.pop();
    }
    format!("{sign}${dollars}.{decimals}")
}

/// Left-aligns `rows` in columns (the last column is not padded). Used for the tables.
#[must_use]
pub fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut text = String::new();
    for row in rows {
        let mut line = String::new();
        for (column, cell) in row.iter().enumerate() {
            if column > 0 {
                line.push_str("  ");
            }
            line.push_str(cell);
            if column + 1 < row.len() {
                let pad = widths[column].saturating_sub(cell.chars().count());
                line.push_str(&" ".repeat(pad));
            }
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_keep_the_precision_of_the_prices() {
        assert_eq!(usd(UsdMicros::new(80_000)), "$0.08");
        assert_eq!(usd(UsdMicros::new(12_300)), "$0.0123");
        assert_eq!(usd(UsdMicros::from_dollars(25)), "$25.00");
        assert_eq!(usd(UsdMicros::new(1)), "$0.000001");
        assert_eq!(usd(UsdMicros::ZERO), "$0.00");
        assert_eq!(usd(UsdMicros::new(-1_500_000)), "-$1.50");
        assert_eq!(usd(UsdMicros::new(i64::MIN)), "-$9223372036854.775808");
    }

    #[test]
    fn a_table_aligns_its_columns_and_never_pads_the_last_one() {
        let rows = vec![
            vec!["A".to_owned(), "LONGER".to_owned(), "x".to_owned()],
            vec!["BBB".to_owned(), "c".to_owned(), String::new()],
        ];
        assert_eq!(table(&rows), "A    LONGER  x\nBBB  c\n");
    }
}
