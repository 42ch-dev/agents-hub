//! Shared redaction for host paths, secret patterns and sensitive environment values.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock};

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

const PATH_PREFIXES: [&str; 8] = [
    concat!("/", "Users"),
    "/home",
    "/private",
    "/tmp",
    "/var/folders",
    "C:\\Users",
    "C:/Users",
    "/var/tmp",
];

const TEMP_ENV_KEYS: [&str; 3] = ["TMPDIR", "TEMP", "TMP"];

const SECRET_PREFIXES: [&str; 16] = [
    "sk-",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "xoxb-",
    "xoxa-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "AKIA",
    "AIza",
    "ASIA",
    "eyJ",
];

const BEARER_KEYWORDS: [&str; 2] = ["Bearer", "Basic"];
const URL_SCHEME_PREFIXES: [&str; 2] = ["https://", "http://"];
const PEM_BEGIN: &str = "-----BEGIN ";

/// Upper bound on the suffix held back between streamed deltas for open patterns.
const MAX_CARRY_CHARS: usize = 256;
const PEM_END: &str = "-----END ";
const PEM_KEYS: [&str; 2] = ["PGP PRIVATE KEY BLOCK-----", "PRIVATE KEY-----"];
/// Bound on a marker search on the current PEM header/end line.
const MAX_PEM_END_CHARS: usize = 64;
/// Upper bound on concurrently tracked `tool_call_id` stream pairs.
const MAX_TOOL_STREAMS: usize = 64;

/// Protocol fields whose keys and values are never rewritten by redaction.
const PROTECTED_PROTOCOL_KEYS: [&str; 20] = [
    "sessionId",
    "runtime",
    "handle",
    "kind",
    "type",
    "status",
    "stop",
    "profile",
    "permission",
    "class",
    "reason",
    "leader",
    "tree",
    "abort",
    "cleanup",
    "refusal",
    "stage",
    "driver",
    "decision",
    "protocolCode",
];

fn is_protected_protocol_key(key: &str) -> bool {
    PROTECTED_PROTOCOL_KEYS.contains(&key)
}

/// Replaces the process HOME prefix, sensitive env values, host paths and secret patterns.
#[must_use]
pub fn redact_text(input: &str) -> String {
    Redactor::shared().text(input)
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
    redactor: Arc<Redactor>,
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
    Url,
}

#[derive(Clone, Copy)]
enum TokenKind {
    Key,
    Alnum,
    GithubPat,
    Slack,
    Akia,
    Google,
    Asia,
    Jwt,
}

#[derive(Clone, Copy)]
enum HoldKind {
    Env,
    Literal,
    Path,
    Token(TokenKind),
    Bearer,
    Url,
    UrlPending,
    PemOpen,
    PemComplete,
    PemHeaderPending,
}

enum UrlState {
    Complete,
    Pending,
}

