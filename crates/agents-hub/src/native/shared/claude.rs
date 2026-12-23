//! Supervised Claude Code driver using `claude-codes` CLI protocol types.
//!
//! The command is built by `ClaudeCliBuilder::build_command`, spawned by the
//! kernel supervisor with the inherited caller environment, and handed to `AsyncClient`.
//! Capabilities stay limited to what the fixture proves: streaming and
//! interrupt cancellation.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::contracts::{ExtraArgPolicy, compose_launch_args};
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimProof, ReclaimReason,
    ReclaimRequest, Supervisor, TreeExit, TreeGuard, ensure_reclaimed,
};
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, Driver, DriverId,
    FrameSink, HostAuthStatus, McpServer, McpTransport, ProbeReport, PureReasoningSupport, Refusal,
    Refused, RuntimeHandle, RuntimeRegistry, Sdk, Session, SessionHandle, SessionOptions,
    SessionProfile, StopReason, StructuredShotSupport, Transport, TurnFrame, TurnOutcome,
    TurnRequest, Usage, VerifiedRuntime,
};
use async_trait::async_trait;
use claude_codes::client_async::ResponseStream;
use claude_codes::io::ResultSubtype;
use claude_codes::{
    AsyncClient, ClaudeCliBuilder, ClaudeOutput, ContentBlock, Error as ClaudeError,
    ToolResultContent,
};
use tokio::sync::{Mutex as AsyncMutex, Notify};

const SEALED_ARGS: &[&str] = &[
    "--print",
    "--verbose",
    "--output-format",
    "stream-json",
    "--input-format",
    "stream-json",
];
const SEALED_OPTIONS: &[&str] = &[
    "--print",
    "--verbose",
    "--output-format",
    "--input-format",
    "--mcp-config",
    "--resume",
    "--model",
    "--session-id",
];
const CANCEL_DRAIN_BUDGET: Duration = Duration::from_secs(1);
const CLOSE_LOCK_BUDGET: Duration = Duration::from_secs(5);
const RECLAIM_DEADLINE: Duration = Duration::from_secs(2);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};

/// Driver for the supervised Claude Code CLI stream protocol.
#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeDriver;

fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: false,
        mcp_injection: true,
        resume: true,
    }
}

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::NotImplemented,
        mcp_injection: CapabilitySupport::Supported,
        resume: CapabilitySupport::Supported,
    }
}

fn claude_mcp_config(servers: &[McpServer]) -> Result<Option<String>, Refused> {
    if servers.is_empty() {
        return Ok(None);
    }
    let mut entries = serde_json::Map::new();
    for server in servers {
        let config = match &server.transport {
            McpTransport::Stdio {
                command,
                args,
                env_keys,
            } => {
                let env: std::collections::HashMap<String, String> = env_keys
                    .iter()
                    .filter_map(|key| std::env::var(key).ok().map(|value| (key.clone(), value)))
                    .collect();
                claude_codes::io::McpServerConfig::Stdio(claude_codes::io::McpStdioServerConfig {
                    command: command.clone(),
                    args: Some(args.clone()),
                    env: (!env.is_empty()).then_some(env),
                })
            }
            McpTransport::Http { url } => {
                claude_codes::io::McpServerConfig::Http(claude_codes::io::McpHttpServerConfig {
                    url: url.clone(),
                    headers: None,
                })
            }
            McpTransport::Sse { url } => {
                claude_codes::io::McpServerConfig::Sse(claude_codes::io::McpSseServerConfig {
                    url: url.clone(),
                    headers: None,
                })
            }
        };
        let value =
            serde_json::to_value(config).map_err(|_| Refused::from(Refusal::InvalidInput))?;
        entries.insert(server.name.clone(), value);
    }
    serde_json::to_string(&serde_json::json!({ "mcpServers": entries }))
        .map(Some)
        .map_err(|_| Refused::from(Refusal::InvalidInput))
}

struct McpConfigGuard {
    dir: PathBuf,
    file: PathBuf,
    cli_path: String,
}

