//! Supervised `omp --mode rpc` PureReasoning driver.
//!
//! The process is owned by the kernel supervisor: pinned argv/environment, a
//! bounded JSON-lines transport, finite deadlines, zero prompt writes before a
//! complete prelude, and a process-tree reclaim ladder on cancellation/close.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::catalog::{
    CatalogCwd, DEFAULT_CATALOG_BUDGET, safe_catalog_base_url, safe_catalog_model_id,
    safe_catalog_name,
};
use crate::supervise::env::non_secret_env;
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, ProcessTree, ReclaimBudget, ReclaimProof, ReclaimReason,
    ReclaimRequest, SpawnSpec, StdioMode, Supervisor, TreeExit,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, Destination,
    Driver, DriverId, FrameSink, ModelCatalog, ModelInfo, ProbeReport, ProviderInfo, PureReasoning,
    PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionHandle,
    SessionOptions, SessionProfile, StopReason, StructuredShotSupport, Transport, TurnFrame,
    TurnOutcome, TurnRequest, VerifiedRuntime,
};
use async_trait::async_trait;
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::native::pure::omp_rpc as pure_omp;
use crate::refusal::host_auth_unavailable;

const COMMAND_BUDGET: Duration = Duration::from_secs(10);
const READY_BUDGET: Duration = Duration::from_secs(60);
const RESULT_BUDGET: Duration = Duration::from_secs(60);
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
const OFFLINE_OVERLAY: &str = r#"{"models": {"offline": true, "noJudge": true, "noSpotlight": true}, "update": {"auto": false}, "telemetry": {"otlpExportEnabled": false}}"#;

/// Counts completed RPC writes and the prompt subset at the transport boundary.
#[derive(Debug, Default)]
pub struct RpcWriteObservation {
    writes: AtomicU64,
    prompts: AtomicU64,
}

impl RpcWriteObservation {
    fn record(&self, prompt: bool) {
        self.writes.fetch_add(1, Ordering::SeqCst);
        if prompt {
            self.prompts.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Returns the number of flushed RPC lines written to the child.
    #[must_use]
    pub fn writes(&self) -> u64 {
        self.writes.load(Ordering::SeqCst)
    }

    /// Returns the number of prompt lines among the flushed RPC writes.
    #[must_use]
    pub fn prompts(&self) -> u64 {
        self.prompts.load(Ordering::SeqCst)
    }
}

fn is_loopback_base_url(url: &str) -> bool {
    if url.is_empty()
        || url.trim() != url
        || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let valid_port = |port: &str| {
        !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|port| port > 0)
    };
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        if !suffix.is_empty() && !suffix.strip_prefix(':').is_some_and(valid_port) {
            return false;
        }
        return host.parse::<std::net::Ipv6Addr>().is_ok_and(|addr| {
            addr.is_loopback()
                || addr.is_unspecified()
                || addr
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        });
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty() || host.contains(':') || host.contains('[') || host.contains(']') {
        return false;
    }
    if let Some(port) = port
        && !valid_port(port)
    {
        return false;
    }
    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() {
        return v4.is_loopback() || v4.is_unspecified();
    }
    host.strip_suffix('.')
        .unwrap_or(host)
        .eq_ignore_ascii_case("localhost")
}

fn strip_isolated_home_env(env: &mut Vec<(String, OsString)>) {
    env.retain(|(name, _)| {
        !matches!(
            name.as_str(),
            "HOME"
                | "OMP_AGENT_DIR"
                | "OMP_PROFILE"
                | "PI_CONFIG_DIR"
                | "PI_CODING_AGENT_DIR"
                | "XDG_CONFIG_HOME"
                | "XDG_CACHE_HOME"
                | "XDG_DATA_HOME"
                | "XDG_STATE_HOME"
                | "XDG_RUNTIME_DIR"
        )
    });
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

fn optional_catalog_field(
    object: &Map<String, Value>,
    key: &str,
    safe: fn(&str) -> bool,
) -> Result<Option<String>, ()> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) if safe(value) => Ok(Some(value.clone())),
        _ => Err(()),
    }
}

fn parse_available_models(data: &Value) -> Result<Vec<ProviderInfo>, Refused> {
    let entries = data
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| protocol_error("omp RPC get_available_models response is missing models"))?;
    let mut providers: Vec<ProviderInfo> = Vec::new();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let provider = object
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let model_id = object.get("id").and_then(Value::as_str).unwrap_or_default();
        if !safe_catalog_name(provider) || !safe_catalog_model_id(model_id) {
            continue;
        }
        let Ok(api) = optional_catalog_field(object, "api", safe_catalog_name) else {
            continue;
        };
        let Ok(base_url) = optional_catalog_field(object, "baseUrl", safe_catalog_base_url) else {
            continue;
        };
        let model = ModelInfo {
            model_id: model_id.to_owned(),
            api,
            base_url,
        };
        if let Some(existing) = providers
            .iter_mut()
            .find(|existing| existing.id == provider)
        {
            existing.models.push(model);
        } else {
            providers.push(ProviderInfo {
                id: provider.to_owned(),
                models: vec![model],
            });
        }
    }
    Ok(providers)
}

