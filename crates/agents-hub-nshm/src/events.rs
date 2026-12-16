//! Exact, sanitized structured events crossing the NSHM boundary.

use std::collections::BTreeSet;

use agents_hub_core::TurnFrame;
use nsh_core::element::{JsHost, JsIn, JsOwned, JsValue, PropEnum, PropError, TsTypes};
#[cfg(test)]
use serde_json::json;
use serde_json::{Map, Value};

pub(crate) const MAX_STRING_BYTES: usize = 64 * 1024;
pub(crate) const MAX_TOOL_INPUT_BYTES: usize = 256 * 1024;
pub(crate) const MAX_FRAMES_PER_TURN: usize = 8192;
pub(crate) const MAX_BYTES_PER_TURN: usize = 64 * 1024 * 1024;

/// One ordered, allowlisted event delivered for a turn.
#[derive(Debug, Clone, PartialEq)]
pub enum FrameView {
    /// User-visible text.
    Text {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Incremental text.
        delta: String,
    },
    /// Reasoning text.
    Thought {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Incremental reasoning text.
        delta: String,
    },
    /// A tool invocation.
    ToolCall {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Caller-visible call identifier.
        id: String,
        /// Allowlisted tool name.
        name: String,
        /// Sanitized structured tool input.
        input: Value,
    },
    /// New output from an existing tool call.
    ToolCallUpdate {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Identifier of the original call.
        id: String,
        /// Sanitized tool output.
        output: String,
    },
    /// A fixed kernel status.
    Status {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Fixed status vocabulary.
        message: StatusMessage,
    },
}

impl FrameView {
    /// The sequence assigned once at the Rust mapping boundary.
    #[must_use]
    pub fn seq(&self) -> u64 {
        match self {
            Self::Text { seq, .. }
            | Self::Thought { seq, .. }
            | Self::ToolCall { seq, .. }
            | Self::ToolCallUpdate { seq, .. }
            | Self::Status { seq, .. } => *seq,
        }
    }

    /// Approximate memory cost charged against the per-turn event budget.
    pub(crate) fn budget_bytes(&self) -> usize {
        match self {
            Self::Text { delta, .. } | Self::Thought { delta, .. } => delta.len(),
            Self::ToolCall { id, name, input, .. } => {
                id.len().saturating_add(name.len()).saturating_add(value_bytes(input))
            }
            Self::ToolCallUpdate { id, output, .. } => {
                id.len().saturating_add(output.len())
            }
            Self::Status { .. } => 8,
        }
    }
}

fn value_bytes(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 8,
        Value::Number(_) => 16,
        Value::String(text) => text.len(),
        Value::Array(items) => items
            .iter()
            .fold(2, |total, item| total.saturating_add(value_bytes(item))),
        Value::Object(entries) => entries.iter().fold(2, |total, (key, item)| {
            total
                .saturating_add(key.len())
                .saturating_add(value_bytes(item))
        }),
    }
}

/// Fixed status vocabulary permitted to cross the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusMessage {
    /// The turn is starting.
    Starting,
    /// The turn is running.
    Running,
    /// The turn is cancelling.
    Cancelling,
    /// The turn completed.
    Completed,
    /// The turn failed.
    Failed,
}

impl PropEnum for StatusMessage {
    fn js_name(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

impl JsValue for StatusMessage {
    fn ts_type(_types: &mut TsTypes) -> String {
        "\"starting\" | \"running\" | \"cancelling\" | \"completed\" | \"failed\"".to_owned()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let value = value
            .as_string()
            .ok_or_else(|| value.expected("a status"))?;
        match value.as_str() {
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "cancelling" => Ok(Self::Cancelling),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            _ => Err(PropError("expected a fixed kernel status".to_owned())),
        }
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.new_string(self.js_name())?))
    }
}