impl Drop for McpConfigGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn invalid_config_path() -> Refused {
    Refused {
        code: Refusal::InvalidInput,
        message: "claude MCP config path must be valid UTF-8".to_owned(),
        source: None,
    }
}

fn resolve_config_base(temp_dir: &Path, current_dir: Option<&Path>) -> Result<PathBuf, Refused> {
    let base = if temp_dir.is_absolute() {
        temp_dir.to_path_buf()
    } else {
        let current_dir = match current_dir {
            Some(current_dir) => current_dir.to_path_buf(),
            None => std::env::current_dir().map_err(|_| Refused {
                code: Refusal::Internal,
                message: "claude MCP config base cannot be resolved".to_owned(),
                source: None,
            })?,
        };
        current_dir.join(temp_dir)
    };
    if base.to_str().is_none() {
        return Err(invalid_config_path());
    }
    Ok(base)
}

fn write_private_mcp_config_in(
    temp_dir: &Path,
    current_dir: Option<&Path>,
    contents: &str,
) -> Result<McpConfigGuard, Refused> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = resolve_config_base(temp_dir, current_dir)?;
    let mut dir = None;
    for _ in 0..100 {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let candidate = base.join(format!("claude-mcp-{}-{nonce}", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => {
                dir = Some(candidate);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    let dir = dir.ok_or_else(|| Refused {
        code: Refusal::Internal,
        message: "claude MCP config directory cannot be created".to_owned(),
        source: None,
    })?;
    let file = dir.join("mcp.json");
    let cli_path = match file.to_str() {
        Some(path) => path.to_owned(),
        None => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(invalid_config_path());
        }
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&file).and_then(|mut handle| {
        handle.write_all(contents.as_bytes())?;
        handle.flush()
    });
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(Refused {
            code: Refusal::Internal,
            message: "claude MCP config cannot be written".to_owned(),
            source: None,
        });
    }
    Ok(McpConfigGuard {
        dir,
        file,
        cli_path,
    })
}

fn write_private_mcp_config(contents: &str) -> Result<McpConfigGuard, Refused> {
    write_private_mcp_config_in(&std::env::temp_dir(), None, contents)
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(
        transport,
        Transport::NativeSdk {
            sdk: Sdk::Claude,
            ..
        }
    ) {
        Ok(())
    } else {
        Err(Refusal::Unsupported.into())
    }
}

// ClaudeCliBuilder owns final argv construction (including its fixed
// --print/--verbose/stream-json flags); this driver validates binding extras
// against the sealed options and refuses non-empty extras because the SDK has
// no argument passthrough.
fn validate_binding_args(transport: &Transport) -> Result<(), Refused> {
    compose_launch_args(
        SEALED_ARGS,
        SEALED_OPTIONS,
        transport.args(),
        ExtraArgPolicy::Refuse,
    )
    .map(|_| ())
}

struct Connected {
    client: AsyncClient,
    tree: TreeGuard,
    mcp_config_guard: Option<McpConfigGuard>,
}

async fn spawn_connected(
    verified: &VerifiedRuntime,
    cwd: &Path,
    resume: Option<&str>,
    model: Option<&str>,
    mcp_config_path: Option<String>,
    mcp_config_guard: Option<McpConfigGuard>,
) -> Result<Connected, Refused> {
    let builder = ClaudeCliBuilder::new()
        .command(verified.canonical.clone())
        .working_directory(cwd);
    let builder = match resume {
        Some(token) => builder.resume(Some(token)),
        None => builder,
    };
    let builder = match model {
        Some(model_id) => builder.model(model_id),
        None => builder,
    };
    let builder = match mcp_config_path {
        Some(path) => builder.mcp_config(vec![path]),
        None => builder,
    };
    let mut command = builder.build_command().map_err(sdk_error)?;
    // The SDK stores piped stderr without draining it.
    command.stderr(Stdio::null());

    let spawned = Supervisor::new()
        .spawn_command(command)
        .await
        .map_err(|error| Refused {
            code: error.code,
            message: "claude runtime failed to start".to_owned(),
            source: Some(Box::new(error)),
        })?;
    let (child, tree) = spawned.hand_over();
    let client = match AsyncClient::new(child) {
        Ok(client) => client,
        Err(error) => {
            let proof = reclaim_tree(tree, ReclaimReason::Shutdown).await;
            let primary = sdk_error(error);
            return Err(match ensure_reclaimed(proof) {
                Ok(()) => primary,
                Err(reclaim) => Refused {
                    source: Some(Box::new(primary)),
                    ..reclaim
                },
            });
        }
    };
    Ok(Connected {
        client,
        tree,
        mcp_config_guard,
    })
}

fn validate_model_id(raw: &str) -> Result<&str, Refused> {
    if raw.is_empty()
        || raw.starts_with('-')
        || raw.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(Refused {
            code: Refusal::InvalidInput,
            message: "claude model_id is invalid".to_owned(),
            source: None,
        });
    }
    Ok(raw)
}

