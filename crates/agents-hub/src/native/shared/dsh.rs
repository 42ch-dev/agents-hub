//! Supervised DeepSeek Harness driver with attempt-scoped private run directories.
//!
//! The SDK supplies protocol types and line framing only. The kernel owns the
//! child, environment, deadlines, and process-group reclaim proof.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::acp_agent::{validate_mcp_servers, validate_resume};
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, ProcessTree, ReclaimBudget, ReclaimProof, ReclaimReason,
    ReclaimRequest, Supervisor, TreeExit, apply_non_secret_env,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, Driver,
    DriverId, FrameSink, ModelCatalog, ModelInfo, ProbeReport, ProviderInfo, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Sdk, Session, SessionHandle, SessionOptions, StopReason,
    Transport, TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime, readonly_reason,
};
use async_trait::async_trait;
use deepseek_harness_sdk::{
    ClientTimeouts, ContentBlock, Error as DshError, IncomingFrame, InitializeParams,
    InitializeResult, JsonRpcId, JsonRpcLineTransport, JsonRpcResponse, SessionPromptParams,
    SessionPromptResult, SessionResumeParams,
};
use serde_json::{Value, json};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc, watch};
use tokio::task::JoinHandle;

use crate::native::lifecycle::ensure_reclaimed;

const INITIALIZE_BUDGET: Duration = Duration::from_secs(5);
const REQUEST_BUDGET: Duration = Duration::from_secs(30);
const CLOSE_LOCK_BUDGET: Duration = Duration::from_secs(5);
const RECLAIM_DEADLINE: Duration = Duration::from_secs(2);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};
const SESSION_ID: &str = "00000000-0000-0000-0000-000000000001";
const SERVER_IDENTITY: &str = "deepseek-harness-sdk-runtime";
const CANCEL_WAIT_BUDGET: Duration = Duration::from_secs(5);

#[cfg(all(
    unix,
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "linux")
))]
pub fn monotonic_ns() -> i128 {
    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }
    #[cfg(target_os = "macos")]
    const CLOCK_MONOTONIC: i32 = 6;
    #[cfg(target_os = "linux")]
    const CLOCK_MONOTONIC: i32 = 1;
    unsafe extern "C" {
        fn clock_gettime(clock_id: i32, tp: *mut Timespec) -> i32;
    }
    let mut timespec = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `timespec` is a valid writable host timespec for the duration of the call.
    let status = unsafe { clock_gettime(CLOCK_MONOTONIC, &mut timespec) };
    if status == 0 {
        i128::from(timespec.tv_sec) * 1_000_000_000 + i128::from(timespec.tv_nsec)
    } else {
        0
    }
}

#[cfg(not(all(
    unix,
    target_pointer_width = "64",
    any(target_os = "macos", target_os = "linux")
)))]
pub fn monotonic_ns() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as i128)
        .unwrap_or(0)
}

fn refused(code: Refusal, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
        source: None,
    }
}

fn protocol_error(message: impl Into<String>) -> Refused {
    refused(Refusal::ProtocolError, message)
}

fn sdk_error(error: DshError) -> Refused {
    let code = match &error {
        DshError::RequestTimeout { .. } => Refusal::Timeout,
        DshError::RuntimeNotFound(_) => Refusal::NotInstalled,
        DshError::Config(_) => Refusal::InvalidInput,
        DshError::SdkProtocol { .. } | DshError::Json(_) => Refusal::ProtocolError,
        DshError::TransportClosed(_) | DshError::JsonRpc { .. } | DshError::Io(_) => {
            Refusal::ProtocolError
        }
    };
    Refused {
        code,
        message: match code {
            Refusal::NotInstalled => "DSH runtime is not installed".to_owned(),
            Refusal::Timeout => "DSH protocol deadline elapsed".to_owned(),
            Refusal::InvalidInput => "DSH runtime configuration is invalid".to_owned(),
            _ => "DSH protocol failed".to_owned(),
        },
        source: Some(Box::new(error)),
    }
}

fn client_timeouts(timeouts: Timeouts) -> ClientTimeouts {
    ClientTimeouts {
        initialize_timeout: Some(INITIALIZE_BUDGET),
        request_timeout: Some(timeouts.request),
        shutdown_timeout: Duration::from_secs(1),
        eof_grace: Duration::from_secs(1),
        term_grace: Duration::from_millis(500),
    }
}

/// Explicit request deadline budgets.
#[derive(Debug, Clone, Copy)]
pub struct DshTimeouts {
    /// Retained for API compatibility; no longer gates turns.
    pub admission: Duration,
    /// Bound for one SDK request and the terminal event wait.
    pub request: Duration,
}

#[derive(Debug, Clone, Copy)]
struct Timeouts {
    request: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            request: REQUEST_BUDGET,
        }
    }
}

/// Supported provider protocols for a loopback-only DSH profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DshApi {
    OpenAiCompletions,
    OpenAiResponses,
    AnthropicMessages,
}

impl DshApi {
    fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompletions => "openai-completions",
            Self::OpenAiResponses => "openai-responses",
            Self::AnthropicMessages => "anthropic-messages",
        }
    }
}

