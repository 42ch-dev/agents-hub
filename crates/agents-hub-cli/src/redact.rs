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

const PATH_PREFIXES: [&str; 7] = [
    concat!("/", "Users"),
    "/home",
    "/private",
    "/tmp",
    "/var/folders",
    "C:\\Users",
    "/var/tmp",
];

// JSON object keys and numeric scalars are redacted by the same text pass as strings.

const TEMP_ENV_KEYS: [&str; 3] = ["TMPDIR", "TEMP", "TMP"];

const SECRET_PREFIXES: [&str; 12] = [
    "sk-", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-",
    "AKIA",
];

const BEARER_PREFIX: &str = "Bearer";
const PEM_BEGIN: &str = "-----BEGIN ";

/// Upper bound on the suffix held back between streamed deltas.
const MAX_CARRY_CHARS: usize = 256;

/// Replaces the process HOME prefix, sensitive env values, host paths and secret patterns.
#[must_use]
pub fn redact_text(input: &str) -> String {
    Redactor::new().text(input)
}

/// Recursively redacts JSON string values, object keys, and sensitive numbers.
pub fn redact_json(value: &mut Value) {
    Redactor::new().json(value);
}

/// Cross-frame redaction for streamed text and thought deltas.
///
/// A delta may split a path, secret or sensitive env value across frames, so
/// each push holds back the longest suffix that could still extend into a
/// protected token, redacts only the safe prefix, and returns that prefix.
/// Call [`Self::finish`] at turn end or before emitting a non-text frame.
pub struct RedactStream {
    redactor: Redactor,
    carry: String,
}

impl RedactStream {
    /// Creates a stream redactor bound to the current process environment.
    #[must_use]
    pub fn new() -> Self {
        Self {
            redactor: Redactor::new(),
            carry: String::new(),
        }
    }

    /// Redacts `delta` together with any held suffix and returns the safe prefix.
    pub fn push(&mut self, delta: &str) -> String {
        if delta.is_empty() && self.carry.is_empty() {
            return String::new();
        }
        let mut combined = std::mem::take(&mut self.carry);
        combined.push_str(delta);
        let hold = self.hold_len(&combined);
        if hold > MAX_CARRY_CHARS {
            // shortcut: token longer than the carry cap flushes without tail continuation, raise the cap if longer streams need continuity
            return self.redactor.text(&combined);
        }
        let cut = combined.len() - hold;
        self.carry = combined[cut..].to_owned();
        if cut == 0 {
            return String::new();
        }
        self.redactor.text(&combined[..cut])
    }

    /// Flushes the held suffix as redacted text and empties the carry buffer.
    pub fn finish(&mut self) -> String {
        let carry = std::mem::take(&mut self.carry);
        self.redactor.text(&carry)
    }

    fn hold_len(&self, input: &str) -> usize {
        for (pos, _) in input.char_indices() {
            let rest = &input[pos..];
            let boundary = input[..pos].chars().next_back().is_none_or(is_boundary);
            let env_prefix = self
                .redactor
                .env_values
                .iter()
                .any(|value| value.starts_with(rest));
            // A single mid-word character matching the first character of an env
            // value would stall ordinary streaming text; two or more still catch splits.
            if env_prefix && (boundary || rest.chars().nth(1).is_some()) {
                return input.len() - pos;
            }
            if !boundary {
                continue;
            }
            if self.literal_prefix(rest) || self.pattern_open(input, pos, rest) {
                return input.len() - pos;
            }
        }
        0
    }

    fn literal_prefix(&self, rest: &str) -> bool {
        let home = self.redactor.home.trim_end_matches(['/', '\\']);
        (home.len() > 1 && home.starts_with(rest))
            || self
                .redactor
                .path_roots
                .iter()
                .any(|root| root.starts_with(rest))
            || SECRET_PREFIXES
                .iter()
                .any(|prefix| prefix.starts_with(rest))
            || BEARER_PREFIX.starts_with(rest)
            || PEM_BEGIN.starts_with(rest)
    }

    fn pattern_open(&self, input: &str, pos: usize, rest: &str) -> bool {
        for root in &self.redactor.path_roots {
            if let Some(after) = rest.strip_prefix(root.as_str())
                && after.starts_with(['/', '\\'])
                && !after.chars().any(is_path_delimiter)
            {
                return true;
            }
        }
        if let Some(tail) = rest.strip_prefix("sk-")
            && tail.bytes().all(is_key_char)
        {
            return true;
        }
        for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
            if let Some(tail) = rest.strip_prefix(prefix)
                && tail.bytes().all(is_ascii_alnum)
            {
                return true;
            }
        }
        for prefix in ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"] {
            if let Some(tail) = rest.strip_prefix(prefix)
                && tail.bytes().all(is_slack_char)
            {
                return true;
            }
        }
        if let Some(tail) = rest.strip_prefix("AKIA")
            && tail.bytes().all(is_akia_char)
        {
            return true;
        }
        if let Some(tail) = rest.strip_prefix(BEARER_PREFIX) {
            let trimmed = tail.trim_start_matches(char::is_whitespace);
            let had_space = trimmed.len() != tail.len();
            if (had_space || tail.is_empty()) && trimmed.bytes().all(is_bearer_char) {
                return true;
            }
        }
        rest.starts_with(PEM_BEGIN) && pem_end(input, pos).is_none_or(|end| end == input.len())
    }
}

