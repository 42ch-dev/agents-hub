//! Supervised Pi-compatible JSONL RPC driver.
//!
//! Spawns `pi --mode rpc --no-session` (or its PiG-compatible sibling) under the
//! kernel supervisor with a strict LF-delimited JSONL transport, inherited caller
//! environment, bounded handshake, `agent_settled` turn completion, `abort`
//! cancellation, and stdin-EOF shutdown followed by process-tree reclaim.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crate::catalog::cli::parse_available_models;
use crate::catalog::{CatalogCwd, safe_catalog_model_id, safe_catalog_name};
use crate::contracts::{ExtraArgPolicy, compose_launch_args};
use crate::driver_io::{AbortOnDrop, StderrTail, drain_stderr_tail, read_line_limited};
use crate::native::drivers::is_auth_failure_text;
use crate::refusal::{FailureStage, host_auth_unavailable, upstream_refusal};
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, LeaderState, ProcessTree, ReclaimCoordinator,
    ReclaimProof, ReclaimReason, ReclaimRequest, SpawnSpec, StdioMode, Supervisor, TreeExit,
    ensure_reclaimed,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource,
    ContentBlock, Driver, DriverId, FrameSink, HostAuthStatus, ModelCatalog, ModelInfo,
    ModelSelection, ProbeReport, ProviderInfo, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Session, SessionHandle, SessionOptions, SessionProfile,
    StopReason, ToolCallStatus, Transport, TurnFrame, TurnOutcome, TurnRequest, Usage, UsageFrame,
    VerifiedRuntime,
};
use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::acp_agent::validate_resume;

const PROTOCOL: &str = "pi-rpc";
const RPC_ARGS: &[&str] = &["--mode", "rpc", "--no-session"];
const RPC_SEALED_OPTIONS: &[&str] = &[
    "--mode",
    "--no-session",
    "--session",
    "--model",
    "--provider",
];
const HANDSHAKE_BUDGET: Duration = Duration::from_secs(10);
const COMMAND_BUDGET: Duration = Duration::from_secs(10);
const CANCEL_WAIT_BUDGET: Duration = Duration::from_secs(5);
const CLOSE_LOCK_BUDGET: Duration = Duration::from_secs(5);
const ORDERLY_EOF_BUDGET: Duration = Duration::from_secs(1);
const MAX_LINE_BYTES: usize = 1024 * 1024;
const STDERR_CLASSIFY_BUDGET: Duration = Duration::from_millis(100);

fn stderr_is_auth_failure(tail: &StderrTail) -> bool {
    let bytes = tail.snapshot();
    is_auth_failure_text(&String::from_utf8_lossy(&bytes))
}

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

fn is_host_auth_error(frame: &Map<String, Value>) -> bool {
    [frame.get("error"), frame.get("message")]
        .into_iter()
        .flatten()
        .filter_map(|value| {
            value
                .as_str()
                .or_else(|| value.get("message").and_then(Value::as_str))
        })
        .any(is_auth_failure_text)
}

fn pi_error(frame: &Map<String, Value>, fallback: &str) -> Refused {
    let refusal = if is_host_auth_error(frame) {
        host_auth_unavailable(DriverId::PiRpc)
    } else {
        let detail = [frame.get("error"), frame.get("message")]
            .into_iter()
            .flatten()
            .filter_map(|value| {
                value
                    .as_str()
                    .or_else(|| value.get("message").and_then(Value::as_str))
            })
            .collect::<Vec<_>>()
            .join(" ");
        upstream_refusal(Refusal::ProtocolError, fallback, &detail)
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

#[derive(Debug, Clone, Copy)]
struct Timeouts {
    handshake: Duration,
    command: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            handshake: HANDSHAKE_BUDGET,
            command: COMMAND_BUDGET,
        }
    }
}

/// Explicit protocol-step deadline budgets.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct PiRpcTimeouts {
    /// Bound for the get_state handshake.
    pub handshake: Duration,
    /// Bound for one command write/response.
    pub command: Duration,
}

impl PiRpcTimeouts {
    /// Creates explicit protocol-step budgets.
    #[must_use]
    pub fn new(handshake: Duration, command: Duration) -> Self {
        Self { handshake, command }
    }

    /// Replaces the handshake budget.
    #[must_use]
    pub fn with_handshake(mut self, handshake: Duration) -> Self {
        self.handshake = handshake;
        self
    }

    /// Replaces the command budget.
    #[must_use]
    pub fn with_command(mut self, command: Duration) -> Self {
        self.command = command;
        self
    }
}

impl From<PiRpcTimeouts> for Timeouts {
    fn from(timeouts: PiRpcTimeouts) -> Self {
        Self {
            handshake: timeouts.handshake,
            command: timeouts.command,
        }
    }
}

/// Driver for the supervised Pi/PiG JSONL RPC adapter.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct PiRpcDriver {
    timeouts: Timeouts,
    persistent_sessions: bool,
}

impl Default for PiRpcDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl PiRpcDriver {
    /// Creates a driver with the finite kernel deadlines.
    #[must_use]
    pub fn new() -> Self {
        Self {
            timeouts: Timeouts::default(),
            persistent_sessions: false,
        }
    }

    /// Creates a driver with explicit deadline budgets.
    #[must_use]
    pub fn with_timeouts(timeouts: PiRpcTimeouts) -> Self {
        Self {
            timeouts: timeouts.into(),
            persistent_sessions: false,
        }
    }

    /// Opts into persistent sessions instead of `--no-session`.
    #[must_use]
    pub fn with_persistent_sessions(mut self, persistent: bool) -> Self {
        self.persistent_sessions = persistent;
        self
    }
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

fn delta_tool_output(previous: Option<&String>, output: String) -> String {
    let Some(previous) = previous else {
        return output;
    };
    if output == *previous {
        return String::new();
    }
    if let Some(suffix) = output.strip_prefix(previous.as_str()) {
        return suffix.to_owned();
    }
    output
}

fn extract_tool_output(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Object(object) => {
            if let Some(blocks) = object.get("content").and_then(Value::as_array) {
                let texts: Vec<&str> = blocks
                    .iter()
                    .filter_map(|block| {
                        let block = block.as_object()?;
                        (block.get("type").and_then(Value::as_str) == Some("text"))
                            .then(|| block.get("text").and_then(Value::as_str))
                            .flatten()
                    })
                    .collect();
                if !texts.is_empty() {
                    return texts.join("\n");
                }
            }
            value.to_string()
        }
        other => other.to_string(),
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
        permission_policy: CapabilitySupport::ProtocolUnsupported,
        mcp_injection: CapabilitySupport::ProtocolUnsupported,
        resume: CapabilitySupport::Supported,
    }
}

fn validate_model_selection(selection: &ModelSelection) -> Result<(), Refused> {
    if !safe_catalog_model_id(&selection.model_id) || selection.model_id.starts_with('-') {
        return Err(refused(Refusal::InvalidInput, "pi RPC model id is invalid"));
    }
    if let Some(provider) = selection.provider.as_deref()
        && (!safe_catalog_name(provider) || provider.starts_with('-'))
    {
        return Err(refused(
            Refusal::InvalidInput,
            "pi RPC model provider is invalid",
        ));
    }
    Ok(())
}

fn validate_effort_level(level: &str) -> Result<(), Refused> {
    if !safe_catalog_name(level) || level.starts_with('-') {
        return Err(refused(
            Refusal::InvalidInput,
            "pi RPC reasoning effort is invalid",
        ));
    }
    Ok(())
}

fn build_launch_args(
    resume: Option<&str>,
    model: Option<&ModelSelection>,
    persistent: bool,
) -> Result<Vec<String>, Refused> {
    let mut args = vec!["--mode".to_owned(), "rpc".to_owned()];
    if let Some(token) = resume {
        args.push("--session".to_owned());
        args.push(token.to_owned());
    } else if !persistent {
        args.push("--no-session".to_owned());
    }
    if let Some(selection) = model {
        validate_model_selection(selection)?;
        args.push("--model".to_owned());
        args.push(selection.model_id.clone());
        if let Some(provider) = selection.provider.as_deref() {
            args.push("--provider".to_owned());
            args.push(provider.to_owned());
        }
    }
    Ok(args)
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(transport, Transport::Rpc { protocol, .. } if protocol.as_str() == PROTOCOL) {
        Ok(())
    } else {
        Err(refused(
            Refusal::Unsupported,
            "runtime transport is not pi-rpc",
        ))
    }
}

fn new_session(
    stdin: ChildStdin,
    process: Process,
    timeouts: Timeouts,
    persistent: bool,
) -> PiRpcSession {
    let capabilities = support_levels()
        .narrowed(&Capabilities {
            streaming: true,
            cancel: true,
            resume: persistent,
            ..Capabilities::default()
        })
        .to_capabilities();
    PiRpcSession {
        handle: SessionHandle::mint(),
        capabilities,
        persistent,
        session_id: StdMutex::new(None),
        timeouts,
        closed: AtomicBool::new(false),
        active: AtomicBool::new(false),
        accepting_steer: AtomicBool::new(false),
        cancel_requested: AtomicBool::new(false),
        prompt_dispatched: AtomicBool::new(false),
        cancel_complete: AsyncMutex::new(None),
        pending_abort: AsyncMutex::new(Vec::new()),
        retired: AsyncMutex::new(HashSet::new()),
        turning: AsyncMutex::new(()),
        close_notify: Notify::new(),
        cancel_done: Notify::new(),
        next_id: AtomicU64::new(0),
        stdin: AsyncMutex::new(Some(stdin)),
        process: AsyncMutex::new(Some(process)),
        pending_steer: AsyncMutex::new(HashMap::new()),
        close_shared: ReclaimCoordinator::new(),
    }
}

fn session_destination(model: Option<&Map<String, Value>>) -> Option<(String, String)> {
    let model = model?;
    let provider = model.get("provider").and_then(Value::as_str)?;
    let id = model.get("id").and_then(Value::as_str)?;
    (safe_catalog_name(provider) && safe_catalog_model_id(id))
        .then(|| (provider.to_owned(), id.to_owned()))
}

