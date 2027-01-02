//! Official Agent Client Protocol driver over a host-owned process tree.

use std::ffi::OsString;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, ReadBuf};
use tokio::process::ChildStdout;

use crate::contracts::{ExtraArgPolicy, compose_launch_args};
use crate::refusal::{FailureStage, upstream_refusal};
use crate::supervise::{
    AbortObservation, LeaderState, ProcessTree, ReclaimCoordinator, ReclaimProof, ReclaimRequest,
    SpawnSpec, StdioMode, Supervisor, TreeStdio, classify_reclaim, ensure_reclaimed,
};
use crate::{
    ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalOption, ApprovalRequest, Attestation,
    Capabilities, CapabilitySupport, CapabilitySupportSet, Driver, DriverId, FrameSink,
    HostAuthStatus, ModelInfo, ModelSelection, PermissionMode, ProbeReport, PureReasoningSupport,
    Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionHandle, SessionOptions,
    SessionProfile, StopReason, ToolCallStatus, Transport, TurnFrame, TurnOutcome, TurnRequest,
    Usage, UsageFrame,
};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, EnvVariable, HttpHeader, ImageContent,
    Implementation, InitializeRequest, LoadSessionRequest, McpServer as AcpMcpServer,
    McpServerHttp, McpServerSse, McpServerStdio, NewSessionRequest, PermissionOptionKind,
    PromptCapabilities, PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, ResourceLink, ResumeSessionRequest, SelectedPermissionOutcome,
    SessionConfigId, SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelectOptions, SessionConfigValueId, SessionId, SessionNotification,
    SessionUpdate, SetSessionConfigOptionRequest, StopReason as AcpStopReason, SystemPrompt,
    TextContent, ToolCallContent, ToolCallStatus as AcpToolCallStatus, ToolCallUpdate, ToolKind,
};
use agent_client_protocol::{
    Agent, ByteStreams, Client, Error as AcpError, ErrorCode, on_receive_notification,
    on_receive_request,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

use crate::acp::agentic::permission_response;
use crate::acp_agent::ClientInfo;

const SEALED_ARGS: &[&str] = &[];
const SEALED_OPTIONS: &[&str] = &[];
const STARTUP_BUDGET: Duration = Duration::from_secs(10);
// Cold Node/Bun CLIs can spend over 5s after the first byte before answering initialize.
const INITIALIZE_BUDGET: Duration = Duration::from_secs(30);
const SESSION_BUDGET: Duration = Duration::from_secs(30);
// Total handshake bound covers every stage plus reclaim cleanup margin so a slow
// initialize never starves session/new below its own stage budget.
const HANDSHAKE_CLEANUP_MARGIN: Duration = Duration::from_secs(5);
#[cfg(test)]
const HANDSHAKE_BUDGET: Duration = STARTUP_BUDGET
    .saturating_add(INITIALIZE_BUDGET)
    .saturating_add(SESSION_BUDGET)
    .saturating_add(HANDSHAKE_CLEANUP_MARGIN);
const CANCEL_WAIT_BUDGET: Duration = Duration::from_secs(5);
const TURN_CHANNEL_CAPACITY: usize = 64;
// Handshake EOF can arrive before the OS exposes the child's exit status.
const EXIT_OBSERVATION_BUDGET: Duration = Duration::from_millis(500);
const MAX_ACP_LINE_BYTES: usize = 1024 * 1024;
const HOST_AUTH_UNAVAILABLE_MESSAGE: &str = "ACP host authentication is unavailable; log in with the ACP host or configure credentials in the ACP host's own configuration or the caller environment";

/// Explicit ACP protocol-step deadline budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AcpTimeouts {
    /// Bound from spawn to the first stdout byte.
    pub startup: Duration,
    /// Bound for the initialize response after the first byte.
    pub initialize: Duration,
    /// Bound for session/new, session/load and session/resume.
    pub session: Duration,
    /// Bound for a cancelled turn to settle.
    pub cancel_wait: Duration,
}

impl Default for AcpTimeouts {
    fn default() -> Self {
        Self {
            startup: STARTUP_BUDGET,
            initialize: INITIALIZE_BUDGET,
            session: SESSION_BUDGET,
            cancel_wait: CANCEL_WAIT_BUDGET,
        }
    }
}

impl AcpTimeouts {
    /// Creates the production ACP deadline budgets.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the first-byte startup budget.
    #[must_use]
    pub fn with_startup(mut self, startup: Duration) -> Self {
        self.startup = startup;
        self
    }

    /// Replaces the initialize response budget.
    #[must_use]
    pub fn with_initialize(mut self, initialize: Duration) -> Self {
        self.initialize = initialize;
        self
    }

    /// Replaces the session request budget.
    #[must_use]
    pub fn with_session(mut self, session: Duration) -> Self {
        self.session = session;
        self
    }

    /// Replaces the cancel wait budget.
    #[must_use]
    pub fn with_cancel_wait(mut self, cancel_wait: Duration) -> Self {
        self.cancel_wait = cancel_wait;
        self
    }

    fn handshake_budget(&self) -> Duration {
        self.startup
            .saturating_add(self.initialize)
            .saturating_add(self.session)
            .saturating_add(HANDSHAKE_CLEANUP_MARGIN)
    }
}

#[derive(Clone, Copy)]
struct Deadlines {
    started: Instant,
    latency_started: Instant,
    timeouts: AcpTimeouts,
}

impl Deadlines {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_timeouts(AcpTimeouts::default())
    }

    fn with_timeouts(timeouts: AcpTimeouts) -> Self {
        let started = Instant::now();
        Self {
            started,
            latency_started: started,
            timeouts,
        }
    }

    fn startup_deadline(&self) -> Instant {
        self.started + self.timeouts.startup
    }

    fn total_deadline(&self) -> Instant {
        self.started + self.timeouts.handshake_budget()
    }

    fn initialize_budget(&self) -> Duration {
        self.timeouts.initialize
    }

    fn session_budget(&self) -> Duration {
        self.timeouts.session
    }

    fn mark_handshake_start(&mut self) {
        self.latency_started = Instant::now();
    }

    fn handshake_latency(&self) -> Duration {
        self.latency_started.elapsed()
    }

    fn remaining(&self, stage: HandshakeStage, bound: Duration) -> Duration {
        let deadline = match stage {
            HandshakeStage::Startup => self.startup_deadline(),
            HandshakeStage::Initialize | HandshakeStage::SessionNew => self.total_deadline(),
        };
        bound.min(deadline.saturating_duration_since(Instant::now()))
    }

    fn shutdown_request(&self) -> ReclaimRequest {
        ReclaimRequest {
            reason: crate::supervise::ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: ReclaimCoordinator::default_budget(),
        }
    }

    fn cleanup_error(&self, primary: Refused, proof: &ReclaimProof) -> Refused {
        let timed_out = Instant::now() >= self.total_deadline();
        if ensure_reclaimed(proof).is_ok() {
            let mut primary = primary;
            if timed_out {
                primary.message = format!("{}; TIMEOUT:shutdown", primary.message);
                primary.code = Refusal::Timeout;
                primary = primary.with_stage(FailureStage::Reclaim);
            }
            return primary;
        }
        let mut message = format!("{}; reclaim={:?}", primary.message, proof.class());
        if timed_out {
            message.push_str("; TIMEOUT:shutdown; reclaim not verified");
        }
        let mut classified = classify_reclaim(proof.clone(), primary);
        classified.message = message;
        classified.with_stage(FailureStage::Reclaim)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandshakeStage {
    Startup,
    Initialize,
    SessionNew,
}

impl HandshakeStage {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Initialize => "initialize",
            Self::SessionNew => "session/new",
        }
    }

    const fn code(self) -> u8 {
        match self {
            Self::Startup => 0,
            Self::Initialize => 1,
            Self::SessionNew => 2,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Initialize,
            2 => Self::SessionNew,
            _ => Self::Startup,
        }
    }
}

const UNSET_MS: u64 = u64::MAX;

struct HandshakeTrace {
    started: Instant,
    stage: AtomicU8,
    first_byte: AtomicBool,
    first_byte_watch: watch::Sender<bool>,
    startup_timed_out: AtomicBool,
    first_byte_ms: AtomicU64,
    initialize_ms: AtomicU64,
    session_new_ms: AtomicU64,
}

impl HandshakeTrace {
    fn new(started: Instant) -> Arc<Self> {
        Arc::new(Self {
            started,
            stage: AtomicU8::new(HandshakeStage::Startup.code()),
            first_byte: AtomicBool::new(false),
            first_byte_watch: watch::channel(false).0,
            startup_timed_out: AtomicBool::new(false),
            first_byte_ms: AtomicU64::new(UNSET_MS),
            initialize_ms: AtomicU64::new(UNSET_MS),
            session_new_ms: AtomicU64::new(UNSET_MS),
        })
    }

    fn stage(&self) -> HandshakeStage {
        HandshakeStage::from_code(self.stage.load(Ordering::SeqCst))
    }

    fn set_stage(&self, stage: HandshakeStage) {
        self.stage.store(stage.code(), Ordering::SeqCst);
    }

    fn mark_first_byte(&self) {
        self.record_ms(&self.first_byte_ms);
        if !self.first_byte.swap(true, Ordering::SeqCst) && self.stage() == HandshakeStage::Startup
        {
            self.set_stage(HandshakeStage::Initialize);
        }
        self.first_byte_watch.send_replace(true);
    }

    fn mark_stage(&self, stage: HandshakeStage) {
        match stage {
            HandshakeStage::Startup => self.record_ms(&self.first_byte_ms),
            HandshakeStage::Initialize => self.record_ms(&self.initialize_ms),
            HandshakeStage::SessionNew => self.record_ms(&self.session_new_ms),
        }
    }

    fn record_ms(&self, slot: &AtomicU64) {
        let _ = slot.compare_exchange(
            UNSET_MS,
            self.started
                .elapsed()
                .as_millis()
                .try_into()
                .unwrap_or(UNSET_MS - 1),
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }

    fn summary(&self) -> String {
        let stamp = |value: u64| {
            if value == UNSET_MS {
                "none".to_owned()
            } else {
                format!("{value}ms")
            }
        };
        format!(
            "first_byte_ms={} initialize_ms={} session_new_ms={} total_ms={}ms",
            stamp(self.first_byte_ms.load(Ordering::SeqCst)),
            stamp(self.initialize_ms.load(Ordering::SeqCst)),
            stamp(self.session_new_ms.load(Ordering::SeqCst)),
            self.started.elapsed().as_millis(),
        )
    }

    fn timeout(&self, stage: HandshakeStage) -> Refused {
        refused(
            Refusal::Timeout,
            format!(
                "ACP handshake timed out during {} ({})",
                stage.as_str(),
                self.summary()
            ),
        )
        .with_stage(stage.failure_stage())
    }

    fn mark_startup_timeout(&self) {
        self.startup_timed_out.store(true, Ordering::SeqCst);
    }

    fn startup_timed_out(&self) -> bool {
        self.startup_timed_out.load(Ordering::SeqCst)
    }

    fn classify_error(&self, error: AcpError) -> Refused {
        if self.startup_timed_out() {
            self.timeout(HandshakeStage::Startup)
        } else {
            map_acp_error(error).with_default_stage(self.stage().failure_stage())
        }
    }
}

impl HandshakeStage {
    const fn failure_stage(self) -> FailureStage {
        match self {
            Self::Startup => FailureStage::Startup,
            Self::Initialize => FailureStage::Initialize,
            Self::SessionNew => FailureStage::SessionNew,
        }
    }
}

struct FirstByteReader {
    inner: ChildStdout,
    trace: Arc<HandshakeTrace>,
    startup: Option<Pin<Box<tokio::time::Sleep>>>,
    line_bytes: usize,
}

impl FirstByteReader {
    fn with_startup(inner: ChildStdout, trace: Arc<HandshakeTrace>, startup: Instant) -> Self {
        Self {
            inner,
            trace,
            startup: Some(Box::pin(tokio::time::sleep_until(startup.into()))),
            line_bytes: 0,
        }
    }
}

impl AsyncRead for FirstByteReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.line_bytes > MAX_ACP_LINE_BYTES {
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ACP stdout line exceeded bound",
            )));
        }
        if let Some(startup) = self.startup.as_mut()
            && startup.as_mut().poll(cx).is_ready()
        {
            self.trace.mark_startup_timeout();
            return Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "ACP first byte exceeded startup bound",
            )));
        }
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(poll, Poll::Ready(Ok(()))) && buf.filled().len() == before {
            self.startup = None;
            self.trace.startup_timed_out.store(false, Ordering::SeqCst);
        }
        if let Poll::Ready(Ok(())) = &poll
            && buf.filled().len() > before
        {
            self.trace.mark_first_byte();
            self.startup = None;
            for &byte in &buf.filled()[before..] {
                if byte == b'\n' {
                    self.line_bytes = 0;
                } else {
                    self.line_bytes += 1;
                    if self.line_bytes > MAX_ACP_LINE_BYTES {
                        return Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "ACP stdout line exceeded bound",
                        )));
                    }
                }
            }
        }
        poll
    }
}

/// Bounds the initialize request budget from the first byte, so a silent peer is
/// classified by the startup first-byte bound rather than preempting it.
async fn await_initialize_response<T>(
    trace: &HandshakeTrace,
    budget: impl FnOnce() -> Duration,
    response: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(response);
    if !trace.first_byte.load(Ordering::SeqCst) {
        let mut seen = trace.first_byte_watch.subscribe();
        let early = tokio::select! {
            biased;
            result = &mut response => Some(result),
            _ = seen.wait_for(|seen| *seen) => None,
        };
        if let Some(result) = early {
            return Some(result);
        }
    }
    tokio::time::timeout(budget(), &mut response).await.ok()
}

async fn wait_handshake<T>(
    ready_rx: &mut oneshot::Receiver<Result<T, Refused>>,
    trace: &HandshakeTrace,
    deadlines: &Deadlines,
) -> Result<T, Refused> {
    match tokio::time::timeout_at(deadlines.total_deadline().into(), ready_rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => {
            if trace.startup_timed_out() {
                Err(trace.timeout(HandshakeStage::Startup))
            } else {
                Err(refused(
                    Refusal::ProtocolError,
                    "ACP connection ended during handshake",
                )
                .with_stage(trace.stage().failure_stage()))
            }
        }
        Err(_) => Err(trace.timeout(trace.stage())),
    }
}

async fn observe_leader_exit(
    tree: &mut ProcessTree,
    deadlines: &Deadlines,
    wait_for_exit: bool,
) -> Option<std::process::ExitStatus> {
    if !wait_for_exit {
        return match tree.leader() {
            LeaderState::Exited(status) => Some(status),
            LeaderState::Alive | LeaderState::AlreadyReaped | LeaderState::ObservationFailed => {
                None
            }
        };
    }
    let deadline = deadlines
        .total_deadline()
        .min(Instant::now() + EXIT_OBSERVATION_BUDGET);
    loop {
        match tree.leader() {
            LeaderState::Exited(status) => return Some(status),
            LeaderState::Alive => {}
            LeaderState::AlreadyReaped | LeaderState::ObservationFailed => return None,
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(Duration::from_millis(5))).await;
    }
}