impl FrameView {
    fn write<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let owned = JsOwned::new(host, host.new_object()?);
        let object = owned.get().raw();
        host.set_field(object, "seq", self.seq().to_js(host)?.into_raw())?;
        match self {
            Self::Text { delta, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("text")?).into_raw(),
                )?;
                host.set_field(object, "delta", delta.to_js(host)?.into_raw())?;
            }
            Self::Thought { delta, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("thought")?).into_raw(),
                )?;
                host.set_field(object, "delta", delta.to_js(host)?.into_raw())?;
            }
            Self::ToolCall {
                id, name, input, ..
            } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("tool_call")?).into_raw(),
                )?;
                host.set_field(object, "id", id.to_js(host)?.into_raw())?;
                host.set_field(object, "name", name.to_js(host)?.into_raw())?;
                host.set_field(object, "input", input.to_js(host)?.into_raw())?;
            }
            Self::ToolCallUpdate { id, output, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("tool_call_update")?).into_raw(),
                )?;
                host.set_field(object, "id", id.to_js(host)?.into_raw())?;
                host.set_field(object, "output", output.to_js(host)?.into_raw())?;
            }
            Self::Status { message, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("status")?).into_raw(),
                )?;
                host.set_field(object, "message", message.to_js(host)?.into_raw())?;
            }
        }
        Ok(owned)
    }
}

impl JsValue for FrameView {
    fn ts_type(types: &mut TsTypes) -> String {
        types.declare("FrameView", |types| {
            let common = "  seq: number;\n";
            format!(
                "export type FrameView =\n  | {{ kind: \"text\";\n{common}  delta: string; }}\n  | {{ kind: \"thought\";\n{common}  delta: string; }}\n  | {{ kind: \"tool_call\";\n{common}  id: string;\n  name: string;\n  input: {}; }}\n  | {{ kind: \"tool_call_update\";\n{common}  id: string;\n  output: string; }}\n  | {{ kind: \"status\";\n{common}  message: {}; }}",
                Value::ts_type(types),
                StatusMessage::ts_type(types),
            )
        })
    }

    fn from_js(_value: JsIn<'_>) -> Result<Self, PropError> {
        Err(PropError("FrameView is output-only".to_owned()))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        self.write(host)
    }
}

/// Per-turn ordering, tool-call identity and sequence assignment.
#[derive(Debug, Default)]
pub(crate) struct EventMapper {
    sequence: u64,
    tool_calls: BTreeSet<String>,
}

impl EventMapper {
    /// Maps one driver frame, substituting fixed status for unsafe input.
    pub(crate) fn map(&mut self, frame: TurnFrame) -> FrameView {
        self.sequence = self.sequence.saturating_add(1);
        let seq = self.sequence;
        match frame {
            TurnFrame::Text { delta } => match sanitize_string(delta) {
                Some(delta) => FrameView::Text { seq, delta },
                None => failed(seq),
            },
            TurnFrame::Thought { delta } => match sanitize_string(delta) {
                Some(delta) => FrameView::Thought { seq, delta },
                None => failed(seq),
            },
            TurnFrame::ToolCall { id, name, input } => {
                let Some(id) = sanitize_string(id) else {
                    return failed(seq);
                };
                let name = sanitize_tool_name(&name);
                match sanitize_input(input) {
                    Some(input) => {
                        self.tool_calls.insert(id.clone());
                        FrameView::ToolCall {
                            seq,
                            id,
                            name: name.to_owned(),
                            input,
                        }
                    }
                    None => failed(seq),
                }
            }
            TurnFrame::ToolCallUpdate { id, output } => {
                let Some(id) = sanitize_string(id) else {
                    return failed(seq);
                };
                if !self.tool_calls.contains(&id) {
                    return FrameView::Status {
                        seq,
                        message: StatusMessage::Failed,
                    };
                }
                match sanitize_string(output) {
                    Some(output) => FrameView::ToolCallUpdate { seq, id, output },
                    None => failed(seq),
                }
            }
            TurnFrame::Status { message } => {
                let message = match message.as_str() {
                    "starting" => StatusMessage::Starting,
                    "running" => StatusMessage::Running,
                    "cancelling" => StatusMessage::Cancelling,
                    "completed" => StatusMessage::Completed,
                    "failed" => StatusMessage::Failed,
                    _ => return failed(seq),
                };
                FrameView::Status { seq, message }
            }
        }
    }
}

