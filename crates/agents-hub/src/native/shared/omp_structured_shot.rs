//! Isolated `omp` headless StructuredShot driver.
//!
//! Each turn owns a private schema/HOME guard and one supervised NDJSON process.
//! Raw host records never become turn frames; only the final valid `yield`
//! payload is emitted after a successful exit.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::supervise::env::non_secret_env;
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, LeaderState, ProcessTree, ReclaimBudget, ReclaimProof,
    ReclaimReason, ReclaimRequest, SpawnSpec, SpawnedTree, StdioMode, Supervisor, TreeExit,
    TreeStdio,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, Driver, DriverId,
    FrameSink, ProbeReport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session,
    SessionHandle, SessionOptions, SessionProfile, StopReason, StructuredShotSupport, Transport,
    TurnFrame, TurnOutcome, TurnRequest,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{Mutex as AsyncMutex, Notify};

const PROTOCOL: &str = "omp-headless";
const HEADLESS_ARGS: &[&str] = &[
    "-p",
    "--mode",
    "json",
    "--output-schema-mode",
    "strict",
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-skills",
    "--no-rules",
    "--no-context-files",
    "--no-lsp",
    "--no-title",
];
const WRITE_BUDGET: Duration = Duration::from_secs(10);
const RESULT_BUDGET: Duration = Duration::from_secs(60);
const PROBE_BUDGET: Duration = Duration::from_secs(10);
const CANCEL_JOIN_BUDGET: Duration = Duration::from_secs(5);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};
const MAX_LINE_BYTES: usize = 1024 * 1024;
const MAX_TRANSCRIPT_BYTES: usize = 64 * 1024 * 1024;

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
        permission_policy: CapabilitySupport::ProtocolUnsupported,
        mcp_injection: CapabilitySupport::ProtocolUnsupported,
        resume: CapabilitySupport::ProtocolUnsupported,
    }
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(transport, Transport::Headless { protocol, .. } if protocol == PROTOCOL) {
        Ok(())
    } else {
        Err(refused(
            Refusal::Unsupported,
            "runtime transport is not omp-headless",
        ))
    }
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

struct TurnGuard {
    path: PathBuf,
}