/// Capabilities this driver can prove before a session is opened.
fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        mcp_injection: true,
        resume: true,
    }
}

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::Supported,
        mcp_injection: CapabilitySupport::Supported,
        resume: CapabilitySupport::Supported,
    }
}

fn refused(code: Refusal, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
        source: None,
        prompt_dispatched: false,
    }
}

fn map_acp_error(error: AcpError) -> Refused {
    let protocol_code = i64::from(i32::from(error.code));
    if error.code == ErrorCode::AUTH_REQUIRED {
        return refused(Refusal::HostAuthUnavailable, HOST_AUTH_UNAVAILABLE_MESSAGE)
            .with_stage(FailureStage::AuthCheck)
            .with_protocol_code(protocol_code);
    }
    if error.code == ErrorCode::REQUEST_CANCELLED {
        return refused(Refusal::Cancelled, "ACP peer returned an error")
            .with_stage(FailureStage::Cancel)
            .with_protocol_code(protocol_code);
    }
    // Peer text is classified and summarized only when it maps to an
    // actionable refusal, so unclassified peer text never reaches callers.
    upstream_refusal(
        Refusal::ProtocolError,
        "ACP peer returned an error",
        &acp_error_detail(&error),
    )
    .with_protocol_code(protocol_code)
}

fn acp_error_detail(error: &AcpError) -> String {
    let mut parts = Vec::new();
    if !error.message.is_empty() {
        parts.push(error.message.clone());
    }
    if let Some(data) = &error.data {
        match data {
            serde_json::Value::Null => {}
            serde_json::Value::String(text) => {
                if !text.is_empty() {
                    parts.push(text.clone());
                }
            }
            other => parts.push(other.to_string()),
        }
    }
    parts.join(" ")
}

fn map_session_load_error(error: AcpError) -> Refused {
    let protocol_code = i64::from(i32::from(error.code));
    if error.code == ErrorCode::AUTH_REQUIRED {
        map_acp_error(error)
    } else {
        refused(
            Refusal::CapabilityUnproven,
            "ACP peer rejected session/load",
        )
        .with_stage(FailureStage::SessionNew)
        .with_protocol_code(protocol_code)
    }
}

fn map_session_resume_error(error: AcpError) -> Refused {
    let protocol_code = i64::from(i32::from(error.code));
    if error.code == ErrorCode::AUTH_REQUIRED {
        map_acp_error(error)
    } else {
        refused(
            Refusal::CapabilityUnproven,
            "ACP peer rejected session/resume",
        )
        .with_stage(FailureStage::SessionNew)
        .with_protocol_code(protocol_code)
    }
}

fn find_model_config_option(
    config_options: Option<&[SessionConfigOption]>,
) -> Option<&SessionConfigOption> {
    config_options?.iter().find(|option| {
        matches!(option.kind, SessionConfigKind::Select(_))
            && (option.category == Some(SessionConfigOptionCategory::Model)
                || (option.category.is_none() && option.id.0.as_ref() == "model"))
    })
}

fn find_thought_level_config_option(
    config_options: Option<&[SessionConfigOption]>,
) -> Option<&SessionConfigOption> {
    config_options?.iter().find(|option| {
        matches!(option.kind, SessionConfigKind::Select(_))
            && (option.category == Some(SessionConfigOptionCategory::ThoughtLevel)
                || (option.category.is_none() && option.id.0.as_ref() == "thought_level"))
    })
}

/// Extracts advertised models and the selected model from session config options.
fn parse_model_config_options(
    config_options: Option<&[SessionConfigOption]>,
) -> (Vec<ModelInfo>, Option<ModelInfo>) {
    let Some(option) = find_model_config_option(config_options) else {
        return (Vec::new(), None);
    };
    let SessionConfigKind::Select(select) = &option.kind else {
        return (Vec::new(), None);
    };
    let current_value = select.current_value.0.as_ref();
    let mut models = Vec::new();
    let mut current = None;
    let mut push = |value: &str, name: &str, description: Option<&str>| {
        let is_current = value == current_value;
        let model = ModelInfo::new(value, None, None)
            .with_display_name(Some(name.to_owned()))
            .with_description(description.map(str::to_owned))
            .with_is_default(is_current);
        if is_current {
            current = Some(model.clone());
        }
        models.push(model);
    };
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(options) => {
            for entry in options {
                push(
                    entry.value.0.as_ref(),
                    &entry.name,
                    entry.description.as_deref(),
                );
            }
        }
        SessionConfigSelectOptions::Grouped(groups) => {
            for group in groups {
                for entry in &group.options {
                    push(
                        entry.value.0.as_ref(),
                        &entry.name,
                        entry.description.as_deref(),
                    );
                }
            }
        }
        _ => {}
    }
    if current.is_none() && !current_value.is_empty() {
        current = Some(ModelInfo::new(current_value, None, None).with_is_default(true));
    }
    (models, current)
}

async fn apply_session_config_option(
    connection: &ConnectionTo<Agent>,
    trace: &HandshakeTrace,
    deadlines: &Deadlines,
    session_id: &SessionId,
    config_options: &mut Option<Vec<SessionConfigOption>>,
    option_id: SessionConfigId,
    value: &str,
) -> Result<(), Refused> {
    let request = SetSessionConfigOptionRequest::new(session_id.clone(), option_id.clone(), value);
    let response = tokio::time::timeout(
        deadlines.remaining(HandshakeStage::SessionNew, deadlines.session_budget()),
        connection.send_request(request).block_task(),
    )
    .await
    .map_err(|_| trace.timeout(HandshakeStage::SessionNew))?
    .map_err(|error| trace.classify_error(error))?;
    if !response.config_options.is_empty() {
        *config_options = Some(response.config_options);
    } else if let Some(options) = config_options.as_mut()
        && let Some(option) = options.iter_mut().find(|option| option.id == option_id)
        && let SessionConfigKind::Select(select) = &mut option.kind
    {
        select.current_value = SessionConfigValueId::new(value);
    }
    Ok(())
}

fn is_refinable_exit_refusal(code: Refusal) -> bool {
    matches!(
        code,
        Refusal::Timeout | Refusal::ProtocolError | Refusal::ProbeFailed
    )
}

fn refine_process_exit_refusal(
    refusal: Refused,
    status: std::process::ExitStatus,
    startup_timed_out: bool,
) -> Refused {
    let observed_exit = refusal.exit_code();
    let observed_protocol = refusal.protocol_code();
    let exit_code = status.code().or(observed_exit);
    let stage = refusal.stage().unwrap_or(FailureStage::Startup);
    let refined = if is_refinable_exit_refusal(refusal.code) && !status.success() {
        Some(refused(Refusal::ProbeFailed, "ACP process exited unsuccessfully").with_stage(stage))
    } else if refusal.code == Refusal::Timeout && !startup_timed_out {
        Some(
            refused(
                Refusal::ProtocolError,
                "ACP process closed before handshake completed",
            )
            .with_stage(stage),
        )
    } else {
        None
    };
    let mut refusal = match refined {
        Some(refined) => refined,
        None => refusal,
    };
    if let Some(code) = exit_code {
        refusal = refusal.with_exit_code(code);
    }
    if let Some(code) = observed_protocol {
        refusal = refusal.with_protocol_code(code);
    }
    refusal
}

fn file_uri(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut uri = String::from("file://");
    if !normalized.starts_with('/') {
        uri.push('/');
    }
    for byte in normalized.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'/'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            );
        if keep {
            uri.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri
}

async fn acp_content_blocks(
    content: Vec<crate::ContentBlock>,
    prompt: &PromptCapabilities,
) -> Result<Vec<ContentBlock>, Refused> {
    let mut blocks = Vec::with_capacity(content.len());
    for block in content {
        let mapped = match block {
            crate::ContentBlock::Text { text } => ContentBlock::Text(TextContent::new(text)),
            crate::ContentBlock::ImageBase64 { media_type, data } => {
                if !prompt.image {
                    return Err(refused(
                        Refusal::Unsupported,
                        "ACP agent does not advertise image prompts",
                    ));
                }
                ContentBlock::Image(ImageContent::new(data, media_type))
            }
            crate::ContentBlock::ImagePath { path } => {
                if !prompt.image {
                    return Err(refused(
                        Refusal::Unsupported,
                        "ACP agent does not advertise image prompts",
                    ));
                }
                let (media_type, data) = crate::contracts::load_image_block_async(&path).await?;
                ContentBlock::Image(ImageContent::new(data, media_type))
            }
            crate::ContentBlock::FileRef { path, mime_type } => {
                let name = Path::new(&path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("file")
                    .to_owned();
                let link = ResourceLink::new(name, file_uri(&path));
                let link = match mime_type {
                    Some(mime_type) => link.mime_type(Some(mime_type)),
                    None => link,
                };
                ContentBlock::ResourceLink(link)
            }
        };
        blocks.push(mapped);
    }
    Ok(blocks)
}

fn observed_from_agent(capabilities: &AgentCapabilities) -> Capabilities {
    // v1 requires stdio MCP transport and advertises resume via either
    // `sessionCapabilities.resume` or legacy `loadSession`.
    let _ = (
        &capabilities.prompt_capabilities,
        &capabilities.mcp_capabilities,
    );
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        mcp_injection: true,
        resume: capabilities.load_session || capabilities.session_capabilities.resume.is_some(),
    }
}

fn support_from_agent(capabilities: &AgentCapabilities) -> CapabilitySupportSet {
    let support = support_levels().narrowed(&observed_from_agent(capabilities));
    if capabilities.load_session || capabilities.session_capabilities.resume.is_some() {
        support
    } else {
        support.with("resume", CapabilitySupport::ProtocolUnsupported)
    }
}

fn map_mcp_servers(
    servers: Vec<crate::McpServer>,
    capabilities: &AgentCapabilities,
    session_env: &[(String, String)],
) -> Result<Vec<AcpMcpServer>, Refused> {
    let mut mapped = Vec::with_capacity(servers.len());
    for server in servers {
        let transport = match server.transport {
            crate::McpTransport::Stdio {
                command,
                args,
                env_keys,
            } => {
                let env = env_keys
                    .into_iter()
                    .filter_map(|key| {
                        crate::contracts::mcp_env_value(session_env, &key)
                            .map(|value| EnvVariable::new(key, value))
                    })
                    .collect();
                AcpMcpServer::Stdio(
                    McpServerStdio::new(server.name, command)
                        .args(args)
                        .env(env),
                )
            }
            crate::McpTransport::Http {
                url,
                header_env_keys,
            } => {
                if !capabilities.mcp_capabilities.http {
                    return Err(refused(
                        Refusal::Unsupported,
                        "ACP peer does not advertise HTTP MCP transport",
                    )
                    .with_stage(FailureStage::SessionNew));
                }
                let headers = crate::contracts::resolve_mcp_headers(&header_env_keys, session_env)
                    .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?
                    .into_iter()
                    .map(|(name, value)| HttpHeader::new(name, value))
                    .collect();
                AcpMcpServer::Http(McpServerHttp::new(server.name, url).headers(headers))
            }
            crate::McpTransport::Sse {
                url,
                header_env_keys,
            } => {
                if !capabilities.mcp_capabilities.sse {
                    return Err(refused(
                        Refusal::Unsupported,
                        "ACP peer does not advertise SSE MCP transport",
                    )
                    .with_stage(FailureStage::SessionNew));
                }
                let headers = crate::contracts::resolve_mcp_headers(&header_env_keys, session_env)
                    .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?
                    .into_iter()
                    .map(|(name, value)| HttpHeader::new(name, value))
                    .collect();
                AcpMcpServer::Sse(McpServerSse::new(server.name, url).headers(headers))
            }
        };
        mapped.push(transport);
    }
    Ok(mapped)
}

fn map_stop(reason: AcpStopReason) -> Result<StopReason, Refused> {
    match reason {
        AcpStopReason::EndTurn => Ok(StopReason::EndTurn),
        AcpStopReason::MaxTurnRequests => Ok(StopReason::MaxTurns),
        AcpStopReason::Cancelled => Ok(StopReason::Cancelled),
        _ => Err(Refusal::Unsupported.into()),
    }
}

fn content_text(content: &ContentBlock) -> Option<String> {
    match content {
        ContentBlock::Text(text) => Some(text.text.clone()),
        _ => None,
    }
}