fn failed(seq: u64) -> FrameView {
    FrameView::Status {
        seq,
        message: StatusMessage::Failed,
    }
}

fn sanitize_tool_name(name: &str) -> &'static str {
    match name {
        "read" => "read",
        "write" => "write",
        "edit" => "edit",
        "bash" => "bash",
        "glob" => "glob",
        "grep" => "grep",
        "web_search" => "web_search",
        "web_fetch" => "web_fetch",
        "task" => "task",
        _ => "tool",
    }
}

fn sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "password",
        "authorization",
        "path",
        "cwd",
        "env",
        "api_key",
        "apikey",
        "secret",
        "command",
        "cmd",
        "shell",
        "argv",
        "executable",
    ]
    .contains(&key.as_str())
        || key.ends_with("_key")
        || key.contains("token")
        || key.contains("secret")
}

fn sanitize_input(input: Value) -> Option<Value> {
    if serde_json::to_vec(&input).ok()?.len() > MAX_TOOL_INPUT_BYTES {
        return None;
    }
    sanitize_json(input, 0)
}

fn sanitize_json(value: Value, depth: usize) -> Option<Value> {
    if depth > 64 {
        return None;
    }
    match value {
        value @ (Value::Null | Value::Bool(_)) => Some(value),
        Value::Number(number) => {
            if number.as_f64().is_some_and(f64::is_finite) {
                Some(Value::Number(number))
            } else {
                None
            }
        }
        Value::String(value) => sanitize_string(value).map(Value::String),
        Value::Array(values) => values
            .into_iter()
            .map(|value| sanitize_json(value, depth + 1))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array),
        Value::Object(values) => {
            let mut sanitized = Map::new();
            for (key, value) in values {
                if sensitive_key(&key) {
                    continue;
                }
                if key.len() > MAX_STRING_BYTES || unsafe_text(&key) {
                    return None;
                }
                sanitized.insert(key, sanitize_json(value, depth + 1)?);
            }
            Some(Value::Object(sanitized))
        }
    }
}

fn sanitize_string(value: String) -> Option<String> {
    if value.len() > MAX_STRING_BYTES || unsafe_text(&value) {
        return None;
    }
    Some(value)
}

