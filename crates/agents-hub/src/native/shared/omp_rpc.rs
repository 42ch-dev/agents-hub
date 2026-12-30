//! Supervised `omp --mode rpc` PureReasoning driver.
//!
//! The process is owned by the kernel supervisor: pinned argv/environment, a
//! bounded JSON-lines transport, finite deadlines, zero prompt writes before a
//! complete prelude, and a process-tree reclaim ladder on cancellation/close.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::catalog::cli::parse_available_models;
use crate::catalog::{CatalogCwd, DEFAULT_CATALOG_BUDGET};
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, ProcessTree, ReclaimBudget, ReclaimProof, ReclaimReason,
    ReclaimRequest, SpawnSpec, StdioMode, Supervisor, TreeExit, ensure_reclaimed,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, Destination,
    Driver, DriverId, FrameSink, HostAuthStatus, ModelCatalog, ProbeReport, PureReasoning,
    PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionHandle,
    SessionOptions, SessionProfile, StopReason, Transport, TurnFrame, TurnOutcome, TurnRequest,
    Usage, UsageFrame, VerifiedRuntime,
};
use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::contracts::{ExtraArgPolicy, compose_launch_args};
use crate::native::pure::omp_rpc as pure_omp;
use crate::refusal::{FailureStage, host_auth_unavailable, upstream_refusal};

const SEALED_ARGS: &[&str] = &[
    "--mode",
    "rpc",
    "--no-session",
    "--no-tools",
    "--no-context-files",
    "--no-rules",
    "--no-skills",
    "--no-extensions",
    "--no-lsp",
    "--no-pty",
    "--no-judge",
    "--no-spotlight",
    "--no-title",
    "--no-ui",
];
const SEALED_OPTIONS: &[&str] = &[
    "--mode",
    "--no-session",
    "--no-tools",
    "--no-context-files",
    "--no-rules",
    "--no-skills",
    "--no-extensions",
    "--no-lsp",
    "--no-pty",
    "--no-judge",
    "--no-spotlight",
    "--no-title",
    "--no-ui",
    "--thinking",
    "--model",
    "--config",
    "--system-prompt",
    "--append-system-prompt",
    "--offline",
];
const COMMAND_BUDGET: Duration = Duration::from_secs(10);
const READY_BUDGET: Duration = Duration::from_secs(60);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};
const MAX_LINE_BYTES: usize = 1024 * 1024;
const MAX_REASSEMBLED_BYTES: usize = 64 * 1024 * 1024;
const MAX_PENDING_CHUNKS: usize = 64;
const MAX_STDERR_TAIL_BYTES: usize = 4096;
const SAFE_STDERR_CODES: &[&str] = &[
    "EACCES",
    "EAGAIN",
    "EBUSY",
    "ECONNABORTED",
    "ECONNREFUSED",
    "ECONNRESET",
    "EDEADLK",
    "EEXIST",
    "EFAULT",
    "EHOSTUNREACH",
    "EINTR",
    "EINVAL",
    "EIO",
    "EISDIR",
    "ELOOP",
    "EMFILE",
    "ENAMETOOLONG",
    "ENETUNREACH",
    "ENFILE",
    "ENOBUFS",
    "ENOENT",
    "ENOEXEC",
    "ENOMEM",
    "ENOSPC",
    "ENOTCONN",
    "ENOTDIR",
    "ENOTEMPTY",
    "ENOTSOCK",
    "ENOTSUP",
    "EOPNOTSUPP",
    "EOVERFLOW",
    "EPERM",
    "EPIPE",
    "EPROTO",
    "ERANGE",
    "EROFS",
    "ESPIPE",
    "ESRCH",
    "ETIMEDOUT",
    "EWOULDBLOCK",
    "EXDEV",
];
const RPC_PROTOCOL: &str = "omp-rpc";
const CATALOG_STATE_BUDGET: Duration = Duration::from_secs(2);
const OFFLINE_OVERLAY: &str = r#"{"models": {"offline": true, "noJudge": true, "noSpotlight": true}, "update": {"auto": false}, "telemetry": {"otlpExportEnabled": false}}"#;

fn refused(code: Refusal, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
        source: None,
        prompt_dispatched: false,
    }
}

fn protocol_error(message: impl Into<String>) -> Refused {
    refused(Refusal::ProtocolError, message)
}

fn parse_usage(value: &Value) -> Option<Usage> {
    let object = value.as_object()?;
    let input = ["input", "inputTokens", "input_tokens"]
        .into_iter()
        .find_map(|key| object.get(key).and_then(Value::as_u64));
    let output = ["output", "outputTokens", "output_tokens"]
        .into_iter()
        .find_map(|key| object.get(key).and_then(Value::as_u64));
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(Usage::new(input.unwrap_or(0), output.unwrap_or(0)))
}

fn add_usage(total: &mut Option<Usage>, delta: Usage) {
    match total {
        Some(existing) => {
            existing.input_tokens = existing.input_tokens.saturating_add(delta.input_tokens);
            existing.output_tokens = existing.output_tokens.saturating_add(delta.output_tokens);
        }
        None => *total = Some(delta),
    }
}

fn parse_message_update(frame: &Map<String, Value>) -> Result<Option<TurnFrame>, Refused> {
    let event = frame
        .get("assistantMessageEvent")
        .and_then(Value::as_object)
        .ok_or_else(|| protocol_error("omp RPC message_update is missing assistantMessageEvent"))?;
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| protocol_error("omp RPC assistant event type is invalid"))?;
    match event_type {
        "text_delta" => {
            let delta = event
                .get("delta")
                .and_then(Value::as_str)
                .ok_or_else(|| protocol_error("omp RPC text delta is missing"))?;
            Ok(Some(TurnFrame::Text {
                delta: delta.to_owned(),
            }))
        }
        "thinking_delta" => {
            let delta = event
                .get("delta")
                .and_then(Value::as_str)
                .ok_or_else(|| protocol_error("omp RPC thinking delta is missing"))?;
            Ok(Some(TurnFrame::Thought {
                delta: delta.to_owned(),
            }))
        }
        _ => Ok(None),
    }
}

#[derive(Debug, Clone, Copy)]
struct Timeouts {
    command: Duration,
    ready: Duration,
    catalog: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            command: COMMAND_BUDGET,
            ready: READY_BUDGET,
            catalog: DEFAULT_CATALOG_BUDGET,
        }
    }
}

/// Explicit protocol-step deadline budgets.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct OmpRpcTimeouts {
    /// Bound for one command response.
    pub command: Duration,
    /// Bound from spawn to the unsolicited ready frame.
    pub ready: Duration,
}

impl OmpRpcTimeouts {
    /// Creates explicit protocol-step budgets.
    #[must_use]
    pub fn new(command: Duration, ready: Duration) -> Self {
        Self { command, ready }
    }

    /// Replaces the command response budget.
    #[must_use]
    pub fn with_command(mut self, command: Duration) -> Self {
        self.command = command;
        self
    }

    /// Replaces the ready-frame budget.
    #[must_use]
    pub fn with_ready(mut self, ready: Duration) -> Self {
        self.ready = ready;
        self
    }
}

impl From<OmpRpcTimeouts> for Timeouts {
    fn from(timeouts: OmpRpcTimeouts) -> Self {
        Self {
            command: timeouts.command,
            ready: timeouts.ready,
            catalog: DEFAULT_CATALOG_BUDGET,
        }
    }
}

/// Driver for the supervised `omp --mode rpc` PureReasoning adapter.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct OmpRpcDriver {
    timeouts: Timeouts,
}

impl Default for OmpRpcDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl OmpRpcDriver {
    fn open_session(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        if options.profile != SessionProfile::PureReasoning {
            return Err(refused(
                Refusal::Unsupported,
                "omp RPC supports only PureReasoning sessions",
            )
            .with_stage(FailureStage::SessionNew));
        }
        let binding = verified
            .binding_matching(
                options.profile,
                options.binding.as_deref(),
                &self.transport(),
            )
            .ok_or_else(|| {
                refused(
                    Refusal::Unsupported,
                    "runtime has no matching binding for profile",
                )
                .with_stage(FailureStage::SessionNew)
            })?;
        if !matches!(&binding.transport, Transport::Rpc { protocol, .. } if protocol.as_str() == RPC_PROTOCOL)
        {
            return Err(
                refused(Refusal::Unsupported, "runtime transport is not omp RPC")
                    .with_stage(FailureStage::SessionNew),
            );
        }
        compose_launch_args(
            SEALED_ARGS,
            SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Append,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let cwd = fs::canonicalize(&options.cwd).map_err(|_| {
            refused(
                Refusal::InvalidInput,
                "omp RPC working directory is missing",
            )
            .with_stage(FailureStage::SessionNew)
        })?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "omp RPC working directory is not a directory",
            )
            .with_stage(FailureStage::SessionNew));
        }
        let capabilities = support_levels()
            .narrowed(&Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            })
            .to_capabilities();
        Ok(Box::new(OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities,
            timeouts: self.timeouts,
            runtime: runtime.clone(),
            registry: registry.clone(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: AsyncMutex::new(()),
            process: AsyncMutex::new(None),
            reclaim: ReclaimShared::new(),
            extra_args: binding.transport.args().to_vec(),
            env: crate::supervise::env::spawn_overlay(&options.env),
        }))
    }

    /// Creates a driver with the finite kernel deadlines.
    #[must_use]
    pub fn new() -> Self {
        Self {
            timeouts: Timeouts::default(),
        }
    }

    /// Creates a driver with explicit deadline budgets.
    #[must_use]
    pub fn with_timeouts(timeouts: OmpRpcTimeouts) -> Self {
        Self {
            timeouts: timeouts.into(),
        }
    }

    /// Overrides the catalog read budget without changing command/ready/result bounds.
    #[must_use]
    pub fn with_catalog_timeout(mut self, catalog: Duration) -> Self {
        self.timeouts.catalog = catalog;
        self
    }
}

fn write_private_overlay(path: &Path) -> Result<(), Refused> {
    use std::io::Write;

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|_| {
        refused(
            Refusal::SpawnFailed,
            "omp RPC offline overlay cannot be written",
        )
    })?;
    file.write_all(OFFLINE_OVERLAY.as_bytes()).map_err(|_| {
        refused(
            Refusal::SpawnFailed,
            "omp RPC offline overlay cannot be written",
        )
    })
}

#[derive(Default)]
struct StderrTail {
    bytes: u64,
    tail: Vec<u8>,
}

impl StderrTail {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes = self.bytes.saturating_add(chunk.len() as u64);
        if chunk.len() >= MAX_STDERR_TAIL_BYTES {
            self.tail.clear();
            self.tail
                .extend_from_slice(&chunk[chunk.len() - MAX_STDERR_TAIL_BYTES..]);
            return;
        }
        let overflow = self.tail.len() + chunk.len();
        if overflow > MAX_STDERR_TAIL_BYTES {
            self.tail.drain(..overflow - MAX_STDERR_TAIL_BYTES);
        }
        self.tail.extend_from_slice(chunk);
    }

    fn safe_code(&self) -> Option<&'static str> {
        let text = String::from_utf8_lossy(&self.tail);
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .find_map(|token| {
                SAFE_STDERR_CODES
                    .iter()
                    .copied()
                    .find(|code| *code == token)
            })
    }

    fn contains_missing_default_model(&self) -> bool {
        const MARKER: &[u8] = b"No default model selected";
        self.tail
            .windows(MARKER.len())
            .any(|window| window == MARKER)
    }

    fn is_auth_failure(&self) -> bool {
        is_auth_failure_text(&String::from_utf8_lossy(&self.tail))
    }
}