fn tool_update_output(update: &ToolCallUpdate) -> String {
    if let Some(output) = &update.fields.raw_output {
        return output.to_string();
    }
    if let Some(content) = &update.fields.content {
        let joined = content
            .iter()
            .filter_map(|entry| match entry {
                ToolCallContent::Content(content) => content_text(&content.content),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");
        if !joined.is_empty() {
            return joined;
        }
        if let Some(terminal) = content.iter().find_map(|entry| match entry {
            ToolCallContent::Terminal(terminal) => Some(terminal.terminal_id.0.to_string()),
            _ => None,
        }) {
            return terminal;
        }
    }
    String::new()
}

fn map_tool_status(status: Option<AcpToolCallStatus>) -> Option<ToolCallStatus> {
    match status? {
        AcpToolCallStatus::Pending => Some(ToolCallStatus::Pending),
        AcpToolCallStatus::InProgress => Some(ToolCallStatus::Running),
        AcpToolCallStatus::Completed => Some(ToolCallStatus::Completed),
        AcpToolCallStatus::Failed => Some(ToolCallStatus::Failed),
        _ => None,
    }
}

fn tool_update_exit_code(update: &ToolCallUpdate) -> Option<i32> {
    let raw = update.fields.raw_output.as_ref()?.as_object()?;
    ["exit_code", "exitCode"].iter().find_map(|key| {
        raw.get(*key)
            .and_then(serde_json::Value::as_i64)
            .and_then(|code| i32::try_from(code).ok())
    })
}

fn tool_update_diff(update: &ToolCallUpdate) -> Option<String> {
    let content = update.fields.content.as_ref()?;
    let mut diffs = String::new();
    for entry in content {
        if let ToolCallContent::Diff(diff) = entry {
            diffs.push_str(&format!(
                "--- {}\n+++ {}\n",
                diff.path.display(),
                diff.path.display()
            ));
            if let Some(old) = &diff.old_text {
                for line in old.lines() {
                    diffs.push('-');
                    diffs.push_str(line);
                    diffs.push('\n');
                }
            }
            for line in diff.new_text.lines() {
                diffs.push('+');
                diffs.push_str(line);
                diffs.push('\n');
            }
        }
    }
    (!diffs.is_empty()).then_some(diffs)
}

fn map_tool_call_update(update: &ToolCallUpdate) -> TurnFrame {
    let status = map_tool_status(update.fields.status);
    let is_error = match status {
        Some(ToolCallStatus::Failed) => Some(true),
        Some(ToolCallStatus::Completed) => Some(false),
        _ => None,
    };
    TurnFrame::ToolCallUpdate {
        id: update.tool_call_id.0.to_string(),
        output: tool_update_output(update),
        status,
        is_error,
        exit_code: tool_update_exit_code(update),
        diff: tool_update_diff(update),
    }
}

fn map_update(update: &SessionUpdate) -> Option<TurnFrame> {
    match update {
        SessionUpdate::AgentMessageChunk(chunk) => {
            content_text(&chunk.content).map(|delta| TurnFrame::Text { delta })
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            content_text(&chunk.content).map(|delta| TurnFrame::Thought { delta })
        }
        SessionUpdate::ToolCall(call) => Some(TurnFrame::ToolCall {
            id: call.tool_call_id.0.to_string(),
            name: call.name.clone().unwrap_or_else(|| call.title.clone()),
            input: call.raw_input.clone().unwrap_or_default(),
        }),
        SessionUpdate::ToolCallUpdate(update) => Some(map_tool_call_update(update)),
        SessionUpdate::Plan(plan) => Some(TurnFrame::Plan {
            text: plan
                .entries
                .iter()
                .map(|entry| entry.content.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        }),
        _ => None,
    }
}

enum TurnEvent {
    Frame(TurnFrame),
    Done(Result<TurnOutcome, Refused>),
}

const REPLAY_FRAME_LIMIT: usize = 256;

#[derive(Default)]
struct ModelSnapshot {
    advertised: Vec<ModelInfo>,
    current: Option<ModelInfo>,
    config_options: Option<Vec<SessionConfigOption>>,
}

struct SessionShared {
    session: Mutex<Option<SessionId>>,
    turn: Mutex<Option<(u64, mpsc::Sender<TurnEvent>)>>,
    /// Serializes frame and `Done` enqueueing so a frame never follows `Done`.
    enqueue: tokio::sync::Mutex<()>,
    /// Serializes in-place model switches with turn admission.
    switch: tokio::sync::Mutex<()>,
    next_turn: AtomicU64,
    active: watch::Sender<bool>,
    closed_watch: watch::Sender<bool>,
    /// Monotonic counter bumped on every cancel or dropped turn so synchronous
    /// `TurnGuard::drop` cannot drop a wakeup with a `true -> false` pulse.
    cancel_epoch: watch::Sender<u64>,
    cancel_requested: AtomicBool,
    /// Set when an active turn is dropped before settling so a subsequent
    /// `close()` still reports `ReclaimReason::Cancelled` /
    /// `AbortObservation::Requested` even if `TurnGuard::drop` ran first.
    cancel_unsettled: AtomicBool,
    models: Mutex<ModelSnapshot>,
    /// Set while `session/load` is in flight so replayed history is retained.
    replaying: AtomicBool,
    /// Bounded buffer of frames replayed by `session/load`.
    replay: Mutex<Vec<TurnFrame>>,
    /// Latest context-window and cost usage reported during a turn.
    usage: Mutex<Option<Usage>>,
}

fn map_notification(
    notification: &SessionNotification,
    shared: &SessionShared,
) -> Option<TurnFrame> {
    let expected = shared.session.lock().ok()?.clone()?;
    if notification.session_id != expected {
        return None;
    }
    if let SessionUpdate::UsageUpdate(update) = &notification.update {
        let usage = Usage {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
            cost_usd: update
                .cost
                .as_ref()
                .filter(|cost| cost.currency.eq_ignore_ascii_case("USD"))
                .map(|cost| cost.amount),
            context_window_used: Some(update.used),
            context_window_size: Some(update.size),
        };
        *shared
            .usage
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(usage);
        return Some(TurnFrame::Usage {
            usage: UsageFrame::from(usage),
        });
    }
    if let SessionUpdate::ConfigOptionUpdate(update) = &notification.update {
        let (advertised, current) = parse_model_config_options(Some(&update.config_options));
        *shared
            .models
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = ModelSnapshot {
            advertised,
            current,
            config_options: Some(update.config_options.clone()),
        };
    }
    map_update(&notification.update)
}

async fn route_notification(notification: SessionNotification, shared: &SessionShared) {
    let Some(frame) = map_notification(&notification, shared) else {
        return;
    };
    let pending = {
        let _enqueue = shared.enqueue.lock().await;
        let turn = shared
            .turn
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map(|(id, tx)| (*id, tx.clone()));
        let Some((turn_id, tx)) = turn else {
            if shared.replaying.load(Ordering::SeqCst) {
                let mut replay = shared
                    .replay
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if replay.len() < REPLAY_FRAME_LIMIT {
                    replay.push(frame);
                }
            }
            return;
        };
        let full = match tx.try_reserve() {
            Ok(permit) => {
                permit.send(TurnEvent::Frame(frame));
                return;
            }
            Err(mpsc::error::TrySendError::Full(())) => true,
            Err(mpsc::error::TrySendError::Closed(())) => false,
        };
        if !full {
            return;
        }
        (turn_id, tx)
    };
    let (turn_id, tx) = pending;
    // Backpressure wait stays outside the enqueue lock; finish_turn can clear
    // the turn slot while we wait, so re-check turn activity before sending.
    let Ok(permit) = tx.reserve().await else {
        return;
    };
    let _enqueue = shared.enqueue.lock().await;
    let same_turn = shared
        .turn
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .is_some_and(|(id, active_tx)| *id == turn_id && active_tx.same_channel(&tx));
    if same_turn {
        permit.send(TurnEvent::Frame(frame));
    }
}

/// Clears the turn slot and publishes the turn outcome under the enqueue lock,
/// so a routed frame is either enqueued before `Done` or dropped after finish.
async fn finish_turn(
    shared: &SessionShared,
    turn_id: u64,
    tx: &mpsc::Sender<TurnEvent>,
    result: Result<TurnOutcome, Refused>,
) {
    let _enqueue = shared.enqueue.lock().await;
    {
        let mut slot = shared
            .turn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if slot.as_ref().is_some_and(|(id, _)| *id == turn_id) {
            *slot = None;
            shared.active.send_replace(false);
            shared.cancel_requested.store(false, Ordering::Release);
        }
    }
    let _ = tx.send(TurnEvent::Done(result)).await;
}

#[allow(clippy::too_many_arguments)]
async fn spawn_acp(
    supervisor: &Supervisor,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    profile: SessionProfile,
    binding_id: Option<&str>,
    transport: &Transport,
    env: &[(String, OsString)],
) -> Result<(ProcessTree, TreeStdio, RuntimeHandle, Option<ClientInfo>), Refused> {
    registry.revalidate(runtime)?;
    let verified = registry.resolve(runtime)?;
    let binding = verified
        .binding_matching(profile, binding_id, transport)
        .ok_or_else(|| {
            refused(Refusal::Unsupported, "runtime has no matching ACP binding")
                .with_stage(FailureStage::SessionNew)
        })?;
    let Transport::Acp { args } = &binding.transport else {
        return Err(
            refused(Refusal::Unsupported, "runtime transport is not ACP")
                .with_stage(FailureStage::SessionNew),
        );
    };
    let program = verified.canonical.clone();
    let client_info = verified.client_info.clone();
    let composed = compose_launch_args(SEALED_ARGS, SEALED_OPTIONS, args, ExtraArgPolicy::Append)
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
    let os_args: Vec<OsString> = composed.iter().map(OsString::from).collect();
    let spec = SpawnSpec {
        program: &program,
        args: &os_args,
        cwd,
        env,
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Null,
    };
    let spawned = supervisor
        .spawn(spec)
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Spawn))?;
    let (tree, stdio) = spawned.into_parts();
    Ok((tree, stdio, runtime.clone(), client_info))
}

fn approval_kind_from_tool_kind(kind: Option<&ToolKind>) -> ApprovalKind {
    match kind {
        Some(ToolKind::Execute) => ApprovalKind::CommandExecution,
        Some(ToolKind::Edit | ToolKind::Delete | ToolKind::Move) => ApprovalKind::FileChange,
        _ => ApprovalKind::ToolCall,
    }
}

fn acp_approval_request(request: &RequestPermissionRequest) -> ApprovalRequest {
    let fields = &request.tool_call.fields;
    let title = fields
        .title
        .clone()
        .or_else(|| fields.name.clone())
        .unwrap_or_else(|| "ACP permission request".to_owned());
    let options = request
        .options
        .iter()
        .map(|option| {
            let decision = match option.kind {
                PermissionOptionKind::AllowOnce => ApprovalDecision::AllowOnce,
                PermissionOptionKind::AllowAlways => ApprovalDecision::AllowAlways,
                PermissionOptionKind::RejectOnce => ApprovalDecision::DenyOnce,
                PermissionOptionKind::RejectAlways => ApprovalDecision::DenyAlways,
                _ => ApprovalDecision::DenyOnce,
            };
            ApprovalOption::new(
                option.option_id.0.as_ref().to_owned(),
                option.name.clone(),
                decision,
            )
        })
        .collect();
    ApprovalRequest::new(
        request.tool_call.tool_call_id.0.as_ref().to_owned(),
        approval_kind_from_tool_kind(fields.kind.as_ref()),
        title,
    )
    .with_detail(fields.raw_input.clone())
    .with_options(options)
}

fn acp_select(
    request: &RequestPermissionRequest,
    kind: PermissionOptionKind,
) -> Option<RequestPermissionResponse> {
    request
        .options
        .iter()
        .find(|option| option.kind == kind)
        .map(|option| {
            RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                SelectedPermissionOutcome::new(option.option_id.clone()),
            ))
        })
}

fn acp_cancelled() -> RequestPermissionResponse {
    RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)
}

fn acp_denied(request: &RequestPermissionRequest) -> RequestPermissionResponse {
    acp_select(request, PermissionOptionKind::RejectOnce)
        .or_else(|| acp_select(request, PermissionOptionKind::RejectAlways))
        .unwrap_or_else(acp_cancelled)
}

fn acp_response_for_decision(
    request: &RequestPermissionRequest,
    decision: ApprovalDecision,
) -> RequestPermissionResponse {
    match decision {
        ApprovalDecision::AllowOnce => acp_select(request, PermissionOptionKind::AllowOnce)
            .unwrap_or_else(|| acp_denied(request)),
        ApprovalDecision::AllowAlways => acp_select(request, PermissionOptionKind::AllowAlways)
            .or_else(|| acp_select(request, PermissionOptionKind::AllowOnce))
            .unwrap_or_else(|| acp_denied(request)),
        ApprovalDecision::DenyOnce => acp_select(request, PermissionOptionKind::RejectOnce)
            .or_else(|| acp_select(request, PermissionOptionKind::RejectAlways))
            .unwrap_or_else(acp_cancelled),
        ApprovalDecision::DenyAlways => acp_select(request, PermissionOptionKind::RejectAlways)
            .or_else(|| acp_select(request, PermissionOptionKind::RejectOnce))
            .unwrap_or_else(acp_cancelled),
        ApprovalDecision::Cancel => acp_cancelled(),
        ApprovalDecision::UserInput { .. } => acp_denied(request),
    }
}

async fn interactive_permission_response(
    request: &RequestPermissionRequest,
    handler: Option<&dyn ApprovalHandler>,
    shared: &SessionShared,
    timeout: Duration,
) -> Result<RequestPermissionResponse, Refused> {
    let Some(handler) = handler else {
        return Ok(acp_denied(request));
    };
    let mut closed = shared.closed_watch.subscribe();
    if *closed.borrow() {
        return Ok(acp_cancelled());
    }
    let mut cancelled = shared.cancel_epoch.subscribe();
    let start_epoch = *cancelled.borrow_and_update();
    if shared.cancel_requested.load(Ordering::Acquire) {
        return Ok(acp_cancelled());
    }
    tokio::select! {
        biased;
        result = closed.wait_for(|is_closed| *is_closed) => {
            let _ = result;
            Ok(acp_cancelled())
        }
        result = cancelled.wait_for(|epoch| *epoch != start_epoch) => {
            let _ = result;
            Ok(acp_cancelled())
        }
        result = tokio::time::timeout(timeout, handler.approve(acp_approval_request(request))) => {
            match result {
                Ok(Ok(decision)) => Ok(acp_response_for_decision(request, decision)),
                Ok(Err(refusal)) => Err(refusal.with_default_stage(FailureStage::Approval)),
                Err(_) => Ok(acp_denied(request)),
            }
        }
    }
}

fn initialize_request(client_info: Option<&ClientInfo>) -> InitializeRequest {
    let request = InitializeRequest::new(ProtocolVersion::V1);
    match client_info {
        Some(info) => {
            request.client_info(Implementation::new(info.name.clone(), info.version.clone()))
        }
        None => request,
    }
}

/// The ACP driver implementing the foundation driver contract.
#[derive(Debug, Default, Clone, Copy)]
pub struct AcpDriver {
    supervisor: Supervisor,
    timeouts: AcpTimeouts,
}

impl AcpDriver {
    /// Creates an ACP driver backed by the host supervisor.
    #[must_use]
    pub fn new() -> Self {
        Self {
            supervisor: Supervisor::new(),
            timeouts: AcpTimeouts::default(),
        }
    }

    /// Creates an ACP driver with explicit deadline budgets.
    #[must_use]
    pub fn with_timeouts(timeouts: AcpTimeouts) -> Self {
        Self {
            supervisor: Supervisor::new(),
            timeouts,
        }
    }