fn unsafe_text(value: &str) -> bool {
    if contains_ignore_ascii_case(value, "bearer ")
        || contains_ignore_ascii_case(value, "api_key")
        || contains_ignore_ascii_case(value, "apikey")
        || contains_ignore_ascii_case(value, "password=")
        || contains_ignore_ascii_case(value, "token=")
        || contains_ignore_ascii_case(value, "secret=")
        || contains_ignore_ascii_case(value, "-----begin ")
        || contains_ignore_ascii_case(value, "/users/")
        || contains_ignore_ascii_case(value, "/home/")
        || contains_ignore_ascii_case(value, "/tmp/")
        || contains_ignore_ascii_case(value, "/var/folders/")
        || value.contains(":\\")
        || value.contains("\\\\")
    {
        return true;
    }
    for (scheme, _) in value.match_indices("://") {
        let rest = &value[scheme + 3..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if rest[..authority_end].contains('@') {
            return true;
        }
    }
    for (index, character) in value.char_indices() {
        if !matches!(character, '?' | '&' | ';') {
            continue;
        }
        let name = value[index + character.len_utf8()..]
            .split(['=', '&', ';', '#'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if [
            "sig",
            "signature",
            "token",
            "key",
            "secret",
            "password",
            "passwd",
            "api_key",
            "apikey",
            "authorization",
            "auth",
            "credential",
            "credentials",
        ]
        .contains(&name.as_str())
        {
            return true;
        }
    }
    if ["sk-", "ghp_", "github_pat_", "xoxb-", "AKIA"]
        .iter()
        .any(|prefix| credential_suffix(value, prefix))
        || contains_ignore_ascii_case(value, "pid=")
        || contains_ignore_ascii_case(value, "pid:")
    {
        return true;
    }
    false
}

fn credential_suffix(value: &str, prefix: &str) -> bool {
    value.match_indices(prefix).any(|(index, _)| {
        value[index + prefix.len()..]
            .bytes()
            .take(20)
            .filter(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            .count()
            == 20
    })
}

fn contains_ignore_ascii_case(value: &str, needle: &str) -> bool {
    value.as_bytes().windows(needle.len()).any(|window| {
        window
            .iter()
            .zip(needle.as_bytes())
            .all(|(left, right)| left.eq_ignore_ascii_case(right))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_kind_in_order_and_tracks_tool_identity() {
        let mut mapper = EventMapper::default();
        let frames = [
            TurnFrame::Thought {
                delta: "reason".to_owned(),
            },
            TurnFrame::Status {
                message: "running".to_owned(),
            },
            TurnFrame::ToolCall {
                id: "call-1".to_owned(),
                name: "read".to_owned(),
                input: json!({"limit": 2}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-1".to_owned(),
                output: "done".to_owned(),
            },
            TurnFrame::Text {
                delta: "answer".to_owned(),
            },
        ];
        let mapped: Vec<_> = frames.into_iter().map(|frame| mapper.map(frame)).collect();
        assert_eq!(
            mapped.iter().map(FrameView::seq).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5]
        );
        assert!(matches!(&mapped[0], FrameView::Thought { delta, .. } if delta == "reason"));
        assert!(matches!(&mapped[2], FrameView::ToolCall { name, .. } if name == "read"));
        assert!(matches!(&mapped[3], FrameView::ToolCallUpdate { output, .. } if output == "done"));
        let mut second = EventMapper::default();
        assert_eq!(
            second
                .map(TurnFrame::Text {
                    delta: "new".to_owned()
                })
                .seq(),
            1
        );
        assert!(matches!(
            second.map(TurnFrame::ToolCallUpdate {
                id: "call-1".to_owned(),
                output: "stale".to_owned()
            }),
            FrameView::Status {
                message: StatusMessage::Failed,
                ..
            }
        ));
    }

    #[test]
    fn sanitizes_sensitive_fields_and_refuses_unsafe_values() {
        let mut mapper = EventMapper::default();
        let safe = mapper.map(TurnFrame::ToolCall {
            id: "safe".to_owned(),
            name: "unknown-tool".to_owned(),
            input: json!({"nested": {"password": "hidden", "auth_token": "hidden", "keep": "yes"}}),
        });
        assert!(
            matches!(safe, FrameView::ToolCall { ref input, .. } if input == &json!({"nested": {"keep": "yes"}}))
        );
        for frame in [
            TurnFrame::Text {
                delta: "/Users/private/file".to_owned(),
            },
            TurnFrame::Thought {
                delta: "Authorization: Bearer abc".to_owned(),
            },
            TurnFrame::Status {
                message: "working".to_owned(),
            },
            TurnFrame::ToolCallUpdate {
                id: "missing".to_owned(),
                output: "x".to_owned(),
            },
            TurnFrame::ToolCall {
                id: "large".to_owned(),
                name: "read".to_owned(),
                input: json!({"value": "x".repeat(MAX_TOOL_INPUT_BYTES)}),
            },
        ] {
            assert!(matches!(
                mapper.map(frame),
                FrameView::Status {
                    message: StatusMessage::Failed,
                    ..
                }
            ));
        }
        assert!(unsafe_text("https://user:pass@example.invalid"));
        assert!(unsafe_text("https://example.invalid/?token=secret"));
        assert!(unsafe_text("sk-abcdefghijklmnopqrst"));
        assert!(unsafe_text("pid=4242"));
        assert!(!unsafe_text("sk-short"));
        assert!(matches!(
            mapper.map(TurnFrame::ToolCall {
                id: "/Users/canary/id".to_owned(),
                name: "read".to_owned(),
                input: Value::Null,
            }),
            FrameView::Status {
                message: StatusMessage::Failed,
                ..
            }
        ));
    }

    #[test]
    fn sanitizes_keys_and_omits_command_bearing_fields() {
        assert_eq!(
            sanitize_input(json!({
                "nested": {"/Users/canary/private": 1},
                "keep": "yes"
            })),
            None
        );
        assert_eq!(
            sanitize_input(json!({"command": "fixture-command", "keep": "yes"})),
            Some(json!({"keep": "yes"}))
        );
        assert_eq!(
            sanitize_input(json!({"nested": {"https://user@example.invalid/x?sig=canary": 1}})),
            None
        );
        assert_eq!(
            sanitize_input(json!({"nested": {"x".repeat(MAX_STRING_BYTES + 1): 1}})),
            None
        );
        assert!(unsafe_text("https://user@example.invalid/x?sig=canary"));
        assert!(!unsafe_text("https://example.invalid/x"));
        for url in [
            "https://example.invalid/x?sig=canary",
            "https://example.invalid/x?token=canary",
            "https://example.invalid/x?key=canary",
            "https://example.invalid/x?secret=canary",
            "https://example.invalid/x?signature=canary",
            "https://example.invalid/x#fragment?password=canary",
            "https://example.invalid/x https://example.invalid/y?sig=canary",
            "https://example.invalid/x?sig=canary https://example.invalid/y",
            "[docs](https://example.invalid/a?view=full)[file](https://files.invalid/b?sig=canary)",
            "https://example.invalid/a?view=full)[file](https://files.invalid/b?sig=canary",
            "https://example.invalid/a?view=fullhttps://files.invalid/b?sig=canary",
            "https://example.invalid/a?sig=canary[file](https://files.invalid/b?view=full)",
            "https://example.invalid/file(1)?view=full&sig=canary",
            "https://[2001:db8::1]/a?sig=canary",
            "https://example.invalid/a?next=https://docs.invalid/b&sig=canary",
        ] {
            assert!(unsafe_text(url), "unsafe URL accepted: {url}");
            assert_eq!(
                sanitize_string(url.to_owned()),
                None,
                "unsafe value accepted: {url}"
            );
            assert_eq!(
                sanitize_input(json!({"nested": {"link": url}})),
                None,
                "unsafe value accepted in JSON: {url}"
            );
            assert!(
                sanitize_input(json!({"nested": {url: "safe"}})).is_none_or(|input| {
                    input["nested"]
                        .as_object()
                        .expect("nested object")
                        .is_empty()
                }),
                "unsafe key was retained: {url}"
            );
        }
        for url in [
            "https://example.invalid/x",
            "https://example.invalid/x?view=full&page=2",
            "https://example.invalid/x https://example.invalid/y?view=full",
            "[docs](https://example.invalid/a?view=full)[file](https://files.invalid/b?page=2)",
            "https://example.invalid/a?view=fullhttps://files.invalid/b?page=2",
            "https://example.invalid/file(1)?view=full&page=2",
            "https://[2001:db8::1]/a?view=full&page=2",
            "https://example.invalid/a?next=https://docs.invalid/b&view=full",
        ] {
            assert!(!unsafe_text(url), "safe URL rejected: {url}");
            assert_eq!(sanitize_string(url.to_owned()), Some(url.to_owned()));
            assert_eq!(
                sanitize_input(json!({"nested": {url: "safe"}})),
                Some(json!({"nested": {url: "safe"}}))
            );
            assert_eq!(
                sanitize_input(json!({"nested": {"link": url}})),
                Some(json!({"nested": {"link": url}}))
            );
        }
    }

    #[test]
    fn preserves_safe_json_types_and_refuses_oversize_strings() {
        let input = json!({"null": null, "bool": true, "number": 1.5, "array": ["safe"]});
        assert_eq!(sanitize_input(input.clone()), Some(input));
        assert_eq!(sanitize_string("safe".to_owned()), Some("safe".to_owned()));
        assert_eq!(sanitize_string("x".repeat(MAX_STRING_BYTES + 1)), None);
        assert_eq!(
            sanitize_input(json!({"nested": {"api_key": "hidden", "keep": 1}})),
            Some(json!({"nested": {"keep": 1}}))
        );
        assert_eq!(sanitize_input(json!([1, 2, 3])), Some(json!([1, 2, 3])));
    }
}
