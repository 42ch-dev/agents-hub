//! Shared redaction for host paths, secret patterns and sensitive environment values.

use serde_json::Value;

const HOME_MARKER: &str = "<home>";
const PATH_MARKER: &str = "<path>";
const REDACTED_MARKER: &str = "<redacted>";

const SENSITIVE_ENV_MARKERS: [&str; 8] = [
    "TOKEN",
    "SECRET",
    "KEY",
    "PASSWORD",
    "PASS",
    "AUTH",
    "CREDENTIAL",
    "COOKIE",
];

const PATH_PREFIXES: [&str; 6] = [
    concat!("/", "Users", "/"),
    "/home/",
    "/private/",
    "/tmp/",
    "/var/folders/",
    "C:\\Users\\",
];

/// Replaces the process HOME prefix, sensitive env values, host paths and secret patterns.
#[must_use]
pub fn redact_text(input: &str) -> String {
    Redactor::new().text(input)
}

/// Recursively redacts every string value in a JSON value.
pub fn redact_json(value: &mut Value) {
    Redactor::new().json(value);
}

struct Redactor {
    home: String,
    env_values: Vec<String>,
}

impl Redactor {
    fn new() -> Self {
        let home = std::env::var("HOME")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var("USERPROFILE")
                    .ok()
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_default();
        let mut env_values: Vec<String> = std::env::vars()
            .filter(|(key, value)| value.len() >= 8 && is_sensitive_env_key(key))
            .map(|(_, value)| value)
            .collect();
        env_values
            .sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
        env_values.dedup();
        Self { home, env_values }
    }

    fn text(&self, input: &str) -> String {
        let mut text = input.to_owned();
        for value in &self.env_values {
            if text.contains(value.as_str()) {
                text = text.replace(value.as_str(), REDACTED_MARKER);
            }
        }
        let home = self.home.trim_end_matches(['/', '\\']);
        if home.len() > 1 && text.contains(home) {
            text = text.replace(home, HOME_MARKER);
        }
        redact_patterns(&text)
    }

    fn json(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                if let Some(redacted) = self.try_text(text) {
                    *text = redacted;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.json(item);
                }
            }
            Value::Object(map) => {
                for item in map.values_mut() {
                    self.json(item);
                }
            }
            _ => {}
        }
    }

    fn try_text(&self, input: &str) -> Option<String> {
        let redacted = self.text(input);
        (redacted != input).then_some(redacted)
    }
}

fn is_sensitive_env_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    SENSITIVE_ENV_MARKERS
        .iter()
        .any(|marker| key.contains(marker))
}