impl TurnGuard {
    fn new(schema: Option<&Value>) -> Result<Self, Refused> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut guard = None;
        for _ in 0..100 {
            let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "omp-structured-shot-{}-{nonce}",
                std::process::id()
            ));
            match create_private_dir(&path) {
                Ok(()) => {
                    guard = Some(Self { path });
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        let guard = guard.ok_or_else(|| {
            refused(
                Refusal::SpawnFailed,
                "omp headless private guard cannot be created",
            )
        })?;
        create_private_dir(&guard.home()).map_err(|_| {
            refused(
                Refusal::SpawnFailed,
                "omp headless private HOME cannot be created",
            )
        })?;
        if let Some(schema) = schema {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(guard.schema_path()).map_err(|_| {
                refused(
                    Refusal::SpawnFailed,
                    "omp headless private schema cannot be created",
                )
            })?;
            let bytes = serde_json::to_vec(schema).map_err(|_| {
                refused(
                    Refusal::SpawnFailed,
                    "omp headless output schema cannot be encoded",
                )
            })?;
            file.write_all(&bytes).map_err(|_| {
                refused(
                    Refusal::SpawnFailed,
                    "omp headless private schema cannot be written",
                )
            })?;
        }
        Ok(guard)
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn schema_path(&self) -> PathBuf {
        self.path.join("schema.json")
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn isolated_environment(home: &Path) -> Vec<(String, OsString)> {
    let mut env = non_secret_env();
    env.retain(|(key, _)| {
        !matches!(
            key.as_str(),
            "HOME"
                | "XDG_CONFIG_HOME"
                | "XDG_CACHE_HOME"
                | "XDG_DATA_HOME"
                | "XDG_STATE_HOME"
                | "XDG_RUNTIME_DIR"
                | "OMP_AGENT_DIR"
        )
    });
    env.push(("HOME".to_owned(), home.as_os_str().to_owned()));
    env
}

async fn spawn_process(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &[(String, OsString)],
) -> Result<SpawnedTree, Refused> {
    Supervisor::new()
        .spawn(SpawnSpec {
            program,
            args,
            cwd,
            env,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        })
        .await
        .map_err(|_| refused(Refusal::SpawnFailed, "omp headless process failed to start"))
}

async fn write_prompt(
    stdin: &mut ChildStdin,
    prompt: &str,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
) -> Result<(), Refused> {
    let write = tokio::time::timeout(WRITE_BUDGET, stdin.write_all(prompt.as_bytes()));
    tokio::pin!(write);
    tokio::select! {
        biased;
        _ = cancel_notify.notified() => {
            if cancel_requested.load(Ordering::Acquire) {
                return Err(Refusal::Cancelled.into());
            }
            write.await
        }
        result = &mut write => result,
    }
    .map_err(|_| Refused::from(Refusal::Timeout))?
    .map_err(|_| protocol_error("omp headless prompt write failed"))
}

async fn read_line_limited(reader: &mut BufReader<ChildStdout>) -> Result<Option<Vec<u8>>, ()> {
    let mut line = Vec::new();
    loop {
        let buffer = reader.fill_buf().await.map_err(|_| ())?;
        if buffer.is_empty() {
            return if line.is_empty() { Ok(None) } else { Err(()) };
        }
        if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&buffer[..position]);
            reader.consume(position + 1);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return if line.len() > MAX_LINE_BYTES {
                Err(())
            } else {
                Ok(Some(line))
            };
        }
        let available = buffer.len();
        if line.len() + available > MAX_LINE_BYTES {
            return Err(());
        }
        line.extend_from_slice(buffer);
        reader.consume(available);
    }
}

async fn next_line(
    reader: &mut BufReader<ChildStdout>,
    deadline: Instant,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
) -> Result<Option<Vec<u8>>, Refused> {
    loop {
        if cancel_requested.load(Ordering::Acquire) {
            return Err(Refusal::Cancelled.into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Refusal::Timeout.into());
        }
        let read = read_line_limited(reader);
        let delay = tokio::time::sleep(remaining);
        tokio::pin!(read);
        tokio::pin!(delay);
        tokio::select! {
            biased;
            _ = cancel_notify.notified() => {
                if cancel_requested.load(Ordering::Acquire) {
                    return Err(Refusal::Cancelled.into());
                }
            }
            _ = &mut delay => return Err(Refusal::Timeout.into()),
            result = &mut read => return result.map_err(|_| protocol_error("omp headless NDJSON is invalid or too large")),
        }
    }
}

async fn read_transcript(
    stdout: ChildStdout,
    deadline: Instant,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
) -> Result<(Option<Value>, bool), Refused> {
    let mut reader = BufReader::new(stdout);
    let mut total_bytes = 0_usize;
    let mut yielded = None;
    let mut agent_end = false;
    while let Some(line) = next_line(&mut reader, deadline, cancel_requested, cancel_notify).await?
    {
        total_bytes = total_bytes.saturating_add(line.len().saturating_add(1));
        if total_bytes > MAX_TRANSCRIPT_BYTES {
            return Err(protocol_error("omp headless NDJSON exceeds the byte bound"));
        }
        if line.is_empty() {
            continue;
        }
        let text = std::str::from_utf8(&line)
            .map_err(|_| protocol_error("omp headless NDJSON is not UTF-8"))?;
        let value: Value = serde_json::from_str(text)
            .map_err(|_| protocol_error("omp headless NDJSON is malformed"))?;
        let frame = value
            .as_object()
            .ok_or_else(|| protocol_error("omp headless NDJSON record is not an object"))?;
        if agent_end {
            continue;
        }
        match frame.get("type").and_then(Value::as_str) {
            Some("tool_execution_end")
                if frame.get("toolName").and_then(Value::as_str) == Some("yield")
                    && frame.get("isError").and_then(Value::as_bool) == Some(false) =>
            {
                if let Some(details) = frame.get("result").and_then(|result| result.get("details"))
                {
                    yielded = Some(details.clone());
                }
            }
            Some("agent_end") => agent_end = true,
            _ => {}
        }
    }
    Ok((yielded, agent_end))
}

fn ensure_reclaimed(proof: &ReclaimProof) -> Result<(), Refused> {
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Alive { .. }, _) => Err(Refusal::DescendantsAlive.into()),
        _ => Err(Refusal::ReclaimUnverified.into()),
    }
}