fn is_auth_failure_text(text: &str) -> bool {
    let bounded = text
        .char_indices()
        .nth(4096)
        .map_or(text, |(index, _)| &text[..index]);
    let lower = bounded.to_ascii_lowercase();
    [
        "unauthorized",
        "not logged in",
        "login required",
        "/login",
        "invalid api key",
        "no api key",
        "missing api key",
        "authentication required",
        "authentication failed",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn failed_response_error(frame: &Map<String, Value>, message: &str) -> Refused {
    let nested_message = frame
        .get("error")
        .and_then(Value::as_object)
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str);
    let detail = ["error", "message"]
        .iter()
        .filter_map(|key| frame.get(*key).and_then(Value::as_str))
        .chain(nested_message)
        .collect::<Vec<_>>()
        .join(" ");
    let refusal = if is_auth_failure_text(&detail) {
        host_auth_unavailable(DriverId::OmpRpc)
    } else {
        upstream_refusal(Refusal::ProtocolError, message, &detail)
    };
    let protocol_code = frame.get("code").and_then(Value::as_i64).or_else(|| {
        frame
            .get("error")
            .and_then(Value::as_object)
            .and_then(|error| error.get("code"))
            .and_then(Value::as_i64)
    });
    match protocol_code {
        Some(code) => refusal.with_protocol_code(code),
        None => refusal,
    }
}

const MISSING_DEFAULT_MODEL_MESSAGE: &str =
    "omp RPC exited before ready: no default model selected";

fn map_catalog_error(error: Refused, pre_ready: bool, stderr: &StderrTail) -> Refused {
    let mapped = if error.code == Refusal::ProtocolError && stderr.is_auth_failure() {
        host_auth_unavailable(DriverId::OmpRpc).with_observed_codes(&error)
    } else if pre_ready
        && error.code == Refusal::ProtocolError
        && stderr.contains_missing_default_model()
    {
        refused(Refusal::ProbeFailed, MISSING_DEFAULT_MODEL_MESSAGE).with_observed_codes(&error)
    } else {
        error
    };
    mapped.with_stage(FailureStage::Catalog)
}

fn append_catalog_stderr(mut error: Refused, stderr: &StderrTail) -> Refused {
    if error.code == Refusal::HostAuthUnavailable {
        return error;
    }
    if stderr.bytes > 0 {
        error.message = match stderr.safe_code() {
            Some(code) => format!(
                "{} (stderr: {} bytes, code: {code})",
                error.message, stderr.bytes
            ),
            None => format!("{} (stderr: {} bytes)", error.message, stderr.bytes),
        };
    }
    error
}

async fn drain_stderr(mut stderr: ChildStderr, state: Arc<Mutex<StderrTail>>) {
    use tokio::io::AsyncReadExt;

    let mut buffer = [0_u8; MAX_STDERR_TAIL_BYTES];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let mut state = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.push(&buffer[..read]);
            }
        }
    }
}

fn apply_default_destination(mut catalog: ModelCatalog, state: &Value) -> ModelCatalog {
    let Some((provider, model_id)) = pure_omp::default_destination(state) else {
        return catalog;
    };
    let matched = catalog.providers.iter_mut().any(|entry| {
        if entry.id != provider {
            return false;
        }
        let Some(model) = entry
            .models
            .iter_mut()
            .find(|model| model.model_id == model_id)
        else {
            return false;
        };
        entry.is_default = true;
        model.is_default = true;
        true
    });
    if !matched {
        return catalog;
    }
    catalog.default_provider = Some(provider);
    catalog.default_model = Some(model_id);
    catalog
}

async fn read_catalog(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    timeouts: Timeouts,
    listing: bool,
    binding_id: Option<&str>,
) -> Result<ModelCatalog, Refused> {
    let verified = registry.resolve(runtime)?;
    registry.revalidate(runtime)?;
    let transport = if listing {
        verified
            .catalog_binding()
            .ok_or_else(|| refused(Refusal::Unsupported, "runtime has no catalog binding"))?
            .transport
            .clone()
    } else {
        verified
            .binding_matching(SessionProfile::PureReasoning, binding_id, &rpc_transport())
            .ok_or_else(|| refused(Refusal::Unsupported, "runtime has no PureReasoning binding"))?
            .transport
            .clone()
    };
    if !matches!(&transport, Transport::Rpc { protocol, .. } if protocol.as_str() == RPC_PROTOCOL) {
        return Err(refused(
            Refusal::Unsupported,
            "runtime transport is not omp RPC",
        ));
    }
    let cwd = CatalogCwd::new()?;
    let overlay_file = cwd.path().join("offline-overlay.yml");
    write_private_overlay(&overlay_file)?;
    let overlay_path = fs::canonicalize(&overlay_file).unwrap_or_else(|_| overlay_file.clone());
    let overlay_arg = overlay_path.to_string_lossy().into_owned();
    let sealed_tail = ["--config", overlay_arg.as_str(), "--offline"];
    let sealed_refs: Vec<&str> = SEALED_ARGS.iter().copied().chain(sealed_tail).collect();
    let composed = compose_launch_args(
        &sealed_refs,
        SEALED_OPTIONS,
        transport.args(),
        ExtraArgPolicy::Append,
    )?;
    let args: Vec<OsString> = composed.iter().map(OsString::from).collect();
    let spec = SpawnSpec {
        program: verified.canonical.as_path(),
        args: &args,
        cwd: cwd.path(),
        env: &[],
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Piped,
    };
    let supervisor = Supervisor::new();
    let (spawned, stderr) = supervisor.spawn_with_stderr(spec).await.map_err(|error| {
        Refused {
            code: Refusal::SpawnFailed,
            message: "omp RPC catalog process failed to start".to_owned(),
            source: Some(Box::new(error)),
            prompt_dispatched: false,
        }
        .with_stage(FailureStage::Catalog)
    })?;
    let (tree, stdio) = spawned.into_parts();
    let stderr_state = Arc::new(Mutex::new(StderrTail::default()));
    let stderr_task = tokio::spawn(drain_stderr(stderr, Arc::clone(&stderr_state)));
    let (sender, frames) = mpsc::channel(64);
    let reader = tokio::spawn(read_frames(stdio.stdout, sender));
    let consent = Destination {
        provider: String::new(),
        model_id: String::new(),
        api: String::new(),
        base_url: String::new(),
    };
    let mut process = Process {
        run_dir: None,
        stdin: Some(stdio.stdin),
        tree: Some(tree),
        frames,
        reader,
        stderr_task: Some(stderr_task),
        stderr: Arc::clone(&stderr_state),
        next_id: 0,
        ready: false,
        inbox_failure: None,
        matched_assistant: false,
        turn_usage: None,
        consent: consent.clone(),
    };
    let cancel_requested = AtomicBool::new(false);
    let cancel_notify = Notify::new();
    let pre_ready = AtomicBool::new(true);
    let catalog_deadline = Instant::now() + timeouts.catalog;
    let result = tokio::time::timeout(timeouts.catalog, async {
        handshake(
            &mut process,
            timeouts,
            &cancel_requested,
            &cancel_notify,
            &consent,
        )
        .await?;
        pre_ready.store(false, Ordering::Release);
        let data = request(
            &mut process,
            "models",
            "get_available_models",
            Map::new(),
            timeouts.catalog,
            &cancel_requested,
            &cancel_notify,
            &consent,
        )
        .await?;
        parse_available_models(&data)
    })
    .await
    .unwrap_or_else(|_| Err(Refused::from(Refusal::Timeout)));
    let result = match result {
        Ok(providers) => {
            let mut catalog =
                ModelCatalog::customizable(CatalogSource::OmpRpcAvailableModels, providers);
            if listing {
                let remaining = catalog_deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    let state_budget = remaining.min(CATALOG_STATE_BUDGET);
                    if let Ok(state) = request(
                        &mut process,
                        "state",
                        "get_state",
                        Map::new(),
                        state_budget,
                        &cancel_requested,
                        &cancel_notify,
                        &consent,
                    )
                    .await
                    {
                        catalog = apply_default_destination(catalog, &state);
                    }
                }
            }
            Ok(catalog)
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(catalog) => {
            if let Some(task) = process.stderr_task.take() {
                task.abort();
            }
            let proof = reclaim_process(
                process,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            )
            .await;
            ensure_reclaimed(proof)?;
            Ok(catalog.sanitized())
        }
        Err(error) => {
            let proof = reclaim_process(
                process,
                reclaim_reason_for(&error),
                reclaim_abort_for(&error),
            )
            .await;
            let reclaim = ensure_reclaimed(proof);
            let state = stderr_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let error = map_catalog_error(error, pre_ready.load(Ordering::Acquire), &state);
            let error = with_reclaim_verdict(error, reclaim);
            Err(append_catalog_stderr(error, &state))
        }
    }
}

fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: false,
        mcp_injection: false,
        resume: false,
    }
}

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::NotImplemented,
        mcp_injection: CapabilitySupport::NotImplemented,
        resume: CapabilitySupport::NotImplemented,
    }
}

fn pure_reasoning_support() -> PureReasoningSupport {
    PureReasoningSupport::all(CapabilitySupport::Supported)
}

fn rpc_transport() -> Transport {
    Transport::Rpc {
        protocol: RPC_PROTOCOL.to_owned(),
        args: Vec::new(),
    }
}

#[async_trait]
impl Driver for OmpRpcDriver {
    fn id(&self) -> DriverId {
        DriverId::OmpRpc
    }

    fn transport(&self) -> Transport {
        rpc_transport()
    }

    fn declared(&self) -> Capabilities {
        declared_capabilities()
    }

    fn support(&self) -> CapabilitySupportSet {
        support_levels()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::PureReasoning]
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        pure_reasoning_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        matches!(source, CatalogSource::OmpRpcAvailableModels)
    }

    fn supports_session_env(&self) -> bool {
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
        if profile != SessionProfile::PureReasoning {
            return Err(refused(
                Refusal::Unsupported,
                "omp RPC supports only PureReasoning sessions",
            )
            .with_stage(FailureStage::SessionNew));
        }
        let started = Instant::now();
        read_catalog(runtime, registry, self.timeouts, false, binding_id)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        let support = self.support();
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: DriverId::OmpRpc,
            profile,
            negotiated: support.to_capabilities(),
            support,
            supported_profiles: vec![SessionProfile::PureReasoning],
            pure_reasoning_support: pure_reasoning_support(),
            structured_shot_support: self.structured_shot_support(),
            host_auth: HostAuthStatus::Unobserved,
            handshake: started.elapsed(),
        })
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        read_catalog(runtime, registry, self.timeouts, true, None)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))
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
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))
    }
}

enum FrameEvent {
    Frame(Map<String, Value>),
    Fatal(Refusal),
    Closed,
}

struct PendingChunk {
    count: u64,
    byte_length: u64,
    next_index: u64,
    data: Vec<Vec<u8>>,
    total: usize,
}

struct FrameAssembler {
    max_line_bytes: usize,
    max_reassembled_bytes: usize,
    max_pending_chunks: usize,
    pending: BTreeMap<String, PendingChunk>,
    pending_bytes: usize,
    pending_parts: usize,
}

impl Default for FrameAssembler {
    fn default() -> Self {
        Self {
            max_line_bytes: MAX_LINE_BYTES,
            max_reassembled_bytes: MAX_REASSEMBLED_BYTES,
            max_pending_chunks: MAX_PENDING_CHUNKS,
            pending: BTreeMap::new(),
            pending_bytes: 0,
            pending_parts: 0,
        }
    }
}

impl FrameAssembler {
    fn push_line(&mut self, line: &str) -> Result<Vec<Map<String, Value>>, Refused> {
        if line.len() > self.max_line_bytes {
            return Err(protocol_error("omp RPC line exceeds the 1 MiB limit"));
        }
        let value: Value = serde_json::from_str(line)
            .map_err(|_| protocol_error("omp RPC line is not valid JSON"))?;
        let Some(frame) = value.as_object().cloned() else {
            return Err(protocol_error("omp RPC line is not a JSON object"));
        };
        if frame.get("type").and_then(Value::as_str) != Some("rpc_chunk") {
            return Ok(vec![frame]);
        }
        let chunk_id = match frame.get("chunkId") {
            Some(Value::String(id)) if !id.is_empty() => id.clone(),
            _ => return Err(protocol_error("omp RPC chunk has no chunkId")),
        };
        let index = frame
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| protocol_error("omp RPC chunk index is invalid"))?;
        let count = frame
            .get("count")
            .and_then(Value::as_u64)
            .filter(|count| *count > 0)
            .ok_or_else(|| protocol_error("omp RPC chunk count is invalid"))?;
        let byte_length = frame
            .get("byteLength")
            .and_then(Value::as_u64)
            .filter(|length| *length > 0)
            .ok_or_else(|| protocol_error("omp RPC chunk byteLength is invalid"))?;
        if count > self.max_pending_chunks as u64 || count > byte_length {
            return Err(protocol_error("omp RPC chunk count is invalid"));
        }
        if byte_length > self.max_reassembled_bytes as u64 {
            return Err(protocol_error(
                "omp RPC reassembled frame exceeds the 64 MiB limit",
            ));
        }
        let data = frame
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| protocol_error("omp RPC chunk has no data"))?;
        let bytes =
            decode_base64(data).map_err(|_| protocol_error("omp RPC chunk data is not base64"))?;
        if bytes.is_empty() {
            return Err(protocol_error("omp RPC chunk makes no progress"));
        }
        let bytes_len = bytes.len();

        if let Some(chunk) = self.pending.get_mut(&chunk_id) {
            if chunk.count != count || chunk.byte_length != byte_length {
                return Err(protocol_error(
                    "omp RPC chunk metadata changed inside one frame",
                ));
            }
            if index != chunk.next_index {
                return Err(protocol_error(
                    "omp RPC chunk indices are missing or out of order",
                ));
            }
            let new_total = chunk.total + bytes_len;
            if new_total > self.max_reassembled_bytes
                || new_total as u64 > byte_length
                || self.pending_bytes + bytes_len > self.max_reassembled_bytes
                || self.pending_parts + 1 > self.max_pending_chunks
            {
                return Err(protocol_error(
                    "omp RPC reassembled frame exceeds the pending bounds",
                ));
            }
            chunk.data.push(bytes);
            chunk.total = new_total;
            chunk.next_index += 1;
            self.pending_bytes += bytes_len;
            self.pending_parts += 1;
            if chunk.next_index != chunk.count {
                return Ok(Vec::new());
            }
            let chunk = self
                .pending
                .remove(&chunk_id)
                .expect("completed pending chunk exists");
            self.pending_bytes -= chunk.total;
            self.pending_parts -= chunk.data.len();
            if chunk.total as u64 != chunk.byte_length {
                return Err(protocol_error(
                    "omp RPC reassembled frame has the wrong byte length",
                ));
            }
            let mut complete = Vec::with_capacity(chunk.total);
            for part in chunk.data {
                complete.extend_from_slice(&part);
            }
            return Ok(vec![finalize_frame(complete)?]);
        }

        if index != 0 {
            return Err(protocol_error("omp RPC chunk does not start at index 0"));
        }
        if self.pending.len() >= self.max_pending_chunks {
            return Err(protocol_error("too many pending omp RPC frames"));
        }
        if bytes_len > self.max_reassembled_bytes
            || self.pending_bytes + bytes_len > self.max_reassembled_bytes
            || bytes_len as u64 > byte_length
            || self.pending_parts + 1 > self.max_pending_chunks
        {
            return Err(protocol_error(
                "omp RPC reassembled frame exceeds the pending bounds",
            ));
        }
        if count == 1 {
            if bytes_len as u64 != byte_length {
                return Err(protocol_error(
                    "omp RPC reassembled frame has the wrong byte length",
                ));
            }
            return Ok(vec![finalize_frame(bytes)?]);
        }
        self.pending_bytes += bytes_len;
        self.pending_parts += 1;
        self.pending.insert(
            chunk_id,
            PendingChunk {
                count,
                byte_length,
                next_index: 1,
                data: vec![bytes],
                total: bytes_len,
            },
        );
        Ok(Vec::new())
    }
}

