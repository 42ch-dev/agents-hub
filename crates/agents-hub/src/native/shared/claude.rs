//! Supervised Claude Code driver using `claude-codes` CLI protocol types.
//!
//! The command is built by `ClaudeCliBuilder::build_command`, spawned by the
//! kernel supervisor with the inherited caller environment, and handed to `AsyncClient`.
//! Capabilities stay limited to what the fixture proves: streaming,
//! interrupt cancellation, permission policy routing, MCP injection, resume,
//! and schema-constrained `StructuredShot` output.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::contracts::{ExtraArgPolicy, compose_launch_args, mcp_env_value};
use crate::refusal::{FailureStage, upstream_refusal, upstream_refusal_for};
use crate::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimCoordinator, ReclaimProof,
    ReclaimReason, ReclaimRequest, Supervisor, TreeExit, TreeGuard, ensure_reclaimed,
};
use crate::{
    ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalOption, ApprovalRequest, Attestation,
    Capabilities, CapabilitySupport, CapabilitySupportSet, Driver, DriverId, FrameSink,
    HostAuthStatus, McpServer, McpTransport, PermissionMode, ProbeReport, PureReasoningSupport,
    Refusal, Refused, RuntimeHandle, RuntimeRegistry, Sdk, Session, SessionHandle, SessionOptions,
    SessionProfile, StopReason, StructuredShotSupport, ToolCallStatus, Transport, TurnFrame,
    TurnOutcome, TurnRequest, Usage, UsageFrame,
};
use async_trait::async_trait;
use claude_codes::io::{
    AssistantErrorKind, ClaudeInput, ContentDelta, ControlRequestPayload, ControlResponse,
    ImageBlock, ImageSource, ImageSourceType, MediaType, ResultSubtype, StreamEvent, TextBlock,
    ToolPermissionRequest,
};
use claude_codes::{
    AsyncClient, ClaudeCliBuilder, ClaudeOutput, CliFlag, ContentBlock, EffortLevel,
    Error as ClaudeError, ToolResultContent,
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
    "--effort",
    "--session-id",
    "--permission-prompt-tool",
    "--include-partial-messages",
    "--json-schema",
    "--system-prompt",
    "--max-turns",
];
const HANDSHAKE_BUDGET: Duration = Duration::from_secs(5);
const CANCEL_DRAIN_BUDGET: Duration = Duration::from_secs(1);
const CONTROL_RESPONSE_BUDGET: Duration = Duration::from_secs(5);
// Exceeds HANDSHAKE_BUDGET so close() does not falsely time out while an
// in-flight StructuredShot spawn is finishing its handshake.
const CLOSE_LOCK_BUDGET: Duration = Duration::from_secs(6);
const HOST_AUTH_UNAVAILABLE_MESSAGE: &str = "claude host authentication is unavailable; log in with claude or configure credentials in claude's own host configuration or the caller environment";

/// Driver for the supervised Claude Code CLI stream protocol.
#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeDriver;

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

fn host_auth_unavailable() -> Refused {
    Refused {
        code: Refusal::HostAuthUnavailable,
        message: HOST_AUTH_UNAVAILABLE_MESSAGE.to_owned(),
        source: None,
        prompt_dispatched: false,
    }
    .with_stage(FailureStage::AuthCheck)
}

fn claude_error_code(error_type: &str, status: Option<u16>) -> Option<Refusal> {
    match error_type {
        "rate_limit_error" => Some(Refusal::RateLimited),
        "not_found_error" => Some(Refusal::ModelNotFound),
        _ if status == Some(429) => Some(Refusal::RateLimited),
        _ => None,
    }
}

fn claude_result_error_text(result: &claude_codes::io::ResultMessage) -> String {
    let mut parts = Vec::new();
    if let Some(text) = result.result.as_deref().filter(|text| !text.is_empty()) {
        parts.push(text.to_owned());
    }
    for error in &result.errors {
        if !error.is_empty() {
            parts.push(error.clone());
        }
    }
    if let Some(api_error) = result.api_error.as_deref().filter(|text| !text.is_empty()) {
        parts.push(api_error.to_owned());
    }
    if let Some(api_error_type) = result
        .api_error_type
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        parts.push(api_error_type.to_owned());
    }
    if parts.is_empty() {
        parts.push(result.subtype.as_str().to_owned());
    }
    parts.join("; ")
}

fn mcp_tool_result_frame(result: &claude_codes::McpToolResultBlock) -> TurnFrame {
    let output = match &result.content {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => String::new(),
        content => serde_json::to_string(content).unwrap_or_default(),
    };
    TurnFrame::ToolCallUpdate {
        id: result.tool_use_id.clone(),
        output,
        status: Some(if result.is_error == Some(true) {
            ToolCallStatus::Failed
        } else {
            ToolCallStatus::Completed
        }),
        is_error: result.is_error,
        exit_code: None,
        diff: None,
    }
}

fn apply_result_usage(state: &mut Option<Usage>, result: &claude_codes::io::ResultMessage) {
    let had_usage = state.is_some();
    let mut usage = state.take().unwrap_or_else(|| Usage::new(0, 0));
    let mut reported_any = had_usage;
    if let Some(reported) = &result.usage {
        reported_any = true;
        usage.input_tokens = u64::from(reported.input_tokens);
        usage.output_tokens = u64::from(reported.output_tokens);
        if reported.cache_read_input_tokens > 0 {
            usage.cache_read_tokens = Some(u64::from(reported.cache_read_input_tokens));
        }
        if reported.cache_creation_input_tokens > 0 {
            usage.cache_write_tokens = Some(u64::from(reported.cache_creation_input_tokens));
        }
        if let Some(thinking) = reported
            .output_tokens_details
            .as_ref()
            .and_then(|details| details.thinking_tokens)
            .filter(|tokens| *tokens > 0)
        {
            usage.reasoning_tokens = Some(thinking);
        }
        if let Some(last) = reported.iterations.last() {
            let used = u64::from(last.input_tokens) + u64::from(last.output_tokens);
            if used > 0 {
                usage.context_window_used = Some(used);
            }
        }
    }
    if result.total_cost_usd > 0.0 {
        reported_any = true;
        usage.cost_usd = Some(result.total_cost_usd);
    }
    if let Some(size) = result.model_usage.as_ref().and_then(|models| {
        models
            .values()
            .map(|entry| entry.context_window)
            .filter(|window| *window > 0)
            .max()
    }) {
        reported_any = true;
        usage.context_window_size = Some(size);
    }
    if reported_any {
        *state = Some(usage);
    }
}

fn claude_mcp_config(
    servers: &[McpServer],
    session_env: &[(String, String)],
) -> Result<Option<String>, Refused> {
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
                    .filter_map(|key| {
                        mcp_env_value(session_env, key).map(|value| (key.clone(), value))
                    })
                    .collect();
                claude_codes::io::McpServerConfig::Stdio(claude_codes::io::McpStdioServerConfig {
                    command: command.clone(),
                    args: Some(args.clone()),
                    env: (!env.is_empty()).then_some(env),
                })
            }
            McpTransport::Http {
                url,
                header_env_keys,
            } => {
                let headers: std::collections::HashMap<String, String> =
                    crate::contracts::resolve_mcp_headers(header_env_keys, session_env)?
                        .into_iter()
                        .collect();
                claude_codes::io::McpServerConfig::Http(claude_codes::io::McpHttpServerConfig {
                    url: url.clone(),
                    headers: (!headers.is_empty()).then_some(headers),
                })
            }
            McpTransport::Sse {
                url,
                header_env_keys,
            } => {
                let headers: std::collections::HashMap<String, String> =
                    crate::contracts::resolve_mcp_headers(header_env_keys, session_env)?
                        .into_iter()
                        .collect();
                claude_codes::io::McpServerConfig::Sse(claude_codes::io::McpSseServerConfig {
                    url: url.clone(),
                    headers: (!headers.is_empty()).then_some(headers),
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
        prompt_dispatched: false,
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
                prompt_dispatched: false,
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
    let base = resolve_config_base(temp_dir, current_dir)?;
    let dir =
        crate::driver_io::create_private_temp_dir_in(&base, "claude-mcp").map_err(|_| Refused {
            code: Refusal::Internal,
            message: "claude MCP config directory cannot be created".to_owned(),
            source: None,
            prompt_dispatched: false,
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
            prompt_dispatched: false,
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
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew))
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

struct LaunchConfig<'a> {
    executable: &'a Path,
    cwd: &'a Path,
    resume: Option<&'a str>,
    model: Option<&'a str>,
    effort: Option<&'a EffortLevel>,
    mcp_config_path: Option<String>,
    mcp_config_guard: Option<McpConfigGuard>,
    json_schema: Option<&'a str>,
    system_prompt: Option<&'a str>,
    max_turns: Option<u32>,
    env: &'a [(String, String)],
    enable_permission_routing: bool,
    enable_partial_messages: bool,
}

/// Stashes an in-flight client into the session while a handshake is awaited so
/// dropping the future does not drop the client before tree reclaim.
struct StashedClient<'a> {
    client: Option<AsyncClient>,
    slot: Option<&'a StdMutex<Option<AsyncClient>>>,
}

impl StashedClient<'_> {
    fn client_mut(&mut self) -> &mut AsyncClient {
        self.client.as_mut().expect("client is stashed")
    }

    fn disarm(mut self) -> AsyncClient {
        self.slot = None;
        self.client.take().expect("client is stashed")
    }
}

impl Drop for StashedClient<'_> {
    fn drop(&mut self) {
        if let (Some(client), Some(slot)) = (self.client.take(), self.slot) {
            *lock_pending(slot) = Some(client);
        }
    }
}