fn validate_close_proof(proof: &ReclaimProof) -> Result<ReclaimProof, Refused> {
    if proof.pgid.is_none() && matches!(proof.cleanup, Cleanup::Skipped) {
        return Ok(proof.clone());
    }
    ensure_reclaimed(proof)?;
    Ok(proof.clone())
}

fn reclaim_reason_for(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Cancelled => ReclaimReason::Cancelled,
        Refusal::Timeout => ReclaimReason::Timeout,
        _ => ReclaimReason::Shutdown,
    }
}

fn with_reclaim_verdict(
    result: Result<TurnOutcome, Refused>,
    proof: &ReclaimProof,
) -> Result<TurnOutcome, Refused> {
    match ensure_reclaimed(proof) {
        Ok(()) => result,
        Err(reclaim) => Err(Refused {
            code: reclaim.code,
            message: reclaim.message,
            source: result
                .err()
                .map(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>),
        }),
    }
}

fn outcome_for_exit(
    code: Option<i32>,
    yielded: Option<Value>,
    agent_end: bool,
    sink: &dyn FrameSink,
) -> Result<TurnOutcome, Refused> {
    match (code, yielded, agent_end) {
        (Some(0), Some(yielded), true) => {
            let delta = serde_json::to_string(&yielded)
                .map_err(|_| protocol_error("omp headless yield cannot be encoded"))?;
            sink.push(TurnFrame::Text { delta })?;
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }
        (Some(0) | Some(4), _, _) => Err(protocol_error(
            "omp headless exited without a structured yield",
        )),
        (Some(2), _, _) => Err(refused(
            Refusal::InvalidInput,
            "omp headless rejected the schema or input",
        )),
        (Some(1), _, _) => Err(protocol_error("omp headless request failed")),
        (Some(3), _, _) => Err(protocol_error("omp headless cost cap refused the request")),
        _ => Err(protocol_error("omp headless exited unexpectedly")),
    }
}

#[derive(Default)]
struct ReclaimState {
    proof: Option<ReclaimProof>,
    inflight: bool,
}

struct ReclaimShared {
    state: Mutex<ReclaimState>,
    notify: Notify,
}

impl ReclaimShared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ReclaimState::default()),
            notify: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, ReclaimState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn proof(&self) -> Option<ReclaimProof> {
        self.lock().proof.clone()
    }

    fn reset(&self) {
        self.lock().proof = None;
    }

    fn claim(&self) -> bool {
        let mut state = self.lock();
        if state.proof.is_some() || state.inflight {
            return false;
        }
        state.inflight = true;
        true
    }

    fn complete(&self, proof: ReclaimProof) {
        let mut state = self.lock();
        state.proof = Some(proof);
        state.inflight = false;
        drop(state);
        self.notify.notify_one();
    }

    async fn wait(&self) -> ReclaimProof {
        loop {
            let notified = self.notify.notified();
            if let Some(proof) = self.proof() {
                return proof;
            }
            notified.await;
        }
    }
}

/// Driver for the isolated `omp --mode json` StructuredShot binding.
#[derive(Debug, Clone, Copy, Default)]
pub struct OmpStructuredShotDriver;

impl OmpStructuredShotDriver {
    /// Creates the isolated headless driver.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Driver for OmpStructuredShotDriver {
    fn id(&self) -> DriverId {
        DriverId::OmpStructuredShot
    }

