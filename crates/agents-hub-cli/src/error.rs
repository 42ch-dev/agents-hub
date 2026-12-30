//! Sanitized CLI error mapping and exit codes.

use std::fmt;

use agents_hub::Refused;

use crate::redact::redact_text;

/// A CLI failure with a stable exit code and sanitized rendering.
#[derive(Debug)]
pub enum CliError {
    /// Invalid arguments; exits with code 2.
    Usage(String),
    /// Kernel refusal mapped to a sanitized one-line error; exits with code 1.
    Refused(Refused),
    /// The turn was cancelled; exits with code 130.
    Cancelled,
    /// Output could not be written; exits with code 1.
    Output,
}

impl CliError {
    /// Builds a usage error whose message contains no raw argv tokens.
    pub fn usage(message: impl Into<String>) -> Self {
        Self::Usage(message.into())
    }

    /// Process exit code for this failure.
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) => 2,
            Self::Refused(_) | Self::Output => 1,
            Self::Cancelled => 130,
        }
    }

    /// Renders a one-line message suitable for stderr.
    pub fn render(&self) -> String {
        match self {
            Self::Usage(message) => format!("usage error: {message}"),
            Self::Refused(error) => refusal_line(error),
            Self::Cancelled => "cancelled".to_owned(),
            Self::Output => "failed to write output".to_owned(),
        }
    }
}

impl From<Refused> for CliError {
    fn from(error: Refused) -> Self {
        Self::Refused(error)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.render())
    }
}

/// Renders a refusal using only its code, message and optional diagnostic codes.
pub fn refusal_line(error: &Refused) -> String {
    let mut line = format!("{}: {}", error.code.as_str(), error.message);
    let mut details = Vec::new();
    if let Some(stage) = error.stage() {
        details.push(format!("stage={}", stage.as_str()));
    }
    if let Some(exit_code) = error.exit_code() {
        details.push(format!("exit_code={exit_code}"));
    }
    if let Some(protocol_code) = error.protocol_code() {
        details.push(format!("protocol_code={protocol_code}"));
    }
    if !details.is_empty() {
        line.push_str(&format!(" ({})", details.join(", ")));
    }
    redact_text(&line)
}

/// Renders a refusal as a sanitized JSON object with stable diagnostic fields.
pub fn refusal_json(error: &Refused) -> serde_json::Value {
    let mut object = serde_json::Map::new();
    object.insert(
        "code".to_owned(),
        serde_json::Value::String(error.code.as_str().to_owned()),
    );
    object.insert(
        "message".to_owned(),
        serde_json::Value::String(redact_text(&error.message)),
    );
    if let Some(stage) = error.stage() {
        object.insert(
            "stage".to_owned(),
            serde_json::Value::String(stage.as_str().to_owned()),
        );
    }
    if let Some(exit_code) = error.exit_code() {
        object.insert("exitCode".to_owned(), serde_json::Value::from(exit_code));
    }
    if let Some(protocol_code) = error.protocol_code() {
        object.insert(
            "protocolCode".to_owned(),
            serde_json::Value::from(protocol_code),
        );
    }
    serde_json::Value::Object(object)
}