fn redact_patterns(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        let boundary = input[..index].chars().next_back().is_none_or(is_boundary);
        if boundary {
            if let Some(end) = pem_end(input, index) {
                out.push_str(REDACTED_MARKER);
                index = end;
                continue;
            }
            if let Some(end) = secret_end(input, index) {
                out.push_str(REDACTED_MARKER);
                index = end;
                continue;
            }
            if let Some(end) = path_end(input, index) {
                out.push_str(PATH_MARKER);
                index = end;
                continue;
            }
        }
        let Some(ch) = input[index..].chars().next() else {
            break;
        };
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn is_boundary(prev: char) -> bool {
    !(prev.is_alphanumeric() || matches!(prev, '_' | '-' | '.'))
}

fn path_end(input: &str, index: usize) -> Option<usize> {
    let rest = &input[index..];
    let prefix = PATH_PREFIXES
        .iter()
        .find(|prefix| rest.starts_with(**prefix))?;
    let content_start = index + prefix.len();
    let mut end = content_start;
    while end < input.len() {
        let ch = input[end..].chars().next()?;
        if ch.is_whitespace()
            || matches!(
                ch,
                '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '>' | '<' | '`' | '&' | '?' | '#' | '|'
            )
        {
            break;
        }
        end += ch.len_utf8();
    }
    while end > content_start && input[..end].ends_with('.') {
        end -= 1;
    }
    (end > content_start).then_some(end)
}

fn secret_end(input: &str, index: usize) -> Option<usize> {
    if let Some(end) = token_after(input, index, "sk-", 8, is_key_char) {
        return Some(end);
    }
    for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        if let Some(end) = token_after(input, index, prefix, 8, is_ascii_alnum) {
            return Some(end);
        }
    }
    for prefix in ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"] {
        if let Some(end) = token_after(input, index, prefix, 8, is_slack_char) {
            return Some(end);
        }
    }
    if let Some(end) = token_after(input, index, "AKIA", 16, is_akia_char) {
        return Some(end);
    }
    bearer_end(input, index)
}

fn bearer_end(input: &str, index: usize) -> Option<usize> {
    let rest = input.get(index..)?;
    if !rest.starts_with("Bearer") {
        return None;
    }
    let bytes = input.as_bytes();
    let mut cursor = index + "Bearer".len();
    let whitespace_start = cursor;
    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    if cursor == whitespace_start {
        return None;
    }
    let token_start = cursor;
    while cursor < bytes.len() && is_bearer_char(bytes[cursor]) {
        cursor += 1;
    }
    (cursor - token_start >= 8).then_some(cursor)
}

fn token_after(
    input: &str,
    index: usize,
    prefix: &str,
    min_len: usize,
    allowed: fn(u8) -> bool,
) -> Option<usize> {
    let rest = input.get(index..)?;
    if !rest.starts_with(prefix) {
        return None;
    }
    let bytes = input.as_bytes();
    let mut cursor = index + prefix.len();
    let start = cursor;
    while cursor < bytes.len() && allowed(bytes[cursor]) {
        cursor += 1;
    }
    (cursor - start >= min_len).then_some(cursor)
}

fn pem_end(input: &str, index: usize) -> Option<usize> {
    let rest = input.get(index..)?;
    const BEGIN: &str = "-----BEGIN ";
    const KEY: &str = "PRIVATE KEY-----";
    if !rest.starts_with(BEGIN) {
        return None;
    }
    let after_begin = index + BEGIN.len();
    let marker = input.get(after_begin..)?.find(KEY)?;
    let header_end = after_begin + marker + KEY.len();
    if marker > 0 && input[after_begin..after_begin + marker].contains(['\n', '\r']) {
        return None;
    }
    let tail = input.get(header_end..)?;
    if let Some(end_marker) = tail.find("-----END ") {
        let after_end = header_end + end_marker + "-----END ".len();
        if let Some(key_marker) = input.get(after_end..)?.find(KEY) {
            let end = after_end + key_marker + KEY.len();
            if !input[after_end..after_end + key_marker].contains(['\n', '\r']) {
                return Some(end);
            }
        }
    }
    Some(input.len())
}

fn is_ascii_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_slack_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-'
}

fn is_bearer_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
}

fn is_akia_char(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn host_path() -> String {
        ["", "Users", "fake-victim-9f27", ".ssh", "id_rsa"].join("/")
    }

    fn secret_token() -> String {
        ["sk", "-", "leakcanary123456789"].concat()
    }

    fn redactor() -> Redactor {
        Redactor {
            home: ["", "Users", "alice"].join("/"),
            env_values: vec!["env-leak-canary-123456".to_owned()],
        }
    }

    #[test]
    fn redacts_home_host_paths_and_env_values() {
        let redactor = redactor();
        let home = ["", "Users", "alice"].join("/");
        let home_file = format!("{home}/.ssh/id_rsa");
        assert_eq!(
            redactor.text(&format!("read {home_file}")),
            "read <home>/.ssh/id_rsa"
        );

        let path = host_path();
        assert_eq!(
            redactor.text(&format!("open {path} token=ok")),
            "open <path> token=ok"
        );
        let home_dir_path = ["", "home", "bob", "secret.txt"].join("/");
        assert_eq!(
            redactor.text(&format!("path={home_dir_path}")),
            "path=<path>"
        );
        let tmp_path = ["", "tmp", "cache", "file"].join("/");
        assert_eq!(redactor.text(&format!("see {tmp_path}.")), "see <path>.");
        let windows_path = ["C:", "Users", "bob", "secret.txt"].join("\\");
        assert_eq!(redactor.text(&windows_path), "<path>");
        assert_eq!(redactor.text("env-leak-canary-123456"), "<redacted>");
    }

    #[test]
    fn redacts_common_secret_patterns() {
        let redactor = redactor();
        for secret in [
            secret_token(),
            ["ghp", "_", "abcdefgh12345678"].concat(),
            ["xoxb", "-", "1234567890-abc"].concat(),
            ["AKIA", "ABCDEFGHIJKLMNOP"].concat(),
            ["Bearer ", "abcdefgh123456"].concat(),
        ] {
            assert_eq!(
                redactor.text(&format!("value {secret} end")),
                "value <redacted> end"
            );
        }
        let pem = [
            "-----BEGIN ",
            "PRIVATE KEY-----\n",
            "MIIEexamplekeymaterial\n",
            "-----END ",
            "PRIVATE KEY-----",
        ]
        .concat();
        assert_eq!(
            redactor.text(&format!("key:\n{pem}\nend")),
            "key:\n<redacted>\nend"
        );
    }

    #[test]
    fn preserves_urls_model_ids_and_redacts_json_values() {
        let redactor = redactor();
        let url = "https://example.com/docs/home/getting-started?model=mock-model-2";
        assert_eq!(redactor.text(url), url);
        assert_eq!(redactor.text("mock-model-2"), "mock-model-2");

        let path = host_path();
        let token = secret_token();
        let mut value = json!({
            "path": path,
            "nested": [format!("stderr: {token}"), 42],
        });
        redactor.json(&mut value);
        assert_eq!(value["path"], "<path>");
        assert_eq!(value["nested"][0], "stderr: <redacted>");
        assert_eq!(value["nested"][1], 42);
    }
}