fn finalize_frame(bytes: Vec<u8>) -> Result<Map<String, Value>, Refused> {
    let text = String::from_utf8(bytes)
        .map_err(|_| protocol_error("omp RPC reassembled frame is not UTF-8"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| protocol_error("omp RPC reassembled frame is not valid JSON"))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| protocol_error("omp RPC reassembled frame is not a JSON object"))
}

fn decode_base64(input: &str) -> Result<Vec<u8>, ()> {
    let mut values = Vec::with_capacity(input.len());
    let mut padding = 0usize;
    let mut seen_padding = false;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                seen_padding = true;
                padding += 1;
                if padding > 2 {
                    return Err(());
                }
                continue;
            }
            _ => return Err(()),
        };
        if seen_padding {
            return Err(());
        }
        values.push(value);
    }
    if values.len() % 4 == 1 {
        return Err(());
    }
    if padding > 0
        && (!(values.len() + padding).is_multiple_of(4) || padding != (4 - values.len() % 4) % 4)
    {
        return Err(());
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    let (chunks, remainder) = values.as_chunks::<4>();
    for chunk in chunks {
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        out.push((chunk[1] << 4) | (chunk[2] >> 2));
        out.push((chunk[2] << 6) | chunk[3]);
    }
    match remainder {
        [] => {}
        [first, second] => {
            out.push((first << 2) | (second >> 4));
        }
        [first, second, third] => {
            out.push((first << 2) | (second >> 4));
            out.push((second << 4) | (third >> 2));
        }
        _ => return Err(()),
    }
    Ok(out)
}

async fn read_frames(stdout: ChildStdout, sender: mpsc::Sender<FrameEvent>) {
    let mut reader = BufReader::new(stdout);
    let mut assembler = FrameAssembler::default();
    loop {
        match crate::driver_io::read_line_limited(&mut reader, MAX_LINE_BYTES).await {
            Ok(None) => {
                let _ = sender.send(FrameEvent::Closed).await;
                break;
            }
            Ok(Some(line)) => {
                if line.is_empty() {
                    continue;
                }
                let Ok(text) = std::str::from_utf8(&line) else {
                    let _ = sender.send(FrameEvent::Fatal(Refusal::ProtocolError)).await;
                    break;
                };
                match assembler.push_line(text) {
                    Ok(frames) => {
                        for frame in frames {
                            if sender.send(FrameEvent::Frame(frame)).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(error) => {
                        let _ = sender.send(FrameEvent::Fatal(error.code)).await;
                        break;
                    }
                }
            }
            Err(()) => {
                let _ = sender.send(FrameEvent::Fatal(Refusal::ProtocolError)).await;
                break;
            }
        }
    }
}

struct Process {
    run_dir: Option<PathBuf>,
    stdin: Option<ChildStdin>,
    tree: Option<ProcessTree>,
    frames: mpsc::Receiver<FrameEvent>,
    reader: JoinHandle<()>,
    stderr_task: Option<JoinHandle<()>>,
    stderr: Arc<Mutex<StderrTail>>,
    next_id: u64,
    ready: bool,
    inbox_failure: Option<Refusal>,
    matched_assistant: bool,
    turn_usage: Option<Usage>,
    consent: Destination,
}

impl Drop for Process {
    fn drop(&mut self) {
        self.reader.abort();
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
        if let Some(run_dir) = self.run_dir.take() {
            let _ = fs::remove_dir_all(run_dir);
        }
    }
}

impl Process {
    fn next_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    fn observe(
        &mut self,
        frame: &Map<String, Value>,
        consent: &Destination,
    ) -> Result<bool, Refused> {
        match frame.get("type").and_then(Value::as_str) {
            Some("retry_fallback_applied") => {
                self.inbox_failure = Some(Refusal::ProtocolError);
                Err(protocol_error("omp RPC used a fallback"))
            }
            Some("message_end") => {
                let Some(message) = frame.get("message").and_then(Value::as_object) else {
                    return Ok(false);
                };
                if message.get("role").and_then(Value::as_str) != Some("assistant") {
                    return Ok(false);
                }
                let provider = message.get("provider").and_then(Value::as_str);
                let model = message.get("model").and_then(Value::as_str);
                if provider != Some(consent.provider.as_str())
                    || model != Some(consent.model_id.as_str())
                {
                    self.inbox_failure = Some(Refusal::ProtocolError);
                    return Err(protocol_error(
                        "omp assistant identity differs from the consent",
                    ));
                }
                if let Some(upstream) = message.get("upstreamProvider")
                    && upstream.as_str() != Some(consent.provider.as_str())
                {
                    self.inbox_failure = Some(Refusal::UpstreamChanged);
                    return Err(refused(
                        Refusal::UpstreamChanged,
                        "omp upstream provider differs from the consent",
                    ));
                }
                if let Some(upstream) = message.get("upstreamModel")
                    && upstream.as_str() != Some(consent.model_id.as_str())
                {
                    self.inbox_failure = Some(Refusal::UpstreamChanged);
                    return Err(refused(
                        Refusal::UpstreamChanged,
                        "omp upstream model differs from the consent",
                    ));
                }
                self.matched_assistant = true;
                if let Some(usage) = message.get("usage").and_then(parse_usage) {
                    add_usage(&mut self.turn_usage, usage);
                    return Ok(true);
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    async fn next_frame(
        &mut self,
        deadline: Option<Instant>,
        cancel_requested: &AtomicBool,
        cancel_notify: &Notify,
        consent: &Destination,
    ) -> Result<Map<String, Value>, Refused> {
        self.next_frame_streaming(deadline, cancel_requested, cancel_notify, consent, None)
            .await
            .map(|(frame, _)| frame)
    }

    async fn next_frame_streaming(
        &mut self,
        deadline: Option<Instant>,
        cancel_requested: &AtomicBool,
        cancel_notify: &Notify,
        consent: &Destination,
        mut sink: Option<&mut dyn FrameSink>,
    ) -> Result<(Map<String, Value>, bool), Refused> {
        let mut streamed_text = false;
        loop {
            if let Some(code) = self.inbox_failure {
                return Err(Refused::from(code));
            }
            if cancel_requested.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::Cancelled));
            }
            let sleep = async {
                match deadline {
                    Some(deadline) => {
                        tokio::time::sleep(deadline.saturating_duration_since(Instant::now())).await
                    }
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::pin!(sleep);
            let event = tokio::select! {
                biased;
                _ = cancel_notify.notified() => {
                    if cancel_requested.load(Ordering::Acquire) {
                        return Err(Refused::from(Refusal::Cancelled));
                    }
                    continue;
                }
                _ = &mut sleep => {
                    if cancel_requested.load(Ordering::Acquire) {
                        return Err(Refused::from(Refusal::Cancelled));
                    }
                    return Err(Refused::from(Refusal::Timeout));
                }
                event = self.frames.recv() => event,
            };
            let frame = match event {
                Some(FrameEvent::Frame(frame)) => frame,
                Some(FrameEvent::Fatal(code)) => {
                    if code == Refusal::ProtocolError
                        && self
                            .stderr
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .is_auth_failure()
                    {
                        return Err(host_auth_unavailable(DriverId::OmpRpc));
                    }
                    return Err(Refused::from(code));
                }
                Some(FrameEvent::Closed) | None => {
                    if let Some(code) = self.inbox_failure {
                        return Err(Refused::from(code));
                    }
                    if self
                        .stderr
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .is_auth_failure()
                    {
                        return Err(host_auth_unavailable(DriverId::OmpRpc));
                    }
                    return Err(protocol_error("omp RPC process closed its stdout"));
                }
            };
            let usage_updated = self.observe(&frame, consent)?;
            if usage_updated
                && let Some(sink) = sink.as_deref_mut()
                && let Some(usage) = self.turn_usage
            {
                sink.push(TurnFrame::Usage {
                    usage: UsageFrame::from(usage),
                })?;
            }
            match frame.get("type").and_then(Value::as_str) {
                Some("response") | Some("prompt_result") | Some("ready") => {
                    return Ok((frame, streamed_text));
                }
                Some("message_update") => {
                    if let Some(sink) = sink.as_deref_mut()
                        && let Some(turn_frame) = parse_message_update(&frame)?
                    {
                        if matches!(&turn_frame, TurnFrame::Text { delta } if !delta.is_empty()) {
                            streamed_text = true;
                        }
                        sink.push(turn_frame)?;
                    }
                }
                _ => continue,
            }
        }
    }
}

async fn write_line(
    stdin: &mut Option<ChildStdin>,
    line: &str,
    deadline: Instant,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    prompt: Option<&AtomicBool>,
) -> Result<(), Refused> {
    let Some(stdin) = stdin.as_mut() else {
        return Err(protocol_error("omp RPC stdin is closed"));
    };
    let bytes = line.as_bytes();
    let mut written = 0usize;
    let sleep = tokio::time::sleep(deadline.saturating_duration_since(Instant::now()));
    tokio::pin!(sleep);
    while written < bytes.len() {
        let body = prompt.is_some() && written > 0;
        tokio::select! {
            biased;
            _ = cancel_notify.notified() => {
                if cancel_requested.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::Cancelled).with_prompt_dispatched(body));
                }
            }
            _ = &mut sleep => {
                return Err(Refused::from(Refusal::Timeout).with_prompt_dispatched(body));
            }
            result = stdin.write(&bytes[written..]) => {
                let accepted = result.map_err(|_| {
                    protocol_error("omp RPC write failed").with_prompt_dispatched(body)
                })?;
                if accepted == 0 {
                    return Err(protocol_error("omp RPC write failed").with_prompt_dispatched(body));
                }
                written += accepted;
                if let Some(dispatched) = prompt {
                    dispatched.store(true, Ordering::Release);
                }
            }
        }
    }
    if let Some(dispatched) = prompt {
        dispatched.store(true, Ordering::Release);
    }
    // The line body is written; only newline and flush can still fail.
    let post_write = |error: Refused| error.with_prompt_dispatched(prompt.is_some());
    tokio::select! {
        biased;
        _ = cancel_notify.notified() => {
            if cancel_requested.load(Ordering::Acquire) {
                return Err(post_write(Refused::from(Refusal::Cancelled)));
            }
        }
        _ = &mut sleep => return Err(post_write(Refused::from(Refusal::Timeout))),
        result = stdin.write_all(b"\n") => result.map_err(|_| post_write(protocol_error("omp RPC write failed")))?,
    }
    tokio::select! {
        biased;
        _ = cancel_notify.notified() => {
            if cancel_requested.load(Ordering::Acquire) {
                return Err(post_write(Refused::from(Refusal::Cancelled)));
            }
        }
        _ = &mut sleep => return Err(post_write(Refused::from(Refusal::Timeout))),
        result = stdin.flush() => result.map_err(|_| post_write(protocol_error("omp RPC write failed")))?,
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn request(
    process: &mut Process,
    prefix: &str,
    command_type: &str,
    extra: Map<String, Value>,
    budget: Duration,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    consent: &Destination,
) -> Result<Value, Refused> {
    let id = process.next_id(prefix);
    let mut fields = Map::new();
    fields.insert("id".to_owned(), Value::String(id.clone()));
    fields.insert("type".to_owned(), Value::String(command_type.to_owned()));
    for (key, value) in extra {
        fields.insert(key, value);
    }
    let line = serde_json::to_string(&Value::Object(fields))
        .map_err(|_| protocol_error("omp RPC request cannot be serialized"))?;
    let deadline = Instant::now() + budget;
    write_line(
        &mut process.stdin,
        &line,
        deadline,
        cancel_requested,
        cancel_notify,
        None,
    )
    .await?;
    let frame = process
        .next_frame(Some(deadline), cancel_requested, cancel_notify, consent)
        .await?;
    if frame.get("type").and_then(Value::as_str) != Some("response") {
        return Err(protocol_error("omp RPC returned an unexpected reply"));
    }
    if frame.get("id").and_then(Value::as_str) != Some(id.as_str()) {
        return Err(protocol_error("omp RPC response id does not match"));
    }
    if frame.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(failed_response_error(
            &frame,
            "omp RPC command was not successful",
        ));
    }
    Ok(frame.get("data").cloned().unwrap_or(Value::Null))
}

async fn handshake(
    process: &mut Process,
    timeouts: Timeouts,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    consent: &Destination,
) -> Result<(), Refused> {
    let ready_deadline = Instant::now() + timeouts.ready;
    let frame = process
        .next_frame(
            Some(ready_deadline),
            cancel_requested,
            cancel_notify,
            consent,
        )
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Initialize))?;
    if frame.get("type").and_then(Value::as_str) != Some("ready") {
        return Err(protocol_error("omp RPC did not start with a ready frame")
            .with_stage(FailureStage::Initialize));
    }
    if let Some(supported) = frame.get("supportedProtocolVersions") {
        let Some(versions) = supported.as_array() else {
            return Err(
                protocol_error("omp RPC supportedProtocolVersions is invalid")
                    .with_stage(FailureStage::Initialize),
            );
        };
        if !versions.iter().any(|version| version.as_u64() == Some(2)) {
            return Err(protocol_error("omp RPC does not support protocol 2")
                .with_stage(FailureStage::Initialize));
        }
    }
    let mut extra = Map::new();
    extra.insert("protocolVersion".to_owned(), Value::from(2));
    request(
        process,
        "protocol",
        "negotiate_protocol",
        extra,
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::Initialize))?;
    Ok(())
}

