//! Exact structured events crossing the NSHM boundary.

use std::collections::BTreeSet;

use agents_hub::{ToolCallStatus, TurnFrame};
use nsh_core::element::{JsHost, JsIn, JsOwned, JsValue, PropEnum, PropError, TsTypes};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

use crate::views::UsageView;

pub(crate) const MAX_METADATA_BYTES: usize = 64 * 1024;
pub(crate) const MAX_TOOL_NAME_BYTES: usize = 128;
/// Explicit per-turn frame memory guard. Exceeding it returns a clear
/// `PROTOCOL_ERROR` refusal; frames are never truncated or rewritten.
pub(crate) const MAX_BYTES_PER_TURN: usize = 64 * 1024 * 1024;
/// Fixed per-frame memory cost charged for every variant so empty payloads
/// still count against the per-turn queue budget.
pub(crate) const FRAME_OVERHEAD_BYTES: usize = 64;
/// Fixed bounded per-frame cost charged for a usage snapshot.
pub(crate) const USAGE_FRAME_BYTES: usize = 64;

/// One ordered, allowlisted event delivered for a turn.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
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
        /// Validated tool name.
        name: String,
        /// Exact structured tool input.
        input: Value,
    },
    /// New output from an existing tool call.
    ToolCallUpdate {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Identifier of the original call.
        id: String,
        /// Exact tool output.
        output: String,
        /// Optional lifecycle status reported by the harness.
        status: Option<ToolCallStatusView>,
        /// Whether the harness reported the call as failed.
        is_error: Option<bool>,
        /// Optional process exit code for command tools.
        exit_code: Option<i32>,
        /// Optional unified diff or file-change output.
        diff: Option<String>,
    },
    /// A fixed kernel status.
    Status {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Fixed status vocabulary.
        message: StatusMessage,
    },
    /// A bounded non-error plan or descriptive status update.
    Plan {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Plan or status text, truncated to the metadata byte limit.
        text: String,
    },
    /// Live token usage reported mid-turn by the harness.
    Usage {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Reported usage so far.
        usage: UsageView,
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
            | Self::Status { seq, .. }
            | Self::Plan { seq, .. }
            | Self::Usage { seq, .. } => *seq,
        }
    }

    /// Approximate memory cost charged against the per-turn event budget.
    pub(crate) fn budget_bytes(&self) -> usize {
        let payload = match self {
            Self::Text { delta, .. } | Self::Thought { delta, .. } => delta.len(),
            Self::ToolCall {
                id, name, input, ..
            } => id
                .len()
                .saturating_add(name.len())
                .saturating_add(value_bytes(input)),
            Self::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
                ..
            } => id
                .len()
                .saturating_add(output.len())
                .saturating_add(status.map_or(0, |_| 8))
                .saturating_add(is_error.map_or(0, |_| 4))
                .saturating_add(exit_code.map_or(0, |_| 8))
                .saturating_add(diff.as_ref().map_or(0, String::len)),
            Self::Status { .. } => 8,
            Self::Plan { text, .. } => text.len(),
            Self::Usage { .. } => USAGE_FRAME_BYTES,
        };
        payload.saturating_add(FRAME_OVERHEAD_BYTES)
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
#[non_exhaustive]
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

/// Lifecycle status of a tool call crossing the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum ToolCallStatusView {
    /// The call has been accepted but not started.
    #[prop(rename = "pending")]
    Pending,
    /// The call is executing.
    #[prop(rename = "running")]
    Running,
    /// The call completed successfully.
    #[prop(rename = "completed")]
    Completed,
    /// The call failed.
    #[prop(rename = "failed")]
    Failed,
}

