//! Supervised DeepSeek Harness driver with attempt-scoped private run directories.
//!
//! The SDK supplies protocol types and line framing only. The kernel owns the
//! child, environment, deadlines, and process-group reclaim proof.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::supervise::{
    AbortObservation, LeaderState, ProcessTree, ReclaimCoordinator, ReclaimProof, ReclaimReason,
    ReclaimRequest, SpawnSpec, StdioMode, Supervisor, ensure_reclaimed,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, Driver,
    DriverId, FrameSink, HostAuthStatus, ModelCatalog, ModelInfo, ModelSelection, ProbeReport,
    ProviderInfo, PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Sdk,
    Session, SessionHandle, SessionOptions, SessionProfile, StopReason, ToolCallStatus, Transport,
    TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime,
};
use async_trait::async_trait;
use deepseek_harness_sdk::{
    ClientTimeouts, ContentBlock, Error as DshError, InitializeParams, InitializeResult, JsonRpcId,
    JsonRpcLineTransport, JsonRpcResponse, SessionPromptParams, SessionPromptResult,
    SessionResumeParams,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::contracts::{ExtraArgPolicy, compose_launch_args};
use crate::driver_io::{AbortOnDrop, StderrTail, drain_stderr_tail};
use crate::refusal::{FailureStage, host_auth_unavailable, upstream_refusal};

const SEALED_ARGS: &[&str] = &["--profile", "sdk"];
const SEALED_OPTIONS: &[&str] = &["--profile"];
const INITIALIZE_BUDGET: Duration = Duration::from_secs(30);
const DUMP_CONFIG_BUDGET: Duration = Duration::from_secs(10);
const DUMP_CONFIG_CACHE_TTL: Duration = Duration::from_secs(60);
const DUMP_CONFIG_MAX_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_LINE_LEN: usize = 16 * 1024 * 1024;
const STDERR_DRAIN_BUDGET: Duration = Duration::from_secs(2);
const STDERR_CLASSIFY_BUDGET: Duration = Duration::from_millis(100);
const REQUEST_BUDGET: Duration = Duration::from_secs(30);
const CLOSE_LOCK_BUDGET: Duration = Duration::from_secs(5);
const LEADER_EXIT_DRAIN_BUDGET: Duration = Duration::from_millis(200);
const SERVER_IDENTITY: &str = "deepseek-harness-sdk-runtime";
const CANCEL_WAIT_BUDGET: Duration = Duration::from_secs(5);
const MAX_RETAINED_NOTIFICATIONS: usize = 1024;
const MAX_RETAINED_NOTIFICATION_BYTES: usize = 4 * 1024 * 1024;

fn refused(code: Refusal, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
        source: None,
        prompt_dispatched: false,
    }
}

fn mint_session_id() -> Result<String, Refused> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| {
        refused(
            Refusal::Internal,
            "DSH session identity could not be generated",
        )
    })?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        use std::fmt::Write as _;
        write!(id, "{byte:02x}").expect("writing to a string cannot fail");
    }
    Ok(id)
}

fn protocol_error(message: impl Into<String>) -> Refused {
    refused(Refusal::ProtocolError, message)
}

fn prompt_dispatch_stage(error: Refused) -> Refused {
    if matches!(error.stage(), None | Some(FailureStage::Stream)) {
        error.with_stage(FailureStage::PromptDispatch)
    } else {
        error
    }
}

fn is_auth_failure(text: &str) -> bool {
    crate::native::drivers::is_auth_failure_text(text)
}

fn sdk_error(error: DshError) -> Refused {
    let protocol_code = match &error {
        DshError::JsonRpc {
            code: Some(code), ..
        } => Some(*code),
        _ => None,
    };
    let auth_failure = match &error {
        DshError::JsonRpc { message, .. } => is_auth_failure(message),
        DshError::TransportClosed(message) => is_auth_failure(message),
        _ => false,
    };
    if auth_failure {
        let auth = host_auth_unavailable(DriverId::Dsh);
        return match protocol_code {
            Some(code) => auth.with_protocol_code(code),
            None => auth,
        };
    }
    let refusal = match &error {
        DshError::RequestTimeout { .. } => Refused {
            code: Refusal::Timeout,
            message: "DSH protocol deadline elapsed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        DshError::RuntimeNotFound(_) => Refused {
            code: Refusal::NotInstalled,
            message: "DSH runtime is not installed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        DshError::Config(_) => Refused {
            code: Refusal::InvalidInput,
            message: "DSH runtime configuration is invalid".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        DshError::JsonRpc { message, .. } | DshError::TransportClosed(message) => {
            upstream_refusal(Refusal::ProtocolError, "DSH protocol failed", message)
        }
        _ => Refused {
            code: Refusal::ProtocolError,
            message: "DSH protocol failed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
    };
    match protocol_code {
        Some(code) => refusal.with_protocol_code(code),
        None => refusal,
    }
}

fn client_timeouts(timeouts: Timeouts) -> ClientTimeouts {
    ClientTimeouts {
        initialize_timeout: Some(timeouts.initialize),
        request_timeout: Some(timeouts.request),
        shutdown_timeout: Duration::from_secs(1),
        eof_grace: Duration::from_secs(1),
        term_grace: Duration::from_millis(500),
    }
}

/// Explicit request deadline budgets.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct DshTimeouts {
    /// Bound for one SDK request.
    pub request: Duration,
    /// Bound for the SDK initialize handshake.
    pub initialize: Duration,
}

impl DshTimeouts {
    /// Creates explicit protocol-step budgets.
    #[must_use]
    pub fn new(request: Duration) -> Self {
        Self {
            request,
            initialize: INITIALIZE_BUDGET,
        }
    }

    /// Replaces the SDK request budget.
    #[must_use]
    pub fn with_request(mut self, request: Duration) -> Self {
        self.request = request;
        self
    }

    /// Replaces the SDK initialize handshake budget.
    #[must_use]
    pub fn with_initialize(mut self, initialize: Duration) -> Self {
        self.initialize = initialize;
        self
    }
}

#[derive(Debug, Clone, Copy)]
struct Timeouts {
    request: Duration,
    initialize: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            request: REQUEST_BUDGET,
            initialize: INITIALIZE_BUDGET,
        }
    }
}

fn create_run_dir() -> Result<PathBuf, Refused> {
    crate::driver_io::create_private_temp_dir("dsh-attempt")
        .map_err(|_| refused(Refusal::InvalidInput, "cannot create DSH attempt directory"))
}

type DumpConfigCacheKey = (PathBuf, u64, u64, u64, i64, u32);
type DumpConfigCache = Arc<
    std::sync::Mutex<std::collections::HashMap<DumpConfigCacheKey, (Instant, (String, String))>>,
>;

fn dump_config_cache_key(verified: &VerifiedRuntime) -> DumpConfigCacheKey {
    let id = verified.file_id;
    (
        verified.canonical.clone(),
        id.dev,
        id.ino,
        id.size,
        id.mtime_secs,
        id.mtime_nanos,
    )
}

/// Driver for the supervised DeepSeek Harness SDK protocol.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DshDriver {
    timeouts: Timeouts,
    default_model_cache: DumpConfigCache,
}

impl Default for DshDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl DshDriver {
    /// Creates a driver with the finite kernel deadlines.
    #[must_use]
    pub fn new() -> Self {
        Self {
            timeouts: Timeouts::default(),
            default_model_cache: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// Creates a driver with explicit deadline budgets.
    #[must_use]
    pub fn with_timeouts(timeouts: DshTimeouts) -> Self {
        Self {
            timeouts: Timeouts {
                request: timeouts.request,
                initialize: timeouts.initialize,
            },
            default_model_cache: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    fn cached_default_model(&self, verified: &VerifiedRuntime) -> Option<(String, String)> {
        let key = dump_config_cache_key(verified);
        let cache = self
            .default_model_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache
            .get(&key)
            .filter(|(stored_at, _)| stored_at.elapsed() < DUMP_CONFIG_CACHE_TTL)
            .map(|(_, value)| value.clone())
    }

    fn cache_default_model(&self, verified: &VerifiedRuntime, pair: (String, String)) {
        let key = dump_config_cache_key(verified);
        let mut cache = self
            .default_model_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.insert(key, (Instant::now(), pair));
    }

    async fn resolve_model_cached(
        &self,
        verified: &VerifiedRuntime,
        selection: Option<&ModelSelection>,
    ) -> Result<(String, String), Refused> {
        let caller_provider = selection
            .and_then(|s| s.provider.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let caller_model = selection
            .map(|s| s.model_id.trim())
            .filter(|s| !s.is_empty());
        if let (Some(provider), Some(model)) = (caller_provider, caller_model) {
            return Ok((provider.to_owned(), model.to_owned()));
        }
        let (dumped_provider, dumped_model) = match self.cached_default_model(verified) {
            Some(pair) => pair,
            None => {
                let pair = dump_dsh_default_model(verified).await?;
                self.cache_default_model(verified, pair.clone());
                pair
            }
        };
        let provider = caller_provider
            .map(str::to_owned)
            .unwrap_or(dumped_provider);
        let model = caller_model.map(str::to_owned).unwrap_or(dumped_model);
        Ok((provider, model))
    }
}

fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: false,
        mcp_injection: false,
        resume: true,
    }
}

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::NotImplemented,
        mcp_injection: CapabilitySupport::ProtocolUnsupported,
        resume: CapabilitySupport::Supported,
    }
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(transport, Transport::NativeSdk { sdk: Sdk::Dsh, .. }) {
        Ok(())
    } else {
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew))
    }
}

#[derive(Debug)]
struct ClientNotification {
    method: String,
    payload: serde_json::Map<String, Value>,
}

enum ParsedFrame {
    Response(JsonRpcResponse),
    Request(deepseek_harness_sdk::IncomingRequest),
    Notification(ClientNotification),
}

enum Incoming {
    Frame { frame: ParsedFrame, byte_len: usize },
    Closed,
    Failed(Refused),
}

async fn read_json_line_limited<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    limit: usize,
) -> Result<bool, Refused> {
    buf.clear();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|_| protocol_error("DSH stdout read failed"))?;
        if available.is_empty() {
            return Ok(!buf.is_empty());
        }
        let newline = available.iter().position(|&b| b == b'\n');
        let content_len = newline.unwrap_or(available.len());
        if buf.len().saturating_add(content_len) > limit {
            return Err(protocol_error("DSH JSON-RPC frame exceeds the byte limit"));
        }
        buf.extend_from_slice(&available[..content_len]);
        let consume = newline.map_or(content_len, |idx| idx + 1);
        reader.consume(consume);
        if newline.is_some() {
            return Ok(true);
        }
    }
}

fn parse_incoming_frame(line: &[u8]) -> Result<ParsedFrame, Refused> {
    let text = std::str::from_utf8(line)
        .map_err(|_| protocol_error("DSH JSON-RPC frame is not valid UTF-8"))?;
    let value: Value = serde_json::from_str(text)
        .map_err(|_| protocol_error("DSH JSON-RPC frame is malformed JSON"))?;
    let Value::Object(mut map) = value else {
        return Err(protocol_error("DSH JSON-RPC frame is not a JSON object"));
    };
    if map.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(protocol_error("invalid JSON-RPC version"));
    }
    let has_method = map.contains_key("method");
    let has_id = map.contains_key("id");
    if has_method && has_id {
        let request: deepseek_harness_sdk::IncomingRequest =
            serde_json::from_value(Value::Object(map))
                .map_err(|_| protocol_error("invalid JSON-RPC request shape"))?;
        Ok(ParsedFrame::Request(request))
    } else if has_method {
        let Some(Value::String(method)) = map.remove("method") else {
            return Err(protocol_error("invalid JSON-RPC notification method"));
        };
        let payload = match map.remove("params") {
            Some(Value::Object(params)) => params,
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(_) => return Err(protocol_error("invalid JSON-RPC notification params")),
        };
        Ok(ParsedFrame::Notification(ClientNotification {
            method,
            payload,
        }))
    } else {
        let response: JsonRpcResponse = serde_json::from_value(Value::Object(map))
            .map_err(|_| protocol_error("invalid JSON-RPC response shape"))?;
        Ok(ParsedFrame::Response(response))
    }
}

fn stderr_is_auth_failure(tail: &StderrTail) -> bool {
    is_auth_failure(&String::from_utf8_lossy(&tail.snapshot()))
}

async fn stop_stderr_task(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
}

async fn flush_stderr_task(task: Option<JoinHandle<()>>) {
    let Some(mut task) = task else {
        return;
    };
    if tokio::time::timeout(STDERR_DRAIN_BUDGET, &mut task)
        .await
        .is_err()
    {
        task.abort();
        let _ = task.await;
    }
}

fn parse_yaml_kv(line: &str) -> Option<(&str, &str)> {
    for (idx, ch) in line.char_indices() {
        if ch == ':' {
            let rest = &line[idx + 1..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let key = line[..idx].trim();
                if !key.is_empty() {
                    return Some((key, rest));
                }
                return None;
            }
        }
    }
    None
}