async fn spawn_connected(
    config: LaunchConfig<'_>,
    pending_tree: Option<&StdMutex<Option<TreeGuard>>>,
    pending_client: Option<&StdMutex<Option<AsyncClient>>>,
    reclaim: Option<&Arc<ReclaimCoordinator>>,
) -> Result<Connected, Refused> {
    let builder = ClaudeCliBuilder::new()
        .command(config.executable.to_path_buf())
        .working_directory(config.cwd);
    let builder = match config.resume {
        Some(token) => builder.resume(Some(token)),
        None => builder,
    };
    let builder = match config.model {
        Some(model_id) => builder.model(model_id),
        None => builder,
    };
    let builder = match config.effort {
        Some(level) => builder.effort(level.clone()),
        None => builder,
    };
    let builder = match config.mcp_config_path {
        Some(path) => builder.mcp_config(vec![path]),
        None => builder,
    };
    let builder = if config.enable_partial_messages {
        builder.include_partial_messages(true)
    } else {
        builder
    };
    let builder = if config.enable_permission_routing {
        builder.permission_prompt_tool("stdio")
    } else {
        builder
    };
    let mut command = builder
        .build_command()
        .map_err(|error| sdk_error(error).with_default_stage(FailureStage::Spawn))?;
    if let Some(schema_json) = config.json_schema {
        command.args(CliFlag::JsonSchema(schema_json.to_owned()).to_args());
    }
    if let Some(system_prompt) = config.system_prompt {
        command.args(CliFlag::SystemPrompt(system_prompt.to_owned()).to_args());
    }
    if let Some(max_turns) = config.max_turns {
        command.arg("--max-turns").arg(max_turns.to_string());
    }
    if !config.env.is_empty() {
        command.envs(
            config
                .env
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );
    }
    // The SDK stores piped stderr without draining it.
    command.stderr(Stdio::null());

    let spawned = Supervisor::new()
        .spawn_command(command)
        .await
        .map_err(|error| {
            Refused {
                code: error.code,
                message: "claude runtime failed to start".to_owned(),
                source: Some(Box::new(error)),
                prompt_dispatched: false,
            }
            .with_stage(FailureStage::Spawn)
        })?;
    let (child, tree) = spawned.hand_over();
    let mut local_tree = match pending_tree {
        Some(slot) => {
            *lock_pending(slot) = Some(tree);
            None
        }
        None => Some(tree),
    };
    let mut take_tree = || match pending_tree {
        Some(slot) => lock_pending(slot).take(),
        None => local_tree.take(),
    };
    let client = match AsyncClient::new(child) {
        Ok(client) => client,
        Err(error) => {
            let tree = take_tree().expect("spawned tree is tracked");
            let proof = reclaim_tree(
                tree,
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
                ReclaimCoordinator::default_budget(),
            )
            .await;
            let primary = sdk_error(error).with_default_stage(FailureStage::Initialize);
            return Err(match ensure_reclaimed(proof.clone()) {
                Ok(()) => primary,
                Err(err) => {
                    if let Some(coordinator) = reclaim {
                        coordinator.claim(async move { proof });
                        let _ = coordinator.wait().await;
                    }
                    Refused {
                        source: Some(Box::new(primary)),
                        ..err
                    }
                    .with_stage(FailureStage::Reclaim)
                }
            });
        }
    };
    let mut client = StashedClient {
        client: Some(client),
        slot: pending_client,
    };
    if config.enable_permission_routing {
        let initialized =
            tokio::time::timeout(HANDSHAKE_BUDGET, client.client_mut().enable_tool_approval())
                .await;
        let init_error = match initialized {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(sdk_error(error).with_default_stage(FailureStage::Initialize)),
            Err(_) => Some(
                Refused {
                    code: Refusal::Timeout,
                    message: "claude tool approval handshake timed out".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::Initialize),
            ),
        };
        if let Some(primary) = init_error {
            let tree = take_tree().expect("spawned tree is tracked");
            let proof = reclaim_tree(
                tree,
                reclaim_reason_for(&primary),
                reclaim_abort_for(&primary),
                ReclaimCoordinator::default_budget(),
            )
            .await;
            // The client drops only after the tree reclaim has completed.
            let client = client.disarm();
            drop(client);
            return Err(match ensure_reclaimed(proof.clone()) {
                Ok(()) => primary,
                Err(err) => {
                    if let Some(coordinator) = reclaim {
                        coordinator.claim(async move { proof });
                        let _ = coordinator.wait().await;
                    }
                    Refused {
                        source: Some(Box::new(primary)),
                        ..err
                    }
                    .with_stage(FailureStage::Reclaim)
                }
            });
        }
    }
    Ok(Connected {
        client: client.disarm(),
        tree: take_tree().expect("spawned tree is tracked"),
        mcp_config_guard: config.mcp_config_guard,
    })
}

fn validate_effort(raw: &str) -> Result<EffortLevel, Refused> {
    if raw.is_empty()
        || raw.starts_with('-')
        || raw.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(Refused::new(
            Refusal::InvalidInput,
            "claude reasoning_effort is invalid",
        ));
    }
    Ok(EffortLevel::from(raw))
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
            prompt_dispatched: false,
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
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
    }

    fn supports_model_selection(&self) -> bool {
        true
    }

    fn supports_reasoning_effort(&self) -> bool {
        true
    }

    fn supports_instructions(&self) -> bool {
        true
    }

    fn supports_max_turns(&self) -> bool {
        true
    }

    fn supports_session_env(&self) -> bool {
        true
    }

    fn supports_multimodal(&self) -> bool {
        true
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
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
        validate_binding_args(&binding.transport)?;
        let temp_dir = std::env::temp_dir();
        let mut connected = spawn_connected(
            LaunchConfig {
                executable: &verified.canonical,
                cwd: &temp_dir,
                resume: None,
                model: None,
                effort: None,
                mcp_config_path: None,
                mcp_config_guard: None,
                json_schema: None,
                system_prompt: None,
                max_turns: None,
                env: &[],
                enable_permission_routing: false,
                enable_partial_messages: false,
            },
            None,
            None,
            None,
        )
        .await?;
        let evidence = tokio::time::timeout(
            Duration::from_secs(2),
            probe_protocol_evidence(&mut connected.client),
        )
        .await;
        let proof = reclaim_tree(
            connected.tree,
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
            ReclaimCoordinator::default_budget(),
        )
        .await;
        drop(connected.client);
        ensure_reclaimed(proof)?;
        let support = match evidence {
            Ok(Ok(())) => support_levels().narrowed(&Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }),
            Ok(Err(error)) => return Err(error.with_default_stage(FailureStage::Initialize)),
            Err(_) => {
                return Err(
                    Refused::from(Refusal::CapabilityUnproven).with_stage(FailureStage::Initialize)
                );
            }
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
        validate_binding_args(&binding.transport)?;
        let mcp_config_guard = match claude_mcp_config(&options.mcp_servers, &options.env)
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?
        {
            Some(config) => Some(
                tokio::task::spawn_blocking(move || write_private_mcp_config(&config))
                    .await
                    .map_err(|_| {
                        Refused::from(Refusal::Internal).with_stage(FailureStage::SessionNew)
                    })??,
            ),
            None => None,
        };
        let raw_cwd = options.cwd.clone();
        let cwd = tokio::task::spawn_blocking(move || {
            let cwd = std::fs::canonicalize(&raw_cwd).map_err(|_| {
                Refused::from(Refusal::InvalidInput).with_stage(FailureStage::SessionNew)
            })?;
            if !cwd.is_dir() {
                return Err(
                    Refused::from(Refusal::InvalidInput).with_stage(FailureStage::SessionNew)
                );
            }
            Ok(cwd)
        })
        .await
        .map_err(|_| Refused::from(Refusal::Internal).with_stage(FailureStage::SessionNew))??;
        let observed = Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: options.profile == SessionProfile::Agentic
                && !options.mcp_servers.is_empty(),
            resume: options.resume.is_some(),
        };
        let capabilities = support_levels().narrowed(&observed).to_capabilities();
        let model = match options.model.as_ref() {
            Some(selection) => Some(
                validate_model_id(&selection.model_id)
                    .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?
                    .to_owned(),
            ),
            None => None,
        };
        let effort = options
            .reasoning_effort
            .as_deref()
            .or_else(|| {
                options
                    .model
                    .as_ref()
                    .and_then(|selection| selection.reasoning_effort.as_deref())
            })
            .map(validate_effort)
            .transpose()
            .map_err(|error| error.with_default_stage(FailureStage::SessionNew))?;
        let (client, tree, mcp_config_guard) = match options.profile {
            SessionProfile::Agentic => {
                let mcp_config_path = mcp_config_guard
                    .as_ref()
                    .map(|guard| guard.cli_path.clone());
                let connected = spawn_connected(
                    LaunchConfig {
                        executable: &verified.canonical,
                        cwd: &cwd,
                        resume: options.resume.as_deref(),
                        model: model.as_deref(),
                        effort: effort.as_ref(),
                        mcp_config_path,
                        mcp_config_guard,
                        json_schema: None,
                        system_prompt: options.instructions.as_deref(),
                        max_turns: options.max_turns,
                        env: &options.env,
                        enable_permission_routing: true,
                        enable_partial_messages: true,
                    },
                    None,
                    None,
                    None,
                )
                .await?;
                (
                    Some(connected.client),
                    Some(connected.tree),
                    connected.mcp_config_guard,
                )
            }
            SessionProfile::StructuredShot => (None, None, mcp_config_guard),
            SessionProfile::PureReasoning => {
                return Err(
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew)
                );
            }
        };
        Ok(Box::new(ClaudeSession {
            client: AsyncMutex::new(client),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(tree),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(mcp_config_guard),
            profile: options.profile,
            runtime: runtime.clone(),
            registry: registry.clone(),
            permission_mode: options.permission_mode,
            approval_handler: options.approval_handler,
            executable: verified.canonical.clone(),
            cwd,
            env: options.env,
            model,
            effort,
            handle: SessionHandle::mint(),
            capabilities,
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        }) as Box<dyn Session>)
    }
}

enum StreamPhase {
    Done(Result<TurnOutcome, Refused>),
    Cancelled,
    Closed,
}

#[derive(Default)]
struct TurnState {
    usage: Option<Usage>,
    saw_stream_text: bool,
    saw_stream_thought: bool,
    is_structured_shot: bool,
}

enum ProcessAction {
    Continue,
    Done(TurnOutcome),
    RespondControl(ControlResponse),
}

fn cancelled_outcome() -> TurnOutcome {
    TurnOutcome {
        stop: StopReason::Cancelled,
        usage: None,
    }
}

fn permission_response(
    request: &ToolPermissionRequest,
    request_id: &str,
    mode: PermissionMode,
) -> ControlResponse {
    match mode {
        PermissionMode::AllowAll => request.allow(request_id),
        PermissionMode::DenyAll | PermissionMode::Default | PermissionMode::Interactive => {
            request.deny("denied by session permission policy", request_id)
        }
    }
}