fn reject_enabled(data: &Value) -> Result<(), Refused> {
    if let Some(object) = data.as_object()
        && let Some(enabled) = object.get("enabled")
        && enabled != &Value::Bool(false)
    {
        return Err(protocol_error("omp session control was not disabled"));
    }
    Ok(())
}

async fn run_prelude(
    process: &mut Process,
    timeouts: Timeouts,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    consent: &Destination,
) -> Result<Attestation, Refused> {
    let mut fast = Map::new();
    fast.insert("enabled".to_owned(), Value::Bool(false));
    let response = request(
        process,
        "fast",
        "set_fast_mode",
        fast,
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    reject_enabled(&response)
        .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    let mut compact = Map::new();
    compact.insert("enabled".to_owned(), Value::Bool(false));
    let response = request(
        process,
        "compact",
        "set_auto_compaction",
        compact,
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    reject_enabled(&response)
        .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    request(
        process,
        "clear",
        "clear_context",
        Map::new(),
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    let state = request(
        process,
        "state",
        "get_state",
        Map::new(),
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    let models = request(
        process,
        "models",
        "get_available_models",
        Map::new(),
        timeouts.catalog,
        cancel_requested,
        cancel_notify,
        consent,
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))?;
    pure_omp::check_prelude(&state, &models, consent)
        .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal))
}

#[allow(clippy::too_many_arguments)]
async fn send_prompt(
    process: &mut Process,
    message: String,
    timeouts: Timeouts,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    consent: &Destination,
    sink: &mut dyn FrameSink,
    dispatched: &AtomicBool,
) -> Result<TurnOutcome, Refused> {
    process.matched_assistant = false;
    process.turn_usage = None;
    let wire_id = process.next_id("wire");
    let mut fields = Map::new();
    fields.insert("id".to_owned(), Value::String(wire_id.clone()));
    fields.insert("type".to_owned(), Value::String("prompt".to_owned()));
    fields.insert("message".to_owned(), Value::String(message));
    let line = serde_json::to_string(&Value::Object(fields))
        .map_err(|_| protocol_error("omp RPC prompt cannot be serialized"))?;
    if line.contains('@') {
        return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::PromptDispatch));
    }
    let deadline = Instant::now() + timeouts.command;
    write_line(
        &mut process.stdin,
        &line,
        deadline,
        cancel_requested,
        cancel_notify,
        Some(dispatched),
    )
    .await
    .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
    let result =
        async {
            let response = process
                .next_frame(Some(deadline), cancel_requested, cancel_notify, consent)
                .await
                .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
            if response.get("type").and_then(Value::as_str) != Some("response") {
                return Err(
                    protocol_error("omp RPC prompt returned an unexpected reply")
                        .with_stage(FailureStage::PromptDispatch),
                );
            }
            if response.get("id").and_then(Value::as_str) != Some(wire_id.as_str()) {
                return Err(protocol_error("omp RPC prompt response id does not match")
                    .with_stage(FailureStage::PromptDispatch));
            }
            if response.get("success").and_then(Value::as_bool) != Some(true) {
                return Err(
                    failed_response_error(&response, "omp RPC prompt was not successful")
                        .with_stage(FailureStage::PromptDispatch),
                );
            }
            if response
                .get("data")
                .and_then(Value::as_object)
                .and_then(|data| data.get("agentInvoked"))
                .and_then(Value::as_bool)
                == Some(false)
            {
                return Err(protocol_error("omp RPC prompt did not invoke the agent")
                    .with_stage(FailureStage::PromptDispatch));
            }
            let (result, streamed_text) = process
                .next_frame_streaming(None, cancel_requested, cancel_notify, consent, Some(sink))
                .await
                .map_err(|error| error.with_default_stage(FailureStage::Stream))?;
            if result.get("type").and_then(Value::as_str) != Some("prompt_result") {
                return Err(protocol_error("omp RPC prompt result is missing")
                    .with_stage(FailureStage::Stream));
            }
            if result.get("id").and_then(Value::as_str) != Some(wire_id.as_str()) {
                return Err(protocol_error("omp RPC prompt result id does not match")
                    .with_stage(FailureStage::Stream));
            }
            if result.get("status").and_then(Value::as_str) != Some("completed") {
                return Err(protocol_error("omp RPC prompt did not complete")
                    .with_stage(FailureStage::Stream));
            }
            if result.get("sessionSettled").and_then(Value::as_bool) != Some(true) {
                return Err(protocol_error("omp RPC session did not settle")
                    .with_stage(FailureStage::Stream));
            }
            if !process.matched_assistant {
                return Err(protocol_error("omp RPC assistant identity is missing")
                    .with_stage(FailureStage::Stream));
            }
            let usage = result
                .get("usage")
                .and_then(parse_usage)
                .or(process.turn_usage);
            if !streamed_text {
                let text_data = request(
                    process,
                    "text",
                    "get_last_assistant_text",
                    Map::new(),
                    timeouts.command,
                    cancel_requested,
                    cancel_notify,
                    consent,
                )
                .await?;
                let text = text_data
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| protocol_error("omp RPC assistant text is missing"))?;
                sink.push(TurnFrame::Text {
                    delta: text.to_owned(),
                })?;
            }
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage,
            })
        }
        .await;
    result.map_err(|error| {
        error
            .with_default_stage(FailureStage::PromptDispatch)
            .with_prompt_dispatched(true)
    })
}

fn render_overlay(consent: &Destination) -> String {
    let quoted = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
    let pinned = format!("{}/{}", consent.provider, consent.model_id);
    let mut lines = vec![
        "enabledModels:".to_owned(),
        format!("  - {}", quoted(&pinned)),
        "retry:".to_owned(),
        "  modelFallback: false".to_owned(),
        "  fallbackOn: any".to_owned(),
        "providers:".to_owned(),
        format!("  {}:", quoted(&consent.provider)),
        "    serverSideFallback: false".to_owned(),
    ];
    lines.extend([
        "advisor:".to_owned(),
        "  enabled: false".to_owned(),
        "magicKeywords:".to_owned(),
        "  enabled: false".to_owned(),
        "models:".to_owned(),
        "  offline: true".to_owned(),
        "  noJudge: true".to_owned(),
        "  noSpotlight: true".to_owned(),
        "update:".to_owned(),
        "  auto: false".to_owned(),
        "telemetry:".to_owned(),
        "  otlpExportEnabled: false".to_owned(),
        String::new(),
    ]);
    lines.join("\n")
}

async fn reclaim_process(
    mut process: Process,
    reason: ReclaimReason,
    abort: AbortObservation,
) -> ReclaimProof {
    drop(process.stdin.take());
    process.reader.abort();
    let proof = match process.tree.take() {
        Some(tree) => {
            tree.reclaim(ReclaimRequest {
                reason,
                abort,
                budget: RECLAIM_BUDGET,
            })
            .await
        }
        None => ReclaimProof {
            pgid: None,
            reason,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Unverified,
            abort,
            cleanup: Cleanup::Failed {
                detail: "omp process tree was already released".to_owned(),
            },
        },
    };
    if let Some(mut stderr_task) = process.stderr_task.take()
        && tokio::time::timeout(Duration::from_millis(100), &mut stderr_task)
            .await
            .is_err()
    {
        stderr_task.abort();
    }
    if let Some(run_dir) = process.run_dir.take() {
        let _ = fs::remove_dir_all(run_dir);
    }
    proof
}

fn with_reclaim_verdict(error: Refused, reclaim: Result<(), Refused>) -> Refused {
    match reclaim {
        Ok(()) => error,
        Err(reclaim) => {
            let prompt_dispatched = error.prompt_dispatched;
            Refused {
                code: reclaim.code,
                message: reclaim.message,
                source: Some(Box::new(error)),
                prompt_dispatched,
            }
            .with_stage(FailureStage::Reclaim)
        }
    }
}

fn attestation_failure(error: Refused, proof: ReclaimProof) -> Refused {
    with_reclaim_verdict(error, ensure_reclaimed(proof))
}

fn reclaim_reason_for(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Cancelled => ReclaimReason::Cancelled,
        Refusal::Timeout => ReclaimReason::Timeout,
        _ => ReclaimReason::Shutdown,
    }
}

fn reclaim_abort_for(error: &Refused) -> AbortObservation {
    match error.code {
        Refusal::Cancelled | Refusal::Timeout => AbortObservation::Requested,
        _ => AbortObservation::NotRequested,
    }
}

/// An active close owns the reclaim cause: a timeout stays a timeout, any
/// other interrupted turn failure records an operator-requested cancellation.
fn turn_reclaim_observation(error: &Refused, closed: bool) -> (ReclaimReason, AbortObservation) {
    if closed {
        let reason = if error.code == Refusal::Timeout {
            ReclaimReason::Timeout
        } else {
            ReclaimReason::Cancelled
        };
        return (reason, AbortObservation::Requested);
    }
    (reclaim_reason_for(error), reclaim_abort_for(error))
}

struct ReclaimState {
    proof: Option<ReclaimProof>,
    started: bool,
}

/// Shared, cancel-safe reclaim state for one session.
struct ReclaimShared {
    state: Mutex<ReclaimState>,
    notify: Notify,
    #[cfg(all(test, unix))]
    barrier: Mutex<Option<Arc<Notify>>>,
}

impl ReclaimShared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ReclaimState {
                proof: None,
                started: false,
            }),
            notify: Notify::new(),
            #[cfg(all(test, unix))]
            barrier: Mutex::new(None),
        })
    }

    #[cfg(all(test, unix))]
    fn set_barrier(&self, barrier: Arc<Notify>) {
        *self
            .barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(barrier);
    }

    #[cfg(all(test, unix))]
    fn barrier(&self) -> Option<Arc<Notify>> {
        self.barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    #[cfg(test)]
    fn with_proof(proof: ReclaimProof) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ReclaimState {
                proof: Some(proof),
                started: true,
            }),
            notify: Notify::new(),
            #[cfg(all(test, unix))]
            barrier: Mutex::new(None),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReclaimState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn proof(&self) -> Option<ReclaimProof> {
        self.lock().proof.clone()
    }

    fn started(&self) -> bool {
        self.lock().started
    }

    fn begin(&self) {
        self.lock().started = true;
    }

    fn complete(&self, proof: ReclaimProof) {
        let mut state = self.lock();
        state.proof = Some(proof);
        state.started = true;
        drop(state);
        self.notify.notify_waiters();
    }

    async fn wait(&self) -> ReclaimProof {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            let _enabled = notified.as_mut().enable();
            if let Some(proof) = self.proof() {
                return proof;
            }
            notified.await;
        }
    }
}