fn parse_yaml_scalar(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let value = if let Some(rest) = trimmed.strip_prefix('\'') {
        let mut chars = rest.char_indices().peekable();
        let mut out = String::new();
        let mut closed = false;
        let mut trailing = "";
        while let Some((idx, ch)) = chars.next() {
            if ch == '\'' {
                if let Some((_, '\'')) = chars.peek().copied() {
                    chars.next();
                    out.push('\'');
                } else {
                    closed = true;
                    trailing = &rest[idx + 1..];
                    break;
                }
            } else {
                out.push(ch);
            }
        }
        if !closed {
            return None;
        }
        let trailing = trailing.trim_start();
        if !trailing.is_empty() && !trailing.starts_with('#') {
            return None;
        }
        out
    } else if let Some(rest) = trimmed.strip_prefix('"') {
        let mut chars = rest.char_indices();
        let mut out = String::new();
        let mut closed = false;
        let mut trailing = "";
        while let Some((idx, ch)) = chars.next() {
            if ch == '\\' {
                let (_, escaped) = chars.next()?;
                match escaped {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else if ch == '"' {
                closed = true;
                trailing = &rest[idx + 1..];
                break;
            } else {
                out.push(ch);
            }
        }
        if !closed {
            return None;
        }
        let trailing = trailing.trim_start();
        if !trailing.is_empty() && !trailing.starts_with('#') {
            return None;
        }
        out
    } else {
        let mut end = trimmed.len();
        let mut prev_ws = false;
        for (idx, ch) in trimmed.char_indices() {
            if ch == '#' && prev_ws {
                end = idx;
                break;
            }
            prev_ws = ch == ' ' || ch == '\t';
        }
        trimmed[..end].trim().to_owned()
    };
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn parse_dsh_default_model(yaml: &str) -> Option<(String, String)> {
    struct ItemState {
        item_indent: usize,
        id: Option<String>,
        config_indent: Option<usize>,
        config_entry_indent: Option<usize>,
        provider: Option<String>,
        model: Option<String>,
    }

    impl ItemState {
        fn finish(self) -> Option<(String, String)> {
            if self.id.as_deref() == Some("agent-default-model") {
                Some((self.provider?, self.model?))
            } else {
                None
            }
        }
    }

    let mut current: Option<ItemState> = None;

    for raw_line in yaml.lines() {
        let indent = raw_line.bytes().take_while(|b| *b == b' ').count();
        let content = raw_line[indent..].trim_end();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }

        if let Some(state) = current.as_ref()
            && indent <= state.item_indent
            && let Some(finished) = current.take().and_then(ItemState::finish)
        {
            return Some(finished);
        }

        if let Some(item_rest) = content
            .strip_prefix("- ")
            .or_else(|| (content == "-").then_some(""))
        {
            let mut state = ItemState {
                item_indent: indent,
                id: None,
                config_indent: None,
                config_entry_indent: None,
                provider: None,
                model: None,
            };
            if let Some((key, value)) = parse_yaml_kv(item_rest) {
                match key {
                    "id" => state.id = parse_yaml_scalar(value),
                    "config" => {
                        state.config_indent = Some(indent + 2);
                    }
                    _ => {}
                }
            }
            current = Some(state);
            continue;
        }

        let Some(state) = current.as_mut() else {
            continue;
        };

        if let Some(config_indent) = state.config_indent {
            if indent <= config_indent {
                state.config_indent = None;
                state.config_entry_indent = None;
            } else {
                let entry_indent = *state.config_entry_indent.get_or_insert(indent);
                if indent == entry_indent
                    && let Some((key, value)) = parse_yaml_kv(content)
                {
                    match key {
                        "provider" => state.provider = parse_yaml_scalar(value),
                        "model" => state.model = parse_yaml_scalar(value),
                        _ => {}
                    }
                }
                continue;
            }
        }

        if let Some((key, value)) = parse_yaml_kv(content) {
            match key {
                "id" => state.id = parse_yaml_scalar(value),
                "config" => {
                    state.config_indent = Some(indent);
                    state.config_entry_indent = None;
                }
                _ => {}
            }
        }
    }

    current.and_then(ItemState::finish)
}

async fn read_stdout_until_leader_exit(
    tree: &mut ProcessTree,
    mut stdout: ChildStdout,
    limit: usize,
) -> (Result<Vec<u8>, ()>, Result<std::process::ExitStatus, ()>) {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];
    let mut read_done = false;
    let mut status: Option<Result<std::process::ExitStatus, ()>> = None;
    let mut leader_exited_at: Option<Instant> = None;
    let mut last_progress: Option<Instant> = None;
    loop {
        if status.is_none() {
            match tree.leader() {
                LeaderState::Exited(exit) => {
                    status = Some(Ok(exit));
                    leader_exited_at = Some(Instant::now());
                }
                LeaderState::Alive => {}
                LeaderState::AlreadyReaped | LeaderState::ObservationFailed => {
                    status = Some(Err(()));
                    leader_exited_at = Some(Instant::now());
                }
            }
        }
        if read_done && status.is_some() {
            break;
        }
        if read_done {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        }
        if let Some(exited_at) = leader_exited_at {
            let idle_since = last_progress.map_or(exited_at, |progress| progress.max(exited_at));
            if idle_since.elapsed() >= LEADER_EXIT_DRAIN_BUDGET {
                break;
            }
        }
        tokio::select! {
            read = stdout.read(&mut buffer) => match read {
                Ok(0) => read_done = true,
                Ok(count) => {
                    if output.len().saturating_add(count) > limit {
                        return (Err(()), Err(()));
                    }
                    output.extend_from_slice(&buffer[..count]);
                    last_progress = Some(Instant::now());
                }
                Err(_) => return (Err(()), Err(())),
            },
            () = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }
    (Ok(output), status.unwrap_or(Err(())))
}

async fn dump_dsh_default_model(verified: &VerifiedRuntime) -> Result<(String, String), Refused> {
    dump_dsh_default_model_with_budget(verified, DUMP_CONFIG_BUDGET).await
}

async fn dump_dsh_default_model_with_budget(
    verified: &VerifiedRuntime,
    budget: Duration,
) -> Result<(String, String), Refused> {
    let attempt_dir = AttemptDir::new().map_err(|_| {
        refused(
            Refusal::ProbeFailed,
            "DSH default model discovery cannot create temporary directory",
        )
        .with_stage(FailureStage::Startup)
    })?;
    let mut args: Vec<OsString> = SEALED_ARGS.iter().map(OsString::from).collect();
    args.push(OsString::from("--dump-config"));
    let (spawned, stderr) = Supervisor::new()
        .spawn_with_stderr(SpawnSpec {
            program: verified.canonical.as_path(),
            args: &args,
            cwd: attempt_dir.path(),
            env: &[],
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Piped,
        })
        .await
        .map_err(|_| {
            refused(
                Refusal::ProbeFailed,
                "DSH default model discovery failed to start",
            )
            .with_stage(FailureStage::Spawn)
        })?;
    let (mut tree, stdio) = spawned.into_parts();
    let stderr_tail = Arc::new(std::sync::Mutex::new(StderrTail::default()));
    let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
        stderr,
        Arc::clone(&stderr_tail),
    )));
    let stdin = stdio.stdin;
    let stdout = stdio.stdout;
    drop(stdin);

    let outcome = tokio::time::timeout(
        budget,
        read_stdout_until_leader_exit(&mut tree, stdout, DUMP_CONFIG_MAX_STDOUT_BYTES),
    )
    .await;

    let (reason, abort) = if outcome.is_err() {
        (ReclaimReason::Timeout, AbortObservation::Requested)
    } else {
        (ReclaimReason::Shutdown, AbortObservation::NotRequested)
    };
    let proof = reclaim_tree(tree, reason, abort).await;
    flush_stderr_task(stderr_task.into_inner()).await;
    drop(attempt_dir);
    ensure_reclaimed(&proof)?;

    let (bytes, status) = outcome.map_err(|_| {
        refused(
            Refusal::ProbeFailed,
            "DSH default model discovery timed out",
        )
        .with_stage(FailureStage::Startup)
    })?;
    let bytes = bytes.map_err(|_| {
        refused(
            Refusal::ProbeFailed,
            "DSH default model discovery output failed or exceeded limit",
        )
        .with_stage(FailureStage::Startup)
    })?;
    let status = status.map_err(|_| {
        refused(
            Refusal::ProbeFailed,
            "DSH default model discovery exit status could not be observed",
        )
        .with_stage(FailureStage::Startup)
    })?;
    if !status.success() {
        let exit_code = status.code();
        let auth_failure = {
            let tail = stderr_tail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            stderr_is_auth_failure(&tail)
        };
        let mut error = if auth_failure {
            host_auth_unavailable(DriverId::Dsh)
        } else {
            refused(
                Refusal::ProbeFailed,
                "DSH default model discovery exited with failure",
            )
            .with_stage(FailureStage::Startup)
        };
        if let Some(code) = exit_code {
            error = error.with_exit_code(code);
        }
        return Err(error);
    }
    let yaml = std::str::from_utf8(&bytes).map_err(|_| {
        refused(
            Refusal::ProbeFailed,
            "DSH default model discovery output is not valid UTF-8",
        )
        .with_stage(FailureStage::Startup)
    })?;
    parse_dsh_default_model(yaml).ok_or_else(|| {
        refused(
            Refusal::ProbeFailed,
            "DSH default model is missing from runtime configuration",
        )
        .with_stage(FailureStage::Startup)
    })
}

async fn dump_dsh_catalog_with_budget(
    verified: &VerifiedRuntime,
    budget: Duration,
) -> Result<ModelCatalog, Refused> {
    let (provider, model) = dump_dsh_default_model_with_budget(verified, budget)
        .await
        .map_err(|error| error.with_stage(FailureStage::Catalog))?;
    let entry = ProviderInfo::new(
        provider.clone(),
        vec![ModelInfo::new(model.clone(), None, None).with_is_default(true)],
    )
    .with_is_default(true);
    Ok(
        ModelCatalog::customizable(CatalogSource::DshDumpConfig, vec![entry])
            .with_default_provider(Some(provider))
            .with_default_model(Some(model))
            .sanitized(),
    )
}