#[async_trait]
impl Driver for ClaudeDriver {
    fn id(&self) -> DriverId {
        DriverId::Claude
    }

    fn transport(&self) -> Transport {
        Transport::NativeSdk {
            sdk: Sdk::Claude,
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

    fn supports_model_selection(&self) -> bool {
        true
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(CapabilitySupport::NotImplemented)
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        let started = Instant::now();
        let verified = registry.resolve(runtime)?;
        registry.revalidate(runtime)?;
        let binding = verified
            .binding_for_profile(profile)
            .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
        validate_transport(&binding.transport)?;
        validate_binding_args(&binding.transport)?;
        let mut connected =
            spawn_connected(&verified, &std::env::temp_dir(), None, None, None, None).await?;
        let evidence = tokio::time::timeout(
            Duration::from_secs(2),
            probe_protocol_evidence(&mut connected.client),
        )
        .await;
        let proof = reclaim_tree(connected.tree, ReclaimReason::Shutdown).await;
        drop(connected.client);
        ensure_reclaimed(proof)?;
        let support = match evidence {
            Ok(Ok(())) => support_levels().narrowed(&Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }),
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(Refused::from(Refusal::CapabilityUnproven)),
        };
        let negotiated = support.to_capabilities();
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: self.id(),
            profile,
            negotiated,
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
        let session: Result<Box<dyn Session>, Refused> = async {
            let verified = registry.resolve(runtime)?;
            registry.revalidate(runtime)?;
            let binding = verified
                .binding_for_profile(options.profile)
                .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
            validate_transport(&binding.transport)?;
            validate_binding_args(&binding.transport)?;
            let mcp_config_guard = match claude_mcp_config(&options.mcp_servers)? {
                Some(config) => Some(write_private_mcp_config(&config)?),
                None => None,
            };
            let cwd = std::fs::canonicalize(&options.cwd)
                .map_err(|_| Refused::from(Refusal::InvalidInput))?;
            if !cwd.is_dir() {
                return Err(Refusal::InvalidInput.into());
            }
            let model = match options.model.as_ref() {
                Some(selection) => Some(validate_model_id(&selection.model_id)?),
                None => None,
            };
            let mcp_config_path = mcp_config_guard
                .as_ref()
                .map(|guard| guard.cli_path.clone());
            let connected = spawn_connected(
                &verified,
                &cwd,
                options.resume.as_deref(),
                model,
                mcp_config_path,
                mcp_config_guard,
            )
            .await?;
            Ok(Box::new(ClaudeSession {
                client: AsyncMutex::new(connected.client),
                tree: AsyncMutex::new(Some(connected.tree)),
                mcp_config_guard: AsyncMutex::new(connected.mcp_config_guard),
                handle: SessionHandle::mint(),
                capabilities: self.declared(),
                closed: AtomicBool::new(false),
                active_turn: AtomicBool::new(false),
                cancel_requested: AtomicBool::new(false),
                cancel_complete: AsyncMutex::new(None),
                turning: AsyncMutex::new(()),
                cancel_notify: Arc::new(Notify::new()),
                close_notify: Arc::new(Notify::new()),
                close_proof: AsyncMutex::new(None),
            }) as Box<dyn Session>)
        }
        .await;
        Ok(crate::contracts::bound_session(session?, timeout))
    }
}

enum StreamPhase {
    Done(Result<TurnOutcome, Refused>),
    Cancelled,
    Closed,
}

fn cancelled_outcome() -> TurnOutcome {
    TurnOutcome {
        stop: StopReason::Cancelled,
        usage: None,
    }
}

fn process_output(
    output: ClaudeOutput,
    sink: &mut dyn FrameSink,
    usage: &mut Option<Usage>,
) -> Result<Option<TurnOutcome>, Refused> {
    match output {
        ClaudeOutput::Assistant(message) => {
            if let Some(reported) = &message.message.usage {
                *usage = Some(Usage {
                    input_tokens: u64::from(reported.input_tokens),
                    output_tokens: u64::from(reported.output_tokens),
                });
            }
            for block in &message.message.content {
                match block {
                    ContentBlock::Text(text) if !text.text.is_empty() => {
                        sink.push(TurnFrame::Text {
                            delta: text.text.clone(),
                        })?;
                    }
                    ContentBlock::Thinking(thinking) if !thinking.thinking.is_empty() => {
                        sink.push(TurnFrame::Thought {
                            delta: thinking.thinking.clone(),
                        })?;
                    }
                    ContentBlock::ToolUse(tool) => sink.push(TurnFrame::ToolCall {
                        id: tool.id.clone(),
                        name: tool.name.clone(),
                        input: tool.input.clone(),
                    })?,
                    ContentBlock::ServerToolUse(tool) => sink.push(TurnFrame::ToolCall {
                        id: tool.id.clone(),
                        name: tool.name.clone(),
                        input: tool.input.clone(),
                    })?,
                    _ => {}
                }
            }
            Ok(None)
        }
        ClaudeOutput::User(message) => {
            for block in &message.message.content {
                if let ContentBlock::ToolResult(result) = block {
                    let output = match &result.content {
                        Some(ToolResultContent::Text(text)) => text.clone(),
                        Some(ToolResultContent::Structured(blocks)) => {
                            serde_json::Value::Array(blocks.clone()).to_string()
                        }
                        None => String::new(),
                    };
                    sink.push(TurnFrame::ToolCallUpdate {
                        id: result.tool_use_id.clone(),
                        output,
                    })?;
                }
            }
            Ok(None)
        }
        ClaudeOutput::Result(result) => {
            if let Some(reported) = &result.usage {
                *usage = Some(Usage {
                    input_tokens: u64::from(reported.input_tokens),
                    output_tokens: u64::from(reported.output_tokens),
                });
            }
            if !result.is_error && matches!(result.subtype, ResultSubtype::Success) {
                Ok(Some(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: *usage,
                }))
            } else if matches!(result.subtype, ResultSubtype::ErrorMaxTurns) {
                Ok(Some(TurnOutcome {
                    stop: StopReason::MaxTurns,
                    usage: *usage,
                }))
            } else {
                Err(Refusal::ProtocolError.into())
            }
        }
        ClaudeOutput::Error(_) => Err(Refusal::ProtocolError.into()),
        _ => Ok(None),
    }
}