fn create_run_dir() -> Result<PathBuf, Refused> {
    crate::driver_io::create_private_temp_dir("omp-run").map_err(|_| {
        refused(
            Refusal::SpawnFailed,
            "omp RPC private run directory cannot be created",
        )
        .with_stage(FailureStage::Spawn)
    })
}

/// A live supervised `omp --mode rpc` session.
#[non_exhaustive]
pub struct OmpRpcSession {
    handle: SessionHandle,
    capabilities: Capabilities,
    timeouts: Timeouts,
    runtime: RuntimeHandle,
    registry: RuntimeRegistry,
    closed: AtomicBool,
    active: AtomicBool,
    cancel_complete: AsyncMutex<Option<Result<(), Refused>>>,
    cancel_requested: AtomicBool,
    prompt_dispatched: AtomicBool,
    cancel_notify: Arc<Notify>,
    turning: AsyncMutex<()>,
    process: AsyncMutex<Option<Process>>,
    reclaim: Arc<ReclaimShared>,
    extra_args: Vec<String>,
    env: Vec<(String, OsString)>,
}

struct TurnDropGuard<'a> {
    session: &'a OmpRpcSession,
    armed: bool,
}

impl Drop for TurnDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let session = self.session;
        session.closed.store(true, Ordering::Release);
        session.active.store(false, Ordering::Release);
        session.cancel_requested.store(false, Ordering::Release);
        session.cancel_notify.notify_one();
    }
}

impl OmpRpcSession {
    /// Returns the last reclaim proof once the process tree was reclaimed.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.reclaim.proof()
    }

    fn start_process_reclaim(
        &self,
        process: Process,
        reason: ReclaimReason,
        abort: AbortObservation,
    ) {
        self.reclaim.begin();
        let shared = Arc::clone(&self.reclaim);
        #[cfg(all(test, unix))]
        let barrier = self.reclaim.barrier();
        tokio::spawn(async move {
            #[cfg(all(test, unix))]
            if let Some(barrier) = barrier {
                barrier.notified().await;
            }
            let proof = reclaim_process(process, reason, abort).await;
            shared.complete(proof);
        });
    }

    async fn reclaim_and_cache(
        &self,
        process: Process,
        reason: ReclaimReason,
        abort: AbortObservation,
    ) -> ReclaimProof {
        if let Some(proof) = self.reclaim.proof() {
            return proof;
        }
        self.start_process_reclaim(process, reason, abort);
        self.reclaim.wait().await
    }

    async fn create_process(&self, consent: &Destination) -> Result<Process, Refused> {
        self.registry.revalidate(&self.runtime)?;
        let verified = self.registry.resolve(&self.runtime)?;
        let run_dir = create_run_dir()?;
        let result =
            Self::create_process_in(&verified, &run_dir, consent, &self.extra_args, &self.env)
                .await;
        match result {
            Ok(mut process) => {
                process.run_dir = Some(run_dir);
                Ok(process)
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&run_dir);
                Err(error)
            }
        }
    }

    async fn create_process_in(
        verified: &VerifiedRuntime,
        cwd: &Path,
        consent: &Destination,
        extra_args: &[String],
        env: &[(String, OsString)],
    ) -> Result<Process, Refused> {
        let env_file = cwd.join(".env");
        let overlay_file = cwd.join("overlay.yml");
        fs::write(&env_file, "NULL_PROMPT=true\n").map_err(|_| {
            refused(
                Refusal::SpawnFailed,
                "omp RPC run directory cannot be prepared",
            )
            .with_stage(FailureStage::Spawn)
        })?;
        let overlay = render_overlay(consent);
        fs::write(&overlay_file, overlay).map_err(|_| {
            refused(Refusal::SpawnFailed, "omp RPC overlay cannot be written")
                .with_stage(FailureStage::Spawn)
        })?;
        let overlay_path = fs::canonicalize(&overlay_file).unwrap_or_else(|_| overlay_file.clone());
        let pinned_model = format!("{}/{}", consent.provider, consent.model_id);
        let overlay_arg = overlay_path.to_string_lossy().into_owned();
        let sealed_tail = [
            "--thinking",
            "off",
            "--model",
            pinned_model.as_str(),
            "--config",
            overlay_arg.as_str(),
            "--system-prompt",
            "",
            "--append-system-prompt",
            "",
            "--offline",
        ];
        let sealed_refs: Vec<&str> = SEALED_ARGS.iter().copied().chain(sealed_tail).collect();
        let composed = compose_launch_args(
            &sealed_refs,
            SEALED_OPTIONS,
            extra_args,
            ExtraArgPolicy::Append,
        )?;
        let args: Vec<OsString> = composed.iter().map(OsString::from).collect();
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
                code: Refusal::SpawnFailed,
                message: "omp RPC process failed to start".to_owned(),
                source: Some(Box::new(error)),
                prompt_dispatched: false,
            }
            .with_stage(FailureStage::Spawn)
        })?;
        let (tree, stdio) = spawned.into_parts();
        let stderr_state = Arc::new(Mutex::new(StderrTail::default()));
        let stderr_task = tokio::spawn(drain_stderr(stderr, Arc::clone(&stderr_state)));
        let (sender, frames) = mpsc::channel(64);
        let reader = tokio::spawn(read_frames(stdio.stdout, sender));
        Ok(Process {
            run_dir: None,
            stdin: Some(stdio.stdin),
            tree: Some(tree),
            frames,
            reader,
            stderr_task: Some(stderr_task),
            stderr: stderr_state,
            next_id: 0,
            ready: false,
            inbox_failure: None,
            matched_assistant: false,
            turn_usage: None,
            consent: consent.clone(),
        })
    }

    async fn run_turn(
        &self,
        pure: PureReasoning,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let message = pure_omp::encode_prompt(&pure)
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
        let mut guard = self.process.lock().await;
        if guard.is_none() {
            let process = self.create_process(&pure.destination).await?;
            *guard = Some(process);
        }
        let process = guard.as_mut().expect("process exists");
        if !process.ready {
            handshake(
                process,
                self.timeouts,
                &self.cancel_requested,
                &self.cancel_notify,
                &pure.destination,
            )
            .await?;
            process.ready = true;
        }
        run_prelude(
            process,
            self.timeouts,
            &self.cancel_requested,
            &self.cancel_notify,
            &pure.destination,
        )
        .await?;
        send_prompt(
            process,
            message,
            self.timeouts,
            &self.cancel_requested,
            &self.cancel_notify,
            &pure.destination,
            sink,
            &self.prompt_dispatched,
        )
        .await
    }
}