fn is_result_auth_error(result: &claude_codes::io::ResultMessage) -> bool {
    result.api_error_status == Some(401)
        || result.api_error_type.as_deref() == Some("authentication_error")
        || result.api_error.as_deref() == Some("authentication_failed")
}

fn process_output(
    output: ClaudeOutput,
    permission_mode: PermissionMode,
    sink: &mut dyn FrameSink,
    state: &mut TurnState,
) -> Result<ProcessAction, Refused> {
    match output {
        ClaudeOutput::StreamEvent(frame) => {
            match &frame.event {
                StreamEvent::MessageStart(_) => {
                    state.saw_stream_text = false;
                    state.saw_stream_thought = false;
                }
                StreamEvent::ContentBlockDelta(event) => match &event.delta {
                    ContentDelta::Text(delta) if !delta.text.is_empty() => {
                        state.saw_stream_text = true;
                        if !state.is_structured_shot {
                            sink.push(TurnFrame::Text {
                                delta: delta.text.clone(),
                            })?;
                        }
                    }
                    ContentDelta::Thinking(delta) if !delta.thinking.is_empty() => {
                        state.saw_stream_thought = true;
                        sink.push(TurnFrame::Thought {
                            delta: delta.thinking.clone(),
                        })?;
                    }
                    _ => {}
                },
                StreamEvent::Error(err) => {
                    let error_type = err
                        .error
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    if error_type == "authentication_error" {
                        return Err(host_auth_unavailable());
                    }
                    let message = err
                        .error
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let raw = match (error_type.is_empty(), message.is_empty()) {
                        (false, false) => format!("{error_type} {message}"),
                        (false, true) => error_type.to_owned(),
                        (true, false) => message.to_owned(),
                        (true, true) => String::new(),
                    };
                    return Err(upstream_refusal_for(
                        claude_error_code(error_type, None).unwrap_or(Refusal::ProtocolError),
                        Refusal::ProtocolError,
                        "claude protocol failed",
                        &raw,
                    ));
                }
                _ => {}
            }
            Ok(ProcessAction::Continue)
        }
        ClaudeOutput::Assistant(message) => {
            if matches!(
                message.error,
                Some(AssistantErrorKind::AuthenticationFailed)
            ) {
                return Err(host_auth_unavailable());
            }
            if let Some(reported) = &message.message.usage {
                let usage = Usage {
                    input_tokens: u64::from(reported.input_tokens),
                    output_tokens: u64::from(reported.output_tokens),
                    cache_read_tokens: (reported.cache_read_input_tokens > 0)
                        .then(|| u64::from(reported.cache_read_input_tokens)),
                    cache_write_tokens: (reported.cache_creation_input_tokens > 0)
                        .then(|| u64::from(reported.cache_creation_input_tokens)),
                    reasoning_tokens: None,
                    cost_usd: None,
                    context_window_used: None,
                    context_window_size: None,
                };
                state.usage = Some(usage);
                sink.push(TurnFrame::Usage {
                    usage: UsageFrame::from(usage),
                })?;
            }
            for block in &message.message.content {
                match block {
                    ContentBlock::Text(text)
                        if !text.text.is_empty()
                            && !state.saw_stream_text
                            && !state.is_structured_shot =>
                    {
                        sink.push(TurnFrame::Text {
                            delta: text.text.clone(),
                        })?;
                    }
                    ContentBlock::Thinking(thinking)
                        if !thinking.thinking.is_empty() && !state.saw_stream_thought =>
                    {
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
                    ContentBlock::McpToolUse(tool) => sink.push(TurnFrame::ToolCall {
                        id: tool.id.clone(),
                        name: tool.name.clone(),
                        input: tool.input.clone(),
                    })?,
                    ContentBlock::McpToolResult(result) => {
                        sink.push(mcp_tool_result_frame(result))?;
                    }
                    _ => {}
                }
            }
            Ok(ProcessAction::Continue)
        }
        ClaudeOutput::User(message) => {
            for block in &message.message.content {
                match block {
                    ContentBlock::ToolResult(result) => {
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
                            status: Some(if result.is_error == Some(true) {
                                ToolCallStatus::Failed
                            } else {
                                ToolCallStatus::Completed
                            }),
                            is_error: result.is_error,
                            exit_code: None,
                            diff: None,
                        })?;
                    }
                    ContentBlock::McpToolResult(result) => {
                        sink.push(mcp_tool_result_frame(result))?;
                    }
                    _ => {}
                }
            }
            Ok(ProcessAction::Continue)
        }
        ClaudeOutput::ControlRequest(req) => match req.request {
            ControlRequestPayload::CanUseTool(perm_req) => {
                if perm_req.non_blocking == Some(true) {
                    return Ok(ProcessAction::Continue);
                }
                Ok(ProcessAction::RespondControl(permission_response(
                    &perm_req,
                    &req.request_id,
                    permission_mode,
                )))
            }
            _ => Ok(ProcessAction::Continue),
        },
        ClaudeOutput::AuthStatus(status) => {
            if status.error.is_some() {
                Err(host_auth_unavailable())
            } else {
                Ok(ProcessAction::Continue)
            }
        }
        ClaudeOutput::Result(result) => {
            apply_result_usage(&mut state.usage, &result);
            if !result.is_error && matches!(result.subtype, ResultSubtype::Success) {
                if state.is_structured_shot {
                    let Some(value) = result.structured_output else {
                        return Err(Refused {
                            code: Refusal::ProtocolError,
                            message: "claude structured output missing".to_owned(),
                            source: None,
                            prompt_dispatched: false,
                        }
                        .with_stage(FailureStage::Stream));
                    };
                    sink.push(TurnFrame::Text {
                        delta: value.to_string(),
                    })?;
                }
                Ok(ProcessAction::Done(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: state.usage,
                }))
            } else if matches!(result.subtype, ResultSubtype::ErrorMaxTurns) {
                if state.is_structured_shot {
                    let Some(value) = result.structured_output else {
                        return Err(Refused {
                            code: Refusal::ProtocolError,
                            message: "claude structured output missing after max turns".to_owned(),
                            source: None,
                            prompt_dispatched: false,
                        }
                        .with_stage(FailureStage::Stream));
                    };
                    sink.push(TurnFrame::Text {
                        delta: value.to_string(),
                    })?;
                }
                Ok(ProcessAction::Done(TurnOutcome {
                    stop: StopReason::MaxTurns,
                    usage: state.usage,
                }))
            } else if is_result_auth_error(&result) {
                Err(host_auth_unavailable())
            } else if matches!(
                result.subtype,
                ResultSubtype::ErrorMaxStructuredOutputRetries
            ) {
                Err(Refused {
                    code: Refusal::ProtocolError,
                    message: "claude structured output retry limit exceeded".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::Stream))
            } else {
                let raw = claude_result_error_text(&result);
                let structured = claude_error_code(
                    result.api_error_type.as_deref().unwrap_or(""),
                    result.api_error_status,
                );
                Err(upstream_refusal_for(
                    structured.unwrap_or(Refusal::ProtocolError),
                    Refusal::ProtocolError,
                    "claude protocol failed",
                    &raw,
                )
                .with_stage(FailureStage::Stream))
            }
        }
        ClaudeOutput::Error(error) => {
            if error.is_authentication_error() {
                Err(host_auth_unavailable())
            } else {
                let raw = format!(
                    "{} {}",
                    error.error.error_type.as_str(),
                    error.error.message
                );
                Err(upstream_refusal_for(
                    claude_error_code(error.error.error_type.as_str(), None)
                        .unwrap_or(Refusal::ProtocolError),
                    Refusal::ProtocolError,
                    "claude protocol failed",
                    &raw,
                )
                .with_stage(FailureStage::Stream))
            }
        }
        _ => Ok(ProcessAction::Continue),
    }
}

#[derive(Clone, Copy)]
struct TurnConfig {
    permission_mode: PermissionMode,
    is_structured_shot: bool,
}

fn claude_approval_request(request: &ToolPermissionRequest, request_id: &str) -> ApprovalRequest {
    let kind = match request.tool_name.as_str() {
        "Bash" => ApprovalKind::CommandExecution,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => ApprovalKind::FileChange,
        _ => ApprovalKind::ToolCall,
    };
    let title = format!("Claude tool permission: {}", request.tool_name);
    ApprovalRequest::new(request_id.to_owned(), kind, title)
        .with_detail(Some(serde_json::json!({
            "toolName": request.tool_name,
            "input": request.input,
            "toolUseId": request.tool_use_id,
        })))
        .with_options(vec![
            ApprovalOption::new("allow-once", "Allow once", ApprovalDecision::AllowOnce),
            ApprovalOption::new(
                "allow-always",
                "Allow always",
                ApprovalDecision::AllowAlways,
            ),
            ApprovalOption::new("deny-once", "Deny once", ApprovalDecision::DenyOnce),
            ApprovalOption::new("deny-always", "Deny always", ApprovalDecision::DenyAlways),
        ])
}

async fn interactive_permission_response(
    request: &ToolPermissionRequest,
    request_id: &str,
    handler: Option<&dyn ApprovalHandler>,
) -> ControlResponse {
    let Some(handler) = handler else {
        return request.deny("denied by session permission policy", request_id);
    };
    match handler
        .approve(claude_approval_request(request, request_id))
        .await
    {
        Ok(ApprovalDecision::AllowOnce) => request.allow(request_id),
        Ok(ApprovalDecision::AllowAlways) => request
            .allow_and_remember_suggestion(request_id)
            .unwrap_or_else(|| request.allow(request_id)),
        Ok(ApprovalDecision::Cancel) => {
            request.deny_and_stop("cancelled by approval handler", request_id)
        }
        Ok(_) => request.deny("denied by approval handler", request_id),
        Err(_) => request.deny("denied by session permission policy", request_id),
    }
}

async fn wait_flag(flag: &AtomicBool, notify: &Notify) {
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if flag.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }
}