/// Explicit provider selection for a credential-free, loopback-only DSH profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DshModelConfig {
    pub provider: String,
    pub model: String,
    pub api: DshApi,
    pub base_url: String,
}

#[derive(Debug, Clone)]
enum ModelConfig {
    Official,
    Loopback(Arc<DshModelConfig>),
}

fn validate_loopback_config(config: &DshModelConfig) -> Result<(), Refused> {
    if config.provider.trim().is_empty() || config.model.trim().is_empty() {
        return Err(refused(
            Refusal::InvalidInput,
            "DSH provider and model must be nonempty",
        ));
    }
    if config.provider != config.provider.trim() || config.model != config.model.trim() {
        return Err(refused(
            Refusal::InvalidInput,
            "DSH provider and model must not have surrounding whitespace",
        ));
    }
    let invalid_url = || {
        refused(
            Refusal::InvalidInput,
            "DSH base URL must be an absolute HTTP(S) loopback URL with an explicit port and no userinfo, query, fragment or unsupported path",
        )
    };
    if config
        .base_url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(invalid_url());
    }
    let Some((scheme, rest)) = config.base_url.split_once("://") else {
        return Err(invalid_url());
    };
    if !matches!(scheme, "http" | "https") {
        return Err(invalid_url());
    }
    let (authority, path) = rest
        .split_once('/')
        .map_or((rest, ""), |(authority, path)| (authority, path));
    if !matches!(path, "" | "v1") {
        return Err(invalid_url());
    }
    let port_text = if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, suffix)) = rest.split_once(']') else {
            return Err(invalid_url());
        };
        if host != "::1" {
            return Err(invalid_url());
        }
        let Some(port) = suffix.strip_prefix(':') else {
            return Err(invalid_url());
        };
        port
    } else {
        let Some((host, port)) = authority.rsplit_once(':') else {
            return Err(invalid_url());
        };
        if !host.eq_ignore_ascii_case("127.0.0.1") && !host.eq_ignore_ascii_case("localhost") {
            return Err(invalid_url());
        }
        port
    };
    let Ok(port) = port_text.parse::<u16>() else {
        return Err(invalid_url());
    };
    if port == 0 {
        return Err(invalid_url());
    }
    Ok(())
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn create_run_dir() -> Result<PathBuf, Refused> {
    use std::os::unix::fs::DirBuilderExt;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = std::env::temp_dir();
    for _ in 0..100 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("dsh-attempt-{}-{nonce}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    Err(refused(
        Refusal::InvalidInput,
        "cannot create DSH attempt directory",
    ))
}

fn write_loopback_profile(attempt_dir: &Path, config: &DshModelConfig) -> Result<(), Refused> {
    let profile_dir = attempt_dir.join("profiles/sdk");
    create_private_dir(&profile_dir).map_err(|_| {
        refused(
            Refusal::InvalidInput,
            "cannot create private DSH SDK profile directory",
        )
    })?;
    let mut models = BTreeMap::new();
    models.insert(
        config.model.clone(),
        json!({"contextWindow": 8192, "maxTokens": 256}),
    );
    let patch = json!([
        {
            "id": "llm",
            "config": {
                "allowLoopbackHttp": true,
                "providers": {
                    &config.provider: {
                        "api": config.api.as_str(),
                        "baseURL": &config.base_url,
                        "models": models,
                    }
                }
            }
        },
        {
            "id": "agent-default-model",
            "config": {"provider": &config.provider, "model": &config.model}
        }
    ]);
    // JSON is a YAML subset, so user-controlled values remain quoted data.
    let contents =
        serde_json::to_vec_pretty(&patch).map_err(|error| sdk_error(DshError::Json(error)))?;
    let path = profile_dir.join("cordis.patch.yml");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|_| {
        refused(
            Refusal::InvalidInput,
            "cannot create private DSH SDK profile",
        )
    })?;
    let write_result = file
        .write_all(&contents)
        .and_then(|()| file.flush())
        .map_err(|_| {
            refused(
                Refusal::InvalidInput,
                "cannot write private DSH SDK profile",
            )
        });
    if write_result.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    write_result?;
    Ok(())
}

/// Driver for the supervised DeepSeek Harness SDK protocol.
#[derive(Debug, Clone)]
pub struct DshDriver {
    timeouts: Timeouts,
    model_config: ModelConfig,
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
            model_config: ModelConfig::Official,
        }
    }

    /// Creates a driver with one validated credential-free loopback provider.
    ///
    /// # Errors
    /// Returns [`Refusal::InvalidInput`] before any process is spawned when the
    /// provider, model, API, or loopback base URL is invalid.
    pub fn with_model_config(config: DshModelConfig) -> Result<Self, Refused> {
        validate_loopback_config(&config)?;
        Ok(Self {
            timeouts: Timeouts::default(),
            model_config: ModelConfig::Loopback(Arc::new(config)),
        })
    }

    /// Creates a driver with explicit deadline budgets.
    #[must_use]
    pub fn with_timeouts(timeouts: DshTimeouts) -> Self {
        Self {
            timeouts: Timeouts {
                request: timeouts.request,
            },
            model_config: ModelConfig::Official,
        }
    }
}

fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        zero_tool_seal: false,
        destination_attestation: false,
        permission_policy: false,
        mcp_injection: false,
        resume: false,
    }
}

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        zero_tool_seal: CapabilitySupport::ProtocolUnsupported,
        destination_attestation: CapabilitySupport::ProtocolUnsupported,
        permission_policy: CapabilitySupport::NotImplemented,
        mcp_injection: CapabilitySupport::ProtocolUnsupported,
        resume: CapabilitySupport::Supported,
    }
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(transport, Transport::NativeSdk { sdk: Sdk::Dsh, .. }) {
        Ok(())
    } else {
        Err(Refusal::Unsupported.into())
    }
}

enum Incoming {
    Frame(Value),
    Closed,
    Failed(Refused),
}

struct Client {
    writer: JsonRpcLineTransport<tokio::io::Empty, ChildStdin>,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    reader: JoinHandle<()>,
    timeouts: ClientTimeouts,
    next_id: u64,
    notifications: std::collections::VecDeque<deepseek_harness_sdk::Notification>,
    session_id: String,
}

impl Client {
    fn new(
        stdout: ChildStdout,
        stdin: ChildStdin,
        timeouts: ClientTimeouts,
        session_id: impl Into<String>,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let reader = tokio::spawn(async move {
            let mut transport = JsonRpcLineTransport::new(stdout, tokio::io::sink());
            loop {
                match transport.read_frame().await {
                    Ok(Some(frame)) => {
                        if tx.send(Incoming::Frame(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.send(Incoming::Closed);
                        break;
                    }
                    Err(error) => {
                        let _ = tx.send(Incoming::Failed(sdk_error(error)));
                        break;
                    }
                }
            }
        });
        Self {
            writer: JsonRpcLineTransport::new(tokio::io::empty(), stdin),
            incoming: rx,
            reader,
            timeouts,
            next_id: 0,
            notifications: std::collections::VecDeque::new(),
            session_id: session_id.into(),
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
    ) -> Result<Value, Refused> {
        let timeout = if method == "initialize" {
            self.timeouts.initialize_timeout.unwrap_or(REQUEST_BUDGET)
        } else {
            self.timeouts.request_timeout.unwrap_or(REQUEST_BUDGET)
        };
        let deadline = Instant::now() + timeout;
        let id = self.write(method, params, deadline).await?;
        tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.await_response(id, capture_notifications),
        )
        .await
        .map_err(|_| refused(Refusal::Timeout, "DSH request deadline elapsed"))?
    }

    async fn begin_turn(&mut self) -> Result<(), Refused> {
        const DRAIN_IDLE: Duration = Duration::from_millis(5);
        const DRAIN_BUDGET: Duration = Duration::from_millis(50);
        self.notifications.clear();
        // Trailing notifications from a completed turn can still be in flight.
        // Drain notifications until the stream is briefly quiet before opening
        // the next turn so stale frames cannot be attributed to the new prompt.
        let deadline = Instant::now() + DRAIN_BUDGET;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let Ok(incoming) =
                tokio::time::timeout(remaining.min(DRAIN_IDLE), self.incoming.recv()).await
            else {
                break;
            };
            match incoming {
                Some(Incoming::Frame(frame)) => {
                    if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                        return Err(protocol_error("invalid JSON-RPC version"));
                    }
                    match serde_json::from_value::<IncomingFrame>(frame)
                        .map_err(|_| protocol_error("invalid JSON-RPC frame shape"))?
                    {
                        IncomingFrame::Notification(_) => continue,
                        IncomingFrame::Response(_) => {
                            return Err(protocol_error("unexpected DSH response id"));
                        }
                        IncomingFrame::Request(_) => {
                            return Err(protocol_error("unexpected client request"));
                        }
                    }
                }
                Some(Incoming::Closed) | None => {
                    return Err(protocol_error("DSH transport closed"));
                }
                Some(Incoming::Failed(error)) => return Err(error),
            }
        }
        Ok(())
    }

    fn end_turn(&mut self) {
        self.notifications.clear();
    }