#[cfg(all(test, unix))]
async fn resolve_model(
    verified: &VerifiedRuntime,
    selection: Option<&ModelSelection>,
) -> Result<(String, String), Refused> {
    let caller_provider = selection
        .and_then(|s| s.provider.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let caller_model = selection
        .map(|s| s.model_id.trim())
        .filter(|s| !s.is_empty());
    if let (Some(provider), Some(model)) = (caller_provider, caller_model) {
        return Ok((provider.to_owned(), model.to_owned()));
    }
    let (dumped_provider, dumped_model) = dump_dsh_default_model(verified).await?;
    let provider = caller_provider
        .map(str::to_owned)
        .unwrap_or(dumped_provider);
    let model = caller_model.map(str::to_owned).unwrap_or(dumped_model);
    Ok((provider, model))
}

struct Client {
    writer: JsonRpcLineTransport<tokio::io::Empty, ChildStdin>,
    incoming: mpsc::Receiver<Incoming>,
    _reader: AbortOnDrop,
    stderr_task: Option<AbortOnDrop>,
    stderr_tail: Arc<std::sync::Mutex<StderrTail>>,
    timeouts: ClientTimeouts,
    next_id: u64,
    notifications: std::collections::VecDeque<(ClientNotification, usize)>,
    retained_notification_bytes: usize,
    session_id: String,
    provider: String,
    model: String,
    reasoning_effort: Option<String>,
}

impl Client {
    #[allow(clippy::too_many_arguments)]
    fn new(
        stdout: ChildStdout,
        stdin: ChildStdin,
        stderr_task: AbortOnDrop,
        stderr_tail: Arc<std::sync::Mutex<StderrTail>>,
        timeouts: ClientTimeouts,
        session_id: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
        reasoning_effort: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel(64);
        let reader = AbortOnDrop::new(tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                match read_json_line_limited(&mut reader, &mut buf, MAX_LINE_LEN).await {
                    Ok(true) => {
                        let line = buf.trim_ascii();
                        if line.is_empty() {
                            continue;
                        }
                        let byte_len = line.len();
                        match parse_incoming_frame(line) {
                            Ok(frame) => {
                                if tx.send(Incoming::Frame { frame, byte_len }).await.is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                let _ = tx.send(Incoming::Failed(error)).await;
                                break;
                            }
                        }
                    }
                    Ok(false) => {
                        let _ = tx.send(Incoming::Closed).await;
                        break;
                    }
                    Err(error) => {
                        let _ = tx.send(Incoming::Failed(error)).await;
                        break;
                    }
                }
            }
        }));
        Self {
            writer: JsonRpcLineTransport::new(tokio::io::empty(), stdin),
            incoming: rx,
            _reader: reader,
            stderr_task: Some(stderr_task),
            stderr_tail,
            timeouts,
            next_id: 0,
            notifications: std::collections::VecDeque::new(),
            retained_notification_bytes: 0,
            session_id: session_id.into(),
            provider: provider.into(),
            model: model.into(),
            reasoning_effort,
        }
    }

    async fn stop_stderr(&mut self) {
        stop_stderr_task(self.stderr_task.take().and_then(AbortOnDrop::into_inner)).await;
    }

    async fn classify_error(&mut self, error: Refused) -> Refused {
        if error.code != Refusal::ProtocolError {
            return error;
        }
        if let Some(task) = self.stderr_task.take()
            && let Some(mut handle) = task.into_inner()
            && tokio::time::timeout(STDERR_CLASSIFY_BUDGET, &mut handle)
                .await
                .is_err()
        {
            self.stderr_task = Some(AbortOnDrop::new(handle));
        }
        let auth_failure = {
            let tail = self
                .stderr_tail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            stderr_is_auth_failure(&tail)
        };
        if auth_failure {
            host_auth_unavailable(DriverId::Dsh)
                .with_prompt_dispatched(error.prompt_dispatched)
                .with_observed_codes(&error)
        } else {
            error
        }
    }

    async fn write(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<JsonRpcId, Refused> {
        self.next_id += 1;
        let id = JsonRpcId::Number(
            i64::try_from(self.next_id).map_err(|_| protocol_error("request id overflow"))?,
        );
        tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.writer.write_frame(
                &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
            ),
        )
        .await
        .map_err(|_| refused(Refusal::Timeout, "DSH write deadline elapsed"))?
        .map_err(sdk_error)?;
        Ok(id)
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        capture_notifications: bool,
        stage: FailureStage,
    ) -> Result<Value, Refused> {
        let timeout = if method == "initialize" {
            self.timeouts
                .initialize_timeout
                .unwrap_or(INITIALIZE_BUDGET)
        } else {
            self.timeouts.request_timeout.unwrap_or(REQUEST_BUDGET)
        };
        let deadline = Instant::now() + timeout;
        let id = match self.write(method, params, deadline).await {
            Ok(id) => id,
            Err(error) => {
                return Err(self.classify_error(error).await.with_default_stage(stage));
            }
        };
        match tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.await_response(id, capture_notifications),
        )
        .await
        {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(self.classify_error(error).await.with_default_stage(stage)),
            Err(_) => {
                Err(refused(Refusal::Timeout, "DSH request deadline elapsed").with_stage(stage))
            }
        }
    }

    async fn await_response(
        &mut self,
        id: JsonRpcId,
        capture_notifications: bool,
    ) -> Result<Value, Refused> {
        async {
            loop {
                match self.incoming.recv().await {
                    Some(Incoming::Frame {
                        frame,
                        byte_len: frame_bytes,
                    }) => match frame {
                        ParsedFrame::Response(response) if response.id == id => {
                            return response_value(response);
                        }
                        ParsedFrame::Response(_) => {
                            return Err(protocol_error("unexpected DSH response id"));
                        }
                        ParsedFrame::Request(request) => {
                            let response = json!({"jsonrpc": "2.0", "id": request.id,
                                "error": {"code": -32601, "message": "client requests unsupported"}});
                            let timeout = self.timeouts.request_timeout.unwrap_or(REQUEST_BUDGET);
                            tokio::time::timeout(timeout, self.writer.write_frame(&response))
                                .await
                                .map_err(|_| refused(Refusal::Timeout, "DSH write deadline elapsed"))?
                                .map_err(sdk_error)?;
                            return Err(protocol_error("runtime sent an unsupported client request"));
                        }
                        ParsedFrame::Notification(notification) => {
                            if capture_notifications {
                                if self.notifications.len() >= MAX_RETAINED_NOTIFICATIONS {
                                    return Err(protocol_error(
                                        "DSH pre-response notification count limit exceeded",
                                    ));
                                }
                                if self
                                    .retained_notification_bytes
                                    .saturating_add(frame_bytes)
                                    > MAX_RETAINED_NOTIFICATION_BYTES
                                {
                                    return Err(protocol_error(
                                        "DSH pre-response notification byte limit exceeded",
                                    ));
                                }
                                self.retained_notification_bytes += frame_bytes;
                                self.notifications.push_back((notification, frame_bytes));
                            }
                        }
                    },
                    Some(Incoming::Closed) | None => {
                        return Err(protocol_error("DSH transport closed"));
                    }
                    Some(Incoming::Failed(error)) => return Err(error),
                }
            }
        }
        .await
    }

    async fn initialize(&mut self, cwd: &Path) -> Result<InitializeResult, Refused> {
        let params = initialize_params(
            cwd,
            &self.provider,
            &self.model,
            self.reasoning_effort.as_deref(),
        );
        let value = self
            .request(
                "initialize",
                serde_json::to_value(params).map_err(|error| sdk_error(DshError::Json(error)))?,
                false,
                FailureStage::Initialize,
            )
            .await?;
        let result: InitializeResult = serde_json::from_value(value)
            .map_err(|_| protocol_error("initialize result shape is invalid"))?;
        if result.server_info.name.as_deref() != Some(SERVER_IDENTITY)
            || result.server_info.version.as_deref().is_none()
        {
            return Err(protocol_error("initialize server identity is invalid"));
        }
        Ok(result)
    }

    async fn resume_session(&mut self) -> Result<(), Refused> {
        let params = SessionResumeParams {
            session_id: self.session_id.clone(),
        };
        self.request(
            "session/resume",
            serde_json::to_value(params).map_err(|error| sdk_error(DshError::Json(error)))?,
            false,
            FailureStage::SessionNew,
        )
        .await?;
        Ok(())
    }

    async fn next_event(&mut self) -> Result<Option<ClientNotification>, Refused> {
        if let Some((notification, bytes)) = self.notifications.pop_front() {
            self.retained_notification_bytes =
                self.retained_notification_bytes.saturating_sub(bytes);
            return Ok(Some(notification));
        }
        match self.incoming.recv().await {
            Some(Incoming::Frame { frame, .. }) => match frame {
                ParsedFrame::Notification(notification) => Ok(Some(notification)),
                ParsedFrame::Response(response)
                    if response.id == JsonRpcId::Number(self.next_id as i64) =>
                {
                    Err(protocol_error("duplicate or late response"))
                }
                ParsedFrame::Response(_) => Err(protocol_error("unexpected DSH response id")),
                ParsedFrame::Request(_) => Err(protocol_error("unexpected client request")),
            },
            Some(Incoming::Closed) | None => Ok(None),
            Some(Incoming::Failed(error)) => Err(self.classify_error(error).await),
        }
    }
}

fn response_value(response: JsonRpcResponse) -> Result<Value, Refused> {
    match response.outcome {
        deepseek_harness_sdk::JsonRpcResponseOutcome::Success { result } => Ok(result),
        deepseek_harness_sdk::JsonRpcResponseOutcome::Error { error } => {
            if is_auth_failure(&error.message) {
                let auth = host_auth_unavailable(DriverId::Dsh);
                return Err(match error.code {
                    Some(code) => auth.with_protocol_code(code),
                    None => auth,
                });
            }
            if error.code == Some(-32603)
                && error.message == "no adapter registered for provider \"loopback\""
            {
                return Err(refused(
                    Refusal::ProtocolError,
                    "DSH runtime has no adapter registered for the loopback provider",
                )
                .with_protocol_code(-32603));
            }
            {
                let refusal = upstream_refusal(
                    Refusal::ProtocolError,
                    "DSH protocol request failed",
                    &error.message,
                );
                match error.code {
                    Some(code) => Err(refusal.with_protocol_code(code)),
                    None => Err(refusal),
                }
            }
        }
    }
}

struct AttemptDir {
    path: PathBuf,
}

impl AttemptDir {
    fn new() -> Result<Self, Refused> {
        Ok(Self {
            path: create_run_dir()?,
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for AttemptDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct Connected {
    client: Client,
    tree: ProcessTree,
}

fn initialize_params(
    cwd: &Path,
    provider: &str,
    model: &str,
    reasoning_effort: Option<&str>,
) -> InitializeParams {
    InitializeParams {
        cwd: cwd.to_string_lossy().into_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning_effort: reasoning_effort.map(str::to_owned),
        max_tokens: None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn spawn_connected(
    verified: &VerifiedRuntime,
    cwd: &Path,
    session_id: impl Into<String>,
    timeouts: ClientTimeouts,
    resolved: (&str, &str),
    reasoning_effort: Option<&str>,
    launch_args: &[String],
    env: &[(String, OsString)],
) -> Result<Connected, Refused> {
    let (resolved_provider, resolved_model) = resolved;
    let args: Vec<OsString> = launch_args.iter().map(OsString::from).collect();
    let spec = SpawnSpec {
        program: verified.canonical.as_path(),
        args: &args,
        cwd,
        env,
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Piped,
    };
    let supervisor = Supervisor::new();
    let (spawned, stderr) = supervisor.spawn_with_stderr(spec).await.map_err(|error| {
        Refused {
            code: error.code,
            message: "DSH runtime failed to start".to_owned(),
            source: Some(Box::new(error)),
            prompt_dispatched: false,
        }
        .with_stage(FailureStage::Spawn)
    })?;
    let (tree, pipes) = spawned.into_parts();
    let stderr_tail = Arc::new(std::sync::Mutex::new(StderrTail::default()));
    let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
        stderr,
        Arc::clone(&stderr_tail),
    )));
    Ok(Connected {
        client: Client::new(
            pipes.stdout,
            pipes.stdin,
            stderr_task,
            stderr_tail,
            timeouts,
            session_id,
            resolved_provider,
            resolved_model,
            reasoning_effort.map(str::to_owned),
        ),
        tree,
    })
}

async fn reclaim_tree(
    tree: ProcessTree,
    reason: ReclaimReason,
    abort: AbortObservation,
) -> ReclaimProof {
    tree.reclaim(ReclaimRequest {
        reason,
        abort,
        budget: ReclaimCoordinator::default_budget(),
    })
    .await
}

fn reclaim_reason(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Timeout => ReclaimReason::Timeout,
        Refusal::Cancelled => ReclaimReason::Cancelled,
        _ => ReclaimReason::Shutdown,
    }
}

fn reclaim_abort(error: &Refused) -> AbortObservation {
    match error.code {
        Refusal::Timeout | Refusal::Cancelled => AbortObservation::Requested,
        _ => AbortObservation::NotRequested,
    }
}

#[async_trait]
impl Driver for DshDriver {
    fn id(&self) -> DriverId {
        DriverId::Dsh
    }

    fn transport(&self) -> Transport {
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        }
    }

    fn declared(&self) -> Capabilities {
        declared_capabilities()
    }

    fn support(&self) -> CapabilitySupportSet {
        support_levels()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic]
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    }

    fn supports_model_selection(&self) -> bool {
        true
    }

    fn supports_model_provider(&self) -> bool {
        true
    }

    fn supports_reasoning_effort(&self) -> bool {
        true
    }

    fn supports_session_env(&self) -> bool {
        true
    }

    fn supports_multimodal(&self) -> bool {
        true
    }

    fn supports_steering(&self) -> bool {
        true
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        matches!(source, CatalogSource::DshDumpConfig)
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        async {
            let verified = registry.resolve(runtime)?;
            registry.revalidate(runtime)?;
            let catalog = verified
                .catalog_binding()
                .ok_or_else(|| refused(Refusal::Unsupported, "runtime has no catalog binding"))?;
            if !matches!(catalog.source, CatalogSource::DshDumpConfig) {
                return Err(refused(
                    Refusal::Unsupported,
                    "runtime catalog source is not dsh dump config",
                ));
            }
            validate_transport(&catalog.transport)?;
            let model_catalog = dump_dsh_catalog_with_budget(&verified, DUMP_CONFIG_BUDGET).await?;
            if let (Some(provider), Some(model)) = (
                model_catalog.default_provider.clone(),
                model_catalog.default_model.clone(),
            ) {
                self.cache_default_model(&verified, (provider, model));
            }
            Ok(model_catalog)
        }
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.probe_binding(runtime, registry, profile, None).await
    }

    async fn probe_binding(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
        binding_id: Option<&str>,
    ) -> Result<ProbeReport, Refused> {
        let started = Instant::now();
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_matching(profile, binding_id, &self.transport())
            .ok_or_else(|| {
                Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew)
            })?;
        validate_transport(&binding.transport)?;
        let launch_args = compose_launch_args(
            SEALED_ARGS,
            SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Refuse,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let cwd = std::env::temp_dir();
        let session_id = mint_session_id()
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let (resolved_provider, resolved_model) = self
            .resolve_model_cached(&verified, None)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let connected = spawn_connected(
            &verified,
            &cwd,
            session_id,
            client_timeouts(self.timeouts),
            (&resolved_provider, &resolved_model),
            None,
            &launch_args,
            &[],
        )
        .await?;
        let Connected { mut client, tree } = connected;
        let result = client
            .initialize(&cwd)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Initialize));
        let proof = reclaim_tree(
            tree,
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        )
        .await;
        client.stop_stderr().await;
        drop(client);
        let reclaim = ensure_reclaimed(&proof);
        reclaim?;
        result?;
        let support = support_levels().narrowed(&Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        });
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: self.id(),
            profile,
            negotiated: support.to_capabilities(),
            support,
            supported_profiles: self.supported_profiles(),
            pure_reasoning_support: self.pure_reasoning_support(),
            structured_shot_support: self.structured_shot_support(),
            host_auth: HostAuthStatus::Unobserved,
            handshake: started.elapsed(),
        })
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let timeout = crate::contracts::admit(self, &options)?;
        let session = self
            .open_unbounded(runtime, registry, options)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        Ok(crate::contracts::bound_session(session, timeout))
    }

    async fn open_unbounded(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.open_session(runtime, registry, options)
            .await
            .map(|session| Box::new(session) as Box<dyn Session>)
    }
}