async fn drain_stream(
    stream: &mut ResponseStream<'_>,
    sink: &mut dyn FrameSink,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    closed: &AtomicBool,
    close_notify: &Notify,
) -> StreamPhase {
    let mut usage = None;
    loop {
        if closed.load(Ordering::Acquire) {
            return StreamPhase::Closed;
        }
        if cancel_requested.load(Ordering::Acquire) {
            return StreamPhase::Cancelled;
        }
        let next = tokio::select! {
            biased;
            () = async {
                loop {
                    close_notify.notified().await;
                    if closed.load(Ordering::Acquire) {
                        break;
                    }
                }
            } => return StreamPhase::Closed,
            () = async {
                loop {
                    cancel_notify.notified().await;
                    if cancel_requested.load(Ordering::Acquire) {
                        break;
                    }
                }
            } => return StreamPhase::Cancelled,
            next = stream.next() => next,
        };
        match next {
            Some(Ok(output)) => match process_output(output, sink, &mut usage) {
                Ok(Some(outcome)) => return StreamPhase::Done(Ok(outcome)),
                Ok(None) => {}
                Err(error) => return StreamPhase::Done(Err(error)),
            },
            Some(Err(error)) => return StreamPhase::Done(Err(sdk_error(error))),
            None => return StreamPhase::Done(Err(Refusal::ProtocolError.into())),
        }
    }
}