#[async_trait]
impl Session for OmpRpcSession {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn prompt_dispatched(&self) -> bool {
        self.prompt_dispatched.load(Ordering::Acquire)
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PreludeSeal));
        }
        let _turning = self.turning.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PreludeSeal));
        }
        let mut guard = self.process.lock().await;
        let Some(process) = guard.as_mut() else {
            return Err(refused(
                Refusal::ConsentMissing,
                "omp RPC attestation requires a consent-bound process",
            )
            .with_stage(FailureStage::PreludeSeal));
        };
        let consent = process.consent.clone();
        let result = run_prelude(
            process,
            self.timeouts,
            &self.cancel_requested,
            &self.cancel_notify,
            &consent,
        )
        .await;
        drop(guard);
        match result {
            Ok(attestation) => Ok(attestation),
            Err(error) => {
                if let Some(process) = self.process.lock().await.take() {
                    let proof = self
                        .reclaim_and_cache(
                            process,
                            reclaim_reason_for(&error),
                            reclaim_abort_for(&error),
                        )
                        .await;
                    self.closed.store(true, Ordering::Release);
                    return Err(attestation_failure(error, proof));
                }
                Err(error)
            }
        }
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
        let TurnRequest::PureReasoning(pure) = request else {
            return Err(
                Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch)
            );
        };
        if pure.destination.has_blank_field() {
            return Err(
                Refused::from(Refusal::ConsentMissing).with_stage(FailureStage::PromptDispatch)
            );
        }
        self.cancel_requested.store(false, Ordering::Release);
        self.prompt_dispatched.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active.store(true, Ordering::Release);
        let mut drop_guard = TurnDropGuard {
            session: self,
            armed: true,
        };
        let result = self
            .run_turn(pure, sink)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch));
        let error = match result {
            Ok(outcome) => {
                *self.cancel_complete.lock().await = Some(Ok(()));
                self.active.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                drop_guard.armed = false;
                return Ok(outcome);
            }
            Err(error) => error,
        };
        let process = self.process.lock().await.take();
        let Some(process) = process else {
            *self.cancel_complete.lock().await =
                Some(Err(Refused::new(error.code, error.message.clone())
                    .with_prompt_dispatched(error.prompt_dispatched)
                    .with_observed_codes(&error)
                    .with_stage(FailureStage::Cancel)));
            self.active.store(false, Ordering::Release);
            self.cancel_requested.store(false, Ordering::Release);
            drop_guard.armed = false;
            return Err(error);
        };
        let closed = self.closed.load(Ordering::Acquire);
        let (reason, abort) = turn_reclaim_observation(&error, closed);
        let proof = self.reclaim_and_cache(process, reason, abort).await;
        self.closed.store(true, Ordering::Release);
        let cancelled = error.code == Refusal::Cancelled;
        let reclaim = ensure_reclaimed(proof);
        let cancel_result = match &reclaim {
            Err(reclaim) => Err(Refused {
                code: reclaim.code,
                message: reclaim.message.clone(),
                source: None,
                prompt_dispatched: reclaim.prompt_dispatched || error.prompt_dispatched,
            }
            .with_stage(FailureStage::Reclaim)),
            Ok(()) if cancelled => Ok(()),
            Ok(()) => Err(Refused::new(error.code, error.message.clone())
                .with_prompt_dispatched(error.prompt_dispatched)
                .with_observed_codes(&error)
                .with_stage(FailureStage::Cancel)),
        };
        *self.cancel_complete.lock().await = Some(cancel_result);
        self.active.store(false, Ordering::Release);
        self.cancel_requested.store(false, Ordering::Release);
        drop_guard.armed = false;
        Err(with_reclaim_verdict(error, reclaim))
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Cancel));
        }
        if !self.active.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        // omp RPC exposes no cancel request; cancellation retires the transport
        // and the settled turn result carries the exact prompt_dispatched state.
        self.cancel_notify.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let stored = self
                .cancel_complete
                .lock()
                .await
                .as_ref()
                .map(|result| match result {
                    Ok(()) => Ok(()),
                    Err(error) => Err(Refused::new(error.code, error.message.clone())
                        .with_prompt_dispatched(error.prompt_dispatched)
                        .with_observed_codes(error)
                        .with_stage(FailureStage::Cancel)),
                });
            if let Some(result) = stored {
                return result;
            }
            let dispatched = self.prompt_dispatched.load(Ordering::Acquire);
            if !self.active.load(Ordering::Acquire) {
                return if self.closed.load(Ordering::Acquire) {
                    Err(Refused::from(Refusal::HandleClosed)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(dispatched))
                } else {
                    Err(Refused::from(Refusal::Timeout)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(dispatched))
                };
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refused::from(Refusal::Timeout)
                    .with_stage(FailureStage::Cancel)
                    .with_prompt_dispatched(dispatched));
            }
            tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.reclaim.proof() {
            ensure_reclaimed(proof.clone())?;
            return Ok(proof);
        }
        let active = self.active.load(Ordering::Acquire);
        self.closed.store(true, Ordering::Release);
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_one();
        let _turning = tokio::time::timeout(Duration::from_secs(5), self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout).with_stage(FailureStage::Reclaim))?;
        if let Some(proof) = self.reclaim.proof() {
            ensure_reclaimed(proof.clone())?;
            return Ok(proof);
        }
        if !self.reclaim.started() {
            let process = self.process.lock().await.take();
            let (reason, abort) = if active {
                (ReclaimReason::Cancelled, AbortObservation::Requested)
            } else {
                (ReclaimReason::Shutdown, AbortObservation::NotRequested)
            };
            if let Some(process) = process {
                self.start_process_reclaim(process, reason, abort);
            } else {
                self.reclaim.complete(ReclaimProof {
                    pgid: None,
                    reason,
                    leader_exit: LeaderExit::NotObserved,
                    tree_exit: TreeExit::Gone,
                    abort,
                    cleanup: Cleanup::NotNeeded,
                });
            }
        }
        let proof = self.reclaim.wait().await;
        ensure_reclaimed(proof.clone())?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AbortObservation, Cleanup, FrameAssembler, LeaderExit, MAX_PENDING_CHUNKS,
        MAX_REASSEMBLED_BYTES, OmpRpcSession, ReclaimProof, ReclaimReason, TreeExit, decode_base64,
        ensure_reclaimed, failed_response_error, with_reclaim_verdict,
    };
    use crate::{
        FailureStage, Refusal, Refused, RuntimeRegistry, Session, SessionHandle, TurnRequest,
    };
    use serde_json::json;
    use std::error::Error;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::{Mutex, Notify};

    fn session_with_proof(proof: ReclaimProof) -> OmpRpcSession {
        OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: super::declared_capabilities(),
            timeouts: super::Timeouts::default(),
            runtime: crate::RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            closed: AtomicBool::new(true),
            active: AtomicBool::new(false),
            cancel_complete: Mutex::new(None),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: Mutex::new(()),
            process: Mutex::new(None),
            reclaim: super::ReclaimShared::with_proof(proof),
            extra_args: Vec::new(),
            env: Vec::new(),
        }
    }

    fn failed_proof() -> ReclaimProof {
        ReclaimProof {
            pgid: Some(123),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "fixture survivor".to_owned(),
            },
        }
    }

    #[cfg(unix)]
    struct DiscardSink;

    #[cfg(unix)]
    impl crate::FrameSink for DiscardSink {
        fn push(&mut self, _frame: crate::TurnFrame) -> Result<(), crate::Refused> {
            Ok(())
        }
    }

    #[cfg(unix)]
    async fn prompt_failure(response: serde_json::Value) -> super::Refused {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("prompt fixture root");
        let program = root.path().join("omp");
        let response = serde_json::to_string(&response).expect("prompt response JSON");
        let script = format!("#!/bin/sh\nIFS= read -r line\nprintf '%s\\n' '{response}'\n");
        std::fs::write(&program, script).expect("write prompt fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("prompt fixture mode");
        let program = std::fs::canonicalize(&program).expect("canonical prompt fixture");
        let verified = super::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport: crate::Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &program,
        )
        .expect("verified prompt fixture");
        let consent = crate::Destination {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        };
        let mut process =
            super::OmpRpcSession::create_process_in(&verified, root.path(), &consent, &[], &[])
                .await
                .expect("spawn prompt fixture");
        let cancel_requested = AtomicBool::new(false);
        let cancel_notify = Notify::new();
        let dispatched = AtomicBool::new(false);
        let mut sink = DiscardSink;
        let error = super::send_prompt(
            &mut process,
            "fixture prompt".to_owned(),
            super::Timeouts::default(),
            &cancel_requested,
            &cancel_notify,
            &consent,
            &mut sink,
            &dispatched,
        )
        .await
        .expect_err("failed prompt response must refuse");
        let proof = super::reclaim_process(
            process,
            super::ReclaimReason::Shutdown,
            super::AbortObservation::NotRequested,
        )
        .await;
        super::ensure_reclaimed(proof).expect("reclaim prompt fixture");
        error
    }

    #[tokio::test]
    async fn close_revalidates_retained_failure_proof_on_every_attempt() {
        let proof = failed_proof();
        let session = session_with_proof(proof.clone());
        assert!(session.closed.load(super::Ordering::Acquire));
        for _ in 0..2 {
            let error = session
                .close()
                .await
                .expect_err("failed reclaim must not become success");
            assert_eq!(error.code, Refusal::ReclaimUnverified);
            assert_eq!(session.reclaim_proof().await, Some(proof.clone()));
        }
        assert!(session.closed.load(super::Ordering::Acquire));
    }

    #[tokio::test]
    async fn close_without_spawning_is_idempotent() {
        let proof = ReclaimProof {
            pgid: None,
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::NotNeeded,
        };
        let mut session = session_with_proof(proof.clone());
        session.reclaim = super::ReclaimShared::new();
        session.closed.store(false, super::Ordering::Release);
        assert_eq!(session.close().await.expect("first no-spawn close"), proof);
        assert_eq!(session.close().await.expect("second no-spawn close"), proof);
        assert_eq!(proof.class(), crate::ReclaimClass::Reclaimed);
        assert_eq!(session.reclaim_proof().await, Some(proof));
    }

    #[tokio::test]
    async fn active_close_without_process_synthesizes_cancelled_requested_proof() {
        let mut session = session_with_proof(failed_proof());
        session.reclaim = super::ReclaimShared::new();
        session.closed.store(false, super::Ordering::Release);
        session.active.store(true, super::Ordering::Release);
        let proof = session.close().await.expect("active no-process close");
        assert_eq!(proof.pgid, None);
        assert_eq!(proof.reason, ReclaimReason::Cancelled);
        assert_eq!(proof.abort, AbortObservation::Requested);
        assert_eq!(proof.cleanup, Cleanup::NotNeeded);
        assert_eq!(proof.tree_exit, TreeExit::Gone);
    }

    fn chained_refusal(error: &Refused) -> &Refused {
        let mut current: &(dyn std::error::Error + 'static) = error
            .source()
            .expect("refusal must preserve its original cause in the source chain");
        loop {
            if let Some(refused) = current.downcast_ref::<Refused>() {
                return refused;
            }
            current = current
                .source()
                .expect("chained cause must remain reachable");
        }
    }

    #[test]
    fn turn_reclaim_verdict_preserves_original_launch_refusal() {
        let launch = super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout");
        let clean = ReclaimProof {
            tree_exit: TreeExit::ZombiesOnly,
            cleanup: Cleanup::Done {
                escalated_to_kill: false,
            },
            ..failed_proof()
        };
        let returned = with_reclaim_verdict(launch, ensure_reclaimed(clean));
        assert_eq!(returned.code, Refusal::ProtocolError);

        let launch = super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout");
        let retained = with_reclaim_verdict(launch, ensure_reclaimed(failed_proof()));
        assert_eq!(retained.code, Refusal::ReclaimUnverified);
        let source = chained_refusal(&retained);
        assert_eq!(source.code, Refusal::ProtocolError);
    }

    #[test]
    fn reclaim_refusal_preserves_attestation_error_as_source() {
        let proof = failed_proof();
        let attestation_error =
            super::refused(Refusal::PreludeStateMissing, "fixture attestation failed");
        let retained = super::attestation_failure(attestation_error, proof);
        assert_eq!(retained.code, Refusal::ReclaimUnverified);
        let source = chained_refusal(&retained);
        assert_eq!(source.code, Refusal::PreludeStateMissing);
        let proof = ReclaimProof {
            tree_exit: TreeExit::Alive {
                survivors: vec![crate::supervise::Survivor {
                    pid: 2,
                    ppid: 1,
                    comm: "fixture".to_owned(),
                }],
            },
            ..failed_proof()
        };
        assert_eq!(
            ensure_reclaimed(proof).expect_err("survivors").code,
            Refusal::DescendantsAlive
        );
    }

    fn encode_base64(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0];
            let b1 = *chunk.get(1).unwrap_or(&0);
            let b2 = *chunk.get(2).unwrap_or(&0);
            out.push(ALPHABET[(b0 >> 2) as usize] as char);
            out.push(ALPHABET[(((b0 & 0b11) << 4) | (b1 >> 4)) as usize] as char);
            if chunk.len() > 1 {
                out.push(ALPHABET[(((b1 & 0b1111) << 2) | (b2 >> 6)) as usize] as char);
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(ALPHABET[(b2 & 0b111111) as usize] as char);
            } else {
                out.push('=');
            }
        }
        out
    }

    fn chunk(id: &str, index: usize, count: usize, byte_length: usize, text: &str) -> String {
        json!({
            "type": "rpc_chunk",
            "chunkId": id,
            "index": index,
            "count": count,
            "byteLength": byte_length,
            "data": encode_base64(text.as_bytes()),
        })
        .to_string()
    }

    #[test]
    fn one_frame_enforces_the_pending_chunk_boundary() {
        let payload = format!("{{\"p\":\"{}\"}}", "a".repeat(MAX_PENDING_CHUNKS - 8));
        assert_eq!(payload.len(), MAX_PENDING_CHUNKS);
        let mut assembler = FrameAssembler::default();
        for index in 0..MAX_PENDING_CHUNKS - 1 {
            let frames = assembler
                .push_line(&chunk(
                    "one",
                    index,
                    MAX_PENDING_CHUNKS,
                    MAX_PENDING_CHUNKS,
                    &payload[index..index + 1],
                ))
                .expect("part within the accepted boundary");
            assert!(frames.is_empty());
        }
        assert_eq!(assembler.pending_parts, MAX_PENDING_CHUNKS - 1);
        let frames = assembler
            .push_line(&chunk(
                "one",
                MAX_PENDING_CHUNKS - 1,
                MAX_PENDING_CHUNKS,
                MAX_PENDING_CHUNKS,
                &payload[MAX_PENDING_CHUNKS - 1..],
            ))
            .expect("frame at the accepted boundary");
        assert_eq!(frames.len(), 1);
        assert_eq!(
            frames[0]["p"].as_str().map(str::len),
            Some(MAX_PENDING_CHUNKS - 8)
        );
        assert_eq!(assembler.pending_parts, 0);
        assert_eq!(assembler.pending_bytes, 0);

        let mut overflow = FrameAssembler::default();
        let error = overflow
            .push_line(&chunk(
                "one",
                0,
                MAX_PENDING_CHUNKS + 1,
                MAX_PENDING_CHUNKS + 1,
                "x",
            ))
            .expect_err("one overflowing part");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(overflow.pending.is_empty());
        assert_eq!(overflow.pending_parts, 0);
    }

    #[test]
    fn pending_parts_and_bytes_are_bounded_per_connection() {
        let mut assembler = FrameAssembler::default();
        assert!(
            assembler
                .push_line(&chunk("hold", 0, 2, 2, "{"))
                .expect("first pending part")
                .is_empty()
        );
        assert_eq!(assembler.pending_parts, 1);
        for index in 0..MAX_PENDING_CHUNKS - 1 {
            assert!(
                assembler
                    .push_line(&chunk(
                        "other",
                        index,
                        MAX_PENDING_CHUNKS,
                        MAX_PENDING_CHUNKS,
                        "x"
                    ))
                    .is_ok(),
                "part {index} below the per-connection bound"
            );
        }
        assert_eq!(assembler.pending_parts, MAX_PENDING_CHUNKS);
        let error = assembler
            .push_line(&chunk(
                "other",
                MAX_PENDING_CHUNKS - 1,
                MAX_PENDING_CHUNKS,
                MAX_PENDING_CHUNKS,
                "x",
            ))
            .expect_err("one overflowing part past the per-connection bound");
        assert_eq!(error.code, Refusal::ProtocolError);

        let mut empty = FrameAssembler::default();
        let error = empty
            .push_line(&chunk(
                "empty",
                0,
                MAX_PENDING_CHUNKS,
                MAX_PENDING_CHUNKS,
                "",
            ))
            .expect_err("empty chunk cannot retain progress");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(empty.pending.is_empty());
        assert_eq!(empty.pending_bytes, 0);
        assert_eq!(empty.pending_parts, 0);

        let mut too_many_parts = FrameAssembler::default();
        let error = too_many_parts
            .push_line(&chunk(
                "count",
                0,
                MAX_PENDING_CHUNKS,
                MAX_PENDING_CHUNKS - 1,
                "x",
            ))
            .expect_err("count cannot exceed byteLength");
        assert_eq!(error.code, Refusal::ProtocolError);
        let mut oversized = FrameAssembler::default();
        let error = oversized
            .push_line(&chunk("bytes", 0, 1, MAX_REASSEMBLED_BYTES + 1, "x"))
            .expect_err("reassembled frame cannot exceed 64 MiB");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(oversized.pending.is_empty());
    }

    #[test]
    fn reassembles_chunks_and_rejects_gaps_and_conflicts() {
        let text =
            json!({"type": "response", "id": "c", "success": true, "data": {"text": "记忆@\\\""}})
                .to_string();
        let split = text.len() / 2;
        let mut assembler = FrameAssembler::default();
        assert!(
            assembler
                .push_line(&chunk("c1", 0, 2, text.len(), &text[..split]))
                .unwrap()
                .is_empty()
        );
        let frames = assembler
            .push_line(&chunk("c1", 1, 2, text.len(), &text[split..]))
            .expect("reassembled");
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["id"], json!("c"));

        let mut assembler = FrameAssembler::default();
        assert!(assembler.push_line(&chunk("gap", 1, 2, 4, "x")).is_err());
        assert!(
            assembler
                .push_line(&chunk("dup", 0, 2, 4, "x"))
                .unwrap()
                .is_empty()
        );
        assert!(assembler.push_line(&chunk("dup", 0, 2, 4, "y")).is_err());
    }

    #[test]
    fn custom_limits_refuse_line_reassembly_and_pending_overflows() {
        let mut small = FrameAssembler {
            max_line_bytes: 4,
            max_reassembled_bytes: 2,
            max_pending_chunks: 1,
            pending: Default::default(),
            pending_bytes: 0,
            pending_parts: 0,
        };
        assert!(small.push_line("12345").is_err());

        let mut reassembly = FrameAssembler {
            max_line_bytes: 1024,
            max_reassembled_bytes: 4,
            max_pending_chunks: 64,
            pending: Default::default(),
            pending_bytes: 0,
            pending_parts: 0,
        };
        assert!(
            reassembly
                .push_line(&chunk("big", 0, 1, 5, "hello"))
                .is_err()
        );

        let mut pending = FrameAssembler {
            max_line_bytes: 1024,
            max_reassembled_bytes: 64,
            max_pending_chunks: 2,
            pending: Default::default(),
            pending_bytes: 0,
            pending_parts: 0,
        };
        assert!(
            pending
                .push_line(&chunk("a", 0, 2, 2, "{"))
                .unwrap()
                .is_empty()
        );
        assert!(pending.push_line(&chunk("too-many", 0, 3, 3, "x")).is_err());
        let frames = pending
            .push_line(&chunk("a", 1, 2, 2, "}"))
            .expect("completes");
        assert_eq!(frames, vec![serde_json::Map::new()]);
    }

    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn non_fixture_spawn_ignores_caller_fixture_scenario() {
        let root = tempfile::tempdir().expect("tempdir");
        let caller = root.path();
        let sentinel = caller.join("fixture-scenario");
        std::fs::write(&sentinel, "positive\n").expect("sentinel");
        let run_dir = super::create_run_dir().expect("run dir");
        let transport = crate::Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        };
        let verified = crate::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport,
            }],
            None,
            std::path::Path::new("/bin/sh"),
        )
        .expect("verified sh");
        let consent = crate::Destination {
            provider: "loopback".to_owned(),
            model_id: "synthetic-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "http://127.0.0.1:43117/v1".to_owned(),
        };
        let process =
            super::OmpRpcSession::create_process_in(&verified, &run_dir, &consent, &[], &[])
                .await
                .expect("spawn");
        assert!(
            !run_dir.join("fixture-scenario").exists(),
            "non-fixture spawn copied caller fixture scenario"
        );
        assert_eq!(
            std::fs::read_to_string(&sentinel).expect("sentinel"),
            "positive\n"
        );
        let _proof = super::reclaim_process(
            process,
            super::ReclaimReason::Shutdown,
            super::AbortObservation::NotRequested,
        )
        .await;
        let _ = std::fs::remove_dir_all(&run_dir);
    }

    #[test]
    fn host_auth_failure_maps_to_stable_refusal_without_stderr_detail() {
        assert!(super::is_auth_failure_text("missing API key"));
        assert!(super::is_auth_failure_text("authentication required"));
        for generic in [
            "unknown field api_key",
            "credential helper failed to start",
            "request 401 not found",
            "upstream error 1401",
        ] {
            assert!(!super::is_auth_failure_text(generic), "{generic}");
            let mut tail = super::StderrTail::default();
            tail.push(generic.as_bytes());
            let error = super::map_catalog_error(
                super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout"),
                true,
                &tail,
            );
            assert_eq!(error.code, Refusal::ProtocolError, "{generic}");
        }
        let mut auth = super::StderrTail::default();
        auth.push(b"401 Unauthorized: API_KEY=secret /private/path\n");
        let error = super::map_catalog_error(
            super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout")
                .with_protocol_code(-32089)
                .with_exit_code(5),
            true,
            &auth,
        );
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(error.protocol_code(), Some(-32089));
        assert_eq!(error.exit_code(), Some(5));
        assert_eq!(
            error.message,
            "omp RPC host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
        );
        let error = super::append_catalog_stderr(error, &auth);
        assert!(!error.message.contains("stderr:"));
        for forbidden in ["secret", "/private/path", "API_KEY", "Unauthorized"] {
            assert!(!error.message.contains(forbidden));
        }
    }

    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn send_prompt_auth_failure_maps_to_sanitized_host_auth() {
        for response in [
            json!({
                "type": "response",
                "id": "wire-1",
                "success": false,
                "error": "Unauthorized: API_KEY=sentinel-rpc-key"
            }),
            json!({
                "type": "response",
                "id": "wire-1",
                "success": false,
                "message": "not logged in sentinel-rpc-token"
            }),
            json!({
                "type": "response",
                "id": "wire-1",
                "success": false,
                "error": {"message": "authentication required /private/path"}
            }),
        ] {
            let error = prompt_failure(response).await;
            assert_eq!(error.code, Refusal::HostAuthUnavailable);
            assert_eq!(
                error.message,
                "omp RPC host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
            );
            assert!(error.source.is_none() || error.diagnostic().is_some());
            for forbidden in [
                "sentinel-rpc-key",
                "sentinel-rpc-token",
                "/private/path",
                "API_KEY",
                "Unauthorized",
                "not logged in",
                "authentication required",
            ] {
                assert!(!error.message.contains(forbidden), "leaked {forbidden}");
            }
        }
    }

    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn send_prompt_non_auth_failure_keeps_protocol_error() {
        for response in [
            json!({
                "type": "response",
                "id": "wire-1",
                "success": false,
                "error": "upstream unavailable"
            }),
            json!({
                "type": "response",
                "id": "wire-1",
                "success": false,
                "message": "unknown field api_key"
            }),
            json!({
                "type": "response",
                "id": "wire-1",
                "success": false,
                "error": {"message": "request was not successful"}
            }),
        ] {
            let error = prompt_failure(response).await;
            assert_eq!(error.code, Refusal::ProtocolError);
            assert_eq!(error.message, "omp RPC prompt was not successful");
            assert!(error.source.is_none() || error.diagnostic().is_some());
        }
    }

    #[test]
    fn catalog_pre_ready_missing_default_model_maps_to_sanitized_probe_failed() {
        let mut missing = super::StderrTail::default();
        missing.push(
            b"No default model selected. Select a local model with /model or --model.\nSee /secret/path/models.yml SECRET=value\n",
        );
        let error = super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout");
        let mapped = super::map_catalog_error(error, true, &missing);
        assert_eq!(mapped.code, Refusal::ProbeFailed);
        assert_eq!(mapped.message, super::MISSING_DEFAULT_MODEL_MESSAGE);
        let message = super::append_catalog_stderr(mapped, &missing).message;
        assert!(message.starts_with("omp RPC exited before ready: no default model selected"));
        assert!(message.contains("stderr:"));
        assert!(!message.contains("/secret/path"));
        assert!(!message.contains("models.yml"));

        let generic = super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout");
        let after_ready = super::map_catalog_error(generic, false, &missing);
        assert_eq!(after_ready.code, Refusal::ProtocolError);

        let mut coded = super::StderrTail::default();
        coded.push(b"spawn failed ENOENT /secret/path");
        let generic = super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout");
        let mapped = super::map_catalog_error(generic, true, &coded);
        assert_eq!(mapped.code, Refusal::ProtocolError);
        let message = super::append_catalog_stderr(mapped, &coded).message;
        assert!(message.contains("stderr:"));
        assert!(message.contains("code: ENOENT"));
        assert!(!message.contains("/secret/path"));
    }

    #[test]
    fn host_auth_overlay_omits_synthetic_model_overrides() {
        let consent = crate::Destination {
            provider: "stepfun-cn".to_owned(),
            model_id: "step-3.5-flash".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://api.stepfun.com/v1".to_owned(),
        };
        let host_overlay = super::render_overlay(&consent);
        assert!(host_overlay.contains("enabledModels:\n  - \"stepfun-cn/step-3.5-flash\""));
        assert!(host_overlay.contains("retry:\n  modelFallback: false\n  fallbackOn: any"));
        assert!(host_overlay.contains("\"stepfun-cn\":\n    serverSideFallback: false"));
        assert!(host_overlay.contains("advisor:\n  enabled: false"));
        assert!(host_overlay.contains("magicKeywords:\n  enabled: false"));
        assert!(
            host_overlay.contains("models:\n  offline: true\n  noJudge: true\n  noSpotlight: true")
        );
        assert!(host_overlay.contains("update:\n  auto: false"));
        assert!(host_overlay.contains("telemetry:\n  otlpExportEnabled: false"));
        assert!(!host_overlay.contains("api:"));
        assert!(!host_overlay.contains("baseUrl:"));
        assert!(!host_overlay.contains("\n    model:"));
        assert!(!host_overlay.contains("auth: none"));
        assert!(!host_overlay.contains("maxTokens: 256"));
    }

    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn host_auth_spawn_skips_synthetic_models_yml_and_drains_stderr() {
        let run_dir = super::create_run_dir().expect("run dir");
        let transport = crate::Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        };
        let verified = crate::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport,
            }],
            None,
            std::path::Path::new("/bin/sh"),
        )
        .expect("verified sh");
        let consent = crate::Destination {
            provider: "stepfun-cn".to_owned(),
            model_id: "step-3.5-flash".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://api.stepfun.com/v1".to_owned(),
        };
        let process =
            super::OmpRpcSession::create_process_in(&verified, &run_dir, &consent, &[], &[])
                .await
                .expect("spawn");
        assert_eq!(
            std::fs::read_to_string(run_dir.join(".env")).expect(".env"),
            "NULL_PROMPT=true\n"
        );
        let overlay = std::fs::read_to_string(run_dir.join("overlay.yml")).expect("overlay");
        assert!(overlay.contains("serverSideFallback: false"));
        assert!(!overlay.contains("baseUrl:"));
        assert!(
            !run_dir.join(".omp/agent/models.yml").exists(),
            "host-auth path must not write synthetic models.yml"
        );
        let _proof = super::reclaim_process(
            process,
            super::ReclaimReason::Shutdown,
            super::AbortObservation::NotRequested,
        )
        .await;
        let _ = std::fs::remove_dir_all(&run_dir);
    }

    #[cfg(all(unix, test))]
    #[tokio::test]
    async fn stderr_tail_drains_large_output_without_blocking_or_unbounded_buffer() {
        let run_dir = super::create_run_dir().expect("run dir");
        let transport = crate::Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        };
        let verified = crate::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport,
            }],
            None,
            std::path::Path::new("/bin/sh"),
        )
        .expect("verified sh");
        // Write > 128 KiB to stderr (exceeds default pipe buffers) via a short command.
        let args = vec![
            std::ffi::OsString::from("-c"),
            std::ffi::OsString::from(
                "i=0; while [ $i -lt 512 ]; do printf '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' >&2; i=$((i+1)); done",
            ),
        ];
        let (spawned, stderr) = super::Supervisor::new()
            .spawn_with_stderr(super::SpawnSpec {
                program: verified.canonical.as_path(),
                args: &args,
                cwd: &run_dir,
                env: &[],
                stdin: super::StdioMode::Piped,
                stdout: super::StdioMode::Piped,
                stderr: super::StdioMode::Piped,
            })
            .await
            .expect("spawn");
        let (tree, stdio) = spawned.into_parts();
        let stderr_state = Arc::new(std::sync::Mutex::new(super::StderrTail::default()));
        let stderr_task = tokio::spawn(super::drain_stderr(stderr, Arc::clone(&stderr_state)));
        let (sender, frames) = tokio::sync::mpsc::channel(4);
        let reader = tokio::spawn(super::read_frames(stdio.stdout, sender));
        let process = super::Process {
            run_dir: Some(run_dir),
            stdin: Some(stdio.stdin),
            tree: Some(tree),
            frames,
            reader,
            stderr_task: Some(stderr_task),
            stderr: Arc::clone(&stderr_state),
            next_id: 0,
            ready: false,
            inbox_failure: None,
            matched_assistant: false,
            turn_usage: None,
            consent: crate::Destination {
                provider: "loopback".to_owned(),
                model_id: "m".to_owned(),
                api: "openai-completions".to_owned(),
                base_url: "http://127.0.0.1:1/v1".to_owned(),
            },
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if stderr_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .bytes
                >= 512 * 256
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let proof = super::reclaim_process(
            process,
            super::ReclaimReason::Shutdown,
            super::AbortObservation::NotRequested,
        )
        .await;
        let _ = super::ensure_reclaimed(proof);
        let tail = stderr_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(tail.bytes, 512 * 256);
        assert_eq!(tail.tail.len(), super::MAX_STDERR_TAIL_BYTES);
    }

    #[test]
    fn base64_decoder_handles_padding_and_rejects_malformed() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("YQ==").unwrap(), b"a");
        assert_eq!(decode_base64("YWI=").unwrap(), b"ab");
        assert_eq!(decode_base64("YWJj").unwrap(), b"abc");
        assert!(decode_base64("A").is_err());
        assert!(decode_base64("****").is_err());
        assert!(decode_base64("AA=A").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn open_session_matches_explicit_binding_and_rejects_mismatch() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = crate::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![
                crate::ProfileBinding {
                    id: "primary".to_owned(),
                    profiles: vec![crate::SessionProfile::PureReasoning],
                    transport: crate::Transport::Rpc {
                        protocol: super::RPC_PROTOCOL.to_owned(),
                        args: vec!["--mode".to_owned(), "other".to_owned()],
                    },
                },
                crate::ProfileBinding {
                    id: "secondary".to_owned(),
                    profiles: vec![crate::SessionProfile::PureReasoning],
                    transport: super::rpc_transport(),
                },
            ],
            None,
            std::path::Path::new("/bin/sh"),
        )
        .expect("verified sh");
        let registry = crate::RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = super::OmpRpcDriver::new();

        let selected = driver.open_session(
            &runtime,
            &registry,
            crate::SessionOptions::new(dir.path())
                .with_profile(crate::SessionProfile::PureReasoning)
                .with_binding(Some("secondary".to_owned())),
        );
        assert!(selected.is_ok(), "explicit secondary binding must succeed");

        let mismatched = driver
            .open_session(
                &runtime,
                &registry,
                crate::SessionOptions::new(dir.path())
                    .with_profile(crate::SessionProfile::PureReasoning)
                    .with_binding(Some("missing".to_owned())),
            )
            .err()
            .expect("mismatched binding must refuse");
        assert_eq!(mismatched.code, crate::Refusal::Unsupported);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn write_line_pre_write_failures_report_not_dispatched() {
        let cancel_requested = AtomicBool::new(false);
        let cancel_notify = Notify::new();
        let dispatched = AtomicBool::new(false);
        let mut closed: Option<tokio::process::ChildStdin> = None;
        let error = super::write_line(
            &mut closed,
            "{\"type\":\"prompt\"}",
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            &cancel_requested,
            &cancel_notify,
            Some(&dispatched),
        )
        .await
        .expect_err("closed stdin must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(!error.prompt_dispatched);

        let mut child = tokio::process::Command::new("/bin/sh")
            .args(["-c", "sleep 5"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn fixture");
        let mut stdin = child.stdin.take();
        cancel_requested.store(true, super::Ordering::Release);
        cancel_notify.notify_one();
        let error = super::write_line(
            &mut stdin,
            "{\"type\":\"prompt\"}",
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            &cancel_requested,
            &cancel_notify,
            Some(&dispatched),
        )
        .await
        .expect_err("cancel before write must refuse");
        assert_eq!(error.code, Refusal::Cancelled);
        assert!(!error.prompt_dispatched);
        let _ = child.kill().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn write_line_partial_body_timeout_reports_dispatched() {
        let cancel_requested = AtomicBool::new(false);
        let cancel_notify = Notify::new();
        let dispatched = AtomicBool::new(false);
        let mut child = tokio::process::Command::new("/bin/sh")
            .args(["-c", "sleep 5"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn fixture");
        let mut stdin = child.stdin.take();
        let line = format!("{{\"blob\":\"{}\"}}", "x".repeat(1024 * 1024));
        let error = super::write_line(
            &mut stdin,
            &line,
            std::time::Instant::now() + std::time::Duration::from_millis(200),
            &cancel_requested,
            &cancel_notify,
            Some(&dispatched),
        )
        .await
        .expect_err("pipe-full body write must time out");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(
            error.prompt_dispatched,
            "partial body prefix reached the pipe before the deadline"
        );
        let _ = child.kill().await;
    }

    #[test]
    fn failed_responses_classify_actionable_errors_and_redact_detail() {
        for (detail, expected) in [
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
            let frame = json!({
                "type": "response",
                "success": false,
                "error": detail
            });
            let refusal = failed_response_error(
                frame.as_object().expect("frame object"),
                "omp RPC command was not successful",
            );
            assert_eq!(refusal.code, expected, "{detail}");
            assert!(!refusal.prompt_dispatched);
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
        let generic = json!({
            "type": "response",
            "success": false,
            "error": "opaque peer text"
        });
        let refusal = failed_response_error(
            generic.as_object().expect("frame object"),
            "omp RPC command was not successful",
        );
        assert_eq!(refusal.code, Refusal::ProtocolError);
        assert_eq!(refusal.message, "omp RPC command was not successful");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_close_retry_converges_to_real_proof() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("fixture root");
        let program = root.path().join("omp");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let program = std::fs::canonicalize(&program).expect("canonical fixture");
        let verified = super::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport: crate::Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &program,
        )
        .expect("verified fixture");
        let consent = crate::Destination {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        };
        let process =
            super::OmpRpcSession::create_process_in(&verified, root.path(), &consent, &[], &[])
                .await
                .expect("spawn fixture");
        let session = OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: super::declared_capabilities(),
            timeouts: super::Timeouts::default(),
            runtime: crate::RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_complete: Mutex::new(None),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: Mutex::new(()),
            process: Mutex::new(Some(process)),
            reclaim: super::ReclaimShared::new(),
            extra_args: Vec::new(),
            env: Vec::new(),
        };
        let barrier = Arc::new(Notify::new());
        session.reclaim.set_barrier(Arc::clone(&barrier));
        let mut close = Box::pin(session.close());
        std::future::poll_fn(|cx| {
            assert!(
                matches!(close.as_mut().poll(cx), std::task::Poll::Pending),
                "close must wait for the real reclaim"
            );
            std::task::Poll::Ready(())
        })
        .await;
        drop(close);
        assert!(session.reclaim.started());
        assert_eq!(session.reclaim.proof(), None);
        barrier.notify_one();
        let proof = tokio::time::timeout(std::time::Duration::from_secs(8), session.close())
            .await
            .expect("retry close must settle")
            .expect("retry close must return the real proof");
        assert!(proof.pgid.is_some());
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
        assert_eq!(proof.reason, ReclaimReason::Shutdown);
        assert_eq!(proof.abort, AbortObservation::NotRequested);
        super::ensure_reclaimed(proof).expect("clean reclaim");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn active_close_records_cancelled_reason_and_requested_abort() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("fixture root");
        let program = root.path().join("omp");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let program = std::fs::canonicalize(&program).expect("canonical fixture");
        let verified = super::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport: crate::Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &program,
        )
        .expect("verified fixture");
        let consent = crate::Destination {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        };
        let process =
            super::OmpRpcSession::create_process_in(&verified, root.path(), &consent, &[], &[])
                .await
                .expect("spawn fixture");
        let session = OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: super::declared_capabilities(),
            timeouts: super::Timeouts::default(),
            runtime: crate::RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(true),
            cancel_complete: Mutex::new(None),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: Mutex::new(()),
            process: Mutex::new(Some(process)),
            reclaim: super::ReclaimShared::new(),
            extra_args: Vec::new(),
            env: Vec::new(),
        };
        let proof = session.close().await.expect("active close");
        assert_eq!(proof.reason, ReclaimReason::Cancelled);
        assert_eq!(proof.abort, AbortObservation::Requested);
        super::ensure_reclaimed(proof).expect("clean reclaim");
    }

    #[test]
    fn closed_turn_failure_records_timeout_or_cancelled_reason_and_requested_abort() {
        let timeout = super::refused(Refusal::Timeout, "omp RPC timed out");
        assert_eq!(
            super::turn_reclaim_observation(&timeout, true),
            (ReclaimReason::Timeout, AbortObservation::Requested)
        );
        let interrupted = super::refused(Refusal::Cancelled, "omp RPC cancelled");
        assert_eq!(
            super::turn_reclaim_observation(&interrupted, true),
            (ReclaimReason::Cancelled, AbortObservation::Requested)
        );
        let broken = super::refused(Refusal::ProtocolError, "omp RPC protocol broke");
        assert_eq!(
            super::turn_reclaim_observation(&broken, true),
            (ReclaimReason::Cancelled, AbortObservation::Requested)
        );
        assert_eq!(
            super::turn_reclaim_observation(&broken, false),
            (ReclaimReason::Shutdown, AbortObservation::NotRequested)
        );
        assert_eq!(
            super::turn_reclaim_observation(&timeout, false),
            (ReclaimReason::Timeout, AbortObservation::Requested)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_interrupting_turn_records_cancelled_reason_and_requested_abort() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("fixture root");
        let program = root.path().join("omp");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let program = std::fs::canonicalize(&program).expect("canonical fixture");
        let verified = super::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport: crate::Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &program,
        )
        .expect("verified fixture");
        let consent = crate::Destination {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        };
        let process =
            super::OmpRpcSession::create_process_in(&verified, root.path(), &consent, &[], &[])
                .await
                .expect("spawn fixture");
        let session = OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: super::declared_capabilities(),
            timeouts: super::Timeouts::default(),
            runtime: crate::RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_complete: Mutex::new(None),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: Mutex::new(()),
            process: Mutex::new(Some(process)),
            reclaim: super::ReclaimShared::new(),
            extra_args: Vec::new(),
            env: Vec::new(),
        };
        let pure = crate::PureReasoning::new(
            consent,
            "close-during-turn".to_owned(),
            json!({"type": "object"}),
        )
        .expect("pure request");
        let mut sink = DiscardSink;
        let turn = session.turn(crate::TurnRequest::PureReasoning(pure), &mut sink);
        tokio::pin!(turn);
        tokio::select! {
            result = &mut turn => panic!("hanging turn must stay pending: {result:?}"),
            () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
        }
        let (turn_result, proof) = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            tokio::join!(&mut turn, session.close())
        })
        .await
        .expect("turn and close must settle");
        let proof = proof.expect("close proof");
        let error = turn_result.expect_err("close must interrupt the turn");
        assert_eq!(error.code, Refusal::Cancelled);
        assert_eq!(proof.reason, ReclaimReason::Cancelled);
        assert_eq!(proof.abort, AbortObservation::Requested);
        super::ensure_reclaimed(proof).expect("clean reclaim");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_turn_future_closes_session_and_reclaims() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let root = tempfile::tempdir().expect("fixture root");
        let program = root.path().join("omp");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let program = std::fs::canonicalize(&program).expect("canonical fixture");
        let verified = super::VerifiedRuntime::verify(
            "omp".to_owned(),
            vec![crate::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![crate::SessionProfile::PureReasoning],
                transport: crate::Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &program,
        )
        .expect("verified fixture");
        let consent = crate::Destination {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        };
        let process =
            super::OmpRpcSession::create_process_in(&verified, root.path(), &consent, &[], &[])
                .await
                .expect("spawn fixture");
        let session = OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: super::declared_capabilities(),
            timeouts: super::Timeouts::default(),
            runtime: crate::RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_complete: Mutex::new(None),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: Mutex::new(()),
            process: Mutex::new(Some(process)),
            reclaim: super::ReclaimShared::new(),
            extra_args: Vec::new(),
            env: Vec::new(),
        };
        let pure = crate::PureReasoning::new(
            consent.clone(),
            "drop".to_owned(),
            json!({"type": "object"}),
        )
        .expect("pure request");
        let mut sink = DiscardSink;
        {
            let turn = session.turn(crate::TurnRequest::PureReasoning(pure), &mut sink);
            tokio::pin!(turn);
            tokio::select! {
                _ = &mut turn => panic!("turn must stay pending until dropped"),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
        assert!(session.closed.load(Ordering::Acquire));
        assert!(!session.active.load(Ordering::Acquire));
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        let error = session
            .cancel()
            .await
            .expect_err("dropped turn must close the handle");
        assert_eq!(error.code, Refusal::HandleClosed);
        let pure =
            crate::PureReasoning::new(consent, "again".to_owned(), json!({"type": "object"}))
                .expect("pure request");
        let mut next = DiscardSink;
        let error = session
            .turn(crate::TurnRequest::PureReasoning(pure), &mut next)
            .await
            .expect_err("closed handle must refuse another turn");
        assert_eq!(error.code, Refusal::HandleClosed);
        let proof = session.close().await.expect("close");
        super::ensure_reclaimed(proof).expect("clean reclaim");
    }
    #[tokio::test]
    async fn public_operations_carry_real_stages() {
        let session = session_with_proof(ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::NotObserved,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::NotNeeded,
        ));
        let pure = crate::PureReasoning::new(
            crate::Destination::new(
                "fixture".to_owned(),
                "model".to_owned(),
                "api".to_owned(),
                "https://fixture.invalid".to_owned(),
            ),
            "hello".to_owned(),
            json!({"type": "object"}),
        )
        .expect("valid pure request");
        let error = session
            .turn(TurnRequest::PureReasoning(pure), &mut ())
            .await
            .expect_err("closed turn must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let error = session
            .attest()
            .await
            .expect_err("closed attest must refuse");
        assert_eq!(error.stage(), Some(FailureStage::PreludeSeal));
    }

    #[test]
    fn diagnostic_omp_rpc_wiring_carries_protocol_code_and_reclaim_stage() {
        let frame = serde_json::json!({
            "type": "response",
            "success": false,
            "code": -32088,
            "error": {"message": "opaque peer text"}
        });
        let refusal =
            super::failed_response_error(frame.as_object().expect("frame object"), "omp failed");
        assert_eq!(refusal.protocol_code(), Some(-32088));
        let auth = super::host_auth_unavailable(crate::DriverId::OmpRpc);
        assert_eq!(auth.stage(), Some(crate::FailureStage::AuthCheck));
        let catalog = super::map_catalog_error(
            super::protocol_error("fixture"),
            false,
            &super::StderrTail::default(),
        );
        assert_eq!(catalog.stage(), Some(crate::FailureStage::Catalog));
    }
}