#[derive(Debug, Clone, Copy)]
struct Timeouts {
    command: Duration,
    ready: Duration,
    result: Duration,
    catalog: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            command: COMMAND_BUDGET,
            ready: READY_BUDGET,
            result: RESULT_BUDGET,
            catalog: DEFAULT_CATALOG_BUDGET,
        }
    }
}

/// Explicit deadline budgets for deterministic timeout tests.
#[derive(Debug, Clone, Copy)]
pub struct OmpRpcTimeouts {
    /// Bound for one command response.
    pub command: Duration,
    /// Bound from spawn to the unsolicited ready frame.
    pub ready: Duration,
    /// Bound for the final prompt result.
    pub result: Duration,
}

impl From<OmpRpcTimeouts> for Timeouts {
    fn from(timeouts: OmpRpcTimeouts) -> Self {
        Self {
            command: timeouts.command,
            ready: timeouts.ready,
            result: timeouts.result,
            catalog: DEFAULT_CATALOG_BUDGET,
        }
    }
}

/// Driver for the supervised `omp --mode rpc` PureReasoning adapter.
#[derive(Debug, Clone, Copy)]
pub struct OmpRpcDriver {
    timeouts: Timeouts,
}

/// Test-only driver wrapper whose catalog read uses a private HOME.
#[derive(Debug, Clone)]
pub struct OmpRpcCatalogDriver {
    timeouts: Timeouts,
    catalog_home: PathBuf,
}

