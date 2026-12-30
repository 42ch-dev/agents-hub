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

/// Upper bound on the suffix held back between streamed deltas for open patterns.
const MAX_CARRY_CHARS: usize = 256;
const PEM_END: &str = "-----END ";
const PEM_KEY: &str = "PRIVATE KEY-----";
/// Bound on a partial `-----END ... PRIVATE KEY-----` marker retained inside a PEM block.
const MAX_PEM_END_CHARS: usize = 64;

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
/// A delta may split a path, secret or sensitive env value across frames. Each
/// push holds back the longest suffix that could still extend into a protected
/// token, redacts only the safe prefix, and returns that prefix. Long tokens and
/// paths switch to a suppressing state until their terminator, and PEM private
/// key bodies stay suppressed through their `-----END` marker. Call
/// [`Self::finish`] at turn end or before emitting a non-text frame.
pub struct RedactStream {
    redactor: Redactor,
    carry: String,
    mode: StreamMode,
}

#[derive(Clone, Copy)]
enum StreamMode {
    Normal,
    Pem,
    Secret(SecretKind),
}

#[derive(Clone, Copy)]
enum SecretKind {
    Path,
    Token(TokenKind),
    Bearer,
}

#[derive(Clone, Copy)]
enum TokenKind {
    Key,
    Alnum,
    Slack,
    Akia,
}

#[derive(Clone, Copy)]
enum HoldKind {
    Env,
    Literal,
    Path,
    Token(TokenKind),
    Bearer,
    PemOpen,
    PemComplete,
    PemHeaderPending,
}

impl RedactStream {
    /// Creates a stream redactor bound to the current process environment.
    #[must_use]
    pub fn new() -> Self {
        Self::with_redactor(Redactor::new())
    }

    fn with_redactor(redactor: Redactor) -> Self {
        Self {
            redactor,
            carry: String::new(),
            mode: StreamMode::Normal,
        }
    }