async fn send_control_response_bounded(
    client: &mut AsyncClient,
    response: ControlResponse,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    closed: &AtomicBool,
    close_notify: &Notify,
) -> Option<StreamPhase> {
    let send = client.send_control_response(response);
    tokio::pin!(send);
    tokio::select! {
        biased;
        () = wait_flag(closed, close_notify) => Some(StreamPhase::Closed),
        () = wait_flag(cancel_requested, cancel_notify) => Some(StreamPhase::Cancelled),
        result = tokio::time::timeout(CONTROL_RESPONSE_BUDGET, &mut send) => match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(StreamPhase::Done(Err(
                sdk_error(error).with_default_stage(FailureStage::Stream)
            ))),
            Err(_) => Some(StreamPhase::Done(Err(
                Refused::from(Refusal::Timeout).with_stage(FailureStage::Stream)
            ))),
        },
    }
}

#[allow(clippy::too_many_arguments)]
async fn drain_stream(
    client: &mut AsyncClient,
    config: TurnConfig,
    sink: &mut dyn FrameSink,
    cancel_requested: &AtomicBool,
    cancel_notify: &Notify,
    closed: &AtomicBool,
    close_notify: &Notify,
    session_id: &StdMutex<Option<String>>,
    approval_handler: Option<&dyn ApprovalHandler>,
) -> StreamPhase {
    let mut state = TurnState {
        is_structured_shot: config.is_structured_shot,
        ..TurnState::default()
    };
    loop {
        if closed.load(Ordering::Acquire) {
            return StreamPhase::Closed;
        }
        if cancel_requested.load(Ordering::Acquire) {
            return StreamPhase::Cancelled;
        }
        let next = tokio::select! {
            biased;
            () = wait_flag(closed, close_notify) => return StreamPhase::Closed,
            () = wait_flag(cancel_requested, cancel_notify) => return StreamPhase::Cancelled,
            next = client.receive() => next,
        };
        match next {
            Ok(output) => {
                if let Some(id) = output.session_id()
                    && crate::acp_agent::validate_resume(id).is_ok()
                    && let Ok(mut slot) = session_id.lock()
                {
                    *slot = Some(id.to_owned());
                }
                if let ClaudeOutput::ControlRequest(req) = &output
                    && let ControlRequestPayload::CanUseTool(perm_req) = &req.request
                    && config.permission_mode == PermissionMode::Interactive
                {
                    if perm_req.non_blocking == Some(true) {
                        continue;
                    }
                    let response = tokio::select! {
                        biased;
                        () = wait_flag(closed, close_notify) => return StreamPhase::Closed,
                        () = wait_flag(cancel_requested, cancel_notify) => return StreamPhase::Cancelled,
                        response = interactive_permission_response(
                            perm_req,
                            &req.request_id,
                            approval_handler,
                        ) => response,
                    };
                    if let Some(phase) = send_control_response_bounded(
                        client,
                        response,
                        cancel_requested,
                        cancel_notify,
                        closed,
                        close_notify,
                    )
                    .await
                    {
                        return phase;
                    }
                    continue;
                }
                match process_output(output, config.permission_mode, sink, &mut state) {
                    Ok(ProcessAction::Done(outcome)) => return StreamPhase::Done(Ok(outcome)),
                    Ok(ProcessAction::Continue) => {}
                    Ok(ProcessAction::RespondControl(response)) => {
                        if let Some(phase) = send_control_response_bounded(
                            client,
                            response,
                            cancel_requested,
                            cancel_notify,
                            closed,
                            close_notify,
                        )
                        .await
                        {
                            return phase;
                        }
                    }
                    Err(error) => return StreamPhase::Done(Err(error)),
                }
            }
            Err(error) => {
                return StreamPhase::Done(Err(
                    sdk_error(error).with_default_stage(FailureStage::Stream)
                ));
            }
        }
    }
}

async fn drain_until_result(
    client: &mut AsyncClient,
    closed: &AtomicBool,
    close_notify: &Notify,
) -> Result<(), Refused> {
    loop {
        if closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let next = tokio::select! {
            biased;
            () = wait_flag(closed, close_notify) => return Ok(()),
            next = client.receive() => next,
        };
        match next {
            Ok(ClaudeOutput::Result(_)) => return Ok(()),
            Ok(ClaudeOutput::ControlRequest(req)) => {
                if let ControlRequestPayload::CanUseTool(perm_req) = req.request
                    && perm_req.non_blocking != Some(true)
                {
                    let response =
                        permission_response(&perm_req, &req.request_id, PermissionMode::DenyAll);
                    let send = client.send_control_response(response);
                    tokio::pin!(send);
                    tokio::select! {
                        biased;
                        () = wait_flag(closed, close_notify) => return Ok(()),
                        result = &mut send => result.map_err(sdk_error)?,
                    }
                }
            }
            Ok(_) => {}
            Err(error) => return Err(sdk_error(error)),
        }
    }
}

async fn reclaim_tree(
    tree: TreeGuard,
    reason: ReclaimReason,
    abort: AbortObservation,
    budget: ReclaimBudget,
) -> ReclaimProof {
    tree.reclaim(ReclaimRequest {
        reason,
        abort,
        budget,
    })
    .await
}

fn reclaim_reason_for(error: &Refused) -> ReclaimReason {
    match error.code {
        Refusal::Timeout => ReclaimReason::Timeout,
        Refusal::Cancelled => ReclaimReason::Cancelled,
        _ => ReclaimReason::Shutdown,
    }
}

fn reclaim_abort_for(error: &Refused) -> AbortObservation {
    match error.code {
        Refusal::Cancelled | Refusal::Timeout => AbortObservation::Requested,
        _ => AbortObservation::NotRequested,
    }
}

async fn probe_protocol_evidence(client: &mut AsyncClient) -> Result<(), Refused> {
    loop {
        match client.receive().await {
            Ok(ClaudeOutput::System(message)) if message.is_init() => return Ok(()),
            Ok(ClaudeOutput::AuthStatus(status)) if status.error.is_some() => {
                return Err(host_auth_unavailable());
            }
            Ok(ClaudeOutput::Error(error)) if error.is_authentication_error() => {
                return Err(host_auth_unavailable());
            }
            Ok(ClaudeOutput::Assistant(message))
                if matches!(
                    message.error,
                    Some(AssistantErrorKind::AuthenticationFailed)
                ) =>
            {
                return Err(host_auth_unavailable());
            }
            Ok(_) => {}
            Err(ClaudeError::ConnectionClosed) => {
                return Err(
                    Refused::from(Refusal::CapabilityUnproven).with_stage(FailureStage::Initialize)
                );
            }
            Err(error) => return Err(sdk_error(error).with_default_stage(FailureStage::Initialize)),
        }
    }
}