fn apply_default_destination(
    mut catalog: ModelCatalog,
    destination: Option<(String, String)>,
) -> ModelCatalog {
    let Some((provider, model_id)) = destination else {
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
) -> Result<ModelCatalog, Refused> {
    let verified = registry.resolve(runtime)?;
    registry.revalidate(runtime)?;
    let binding = verified
        .catalog_binding()
        .ok_or_else(|| refused(Refusal::Unsupported, "runtime has no catalog binding"))?;
    validate_transport(&binding.transport)
        .map_err(|error| error.with_default_stage(FailureStage::Startup))?;
    let launch_args = compose_launch_args(
        RPC_ARGS,
        RPC_SEALED_OPTIONS,
        binding.transport.args(),
        ExtraArgPolicy::Append,
    )?;
    let cwd = CatalogCwd::new()?;
    let (stdin, process) = spawn_process(&verified, &launch_args, cwd.path(), &[]).await?;
    let session = new_session(stdin, process, timeouts, false);
    let result = async {
        let destination = session
            .handshake(None)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        let providers = session
            .available_models_raw()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        Ok((destination, providers))
    }
    .await;
    let reason = match &result {
        Ok(_) => ReclaimReason::Shutdown,
        Err(error) => reclaim_reason_for(error),
    };
    let _ = session.stdin.lock().await.take();
    let proof = match session.process.lock().await.take() {
        Some(process) => reclaim_process(process, reason, AbortObservation::NotRequested).await,
        None => missing_proof(reason, AbortObservation::NotRequested),
    };
    match result {
        Ok((destination, providers)) => {
            ensure_reclaimed(&proof)?;
            let catalog =
                ModelCatalog::customizable(CatalogSource::PiRpcAvailableModels, providers)
                    .sanitized();
            Ok(apply_default_destination(catalog, destination))
        }
        Err(error) => {
            if let Err(reclaim) = ensure_reclaimed(&proof) {
                return Err(Refused {
                    code: reclaim.code,
                    message: reclaim.message,
                    source: Some(Box::new(error)),
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::Reclaim));
            }
            Err(error.with_default_stage(FailureStage::Catalog))
        }
    }
}

#[async_trait]
impl Driver for PiRpcDriver {
    fn id(&self) -> DriverId {
        DriverId::PiRpc
    }

    fn transport(&self) -> Transport {
        Transport::Rpc {
            protocol: PROTOCOL.to_owned(),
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

    fn supports_set_model(&self) -> bool {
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

    fn supports_steering(&self) -> bool {
        true
    }

    fn supports_persist_session(&self) -> bool {
        true
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        matches!(source, CatalogSource::PiRpcAvailableModels)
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
            RPC_ARGS,
            RPC_SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Append,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let cwd = std::env::temp_dir();
        let (stdin, process) = spawn_process(&verified, &launch_args, &cwd, &[])
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Startup))?;
        let session = new_session(stdin, process, self.timeouts, false);
        let handshake = session.handshake(None).await;
        let elapsed = started.elapsed();
        let _ = session.stdin.lock().await.take();
        let proof = match session.process.lock().await.take() {
            Some(process) => {
                reclaim_process(
                    process,
                    ReclaimReason::Shutdown,
                    AbortObservation::NotRequested,
                )
                .await
            }
            None => missing_proof(ReclaimReason::Shutdown, AbortObservation::NotRequested),
        };
        match handshake {
            Ok(_) => {
                ensure_reclaimed(&proof)?;
                let support = support_levels().narrowed(&Capabilities {
                    streaming: true,
                    cancel: true,
                    ..Capabilities::default()
                });
                Ok(ProbeReport {
                    runtime: runtime.clone(),
                    driver: DriverId::PiRpc,
                    profile,
                    negotiated: support.to_capabilities(),
                    support,
                    supported_profiles: self.supported_profiles(),
                    pure_reasoning_support: self.pure_reasoning_support(),
                    structured_shot_support: self.structured_shot_support(),
                    host_auth: HostAuthStatus::Unobserved,
                    handshake: elapsed,
                })
            }
            Err(error) => {
                if let Err(reclaim) = ensure_reclaimed(&proof) {
                    return Err(Refused {
                        code: reclaim.code,
                        message: reclaim.message,
                        source: Some(Box::new(error)),
                        prompt_dispatched: false,
                    }
                    .with_stage(FailureStage::Reclaim));
                }
                Err(error.with_default_stage(FailureStage::Initialize))
            }
        }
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
        let persistent =
            self.persistent_sessions || options.persist_session || options.resume.is_some();
        let base_args = build_launch_args(
            options.resume.as_deref(),
            options.model.as_ref(),
            persistent,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let base_refs: Vec<&str> = base_args.iter().map(String::as_str).collect();
        let launch_args = compose_launch_args(
            &base_refs,
            RPC_SEALED_OPTIONS,
            binding.transport.args(),
            ExtraArgPolicy::Append,
        )
        .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let cwd = fs::canonicalize(&options.cwd).map_err(|_| {
            refused(Refusal::InvalidInput, "pi RPC working directory is missing")
                .with_stage(FailureStage::SessionNew)
        })?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "pi RPC working directory is not a directory",
            )
            .with_stage(FailureStage::SessionNew));
        }
        let env_overlay = crate::supervise::env::spawn_overlay(&options.env);
        let (stdin, process) = spawn_process(&verified, &launch_args, &cwd, &env_overlay).await?;
        let session = new_session(stdin, process, self.timeouts, persistent);
        let startup = async {
            session
                .handshake(options.model.as_ref())
                .await
                .map_err(|error| error.with_default_stage(FailureStage::Initialize))?;
            if let Some(effort) = options.reasoning_effort.as_deref().or_else(|| {
                options
                    .model
                    .as_ref()
                    .and_then(|selection| selection.reasoning_effort.as_deref())
            }) {
                session
                    .set_thinking_level_locked(effort)
                    .await
                    .map_err(|error| error.with_default_stage(FailureStage::Initialize))?;
            }
            Ok::<(), Refused>(())
        }
        .await;
        if let Err(error) = startup {
            let _ = session.stdin.lock().await.take();
            if let Some(process) = session.process.lock().await.take() {
                let proof = reclaim_process(
                    process,
                    reclaim_reason_for(&error),
                    AbortObservation::NotRequested,
                )
                .await;
                if let Err(reclaim) = ensure_reclaimed(&proof) {
                    return Err(Refused {
                        code: reclaim.code,
                        message: reclaim.message,
                        source: Some(Box::new(error)),
                        prompt_dispatched: false,
                    }
                    .with_stage(FailureStage::Reclaim));
                }
            }
            return Err(error.with_default_stage(FailureStage::Initialize));
        }
        Ok(Box::new(session) as Box<dyn Session>)
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        read_catalog(runtime, registry, self.timeouts).await
    }
}

enum FrameEvent {
    Frame(Map<String, Value>),
    Fatal(Refusal),
    Closed,
}

struct Process {
    tree: Option<ProcessTree>,
    frames: mpsc::Receiver<FrameEvent>,
    reader: AbortOnDrop,
    stderr: Arc<StdMutex<StderrTail>>,
    stderr_task: Option<AbortOnDrop>,
    stdout_eof: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClassifyMode {
    /// Only drain stderr once the child has reached a terminal state.
    LivePeer,
    /// Transport write failed or stdout/stdin closed; drain stderr up to the
    /// budget even if `stdout_eof`/`waitid(WNOHANG)` has not observed exit yet.
    TransportClosed,
}

impl Process {
    fn terminal_state(&mut self) -> bool {
        if self.stdout_eof.load(Ordering::Acquire) {
            return true;
        }
        matches!(
            self.tree.as_mut().map(|tree| tree.leader()),
            Some(LeaderState::Exited(_) | LeaderState::AlreadyReaped)
        )
    }

    #[cfg(all(test, unix))]
    async fn classify(&mut self, error: Refused) -> Refused {
        self.classify_with(error, ClassifyMode::LivePeer).await
    }

    async fn classify_with(&mut self, error: Refused, mode: ClassifyMode) -> Refused {
        if error.code != Refusal::ProtocolError {
            return error;
        }
        // Only inspect stderr once the process has reached a terminal state or
        // the transport itself broke/closed; a live child returning a protocol
        // error must not stall waiting for stderr or be reclassified by
        // unrelated stderr text.
        if mode == ClassifyMode::LivePeer && !self.terminal_state() {
            return error;
        }
        let drained = match self.stderr_task.as_mut().and_then(|task| task.handle_mut()) {
            Some(handle) => tokio::time::timeout(STDERR_CLASSIFY_BUDGET, handle)
                .await
                .is_ok(),
            None => false,
        };
        if drained && let Some(mut task) = self.stderr_task.take() {
            task.disarm();
        }
        let auth_failure = {
            let tail = self
                .stderr
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            stderr_is_auth_failure(&tail)
        };
        if auth_failure {
            return host_auth_unavailable(DriverId::PiRpc)
                .with_prompt_dispatched(error.prompt_dispatched)
                .with_observed_codes(&error);
        }
        error
    }
}

async fn read_frames(
    stdout: ChildStdout,
    sender: mpsc::Sender<FrameEvent>,
    stdout_eof: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_line_limited(&mut reader, MAX_LINE_BYTES).await {
            Ok(None) => {
                stdout_eof.store(true, Ordering::Release);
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
                let Ok(value) = serde_json::from_str::<Value>(text) else {
                    let _ = sender.send(FrameEvent::Fatal(Refusal::ProtocolError)).await;
                    break;
                };
                let Value::Object(object) = value else {
                    let _ = sender.send(FrameEvent::Fatal(Refusal::ProtocolError)).await;
                    break;
                };
                if sender.send(FrameEvent::Frame(object)).await.is_err() {
                    return;
                }
            }
            Err(()) => {
                let _ = sender.send(FrameEvent::Fatal(Refusal::ProtocolError)).await;
                break;
            }
        }
    }
}

async fn spawn_process(
    verified: &VerifiedRuntime,
    launch_args: &[String],
    cwd: &Path,
    env: &[(String, OsString)],
) -> Result<(ChildStdin, Process), Refused> {
    let args: Vec<OsString> = launch_args.iter().map(OsString::from).collect();
    let (spawned, stderr) = match Supervisor::new()
        .spawn_with_stderr(SpawnSpec {
            program: verified.canonical.as_path(),
            args: &args,
            cwd,
            env,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Piped,
        })
        .await
    {
        Ok(spawned) => spawned,
        Err(error) => {
            return Err(Refused {
                code: Refusal::SpawnFailed,
                message: "pi RPC process failed to start".to_owned(),
                source: Some(Box::new(error)),
                prompt_dispatched: false,
            }
            .with_stage(FailureStage::Spawn));
        }
    };
    let (tree, stdio) = spawned.into_parts();
    let stderr_state = Arc::new(StdMutex::new(StderrTail::default()));
    let stderr_task = AbortOnDrop::new(tokio::spawn(drain_stderr_tail(
        stderr,
        Arc::clone(&stderr_state),
    )));
    let (sender, frames) = mpsc::channel(64);
    let stdout_eof = Arc::new(AtomicBool::new(false));
    let reader = AbortOnDrop::new(tokio::spawn(read_frames(
        stdio.stdout,
        sender,
        Arc::clone(&stdout_eof),
    )));
    Ok((
        stdio.stdin,
        Process {
            tree: Some(tree),
            frames,
            reader,
            stderr: stderr_state,
            stderr_task: Some(stderr_task),
            stdout_eof,
        },
    ))
}

async fn write_bytes(
    stdin: &AsyncMutex<Option<ChildStdin>>,
    mut bytes: &[u8],
    budget: Duration,
    dispatched: Option<&AtomicBool>,
) -> Result<(), Refused> {
    let mut guard = stdin.lock().await;
    let Some(stdin) = guard.as_mut() else {
        return Err(protocol_error("pi RPC stdin is closed"));
    };
    tokio::time::timeout(budget, async {
        while !bytes.is_empty() {
            let written = stdin
                .write(bytes)
                .await
                .map_err(|_| protocol_error("pi RPC write failed"))?;
            if written == 0 {
                return Err(protocol_error("pi RPC write failed"));
            }
            if let Some(dispatched) = dispatched {
                dispatched.store(true, Ordering::Release);
            }
            bytes = &bytes[written..];
        }
        stdin
            .flush()
            .await
            .map_err(|_| protocol_error("pi RPC write failed"))?;
        Ok::<(), Refused>(())
    })
    .await
    .map_err(|_| Refused::from(Refusal::Timeout))?
}

async fn write_command_with_dispatch(
    stdin: &AsyncMutex<Option<ChildStdin>>,
    value: &Value,
    budget: Duration,
    dispatched: Option<&AtomicBool>,
) -> Result<(), (Refused, ClassifyMode)> {
    let mut buf = serde_json::to_vec(value).map_err(|_| {
        (
            protocol_error("pi RPC command cannot be serialized"),
            ClassifyMode::LivePeer,
        )
    })?;
    buf.push(b'\n');
    write_bytes(stdin, &buf, budget, dispatched)
        .await
        .map_err(|error| (error, ClassifyMode::TransportClosed))
}

