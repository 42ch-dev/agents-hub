//! Exact, sanitized structured events crossing the NSHM boundary.

use std::collections::BTreeSet;

use agents_hub::TurnFrame;
use nsh_core::element::{JsHost, JsIn, JsOwned, JsValue, PropEnum, PropError, TsTypes};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

pub(crate) const MAX_METADATA_BYTES: usize = 64 * 1024;
pub(crate) const MAX_TOOL_NAME_BYTES: usize = 128;
pub(crate) const MAX_TOOL_INPUT_BYTES: usize = 256 * 1024;
pub(crate) const MAX_FRAMES_PER_TURN: usize = 8192;
pub(crate) const MAX_BYTES_PER_TURN: usize = 64 * 1024 * 1024;

const MAX_UNBROKEN_ALNUM: usize = 48;
const MAX_MIXED_ALNUM: usize = 32;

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
    },
    /// A fixed kernel status.
    Status {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Fixed status vocabulary.
        message: StatusMessage,
    },
    /// A sanitized non-error plan or descriptive status update.
    Plan {
        /// Monotonic per-turn sequence number.
        seq: u64,
        /// Sanitized plan or status text.
        text: String,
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
            | Self::Plan { seq, .. } => *seq,
        }
    }

    /// Approximate memory cost charged against the per-turn event budget.
    pub(crate) fn budget_bytes(&self) -> usize {
        match self {
            Self::Text { delta, .. } | Self::Thought { delta, .. } => delta.len(),
            Self::ToolCall {
                id, name, input, ..
            } => id
                .len()
                .saturating_add(name.len())
                .saturating_add(value_bytes(input)),
            Self::ToolCallUpdate { id, output, .. } => id.len().saturating_add(output.len()),
            Self::Status { .. } => 8,
            Self::Plan { text, .. } => text.len(),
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
            Self::Plan { text, .. } => {
                host.set_field(
                    object,
                    "kind",
                    JsOwned::new(host, host.new_string("plan")?).into_raw(),
                )?;
                host.set_field(object, "text", text.to_js(host)?.into_raw())?;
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
                "export type FrameView =\n  | {{ kind: \"text\";\n{common}  delta: string; }}\n  | {{ kind: \"thought\";\n{common}  delta: string; }}\n  | {{ kind: \"tool_call\";\n{common}  id: string;\n  name: string;\n  input: {}; }}\n  | {{ kind: \"tool_call_update\";\n{common}  id: string;\n  output: string; }}\n  | {{ kind: \"status\";\n{common}  message: {}; }}\n  | {{ kind: \"plan\";\n{common}  text: string; }}",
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
            TurnFrame::ToolCallUpdate { id, output } => {
                let Some(id) = sanitize_metadata(id) else {
                    return failed(seq);
                };
                if !self.tool_calls.contains(&id) {
                    return FrameView::Status {
                        seq,
                        message: StatusMessage::Failed,
                    };
                }
                FrameView::ToolCallUpdate { seq, id, output }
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
                            text: sanitize_plan_text(message),
                        };
                    }
                };
                FrameView::Status { seq, message }
            }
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