impl Default for OmpRpcDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl OmpRpcDriver {
    fn open_with_isolation(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
        isolate_home: bool,
    ) -> Result<Box<dyn Session>, Refused> {
        crate::contracts::validate_session_options(self, &options)?;
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        if options.profile != SessionProfile::PureReasoning {
            return Err(refused(
                Refusal::Unsupported,
                "omp RPC supports only PureReasoning sessions",
            ));
        }
        let binding = verified
            .binding_for_profile(options.profile)
            .ok_or_else(|| refused(Refusal::Unsupported, "runtime has no binding for profile"))?;
        if !matches!(&binding.transport, Transport::Rpc { protocol, .. } if protocol.as_str() == RPC_PROTOCOL)
        {
            return Err(refused(
                Refusal::Unsupported,
                "runtime transport is not omp RPC",
            ));
        }
        let cwd = fs::canonicalize(&options.cwd).map_err(|_| {
            refused(
                Refusal::InvalidInput,
                "omp RPC working directory is missing",
            )
        })?;
        if !cwd.is_dir() {
            return Err(refused(
                Refusal::InvalidInput,
                "omp RPC working directory is not a directory",
            ));
        }
        Ok(Box::new(OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: declared_capabilities(),
            timeouts: self.timeouts,
            writes: Arc::new(RpcWriteObservation::default()),
            runtime: runtime.clone(),
            registry: registry.clone(),
            isolate_home,
            closed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            cancel_requested: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: AsyncMutex::new(()),
            process: AsyncMutex::new(None),
            close_proof: AsyncMutex::new(None),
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

    /// Creates a test driver whose catalog read uses `home` instead of the ambient `HOME`.
    #[must_use]
    pub fn with_catalog_home(home: impl Into<PathBuf>) -> OmpRpcCatalogDriver {
        OmpRpcCatalogDriver {
            timeouts: Timeouts::default(),
            catalog_home: home.into(),
        }
    }
}

impl OmpRpcCatalogDriver {
    /// Overrides the catalog read budget without changing command/ready/result bounds.
    #[must_use]
    pub fn with_catalog_timeout(mut self, catalog: Duration) -> Self {
        self.timeouts.catalog = catalog;
        self
    }

    fn base(&self) -> OmpRpcDriver {
        OmpRpcDriver {
            timeouts: self.timeouts,
        }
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

const MISSING_DEFAULT_MODEL_MESSAGE: &str =
    "omp RPC exited before ready: no default model selected";

fn map_catalog_error(error: Refused, pre_ready: bool, stderr: &StderrTail) -> Refused {
    if error.code == Refusal::ProtocolError && stderr.is_auth_failure() {
        host_auth_unavailable(DriverId::OmpRpc)
    } else if pre_ready
        && error.code == Refusal::ProtocolError
        && stderr.contains_missing_default_model()
    {
        refused(Refusal::ProbeFailed, MISSING_DEFAULT_MODEL_MESSAGE)
    } else {
        error
    }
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

async fn read_catalog(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    timeouts: Timeouts,
    catalog_home: Option<&Path>,
) -> Result<ModelCatalog, Refused> {
    let verified = registry.resolve(runtime)?;
    registry.revalidate(runtime)?;
    let catalog = verified
        .catalog_binding()
        .ok_or_else(|| refused(Refusal::Unsupported, "runtime has no catalog binding"))?;
    if !matches!(&catalog.transport, Transport::Rpc { protocol, .. } if protocol.as_str() == RPC_PROTOCOL)
    {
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
    let raw_args = [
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
        "--config",
        overlay_arg.as_str(),
        "--offline",
    ];
    let args: Vec<OsString> = raw_args.iter().map(OsString::from).collect();
    let mut env = crate::supervise::env::non_secret_env();
    if let Some(home) = catalog_home {
        env.retain(|(key, _)| key != "HOME" && key != "OMP_AGENT_DIR");
        env.push(("HOME".to_owned(), home.as_os_str().to_owned()));
    }
    let (spawned, stderr) = Supervisor::new()
        .spawn_with_stderr(SpawnSpec {
            program: verified.canonical.as_path(),
            args: &args,
            cwd: cwd.path(),
            env: &env,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Piped,
        })
        .await
        .map_err(|error| Refused {
            code: Refusal::SpawnFailed,
            message: "omp RPC catalog process failed to start".to_owned(),
            source: Some(Box::new(error)),
        })?;
    let (tree, stdio) = spawned.into_parts();
    let stderr_state = Arc::new(Mutex::new(StderrTail::default()));
    let stderr_task = tokio::spawn(drain_stderr(stderr, Arc::clone(&stderr_state)));
    let (sender, frames) = mpsc::channel(64);
    let reader = tokio::spawn(read_frames(stdio.stdout, sender));
    /* Catalog read never sends an assistant message; identity observation is inert. */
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
        consent: consent.clone(),
    };
    let cancel_requested = AtomicBool::new(false);
    let cancel_notify = Notify::new();
    let observation = RpcWriteObservation::default();
    let pre_ready = AtomicBool::new(true);
    let result = tokio::time::timeout(timeouts.catalog, async {
        handshake(
            &mut process,
            timeouts,
            &cancel_requested,
            &cancel_notify,
            &consent,
            &observation,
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
            &observation,
        )
        .await?;
        parse_available_models(&data)
    })
    .await
    .unwrap_or_else(|_| Err(Refused::from(Refusal::Timeout)));
    match result {
        Ok(providers) => {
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
            Ok(ModelCatalog::customizable(
                CatalogSource::OmpRpcAvailableModels,
                providers,
            ))
        }
        Err(error) => {
            let proof = reclaim_process(
                process,
                reclaim_reason_for(&error),
                AbortObservation::NotRequested,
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

#[async_trait]
impl Driver for OmpRpcDriver {
    fn id(&self) -> DriverId {
        DriverId::OmpRpc
    }

    fn transport(&self) -> Transport {
        Transport::Rpc {
            protocol: RPC_PROTOCOL.to_owned(),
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
        vec![SessionProfile::PureReasoning]
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        pure_reasoning_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        matches!(source, CatalogSource::OmpRpcAvailableModels)
    }

    async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        // Launch argv pins a consented provider/model; probe carries no consent.
        Err(refused(
            Refusal::ConsentMissing,
            "omp RPC probe requires a consent destination before launch",
        ))
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        read_catalog(runtime, registry, self.timeouts, None).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.open_with_isolation(runtime, registry, options, false)
    }
}

#[async_trait]
impl Driver for OmpRpcCatalogDriver {
    fn id(&self) -> DriverId {
        self.base().id()
    }

    fn transport(&self) -> Transport {
        self.base().transport()
    }

    fn declared(&self) -> Capabilities {
        self.base().declared()
    }

    fn support(&self) -> CapabilitySupportSet {
        self.base().support()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        self.base().supported_profiles()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.base().pure_reasoning_support()
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        self.base().structured_shot_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        self.base().supports_catalog(source)
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.base().probe(runtime, registry, profile).await
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        read_catalog(
            runtime,
            registry,
            self.timeouts,
            Some(self.catalog_home.as_path()),
        )
        .await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.base()
            .open_with_isolation(runtime, registry, options, true)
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

async fn read_line_limited(reader: &mut BufReader<ChildStdout>) -> Result<Option<Vec<u8>>, ()> {
    let mut line = Vec::new();
    loop {
        let buffer = reader.fill_buf().await.map_err(|_| ())?;
        if buffer.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(());
        }
        if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            line.extend_from_slice(&buffer[..position]);
            reader.consume(position + 1);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > MAX_LINE_BYTES {
                return Err(());
            }
            return Ok(Some(line));
        }
        let available = buffer.len();
        if line.len() + available > MAX_LINE_BYTES {
            return Err(());
        }
        line.extend_from_slice(buffer);
        reader.consume(available);
    }
}

async fn read_frames(stdout: ChildStdout, sender: mpsc::Sender<FrameEvent>) {
    let mut reader = BufReader::new(stdout);
    let mut assembler = FrameAssembler::default();
    loop {
        match read_line_limited(&mut reader).await {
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
    ) -> Result<(), Refused> {
        match frame.get("type").and_then(Value::as_str) {
            Some("retry_fallback_applied") => {
                self.inbox_failure = Some(Refusal::ProtocolError);
                Err(protocol_error("omp RPC used a fallback"))
            }
            Some("message_end") => {
                let Some(message) = frame.get("message").and_then(Value::as_object) else {
                    return Ok(());
                };
                if message.get("role").and_then(Value::as_str) != Some("assistant") {
                    return Ok(());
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
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn next_frame(
        &mut self,
        deadline: Instant,
        cancel_requested: &AtomicBool,
        cancel_notify: &Notify,
        consent: &Destination,
    ) -> Result<Map<String, Value>, Refused> {
        loop {
            if let Some(code) = self.inbox_failure {
                return Err(Refused::from(code));
            }
            if cancel_requested.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::Cancelled));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let sleep = tokio::time::sleep(remaining);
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
            self.observe(&frame, consent)?;
            match frame.get("type").and_then(Value::as_str) {
                Some("response") | Some("prompt_result") | Some("ready") => return Ok(frame),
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
    observation: &RpcWriteObservation,
) -> Result<(), Refused> {
    let Some(stdin) = stdin.as_mut() else {
        return Err(protocol_error("omp RPC stdin is closed"));
    };
    let mut bytes = line.as_bytes();
    let sleep = tokio::time::sleep(deadline.saturating_duration_since(Instant::now()));
    tokio::pin!(sleep);
    while !bytes.is_empty() {
        tokio::select! {
            biased;
            _ = cancel_notify.notified() => {
                if cancel_requested.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::Cancelled));
                }
            }
            _ = &mut sleep => return Err(Refused::from(Refusal::Timeout)),
            result = stdin.write_all(bytes) => {
                result.map_err(|_| protocol_error("omp RPC write failed"))?;
                bytes = &[];
            }
        }
    }
    tokio::select! {
        biased;
        _ = cancel_notify.notified() => {
            if cancel_requested.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::Cancelled));
            }
        }
        _ = &mut sleep => return Err(Refused::from(Refusal::Timeout)),
        result = stdin.write_all(b"\n") => result.map_err(|_| protocol_error("omp RPC write failed"))?,
    }
    tokio::select! {
        biased;
        _ = cancel_notify.notified() => {
            if cancel_requested.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::Cancelled));
            }
        }
        _ = &mut sleep => return Err(Refused::from(Refusal::Timeout)),
        result = stdin.flush() => result.map_err(|_| protocol_error("omp RPC write failed"))?,
    }
    observation.record(line.contains("\"type\":\"prompt\""));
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
    observation: &RpcWriteObservation,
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
        observation,
    )
    .await?;
    let frame = process
        .next_frame(deadline, cancel_requested, cancel_notify, consent)
        .await?;
    if frame.get("type").and_then(Value::as_str) != Some("response") {
        return Err(protocol_error("omp RPC returned an unexpected reply"));
    }
    if frame.get("id").and_then(Value::as_str) != Some(id.as_str()) {
        return Err(protocol_error("omp RPC response id does not match"));
    }
    if frame.get("success").and_then(Value::as_bool) != Some(true) {
        let nested_message = frame
            .get("error")
            .and_then(Value::as_object)
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str);
        if ["error", "message"]
            .iter()
            .filter_map(|key| frame.get(*key).and_then(Value::as_str))
            .chain(nested_message)
            .any(is_auth_failure_text)
        {
            return Err(host_auth_unavailable(DriverId::OmpRpc));
        }
        return Err(protocol_error("omp RPC command was not successful"));
    }
    Ok(frame.get("data").cloned().unwrap_or(Value::Null))
}

async fn handshake(
    process: &mut Process,
    timeouts: Timeouts,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    consent: &Destination,
    observation: &RpcWriteObservation,
) -> Result<(), Refused> {
    let ready_deadline = Instant::now() + timeouts.ready;
    let frame = process
        .next_frame(ready_deadline, cancel_requested, cancel_notify, consent)
        .await?;
    if frame.get("type").and_then(Value::as_str) != Some("ready") {
        return Err(protocol_error("omp RPC did not start with a ready frame"));
    }
    if let Some(supported) = frame.get("supportedProtocolVersions") {
        let Some(versions) = supported.as_array() else {
            return Err(protocol_error(
                "omp RPC supportedProtocolVersions is invalid",
            ));
        };
        if !versions.iter().any(|version| version.as_u64() == Some(2)) {
            return Err(protocol_error("omp RPC does not support protocol 2"));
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
        observation,
    )
    .await?;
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
    observation: &RpcWriteObservation,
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
        observation,
    )
    .await?;
    reject_enabled(&response)?;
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
        observation,
    )
    .await?;
    reject_enabled(&response)?;
    request(
        process,
        "clear",
        "clear_context",
        Map::new(),
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
        observation,
    )
    .await?;
    let state = request(
        process,
        "state",
        "get_state",
        Map::new(),
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
        observation,
    )
    .await?;
    let models = request(
        process,
        "models",
        "get_available_models",
        Map::new(),
        timeouts.catalog,
        cancel_requested,
        cancel_notify,
        consent,
        observation,
    )
    .await?;
    pure_omp::check_prelude(&state, &models, consent)
}

#[allow(clippy::too_many_arguments)]
async fn send_prompt(
    process: &mut Process,
    message: String,
    timeouts: Timeouts,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    consent: &Destination,
    sink: &dyn FrameSink,
    observation: &RpcWriteObservation,
) -> Result<TurnOutcome, Refused> {
    process.matched_assistant = false;
    let wire_id = process.next_id("wire");
    let mut fields = Map::new();
    fields.insert("id".to_owned(), Value::String(wire_id.clone()));
    fields.insert("type".to_owned(), Value::String("prompt".to_owned()));
    fields.insert("message".to_owned(), Value::String(message));
    let line = serde_json::to_string(&Value::Object(fields))
        .map_err(|_| protocol_error("omp RPC prompt cannot be serialized"))?;
    if line.contains('@') {
        return Err(Refused::from(Refusal::InvalidInput));
    }
    let deadline = Instant::now() + timeouts.command;
    write_line(
        &mut process.stdin,
        &line,
        deadline,
        cancel_requested,
        cancel_notify,
        observation,
    )
    .await?;
    let response = process
        .next_frame(deadline, cancel_requested, cancel_notify, consent)
        .await?;
    if response.get("type").and_then(Value::as_str) != Some("response") {
        return Err(protocol_error(
            "omp RPC prompt returned an unexpected reply",
        ));
    }
    if response.get("id").and_then(Value::as_str) != Some(wire_id.as_str()) {
        return Err(protocol_error("omp RPC prompt response id does not match"));
    }
    if response.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(protocol_error("omp RPC prompt was not successful"));
    }
    if response
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("agentInvoked"))
        .and_then(Value::as_bool)
        == Some(false)
    {
        return Err(protocol_error("omp RPC prompt did not invoke the agent"));
    }
    let result = process
        .next_frame(
            Instant::now() + timeouts.result,
            cancel_requested,
            cancel_notify,
            consent,
        )
        .await?;
    if result.get("type").and_then(Value::as_str) != Some("prompt_result") {
        return Err(protocol_error("omp RPC prompt result is missing"));
    }
    if result.get("id").and_then(Value::as_str) != Some(wire_id.as_str()) {
        return Err(protocol_error("omp RPC prompt result id does not match"));
    }
    if result.get("status").and_then(Value::as_str) != Some("completed") {
        return Err(protocol_error("omp RPC prompt did not complete"));
    }
    if result.get("sessionSettled").and_then(Value::as_bool) != Some(true) {
        return Err(protocol_error("omp RPC session did not settle"));
    }
    if !process.matched_assistant {
        return Err(protocol_error("omp RPC assistant identity is missing"));
    }
    let text_data = request(
        process,
        "text",
        "get_last_assistant_text",
        Map::new(),
        timeouts.command,
        cancel_requested,
        cancel_notify,
        consent,
        observation,
    )
    .await?;
    let text = text_data
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| protocol_error("omp RPC assistant text is missing"))?;
    sink.push(TurnFrame::Text {
        delta: text.to_owned(),
    })?;
    Ok(TurnOutcome {
        stop: StopReason::EndTurn,
        usage: None,
    })
}

fn render_models(consent: &Destination) -> String {
    let quoted = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
    [
        "providers:".to_owned(),
        format!("  {}:", quoted(&consent.provider)),
        format!("    baseUrl: {}", quoted(&consent.base_url)),
        format!("    api: {}", quoted(&consent.api)),
        "    auth: none".to_owned(),
        "    serverSideFallback: false".to_owned(),
        "    models:".to_owned(),
        format!("      - id: {}", quoted(&consent.model_id)),
        format!("        name: {}", quoted(&consent.model_id)),
        format!("        api: {}", quoted(&consent.api)),
        "        reasoning: false".to_owned(),
        "        input: [text]".to_owned(),
        "        contextWindow: 8192".to_owned(),
        "        maxTokens: 256".to_owned(),
        "        cost:".to_owned(),
        "          input: 0".to_owned(),
        "          output: 0".to_owned(),
        "          cacheRead: 0".to_owned(),
        "          cacheWrite: 0".to_owned(),
        String::new(),
    ]
    .join("\n")
}

fn render_overlay(consent: &Destination, isolate_home: bool) -> String {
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
    if isolate_home {
        lines.push(format!("    api: {}", quoted(&consent.api)));
        lines.push(format!("    baseUrl: {}", quoted(&consent.base_url)));
        lines.push(format!("    model: {}", quoted(&consent.model_id)));
    }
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

fn ensure_reclaimed(proof: ReclaimProof) -> Result<(), Refused> {
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Alive { .. }, _) => Err(Refused::from(Refusal::DescendantsAlive)),
        _ => Err(Refused::from(Refusal::ReclaimUnverified)),
    }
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
        Err(reclaim) => Refused {
            code: reclaim.code,
            message: reclaim.message,
            source: Some(Box::new(error)),
        },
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

fn create_run_dir() -> Result<PathBuf, Refused> {
    use std::os::unix::fs::DirBuilderExt;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = std::env::temp_dir();
    for _ in 0..100 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let run_dir = base.join(format!("omp-run-{}-{nonce}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&run_dir) {
            Ok(()) => return Ok(run_dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    Err(refused(
        Refusal::SpawnFailed,
        "omp RPC private run directory cannot be created",
    ))
}

/// A live supervised `omp --mode rpc` session.
pub struct OmpRpcSession {
    handle: SessionHandle,
    capabilities: Capabilities,
    timeouts: Timeouts,
    writes: Arc<RpcWriteObservation>,
    runtime: RuntimeHandle,
    registry: RuntimeRegistry,
    isolate_home: bool,
    closed: AtomicBool,
    active: AtomicBool,
    cancel_complete: AsyncMutex<Option<std::result::Result<(), Refusal>>>,
    cancel_requested: AtomicBool,
    cancel_notify: Arc<Notify>,
    turning: AsyncMutex<()>,
    process: AsyncMutex<Option<Process>>,
    close_proof: AsyncMutex<Option<ReclaimProof>>,
}

impl OmpRpcSession {
    fn validate_close_proof(proof: ReclaimProof) -> Result<ReclaimProof, Refused> {
        if proof.cleanup == Cleanup::Skipped && proof.pgid.is_none() {
            return Ok(proof);
        }
        ensure_reclaimed(proof.clone()).map(|()| proof)
    }

    /// Returns the last reclaim proof once the process tree was reclaimed.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.close_proof.lock().await.clone()
    }

    /// Returns a read-only view of completed RPC writes for fixture observations.
    #[must_use]
    pub fn rpc_writes(&self) -> Arc<RpcWriteObservation> {
        self.writes.clone()
    }

    async fn create_process(&self, consent: &Destination) -> Result<Process, Refused> {
        self.registry.revalidate(&self.runtime)?;
        let verified = self.registry.resolve(&self.runtime)?;
        let run_dir = create_run_dir()?;
        let isolate_home = self.isolate_home
            || is_loopback_base_url(&consent.base_url)
            || !pure_omp::readable_base_url(&consent.base_url);
        let result = Self::create_process_in(&verified, &run_dir, consent, isolate_home).await;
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
        isolate_home: bool,
    ) -> Result<Process, Refused> {
        let env_file = cwd.join(".env");
        let overlay_file = cwd.join("overlay.yml");
        fs::write(&env_file, "NULL_PROMPT=true\n").map_err(|_| {
            refused(
                Refusal::SpawnFailed,
                "omp RPC run directory cannot be prepared",
            )
        })?;
        let overlay = render_overlay(consent, isolate_home);
        fs::write(&overlay_file, overlay)
            .map_err(|_| refused(Refusal::SpawnFailed, "omp RPC overlay cannot be written"))?;
        if isolate_home {
            let models_dir = cwd.join(".omp/agent");
            fs::create_dir_all(&models_dir).map_err(|_| {
                refused(
                    Refusal::SpawnFailed,
                    "omp RPC catalog directory cannot be written",
                )
            })?;
            fs::write(models_dir.join("models.yml"), render_models(consent))
                .map_err(|_| refused(Refusal::SpawnFailed, "omp RPC catalog cannot be written"))?;
        }
        let overlay_path = fs::canonicalize(&overlay_file).unwrap_or_else(|_| overlay_file.clone());
        let pinned_model = format!("{}/{}", consent.provider, consent.model_id);
        let overlay_arg = overlay_path.to_string_lossy().into_owned();
        let raw_args = [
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
        let args: Vec<OsString> = raw_args.iter().map(OsString::from).collect();

        let mut env = non_secret_env();
        if isolate_home {
            strip_isolated_home_env(&mut env);
            env.push(("HOME".to_owned(), cwd.as_os_str().to_owned()));
        }

        let (spawned, stderr) = Supervisor::new()
            .spawn_with_stderr(SpawnSpec {
                program: verified.canonical.as_path(),
                args: &args,
                cwd,
                env: &env,
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Piped,
            })
            .await
            .map_err(|error| Refused {
                code: Refusal::SpawnFailed,
                message: "omp RPC process failed to start".to_owned(),
                source: Some(Box::new(error)),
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
            consent: consent.clone(),
        })
    }

    async fn run_turn(
        &self,
        pure: PureReasoning,
        sink: &dyn FrameSink,
        observation: &RpcWriteObservation,
    ) -> Result<TurnOutcome, Refused> {
        let message = pure_omp::encode_prompt(&pure)?;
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
                observation,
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
            &self.writes,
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
            &self.writes,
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

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed));
        }
        let _turning = self.turning.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed));
        }
        let mut guard = self.process.lock().await;
        let Some(process) = guard.as_mut() else {
            return Err(refused(
                Refusal::ConsentMissing,
                "omp RPC attestation requires a consent-bound process",
            ));
        };
        let consent = process.consent.clone();
        let result = run_prelude(
            process,
            self.timeouts,
            &self.cancel_requested,
            &self.cancel_notify,
            &consent,
            &self.writes,
        )
        .await;
        drop(guard);
        match result {
            Ok(attestation) => Ok(attestation),
            Err(error) => {
                if let Some(process) = self.process.lock().await.take() {
                    let proof = reclaim_process(
                        process,
                        reclaim_reason_for(&error),
                        AbortObservation::NotRequested,
                    )
                    .await;
                    self.closed.store(true, Ordering::Release);
                    let retained = proof.clone();
                    *self.close_proof.lock().await = Some(retained);
                    return Err(attestation_failure(error, proof));
                }
                Err(error)
            }
        }
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed));
        }
        let _turning = self.turning.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed));
        }
        let TurnRequest::PureReasoning(pure) = request else {
            return Err(Refused::from(Refusal::Unsupported));
        };
        if pure.destination.has_blank_field() {
            return Err(Refused::from(Refusal::ConsentMissing));
        }
        self.cancel_requested.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active.store(true, Ordering::Release);
        let result = self.run_turn(pure, sink, &self.writes).await;
        let error = match result {
            Ok(outcome) => {
                *self.cancel_complete.lock().await = Some(Ok(()));
                self.active.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                return Ok(outcome);
            }
            Err(error) => error,
        };
        let process = self.process.lock().await.take();
        let Some(process) = process else {
            *self.cancel_complete.lock().await = Some(Err(error.code));
            self.active.store(false, Ordering::Release);
            self.cancel_requested.store(false, Ordering::Release);
            return Err(error);
        };
        let closed = self.closed.load(Ordering::Acquire);
        let reason = if closed {
            ReclaimReason::Shutdown
        } else {
            reclaim_reason_for(&error)
        };
        let abort = if error.code == Refusal::Cancelled || closed {
            AbortObservation::Requested
        } else {
            AbortObservation::NotRequested
        };
        let proof = reclaim_process(process, reason, abort).await;
        *self.close_proof.lock().await = Some(proof.clone());
        self.closed.store(true, Ordering::Release);
        let cancelled = error.code == Refusal::Cancelled;
        let reclaim = ensure_reclaimed(proof);
        let cancel_result = match &reclaim {
            Err(reclaim) => Err(reclaim.code),
            Ok(()) if cancelled => Ok(()),
            Ok(()) => Err(error.code),
        };
        *self.cancel_complete.lock().await = Some(cancel_result);
        self.active.store(false, Ordering::Release);
        self.cancel_requested.store(false, Ordering::Release);
        Err(with_reclaim_verdict(error, reclaim))
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed));
        }
        if !self.active.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::InvalidInput));
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refused::from(Refusal::InvalidInput));
        }
        self.cancel_notify.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = *self.cancel_complete.lock().await {
                return result.map_err(Refused::from);
            }
            if !self.active.load(Ordering::Acquire) {
                return if self.closed.load(Ordering::Acquire) {
                    Err(Refused::from(Refusal::HandleClosed))
                } else {
                    Err(Refused::from(Refusal::Timeout))
                };
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refused::from(Refusal::Timeout));
            }
            tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Self::validate_close_proof(proof);
        }
        self.closed.store(true, Ordering::Release);
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_one();
        let _turning = tokio::time::timeout(Duration::from_secs(5), self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?;
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Self::validate_close_proof(proof);
        }
        let process = self.process.lock().await.take();
        let (proof, had_process) = match process {
            Some(process) => (
                reclaim_process(
                    process,
                    ReclaimReason::Shutdown,
                    AbortObservation::NotRequested,
                )
                .await,
                true,
            ),
            None => (
                ReclaimProof {
                    pgid: None,
                    reason: ReclaimReason::Shutdown,
                    leader_exit: LeaderExit::NotObserved,
                    tree_exit: TreeExit::Gone,
                    abort: AbortObservation::NotRequested,
                    cleanup: Cleanup::Skipped,
                },
                false,
            ),
        };
        *self.close_proof.lock().await = Some(proof.clone());
        if had_process {
            ensure_reclaimed(proof.clone())?;
        }
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AbortObservation, Cleanup, FrameAssembler, LeaderExit, MAX_PENDING_CHUNKS,
        MAX_REASSEMBLED_BYTES, OmpRpcSession, ReclaimProof, ReclaimReason, TreeExit, decode_base64,
        ensure_reclaimed, with_reclaim_verdict,
    };
    use crate::{Refusal, RuntimeRegistry, Session, SessionHandle};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::{Mutex, Notify};

    fn session_with_proof(proof: ReclaimProof) -> OmpRpcSession {
        OmpRpcSession {
            handle: SessionHandle::mint(),
            capabilities: super::declared_capabilities(),
            timeouts: super::Timeouts::default(),
            writes: Arc::new(super::RpcWriteObservation::default()),
            runtime: crate::RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            isolate_home: false,
            closed: AtomicBool::new(true),
            active: AtomicBool::new(false),
            cancel_complete: Mutex::new(None),
            cancel_requested: AtomicBool::new(false),
            cancel_notify: Arc::new(Notify::new()),
            turning: Mutex::new(()),
            process: Mutex::new(None),
            close_proof: Mutex::new(Some(proof)),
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
            cleanup: Cleanup::Skipped,
        };
        let session = session_with_proof(proof.clone());
        *session.close_proof.lock().await = None;
        session.closed.store(false, super::Ordering::Release);
        assert_eq!(session.close().await.expect("first no-spawn close"), proof);
        assert_eq!(session.close().await.expect("second no-spawn close"), proof);
        assert_eq!(session.reclaim_proof().await, Some(proof));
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
        let source = retained
            .source
            .as_ref()
            .and_then(|source| source.downcast_ref::<super::Refused>())
            .expect("original launch refusal");
        assert_eq!(source.code, Refusal::ProtocolError);
    }

    #[test]
    fn reclaim_refusal_preserves_attestation_error_as_source() {
        let proof = failed_proof();
        let attestation_error =
            super::refused(Refusal::PreludeStateMissing, "fixture attestation failed");
        let retained = super::attestation_failure(attestation_error, proof);
        assert_eq!(retained.code, Refusal::ReclaimUnverified);
        let source = retained
            .source
            .as_ref()
            .and_then(|source| source.downcast_ref::<super::Refused>())
            .expect("original attestation error");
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
        let process = super::OmpRpcSession::create_process_in(&verified, &run_dir, &consent, true)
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
            super::refused(Refusal::ProtocolError, "omp RPC process closed its stdout"),
            true,
            &auth,
        );
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(
            error.message,
            "omp RPC host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration"
        );
        let error = super::append_catalog_stderr(error, &auth);
        assert!(!error.message.contains("stderr:"));
        for forbidden in ["secret", "/private/path", "API_KEY", "Unauthorized"] {
            assert!(!error.message.contains(forbidden));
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
    fn catalog_binds_the_consented_provider_and_model() {
        let consent = crate::Destination {
            provider: "loopback".to_owned(),
            model_id: "synthetic-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "http://127.0.0.1:43117/v1".to_owned(),
        };
        let catalog = super::render_models(&consent);
        assert!(catalog.contains("\"loopback\":"));
        assert!(catalog.contains("baseUrl: \"http://127.0.0.1:43117/v1\""));
        assert!(catalog.contains("api: \"openai-completions\""));
        assert!(catalog.contains("auth: none"));
        assert!(catalog.contains("- id: \"synthetic-model\""));
        assert!(!catalog.contains("apiKey"));
        assert!(!catalog.contains("https://"));
    }

    #[test]
    fn strip_isolated_home_env_removes_all_host_config_and_profile_vars() {
        use std::ffi::OsString;
        let mut env = vec![
            ("PATH".to_owned(), OsString::from("/usr/bin")),
            ("HOME".to_owned(), OsString::from("/host/home")),
            ("OMP_AGENT_DIR".to_owned(), OsString::from("/host/omp")),
            ("OMP_PROFILE".to_owned(), OsString::from("work")),
            ("PI_CONFIG_DIR".to_owned(), OsString::from("/host/pi")),
            (
                "PI_CODING_AGENT_DIR".to_owned(),
                OsString::from("/host/pi-coding"),
            ),
            (
                "XDG_CONFIG_HOME".to_owned(),
                OsString::from("/host/xdg/config"),
            ),
            (
                "XDG_CACHE_HOME".to_owned(),
                OsString::from("/host/xdg/cache"),
            ),
            ("XDG_DATA_HOME".to_owned(), OsString::from("/host/xdg/data")),
            (
                "XDG_STATE_HOME".to_owned(),
                OsString::from("/host/xdg/state"),
            ),
            (
                "XDG_RUNTIME_DIR".to_owned(),
                OsString::from("/host/xdg/run"),
            ),
            (
                "HTTPS_PROXY".to_owned(),
                OsString::from("http://127.0.0.1:9"),
            ),
        ];
        super::strip_isolated_home_env(&mut env);
        assert_eq!(
            env,
            vec![
                ("PATH".to_owned(), OsString::from("/usr/bin")),
                (
                    "HTTPS_PROXY".to_owned(),
                    OsString::from("http://127.0.0.1:9")
                ),
            ]
        );
    }

    #[test]
    fn is_loopback_base_url_checks_strict_host_and_port() {
        for url in [
            "http://127.0.0.1/v1",
            "http://127.0.0.1:43117/v1",
            "http://127.0.0.2/v1",
            "http://0.0.0.0/v1",
            "https://127.0.0.1:8443/v1?x=1",
            "http://localhost/v1",
            "http://localhost./v1",
            "http://localhost:8080/v1",
            "HTTPS://LOCALHOST:443/v1",
            "http://LocalHost/v1",
            "http://[::1]/v1",
            "http://[::1]:8080/v1",
            "http://[0:0:0:0:0:0:0:1]/v1",
            "http://[::ffff:127.0.0.1]/v1",
            "http://[::]/v1",
            "https://[::1]:443/v1#frag",
            "http://127.0.0.1",
            "http://localhost",
            "http://[::1]",
        ] {
            assert!(
                super::is_loopback_base_url(url),
                "expected loopback for {url:?}"
            );
        }
        for url in [
            "",
            "http://",
            "https://",
            "127.0.0.1:8080",
            "localhost:8080/v1",
            "ftp://127.0.0.1/v1",
            "file://localhost/etc/passwd",
            "http://127.0.0.1.evil.example/v1",
            "http://notlocalhost/v1",
            "http://localhost../v1",
            "http://localhost.evil.example/v1",
            "https://api.stepfun.com/v1",
            "http://user@127.0.0.1/v1",
            "http://127.0.0.1@evil.example/v1",
            "http://user:pass@localhost:8080/v1",
            "http://[::1]:0/v1",
            "http://[::1]:65536/v1",
            "http://[::1]:+80/v1",
            "http://[::1]:abc/v1",
            "http://[::1/v1",
            "http://::1/v1",
            "http://[::2]/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:65536/v1",
            "http://127.0.0.1:+80/v1",
            "http://127.0.0.1:abc/v1",
            "https://[:::]",
            " http://127.0.0.1/v1",
            "http://127.0.0.1/v1\n",
        ] {
            assert!(
                !super::is_loopback_base_url(url),
                "expected non-loopback for {url:?}"
            );
        }
    }

    #[test]
    fn host_auth_overlay_omits_synthetic_model_overrides() {
        let consent = crate::Destination {
            provider: "stepfun-cn".to_owned(),
            model_id: "step-3.5-flash".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "https://api.stepfun.com/v1".to_owned(),
        };
        let host_overlay = super::render_overlay(&consent, false);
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

        let loopback_overlay = super::render_overlay(&consent, true);
        assert!(loopback_overlay.contains("api: \"openai-completions\""));
        assert!(loopback_overlay.contains("baseUrl: \"https://api.stepfun.com/v1\""));
        assert!(loopback_overlay.contains("model: \"step-3.5-flash\""));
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
        let process = super::OmpRpcSession::create_process_in(&verified, &run_dir, &consent, false)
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
        let env = super::non_secret_env();
        let (spawned, stderr) = super::Supervisor::new()
            .spawn_with_stderr(super::SpawnSpec {
                program: verified.canonical.as_path(),
                args: &args,
                cwd: &run_dir,
                env: &env,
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
}