async fn write_command(
    stdin: &AsyncMutex<Option<ChildStdin>>,
    value: &Value,
    budget: Duration,
) -> Result<(), Refused> {
    write_command_with_dispatch(stdin, value, budget, None)
        .await
        .map_err(|(error, _)| error)
}

async fn next_frame(
    frames: &mut mpsc::Receiver<FrameEvent>,
    deadline: Option<Instant>,
) -> Result<Map<String, Value>, (Refused, ClassifyMode)> {
    let event = match deadline {
        Some(deadline) => {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err((Refused::from(Refusal::Timeout), ClassifyMode::LivePeer));
            }
            tokio::time::timeout(remaining, frames.recv())
                .await
                .map_err(|_| (Refused::from(Refusal::Timeout), ClassifyMode::LivePeer))?
        }
        None => frames.recv().await,
    };
    match event {
        Some(FrameEvent::Frame(frame)) => Ok(frame),
        Some(FrameEvent::Fatal(code)) => Err((Refused::from(code), ClassifyMode::LivePeer)),
        Some(FrameEvent::Closed) | None => Err((
            protocol_error("pi RPC process closed its stdout"),
            ClassifyMode::TransportClosed,
        )),
    }
}

async fn request(
    stdin: &AsyncMutex<Option<ChildStdin>>,
    process: &mut Process,
    retired: &AsyncMutex<HashSet<String>>,
    id: &str,
    command: &str,
    extra: Map<String, Value>,
    budget: Duration,
) -> Result<Value, Refused> {
    let mut fields = Map::new();
    fields.insert("id".to_owned(), Value::String(id.to_owned()));
    fields.insert("type".to_owned(), Value::String(command.to_owned()));
    for (key, value) in extra {
        fields.insert(key, value);
    }
    if let Err((error, mode)) =
        write_command_with_dispatch(stdin, &Value::Object(fields), budget, None).await
    {
        return Err(process.classify_with(error, mode).await);
    }
    let deadline = Instant::now() + budget;
    let mut mode = ClassifyMode::LivePeer;
    let result = async {
        loop {
            let frame = match next_frame(&mut process.frames, Some(deadline)).await {
                Ok(frame) => frame,
                Err((error, error_mode)) => {
                    mode = error_mode;
                    return Err(error);
                }
            };
            let Some(kind) = frame.get("type").and_then(Value::as_str) else {
                return Err(protocol_error("pi RPC record type is missing or invalid"));
            };
            if kind == "error" {
                return Err(pi_error(&frame, "pi RPC returned an error"));
            }
            if kind != "response" {
                continue;
            }
            if frame.get("id").and_then(Value::as_str) != Some(id) {
                let stale_id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
                let stale_reply = matches!(
                    frame.get("command").and_then(Value::as_str),
                    Some("abort" | "steer")
                );
                if stale_reply && retired.lock().await.remove(stale_id) {
                    continue;
                }
                return Err(protocol_error("pi RPC response id does not match"));
            }
            if frame.get("command").and_then(Value::as_str) != Some(command) {
                return Err(protocol_error("pi RPC response command does not match"));
            }
            if frame.get("success").and_then(Value::as_bool) != Some(true) {
                return Err(pi_error(&frame, "pi RPC command was not successful"));
            }
            return Ok(frame.get("data").cloned().unwrap_or(Value::Null));
        }
    }
    .await;
    match result {
        Ok(value) => Ok(value),
        Err(error) => Err(process.classify_with(error, mode).await),
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_prompt(
    stdin: &AsyncMutex<Option<ChildStdin>>,
    process: &mut Process,
    pending_abort: &AsyncMutex<Vec<String>>,
    pending_steer: &AsyncMutex<HashMap<String, oneshot::Sender<Result<(), Refused>>>>,
    retired: &AsyncMutex<HashSet<String>>,
    id: &str,
    message: &str,
    sink: &mut dyn FrameSink,
    timeouts: Timeouts,
    dispatched: &AtomicBool,
) -> Result<TurnOutcome, Refused> {
    let mut fields = Map::new();
    fields.insert("id".to_owned(), Value::String(id.to_owned()));
    fields.insert("type".to_owned(), Value::String("prompt".to_owned()));
    fields.insert("message".to_owned(), Value::String(message.to_owned()));
    if let Err((error, mode)) = write_command_with_dispatch(
        stdin,
        &Value::Object(fields),
        timeouts.command,
        Some(dispatched),
    )
    .await
    {
        let error = process.classify_with(error, mode).await;
        return Err(error
            .with_prompt_dispatched(dispatched.load(Ordering::Acquire))
            .with_default_stage(FailureStage::PromptDispatch));
    }
    let mut accepted = false;
    let mut mode = ClassifyMode::LivePeer;
    let result = async {
        let ack_deadline = Instant::now() + timeouts.command;
        let mut turn_usage: Option<Usage> = None;
        let mut saw_message_end_usage = false;
        let mut last_tool_output: HashMap<String, String> = HashMap::new();
        loop {
            let deadline = (!accepted).then_some(ack_deadline);
            let frame = match next_frame(&mut process.frames, deadline).await {
                Ok(frame) => frame,
                Err((error, error_mode)) => {
                    mode = error_mode;
                    return Err(error);
                }
            };
            let Some(kind) = frame.get("type").and_then(Value::as_str) else {
                return Err(protocol_error("pi RPC record type is missing or invalid"));
            };
            match kind {
                "error" => return Err(pi_error(&frame, "pi RPC returned an error")),
                "response" => match frame.get("command").and_then(Value::as_str) {
                    Some("prompt") => {
                        if frame.get("id").and_then(Value::as_str) != Some(id) {
                            return Err(protocol_error("pi RPC prompt response id does not match"));
                        }
                        if frame.get("success").and_then(Value::as_bool) != Some(true) {
                            return Err(pi_error(&frame, "pi RPC prompt was rejected"));
                        }
                        if accepted {
                            return Err(protocol_error("pi RPC duplicate prompt response"));
                        }
                        let disposition = frame
                            .get("data")
                            .and_then(Value::as_object)
                            .and_then(|data| data.get("disposition"))
                            .and_then(Value::as_str);
                        match disposition {
                            Some("started" | "queued") => accepted = true,
                            Some("handled") => {
                                return Ok(TurnOutcome {
                                    stop: StopReason::EndTurn,
                                    usage: None,
                                });
                            }
                            _ => {
                                return Err(protocol_error(
                                    "pi RPC prompt disposition is missing or invalid",
                                ));
                            }
                        }
                    }
                    Some("abort") => {
                        let abort_id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
                        let mut pending = pending_abort.lock().await;
                        if let Some(position) =
                            pending.iter().position(|expected| expected == abort_id)
                        {
                            pending.remove(position);
                            if frame.get("success").and_then(Value::as_bool) != Some(true) {
                                return Err(protocol_error("pi RPC abort was not successful"));
                            }
                        } else if !retired.lock().await.remove(abort_id) {
                            return Err(protocol_error("pi RPC abort response id does not match"));
                        }
                    }
                    Some("steer") => {
                        let steer_id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
                        let result = if frame.get("success").and_then(Value::as_bool) == Some(true)
                        {
                            Ok(())
                        } else {
                            Err(pi_error(&frame, "pi RPC steer was rejected")
                                .with_default_stage(FailureStage::PromptDispatch))
                        };
                        if let Some(waiter) = pending_steer.lock().await.remove(steer_id) {
                            let _ = waiter.send(result);
                        } else if !retired.lock().await.remove(steer_id) {
                            // Unknown steer replies without a pending waiter are ignored.
                        }
                    }
                    _ => return Err(protocol_error("pi RPC returned an unexpected response")),
                },
                "agent_settled" => {
                    if !accepted {
                        return Err(protocol_error(
                            "pi RPC settled before the prompt was accepted",
                        ));
                    }
                    let aborted =
                        frame
                            .get("aborted")
                            .and_then(Value::as_bool)
                            .ok_or_else(|| {
                                protocol_error("pi RPC settled record is missing aborted")
                            })?;
                    let stop = if aborted {
                        StopReason::Cancelled
                    } else {
                        StopReason::EndTurn
                    };
                    let usage = frame.get("usage").and_then(parse_usage).or(turn_usage);
                    return Ok(TurnOutcome { stop, usage });
                }
                "message_end" => {
                    if let Some(message) = frame.get("message").and_then(Value::as_object)
                        && message.get("role").and_then(Value::as_str) == Some("assistant")
                        && let Some(usage) = message.get("usage").and_then(parse_usage)
                    {
                        saw_message_end_usage = true;
                        add_usage(&mut turn_usage, usage);
                        if let Some(total) = turn_usage {
                            sink.push(TurnFrame::Usage {
                                usage: UsageFrame::from(total),
                            })
                            .map_err(|error| error.with_default_stage(FailureStage::Stream))?;
                        }
                    }
                }
                "agent_end" => {
                    if !saw_message_end_usage
                        && let Some(messages) = frame.get("messages").and_then(Value::as_array)
                    {
                        let mut updated = false;
                        for message in messages {
                            if let Some(object) = message.as_object()
                                && object.get("role").and_then(Value::as_str) == Some("assistant")
                                && let Some(usage) = object.get("usage").and_then(parse_usage)
                            {
                                add_usage(&mut turn_usage, usage);
                                updated = true;
                            }
                        }
                        if updated && let Some(total) = turn_usage {
                            sink.push(TurnFrame::Usage {
                                usage: UsageFrame::from(total),
                            })
                            .map_err(|error| error.with_default_stage(FailureStage::Stream))?;
                        }
                    }
                }
                "tool_execution_start" => {
                    let call_id = frame
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            protocol_error("pi RPC tool_execution_start is missing toolCallId")
                        })?;
                    let name = frame
                        .get("toolName")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            protocol_error("pi RPC tool_execution_start is missing toolName")
                        })?;
                    let input = frame
                        .get("args")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Map::new()));
                    sink.push(TurnFrame::ToolCall {
                        id: call_id.to_owned(),
                        name: name.to_owned(),
                        input,
                    })?;
                }
                "tool_execution_update" => {
                    let call_id = frame
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            protocol_error("pi RPC tool_execution_update is missing toolCallId")
                        })?
                        .to_owned();
                    let raw = extract_tool_output(frame.get("partialResult"));
                    let output = delta_tool_output(last_tool_output.get(&call_id), raw.clone());
                    last_tool_output.insert(call_id.clone(), raw);
                    sink.push(TurnFrame::ToolCallUpdate {
                        id: call_id,
                        output,
                        status: Some(ToolCallStatus::Running),
                        is_error: None,
                        exit_code: None,
                        diff: None,
                    })?;
                }
                "tool_execution_end" => {
                    let call_id = frame
                        .get("toolCallId")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            protocol_error("pi RPC tool_execution_end is missing toolCallId")
                        })?
                        .to_owned();
                    let raw = extract_tool_output(frame.get("result"));
                    let previous = last_tool_output.remove(&call_id);
                    let output = delta_tool_output(previous.as_ref(), raw);
                    let is_error = frame.get("isError").and_then(Value::as_bool);
                    let status = Some(if is_error == Some(true) {
                        ToolCallStatus::Failed
                    } else {
                        ToolCallStatus::Completed
                    });
                    sink.push(TurnFrame::ToolCallUpdate {
                        id: call_id,
                        output,
                        status,
                        is_error,
                        exit_code: None,
                        diff: None,
                    })?;
                }
                "message_update" => {
                    let event = frame
                        .get("assistantMessageEvent")
                        .and_then(Value::as_object)
                        .ok_or_else(|| {
                            protocol_error("pi RPC message_update is missing assistantMessageEvent")
                        })?;
                    let event_type = event
                        .get("type")
                        .and_then(Value::as_str)
                        .ok_or_else(|| protocol_error("pi RPC assistant event type is invalid"))?;
                    match event_type {
                        "text_delta" => {
                            let delta = event
                                .get("delta")
                                .and_then(Value::as_str)
                                .ok_or_else(|| protocol_error("pi RPC text delta is missing"))?;
                            sink.push(TurnFrame::Text {
                                delta: delta.to_owned(),
                            })
                            .map_err(|error| error.with_default_stage(FailureStage::Stream))?;
                        }
                        "thinking_delta" => {
                            let delta =
                                event.get("delta").and_then(Value::as_str).ok_or_else(|| {
                                    protocol_error("pi RPC thinking delta is missing")
                                })?;
                            sink.push(TurnFrame::Thought {
                                delta: delta.to_owned(),
                            })
                            .map_err(|error| error.with_default_stage(FailureStage::Stream))?;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    .await;
    match result {
        Ok(outcome) => Ok(outcome),
        Err(error) => {
            let stage = if accepted {
                FailureStage::Stream
            } else {
                FailureStage::PromptDispatch
            };
            Err(process
                .classify_with(error, mode)
                .await
                .with_prompt_dispatched(true)
                .with_default_stage(stage))
        }
    }
}

fn missing_proof(reason: ReclaimReason, abort: AbortObservation) -> ReclaimProof {
    ReclaimProof {
        pgid: None,
        reason,
        leader_exit: LeaderExit::NotObserved,
        tree_exit: TreeExit::Unverified,
        abort,
        cleanup: Cleanup::Failed {
            detail: "pi process tree was already released without a reclaim proof".to_owned(),
        },
    }
}

async fn reclaim_process(
    mut process: Process,
    reason: ReclaimReason,
    abort: AbortObservation,
) -> ReclaimProof {
    if let Some(handle) = process.reader.take() {
        handle.abort();
    }
    if let Some(task) = process.stderr_task.take() {
        drop(task);
    }
    match process.tree.take() {
        Some(tree) => {
            tree.reclaim(ReclaimRequest {
                reason,
                abort,
                budget: ReclaimCoordinator::default_budget(),
            })
            .await
        }
        None => missing_proof(reason, abort),
    }
}

fn reclaim_reason_for(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Cancelled => ReclaimReason::Cancelled,
        Refusal::Timeout => ReclaimReason::Timeout,
        _ => ReclaimReason::Shutdown,
    }
}

fn cancel_protocol_error(message: impl Into<String>) -> Refused {
    refused(Refusal::ProtocolError, message).with_stage(FailureStage::Cancel)
}

/// A live supervised Pi/PiG JSONL RPC session.
#[non_exhaustive]
pub struct PiRpcSession {
    handle: SessionHandle,
    capabilities: Capabilities,
    persistent: bool,
    session_id: StdMutex<Option<String>>,
    timeouts: Timeouts,
    closed: AtomicBool,
    active: AtomicBool,
    accepting_steer: AtomicBool,
    cancel_requested: AtomicBool,
    prompt_dispatched: AtomicBool,
    cancel_complete: AsyncMutex<Option<Result<(), Refused>>>,
    pending_abort: AsyncMutex<Vec<String>>,
    retired: AsyncMutex<HashSet<String>>,
    turning: AsyncMutex<()>,
    close_notify: Notify,
    cancel_done: Notify,
    next_id: AtomicU64,
    stdin: AsyncMutex<Option<ChildStdin>>,
    process: AsyncMutex<Option<Process>>,
    pending_steer: AsyncMutex<HashMap<String, oneshot::Sender<Result<(), Refused>>>>,
    close_shared: Arc<ReclaimCoordinator>,
}

struct TurnDropGuard<'a> {
    session: &'a PiRpcSession,
    armed: bool,
}