    /// Redacts `delta` together with any held suffix and returns the safe prefix.
    pub fn push(&mut self, delta: &str) -> String {
        if delta.is_empty() && self.carry.is_empty() {
            return String::new();
        }
        let mut buffer = std::mem::take(&mut self.carry);
        buffer.push_str(delta);
        let mut out = String::new();
        loop {
            if buffer.is_empty() {
                break;
            }
            match self.mode {
                StreamMode::Pem => {
                    if let Some(end) = pem_stream_end(&buffer) {
                        buffer.drain(..end);
                        self.mode = StreamMode::Normal;
                        continue;
                    }
                    let hold = pem_end_prefix_len(&buffer);
                    let cut = buffer.len() - hold;
                    self.carry = buffer[cut..].to_owned();
                    return out;
                }
                StreamMode::Secret(kind) => {
                    if let Some(pos) = first_terminator(&buffer, kind) {
                        buffer.drain(..pos);
                        self.mode = StreamMode::Normal;
                        continue;
                    }
                    return out;
                }
                StreamMode::Normal => {
                    let Some((pos, kind)) = self.hold_len(&buffer) else {
                        out.push_str(&self.redactor.text(&buffer));
                        return out;
                    };
                    let hold = buffer.len() - pos;
                    if hold <= MAX_CARRY_CHARS || matches!(kind, HoldKind::Env | HoldKind::Literal)
                    {
                        if pos > 0 {
                            out.push_str(&self.redactor.text(&buffer[..pos]));
                            buffer.drain(..pos);
                        }
                        self.carry = buffer;
                        return out;
                    }
                    if pos > 0 {
                        out.push_str(&self.redactor.text(&buffer[..pos]));
                        buffer.drain(..pos);
                    }
                    match kind {
                        HoldKind::Env | HoldKind::Literal => return out,
                        HoldKind::PemHeaderPending | HoldKind::PemComplete => {
                            out.push_str(&self.redactor.text(&buffer));
                            return out;
                        }
                        HoldKind::PemOpen => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Pem;
                            let hold = pem_end_prefix_len(&buffer);
                            let cut = buffer.len() - hold;
                            self.carry = buffer[cut..].to_owned();
                            return out;
                        }
                        HoldKind::Path => {
                            out.push_str(PATH_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Path);
                            continue;
                        }
                        HoldKind::Token(token) => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Token(token));
                            buffer.drain(..token_prefix_len(token));
                            continue;
                        }
                        HoldKind::Bearer => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Bearer);
                            if let Some(skip) = bearer_prefix_len(&buffer) {
                                buffer.drain(..skip);
                            }
                            continue;
                        }
                    }
                }
            }
        }
        out
    }

    /// Flushes the held suffix as redacted text and resets stream state.
    pub fn finish(&mut self) -> String {
        let mode = std::mem::replace(&mut self.mode, StreamMode::Normal);
        let carry = std::mem::take(&mut self.carry);
        match mode {
            // Suppressed PEM body fragments and open secrets must never be emitted.
            StreamMode::Pem | StreamMode::Secret(_) => String::new(),
            StreamMode::Normal => self.redactor.text(&carry),
        }
    }

    fn hold_len(&self, input: &str) -> Option<(usize, HoldKind)> {
        for (pos, _) in input.char_indices() {
            let rest = &input[pos..];
            if self
                .redactor
                .env_values
                .iter()
                .any(|value| value.starts_with(rest))
            {
                return Some((pos, HoldKind::Env));
            }
            let boundary = input[..pos].chars().next_back().is_none_or(is_boundary);
            if !boundary {
                continue;
            }
            if self.literal_prefix(rest) {
                return Some((pos, HoldKind::Literal));
            }
            if let Some(kind) = self.pattern_open(input, pos, rest) {
                return Some((pos, kind));
            }
        }
        None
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

    fn pattern_open(&self, input: &str, pos: usize, rest: &str) -> Option<HoldKind> {
        for root in &self.redactor.path_roots {
            if let Some(after) = rest.strip_prefix(root.as_str())
                && after.starts_with(['/', '\\'])
                && !after.chars().any(is_path_delimiter)
            {
                return Some(HoldKind::Path);
            }
        }
        if let Some(tail) = rest.strip_prefix("sk-")
            && tail.bytes().all(is_key_char)
        {
            return Some(HoldKind::Token(TokenKind::Key));
        }
        for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
            if let Some(tail) = rest.strip_prefix(prefix)
                && tail.bytes().all(is_ascii_alnum)
            {
                return Some(HoldKind::Token(TokenKind::Alnum));
            }
        }
        for prefix in ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"] {
            if let Some(tail) = rest.strip_prefix(prefix)
                && tail.bytes().all(is_slack_char)
            {
                return Some(HoldKind::Token(TokenKind::Slack));
            }
        }
        if let Some(tail) = rest.strip_prefix("AKIA")
            && tail.bytes().all(is_akia_char)
        {
            return Some(HoldKind::Token(TokenKind::Akia));
        }
        if let Some(tail) = rest.strip_prefix(BEARER_PREFIX) {
            let trimmed = tail.trim_start_matches(char::is_whitespace);
            let had_space = trimmed.len() != tail.len();
            if (had_space || tail.is_empty()) && trimmed.bytes().all(is_bearer_char) {
                return Some(HoldKind::Bearer);
            }
        }
        if rest.starts_with(PEM_BEGIN) {
            if let Some(header_end) = pem_header_end(input, pos) {
                if let Some(end) = pem_complete_end(input, header_end) {
                    return (end == input.len()).then_some(HoldKind::PemComplete);
                }
                return Some(HoldKind::PemOpen);
            }
            let tail = &input[pos + PEM_BEGIN.len()..];
            if !tail.contains(['\n', '\r']) && !tail.contains(PEM_KEY) {
                return Some(HoldKind::PemHeaderPending);
            }
        }
        None
    }
}