async fn drain_until_result(client: &mut AsyncClient) -> Result<(), Refused> {
    loop {
        match client.receive().await {
            Ok(ClaudeOutput::Result(_)) => return Ok(()),
            Ok(_) => {}
            // Connection loss before a terminal result is not confirmation.
            Err(error) => return Err(sdk_error(error)),
        }
    }
}

async fn reclaim_tree(tree: TreeGuard, reason: ReclaimReason) -> ReclaimProof {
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

fn reclaim_reason_for(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Timeout => ReclaimReason::Timeout,
        Refusal::Cancelled => ReclaimReason::Cancelled,
        _ => ReclaimReason::Shutdown,
    }
}

async fn probe_protocol_evidence(client: &mut AsyncClient) -> Result<(), Refused> {
    loop {
        match client.receive().await {
            Ok(ClaudeOutput::System(message)) if message.is_init() => return Ok(()),
            Ok(_) => {}
            Err(ClaudeError::ConnectionClosed) => {
                return Err(Refused::from(Refusal::CapabilityUnproven));
            }
            Err(error) => return Err(sdk_error(error)),
        }
    }
}

pub(crate) fn sdk_error(error: ClaudeError) -> Refused {
    let code = match &error {
        ClaudeError::BinaryNotFound { .. } => Refusal::NotInstalled,
        ClaudeError::Timeout => Refusal::Timeout,
        _ => Refusal::ProtocolError,
    };
    Refused {
        code,
        message: match code {
            Refusal::NotInstalled => "claude runtime is not installed".to_owned(),
            Refusal::Timeout => "claude protocol deadline elapsed".to_owned(),
            _ => "claude protocol failed".to_owned(),
        },
        source: None,
    }
}

/// A resident supervised Claude CLI session.
#[non_exhaustive]
pub struct ClaudeSession {
    client: AsyncMutex<AsyncClient>,
    tree: AsyncMutex<Option<TreeGuard>>,
    mcp_config_guard: AsyncMutex<Option<McpConfigGuard>>,
    handle: SessionHandle,
    capabilities: Capabilities,
    closed: AtomicBool,
    active_turn: AtomicBool,
    cancel_requested: AtomicBool,
    cancel_complete: AsyncMutex<Option<std::result::Result<(), Refusal>>>,
    turning: AsyncMutex<()>,
    cancel_notify: Arc<Notify>,
    close_notify: Arc<Notify>,
    close_proof: AsyncMutex<Option<ReclaimProof>>,
}

impl ClaudeSession {
    /// Returns the final reclaim proof after [`Session::close`] or a failed turn.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.close_proof.lock().await.clone()
    }

    async fn run_turn(
        &self,
        prompt: &str,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let mut client = self.client.lock().await;
        let mut stream = client.query_stream(prompt).await.map_err(sdk_error)?;
        let phase = drain_stream(
            &mut stream,
            sink,
            &self.cancel_requested,
            &self.cancel_notify,
            &self.closed,
            &self.close_notify,
        )
        .await;
        match phase {
            StreamPhase::Done(result) => result,
            StreamPhase::Closed => Ok(cancelled_outcome()),
            StreamPhase::Cancelled => {
                if self.closed.load(Ordering::Acquire) {
                    return Ok(cancelled_outcome());
                }
                let interrupted = tokio::time::timeout(CANCEL_DRAIN_BUDGET, async {
                    client.interrupt().await.map_err(sdk_error)?;
                    drain_until_result(&mut client).await
                })
                .await;
                match interrupted {
                    Ok(Ok(())) => Ok(cancelled_outcome()),
                    Err(_) => {
                        self.closed.store(true, Ordering::Release);
                        self.close_notify.notify_one();
                        Err(Refused::from(Refusal::Timeout))
                    }
                    Ok(Err(error)) => Err(error),
                }
            }
        }
    }
}