impl Drop for TurnDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let session = self.session;
        session.closed.store(true, Ordering::Release);
        session.accepting_steer.store(false, Ordering::Release);
        session.active.store(false, Ordering::Release);
        session.cancel_requested.store(false, Ordering::Release);
        session.close_notify.notify_waiters();
        session.cancel_done.notify_waiters();
        if let Ok(mut retired) = session.retired.try_lock()
            && let Ok(mut pending) = session.pending_abort.try_lock()
        {
            retired.extend(pending.drain(..));
        }
        if let Ok(mut waiters) = session.pending_steer.try_lock() {
            let mut ids = Vec::new();
            for (id, waiter) in waiters.drain() {
                ids.push(id);
                let _ = waiter.send(Err(Refused::new(
                    Refusal::HandleClosed,
                    "pi RPC turn was dropped before completion",
                )));
            }
            if !ids.is_empty()
                && let Ok(mut retired) = session.retired.try_lock()
            {
                retired.extend(ids);
            }
        }
    }
}

impl PiRpcSession {
    fn next_id(&self, prefix: &str) -> String {
        let next = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        format!("{prefix}-{next}")
    }

    fn validate_close_proof(&self, proof: ReclaimProof) -> Result<ReclaimProof, Refused> {
        self.close_shared.ensure_reclaimed()?;
        Ok(proof)
    }

    /// Returns the last reclaim proof once the process tree was reclaimed.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.close_shared.proof()
    }

    async fn handshake(
        &self,
        expected_model: Option<&ModelSelection>,
    ) -> Result<Option<(String, String)>, Refused> {
        let id = self.next_id("state");
        let mut guard = self.process.lock().await;
        let Some(process) = guard.as_mut() else {
            return Err(protocol_error("pi RPC process is not running"));
        };
        let data = request(
            &self.stdin,
            process,
            &self.retired,
            &id,
            "get_state",
            Map::new(),
            self.timeouts.handshake,
        )
        .await?;
        let state = data
            .as_object()
            .ok_or_else(|| protocol_error("pi RPC get_state data is missing or invalid"))?;
        if let Some(id) = state.get("sessionId").and_then(Value::as_str)
            && validate_resume(id).is_ok()
            && let Ok(mut slot) = self.session_id.lock()
        {
            *slot = Some(id.to_owned());
        }
        match state.get("isStreaming") {
            None | Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => {
                return Err(protocol_error("pi RPC session is streaming before prompt"));
            }
            Some(_) => {
                return Err(protocol_error("pi RPC isStreaming state is not a boolean"));
            }
        }
        let model = state.get("model").and_then(Value::as_object);
        if let Some(selection) = expected_model {
            let model = model.ok_or_else(|| Refused::from(Refusal::CapabilityUnproven))?;
            let actual_id = model.get("id").and_then(Value::as_str).unwrap_or_default();
            let actual_provider = model
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let provider_matches = selection
                .provider
                .as_deref()
                .is_none_or(|provider| actual_provider == provider);
            if actual_id != selection.model_id || !provider_matches {
                return Err(Refusal::CapabilityUnproven.into());
            }
        }
        Ok(session_destination(model))
    }

    async fn wait_closed(&self) {
        loop {
            let notified = self.close_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }

    async fn lock_turning_or_closed(
        &self,
        stage: FailureStage,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>, Refused> {
        tokio::select! {
            biased;
            () = self.wait_closed() => Err(Refused::from(Refusal::HandleClosed).with_stage(stage)),
            guard = self.turning.lock() => {
                if self.closed.load(Ordering::Acquire) {
                    Err(Refused::from(Refusal::HandleClosed).with_stage(stage))
                } else {
                    Ok(guard)
                }
            }
        }
    }

    async fn session_request(
        &self,
        id: &str,
        command: &str,
        extra: Map<String, Value>,
        stage: FailureStage,
    ) -> Result<Value, Refused> {
        let mut guard = tokio::select! {
            biased;
            () = self.wait_closed() => {
                return Err(Refused::from(Refusal::HandleClosed).with_stage(stage));
            }
            guard = self.process.lock() => guard,
        };
        let Some(process) = guard.as_mut() else {
            return Err(protocol_error("pi RPC process is not running").with_default_stage(stage));
        };
        tokio::select! {
            biased;
            () = self.wait_closed() => {
                Err(Refused::from(Refusal::HandleClosed).with_stage(stage))
            }
            result = request(
                &self.stdin,
                process,
                &self.retired,
                id,
                command,
                extra,
                self.timeouts.command,
            ) => result.map_err(|error| error.with_default_stage(stage)),
        }
    }

    async fn current_destination(&self) -> Result<Option<(String, String)>, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed));
        }
        let _turning = self.lock_turning_or_closed(FailureStage::Catalog).await?;
        let id = self.next_id("state");
        let data = self
            .session_request(&id, "get_state", Map::new(), FailureStage::Catalog)
            .await?;
        let state = data
            .as_object()
            .ok_or_else(|| protocol_error("pi RPC get_state data is missing or invalid"))?;
        Ok(session_destination(
            state.get("model").and_then(Value::as_object),
        ))
    }

    async fn available_models_raw(&self) -> Result<Vec<ProviderInfo>, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Catalog));
        }
        let _turning = self.lock_turning_or_closed(FailureStage::Catalog).await?;
        let id = self.next_id("models");
        let data = self
            .session_request(
                &id,
                "get_available_models",
                Map::new(),
                FailureStage::Catalog,
            )
            .await?;
        parse_available_models(&data)
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    /// Queries the session's available models via `get_available_models` and
    /// returns sanitized provider/model entries.
    ///
    /// # Errors
    ///
    /// Returns a refusal if the session is closed, the command fails, or the
    /// response omits `models`.
    pub async fn available_models(&self) -> Result<Vec<ProviderInfo>, Refused> {
        let providers = self.available_models_raw().await?;
        Ok(
            ModelCatalog::customizable(CatalogSource::PiRpcAvailableModels, providers)
                .sanitized()
                .providers,
        )
    }

    /// Switches the active session's model via the `set_model` RPC command.
    ///
    /// Pi requires both `provider` and `modelId` in `set_model`.
    ///
    /// # Errors
    ///
    /// Returns `INVALID_INPUT` when `provider` is missing or either field is
    /// unsafe, or a protocol/auth refusal if the RPC command fails.
    pub async fn set_model(&self, selection: &ModelSelection) -> Result<(), Refused> {
        async {
            validate_model_selection(selection)?;
            if let Some(effort) = selection.reasoning_effort.as_deref() {
                validate_effort_level(effort)?;
            }
            let provider = selection.provider.as_deref().ok_or_else(|| {
                refused(
                    Refusal::InvalidInput,
                    "pi RPC set_model requires an explicit provider",
                )
            })?;
            if self.closed.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::HandleClosed));
            }
            let _turning = self.lock_turning_or_closed(FailureStage::Catalog).await?;
            let id = self.next_id("model");
            let mut extra = Map::new();
            extra.insert("provider".to_owned(), Value::String(provider.to_owned()));
            extra.insert(
                "modelId".to_owned(),
                Value::String(selection.model_id.clone()),
            );
            self.session_request(&id, "set_model", extra, FailureStage::Catalog)
                .await?;
            if let Some(effort) = selection.reasoning_effort.as_deref() {
                self.set_thinking_level_locked(effort)
                    .await
                    .map_err(|mut error| {
                        error.message = format!(
                            "pi RPC model switched to '{}' but set_thinking_level failed: {}",
                            selection.model_id, error.message
                        );
                        error
                    })?;
            }
            Ok(())
        }
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    /// Sets the active session's thinking level via the `set_thinking_level` RPC command.
    ///
    /// # Errors
    ///
    /// Returns `INVALID_INPUT` when `level` is unsafe, or a protocol/auth
    /// refusal if the RPC command fails.
    pub async fn set_thinking_level(&self, level: &str) -> Result<(), Refused> {
        async {
            validate_effort_level(level)?;
            if self.closed.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::HandleClosed));
            }
            let _turning = self.lock_turning_or_closed(FailureStage::Catalog).await?;
            self.set_thinking_level_locked(level).await
        }
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    async fn set_thinking_level_locked(&self, level: &str) -> Result<(), Refused> {
        let id = self.next_id("thinking");
        let mut extra = Map::new();
        extra.insert("level".to_owned(), Value::String(level.to_owned()));
        self.session_request(&id, "set_thinking_level", extra, FailureStage::Catalog)
            .await?;
        Ok(())
    }

    /// Switches the active session to another saved session via
    /// `switch_session`.
    ///
    /// # Errors
    ///
    /// Returns `INVALID_INPUT` for invalid tokens, `CANCELLED` if the peer
    /// reports `cancelled: true`, or a protocol/auth refusal on failure.
    pub async fn switch_session(&self, session_path: &str) -> Result<(), Refused> {
        validate_resume(session_path)
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::SessionNew));
        }
        let _turning = self
            .lock_turning_or_closed(FailureStage::SessionNew)
            .await?;
        let id = self.next_id("session");
        let mut extra = Map::new();
        extra.insert(
            "sessionPath".to_owned(),
            Value::String(session_path.to_owned()),
        );
        let data = self
            .session_request(&id, "switch_session", extra, FailureStage::SessionNew)
            .await?;
        if data.get("cancelled").and_then(Value::as_bool) == Some(true) {
            return Err(
                refused(Refusal::Cancelled, "pi RPC switch_session was cancelled")
                    .with_stage(FailureStage::Cancel),
            );
        }
        if let Ok(mut slot) = self.session_id.lock() {
            *slot = Some(session_path.to_owned());
        }
        Ok(())
    }

    async fn retire_pending_requests(&self) {
        let aborts: Vec<String> = self.pending_abort.lock().await.drain(..).collect();
        if !aborts.is_empty() {
            self.retired.lock().await.extend(aborts);
        }
    }

    async fn fail_pending_steers(&self) {
        let pending: Vec<(String, oneshot::Sender<Result<(), Refused>>)> = {
            let mut waiters = self.pending_steer.lock().await;
            self.accepting_steer.store(false, Ordering::Release);
            waiters.drain().collect()
        };
        if pending.is_empty() {
            return;
        }
        {
            let mut retired = self.retired.lock().await;
            for (id, _) in &pending {
                retired.insert(id.clone());
            }
        }
        for (_, waiter) in pending {
            let _ = waiter.send(Err(Refused::new(
                Refusal::InvalidInput,
                "pi RPC turn ended before steer settled",
            )
            .with_stage(FailureStage::PromptDispatch)));
        }
    }

    async fn run_turn(
        &self,
        prompt: String,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let id = self.next_id("prompt");
        let mut guard = self.process.lock().await;
        let Some(process) = guard.as_mut() else {
            return Err(protocol_error("pi RPC process is not running")
                .with_stage(FailureStage::PromptDispatch));
        };
        tokio::select! {
            biased;
            () = self.wait_closed() => Err(Refused::from(Refusal::HandleClosed)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))),
            result = send_prompt(
                &self.stdin,
                process,
                &self.pending_abort,
                &self.pending_steer,
                &self.retired,
                &id,
                &prompt,
                sink,
                self.timeouts,
                &self.prompt_dispatched,
            ) => result,
        }
    }

    async fn reclaim_after_failure(&self, error: &Refused) {
        let closed = self.closed.load(Ordering::Acquire);
        let cancelled = error.code == Refusal::Cancelled;
        let abort = if cancelled || self.cancel_requested.load(Ordering::Acquire) || closed {
            AbortObservation::Requested
        } else {
            AbortObservation::NotRequested
        };
        let _ = self.stdin.lock().await.take();
        let process = self.process.lock().await.take();
        let Some(process) = process else {
            *self.cancel_complete.lock().await =
                Some(Err(refused(error.code, error.message.clone())
                    .with_prompt_dispatched(error.prompt_dispatched)
                    .with_observed_codes(error)
                    .with_stage(FailureStage::Cancel)));
            self.active.store(false, Ordering::Release);
            self.cancel_requested.store(false, Ordering::Release);
            self.cancel_done.notify_waiters();
            return;
        };
        let reason = if closed {
            ReclaimReason::Shutdown
        } else {
            reclaim_reason_for(error)
        };
        self.close_shared
            .claim(async move { reclaim_process(process, reason, abort).await });
        let proof = self.close_shared.wait().await;
        self.closed.store(true, Ordering::Release);
        let reclaim = ensure_reclaimed(&proof);
        let cancel_result = match reclaim {
            Err(reclaim) => Err(reclaim.with_prompt_dispatched(error.prompt_dispatched)),
            Ok(()) if cancelled => Ok(()),
            Ok(()) => Err(refused(error.code, error.message.clone())
                .with_prompt_dispatched(error.prompt_dispatched)
                .with_observed_codes(error)
                .with_stage(FailureStage::Cancel)),
        };
        *self.cancel_complete.lock().await = Some(cancel_result);
        self.active.store(false, Ordering::Release);
        self.cancel_requested.store(false, Ordering::Release);
        self.cancel_done.notify_waiters();
    }
}