    async fn await_response(
        &mut self,
        id: JsonRpcId,
        capture_notifications: bool,
    ) -> Result<Value, Refused> {
        async {
            loop {
                match self.incoming.recv().await {
                    Some(Incoming::Frame(frame)) => {
                        if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                            return Err(protocol_error("invalid JSON-RPC version"));
                        }
                        let incoming: IncomingFrame = serde_json::from_value(frame)
                            .map_err(|_| protocol_error("invalid JSON-RPC frame shape"))?;
                        match incoming {
                            IncomingFrame::Response(response) if response.id == id => {
                                return response_value(response);
                            }
                            IncomingFrame::Response(_) => return Err(protocol_error("unexpected DSH response id")),
                            IncomingFrame::Request(request) => {
                                let response = json!({"jsonrpc": "2.0", "id": request.id,
                                    "error": {"code": -32601, "message": "client requests unsupported"}});
                                let timeout = self.timeouts.request_timeout.unwrap_or(REQUEST_BUDGET);
                                tokio::time::timeout(timeout, self.writer.write_frame(&response))
                                    .await
                                    .map_err(|_| refused(Refusal::Timeout, "DSH write deadline elapsed"))?
                                    .map_err(sdk_error)?;
                                return Err(protocol_error("runtime sent an unsupported client request"));
                            }
                            IncomingFrame::Notification(notification) => {
                                if capture_notifications {
                                    self.notifications.push_back(notification);
                                }
                            }
                        }
                    }
                    Some(Incoming::Closed) | None => return Err(protocol_error("DSH transport closed")),
                    Some(Incoming::Failed(error)) => return Err(error),
                }
            }
        }
        .await
    }

    async fn resume_session(&mut self, session_id: &str) -> Result<(), Refused> {
        let params = SessionResumeParams {
            session_id: session_id.to_owned(),
        };
        let value = self
            .request(
                "session/resume",
                serde_json::to_value(params).map_err(|error| sdk_error(DshError::Json(error)))?,
                false,
            )
            .await?;
        if !value.is_object() {
            return Err(protocol_error("session resume result shape is invalid"));
        }
        Ok(())
    }

    async fn initialize(
        &mut self,
        cwd: &Path,
        model_config: &ModelConfig,
    ) -> Result<InitializeResult, Refused> {
        let params = initialize_params(cwd, model_config);
        let value = self
            .request(
                "initialize",
                serde_json::to_value(params).map_err(|error| sdk_error(DshError::Json(error)))?,
                false,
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

    async fn next_event(
        &mut self,
        deadline: Instant,
    ) -> Result<Option<deepseek_harness_sdk::Notification>, Refused> {
        if let Some(notification) = self.notifications.pop_front() {
            return Ok(Some(notification));
        }
        let incoming = tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.incoming.recv(),
        )
        .await
        .map_err(|_| refused(Refusal::Timeout, "DSH terminal event deadline elapsed"))?;
        match incoming {
            Some(Incoming::Frame(frame)) => {
                if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                    return Err(protocol_error("invalid JSON-RPC version"));
                }
                match serde_json::from_value::<IncomingFrame>(frame)
                    .map_err(|_| protocol_error("invalid JSON-RPC frame shape"))?
                {
                    IncomingFrame::Notification(notification) => Ok(Some(notification)),
                    IncomingFrame::Response(response)
                        if response.id == JsonRpcId::Number(self.next_id as i64) =>
                    {
                        Err(protocol_error("duplicate or late response"))
                    }
                    IncomingFrame::Response(_) => Err(protocol_error("unexpected DSH response id")),
                    IncomingFrame::Request(_) => Err(protocol_error("unexpected client request")),
                }
            }
            Some(Incoming::Closed) | None => Ok(None),
            Some(Incoming::Failed(error)) => Err(error),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

fn response_value(response: JsonRpcResponse) -> Result<Value, Refused> {
    match response.outcome {
        deepseek_harness_sdk::JsonRpcResponseOutcome::Success { result } => Ok(result),
        deepseek_harness_sdk::JsonRpcResponseOutcome::Error { error } => {
            let message = if error.code == Some(-32603)
                && error.message == "no adapter registered for provider \"loopback\""
            {
                "DSH runtime has no adapter registered for the loopback provider"
            } else {
                "DSH protocol request failed"
            };
            Err(refused(Refusal::ProtocolError, message))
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
    attempt_dir: AttemptDir,
}

fn initialize_params(cwd: &Path, model_config: &ModelConfig) -> InitializeParams {
    let (provider, model) = match model_config {
        ModelConfig::Official => ("deepseek-official", "deepseek-v4-flash"),
        ModelConfig::Loopback(config) => (config.provider.as_str(), config.model.as_str()),
    };
    InitializeParams {
        cwd: cwd.to_string_lossy().into_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning_effort: None,
        max_tokens: None,
    }
}

async fn spawn_connected(
    verified: &VerifiedRuntime,
    cwd: &Path,
    attempt_id: &str,
    session_id: impl Into<String>,
    timeouts: ClientTimeouts,
    model_config: &ModelConfig,
) -> Result<Connected, Refused> {
    let attempt_dir = AttemptDir::new()?;
    if let ModelConfig::Loopback(config) = model_config
        && let Err(error) = write_loopback_profile(attempt_dir.path(), config)
    {
        return Err(error);
    }
    let mut command = Command::new(&verified.canonical);
    command
        .args(["--profile", "sdk"])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    apply_non_secret_env(&mut command);
    command
        .env("DSH_ATTEMPT_DIR", attempt_dir.path().as_os_str())
        .env("DSH_ATTEMPT_ID", attempt_id);
    if matches!(model_config, ModelConfig::Loopback(_)) {
        command
            .env("DSH_HOME", attempt_dir.path().as_os_str())
            .env("HOME", attempt_dir.path().as_os_str());
    }
    let spawned = Supervisor::new()
        .spawn_command(command)
        .await
        .map_err(|error| Refused {
            code: error.code,
            message: "DSH runtime failed to start".to_owned(),
            source: Some(Box::new(error)),
        })?;
    let (tree, pipes) = spawned.into_parts();
    Ok(Connected {
        client: Client::new(pipes.stdout, pipes.stdin, timeouts, session_id),
        tree,
        attempt_dir,
    })
}

async fn reclaim_tree(tree: ProcessTree, reason: ReclaimReason) -> ReclaimProof {
    match tokio::time::timeout(
        RECLAIM_DEADLINE,
        tree.reclaim(ReclaimRequest {
            reason,
            abort: AbortObservation::NotRequested,
            budget: RECLAIM_BUDGET,
        }),
    )
    .await
    {
        Ok(proof) => proof,
        Err(_) => ReclaimProof {
            pgid: None,
            reason,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "reclaim deadline elapsed".to_owned(),
            },
        },
    }
}

fn reclaim_reason(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Timeout => ReclaimReason::Timeout,
        Refusal::Cancelled => ReclaimReason::Cancelled,
        _ => ReclaimReason::Shutdown,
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
            args: vec!["--profile".to_owned(), "sdk".to_owned()],
        }
    }

    fn declared(&self) -> Capabilities {
        declared_capabilities()
    }

    fn support(&self) -> CapabilitySupportSet {
        support_levels()
    }

    async fn list_models(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        let ModelConfig::Loopback(config) = &self.model_config else {
            return Err(Refusal::Unsupported.into());
        };
        Ok(ModelCatalog::readonly(
            CatalogSource::DshDriverProfile,
            vec![ProviderInfo {
                id: config.provider.clone(),
                models: vec![ModelInfo {
                    model_id: config.model.clone(),
                    api: Some(config.api.as_str().to_owned()),
                    base_url: Some(config.base_url.clone()),
                }],
            }],
            readonly_reason::DRIVER_PINNED_DESTINATION,
        ))
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ProbeReport, Refused> {
        let started = Instant::now();
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        validate_transport(&verified.transport)?;
        let cwd = std::env::temp_dir();
        let attempt_id = SessionHandle::mint();
        let connected = spawn_connected(
            &verified,
            &cwd,
            attempt_id.as_str(),
            SESSION_ID,
            client_timeouts(self.timeouts),
            &self.model_config,
        )
        .await?;
        let Connected {
            mut client,
            tree,
            attempt_dir,
        } = connected;
        let result = client.initialize(&cwd, &self.model_config).await;
        let proof = reclaim_tree(tree, ReclaimReason::Shutdown).await;
        drop(client);
        let reclaim = ensure_reclaimed(&proof);
        drop(attempt_dir);
        reclaim?;
        result?;
        let support = support_levels().narrowed(&Capabilities {
            streaming: true,
            cancel: true,
            resume: true,
            ..Capabilities::default()
        });
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: self.id(),
            negotiated: support.to_capabilities(),
            support,
            handshake: started.elapsed(),
        })
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        validate_transport(&verified.transport)?;
        let cwd = std::fs::canonicalize(&options.cwd)
            .map_err(|_| refused(Refusal::InvalidInput, "DSH working directory is missing"))?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "DSH working directory is not a directory",
            ));
        }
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
        validate_transport(&verified.transport)?;
        if let Some(token) = options.resume.as_deref() {
            validate_resume(token)?;
        }
        validate_mcp_servers(&options.mcp_servers)?;
        if !options.mcp_servers.is_empty() {
            return Err(refused(
                Refusal::Unsupported,
                "DSH protocol has no MCP injection surface",
            ));
        }
        let cwd = std::fs::canonicalize(&options.cwd)
            .map_err(|_| refused(Refusal::InvalidInput, "DSH working directory is missing"))?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "DSH working directory is not a directory",
            ));
        }
        let handle = SessionHandle::mint();
        let session_id = options.resume.as_deref().unwrap_or(SESSION_ID);
        let connected = spawn_connected(
            &verified,
            &cwd,
            handle.as_str(),
            session_id,
            client_timeouts(self.timeouts),
            &self.model_config,
        )
        .await?;
        let (closed_tx, closed_rx) = watch::channel(false);
        let Connected {
            mut client,
            tree,
            attempt_dir,
        } = connected;
        let mut resumed = false;
        if let Some(token) = options.resume.as_deref() {
            let result = match client.initialize(&cwd, &self.model_config).await {
                Ok(_) => client.resume_session(token).await,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                drop(client);
                let proof = reclaim_tree(tree, reclaim_reason(&error)).await;
                drop(attempt_dir);
                return Err(match ensure_reclaimed(&proof) {
                    Ok(()) => error,
                    Err(reclaim) => Refused {
                        source: Some(Box::new(error)),
                        ..reclaim
                    },
                });
            }
            resumed = true;
        }
        Ok(DshSession {
            client: AsyncMutex::new(client),
            model_config: self.model_config.clone(),
            tree: AsyncMutex::new(Some(tree)),
            attempt_dir: std::sync::Mutex::new(Some(attempt_dir)),
            cwd,
            initialized: AtomicBool::new(resumed),
            handle,
            capabilities: declared_capabilities(),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            close_proof: AsyncMutex::new(None),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
        })
    }
}