impl RedactStream {
    pub(crate) fn with_redactor(redactor: Arc<Redactor>) -> Self {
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
        let mut cursor = 0usize;
        let mut out = String::new();
        while cursor < buffer.len() {
            let slice = &buffer[cursor..];
            match self.mode {
                StreamMode::Pem => {
                    if let Some(end) = pem_stream_end(slice) {
                        cursor += end;
                        self.mode = StreamMode::Normal;
                        continue;
                    }
                    let hold = pem_end_prefix_len(slice);
                    let cut = buffer.len() - hold;
                    self.carry = if cut == 0 {
                        buffer
                    } else {
                        buffer[cut..].to_owned()
                    };
                    return out;
                }
                StreamMode::Secret(kind) => {
                    if let Some(pos) = first_terminator(slice, kind) {
                        cursor += pos;
                        self.mode = StreamMode::Normal;
                        continue;
                    }
                    return out;
                }
                StreamMode::Normal => {
                    let Some((pos, kind)) = self.hold_len(slice) else {
                        out.push_str(&self.redactor.text(slice));
                        return out;
                    };
                    let hold = slice.len() - pos;
                    // A complete PEM span is resolved even when it exceeds the carry cap.
                    let flush_pem = matches!(kind, HoldKind::PemComplete);
                    if !flush_pem
                        && (hold <= MAX_CARRY_CHARS
                            || matches!(kind, HoldKind::Env | HoldKind::Literal))
                    {
                        if pos > 0 {
                            out.push_str(&self.redactor.text(&slice[..pos]));
                            cursor += pos;
                        }
                        self.carry = if cursor == 0 {
                            buffer
                        } else {
                            buffer[cursor..].to_owned()
                        };
                        return out;
                    }
                    if pos > 0 {
                        out.push_str(&self.redactor.text(&slice[..pos]));
                        cursor += pos;
                    }
                    let slice = &buffer[cursor..];
                    match kind {
                        HoldKind::Env | HoldKind::Literal => return out,
                        HoldKind::PemHeaderPending => {
                            out.push_str(&self.redactor.text(slice));
                            return out;
                        }
                        HoldKind::PemComplete => {
                            let end = pem_end(slice, 0).unwrap_or(slice.len());
                            out.push_str(REDACTED_MARKER);
                            cursor += end;
                            continue;
                        }
                        HoldKind::UrlPending => {
                            // The authority exceeds the carry cap: suppress until the URL closes.
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Url);
                            continue;
                        }
                        HoldKind::PemOpen => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Pem;
                            let hold = pem_end_prefix_len(slice);
                            let cut = buffer.len() - hold;
                            self.carry = if cut == 0 {
                                buffer
                            } else {
                                buffer[cut..].to_owned()
                            };
                            return out;
                        }
                        HoldKind::Path => {
                            out.push_str(PATH_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Path);
                            continue;
                        }
                        HoldKind::Url => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Url);
                            continue;
                        }
                        HoldKind::Token(token) => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Token(token));
                            cursor += token_prefix_len(token);
                            continue;
                        }
                        HoldKind::Bearer => {
                            out.push_str(REDACTED_MARKER);
                            self.mode = StreamMode::Secret(SecretKind::Bearer);
                            if let Some(skip) = bearer_prefix_len(slice) {
                                cursor += skip;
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
        let mut prev_boundary = true;
        for (pos, ch) in input.char_indices() {
            let rest = &input[pos..];
            let first = rest.as_bytes()[0] as usize;
            // Only a suffix within max_env_len_by_first[first] can start an env value.
            if self.redactor.env_starts[first]
                && rest.len() <= self.redactor.max_env_len_by_first[first]
                && self.redactor.env_by_first[first]
                    .iter()
                    .any(|&idx| self.redactor.env_values[idx].starts_with(rest))
            {
                return Some((pos, HoldKind::Env));
            }
            let literal = self.redactor.literal_starts[first];
            let pattern = self.redactor.pattern_starts[first];
            if prev_boundary && (literal || pattern) {
                // Only a suffix within max_pattern_len can still be a literal prefix.
                if literal
                    && rest.len() <= self.redactor.max_pattern_len
                    && self.literal_prefix(rest)
                {
                    return Some((pos, HoldKind::Literal));
                }
                if pattern && let Some(kind) = self.pattern_open(input, pos, rest) {
                    return Some((pos, kind));
                }
            }
            prev_boundary = is_boundary(ch);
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
                .any(|root| root_prefix_ci(root, rest))
            || SECRET_PREFIXES
                .iter()
                .any(|prefix| prefix.starts_with(rest))
            || BEARER_KEYWORDS
                .iter()
                .any(|keyword| ascii_prefix_ci(keyword, rest))
            || URL_SCHEME_PREFIXES
                .iter()
                .any(|prefix| ascii_prefix_ci(prefix, rest))
            || PEM_BEGIN.starts_with(rest)
    }

    fn pattern_open(&self, input: &str, pos: usize, rest: &str) -> Option<HoldKind> {
        for root in &self.redactor.path_roots {
            if let Some(after) = strip_root_prefix(rest, root)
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
        if let Some(tail) = rest.strip_prefix("github_pat_")
            && tail.bytes().all(is_key_char)
        {
            return Some(HoldKind::Token(TokenKind::GithubPat));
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
        if let Some(tail) = rest.strip_prefix("AIza")
            && tail.bytes().all(is_key_char)
        {
            return Some(HoldKind::Token(TokenKind::Google));
        }
        if let Some(tail) = rest.strip_prefix("ASIA")
            && tail.bytes().all(is_akia_char)
        {
            return Some(HoldKind::Token(TokenKind::Asia));
        }
        if let Some(tail) = rest.strip_prefix("eyJ")
            && tail.bytes().all(is_jwt_char)
        {
            return Some(HoldKind::Token(TokenKind::Jwt));
        }
        if let Some(keyword_len) = bearer_keyword_len(rest) {
            let tail = &rest[keyword_len..];
            let trimmed = tail.trim_start_matches(char::is_whitespace);
            let had_space = trimmed.len() != tail.len();
            let basic = rest[..keyword_len].eq_ignore_ascii_case("Basic");
            let token_ok = if basic {
                is_basic_token_prefix(trimmed.as_bytes())
            } else {
                trimmed.bytes().all(is_bearer_char)
            };
            if (had_space || tail.is_empty()) && token_ok {
                return Some(HoldKind::Bearer);
            }
        }
        match url_userinfo_open(rest) {
            Some(UrlState::Complete) => return Some(HoldKind::Url),
            Some(UrlState::Pending) => return Some(HoldKind::UrlPending),
            None => {}
        }
        if rest.starts_with(PEM_BEGIN) {
            if let Some(header_end) = pem_header_end(input, pos) {
                if pem_complete_end(input, header_end).is_some() {
                    return Some(HoldKind::PemComplete);
                }
                return Some(HoldKind::PemOpen);
            }
            let (tail, broke) = line_prefix(input, pos + PEM_BEGIN.len());
            if !broke && !pem_marker_in_line(tail) {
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
            SecretKind::Url => !is_url_delimiter(ch),
            SecretKind::Token(TokenKind::Key | TokenKind::GithubPat | TokenKind::Google) => {
                ch.is_ascii() && is_key_char(ch as u8)
            }
            SecretKind::Token(TokenKind::Alnum) => ch.is_ascii() && is_ascii_alnum(ch as u8),
            SecretKind::Token(TokenKind::Slack) => ch.is_ascii() && is_slack_char(ch as u8),
            SecretKind::Token(TokenKind::Akia | TokenKind::Asia) => {
                ch.is_ascii() && is_akia_char(ch as u8)
            }
            SecretKind::Token(TokenKind::Jwt) => ch.is_ascii() && is_jwt_char(ch as u8),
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
        TokenKind::GithubPat => "github_pat_".len(),
        TokenKind::Slack => "xoxb-".len(),
        TokenKind::Akia => "AKIA".len(),
        TokenKind::Google => "AIza".len(),
        TokenKind::Asia => "ASIA".len(),
        TokenKind::Jwt => "eyJ".len(),
    }
}

fn bearer_keyword_len(input: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    BEARER_KEYWORDS.iter().find_map(|keyword| {
        (bytes.len() >= keyword.len()
            && bytes[..keyword.len()].eq_ignore_ascii_case(keyword.as_bytes()))
        .then_some(keyword.len())
    })
}

fn bearer_prefix_len(input: &str) -> Option<usize> {
    let keyword_len = bearer_keyword_len(input)?;
    let tail = &input[keyword_len..];
    let rest = tail.trim_start_matches(char::is_whitespace);
    let whitespace = tail.len() - rest.len();
    (whitespace > 0).then_some(keyword_len + whitespace)
}

fn pem_stream_end(input: &str) -> Option<usize> {
    let mut search = 0;
    while let Some(offset) = input[search..].find(PEM_END) {
        let start = search + offset;
        let after_end = start + PEM_END.len();
        let (line, _) = line_prefix(input, after_end);
        if let Some(offset) = pem_marker_end(line) {
            return Some(after_end + offset);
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
            && !pem_marker_in_line(tail)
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

/// Returns the current line at `start`, capped at `MAX_PEM_END_CHARS` bytes, and whether a line break ended it.
fn line_prefix(input: &str, start: usize) -> (&str, bool) {
    let Some(rest) = input.get(start..) else {
        return ("", false);
    };
    let mut end = 0;
    let mut broke = false;
    for (pos, ch) in rest.char_indices() {
        if pos >= MAX_PEM_END_CHARS {
            break;
        }
        if ch == '\n' || ch == '\r' {
            broke = true;
            end = pos;
            break;
        }
        end = pos + ch.len_utf8();
    }
    (&rest[..end], broke)
}

fn pem_marker_in_line(line: &str) -> bool {
    PEM_KEYS.iter().any(|marker| line.contains(marker))
}

fn pem_marker_end(line: &str) -> Option<usize> {
    PEM_KEYS
        .iter()
        .filter_map(|marker| line.find(marker).map(|pos| pos + marker.len()))
        .min()
}

fn is_windows_root(root: &str) -> bool {
    root.as_bytes().get(1) == Some(&b':')
}

fn root_prefix_ci(root: &str, rest: &str) -> bool {
    if is_windows_root(root) {
        rest.len() <= root.len()
            && root.as_bytes()[..rest.len()].eq_ignore_ascii_case(rest.as_bytes())
    } else {
        root.starts_with(rest)
    }
}

fn strip_root_prefix<'a>(rest: &'a str, root: &str) -> Option<&'a str> {
    let matches = if is_windows_root(root) {
        rest.len() >= root.len()
            && rest.as_bytes()[..root.len()].eq_ignore_ascii_case(root.as_bytes())
    } else {
        rest.starts_with(root)
    };
    matches.then(|| &rest[root.len()..])
}

fn ascii_prefix_ci(pattern: &str, rest: &str) -> bool {
    rest.len() <= pattern.len()
        && pattern.as_bytes()[..rest.len()].eq_ignore_ascii_case(rest.as_bytes())
}

/// Flushed redaction carry for one `tool_call_id`.
#[derive(Debug, PartialEq, Eq)]
pub struct FlushedTool {
    pub id: String,
    pub output: String,
    pub diff: Option<String>,
}

struct ToolStreams {
    output: RedactStream,
    diff: RedactStream,
}

impl ToolStreams {
    fn finish(&mut self) -> (String, Option<String>) {
        let output = self.output.finish();
        let diff = self.diff.finish();
        (output, (!diff.is_empty()).then_some(diff))
    }
}

/// Bounded cross-frame redaction state for `ToolCallUpdate` output and diff payloads.
pub struct ToolStreamMap {
    redactor: Arc<Redactor>,
    entries: HashMap<String, ToolStreams>,
    order: VecDeque<String>,
}

impl ToolStreamMap {
    #[must_use]
    pub fn new(redactor: Arc<Redactor>) -> Self {
        Self {
            redactor,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Pushes one update and returns evicted flushed carry plus the safe output and diff for this frame.
    pub fn push(
        &mut self,
        id: &str,
        output: &str,
        diff: Option<&str>,
        terminal: bool,
    ) -> (Vec<FlushedTool>, String, Option<String>) {
        let mut evicted = Vec::new();
        if !self.entries.contains_key(id) {
            if self.entries.len() >= MAX_TOOL_STREAMS
                && let Some(oldest) = self.order.pop_front()
                && let Some(mut streams) = self.entries.remove(&oldest)
            {
                let (output, diff) = streams.finish();
                if !output.is_empty() || diff.is_some() {
                    evicted.push(FlushedTool {
                        id: oldest,
                        output,
                        diff,
                    });
                }
            }
            self.order.push_back(id.to_owned());
            self.entries.insert(
                id.to_owned(),
                ToolStreams {
                    output: RedactStream::with_redactor(Arc::clone(&self.redactor)),
                    diff: RedactStream::with_redactor(Arc::clone(&self.redactor)),
                },
            );
        }
        let streams = self.entries.get_mut(id).expect("tool stream inserted");
        let mut safe_output = streams.output.push(output);
        let mut safe_diff = diff.map(|value| streams.diff.push(value));
        if terminal {
            let (tail_output, tail_diff) = streams.finish();
            safe_output.push_str(&tail_output);
            match &mut safe_diff {
                Some(current) => current.push_str(&tail_diff.unwrap_or_default()),
                None if tail_diff.is_some() => safe_diff = tail_diff,
                None => {}
            }
            self.entries.remove(id);
            self.order.retain(|entry| entry != id);
        }
        (evicted, safe_output, safe_diff)
    }

    /// Flushes every open tool stream in insertion order.
    pub fn flush_all(&mut self) -> Vec<FlushedTool> {
        let mut flushed = Vec::new();
        while let Some(id) = self.order.pop_front() {
            if let Some(mut streams) = self.entries.remove(&id) {
                let (output, diff) = streams.finish();
                if !output.is_empty() || diff.is_some() {
                    flushed.push(FlushedTool { id, output, diff });
                }
            }
        }
        flushed
    }
}

pub(crate) struct Redactor {
    home: String,
    env_values: Vec<String>,
    env_by_first: [Vec<usize>; 256],
    max_env_len_by_first: [usize; 256],
    path_roots: Vec<String>,
    max_pattern_len: usize,
    literal_starts: [bool; 256],
    pattern_starts: [bool; 256],
    path_starts: [bool; 256],
    env_starts: [bool; 256],
}

#[cfg(test)]
thread_local! {
    static ENV_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn env_scan_count() -> usize {
    ENV_SCANS.with(std::cell::Cell::get)
}

impl Redactor {
    /// Returns the process-wide redactor snapshot built once from the environment.
    pub fn shared() -> Arc<Self> {
        static SHARED: LazyLock<Arc<Redactor>> = LazyLock::new(|| Arc::new(Redactor::new()));
        Arc::clone(&SHARED)
    }

    fn new() -> Self {
        #[cfg(test)]
        ENV_SCANS.with(|count| count.set(count.get() + 1));
        let home = preferred_home(
            std::env::var("HOME").ok(),
            std::env::var("USERPROFILE").ok(),
            cfg!(windows),
        );
        let mut env_values: Vec<String> = std::env::vars()
            .filter(|(key, value)| {
                !value.is_empty() && is_redactable_env_value(value) && is_sensitive_env_key(key)
            })
            .map(|(_, value)| value)
            .collect();
        env_values
            .sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
        env_values.dedup();
        Self::from_parts(home, env_values, path_roots())
    }

    fn from_parts(home: String, env_values: Vec<String>, path_roots: Vec<String>) -> Self {
        let home_len = home.trim_end_matches(['/', '\\']).len();
        let root_len = path_roots.iter().map(String::len).max().unwrap_or(0);
        let secret_len = SECRET_PREFIXES
            .iter()
            .map(|prefix| prefix.len())
            .max()
            .unwrap_or(0);
        let bearer_len = BEARER_KEYWORDS
            .iter()
            .map(|keyword| keyword.len())
            .max()
            .unwrap_or(0);
        let scheme_len = URL_SCHEME_PREFIXES
            .iter()
            .map(|prefix| prefix.len())
            .max()
            .unwrap_or(0);
        let max_pattern_len = home_len
            .max(root_len)
            .max(secret_len)
            .max(bearer_len)
            .max(scheme_len)
            .max(PEM_BEGIN.len());
        let mut literal_starts = [false; 256];
        let mut pattern_starts = [false; 256];
        let mut path_starts = [false; 256];
        let mut env_starts = [false; 256];
        for byte in b'A'..=b'Z' {
            pattern_starts[byte as usize] = true;
        }
        for byte in b'a'..=b'z' {
            pattern_starts[byte as usize] = true;
        }
        pattern_starts[b'-' as usize] = true;
        pattern_starts[b'/' as usize] = true;
        for root in &path_roots {
            if let Some(&byte) = root.as_bytes().first() {
                if is_windows_root(root) {
                    pattern_starts[byte.to_ascii_lowercase() as usize] = true;
                    pattern_starts[byte.to_ascii_uppercase() as usize] = true;
                    literal_starts[byte.to_ascii_lowercase() as usize] = true;
                    literal_starts[byte.to_ascii_uppercase() as usize] = true;
                    path_starts[byte.to_ascii_lowercase() as usize] = true;
                    path_starts[byte.to_ascii_uppercase() as usize] = true;
                } else {
                    pattern_starts[byte as usize] = true;
                    literal_starts[byte as usize] = true;
                    path_starts[byte as usize] = true;
                }
            }
        }
        if home_len > 1
            && let Some(&byte) = home.as_bytes().first()
        {
            literal_starts[byte as usize] = true;
        }
        for prefix in SECRET_PREFIXES {
            if let Some(&byte) = prefix.as_bytes().first() {
                literal_starts[byte as usize] = true;
            }
        }
        for keyword in BEARER_KEYWORDS {
            if let Some(&byte) = keyword.as_bytes().first() {
                literal_starts[byte.to_ascii_lowercase() as usize] = true;
                literal_starts[byte.to_ascii_uppercase() as usize] = true;
            }
        }
        for prefix in URL_SCHEME_PREFIXES {
            if let Some(&byte) = prefix.as_bytes().first() {
                literal_starts[byte.to_ascii_lowercase() as usize] = true;
                literal_starts[byte.to_ascii_uppercase() as usize] = true;
            }
        }
        literal_starts[b'-' as usize] = true;
        let mut env_by_first: [Vec<usize>; 256] = std::array::from_fn(|_| Vec::new());
        let mut max_env_len_by_first = [0usize; 256];
        for (idx, value) in env_values.iter().enumerate() {
            if let Some(&byte) = value.as_bytes().first() {
                let slot = byte as usize;
                env_starts[slot] = true;
                env_by_first[slot].push(idx);
                if value.len() > max_env_len_by_first[slot] {
                    max_env_len_by_first[slot] = value.len();
                }
            }
        }
        Self {
            home,
            env_values,
            env_by_first,
            max_env_len_by_first,
            path_roots,
            max_pattern_len,
            literal_starts,
            pattern_starts,
            path_starts,
            env_starts,
        }
    }

    pub(crate) fn text(&self, input: &str) -> String {
        self.redact_opt(input).unwrap_or_else(|| input.to_owned())
    }

    fn try_text(&self, input: &str) -> Option<String> {
        self.redact_opt(input)
    }

    fn redact_opt(&self, input: &str) -> Option<String> {
        let env_hit = !self.env_values.is_empty() && {
            let mut present = [false; 256];
            for &byte in input.as_bytes() {
                present[byte as usize] = true;
            }
            (0..256).any(|slot| {
                present[slot]
                    && self.env_starts[slot]
                    && self.env_by_first[slot]
                        .iter()
                        .any(|&idx| input.contains(self.env_values[idx].as_str()))
            })
        };
        let home = self.home.trim_end_matches(['/', '\\']);
        let home_hit = home.len() > 1 && input.contains(home);
        if !env_hit && !home_hit {
            return self.redact_patterns_opt(input);
        }
        let mut text: Cow<'_, str> = Cow::Borrowed(input);
        if env_hit {
            for value in &self.env_values {
                if text.contains(value.as_str()) {
                    text = Cow::Owned(text.replace(value.as_str(), REDACTED_MARKER));
                }
            }
        }
        if home_hit {
            text = Cow::Owned(replace_home(&text, home));
        }
        match self.redact_patterns_opt(&text) {
            Some(redacted) => Some(redacted),
            None => match text {
                Cow::Borrowed(_) => None,
                Cow::Owned(owned) => Some(owned),
            },
        }
    }

    pub(crate) fn json(&self, value: &mut Value) {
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
                let keys_changed = map.keys().any(|key| self.try_text(key).is_some());
                if !keys_changed {
                    for value in map.values_mut() {
                        self.json(value);
                    }
                    return;
                }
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

    fn redact_patterns_opt(&self, input: &str) -> Option<String> {
        let bytes = input.as_bytes();
        let mut out: Option<String> = None;
        let mut copied = 0usize;
        let mut index = 0usize;
        let mut prev_boundary = true;
        while index < input.len() {
            let byte = bytes[index];
            if byte >= 0x80 {
                let Some(ch) = input[index..].chars().next() else {
                    break;
                };
                if prev_boundary
                    && self.pattern_starts[byte as usize]
                    && let Some(end) = path_end(input, index, &self.path_roots)
                {
                    let buffer = out.get_or_insert_with(|| String::with_capacity(input.len()));
                    buffer.push_str(&input[copied..index]);
                    buffer.push_str(PATH_MARKER);
                    index = end;
                    copied = end;
                    prev_boundary = input[..index].chars().next_back().is_none_or(is_boundary);
                    continue;
                }
                prev_boundary = is_boundary(ch);
                index += ch.len_utf8();
                continue;
            }
            if prev_boundary && self.pattern_starts[byte as usize] {
                let mut matched: Option<(usize, &str)> = None;
                if byte == b'-'
                    && let Some(end) = pem_end(input, index)
                {
                    matched = Some((end, REDACTED_MARKER));
                }
                if matched.is_none()
                    && byte.is_ascii_alphabetic()
                    && let Some(end) = secret_end(input, index)
                {
                    matched = Some((end, REDACTED_MARKER));
                }
                if matched.is_none()
                    && self.path_starts[byte as usize]
                    && let Some(end) = path_end(input, index, &self.path_roots)
                {
                    matched = Some((end, PATH_MARKER));
                }
                if matched.is_none()
                    && byte.is_ascii_alphabetic()
                    && let Some(end) = url_userinfo_end(input, index)
                {
                    matched = Some((end, REDACTED_MARKER));
                }
                if let Some((end, marker)) = matched {
                    let buffer = out.get_or_insert_with(|| String::with_capacity(input.len()));
                    buffer.push_str(&input[copied..index]);
                    buffer.push_str(marker);
                    index = end;
                    copied = end;
                    prev_boundary = input[..index].chars().next_back().is_none_or(is_boundary);
                    continue;
                }
            }
            prev_boundary = !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
            index += 1;
        }
        if let Some(mut buffer) = out {
            buffer.push_str(&input[copied..]);
            Some(buffer)
        } else {
            None
        }
    }

    /// Redacts one JSON-RPC message without rewriting envelope fields or fixed protocol literals.
    pub fn rpc_message(&self, message: &mut Value) {
        let Some(map) = message.as_object_mut() else {
            return;
        };
        for (key, value) in map.iter_mut() {
            match key.as_str() {
                "jsonrpc" | "id" | "method" | "error" => {}
                "params" => self.rpc_params(value),
                _ => self.rpc_payload(value),
            }
        }
    }

    fn rpc_params(&self, params: &mut Value) {
        let Some(map) = params.as_object_mut() else {
            self.rpc_payload(params);
            return;
        };
        for (key, value) in map.iter_mut() {
            match key.as_str() {
                "sessionId" => {}
                "frame" => self.rpc_frame(value),
                "request" => self.rpc_approval_request(value),
                _ => self.rpc_payload(value),
            }
        }
    }

    fn rpc_frame(&self, frame: &mut Value) {
        let Some(map) = frame.as_object_mut() else {
            self.rpc_payload(frame);
            return;
        };
        for (key, value) in map.iter_mut() {
            match key.as_str() {
                "kind" | "type" | "status" | "is_error" | "exit_code" | "usage" | "delta"
                | "output" | "diff" => {}
                "input" => self.json(value),
                _ => self.rpc_payload(value),
            }
        }
    }

    fn rpc_approval_request(&self, request: &mut Value) {
        let Some(map) = request.as_object_mut() else {
            self.rpc_payload(request);
            return;
        };
        for (key, value) in map.iter_mut() {
            match key.as_str() {
                "kind" => {}
                "detail" => self.json(value),
                _ => self.rpc_payload(value),
            }
        }
    }

    fn rpc_payload(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                if let Some(redacted) = self.try_text(text) {
                    *text = redacted;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.rpc_payload(item);
                }
            }
            Value::Number(number) => {
                if self.try_text(&number.to_string()).is_some() {
                    *value = Value::String(REDACTED_MARKER.to_owned());
                }
            }
            Value::Object(map) => {
                for (key, child) in map.iter_mut() {
                    if is_protected_protocol_key(key) {
                        continue;
                    }
                    self.rpc_payload(child);
                }
            }
            _ => {}
        }
    }
}

fn preferred_home(
    home: Option<String>,
    userprofile: Option<String>,
    prefer_userprofile: bool,
) -> String {
    let (preferred, fallback) = if prefer_userprofile {
        (userprofile, home)
    } else {
        (home, userprofile)
    };
    [preferred, fallback]
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn is_redactable_env_value(value: &str) -> bool {
    value.len() >= 4
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no"
        )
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
        strip_root_prefix(rest, root).is_some_and(|after| {
            after
                .chars()
                .next()
                .is_none_or(|ch| matches!(ch, '/' | '\\'))
        })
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

fn is_url_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | '`')
}

fn secret_end(input: &str, index: usize) -> Option<usize> {
    let first = *input.get(index..)?.as_bytes().first()?;
    match first {
        b's' => token_after(input, index, "sk-", 8, is_key_char),
        b'g' => {
            for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
                if let Some(end) = token_after(input, index, prefix, 8, is_ascii_alnum) {
                    return Some(end);
                }
            }
            token_after(input, index, "github_pat_", 8, is_key_char)
        }
        b'x' => {
            for prefix in ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"] {
                if let Some(end) = token_after(input, index, prefix, 8, is_slack_char) {
                    return Some(end);
                }
            }
            None
        }
        b'A' => {
            if let Some(end) = token_after(input, index, "AKIA", 16, is_akia_char) {
                return Some(end);
            }
            if let Some(end) = token_after(input, index, "ASIA", 16, is_akia_char) {
                return Some(end);
            }
            token_after(input, index, "AIza", 8, is_key_char)
        }
        b'e' => token_after(input, index, "eyJ", 8, is_jwt_char),
        b'B' | b'b' => bearer_end(input, index),
        _ => None,
    }
}

fn bearer_end(input: &str, index: usize) -> Option<usize> {
    let rest = input.get(index..)?;
    let keyword_len = bearer_keyword_len(rest)?;
    let basic = rest[..keyword_len].eq_ignore_ascii_case("Basic");
    let bytes = input.as_bytes();
    let mut cursor = index + keyword_len;
    let whitespace_start = cursor;
    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    if cursor == whitespace_start {
        return None;
    }
    let token_start = cursor;
    if basic {
        while cursor < bytes.len() && is_basic_char(bytes[cursor]) {
            cursor += 1;
        }
        is_basic_credential(&bytes[token_start..cursor]).then_some(cursor)
    } else {
        while cursor < bytes.len() && is_bearer_char(bytes[cursor]) {
            cursor += 1;
        }
        (cursor - token_start >= 8).then_some(cursor)
    }
}

/// Minimum `Basic` token length; matches the `Bearer` floor so short credentials are redacted.
const BASIC_MIN_TOKEN_LEN: usize = 8;

fn is_basic_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
}

/// True when the token so far could still become a base64 `Basic` credential.
fn is_basic_token_prefix(token: &[u8]) -> bool {
    let body_end = token
        .iter()
        .position(|&byte| byte == b'=')
        .unwrap_or(token.len());
    token[..body_end]
        .iter()
        .all(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
        && token[body_end..].iter().all(|&byte| byte == b'=')
}

/// `Basic` credentials need a base64 shape with optional trailing `=` padding, an 8-char
/// floor, and non-letter or mixed-case bytes so ordinary prose words stay readable.
fn is_basic_credential(token: &[u8]) -> bool {
    let body_end = token
        .iter()
        .position(|&byte| byte == b'=')
        .unwrap_or(token.len());
    let (body, padding) = token.split_at(body_end);
    let shaped = token.len() >= BASIC_MIN_TOKEN_LEN
        && !body.is_empty()
        && padding.iter().all(|&byte| byte == b'=')
        && body
            .iter()
            .all(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'));
    let uppercase = body.iter().filter(|byte| byte.is_ascii_uppercase()).count();
    let lowercase = body.iter().filter(|byte| byte.is_ascii_lowercase()).count();
    let credential_like = !padding.is_empty()
        || body
            .iter()
            .any(|&byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'/'))
        || (uppercase >= 2 && lowercase >= 1);
    shaped && credential_like
}

fn url_userinfo_open(rest: &str) -> Option<UrlState> {
    let bytes = rest.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut cursor = 1;
    while cursor < bytes.len()
        && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'+' | b'-' | b'.'))
    {
        cursor += 1;
    }
    if !rest[cursor..].starts_with("://") {
        return None;
    }
    cursor += 3;
    let userinfo_start = cursor;
    while cursor < bytes.len() {
        let ch = rest[cursor..].chars().next()?;
        if ch == '@' {
            let userinfo = &rest[userinfo_start..cursor];
            return userinfo
                .split_once(':')
                .is_some_and(|(user, pass)| !user.is_empty() && !pass.is_empty())
                .then_some(UrlState::Complete);
        }
        if is_url_delimiter(ch) || matches!(ch, '/' | '?' | '#') {
            return None;
        }
        cursor += ch.len_utf8();
    }
    Some(UrlState::Pending)
}

fn url_userinfo_end(input: &str, index: usize) -> Option<usize> {
    let rest = input.get(index..)?;
    let bytes = rest.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut cursor = 1;
    while cursor < bytes.len()
        && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'+' | b'-' | b'.'))
    {
        cursor += 1;
    }
    if !rest[cursor..].starts_with("://") {
        return None;
    }
    cursor += 3;
    let userinfo_start = cursor;
    let mut at = None;
    while cursor < bytes.len() {
        let ch = rest[cursor..].chars().next()?;
        if ch == '@' {
            at = Some(cursor);
            break;
        }
        if is_url_delimiter(ch) || matches!(ch, '/' | '?' | '#') {
            return None;
        }
        cursor += ch.len_utf8();
    }
    let at = at?;
    let (user, pass) = rest[userinfo_start..at].split_once(':')?;
    if user.is_empty() || pass.is_empty() {
        return None;
    }
    cursor = at + 1;
    let host_start = cursor;
    while cursor < bytes.len() {
        let ch = rest[cursor..].chars().next()?;
        if is_url_delimiter(ch) {
            break;
        }
        cursor += ch.len_utf8();
    }
    (cursor > host_start).then_some(index + cursor)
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
    match input.as_bytes().get(after_begin) {
        Some(b'\n' | b'\r') => return None,
        None => return None,
        _ => {}
    }
    let (line, _) = line_prefix(input, after_begin);
    Some(after_begin + pem_marker_end(line)?)
}

fn pem_complete_end(input: &str, header_end: usize) -> Option<usize> {
    let tail = input.get(header_end..)?;
    let end_marker = tail.find(PEM_END)?;
    let after_end = header_end + end_marker + PEM_END.len();
    let (line, _) = line_prefix(input, after_end);
    Some(after_end + pem_marker_end(line)?)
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
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'+' | b'/' | b'=' | b'~')
}