#[async_trait]
impl Session for PiRpcSession {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn resume_token(&self) -> Option<String> {
        if !self.persistent {
            return None;
        }
        self.session_id
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn prompt_dispatched(&self) -> bool {
        self.prompt_dispatched.load(Ordering::Acquire)
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        let providers = self
            .available_models()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        Ok(providers
            .into_iter()
            .flat_map(|provider| {
                let provider_id = provider.id;
                provider
                    .models
                    .into_iter()
                    .map(move |model| model.with_provider(Some(provider_id.clone())))
            })
            .collect())
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        Ok(self
            .current_destination()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?
            .map(|(provider, model_id)| {
                ModelInfo::new(model_id, None, None).with_provider(Some(provider))
            }))
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        if selection.service_tier.is_some() {
            return Err(refused(
                Refusal::Unsupported,
                "pi RPC set_model does not accept a service tier override",
            )
            .with_stage(FailureStage::Catalog));
        }
        PiRpcSession::set_model(self, &selection).await
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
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
        let content =
            match request {
                TurnRequest::Agentic { prompt } => vec![ContentBlock::Text { text: prompt }],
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
        let prompt = ContentBlock::plain_text(&content).ok_or_else(|| {
            Refused::new(
                Refusal::Unsupported,
                "pi RPC accepts plain-text prompts only",
            )
            .with_stage(FailureStage::PromptDispatch)
        })?;
        self.cancel_requested.store(false, Ordering::Release);
        self.prompt_dispatched.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active.store(true, Ordering::Release);
        self.accepting_steer.store(true, Ordering::Release);
        let mut drop_guard = TurnDropGuard {
            session: self,
            armed: true,
        };
        let result = self.run_turn(prompt, sink).await;
        self.retire_pending_requests().await;
        self.fail_pending_steers().await;
        let error = match result {
            Ok(outcome) => {
                let cancel_result = if self.cancel_requested.load(Ordering::Acquire)
                    && outcome.stop != StopReason::Cancelled
                {
                    Some(Err(cancel_protocol_error(
                        "pi RPC turn completed after cancel",
                    )
                    .with_prompt_dispatched(
                        self.prompt_dispatched.load(Ordering::Acquire),
                    )))
                } else {
                    Some(Ok(()))
                };
                *self.cancel_complete.lock().await = cancel_result;
                self.active.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                self.cancel_done.notify_waiters();
                drop_guard.armed = false;
                return Ok(outcome);
            }
            Err(error) => error,
        };
        self.reclaim_after_failure(&error).await;
        drop_guard.armed = false;
        if let Some(proof) = self.close_shared.proof()
            && let Err(reclaim) = ensure_reclaimed(&proof)
        {
            return Err(reclaim.with_prompt_dispatched(error.prompt_dispatched));
        }
        Err(error)
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        let id = self.next_id("steer");
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self.pending_steer.lock().await;
            if self.closed.load(Ordering::Acquire) {
                return Err(
                    Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
                );
            }
            if !self.active.load(Ordering::Acquire) || !self.accepting_steer.load(Ordering::Acquire)
            {
                return Err(
                    Refused::new(Refusal::InvalidInput, "no active turn to steer")
                        .with_stage(FailureStage::PromptDispatch),
                );
            }
            pending.insert(id.clone(), sender);
        }
        let mut fields = Map::new();
        fields.insert("id".to_owned(), Value::String(id.clone()));
        fields.insert("type".to_owned(), Value::String("steer".to_owned()));
        fields.insert("message".to_owned(), Value::String(prompt));
        if let Err(error) =
            write_command(&self.stdin, &Value::Object(fields), self.timeouts.command).await
        {
            self.pending_steer.lock().await.remove(&id);
            if error.code == Refusal::Timeout {
                self.retired.lock().await.insert(id.clone());
            }
            if self.closed.load(Ordering::Acquire) {
                return Err(
                    Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
                );
            }
            return Err(error.with_default_stage(FailureStage::PromptDispatch));
        }
        let result = match tokio::time::timeout(self.timeouts.command, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Refused::new(
                Refusal::InvalidInput,
                "pi RPC turn ended before steer settled",
            )),
            Err(_) => {
                let removed = self.pending_steer.lock().await.remove(&id).is_some();
                if removed {
                    self.retired.lock().await.insert(id.clone());
                }
                Err(Refused::from(Refusal::Timeout))
            }
        };
        result.map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))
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
        let id = self.next_id("abort");
        self.pending_abort.lock().await.push(id.clone());
        let mut fields = Map::new();
        fields.insert("id".to_owned(), Value::String(id.clone()));
        fields.insert("type".to_owned(), Value::String("abort".to_owned()));
        if let Err(error) =
            write_command(&self.stdin, &Value::Object(fields), self.timeouts.command).await
        {
            self.pending_abort.lock().await.retain(|value| value != &id);
            if error.code == Refusal::Timeout {
                self.retired.lock().await.insert(id.clone());
            }
            self.cancel_requested.store(false, Ordering::Release);
            let dispatched = self.prompt_dispatched.load(Ordering::Acquire);
            if self.closed.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::HandleClosed)
                    .with_stage(FailureStage::Cancel)
                    .with_prompt_dispatched(dispatched));
            }
            return Err(error
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(dispatched));
        }
        let deadline = Instant::now() + CANCEL_WAIT_BUDGET;
        loop {
            let notified = self.cancel_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(result) = self.cancel_complete.lock().await.take() {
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
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Refused::from(Refusal::Timeout)
                    .with_stage(FailureStage::Cancel)
                    .with_prompt_dispatched(dispatched));
            }
            let _ = tokio::time::timeout(remaining, notified).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.close_shared.proof() {
            return self.validate_close_proof(proof);
        }
        self.closed.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
        {
            let mut stdin = match tokio::time::timeout(CLOSE_LOCK_BUDGET, self.stdin.lock()).await {
                Ok(stdin) => stdin,
                Err(_) => {
                    return Err(Refused::from(Refusal::Timeout).with_stage(FailureStage::Reclaim));
                }
            };
            let _ = stdin.take();
        }
        let _turning = tokio::time::timeout(CLOSE_LOCK_BUDGET, self.turning.lock())
            .await
            .ok();
        if let Some(proof) = self.close_shared.proof() {
            return self.validate_close_proof(proof);
        }
        let mut process_guard =
            match tokio::time::timeout(CLOSE_LOCK_BUDGET, self.process.lock()).await {
                Ok(guard) => guard,
                Err(_) => {
                    return Err(Refused::from(Refusal::Timeout).with_stage(FailureStage::Reclaim));
                }
            };
        if !self.close_shared.claimed() {
            let process = process_guard.take();
            // No await points between ownership take and claim: cancelling close
            // cannot orphan the tree or lose the detached reclaim.
            self.close_shared.claim(async move {
                match process {
                    Some(mut process) => {
                        let _ = tokio::time::timeout(ORDERLY_EOF_BUDGET, async {
                            while let Some(event) = process.frames.recv().await {
                                if !matches!(event, FrameEvent::Frame(_)) {
                                    break;
                                }
                            }
                        })
                        .await;
                        reclaim_process(
                            process,
                            ReclaimReason::Shutdown,
                            AbortObservation::NotRequested,
                        )
                        .await
                    }
                    None => missing_proof(ReclaimReason::Shutdown, AbortObservation::NotRequested),
                }
            });
        }
        drop(process_guard);
        let proof = self.close_shared.wait().await;
        self.validate_close_proof(proof)
    }
}