fn sanitize_plan_text(text: String) -> String {
    let redacted = if !unsafe_plan_text(&text) {
        text
    } else {
        let redacted = text
            .split('\n')
            .map(|line| {
                if unsafe_plan_text(line) {
                    "[redacted]"
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        if unsafe_plan_text(&redacted) {
            "[redacted]".to_owned()
        } else {
            redacted
        }
    };
    truncate_utf8(redacted, MAX_METADATA_BYTES)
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
    if serde_json::to_vec(&input).ok()?.len() > MAX_TOOL_INPUT_BYTES {
        return None;
    }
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
    if value.len() > MAX_METADATA_BYTES
        || value.chars().any(|ch| {
            ch.is_control() || is_unicode_format(ch) || matches!(ch, '\u{2028}' | '\u{2029}')
        })
        || unsafe_metadata_text(&value)
    {
        return None;
    }
    Some(value)
}

fn unsafe_metadata_text(value: &str) -> bool {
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
    has_unsafe_url(value)
        || has_credential_query_name(value)
        || credential_prefixed(value)
        || credential_label(value)
        || credential_word(value)
        || long_unbroken_alnum_metadata(value)
        || host_path_like_metadata(&mask_urls(value))
        || contains_ignore_ascii_case(value, "pid=")
        || contains_ignore_ascii_case(value, "pid:")
}

fn has_unsafe_url(value: &str) -> bool {
    value.match_indices("://").any(|(marker, _)| {
        let rest = &value[marker + 3..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        rest[..authority_end].contains('@')
            || local_scheme(&value[url_scheme_start(value, marker)..marker])
    })
}

fn url_scheme_start(value: &str, marker: usize) -> usize {
    value[..marker]
        .char_indices()
        .rev()
        .find(|&(_, ch)| !(ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')))
        .map_or(0, |(rel, ch)| rel + ch.len_utf8())
}

fn safe_network_scheme(scheme: &str) -> bool {
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss"
    )
}

fn local_scheme(scheme: &str) -> bool {
    matches!(scheme.to_ascii_lowercase().as_str(), "file" | "filesystem")
}

fn has_credential_query_name(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !matches!(bytes[index], b'?' | b'&' | b';' | b'#') {
            index += 1;
            continue;
        }
        // Every delimiter terminates a candidate, so candidate scans never overlap.
        let start = index + 1;
        let mut end = start;
        while end < bytes.len() && !matches!(bytes[end], b'=' | b'?' | b'&' | b';' | b'#') {
            end += 1;
        }
        let name = percent_decode(&value[start..end])
            .trim()
            .to_ascii_lowercase();
        if credential_query_name(&name) {
            return true;
        }
        index = end;
    }
    false
}

fn credential_query_name(name: &str) -> bool {
    const NAMES: &[&str] = &[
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
    ];
    NAMES.contains(&name)
        || credential_word(name)
        || name
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(|part| NAMES.contains(&part))
}

fn unsafe_plan_text(value: &str) -> bool {
    unsafe_metadata_text(value) || long_unbroken_alnum(value) || host_path_like(&mask_urls(value))
}

fn percent_decode(input: &str) -> String {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex),
                bytes.get(index + 2).copied().and_then(hex),
            )
        {
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(if bytes[index] == b'+' {
                b' '
            } else {
                bytes[index]
            });
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn credential_prefixed(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    if lower.match_indices("sk-").any(|(index, _)| {
        if index > 0 && value.as_bytes()[index - 1].is_ascii_alphanumeric() {
            return false;
        }
        let rest = &value[index + 3..];
        let lower_rest = &lower[index + 3..];
        let token_len = rest
            .char_indices()
            .find(|&(_, ch)| {
                ch.is_whitespace() || matches!(ch, ',' | ';' | ')' | ']' | '}' | '"' | '\'')
            })
            .map_or(rest.len(), |(rel, _)| rel);
        lower_rest.starts_with("proj-") || lower_rest.starts_with("ant-") || 3 + token_len >= 20
    }) {
        return true;
    }
    if [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "xoxc-",
        "xoxe-",
    ]
    .iter()
    .any(|prefix| lower.contains(prefix))
    {
        return true;
    }
    if value.contains("AKIA")
        || value.contains("ASIA")
        || value.contains("AIza")
        || value.contains("ya29.")
    {
        return true;
    }
    value.match_indices("eyJ").any(|(index, _)| {
        value[index + 3..]
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
            .count()
            >= 14
    })
}

fn long_unbroken_alnum(value: &str) -> bool {
    alnum_run_exceeds(value, true)
}

fn long_unbroken_alnum_metadata(value: &str) -> bool {
    alnum_run_exceeds(value, false)
}

fn alnum_run_exceeds(value: &str, mixed_rule: bool) -> bool {
    let mut run = 0_usize;
    let mut upper = false;
    let mut lower = false;
    let mut digit = false;
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() {
            run += 1;
            upper |= byte.is_ascii_uppercase();
            lower |= byte.is_ascii_lowercase();
            digit |= byte.is_ascii_digit();
            if run >= MAX_UNBROKEN_ALNUM
                || (mixed_rule && run >= MAX_MIXED_ALNUM && upper && lower && digit)
            {
                return true;
            }
        } else {
            run = 0;
            upper = false;
            lower = false;
            digit = false;
        }
    }
    false
}

fn credential_word(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if matches!(
        compact.as_str(),
        "apikey"
            | "privatekey"
            | "accesskey"
            | "secretkey"
            | "sessionkey"
            | "accesstoken"
            | "authtoken"
            | "authsecret"
            | "authkey"
            | "refreshtoken"
            | "idtoken"
            | "token"
            | "auth"
            | "key"
            | "secret"
            | "password"
            | "passwd"
            | "credential"
            | "credentials"
            | "bearer"
            | "authorization"
    ) {
        return true;
    }
    let parts: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.iter().any(|part| {
        matches!(
            *part,
            "secret"
                | "password"
                | "passwd"
                | "credential"
                | "credentials"
                | "bearer"
                | "authorization"
        )
    }) {
        return true;
    }
    parts.windows(2).any(|pair| {
        matches!(
            (pair[0], pair[1]),
            ("api", "key")
                | ("private", "key")
                | ("access", "key")
                | ("secret", "key")
                | ("session", "key")
                | ("access", "token")
                | ("auth", "token")
                | ("auth", "secret")
                | ("auth", "key")
                | ("refresh", "token")
                | ("id", "token")
        )
    })
}

fn credential_label(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    for (index, &ch) in chars.iter().enumerate() {
        if !matches!(ch, ':' | '=') {
            continue;
        }
        if ch == ':' && chars.get(index + 1) == Some(&'/') {
            continue;
        }
        let mut end = index;
        while end > 0 && chars[end - 1].is_whitespace() {
            end -= 1;
        }
        let mut begin = end;
        while begin > 0
            && (chars[begin - 1].is_ascii_alphanumeric() || matches!(chars[begin - 1], '_' | '-'))
        {
            begin -= 1;
        }
        if begin == end {
            continue;
        }
        let label: String = chars[begin..end].iter().collect();
        if credential_word(&label) {
            return true;
        }
    }
    false
}

fn mask_urls(value: &str) -> String {
    let mut masked = String::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        let Some(offset) = value[index..].find("://") else {
            masked.push_str(&value[index..]);
            break;
        };
        let marker = index + offset;
        let scheme_start = url_scheme_start(value, marker);
        let after = marker + 3;
        if !safe_network_scheme(&value[scheme_start..marker]) {
            masked.push_str(&value[index..after]);
            index = after;
            continue;
        }
        masked.push_str(&value[index..scheme_start]);
        let mut end = value.len();
        let mut depth = 0_usize;
        for (rel, ch) in value[after..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '>' | '"' | '\'' | ',') {
                end = after + rel;
                break;
            }
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                if depth == 0 {
                    end = after + rel;
                    break;
                }
                depth -= 1;
            }
        }
        let span_chars = value[scheme_start..end].chars().count();
        masked.push_str(&" ".repeat(span_chars));
        index = end;
    }
    masked
}