impl DshDriver {
    async fn open_session(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<DshSession, Refused> {
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_matching(
                options.profile,
                options.binding.as_deref(),
                &self.transport(),
            )
            .ok_or_else(|| {
                Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew)
            })?;
        validate_transport(&binding.transport)?;
        let launch_args = compose_launch_args(
            SEALED_ARGS,
            SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Refuse,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let cwd = std::fs::canonicalize(&options.cwd).map_err(|_| {
            refused(Refusal::InvalidInput, "DSH working directory is missing")
                .with_stage(FailureStage::SessionNew)
        })?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "DSH working directory is not a directory",
            )
            .with_stage(FailureStage::SessionNew));
        }
        let handle = SessionHandle::mint();
        let resume_pending = options.resume.is_some();
        let observed = Capabilities {
            streaming: true,
            cancel: true,
            resume: resume_pending,
            ..Capabilities::default()
        };
        let capabilities = support_levels().narrowed(&observed).to_capabilities();
        let session_id = match options.resume {
            Some(token) => token,
            None => mint_session_id()
                .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?,
        };
        let (resolved_provider, resolved_model) = self
            .resolve_model_cached(&verified, options.model.as_ref())
            .await
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let reasoning_effort = options.reasoning_effort.as_deref().or_else(|| {
            options
                .model
                .as_ref()
                .and_then(|selection| selection.reasoning_effort.as_deref())
        });
        let env_overlay = crate::supervise::env::spawn_overlay(&options.env);
        let connected = spawn_connected(
            &verified,
            &cwd,
            session_id.clone(),
            client_timeouts(self.timeouts),
            (&resolved_provider, &resolved_model),
            reasoning_effort,
            &launch_args,
            &env_overlay,
        )
        .await?;
        let (closed_tx, closed_rx) = watch::channel(false);
        let Connected { mut client, tree } = connected;
        let initialized = if resume_pending {
            // Validate a resume token eagerly so a bad token fails open, not first turn.
            let result = async {
                client
                    .initialize(&cwd)
                    .await
                    .map_err(|error| error.with_default_stage(FailureStage::Initialize))?;
                client
                    .resume_session()
                    .await
                    .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
                Ok::<(), Refused>(())
            }
            .await;
            if let Err(error) = result {
                let proof = reclaim_tree(tree, reclaim_reason(&error), reclaim_abort(&error)).await;
                client.stop_stderr().await;
                drop(client);
                return match ensure_reclaimed(proof) {
                    Ok(()) => Err(error),
                    Err(reclaim) => Err(Refused {
                        source: Some(Box::new(error)),
                        ..reclaim
                    }
                    .with_stage(FailureStage::Reclaim)),
                };
            }
            true
        } else {
            false
        };
        Ok(DshSession {
            client: AsyncMutex::new(client),
            tree: AsyncMutex::new(Some(tree)),
            cwd,
            session_id,
            initialized: AtomicBool::new(initialized),
            handle,
            capabilities,
            prompt_dispatched: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            reclaim: ReclaimCoordinator::new(),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            pending_steer: AsyncMutex::new(Vec::new()),
            steer_notify: Notify::new(),
            cancel_done: Notify::new(),
        })
    }
}

fn validate_event_shape(event: &Value) -> Result<&str, Refused> {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| protocol_error("session event type is missing or invalid"))?;
    if !event.get("data").is_some_and(Value::is_object) {
        return Err(protocol_error("session event data is missing or invalid"));
    }
    Ok(kind)
}

fn map_event(event: &Value, sink: &mut dyn FrameSink) -> Result<Option<TurnOutcome>, Refused> {
    match validate_event_shape(event)? {
        "assistant/message" => {
            let content = event
                .pointer("/data/message/content")
                .and_then(Value::as_array)
                .ok_or_else(|| protocol_error("assistant message content is missing"))?;
            for block in content {
                let Some(block) = block.as_object() else {
                    return Err(protocol_error("assistant content block is invalid"));
                };
                let frame = match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        block
                            .get("text")
                            .and_then(Value::as_str)
                            .map(|text| TurnFrame::Text {
                                delta: text.to_owned(),
                            })
                    }
                    Some("reasoning") => {
                        block
                            .get("text")
                            .and_then(Value::as_str)
                            .map(|text| TurnFrame::Thought {
                                delta: text.to_owned(),
                            })
                    }
                    Some("tool-call") => Some(TurnFrame::ToolCall {
                        id: block
                            .get("id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| protocol_error("tool call id missing"))?
                            .to_owned(),
                        name: block
                            .get("name")
                            .and_then(Value::as_str)
                            .ok_or_else(|| protocol_error("tool call name missing"))?
                            .to_owned(),
                        input: serde_json::from_str(
                            block
                                .get("arguments")
                                .and_then(Value::as_str)
                                .unwrap_or("{}"),
                        )
                        .unwrap_or(Value::Null),
                    }),
                    Some("tool-result") => {
                        let id = block
                            .get("toolCallId")
                            .and_then(Value::as_str)
                            .ok_or_else(|| protocol_error("tool result id missing"))?;
                        let output = block
                            .get("content")
                            .and_then(Value::as_array)
                            .ok_or_else(|| protocol_error("tool result content is missing"))?
                            .iter()
                            .filter_map(|item| item.get("text").and_then(Value::as_str))
                            .collect::<String>();
                        let is_error = block.get("isError").and_then(Value::as_bool);
                        Some(TurnFrame::ToolCallUpdate {
                            id: id.to_owned(),
                            output,
                            status: Some(if is_error == Some(true) {
                                ToolCallStatus::Failed
                            } else {
                                ToolCallStatus::Completed
                            }),
                            is_error,
                            exit_code: None,
                            diff: None,
                        })
                    }
                    _ => None,
                };
                if let Some(frame) = frame {
                    sink.push(frame)?;
                }
            }
        }
        "turn/end" => {
            let reason = event
                .pointer("/data/reason/kind")
                .and_then(Value::as_str)
                .ok_or_else(|| protocol_error("turn end reason is missing"))?;
            let stop = match reason {
                "completed" => StopReason::EndTurn,
                "cancelled" => StopReason::Cancelled,
                _ => return Err(Refusal::ProtocolError.into()),
            };
            return Ok(Some(TurnOutcome { stop, usage: None }));
        }
        _ => {}
    }
    Ok(None)
}

fn is_inbox_receipt(event: &Value, message_id: &str) -> bool {
    if event.get("type").and_then(Value::as_str) != Some("agent/inbox/spliced") {
        return false;
    }
    event
        .pointer("/data/inserted")
        .and_then(Value::as_array)
        .is_some_and(|inserted| {
            inserted
                .iter()
                .any(|item| item.get("id").and_then(Value::as_str) == Some(message_id))
        })
}

struct SteerRequest {
    prompt: String,
    reply: oneshot::Sender<Result<(), Refused>>,
}

enum TurnStep {
    Steer,
    Event(Result<Option<ClientNotification>, Refused>),
}

async fn dsh_content_blocks(
    content: Vec<crate::ContentBlock>,
) -> Result<Vec<ContentBlock>, Refused> {
    let mut blocks = Vec::with_capacity(content.len());
    for block in content {
        let mapped = match block {
            crate::ContentBlock::Text { text } => ContentBlock::Text { text },
            crate::ContentBlock::ImageBase64 { media_type, data } => {
                inline_image_block(data, media_type)
            }
            crate::ContentBlock::ImagePath { path } => {
                let (media_type, data) = crate::contracts::load_image_block_async(&path).await?;
                inline_image_block(data, media_type)
            }
            crate::ContentBlock::FileRef { .. } => {
                return Err(Refused::new(
                    Refusal::Unsupported,
                    "DSH prompt input does not accept local file references",
                ));
            }
        };
        blocks.push(mapped);
    }
    Ok(blocks)
}

fn inline_image_block(data: String, mime_type: String) -> ContentBlock {
    ContentBlock::Unknown(json!({
        "type": "image",
        "data": data,
        "mimeType": mime_type,
    }))
}

async fn deliver_steers(
    client: &mut Client,
    session_id: &str,
    pending_steer: &AsyncMutex<Vec<SteerRequest>>,
) {
    let pending: Vec<SteerRequest> = pending_steer.lock().await.drain(..).collect();
    for request in pending {
        if request.reply.is_closed() {
            continue;
        }
        let params = SessionPromptParams {
            session_id: session_id.to_owned(),
            content_blocks: vec![ContentBlock::Text {
                text: request.prompt,
            }],
        };
        let result = async {
            let params =
                serde_json::to_value(params).map_err(|error| sdk_error(DshError::Json(error)))?;
            let value = client
                .request("session/prompt", params, true, FailureStage::PromptDispatch)
                .await
                .map_err(prompt_dispatch_stage)?;
            let receipt: SessionPromptResult = serde_json::from_value(value)
                .map_err(|_| protocol_error("session prompt receipt is invalid"))?;
            if receipt.message_id.is_empty() {
                return Err(protocol_error("session prompt message id is empty"));
            }
            Ok(())
        }
        .await
        .map_err(prompt_dispatch_stage);
        let _ = request.reply.send(result);
    }
}