#[async_trait]
impl Session for ClaudeSession {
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
        sink: &mut dyn FrameSink,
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
            TurnRequest::StructuredShot(_) => return Err(Refusal::Unsupported.into()),
            TurnRequest::PureReasoning(_) => return Err(Refusal::Unsupported.into()),
        };
        self.cancel_requested.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active_turn.store(true, Ordering::Release);
        let result = self.run_turn(&prompt, sink).await;
        let was_cancelled = self.cancel_requested.load(Ordering::Acquire);
        match result {
            Ok(outcome) => {
                let cancel_result = if was_cancelled && outcome.stop != StopReason::Cancelled {
                    Err(Refusal::InvalidInput)
                } else {
                    Ok(())
                };
                *self.cancel_complete.lock().await = Some(cancel_result);
                self.active_turn.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                Ok(outcome)
            }
            Err(error) => {
                self.closed.store(true, Ordering::Release);
                self.close_notify.notify_one();
                let tree = self.tree.lock().await.take();
                let proof = match tree {
                    Some(tree) => reclaim_tree(tree, reclaim_reason_for(&error)).await,
                    None => {
                        *self.cancel_complete.lock().await = Some(Err(error.code));
                        self.active_turn.store(false, Ordering::Release);
                        self.cancel_requested.store(false, Ordering::Release);
                        let _ = self.mcp_config_guard.lock().await.take();
                        return Err(error);
                    }
                };
                *self.close_proof.lock().await = Some(proof.clone());
                let _ = self.mcp_config_guard.lock().await.take();
                let result = ensure_reclaimed(proof);
                let cancel_result = match &result {
                    Ok(()) => Err(error.code),
                    Err(reclaim) => Err(reclaim.code),
                };
                *self.cancel_complete.lock().await = Some(cancel_result);
                self.active_turn.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                result?;
                Err(error)
            }
        }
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
        self.cancel_notify.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = *self.cancel_complete.lock().await {
                return result.map_err(Refused::from);
            }
            if !self.active_turn.load(Ordering::Acquire) {
                return Err(Refusal::HandleClosed.into());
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
            return Ok(proof);
        }
        self.closed.store(true, Ordering::Release);
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_one();
        self.close_notify.notify_one();
        let _turning = tokio::time::timeout(CLOSE_LOCK_BUDGET, self.turning.lock())
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?;
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Ok(proof);
        }
        let tree = self.tree.lock().await.take();
        let Some(tree) = tree else {
            let _ = self.mcp_config_guard.lock().await.take();
            return Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::NotObserved,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Skipped,
            });
        };
        let proof = reclaim_tree(tree, ReclaimReason::Shutdown).await;
        let _ = self.mcp_config_guard.lock().await.take();
        *self.close_proof.lock().await = Some(proof.clone());
        ensure_reclaimed(proof.clone())?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_failure_removes_private_mcp_config() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp root");
        let executable = root.path().join("claude-fixture");
        fs::write(&executable, "#!/bin/sh\nexit 0\n").expect("write executable");
        #[cfg(unix)]
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("executable mode");
        let verified = VerifiedRuntime::verify(
            "claude".to_owned(),
            vec![crate::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::NativeSdk {
                    sdk: Sdk::Claude,
                    args: Vec::new(),
                },
            }],
            None,
            &executable,
        )
        .expect("verified fixture");
        fs::remove_file(&executable).expect("remove executable");
        let guard = write_private_mcp_config(r#"{"mcpServers":{}}"#).expect("private config");
        let config_dir = guard.dir.clone();
        let config_path = guard.cli_path.clone();
        let error = match spawn_connected(
            &verified,
            root.path(),
            None,
            None,
            Some(config_path),
            Some(guard),
        )
        .await
        {
            Ok(_) => panic!("missing executable must fail spawn"),
            Err(error) => error,
        };
        assert_eq!(error.code, Refusal::SpawnFailed);
        assert!(
            !config_dir.exists(),
            "private MCP config dir survived spawn failure"
        );
    }

    #[test]
    fn relative_temp_base_yields_absolute_mcp_config_path() {
        let root = tempfile::tempdir().expect("root");
        let relative = Path::new("relative-tmp");
        fs::create_dir(root.path().join(relative)).expect("relative temp base");
        let guard = write_private_mcp_config_in(relative, Some(root.path()), "{}")
            .expect("relative temp base");
        assert!(
            guard.file.is_absolute(),
            "config file path must be absolute"
        );
        assert!(
            Path::new(&guard.cli_path).is_absolute(),
            "--mcp-config argument must be absolute"
        );
        assert_eq!(
            guard.cli_path,
            guard.file.to_str().expect("UTF-8 config path")
        );
        assert!(
            guard.cli_path.starts_with(
                root.path()
                    .join("relative-tmp")
                    .to_str()
                    .expect("UTF-8 root")
            ),
            "unexpected config path: {}",
            guard.cli_path
        );
        let dir = guard.dir.clone();
        drop(guard);
        assert!(
            !dir.exists(),
            "relative-base config dir survived guard drop"
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_temp_base_is_rejected_without_lossy_path() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = tempfile::tempdir().expect("root");
        let bad = root.path().join(OsStr::from_bytes(b"tmp-\xff"));
        let error = match write_private_mcp_config_in(&bad, Some(root.path()), "{}") {
            Ok(_) => panic!("non-UTF-8 temp base must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.message, "claude MCP config path must be valid UTF-8");
        assert!(!error.message.contains('\u{fffd}'));
        assert_eq!(fs::read_dir(root.path()).expect("root readable").count(), 0);
    }

    #[tokio::test]
    async fn list_models_defaults_to_unsupported_without_spawning() {
        let error = ClaudeDriver
            .list_models(&RuntimeHandle::mint(), &RuntimeRegistry::new())
            .await
            .expect_err("claude-codes has no catalog call");
        assert_eq!(error.code, Refusal::Unsupported);
    }

    #[test]
    fn supports_model_selection_and_wires_cli_model_flag() {
        assert!(ClaudeDriver.supports_model_selection());
        let command = ClaudeCliBuilder::new()
            .command("/bin/echo")
            .model("claude-sonnet-4-20250514")
            .build_command()
            .expect("build command with model");
        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let idx = args
            .iter()
            .position(|arg| arg == "--model")
            .expect("--model flag present");
        assert_eq!(
            args.get(idx + 1).map(String::as_str),
            Some("claude-sonnet-4-20250514")
        );
        for bad in [
            "",
            "   ",
            " claude",
            "claude\n",
            "-bad",
            "--model=x",
            "a\0b",
        ] {
            assert_eq!(
                validate_model_id(bad).expect_err(bad).code,
                Refusal::InvalidInput,
                "invalid model_id accepted: {bad:?}"
            );
        }
        assert_eq!(
            validate_model_id("claude-sonnet-4-20250514").expect("valid model_id"),
            "claude-sonnet-4-20250514"
        );
    }

    struct RecordingSink;

    impl FrameSink for RecordingSink {
        fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
            Ok(())
        }
    }

    fn result_output(subtype: &str, is_error: bool, input: u32, output: u32) -> ClaudeOutput {
        serde_json::from_value(serde_json::json!({
            "type": "result",
            "subtype": subtype,
            "is_error": is_error,
            "duration_ms": 1,
            "duration_api_ms": 1,
            "num_turns": 1,
            "session_id": "00000000-0000-0000-0000-000000000001",
            "total_cost_usd": 0.0,
            "usage": {"input_tokens": input, "output_tokens": output}
        }))
        .expect("claude result output")
    }

    #[test]
    fn max_turns_result_returns_max_turns_stop_with_usage() {
        let mut sink = RecordingSink;
        let mut usage = None;
        let outcome = process_output(
            result_output("error_max_turns", true, 11, 7),
            &mut sink,
            &mut usage,
        )
        .expect("max turns is a completed outcome, not a refusal");
        assert_eq!(
            outcome,
            Some(TurnOutcome {
                stop: StopReason::MaxTurns,
                usage: Some(Usage {
                    input_tokens: 11,
                    output_tokens: 7,
                }),
            })
        );
    }
}
