//! Supervised DeepSeek Harness driver with attempt-scoped MCP carrier admission.
//!
//! The SDK supplies protocol types and line framing only. The kernel owns the
//! child, environment, deadlines, and process-group reclaim proof.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use agents_hub_core::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimProof, ReclaimReason,
    ProcessTree, ReclaimRequest, Supervisor, TreeExit,
};
use agents_hub_core::{
    Attestation, Capabilities, Driver, DriverId, FrameSink, ProbeReport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Sdk, Session, SessionHandle, SessionOptions, StopReason,
    Transport, TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime,
};
use async_trait::async_trait;
use deepseek_harness_sdk::{
    ClientTimeouts, ContentBlock, Error as DshError, IncomingFrame, InitializeParams,
    InitializeResult, JsonRpcId, JsonRpcLineTransport, JsonRpcResponse, LaunchSpec,
    SessionPromptParams, SessionPromptResult,
};
use serde_json::{Value, json};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc, watch};
use tokio::task::JoinHandle;

use crate::pure::dsh;
use crate::lifecycle::ensure_reclaimed;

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

#[cfg(all(unix, target_pointer_width = "64", any(target_os = "macos", target_os = "linux")))]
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

#[cfg(not(all(unix, target_pointer_width = "64", any(target_os = "macos", target_os = "linux"))))]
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
        DshError::TransportClosed(_) | DshError::JsonRpc { .. } | DshError::Io(_) => Refusal::ProtocolError,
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

/// Fixture-only admission deadline shortening.
#[cfg(feature = "fixture")]
#[derive(Debug, Clone, Copy)]
pub struct DshTimeouts {
    /// Launch-relative carrier admission budget.
    pub admission: Duration,
    /// Bound for one SDK request and the terminal event wait.
    pub request: Duration,
}

#[derive(Debug, Clone, Copy)]
struct Timeouts {
    admission: Duration,
    request: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            admission: dsh::ADMISSION_BOUND,
            request: REQUEST_BUDGET,
        }
    }
}

/// Driver for the supervised DeepSeek Harness SDK protocol.
#[derive(Debug, Clone, Copy)]
pub struct DshDriver {
    timeouts: Timeouts,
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
        }
    }

    /// Creates a fixture-configured driver with a shortened admission budget.
    #[cfg(feature = "fixture")]
    #[must_use]
    pub fn with_timeouts(timeouts: DshTimeouts) -> Self {
        Self {
            timeouts: Timeouts {
                admission: timeouts.admission,
                request: timeouts.request,
            },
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
}

impl Client {
    fn new(stdout: ChildStdout, stdin: ChildStdin, timeouts: ClientTimeouts) -> Self {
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
        }
    }

    async fn write(&mut self, method: &str, params: Value, deadline: Instant) -> Result<JsonRpcId, Refused> {
        self.next_id += 1;
        let id = JsonRpcId::Number(i64::try_from(self.next_id).map_err(|_| protocol_error("request id overflow"))?);
        tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            self.writer.write_frame(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})),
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
            let Ok(incoming) = tokio::time::timeout(
                remaining.min(DRAIN_IDLE),
                self.incoming.recv(),
            )
            .await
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

    async fn initialize(&mut self, cwd: &Path) -> Result<InitializeResult, Refused> {
        let params = InitializeParams {
            cwd: cwd.to_string_lossy().into_owned(),
            provider: "deepseek-official".to_owned(),
            model: "deepseek-v4-flash".to_owned(),
            reasoning_effort: None,
            max_tokens: None,
        };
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

    async fn next_event(&mut self, deadline: Instant) -> Result<Option<deepseek_harness_sdk::Notification>, Refused> {
        loop {
            if let Some(notification) = self.notifications.pop_front() {
                return Ok(Some(notification));
            }
            let incoming = tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), self.incoming.recv())
                .await.map_err(|_| refused(Refusal::Timeout, "DSH terminal event deadline elapsed"))?;
            match incoming {
                Some(Incoming::Frame(frame)) => {
                    if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                        return Err(protocol_error("invalid JSON-RPC version"));
                    }
                    match serde_json::from_value::<IncomingFrame>(frame)
                        .map_err(|_| protocol_error("invalid JSON-RPC frame shape"))?
                    {
                        IncomingFrame::Notification(notification) => return Ok(Some(notification)),
                        IncomingFrame::Response(response) if response.id == JsonRpcId::Number(self.next_id as i64) => {
                            return Err(protocol_error("duplicate or late response"));
                        }
                        IncomingFrame::Response(_) => return Err(protocol_error("unexpected DSH response id")),
                        IncomingFrame::Request(_) => return Err(protocol_error("unexpected client request")),
                    }
                }
                Some(Incoming::Closed) | None => return Ok(None),
                Some(Incoming::Failed(error)) => return Err(error),
            }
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
        deepseek_harness_sdk::JsonRpcResponseOutcome::Error { error: _ } => {
            Err(refused(Refusal::ProtocolError, "DSH protocol request failed"))
        }
    }
}