async fn run_turn(
    client: &mut Client,
    content_blocks: Vec<ContentBlock>,
    sink: &mut dyn FrameSink,
    dispatched: &AtomicBool,
    pending_steer: &AsyncMutex<Vec<SteerRequest>>,
    steer_notify: &Notify,
) -> Result<TurnOutcome, Refused> {
    let session_id = client.session_id.clone();
    let params = SessionPromptParams {
        session_id: session_id.clone(),
        content_blocks,
    };
    let params = serde_json::to_value(params)
        .map_err(|error| prompt_dispatch_stage(sdk_error(DshError::Json(error))))?;
    dispatched.store(true, Ordering::Release);
    let value = client
        .request("session/prompt", params, true, FailureStage::PromptDispatch)
        .await
        .map_err(|error| prompt_dispatch_stage(error.with_prompt_dispatched(true)))?;
    let result = async {
        let receipt: SessionPromptResult = serde_json::from_value(value)
            .map_err(|_| protocol_error("session prompt receipt is invalid"))?;
        if receipt.message_id.is_empty() {
            return Err(protocol_error("session prompt message id is empty"));
        }
        let mut receipt_seen = false;
        loop {
            let step = tokio::select! {
                biased;
                () = steer_notify.notified() => TurnStep::Steer,
                event = client.next_event() => TurnStep::Event(event),
            };
            let notification = match step {
                TurnStep::Steer => {
                    deliver_steers(client, &session_id, pending_steer).await;
                    continue;
                }
                TurnStep::Event(event) => match event? {
                    Some(notification) => notification,
                    None => {
                        return Err(client
                            .classify_error(protocol_error(
                                "DSH transport closed before turn completion",
                            ))
                            .await);
                    }
                },
            };
            match notification.method.as_str() {
                "session.event" => {
                    let event: deepseek_harness_sdk::SessionEventNotification =
                        serde_json::from_value(Value::Object(notification.payload))
                            .map_err(|_| protocol_error("session event shape is invalid"))?;
                    if event.session_id != session_id {
                        continue;
                    }
                    validate_event_shape(&event.event)?;
                    if !receipt_seen {
                        if is_inbox_receipt(&event.event, &receipt.message_id) {
                            receipt_seen = true;
                        }
                        continue;
                    }
                    if let Some(outcome) = map_event(&event.event, sink)? {
                        return Ok(outcome);
                    }
                }
                "session.status" => {
                    let status: deepseek_harness_sdk::SessionStatusNotification =
                        serde_json::from_value(Value::Object(notification.payload))
                            .map_err(|_| protocol_error("session status shape is invalid"))?;
                    if status.session_id == session_id && status.status == "idle" && receipt_seen {
                        return Ok(TurnOutcome {
                            stop: StopReason::EndTurn,
                            usage: None,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    .await;
    result.map_err(|error| {
        error
            .with_prompt_dispatched(true)
            .with_default_stage(FailureStage::Stream)
    })
}

/// A resident supervised DeepSeek Harness session.
#[non_exhaustive]
pub struct DshSession {
    client: AsyncMutex<Client>,
    tree: AsyncMutex<Option<ProcessTree>>,
    cwd: PathBuf,
    session_id: String,
    initialized: AtomicBool,
    handle: SessionHandle,
    capabilities: Capabilities,
    prompt_dispatched: AtomicBool,
    closed: AtomicBool,
    turning: AsyncMutex<()>,
    closed_tx: watch::Sender<bool>,
    closed_rx: watch::Receiver<bool>,
    reclaim: Arc<ReclaimCoordinator>,
    active_turn: AtomicBool,
    cancel_requested: AtomicBool,
    cancel_complete: AsyncMutex<Option<Result<(), Refused>>>,
    pending_steer: AsyncMutex<Vec<SteerRequest>>,
    steer_notify: Notify,
    cancel_done: Notify,
}

struct TurnDropGuard<'a> {
    session: &'a DshSession,
    armed: bool,
}

impl Drop for TurnDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let session = self.session;
        session.closed.store(true, Ordering::Release);
        session.closed_tx.send_replace(true);
        session.active_turn.store(false, Ordering::Release);
        session.cancel_requested.store(false, Ordering::Release);
        session.cancel_done.notify_waiters();
        if let Ok(mut pending) = session.pending_steer.try_lock() {
            for request in pending.drain(..) {
                let _ = request.reply.send(Err(Refused::new(
                    Refusal::HandleClosed,
                    "DSH turn was dropped before completion",
                )
                .with_stage(FailureStage::Cancel)));
            }
        }
    }
}

impl DshSession {
    /// Returns the final reclaim proof after cancellation, a failed turn, or close.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.reclaim.proof()
    }

    /// Claims the single reclaim slot with the owned tree and waits for its proof.
    async fn reclaim_tree_and_wait(
        &self,
        reason: ReclaimReason,
        abort: AbortObservation,
    ) -> Option<ReclaimProof> {
        let mut slot = self.tree.lock().await;
        if !self.reclaim.claimed()
            && let Some(tree) = slot.take()
        {
            // No await points between take and claim: cancelling a caller cannot
            // leak a claimed slot without a proof.
            self.reclaim
                .claim(async move { reclaim_tree(tree, reason, abort).await });
        }
        let started = self.reclaim.claimed();
        drop(slot);
        if !started {
            return None;
        }
        let proof = self.reclaim.wait().await;
        self.client.lock().await.stop_stderr().await;
        Some(proof)
    }

    async fn fail_pending_steers(&self) {
        let pending: Vec<SteerRequest> = self.pending_steer.lock().await.drain(..).collect();
        for request in pending {
            let _ = request.reply.send(Err(Refused::new(
                Refusal::InvalidInput,
                "DSH turn ended before steer was delivered",
            )
            .with_stage(FailureStage::PromptDispatch)));
        }
    }

    async fn run_turn_locked(
        &self,
        client: &mut Client,
        content_blocks: Vec<ContentBlock>,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let mut cancelled = self.closed_rx.clone();
        if *cancelled.borrow_and_update() {
            return Err(
                refused(Refusal::Cancelled, "DSH turn cancelled").with_stage(FailureStage::Cancel)
            );
        }
        tokio::select! {
            biased;
            _ = cancelled.changed() => Err(refused(Refusal::Cancelled, "DSH turn cancelled")
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))),
            result = async {
                if !self.initialized.load(Ordering::Acquire) {
                    client
                        .initialize(&self.cwd)
                        .await
                        .map_err(|error| {
                            error.with_default_stage(FailureStage::Initialize)
                        })?;
                    self.initialized.store(true, Ordering::Release);
                }
                run_turn(
                    client,
                    content_blocks,
                    sink,
                    &self.prompt_dispatched,
                    &self.pending_steer,
                    &self.steer_notify,
                )
                .await
            } => result,
        }
    }
}

#[async_trait]
impl Session for DshSession {
    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn resume_token(&self) -> Option<String> {
        Some(self.session_id.clone())
    }

    fn prompt_dispatched(&self) -> bool {
        self.prompt_dispatched.load(Ordering::Acquire)
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PreludeSeal));
        }
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::PreludeSeal))
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        let _turning = self.turning.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        self.prompt_dispatched.store(false, Ordering::Release);
        let content =
            match request {
                TurnRequest::Agentic { prompt } => vec![crate::ContentBlock::Text { text: prompt }],
                TurnRequest::Multimodal { content } => content,
                TurnRequest::StructuredShot(_) => {
                    return Err(Refused::from(Refusal::Unsupported)
                        .with_stage(FailureStage::PromptDispatch));
                }
                TurnRequest::PureReasoning(_) => {
                    return Err(Refused::from(Refusal::Unsupported)
                        .with_stage(FailureStage::PromptDispatch));
                }
            };
        let content_blocks = dsh_content_blocks(content)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
        self.fail_pending_steers().await;
        let mut client = self.client.lock().await;
        self.cancel_requested.store(false, Ordering::Release);
        self.prompt_dispatched.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active_turn.store(true, Ordering::Release);
        let mut drop_guard = TurnDropGuard {
            session: self,
            armed: true,
        };
        let result = self
            .run_turn_locked(&mut client, content_blocks, sink)
            .await;
        drop(client);
        self.fail_pending_steers().await;
        let cancelled_requested = self.cancel_requested.load(Ordering::Acquire);
        let closed_requested = self.closed.load(Ordering::Acquire);
        let channel_closed = *self.closed_rx.borrow();
        let prompt_dispatched = self.prompt_dispatched.load(Ordering::Acquire);
        let mut turn_result = result;
        let close_reason = match &turn_result {
            Ok(outcome) if outcome.stop == StopReason::Cancelled => Some(ReclaimReason::Cancelled),
            Err(error) => Some(reclaim_reason(error)),
            Ok(_) if cancelled_requested || closed_requested || channel_closed => {
                Some(ReclaimReason::Cancelled)
            }
            _ => None,
        };
        if let Some(reason) = close_reason {
            self.closed.store(true, Ordering::Release);
            self.closed_tx.send_replace(true);
            let abort = if matches!(reason, ReclaimReason::Cancelled | ReclaimReason::Timeout) {
                AbortObservation::Requested
            } else {
                AbortObservation::NotRequested
            };
            if let Some(proof) = self.reclaim_tree_and_wait(reason, abort).await {
                let reclaim = ensure_reclaimed(&proof);
                if let Err(error) = reclaim {
                    turn_result = Err(error.with_prompt_dispatched(prompt_dispatched));
                }
            }
            if let Err(error) = &turn_result
                && error.code == Refusal::Cancelled
            {
                turn_result = Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            let cancel_result = match &turn_result {
                Ok(outcome) if outcome.stop == StopReason::Cancelled => Ok(()),
                Ok(_) => Err(Refused::from(if closed_requested {
                    Refusal::HandleClosed
                } else {
                    Refusal::InvalidInput
                })
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(prompt_dispatched)),
                Err(error) => Err(refused(error.code, error.message.clone())
                    .with_prompt_dispatched(error.prompt_dispatched)
                    .with_observed_codes(error)
                    .with_stage(FailureStage::Cancel)),
            };
            *self.cancel_complete.lock().await = Some(cancel_result);
        } else {
            *self.cancel_complete.lock().await = Some(Ok(()));
        }
        self.active_turn.store(false, Ordering::Release);
        self.cancel_requested.store(false, Ordering::Release);
        self.cancel_done.notify_waiters();
        drop_guard.armed = false;
        turn_result
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        if !self.active_turn.load(Ordering::Acquire) {
            return Err(
                Refused::new(Refusal::InvalidInput, "no active turn to steer")
                    .with_stage(FailureStage::PromptDispatch),
            );
        }
        let (sender, receiver) = oneshot::channel();
        self.pending_steer.lock().await.push(SteerRequest {
            prompt,
            reply: sender,
        });
        self.steer_notify.notify_one();
        let result = match tokio::time::timeout(CANCEL_WAIT_BUDGET, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Refused::new(
                Refusal::InvalidInput,
                "DSH turn ended before steer was delivered",
            )),
            Err(_) => Err(Refusal::Timeout.into()),
        };
        result.map_err(prompt_dispatch_stage)
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Cancel));
        }
        if !self.active_turn.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        // DSH exposes no cancel RPC; cancellation reclaims the process tree and
        // the settled turn result carries the exact prompt_dispatched state.
        self.closed_tx.send_replace(true);
        let deadline = tokio::time::Instant::now() + CANCEL_WAIT_BUDGET;
        loop {
            let notified = self.cancel_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let stored = self
                .cancel_complete
                .lock()
                .await
                .as_ref()
                .map(|result| match result {
                    Ok(()) => Ok(()),
                    Err(error) => Err(refused(error.code, error.message.clone())
                        .with_prompt_dispatched(error.prompt_dispatched)
                        .with_observed_codes(error)
                        .with_stage(FailureStage::Cancel)),
                });
            if let Some(result) = stored {
                return result;
            }
            let dispatched = self.prompt_dispatched.load(Ordering::Acquire);
            if !self.active_turn.load(Ordering::Acquire) {
                return Err(if self.closed.load(Ordering::Acquire) {
                    Refused::from(Refusal::HandleClosed)
                } else {
                    Refused::from(Refusal::Timeout)
                }
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(dispatched));
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refused::from(Refusal::Timeout)
                    .with_stage(FailureStage::Cancel)
                    .with_prompt_dispatched(dispatched));
            }
            let _ = tokio::time::timeout(remaining, notified).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.reclaim.proof() {
            return ensure_reclaimed(&proof).map(|()| proof);
        }
        let active = self.active_turn.load(Ordering::Acquire)
            || self.cancel_requested.load(Ordering::Acquire);
        self.closed.store(true, Ordering::Release);
        self.closed_tx.send_replace(true);
        let _turning = tokio::time::timeout(CLOSE_LOCK_BUDGET, self.turning.lock())
            .await
            .ok();
        if let Some(proof) = self.reclaim.proof() {
            return ensure_reclaimed(&proof).map(|()| proof);
        }
        let (reason, abort) = if active {
            (ReclaimReason::Cancelled, AbortObservation::Requested)
        } else {
            (ReclaimReason::Shutdown, AbortObservation::NotRequested)
        };
        let proof = self
            .reclaim_tree_and_wait(reason, abort)
            .await
            .ok_or_else(|| {
                Refused::from(Refusal::ReclaimUnverified).with_stage(FailureStage::Reclaim)
            })?;
        let reclaim = ensure_reclaimed(&proof);
        if self.cancel_requested.load(Ordering::Acquire) {
            let mut slot = self.cancel_complete.lock().await;
            if slot.is_none() {
                *slot = Some(match &reclaim {
                    Ok(()) => Err(Refused::from(Refusal::HandleClosed)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))),
                    Err(error) => Err(refused(error.code, error.message.clone())
                        .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))
                        .with_observed_codes(error)
                        .with_stage(FailureStage::Reclaim)),
                });
                self.cancel_done.notify_waiters();
            }
        }
        reclaim?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::supervise::{Cleanup, LeaderExit, TreeExit};

    #[cfg(unix)]
    fn verified_script_with_catalog(
        dir: &Path,
        name: &str,
        body: &str,
        catalog: Option<crate::CatalogBinding>,
    ) -> VerifiedRuntime {
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod script");
        }
        VerifiedRuntime::verify(
            "dsh".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::NativeSdk {
                    sdk: Sdk::Dsh,
                    args: Vec::new(),
                },
            }],
            catalog,
            &path,
        )
        .expect("verified script")
    }

    #[cfg(unix)]
    fn verified_script(dir: &Path, name: &str, body: &str) -> VerifiedRuntime {
        verified_script_with_catalog(dir, name, body, None)
    }

    #[cfg(unix)]
    fn verified_catalog_script(dir: &Path, name: &str, body: &str) -> VerifiedRuntime {
        verified_script_with_catalog(
            dir,
            name,
            body,
            Some(crate::CatalogBinding::new(
                "agentic".to_owned(),
                CatalogSource::DshDumpConfig,
            )),
        )
    }

    #[test]
    fn host_auth_failure_classification_is_explicit_and_sanitized() {
        assert!(is_auth_failure(
            "401 Unauthorized: API_KEY=secret /private/path"
        ));
        assert!(is_auth_failure("not logged in"));
        assert!(is_auth_failure("missing API key"));
        assert!(is_auth_failure("authentication required"));
        for generic in [
            "unknown field api_key",
            "credential helper failed to start",
            "request 401 not found",
            "upstream error 1401",
        ] {
            assert!(!is_auth_failure(generic), "{generic}");
            let error = sdk_error(DshError::JsonRpc {
                code: None,
                message: generic.to_owned(),
                data: None,
            });
            assert_eq!(error.code, Refusal::ProtocolError, "{generic}");
        }
        let error = host_auth_unavailable(DriverId::Dsh);
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(
            error.message,
            "DSH host authentication is unavailable; log in with DSH or configure credentials in DSH's own host configuration or the caller environment"
        );
        for forbidden in ["secret", "/private/path", "API_KEY", "Unauthorized"] {
            assert!(!error.message.contains(forbidden));
        }
    }

    #[test]
    fn supports_model_selection_is_true() {
        assert!(DshDriver::new().supports_model_selection());
        assert!(DshDriver::default().supports_model_selection());
    }

    #[test]
    fn initialize_budget_is_aligned_with_request_budget_and_configurable() {
        assert_eq!(INITIALIZE_BUDGET, REQUEST_BUDGET);
        let defaults = client_timeouts(Timeouts::default());
        assert_eq!(defaults.initialize_timeout, Some(INITIALIZE_BUDGET));
        assert_eq!(defaults.request_timeout, Some(REQUEST_BUDGET));

        let driver = DshDriver::with_timeouts(
            DshTimeouts::new(Duration::from_secs(3)).with_initialize(Duration::from_millis(750)),
        );
        let timeouts = client_timeouts(driver.timeouts);
        assert_eq!(
            timeouts.initialize_timeout,
            Some(Duration::from_millis(750))
        );
        assert_eq!(timeouts.request_timeout, Some(Duration::from_secs(3)));
    }

    #[test]
    fn parse_dsh_default_model_handles_quotes_comments_indentation_and_boundaries() {
        let basic = "\
- id: agent-default-model
  name: '@deepseek-ai/dsh-agent-default-model'
  config:
    provider: deepseek
    model: deepseek-flash
";
        assert_eq!(
            parse_dsh_default_model(basic),
            Some(("deepseek".to_owned(), "deepseek-flash".to_owned()))
        );

        let quoted_nested = "\
plugins:
  - id: other
    config:
      provider: wrong-provider
      model: wrong-model
  - id: 'agent-default-model' # matched item
    name: \"@deepseek-ai/dsh-agent-default-model\"
    config: # block config
      # comment inside config
      nested:
        provider: shadowed-provider
        model: shadowed-model
      provider: 'stepfun-cn' # provider comment
      model: \"step-3.5-flash\" # model comment
  - id: trailing
    config:
      provider: trailing-provider
      model: trailing-model
";
        assert_eq!(
            parse_dsh_default_model(quoted_nested),
            Some(("stepfun-cn".to_owned(), "step-3.5-flash".to_owned()))
        );

        let escaped = "\
- id: agent-default-model
    config:
        provider: 'it''s-a-provider'
        model: \"model-\\\"quoted\\\"\"
";
        assert_eq!(
            parse_dsh_default_model(escaped),
            Some(("it's-a-provider".to_owned(), "model-\"quoted\"".to_owned()))
        );

        let stopped_by_next_item = "\
- id: agent-default-model
  config:
    provider: deepseek
- id: next-item
  config:
    model: should-not-leak
";
        assert_eq!(parse_dsh_default_model(stopped_by_next_item), None);

        let stopped_by_dedent = "\
plugins:
  - id: agent-default-model
    config:
      provider: deepseek
other:
  model: should-not-leak
";
        assert_eq!(parse_dsh_default_model(stopped_by_dedent), None);

        let empty_values = "\
- id: agent-default-model
  config:
    provider: ''
    model: \"\"
";
        assert_eq!(parse_dsh_default_model(empty_values), None);
        assert_eq!(parse_dsh_default_model("id: unrelated\n"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_model_uses_caller_pair_without_dump_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "dsh-never-run", "#!/bin/sh\nexit 42\n");
        let selection = ModelSelection {
            provider: Some("custom-provider".to_owned()),
            model_id: "custom-model".to_owned(),
            reasoning_effort: None,
            service_tier: None,
        };
        let resolved = resolve_model(&verified, Some(&selection))
            .await
            .expect("explicit pair skips dump-config");
        assert_eq!(
            resolved,
            ("custom-provider".to_owned(), "custom-model".to_owned())
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_model_falls_back_to_dump_config_and_merges_partial_selection() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(
            dir.path(),
            "dsh-dump",
            r#"#!/bin/sh
cat <<'EOF'
- id: agent-default-model
  name: '@deepseek-ai/dsh-agent-default-model'
  config:
    provider: dumped-provider
    model: dumped-model
EOF
"#,
        );

        let default_resolved = resolve_model(&verified, None)
            .await
            .expect("dump-config fallback");
        assert_eq!(
            default_resolved,
            ("dumped-provider".to_owned(), "dumped-model".to_owned())
        );

        let model_only = ModelSelection {
            provider: None,
            model_id: "override-model".to_owned(),
            reasoning_effort: None,
            service_tier: None,
        };
        let merged = resolve_model(&verified, Some(&model_only))
            .await
            .expect("merge caller model with dumped provider");
        assert_eq!(
            merged,
            ("dumped-provider".to_owned(), "override-model".to_owned())
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_model_returns_sanitized_probe_failed_on_dump_config_errors() {
        let dir = tempfile::tempdir().expect("temp dir");
        for (name, body) in [
            (
                "dsh-fail",
                "#!/bin/sh\necho 'sentinel-secret /private/path' >&2\nexit 1\n",
            ),
            (
                "dsh-missing",
                "#!/bin/sh\necho '- id: other'\necho '  config: {}'\n",
            ),
            ("dsh-bad-utf8", "#!/bin/sh\nprintf '\\377\\376'\n"),
        ] {
            let verified = verified_script(dir.path(), name, body);
            let error = resolve_model(&verified, None)
                .await
                .expect_err("dump-config error must refuse");
            assert_eq!(error.code, Refusal::ProbeFailed, "{name}");
            assert!(!error.message.contains("sentinel-secret"), "{name}");
            assert!(!error.message.contains("/private/path"), "{name}");
            assert!(!error.message.contains("deepseek-v4"), "{name}");
        }

        let hanging = verified_script(dir.path(), "dsh-hang", "#!/bin/sh\nexec /bin/sleep 30\n");
        let error = dump_dsh_default_model_with_budget(&hanging, Duration::from_millis(100))
            .await
            .expect_err("hanging dump-config must time out and reclaim");
        assert_eq!(error.code, Refusal::ProbeFailed);
        assert!(error.message.contains("timed out"));
    }

    #[cfg(unix)]
    const UUID_V4_SCRIPT: &str = r#"#!/usr/bin/env python3
import json, os, sys
if "--dump-config" in sys.argv:
    print("- id: agent-default-model")
    print("  name: '@deepseek-ai/dsh-agent-default-model'")
    print("  config:")
    print("    provider: fixture-provider")
    print("    model: fixture-model")
    sys.exit(0)
log = os.path.join(os.path.dirname(os.path.abspath(__file__)), "session-ids.log")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        request = json.loads(line)
    except ValueError:
        continue
    method = request.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": {"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "fixture"}}}), flush=True)
    elif method == "session/prompt":
        session_id = request.get("params", {}).get("sessionId", "")
        with open(log, "a") as handle:
            handle.write(session_id + "\n")
        print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": {"messageId": "msg-1"}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "session.event", "params": {"sessionId": session_id, "event": {"type": "agent/inbox/spliced", "data": {"inserted": [{"id": "msg-1"}]}}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "session.status", "params": {"sessionId": session_id, "status": "idle"}}), flush=True)