    /// Opens the concrete ACP session behind [`Driver::open`].
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when the runtime cannot be resolved, spawned or handshaken.
    async fn open_session(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<AcpSession, Refused> {
        let deadlines = Deadlines::with_timeouts(self.timeouts);
        let env_overlay = crate::supervise::env::spawn_overlay(&options.env);
        let (mut tree, stdio, runtime_handle, client_info) = spawn_acp(
            &self.supervisor,
            runtime,
            registry,
            &options.cwd,
            options.profile,
            options.binding.as_deref(),
            &self.transport(),
            &env_overlay,
        )
        .await?;

        let active = watch::channel(false).0;
        let closed_watch = watch::channel(false).0;
        let cancel_epoch = watch::channel(0_u64).0;
        let shared = Arc::new(SessionShared {
            session: Mutex::new(None),
            turn: Mutex::new(None),
            enqueue: tokio::sync::Mutex::new(()),
            switch: tokio::sync::Mutex::new(()),
            next_turn: AtomicU64::new(0),
            active: active.clone(),
            closed_watch,
            cancel_epoch,
            cancel_requested: AtomicBool::new(false),
            cancel_unsettled: AtomicBool::new(false),
            models: Mutex::new(ModelSnapshot::default()),
            replaying: AtomicBool::new(false),
            replay: Mutex::new(Vec::new()),
            usage: Mutex::new(None),
        });
        let trace = HandshakeTrace::new(deadlines.started);
        let (ready_tx, mut ready_rx) = oneshot::channel::<
            Result<
                (
                    ConnectionTo<Agent>,
                    SessionId,
                    Capabilities,
                    PromptCapabilities,
                ),
                Refused,
            >,
        >();

        let mode = options.permission_mode;
        let approval_handler = options.approval_handler;
        let approval_timeout = match options.timeout {
            Some(timeout) => timeout.min(self.timeouts.session),
            None => self.timeouts.session,
        };
        let instructions = options.instructions;
        let cwd = options.cwd.clone();
        let resume = options.resume;
        let model = options.model;
        let reasoning_effort = options.reasoning_effort.clone().or_else(|| {
            model
                .as_ref()
                .and_then(|selection| selection.reasoning_effort.clone())
        });
        let requested_mcp = options.mcp_servers;
        let session_env = options.env;
        let notify_shared = shared.clone();
        let permission_shared = shared.clone();
        let init_shared = shared.clone();
        let task_trace = trace.clone();
        let builder = Client
            .v1()
            .name("agents-hub")
            .on_receive_notification(
                async move |notification: SessionNotification, _cx| {
                    route_notification(notification, &notify_shared).await;
                    Ok(())
                },
                on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _cx| {
                    let response = if mode == PermissionMode::Interactive {
                        match interactive_permission_response(
                            &request,
                            approval_handler.as_deref(),
                            &permission_shared,
                            approval_timeout,
                        )
                        .await
                        {
                            Ok(response) => response,
                            Err(refusal) => {
                                return responder.respond_with_error(AcpError::new(
                                    agent_client_protocol::ErrorCode::INTERNAL_ERROR,
                                    refusal
                                        .stage()
                                        .map_or("approval handler refused".to_owned(), |stage| {
                                            format!("approval handler refused at {stage}")
                                        }),
                                ));
                            }
                        }
                    } else {
                        permission_response(&request, mode)
                    };
                    responder.respond(response)
                },
                on_receive_request!(),
            );
        let transport = ByteStreams::new(
            stdio.stdin.compat_write(),
            FirstByteReader::with_startup(
                stdio.stdout,
                trace.clone(),
                deadlines.startup_deadline(),
            )
            .compat(),
        );
        let join = tokio::spawn(async move {
            let result = builder
                .connect_with(transport, |connection: ConnectionTo<Agent>| async move {
                    let init = match await_initialize_response(
                        &task_trace,
                        || {
                            deadlines.remaining(
                                HandshakeStage::Initialize,
                                deadlines.initialize_budget(),
                            )
                        },
                        connection
                            .send_request(initialize_request(client_info.as_ref()))
                            .block_task(),
                    )
                    .await
                    {
                        Some(Ok(response)) => response,
                        Some(Err(error)) => {
                            let _ = ready_tx.send(Err(task_trace.classify_error(error)));
                            return Ok(());
                        }
                        None => {
                            let _ =
                                ready_tx.send(Err(task_trace.timeout(HandshakeStage::Initialize)));
                            return Ok(());
                        }
                    };
                    task_trace.mark_stage(HandshakeStage::Initialize);
                    let system_prompt = match instructions.as_deref() {
                        Some(text) => {
                            if init
                                .agent_capabilities
                                .session_capabilities
                                .system_prompt
                                .is_none()
                            {
                                let _ = ready_tx.send(Err(refused(
                                    Refusal::Unsupported,
                                    "ACP agent does not advertise systemPrompt",
                                )
                                .with_stage(FailureStage::Initialize)));
                                return Ok(());
                            }
                            Some(SystemPrompt::new(vec![ContentBlock::Text(
                                TextContent::new(text.to_owned()),
                            )]))
                        }
                        None => None,
                    };
                    let support = support_from_agent(&init.agent_capabilities);
                    let negotiated = support.to_capabilities();
                    let prompt_capabilities = init.agent_capabilities.prompt_capabilities.clone();
                    let supports_resume = init
                        .agent_capabilities
                        .session_capabilities
                        .resume
                        .is_some();
                    let supports_load = init.agent_capabilities.load_session;
                    if resume.is_some() && !supports_resume && !supports_load {
                        let _ = ready_tx.send(Err(refused(
                            Refusal::Unsupported,
                            "ACP peer does not advertise session/resume or session/load",
                        )
                        .with_stage(FailureStage::SessionNew)));
                        return Ok(());
                    }
                    let mcp_servers = match map_mcp_servers(
                        requested_mcp,
                        &init.agent_capabilities,
                        &session_env,
                    ) {
                        Ok(servers) => servers,
                        Err(error) => {
                            let _ = ready_tx
                                .send(Err(error.with_default_stage(FailureStage::SessionNew)));
                            return Ok(());
                        }
                    };
                    task_trace.set_stage(HandshakeStage::SessionNew);
                    let (session_id, mut config_options) = if let Some(token) = resume {
                        if supports_resume {
                            let request = ResumeSessionRequest::new(token.clone(), cwd)
                                .mcp_servers(mcp_servers)
                                .system_prompt(system_prompt.clone());
                            match tokio::time::timeout(
                                deadlines.remaining(
                                    HandshakeStage::SessionNew,
                                    deadlines.session_budget(),
                                ),
                                connection.send_request(request).block_task(),
                            )
                            .await
                            {
                                Ok(Ok(response)) => {
                                    (SessionId::new(token), response.config_options)
                                }
                                Ok(Err(error)) => {
                                    let _ = ready_tx.send(Err(map_session_resume_error(error)));
                                    return Ok(());
                                }
                                Err(_) => {
                                    let _ = ready_tx
                                        .send(Err(task_trace.timeout(HandshakeStage::SessionNew)));
                                    return Ok(());
                                }
                            }
                        } else {
                            *init_shared.session.lock().expect("session slot lock") =
                                Some(SessionId::new(token.clone()));
                            init_shared.replaying.store(true, Ordering::SeqCst);
                            let request = LoadSessionRequest::new(token.clone(), cwd)
                                .mcp_servers(mcp_servers)
                                .system_prompt(system_prompt.clone());
                            let load_result = tokio::time::timeout(
                                deadlines.remaining(
                                    HandshakeStage::SessionNew,
                                    deadlines.session_budget(),
                                ),
                                connection.send_request(request).block_task(),
                            )
                            .await;
                            init_shared.replaying.store(false, Ordering::SeqCst);
                            match load_result {
                                Ok(Ok(response)) => {
                                    (SessionId::new(token), response.config_options)
                                }
                                Ok(Err(error)) => {
                                    let _ = ready_tx.send(Err(map_session_load_error(error)));
                                    return Ok(());
                                }
                                Err(_) => {
                                    let _ = ready_tx
                                        .send(Err(task_trace.timeout(HandshakeStage::SessionNew)));
                                    return Ok(());
                                }
                            }
                        }
                    } else {
                        let request = NewSessionRequest::new(cwd)
                            .mcp_servers(mcp_servers)
                            .system_prompt(system_prompt.clone());
                        match tokio::time::timeout(
                            deadlines
                                .remaining(HandshakeStage::SessionNew, deadlines.session_budget()),
                            connection.send_request(request).block_task(),
                        )
                        .await
                        {
                            Ok(Ok(response)) => (response.session_id, response.config_options),
                            Ok(Err(error)) => {
                                let _ = ready_tx.send(Err(task_trace.classify_error(error)));
                                return Ok(());
                            }
                            Err(_) => {
                                let _ = ready_tx
                                    .send(Err(task_trace.timeout(HandshakeStage::SessionNew)));
                                return Ok(());
                            }
                        }
                    };
                    if let Some(selection) = model {
                        let Some(model_option) =
                            find_model_config_option(config_options.as_deref())
                        else {
                            let _ = ready_tx.send(Err(refused(
                                Refusal::Unsupported,
                                "ACP session does not advertise a model config option",
                            )
                            .with_stage(FailureStage::SessionNew)));
                            return Ok(());
                        };
                        let model_option_id = model_option.id.clone();
                        if let Err(error) = apply_session_config_option(
                            &connection,
                            &task_trace,
                            &deadlines,
                            &session_id,
                            &mut config_options,
                            model_option_id,
                            &selection.model_id,
                        )
                        .await
                        {
                            let _ = ready_tx.send(Err(error));
                            return Ok(());
                        }
                    }
                    if let Some(effort) = &reasoning_effort {
                        let Some(thought_option) =
                            find_thought_level_config_option(config_options.as_deref())
                        else {
                            let _ = ready_tx.send(Err(refused(
                                Refusal::Unsupported,
                                "ACP session does not advertise a thought level config option",
                            )
                            .with_stage(FailureStage::SessionNew)));
                            return Ok(());
                        };
                        let thought_option_id = thought_option.id.clone();
                        if let Err(error) = apply_session_config_option(
                            &connection,
                            &task_trace,
                            &deadlines,
                            &session_id,
                            &mut config_options,
                            thought_option_id,
                            effort,
                        )
                        .await
                        {
                            let _ = ready_tx.send(Err(error));
                            return Ok(());
                        }
                    }
                    let (advertised, current) =
                        parse_model_config_options(config_options.as_deref());
                    *init_shared
                        .models
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = ModelSnapshot {
                        advertised,
                        current,
                        config_options: config_options.clone(),
                    };
                    task_trace.mark_stage(HandshakeStage::SessionNew);
                    *init_shared.session.lock().expect("session slot lock") =
                        Some(session_id.clone());
                    let _ = ready_tx.send(Ok((
                        connection.clone(),
                        session_id,
                        negotiated,
                        prompt_capabilities,
                    )));

                    connection.incoming_closed().await;
                    Ok(())
                })
                .await;
            let _ = result;
        });
        let handshake = wait_handshake(&mut ready_rx, &trace, &deadlines).await;
        match handshake {
            Ok((connection, session_id, negotiated, prompt_capabilities)) => Ok(AcpSession {
                id: SessionHandle::mint(),
                negotiated,
                prompt_capabilities,
                connection,
                session_id,
                shared,
                process: Mutex::new(Some(tree)),
                connection_task: Mutex::new(Some(join)),

                runtime: runtime_handle,
                timeouts: self.timeouts,
                closed: AtomicBool::new(false),
                reclaim: ReclaimCoordinator::new(),
                prompt_dispatched: Arc::new(AtomicBool::new(false)),
            }),
            Err(refusal) => {
                let wait_for_exit = is_refinable_exit_refusal(refusal.code);
                let refusal = match observe_leader_exit(&mut tree, &deadlines, wait_for_exit).await
                {
                    Some(status) => {
                        refine_process_exit_refusal(refusal, status, trace.startup_timed_out())
                    }
                    None => refusal,
                };

                join.abort();
                let proof = tree.reclaim(deadlines.shutdown_request()).await;
                Err(deadlines.cleanup_error(refusal, &proof))
            }
        }
    }
}

#[async_trait::async_trait]
impl Driver for AcpDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Acp { args: Vec::new() }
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

    fn supports_set_model(&self) -> bool {
        true
    }

    fn supports_model_provider(&self) -> bool {
        true
    }

    fn supports_reasoning_effort(&self) -> bool {
        true
    }

    fn supports_instructions(&self) -> bool {
        true
    }

    fn supports_session_env(&self) -> bool {
        true
    }

    fn supports_multimodal(&self) -> bool {
        true
    }

    fn advertises_session_models(&self) -> bool {
        true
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
        let mut deadlines = Deadlines::with_timeouts(self.timeouts);
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        let (mut tree, stdio, runtime_handle, client_info) = spawn_acp(
            &self.supervisor,
            runtime,
            registry,
            &cwd,
            profile,
            binding_id,
            &self.transport(),
            &[],
        )
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Startup))?;

        let mode = PermissionMode::DenyAll;
        let trace = HandshakeTrace::new(deadlines.started);
        let (ready_tx, mut ready_rx) =
            oneshot::channel::<Result<(Duration, CapabilitySupportSet), Refused>>();
        let builder = Client
            .v1()
            .name("agents-hub")
            .on_receive_notification(
                async move |_notification: SessionNotification, _cx| Ok(()),
                on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _cx| {
                    responder.respond(permission_response(&request, mode))
                },
                on_receive_request!(),
            );
        let transport = ByteStreams::new(
            stdio.stdin.compat_write(),
            FirstByteReader::with_startup(
                stdio.stdout,
                trace.clone(),
                deadlines.startup_deadline(),
            )
            .compat(),
        );
        deadlines.mark_handshake_start();
        let task_trace = trace.clone();
        let join = tokio::spawn(async move {
            let result = builder
                .connect_with(transport, |connection: ConnectionTo<Agent>| async move {
                    let outcome = match await_initialize_response(
                        &task_trace,
                        || {
                            deadlines.remaining(
                                HandshakeStage::Initialize,
                                deadlines.initialize_budget(),
                            )
                        },
                        connection
                            .send_request(initialize_request(client_info.as_ref()))
                            .block_task(),
                    )
                    .await
                    {
                        Some(Ok(init)) => {
                            task_trace.mark_stage(HandshakeStage::Initialize);
                            Ok((
                                deadlines.handshake_latency(),
                                support_from_agent(&init.agent_capabilities),
                            ))
                        }
                        Some(Err(error)) => Err(task_trace.classify_error(error)),
                        None => Err(task_trace.timeout(HandshakeStage::Initialize)),
                    };
                    let _ = ready_tx.send(outcome);
                    Ok(())
                })
                .await;
            let _ = result;
        });
        let handshake = wait_handshake(&mut ready_rx, &trace, &deadlines).await;
        let handshake = match handshake {
            Ok(value) => Ok(value),
            Err(refusal) => {
                let wait_for_exit = is_refinable_exit_refusal(refusal.code);
                match observe_leader_exit(&mut tree, &deadlines, wait_for_exit).await {
                    Some(status) => Err(refine_process_exit_refusal(
                        refusal,
                        status,
                        trace.startup_timed_out(),
                    )),
                    None => Err(refusal),
                }
            }
        };
        join.abort();
        let proof = tree.reclaim(deadlines.shutdown_request()).await;
        let handshake = match handshake {
            Ok(value) => {
                if !matches!(proof.cleanup, crate::supervise::Cleanup::Done { .. })
                    || !matches!(
                        proof.tree_exit,
                        crate::supervise::TreeExit::Gone | crate::supervise::TreeExit::ZombiesOnly
                    )
                {
                    Err(deadlines.cleanup_error(
                        refused(
                            Refusal::DescendantsAlive,
                            format!("ACP probe reclaim={:?}", proof.class()),
                        ),
                        &proof,
                    ))
                } else {
                    Ok(value)
                }
            }
            Err(refusal) => Err(deadlines.cleanup_error(refusal, &proof)),
        };
        let (handshake, support) = handshake?;
        Ok(ProbeReport {
            runtime: runtime_handle,
            driver: DriverId::Acp,
            profile,
            negotiated: support.to_capabilities(),
            support,
            supported_profiles: self.supported_profiles(),
            pure_reasoning_support: self.pure_reasoning_support(),
            structured_shot_support: self.structured_shot_support(),
            host_auth: HostAuthStatus::Unobserved,
            handshake,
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
        Ok(Box::new(self.open_session(runtime, registry, options).await?) as Box<dyn Session>)
    }
}