impl From<ToolCallStatus> for ToolCallStatusView {
    fn from(status: ToolCallStatus) -> Self {
        match status {
            ToolCallStatus::Pending => Self::Pending,
            ToolCallStatus::Running => Self::Running,
            ToolCallStatus::Completed => Self::Completed,
            ToolCallStatus::Failed => Self::Failed,
            _ => unreachable!("tool call status projection must be updated"),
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
            Self::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
                ..
            } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("tool_call_update")?).into_raw(),
                )?;
                host.set_field(object, "id", id.to_js(host)?.into_raw())?;
                host.set_field(object, "output", output.to_js(host)?.into_raw())?;
                if let Some(status) = status {
                    host.set_field(object, "status", status.to_js(host)?.into_raw())?;
                }
                if let Some(is_error) = is_error {
                    host.set_field(object, "isError", is_error.to_js(host)?.into_raw())?;
                }
                if let Some(exit_code) = exit_code {
                    host.set_field(object, "exitCode", exit_code.to_js(host)?.into_raw())?;
                }
                if let Some(diff) = diff {
                    host.set_field(object, "diff", diff.to_js(host)?.into_raw())?;
                }
            }
            Self::Status { message, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("status")?).into_raw(),
                )?;
                host.set_field(object, "message", message.to_js(host)?.into_raw())?;
            }
            Self::Plan { text, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("plan")?).into_raw(),
                )?;
                host.set_field(object, "text", text.to_js(host)?.into_raw())?;
            }
            Self::Usage { usage, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("usage")?).into_raw(),
                )?;
                host.set_field(object, "usage", usage.to_js(host)?.into_raw())?;
            }
        }
        Ok(owned)
    }
}