fn first_terminator(input: &str, kind: SecretKind) -> Option<usize> {
    for (pos, ch) in input.char_indices() {
        let allowed = match kind {
            SecretKind::Path => !is_path_delimiter(ch),
            SecretKind::Token(TokenKind::Key) => ch.is_ascii() && is_key_char(ch as u8),
            SecretKind::Token(TokenKind::Alnum) => ch.is_ascii() && is_ascii_alnum(ch as u8),
            SecretKind::Token(TokenKind::Slack) => ch.is_ascii() && is_slack_char(ch as u8),
            SecretKind::Token(TokenKind::Akia) => ch.is_ascii() && is_akia_char(ch as u8),
            SecretKind::Bearer => ch.is_ascii() && is_bearer_char(ch as u8),
        };
        if !allowed {
            return Some(pos);
        }
    }
    None
}

fn token_prefix_len(kind: TokenKind) -> usize {
    match kind {
        TokenKind::Key => "sk-".len(),
        TokenKind::Alnum => "ghp_".len(),
        TokenKind::Slack => "xoxb-".len(),
        TokenKind::Akia => "AKIA".len(),
    }
}

fn bearer_prefix_len(input: &str) -> Option<usize> {
    let tail = input.strip_prefix(BEARER_PREFIX)?;
    let rest = tail.trim_start_matches(char::is_whitespace);
    let whitespace = tail.len() - rest.len();
    (whitespace > 0).then_some(BEARER_PREFIX.len() + whitespace)
}

fn pem_stream_end(input: &str) -> Option<usize> {
    let mut search = 0;
    while let Some(offset) = input[search..].find(PEM_END) {
        let start = search + offset;
        let after_end = start + PEM_END.len();
        let rest = &input[after_end..];
        if let Some(key) = rest.find(PEM_KEY)
            && !rest[..key].contains(['\n', '\r'])
        {
            return Some(after_end + key + PEM_KEY.len());
        }
        search = start + 1;
    }
    None
}