/// A live ACP session with an explicit reclaim handle.
#[non_exhaustive]
pub struct AcpSession {
    id: SessionHandle,
    negotiated: Capabilities,
    prompt_capabilities: PromptCapabilities,
    connection: ConnectionTo<Agent>,
    session_id: SessionId,
    shared: Arc<SessionShared>,
    process: Mutex<Option<ProcessTree>>,
    connection_task: Mutex<Option<tokio::task::JoinHandle<()>>>,

    runtime: RuntimeHandle,
    timeouts: AcpTimeouts,
    closed: AtomicBool,
    reclaim: Arc<ReclaimCoordinator>,
    prompt_dispatched: Arc<AtomicBool>,
}

impl AcpSession {
    /// Returns the runtime handle this session was opened on.
    #[must_use]
    pub fn runtime(&self) -> &RuntimeHandle {
        &self.runtime
    }

    /// Returns and clears frames replayed by `session/load` during open.
    ///
    /// `session/load` replays prior history as session updates before the
    /// response arrives; those frames are retained here instead of dropped.
    #[must_use]
    pub fn take_replayed_frames(&self) -> Vec<TurnFrame> {
        std::mem::take(
            &mut *self
                .shared
                .replay
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        )
    }

    async fn set_config_option(
        &self,
        option_id: &SessionConfigId,
        value: &str,
    ) -> Result<Vec<SessionConfigOption>, Refused> {
        let request =
            SetSessionConfigOptionRequest::new(self.session_id.clone(), option_id.clone(), value);
        let response = tokio::time::timeout(
            self.timeouts.session,
            self.connection.send_request(request).block_task(),
        )
        .await
        .map_err(|_| Refused::from(Refusal::Timeout).with_stage(FailureStage::Catalog))?
        .map_err(|error| map_acp_error(error).with_default_stage(FailureStage::Catalog))?;
        Ok(response.config_options)
    }

    fn apply_config_option_update(
        &self,
        option_id: &SessionConfigId,
        value: &str,
        response_options: Vec<SessionConfigOption>,
    ) {
        let mut models = self
            .shared
            .models
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let next = if !response_options.is_empty() {
            Some(response_options)
        } else {
            let mut current = models.config_options.clone();
            if let Some(options) = current.as_mut()
                && let Some(option) = options.iter_mut().find(|option| option.id == *option_id)
                && let SessionConfigKind::Select(select) = &mut option.kind
            {
                select.current_value = SessionConfigValueId::new(value);
            }
            current
        };
        let (advertised, current) = parse_model_config_options(next.as_deref());
        *models = ModelSnapshot {
            advertised,
            current,
            config_options: next,
        };
    }

    /// ACP routes model selection by the exact advertised `model_id` value.
    /// A catalog `provider` is accepted as selection metadata (validated as a
    /// safe catalog name) and is not sent on the wire.
    async fn switch_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        if selection.service_tier.is_some() {
            return Err(refused(
                Refusal::Unsupported,
                "ACP set_model does not accept a service tier override",
            )
            .with_stage(FailureStage::Catalog));
        }
        crate::contracts::validate_model_switch(&selection)
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        let _switch = self.shared.switch.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Catalog));
        }
        if self
            .shared
            .turn
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
        {
            return Err(refused(
                Refusal::InvalidInput,
                "cannot switch models during an active turn",
            )
            .with_stage(FailureStage::Catalog));
        }
        let (model_option_id, thought_option_id) = {
            let snapshot = self
                .shared
                .models
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let config_options = snapshot.config_options.as_deref();
            let Some(model_option) = find_model_config_option(config_options) else {
                return Err(refused(
                    Refusal::Unsupported,
                    "ACP session does not advertise a model config option",
                )
                .with_stage(FailureStage::Catalog));
            };
            let thought_option_id = if selection.reasoning_effort.is_some() {
                match find_thought_level_config_option(config_options) {
                    Some(option) => Some(option.id.clone()),
                    None => {
                        return Err(refused(
                            Refusal::Unsupported,
                            "ACP session does not advertise a thought level config option",
                        )
                        .with_stage(FailureStage::Catalog));
                    }
                }
            } else {
                None
            };
            (model_option.id.clone(), thought_option_id)
        };
        let response_options = self
            .set_config_option(&model_option_id, &selection.model_id)
            .await?;
        // Publish the server-confirmed model immediately (merging against the
        // latest snapshot when the response omits config_options so concurrent
        // ConfigOptionUpdate notifications are never overwritten).
        self.apply_config_option_update(&model_option_id, &selection.model_id, response_options);
        if let (Some(option_id), Some(effort)) =
            (thought_option_id, selection.reasoning_effort.as_deref())
        {
            let response_options = self.set_config_option(&option_id, effort).await?;
            self.apply_config_option_update(&option_id, effort, response_options);
        }
        Ok(())
    }

    /// Returns models advertised by the handshake `config_options`.
    ///
    /// Returned models pass through the catalog model sanitizer.
    pub async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Catalog));
        }
        let models = self
            .shared
            .models
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Ok(models
            .advertised
            .iter()
            .cloned()
            .filter_map(crate::catalog::sanitize_model)
            .collect())
    }

    /// Returns the model selected by the handshake `config_options`.
    ///
    /// The returned model passes through the catalog model sanitizer.
    pub async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Catalog));
        }
        let models = self
            .shared
            .models
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Ok(models
            .current
            .clone()
            .and_then(crate::catalog::sanitize_model))
    }

    /// Reclaims the process tree and returns the supervisor's proof.
    pub async fn reclaim(&self, request: ReclaimRequest) -> Result<ReclaimProof, Refused> {
        {
            let mut slot = self
                .shared
                .turn
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            self.closed.store(true, Ordering::SeqCst);
            self.shared.closed_watch.send_replace(true);
            *slot = None;
            self.shared.active.send_replace(false);
            self.shared.cancel_requested.store(false, Ordering::Release);
            self.shared.cancel_unsettled.store(false, Ordering::Release);
        }
        if let Some(proof) = self.reclaim.proof() {
            ensure_reclaimed(&proof)?;
            return Ok(proof);
        }
        {
            let mut process_guard = self.process.lock().expect("process lock");
            if !self.reclaim.claimed() && self.reclaim.proof().is_none() {
                let Some(tree) = process_guard.take() else {
                    return Err(
                        Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Reclaim)
                    );
                };
                let connection_task = self.connection_task.lock().expect("task lock").take();
                // Detached reclaim: cancelling a caller cannot drop the tree or the proof.
                self.reclaim.claim(async move {
                    let proof = tree.reclaim(request).await;
                    if let Some(handle) = connection_task {
                        handle.abort();
                    }
                    proof
                });
            }
        }
        let proof = self.reclaim.wait().await;
        ensure_reclaimed(&proof)?;
        Ok(proof)
    }
}

impl Drop for AcpSession {
    fn drop(&mut self) {
        self.shared.closed_watch.send_replace(true);
        if let Some(handle) = self
            .connection_task
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            handle.abort();
        }
    }
}

struct TurnGuard {
    shared: Arc<SessionShared>,
    connection: ConnectionTo<Agent>,
    session_id: SessionId,
    turn_id: u64,
    task: Option<tokio::task::JoinHandle<()>>,
    armed: bool,
}

impl TurnGuard {
    fn disarm(&mut self) {
        self.armed = false;
        self.task = None;
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        if let Some(task) = self.task.take() {
            task.abort();
        }
        let mut slot = self
            .shared
            .turn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if slot.as_ref().is_some_and(|(id, _)| *id == self.turn_id) {
            self.shared
                .cancel_epoch
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
            let _ = self
                .connection
                .send_notification_to(Agent, CancelNotification::new(self.session_id.clone()));
            *slot = None;
            self.shared.active.send_replace(false);
            self.shared.cancel_requested.store(false, Ordering::Release);
            self.shared.cancel_unsettled.store(true, Ordering::Release);
        }
    }
}

#[async_trait::async_trait]
impl Session for AcpSession {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn id(&self) -> SessionHandle {
        self.id.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.negotiated
    }

    fn resume_token(&self) -> Option<String> {
        Some(self.session_id.0.to_string())
    }

    fn prompt_dispatched(&self) -> bool {
        self.prompt_dispatched.load(Ordering::Acquire)
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        AcpSession::advertised_models(self).await
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        AcpSession::current_model(self).await
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        self.switch_model(selection).await
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        crate::acp::pure::attest().await
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        let content = match request {
            TurnRequest::PureReasoning(pure) => vec![crate::ContentBlock::Text {
                text: crate::acp::pure::prepare_pure(pure)
                    .await
                    .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?,
            }],
            TurnRequest::Agentic { prompt } => vec![crate::ContentBlock::Text { text: prompt }],
            TurnRequest::Multimodal { content } => content,
            TurnRequest::StructuredShot(_) => {
                return Err(
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch)
                );
            }
        };
        let blocks = acp_content_blocks(content, &self.prompt_capabilities)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
        let turn_id = self.shared.next_turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, mut rx) = mpsc::channel(TURN_CHANNEL_CAPACITY);
        {
            let _switch = self.shared.switch.lock().await;
            let mut slot = self.shared.turn.lock().expect("turn slot lock");
            if self.closed.load(Ordering::SeqCst) {
                return Err(
                    Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
                );
            }
            if slot.is_some() {
                return Err(
                    refused(Refusal::InvalidInput, "a turn is already in progress")
                        .with_stage(FailureStage::PromptDispatch),
                );
            }
            *slot = Some((turn_id, tx.clone()));
            self.shared.active.send_replace(true);
            self.shared.cancel_requested.store(false, Ordering::Release);
            self.shared.cancel_unsettled.store(false, Ordering::Release);
            self.prompt_dispatched.store(false, Ordering::Release);
            *self
                .shared
                .usage
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = None;
        }
        let mut guard = TurnGuard {
            shared: self.shared.clone(),
            connection: self.connection.clone(),
            session_id: self.session_id.clone(),
            turn_id,
            task: None,
            armed: true,
        };
        let shared = self.shared.clone();
        let connection = self.connection.clone();
        let session_id = self.session_id.clone();
        let prompt_dispatched = Arc::clone(&self.prompt_dispatched);
        let task = tokio::spawn(async move {
            let response = {
                let slot = shared
                    .turn
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if !slot.as_ref().is_some_and(|(id, _)| *id == turn_id) {
                    return;
                }
                prompt_dispatched.store(true, Ordering::Release);
                // Queue the outbound prompt while holding `shared.turn` so a
                // concurrent TurnGuard::drop either cancels this task before
                // queueing or strictly sends CancelNotification afterwards.
                connection
                    .send_request(PromptRequest::new(session_id, blocks))
                    .block_task()
            };
            let result = response
                .await
                .map_err(|error| {
                    map_acp_error(error)
                        .with_stage(FailureStage::PromptDispatch)
                        .with_prompt_dispatched(true)
                })
                .and_then(|response| {
                    map_stop(response.stop_reason)
                        .map(|stop| TurnOutcome {
                            stop,
                            usage: *shared
                                .usage
                                .lock()
                                .unwrap_or_else(|error| error.into_inner()),
                        })
                        .map_err(|error| {
                            error
                                .with_stage(FailureStage::Stream)
                                .with_prompt_dispatched(true)
                        })
                });
            finish_turn(&shared, turn_id, &tx, result).await;
        });
        guard.task = Some(task);
        loop {
            match rx.recv().await {
                Some(TurnEvent::Frame(frame)) => {
                    sink.push(frame).map_err(|error| {
                        error
                            .with_default_stage(FailureStage::Stream)
                            .with_prompt_dispatched(true)
                    })?;
                }
                Some(TurnEvent::Done(result)) => {
                    guard.disarm();
                    return result;
                }
                None => {
                    return Err(refused(
                        Refusal::ProtocolError,
                        "turn event channel closed before the outcome",
                    )
                    .with_stage(FailureStage::Stream)
                    .with_prompt_dispatched(true));
                }
            }
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Cancel));
        }
        let mut active = self.shared.active.subscribe();
        if !*active.borrow() {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        if self.shared.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        if let Err(error) = self
            .connection
            .send_notification_to(Agent, CancelNotification::new(self.session_id.clone()))
        {
            self.shared.cancel_requested.store(false, Ordering::Release);
            return Err(map_acp_error(error)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(*active.borrow()));
        }
        self.shared
            .cancel_epoch
            .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
        if tokio::time::timeout(
            self.timeouts.cancel_wait,
            active.wait_for(|active| !*active),
        )
        .await
        .is_err()
        {
            return Err(Refused::from(Refusal::Timeout)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(true));
        }
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        let (reason, abort) = close_reclaim_mode(&self.shared);
        self.reclaim(ReclaimRequest {
            reason,
            abort,
            budget: ReclaimCoordinator::default_budget(),
        })
        .await
    }
}