impl JsValue for FrameView {
    fn ts_type(types: &mut TsTypes) -> String {
        types.declare("FrameView", |types| {
            let common = "  seq: number;\n";
            let tool_call_status = ToolCallStatusView::ts_type(types);
            let usage = UsageView::ts_type(types);
            format!(
                "export type FrameView =\n  | {{ kind: \"text\";\n{common}  delta: string; }}\n  | {{ kind: \"thought\";\n{common}  delta: string; }}\n  | {{ kind: \"tool_call\";\n{common}  id: string;\n  name: string;\n  input: {}; }}\n  | {{ kind: \"tool_call_update\";\n{common}  id: string;\n  output: string;\n  status?: {tool_call_status} | null;\n  isError?: boolean | null;\n  exitCode?: number | null;\n  diff?: string | null; }}\n  | {{ kind: \"status\";\n{common}  message: {}; }}\n  | {{ kind: \"plan\";\n{common}  text: string; }}\n  | {{ kind: \"usage\";\n{common}  usage: {usage}; }};",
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
    /// Maps one driver frame, validating opaque metadata and preserving payload content.
    pub(crate) fn map(&mut self, frame: TurnFrame) -> FrameView {
        self.sequence = self.sequence.saturating_add(1);
        let seq = self.sequence;
        match frame {
            TurnFrame::Text { delta } => FrameView::Text { seq, delta },
            TurnFrame::Thought { delta } => FrameView::Thought { seq, delta },
            TurnFrame::ToolCall { id, name, input } => {
                let Some(id) = sanitize_metadata(id) else {
                    return failed(seq);
                };
                if !valid_tool_name(&name) {
                    return failed(seq);
                }
                match validate_input(input) {
                    Some(input) => {
                        self.tool_calls.insert(id.clone());
                        FrameView::ToolCall {
                            seq,
                            id,
                            name,
                            input,
                        }
                    }
                    None => failed(seq),
                }
            }
            TurnFrame::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
            } => {
                let Some(id) = sanitize_metadata(id) else {
                    return failed(seq);
                };
                if !self.tool_calls.contains(&id) {
                    return FrameView::Status {
                        seq,
                        message: StatusMessage::Failed,
                    };
                }
                FrameView::ToolCallUpdate {
                    seq,
                    id,
                    output,
                    status: status.map(ToolCallStatusView::from),
                    is_error,
                    exit_code,
                    diff,
                }
            }
            TurnFrame::Status { message } => {
                let message = match message.as_str() {
                    "starting" => StatusMessage::Starting,
                    "running" => StatusMessage::Running,
                    "cancelling" => StatusMessage::Cancelling,
                    "completed" => StatusMessage::Completed,
                    "failed" => StatusMessage::Failed,
                    _ => {
                        // ACP Plan updates project through TurnFrame::Status in core; any
                        // non-vocabulary text is a non-error frame, never a failure.
                        return FrameView::Plan {
                            seq,
                            text: truncate_utf8(message, MAX_METADATA_BYTES),
                        };
                    }
                };
                FrameView::Status { seq, message }
            }
            TurnFrame::Plan { text } => FrameView::Plan {
                seq,
                text: truncate_utf8(text, MAX_METADATA_BYTES),
            },
            TurnFrame::Usage { usage } => FrameView::Usage {
                seq,
                usage: UsageView::from(usage.to_usage()),
            },
            // Unknown non-error variants are preserved without fabricating a failure.
            _ => FrameView::Plan {
                seq,
                text: "unmapped frame".to_owned(),
            },
        }
    }
}

fn failed(seq: u64) -> FrameView {
    FrameView::Status {
        seq,
        message: StatusMessage::Failed,
    }
}

fn valid_tool_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= MAX_TOOL_NAME_BYTES
        && !name.chars().any(|ch| {
            ch.is_control() || is_unicode_format(ch) || matches!(ch, '\u{2028}' | '\u{2029}')
        })
}

fn is_unicode_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

fn truncate_utf8(mut text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn validate_input(input: Value) -> Option<Value> {
    valid_json_depth(&input, 0).then_some(input)
}

fn valid_json_depth(value: &Value, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match value {
        Value::Array(values) => values
            .iter()
            .all(|value| valid_json_depth(value, depth + 1)),
        Value::Object(values) => values
            .values()
            .all(|value| valid_json_depth(value, depth + 1)),
        _ => true,
    }
}

fn sanitize_metadata(value: String) -> Option<String> {
    if value.is_empty()
        || value.len() > MAX_METADATA_BYTES
        || value.chars().any(|ch| {
            ch.is_control() || is_unicode_format(ch) || matches!(ch, '\u{2028}' | '\u{2029}')
        })
    {
        return None;
    }
    Some(value)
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
                status: Some(ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: Some(0),
                diff: Some("--- a\n+++ b".to_owned()),
            },
            TurnFrame::Text {
                delta: "answer".to_owned(),
            },
            TurnFrame::Plan {
                text: "## Plan\n1. Inspect\n2. Patch".to_owned(),
            },
        ];
        let mapped: Vec<_> = frames.into_iter().map(|frame| mapper.map(frame)).collect();
        assert_eq!(
            mapped.iter().map(FrameView::seq).collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6]
        );
        assert!(matches!(&mapped[0], FrameView::Thought { delta, .. } if delta == "reason"));
        assert!(matches!(&mapped[2], FrameView::ToolCall { name, .. } if name == "read"));
        assert!(matches!(
            &mapped[3],
            FrameView::ToolCallUpdate {
                output,
                status: Some(ToolCallStatusView::Completed),
                is_error: Some(false),
                exit_code: Some(0),
                diff: Some(diff),
                ..
            } if output == "done" && diff == "--- a\n+++ b"
        ));
        assert_eq!(
            mapped[5],
            FrameView::Plan {
                seq: 6,
                text: "## Plan\n1. Inspect\n2. Patch".to_owned(),
            }
        );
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
                output: "stale".to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            }),
            FrameView::Status {
                message: StatusMessage::Failed,
                ..
            }
        ));
    }

    #[test]
    fn preserves_tool_payloads_and_rejects_structural_metadata_failures() {
        let mut mapper = EventMapper::default();
        let input = json!({
            "nested": {
                "password": "literal",
                "auth_token": "literal",
                "keep": "yes",
                "/Users/canary/private": 1,
                "https://user@example.invalid/x?sig=canary": 1,
            },
            "path": "/Users/private/file",
            "cwd": "/tmp/work",
            "command": "printf \\\\",
            "large": "x".repeat(512 * 1024),
        });
        let safe = mapper.map(TurnFrame::ToolCall {
            id: "safe".to_owned(),
            name: "mcp__github__create_issue".to_owned(),
            input: input.clone(),
        });
        assert!(matches!(
            safe,
            FrameView::ToolCall { ref name, input: ref actual, .. }
                if name == "mcp__github__create_issue" && actual == &input
        ));
        for frame in [
            TurnFrame::Status {
                message: "failed".to_owned(),
            },
            TurnFrame::ToolCallUpdate {
                id: "missing".to_owned(),
                output: "x".to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCall {
                id: "bad\nid".to_owned(),
                name: "read".to_owned(),
                input: Value::Null,
            },
            TurnFrame::ToolCall {
                id: "bad\u{202e}id".to_owned(),
                name: "read".to_owned(),
                input: Value::Null,
            },
            TurnFrame::ToolCall {
                id: "bad\u{2028}id".to_owned(),
                name: "read".to_owned(),
                input: Value::Null,
            },
            TurnFrame::ToolCall {
                id: "x".repeat(MAX_METADATA_BYTES + 1),
                name: "read".to_owned(),
                input: Value::Null,
            },
            TurnFrame::ToolCall {
                id: "bad-name".to_owned(),
                name: "bad\0name".to_owned(),
                input: Value::Null,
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
    }

    #[test]
    fn preserves_text_thought_and_large_structured_payloads() {
        let large_json = json!({"data": "x".repeat(MAX_METADATA_BYTES + 1024)}).to_string();
        let payloads = [
            r"\\".to_owned(),
            "/Users/private/file".to_owned(),
            "api_key".to_owned(),
            "pid: 4242".to_owned(),
            large_json,
        ];
        let mut mapper = EventMapper::default();
        for delta in payloads {
            assert!(matches!(
                mapper.map(TurnFrame::Text { delta: delta.clone() }),
                FrameView::Text { delta: actual, .. } if actual == delta
            ));
            assert!(matches!(
                mapper.map(TurnFrame::Thought { delta: delta.clone() }),
                FrameView::Thought { delta: actual, .. } if actual == delta
            ));
        }
    }

    #[test]
    fn validates_and_preserves_custom_tool_names() {
        let mut mapper = EventMapper::default();
        let max_length = "x".repeat(MAX_TOOL_NAME_BYTES);
        for (index, name) in [
            "read",
            "web_search",
            "mcp__github__create_issue",
            "custom-tool_2",
            "custom.tool-name",
            "server:tool",
            "mcp:github/create_issue",
            "Run the fixture tool",
            "server/tool:v1",
            "工具名称",
            "é",
            max_length.as_str(),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(matches!(
                mapper.map(TurnFrame::ToolCall {
                    id: format!("call-{index}"),
                    name: name.to_owned(),
                    input: Value::Null,
                }),
                FrameView::ToolCall { name: actual, .. } if actual == name
            ));
        }
        for name in [
            "".to_owned(),
            "bad\0name".to_owned(),
            "bad\nname".to_owned(),
            "bad\tname".to_owned(),
            "bad\x7fname".to_owned(),
            "bad\u{85}name".to_owned(),
            "bad\u{2028}name".to_owned(),
            "bad\u{2029}name".to_owned(),
            "bad\u{202e}name".to_owned(),
            "bad\u{200b}name".to_owned(),
            "   ".to_owned(),
            " \t ".to_owned(),
            "x".repeat(MAX_TOOL_NAME_BYTES + 1),
        ] {
            assert!(matches!(
                mapper.map(TurnFrame::ToolCall {
                    id: "bad-name".to_owned(),
                    name: name.clone(),
                    input: Value::Null,
                }),
                FrameView::Status {
                    message: StatusMessage::Failed,
                    ..
                }
            ));
        }
    }

    #[test]
    fn preserves_plan_and_unknown_status_without_fabricating_failure() {
        let mut mapper = EventMapper::default();
        for (index, message) in ["1. Inspect the workspace\n2. Apply the fix", "working", ""]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                mapper.map(TurnFrame::Status {
                    message: message.to_owned(),
                }),
                FrameView::Plan {
                    seq: index as u64 + 1,
                    text: message.to_owned(),
                }
            );
        }
        for (index, (raw, expected)) in [
            ("starting", StatusMessage::Starting),
            ("running", StatusMessage::Running),
            ("cancelling", StatusMessage::Cancelling),
            ("completed", StatusMessage::Completed),
            ("failed", StatusMessage::Failed),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                mapper.map(TurnFrame::Status {
                    message: raw.to_owned(),
                }),
                FrameView::Status {
                    seq: 4 + index as u64,
                    message: expected,
                }
            );
        }
    }

    #[test]
    fn preserves_plan_text_payloads_verbatim_and_truncates_only_at_the_boundary() {
        let payloads = vec![
            "## Token budget\n- 40k tokens".to_owned(),
            "## Key risks\n- release hold".to_owned(),
            "edit ./Cargo.toml and ./src/lib.rs".to_owned(),
            "https://example.invalid/docs?sort-key=asc#key-concepts".to_owned(),
            "password: hunter2".to_owned(),
            "auth: token-value".to_owned(),
            "/opt/tool/config".to_owned(),
            "C:/data/config.json".to_owned(),
            "read ../secret".to_owned(),
            "a".repeat(48),
            "sk-live-4f9a2c7b8d1e6f0a".to_owned(),
            "https://user:pass@example.invalid/path".to_owned(),
            "参见（https://example.invalid/x）".to_owned(),
            "→https://example.invalid/x".to_owned(),
            "🚀https://example.invalid/x".to_owned(),
        ];
        let mut mapper = EventMapper::default();
        for (index, message) in payloads.into_iter().enumerate() {
            assert_eq!(
                mapper.map(TurnFrame::Status {
                    message: message.clone(),
                }),
                FrameView::Plan {
                    seq: index as u64 + 1,
                    text: message,
                }
            );
        }

        let oversized = "é".repeat(MAX_METADATA_BYTES);
        let mapped = mapper.map(TurnFrame::Status {
            message: oversized.clone(),
        });
        let FrameView::Plan { text, .. } = mapped else {
            panic!("expected plan frame");
        };
        assert!(text.len() <= MAX_METADATA_BYTES);
        assert!(oversized.starts_with(&text));
        assert!(text.is_char_boundary(text.len()));

        let plan = FrameView::Plan {
            seq: 7,
            text: "abc".to_owned(),
        };
        assert_eq!(plan.seq(), 7);
        assert_eq!(plan.budget_bytes(), 3 + FRAME_OVERHEAD_BYTES);
    }

    #[test]
    fn empty_frame_payloads_still_charge_frame_overhead() {
        let empty = [
            FrameView::Text {
                seq: 1,
                delta: String::new(),
            },
            FrameView::Thought {
                seq: 2,
                delta: String::new(),
            },
            FrameView::Plan {
                seq: 3,
                text: String::new(),
            },
        ];
        for frame in empty {
            assert_eq!(frame.budget_bytes(), FRAME_OVERHEAD_BYTES);
        }
        let status = FrameView::Status {
            seq: 4,
            message: StatusMessage::Running,
        };
        assert_eq!(status.budget_bytes(), 8 + FRAME_OVERHEAD_BYTES);
    }

    #[test]
    fn maps_usage_frame_with_sequence_and_fixed_budget() {
        use agents_hub::Usage;

        let usage = Usage {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: Some(3),
            cache_write_tokens: Some(4),
            reasoning_tokens: Some(5),
            cost_usd: Some(0.0125),
            context_window_used: Some(900),
            context_window_size: Some(200_000),
        };
        let mut mapper = EventMapper::default();
        let mapped = mapper.map(TurnFrame::Usage {
            usage: usage.into(),
        });
        assert_eq!(mapped.seq(), 1);
        assert_eq!(
            mapped,
            FrameView::Usage {
                seq: 1,
                usage: UsageView::from(usage),
            }
        );
        assert_eq!(
            mapped.budget_bytes(),
            USAGE_FRAME_BYTES + FRAME_OVERHEAD_BYTES
        );
        let sparse = mapper.map(TurnFrame::Usage {
            usage: Usage::new(0, 0).into(),
        });
        assert_eq!(sparse.seq(), 2);
        assert_eq!(
            sparse.budget_bytes(),
            USAGE_FRAME_BYTES + FRAME_OVERHEAD_BYTES
        );
    }

    #[test]
    fn rejects_bidi_isolate_controls_in_tool_names_and_metadata() {
        for control in ['\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}'] {
            let name = format!("bad{control}name");
            assert!(
                !valid_tool_name(&name),
                "tool name accepted bidi isolate {control:?}"
            );
            assert_eq!(
                sanitize_metadata(format!("bad{control}id")),
                None,
                "metadata accepted bidi isolate {control:?}"
            );
        }
    }

    #[test]
    fn rejects_structural_metadata_violations_and_enforces_json_bounds() {
        for id in [
            "",
            "bad\nid",
            "bad\tid",
            "bad\u{202e}id",
            "bad\u{2028}id",
            "bad\u{2029}id",
            "bad\u{200b}id",
        ] {
            assert_eq!(
                sanitize_metadata(id.to_owned()),
                None,
                "structural violation accepted: {id:?}"
            );
        }
        assert_eq!(sanitize_metadata("x".repeat(MAX_METADATA_BYTES + 1)), None);
        for id in [
            "a".repeat(48),
            "password: hunter2".to_owned(),
            "/Users/private/id".to_owned(),
            "safe".to_owned(),
        ] {
            assert_eq!(sanitize_metadata(id.clone()), Some(id));
        }

        let input = json!({"null": null, "bool": true, "number": 1.5, "array": ["safe"]});
        assert_eq!(validate_input(input.clone()), Some(input));
        assert_eq!(validate_input(json!([1, 2, 3])), Some(json!([1, 2, 3])));
        let mut nested = Value::Null;
        for _ in 0..66 {
            nested = json!([nested]);
        }
        assert_eq!(validate_input(nested), None);
    }
}