fn is_jwt_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'=')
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

    fn redactor() -> Arc<Redactor> {
        Arc::new(Redactor::from_parts(
            ["", "Users", "alice"].join("/"),
            vec!["env-leak-canary-123456".to_owned()],
            PATH_PREFIXES
                .iter()
                .map(|root| (*root).to_owned())
                .collect(),
        ))
    }

    #[test]
    fn preferred_home_follows_platform_order_with_non_empty_fallback() {
        let home = Some("/home/alice".to_owned());
        let profile = Some(r"C:\Users\alice".to_owned());
        assert_eq!(
            preferred_home(home.clone(), profile.clone(), true),
            r"C:\Users\alice"
        );
        assert_eq!(
            preferred_home(home.clone(), profile.clone(), false),
            "/home/alice"
        );
        assert_eq!(
            preferred_home(None, profile.clone(), true),
            r"C:\Users\alice"
        );
        assert_eq!(
            preferred_home(Some(String::new()), profile.clone(), true),
            r"C:\Users\alice"
        );
        assert_eq!(preferred_home(home.clone(), None, false), "/home/alice");
        assert_eq!(
            preferred_home(home, Some(String::new()), false),
            "/home/alice"
        );
        assert_eq!(preferred_home(None, None, true), "");
        assert_eq!(
            preferred_home(Some(String::new()), Some(String::new()), false),
            ""
        );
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
        let redactor = Redactor::from_parts(
            String::new(),
            vec![
                "longer-value".to_owned(),
                "abc123".to_owned(),
                "hunter2".to_owned(),
            ],
            Vec::new(),
        );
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
        let redactor = Redactor::from_parts(
            String::new(),
            vec!["73910482".to_owned(), "env-leak-canary-123456".to_owned()],
            PATH_PREFIXES
                .iter()
                .map(|root| (*root).to_owned())
                .collect(),
        );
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
        let redactor = Redactor::from_parts(
            String::new(),
            vec!["73910482".to_owned(), "1234".to_owned()],
            Vec::new(),
        );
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
    fn stream_redacts_long_pem_followed_by_split_token() {
        let mut stream = RedactStream::with_redactor(redactor());
        let body = "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo".repeat(12);
        let pem = format!("{PEM_BEGIN}PRIVATE KEY-----\n{body}\n{PEM_END}PRIVATE KEY-----");
        assert!(pem.len() > MAX_CARRY_CHARS);
        let mut out = stream.push(&format!("{pem}sk-"));
        out.push_str(&stream.push("live1234567890"));
        out.push_str(&stream.push(" done"));
        out.push_str(&stream.finish());
        assert_eq!(out, "<redacted><redacted> done");
        assert!(!out.contains("live1234567890"));
        assert!(!out.contains("PRIVATE KEY"));
    }

    #[test]
    fn stream_redacts_long_url_userinfo_across_deltas() {
        let mut stream = RedactStream::with_redactor(redactor());
        let userinfo = format!("victim:{}", "p".repeat(300));
        assert!(userinfo.len() > MAX_CARRY_CHARS);
        let mut out = stream.push(&format!("https://{userinfo}"));
        out.push_str(&stream.push("more@example.com/path done"));
        out.push_str(&stream.finish());
        assert_eq!(out, "<redacted> done");
        assert!(!out.contains("victim"));
        assert!(!out.contains("example.com"));
    }

    #[test]
    fn stream_preserves_long_plain_url() {
        let url = format!("https://example.com/{}", "segment/".repeat(50));
        let mut stream = RedactStream::with_redactor(redactor());
        let out = feed(&mut stream, &format!("see {url} end"), 23);
        assert_eq!(out, format!("see {url} end"));
    }

    #[test]
    fn basic_prose_is_not_redacted_while_credentials_are() {
        let redactor = redactor();
        for prose in [
            "basic usage guide",
            "Basic usage",
            "Basic configuration is documented",
            "Basic Authentication failed",
        ] {
            assert_eq!(redactor.text(prose), prose, "{prose}");
        }
        for credential in [
            ["BASIC ", "dXNlcjpwYXNz+=", "=="].concat(),
            ["Basic ", "dXNlcjpwYXNz==="].concat(),
        ] {
            assert_eq!(
                redactor.text(&format!("value {credential} end")),
                "value <redacted> end"
            );
            let mut stream = RedactStream::with_redactor(redactor.clone());
            let out = feed(&mut stream, &format!("value {credential} end"), 5);
            assert_eq!(out, "value <redacted> end");
        }
    }

    #[test]
    fn basic_eight_char_credential_is_redacted_in_text_and_stream() {
        let redactor = redactor();
        let header = ["Authorization: ", "Basic ", "dXNlcjpw"].concat();
        assert_eq!(redactor.text(&header), "Authorization: <redacted>");
        for chunk in [1, 5] {
            let mut stream = RedactStream::with_redactor(redactor.clone());
            assert_eq!(
                feed(&mut stream, &header, chunk),
                "Authorization: <redacted>"
            );
        }
        for prose in ["Basic Authentication failed", "Basic configuration"] {
            assert_eq!(redactor.text(prose), prose);
            let mut stream = RedactStream::with_redactor(redactor.clone());
            assert_eq!(feed(&mut stream, prose, 3), prose);
        }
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
        let env_redactor = Redactor::from_parts(String::new(), vec![env.clone()], Vec::new());
        let mut stream = RedactStream::with_redactor(Arc::new(env_redactor));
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
        let text_redactor = Redactor::from_parts(String::new(), vec![env.to_owned()], Vec::new());
        assert_eq!(text_redactor.text(&format!("foo{env}")), "foo<redacted>");

        let mut stream = RedactStream::with_redactor(Arc::new(Redactor::from_parts(
            String::new(),
            vec![env.to_owned()],
            Vec::new(),
        )));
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
        let redactor = Redactor::from_parts(
            String::new(),
            vec!["secret-alpha".to_owned(), "secret-zulu".to_owned()],
            Vec::new(),
        );
        let mut left = json!({"secret-zulu": "z", "secret-alpha": "a"});
        let mut right = json!({"secret-alpha": "a", "secret-zulu": "z"});
        redactor.json(&mut left);
        redactor.json(&mut right);
        assert_eq!(left["<redacted>"], "z");
        assert_eq!(left, right);
    }

    #[test]
    fn redacts_malicious_pem_payload_promptly() {
        let payload = "-----BEGIN \n".repeat(80_000);
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker_payload = payload.clone();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let output = redact_text(&worker_payload);
            let _ = sender.send((started.elapsed(), output));
        });
        let (elapsed, output) = receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("PEM payload redaction stalled");
        assert_eq!(output, payload);
        eprintln!("pem_payload_redaction elapsed={elapsed:?}");
        let budget = if cfg!(debug_assertions) {
            std::time::Duration::from_millis(100)
        } else {
            std::time::Duration::from_millis(20)
        };
        assert!(
            elapsed < budget,
            "PEM payload redaction took {elapsed:?} (budget {budget:?})"
        );
    }

    #[test]
    fn redacts_extended_secret_patterns() {
        let redactor = redactor();
        let secrets = [
            ["bEaReR ", "AbCd+EfGh/IjKl=MnOp~Qr"].concat(),
            ["BASIC ", "dXNlcjpwYXNz+=", "=="].concat(),
            ["Basic ", "dXNlcjpwYXNz==="].concat(),
            ["github_pat_", "abcdefgh12345678"].concat(),
            ["AIza", "SyDummyCanary1234567890"].concat(),
            ["ASIA", "ABCDEFGHIJKLMNOP"].concat(),
            ["eyJ", "hbGciOiJIUzI1NiJ9.eyJzdWIiOiJjYW5hcnkifQ.sig123456"].concat(),
            ["https://victim:", "canarypass123", "@example.com/path"].concat(),
        ];
        for (index, secret) in secrets.into_iter().enumerate() {
            assert_eq!(
                redactor.text(&format!("value {secret} end")),
                "value <redacted> end",
                "case {index}"
            );
        }
        let pgp = [
            "-----BEGIN ",
            "PGP PRIVATE KEY BLOCK-----\n",
            "PGPcanarybody\n",
            "-----END ",
            "PGP PRIVATE KEY BLOCK-----",
        ]
        .concat();
        assert_eq!(
            redactor.text(&format!("key:\n{pgp}\nend")),
            "key:\n<redacted>\nend"
        );
        for windows in [
            ["C:", "Users", "bob", "secret.txt"].join("\\"),
            ["c:", "users", "bob", "secret.txt"].join("\\"),
            "c:/USERS/bob/secret.txt".to_owned(),
            "C:/Users/Bob/Secret.txt".to_owned(),
        ] {
            assert_eq!(redactor.text(&windows), "<path>", "{windows}");
        }
    }

    #[test]
    fn stream_redacts_extended_secret_patterns_across_deltas() {
        let secrets = [
            ["bEaReR ", "AbCd+EfGh/IjKl=MnOp~Qr"].concat(),
            ["BASIC ", "dXNlcjpwYXNz+=", "=="].concat(),
            ["github_pat_", "abcdefgh12345678"].concat(),
            ["AIza", "SyDummyCanary1234567890"].concat(),
            ["ASIA", "ABCDEFGHIJKLMNOP"].concat(),
            ["eyJ", "hbGciOiJIUzI1NiJ9.eyJzdWIiOiJjYW5hcnkifQ.sig123456"].concat(),
            ["https://victim:", "canarypass123", "@example.com/path"].concat(),
        ];
        for (index, secret) in secrets.into_iter().enumerate() {
            let mut stream = RedactStream::with_redactor(redactor());
            let out = feed(&mut stream, &format!("value {secret} end"), 5);
            assert_eq!(out, "value <redacted> end", "case {index}");
            assert!(!out.contains("canary"), "{out}");
        }
        let pgp = [
            "-----BEGIN ",
            "PGP PRIVATE KEY BLOCK-----\n",
            "PGPcanarybody\n",
            "-----END ",
            "PGP PRIVATE KEY BLOCK-----",
        ]
        .concat();
        let mut stream = RedactStream::with_redactor(redactor());
        let out = feed(&mut stream, &format!("key:\n{pgp}\nend"), 9);
        assert_eq!(out, "key:\n<redacted>\nend");
        for path in [
            "c:/users/bob/secret.txt".to_owned(),
            ["c:", "Users", "bob", "secret.txt"].join("\\"),
        ] {
            let mut stream = RedactStream::with_redactor(redactor());
            let out = feed(&mut stream, &format!("open {path} end"), 4);
            assert_eq!(out, "open <path> end", "{path}");
        }
    }

    #[test]
    fn stream_redaction_10k_tokens_micro_benchmark() {
        let token = "plain streaming token with /Users/example/.ssh/id_rsa and sk-leakcanary123456789 tail\n";
        let scans_before = env_scan_count();
        let started = std::time::Instant::now();
        let redactor = Redactor::shared();
        let mut stream = RedactStream::with_redactor(Arc::clone(&redactor));
        let mut bytes = 0usize;
        for index in 0..10_000 {
            let flushed = stream.push(token);
            let mut message = json!({
                "jsonrpc": "2.0",
                "id": index,
                "method": "session/frame",
                "params": {
                    "sessionId": "sess-1",
                    "frame": {"kind": "text", "delta": flushed},
                },
            });
            redactor.rpc_message(&mut message);
            bytes += message["params"]["frame"]["delta"]
                .as_str()
                .unwrap_or_default()
                .len();
        }
        bytes += stream.finish().len();
        let elapsed = started.elapsed();
        let scans = env_scan_count() - scans_before;
        eprintln!(
            "stream_redaction_10k_tokens elapsed={elapsed:?} bytes={bytes} env_scans={scans}"
        );
        assert!(scans <= 1, "per-token env scans: {scans}");
        assert!(
            elapsed < std::time::Duration::from_millis(2000),
            "10k token streaming redaction took {elapsed:?}"
        );
    }

    #[test]
    fn filters_short_non_credential_env_values() {
        for value in ["", "0", "1", "us", "abc", "true", "FALSE", "yes", "No"] {
            assert!(!is_redactable_env_value(value), "{value}");
        }
        for value in ["abcd", "abc123", "hunter2", "73910482", "deny-all"] {
            assert!(is_redactable_env_value(value), "{value}");
        }
    }

    #[test]
    fn rpc_message_preserves_envelope_and_server_generated_fields() {
        let redactor = Redactor::from_parts(
            String::new(),
            vec![
                "1".to_owned(),
                "2.0".to_owned(),
                "rt-1".to_owned(),
                "sess-1".to_owned(),
                "-32000".to_owned(),
                "locked-secret".to_owned(),
            ],
            PATH_PREFIXES
                .iter()
                .map(|root| (*root).to_owned())
                .collect(),
        );
        let mut message = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "sessionId": "sess-1",
                "runtime": "rt-1",
                "handle": "rt-1",
                "profile": "agentic",
                "permission": "deny-all",
                "note": "locked-secret",
            },
        });
        redactor.rpc_message(&mut message);
        assert_eq!(message["jsonrpc"], "2.0");
        assert_eq!(message["id"], 1);
        assert_eq!(message["result"]["sessionId"], "sess-1");
        assert_eq!(message["result"]["runtime"], "rt-1");
        assert_eq!(message["result"]["handle"], "rt-1");
        assert_eq!(message["result"]["profile"], "agentic");
        assert_eq!(message["result"]["permission"], "deny-all");
        assert_eq!(message["result"]["note"], "<redacted>");

        let mut frame = json!({
            "jsonrpc": "2.0",
            "method": "session/frame",
            "params": {
                "sessionId": "sess-1",
                "frame": {
                    "kind": "tool_call",
                    "id": "call-1",
                    "name": "read_file",
                    "input": {
                        "path": "/Users/fake-victim-9f27/.ssh/id_rsa",
                        "locked-secret": "locked-secret",
                    },
                },
            },
        });
        redactor.rpc_message(&mut frame);
        assert_eq!(frame["method"], "session/frame");
        assert_eq!(frame["params"]["sessionId"], "sess-1");
        assert_eq!(frame["params"]["frame"]["kind"], "tool_call");
        assert_eq!(frame["params"]["frame"]["input"]["path"], "<path>");
        assert_eq!(
            frame["params"]["frame"]["input"]["<redacted>"],
            "<redacted>"
        );

        let mut request = json!({
            "jsonrpc": "2.0",
            "id": "approval-1",
            "method": "session/approval_request",
            "params": {
                "sessionId": "sess-1",
                "request": {
                    "id": "perm-1",
                    "kind": "tool_call",
                    "title": "Write /Users/fake-victim-9f27/.ssh/id_rsa",
                    "detail": {"locked-secret": "locked-secret"},
                    "options": [{"id": "allow", "label": "Allow", "decision": "allow_once"}],
                },
            },
        });
        redactor.rpc_message(&mut request);
        assert_eq!(request["params"]["request"]["kind"], "tool_call");
        assert_eq!(request["params"]["request"]["title"], "Write <path>");
        assert_eq!(
            request["params"]["request"]["detail"]["<redacted>"],
            "<redacted>"
        );
        assert_eq!(
            request["params"]["request"]["options"][0]["decision"],
            "allow_once"
        );

        let mut error = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "error": {"code": -32000, "message": "runtime id is not registered"},
        });
        redactor.rpc_message(&mut error);
        assert_eq!(error["jsonrpc"], "2.0");
        assert_eq!(error["id"], 2);
        assert_eq!(error["error"]["code"], -32000);
    }

    #[test]
    fn tool_stream_map_redacts_split_output_and_diff() {
        let mut tools = ToolStreamMap::new(redactor());
        let (evicted, output, diff) = tools.push("call-1", "sk-", None, false);
        assert!(evicted.is_empty());
        assert!(output.is_empty());
        assert!(diff.is_none());
        let (evicted, output, diff) = tools.push("call-1", "live1234567890", None, true);
        assert!(evicted.is_empty());
        assert_eq!(output, "<redacted>");
        assert!(diff.is_none());

        let (_, output, diff) = tools.push("call-2", "", Some("sk-"), false);
        assert!(output.is_empty());
        assert_eq!(diff.as_deref(), Some(""));
        let (_, output, diff) = tools.push("call-2", "", Some("live1234567890"), true);
        assert!(output.is_empty());
        assert_eq!(diff.as_deref(), Some("<redacted>"));

        let (_, output, diff) = tools.push("call-3", "sk-", Some("sk-"), false);
        assert!(output.is_empty());
        assert_eq!(diff.as_deref(), Some(""));
        let (_, output, diff) =
            tools.push("call-3", "live1234567890", Some("live1234567890"), false);
        assert!(output.is_empty());
        assert_eq!(diff.as_deref(), Some(""));
        let flushed = tools.flush_all();
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].id, "call-3");
        assert_eq!(flushed[0].output, "<redacted>");
        assert_eq!(flushed[0].diff.as_deref(), Some("<redacted>"));
    }

    #[test]
    fn tool_stream_map_bounds_entries_and_flushes_trailing_carry() {
        let mut tools = ToolStreamMap::new(redactor());
        for index in 0..MAX_TOOL_STREAMS {
            let id = format!("call-{index}");
            let (evicted, output, diff) = tools.push(&id, "sk-", None, false);
            assert!(evicted.is_empty(), "{id}");
            assert!(output.is_empty(), "{id}");
            assert!(diff.is_none(), "{id}");
            let (evicted, output, diff) = tools.push(&id, "live1234567890", None, false);
            assert!(evicted.is_empty(), "{id}");
            assert!(output.is_empty(), "{id}");
            assert!(diff.is_none(), "{id}");
        }

        let (evicted, output, diff) = tools.push("overflow-call", "sk-", None, false);
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].id, "call-0");
        assert_eq!(evicted[0].output, "<redacted>");
        assert!(evicted[0].diff.is_none());
        assert!(output.is_empty());
        assert!(diff.is_none());
        let (evicted, output, diff) = tools.push("overflow-call", "live1234567890", None, false);
        assert!(evicted.is_empty());
        assert!(output.is_empty());
        assert!(diff.is_none());

        let flushed = tools.flush_all();
        assert_eq!(flushed.len(), MAX_TOOL_STREAMS);
        assert_eq!(flushed[0].id, "call-1");
        assert_eq!(
            flushed.last().expect("last flushed tool").id,
            "overflow-call"
        );
        assert!(
            flushed
                .iter()
                .all(|tool| tool.output == "<redacted>" && tool.diff.is_none()),
            "{flushed:?}"
        );
        assert!(tools.flush_all().is_empty());
    }
}