"#;

    #[cfg(unix)]
    fn assert_uuid_v4(value: &str) {
        assert_eq!(value.len(), 36, "{value}");
        let bytes = value.as_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            if matches!(index, 8 | 13 | 18 | 23) {
                assert_eq!(*byte, b'-', "{value}");
            } else {
                assert!(
                    matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
                    "canonical lowercase hex: {value}"
                );
            }
        }
        assert_eq!(bytes[14], b'4', "version nibble: {value}");
        assert!(
            matches!(bytes[19], b'8' | b'9' | b'a' | b'b'),
            "variant nibble: {value}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn open_preserves_validation_error_order_and_codes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "dsh-open", "#!/bin/sh\nexit 0\n");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = DshDriver::new();

        let error = driver
            .open(
                &RuntimeHandle::mint(),
                &registry,
                SessionOptions::new(dir.path()),
            )
            .await
            .err()
            .expect("unknown runtime must refuse before cwd validation");
        assert_eq!(error.code, Refusal::UnknownRuntime);

        let error = driver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.path().join("missing")),
            )
            .await
            .err()
            .expect("missing cwd must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.message, "DSH working directory is missing");

        let file = dir.path().join("plain-file");
        std::fs::write(&file, "not a directory").expect("file");
        let error = driver
            .open(&runtime, &registry, SessionOptions::new(file))
            .await
            .err()
            .expect("file cwd must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.message, "DSH working directory is not a directory");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_reports_unobserved_host_auth() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "dsh-probe", UUID_V4_SCRIPT);
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let report = DshDriver::new()
            .probe(&runtime, &registry, SessionProfile::Agentic)
            .await
            .expect("probe");
        assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn consecutive_session_opens_mint_distinct_uuid_v4_ids() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "dsh-session", UUID_V4_SCRIPT);
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = DshDriver::new();
        let model =
            ModelSelection::new("fixture-model").with_provider(Some("fixture-provider".to_owned()));
        for index in 0..2 {
            let cwd = dir.path().join(format!("run-{index}"));
            std::fs::create_dir_all(&cwd).expect("cwd");
            let session = driver
                .open_session(
                    &runtime,
                    &registry,
                    SessionOptions::new(cwd).with_model(Some(model.clone())),
                )
                .await
                .expect("open session");
            let mut frames = Vec::new();
            let outcome = session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hello".to_owned(),
                    },
                    &mut frames,
                )
                .await
                .expect("turn");
            assert_eq!(outcome.stop, StopReason::EndTurn);
            session.close().await.expect("close session");
        }
        let log =
            std::fs::read_to_string(dir.path().join("session-ids.log")).expect("session id log");
        let ids: Vec<&str> = log.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert_ne!(ids[0], ids[1]);
        for id in ids {
            assert_uuid_v4(id);
        }
    }

    #[tokio::test]
    async fn list_models_refuses_unknown_runtime_and_supports_only_dump_config() {
        let driver = DshDriver::new();
        assert!(driver.supports_catalog(CatalogSource::DshDumpConfig));
        for source in [
            CatalogSource::CodexModelList,
            CatalogSource::OmpRpcAvailableModels,
            CatalogSource::KimiProviderList,
            CatalogSource::OpencodeModels,
            CatalogSource::PiRpcAvailableModels,
            CatalogSource::CliRecipe,
        ] {
            assert!(!driver.supports_catalog(source), "{source:?}");
        }
        let error = driver
            .list_models(&RuntimeHandle::mint(), &RuntimeRegistry::new())
            .await
            .expect_err("unregistered runtime refuses");
        assert_eq!(error.code, Refusal::UnknownRuntime);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_models_lists_default_destination_without_credentials() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_catalog_script(
            dir.path(),
            "dsh-catalog",
            r#"#!/bin/sh
cat <<'EOF'
- id: llm-deepseek
  name: '@deepseek-ai/dsh-llm-deepseek-api-key'
  config:
    apiKey: sk-proj-sentinel-dsh-credential
    baseURL: https://user:pass@private.example/v1
- id: agent-default-model
  config:
    provider: fixture-provider
    model: fixture-model
EOF
"#,
        );
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let catalog = DshDriver::new()
            .list_models(&runtime, &registry)
            .await
            .expect("dsh default catalog");
        assert_eq!(catalog.source, CatalogSource::DshDumpConfig);
        assert!(catalog.customizable);
        assert_eq!(catalog.readonly_reason, None);
        assert_eq!(
            catalog.default_provider.as_deref(),
            Some("fixture-provider")
        );
        assert_eq!(catalog.default_model.as_deref(), Some("fixture-model"));
        assert_eq!(
            catalog.providers,
            vec![
                ProviderInfo::new(
                    "fixture-provider".to_owned(),
                    vec![
                        ModelInfo::new("fixture-model".to_owned(), None, None)
                            .with_is_default(true)
                    ],
                )
                .with_is_default(true)
                .with_can_edit(true)
            ]
        );
        let text = serde_json::to_string(&catalog).expect("catalog json");
        for marker in [
            "sentinel-dsh-credential",
            "sk-proj-",
            "apiKey",
            "private.example",
            "user:pass",
        ] {
            assert!(!text.contains(marker), "catalog leaked {marker}: {text}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn default_catalog_discards_unsafe_provider_and_model_ids() {
        let dir = tempfile::tempdir().expect("temp dir");
        for (name, provider, model) in [
            (
                "dsh-unsafe-provider",
                "sk-proj-sentinel-dsh-credential",
                "fixture-model",
            ),
            ("dsh-unsafe-model", "fixture-provider", "../escape"),
        ] {
            let script = format!(
                "#!/bin/sh\ncat <<'EOF'\n- id: agent-default-model\n  config:\n    provider: {provider}\n    model: {model}\nEOF\n"
            );
            let verified = verified_catalog_script(dir.path(), name, &script);
            let registry = RuntimeRegistry::new();
            let runtime = registry.issue(verified);
            let catalog = DshDriver::new()
                .list_models(&runtime, &registry)
                .await
                .expect("dsh unsafe catalog");
            assert_eq!(catalog.source, CatalogSource::DshDumpConfig, "{name}");
            assert!(catalog.providers.is_empty(), "{name}");
            assert_eq!(catalog.default_provider, None, "{name}");
            assert_eq!(catalog.default_model, None, "{name}");
            assert_eq!(catalog.dropped_count, 2, "{name}");
            let text = serde_json::to_string(&catalog).expect("catalog json");
            assert!(!text.contains("sentinel-dsh-credential"), "{name}");
            assert!(!text.contains("../escape"), "{name}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn default_catalog_refuses_timeout_and_failure_without_leaking() {
        let dir = tempfile::tempdir().expect("temp dir");
        let failing = verified_script(
            dir.path(),
            "dsh-catalog-fail",
            "#!/bin/sh\necho 'sentinel-secret /private/path' >&2\nexit 1\n",
        );
        let error = dump_dsh_catalog_with_budget(&failing, Duration::from_secs(1))
            .await
            .expect_err("failed dump-config refuses");
        assert_eq!(error.code, Refusal::ProbeFailed);
        assert!(!error.message.contains("sentinel-secret"));
        assert!(!error.message.contains("/private/path"));

        let missing = verified_script(dir.path(), "dsh-catalog-missing", "#!/bin/sh\necho '[]'\n");
        let error = dump_dsh_catalog_with_budget(&missing, Duration::from_secs(1))
            .await
            .expect_err("missing default model refuses");
        assert_eq!(error.code, Refusal::ProbeFailed);

        let hanging = verified_script(
            dir.path(),
            "dsh-catalog-hang",
            "#!/bin/sh\nexec /bin/sleep 30\n",
        );
        let error = dump_dsh_catalog_with_budget(&hanging, Duration::from_millis(100))
            .await
            .expect_err("hanging catalog dump times out");
        assert_eq!(error.code, Refusal::ProbeFailed);
        assert!(error.message.contains("timed out"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dump_config_observes_leader_exit_before_stdout_eof() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(
            dir.path(),
            "dsh-holder",
            "#!/bin/sh\n/bin/sleep 30 &\ncat <<'EOF'\n- id: agent-default-model\n  config:\n    provider: fixture-provider\n    model: fixture-model\nEOF\nexit 0\n",
        );
        let (provider, model) =
            dump_dsh_default_model_with_budget(&verified, Duration::from_secs(5))
                .await
                .expect("leader exit returns dump-config output without stdout EOF");
        assert_eq!(provider, "fixture-provider");
        assert_eq!(model, "fixture-model");
    }

    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn close_retains_failed_proof_for_retry() {
        let mut client_child = tokio::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("client pipes");
        let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
            client_child.stderr.take().expect("client stderr"),
            Arc::new(std::sync::Mutex::new(StderrTail::default())),
        )));
        let client = Client::new(
            client_child.stdout.take().expect("client stdout"),
            client_child.stdin.take().expect("client stdin"),
            stderr_task,
            Arc::new(std::sync::Mutex::new(StderrTail::default())),
            client_timeouts(Timeouts::default()),
            mint_session_id().expect("session id"),
            "loopback",
            "loopback-model",
            None,
        );
        let failed = ReclaimProof {
            tree_exit: TreeExit::Unverified,
            cleanup: Cleanup::Failed {
                detail: "fixture reclaim failure".to_owned(),
            },
            ..ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::NotObserved,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Done {
                    escalated_to_kill: false,
                },
            }
        };
        let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
        let session = DshSession {
            client: AsyncMutex::new(client),
            tree: AsyncMutex::new(None),
            cwd: PathBuf::new(),
            session_id: "test-session".to_owned(),
            initialized: AtomicBool::new(false),
            handle: SessionHandle::mint(),
            capabilities: Capabilities::default(),
            prompt_dispatched: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            reclaim: {
                let reclaim = ReclaimCoordinator::new();
                let proof = failed.clone();
                reclaim.claim(async move { proof });
                reclaim.wait().await;
                reclaim
            },
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            pending_steer: AsyncMutex::new(Vec::new()),
            steer_notify: Notify::new(),
            cancel_done: Notify::new(),
        };

        for _ in 0..2 {
            let error = session
                .close()
                .await
                .expect_err("failed cached proof must refuse");
            assert_eq!(error.code, Refusal::ReclaimUnverified);
            assert_eq!(session.reclaim_proof().await, Some(failed.clone()));
        }
        let _ = client_child;
    }

    #[cfg(unix)]
    const CANCELLED_TURN_SCRIPT: &str = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        request = json.loads(line)
    except ValueError:
        continue
    method = request.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": {"serverInfo": {"name": "deepseek-harness-sdk-runtime", "version": "fixture"}}}), flush=True)
    elif method == "session/prompt":
        session_id = request.get("params", {}).get("sessionId", "")
        print(json.dumps({"jsonrpc": "2.0", "id": request.get("id"), "result": {"messageId": "msg-1"}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "session.event", "params": {"sessionId": session_id, "event": {"type": "agent/inbox/spliced", "data": {"inserted": [{"id": "msg-1"}]}}}}), flush=True)
        print(json.dumps({"jsonrpc": "2.0", "method": "session.event", "params": {"sessionId": session_id, "event": {"type": "turn/end", "data": {"reason": {"kind": "cancelled"}}}}}), flush=True)
"#;

    #[cfg(unix)]
    async fn reaped_tree(dir: &Path) -> ProcessTree {
        use rustix::process::{Pid, WaitOptions, waitpid};

        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sh"),
                args: &["-c".into(), "exit 0".into()],
                cwd: dir,
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .expect("spawn reclaim fixture");
        let (tree, _stdio) = spawned.into_parts();
        let pid = Pid::from_raw(tree.id().pid as i32).expect("fixture pid");
        let _ = waitpid(Some(pid), WaitOptions::empty()).expect("reap fixture leader");
        tree
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn active_close_records_cancelled_reason_and_requested_abort() {
        let mut child = tokio::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("client pipes");
        let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
            child.stderr.take().expect("client stderr"),
            Arc::new(std::sync::Mutex::new(StderrTail::default())),
        )));
        let client = Client::new(
            child.stdout.take().expect("client stdout"),
            child.stdin.take().expect("client stdin"),
            stderr_task,
            Arc::new(std::sync::Mutex::new(StderrTail::default())),
            client_timeouts(Timeouts::default()),
            mint_session_id().expect("session id"),
            "loopback",
            "loopback-model",
            None,
        );
        let sleep_args = [OsString::from("30")];
        let spawned = Supervisor::new()
            .spawn(SpawnSpec {
                program: Path::new("/bin/sleep"),
                args: &sleep_args,
                cwd: Path::new("/"),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Piped,
            })
            .await
            .expect("spawn session tree");
        let (tree, stdio) = spawned.into_parts();
        drop(stdio);
        let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
        let session = DshSession {
            client: AsyncMutex::new(client),
            tree: AsyncMutex::new(Some(tree)),
            cwd: PathBuf::new(),
            session_id: "test-session".to_owned(),
            initialized: AtomicBool::new(true),
            handle: SessionHandle::mint(),
            capabilities: Capabilities::default(),
            prompt_dispatched: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            reclaim: ReclaimCoordinator::new(),
            active_turn: AtomicBool::new(true),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            pending_steer: AsyncMutex::new(Vec::new()),
            steer_notify: Notify::new(),
            cancel_done: Notify::new(),
        };
        let proof = session.close().await.expect("active close reclaims");
        assert!(proof.pgid.is_some());
        assert_eq!(proof.reason, ReclaimReason::Cancelled);
        assert_eq!(proof.abort, AbortObservation::Requested);
        ensure_reclaimed(&proof).expect("clean reclaim");
        drop(child);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn turn_marks_prompt_dispatched_when_reclaim_fails_after_successful_turn() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "dsh-cancelled-turn", CANCELLED_TURN_SCRIPT);
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = DshDriver::new();
        let model =
            ModelSelection::new("fixture-model").with_provider(Some("fixture-provider".to_owned()));
        let session = driver
            .open_session(
                &runtime,
                &registry,
                SessionOptions::new(dir.path()).with_model(Some(model)),
            )
            .await
            .expect("open session");
        let original = session.tree.lock().await.take().expect("session tree");
        *session.tree.lock().await = Some(reaped_tree(dir.path()).await);
        let mut frames = Vec::new();
        let result = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut frames,
            )
            .await;
        let proof = reclaim_tree(
            original,
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        )
        .await;
        ensure_reclaimed(&proof).expect("reclaim original session tree");
        let error = result.expect_err("failed reclaim after successful turn must refuse");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        assert!(error.prompt_dispatched);
    }

    #[cfg(unix)]
    async fn notification_test_client(
        capacity: usize,
    ) -> (
        Client,
        tokio::sync::mpsc::Sender<Incoming>,
        tokio::process::Child,
    ) {
        let mut child = tokio::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("cat fixture");
        let stdin = child.stdin.take().expect("cat stdin");
        let _stdout = child.stdout.take();
        let (tx, rx) = tokio::sync::mpsc::channel(capacity);
        let client = Client {
            writer: JsonRpcLineTransport::new(tokio::io::empty(), stdin),
            incoming: rx,
            _reader: AbortOnDrop::new(tokio::spawn(async {})),
            stderr_task: None,
            stderr_tail: Arc::new(std::sync::Mutex::new(StderrTail::default())),
            timeouts: client_timeouts(Timeouts::default()),
            next_id: 0,
            notifications: std::collections::VecDeque::new(),
            retained_notification_bytes: 0,
            session_id: "test-session".to_owned(),
            provider: "test".to_owned(),
            model: "test".to_owned(),
            reasoning_effort: None,
        };
        (client, tx, child)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn await_response_bounds_retained_notifications_by_count_and_bytes() {
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "session.status",
            "params": {"sessionId": "s", "status": "busy"}
        });
        let make_incoming = |value: Value| {
            let bytes = serde_json::to_vec(&value).expect("serialize test frame");
            let byte_len = bytes.len();
            Incoming::Frame {
                frame: parse_incoming_frame(&bytes).expect("parse test frame"),
                byte_len,
            }
        };
        let (mut client, tx, _child) =
            notification_test_client(MAX_RETAINED_NOTIFICATIONS + 4).await;
        for _ in 0..=MAX_RETAINED_NOTIFICATIONS {
            tx.send(make_incoming(notification.clone()))
                .await
                .expect("send notification");
        }
        tx.send(make_incoming(
            json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
        ))
        .await
        .expect("send response");
        let error = client
            .await_response(JsonRpcId::Number(1), true)
            .await
            .expect_err("notification count cap must fail closed");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(error.message.contains("notification"));
        assert_eq!(client.notifications.len(), MAX_RETAINED_NOTIFICATIONS);
        assert!(client.retained_notification_bytes <= MAX_RETAINED_NOTIFICATION_BYTES);

        let (mut client, tx, _child) = notification_test_client(2).await;
        let oversized = "x".repeat(MAX_RETAINED_NOTIFICATION_BYTES + 1);
        tx.send(make_incoming(json!({
            "jsonrpc": "2.0",
            "method": "session.event",
            "params": {"sessionId": "s", "blob": oversized}
        })))
        .await
        .expect("send oversized notification");
        tx.send(make_incoming(
            json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
        ))
        .await
        .expect("send response");
        let error = client
            .await_response(JsonRpcId::Number(1), true)
            .await
            .expect_err("notification byte cap must fail closed");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(error.message.contains("notification"));
        assert!(client.notifications.is_empty());
        assert_eq!(client.retained_notification_bytes, 0);
    }

    #[test]
    fn actionable_sdk_errors_classify_and_redact_detail() {
        for (message, expected) in [
            (
                "429 Too Many Requests: rate limit exceeded for API_KEY=sk-live-secret path=/Users/private/.config",
                Refusal::RateLimited,
            ),
            (
                concat!(
                    "insufficient_quota for account=alice",
                    "@",
                    "example.invalid"
                ),
                Refusal::QuotaExceeded,
            ),
            (
                "model_not_found for requested model",
                Refusal::ModelNotFound,
            ),
            (
                "maximum context length exceeded for prompt",
                Refusal::ContextOverflow,
            ),
        ] {
            let refusal = sdk_error(DshError::JsonRpc {
                code: Some(-32000),
                message: message.to_owned(),
                data: None,
            });
            assert_eq!(refusal.code, expected, "{message}");
            assert!(!refusal.prompt_dispatched);
            assert!(
                refusal.source.is_none()
                    || refusal.diagnostic().is_some()
                    || refusal.protocol_code().is_some()
            );
            for forbidden in [
                "sk-live-secret",
                "/Users/private",
                "API_KEY",
                concat!("alice", "@", "example.invalid"),
            ] {
                assert!(
                    !refusal.message.contains(forbidden),
                    "leaked {forbidden}: {}",
                    refusal.message
                );
            }
        }
        let generic = sdk_error(DshError::JsonRpc {
            code: None,
            message: "opaque peer text".to_owned(),
            data: None,
        });
        assert_eq!(generic.code, Refusal::ProtocolError);
        assert_eq!(generic.message, "DSH protocol failed");
    }

    #[test]
    fn response_value_classifies_upstream_rpc_errors() {
        use deepseek_harness_sdk::{JsonRpcErrorBody, JsonRpcResponseOutcome};
        for (message, expected) in [
            (
                "429 Too Many Requests: rate limit exceeded for API_KEY=sk-live-secret path=/Users/private",
                Refusal::RateLimited,
            ),
            (
                "insufficient_quota for account=alice",
                Refusal::QuotaExceeded,
            ),
            (
                "model_not_found for requested model",
                Refusal::ModelNotFound,
            ),
            ("maximum context length exceeded", Refusal::ContextOverflow),
        ] {
            let response = JsonRpcResponse {
                id: JsonRpcId::String("1".to_owned()),
                outcome: JsonRpcResponseOutcome::Error {
                    error: JsonRpcErrorBody {
                        code: Some(-32000),
                        message: message.to_owned(),
                        data: None,
                    },
                },
            };
            let refusal = response_value(response).expect_err("RPC error response");
            assert_eq!(refusal.code, expected, "{message}");
            for forbidden in ["sk-live-secret", "/Users/private", "API_KEY", "alice"] {
                assert!(
                    !refusal.message.contains(forbidden),
                    "leaked {forbidden}: {}",
                    refusal.message
                );
            }
        }
    }

    #[test]
    fn map_event_populates_tool_result_status_and_error() {
        struct Sink(Vec<TurnFrame>);
        impl FrameSink for Sink {
            fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
                self.0.push(frame);
                Ok(())
            }
        }
        for (is_error, expected_status, expected_error) in [
            (Some(true), ToolCallStatus::Failed, Some(true)),
            (Some(false), ToolCallStatus::Completed, Some(false)),
            (None, ToolCallStatus::Completed, None),
        ] {
            let mut result = json!({
                "type": "tool-result",
                "toolCallId": "tool-1",
                "content": [{"type": "text", "text": "done"}]
            });
            if let Some(is_error) = is_error {
                result["isError"] = json!(is_error);
            }
            let event = json!({
                "type": "assistant/message",
                "data": {"message": {"content": [result]}}
            });
            let mut sink = Sink(Vec::new());
            map_event(&event, &mut sink).expect("map tool result");
            assert_eq!(
                sink.0,
                vec![TurnFrame::ToolCallUpdate {
                    id: "tool-1".to_owned(),
                    output: "done".to_owned(),
                    status: Some(expected_status),
                    is_error: expected_error,
                    exit_code: None,
                    diff: None,
                }]
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_turn_future_closes_session_and_reclaims() {
        let mut child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("client pipes");
        let stderr_state = Arc::new(std::sync::Mutex::new(StderrTail::default()));
        let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
            child.stderr.take().expect("client stderr"),
            Arc::clone(&stderr_state),
        )));
        let client = Client::new(
            child.stdout.take().expect("client stdout"),
            child.stdin.take().expect("client stdin"),
            stderr_task,
            Arc::clone(&stderr_state),
            client_timeouts(Timeouts::default()),
            mint_session_id().expect("session id"),
            "loopback",
            "loopback-model",
            None,
        );
        let sleep_args = [OsString::from("30")];
        let spawned = Supervisor::new()
            .spawn(SpawnSpec {
                program: Path::new("/bin/sleep"),
                args: &sleep_args,
                cwd: Path::new("/"),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Piped,
            })
            .await
            .expect("spawn session tree");
        let (tree, stdio) = spawned.into_parts();
        drop(stdio);
        let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
        let session = DshSession {
            client: AsyncMutex::new(client),
            tree: AsyncMutex::new(Some(tree)),
            cwd: PathBuf::new(),
            session_id: "test-session".to_owned(),
            initialized: AtomicBool::new(true),
            handle: SessionHandle::mint(),
            capabilities: Capabilities::default(),
            prompt_dispatched: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            reclaim: ReclaimCoordinator::new(),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            pending_steer: AsyncMutex::new(Vec::new()),
            steer_notify: Notify::new(),
            cancel_done: Notify::new(),
        };
        let mut sink = Vec::new();
        {
            let turn = session.turn(
                TurnRequest::Agentic {
                    prompt: "drop".to_owned(),
                },
                &mut sink,
            );
            tokio::pin!(turn);
            tokio::select! {
                _ = &mut turn => panic!("turn must stay pending until dropped"),
                () = async {
                    while !session.prompt_dispatched.load(Ordering::Acquire) {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                } => {}
            }
        }
        assert!(session.prompt_dispatched.load(Ordering::Acquire));
        assert!(session.closed.load(Ordering::Acquire));
        assert!(!session.active_turn.load(Ordering::Acquire));
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        let error = session
            .cancel()
            .await
            .expect_err("dropped turn must close the handle");
        assert_eq!(error.code, Refusal::HandleClosed);
        let mut next = Vec::new();
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "again".to_owned(),
                },
                &mut next,
            )
            .await
            .expect_err("closed handle must refuse another turn");
        assert_eq!(error.code, Refusal::HandleClosed);
        let proof = session.close().await.expect("close reclaims the tree");
        ensure_reclaimed(&proof).expect("clean reclaim");
        drop(child);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn run_turn_and_steer_errors_carry_prompt_dispatch_stage() {
        let make_incoming = |value: Value| {
            let bytes = serde_json::to_vec(&value).expect("serialize test frame");
            let byte_len = bytes.len();
            Incoming::Frame {
                frame: parse_incoming_frame(&bytes).expect("parse test frame"),
                byte_len,
            }
        };
        let (mut client, tx, _child) = notification_test_client(4).await;
        tx.send(make_incoming(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {"code": -32042, "message": "peer text"}
        })))
        .await
        .expect("send prompt error");
        let pending = AsyncMutex::new(Vec::new());
        let notify = Notify::new();
        let dispatched = AtomicBool::new(false);
        let mut sink = Vec::new();
        let error = run_turn(
            &mut client,
            vec![ContentBlock::Text {
                text: "hello".to_owned(),
            }],
            &mut sink,
            &dispatched,
            &pending,
            &notify,
        )
        .await
        .expect_err("prompt error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        assert_eq!(error.protocol_code(), Some(-32042));
        assert!(error.prompt_dispatched);

        let (mut client, tx, _child) = notification_test_client(4).await;
        tx.send(make_incoming(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {"code": -32043, "message": "peer text"}
        })))
        .await
        .expect("send steer error");
        let (sender, receiver) = oneshot::channel();
        let pending = AsyncMutex::new(vec![SteerRequest {
            prompt: "steer".to_owned(),
            reply: sender,
        }]);
        deliver_steers(&mut client, "test-session", &pending).await;
        let error = receiver
            .await
            .expect("steer reply")
            .expect_err("steer error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        assert_eq!(error.protocol_code(), Some(-32043));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn request_failures_carry_operation_stages_and_protocol_codes() {
        let make_incoming = |value: Value| {
            let bytes = serde_json::to_vec(&value).expect("serialize test frame");
            let byte_len = bytes.len();
            Incoming::Frame {
                frame: parse_incoming_frame(&bytes).expect("parse test frame"),
                byte_len,
            }
        };
        let (mut client, tx, _child) = notification_test_client(4).await;
        tx.send(make_incoming(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {"code": -32041, "message": "initialize rejected"}
        })))
        .await
        .expect("send initialize error");
        let error = client
            .initialize(Path::new("/"))
            .await
            .expect_err("initialize error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::Initialize));
        assert_eq!(error.protocol_code(), Some(-32041));

        let (mut client, _tx, _child) = notification_test_client(4).await;
        client.timeouts.initialize_timeout = Some(Duration::from_millis(30));
        let error = client
            .initialize(Path::new("/"))
            .await
            .expect_err("initialize timeout must refuse");
        assert_eq!(error.code, Refusal::Timeout);
        assert_eq!(error.stage(), Some(FailureStage::Initialize));

        let (mut client, _tx, _child) = notification_test_client(4).await;
        client.timeouts.request_timeout = Some(Duration::from_millis(30));
        let error = client
            .resume_session()
            .await
            .expect_err("resume timeout must refuse");
        assert_eq!(error.code, Refusal::Timeout);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));
    }

    #[test]
    fn loopback_response_preserves_protocol_code() {
        let response = JsonRpcResponse {
            id: JsonRpcId::Number(1),
            outcome: deepseek_harness_sdk::JsonRpcResponseOutcome::Error {
                error: deepseek_harness_sdk::JsonRpcErrorBody {
                    code: Some(-32603),
                    message: "no adapter registered for provider \"loopback\"".to_owned(),
                    data: None,
                },
            },
        };
        let error = response_value(response).expect_err("loopback response must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(
            error.message,
            "DSH runtime has no adapter registered for the loopback provider"
        );
        assert_eq!(error.protocol_code(), Some(-32603));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn auth_reclassification_preserves_protocol_code() {
        let error = super::sdk_error(DshError::JsonRpc {
            code: Some(-32042),
            message: "401 Unauthorized: API_KEY=secret".to_owned(),
            data: None,
        });
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.protocol_code(), Some(-32042));
        assert_eq!(error.stage(), Some(FailureStage::AuthCheck));
        assert!(!error.message.contains("secret"));

        let response = JsonRpcResponse {
            id: JsonRpcId::Number(1),
            outcome: deepseek_harness_sdk::JsonRpcResponseOutcome::Error {
                error: deepseek_harness_sdk::JsonRpcErrorBody {
                    code: Some(-32043),
                    message: "Unauthorized".to_owned(),
                    data: None,
                },
            },
        };
        let error = response_value(response).expect_err("auth response must refuse");
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.protocol_code(), Some(-32043));

        let (mut client, _tx, _child) = notification_test_client(4).await;
        client
            .stderr_tail
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(b"401 Unauthorized: API_KEY=secret\n");
        let error = client
            .classify_error(protocol_error("failed").with_protocol_code(-32044))
            .await;
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.protocol_code(), Some(-32044));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signal_exit_leaves_exit_code_unobserved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "dsh-signal-exit", "#!/bin/sh\nkill -TERM $$\n");
        let error = dump_dsh_default_model_with_budget(&verified, Duration::from_secs(1))
            .await
            .expect_err("signal exit must refuse");
        assert_eq!(error.code, Refusal::ProbeFailed);
        assert_eq!(error.stage(), Some(FailureStage::Startup));
        assert_eq!(error.exit_code(), None);
    }

    #[test]
    fn diagnostic_dsh_wiring_carries_stage_and_protocol_code() {
        let refusal = super::sdk_error(DshError::JsonRpc {
            code: Some(-32042),
            message: "opaque peer text".to_owned(),
            data: None,
        });
        assert_eq!(refusal.protocol_code(), Some(-32042));
        let auth = super::host_auth_unavailable(DriverId::Dsh);
        assert_eq!(auth.stage(), Some(crate::FailureStage::AuthCheck));
        let timeout = super::sdk_error(DshError::RequestTimeout {
            method: "session.prompt".to_owned(),
            source: {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .expect("runtime");
                rt.block_on(async {
                    tokio::time::timeout(std::time::Duration::from_millis(1), async {
                        std::future::pending::<()>().await
                    })
                    .await
                    .expect_err("elapsed")
                })
            },
            profile: None,
        });
        assert_eq!(timeout.code, Refusal::Timeout);
    }

    #[test]
    fn parse_incoming_frame_rejects_malformed_and_non_utf8() {
        for bad in [
            b"{not-json".as_slice(),
            b"\xff\xfe".as_slice(),
            b"[]".as_slice(),
            b"{\"jsonrpc\":\"1.0\",\"id\":1,\"result\":{}}".as_slice(),
        ] {
            let error = match parse_incoming_frame(bad) {
                Ok(_) => panic!("malformed frame must fail"),
                Err(error) => error,
            };
            assert_eq!(error.code, Refusal::ProtocolError);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn client_reader_surfaces_malformed_json_and_non_utf8_as_protocol_error() {
        for payload in ["{not-json\n", "\\377\\376\n"] {
            let mut child = tokio::process::Command::new("/bin/sh")
                .args(["-c", &format!("printf '{payload}'; sleep 5")])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn malformed stdout peer");
            let stdout = child.stdout.take().expect("stdout");
            let stdin = child.stdin.take().expect("stdin");
            let stderr = child.stderr.take().expect("stderr");
            let stderr_tail = Arc::new(std::sync::Mutex::new(StderrTail::default()));
            let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
                stderr,
                Arc::clone(&stderr_tail),
            )));
            let mut client = Client::new(
                stdout,
                stdin,
                stderr_task,
                stderr_tail,
                client_timeouts(Timeouts::default()),
                "s",
                "p",
                "m",
                None,
            );
            let error = tokio::time::timeout(Duration::from_secs(2), client.next_event())
                .await
                .expect("reader must not hang on malformed line")
                .expect_err("malformed line must return ProtocolError");
            assert_eq!(error.code, Refusal::ProtocolError);
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_reclaims_tree_even_when_turning_lock_times_out() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = verified_script(dir.path(), "sleep-peer", "#!/bin/sh\nexec /bin/sleep 30\n");
        let (spawned, stderr) = Supervisor::new()
            .spawn_with_stderr(SpawnSpec {
                program: verified.canonical.as_path(),
                args: &[],
                cwd: dir.path(),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Piped,
            })
            .await
            .expect("spawn sleep peer");
        let (tree, pipes) = spawned.into_parts();
        let stderr_tail = Arc::new(std::sync::Mutex::new(StderrTail::default()));
        let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
            stderr,
            Arc::clone(&stderr_tail),
        )));
        let client = Client::new(
            pipes.stdout,
            pipes.stdin,
            stderr_task,
            stderr_tail,
            client_timeouts(Timeouts::default()),
            "test-session",
            "p",
            "m",
            None,
        );
        let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
        let session = DshSession {
            client: AsyncMutex::new(client),
            tree: AsyncMutex::new(Some(tree)),
            cwd: dir.path().to_path_buf(),
            session_id: "test-session".to_owned(),
            initialized: AtomicBool::new(true),
            handle: SessionHandle::mint(),
            capabilities: Capabilities::default(),
            prompt_dispatched: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            reclaim: ReclaimCoordinator::new(),
            active_turn: AtomicBool::new(true),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            pending_steer: AsyncMutex::new(Vec::new()),
            steer_notify: Notify::new(),
            cancel_done: Notify::new(),
        };
        let _held = session.turning.lock().await;
        let proof = session
            .close()
            .await
            .expect("close must still reclaim tree when turning lock times out");
        ensure_reclaimed(&proof).expect("clean reclaim proof");
        assert!(session.closed.load(Ordering::Acquire));
    }
}