fn close_reclaim_mode(
    shared: &SessionShared,
) -> (crate::supervise::ReclaimReason, AbortObservation) {
    let (active, cancel_unsettled) = {
        // Hold `turn` so `active` and `cancel_unsettled` are observed
        // consistently with `TurnGuard::drop`.
        let _slot = shared
            .turn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        (
            *shared.active.borrow(),
            shared.cancel_unsettled.load(Ordering::Acquire),
        )
    };
    if active || cancel_unsettled {
        (
            crate::supervise::ReclaimReason::Cancelled,
            AbortObservation::Requested,
        )
    } else {
        (
            crate::supervise::ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervise::{AbortObservation, Cleanup, LeaderExit, ReclaimReason, TreeExit};

    fn shared_fixture(
        session_id: SessionId,
        turn: Option<(u64, mpsc::Sender<TurnEvent>)>,
        active: bool,
        replaying: bool,
        models: ModelSnapshot,
    ) -> Arc<SessionShared> {
        Arc::new(SessionShared {
            session: Mutex::new(Some(session_id)),
            turn: Mutex::new(turn),
            enqueue: tokio::sync::Mutex::new(()),
            switch: tokio::sync::Mutex::new(()),
            next_turn: AtomicU64::new(0),
            active: watch::channel(active).0,
            closed_watch: watch::channel(false).0,
            cancel_epoch: watch::channel(0_u64).0,
            cancel_requested: AtomicBool::new(false),
            cancel_unsettled: AtomicBool::new(false),
            models: Mutex::new(models),
            replaying: AtomicBool::new(replaying),
            replay: Mutex::new(Vec::new()),
            usage: Mutex::new(None),
        })
    }

    #[test]
    fn v1_metadata_session_updates_are_routed_and_ignored() {
        use agent_client_protocol::v1::schema::SessionNotification;

        let shared = shared_fixture(
            SessionId::new("sess_1"),
            None,
            false,
            false,
            ModelSnapshot::default(),
        );

        let commands: SessionNotification = serde_json::from_value(serde_json::json!({
            "sessionId": "sess_1",
            "update": {
                "sessionUpdate": "available_commands_update",
                "availableCommands": [{"name": "help", "description": "Show help"}]
            }
        }))
        .expect("available_commands_update deserializes");
        assert!(map_notification(&commands, &shared).is_none());

        let info: SessionNotification = serde_json::from_value(serde_json::json!({
            "sessionId": "sess_1",
            "update": {
                "sessionUpdate": "session_info_update",
                "title": "omp session",
                "updatedAt": "2026-12-20T00:00:00Z"
            }
        }))
        .expect("session_info_update deserializes");
        assert!(map_notification(&info, &shared).is_none());

        let message: SessionNotification = serde_json::from_value(serde_json::json!({
            "sessionId": "sess_1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "hello"}
            }
        }))
        .expect("agent_message_chunk deserializes");
        assert!(matches!(
            map_notification(&message, &shared),
            Some(TurnFrame::Text { ref delta }) if delta == "hello"
        ));

        // Stable ACP v1 `usage_update` carries context-window fill/size rather
        // than turn input/output tokens, so it records context usage and emits
        // a live Usage frame without misreporting input/output tokens.
        let usage: SessionNotification = serde_json::from_value(serde_json::json!({
            "sessionId": "sess_1",
            "update": {
                "sessionUpdate": "usage_update",
                "used": 1200,
                "size": 8192,
                "cost": {"amount": 0.25, "currency": "USD"}
            }
        }))
        .expect("usage_update deserializes");
        let frame = map_notification(&usage, &shared).expect("usage frame emitted");
        let TurnFrame::Usage { usage: reported } = frame else {
            panic!("expected Usage frame");
        };
        assert_eq!(reported.to_usage().context_window_used, Some(1200));
        assert_eq!(reported.to_usage().context_window_size, Some(8192));
        assert_eq!(reported.to_usage().cost_usd, Some(0.25));
        let recorded = shared
            .usage
            .lock()
            .expect("usage lock")
            .expect("usage recorded");
        assert_eq!(recorded.input_tokens, 0);
        assert_eq!(recorded.output_tokens, 0);
        assert_eq!(recorded.context_window_used, Some(1200));
        assert_eq!(recorded.context_window_size, Some(8192));
        assert_eq!(recorded.cost_usd, Some(0.25));
    }

    #[test]
    fn auth_required_errors_are_sanitized() {
        let error = AcpError::new(
            ErrorCode::AUTH_REQUIRED,
            "401 Unauthorized: API_KEY=sentinel-acp-key /private/acp/config.yml",
        )
        .data(serde_json::json!({"token": "sentinel-acp-token"}));
        let refusal = map_acp_error(error);
        assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
        assert_eq!(
            refusal.message,
            "ACP host authentication is unavailable; log in with the ACP host or configure credentials in the ACP host's own configuration or the caller environment"
        );
        assert!(refusal.source.is_none() || refusal.diagnostic().is_some());
        for forbidden in [
            "sentinel-acp-key",
            "sentinel-acp-token",
            "API_KEY",
            "/private/acp",
            "config.yml",
            "Unauthorized",
        ] {
            assert!(!refusal.message.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[test]
    fn session_load_preserves_capability_unproven_except_auth() {
        let refusal = map_session_load_error(AcpError::new(
            ErrorCode::INTERNAL_ERROR,
            "fixture rejects session/load",
        ));
        assert_eq!(refusal.code, Refusal::CapabilityUnproven);
        assert_eq!(refusal.message, "ACP peer rejected session/load");

        let refusal = map_session_load_error(AcpError::new(
            ErrorCode::AUTH_REQUIRED,
            "Authentication required",
        ));
        assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
        assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
    }

    #[test]
    fn process_exit_does_not_overwrite_explicit_auth_refusal() {
        for code in [0, 7] {
            let refusal = refined(
                refused(Refusal::HostAuthUnavailable, HOST_AUTH_UNAVAILABLE_MESSAGE)
                    .with_protocol_code(-32000),
                code,
            );
            assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
            assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
            assert_eq!(refusal.exit_code(), Some(code));
            assert_eq!(refusal.protocol_code(), Some(-32000));
        }
    }

    fn refined(refusal: Refused, code: i32) -> Refused {
        refine_process_exit_refusal(refusal, exit_status(code), false)
    }

    #[test]
    fn process_exit_refusal_keeps_exit_code_and_existing_stage() {
        let failed = refined(
            refused(Refusal::Timeout, "timed out").with_stage(FailureStage::Initialize),
            7,
        );
        assert_eq!(failed.code, Refusal::ProbeFailed);
        assert_eq!(failed.stage(), Some(FailureStage::Initialize));
        assert_eq!(failed.exit_code(), Some(7));

        let closed = refined(
            refused(Refusal::Timeout, "timed out").with_stage(FailureStage::Startup),
            0,
        );
        assert_eq!(closed.code, Refusal::ProtocolError);
        assert_eq!(closed.stage(), Some(FailureStage::Startup));
        assert_eq!(closed.exit_code(), Some(0));
    }

    #[cfg(unix)]
    fn exit_status(code: i32) -> std::process::ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code << 8)
    }

    #[cfg(windows)]
    fn exit_status(code: i32) -> std::process::ExitStatus {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code as u32)
    }

    #[test]
    fn arbitrary_peer_text_does_not_classify_as_auth() {
        let refusal = map_acp_error(AcpError::new(
            ErrorCode::INTERNAL_ERROR,
            "Authentication required: API_KEY=sentinel-acp-key",
        ));
        assert_eq!(refusal.code, Refusal::ProtocolError);
        assert_eq!(refusal.message, "ACP peer returned an error");
    }

    #[tokio::test]
    async fn public_model_preconditions_carry_catalog_stage() {
        let (session, _cancel_rx) = live_session("sess_1").await;
        session.closed.store(true, Ordering::SeqCst);
        let error = session
            .advertised_models()
            .await
            .expect_err("closed advertised_models must refuse");
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        let error = session
            .current_model()
            .await
            .expect_err("closed current_model must refuse");
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        let error = session
            .set_model(ModelSelection::new("model"))
            .await
            .expect_err("closed set_model must refuse");
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
    }

    #[test]
    fn mcp_setup_failures_carry_session_new_stage() {
        use agent_client_protocol::v1::schema::McpCapabilities;

        let http_server = crate::McpServer::new(
            "remote",
            crate::McpTransport::Http {
                url: "https://mcp.invalid".to_owned(),
                header_env_keys: Vec::new(),
            },
        );
        let error = map_mcp_servers(vec![http_server.clone()], &AgentCapabilities::new(), &[])
            .expect_err("HTTP transport requires peer capability");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));

        let capable =
            AgentCapabilities::new().mcp_capabilities(McpCapabilities::new().http(true).sse(true));
        let header_server = crate::McpServer::new(
            "remote",
            crate::McpTransport::Http {
                url: "https://mcp.invalid".to_owned(),
                header_env_keys: vec!["Authorization=API_KEY".to_owned()],
            },
        );
        let invalid_env = [("API_KEY".to_owned(), "bad\nvalue".to_owned())];
        let error = map_mcp_servers(vec![header_server], &capable, &invalid_env)
            .expect_err("invalid header env value must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));
    }

    #[test]
    fn initialize_request_applies_optional_client_info() {
        assert!(initialize_request(None).client_info.is_none());
        let info = ClientInfo {
            name: "custom-client".to_owned(),
            version: "0.0.0-fixture".to_owned(),
        };
        let sent = initialize_request(Some(&info))
            .client_info
            .expect("client info is sent");
        assert_eq!(sent.name, "custom-client");
        assert_eq!(sent.version, "0.0.0-fixture");
        assert!(sent.title.is_none());
    }

    #[test]
    fn observed_capabilities_use_v1_fields_and_never_exceed_driver() {
        use agent_client_protocol::v1::schema::{McpCapabilities, PromptCapabilities};
        let declared = declared_capabilities();
        let empty = observed_from_agent(&AgentCapabilities::new());
        assert!(empty.streaming && empty.cancel && empty.permission_policy);
        assert!(empty.mcp_injection && !empty.resume);
        let narrowed = declared.narrow(empty);
        assert!(narrowed.mcp_injection && !narrowed.resume);
        let advertised = AgentCapabilities::new()
            .load_session(true)
            .prompt_capabilities(
                PromptCapabilities::new()
                    .image(true)
                    .audio(true)
                    .embedded_context(true),
            )
            .mcp_capabilities(McpCapabilities::new().http(true).sse(true));
        let observed = observed_from_agent(&advertised);
        assert!(observed.mcp_injection && observed.resume);
        assert_eq!(declared.narrow(observed), declared);

        let unsupported = support_from_agent(&AgentCapabilities::new());
        assert_eq!(unsupported.streaming, CapabilitySupport::Supported);
        assert_eq!(unsupported.cancel, CapabilitySupport::Supported);
        assert_eq!(unsupported.permission_policy, CapabilitySupport::Supported);
        assert_eq!(unsupported.mcp_injection, CapabilitySupport::Supported);
        assert_eq!(unsupported.resume, CapabilitySupport::ProtocolUnsupported);

        let supported = support_from_agent(&advertised);
        assert_eq!(supported.resume, CapabilitySupport::Supported);
        assert_eq!(supported.mcp_injection, CapabilitySupport::Supported);
        assert!(supported.to_capabilities().resume);
        assert!(supported.to_capabilities().mcp_injection);

        let http_only = support_from_agent(&AgentCapabilities::new().load_session(true));
        assert_eq!(http_only.resume, CapabilitySupport::Supported);
        assert_eq!(http_only.mcp_injection, CapabilitySupport::Supported);
    }

    #[test]
    fn handshake_latency_excludes_pre_connect_spawn_window() {
        let now = Instant::now();
        let mut deadlines = Deadlines::new();
        deadlines.started = now
            .checked_sub(Duration::from_secs(4))
            .expect("past instant");
        deadlines.latency_started = deadlines.started;
        deadlines.mark_handshake_start();
        assert!(deadlines.handshake_latency() < Duration::from_secs(1));
        assert_eq!(
            deadlines.total_deadline(),
            deadlines.started + HANDSHAKE_BUDGET
        );
        assert!(deadlines.total_deadline() < now + HANDSHAKE_BUDGET);
    }

    #[test]
    fn custom_timeouts_scale_stage_and_total_deadlines() {
        let timeouts = AcpTimeouts::default()
            .with_startup(Duration::from_millis(200))
            .with_initialize(Duration::from_millis(300))
            .with_session(Duration::from_millis(400));
        let deadlines = Deadlines::with_timeouts(timeouts);
        assert_eq!(
            deadlines.startup_deadline(),
            deadlines.started + Duration::from_millis(200)
        );
        assert_eq!(
            deadlines.total_deadline(),
            deadlines.started + timeouts.handshake_budget()
        );
        assert_eq!(deadlines.initialize_budget(), Duration::from_millis(300));
        assert_eq!(deadlines.session_budget(), Duration::from_millis(400));
    }

    #[test]
    fn slow_initialize_does_not_starve_session_new_budget() {
        let now = Instant::now();
        let mut deadlines = Deadlines::new();
        deadlines.started = now
            .checked_sub(STARTUP_BUDGET + INITIALIZE_BUDGET)
            .expect("past instant");
        assert_eq!(
            deadlines.remaining(HandshakeStage::SessionNew, SESSION_BUDGET),
            SESSION_BUDGET
        );
        assert_eq!(
            deadlines.remaining(HandshakeStage::Initialize, INITIALIZE_BUDGET),
            INITIALIZE_BUDGET
        );
    }

    #[test]
    fn expired_handshake_cleanup_budget_is_nonzero_and_bounded() {
        let now = Instant::now();
        let mut deadlines = Deadlines::new();
        deadlines.started = now
            .checked_sub(HANDSHAKE_BUDGET + Duration::from_secs(1))
            .expect("past instant");
        let request = deadlines.shutdown_request();
        assert_eq!(request.budget, ReclaimCoordinator::default_budget());
        assert!(request.budget.term_grace > Duration::ZERO);
        assert!(request.budget.kill_grace > Duration::ZERO);
    }

    #[test]
    fn cleanup_error_maps_reclaim_proofs_and_timeouts_to_stable_refusals() {
        let proof = |tree_exit: TreeExit, cleanup: Cleanup| ReclaimProof {
            pgid: Some(42),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::Exited,
            tree_exit,
            abort: AbortObservation::NotRequested,
            cleanup,
        };
        let done = || Cleanup::Done {
            escalated_to_kill: false,
        };
        let failed = || Cleanup::Failed {
            detail: "cleanup failed".to_owned(),
        };
        let expired = || {
            let now = Instant::now();
            let mut deadlines = Deadlines::new();
            deadlines.started = now
                .checked_sub(HANDSHAKE_BUDGET + Duration::from_secs(1))
                .expect("past instant");
            deadlines
        };
        let fresh = Deadlines::new();

        let preserved = fresh.cleanup_error(
            refused(Refusal::CapabilityUnproven, "capability not proven"),
            &proof(TreeExit::Gone, done()),
        );
        assert_eq!(preserved.code, Refusal::CapabilityUnproven);
        assert_eq!(preserved.message, "capability not proven");

        let alive = fresh.cleanup_error(
            refused(Refusal::ProbeFailed, "ACP process exited unsuccessfully"),
            &proof(TreeExit::Alive { survivors: vec![] }, done()),
        );
        assert_eq!(alive.code, Refusal::DescendantsAlive);
        assert!(alive.message.contains("ACP process exited unsuccessfully"));
        assert!(alive.message.contains("reclaim=DescendantsAlive"));

        let unverified = fresh.cleanup_error(
            refused(Refusal::ProtocolError, "peer refused"),
            &proof(TreeExit::Unverified, failed()),
        );
        assert_eq!(unverified.code, Refusal::ReclaimUnverified);
        assert!(unverified.message.contains("peer refused"));
        assert!(unverified.message.contains("reclaim=Unverified"));

        let non_surviving = fresh.cleanup_error(
            refused(Refusal::ProbeFailed, "ACP process exited unsuccessfully"),
            &proof(TreeExit::Unverified, failed()),
        );
        assert_eq!(non_surviving.code, Refusal::ReclaimUnverified);
        assert!(non_surviving.message.contains("reclaim=Unverified"));

        let alive_expired = expired().cleanup_error(
            refused(Refusal::ProbeFailed, "ACP process exited unsuccessfully"),
            &proof(TreeExit::Alive { survivors: vec![] }, done()),
        );
        assert_eq!(alive_expired.code, Refusal::DescendantsAlive);
        assert!(
            alive_expired
                .message
                .contains("ACP process exited unsuccessfully")
        );
        assert!(alive_expired.message.contains("reclaim=DescendantsAlive"));
        assert!(alive_expired.message.contains("TIMEOUT:shutdown"));

        let timed_out = expired().cleanup_error(
            refused(Refusal::ProbeFailed, "ACP process exited unsuccessfully"),
            &proof(TreeExit::Unverified, failed()),
        );
        assert_eq!(timed_out.code, Refusal::ReclaimUnverified);
        assert!(
            timed_out
                .message
                .contains("ACP process exited unsuccessfully")
        );
        assert!(timed_out.message.contains("reclaim=Unverified"));
        assert!(timed_out.message.contains("TIMEOUT:shutdown"));
        assert!(timed_out.message.contains("reclaim not verified"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn expired_handshake_cleanup_succeeds_and_reports_shutdown_overrun() {
        let now = Instant::now();
        let mut deadlines = Deadlines::new();
        deadlines.started = now
            .checked_sub(HANDSHAKE_BUDGET + Duration::from_secs(1))
            .expect("past instant");
        let args = [OsString::from("30")];
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sleep"),
                args: &args,
                cwd: Path::new("/"),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .expect("spawn sleep");
        let (tree, stdio) = spawned.into_parts();
        drop(stdio);
        let proof = tree.reclaim(deadlines.shutdown_request()).await;
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }), "{proof:#?}");
        assert!(
            matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
            "{proof:#?}"
        );
        let refusal =
            deadlines.cleanup_error(refused(Refusal::Timeout, "handshake timed out"), &proof);
        assert_eq!(refusal.code, Refusal::Timeout);
        assert!(
            refusal.message.contains("TIMEOUT:shutdown"),
            "unexpected message: {}",
            refusal.message
        );
        assert!(
            !refusal.message.contains("reclaim not verified"),
            "cleanup proof was lost: {}",
            refusal.message
        );
    }

    struct TaskDropSignal(Option<oneshot::Sender<()>>);

    impl Drop for TaskDropSignal {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    /// Builds an in-process ACP session whose agent leaves prompts pending and
    /// forwards `session/cancel` notifications to the returned receiver.
    async fn live_session(session_id: &str) -> (AcpSession, mpsc::UnboundedReceiver<SessionId>) {
        live_session_with_models(session_id, ModelSnapshot::default()).await
    }

    async fn live_session_with_models(
        session_id: &str,
        models: ModelSnapshot,
    ) -> (AcpSession, mpsc::UnboundedReceiver<SessionId>) {
        use agent_client_protocol::v1::schema::ContentChunk;

        let session_id = SessionId::new(session_id);
        let shared = shared_fixture(session_id.clone(), None, false, false, models);
        let notify_shared = shared.clone();
        let (client_channel, agent_channel) = agent_client_protocol::Channel::duplex();
        let (cancel_tx, cancel_rx) = mpsc::unbounded_channel();
        let _agent_task = tokio::spawn(async move {
            let _ = Agent
                .v1()
                .name("fixture-agent")
                .on_receive_request(
                    async move |request: PromptRequest, responder, cx| {
                        cx.send_notification(SessionNotification::new(
                            request.session_id,
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new("hello")),
                            )),
                        ))?;
                        cx.spawn(async move {
                            let _responder = responder;
                            std::future::pending::<Result<(), AcpError>>().await
                        })?;
                        Ok(())
                    },
                    on_receive_request!(),
                )
                .on_receive_request(
                    async move |_request: SetSessionConfigOptionRequest, responder, _cx| {
                        responder.respond(
                            agent_client_protocol::v1::schema::SetSessionConfigOptionResponse::new(
                                Vec::new(),
                            ),
                        )
                    },
                    on_receive_request!(),
                )
                .on_receive_notification(
                    async move |cancel: CancelNotification, _cx| {
                        let _ = cancel_tx.send(cancel.session_id);
                        Ok(())
                    },
                    on_receive_notification!(),
                )
                .connect_to(agent_channel)
                .await;
        });
        let (conn_tx, conn_rx) = oneshot::channel();
        let _client_task = tokio::spawn(async move {
            let _ = Client
                .v1()
                .name("fixture-client")
                .on_receive_notification(
                    async move |notification: SessionNotification, _cx| {
                        route_notification(notification, &notify_shared).await;
                        Ok(())
                    },
                    on_receive_notification!(),
                )
                .connect_with(client_channel, async move |connection| {
                    let _ = conn_tx.send(connection);
                    std::future::pending::<Result<(), AcpError>>().await
                })
                .await;
        });
        let connection = conn_rx.await.expect("fixture connection");
        let session = AcpSession {
            id: SessionHandle::mint(),
            negotiated: Capabilities::default(),
            prompt_capabilities: PromptCapabilities::default(),
            connection,
            session_id,
            shared,
            process: Mutex::new(None),
            connection_task: Mutex::new(None),
            runtime: RuntimeHandle::mint(),
            timeouts: AcpTimeouts::default(),
            closed: AtomicBool::new(false),
            reclaim: ReclaimCoordinator::new(),
            prompt_dispatched: Arc::new(AtomicBool::new(false)),
        };
        (session, cancel_rx)
    }

    async fn assert_cancelled(cancel_rx: &mut mpsc::UnboundedReceiver<SessionId>) {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), cancel_rx.recv())
                .await
                .expect("cancel notification delivered"),
            Some(SessionId::new("sess_1"))
        );
    }

    #[tokio::test]
    async fn set_model_accepts_slash_model_id_and_updates_current_model() {
        let config_options: Vec<SessionConfigOption> = serde_json::from_value(serde_json::json!([{
            "id": "model-sel",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "alibaba/deepseek-v4-flash-0731",
            "options": [
                {"value": "alibaba/deepseek-v4-flash-0731", "name": "DeepSeek V4"},
                {"value": "openai/gpt-5", "name": "GPT-5"}
            ]
        }]))
        .expect("model config options");
        let (advertised, current) = parse_model_config_options(Some(&config_options));
        let (session, _cancel_rx) = live_session_with_models(
            "sess_1",
            ModelSnapshot {
                advertised,
                current,
                config_options: Some(config_options),
            },
        )
        .await;
        let models = session
            .advertised_models()
            .await
            .expect("advertised models");
        assert_eq!(
            models
                .iter()
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            ["alibaba/deepseek-v4-flash-0731", "openai/gpt-5"]
        );
        session
            .set_model(ModelSelection::new("openai/gpt-5"))
            .await
            .expect("slash model id accepted");
        let current = session
            .current_model()
            .await
            .expect("current model")
            .expect("selected model");
        assert_eq!(current.model_id, "openai/gpt-5");
        assert_eq!(current.provider, None);
    }

    #[tokio::test]
    async fn turn_sink_error_cancels_and_releases_slot() {
        let (session, mut cancel_rx) = live_session("sess_1").await;
        let mut sink = |_: TurnFrame| -> Result<(), Refused> { Err(Refusal::HandleClosed.into()) };
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut sink,
            )
            .await
            .expect_err("sink failure is returned");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_none()
        );
        assert!(!*session.shared.active.borrow());
        assert_cancelled(&mut cancel_rx).await;
    }

    #[tokio::test]
    async fn dropping_turn_future_cancels_and_releases_slot() {
        let (session, mut cancel_rx) = live_session("sess_1").await;
        let mut sink = |_: TurnFrame| -> Result<(), Refused> { Ok(()) };
        let mut turn = Box::pin(session.turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut sink,
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut turn)
                .await
                .is_err()
        );
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_some()
        );
        drop(turn);
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_none()
        );
        assert!(!*session.shared.active.borrow());
        assert_cancelled(&mut cancel_rx).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reclaim_marks_closed_and_clears_turn_slot() {
        let (session, mut cancel_rx) = live_session("sess_1").await;
        let args = [OsString::from("30")];
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sleep"),
                args: &args,
                cwd: Path::new("/"),
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .expect("spawn sleep");
        let (tree, stdio) = spawned.into_parts();
        drop(stdio);
        *session.process.lock().expect("process lock") = Some(tree);
        let mut sink = |_: TurnFrame| -> Result<(), Refused> { Ok(()) };
        let mut turn = Box::pin(session.turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut sink,
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut turn)
                .await
                .is_err()
        );
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_some()
        );
        let proof = session
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: ReclaimCoordinator::default_budget(),
            })
            .await
            .expect("reclaim");
        ensure_reclaimed(&proof).expect("clean reclaim proof");
        assert!(session.closed.load(Ordering::SeqCst));
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_none()
        );
        assert!(!*session.shared.active.borrow());
        drop(turn);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), cancel_rx.recv())
                .await
                .is_err(),
            "stale turn guard must not cancel after reclaim cleared its slot"
        );
        assert!(!*session.shared.active.borrow());
    }

    #[tokio::test]
    async fn stale_turn_guard_does_not_cancel_or_deactivate_newer_turn() {
        let (session, mut cancel_rx) = live_session("sess_1").await;
        let (tx, _rx) = mpsc::channel(TURN_CHANNEL_CAPACITY);
        {
            let mut slot = session.shared.turn.lock().expect("turn slot lock");
            *slot = Some((99, tx));
        }
        session.shared.active.send_replace(true);
        drop(TurnGuard {
            shared: session.shared.clone(),
            connection: session.connection.clone(),
            session_id: session.session_id.clone(),
            turn_id: 1,
            task: None,
            armed: true,
        });
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .as_ref()
                .is_some_and(|(id, _)| *id == 99),
            "newer turn slot must be preserved"
        );
        assert!(*session.shared.active.borrow());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), cancel_rx.recv())
                .await
                .is_err(),
            "stale guard must not cancel the newer turn"
        );
    }

    #[tokio::test]
    async fn closed_turn_is_refused_without_publishing_slot_or_active() {
        let (session, _cancel_rx) = live_session("sess_1").await;
        session.closed.store(true, Ordering::SeqCst);
        let mut sink = |_: TurnFrame| -> Result<(), Refused> { Ok(()) };
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut sink,
            )
            .await
            .expect_err("closed session refuses turns");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_none()
        );
        assert!(!*session.shared.active.borrow());
    }

    fn text_notification() -> agent_client_protocol::v1::schema::SessionNotification {
        serde_json::from_value(serde_json::json!({
            "sessionId": "sess_1",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "hello"}
            }
        }))
        .expect("agent_message_chunk deserializes")
    }

    #[tokio::test]
    async fn routed_frame_is_dropped_after_turn_finishes() {
        let (tx, mut rx) = mpsc::channel(TURN_CHANNEL_CAPACITY);
        let shared = shared_fixture(
            SessionId::new("sess_1"),
            Some((7, tx.clone())),
            true,
            false,
            ModelSnapshot::default(),
        );
        let outcome = Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        });
        let held = shared.enqueue.lock().await;
        let release = async move {
            tokio::task::yield_now().await;
            drop(held);
        };
        tokio::join!(
            finish_turn(&shared, 7, &tx, outcome),
            route_notification(text_notification(), &shared),
            release,
        );
        assert!(matches!(
            rx.recv().await,
            Some(TurnEvent::Done(Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                ..
            })))
        ));
        assert!(rx.try_recv().is_err(), "frame must not follow Done");
        assert!(shared.turn.lock().expect("turn slot lock").is_none());
        assert!(!*shared.active.borrow());
    }

    #[test]
    fn file_uri_encodes_paths_as_rfc8089_urls() {
        assert_eq!(
            file_uri("/tmp/notes file 笔记.txt"),
            "file:///tmp/notes%20file%20%E7%AC%94%E8%AE%B0.txt"
        );
        assert_eq!(
            file_uri("C:/Users/a b/x%?#.txt"),
            "file:///C:/Users/a%20b/x%25%3F%23.txt"
        );
        assert_eq!(
            file_uri("C:\\Users\\a b\\x.txt"),
            "file:///C:/Users/a%20b/x.txt"
        );
    }

    #[tokio::test]
    async fn replay_frames_are_retained_while_session_load_is_inflight() {
        let shared = shared_fixture(
            SessionId::new("sess_1"),
            None,
            false,
            true,
            ModelSnapshot::default(),
        );
        route_notification(text_notification(), &shared).await;
        shared.replaying.store(false, Ordering::SeqCst);
        let replayed = std::mem::take(&mut *shared.replay.lock().expect("replay lock"));
        assert_eq!(
            replayed,
            vec![TurnFrame::Text {
                delta: "hello".to_owned()
            }]
        );
    }

    #[tokio::test]
    async fn routed_frame_is_enqueued_before_done_when_lock_won_first() {
        let (tx, mut rx) = mpsc::channel(TURN_CHANNEL_CAPACITY);
        let shared = shared_fixture(
            SessionId::new("sess_1"),
            Some((7, tx.clone())),
            true,
            false,
            ModelSnapshot::default(),
        );
        let outcome = Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        });
        let held = shared.enqueue.lock().await;
        let release = async move {
            tokio::task::yield_now().await;
            drop(held);
        };
        tokio::join!(
            route_notification(text_notification(), &shared),
            finish_turn(&shared, 7, &tx, outcome),
            release,
        );
        assert!(
            matches!(rx.recv().await, Some(TurnEvent::Frame(TurnFrame::Text { ref delta })) if delta == "hello")
        );
        assert!(matches!(
            rx.recv().await,
            Some(TurnEvent::Done(Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                ..
            })))
        ));
        assert!(rx.try_recv().is_err());
        assert!(shared.turn.lock().expect("turn slot lock").is_none());
        assert!(!*shared.active.borrow());
    }

    #[test]
    fn model_config_options_parse_ungrouped_grouped_and_legacy_shapes() {
        let ungrouped: Vec<SessionConfigOption> = serde_json::from_value(serde_json::json!([
            {
                "id": "mode",
                "name": "Mode",
                "type": "select",
                "currentValue": "code",
                "options": [{"value": "code", "name": "Code"}]
            },
            {
                "id": "model-sel",
                "name": "Model",
                "description": "Select model",
                "category": "model",
                "type": "select",
                "currentValue": "model-b",
                "options": [
                    {"value": "model-a", "name": "Model A", "description": "First"},
                    {"value": "model-b", "name": "Model B"}
                ]
            }
        ]))
        .expect("ungrouped config options deserialize");
        let (models, current) = parse_model_config_options(Some(&ungrouped));
        assert_eq!(
            models
                .iter()
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            ["model-a", "model-b"]
        );
        assert_eq!(models[0].display_name.as_deref(), Some("Model A"));
        assert_eq!(models[0].description.as_deref(), Some("First"));
        assert!(!models[0].is_default);
        assert!(models[1].is_default);
        assert_eq!(
            current.as_ref().map(|model| model.model_id.as_str()),
            Some("model-b")
        );

        let grouped: Vec<SessionConfigOption> = serde_json::from_value(serde_json::json!([{
            "id": "model",
            "name": "Model",
            "type": "select",
            "currentValue": "model-d",
            "options": [
                {"group": "fast", "name": "Fast", "options": [
                    {"value": "model-a", "name": "Model A"},
                    {"value": "model-b", "name": "Model B", "description": "Balanced"}
                ]},
                {"group": "deep", "name": "Deep", "options": [
                    {"value": "model-c", "name": "Model C"},
                    {"value": "model-d", "name": "Model D"}
                ]}
            ]
        }]))
        .expect("grouped config options deserialize");
        let (models, current) = parse_model_config_options(Some(&grouped));
        assert_eq!(
            models
                .iter()
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            ["model-a", "model-b", "model-c", "model-d"]
        );
        assert_eq!(models[1].description.as_deref(), Some("Balanced"));
        assert_eq!(
            models
                .iter()
                .filter(|model| model.is_default)
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            ["model-d"]
        );
        assert_eq!(
            current.as_ref().map(|model| model.model_id.as_str()),
            Some("model-d")
        );

        let (models, current) = parse_model_config_options(None);
        assert!(models.is_empty());
        assert!(current.is_none());
    }

    #[tokio::test]
    async fn dropping_session_aborts_connection_task() {
        let (session, _cancel_rx) = live_session("sess_1").await;
        let (dropped_tx, dropped_rx) = oneshot::channel();
        let signal = TaskDropSignal(Some(dropped_tx));
        let handle = tokio::spawn(async move {
            let _signal = signal;
            std::future::pending::<()>().await;
        });
        *session.connection_task.lock().expect("task lock") = Some(handle);
        drop(session);
        tokio::time::timeout(Duration::from_secs(2), dropped_rx)
            .await
            .expect("aborted task dropped")
            .expect("drop signal sent");
    }

    #[test]
    fn plan_update_maps_to_plan_frame_and_tool_updates_carry_structured_fields() {
        let plan: SessionUpdate = serde_json::from_value(serde_json::json!({
            "sessionUpdate": "plan",
            "entries": [
                {"content": "inspect", "priority": "high", "status": "pending"},
                {"content": "fix", "priority": "medium", "status": "in_progress"}
            ]
        }))
        .expect("plan update");
        assert_eq!(
            map_update(&plan),
            Some(TurnFrame::Plan {
                text: "inspect\nfix".to_owned()
            })
        );

        let running: SessionUpdate = serde_json::from_value(serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "in_progress",
            "content": [
                {
                    "type": "diff",
                    "path": "/tmp/fixture.rs",
                    "oldText": "old",
                    "newText": "new"
                }
            ],
            "rawOutput": {"exit_code": 3}
        }))
        .expect("running tool update");
        match map_update(&running).expect("running frame") {
            TurnFrame::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
            } => {
                assert_eq!(id, "call-1");
                assert_eq!(status, Some(ToolCallStatus::Running));
                assert_eq!(is_error, None);
                assert_eq!(exit_code, Some(3));
                assert_eq!(output, r#"{"exit_code":3}"#);
                let diff = diff.expect("diff content");
                assert!(diff.contains("/tmp/fixture.rs"));
                assert!(diff.contains("-old"));
                assert!(diff.contains("+new"));
            }
            other => panic!("unexpected frame: {other:?}"),
        }

        let failed: SessionUpdate = serde_json::from_value(serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-2",
            "status": "failed",
            "content": [{"type": "terminal", "terminalId": "term-1"}]
        }))
        .expect("failed tool update");
        match map_update(&failed).expect("failed frame") {
            TurnFrame::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
            } => {
                assert_eq!(id, "call-2");
                assert_eq!(output, "term-1");
                assert_eq!(status, Some(ToolCallStatus::Failed));
                assert_eq!(is_error, Some(true));
                assert_eq!(exit_code, None);
                assert_eq!(diff, None);
            }
            other => panic!("unexpected frame: {other:?}"),
        }

        let completed: SessionUpdate = serde_json::from_value(serde_json::json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-3",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "done"}}]
        }))
        .expect("completed tool update");
        assert_eq!(
            map_update(&completed),
            Some(TurnFrame::ToolCallUpdate {
                id: "call-3".to_owned(),
                output: "done".to_owned(),
                status: Some(ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: None,
            })
        );
    }

    #[test]
    fn actionable_peer_errors_classify_and_redact_upstream_detail() {
        for (message, expected) in [
            (
                "429 Too Many Requests: rate limit exceeded for API_KEY=sk-live-secret path=/Users/private/.config",
                Refusal::RateLimited,
            ),
            (
                concat!(
                    "insufficient_quota: billing limit reached for account=alice",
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
            let refusal = map_acp_error(AcpError::new(ErrorCode::INTERNAL_ERROR, message));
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
    }

    #[test]
    fn process_exit_does_not_overwrite_actionable_refusals() {
        for code in [
            Refusal::Unsupported,
            Refusal::InvalidInput,
            Refusal::CapabilityUnproven,
            Refusal::RateLimited,
            Refusal::QuotaExceeded,
            Refusal::ModelNotFound,
            Refusal::ContextOverflow,
            Refusal::HostAuthUnavailable,
            Refusal::Cancelled,
        ] {
            let refusal = refine_process_exit_refusal(
                refused(code, "actionable")
                    .with_stage(FailureStage::SessionNew)
                    .with_protocol_code(-32602),
                exit_status(7),
                false,
            );
            assert_eq!(refusal.code, code, "non-zero exit clobbered {code:?}");
            assert_eq!(refusal.message, "actionable");
            assert_eq!(refusal.stage(), Some(FailureStage::SessionNew));
            assert_eq!(refusal.exit_code(), Some(7));
            assert_eq!(refusal.protocol_code(), Some(-32602));
        }

        let generic = refine_process_exit_refusal(
            refused(Refusal::ProtocolError, "generic").with_stage(FailureStage::Initialize),
            exit_status(3),
            false,
        );
        assert_eq!(generic.code, Refusal::ProbeFailed);
        assert_eq!(generic.exit_code(), Some(3));
        assert_eq!(generic.stage(), Some(FailureStage::Initialize));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observe_leader_exit_returns_immediately_when_not_waiting() {
        let spec = SpawnSpec {
            program: Path::new("/bin/sh"),
            args: &[OsString::from("-c"), OsString::from("sleep 10")],
            cwd: Path::new("/tmp"),
            env: &[],
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        };
        let spawned = Supervisor::new().spawn(spec).await.expect("spawn sleeper");
        let (mut tree, _stdio) = spawned.into_parts();
        let deadlines = Deadlines::new();
        let started = Instant::now();
        let status = observe_leader_exit(&mut tree, &deadlines, false).await;
        assert!(status.is_none());
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "should not sleep waiting for live process exit: {:?}",
            started.elapsed()
        );
        let _ = tree.reclaim(deadlines.shutdown_request()).await;
    }

    #[tokio::test]
    async fn turn_guard_drop_aborts_spawned_prompt_task() {
        let (session, _cancel_rx) = live_session("sess_1").await;
        let (dropped_tx, dropped_rx) = oneshot::channel();
        let signal = TaskDropSignal(Some(dropped_tx));
        let task = tokio::spawn(async move {
            let _signal = signal;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        let (tx, _rx) = mpsc::channel(TURN_CHANNEL_CAPACITY);
        *session.shared.turn.lock().expect("turn slot lock") = Some((1, tx));
        session.shared.active.send_replace(true);
        drop(TurnGuard {
            shared: session.shared.clone(),
            connection: session.connection.clone(),
            session_id: session.session_id.clone(),
            turn_id: 1,
            task: Some(task),
            armed: true,
        });
        tokio::time::timeout(Duration::from_secs(2), dropped_rx)
            .await
            .expect("turn guard drop must abort spawned prompt task")
            .expect("drop signal sent");
        assert!(
            session
                .shared
                .turn
                .lock()
                .expect("turn slot lock")
                .is_none()
        );
        assert!(!*session.shared.active.borrow());
        assert_eq!(*session.shared.cancel_epoch.borrow(), 1);
    }

    #[tokio::test]
    async fn cancel_send_failure_resets_cancel_requested() {
        let (session, _cancel_rx) = live_session("sess_1").await;
        let (client_channel, agent_channel) = agent_client_protocol::Channel::duplex();
        let (conn_tx, conn_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = Client
                .v1()
                .name("closed-client")
                .connect_with(client_channel, async move |connection| {
                    let _ = conn_tx.send(connection.clone());
                    connection.incoming_closed().await;
                    Ok(())
                })
                .await;
        });
        let dead_connection = conn_rx.await.expect("connection");
        drop(agent_channel);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        let dead_session = AcpSession {
            id: SessionHandle::mint(),
            negotiated: Capabilities::default(),
            prompt_capabilities: PromptCapabilities::default(),
            connection: dead_connection,
            session_id: SessionId::new("sess_1"),
            shared: session.shared.clone(),
            process: Mutex::new(None),
            connection_task: Mutex::new(None),
            runtime: RuntimeHandle::mint(),
            timeouts: AcpTimeouts::default(),
            closed: AtomicBool::new(false),
            reclaim: ReclaimCoordinator::new(),
            prompt_dispatched: Arc::new(AtomicBool::new(false)),
        };
        dead_session.shared.active.send_replace(true);
        let error = dead_session
            .cancel()
            .await
            .expect_err("closed connection must fail cancel notification send");
        assert_eq!(error.stage(), Some(FailureStage::Cancel));
        assert!(
            !dead_session.shared.cancel_requested.load(Ordering::Acquire),
            "failed CancelNotification send must reset cancel_requested"
        );
    }

    #[tokio::test]
    async fn empty_config_option_response_preserves_concurrent_update() {
        let initial: Vec<SessionConfigOption> = serde_json::from_value(serde_json::json!([{
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "model-a",
            "options": [{"value": "model-a", "name": "Model A"}]
        }]))
        .expect("initial options");
        let (advertised, current) = parse_model_config_options(Some(&initial));
        let (session, _cancel_rx) = live_session_with_models(
            "sess_1",
            ModelSnapshot {
                advertised,
                current,
                config_options: Some(initial),
            },
        )
        .await;

        // Simulate a concurrent ConfigOptionUpdate arriving while the RPC is in flight.
        let concurrent: Vec<SessionConfigOption> = serde_json::from_value(serde_json::json!([{
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "model-a",
            "options": [
                {"value": "model-a", "name": "Model A"},
                {"value": "model-b", "name": "Model B"},
                {"value": "model-c", "name": "Model C"}
            ]
        }]))
        .expect("concurrent options");
        let (adv, cur) = parse_model_config_options(Some(&concurrent));
        *session.shared.models.lock().expect("models lock") = ModelSnapshot {
            advertised: adv,
            current: cur,
            config_options: Some(concurrent),
        };

        session.apply_config_option_update(&SessionConfigId::new("model"), "model-b", Vec::new());
        let models = session.advertised_models().await.expect("advertised");
        assert_eq!(models.len(), 3, "concurrent option must not be overwritten");
        assert_eq!(
            session
                .current_model()
                .await
                .expect("current")
                .map(|m| m.model_id),
            Some("model-b".to_owned())
        );
    }

    #[tokio::test]
    async fn interactive_permission_response_honors_close_cancel_and_timeout() {
        struct PendingApproval;
        #[async_trait::async_trait]
        impl ApprovalHandler for PendingApproval {
            async fn approve(
                &self,
                _request: ApprovalRequest,
            ) -> Result<ApprovalDecision, Refused> {
                std::future::pending().await
            }
        }

        let request: RequestPermissionRequest = serde_json::from_value(serde_json::json!({
            "sessionId": "sess_1",
            "toolCall": {
                "toolCallId": "tc-1",
                "title": "Run tool"
            },
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
            ]
        }))
        .expect("permission request");
        let handler = PendingApproval;

        // Timeout fails closed to reject.
        let shared = shared_fixture(
            SessionId::new("sess_1"),
            None,
            true,
            false,
            ModelSnapshot::default(),
        );
        let timed_out = interactive_permission_response(
            &request,
            Some(&handler),
            &shared,
            Duration::from_millis(20),
        )
        .await
        .expect("timeout returns fail-closed response");
        assert_eq!(
            timed_out.outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("reject"))
        );

        // Close cancels promptly.
        let shared = shared_fixture(
            SessionId::new("sess_1"),
            None,
            true,
            false,
            ModelSnapshot::default(),
        );
        shared.closed_watch.send_replace(true);
        let closed = tokio::time::timeout(
            Duration::from_millis(200),
            interactive_permission_response(
                &request,
                Some(&handler),
                &shared,
                Duration::from_secs(30),
            ),
        )
        .await
        .expect("closed watch must resolve promptly")
        .expect("cancelled response");
        assert_eq!(closed.outcome, RequestPermissionOutcome::Cancelled);

        // Cancel cancels promptly even if the waiter is polled only after
        // TurnGuard::drop completes synchronously.
        let (session, _cancel_rx) = live_session("sess_1").await;
        let (tx, _rx) = mpsc::channel(TURN_CHANNEL_CAPACITY);
        *session.shared.turn.lock().expect("turn slot lock") = Some((1, tx));
        session.shared.active.send_replace(true);
        let response_fut = interactive_permission_response(
            &request,
            Some(&handler),
            &session.shared,
            Duration::from_secs(30),
        );
        tokio::pin!(response_fut);
        // Poll once so the waiter subscribes to cancel_epoch.
        std::future::poll_fn(|cx| {
            assert!(response_fut.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        // Synchronous TurnGuard::drop bumps cancel_epoch without pulsing back.
        drop(TurnGuard {
            shared: session.shared.clone(),
            connection: session.connection.clone(),
            session_id: session.session_id.clone(),
            turn_id: 1,
            task: None,
            armed: true,
        });
        let cancelled = tokio::time::timeout(Duration::from_millis(200), &mut response_fut)
            .await
            .expect("cancel epoch must wake waiter promptly after TurnGuard::drop")
            .expect("cancelled response");
        assert_eq!(cancelled.outcome, RequestPermissionOutcome::Cancelled);
        assert_eq!(
            close_reclaim_mode(&session.shared),
            (
                crate::supervise::ReclaimReason::Cancelled,
                AbortObservation::Requested,
            ),
            "dropped unsettled turn must preserve Cancelled close reason"
        );

        // Pre-existing cancel_requested also returns Cancelled immediately.
        let shared = shared_fixture(
            SessionId::new("sess_1"),
            None,
            true,
            false,
            ModelSnapshot::default(),
        );
        shared.cancel_requested.store(true, Ordering::Release);
        let cancelled = tokio::time::timeout(
            Duration::from_millis(200),
            interactive_permission_response(
                &request,
                Some(&handler),
                &shared,
                Duration::from_secs(30),
            ),
        )
        .await
        .expect("pre-set cancel_requested must resolve promptly")
        .expect("cancelled response");
        assert_eq!(cancelled.outcome, RequestPermissionOutcome::Cancelled);
    }
}