impl DshDriver {
    /// Opens a concrete fixture session for lifecycle evidence.
    ///
    /// # Errors
    /// Returns the same refusals as [`Driver::open`].
    pub async fn open_concrete(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<DshSession>, Refused> {
        Ok(Box::new(
            self.open_session(runtime, registry, options).await?,
        ))
    }
}

fn map_event(event: &Value, sink: &dyn FrameSink) -> Result<Option<TurnOutcome>, Refused> {
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
        return Err(protocol_error("session event type is missing or invalid"));
    };
    if !event.get("data").is_some_and(Value::is_object) {
        return Err(protocol_error("session event data is missing or invalid"));
    }
    match kind {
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
                        Some(TurnFrame::ToolCallUpdate {
                            id: id.to_owned(),
                            output,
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
                _ => StopReason::Refused(Refusal::ProtocolError),
            };
            return Ok(Some(TurnOutcome { stop, usage: None }));
        }
        _ => {}
    }
    Ok(None)
}

async fn run_turn(
    client: &mut Client,
    prompt: &str,
    sink: &dyn FrameSink,
) -> Result<TurnOutcome, Refused> {
    client.begin_turn().await?;
    let result = run_turn_events(client, prompt, sink).await;
    client.end_turn();
    result
}

async fn run_turn_events(
    client: &mut Client,
    prompt: &str,
    sink: &dyn FrameSink,
) -> Result<TurnOutcome, Refused> {
    let session_id = client.session_id.clone();
    let params = SessionPromptParams {
        session_id: session_id.clone(),
        content_blocks: vec![ContentBlock::Text {
            text: prompt.to_owned(),
        }],
    };
    let value = client
        .request(
            "session/prompt",
            serde_json::to_value(params).map_err(|error| sdk_error(DshError::Json(error)))?,
            true,
        )
        .await?;
    let receipt: SessionPromptResult = serde_json::from_value(value)
        .map_err(|_| protocol_error("session prompt receipt is invalid"))?;
    if receipt.message_id.is_empty() {
        return Err(protocol_error("session prompt message id is empty"));
    }
    let terminal_budget = client.timeouts.request_timeout.unwrap_or(REQUEST_BUDGET);
    let terminal_deadline = Instant::now() + terminal_budget;
    let mut current_turn_evidence = false;
    loop {
        let Some(notification) = client.next_event(terminal_deadline).await? else {
            return Err(protocol_error(
                "DSH transport closed before turn completion",
            ));
        };
        match notification.method.as_str() {
            "session.event" => {
                let event: deepseek_harness_sdk::SessionEventNotification = notification
                    .session_event()
                    .ok_or_else(|| protocol_error("invalid session event method"))?
                    .map_err(|_| protocol_error("session event shape is invalid"))?;
                if event.session_id != session_id {
                    continue;
                }
                // Session-wide status carries no prompt ownership; only an event
                // observed after this prompt was sent can corroborate its idle.
                current_turn_evidence = true;
                if let Some(outcome) = map_event(&event.event, sink)? {
                    return Ok(outcome);
                }
            }
            "session.status" => {
                let status: deepseek_harness_sdk::SessionStatusNotification = notification
                    .session_status()
                    .ok_or_else(|| protocol_error("invalid session status method"))?
                    .map_err(|_| protocol_error("session status shape is invalid"))?;
                if status.session_id == session_id
                    && status.status == "idle"
                    && current_turn_evidence
                {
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

/// A resident supervised DeepSeek Harness session.
pub struct DshSession {
    client: AsyncMutex<Client>,
    model_config: ModelConfig,
    tree: AsyncMutex<Option<ProcessTree>>,
    attempt_dir: std::sync::Mutex<Option<AttemptDir>>,
    cwd: PathBuf,
    initialized: AtomicBool,
    handle: SessionHandle,
    capabilities: Capabilities,
    closed: AtomicBool,
    turning: AsyncMutex<()>,
    closed_tx: watch::Sender<bool>,
    closed_rx: watch::Receiver<bool>,
    close_proof: AsyncMutex<Option<ReclaimProof>>,
    active_turn: AtomicBool,
    cancel_requested: AtomicBool,
    cancel_complete: AsyncMutex<Option<std::result::Result<(), Refusal>>>,
}

impl DshSession {
    /// Returns the final reclaim proof after cancellation, a failed turn, or close.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.close_proof.lock().await.clone()
    }

    fn clear_attempt_dir(&self) {
        if let Ok(mut guard) = self.attempt_dir.lock() {
            *guard = None;
        }
    }

    async fn run_turn_locked(
        &self,
        client: &mut Client,
        prompt: &str,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let mut cancelled = self.closed_rx.clone();
        if *cancelled.borrow_and_update() {
            return Err(refused(Refusal::Cancelled, "DSH turn cancelled"));
        }
        tokio::select! {
            biased;
            _ = cancelled.changed() => Err(refused(Refusal::Cancelled, "DSH turn cancelled")),
            result = async {
                if !self.initialized.load(Ordering::Acquire) {
                    client.initialize(&self.cwd, &self.model_config).await?;
                    self.initialized.store(true, Ordering::Release);
                }
                run_turn(client, prompt, sink).await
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

    async fn attest(&self) -> Result<Attestation, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refusal::HandleClosed.into());
        }
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refusal::HandleClosed.into());
        }
        let _turning = self.turning.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(Refusal::HandleClosed.into());
        }
        let prompt = match request {
            TurnRequest::Agentic { prompt } => prompt,
            TurnRequest::OneShot(_) => return Err(Refusal::Unsupported.into()),
            TurnRequest::PureReasoning(_) => return Err(Refusal::Unsupported.into()),
        };
        let mut client = self.client.lock().await;
        self.cancel_requested.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active_turn.store(true, Ordering::Release);
        let result = self.run_turn_locked(&mut client, &prompt, sink).await;
        drop(client);
        let cancelled_requested = self.cancel_requested.load(Ordering::Acquire);
        let closed_requested = self.closed.load(Ordering::Acquire);
        let mut turn_result = result;
        let close_reason = match &turn_result {
            Ok(outcome) if outcome.stop == StopReason::Cancelled => Some(ReclaimReason::Cancelled),
            Err(error) => Some(reclaim_reason(error)),
            Ok(_) if cancelled_requested && !closed_requested => Some(ReclaimReason::Cancelled),
            _ => None,
        };
        if let Some(reason) = close_reason {
            self.closed.store(true, Ordering::Release);
            self.closed_tx.send_replace(true);
            if let Some(tree) = self.tree.lock().await.take() {
                let proof = reclaim_tree(tree, reason).await;
                *self.close_proof.lock().await = Some(proof.clone());
                let reclaim = ensure_reclaimed(&proof);
                self.clear_attempt_dir();
                if let Err(error) = reclaim {
                    turn_result = Err(error);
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
                Ok(_) => Err(Refusal::InvalidInput),
                Err(error) => Err(error.code),
            };
            *self.cancel_complete.lock().await = Some(cancel_result);
        } else {
            *self.cancel_complete.lock().await = Some(Ok(()));
        }
        self.active_turn.store(false, Ordering::Release);
        self.cancel_requested.store(false, Ordering::Release);
        turn_result
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refusal::HandleClosed.into());
        }
        if !self.active_turn.load(Ordering::Acquire) {
            return Err(Refusal::InvalidInput.into());
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refusal::InvalidInput.into());
        }
        self.closed_tx.send_replace(true);
        let deadline = tokio::time::Instant::now() + CANCEL_WAIT_BUDGET;
        loop {
            if let Some(result) = *self.cancel_complete.lock().await {
                return result.map_err(Refused::from);
            }
            if !self.active_turn.load(Ordering::Acquire) {
                return Err(if self.closed.load(Ordering::Acquire) {
                    Refusal::HandleClosed
                } else {
                    Refusal::Timeout
                }
                .into());
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refusal::Timeout.into());
            }
            tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return ensure_reclaimed(&proof).map(|()| proof);
        }
        self.closed.store(true, Ordering::Release);
        self.closed_tx.send_replace(true);
        let _turning = tokio::time::timeout(CLOSE_LOCK_BUDGET, self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?;
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return ensure_reclaimed(&proof).map(|()| proof);
        }
        let tree = self.tree.lock().await.take();
        let Some(tree) = tree else {
            return Err(Refusal::ReclaimUnverified.into());
        };
        let proof = reclaim_tree(tree, ReclaimReason::Shutdown).await;
        *self.close_proof.lock().await = Some(proof.clone());
        let reclaim = ensure_reclaimed(&proof);
        self.clear_attempt_dir();
        reclaim?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback_config(base_url: &str) -> DshModelConfig {
        DshModelConfig {
            provider: "loopback".to_owned(),
            model: "loopback-model".to_owned(),
            api: DshApi::OpenAiCompletions,
            base_url: base_url.to_owned(),
        }
    }

    #[test]
    fn official_initialization_defaults_are_preserved() {
        let params = initialize_params(Path::new("/tmp/run"), &ModelConfig::Official);
        assert_eq!(params.provider, "deepseek-official");
        assert_eq!(params.model, "deepseek-v4-flash");
    }

    #[test]
    fn loopback_initialization_uses_the_selected_provider_and_model() {
        let config = loopback_config("http://127.0.0.1:8080/v1");
        let driver = DshDriver::with_model_config(config.clone()).expect("valid loopback config");
        let ModelConfig::Loopback(shared) = &driver.model_config else {
            panic!("loopback configuration selected");
        };
        assert_eq!(shared.provider, config.provider);
        let params = initialize_params(Path::new("/tmp/run"), &driver.model_config);
        assert_eq!(params.provider, config.provider);
        assert_eq!(params.model, config.model);
        assert_eq!(driver.clone().declared(), declared_capabilities());
    }

    #[tokio::test]
    async fn list_models_reads_only_the_driver_loopback_profile() {
        let config = loopback_config("http://127.0.0.1:8080/v1");
        let driver = DshDriver::with_model_config(config.clone()).expect("valid loopback config");
        let catalog = driver
            .list_models(&RuntimeHandle::mint(), &RuntimeRegistry::new())
            .await
            .expect("loopback catalog");
        assert_eq!(
            catalog,
            ModelCatalog::readonly(
                CatalogSource::DshDriverProfile,
                vec![ProviderInfo {
                    id: config.provider.clone(),
                    models: vec![ModelInfo {
                        model_id: config.model.clone(),
                        api: Some("openai-completions".to_owned()),
                        base_url: Some(config.base_url.clone()),
                    }],
                }],
                readonly_reason::DRIVER_PINNED_DESTINATION,
            )
        );
        assert!(!catalog.customizable);
        assert_eq!(
            catalog.readonly_reason.as_deref(),
            Some("driver_pinned_destination")
        );
    }

    #[tokio::test]
    async fn list_models_refuses_official_profile_without_a_catalog() {
        for driver in [DshDriver::new(), DshDriver::default()] {
            let error = driver
                .list_models(&RuntimeHandle::mint(), &RuntimeRegistry::new())
                .await
                .expect_err("official profile has no headless catalog");
            assert_eq!(error.code, Refusal::Unsupported);
        }
    }

    #[test]
    fn loopback_validation_rejects_invalid_or_non_loopback_inputs() {
        for base_url in [
            "",
            "example.com",
            "ftp://127.0.0.1:8080/v1",
            "http://example.com:8080/v1",
            "http://127.0.0.1/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:65536/v1",
            "http://user@127.0.0.1:8080/v1",
            "http://127.0.0.1:8080/v1?key=x",
            "http://127.0.0.1:8080/v1#x",
            "http://127.0.0.1:8080/v2",
            "http://[::1]/v1",
            "http://localhost:8080/v1/",
            " http://localhost:8080/v1",
        ] {
            assert_eq!(
                DshDriver::with_model_config(loopback_config(base_url))
                    .err()
                    .map(|error| error.code),
                Some(Refusal::InvalidInput),
                "{base_url:?}"
            );
        }
        for base_url in [
            "https://localhost:443",
            "http://[::1]:8080/v1",
            "http://127.0.0.1:8080",
        ] {
            DshDriver::with_model_config(loopback_config(base_url)).expect("valid loopback config");
        }
        for (provider, model) in [
            ("", "model"),
            ("provider", " "),
            (" provider", "model"),
            ("provider", "model "),
        ] {
            let mut config = loopback_config("http://localhost:8080/v1");
            config.provider = provider.to_owned();
            config.model = model.to_owned();
            assert_eq!(
                DshDriver::with_model_config(config)
                    .err()
                    .map(|error| error.code),
                Some(Refusal::InvalidInput)
            );
        }
    }

    #[test]
    fn private_profile_contains_only_the_selected_provider_and_no_credentials() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut config = loopback_config("http://127.0.0.1:8080/v1");
        config.provider = "loopback:\"quoted\"".to_owned();
        config.api = DshApi::AnthropicMessages;
        write_loopback_profile(dir.path(), &config).expect("write profile");
        let path = dir.path().join("profiles/sdk/cordis.patch.yml");
        let text = std::fs::read_to_string(&path).expect("read profile");
        let patch: Value = serde_json::from_str(&text).expect("profile is valid YAML/JSON");
        assert_eq!(patch.as_array().expect("patch list").len(), 2);
        let providers = patch[0]["config"]["providers"]
            .as_object()
            .expect("providers");
        assert_eq!(providers.len(), 1);
        let provider = &providers[&config.provider];
        assert_eq!(provider["api"], "anthropic-messages");
        assert_eq!(provider["baseURL"], config.base_url);
        assert!(provider["models"].get(&config.model).is_some());
        assert_eq!(
            patch[1]["config"],
            json!({"provider": config.provider, "model": config.model})
        );
        let lower = text.to_ascii_lowercase();
        for forbidden in ["apikey", "apikeyenv", "credential", "fallback", "deepseek"] {
            assert!(!lower.contains(forbidden), "profile contains {forbidden}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path)
                    .expect("profile metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            for directory in [dir.path().join("profiles"), dir.path().join("profiles/sdk")] {
                assert_eq!(
                    std::fs::metadata(directory)
                        .expect("profile directory metadata")
                        .permissions()
                        .mode()
                        & 0o777,
                    0o700
                );
            }
        }
    }
    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn close_retains_failed_proof_for_retry() {
        let mut client_child = tokio::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("client pipes");
        let client = Client::new(
            client_child.stdout.take().expect("client stdout"),
            client_child.stdin.take().expect("client stdin"),
            client_timeouts(Timeouts::default()),
            SESSION_ID,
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
            model_config: ModelConfig::Official,
            tree: AsyncMutex::new(None),
            attempt_dir: std::sync::Mutex::new(None),
            cwd: PathBuf::new(),
            initialized: AtomicBool::new(false),
            handle: SessionHandle::mint(),
            capabilities: Capabilities::default(),
            closed: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            closed_tx,
            closed_rx,
            close_proof: AsyncMutex::new(Some(failed.clone())),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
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
}