pub(crate) fn sdk_error(error: ClaudeError) -> Refused {
    match &error {
        ClaudeError::BinaryNotFound { .. } => Refused {
            code: Refusal::NotInstalled,
            message: "claude runtime is not installed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        ClaudeError::Timeout => Refused {
            code: Refusal::Timeout,
            message: "claude protocol deadline elapsed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        ClaudeError::Protocol(message) | ClaudeError::Unknown(message) => {
            upstream_refusal(Refusal::ProtocolError, "claude protocol failed", message)
        }
        _ => Refused {
            code: Refusal::ProtocolError,
            message: "claude protocol failed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
    }
}

fn lock_pending<T>(slot: &StdMutex<Option<T>>) -> std::sync::MutexGuard<'_, Option<T>> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A resident supervised Claude CLI session.
#[non_exhaustive]
pub struct ClaudeSession {
    // Declaration order is drop order: tree/pending_tree must drop before
    // client/pending_client.
    tree: AsyncMutex<Option<TreeGuard>>,
    pending_tree: StdMutex<Option<TreeGuard>>,
    client: AsyncMutex<Option<AsyncClient>>,
    pending_client: StdMutex<Option<AsyncClient>>,
    mcp_config_guard: AsyncMutex<Option<McpConfigGuard>>,
    profile: SessionProfile,
    runtime: RuntimeHandle,
    registry: RuntimeRegistry,
    permission_mode: PermissionMode,
    approval_handler: Option<Arc<dyn ApprovalHandler>>,
    executable: PathBuf,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    model: Option<String>,
    effort: Option<EffortLevel>,
    handle: SessionHandle,
    capabilities: Capabilities,
    session_id: StdMutex<Option<String>>,
    closed: AtomicBool,
    active_turn: AtomicBool,
    cancel_requested: AtomicBool,
    prompt_dispatched: AtomicBool,
    cancel_complete: AsyncMutex<Option<std::result::Result<(), Refused>>>,
    turning: AsyncMutex<()>,
    cancel_notify: Arc<Notify>,
    cancel_done: Notify,
    close_notify: Arc<Notify>,
    reclaim: Arc<ReclaimCoordinator>,
    #[cfg(all(test, unix))]
    reclaim_barrier: StdMutex<Option<Arc<Notify>>>,
}

impl ClaudeSession {
    /// Returns the final reclaim proof after [`Session::close`] or a failed turn.
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.reclaim.proof()
    }

    fn start_tree_reclaim(
        &self,
        tree: TreeGuard,
        client: Option<AsyncClient>,
        reason: ReclaimReason,
        abort: AbortObservation,
    ) {
        #[cfg(all(test, unix))]
        let barrier = self.reclaim_barrier();
        let budget = self.reclaim.budget();
        self.reclaim.claim(async move {
            #[cfg(all(test, unix))]
            if let Some(barrier) = barrier {
                barrier.notified().await;
            }
            let proof = reclaim_tree(tree, reason, abort, budget).await;
            // The client must outlive its tree reclaim.
            drop(client);
            proof
        });
    }

    #[cfg(all(test, unix))]
    fn set_reclaim_barrier(&self, barrier: Arc<Notify>) {
        *self
            .reclaim_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(barrier);
    }

    #[cfg(all(test, unix))]
    fn reclaim_barrier(&self) -> Option<Arc<Notify>> {
        self.reclaim_barrier
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn take_client_for_reclaim(&self) -> Option<AsyncClient> {
        // Never block indefinitely on `self.client` before starting tree
        // reclaim: if an in-flight turn holds the client guard (for example on
        // a wedged pipe), reclaiming the tree first unblocks it while the turn
        // keeps the SDK client alive until drop.
        match self.client.try_lock() {
            Ok(mut guard) => guard
                .take()
                .or_else(|| lock_pending(&self.pending_client).take()),
            Err(_) => lock_pending(&self.pending_client).take(),
        }
    }

    async fn run_turn(
        &self,
        prompt: ClaudePrompt,
        is_structured_shot: bool,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let mut client_guard = self.client.lock().await;
        let Some(client) = client_guard.as_mut() else {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        };
        let closed = match prompt {
            ClaudePrompt::Text(prompt) => {
                if self.closed.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::HandleClosed)
                        .with_stage(FailureStage::PromptDispatch));
                }
                let dispatched = &self.prompt_dispatched;
                let query = async {
                    dispatched.store(true, Ordering::Release);
                    client.query_stream(&prompt).await
                };
                tokio::pin!(query);
                tokio::select! {
                    biased;
                    () = wait_flag(&self.closed, &self.close_notify) => true,
                    result = &mut query => {
                        result
                            .map_err(|error| {
                                sdk_error(error)
                                    .with_stage(FailureStage::PromptDispatch)
                                    .with_prompt_dispatched(true)
                            })?;
                        false
                    }
                }
            }
            ClaudePrompt::Blocks(blocks) => {
                let input = claude_input(blocks)?;
                if self.closed.load(Ordering::Acquire) {
                    return Err(Refused::from(Refusal::HandleClosed)
                        .with_stage(FailureStage::PromptDispatch));
                }
                let dispatched = &self.prompt_dispatched;
                let send = async {
                    dispatched.store(true, Ordering::Release);
                    client.send(&input).await.map_err(|error| {
                        sdk_error(error)
                            .with_stage(FailureStage::PromptDispatch)
                            .with_prompt_dispatched(true)
                    })
                };
                tokio::pin!(send);
                tokio::select! {
                    biased;
                    () = wait_flag(&self.closed, &self.close_notify) => true,
                    result = &mut send => {
                        result?;
                        false
                    }
                }
            }
        };
        if closed {
            return Ok(cancelled_outcome());
        }
        let phase = drain_stream(
            client,
            TurnConfig {
                permission_mode: self.permission_mode,
                is_structured_shot,
            },
            sink,
            &self.cancel_requested,
            &self.cancel_notify,
            &self.closed,
            &self.close_notify,
            &self.session_id,
            self.approval_handler.as_deref(),
        )
        .await;
        match phase {
            StreamPhase::Done(result) => result.map_err(|error| {
                error
                    .with_prompt_dispatched(true)
                    .with_default_stage(FailureStage::Stream)
            }),
            StreamPhase::Closed => Ok(cancelled_outcome()),
            StreamPhase::Cancelled => {
                if self.closed.load(Ordering::Acquire) {
                    return Ok(cancelled_outcome());
                }
                let interrupted = tokio::time::timeout(CANCEL_DRAIN_BUDGET, async {
                    client
                        .interrupt()
                        .await
                        .map_err(|error| sdk_error(error).with_prompt_dispatched(true))?;
                    drain_until_result(client, &self.closed, &self.close_notify)
                        .await
                        .map_err(|error| error.with_prompt_dispatched(true))
                })
                .await;
                match interrupted {
                    Ok(Ok(())) => Ok(cancelled_outcome()),
                    Err(_) => {
                        self.closed.store(true, Ordering::Release);
                        self.close_notify.notify_waiters();
                        Err(Refused::from(Refusal::Timeout)
                            .with_stage(FailureStage::Cancel)
                            .with_prompt_dispatched(true))
                    }
                    Ok(Err(error)) => Err(error
                        .with_default_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(true)),
                }
            }
        }
    }

    async fn reclaim_active(
        &self,
        reason: ReclaimReason,
        abort: AbortObservation,
    ) -> Option<ReclaimProof> {
        if let Some(proof) = self.reclaim.proof() {
            return Some(proof);
        }
        let started = {
            let mut tree_guard = self.tree.lock().await;
            if self.reclaim.claimed() || self.reclaim.proof().is_some() {
                true
            } else if let Some(tree) = tree_guard.take() {
                let client = self.take_client_for_reclaim();
                self.start_tree_reclaim(tree, client, reason, abort);
                true
            } else {
                false
            }
        };
        if !started {
            return None;
        }
        let proof = self.reclaim.wait().await;
        if let Ok(mut guard) = self.client.try_lock() {
            let _ = guard.take();
        }
        let _ = lock_pending(&self.pending_client).take();
        Some(proof)
    }
}

struct TurnDropGuard<'a> {
    session: &'a ClaudeSession,
    armed: bool,
}

impl Drop for TurnDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // An unpublished spawned tree stays in `pending_tree` so `close()` can
        // reclaim and observe it instead of synthesizing a clean proof.
        let session = self.session;
        session.closed.store(true, Ordering::Release);
        session.active_turn.store(false, Ordering::Release);
        session.cancel_requested.store(false, Ordering::Release);
        session.cancel_notify.notify_one();
        session.cancel_done.notify_waiters();
        session.close_notify.notify_waiters();
    }
}

