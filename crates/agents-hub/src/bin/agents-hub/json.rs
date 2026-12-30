//! Shared JSON encoding and stdout output helpers.

use std::io::Write;

use serde::Serialize;

use crate::error::CliError;

/// Serializes `value` as pretty JSON for terminal output.
pub fn to_json<T: Serialize>(value: &T) -> Result<String, CliError> {
    serde_json::to_string_pretty(value).map_err(|_| CliError::Output)
}

/// Writes `text` followed by a newline to stdout.
pub fn write_line(text: &str) -> Result<(), CliError> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush())
        .map_err(|_| CliError::Output)
}

/// Writes `text` to stdout and flushes it immediately.
pub fn write_fragment(text: &str) -> Result<(), CliError> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|_| CliError::Output)
}