struct Connected {
    client: Client,
    tree: ProcessTree,
    attempt_dir: PathBuf,
    attempt_id: String,
    launch: Instant,
}

async fn spawn_connected(
    verified: &VerifiedRuntime,
    cwd: &Path,
    attempt_id: &str,
    timeouts: ClientTimeouts,
) -> Result<Connected, Refused> {
    let attempt_dir = cwd.join(format!(".dsh-attempt-{attempt_id}"));
    std::fs::create_dir_all(&attempt_dir).map_err(|_| refused(Refusal::InvalidInput, "cannot create DSH attempt directory"))?;
    let launch_ns = monotonic_ns();
    let launch = Instant::now();
    let spec = LaunchSpec {
        program: verified.canonical.clone(),
        args: vec![OsString::from("--profile"), OsString::from("sdk")],
        envs: [
            ("DSH_ATTEMPT_DIR".to_owned(), attempt_dir.to_string_lossy().into_owned()),
            ("DSH_ATTEMPT_ID".to_owned(), attempt_id.to_owned()),
            ("DSH_LAUNCH_MONO_NS".to_owned(), launch_ns.to_string()),
            ("DSH_HOME".to_owned(), attempt_dir.to_string_lossy().into_owned()),
            ("PATH".to_owned(), std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin")).to_string_lossy().into_owned()),
            ("HOME".to_owned(), attempt_dir.to_string_lossy().into_owned()),
            ("TMPDIR".to_owned(), std::env::temp_dir().to_string_lossy().into_owned()),
        ]
        .into_iter()
        .collect(),
        cwd: Some(cwd.to_owned()),
    };
    let mut command = Command::new(spec.program);
    command
        .args(spec.args)
        .env_clear()
        .envs(spec.envs)
        .current_dir(spec.cwd.expect("launch cwd"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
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
        client: Client::new(pipes.stdout, pipes.stdin, timeouts),
        tree,
        attempt_dir,
        attempt_id: attempt_id.to_owned(),
        launch,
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
        let mut connected = spawn_connected(
            &verified,
            &cwd,
            attempt_id.as_str(),
            client_timeouts(self.timeouts),
        )
        .await?;
        let result = connected.client.initialize(&cwd).await;
        let proof = reclaim_tree(connected.tree, ReclaimReason::Shutdown).await;
        drop(connected.client);
        ensure_reclaimed(&proof)?;
        result?;
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: self.id(),
            negotiated: self.declared(),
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
            return Err(refused(Refusal::InvalidInput, "DSH working directory is not a directory"));
        }
        self.open_session(runtime, registry, options).await.map(|session| Box::new(session) as Box<dyn Session>)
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
        let cwd = std::fs::canonicalize(&options.cwd)
            .map_err(|_| refused(Refusal::InvalidInput, "DSH working directory is missing"))?;
        if !cwd.is_dir() {
            return Err(refused(Refusal::InvalidInput, "DSH working directory is not a directory"));
        }
        let handle = SessionHandle::mint();
        let connected = spawn_connected(
            &verified,
            &cwd,
            handle.as_str(),
            client_timeouts(self.timeouts),
        )
        .await?;
        let (closed_tx, closed_rx) = watch::channel(false);
        Ok(DshSession {
            client: AsyncMutex::new(connected.client),
            tree: AsyncMutex::new(Some(connected.tree)),
            attempt_dir: connected.attempt_dir,
            attempt_id: connected.attempt_id,
            cwd,
            initialized: AtomicBool::new(false),
            launch: connected.launch,
            admission: self.timeouts.admission,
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

#[cfg(feature = "fixture")]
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
        Ok(Box::new(self.open_session(runtime, registry, options).await?))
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
            let content = event.pointer("/data/message/content").and_then(Value::as_array)
                .ok_or_else(|| protocol_error("assistant message content is missing"))?;
            for block in content {
                let Some(block) = block.as_object() else {
                    return Err(protocol_error("assistant content block is invalid"));
                };
                let frame = match block.get("type").and_then(Value::as_str) {
                    Some("text") => block.get("text").and_then(Value::as_str).map(|text| TurnFrame::Text { delta: text.to_owned() }),
                    Some("reasoning") => block.get("text").and_then(Value::as_str).map(|text| TurnFrame::Thought { delta: text.to_owned() }),
                    Some("tool-call") => Some(TurnFrame::ToolCall {
                        id: block.get("id").and_then(Value::as_str).ok_or_else(|| protocol_error("tool call id missing"))?.to_owned(),
                        name: block.get("name").and_then(Value::as_str).ok_or_else(|| protocol_error("tool call name missing"))?.to_owned(),
                        input: serde_json::from_str(block.get("arguments").and_then(Value::as_str).unwrap_or("{}"))
                            .unwrap_or(Value::Null),
                    }),
                    Some("tool-result") => {
                        let id = block.get("toolCallId").and_then(Value::as_str)
                            .ok_or_else(|| protocol_error("tool result id missing"))?;
                        let output = block.get("content").and_then(Value::as_array)
                            .ok_or_else(|| protocol_error("tool result content is missing"))?
                            .iter()
                            .filter_map(|item| item.get("text").and_then(Value::as_str))
                            .collect::<String>();
                        Some(TurnFrame::ToolCallUpdate { id: id.to_owned(), output })
                    }
                    _ => None,
                };
                if let Some(frame) = frame {
                    sink.push(frame)?;
                }
            }
        }
        "turn/end" => {
            let reason = event.pointer("/data/reason/kind").and_then(Value::as_str)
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
    let params = SessionPromptParams {
        session_id: SESSION_ID.to_owned(),
        content_blocks: vec![ContentBlock::Text { text: prompt.to_owned() }],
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
            return Err(protocol_error("DSH transport closed before turn completion"));
        };
        match notification.method.as_str() {
            "session.event" => {
                let event: deepseek_harness_sdk::SessionEventNotification = notification.session_event()
                    .ok_or_else(|| protocol_error("invalid session event method"))?
                    .map_err(|_| protocol_error("session event shape is invalid"))?;
                if event.session_id != SESSION_ID {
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
                let status: deepseek_harness_sdk::SessionStatusNotification = notification.session_status()
                    .ok_or_else(|| protocol_error("invalid session status method"))?
                    .map_err(|_| protocol_error("session status shape is invalid"))?;
                if status.session_id == SESSION_ID && status.status == "idle" && current_turn_evidence {
                    return Ok(TurnOutcome { stop: StopReason::EndTurn, usage: None });
                }
            }
            _ => {}
        }
    }
}

/// A resident supervised DeepSeek Harness session.
pub struct DshSession {
    client: AsyncMutex<Client>,
    tree: AsyncMutex<Option<ProcessTree>>,
    attempt_dir: PathBuf,
    attempt_id: String,
    cwd: PathBuf,
    initialized: AtomicBool,
    launch: Instant,
    admission: Duration,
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
                self.admission_wait().await?;
                if !self.initialized.load(Ordering::Acquire) {
                    client.initialize(&self.cwd).await?;
                    self.initialized.store(true, Ordering::Release);
                }
                if dsh::poll_with_bound(&self.attempt_dir, &self.attempt_id, self.launch, self.admission)?.is_none() {
                    return Err(refused(Refusal::CapabilityUnproven, "carrier proofs disappeared before prompt"));
                }
                run_turn(client, prompt, sink).await
            } => result,
        }
    }

    async fn admission_wait(&self) -> Result<(), Refused> {
        let mut closed = self.closed_rx.clone();
        if *closed.borrow_and_update() {
            return Err(refused(Refusal::Cancelled, "carrier admission cancelled"));
        }
        let deadline = self.launch + self.admission;
        if Instant::now() >= deadline {
            return match dsh::poll_with_bound(&self.attempt_dir, &self.attempt_id, self.launch, self.admission)? {
                Some(_) => Ok(()),
                None => Err(refused(Refusal::Timeout, "carrier admission deadline elapsed")),
            };
        }
        let admission = tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), async {
            loop {
                if dsh::poll_with_bound(&self.attempt_dir, &self.attempt_id, self.launch, self.admission)?.is_some() {
                    return Ok(());
                }
                tokio::select! {
                    _ = tokio::time::sleep(dsh::POLL_INTERVAL) => {}
                    _ = closed.changed() => return Err(refused(Refusal::Cancelled, "carrier admission cancelled")),
                }
            }
        })
        .await;
        match admission {
            Ok(result) => result,
            Err(_) => match dsh::poll_with_bound(&self.attempt_dir, &self.attempt_id, self.launch, self.admission) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => Err(refused(Refusal::Timeout, "carrier admission deadline elapsed")),
                Err(error) => Err(error),
            },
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
            TurnRequest::OneShot(task) => task.prompt,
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
                if let Err(error) = ensure_reclaimed(&proof) {
                    turn_result = Err(error);
                }
            }
            if let Err(error) = &turn_result {
                if error.code == Refusal::Cancelled {
                    turn_result = Ok(TurnOutcome {
                        stop: StopReason::Cancelled,
                        usage: None,
                    });
                }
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
            if let Some(result) = self.cancel_complete.lock().await.clone() {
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
        ensure_reclaimed(&proof)?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(unix, feature = "fixture"))]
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
            attempt_dir: PathBuf::new(),
            attempt_id: String::new(),
            cwd: PathBuf::new(),
            initialized: AtomicBool::new(false),
            launch: Instant::now(),
            admission: Duration::from_secs(1),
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
            let error = session.close().await.expect_err("failed cached proof must refuse");
            assert_eq!(error.code, Refusal::ReclaimUnverified);
            assert_eq!(session.reclaim_proof().await, Some(failed.clone()));
        }
        let _ = client_child;
    }
}