enum ClaudePrompt {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

async fn claude_content_blocks(
    content: Vec<crate::ContentBlock>,
) -> Result<Vec<ContentBlock>, Refused> {
    let mut blocks = Vec::with_capacity(content.len());
    for block in content {
        let mapped = match block {
            crate::ContentBlock::Text { text } => ContentBlock::Text(TextBlock {
                text,
                citations: Vec::new(),
            }),
            crate::ContentBlock::ImageBase64 { media_type, data } => {
                claude_image_block(data, &media_type)?
            }
            crate::ContentBlock::ImagePath { path } => {
                let (media_type, data) = crate::contracts::load_image_block_async(&path).await?;
                claude_image_block(data, &media_type)?
            }
            crate::ContentBlock::FileRef { .. } => {
                return Err(Refused::new(
                    Refusal::Unsupported,
                    "claude input does not accept file references",
                )
                .with_stage(FailureStage::PromptDispatch));
            }
        };
        blocks.push(mapped);
    }
    Ok(blocks)
}

fn claude_image_block(data: String, media_type: &str) -> Result<ContentBlock, Refused> {
    let parsed = MediaType::from(media_type);
    if matches!(parsed, MediaType::Unknown(_)) {
        return Err(Refused::new(
            Refusal::Unsupported,
            "claude image media type is not supported",
        )
        .with_stage(FailureStage::PromptDispatch));
    }
    Ok(ContentBlock::Image(ImageBlock {
        source: ImageSource {
            source_type: ImageSourceType::Base64,
            media_type: parsed,
            data,
        },
    }))
}

fn claude_input(blocks: Vec<ContentBlock>) -> Result<ClaudeInput, Refused> {
    let content = serde_json::to_value(&blocks).map_err(|_| {
        Refused::new(Refusal::InvalidInput, "claude content blocks are invalid")
            .with_stage(FailureStage::PromptDispatch)
    })?;
    serde_json::from_value(serde_json::json!({
        "type": "user",
        "message": {"role": "user", "content": content},
    }))
    .map_err(|_| {
        Refused::new(Refusal::InvalidInput, "claude content blocks are invalid")
            .with_stage(FailureStage::PromptDispatch)
    })
}

#[async_trait]
impl Session for ClaudeSession {
    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn resume_token(&self) -> Option<String> {
        self.session_id
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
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
        let (prompt, schema_json, instructions) = match (self.profile, request) {
            (SessionProfile::Agentic, TurnRequest::Agentic { prompt }) => {
                (ClaudePrompt::Text(prompt), None, None)
            }
            (SessionProfile::Agentic, TurnRequest::Multimodal { content }) => {
                let blocks = claude_content_blocks(content)
                    .await
                    .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))?;
                (ClaudePrompt::Blocks(blocks), None, None)
            }
            (SessionProfile::StructuredShot, TurnRequest::StructuredShot(task)) => {
                let schema_json = serde_json::to_string(&task.output_schema).map_err(|_| {
                    Refused {
                        code: Refusal::InvalidInput,
                        message: "claude output schema must be valid JSON".to_owned(),
                        source: None,
                        prompt_dispatched: false,
                    }
                    .with_stage(FailureStage::PromptDispatch)
                })?;
                (
                    ClaudePrompt::Text(task.prompt),
                    Some(schema_json),
                    task.instructions,
                )
            }
            _ => {
                return Err(
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch)
                );
            }
        };
        let is_structured_shot = schema_json.is_some();
        let mut drop_guard = TurnDropGuard {
            session: self,
            armed: true,
        };
        if let Some(schema_json) = schema_json.as_deref() {
            // Each StructuredShot round owns its own tree and reclaim proof.
            let tree_guard = self.tree.lock().await;
            if self.closed.load(Ordering::Acquire) {
                drop(tree_guard);
                drop_guard.armed = false;
                return Err(
                    Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
                );
            }
            if let Err(error) = self.registry.revalidate(&self.runtime) {
                drop(tree_guard);
                drop_guard.armed = false;
                return Err(error.with_default_stage(FailureStage::PromptDispatch));
            }
            if let Some(proof) = self.reclaim.proof()
                && ensure_reclaimed(&proof).is_err()
            {
                self.closed.store(true, Ordering::Release);
                self.close_notify.notify_waiters();
                drop(tree_guard);
                drop_guard.armed = false;
                return Err(
                    Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
                );
            }
            self.reclaim.reset();
            drop(tree_guard);
            let connected = match spawn_connected(
                LaunchConfig {
                    executable: &self.executable,
                    cwd: &self.cwd,
                    resume: None,
                    model: self.model.as_deref(),
                    effort: self.effort.as_ref(),
                    mcp_config_path: None,
                    mcp_config_guard: None,
                    json_schema: Some(schema_json),
                    system_prompt: instructions.as_deref(),
                    max_turns: None,
                    env: &self.env,
                    enable_permission_routing: true,
                    enable_partial_messages: true,
                },
                Some(&self.pending_tree),
                Some(&self.pending_client),
                Some(&self.reclaim),
            )
            .await
            {
                Ok(connected) => connected,
                Err(error) => {
                    if matches!(
                        error.code,
                        Refusal::DescendantsAlive | Refusal::ReclaimUnverified
                    ) {
                        self.closed.store(true, Ordering::Release);
                        self.close_notify.notify_waiters();
                    }
                    drop_guard.armed = false;
                    return Err(error);
                }
            };
            let Connected { client, tree, .. } = connected;
            *lock_pending(&self.pending_tree) = Some(tree);
            *lock_pending(&self.pending_client) = Some(client);
            // close() may have run while spawn_connected was in flight; do not
            // publish a live tree/client after it, and reclaim the new tree
            // while holding the tree lock so close cannot return ahead of us.
            let mut tree_guard = self.tree.lock().await;
            if self.closed.load(Ordering::Acquire) {
                let pending_tree = lock_pending(&self.pending_tree).take();
                let started = if self.reclaim.claimed() || self.reclaim.proof().is_some() {
                    true
                } else if let Some(tree) = pending_tree {
                    let client = self.take_client_for_reclaim();
                    self.start_tree_reclaim(
                        tree,
                        client,
                        ReclaimReason::Cancelled,
                        AbortObservation::Requested,
                    );
                    true
                } else {
                    false
                };
                drop(tree_guard);
                drop_guard.armed = false;
                if started {
                    let proof = self.reclaim.wait().await;
                    if let Ok(mut guard) = self.client.try_lock() {
                        let _ = guard.take();
                    }
                    let _ = lock_pending(&self.pending_client).take();
                    ensure_reclaimed(proof)?;
                }
                return Err(
                    Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
                );
            }
            let pending_client = lock_pending(&self.pending_client).take();
            *self.client.lock().await = pending_client;
            *tree_guard = lock_pending(&self.pending_tree).take();
        }
        self.cancel_requested.store(false, Ordering::Release);
        *self.cancel_complete.lock().await = None;
        self.active_turn.store(true, Ordering::Release);
        let result = self.run_turn(prompt, is_structured_shot, sink).await;
        let was_cancelled = self.cancel_requested.load(Ordering::Acquire);
        match result {
            Ok(outcome) => {
                let reclaim_result = if is_structured_shot {
                    let abort = if was_cancelled {
                        AbortObservation::Requested
                    } else {
                        AbortObservation::NotRequested
                    };
                    let reason = if was_cancelled {
                        ReclaimReason::Cancelled
                    } else {
                        ReclaimReason::Shutdown
                    };
                    match self.reclaim_active(reason, abort).await {
                        Some(proof) => ensure_reclaimed(proof),
                        None => Ok(()),
                    }
                } else {
                    Ok(())
                };
                if reclaim_result.is_err() {
                    // Retain the failed proof and close the session so a later
                    // turn cannot reset the coordinator and spawn over live
                    // descendants, and close() reports the real failure.
                    self.closed.store(true, Ordering::Release);
                    self.close_notify.notify_waiters();
                }
                let cancel_result = if let Err(reclaim) = &reclaim_result {
                    Err(Refused::from(reclaim.code)
                        .with_stage(FailureStage::Reclaim)
                        .with_prompt_dispatched(true))
                } else if was_cancelled && outcome.stop != StopReason::Cancelled {
                    Err(Refused::from(Refusal::InvalidInput)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(true))
                } else {
                    Ok(())
                };
                *self.cancel_complete.lock().await = Some(cancel_result);
                self.active_turn.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                self.cancel_done.notify_waiters();
                drop_guard.armed = false;
                reclaim_result?;
                Ok(outcome)
            }
            Err(error) => {
                self.closed.store(true, Ordering::Release);
                self.close_notify.notify_one();
                let proof = self
                    .reclaim_active(reclaim_reason_for(&error), reclaim_abort_for(&error))
                    .await;
                let _ = self.mcp_config_guard.lock().await.take();
                let result = match proof {
                    Some(proof) => ensure_reclaimed(proof),
                    None => Ok(()),
                };
                let cancel_code = match &result {
                    Ok(()) => error.code,
                    Err(reclaim) => reclaim.code,
                };
                let cancel_result = Err(Refused::from(cancel_code)
                    .with_prompt_dispatched(error.prompt_dispatched)
                    .with_observed_codes(&error)
                    .with_stage(FailureStage::Cancel));
                *self.cancel_complete.lock().await = Some(cancel_result);
                self.active_turn.store(false, Ordering::Release);
                self.cancel_requested.store(false, Ordering::Release);
                self.cancel_done.notify_waiters();
                drop_guard.armed = false;
                if let Err(reclaim) = result {
                    return Err(reclaim
                        .with_stage(FailureStage::Reclaim)
                        .with_prompt_dispatched(error.prompt_dispatched));
                }
                Err(error)
            }
        }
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
        self.cancel_notify.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.cancel_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let stored = {
                let guard = self.cancel_complete.lock().await;
                guard.as_ref().map(|result| match result {
                    Ok(()) => Ok(()),
                    Err(error) => Err(Refused::new(error.code, error.message.clone())
                        .with_prompt_dispatched(error.prompt_dispatched)
                        .with_observed_codes(error)
                        .with_stage(FailureStage::Cancel)),
                })
            };
            if let Some(result) = stored {
                return result;
            }
            if !self.active_turn.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::HandleClosed)
                    .with_stage(FailureStage::Cancel)
                    .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire)));
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refused::from(Refusal::Timeout)
                    .with_stage(FailureStage::Cancel)
                    .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire)));
            }
            let _ = tokio::time::timeout(remaining, notified).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        let active = self.active_turn.load(Ordering::Acquire);
        self.closed.store(true, Ordering::Release);
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_one();
        self.close_notify.notify_waiters();
        let turning = tokio::time::timeout(CLOSE_LOCK_BUDGET, self.turning.lock())
            .await
            .ok();
        // A StructuredShot round may reset the coordinator and spawn a new
        // tree, so its cached proof is only trustworthy once `turning` is ours.
        let round_in_flight = self.profile == SessionProfile::StructuredShot && turning.is_none();
        if !round_in_flight && let Some(proof) = self.reclaim.proof() {
            ensure_reclaimed(&proof)?;
            return Ok(proof);
        }
        {
            let mut tree_guard = self.tree.lock().await;
            if !self.reclaim.claimed() && self.reclaim.proof().is_none() {
                let tree = match tree_guard.take() {
                    Some(tree) => Some(tree),
                    None if turning.is_some() => lock_pending(&self.pending_tree).take(),
                    None => None,
                };
                let abort = if active {
                    AbortObservation::Requested
                } else {
                    AbortObservation::NotRequested
                };
                let reason = if active {
                    ReclaimReason::Cancelled
                } else {
                    ReclaimReason::Shutdown
                };
                if let Some(tree) = tree {
                    let client = self.take_client_for_reclaim();
                    self.start_tree_reclaim(tree, client, reason, abort);
                } else if turning.is_some() {
                    // The turning lock was acquired, so no tree was ever spawned
                    // and no turn is in flight: synthesize the never-spawned proof once.
                    self.reclaim.claim(async move {
                        ReclaimProof {
                            pgid: None,
                            reason,
                            leader_exit: LeaderExit::NotObserved,
                            tree_exit: TreeExit::Gone,
                            abort,
                            cleanup: Cleanup::NotNeeded,
                        }
                    });
                }
            }
        }
        if !self.reclaim.claimed() || round_in_flight {
            // A turn still holding `turning` may be inside a structured-shot
            // spawn that has not published its tree yet. Returning a synthetic
            // success here would hide a live process; fail honestly and let a
            // repeat close return the proof that turn caches after it wakes.
            return Err(Refused::from(Refusal::Timeout).with_stage(FailureStage::Reclaim));
        }
        let proof = self.reclaim.wait().await;
        if let Ok(mut guard) = self.client.try_lock() {
            let _ = guard.take();
        }
        let _ = lock_pending(&self.pending_client).take();
        let _ = self.mcp_config_guard.lock().await.take();
        ensure_reclaimed(proof.clone())?;
        Ok(proof)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn test_executable() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\tools\true.exe")
        } else {
            PathBuf::from("/bin/true")
        }
    }

    fn test_cwd() -> PathBuf {
        std::env::temp_dir()
    }
    #[cfg(unix)]
    use crate::VerifiedRuntime;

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
            LaunchConfig {
                executable: &verified.canonical,
                cwd: root.path(),
                resume: None,
                model: None,
                effort: None,
                mcp_config_path: Some(config_path),
                mcp_config_guard: Some(guard),
                json_schema: None,
                system_prompt: None,
                max_turns: None,
                env: &[],
                enable_permission_routing: true,
                enable_partial_messages: true,
            },
            None,
            None,
            None,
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
            .command(std::env::current_exe().expect("current exe"))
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

    #[cfg(unix)]
    fn fixture_client() -> AsyncClient {
        let child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sleep client");
        AsyncClient::new(child).expect("claude fixture client")
    }

    #[cfg(unix)]
    #[tokio::test(start_paused = true)]
    async fn close_leaves_client_drop_to_in_flight_turn_when_tree_is_owned() {
        let session = ClaudeSession {
            client: AsyncMutex::new(Some(fixture_client())),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::StructuredShot,
            runtime: RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable: test_executable(),
            cwd: test_cwd(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        let in_flight = session.turning.lock().await;
        let error = session
            .close()
            .await
            .expect_err("close must refuse while an in-flight turn owns the tree");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(
            session.client.lock().await.is_some(),
            "close must not drop the SDK client while the in-flight turn reclaims its tree"
        );
        drop(in_flight);
    }

    #[test]
    fn max_turns_result_returns_max_turns_stop_with_usage() {
        let mut sink = RecordingSink;
        let mut state = TurnState::default();
        let outcome = process_output(
            result_output("error_max_turns", true, 11, 7),
            PermissionMode::DenyAll,
            &mut sink,
            &mut state,
        )
        .expect("max turns is a completed outcome, not a refusal");
        assert!(matches!(
            outcome,
            ProcessAction::Done(TurnOutcome {
                stop: StopReason::MaxTurns,
                usage: Some(Usage {
                    input_tokens: 11,
                    output_tokens: 7,
                    ..
                }),
            })
        ));
    }

    #[cfg(unix)]
    const HANDSHAKE_THEN_HANG: &str = r#"#!/bin/sh
IFS= read -r line
id=$(printf '%s' "$line" | sed -E 's/.*"request_id":"([^"]+)".*/\1/')
printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s"}}\n' "$id"
exec sleep 15
"#;

    #[cfg(unix)]
    async fn fixture_session(script: &str) -> (tempfile::TempDir, Arc<ClaudeSession>) {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp root");
        let executable = root.path().join("claude-fixture");
        fs::write(&executable, script).expect("write executable");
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
        let connected = spawn_connected(
            LaunchConfig {
                executable: &verified.canonical,
                cwd: root.path(),
                resume: None,
                model: None,
                effort: None,
                mcp_config_path: None,
                mcp_config_guard: None,
                json_schema: None,
                system_prompt: None,
                max_turns: None,
                env: &[],
                enable_permission_routing: true,
                enable_partial_messages: true,
            },
            None,
            None,
            None,
        )
        .await
        .expect("connected fixture");
        let session = ClaudeSession {
            client: AsyncMutex::new(Some(connected.client)),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(Some(connected.tree)),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(connected.mcp_config_guard),
            profile: SessionProfile::Agentic,
            runtime: RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable: verified.canonical.clone(),
            cwd: root.path().to_path_buf(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        (root, Arc::new(session))
    }

    #[cfg(unix)]
    async fn structured_shot_session(script: &str) -> (tempfile::TempDir, Arc<ClaudeSession>) {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp root");
        let executable = root.path().join("claude-fixture");
        fs::write(&executable, script).expect("write executable");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("executable mode");
        let verified = VerifiedRuntime::verify(
            "claude".to_owned(),
            vec![crate::ProfileBinding {
                id: "structured".to_owned(),
                profiles: vec![SessionProfile::StructuredShot],
                transport: Transport::NativeSdk {
                    sdk: Sdk::Claude,
                    args: Vec::new(),
                },
            }],
            None,
            &executable,
        )
        .expect("verified fixture");
        let executable = verified.canonical.clone();
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let session = ClaudeSession {
            client: AsyncMutex::new(None),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::StructuredShot,
            runtime,
            registry,
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable,
            cwd: root.path().to_path_buf(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        (root, Arc::new(session))
    }

    #[tokio::test]
    async fn repeated_close_validates_cached_proof() {
        let invalid = ReclaimProof {
            pgid: Some(1),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "fixture".to_owned(),
            },
        };
        let session = ClaudeSession {
            client: AsyncMutex::new(None),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::Agentic,
            runtime: RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable: test_executable(),
            cwd: test_cwd(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(true),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: {
                let reclaim = ReclaimCoordinator::new();
                reclaim.claim(async move { invalid });
                reclaim
            },
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        let error = session
            .close()
            .await
            .expect_err("repeated close must validate the cached proof");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_preempts_blocked_query_stream_and_reclaims() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let turn_session = Arc::clone(&session);
        let turn = tokio::spawn(async move {
            let mut sink = RecordingSink;
            turn_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "x".repeat(1024 * 1024),
                    },
                    &mut sink,
                )
                .await
        });
        for _ in 0..500 {
            if session.active_turn.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(session.active_turn.load(Ordering::Acquire));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("close must preempt the blocked query stream")
            .expect("close must reclaim the tree");
        assert!(ensure_reclaimed(&proof).is_ok());
        let outcome = tokio::time::timeout(Duration::from_secs(2), turn)
            .await
            .expect("turn join")
            .expect("turn task")
            .expect("cancelled turn outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_reclaims_even_when_turning_lock_times_out() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let _held = session.turning.lock().await;
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("close must settle after turning timeout")
            .expect("close must reclaim after turning timeout");
        assert!(ensure_reclaimed(&proof).is_ok());
        assert!(proof.pgid.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn structured_shot_reconnect_after_close_publishes_nothing() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp root");
        let marker = root.path().join("handshake-started");
        let executable = root.path().join("claude-fixture");
        let script = format!(
            r#"#!/bin/sh
IFS= read -r line
printf 'started\n' > '{}'
sleep 0.3
id=$(printf '%s' "$line" | sed -E 's/.*"request_id":"([^"]+)".*/\1/')
printf '{{"type":"control_response","response":{{"subtype":"success","request_id":"%s"}}}}\n' "$id"
exec sleep 15
"#,
            marker.display()
        );
        fs::write(&executable, script).expect("write executable");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("executable mode");
        let verified = VerifiedRuntime::verify(
            "claude".to_owned(),
            vec![crate::ProfileBinding {
                id: "structured".to_owned(),
                profiles: vec![SessionProfile::StructuredShot],
                transport: Transport::NativeSdk {
                    sdk: Sdk::Claude,
                    args: Vec::new(),
                },
            }],
            None,
            &executable,
        )
        .expect("verified fixture");
        let executable = verified.canonical.clone();
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let session = Arc::new(ClaudeSession {
            client: AsyncMutex::new(None),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::StructuredShot,
            runtime,
            registry,
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable,
            cwd: root.path().to_path_buf(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        });
        let turn_session = Arc::clone(&session);
        let turn = tokio::spawn(async move {
            let mut sink = RecordingSink;
            turn_session
                .turn(
                    TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                        "hello",
                        serde_json::json!({"type": "object"}),
                    )),
                    &mut sink,
                )
                .await
        });
        for _ in 0..2000 {
            if marker.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(marker.exists(), "fixture handshake did not start");
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("close must settle")
            .expect("close must succeed");
        assert!(ensure_reclaimed(&proof).is_ok());
        let error = tokio::time::timeout(Duration::from_secs(8), turn)
            .await
            .expect("turn join")
            .expect("turn task")
            .expect_err("closed session must not publish a reconnection");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert!(session.client.lock().await.is_none());
        assert!(session.tree.lock().await.is_none());
    }

    #[tokio::test]
    async fn structured_shot_idle_close_is_reclaimed_not_needed() {
        let session = ClaudeSession {
            client: AsyncMutex::new(None),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::StructuredShot,
            runtime: RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable: test_executable(),
            cwd: test_cwd(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        let proof = session
            .close()
            .await
            .expect("idle structured shot close needs no cleanup");
        assert_eq!(proof.pgid, None);
        assert_eq!(proof.cleanup, Cleanup::NotNeeded);
        assert_eq!(proof.class(), crate::ReclaimClass::Reclaimed);
        let again = session.close().await.expect("repeat idle close");
        assert_eq!(again, proof);
    }

    #[tokio::test(start_paused = true)]
    async fn structured_shot_close_refuses_cached_proof_while_round_in_flight() {
        let session = ClaudeSession {
            client: AsyncMutex::new(None),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::StructuredShot,
            runtime: RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable: test_executable(),
            cwd: test_cwd(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        let cached = ReclaimProof {
            pgid: Some(7),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Done {
                escalated_to_kill: false,
            },
        };
        let proof = cached.clone();
        session.reclaim.claim(async move { proof });
        session.reclaim.wait().await;
        let in_flight = session.turning.lock().await;
        let error = session
            .close()
            .await
            .expect_err("close must not return a cached proof while a round holds turning");
        assert_eq!(error.code, Refusal::Timeout);
        drop(in_flight);
        let proof = session.close().await.expect("close after round settles");
        assert_eq!(proof, cached);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn structured_shot_turn_rechecks_closed_under_tree_lock_before_spawn() {
        let (root, session) =
            structured_shot_session("#!/bin/sh\ntouch spawn-marker\nexec sleep 15\n").await;
        let held_tree = session.tree.lock().await;
        let turn_session = Arc::clone(&session);
        let turn = tokio::spawn(async move {
            let mut sink = RecordingSink;
            turn_session
                .turn(
                    TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                        "hello",
                        serde_json::json!({"type": "object"}),
                    )),
                    &mut sink,
                )
                .await
        });
        for _ in 0..200 {
            if session.turning.try_lock().is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            session.turning.try_lock().is_err(),
            "turn must be waiting on the tree lock"
        );
        session.closed.store(true, Ordering::Release);
        drop(held_tree);
        let error = tokio::time::timeout(Duration::from_secs(2), turn)
            .await
            .expect("turn join")
            .expect("turn task")
            .expect_err("closed session must not spawn");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert!(
            !root.path().join("spawn-marker").exists(),
            "turn must re-check closed before spawning"
        );
        assert!(lock_pending(&session.pending_tree).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn close_refuses_synthetic_proof_while_turn_is_in_flight() {
        let session = ClaudeSession {
            client: AsyncMutex::new(None),
            pending_client: StdMutex::new(None),
            tree: AsyncMutex::new(None),
            pending_tree: StdMutex::new(None),
            mcp_config_guard: AsyncMutex::new(None),
            profile: SessionProfile::StructuredShot,
            runtime: RuntimeHandle::mint(),
            registry: RuntimeRegistry::new(),
            permission_mode: PermissionMode::DenyAll,
            approval_handler: None,
            executable: test_executable(),
            cwd: test_cwd(),
            model: None,
            effort: None,
            env: Vec::new(),
            handle: SessionHandle::mint(),
            capabilities: ClaudeDriver.declared(),
            session_id: StdMutex::new(None),
            closed: AtomicBool::new(false),
            active_turn: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            cancel_complete: AsyncMutex::new(None),
            turning: AsyncMutex::new(()),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Notify::new(),
            close_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            #[cfg(all(test, unix))]
            reclaim_barrier: StdMutex::new(None),
        };
        let in_flight = session.turning.lock().await;
        let error = session
            .close()
            .await
            .expect_err("close must not report synthetic success while a turn is in flight");
        assert_eq!(error.code, Refusal::Timeout);
        assert_eq!(session.reclaim_proof().await, None);
        drop(in_flight);

        let real = ReclaimProof {
            pgid: Some(42),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Done {
                escalated_to_kill: false,
            },
        };
        let cached = real.clone();
        session.reclaim.claim(async move { cached });
        session.reclaim.wait().await;
        let proof = session
            .close()
            .await
            .expect("repeat close must return the real cached proof");
        assert_eq!(proof, real);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_close_retry_converges_to_real_proof() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let barrier = Arc::new(Notify::new());
        session.set_reclaim_barrier(Arc::clone(&barrier));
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
        assert!(session.reclaim.claimed());
        assert_eq!(session.reclaim.proof(), None);
        barrier.notify_one();
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("retry close must settle")
            .expect("retry close must return the real proof");
        assert!(proof.pgid.is_some());
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
        assert_eq!(proof.reason, ReclaimReason::Shutdown);
        assert_eq!(proof.abort, AbortObservation::NotRequested);
        assert!(ensure_reclaimed(&proof).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn active_close_records_cancelled_reason_and_requested_abort() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        session.active_turn.store(true, Ordering::Release);
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("active close must settle")
            .expect("active close must reclaim");
        assert!(proof.pgid.is_some());
        assert_eq!(proof.reason, ReclaimReason::Cancelled);
        assert_eq!(proof.abort, AbortObservation::Requested);
        assert!(ensure_reclaimed(&proof).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_turn_future_closes_session_and_reclaims() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let mut sink = RecordingSink;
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
        let error = tokio::time::timeout(Duration::from_secs(1), session.cancel())
            .await
            .expect("cancel must settle after dropped turn")
            .expect_err("dropped turn must close the handle");
        assert_eq!(error.code, Refusal::HandleClosed);
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "again".to_owned(),
                },
                &mut sink,
            )
            .await
            .expect_err("closed handle must refuse another turn");
        assert_eq!(error.code, Refusal::HandleClosed);
        let proof = session.close().await.expect("close");
        assert!(ensure_reclaimed(&proof).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn structured_shot_dropped_turn_during_spawn_closes_session() {
        let (_root, session) = structured_shot_session("#!/bin/sh\nexec sleep 15\n").await;
        let mut sink = RecordingSink;
        {
            let turn = session.turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "hello",
                    serde_json::json!({"type": "object"}),
                )),
                &mut sink,
            );
            tokio::pin!(turn);
            tokio::select! {
                _ = &mut turn => panic!("turn must stay pending until dropped"),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(session.closed.load(Ordering::Acquire));
        assert!(!session.active_turn.load(Ordering::Acquire));
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        assert!(
            lock_pending(&session.pending_tree).is_some(),
            "dropped spawn must leave its tree tracked for close"
        );
        let error = session
            .turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "again",
                    serde_json::json!({"type": "object"}),
                )),
                &mut sink,
            )
            .await
            .expect_err("closed handle must refuse another turn");
        assert_eq!(error.code, Refusal::HandleClosed);
        let proof = session.close().await.expect("close");
        assert!(
            proof.pgid.is_some(),
            "close must observe a real tree reclaim, not a synthetic proof"
        );
        assert!(matches!(
            proof.tree_exit,
            TreeExit::Gone | TreeExit::ZombiesOnly
        ));
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
        assert!(ensure_reclaimed(&proof).is_ok());
        assert!(lock_pending(&session.pending_tree).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn structured_shot_dropped_turn_during_publish_closes_session() {
        const PUBLISH_HOLD_SCRIPT: &str = r#"#!/bin/sh
IFS= read -r line
printf 'ready\n' > ready
while [ ! -f proceed ]; do sleep 0.005; done
id=$(printf '%s' "$line" | sed -E 's/.*"request_id":"([^"]+)".*/\1/')
printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s"}}\n' "$id"
exec sleep 15
"#;
        let (root, session) = structured_shot_session(PUBLISH_HOLD_SCRIPT).await;
        let mut sink = RecordingSink;
        {
            let turn = session.turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "hello",
                    serde_json::json!({"type": "object"}),
                )),
                &mut sink,
            );
            tokio::pin!(turn);
            tokio::select! {
                _ = &mut turn => panic!("turn must stay pending until dropped"),
                () = async {
                    while !root.path().join("ready").exists() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                } => {}
            }
            let held_tree = session.tree.lock().await;
            fs::write(root.path().join("proceed"), b"go").expect("release handshake");
            for _ in 0..1000 {
                if lock_pending(&session.pending_tree).is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            assert!(
                lock_pending(&session.pending_tree).is_some(),
                "spawned tree must wait for tree publication"
            );
            drop(held_tree);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(session.closed.load(Ordering::Acquire));
        assert!(!session.active_turn.load(Ordering::Acquire));
        assert!(!session.cancel_requested.load(Ordering::Acquire));
        assert!(
            lock_pending(&session.pending_tree).is_some(),
            "dropped publish must leave its unpublished tree tracked for close"
        );
        let error = session
            .turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "again",
                    serde_json::json!({"type": "object"}),
                )),
                &mut sink,
            )
            .await
            .expect_err("closed handle must refuse another turn");
        assert_eq!(error.code, Refusal::HandleClosed);
        let proof = session.close().await.expect("close");
        assert!(
            proof.pgid.is_some(),
            "close must observe a real tree reclaim, not a synthetic proof"
        );
        assert!(matches!(
            proof.tree_exit,
            TreeExit::Gone | TreeExit::ZombiesOnly
        ));
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
        assert!(ensure_reclaimed(&proof).is_ok());
        assert!(lock_pending(&session.pending_tree).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn structured_shot_spawn_error_leaves_session_reusable() {
        let mut sink = RecordingSink;
        for (label, script, remove_executable) in [
            ("handshake failure", "#!/bin/sh\nexit 1\n", false),
            ("spawn failure", "#!/bin/sh\nexit 1\n", true),
        ] {
            let (_root, session) = structured_shot_session(script).await;
            if remove_executable {
                fs::remove_file(&session.executable).expect("remove fixture executable");
            }
            let request = || {
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "hello",
                    serde_json::json!({"type": "object"}),
                ))
            };
            let error = session
                .turn(request(), &mut sink)
                .await
                .expect_err("failing spawn must refuse the turn");
            assert_ne!(error.code, Refusal::HandleClosed, "{label}");
            assert!(
                !session.closed.load(Ordering::Acquire),
                "{label}: ordinary spawn error must not close the session"
            );
            assert!(lock_pending(&session.pending_tree).is_none(), "{label}");
            let again = session
                .turn(request(), &mut sink)
                .await
                .expect_err("session stays reusable and fails the same way");
            assert_ne!(again.code, Refusal::HandleClosed, "{label}");
            assert!(!session.closed.load(Ordering::Acquire), "{label}");
            let proof = session.close().await.expect("idle close");
            assert!(ensure_reclaimed(&proof).is_ok(), "{label}");
        }
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn public_preconditions_carry_prompt_and_prelude_stages() {
        struct NullSink;
        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let (_root, session) = structured_shot_session("#!/bin/sh\nexit 0\n").await;
        session.closed.store(true, Ordering::Release);
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut NullSink,
            )
            .await
            .expect_err("closed turn must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let error = session.attest().await.expect_err("attest unsupported");
        assert_eq!(error.stage(), Some(FailureStage::PreludeSeal));

        let (_root, session) = structured_shot_session("#!/bin/sh\nexit 0\n").await;
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut NullSink,
            )
            .await
            .expect_err("unsupported profile/request must refuse");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let error = session
            .turn(
                TurnRequest::Multimodal {
                    content: vec![crate::ContentBlock::file_ref("/tmp/file", None)],
                },
                &mut NullSink,
            )
            .await
            .expect_err("unsupported profile/request must refuse");
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));

        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let error = session
            .turn(
                TurnRequest::Multimodal {
                    content: vec![crate::ContentBlock::file_ref("/tmp/file", None)],
                },
                &mut NullSink,
            )
            .await
            .expect_err("file reference must refuse");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let proof = session.close().await.expect("close fixture");
        assert!(ensure_reclaimed(&proof).is_ok());
    }

    #[test]
    fn diagnostic_claude_wiring_carries_stage_and_auth_stage() {
        let timeout = super::sdk_error(ClaudeError::Timeout);
        assert_eq!(timeout.code, Refusal::Timeout);
        assert_eq!(timeout.stage(), None);
        let handshake = super::sdk_error(ClaudeError::Timeout)
            .with_default_stage(crate::FailureStage::Initialize);
        assert_eq!(handshake.stage(), Some(crate::FailureStage::Initialize));
        let streaming =
            super::sdk_error(ClaudeError::Timeout).with_default_stage(crate::FailureStage::Stream);
        assert_eq!(streaming.stage(), Some(crate::FailureStage::Stream));
        let auth = super::host_auth_unavailable();
        assert_eq!(auth.stage(), Some(crate::FailureStage::AuthCheck));
        let invalid = super::validate_model_id("--dangerous").expect_err("invalid model");
        assert_eq!(invalid.code, Refusal::InvalidInput);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_does_not_deadlock_when_client_mutex_is_held() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let _held_client = session.client.lock().await;
        let proof = tokio::time::timeout(Duration::from_secs(8), session.close())
            .await
            .expect("close must not deadlock on held client mutex")
            .expect("close must reclaim tree immediately");
        assert!(proof.pgid.is_some());
        assert!(ensure_reclaimed(&proof).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn structured_shot_failed_reclaim_closes_session_and_retains_proof() {
        let (root, session) =
            structured_shot_session("#!/bin/sh\ntouch spawn-marker\nexec sleep 15\n").await;
        let failed = ReclaimProof {
            pgid: Some(4242),
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::NotObserved,
            tree_exit: TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Failed {
                detail: "simulated survivor".to_owned(),
            },
        };
        session.reclaim.claim(async move { failed });
        let _ = session.reclaim.wait().await;

        let mut sink = RecordingSink;
        let error = session
            .turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "round 2",
                    serde_json::json!({"type": "object"}),
                )),
                &mut sink,
            )
            .await
            .expect_err("failed reclaim proof must refuse next structured shot round");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert!(session.closed.load(Ordering::Acquire));
        assert!(
            !root.path().join("spawn-marker").exists(),
            "failed reclaim proof must not be reset to spawn over live descendants"
        );
        let close_error = session
            .close()
            .await
            .expect_err("close must report the retained failed reclaim proof");
        assert_eq!(close_error.code, Refusal::ReclaimUnverified);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn drain_until_result_exits_promptly_on_close() {
        let (_root, session) = fixture_session(HANDSHAKE_THEN_HANG).await;
        let closed = Arc::new(AtomicBool::new(false));
        let close_notify = Arc::new(Notify::new());
        let trigger_closed = Arc::clone(&closed);
        let trigger_notify = Arc::clone(&close_notify);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            trigger_closed.store(true, Ordering::Release);
            trigger_notify.notify_waiters();
        });
        let mut client_guard = session.client.lock().await;
        let client = client_guard.as_mut().expect("fixture client");
        let started = Instant::now();
        drain_until_result(client, &closed, &close_notify)
            .await
            .expect("close returns promptly");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "drain_until_result stalled on close: {:?}",
            started.elapsed()
        );
        drop(client_guard);
        let proof = session.close().await.expect("close fixture");
        assert!(ensure_reclaimed(&proof).is_ok());
    }
}