    fn transport(&self) -> Transport {
        Transport::Headless {
            protocol: PROTOCOL.to_owned(),
            args: HEADLESS_ARGS.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    fn declared(&self) -> Capabilities {
        declared_capabilities()
    }

    fn support(&self) -> CapabilitySupportSet {
        support_levels()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::StructuredShot]
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(CapabilitySupport::Supported)
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        if profile != SessionProfile::StructuredShot {
            return Err(Refusal::Unsupported.into());
        }
        let started = Instant::now();
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_for_profile(profile)
            .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
        validate_transport(&binding.transport)?;
        let guard = TurnGuard::new(None)?;
        let mut args: Vec<OsString> = binding
            .transport
            .args()
            .iter()
            .map(OsString::from)
            .collect();
        args.push(OsString::from("--version"));
        let env = isolated_environment(&guard.home());
        let spawned = spawn_process(&verified.canonical, &args, &guard.path, &env).await?;
        let (mut tree, stdio) = spawned.into_parts();
        drop(stdio);
        let result = wait_for_exit(&mut tree, Instant::now() + PROBE_BUDGET)
            .await
            .and_then(|code| {
                if code == Some(0) {
                    Ok(())
                } else {
                    Err(refused(Refusal::ProbeFailed, "omp headless probe failed"))
                }
            });
        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: RECLAIM_BUDGET,
            })
            .await;
        ensure_reclaimed(&proof)?;
        result?;
        let support = support_levels().narrowed(&declared_capabilities());
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: DriverId::OmpStructuredShot,
            profile,
            negotiated: support.to_capabilities(),
            support,
            supported_profiles: self.supported_profiles(),
            pure_reasoning_support: self.pure_reasoning_support(),
            structured_shot_support: self.structured_shot_support(),
            handshake: started.elapsed(),
        })
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        if options.profile != SessionProfile::StructuredShot {
            return Err(Refusal::Unsupported.into());
        }
        crate::contracts::validate_session_options(self, &options)?;
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_for_profile(options.profile)
            .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
        validate_transport(&binding.transport)?;
        let cwd = fs::canonicalize(&options.cwd).map_err(|_| {
            refused(
                Refusal::InvalidInput,
                "omp headless working directory is missing",
            )
        })?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "omp headless working directory is not a directory",
            ));
        }
        Ok(Box::new(OmpStructuredShotSession {
            handle: SessionHandle::mint(),
            capabilities: declared_capabilities(),
            program: verified.canonical.clone(),
            args: binding.transport.args().to_vec(),
            cwd,
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            cancel_notify: Notify::new(),
            turning: AsyncMutex::new(()),
            process: AsyncMutex::new(None),
            reclaim: ReclaimShared::new(),
        }))
    }
}

async fn wait_for_exit(tree: &mut ProcessTree, deadline: Instant) -> Result<Option<i32>, Refused> {
    loop {
        match tree.leader() {
            LeaderState::Exited(status) => return Ok(status.code()),
            LeaderState::AlreadyReaped => return Ok(None),
            LeaderState::ObservationFailed => {
                return Err(protocol_error(
                    "omp headless process exit cannot be observed",
                ));
            }
            LeaderState::Alive => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Refusal::Timeout.into());
        }
        tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
    }
}

/// A live session that spawns one isolated process per StructuredShot turn.
pub struct OmpStructuredShotSession {
    handle: SessionHandle,
    capabilities: Capabilities,
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    closed: AtomicBool,
    active: AtomicBool,
    cancel_requested: AtomicBool,
    cancel_notify: Notify,
    turning: AsyncMutex<()>,
    process: AsyncMutex<Option<ProcessTree>>,
    reclaim: Arc<ReclaimShared>,
}