struct Redactor {
    home: String,
    env_values: Vec<String>,
    path_roots: Vec<String>,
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
            .filter(|(key, value)| !value.is_empty() && is_sensitive_env_key(key))
            .map(|(_, value)| value)
            .collect();
        env_values
            .sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
        env_values.dedup();
        let path_roots = path_roots();
        Self {
            home,
            env_values,
            path_roots,
        }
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
            text = replace_home(&text, home);
        }
        redact_patterns(&text, &self.path_roots)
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
            Value::Number(number) => {
                if self.try_text(&number.to_string()).is_some() {
                    *value = Value::String(REDACTED_MARKER.to_owned());
                }
            }
            Value::Object(map) => {
                let old = std::mem::take(map);
                let mut entries: Vec<(String, String, Value)> = old
                    .into_iter()
                    .map(|(key, value)| (self.text(&key), key, value))
                    .collect();
                // Sort by (redacted key, original key) so collisions overwrite deterministically.
                entries
                    .sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
                for (key, _, mut value) in entries {
                    self.json(&mut value);
                    map.insert(key, value);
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

fn path_roots() -> Vec<String> {
    let mut roots: Vec<String> = PATH_PREFIXES
        .iter()
        .map(|root| (*root).to_owned())
        .collect();
    let mut temp_dirs = vec![std::env::temp_dir().to_string_lossy().into_owned()];
    for key in TEMP_ENV_KEYS {
        if let Ok(value) = std::env::var(key) {
            temp_dirs.push(value);
        }
    }
    for temp_dir in temp_dirs {
        let trimmed = temp_dir.trim_end_matches(['/', '\\']);
        if !trimmed.is_empty() && trimmed != "/" {
            roots.push(trimmed.to_owned());
        }
    }
    roots.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    roots.dedup();
    roots
}

fn is_sensitive_env_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    SENSITIVE_ENV_MARKERS
        .iter()
        .any(|marker| key.contains(marker))
}

fn redact_patterns(input: &str, path_roots: &[String]) -> String {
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
            if let Some(end) = path_end(input, index, path_roots) {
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

fn replace_home(text: &str, home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find(home) {
        let start = cursor + offset;
        let end = start + home.len();
        // Only replace HOME at a path boundary so sibling paths like <home>-other stay for path redaction.
        let before_ok = text[..start].chars().next_back().is_none_or(is_boundary);
        let after_ok = text[end..].chars().next().is_none_or(is_boundary);
        if before_ok && after_ok {
            out.push_str(&text[cursor..start]);
            out.push_str(HOME_MARKER);
        } else {
            out.push_str(&text[cursor..end]);
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn is_boundary(prev: char) -> bool {
    !(prev.is_alphanumeric() || matches!(prev, '_' | '-' | '.'))
}

fn path_end(input: &str, index: usize, roots: &[String]) -> Option<usize> {
    let rest = &input[index..];
    let root = roots.iter().find(|root| {
        rest.starts_with(root.as_str())
            && rest[root.len()..]
                .chars()
                .next()
                .is_none_or(|ch| matches!(ch, '/' | '\\'))
    })?;
    let root_end = index + root.len();
    let mut end = root_end;
    while end < input.len() {
        let ch = input[end..].chars().next()?;
        if is_path_delimiter(ch) {
            break;
        }
        end += ch.len_utf8();
    }
    while end > root_end && input[..end].ends_with('.') {
        end -= 1;
    }
    (end > index).then_some(end)
}

fn is_path_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '>' | '<' | '`' | '&' | '?' | '#' | '|'
        )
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
    const KEY: &str = "PRIVATE KEY-----";
    if !rest.starts_with(PEM_BEGIN) {
        return None;
    }
    let after_begin = index + PEM_BEGIN.len();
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
            path_roots: PATH_PREFIXES
                .iter()
                .map(|root| (*root).to_owned())
                .collect(),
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
        let var_tmp_path = ["", "var", "tmp", "secret-tmp-file"].join("/");
        assert_eq!(
            redactor.text(&format!("open {var_tmp_path} now")),
            "open <path> now"
        );
        assert_eq!(redactor.text(&var_tmp_path), "<path>");
    }

    #[test]
    fn home_prefix_replacement_respects_path_boundaries() {
        let redactor = redactor();
        let home = ["", "Users", "alice"].join("/");
        let suffix = ["", "secret.txt"].join("/");
        let collision = format!("{home}-other{suffix}");
        let output = redactor.text(&collision);
        assert_eq!(output, "<path>");
        assert!(!output.contains("alice-other"));
        assert!(!output.contains("-other"));

        for suffix in ["-other", ".bak", "_other", "2"] {
            let path = format!("{home}{suffix}{}", ["", "secret.txt"].join("/"));
            let output = redactor.text(&format!("open {path}"));
            assert_eq!(output, "open <path>", "{suffix}");
            assert!(!output.contains(&format!("alice{suffix}")), "{suffix}");
        }

        assert_eq!(
            redactor.text(&format!("{home}/.ssh/id_rsa")),
            "<home>/.ssh/id_rsa"
        );
        assert_eq!(redactor.text(&home), "<home>");
        assert_eq!(redactor.text(&format!("{home}, next")), "<home>, next");
        assert_eq!(redactor.text(&format!("\"{home}\"")), "\"<home>\"");
        assert_eq!(redactor.text(&format!("path={home}")), "path=<home>");
    }

    #[test]
    fn redacts_short_env_values_longest_first() {
        let redactor = Redactor {
            home: String::new(),
            env_values: vec![
                "longer-value".to_owned(),
                "abc123".to_owned(),
                "hunter2".to_owned(),
            ],
            path_roots: Vec::new(),
        };
        assert_eq!(
            redactor.text("token=abc123 pass=hunter2 longer=longer-value"),
            "token=<redacted> pass=<redacted> longer=<redacted>"
        );
        assert_eq!(redactor.text("abc"), "abc");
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

    #[test]
    fn redacts_json_object_keys() {
        let redactor = Redactor {
            home: String::new(),
            env_values: vec!["73910482".to_owned(), "env-leak-canary-123456".to_owned()],
            path_roots: PATH_PREFIXES
                .iter()
                .map(|root| (*root).to_owned())
                .collect(),
        };
        let path = host_path();
        let token = secret_token();
        let mut value = json!({
            path.clone(): "keypath",
            "env-leak-canary-123456": "keyenv",
            "normal": "keep",
        });
        redactor.json(&mut value);
        assert_eq!(value["<path>"], "keypath");
        assert_eq!(value["normal"], "keep");
        assert_eq!(value["<redacted>"], "keyenv");
        let serialized = serde_json::to_string(&value).expect("serialize");
        assert!(!serialized.contains(&path), "{serialized}");
        assert!(
            !serialized.contains("env-leak-canary-123456"),
            "{serialized}"
        );

        let mut secret_key = json!({token.clone(): "keytoken"});
        redactor.json(&mut secret_key);
        assert_eq!(secret_key["<redacted>"], "keytoken");
        let serialized = serde_json::to_string(&secret_key).expect("serialize");
        assert!(!serialized.contains(&token), "{serialized}");
    }

    #[test]
    fn redacts_json_numbers_matching_sensitive_env_and_preserves_others() {
        let redactor = Redactor {
            home: String::new(),
            env_values: vec!["73910482".to_owned(), "1234".to_owned()],
            path_roots: Vec::new(),
        };
        let mut value = json!({
            "pin": 73910482,
            "embedded": 987123456,
            "plain": 42,
            "bool": true,
            "array": [73910482, "str", false, null],
        });
        redactor.json(&mut value);
        assert_eq!(value["pin"], "<redacted>");
        assert_eq!(value["embedded"], "<redacted>");
        assert_eq!(value["plain"], 42);
        assert_eq!(value["bool"], Value::Bool(true));
        assert_eq!(value["array"][0], "<redacted>");
        assert_eq!(value["array"][1], "str");
        assert_eq!(value["array"][2], Value::Bool(false));
        assert_eq!(value["array"][3], Value::Null);
    }

    #[test]
    fn stream_redacts_patterns_split_across_deltas() {
        let mut stream = RedactStream {
            redactor: redactor(),
            carry: String::new(),
        };
        let path = host_path();
        let token = secret_token();
        let env = "env-leak-canary-123456";
        let mut out = String::new();
        out.push_str(&stream.push("see /Us"));
        out.push_str(&stream.push(&format!("{} ", &path[3..])));
        out.push_str(&stream.push("sk-"));
        out.push_str(&stream.push(&format!("{} ", &token[3..])));
        out.push_str(&stream.push("env-leak"));
        out.push_str(&stream.push("-canary-123456 "));
        out.push_str(&stream.push("done"));
        assert_eq!(out, "see <path> <redacted> <redacted> done");
        assert!(!out.contains(&path), "{out}");
        assert!(!out.contains(&token), "{out}");
        assert!(!out.contains(env), "{out}");

        let mut held = RedactStream {
            redactor: redactor(),
            carry: String::new(),
        };
        assert!(held.push("/Us").is_empty());
        assert!(held.push(&path[3..]).is_empty());
        assert_eq!(held.finish(), "<path>");
        assert!(held.finish().is_empty());
        assert_eq!(held.push("plain"), "plain");
    }

    #[test]
    fn redacts_json_key_collisions_deterministically() {
        let redactor = Redactor {
            home: String::new(),
            env_values: vec!["secret-alpha".to_owned(), "secret-zulu".to_owned()],
            path_roots: Vec::new(),
        };
        let mut left = json!({"secret-zulu": "z", "secret-alpha": "a"});
        let mut right = json!({"secret-alpha": "a", "secret-zulu": "z"});
        redactor.json(&mut left);
        redactor.json(&mut right);
        assert_eq!(left["<redacted>"], "z");
        assert_eq!(left, right);
    }
}