fn pem_end_prefix_len(input: &str) -> usize {
    if let Some(pos) = input.rfind(PEM_END) {
        let tail = &input[pos..];
        if tail.len() <= MAX_PEM_END_CHARS
            && !tail.contains(['\n', '\r'])
            && !tail.contains(PEM_KEY)
        {
            return tail.len();
        }
    }
    let bytes = input.as_bytes();
    let max = PEM_END.len().min(bytes.len());
    for len in (1..=max).rev() {
        if bytes[bytes.len() - len..] == PEM_END.as_bytes()[..len] {
            return len;
        }
    }
    0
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

fn pem_header_end(input: &str, index: usize) -> Option<usize> {
    let rest = input.get(index..)?;
    if !rest.starts_with(PEM_BEGIN) {
        return None;
    }
    let after_begin = index + PEM_BEGIN.len();
    let marker = input.get(after_begin..)?.find(PEM_KEY)?;
    if marker > 0 && input[after_begin..after_begin + marker].contains(['\n', '\r']) {
        return None;
    }
    Some(after_begin + marker + PEM_KEY.len())
}

fn pem_complete_end(input: &str, header_end: usize) -> Option<usize> {
    let tail = input.get(header_end..)?;
    let end_marker = tail.find(PEM_END)?;
    let after_end = header_end + end_marker + PEM_END.len();
    let key_marker = input.get(after_end..)?.find(PEM_KEY)?;
    if input[after_end..after_end + key_marker].contains(['\n', '\r']) {
        return None;
    }
    Some(after_end + key_marker + PEM_KEY.len())
}

fn pem_end(input: &str, index: usize) -> Option<usize> {
    let header_end = pem_header_end(input, index)?;
    Some(pem_complete_end(input, header_end).unwrap_or(input.len()))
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
        let mut stream = RedactStream::with_redactor(redactor());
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
        out.push_str(&stream.finish());
        assert_eq!(out, "see <path> <redacted> <redacted> done");
        assert!(!out.contains(&path), "{out}");
        assert!(!out.contains(&token), "{out}");
        assert!(!out.contains(env), "{out}");

        let mut held = RedactStream::with_redactor(redactor());
        assert!(held.push("/Us").is_empty());
        assert!(held.push(&path[3..]).is_empty());
        assert_eq!(held.finish(), "<path>");
        assert!(held.finish().is_empty());
        assert_eq!(held.push("plain"), "plain");
    }

    fn feed(stream: &mut RedactStream, input: &str, chunk: usize) -> String {
        let mut out = String::new();
        for piece in input.as_bytes().chunks(chunk) {
            let piece = std::str::from_utf8(piece).expect("ascii test chunks");
            out.push_str(&stream.push(piece));
        }
        out.push_str(&stream.finish());
        out
    }

    #[test]
    fn stream_redacts_long_pem_body_split_across_deltas() {
        let mut stream = RedactStream::with_redactor(redactor());
        let body = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo".repeat(12);
        let pem = format!("{PEM_BEGIN}PRIVATE KEY-----\n{body}\n{PEM_END}PRIVATE KEY-----");
        let out = feed(&mut stream, &format!("before {pem} after"), 20);
        assert_eq!(out, "before <redacted> after");
        assert!(
            !out.contains("QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo"),
            "{out}"
        );
        assert!(!out.contains("PRIVATE KEY"), "{out}");
        assert!(body.len() > MAX_CARRY_CHARS);
    }

    #[test]
    fn stream_redacts_long_env_path_and_tokens_split_across_deltas() {
        let env = format!("env-long-canary-{}-env-tail-canary", "e".repeat(280));
        let env_redactor = Redactor {
            home: String::new(),
            env_values: vec![env.clone()],
            path_roots: Vec::new(),
        };
        let mut stream = RedactStream::with_redactor(env_redactor);
        let out = feed(&mut stream, &format!("value {env} done"), 17);
        assert_eq!(out, "value <redacted> done");
        assert!(!out.contains("env-long-canary"), "{out}");
        assert!(!out.contains("env-tail-canary"), "{out}");

        let path = format!("/Users/long-victim-9f27/{}-path-tail", "p".repeat(300));
        let mut stream = RedactStream::with_redactor(redactor());
        let out = feed(&mut stream, &format!("open {path} done"), 21);
        assert_eq!(out, "open <path> done");
        assert!(!out.contains("path-tail"), "{out}");

        for token in [
            format!("sk-{}keytail", "k".repeat(300)),
            format!("ghp_{}ghtail", "g".repeat(300)),
            format!("xoxb-{}slacktail", "s".repeat(300)),
            format!("AKIA{}AKIATAIL", "A".repeat(300)),
            format!("Bearer {}bearertail", "b".repeat(300)),
        ] {
            let mut stream = RedactStream::with_redactor(redactor());
            let out = feed(&mut stream, &format!("auth {token} done"), 23);
            assert_eq!(out, "auth <redacted> done", "{token}");
            assert!(!out.contains("tail"), "{out}");
        }
    }

    #[test]
    fn stream_holds_mid_word_single_char_env_prefix() {
        let env = "ABCDEFGH";
        let text_redactor = Redactor {
            home: String::new(),
            env_values: vec![env.to_owned()],
            path_roots: Vec::new(),
        };
        assert_eq!(text_redactor.text(&format!("foo{env}")), "foo<redacted>");

        let mut stream = RedactStream::with_redactor(Redactor {
            home: String::new(),
            env_values: vec![env.to_owned()],
            path_roots: Vec::new(),
        });
        let mut out = stream.push("fooA");
        out.push_str(&stream.push("BCDEFGH"));
        out.push_str(&stream.finish());
        assert_eq!(out, "foo<redacted>");
        assert!(!out.contains(env), "{out}");
    }

    #[test]
    fn stream_passes_normal_text_promptly() {
        let mut stream = RedactStream::with_redactor(redactor());
        assert_eq!(stream.push("plain streaming text"), "plain streaming text");
        assert!(stream.finish().is_empty());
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