fn host_path_like(value: &str) -> bool {
    host_path_like_with(value, true)
}

fn host_path_like_metadata(value: &str) -> bool {
    host_path_like_with(value, false)
}

fn host_path_like_with(value: &str, traversal: bool) -> bool {
    if value.contains('\\') {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    if lower.contains("$home/") || lower.contains("${home}/") {
        return true;
    }
    if traversal && (value.contains("../") || value.contains("/../") || value.ends_with("/..")) {
        return true;
    }
    let chars: Vec<char> = value.chars().collect();
    for (index, &ch) in chars.iter().enumerate() {
        if ch != '/' {
            continue;
        }
        let path_start = match index.checked_sub(1).map(|index| chars[index]) {
            None | Some('~') => true,
            Some(prev) if prev.is_whitespace() => chars
                .get(index + 1)
                .is_some_and(|next| !next.is_whitespace()),
            Some(':') => chars
                .get(index + 1)
                .is_some_and(|next| !next.is_whitespace() && *next != '/'),
            Some(prev) => !prev.is_alphanumeric() && !matches!(prev, '.' | '_' | '-' | '/' | ':'),
        };
        if path_start {
            return true;
        }
    }
    value.split_whitespace().any(|part| {
        let bytes = part.as_bytes();
        let trimmed = part.trim_start_matches(|ch: char| !ch.is_alphanumeric());
        let trimmed_bytes = trimmed.as_bytes();
        (part.len() > 1 && part.starts_with('/'))
            || part.starts_with("~/")
            || (traversal
                && (part == ".."
                    || part.starts_with("../")
                    || part.starts_with("./")
                    || part.contains("/../")
                    || part.ends_with("/..")
                    || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')))
            || (trimmed_bytes.len() >= 3
                && trimmed_bytes[0].is_ascii_alphabetic()
                && trimmed_bytes[1] == b':'
                && matches!(trimmed_bytes[2], b'/' | b'\\'))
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
    fn preserves_tool_payloads_and_refuses_invalid_metadata() {
        let mut mapper = EventMapper::default();
        let input = json!({
            "nested": {"password": "literal", "auth_token": "literal", "keep": "yes"},
            "path": "/Users/private/file",
            "cwd": "/tmp/work",
            "command": "printf \\\\"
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
            },
            TurnFrame::ToolCall {
                id: "large".to_owned(),
                name: "read".to_owned(),
                input: json!({"value": "x".repeat(MAX_TOOL_INPUT_BYTES)}),
            },
            TurnFrame::ToolCall {
                id: "/Users/canary/id".to_owned(),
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
    fn tool_calls_with_colon_slash_and_space_resolve_updates() {
        let mut mapper = EventMapper::default();
        for (index, name) in ["mcp:github/create_issue", "Run the fixture tool", "a/b:c d"]
            .into_iter()
            .enumerate()
        {
            let id = format!("call-{index}");
            let call = mapper.map(TurnFrame::ToolCall {
                id: id.clone(),
                name: name.to_owned(),
                input: json!({"ok": true}),
            });
            assert!(matches!(&call, FrameView::ToolCall { name: actual, .. } if actual == name));
            assert!(mapper.tool_calls.contains(&id));
            let update = mapper.map(TurnFrame::ToolCallUpdate {
                id: id.clone(),
                output: format!("result-{index}"),
            });
            assert!(matches!(
                update,
                FrameView::ToolCallUpdate { id: actual_id, output, .. }
                    if actual_id == id && output == format!("result-{index}")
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
    fn sanitizes_plan_text_within_the_opaque_boundary() {
        let mut mapper = EventMapper::default();
        let mapped = mapper.map(TurnFrame::Status {
            message: "read /Users/private/file\nkeep this step\napi_key=secret".to_owned(),
        });
        assert_eq!(
            mapped,
            FrameView::Plan {
                seq: 1,
                text: "[redacted]\nkeep this step\n[redacted]".to_owned(),
            }
        );
        let FrameView::Plan { text, .. } = mapped else {
            panic!("expected plan frame");
        };
        assert!(!text.contains("/Users/"));
        assert!(!text.contains("api_key"));

        assert_eq!(
            mapper.map(TurnFrame::Status {
                message: "https://user:pass@example.invalid/path".to_owned(),
            }),
            FrameView::Plan {
                seq: 2,
                text: "[redacted]".to_owned(),
            }
        );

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
        assert_eq!(plan.budget_bytes(), 3);
    }

    #[test]
    fn sanitizes_plan_paths_and_credentials_like_the_kernel_boundary() {
        let mut mapper = EventMapper::default();
        for line in [
            "/opt/tool/config",
            "see /etc/passwd",
            "C:/data/config.json",
            "cwd=C:/data/config.json",
            "path:/opt/tool/config",
            r"\\server\share\file",
            "read ../secret",
            "password: hunter2",
            "Bearer\tabcdefghijklmnopqrstuvwx",
            "https://example.invalid/x?%74oken=secret",
            "https://example.invalid/x?api%5Fkey=secret",
            "https://example.invalid/x#sig=secret",
            "gho_abcdefghijklmnopqrstuvwxyz",
            "ghu_abcdefghijklmnopqrstuvwxyz",
            "ghs_abcdefghijklmnopqrstuvwxyz",
            "sk-live-4f9a2c7b8d1e6f0a",
            "ASIAabcdefghijklmnopqrst",
            "AIzaabcdefghijklmnopqrstuv",
            "ya29.abcdefghijklmnopqrstuv",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig",
            "file:///opt/tool/config",
            "file:///C:/data/config.json",
            "file://server/share/file",
        ] {
            assert!(
                matches!(
                    mapper.map(TurnFrame::Status {
                        message: line.to_owned(),
                    }),
                    FrameView::Plan { text, .. } if text == "[redacted]"
                ),
                "unsafe plan text leaked: {line}"
            );
        }
        for line in [
            "keep this step",
            "read/write 1/2",
            "https://example.invalid/docs?view=full",
            "https://example.invalid/a(b)/c?view=full",
            "https://example.invalid/x#section-2",
            "参见（https://example.invalid/x）",
            "→https://example.invalid/x",
            "「https://example.invalid/x」",
            "🚀https://example.invalid/x",
            "ws://example.invalid/socket",
            "ask-the-user-to-confirm-before-proceeding",
            "task-management-system-with-a-long-name",
        ] {
            assert!(
                matches!(
                    mapper.map(TurnFrame::Status {
                        message: line.to_owned(),
                    }),
                    FrameView::Plan { text, .. } if text == line
                ),
                "safe plan text redacted: {line}"
            );
        }
    }

    #[test]
    fn sanitizes_plan_text_before_truncating_at_the_boundary() {
        let mut mapper = EventMapper::default();
        for secret in [
            "api_key=secret",
            "sk-abcdefghijklmnopqrst",
            "password: hunter2",
        ] {
            let mut message = "a".repeat(MAX_METADATA_BYTES - 4);
            message.push_str(secret);
            let FrameView::Plan { text, .. } = mapper.map(TurnFrame::Status { message }) else {
                panic!("expected plan frame");
            };
            assert!(text.len() <= MAX_METADATA_BYTES);
            assert!(!text.contains("api_key"), "leaked api_key: {text}");
            assert!(!text.contains("sk-"), "leaked sk- prefix: {text}");
            assert!(!text.contains("password"), "leaked password: {text}");
        }
    }

    #[test]
    fn tool_input_preserves_paths_commands_and_large_strings() {
        let input = json!({
            "path": "/Users/private/file",
            "cwd": "/tmp/work",
            "command": "test-command",
            "api_key": "literal",
            "nested": {"/Users/canary/private": 1},
            "large": "x".repeat(MAX_METADATA_BYTES + 1)
        });
        assert_eq!(validate_input(input.clone()), Some(input));
        assert_eq!(
            validate_input(json!({"nested": {"https://user@example.invalid/x?sig=canary": 1}})),
            Some(json!({"nested": {"https://user@example.invalid/x?sig=canary": 1}}))
        );
    }

    #[test]
    fn opaque_metadata_still_rejects_unsafe_text() {
        for value in [
            "https://user:pass@example.invalid",
            "https://example.invalid/?token=secret",
            "sk-abcdefghijklmnopqrst",
            "pid=4242",
            "/Users/private/file",
        ] {
            assert!(unsafe_plan_text(value), "unsafe metadata accepted: {value}");
            assert_eq!(sanitize_metadata(value.to_owned()), None);
        }
        assert!(!unsafe_plan_text("sk-short"));
        for url in [
            "https://example.invalid/x?sig=canary",
            "https://example.invalid/x?token=canary",
            "https://example.invalid/x?key=canary",
            "https://example.invalid/x?secret=canary",
            "https://example.invalid/x?signature=canary",
            "https://example.invalid/x#fragment?password=canary",
            "https://example.invalid/x#sig=secret",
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
            assert!(unsafe_plan_text(url), "unsafe URL accepted: {url}");
            assert_eq!(sanitize_metadata(url.to_owned()), None);
        }
        for url in [
            "https://example.invalid/x",
            "https://example.invalid/x?view=full&page=2",
            "https://example.invalid/x https://example.invalid/y?view=full",
            "[docs](https://example.invalid/a?view=full)[file](https://files.invalid/b?page=2)",
            "https://example.invalid/a?view=fullhttps://files.invalid/b?page=2",
            "https://example.invalid/file(1)?view=full",
            "https://example.invalid/a(b)/c?view=full",
            "https://example.invalid/x#section-2",
            "https://[2001:db8::1]/a?view=full",
            "https://example.invalid/a?next=https://docs.invalid/b&view=full",
        ] {
            assert!(!unsafe_plan_text(url), "safe URL rejected: {url}");
            assert_eq!(sanitize_metadata(url.to_owned()), Some(url.to_owned()));
        }
    }

    #[test]
    fn sanitizes_plan_text_after_multibyte_prefixes_without_panicking() {
        let mut mapper = EventMapper::default();
        for (index, line) in [
            "参见（https://example.invalid/x）",
            "→https://example.invalid/x",
            "「https://example.invalid/x」",
            "链接：https://example.invalid/docs?view=full",
            "🚀https://example.invalid/x",
            "éhttps://example.invalid/x",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                mapper.map(TurnFrame::Status {
                    message: line.to_owned(),
                }),
                FrameView::Plan {
                    seq: index as u64 + 1,
                    text: line.to_owned(),
                }
            );
        }
    }

    #[test]
    fn rejects_labelled_host_paths_without_flagging_url_schemes() {
        for line in [
            "cwd=C:/data/config.json",
            "path:/opt/tool/config",
            "cwd=/opt/tool/config",
            "path:C:/data/config.json",
        ] {
            assert!(
                unsafe_plan_text(line),
                "labelled host path accepted: {line}"
            );
        }
        for line in [
            "https://example.invalid/docs?view=full",
            "ws://example.invalid/socket",
        ] {
            assert!(!unsafe_plan_text(line), "safe URL rejected: {line}");
        }
    }

    #[test]
    fn rejects_long_unbroken_runs_hyphenated_sk_and_fragment_credentials() {
        let mut mapper = EventMapper::default();
        for line in [
            "a".repeat(48),
            "AbCdEfGhIjKlMnOpQrStUvWxYz012345".to_owned(),
            "sk-live-4f9a2c7b8d1e6f0a".to_owned(),
            "sk-proj-abc".to_owned(),
            "sk-ant-abc".to_owned(),
            "https://example.invalid/x#sig=secret".to_owned(),
            "https://example.invalid/x#token=secret".to_owned(),
        ] {
            assert!(
                matches!(
                    mapper.map(TurnFrame::Status {
                        message: line.clone(),
                    }),
                    FrameView::Plan { text, .. } if text == "[redacted]"
                ),
                "credential-like plan text leaked: {line}"
            );
            assert!(
                unsafe_plan_text(&line),
                "credential-like text accepted: {line}"
            );
        }
        for line in [
            "keep this step",
            "https://example.invalid/x#section-2",
            "sk-short",
        ] {
            assert!(!unsafe_plan_text(line), "safe plan text rejected: {line}");
        }
    }

    #[test]
    fn sanitize_metadata_keeps_benign_tool_ids_and_rejects_unsafe_ones() {
        for id in [
            "call/../x",
            "a:1",
            "toolu_01A09q90qw90lq917835lq9",
            "call_abc123",
            "550e8400-e29b-41d4-a716-446655440000",
        ] {
            assert_eq!(
                sanitize_metadata(id.to_owned()),
                Some(id.to_owned()),
                "benign id rejected: {id}"
            );
        }
        assert!(unsafe_plan_text("call/../x"));
        assert!(unsafe_plan_text("a:1"));
        for id in [
            "/Users/private/id",
            "api_key=secret",
            "sk-abcdefghijklmnopqrst",
            "https://user:pass@example.invalid",
            "file:///opt/tool/config",
            "pid=4242",
            "bad\nid",
        ] {
            assert_eq!(
                sanitize_metadata(id.to_owned()),
                None,
                "unsafe id accepted: {id}"
            );
        }
    }

    #[test]
    fn metadata_rejects_host_paths_and_credentials_without_breaking_benign_ids() {
        for id in [
            "/opt/tool/config".to_owned(),
            "cwd=C:/data/config.json".to_owned(),
            "path:/opt/tool/config".to_owned(),
            "C:/data/config.json".to_owned(),
            r"\\server\share\file".to_owned(),
            "file:///opt/tool/config".to_owned(),
            "password: hunter2".to_owned(),
            "gho_abcdefghijklmnopqrstuvwxyz".to_owned(),
            "a".repeat(48),
        ] {
            assert_eq!(
                sanitize_metadata(id.clone()),
                None,
                "unsafe metadata accepted: {id}"
            );
        }
        let long_mixed = "AbCdEfGhIjKlMnOpQrStUvWxYz012345".to_owned();
        assert!(unsafe_plan_text(&long_mixed));
        assert_eq!(sanitize_metadata(long_mixed.clone()), Some(long_mixed));
        for id in [
            "call/../x".to_owned(),
            "a:1".to_owned(),
            "toolu_01A09q90qw90lq917835lq9".to_owned(),
            "toolu_01A09q90qw90lq917835lq9ABCDEFGH".to_owned(),
            "call_abc123".to_owned(),
            "550e8400-e29b-41d4-a716-446655440000".to_owned(),
        ] {
            assert_eq!(
                sanitize_metadata(id.clone()),
                Some(id.clone()),
                "benign id rejected: {id}"
            );
        }
    }

    #[test]
    fn sk_prefix_requires_a_non_alphanumeric_boundary() {
        for line in [
            "ask-the-user-to-confirm-before-proceeding",
            "task-management-system-with-a-long-name",
            "risk-assessment-checklist-for-the-release",
            "disk-usage-report-from-the-production-cluster",
        ] {
            assert!(!unsafe_plan_text(line), "kebab-case slug rejected: {line}");
        }
        for line in [
            "sk-live-4f9a2c7b8d1e6f0a",
            "sk-abcdefghijklmnopqrst",
            "x sk-abcdefghijklmnopqrst",
        ] {
            assert!(unsafe_plan_text(line), "sk secret accepted: {line}");
            assert_eq!(sanitize_metadata(line.to_owned()), None);
        }
        assert!(!unsafe_plan_text("sk-short"));
    }

    #[test]
    fn credential_query_scan_is_bounded_on_dense_delimiters() {
        let dense = "?".repeat(32_768);
        let started = std::time::Instant::now();
        assert!(!unsafe_plan_text(&dense));
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "dense query scan took {elapsed:?}"
        );
        assert_eq!(sanitize_metadata(dense.clone()), Some(dense.clone()));
        // Percent-encoded 'sig' is recognized only by the query-name scanner.
        let encoded = format!("{dense}%73ig=canary");
        assert!(encoded.len() < MAX_METADATA_BYTES);
        assert!(unsafe_plan_text(&encoded));
        assert_eq!(
            sanitize_metadata(encoded),
            None,
            "dense credential query accepted"
        );
    }

    #[test]
    fn detects_padded_and_percent_encoded_credential_query_names() {
        let long_prefix = "ab-".repeat(30);
        for value in [
            format!("?{long_prefix}%74oken=canary"),
            format!("?{}sig=canary", " ".repeat(70)),
            format!("?{long_prefix}%73ig=canary"),
            format!("?{}%61pi_key=canary", "pad-".repeat(20)),
            format!("&{}%74oken=canary", "x_".repeat(40)),
            format!(";{}sig=canary", "p-".repeat(40)),
            format!("#{}%74oken=canary", "z-".repeat(40)),
        ] {
            assert!(
                unsafe_plan_text(&value),
                "padded credential query accepted: {value}"
            );
            assert_eq!(
                sanitize_metadata(value.clone()),
                None,
                "padded credential query metadata accepted: {value}"
            );
        }
        let benign = format!("https://example.invalid/x?{long_prefix}value=full");
        assert!(
            !unsafe_plan_text(&benign),
            "benign query rejected: {benign}"
        );
        assert_eq!(sanitize_metadata(benign.clone()), Some(benign));
    }

    #[test]
    fn tool_calls_preserve_benign_ids_that_would_fail_plan_rules() {
        let mut mapper = EventMapper::default();
        for (index, id) in ["call/../x", "a:1"].into_iter().enumerate() {
            let seq = index as u64 * 2 + 1;
            assert!(matches!(
                mapper.map(TurnFrame::ToolCall {
                    id: id.to_owned(),
                    name: "read".to_owned(),
                    input: Value::Null,
                }),
                FrameView::ToolCall { seq: actual, .. } if actual == seq
            ));
            assert!(matches!(
                mapper.map(TurnFrame::ToolCallUpdate {
                    id: id.to_owned(),
                    output: "ok".to_owned(),
                }),
                FrameView::ToolCallUpdate { id: actual, .. } if actual == id
            ));
        }
        assert!(matches!(
            mapper.map(TurnFrame::ToolCall {
                id: "file:///opt/tool/config".to_owned(),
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
    fn preserves_json_types_and_enforces_structural_bounds() {
        let input = json!({"null": null, "bool": true, "number": 1.5, "array": ["safe"]});
        assert_eq!(validate_input(input.clone()), Some(input));
        assert_eq!(validate_input(json!([1, 2, 3])), Some(json!([1, 2, 3])));
        assert_eq!(
            sanitize_metadata("safe".to_owned()),
            Some("safe".to_owned())
        );
        assert_eq!(sanitize_metadata("x".repeat(MAX_METADATA_BYTES + 1)), None);
        assert_eq!(
            validate_input(json!({"value": "x".repeat(MAX_TOOL_INPUT_BYTES)})),
            None
        );
        let mut nested = Value::Null;
        for _ in 0..66 {
            nested = json!([nested]);
        }
        assert_eq!(validate_input(nested), None);
    }
}