impl OmpStructuredShotSession {
    async fn wait_for_exit(&self, deadline: Instant) -> Result<Option<i32>, Refused> {
        loop {
            let state = {
                let mut process = self.process.lock().await;
                process.as_mut().map(ProcessTree::leader)
            };
            match state {
                Some(LeaderState::Exited(status)) => return Ok(status.code()),
                Some(LeaderState::AlreadyReaped) | None => return Ok(None),
                Some(LeaderState::ObservationFailed) => {
                    return Err(protocol_error(
                        "omp headless process exit cannot be observed",
                    ));
                }
                Some(LeaderState::Alive) => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Refusal::Timeout.into());
            }
            tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
        }
    }

    async fn reclaim(&self, reason: ReclaimReason, abort: AbortObservation) -> ReclaimProof {
        if let Some(proof) = self.reclaim.proof() {
            return proof;
        }
        if !self.reclaim.claim() {
            return self.reclaim.wait().await;
        }
        let tree = self.process.lock().await.take();
        let proof = match tree {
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
                tree_exit: TreeExit::Gone,
                abort,
                cleanup: Cleanup::Skipped,
            },
        };
        self.reclaim.complete(proof.clone());
        proof
    }

    async fn execute(
        &self,
        stdio: TreeStdio,
        prompt: &str,
        deadline: Instant,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let TreeStdio { mut stdin, stdout } = stdio;
        write_prompt(
            &mut stdin,
            prompt,
            &self.cancel_requested,
            &self.cancel_notify,
        )
        .await?;
        drop(stdin);
        let (yielded, agent_end) = read_transcript(
            stdout,
            deadline,
            &self.cancel_requested,
            &self.cancel_notify,
        )
        .await?;
        let code = self.wait_for_exit(deadline).await?;
        outcome_for_exit(code, yielded, agent_end, sink)
    }

    async fn run_turn(
        &self,
        task: crate::StructuredShotTask,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let guard = TurnGuard::new(Some(&task.output_schema))?;
        let env = isolated_environment(&guard.home());
        let mut args: Vec<OsString> = self.args.iter().map(OsString::from).collect();
        args.push(OsString::from("--output-schema"));
        args.push(OsString::from(guard.schema_path()));
        let deadline = Instant::now() + RESULT_BUDGET;
        let spawned = {
            let _process = self.process.lock().await;
            if self.closed.load(Ordering::Acquire) {
                return Err(Refusal::HandleClosed.into());
            }
            if self.cancel_requested.load(Ordering::Acquire) {
                return Err(Refusal::Cancelled.into());
            }
            self.reclaim.reset();
            spawn_process(&self.program, &args, &self.cwd, &env).await?
        };
        let (tree, stdio) = spawned.into_parts();
        *self.process.lock().await = Some(tree);
        let result = self.execute(stdio, &task.prompt, deadline, sink).await;
        let result = if self.cancel_requested.load(Ordering::Acquire) {
            Err(Refusal::Cancelled.into())
        } else {
            result
        };
        let reason = match &result {
            Err(error) => reclaim_reason_for(error),
            Ok(_) => ReclaimReason::Shutdown,
        };
        let abort = if self.cancel_requested.load(Ordering::Acquire) {
            AbortObservation::Requested
        } else {
            AbortObservation::NotRequested
        };
        let proof = self.reclaim(reason, abort).await;
        with_reclaim_verdict(result, &proof)
    }
}

#[async_trait]
impl Session for OmpStructuredShotSession {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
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
        let TurnRequest::StructuredShot(task) = request else {
            return Err(Refusal::Unsupported.into());
        };
        self.cancel_requested.store(false, Ordering::Release);
        self.active.store(true, Ordering::Release);
        let result = self.run_turn(task, sink).await;
        self.active.store(false, Ordering::Release);
        if self.cancel_requested.load(Ordering::Acquire) {
            match result {
                Err(error) if error.code == Refusal::Cancelled => Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                }),
                other => other,
            }
        } else {
            result
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refusal::HandleClosed.into());
        }
        if !self.active.load(Ordering::Acquire) {
            return Err(Refusal::InvalidInput.into());
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refusal::InvalidInput.into());
        }
        self.cancel_notify.notify_one();
        let proof = self
            .reclaim(ReclaimReason::Cancelled, AbortObservation::Requested)
            .await;
        if !matches!(proof.cleanup, Cleanup::Skipped) {
            ensure_reclaimed(&proof)?;
        }
        let _turning = tokio::time::timeout(CANCEL_JOIN_BUDGET, self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?;
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        {
            let _process = self.process.lock().await;
            self.closed.store(true, Ordering::Release);
        }
        self.cancel_notify.notify_one();
        let abort = if self.cancel_requested.load(Ordering::Acquire) {
            AbortObservation::Requested
        } else {
            AbortObservation::NotRequested
        };
        let proof = self.reclaim(ReclaimReason::Shutdown, abort).await;
        let _turning = tokio::time::timeout(CANCEL_JOIN_BUDGET, self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?;
        validate_close_proof(&proof)
    }
}