#[cfg(all(test, unix))]
fn assert_clean_proof(proof: &ReclaimProof) {
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_accepts_only_pi_rpc_catalog_source() {
        let driver = PiRpcDriver::new();
        assert!(driver.supports_catalog(CatalogSource::PiRpcAvailableModels));
        for source in [
            CatalogSource::CodexModelList,
            CatalogSource::OmpRpcAvailableModels,
            CatalogSource::KimiProviderList,
            CatalogSource::OpencodeModels,
            CatalogSource::DshDumpConfig,
            CatalogSource::CliRecipe,
        ] {
            assert!(!driver.supports_catalog(source), "{source:?}");
        }
    }

    #[tokio::test]
    async fn list_models_refuses_unregistered_runtime() {
        let error = PiRpcDriver::new()
            .list_models(&RuntimeHandle::mint(), &RuntimeRegistry::new())
            .await
            .expect_err("unregistered runtime");
        assert_eq!(error.code, Refusal::UnknownRuntime);
    }

    #[test]
    fn default_destination_marks_matching_provider_and_model_only() {
        let providers = vec![
            ProviderInfo::new(
                "alpha".to_owned(),
                vec![
                    crate::ModelInfo::new("a1".to_owned(), None, None),
                    crate::ModelInfo::new("a2".to_owned(), None, None),
                ],
            ),
            ProviderInfo::new(
                "beta".to_owned(),
                vec![crate::ModelInfo::new("b1".to_owned(), None, None)],
            ),
        ];
        let catalog = ModelCatalog::customizable(CatalogSource::PiRpcAvailableModels, providers);
        let applied =
            apply_default_destination(catalog.clone(), Some(("alpha".to_owned(), "a2".to_owned())));
        assert_eq!(applied.default_provider.as_deref(), Some("alpha"));
        assert_eq!(applied.default_model.as_deref(), Some("a2"));
        assert!(applied.providers[0].is_default);
        assert!(!applied.providers[1].is_default);
        assert!(!applied.providers[0].models[0].is_default);
        assert!(applied.providers[0].models[1].is_default);

        let unmatched = apply_default_destination(
            catalog.clone(),
            Some(("alpha".to_owned(), "missing".to_owned())),
        );
        assert_eq!(unmatched.default_provider, None);
        assert_eq!(unmatched.default_model, None);
        assert!(
            unmatched
                .providers
                .iter()
                .all(|provider| !provider.is_default)
        );
        assert!(
            unmatched
                .providers
                .iter()
                .flat_map(|provider| provider.models.iter())
                .all(|model| !model.is_default)
        );
        assert_eq!(
            apply_default_destination(catalog, None).default_provider,
            None
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn advertised_and_current_models_preserve_provider_and_set_model_round_trip() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("pi fixture dir");
        let program = dir.path().join("pi");
        let script = r#"#!/bin/sh
provider=alpha
model=a1
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"isStreaming":false,"model":{"provider":"%s","id":"%s"}}}\n' "$id" "$provider" "$model"
      ;;
    *'"type":"get_available_models"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"get_available_models","success":true,"data":{"models":[{"provider":"alpha","id":"a1"},{"provider":"alpha","id":"a2"},{"provider":"beta","id":"b1"}]}}\n' "$id"
      ;;
    *'"type":"set_model"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      provider=$(printf '%s' "$line" | sed -E 's/.*"provider":"([^"]+)".*/\1/')
      model=$(printf '%s' "$line" | sed -E 's/.*"modelId":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"set_model","success":true,"data":{}}\n' "$id"
      ;;
  esac
done
"#;
        std::fs::write(&program, script).expect("write pi fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("pi fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify pi fixture");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = PiRpcDriver::with_timeouts(PiRpcTimeouts {
            handshake: Duration::from_secs(5),
            command: Duration::from_secs(5),
        });
        let session = driver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.path()).with_profile(SessionProfile::Agentic),
            )
            .await
            .expect("open pi fixture");
        let advertised = session
            .advertised_models()
            .await
            .expect("advertised models");
        let providers: Vec<(&str, Option<&str>)> = advertised
            .iter()
            .map(|model| (model.model_id.as_str(), model.provider.as_deref()))
            .collect();
        assert_eq!(
            providers,
            [
                ("a1", Some("alpha")),
                ("a2", Some("alpha")),
                ("b1", Some("beta")),
            ]
        );
        let current = session
            .current_model()
            .await
            .expect("current model")
            .expect("initial model");
        assert_eq!(current.model_id, "a1");
        assert_eq!(current.provider.as_deref(), Some("alpha"));
        session
            .set_model(ModelSelection::new("a2").with_provider(Some("alpha".to_owned())))
            .await
            .expect("set_model round-trip");
        let current = session
            .current_model()
            .await
            .expect("current model")
            .expect("switched model");
        assert_eq!(current.model_id, "a2");
        assert_eq!(current.provider.as_deref(), Some("alpha"));
        assert_clean_proof(&session.close().await.expect("close session"));
    }

    #[test]
    fn error_frames_classify_auth_without_copying_host_detail() {
        let auth = serde_json::json!({
            "type": "error",
            "message": "No API key found for the selected model; run /login"
        });
        let error = pi_error(
            auth.as_object().expect("object"),
            "pi RPC returned an error",
        );
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert!(!error.message.contains("No API key"));
        assert!(!error.message.contains("selected model"));

        let generic = serde_json::json!({
            "type": "error",
            "message": "sentinel-host-detail"
        });
        let error = pi_error(
            generic.as_object().expect("object"),
            "pi RPC returned an error",
        );
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.message, "pi RPC returned an error");
    }

    #[test]
    fn stderr_auth_markers_ignore_benign_login_urls() {
        let mut benign = StderrTail::new(4096);
        benign.push(b"GET https://api.example.invalid/login returned 500\n");
        assert!(!stderr_is_auth_failure(&benign));

        for marker in [
            "please login to continue",
            "Please log in with pi",
            "login required",
            "Unauthorized: API_KEY=sentinel-pi-key",
            "invalid api key",
            "no api key",
            "not logged in",
            "authentication required",
            "authentication failed",
        ] {
            let mut tail = StderrTail::new(4096);
            tail.push(marker.as_bytes());
            assert!(stderr_is_auth_failure(&tail), "marker must match: {marker}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn auth_refusal_is_sanitized_and_stderr_does_not_stall() {
        use std::os::unix::fs::PermissionsExt;

        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("pi fixture dir");
        let program = dir.path().join("pi");
        std::fs::write(
            &program,
            r#"#!/bin/sh
i=0; while [ $i -lt 8192 ]; do printf 'stderr-canary..............................' >&2; i=$((i+1)); done
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"isStreaming":false}}\n' "$id"
      ;;
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"prompt","success":false,"error":"No API key found for the selected model; run /login"}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
        )
        .expect("write pi fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("pi fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify pi fixture");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = PiRpcDriver::with_timeouts(PiRpcTimeouts {
            handshake: Duration::from_secs(5),
            command: Duration::from_secs(5),
        });
        let probe = driver
            .probe(&runtime, &registry, SessionProfile::Agentic)
            .await
            .expect("probe must drain stderr and handshake");
        assert_eq!(probe.host_auth, HostAuthStatus::Unobserved);
        let session = driver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.path()).with_profile(SessionProfile::Agentic),
            )
            .await
            .expect("open pi fixture");
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut NullSink,
            )
            .await
            .expect_err("missing Pi auth must refuse");
        assert_eq!(error.code, Refusal::HostAuthUnavailable, "{error:?}");
        assert_eq!(
            error.message,
            "Pi host authentication is unavailable; run pi /login or configure credentials in Pi's own host configuration or the caller environment"
        );
        assert!(!error.message.contains("stderr-canary"));
        assert!(!error.message.contains("No API key"));
        assert_clean_proof(&session.close().await.expect("close refused session"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stderr_auth_markers_do_not_reclassify_live_process_protocol_errors() {
        use std::os::unix::fs::PermissionsExt;

        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("pi fixture dir");
        let program = dir.path().join("pi");
        std::fs::write(
            &program,
            r#"#!/bin/sh
printf 'debug log: login required for optional telemetry plugin\n' >&2
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"isStreaming":false}}\n' "$id"
      ;;
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"prompt","success":false,"error":"sentinel-generic-failure"}\n' "$id"
      sleep 30
      ;;
  esac
done
"#,
        )
        .expect("write pi fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("pi fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify pi fixture");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let driver = PiRpcDriver::with_timeouts(PiRpcTimeouts {
            handshake: Duration::from_secs(5),
            command: Duration::from_secs(5),
        });
        let session = driver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.path()).with_profile(SessionProfile::Agentic),
            )
            .await
            .expect("open pi fixture");
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut NullSink,
            )
            .await
            .expect_err("generic prompt rejection must refuse");
        assert_eq!(error.code, Refusal::ProtocolError, "{error:?}");
        assert_eq!(error.message, "pi RPC prompt was rejected");
        assert_clean_proof(&session.close().await.expect("close refused session"));
    }

    fn test_session() -> PiRpcSession {
        PiRpcSession {
            handle: SessionHandle::mint(),
            capabilities: declared_capabilities(),
            persistent: false,
            session_id: StdMutex::new(None),
            timeouts: Timeouts::default(),
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            accepting_steer: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            pending_abort: AsyncMutex::new(Vec::new()),
            retired: AsyncMutex::new(HashSet::new()),
            turning: AsyncMutex::new(()),
            close_notify: Notify::new(),
            cancel_done: Notify::new(),
            next_id: AtomicU64::new(0),
            stdin: AsyncMutex::new(None),
            process: AsyncMutex::new(None),
            pending_steer: AsyncMutex::new(HashMap::new()),
            close_shared: ReclaimCoordinator::new(),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_timeout_and_stored_outcome_report_dispatched_prompt() {
        let spawn_stub = || {
            let mut child = tokio::process::Command::new("/bin/sh")
                .args(["-c", "sleep 10"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn fixture");
            let stdin = child.stdin.take().expect("fixture stdin");
            (child, stdin)
        };

        let (mut child, stdin) = spawn_stub();
        let session = test_session();
        *session.stdin.lock().await = Some(stdin);
        session.active.store(true, Ordering::Release);
        session.prompt_dispatched.store(true, Ordering::Release);
        let error = session
            .cancel()
            .await
            .expect_err("unsettled abort must time out");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(
            error.prompt_dispatched,
            "cancel timeout lost the dispatched prompt flag"
        );
        let _ = child.kill().await;

        let (mut child, stdin) = spawn_stub();
        let session = test_session();
        *session.stdin.lock().await = Some(stdin);
        session.active.store(true, Ordering::Release);
        session.prompt_dispatched.store(true, Ordering::Release);
        *session.cancel_complete.lock().await = Some(Err(
            Refused::from(Refusal::ProtocolError).with_prompt_dispatched(true)
        ));
        let error = session
            .cancel()
            .await
            .expect_err("stored cancel failure must surface");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(
            error.prompt_dispatched,
            "stored cancel outcome lost the dispatched prompt flag"
        );
        let _ = child.kill().await;
    }

    #[tokio::test]
    async fn close_returns_cached_proof_completed_before_wait() {
        let session = test_session();
        let expected = ReclaimProof::new(
            Some(5150),
            ReclaimReason::Shutdown,
            LeaderExit::Exited,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::Done {
                escalated_to_kill: false,
            },
        );
        let expected_for_reclaim = expected.clone();
        assert!(
            session
                .close_shared
                .claim(async move { expected_for_reclaim })
        );
        while session.close_shared.proof().is_none() {
            tokio::task::yield_now().await;
        }
        let proof = tokio::time::timeout(Duration::from_secs(1), session.close())
            .await
            .expect("cached close must not hang")
            .expect("cached close proof");
        assert_eq!(proof, expected);

        let session = test_session();
        let error = tokio::time::timeout(Duration::from_secs(1), session.close())
            .await
            .expect("fast-completion close must not hang")
            .expect_err("missing process proof is not reclaimable");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        assert!(session.reclaim_proof().await.is_some());
        let retry = session
            .close()
            .await
            .expect_err("cached failed proof stays failed");
        assert_eq!(retry.code, Refusal::ReclaimUnverified);
    }

    #[tokio::test]
    async fn cancel_write_failure_resets_cancel_flag() {
        let session = test_session();
        session.active.store(true, Ordering::Release);
        let first = session.cancel().await.expect_err("closed stdin must fail");
        assert_eq!(first.code, Refusal::ProtocolError);
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        assert!(session.pending_abort.lock().await.is_empty());
        let second = session
            .cancel()
            .await
            .expect_err("retry after write failure must attempt the write again");
        assert_eq!(second.code, Refusal::ProtocolError);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_reclaims_process_after_turning_lock_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("fixture dir");
        let program = dir.path().join("pi");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify fixture");
        let args = vec![
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--no-session".to_owned(),
        ];
        let (stdin, process) = spawn_process(&verified, &args, dir.path(), &[])
            .await
            .expect("spawn fixture");
        let session = test_session();
        *session.stdin.lock().await = Some(stdin);
        *session.process.lock().await = Some(process);
        let _held = session.turning.lock().await;
        let proof = tokio::time::timeout(Duration::from_secs(10), session.close())
            .await
            .expect("close must settle after turning timeout")
            .expect("close must reclaim after turning timeout");
        assert_clean_proof(&proof);
        assert!(proof.pgid.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_reclaims_non_responding_turn_within_budget() {
        use std::os::unix::fs::PermissionsExt;

        struct NullSink;

        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("fixture dir");
        let marker = dir.path().join("prompt-received");
        let program = dir.path().join("pi");
        let script = format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{{"type":"response","id":"%s","command":"prompt","success":true,"data":{{"disposition":"started"}}}}\n' "$id"
      : > '{}'
      exec sleep 30
      ;;
  esac
done
"#,
            marker.display()
        );
        std::fs::write(&program, script).expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify fixture");
        let args = vec![
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--no-session".to_owned(),
        ];
        let (stdin, process) = spawn_process(&verified, &args, dir.path(), &[])
            .await
            .expect("spawn fixture");
        let session = test_session();
        *session.stdin.lock().await = Some(stdin);
        *session.process.lock().await = Some(process);
        let session = Arc::new(session);
        let turn_session = Arc::clone(&session);
        let turn = tokio::spawn(async move {
            let mut sink = NullSink;
            turn_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hello".to_owned(),
                    },
                    &mut sink,
                )
                .await
        });
        for _ in 0..1000 {
            if marker.exists() && session.active.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(marker.exists(), "fixture did not receive the prompt");

        let started = Instant::now();
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("close must settle within the budget")
            .expect("close must reclaim the non-responding turn");
        assert!(
            started.elapsed() < CLOSE_LOCK_BUDGET,
            "close took {:?}",
            started.elapsed()
        );
        assert_clean_proof(&proof);
        let error = tokio::time::timeout(Duration::from_secs(2), turn)
            .await
            .expect("turn join")
            .expect("turn task")
            .expect_err("closed turn must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
    }

    #[test]
    fn actionable_error_frames_classify_and_redact_detail() {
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
            let frame = serde_json::json!({"type": "error", "message": message});
            let error = pi_error(
                frame.as_object().expect("frame object"),
                "pi RPC returned an error",
            );
            assert_eq!(error.code, expected, "{message}");
            assert!(!error.prompt_dispatched);
            assert!(error.source.is_none() || error.diagnostic().is_some());
            for forbidden in [
                "sk-live-secret",
                "/Users/private",
                "API_KEY",
                concat!("alice", "@", "example.invalid"),
            ] {
                assert!(
                    !error.message.contains(forbidden),
                    "leaked {forbidden}: {}",
                    error.message
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_turn_future_closes_session_and_reclaims() {
        use std::os::unix::fs::PermissionsExt;

        struct NullSink;

        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("fixture dir");
        let program = dir.path().join("pi");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify fixture");
        let args = vec![
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--no-session".to_owned(),
        ];
        let (stdin, process) = spawn_process(&verified, &args, dir.path(), &[])
            .await
            .expect("spawn fixture");
        let session = test_session();
        *session.stdin.lock().await = Some(stdin);
        *session.process.lock().await = Some(process);
        let mut sink = NullSink;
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
        assert!(!session.active.load(Ordering::Acquire));
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        let error = session
            .cancel()
            .await
            .expect_err("dropped turn must close the handle");
        assert_eq!(error.code, Refusal::HandleClosed);
        let mut next = NullSink;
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
        let proof = session.close().await.expect("close");
        assert_clean_proof(&proof);
    }
    #[cfg(unix)]
    async fn scripted_process(
        frames: Vec<serde_json::Value>,
    ) -> (
        tokio::process::Child,
        AsyncMutex<Option<ChildStdin>>,
        Process,
    ) {
        use std::process::Stdio;

        let mut child = tokio::process::Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("cat fixture");
        let stdin = AsyncMutex::new(Some(child.stdin.take().expect("cat stdin")));
        let (sender, receiver) = mpsc::channel(8);
        for frame in frames {
            sender
                .send(FrameEvent::Frame(
                    frame.as_object().expect("frame object").clone(),
                ))
                .await
                .expect("preload frame");
        }
        let process = Process {
            tree: None,
            frames: receiver,
            reader: AbortOnDrop::new(tokio::spawn(async {})),
            stderr: Arc::new(StdMutex::new(StderrTail::default())),
            stderr_task: None,
            stdout_eof: Arc::new(AtomicBool::new(true)),
        };
        (child, stdin, process)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn available_models_and_switch_session_failures_carry_real_stages() {
        let (child, stdin, process) = scripted_process(vec![serde_json::json!({
            "type": "error",
            "code": -32077,
            "message": "models failed"
        })])
        .await;
        let session = test_session();
        *session.stdin.lock().await = stdin.lock().await.take();
        *session.process.lock().await = Some(process);
        let error = session
            .available_models()
            .await
            .expect_err("models error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        assert_eq!(error.protocol_code(), Some(-32077));
        drop(child);

        let (child, stdin, process) = scripted_process(vec![serde_json::json!({
            "type": "error",
            "code": -32078,
            "message": "switch failed"
        })])
        .await;
        let session = test_session();
        *session.stdin.lock().await = stdin.lock().await.take();
        *session.process.lock().await = Some(process);
        let error = session
            .switch_session("session-1")
            .await
            .expect_err("switch_session error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));
        assert_eq!(error.protocol_code(), Some(-32078));
        drop(child);

        let session = test_session();
        let error = session
            .available_models()
            .await
            .expect_err("missing process must refuse models");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        let error = session
            .switch_session("session-1")
            .await
            .expect_err("missing process must refuse switch");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));

        let session = test_session();
        session.closed.store(true, Ordering::Release);
        let error = session
            .available_models()
            .await
            .expect_err("closed session must refuse models");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        assert_eq!(error.exit_code(), None);
        assert_eq!(error.protocol_code(), None);

        let session = test_session();
        let error = session
            .switch_session("")
            .await
            .expect_err("empty resume token must refuse switch");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));
        assert_eq!(error.exit_code(), None);
        assert_eq!(error.protocol_code(), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn auth_reclassification_preserves_protocol_code() {
        let frame = serde_json::json!({
            "type": "error",
            "code": -32021,
            "message": "No API key found for the selected model; run /login"
        });
        let auth = pi_error(
            frame.as_object().expect("object"),
            "pi RPC returned an error",
        );
        assert_eq!(auth.code, Refusal::HostAuthUnavailable);
        assert_eq!(auth.protocol_code(), Some(-32021));

        let (_child, _stdin, mut process) = scripted_process(Vec::new()).await;
        process
            .stderr
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(b"401 Unauthorized: API_KEY=sentinel-pi-key\n");
        let classified = process
            .classify(protocol_error("peer failed").with_protocol_code(-32022))
            .await;
        assert_eq!(classified.code, Refusal::HostAuthUnavailable);
        assert_eq!(classified.protocol_code(), Some(-32022));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn send_prompt_and_steer_errors_carry_dispatch_or_stream_stage() {
        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let (_child, stdin, mut process) = scripted_process(vec![serde_json::json!({
            "type": "error",
            "code": -32077,
            "message": "peer text"
        })])
        .await;
        let pending_abort = AsyncMutex::new(Vec::new());
        let pending_steer = AsyncMutex::new(HashMap::new());
        let retired = AsyncMutex::new(HashSet::new());
        let dispatched = AtomicBool::new(false);
        let error = send_prompt(
            &stdin,
            &mut process,
            &pending_abort,
            &pending_steer,
            &retired,
            "prompt-1",
            "hello",
            &mut NullSink,
            Timeouts::default(),
            &dispatched,
        )
        .await
        .expect_err("prompt error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        assert_eq!(error.protocol_code(), Some(-32077));
        assert!(error.prompt_dispatched);

        let (_child, stdin, mut process) = scripted_process(vec![
            serde_json::json!({
                "type": "response",
                "id": "prompt-1",
                "command": "prompt",
                "success": true,
                "data": {"disposition": "started"}
            }),
            serde_json::json!({
                "type": "error",
                "code": -32079,
                "message": "stream failed"
            }),
        ])
        .await;
        let pending_abort = AsyncMutex::new(Vec::new());
        let pending_steer = AsyncMutex::new(HashMap::new());
        let retired = AsyncMutex::new(HashSet::new());
        let dispatched = AtomicBool::new(false);
        let error = send_prompt(
            &stdin,
            &mut process,
            &pending_abort,
            &pending_steer,
            &retired,
            "prompt-1",
            "hello",
            &mut NullSink,
            Timeouts::default(),
            &dispatched,
        )
        .await
        .expect_err("post-accept stream error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::Stream));
        assert_eq!(error.protocol_code(), Some(-32079));
        assert!(error.prompt_dispatched);

        let (_child, stdin, mut process) = scripted_process(vec![
            serde_json::json!({
                "type": "response",
                "id": "prompt-1",
                "command": "prompt",
                "success": true,
                "data": {"disposition": "started"}
            }),
            serde_json::json!({
                "type": "response",
                "id": "steer-1",
                "command": "steer",
                "success": false,
                "code": -32088,
                "error": "rejected"
            }),
            serde_json::json!({"type": "agent_settled", "aborted": false}),
        ])
        .await;
        let (sender, receiver) = oneshot::channel();
        let pending_steer = AsyncMutex::new(HashMap::from([("steer-1".to_owned(), sender)]));
        let pending_abort = AsyncMutex::new(Vec::new());
        let dispatched = AtomicBool::new(false);
        let retired = AsyncMutex::new(HashSet::new());
        send_prompt(
            &stdin,
            &mut process,
            &pending_abort,
            &pending_steer,
            &retired,
            "prompt-1",
            "hello",
            &mut NullSink,
            Timeouts::default(),
            &dispatched,
        )
        .await
        .expect("prompt with rejected steer settles");
        let error = receiver
            .await
            .expect("steer reply")
            .expect_err("steer error must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        assert_eq!(error.protocol_code(), Some(-32088));
        assert!(
            retired.lock().await.is_empty(),
            "delivered steer responses must not retire their ids"
        );
    }

    #[tokio::test]
    async fn public_preconditions_carry_prelude_and_model_stages() {
        let session = test_session();
        let error = session.attest().await.expect_err("attest unsupported");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::PreludeSeal));

        let error = session
            .set_model(&ModelSelection::new("missing-provider"))
            .await
            .expect_err("missing provider must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));

        session.closed.store(true, Ordering::Release);
        let error = session
            .set_model(&ModelSelection::new("model").with_provider(Some("provider".to_owned())))
            .await
            .expect_err("closed set_model must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        let error = session
            .set_thinking_level("low")
            .await
            .expect_err("closed thinking must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
        let error = session
            .current_model()
            .await
            .expect_err("closed current_model must refuse");
        assert_eq!(error.stage(), Some(FailureStage::Catalog));
    }

    #[tokio::test]
    async fn steer_early_errors_carry_prompt_dispatch_stage() {
        let session = test_session();
        let error = session
            .steer("hello".to_owned())
            .await
            .expect_err("inactive turn must refuse steer");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));

        session.closed.store(true, Ordering::Release);
        let error = session
            .steer("hello".to_owned())
            .await
            .expect_err("closed session must refuse steer");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
    }

    #[test]
    fn diagnostic_pi_rpc_wiring_carries_stage_and_protocol_code() {
        let frame = serde_json::json!({"type": "error", "code": -32077, "message": "peer text"});
        let refusal = super::pi_error(frame.as_object().expect("frame object"), "pi failed");
        assert_eq!(refusal.protocol_code(), Some(-32077));
        let process = super::refused(Refusal::ProtocolError, "fixture");
        assert_eq!(process.stage(), None);
        let cancel = super::cancel_protocol_error("cancelled");
        assert_eq!(cancel.stage(), Some(crate::FailureStage::Cancel));
    }

    #[cfg(unix)]
    async fn spawn_script_process(script: &str) -> (tempfile::TempDir, ChildStdin, Process) {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("fixture dir");
        let program = dir.path().join("pi");
        std::fs::write(&program, script).expect("write fixture");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("fixture mode");
        let verified = VerifiedRuntime::verify(
            "pi".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: PiRpcDriver::new().transport(),
            }],
            None,
            &program,
        )
        .expect("verify fixture");
        let args = vec![
            "--mode".to_owned(),
            "rpc".to_owned(),
            "--no-session".to_owned(),
        ];
        let (stdin, process) = spawn_process(&verified, &args, dir.path(), &[])
            .await
            .expect("spawn fixture");
        (dir, stdin, process)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_preempts_blocked_non_turn_rpc_and_reclaims() {
        let (_dir, stdin, process) = spawn_script_process(
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"isStreaming":false}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      exec sleep 30
      ;;
  esac
done
"#,
        )
        .await;
        let session = Arc::new(new_session(
            stdin,
            process,
            Timeouts {
                handshake: Duration::from_secs(5),
                command: Duration::from_secs(10),
            },
            false,
        ));
        let rpc_session = Arc::clone(&session);
        let rpc = tokio::spawn(async move { rpc_session.available_models().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        let proof = tokio::time::timeout(Duration::from_secs(5), session.close())
            .await
            .expect("close must preempt blocked non-turn RPC")
            .expect("close must reclaim cleanly");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "close stalled behind non-turn RPC: {:?}",
            started.elapsed()
        );
        assert_clean_proof(&proof);
        let error = tokio::time::timeout(Duration::from_secs(2), rpc)
            .await
            .expect("rpc join")
            .expect("rpc task")
            .expect_err("closed RPC must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retired_abort_reply_is_ignored_in_send_prompt() {
        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let (_dir, stdin, mut process) = spawn_script_process(
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{"disposition":"started"}}\n' "$id"
      printf '{"type":"response","id":"abort-timed-out","command":"abort","success":true}\n'
      printf '{"type":"agent_settled","aborted":false}\n'
      ;;
  esac
done
"#,
        )
        .await;
        let stdin = AsyncMutex::new(Some(stdin));
        let pending_abort = AsyncMutex::new(Vec::new());
        let pending_steer = AsyncMutex::new(HashMap::new());
        let retired = AsyncMutex::new(HashSet::from(["abort-timed-out".to_owned()]));
        let dispatched = AtomicBool::new(false);
        let outcome = send_prompt(
            &stdin,
            &mut process,
            &pending_abort,
            &pending_steer,
            &retired,
            "prompt-1",
            "hello",
            &mut NullSink,
            Timeouts::default(),
            &dispatched,
        )
        .await
        .expect("late retired abort reply must not fail the turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert!(retired.lock().await.is_empty());
        assert_clean_proof(
            &reclaim_process(
                process,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            )
            .await,
        );
    }

    #[tokio::test]
    async fn cancel_racing_close_returns_handle_closed_and_steer_honors_gate() {
        let session = Arc::new(test_session());
        session.active.store(true, Ordering::Release);
        session.accepting_steer.store(false, Ordering::Release);
        let steer_err = session
            .steer("late".to_owned())
            .await
            .expect_err("steer must refuse after accepting_steer closes");
        assert_eq!(steer_err.code, Refusal::InvalidInput);
        assert!(session.pending_steer.lock().await.is_empty());

        // Hold stdin lock so cancel() passes its initial `closed` check and
        // blocks inside write_command, then simulate close() taking stdin and
        // setting `closed` before releasing the lock.
        let mut stdin_guard = session.stdin.lock().await;
        let cancel_session = Arc::clone(&session);
        let cancel_task = tokio::spawn(async move { cancel_session.cancel().await });
        for _ in 0..200 {
            if session.cancel_requested.load(Ordering::Acquire) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(session.cancel_requested.load(Ordering::Acquire));
        session.closed.store(true, Ordering::Release);
        let _ = stdin_guard.take();
        drop(stdin_guard);
        let err = tokio::time::timeout(Duration::from_secs(2), cancel_task)
            .await
            .expect("cancel join")
            .expect("cancel task")
            .expect_err("cancel racing close must refuse");
        assert_eq!(err.code, Refusal::HandleClosed);
        assert_eq!(err.stage(), Some(FailureStage::Cancel));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prompt_dispatched_stays_false_when_stdin_is_closed() {
        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let (_dir, _stdin, mut process) = spawn_script_process("#!/bin/sh\nexec sleep 10\n").await;
        let stdin = AsyncMutex::new(None);
        let pending_abort = AsyncMutex::new(Vec::new());
        let pending_steer = AsyncMutex::new(HashMap::new());
        let retired = AsyncMutex::new(HashSet::new());
        let dispatched = AtomicBool::new(false);
        let error = send_prompt(
            &stdin,
            &mut process,
            &pending_abort,
            &pending_steer,
            &retired,
            "prompt-1",
            "hello",
            &mut NullSink,
            Timeouts::default(),
            &dispatched,
        )
        .await
        .expect_err("closed stdin must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(!error.prompt_dispatched);
        assert!(!dispatched.load(Ordering::Acquire));
        assert_clean_proof(
            &reclaim_process(
                process,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            )
            .await,
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prompt_dispatched_stays_false_on_broken_pipe_write() {
        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let (_dir, stdin, mut process) = spawn_script_process("#!/bin/sh\nexit 0\n").await;
        // Wait until the child exits so the read end of stdin is closed (EPIPE).
        for _ in 0..1000 {
            if process.terminal_state() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(process.terminal_state());
        let stdin = AsyncMutex::new(Some(stdin));
        let pending_abort = AsyncMutex::new(Vec::new());
        let pending_steer = AsyncMutex::new(HashMap::new());
        let retired = AsyncMutex::new(HashSet::new());
        let dispatched = AtomicBool::new(false);
        let error = send_prompt(
            &stdin,
            &mut process,
            &pending_abort,
            &pending_steer,
            &retired,
            "prompt-1",
            "hello",
            &mut NullSink,
            Timeouts::default(),
            &dispatched,
        )
        .await
        .expect_err("broken pipe write must refuse");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(!error.prompt_dispatched);
        assert!(!dispatched.load(Ordering::Acquire));
        assert_clean_proof(
            &reclaim_process(
                process,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            )
            .await,
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn classify_returns_immediately_for_live_protocol_error() {
        let (_dir, _stdin, mut process) = spawn_script_process("#!/bin/sh\nexec sleep 10\n").await;
        let started = Instant::now();
        let error = process.classify(protocol_error("boom")).await;
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "classify stalled on live process: {:?}",
            started.elapsed()
        );
        assert_clean_proof(
            &reclaim_process(
                process,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            )
            .await,
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn classify_transport_closed_drains_stderr_before_terminal_state() {
        let (_dir, _stdin, mut process) = spawn_script_process(
            "#!/bin/sh\nprintf 'run pi /login to authenticate\\n' >&2\nexec sleep 10\n",
        )
        .await;
        let has_stderr = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let empty = process
                    .stderr
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .snapshot()
                    .is_empty();
                if !empty {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(has_stderr.is_ok(), "stderr auth marker was not captured");
        assert!(
            !process.terminal_state(),
            "child must still be non-terminal to exercise transport-closed path"
        );
        let live = process.classify(protocol_error("peer frame error")).await;
        assert_eq!(live.code, Refusal::ProtocolError);
        let closed = process
            .classify_with(
                protocol_error("pi RPC write failed"),
                ClassifyMode::TransportClosed,
            )
            .await;
        assert_eq!(closed.code, Refusal::HostAuthUnavailable);
        assert_clean_proof(
            &reclaim_process(
                process,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            )
            .await,
        );
    }
}
