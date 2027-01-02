//! Codex app-server implementation using the native SDK for protocol access.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crate::catalog::{CatalogCwd, DEFAULT_CATALOG_BUDGET, safe_catalog_name};
use crate::contracts::{ExtraArgPolicy, compose_launch_args, mcp_env_value};
use crate::refusal::{FailureStage, upstream_refusal_for};
use crate::supervise::{
    AbortObservation, ReclaimCoordinator, ReclaimProof, ReclaimReason, ReclaimRequest, Supervisor,
    TreeGuard, classify_reclaim, ensure_reclaimed,
};
#[cfg(feature = "codex")]
use crate::{
    ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalRequest, Attestation, Capabilities,
    CapabilitySupport, CapabilitySupportSet, CatalogSource, ContentBlock, Driver, DriverId,
    FrameSink, HostAuthStatus, McpServer, McpTransport, ModelCatalog, ModelInfo, ModelSelection,
    PermissionMode, ProbeReport, ProviderInfo, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, SandboxPolicy, Session, SessionHandle, SessionOptions,
    SessionProfile, StopReason, StructuredShotSupport, StructuredShotTask, ToolCallStatus,
    Transport, TurnFrame, TurnOutcome, TurnRequest, Usage, UsageFrame, readonly_reason,
};
#[cfg(feature = "codex")]
use async_trait::async_trait;
#[cfg(feature = "codex")]
use codex_codes::{
    AppServerBuilder, AsyncClient, ClientInfo, ConfigReadParams, ConfigReadResponse,
    GetAccountParams, GetAccountResponse, InitializeParams, ModelListParams, ModelListResponse,
    ModelProviderListParams, ModelProviderListResponse, ModelProviderSummary, Notification,
    ServerMessage, ServerRequest, ThreadResumeParams, ThreadStartParams, TurnInterruptParams,
    TurnStartParams, TurnStatus, TurnSteerParams, UserInput, UserInputImageReference,
};
#[cfg(feature = "codex")]
use serde_json::json;
#[cfg(feature = "codex")]
use tokio::sync::{Mutex as AsyncMutex, Notify, oneshot};

#[cfg(feature = "codex")]
use crate::native::agentic::respond_request;

const SEALED_ARGS: &[&str] = &["app-server", "--listen", "stdio://"];
const SEALED_OPTIONS: &[&str] = &["--listen"];
const HANDSHAKE_BUDGET: Duration = Duration::from_secs(10);
const HANDSHAKE_REQUEST_BUDGET: Duration = Duration::from_secs(5);
const MAX_CATALOG_PROVIDERS: usize = 16;
const MAX_MODEL_LIST_PAGES: usize = 16;
const CANCEL_DRAIN_BUDGET: Duration = Duration::from_secs(1);
const CANCEL_WAIT_BUDGET: Duration = Duration::from_secs(5);
const STEER_WAIT_BUDGET: Duration = Duration::from_secs(5);
const HOST_AUTH_UNAVAILABLE_MESSAGE: &str = "Codex host authentication is unavailable; run codex login or configure credentials in Codex's own host configuration or the caller environment";

fn timeout_refusal(stage: FailureStage) -> Refused {
    Refused::from(Refusal::Timeout).with_stage(stage)
}

/// Driver for the Codex app-server.
#[derive(Debug, Default, Clone, Copy)]
pub struct CodexDriver;

fn support_levels() -> CapabilitySupportSet {
    CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::Supported,
        // Proven on installed codex-cli 0.177.4 with the loopback falsifier.
        mcp_injection: CapabilitySupport::Supported,
        resume: CapabilitySupport::Supported,
    }
}

fn codex_mcp_config(
    servers: &[McpServer],
    session_env: &[(String, String)],
) -> Result<Option<serde_json::Value>, Refused> {
    if servers.is_empty() {
        return Ok(None);
    }
    let mut configured = serde_json::Map::new();
    for server in servers {
        let entry = match &server.transport {
            McpTransport::Stdio {
                command,
                args,
                env_keys,
            } => {
                let mut entry = serde_json::Map::new();
                entry.insert("command".to_owned(), json!(command));
                entry.insert("args".to_owned(), json!(args));
                let env: serde_json::Map<String, serde_json::Value> = env_keys
                    .iter()
                    .filter_map(|key| {
                        mcp_env_value(session_env, key)
                            .map(|value| (key.clone(), serde_json::Value::String(value)))
                    })
                    .collect();
                if !env.is_empty() {
                    entry.insert("env".to_owned(), serde_json::Value::Object(env));
                }
                serde_json::Value::Object(entry)
            }
            McpTransport::Http { .. } => {
                return Err(Refused {
                    code: Refusal::Unsupported,
                    message: "Codex MCP config does not support HTTP transport".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::SessionNew));
            }
            McpTransport::Sse { .. } => {
                return Err(Refused {
                    code: Refusal::Unsupported,
                    message: "Codex MCP config does not support SSE transport".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(FailureStage::SessionNew));
            }
        };
        configured.insert(server.name.clone(), entry);
    }
    Ok(Some(json!({
        "mcp_servers": serde_json::Value::Object(configured)
    })))
}

fn is_http_auth_status(info: &codex_codes::CodexErrorInfo) -> bool {
    matches!(
        info,
        codex_codes::CodexErrorInfo::HttpConnectionFailed {
            http_status_code: Some(401 | 403)
        } | codex_codes::CodexErrorInfo::ResponseStreamConnectionFailed {
            http_status_code: Some(401 | 403)
        }
    )
}

fn is_auth_error_info(info: &codex_codes::CodexErrorInfo) -> bool {
    matches!(info, codex_codes::CodexErrorInfo::Unauthorized) || is_http_auth_status(info)
}

fn codex_error_code(info: &codex_codes::CodexErrorInfo) -> Option<Refusal> {
    use codex_codes::CodexErrorInfo as Info;
    match info {
        Info::ContextWindowExceeded => Some(Refusal::ContextOverflow),
        Info::RateLimitExceeded => Some(Refusal::RateLimited),
        Info::UsageLimitExceeded
        | Info::SessionBudgetExceeded
        | Info::ApiKeySpendLimitExceeded
        | Info::ProjectSpendLimitExceeded
        | Info::OrganizationSpendLimitExceeded
        | Info::GatewaySpendLimitExceeded => Some(Refusal::QuotaExceeded),
        Info::ModelNotFound => Some(Refusal::ModelNotFound),
        Info::HttpConnectionFailed {
            http_status_code: Some(429),
        }
        | Info::ResponseStreamConnectionFailed {
            http_status_code: Some(429),
        } => Some(Refusal::RateLimited),
        _ => None,
    }
}

fn codex_error_info_from_error(error: &codex_codes::Error) -> Option<codex_codes::CodexErrorInfo> {
    match error {
        codex_codes::Error::JsonRpc {
            data: Some(data), ..
        } => data
            .get("codexErrorInfo")
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        _ => None,
    }
}

fn codex_error_message(error: &codex_codes::Error) -> String {
    match error {
        codex_codes::Error::JsonRpc { message, .. } => message.clone(),
        codex_codes::Error::ProcessFailed(_, message) => message.clone(),
        other => other.to_string(),
    }
}

fn is_unauthorized_error(error: &codex_codes::Error) -> bool {
    matches!(
        error,
        codex_codes::Error::JsonRpc { data: Some(data), .. }
            if data
                .get("codexErrorInfo")
                .and_then(|value| {
                    serde_json::from_value::<codex_codes::CodexErrorInfo>(value.clone()).ok()
                })
                .is_some_and(|info| is_auth_error_info(&info))
    )
}

fn thread_error(stage: &str, error: codex_codes::Error) -> Refused {
    let protocol_code = match &error {
        codex_codes::Error::JsonRpc { code, .. } => Some(*code),
        _ => None,
    };
    if is_unauthorized_error(&error) {
        let auth = host_auth_unavailable();
        return match protocol_code {
            Some(code) => auth.with_protocol_code(code),
            None => auth,
        };
    }
    let exit_code = match &error {
        codex_codes::Error::ProcessFailed(code, _) => Some(*code),
        _ => None,
    };
    let refusal = match &error {
        codex_codes::Error::BinaryNotFound { .. } => Refused {
            code: Refusal::NotInstalled,
            message: "codex runtime is not installed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        codex_codes::Error::JsonRpc { code: -32602, .. } => Refused {
            code: Refusal::InvalidInput,
            message: format!("Codex {stage} failed"),
            source: None,
            prompt_dispatched: false,
        },
        _ => {
            let structured =
                codex_error_info_from_error(&error).and_then(|info| codex_error_code(&info));
            let default_code = if stage == "thread/resume" {
                Refusal::CapabilityUnproven
            } else {
                Refusal::ProtocolError
            };
            upstream_refusal_for(
                structured.unwrap_or(default_code),
                default_code,
                &format!("Codex {stage} failed"),
                &codex_error_message(&error),
            )
        }
    };
    let refusal = refusal.with_stage(FailureStage::SessionNew);
    match (exit_code, protocol_code) {
        (Some(code), _) => refusal.with_exit_code(code),
        (None, Some(code)) => refusal.with_protocol_code(code),
        (None, None) => refusal,
    }
}

fn checked_thread(
    stage: &str,
    thread_id: String,
    model: &str,
    model_provider: &str,
    requested_model: Option<&ModelSelection>,
    expected_thread_id: Option<&str>,
) -> Result<String, Refused> {
    if thread_id.trim().is_empty() {
        return Err(Refused {
            code: Refusal::ProtocolError,
            message: format!("Codex {stage} returned an empty thread id"),
            source: None,
            prompt_dispatched: false,
        }
        .with_stage(FailureStage::SessionNew));
    }
    if let Some(expected) = expected_thread_id
        && thread_id != expected
    {
        return Err(Refused {
            code: Refusal::ProtocolError,
            message: format!("Codex {stage} returned a different thread id"),
            source: None,
            prompt_dispatched: false,
        }
        .with_stage(FailureStage::SessionNew));
    }
    if let Some(selection) = requested_model {
        let provider_matches = selection
            .provider
            .as_deref()
            .is_none_or(|provider| model_provider == provider);
        if model != selection.model_id || !provider_matches {
            return Err(
                Refused::from(Refusal::CapabilityUnproven).with_stage(FailureStage::SessionNew)
            );
        }
    }
    Ok(thread_id)
}

fn codex_transport() -> Transport {
    Transport::NativeSdk {
        sdk: crate::Sdk::Codex,
        args: Vec::new(),
    }
}

#[async_trait]
impl Driver for CodexDriver {
    fn id(&self) -> DriverId {
        DriverId::Codex
    }

    fn transport(&self) -> Transport {
        codex_transport()
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: true,
            resume: true,
        }
    }

    fn support(&self) -> CapabilitySupportSet {
        support_levels()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(CapabilitySupport::Supported)
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        matches!(source, CatalogSource::CodexModelList)
    }

    fn supports_model_selection(&self) -> bool {
        true
    }

    fn supports_set_model(&self) -> bool {
        true
    }

    fn supports_sandbox_policy(&self) -> bool {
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

    fn supports_steering(&self) -> bool {
        true
    }

    fn supports_model_provider(&self) -> bool {
        true
    }

    fn supports_reasoning_effort(&self) -> bool {
        true
    }

    fn supports_service_tier(&self) -> bool {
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
        let started = Instant::now();
        let (mut client, tree) = spawn_app_client(
            runtime,
            registry,
            &std::env::temp_dir(),
            Some(profile),
            binding_id,
            &[],
        )
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Startup))?;
        let result = tokio::time::timeout(HANDSHAKE_BUDGET, async {
            tokio::time::timeout(
                HANDSHAKE_REQUEST_BUDGET,
                client.initialize(&InitializeParams {
                    client_info: ClientInfo {
                        name: "agents-hub".to_owned(),
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                        title: None,
                    },
                    capabilities: None,
                }),
            )
            .await
            .map_err(|_| timeout_refusal(FailureStage::Initialize))?
            .map_err(|error| sdk_error(error).with_default_stage(FailureStage::Initialize))?;
            read_host_auth(&mut client).await
        })
        .await;
        match result {
            Ok(Ok(host_auth)) => {
                let proof = tree
                    .reclaim(ReclaimRequest {
                        reason: ReclaimReason::Shutdown,
                        abort: AbortObservation::NotRequested,
                        budget: ReclaimCoordinator::default_budget(),
                    })
                    .await;
                drop(client);
                ensure_reclaimed(proof)?;
                let support = support_levels().narrowed(&Capabilities {
                    streaming: true,
                    cancel: true,
                    permission_policy: true,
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
                    host_auth,
                    handshake: started.elapsed(),
                })
            }
            Ok(Err(error)) => Err(reclaim_handshake_failure(tree, error, || {
                drop(client);
            })
            .await),
            Err(_) => Err(reclaim_handshake_failure(
                tree,
                timeout_refusal(FailureStage::Initialize),
                || drop(client),
            )
            .await),
        }
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        list_codex_models(runtime, registry)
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
        let mcp_config = codex_mcp_config(&options.mcp_servers, &options.env)?;
        let observed = Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: mcp_config.is_some(),
            resume: options.resume.is_some(),
        };
        let capabilities = support_levels().narrowed(&observed).to_capabilities();
        let (spawn_mcp_config, session_mcp_config) =
            if options.profile == SessionProfile::StructuredShot {
                if options.resume.is_none() {
                    (None, mcp_config)
                } else {
                    (mcp_config.clone(), mcp_config)
                }
            } else {
                (mcp_config, None)
            };
        let connected = spawn_connected(
            runtime,
            registry,
            &options.cwd,
            options.permission_mode,
            options.model.as_ref(),
            options.resume.as_deref(),
            spawn_mcp_config,
            options.profile,
            options.binding.as_deref(),
            options.sandbox_policy,
            options.instructions.as_deref(),
            &options.env,
        )
        .await?;
        Ok(Box::new(CodexSession {
            client: AsyncMutex::new(Some(connected.client)),
            client_release_requested: AtomicBool::new(false),
            thread_id: connected.thread_id,
            thread_provider: StdMutex::new(connected.thread_provider),
            tree: AsyncMutex::new(Some(connected.tree)),
            mode: connected.mode,
            approval_handler: options.approval_handler,
            profile: options.profile,
            sandbox_policy: options.sandbox_policy,
            cwd: options.cwd.clone(),
            model: AsyncMutex::new(options.model.clone()),
            reasoning_effort: options.reasoning_effort.clone(),
            mcp_config: session_mcp_config,
            handle: SessionHandle::mint(),
            capabilities,
            closed: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            startup: AtomicBool::new(false),
            active_turn: StdMutex::new(None),
            cancel_done: Arc::new(Notify::new()),
            cancel_outcome: StdMutex::new(None),
            interrupt_expired: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            close_notify: Arc::new(Notify::new()),
            cancel_notify: Arc::new(Notify::new()),
            reclaim: ReclaimCoordinator::new(),
            pending_steer: StdMutex::new(Vec::new()),
            steer_notify: Arc::new(Notify::new()),
            steer_in_flight: AtomicBool::new(false),
            steer_poisoned: AtomicBool::new(false),
        }) as Box<dyn Session>)
    }
}

pub struct Connected {
    client: AsyncClient,
    thread_id: String,
    thread_provider: String,
    tree: TreeGuard,
    mode: PermissionMode,
}

fn thread_sandbox(mode: PermissionMode, policy: SandboxPolicy) -> Option<codex_codes::SandboxMode> {
    // DenyAll without an explicit policy must not inherit a host write sandbox.
    match policy {
        SandboxPolicy::ReadOnly => Some(codex_codes::SandboxMode::Read_only),
        SandboxPolicy::WorkspaceWrite => Some(codex_codes::SandboxMode::Workspace_write),
        SandboxPolicy::FullAccess => Some(codex_codes::SandboxMode::Danger_full_access),
        SandboxPolicy::HostDefault if mode == PermissionMode::DenyAll => {
            Some(codex_codes::SandboxMode::Read_only)
        }
        _ => None,
    }
}

fn turn_sandbox(mode: PermissionMode, policy: SandboxPolicy) -> Option<codex_codes::SandboxPolicy> {
    match policy {
        SandboxPolicy::ReadOnly => Some(codex_codes::SandboxPolicy::ReadOnly {
            network_access: None,
        }),
        SandboxPolicy::WorkspaceWrite => Some(codex_codes::SandboxPolicy::WorkspaceWrite {
            exclude_slash_tmp: None,
            exclude_tmpdir_env_var: None,
            network_access: None,
            writable_roots: None,
        }),
        SandboxPolicy::FullAccess => Some(codex_codes::SandboxPolicy::DangerFullAccess),
        SandboxPolicy::HostDefault if mode == PermissionMode::DenyAll => {
            Some(codex_codes::SandboxPolicy::ReadOnly {
                network_access: None,
            })
        }
        _ => None,
    }
}

fn approval_policy(mode: PermissionMode) -> codex_codes::AskForApproval {
    match mode {
        PermissionMode::DenyAll => codex_codes::AskForApproval::Never,
        PermissionMode::Default | PermissionMode::AllowAll | PermissionMode::Interactive => {
            codex_codes::AskForApproval::OnRequest
        }
    }
}

fn validate_transport(transport: &Transport) -> Result<(), Refused> {
    if matches!(
        transport,
        Transport::NativeSdk {
            sdk: crate::Sdk::Codex,
            ..
        }
    ) {
        Ok(())
    } else {
        Err(Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew))
    }
}

async fn spawn_app_client(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    profile: Option<SessionProfile>,
    binding_id: Option<&str>,
    env: &[(String, String)],
) -> Result<(AsyncClient, TreeGuard), Refused> {
    let verified = registry.resolve(runtime)?;
    registry.revalidate(runtime)?;
    let transport = match profile {
        Some(profile) => {
            &verified
                .binding_matching(profile, binding_id, &codex_transport())
                .ok_or_else(|| {
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::SessionNew)
                })?
                .transport
        }
        None => {
            &verified
                .catalog_binding()
                .ok_or_else(|| {
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::Catalog)
                })?
                .transport
        }
    };
    validate_transport(transport).map_err(|error| {
        error.with_default_stage(if profile.is_some() {
            FailureStage::SessionNew
        } else {
            FailureStage::Catalog
        })
    })?;
    // AppServerBuilder owns final argv construction (`app-server --listen
    // stdio://`); validate sealed collisions and pass only binding extras
    // through the SDK's extra_args passthrough.
    let composed = compose_launch_args(
        SEALED_ARGS,
        SEALED_OPTIONS,
        transport.args(),
        ExtraArgPolicy::Append,
    )
    .map_err(|error| error.with_default_stage(FailureStage::Spawn))?;
    let builder = AppServerBuilder::new()
        .command(verified.canonical.clone())
        .working_directory(cwd)
        .extra_args(composed[SEALED_ARGS.len()..].iter().cloned());
    let mut command = builder
        .build_command()
        .map_err(|error| sdk_error(error).with_default_stage(FailureStage::Spawn))?;
    if !env.is_empty() {
        command.envs(
            env.iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );
    }
    let spawned = Supervisor::new()
        .spawn_command(command)
        .await
        .map_err(|error| error.with_default_stage(FailureStage::Spawn))?;

    let (child, tree) = spawned.hand_over();
    let client = match AsyncClient::new(child) {
        Ok(client) => client,
        Err(error) => {
            return Err(reclaim_handshake_failure(tree, sdk_error(error), || {}).await);
        }
    };
    Ok((client, tree))
}

/// Spawns and initializes a verified Codex app-server through the supervisor.
///
/// The SDK owns the child and the supervisor retains its process-group identity.
/// Reclaim the tree before dropping the client so SDK cleanup cannot race the ladder.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn spawn_connected(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    mode: PermissionMode,
    model: Option<&ModelSelection>,
    resume: Option<&str>,
    mcp_config: Option<serde_json::Value>,
    profile: SessionProfile,
    binding_id: Option<&str>,
    sandbox_policy: SandboxPolicy,
    instructions: Option<&str>,
    env: &[(String, String)],
) -> Result<Connected, Refused> {
    let (mut client, tree) =
        spawn_app_client(runtime, registry, cwd, Some(profile), binding_id, env).await?;

    let result = tokio::time::timeout(HANDSHAKE_BUDGET, async {
        tokio::time::timeout(
            HANDSHAKE_REQUEST_BUDGET,
            client.initialize(&InitializeParams {
                client_info: ClientInfo {
                    name: "agents-hub".to_owned(),
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    title: None,
                },
                capabilities: None,
            }),
        )
        .await
        .map_err(|_| timeout_refusal(FailureStage::Initialize))?
        .map_err(|error| sdk_error(error).with_default_stage(FailureStage::Initialize))?;

        read_host_auth(&mut client).await?;

        let effective_model = model;

        // A timed-out start or resume may already have created/loaded a thread, so
        // never retry either call. StructuredShot creates an ephemeral thread per
        // turn, so skip creating an unused persistent thread during open().
        let (thread_id, thread_provider) =
            if profile == SessionProfile::StructuredShot && resume.is_none() {
                (String::new(), String::new())
            } else if let Some(token) = resume {
                let resumed = tokio::time::timeout(
                    HANDSHAKE_REQUEST_BUDGET,
                    client.thread_resume(&ThreadResumeParams {
                        thread_id: token.to_owned(),
                        cwd: Some(cwd.to_string_lossy().into_owned()),
                        approval_policy: Some(approval_policy(mode)),
                        approvals_reviewer: Some(codex_codes::ApprovalsReviewer::User),
                        model: effective_model.map(|selection| selection.model_id.clone()),
                        model_provider: effective_model
                            .and_then(|selection| selection.provider.clone()),
                        service_tier: effective_model
                            .and_then(|selection| selection.service_tier.clone()),
                        sandbox: thread_sandbox(mode, sandbox_policy),
                        developer_instructions: instructions.map(str::to_owned),
                        config: mcp_config,
                        ..Default::default()
                    }),
                )
                .await
                .map_err(|_| timeout_refusal(FailureStage::SessionNew))?
                .map_err(|error| thread_error("thread/resume", error))?;
                let thread_provider = resumed.model_provider.clone();
                let thread_id = checked_thread(
                    "thread/resume",
                    resumed.thread.id,
                    &resumed.model,
                    &resumed.model_provider,
                    effective_model,
                    Some(token),
                )?;
                (thread_id, thread_provider)
            } else {
                let started = tokio::time::timeout(
                    HANDSHAKE_REQUEST_BUDGET,
                    client.thread_start(&ThreadStartParams {
                        cwd: Some(cwd.to_string_lossy().into_owned()),
                        approval_policy: Some(approval_policy(mode)),
                        approvals_reviewer: Some(codex_codes::ApprovalsReviewer::User),
                        model: effective_model.map(|selection| selection.model_id.clone()),
                        model_provider: effective_model
                            .and_then(|selection| selection.provider.clone()),
                        service_tier: effective_model
                            .and_then(|selection| selection.service_tier.clone()),
                        sandbox: thread_sandbox(mode, sandbox_policy),
                        developer_instructions: instructions.map(str::to_owned),
                        config: mcp_config,
                        ..Default::default()
                    }),
                )
                .await
                .map_err(|_| timeout_refusal(FailureStage::SessionNew))?
                .map_err(|error| thread_error("thread/start", error))?;
                let thread_provider = started.model_provider.clone();
                let thread_id = checked_thread(
                    "thread/start",
                    started.thread.id,
                    &started.model,
                    &started.model_provider,
                    effective_model,
                    None,
                )?;
                (thread_id, thread_provider)
            };

        Ok::<_, Refused>((thread_id, thread_provider))
    })
    .await;
    match result {
        Ok(Ok((thread_id, thread_provider))) => Ok(Connected {
            client,
            thread_id,
            thread_provider,
            tree,
            mode,
        }),
        Ok(Err(error)) => Err(reclaim_handshake_failure(tree, error, || drop(client)).await),
        Err(_) => Err(reclaim_handshake_failure(
            tree,
            Refused::from(Refusal::Timeout).with_stage(FailureStage::Initialize),
            || drop(client),
        )
        .await),
    }
}

fn apply_provider_metadata(provider: ProviderInfo, summary: &ModelProviderSummary) -> ProviderInfo {
    provider
        .with_display_name(Some(summary.name.clone()))
        .with_base_url(summary.base_url.clone())
}

fn codex_model_info(model: codex_codes::Model) -> ModelInfo {
    let codex_codes::Model {
        id,
        display_name,
        description,
        is_default,
        default_reasoning_effort,
        supported_reasoning_efforts,
        input_modalities,
        service_tiers,
        upgrade,
        ..
    } = model;
    let display_name = Some(display_name);
    let description = Some(description);
    let default_reasoning_effort = Some(default_reasoning_effort.0);
    let reasoning_efforts = supported_reasoning_efforts
        .into_iter()
        .map(|option| option.reasoning_effort.0)
        .collect();
    let input_modalities = input_modalities
        .unwrap_or_default()
        .into_iter()
        .map(|modality| match modality {
            codex_codes::InputModality::Text => "text".to_owned(),
            codex_codes::InputModality::Image => "image".to_owned(),
            codex_codes::InputModality::Audio => "audio".to_owned(),
        })
        .collect();
    let service_tiers = service_tiers
        .unwrap_or_default()
        .into_iter()
        .map(|tier| tier.id)
        .collect();
    ModelInfo::new(id, None, None)
        .with_display_name(display_name)
        .with_description(description)
        .with_is_default(is_default)
        .with_input_modalities(input_modalities)
        .with_reasoning_efforts(reasoning_efforts)
        .with_default_reasoning_effort(default_reasoning_effort)
        .with_service_tiers(service_tiers)
        .with_upgrade(upgrade)
}

fn fallback_config_provider(response: ConfigReadResponse) -> String {
    response
        .config
        .model_provider
        .filter(|provider| safe_catalog_name(provider))
        .unwrap_or_else(|| "openai".to_owned())
}

async fn list_codex_models(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
) -> Result<ModelCatalog, Refused> {
    let cwd = CatalogCwd::new()?;
    let (mut client, tree) =
        spawn_app_client(runtime, registry, cwd.path(), None, None, &[]).await?;
    let deadline = Instant::now() + DEFAULT_CATALOG_BUDGET;
    let result = tokio::time::timeout(DEFAULT_CATALOG_BUDGET, async {
        tokio::time::timeout(
            HANDSHAKE_REQUEST_BUDGET,
            client.initialize(&InitializeParams {
                client_info: ClientInfo {
                    name: "agents-hub".to_owned(),
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    title: None,
                },
                capabilities: None,
            }),
        )
        .await
        .map_err(|_| timeout_refusal(FailureStage::Initialize))?
        .map_err(|error| sdk_error(error).with_default_stage(FailureStage::Catalog))?;

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timeout_refusal(FailureStage::Catalog));
        }
        let provider_response = tokio::time::timeout(
            HANDSHAKE_REQUEST_BUDGET.min(remaining),
            client.request::<_, ModelProviderListResponse>(
                codex_codes::protocol::methods::MODELPROVIDER_LIST,
                &ModelProviderListParams::default(),
            ),
        )
        .await
        .map_err(|_| timeout_refusal(FailureStage::Catalog))?;
        let (providers, summaries, default_provider) = match provider_response {
            Ok(response) => {
                let ModelProviderListResponse {
                    data,
                    default_provider_id,
                    ..
                } = response;
                let default_provider =
                    safe_catalog_name(&default_provider_id).then_some(default_provider_id);
                let mut providers = Vec::with_capacity(MAX_CATALOG_PROVIDERS);
                if let Some(provider) = &default_provider {
                    providers.push(provider.clone());
                }
                for provider in &data {
                    if providers.len() == MAX_CATALOG_PROVIDERS {
                        break;
                    }
                    if safe_catalog_name(&provider.id) && !providers.contains(&provider.id) {
                        providers.push(provider.id.clone());
                    }
                }
                if providers.is_empty() {
                    return Err(Refused {
                        code: Refusal::ProtocolError,
                        message: "Codex modelProvider/list returned no safe providers".to_owned(),
                        source: None,
                        prompt_dispatched: false,
                    });
                }
                (providers, data, default_provider)
            }
            Err(codex_codes::Error::JsonRpc { code: -32601, .. }) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(timeout_refusal(FailureStage::Catalog));
                }
                let response = tokio::time::timeout(
                    HANDSHAKE_REQUEST_BUDGET.min(remaining),
                    client.request::<_, ConfigReadResponse>(
                        codex_codes::protocol::methods::CONFIG_READ,
                        &ConfigReadParams::default(),
                    ),
                )
                .await
                .map_err(|_| timeout_refusal(FailureStage::Catalog))?
                .map_err(|error| sdk_error(error).with_default_stage(FailureStage::Catalog))?;
                let provider = fallback_config_provider(response);
                (vec![provider.clone()], Vec::new(), Some(provider))
            }
            Err(error) => {
                return Err(sdk_error(error).with_default_stage(FailureStage::Catalog));
            }
        };

        let mut catalog_providers = Vec::with_capacity(providers.len());
        let mut pages = 0_usize;
        for provider in providers {
            let is_default = default_provider.as_deref() == Some(provider.as_str());
            let mut models: Vec<ModelInfo> = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                if pages == MAX_MODEL_LIST_PAGES {
                    return Err(Refused {
                        code: Refusal::ProtocolError,
                        message: "Codex model/list exceeded the page bound".to_owned(),
                        source: None,
                        prompt_dispatched: false,
                    });
                }
                pages += 1;
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(timeout_refusal(FailureStage::Catalog));
                }
                let page_budget = HANDSHAKE_REQUEST_BUDGET.min(remaining);
                let response = tokio::time::timeout(
                    page_budget,
                    client.request::<_, ModelListResponse>(
                        codex_codes::protocol::methods::MODEL_LIST,
                        &ModelListParams {
                            cursor: cursor.clone(),
                            model_provider: (!is_default).then(|| provider.clone()),
                            ..ModelListParams::default()
                        },
                    ),
                )
                .await;
                let response = match response {
                    Ok(Ok(response)) => response,
                    Ok(Err(error)) => {
                        if !is_default && matches!(&error, codex_codes::Error::JsonRpc { .. }) {
                            models.clear();
                            break;
                        }
                        return Err(sdk_error(error).with_default_stage(FailureStage::Catalog));
                    }
                    Err(_) => return Err(timeout_refusal(FailureStage::Catalog)),
                };
                let ModelListResponse { data, next_cursor } = response;
                models.extend(
                    data.into_iter()
                        .filter(|model| !model.hidden)
                        .map(codex_model_info),
                );
                let Some(next) = next_cursor.filter(|value| !value.is_empty()) else {
                    break;
                };
                if cursor.as_deref() == Some(next.as_str()) {
                    return Err(Refused {
                        code: Refusal::ProtocolError,
                        message: "Codex model/list repeated its cursor".to_owned(),
                        source: None,
                        prompt_dispatched: false,
                    });
                }
                cursor = Some(next);
            }
            if !models.is_empty() {
                let summary = summaries.iter().find(|summary| summary.id == provider);
                let mut info = ProviderInfo::new(provider, models).with_is_default(is_default);
                if let Some(summary) = summary {
                    info = apply_provider_metadata(info, summary);
                }
                catalog_providers.push(info);
            }
        }
        Ok((catalog_providers, default_provider))
    })
    .await;

    let (providers, default_provider) = match result {
        Ok(Ok(providers)) => providers,
        Ok(Err(error)) => {
            return Err(reclaim_handshake_failure(tree, error, || drop(client)).await);
        }
        Err(_) => {
            return Err(reclaim_handshake_failure(
                tree,
                timeout_refusal(FailureStage::Catalog),
                || drop(client),
            )
            .await);
        }
    };
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: ReclaimCoordinator::default_budget(),
        })
        .await;
    drop(client);
    ensure_reclaimed(proof)?;
    let catalog = ModelCatalog::readonly(
        CatalogSource::CodexModelList,
        providers,
        readonly_reason::RUNTIME_MANAGED_DESTINATION,
    )
    .with_default_provider(default_provider)
    .sanitized();
    Ok(catalog)
}

async fn reclaim_handshake_failure(
    tree: TreeGuard,
    cause: Refused,
    before_drop: impl FnOnce(),
) -> Refused {
    let (reason, abort) = match cause.code {
        Refusal::Timeout => (ReclaimReason::Timeout, AbortObservation::Requested),
        Refusal::Cancelled => (ReclaimReason::Cancelled, AbortObservation::Requested),
        _ => (ReclaimReason::Shutdown, AbortObservation::NotRequested),
    };
    let proof = tree
        .reclaim(ReclaimRequest {
            reason,
            abort,
            budget: ReclaimCoordinator::default_budget(),
        })
        .await;
    before_drop();
    classify_reclaim(proof, cause)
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

/// A resident Codex thread.
#[non_exhaustive]
pub struct CodexSession {
    // Declaration order is drop order: tree must drop before client.
    tree: AsyncMutex<Option<TreeGuard>>,
    client: AsyncMutex<Option<AsyncClient>>,
    client_release_requested: AtomicBool,
    thread_id: String,
    thread_provider: StdMutex<String>,
    mode: PermissionMode,
    approval_handler: Option<Arc<dyn ApprovalHandler>>,
    profile: SessionProfile,
    sandbox_policy: SandboxPolicy,
    cwd: PathBuf,
    model: AsyncMutex<Option<ModelSelection>>,
    reasoning_effort: Option<String>,
    mcp_config: Option<serde_json::Value>,
    handle: SessionHandle,
    capabilities: Capabilities,
    closed: AtomicBool,
    cancel_requested: AtomicBool,
    prompt_dispatched: AtomicBool,
    startup: AtomicBool,
    active_turn: StdMutex<Option<(String, String)>>,
    cancel_done: Arc<Notify>,
    cancel_outcome: StdMutex<Option<Result<(), Refused>>>,
    interrupt_expired: AtomicBool,
    turning: AsyncMutex<()>,
    close_notify: Arc<Notify>,
    cancel_notify: Arc<Notify>,
    reclaim: Arc<ReclaimCoordinator>,
    pending_steer: StdMutex<Vec<SteerRequest>>,
    steer_notify: Arc<Notify>,
    steer_in_flight: AtomicBool,
    steer_poisoned: AtomicBool,
}

struct SteerRequest {
    prompt: String,
    reply: oneshot::Sender<Result<(), Refused>>,
}

#[derive(Clone, Copy)]
struct SteerContext<'a> {
    thread_id: &'a str,
    turn_id: &'a str,
    pending: &'a StdMutex<Vec<SteerRequest>>,
    notify: &'a Notify,
    in_flight: &'a AtomicBool,
    poisoned: &'a AtomicBool,
}

struct SteerWriteGuard<'a> {
    in_flight: &'a AtomicBool,
    poisoned: &'a AtomicBool,
    completed: bool,
}

impl<'a> SteerWriteGuard<'a> {
    fn new(in_flight: &'a AtomicBool, poisoned: &'a AtomicBool) -> Self {
        in_flight.store(true, Ordering::Release);
        Self {
            in_flight,
            poisoned,
            completed: false,
        }
    }

    fn complete(mut self) {
        self.completed = true;
        self.in_flight.store(false, Ordering::Release);
    }
}

impl Drop for SteerWriteGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.poisoned.store(true, Ordering::Release);
            self.in_flight.store(false, Ordering::Release);
        }
    }
}

fn lock_std<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct TurnDropGuard<'a> {
    session: &'a CodexSession,
    armed: bool,
}

impl<'a> TurnDropGuard<'a> {
    fn new(session: &'a CodexSession) -> Self {
        Self {
            session,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TurnDropGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let session = self.session;
        session.closed.store(true, Ordering::Release);
        session.startup.store(false, Ordering::Release);
        *lock_std(&session.active_turn) = None;
        let dispatched = session.prompt_dispatched.load(Ordering::Acquire);
        *lock_std(&session.cancel_outcome) = Some(Err(Refused::new(
            Refusal::HandleClosed,
            "codex turn was dropped before completion",
        )
        .with_stage(FailureStage::Cancel)
        .with_prompt_dispatched(dispatched)));
        session.cancel_done.notify_waiters();
        session.close_notify.notify_waiters();
        session.close_notify.notify_one();
        let pending: Vec<SteerRequest> = lock_std(&session.pending_steer).drain(..).collect();
        for request in pending {
            let _ = request.reply.send(Err(Refused::new(
                Refusal::HandleClosed,
                "codex turn was dropped before completion",
            )
            .with_stage(FailureStage::PromptDispatch)));
        }
        session.release_client_if_requested();
    }
}

fn codex_input(content: Vec<ContentBlock>) -> Result<Vec<UserInput>, Refused> {
    content
        .into_iter()
        .map(|block| match block {
            ContentBlock::Text { text } => Ok(UserInput::Text {
                text,
                text_elements: None,
            }),
            ContentBlock::ImageBase64 { media_type, data } => Ok(UserInput::Image {
                detail: None,
                image: UserInputImageReference::Inline {
                    url: format!("data:{media_type};base64,{data}"),
                },
            }),
            ContentBlock::ImagePath { path } => Ok(UserInput::LocalImage { detail: None, path }),
            ContentBlock::FileRef { .. } => Err(Refused::new(
                Refusal::Unsupported,
                "codex input does not accept file references",
            )
            .with_stage(FailureStage::PromptDispatch)),
        })
        .collect()
}

async fn deliver_steers(client: &mut AsyncClient, steer: SteerContext<'_>) -> Result<(), Refused> {
    let pending: Vec<SteerRequest> = lock_std(steer.pending).drain(..).collect();
    let mut iter = pending.into_iter();
    while let Some(request) = iter.next() {
        if request.reply.is_closed() {
            continue;
        }
        let guard = SteerWriteGuard::new(steer.in_flight, steer.poisoned);
        let outcome = tokio::time::timeout(
            STEER_WAIT_BUDGET,
            client.turn_steer(&TurnSteerParams {
                client_user_message_id: None,
                expected_turn_id: steer.turn_id.to_owned(),
                input: vec![UserInput::Text {
                    text: request.prompt,
                    text_elements: None,
                }],
                thread_id: steer.thread_id.to_owned(),
            }),
        )
        .await;
        match outcome {
            Ok(res) => {
                guard.complete();
                let result = res.map(|_| ()).map_err(|error| {
                    sdk_error(error)
                        .with_default_stage(FailureStage::PromptDispatch)
                        .with_prompt_dispatched(true)
                });
                let _ = request.reply.send(result);
            }
            Err(_) => {
                // Dropping `guard` marks `steer.poisoned` so cancel/close will
                // reclaim the tree instead of writing onto a possibly truncated frame.
                drop(guard);
                let timeout = Refused::from(Refusal::Timeout)
                    .with_stage(FailureStage::PromptDispatch)
                    .with_prompt_dispatched(true);
                let _ =
                    request
                        .reply
                        .send(Err(Refused::new(timeout.code, timeout.message.clone())
                            .with_stage(FailureStage::PromptDispatch)
                            .with_prompt_dispatched(true)));
                for remaining in iter {
                    let _ = remaining.reply.send(Err(Refused::new(
                        Refusal::Timeout,
                        "codex steer timed out before delivery",
                    )
                    .with_stage(FailureStage::PromptDispatch)));
                }
                return Err(timeout);
            }
        }
    }
    Ok(())
}

impl CodexSession {
    /// Returns the final reclaim proof after [`Session::close`].
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.reclaim.proof()
    }

    async fn fail_pending_steers(&self) {
        let pending: Vec<SteerRequest> = lock_std(&self.pending_steer).drain(..).collect();
        for request in pending {
            let _ = request.reply.send(Err(Refused::new(
                Refusal::InvalidInput,
                "codex turn ended before steer was delivered",
            )
            .with_stage(FailureStage::PromptDispatch)));
        }
    }

    /// Requests client release and takes it if no turn holds the lock.
    ///
    /// A turn that still holds the lock releases it after dropping the guard,
    /// so the tree reclaim still precedes the SDK client drop.
    fn release_client_now(&self) {
        self.client_release_requested.store(true, Ordering::Release);
        self.release_client_if_requested();
    }

    fn release_client_if_requested(&self) {
        if self.client_release_requested.load(Ordering::Acquire)
            && let Ok(mut client) = self.client.try_lock()
        {
            let _ = client.take();
        }
    }

    async fn reclaim_tree(
        &self,
        reason: ReclaimReason,
        abort: AbortObservation,
    ) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.reclaim.proof() {
            self.release_client_now();
            ensure_reclaimed(&proof)?;
            return Ok(proof);
        }
        let mut tree_guard = self.tree.lock().await;
        if self.reclaim.claimed() {
            drop(tree_guard);
            let proof = self.reclaim.wait().await;
            self.release_client_now();
            ensure_reclaimed(&proof)?;
            return Ok(proof);
        }
        let Some(tree) = tree_guard.take() else {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Reclaim));
        };
        // No await points between ownership take and claim: cancelling a caller
        // cannot drop the tree from the detached reclaim task.
        self.reclaim.claim(async move {
            tree.reclaim(ReclaimRequest {
                reason,
                abort,
                budget: ReclaimCoordinator::default_budget(),
            })
            .await
        });
        drop(tree_guard);
        let proof = self.reclaim.wait().await;
        self.release_client_now();
        ensure_reclaimed(&proof)?;
        Ok(proof)
    }
}

#[async_trait]
impl Session for CodexSession {
    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn resume_token(&self) -> Option<String> {
        if self.profile == SessionProfile::StructuredShot {
            None
        } else {
            Some(self.thread_id.clone())
        }
    }

    fn prompt_dispatched(&self) -> bool {
        self.prompt_dispatched.load(Ordering::Acquire)
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Catalog));
        }
        crate::contracts::validate_model_switch(&selection)
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        if self.profile == SessionProfile::Agentic
            && let Some(provider) = selection.provider.as_deref()
        {
            let current = lock_std(&self.thread_provider).clone();
            if provider != current {
                return Err(Refused::new(
                    Refusal::Unsupported,
                    "codex cannot switch model provider for an existing agentic thread",
                )
                .with_stage(FailureStage::Catalog));
            }
        }
        let _turning = match self.turning.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                return Err(Refused::new(
                    Refusal::InvalidInput,
                    "cannot switch models during an active turn",
                )
                .with_stage(FailureStage::Catalog));
            }
        };
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Catalog));
        }
        *self.model.lock().await = Some(selection);
        Ok(())
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        crate::native::pure::attest().await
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
        let (input, schema, instructions) = match (self.profile, request) {
            (SessionProfile::Agentic, TurnRequest::Agentic { prompt }) => (
                vec![UserInput::Text {
                    text: prompt,
                    text_elements: None,
                }],
                None,
                None,
            ),
            (SessionProfile::Agentic, TurnRequest::Multimodal { content }) => {
                (codex_input(content)?, None, None)
            }
            (
                SessionProfile::StructuredShot,
                TurnRequest::StructuredShot(StructuredShotTask {
                    prompt,
                    output_schema,
                    instructions,
                }),
            ) => (
                vec![UserInput::Text {
                    text: prompt,
                    text_elements: None,
                }],
                Some(output_schema),
                instructions,
            ),
            (_, TurnRequest::PureReasoning(_)) => {
                return Err(crate::native::pure::unsupported_turn());
            }
            _ => {
                return Err(
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::PromptDispatch)
                );
            }
        };
        self.fail_pending_steers().await;
        self.cancel_requested.store(false, Ordering::Release);
        self.prompt_dispatched.store(false, Ordering::Release);
        self.interrupt_expired.store(false, Ordering::Release);
        *lock_std(&self.cancel_outcome) = None;
        let mut drop_guard = TurnDropGuard::new(self);
        let mut client_guard = self.client.lock().await;
        let Some(client) = client_guard.as_mut() else {
            drop_guard.disarm();
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        };
        let model_selection = self.model.lock().await.clone();
        enum Startup {
            Done(Result<(String, String), Refused>),
            Close,
            Cancel,
        }
        let startup = {
            {
                let _active = lock_std(&self.active_turn);
                self.startup.store(true, Ordering::Release);
            }
            let prepare = async {
                let ephemeral = self.profile == SessionProfile::StructuredShot;
                let thread_id = if ephemeral {
                    let started = client
                        .thread_start(&ThreadStartParams {
                            cwd: Some(self.cwd.to_string_lossy().into_owned()),
                            approval_policy: Some(approval_policy(self.mode)),
                            approvals_reviewer: Some(codex_codes::ApprovalsReviewer::User),
                            model: model_selection
                                .as_ref()
                                .map(|selection| selection.model_id.clone()),
                            model_provider: model_selection
                                .as_ref()
                                .and_then(|selection| selection.provider.clone()),
                            service_tier: model_selection
                                .as_ref()
                                .and_then(|selection| selection.service_tier.clone()),
                            sandbox: thread_sandbox(self.mode, self.sandbox_policy),
                            config: self.mcp_config.clone(),
                            ephemeral: Some(true),
                            developer_instructions: instructions,
                            ..Default::default()
                        })
                        .await
                        .map_err(|error| {
                            sdk_error(error).with_default_stage(FailureStage::SessionNew)
                        })?;
                    let provider = started.model_provider.clone();
                    let thread_id = checked_thread(
                        "thread/start",
                        started.thread.id,
                        &started.model,
                        &started.model_provider,
                        model_selection.as_ref(),
                        None,
                    )?;
                    *lock_std(&self.thread_provider) = provider;
                    thread_id
                } else {
                    self.thread_id.clone()
                };
                let params = TurnStartParams {
                    thread_id: thread_id.clone(),
                    input,
                    output_schema: schema,
                    approval_policy: Some(approval_policy(self.mode)),
                    approvals_reviewer: Some(codex_codes::ApprovalsReviewer::User),
                    model: model_selection
                        .as_ref()
                        .map(|selection| selection.model_id.clone()),
                    effort: model_selection
                        .as_ref()
                        .and_then(|selection| selection.reasoning_effort.clone())
                        .or_else(|| self.reasoning_effort.clone())
                        .map(codex_codes::ReasoningEffort),
                    service_tier: model_selection
                        .as_ref()
                        .and_then(|selection| selection.service_tier.clone()),
                    sandbox_policy: turn_sandbox(self.mode, self.sandbox_policy),
                    ..Default::default()
                };
                serde_json::to_vec(&params).map_err(|error| {
                    sdk_error(codex_codes::Error::Json(error))
                        .with_default_stage(FailureStage::PromptDispatch)
                })?;
                self.prompt_dispatched.store(true, Ordering::Release);
                let turn_id = client
                    .turn_start(&params)
                    .await
                    .map(|response| response.turn.id)
                    .map_err(|error| {
                        sdk_error(error)
                            .with_default_stage(FailureStage::PromptDispatch)
                            .with_prompt_dispatched(true)
                    })?;
                Ok::<_, Refused>((thread_id, turn_id))
            };
            tokio::pin!(prepare);
            tokio::select! {
                result = &mut prepare => Startup::Done(result),
                () = self.close_notify.notified() => Startup::Close,
                () = async {
                    loop {
                        self.cancel_notify.notified().await;
                        if self.cancel_requested.load(Ordering::Acquire) {
                            break;
                        }
                    }
                } => Startup::Cancel,
            }
        };
        let (turn_thread_id, turn_id) = match startup {
            Startup::Done(Ok((thread_id, turn_id))) => {
                let mut active = lock_std(&self.active_turn);
                *active = Some((thread_id.clone(), turn_id.clone()));
                self.startup.store(false, Ordering::Release);
                drop(active);
                (thread_id, turn_id)
            }
            Startup::Done(Err(refusal)) => {
                {
                    let _active = lock_std(&self.active_turn);
                    self.startup.store(false, Ordering::Release);
                }
                drop(client_guard);
                self.release_client_if_requested();
                if self.cancel_requested.load(Ordering::Acquire) {
                    *lock_std(&self.cancel_outcome) =
                        Some(Err(Refused::new(refusal.code, refusal.message.clone())
                            .with_prompt_dispatched(refusal.prompt_dispatched)
                            .with_observed_codes(&refusal)
                            .with_stage(FailureStage::Cancel)));
                    self.cancel_done.notify_one();
                }
                drop_guard.disarm();
                return Err(refusal);
            }
            Startup::Close => {
                {
                    let _active = lock_std(&self.active_turn);
                    self.startup.store(false, Ordering::Release);
                }
                drop(client_guard);
                self.release_client_if_requested();
                drop_guard.disarm();
                return Ok(cancelled_outcome());
            }
            Startup::Cancel => {
                let prompt_dispatched = self.prompt_dispatched.load(Ordering::Acquire);
                {
                    let _active = lock_std(&self.active_turn);
                    self.startup.store(false, Ordering::Release);
                }
                drop(client_guard);
                self.closed.store(true, Ordering::Release);
                let cancel_result = match self
                    .reclaim_tree(ReclaimReason::Cancelled, AbortObservation::Requested)
                    .await
                {
                    Ok(_) => Ok(()),
                    Err(error) => Err(Refused::new(error.code, error.message.clone())
                        .with_prompt_dispatched(prompt_dispatched)
                        .with_observed_codes(&error)
                        .with_stage(FailureStage::Cancel)),
                };
                *lock_std(&self.cancel_outcome) = Some(cancel_result);
                self.cancel_done.notify_one();
                drop_guard.disarm();
                return Ok(cancelled_outcome());
            }
        };
        let mut must_reclaim: Option<(ReclaimReason, AbortObservation)> = None;
        let result = {
            enum Phase {
                Done(Result<TurnOutcome, StreamError>),
                Cancel,
                Close,
            }
            let phase = tokio::select! {
                result = stream_turn(
                    client,
                    self.mode,
                    sink,
                    self.approval_handler.as_ref(),
                    Some(SteerContext {
                        thread_id: &turn_thread_id,
                        turn_id: &turn_id,
                        pending: &self.pending_steer,
                        notify: &self.steer_notify,
                        in_flight: &self.steer_in_flight,
                        poisoned: &self.steer_poisoned,
                    }),
                ) => Phase::Done(result),
                () = self.close_notify.notified() => Phase::Close,
                () = async {
                    loop {
                        self.cancel_notify.notified().await;
                        if self.cancel_requested.load(Ordering::Acquire) {
                            break;
                        }
                    }
                } => Phase::Cancel,
            };
            match phase {
                Phase::Done(Ok(outcome)) => Ok(outcome),
                Phase::Done(Err(StreamError::CleanRefusal(error))) => {
                    Err(error.with_prompt_dispatched(true))
                }
                Phase::Done(Err(StreamError::Fatal(error))) => {
                    let error = error.with_prompt_dispatched(true);
                    let reason = if error.code == Refusal::Timeout {
                        ReclaimReason::Timeout
                    } else if error.code == Refusal::Cancelled {
                        ReclaimReason::Cancelled
                    } else {
                        ReclaimReason::Shutdown
                    };
                    let abort =
                        if matches!(reason, ReclaimReason::Timeout | ReclaimReason::Cancelled) {
                            AbortObservation::Requested
                        } else {
                            AbortObservation::NotRequested
                        };
                    self.closed.store(true, Ordering::Release);
                    must_reclaim = Some((reason, abort));
                    Err(error)
                }
                Phase::Close => Ok(cancelled_outcome()),
                Phase::Cancel => {
                    *lock_std(&self.active_turn) = None;
                    if self.closed.load(Ordering::Acquire) {
                        Ok(cancelled_outcome())
                    } else if self.steer_poisoned.load(Ordering::Acquire)
                        || self.steer_in_flight.load(Ordering::Acquire)
                    {
                        // A steer write was interrupted mid-flight; do not send turn/interrupt
                        // onto a potentially truncated stdio frame.
                        self.closed.store(true, Ordering::Release);
                        must_reclaim =
                            Some((ReclaimReason::Cancelled, AbortObservation::Requested));
                        Ok(cancelled_outcome())
                    } else {
                        let interrupt = async {
                            client
                                .turn_interrupt(&TurnInterruptParams {
                                    thread_id: turn_thread_id.clone(),
                                    turn_id: turn_id.clone(),
                                })
                                .await
                                .map_err(|error| {
                                    sdk_error(error)
                                        .with_default_stage(FailureStage::Cancel)
                                        .with_prompt_dispatched(true)
                                })?;
                            stream_turn(client, self.mode, sink, None, None)
                                .await
                                .map_err(|error| {
                                    error
                                        .into_refused()
                                        .with_default_stage(FailureStage::Stream)
                                        .with_prompt_dispatched(true)
                                })
                        };
                        tokio::select! {
                            result = tokio::time::timeout(CANCEL_DRAIN_BUDGET, interrupt) => {
                                match result {
                                    Ok(Ok(outcome)) => Ok(outcome),
                                    Ok(Err(error)) => {
                                        self.closed.store(true, Ordering::Release);
                                        must_reclaim = Some((
                                            ReclaimReason::Cancelled,
                                            AbortObservation::Requested,
                                        ));
                                        Err(error)
                                    }
                                    Err(_) => {
                                        self.interrupt_expired.store(true, Ordering::Release);
                                        self.closed.store(true, Ordering::Release);
                                        must_reclaim = Some((
                                            ReclaimReason::Timeout,
                                            AbortObservation::Requested,
                                        ));
                                        Ok(cancelled_outcome())
                                    }
                                }
                            }
                            () = self.close_notify.notified() => Ok(cancelled_outcome()),
                        }
                    }
                }
            }
        };
        *lock_std(&self.active_turn) = None;
        self.fail_pending_steers().await;
        drop(client_guard);
        let result = if let Some((reason, abort)) = must_reclaim {
            match self.reclaim_tree(reason, abort).await {
                Ok(_) => result,
                Err(reclaim_error) => Err(reclaim_error
                    .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))),
            }
        } else {
            self.release_client_if_requested();
            result
        };
        if self.cancel_requested.load(Ordering::Acquire) {
            let cancel_result = if self.interrupt_expired.load(Ordering::Acquire) {
                if let Err(error) = &result
                    && matches!(
                        error.code,
                        Refusal::DescendantsAlive | Refusal::ReclaimUnverified
                    )
                {
                    Err(Refused::new(error.code, error.message.clone())
                        .with_prompt_dispatched(error.prompt_dispatched)
                        .with_observed_codes(error)
                        .with_stage(FailureStage::Reclaim))
                } else {
                    Err(Refused::from(Refusal::Timeout)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire)))
                }
            } else {
                result.as_ref().map(|_| ()).map_err(|error| {
                    Refused::new(error.code, error.message.clone())
                        .with_prompt_dispatched(error.prompt_dispatched)
                        .with_observed_codes(error)
                        .with_stage(FailureStage::Cancel)
                })
            };
            *lock_std(&self.cancel_outcome) = Some(cancel_result);
            self.cancel_done.notify_one();
        }
        drop_guard.disarm();
        result
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(
                Refused::from(Refusal::HandleClosed).with_stage(FailureStage::PromptDispatch)
            );
        }
        {
            let active = lock_std(&self.active_turn);
            if active.is_none() {
                return Err(
                    Refused::new(Refusal::InvalidInput, "no active turn to steer")
                        .with_stage(FailureStage::PromptDispatch),
                );
            }
        }
        let (sender, receiver) = oneshot::channel();
        lock_std(&self.pending_steer).push(SteerRequest {
            prompt,
            reply: sender,
        });
        self.steer_notify.notify_one();
        match tokio::time::timeout(STEER_WAIT_BUDGET, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Refused::new(
                Refusal::InvalidInput,
                "codex turn ended before steer was delivered",
            )
            .with_stage(FailureStage::PromptDispatch)),
            Err(_) => Err(Refused::from(Refusal::Timeout).with_stage(FailureStage::PromptDispatch)),
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refused::from(Refusal::HandleClosed).with_stage(FailureStage::Cancel));
        }
        {
            let active = lock_std(&self.active_turn);
            if active.is_none() && !self.startup.load(Ordering::Acquire) {
                return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
            }
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Cancel));
        }
        let settled = self.cancel_done.notified();
        tokio::pin!(settled);
        self.cancel_notify.notify_one();
        tokio::select! {
            () = &mut settled => {
                let outcome = { lock_std(&self.cancel_outcome).take() };
                outcome
                    .ok_or_else(|| Refused::from(Refusal::Timeout)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire)))
                    .and_then(std::convert::identity)
            }
            () = self.close_notify.notified() => Err(Refused::from(Refusal::HandleClosed)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))),
            () = tokio::time::sleep(CANCEL_WAIT_BUDGET) => Err(Refused::from(Refusal::Timeout)
                .with_stage(FailureStage::Cancel)
                .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))),
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.reclaim.proof() {
            self.release_client_now();
            ensure_reclaimed(&proof)?;
            return Ok(proof);
        }
        let active = lock_std(&self.active_turn).is_some()
            || self.startup.load(Ordering::Acquire)
            || self.cancel_requested.load(Ordering::Acquire);
        self.closed.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
        self.close_notify.notify_one();
        let _turning = tokio::time::timeout(Duration::from_secs(2), self.turning.lock())
            .await
            .ok();
        if let Some(proof) = self.reclaim.proof() {
            self.release_client_now();
            ensure_reclaimed(&proof)?;
            return Ok(proof);
        }
        self.close_notify.notify_waiters();
        self.close_notify.notify_one();
        *lock_std(&self.active_turn) = None;
        let (reason, abort) = if active {
            (ReclaimReason::Cancelled, AbortObservation::Requested)
        } else {
            (ReclaimReason::Shutdown, AbortObservation::NotRequested)
        };
        let reclaimed = self.reclaim_tree(reason, abort).await;
        let cancel_result = reclaimed.as_ref().map(|_| ()).map_err(|error| {
            Refused::new(error.code, error.message.clone())
                .with_prompt_dispatched(self.prompt_dispatched.load(Ordering::Acquire))
                .with_observed_codes(error)
                .with_stage(FailureStage::Reclaim)
        });
        *lock_std(&self.cancel_outcome) = Some(cancel_result);
        self.cancel_done.notify_one();
        let proof = reclaimed?;
        ensure_reclaimed(&proof)?;
        Ok(proof)
    }
}

fn cancelled_outcome() -> TurnOutcome {
    TurnOutcome {
        stop: StopReason::Cancelled,
        usage: None,
    }
}

enum StreamError {
    CleanRefusal(Refused),
    Fatal(Refused),
}

impl StreamError {
    fn into_refused(self) -> Refused {
        match self {
            Self::CleanRefusal(error) | Self::Fatal(error) => error,
        }
    }
}

async fn stream_turn(
    client: &mut AsyncClient,
    mode: PermissionMode,
    sink: &mut dyn FrameSink,
    approval_handler: Option<&Arc<dyn ApprovalHandler>>,
    steer: Option<SteerContext<'_>>,
) -> Result<TurnOutcome, StreamError> {
    let mut usage = None;
    let mut streamed_command_items = HashSet::new();
    let mut pending_refusal: Option<Refused> = None;
    let mut pending_refusal_deadline: Option<Instant> = None;
    loop {
        let remaining_refusal_budget = pending_refusal_deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if remaining_refusal_budget.is_some_and(|remaining| remaining.is_zero())
            && let Some(refusal) = pending_refusal.take()
        {
            return Err(StreamError::Fatal(
                refusal.with_default_stage(FailureStage::Stream),
            ));
        }
        let message = match steer {
            Some(steer) => {
                let mut steered = false;
                let result = tokio::select! {
                    biased;
                    () = steer.notify.notified() => {
                        steered = true;
                        None
                    }
                    message = async {
                        match remaining_refusal_budget {
                            Some(budget) => tokio::time::timeout(budget, client.next_message())
                                .await
                                .map_err(|_| ()),
                            None => Ok(client.next_message().await),
                        }
                    } => Some(message),
                };
                if steered {
                    deliver_steers(client, steer)
                        .await
                        .map_err(StreamError::Fatal)?;
                    continue;
                }
                match result.expect("message branch yields a result") {
                    Ok(message) => message,
                    Err(()) => {
                        let refusal = pending_refusal.take().unwrap_or_else(|| {
                            Refused::from(Refusal::Timeout).with_stage(FailureStage::Stream)
                        });
                        return Err(StreamError::Fatal(
                            refusal.with_default_stage(FailureStage::Stream),
                        ));
                    }
                }
            }
            None => match remaining_refusal_budget {
                Some(budget) => match tokio::time::timeout(budget, client.next_message()).await {
                    Ok(message) => message,
                    Err(_) => {
                        let refusal = pending_refusal.take().unwrap_or_else(|| {
                            Refused::from(Refusal::Timeout).with_stage(FailureStage::Stream)
                        });
                        return Err(StreamError::Fatal(
                            refusal.with_default_stage(FailureStage::Stream),
                        ));
                    }
                },
                None => client.next_message().await,
            },
        };
        let Some(message) = message.map_err(|error| {
            StreamError::Fatal(sdk_error(error).with_default_stage(FailureStage::Stream))
        })?
        else {
            return Err(StreamError::Fatal(
                Refused::from(Refusal::ProtocolError).with_stage(FailureStage::Stream),
            ));
        };
        match message {
            ServerMessage::Request { id, request } => {
                if mode == PermissionMode::Interactive {
                    if let Some(refusal) =
                        respond_interactive_request(client, id, request, approval_handler)
                            .await
                            .map_err(|error| {
                                StreamError::Fatal(error.with_default_stage(FailureStage::Approval))
                            })?
                        && pending_refusal.is_none()
                    {
                        pending_refusal_deadline = Some(Instant::now() + CANCEL_DRAIN_BUDGET);
                        pending_refusal = Some(refusal);
                    }
                } else {
                    respond_request(client, id, request, mode)
                        .await
                        .map_err(|error| {
                            StreamError::Fatal(error.with_default_stage(FailureStage::Approval))
                        })?;
                }
            }
            ServerMessage::Notification(notification) => {
                if let Notification::ThreadTokenUsageUpdated(update) = &notification {
                    let reported = codex_usage(update);
                    sink.push(TurnFrame::Usage {
                        usage: UsageFrame::from(reported),
                    })
                    .map_err(|error| {
                        StreamError::Fatal(error.with_default_stage(FailureStage::Stream))
                    })?;
                    usage = Some(reported);
                }
                if let Notification::Error(error) = &notification
                    && let Some(refusal) = error_notification_refusal(error)
                {
                    return Err(StreamError::Fatal(refusal));
                }
                if let Some(frame) = notification_frame(&notification, &mut streamed_command_items)
                {
                    sink.push(frame).map_err(|error| {
                        StreamError::Fatal(error.with_default_stage(FailureStage::Stream))
                    })?;
                }
                if let Notification::TurnCompleted(completed) = notification {
                    if let Some(refusal) = pending_refusal.take() {
                        return Err(StreamError::CleanRefusal(
                            refusal.with_default_stage(FailureStage::Stream),
                        ));
                    }
                    return Ok(TurnOutcome {
                        stop: match completed.turn.status {
                            TurnStatus::Completed => StopReason::EndTurn,
                            TurnStatus::Interrupted => StopReason::Cancelled,
                            TurnStatus::Failed => {
                                return Err(StreamError::Fatal(
                                    completed
                                        .turn
                                        .error
                                        .as_ref()
                                        .map_or_else(
                                            || {
                                                Refused::from(Refusal::ProtocolError)
                                                    .with_stage(FailureStage::Stream)
                                            },
                                            turn_error,
                                        )
                                        .with_default_stage(FailureStage::Stream),
                                ));
                            }
                            TurnStatus::InProgress => {
                                return Err(StreamError::Fatal(
                                    Refused::from(Refusal::ProtocolError)
                                        .with_stage(FailureStage::Stream),
                                ));
                            }
                        },
                        usage,
                    });
                }
            }
        }
    }
}

async fn codex_approval_decision(
    handler: Option<&Arc<dyn ApprovalHandler>>,
    request: ApprovalRequest,
) -> ApprovalDecision {
    let Some(handler) = handler else {
        return ApprovalDecision::DenyOnce;
    };
    match handler.approve(request).await {
        Ok(decision) => decision,
        Err(_) => ApprovalDecision::DenyOnce,
    }
}

fn approval_request_id(candidates: &[&str], fallback: &str) -> String {
    candidates
        .iter()
        .find(|value| !value.is_empty())
        .map_or_else(|| fallback.to_owned(), |value| (*value).to_owned())
}

fn is_allow(decision: &ApprovalDecision) -> bool {
    matches!(
        decision,
        ApprovalDecision::AllowOnce | ApprovalDecision::AllowAlways
    )
}

fn codex_user_input_answers(
    questions: &[codex_codes::ToolRequestUserInputQuestion],
    text: &str,
) -> Result<std::collections::BTreeMap<String, codex_codes::ToolRequestUserInputAnswer>, Refused> {
    let mut answers = std::collections::BTreeMap::new();
    let key_for = |question: &codex_codes::ToolRequestUserInputQuestion| {
        if question.id.is_empty() {
            "answer".to_owned()
        } else {
            question.id.clone()
        }
    };
    if questions.len() <= 1 {
        let key = questions
            .first()
            .map(key_for)
            .unwrap_or_else(|| "answer".to_owned());
        answers.insert(
            key,
            codex_codes::ToolRequestUserInputAnswer {
                answers: vec![text.to_owned()],
            },
        );
        return Ok(answers);
    }
    let mut keys = Vec::with_capacity(questions.len());
    for question in questions {
        let key = key_for(question);
        if keys.contains(&key) {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "codex user input questions must have unique ids",
            ));
        }
        keys.push(key);
    }
    let mapping = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(mapping)) => mapping,
        _ => {
            return Err(Refused::new(
                Refusal::InvalidInput,
                "codex multi-question user input must be a JSON object keyed by question id",
            ));
        }
    };
    for key in keys {
        let Some(value) = mapping.get(&key) else {
            continue;
        };
        let values = match value {
            serde_json::Value::String(single) => vec![single.clone()],
            serde_json::Value::Array(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    let Some(item) = item.as_str() else {
                        return Err(Refused::new(
                            Refusal::InvalidInput,
                            "codex user input answer must be a string or array of strings",
                        ));
                    };
                    values.push(item.to_owned());
                }
                values
            }
            _ => {
                return Err(Refused::new(
                    Refusal::InvalidInput,
                    "codex user input answer must be a string or array of strings",
                ));
            }
        };
        answers.insert(
            key,
            codex_codes::ToolRequestUserInputAnswer { answers: values },
        );
    }
    Ok(answers)
}

async fn respond_interactive_request(
    client: &mut AsyncClient,
    id: codex_codes::RequestId,
    request: ServerRequest,
    handler: Option<&Arc<dyn ApprovalHandler>>,
) -> Result<Option<Refused>, Refused> {
    match request {
        ServerRequest::CmdExecApproval(params) => {
            let request = ApprovalRequest::new(
                approval_request_id(
                    &[
                        &params.approval_id.clone().unwrap_or_default(),
                        &params.item_id,
                    ],
                    "codex-command-approval",
                ),
                ApprovalKind::CommandExecution,
                params
                    .command
                    .clone()
                    .unwrap_or_else(|| "Run command".to_owned()),
            )
            .with_detail(Some(json!({
                "command": params.command,
                "cwd": params.cwd,
                "reason": params.reason,
            })));
            let decision = codex_approval_decision(handler, request).await;
            let response = match decision {
                ApprovalDecision::AllowOnce => {
                    codex_codes::CommandExecutionRequestApprovalResponse::accept()
                }
                ApprovalDecision::AllowAlways => {
                    codex_codes::CommandExecutionRequestApprovalResponse::accept_for_session()
                }
                ApprovalDecision::Cancel => {
                    codex_codes::CommandExecutionRequestApprovalResponse::cancel()
                }
                _ => codex_codes::CommandExecutionRequestApprovalResponse::decline(),
            };
            client.respond(id, &response).await.map_err(sdk_error)?;
            Ok(None)
        }
        ServerRequest::FileChangeApproval(params) => {
            let request = ApprovalRequest::new(
                approval_request_id(&[&params.item_id], "codex-file-change-approval"),
                ApprovalKind::FileChange,
                params
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Apply file change".to_owned()),
            )
            .with_detail(Some(json!({
                "grantRoot": params.grant_root,
                "reason": params.reason,
            })));
            let decision = codex_approval_decision(handler, request).await;
            let response = match decision {
                ApprovalDecision::AllowOnce => {
                    codex_codes::FileChangeRequestApprovalResponse::accept()
                }
                ApprovalDecision::AllowAlways => {
                    codex_codes::FileChangeRequestApprovalResponse::accept_for_session()
                }
                ApprovalDecision::Cancel => {
                    codex_codes::FileChangeRequestApprovalResponse::cancel()
                }
                _ => codex_codes::FileChangeRequestApprovalResponse::decline(),
            };
            client.respond(id, &response).await.map_err(sdk_error)?;
            Ok(None)
        }
        ServerRequest::ApplyPatchApproval(params) => {
            let request = ApprovalRequest::new(
                approval_request_id(&[&params.call_id], "codex-apply-patch-approval"),
                ApprovalKind::FileChange,
                params
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Apply patch".to_owned()),
            )
            .with_detail(Some(json!({
                "reason": params.reason,
                "grantRoot": params.grant_root,
            })));
            let decision = codex_approval_decision(handler, request).await;
            let response = match decision {
                ApprovalDecision::AllowOnce => codex_codes::ApplyPatchApprovalResponse::approved(),
                ApprovalDecision::AllowAlways => {
                    codex_codes::ApplyPatchApprovalResponse::approved_for_session()
                }
                ApprovalDecision::Cancel => codex_codes::ApplyPatchApprovalResponse::abort(),
                _ => codex_codes::ApplyPatchApprovalResponse::denied("denied by approval handler"),
            };
            client.respond(id, &response).await.map_err(sdk_error)?;
            Ok(None)
        }
        ServerRequest::ExecCommandApproval(params) => {
            let title = if params.command.is_empty() {
                "Run command".to_owned()
            } else {
                params.command.join(" ")
            };
            let request = ApprovalRequest::new(
                approval_request_id(&[&params.call_id], "codex-exec-command-approval"),
                ApprovalKind::CommandExecution,
                title,
            )
            .with_detail(Some(json!({
                "command": params.command,
                "cwd": params.cwd,
                "reason": params.reason,
            })));
            let decision = codex_approval_decision(handler, request).await;
            let response = match decision {
                ApprovalDecision::AllowOnce => codex_codes::ExecCommandApprovalResponse::approved(),
                ApprovalDecision::AllowAlways => {
                    codex_codes::ExecCommandApprovalResponse::approved_for_session()
                }
                ApprovalDecision::Cancel => codex_codes::ExecCommandApprovalResponse::abort(),
                _ => codex_codes::ExecCommandApprovalResponse::denied("denied by approval handler"),
            };
            client.respond(id, &response).await.map_err(sdk_error)?;
            Ok(None)
        }
        ServerRequest::PermissionsRequestApproval(params) => {
            let permissions =
                serde_json::to_value(&params.permissions).unwrap_or_else(|_| json!({}));
            let request = ApprovalRequest::new(
                approval_request_id(&[&params.item_id], "codex-permissions-approval"),
                ApprovalKind::Permissions,
                params
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Grant permissions".to_owned()),
            )
            .with_detail(Some(json!({
                "permissions": permissions,
                "reason": params.reason,
                "itemId": params.item_id,
                "cwd": params.cwd,
            })));
            let decision = codex_approval_decision(handler, request).await;
            if is_allow(&decision) {
                let granted = codex_codes::GrantedPermissionProfile {
                    file_system: params.permissions.file_system,
                    network: params.permissions.network,
                };
                let scope = serde_json::to_value(match decision {
                    ApprovalDecision::AllowAlways => codex_codes::PermissionGrantScope::Session,
                    _ => codex_codes::PermissionGrantScope::Turn,
                })
                .ok();
                client
                    .respond(
                        id,
                        &codex_codes::PermissionsRequestApprovalResponse {
                            permissions: granted,
                            scope,
                            strict_auto_review: None,
                        },
                    )
                    .await
                    .map_err(sdk_error)?;
                Ok(None)
            } else {
                client
                    .respond_error(id, -32000, "permission request denied")
                    .await
                    .map_err(sdk_error)?;
                Ok(None)
            }
        }
        ServerRequest::ToolRequestUserInput(params) => {
            let title = params
                .questions
                .first()
                .map(|question| question.question.clone())
                .filter(|question| !question.is_empty())
                .unwrap_or_else(|| "User input requested".to_owned());
            let request = ApprovalRequest::new(
                approval_request_id(&[&params.item_id], "codex-user-input"),
                ApprovalKind::UserInput,
                title,
            )
            .with_detail(Some(json!({ "questions": params.questions })));
            let decision = codex_approval_decision(handler, request).await;
            let answers = match decision {
                ApprovalDecision::UserInput { text } => {
                    match codex_user_input_answers(&params.questions, &text) {
                        Ok(answers) => answers,
                        Err(refusal) => {
                            client
                                .respond_error(id, -32602, "invalid user input answer")
                                .await
                                .map_err(sdk_error)?;
                            return Ok(Some(refusal));
                        }
                    }
                }
                ApprovalDecision::Cancel => {
                    client
                        .respond_error(id, -32000, "user input cancelled")
                        .await
                        .map_err(sdk_error)?;
                    return Ok(Some(
                        Refused::from(Refusal::Cancelled).with_stage(FailureStage::Approval),
                    ));
                }
                _ => std::collections::BTreeMap::new(),
            };
            client
                .respond(id, &codex_codes::ToolRequestUserInputResponse { answers })
                .await
                .map_err(sdk_error)?;
            Ok(None)
        }
        other => {
            respond_request(client, id, other, PermissionMode::Interactive).await?;
            Ok(None)
        }
    }
}

fn codex_usage(update: &codex_codes::ThreadTokenUsageUpdatedNotification) -> Usage {
    let last = &update.token_usage.last;
    let positive = |value: i64| u64::try_from(value).ok().filter(|value| *value > 0);
    Usage {
        input_tokens: u64::try_from(last.input_tokens).unwrap_or(0),
        output_tokens: u64::try_from(last.output_tokens).unwrap_or(0),
        cache_read_tokens: positive(last.cached_input_tokens),
        cache_write_tokens: last.cache_write_input_tokens.and_then(positive),
        reasoning_tokens: positive(last.reasoning_output_tokens),
        cost_usd: None,
        context_window_used: positive(last.total_tokens),
        context_window_size: update.token_usage.model_context_window.and_then(positive),
    }
}

fn codex_plan_text(update: &codex_codes::TurnPlanUpdatedNotification) -> String {
    let mut lines = Vec::new();
    if let Some(explanation) = update
        .explanation
        .as_deref()
        .filter(|explanation| !explanation.is_empty())
    {
        lines.push(explanation.to_owned());
    }
    for step in &update.plan {
        lines.push(format!("[{}] {}", json_status_str(&step.status), step.step));
    }
    lines.join("\n")
}

fn notification_frame(
    notification: &Notification,
    streamed_command_items: &mut HashSet<String>,
) -> Option<TurnFrame> {
    match notification {
        Notification::AgentMessageDelta(delta) => Some(TurnFrame::Text {
            delta: delta.delta.clone(),
        }),
        Notification::ReasoningDelta(delta) => Some(TurnFrame::Thought {
            delta: delta.delta.clone(),
        }),
        Notification::ReasoningTextDelta(delta) => Some(TurnFrame::Thought {
            delta: delta.delta.clone(),
        }),
        Notification::CmdOutputDelta(delta) => {
            streamed_command_items.insert(delta.item_id.clone());
            Some(TurnFrame::ToolCallUpdate {
                id: delta.item_id.clone(),
                output: delta.delta.clone(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            })
        }
        Notification::FileChangeOutputDelta(delta) => Some(TurnFrame::ToolCallUpdate {
            id: delta.item_id.clone(),
            output: delta.delta.clone(),
            status: None,
            is_error: None,
            exit_code: None,
            diff: Some(delta.delta.clone()),
        }),
        Notification::TurnDiffUpdated(update) => Some(TurnFrame::ToolCallUpdate {
            id: if update.turn_id.is_empty() {
                "turn-diff".to_owned()
            } else {
                update.turn_id.clone()
            },
            output: String::new(),
            status: None,
            is_error: None,
            exit_code: None,
            diff: Some(update.diff.clone()),
        }),
        Notification::TurnPlanUpdated(update) => Some(TurnFrame::Plan {
            text: codex_plan_text(update),
        }),
        Notification::ItemStarted(item) => item_frame(&item.item, true),
        Notification::ItemCompleted(item) => {
            let suppress = matches!(
                &item.item.payload,
                codex_codes::ThreadItemPayload::CommandExecution { id, .. }
                    if streamed_command_items.remove(id)
            );
            item_frame_with(&item.item, false, suppress)
        }
        _ => None,
    }
}

fn json_status_str<T: serde::Serialize>(status: &T) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn item_frame(item: &codex_codes::ThreadItem, started: bool) -> Option<TurnFrame> {
    item_frame_with(item, started, false)
}

fn item_frame_with(
    item: &codex_codes::ThreadItem,
    started: bool,
    suppress_command_output: bool,
) -> Option<TurnFrame> {
    match &item.payload {
        codex_codes::ThreadItemPayload::CommandExecution {
            id,
            command,
            aggregated_output,
            exit_code,
            status,
            ..
        } => {
            if started {
                Some(TurnFrame::ToolCall {
                    id: id.clone(),
                    name: "commandExecution".to_owned(),
                    input: json!({ "command": command }),
                })
            } else {
                let mapped_status = match status {
                    codex_codes::CommandExecutionStatus::InProgress => ToolCallStatus::Running,
                    codex_codes::CommandExecutionStatus::Completed => ToolCallStatus::Completed,
                    codex_codes::CommandExecutionStatus::Failed
                    | codex_codes::CommandExecutionStatus::Declined => ToolCallStatus::Failed,
                };
                Some(TurnFrame::ToolCallUpdate {
                    id: id.clone(),
                    output: if suppress_command_output {
                        String::new()
                    } else {
                        aggregated_output.clone().unwrap_or_default()
                    },
                    status: Some(mapped_status),
                    is_error: match mapped_status {
                        ToolCallStatus::Failed => Some(true),
                        ToolCallStatus::Completed => Some(false),
                        _ => None,
                    },
                    exit_code: exit_code.and_then(|code| i32::try_from(code).ok()),
                    diff: None,
                })
            }
        }
        codex_codes::ThreadItemPayload::McpToolCall {
            id,
            server,
            tool,
            arguments,
            result,
            error,
            status,
            ..
        } => {
            if started {
                Some(TurnFrame::ToolCall {
                    id: id.clone(),
                    name: "mcpToolCall".to_owned(),
                    input: json!({
                        "server": server,
                        "tool": tool,
                        "arguments": arguments,
                    }),
                })
            } else {
                let output = if let Some(error) = error {
                    error.message.clone()
                } else if let Some(result) = result {
                    if !result.content.is_empty() {
                        let texts: Vec<&str> = result
                            .content
                            .iter()
                            .filter_map(|block| {
                                let object = block.as_object()?;
                                (object.get("type").and_then(serde_json::Value::as_str)
                                    == Some("text"))
                                .then(|| object.get("text").and_then(serde_json::Value::as_str))
                                .flatten()
                            })
                            .collect();
                        if !texts.is_empty() {
                            texts.join("\n")
                        } else {
                            serde_json::to_string(&result.content).unwrap_or_default()
                        }
                    } else if let Some(structured) = &result.structured_content {
                        structured.to_string()
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                let mapped_status = match status {
                    codex_codes::McpToolCallStatus::InProgress => ToolCallStatus::Running,
                    codex_codes::McpToolCallStatus::Completed => ToolCallStatus::Completed,
                    codex_codes::McpToolCallStatus::Failed => ToolCallStatus::Failed,
                };
                let failed = error.is_some() || mapped_status == ToolCallStatus::Failed;
                Some(TurnFrame::ToolCallUpdate {
                    id: id.clone(),
                    output,
                    status: Some(if failed {
                        ToolCallStatus::Failed
                    } else {
                        mapped_status
                    }),
                    is_error: Some(failed),
                    exit_code: None,
                    diff: None,
                })
            }
        }
        codex_codes::ThreadItemPayload::FileChange {
            id,
            changes,
            status,
        } => {
            if started {
                let entries: Vec<serde_json::Value> = changes
                    .iter()
                    .map(|change| {
                        json!({
                            "path": change.path,
                            "kind": change.kind,
                            "diff": change.diff,
                        })
                    })
                    .collect();
                Some(TurnFrame::ToolCall {
                    id: id.clone(),
                    name: "fileChange".to_owned(),
                    input: json!({ "changes": entries }),
                })
            } else {
                let mapped_status = match status {
                    codex_codes::PatchApplyStatus::InProgress => ToolCallStatus::Running,
                    codex_codes::PatchApplyStatus::Completed => ToolCallStatus::Completed,
                    codex_codes::PatchApplyStatus::Failed
                    | codex_codes::PatchApplyStatus::Declined => ToolCallStatus::Failed,
                };
                let joined = changes
                    .iter()
                    .map(|change| change.diff.as_str())
                    .filter(|diff| !diff.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                Some(TurnFrame::ToolCallUpdate {
                    id: id.clone(),
                    output: json_status_str(status),
                    status: Some(mapped_status),
                    is_error: match mapped_status {
                        ToolCallStatus::Failed => Some(true),
                        ToolCallStatus::Completed => Some(false),
                        _ => None,
                    },
                    exit_code: None,
                    diff: (!joined.is_empty()).then_some(joined),
                })
            }
        }
        codex_codes::ThreadItemPayload::DynamicToolCall {
            id,
            namespace,
            tool,
            arguments,
            content_items,
            status,
            success,
            ..
        } => {
            if started {
                let mut input = serde_json::Map::new();
                if let Some(namespace) = namespace {
                    input.insert("namespace".to_owned(), json!(namespace));
                }
                input.insert("tool".to_owned(), json!(tool));
                input.insert("arguments".to_owned(), arguments.clone());
                Some(TurnFrame::ToolCall {
                    id: id.clone(),
                    name: "dynamicToolCall".to_owned(),
                    input: serde_json::Value::Object(input),
                })
            } else {
                let output = content_items
                    .as_ref()
                    .filter(|items| !items.is_empty())
                    .map(|items| {
                        let texts: Vec<&str> = items
                            .iter()
                            .filter_map(|item| match item {
                                codex_codes::DynamicToolCallOutputContentItem::InputText {
                                    text,
                                } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect();
                        if !texts.is_empty() {
                            texts.join("\n")
                        } else {
                            serde_json::to_string(items).unwrap_or_default()
                        }
                    })
                    .unwrap_or_else(|| json_status_str(status));
                let mapped_status = match status {
                    codex_codes::DynamicToolCallStatus::InProgress => ToolCallStatus::Running,
                    codex_codes::DynamicToolCallStatus::Completed => ToolCallStatus::Completed,
                    codex_codes::DynamicToolCallStatus::Failed => ToolCallStatus::Failed,
                };
                let failed = mapped_status == ToolCallStatus::Failed || success == &Some(false);
                Some(TurnFrame::ToolCallUpdate {
                    id: id.clone(),
                    output,
                    status: Some(if failed {
                        ToolCallStatus::Failed
                    } else {
                        mapped_status
                    }),
                    is_error: match (failed, mapped_status) {
                        (true, _) => Some(true),
                        (false, ToolCallStatus::Completed) => Some(false),
                        _ => None,
                    },
                    exit_code: None,
                    diff: None,
                })
            }
        }
        codex_codes::ThreadItemPayload::WebSearch {
            id,
            query,
            action,
            results,
        } => {
            if started {
                let mut input = serde_json::Map::new();
                input.insert("query".to_owned(), json!(query));
                if let Some(action) = action {
                    input.insert(
                        "action".to_owned(),
                        serde_json::to_value(action).unwrap_or(serde_json::Value::Null),
                    );
                }
                Some(TurnFrame::ToolCall {
                    id: id.clone(),
                    name: "webSearch".to_owned(),
                    input: serde_json::Value::Object(input),
                })
            } else {
                let output = results
                    .as_ref()
                    .filter(|items| !items.is_empty())
                    .and_then(|items| serde_json::to_string(items).ok())
                    .unwrap_or_default();
                Some(TurnFrame::ToolCallUpdate {
                    id: id.clone(),
                    output,
                    status: None,
                    is_error: None,
                    exit_code: None,
                    diff: None,
                })
            }
        }
        _ => None,
    }
}

fn classify_account_state(account_present: bool, requires_openai_auth: bool) -> HostAuthStatus {
    if account_present {
        HostAuthStatus::Ready
    } else if requires_openai_auth {
        HostAuthStatus::Unavailable
    } else {
        HostAuthStatus::Unobserved
    }
}

fn classify_account_read(
    result: Result<GetAccountResponse, codex_codes::Error>,
) -> Result<HostAuthStatus, Refused> {
    let response = match result {
        Ok(response) => response,
        Err(codex_codes::Error::JsonRpc { code: -32601, .. }) => {
            return Ok(HostAuthStatus::Unobserved);
        }
        Err(error) => {
            return Err(sdk_error(error).with_default_stage(FailureStage::AuthCheck));
        }
    };
    // Read only presence and the OpenAI-auth requirement; never retain identity fields.
    let status = classify_account_state(response.account.is_some(), response.requires_openai_auth);
    if status == HostAuthStatus::Unavailable {
        Err(host_auth_unavailable())
    } else {
        Ok(status)
    }
}

async fn read_host_auth(client: &mut AsyncClient) -> Result<HostAuthStatus, Refused> {
    let result = tokio::time::timeout(
        HANDSHAKE_REQUEST_BUDGET,
        client.account_read(&GetAccountParams {
            refresh_token: Some(false),
        }),
    )
    .await
    .map_err(|_| timeout_refusal(FailureStage::AuthCheck))?;
    classify_account_read(result)
}

fn is_unauthorized_turn_error(error: &codex_codes::TurnError) -> bool {
    error
        .codex_error_info
        .as_ref()
        .is_some_and(is_auth_error_info)
}

fn turn_error(error: &codex_codes::TurnError) -> Refused {
    if is_unauthorized_turn_error(error) {
        return host_auth_unavailable();
    }
    let raw = match error
        .additional_details
        .as_deref()
        .filter(|details| !details.is_empty())
    {
        Some(details) => format!("{} {details}", error.message),
        None => error.message.clone(),
    };
    let structured = error.codex_error_info.as_ref().and_then(codex_error_code);
    upstream_refusal_for(
        structured.unwrap_or(Refusal::ProtocolError),
        Refusal::ProtocolError,
        "codex turn failed",
        &raw,
    )
    .with_stage(FailureStage::Stream)
}

fn error_notification_refusal(error: &codex_codes::ErrorNotification) -> Option<Refused> {
    let http_auth = error
        .error
        .codex_error_info
        .as_ref()
        .is_some_and(is_http_auth_status);
    if http_auth || (!error.will_retry && is_unauthorized_turn_error(&error.error)) {
        Some(host_auth_unavailable())
    } else {
        None
    }
}

pub(crate) fn sdk_error(error: codex_codes::Error) -> Refused {
    let protocol_code = match &error {
        codex_codes::Error::JsonRpc { code, .. } => Some(*code),
        _ => None,
    };
    if is_unauthorized_error(&error) {
        let auth = host_auth_unavailable();
        return match protocol_code {
            Some(code) => auth.with_protocol_code(code),
            None => auth,
        };
    }
    let exit_code = match &error {
        codex_codes::Error::ProcessFailed(code, _) => Some(*code),
        _ => None,
    };
    let refusal = match &error {
        codex_codes::Error::BinaryNotFound { .. } => Refused {
            code: Refusal::NotInstalled,
            message: "codex runtime is not installed".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        codex_codes::Error::JsonRpc { code: -32602, .. } => Refused {
            code: Refusal::InvalidInput,
            message: "codex rejected the request parameters".to_owned(),
            source: None,
            prompt_dispatched: false,
        },
        _ => {
            let structured =
                codex_error_info_from_error(&error).and_then(|info| codex_error_code(&info));
            upstream_refusal_for(
                structured.unwrap_or(Refusal::ProtocolError),
                Refusal::ProtocolError,
                "codex SDK request failed",
                &codex_error_message(&error),
            )
        }
    };
    match (exit_code, protocol_code) {
        (Some(code), _) => refusal.with_exit_code(code),
        (None, Some(code)) => refusal.with_protocol_code(code),
        (None, None) => refusal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn multi_question_fixture() -> Vec<codex_codes::ToolRequestUserInputQuestion> {
        vec![
            codex_codes::ToolRequestUserInputQuestion {
                header: "First".to_owned(),
                id: "q1".to_owned(),
                is_other: None,
                is_secret: None,
                options: None,
                question: "First value?".to_owned(),
            },
            codex_codes::ToolRequestUserInputQuestion {
                header: "Second".to_owned(),
                id: "q2".to_owned(),
                is_other: None,
                is_secret: None,
                options: None,
                question: "Second value?".to_owned(),
            },
        ]
    }

    #[test]
    fn codex_user_input_answers_refuses_non_object_multi_question_input() {
        let questions = multi_question_fixture();
        for text in [
            "ambiguous",
            r#"{"q1":"#,
            "42",
            r#"["a"]"#,
            "null",
            "true",
            r#""hello""#,
        ] {
            let error = codex_user_input_answers(&questions, text)
                .expect_err("multi-question input must be a JSON object");
            assert_eq!(error.code, Refusal::InvalidInput, "{text}");
            assert_eq!(
                error.message,
                "codex multi-question user input must be a JSON object keyed by question id",
                "{text}"
            );
        }
    }

    #[test]
    fn codex_user_input_answers_refuses_colliding_question_keys() {
        let mut questions = multi_question_fixture();
        questions[0].id.clear();
        questions[1].id.clear();
        let error = codex_user_input_answers(&questions, r#"{"answer":"x"}"#)
            .expect_err("duplicate empty ids must collide");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(
            error.message,
            "codex user input questions must have unique ids"
        );

        questions[0].id = "q1".to_owned();
        questions[1].id = "q1".to_owned();
        assert_eq!(
            codex_user_input_answers(&questions, r#"{"q1":"x"}"#)
                .expect_err("duplicate ids must collide")
                .code,
            Refusal::InvalidInput
        );

        questions[0].id.clear();
        questions[1].id = "answer".to_owned();
        assert_eq!(
            codex_user_input_answers(&questions, r#"{"answer":"x"}"#)
                .expect_err("empty id fallback must collide with literal answer id")
                .code,
            Refusal::InvalidInput
        );

        questions[0].id.clear();
        questions[1].id = "q2".to_owned();
        let answers = codex_user_input_answers(&questions, r#"{"answer":"x","q2":["y"]}"#)
            .expect("unique empty id maps to answer");
        assert_eq!(answers["answer"].answers, vec!["x"]);
        assert_eq!(answers["q2"].answers, vec!["y"]);
    }

    #[test]
    fn codex_user_input_answers_maps_json_objects_and_rejects_malformed_values() {
        let questions = multi_question_fixture();
        let answers =
            codex_user_input_answers(&questions, r#"{"q1":"alpha","q2":["beta","gamma"]}"#)
                .expect("structured mapping");
        assert_eq!(answers["q1"].answers, vec!["alpha"]);
        assert_eq!(answers["q2"].answers, vec!["beta", "gamma"]);

        for text in [
            r#"{"q1":7,"q2":"ok"}"#,
            r#"{"q1":"ok","q2":["ok",1]}"#,
            r#"{"q1":null,"q2":"ok"}"#,
        ] {
            let error = codex_user_input_answers(&questions, text)
                .expect_err("malformed JSON values must be refused");
            assert_eq!(error.code, Refusal::InvalidInput);
            assert_eq!(
                error.message,
                "codex user input answer must be a string or array of strings"
            );
        }
    }

    #[test]
    fn invalid_params_rpc_errors_map_to_invalid_input() {
        let invalid = codex_codes::Error::JsonRpc {
            code: -32602,
            message: "InvalidParams".to_owned(),
            data: None,
        };
        let refusal = sdk_error(invalid);
        assert_eq!(refusal.code, Refusal::InvalidInput);
        assert!(!refusal.prompt_dispatched);
        let thread = thread_error(
            "thread/start",
            codex_codes::Error::JsonRpc {
                code: -32602,
                message: "InvalidParams".to_owned(),
                data: None,
            },
        );
        assert_eq!(thread.code, Refusal::InvalidInput);
        let other = sdk_error(codex_codes::Error::JsonRpc {
            code: -32603,
            message: "internal".to_owned(),
            data: None,
        });
        assert_eq!(other.code, Refusal::ProtocolError);
    }

    #[test]
    fn codex_model_info_preserves_safe_metadata_and_drops_unsafe_values() {
        let model: codex_codes::Model = serde_json::from_value(json!({
            "id": "gpt-5",
            "model": "gpt-5",
            "displayName": "GPT-5",
            "description": "Fast coding model",
            "isDefault": true,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [
                {"reasoningEffort": "low", "description": "Fast"},
                {"reasoningEffort": "high", "description": "Deep"}
            ],
            "inputModalities": ["text", "image"],
            "serviceTiers": [
                {"id": "priority", "name": "Priority", "description": "Faster"},
                {"id": "api_key", "name": "Secret", "description": "Dropped"}
            ],
            "upgrade": "gpt-5.1",
            "hidden": false
        }))
        .expect("codex model fixture");
        let info =
            crate::catalog::sanitize_model(codex_model_info(model)).expect("safe model identifier");
        assert_eq!(info.model_id, "gpt-5");
        assert_eq!(info.display_name.as_deref(), Some("GPT-5"));
        assert_eq!(info.description.as_deref(), Some("Fast coding model"));
        assert!(info.is_default);
        assert_eq!(info.default_reasoning_effort.as_deref(), Some("medium"));
        assert_eq!(info.reasoning_efforts, vec!["low", "high"]);
        assert_eq!(info.input_modalities, vec!["text", "image"]);
        assert_eq!(info.service_tiers, vec!["priority"]);
        assert_eq!(info.upgrade.as_deref(), Some("gpt-5.1"));
        assert!(info.context_window.is_none());
        assert!(info.max_output_tokens.is_none());
        assert!(info.capabilities.is_empty());

        let unsafe_model: codex_codes::Model = serde_json::from_value(json!({
            "id": "gpt-5",
            "model": "gpt-5",
            "displayName": "/Users/alice/private",
            "description": "https://leak.example/v1",
            "defaultReasoningEffort": "api_key",
            "supportedReasoningEfforts": [
                {"reasoningEffort": "api_key", "description": "Unsafe"},
                {"reasoningEffort": "low", "description": "Safe"}
            ],
            "serviceTiers": [{"id": "token", "name": "Token", "description": "Unsafe"}],
            "upgrade": "sk-proj-abcdefghijklmnopqrstuvwxyz",
            "hidden": false
        }))
        .expect("unsafe codex model fixture");
        let info = crate::catalog::sanitize_model(codex_model_info(unsafe_model))
            .expect("safe model identifier");
        assert!(info.display_name.is_none());
        assert!(info.description.is_none());
        assert!(info.default_reasoning_effort.is_none());
        assert_eq!(info.reasoning_efforts, vec!["low"]);
        assert!(info.service_tiers.is_empty());
        assert!(info.upgrade.is_none());
    }

    #[test]
    fn codex_provider_metadata_maps_raw_values_and_sanitization_clears_unsafe_strings() {
        let summary = codex_codes::ModelProviderSummary {
            id: "custom-gw".to_owned(),
            name: "Custom Gateway".to_owned(),
            can_edit: true,
            base_url: Some("https://gateway.example/v1".to_owned()),
            settings: codex_codes::ProviderSettings::OpenAi,
        };
        let provider = apply_provider_metadata(
            ProviderInfo::new("custom-gw".to_owned(), Vec::new()),
            &summary,
        );
        assert_eq!(provider.display_name.as_deref(), Some("Custom Gateway"));
        assert_eq!(
            provider.base_url.as_deref(),
            Some("https://gateway.example/v1")
        );
        assert!(!provider.can_edit);

        let unsafe_summary = codex_codes::ModelProviderSummary {
            id: "custom-gw".to_owned(),
            name: "/Users/alice/private".to_owned(),
            can_edit: true,
            base_url: Some("https://user@host/v1".to_owned()),
            settings: codex_codes::ProviderSettings::OpenAi,
        };
        let provider = apply_provider_metadata(
            ProviderInfo::new(
                "custom-gw".to_owned(),
                vec![ModelInfo::new("model-a".to_owned(), None, None)],
            ),
            &unsafe_summary,
        );
        assert_eq!(
            provider.display_name.as_deref(),
            Some("/Users/alice/private")
        );
        assert_eq!(provider.base_url.as_deref(), Some("https://user@host/v1"));
        assert!(!provider.can_edit);
        let sanitized = crate::ModelCatalog::readonly(
            crate::CatalogSource::CodexModelList,
            vec![provider],
            crate::readonly_reason::RUNTIME_MANAGED_DESTINATION,
        )
        .sanitized();
        assert!(sanitized.providers[0].display_name.is_none());
        assert!(sanitized.providers[0].base_url.is_none());
        assert!(!sanitized.providers[0].can_edit);
    }

    #[test]
    fn codex_config_fallback_provider_uses_only_safe_provider_or_openai() {
        let response = |provider: Option<&str>| -> ConfigReadResponse {
            serde_json::from_value(json!({"config": {"model_provider": provider}}))
                .expect("config/read fixture")
        };
        assert_eq!(
            fallback_config_provider(response(Some("custom-gw"))),
            "custom-gw"
        );
        assert_eq!(
            fallback_config_provider(response(Some("../../unsafe"))),
            "openai"
        );
        assert_eq!(fallback_config_provider(response(None)), "openai");
    }

    #[test]
    fn structured_unauthorized_sdk_errors_are_sanitized() {
        let refusal = sdk_error(codex_codes::Error::JsonRpc {
            code: -32603,
            message: "Unauthorized: API_KEY=sentinel-codex-key".to_owned(),
            data: Some(serde_json::json!({
                "codexErrorInfo": "unauthorized",
                "token": "sentinel-codex-token"
            })),
        });
        assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
        assert_eq!(
            refusal.message,
            "Codex host authentication is unavailable; run codex login or configure credentials in Codex's own host configuration or the caller environment"
        );
        assert!(refusal.source.is_none() || refusal.diagnostic().is_some());
        for forbidden in [
            "sentinel-codex-key",
            "sentinel-codex-token",
            "API_KEY",
            "Unauthorized",
        ] {
            assert!(!refusal.message.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[test]
    fn thread_error_maps_only_structured_unauthorized_without_retaining_secrets() {
        for stage in ["thread/start", "thread/resume"] {
            let refusal = thread_error(
                stage,
                codex_codes::Error::JsonRpc {
                    code: -32603,
                    message: "Unauthorized: API_KEY=sentinel-codex-key".to_owned(),
                    data: Some(serde_json::json!({
                        "codexErrorInfo": "unauthorized",
                        "token": "sentinel-codex-token"
                    })),
                },
            );
            assert_eq!(refusal.code, Refusal::HostAuthUnavailable, "{stage}");
            assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE, "{stage}");
            assert!(
                refusal.source.is_none() || refusal.diagnostic().is_some(),
                "{stage} retained an unexpected source"
            );
            for forbidden in [
                "sentinel-codex-key",
                "sentinel-codex-token",
                "API_KEY",
                "Unauthorized",
            ] {
                assert!(
                    !refusal.message.contains(forbidden),
                    "{stage} leaked {forbidden}"
                );
            }
        }

        for (stage, expected) in [
            ("thread/start", Refusal::ProtocolError),
            ("thread/resume", Refusal::CapabilityUnproven),
        ] {
            let refusal = thread_error(
                stage,
                codex_codes::Error::JsonRpc {
                    code: -32603,
                    message: "Unauthorized: API_KEY=sentinel-codex-key".to_owned(),
                    data: None,
                },
            );
            assert_eq!(refusal.code, expected, "{stage}");
            assert_eq!(refusal.message, format!("Codex {stage} failed"));
            assert!(
                refusal.source.is_none() || refusal.diagnostic().is_some(),
                "{stage} retained an unexpected source"
            );
            assert!(
                !refusal.message.contains("sentinel-codex-key"),
                "{stage} leaked a secret"
            );
        }
    }

    #[test]
    fn structured_unauthorized_turn_errors_are_sanitized() {
        let error = codex_codes::TurnError {
            message: "Unauthorized: API_KEY=sentinel-codex-key".to_owned(),
            codex_error_info: Some(codex_codes::CodexErrorInfo::Unauthorized),
            ..codex_codes::TurnError::default()
        };
        let refusal = turn_error(&error);
        assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
        assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
        assert!(refusal.source.is_none() || refusal.diagnostic().is_some());

        let mut notification = codex_codes::ErrorNotification {
            error,
            thread_id: String::new(),
            turn_id: String::new(),
            will_retry: false,
        };
        assert_eq!(
            error_notification_refusal(&notification)
                .expect("terminal auth error")
                .code,
            Refusal::HostAuthUnavailable
        );
        notification.will_retry = true;
        assert!(error_notification_refusal(&notification).is_none());
    }

    #[test]
    fn structured_http_401_403_turn_errors_and_notifications_are_sanitized() {
        const SENTINEL_EMAIL: &str = "sentinel-email-value";
        const SENTINEL_USER: &str = "sentinel-user-id-7f3a";
        const SENTINEL_TOKEN: &str = "sentinel-codex-token";
        const SENTINEL_PATH: &str = "/Users/sentinel-private/.codex/auth.json";
        let forbidden = [
            SENTINEL_EMAIL,
            SENTINEL_USER,
            SENTINEL_TOKEN,
            "sentinel-codex-key",
            SENTINEL_PATH,
        ];
        let message = format!(
            "POST failed for {SENTINEL_EMAIL} user={SENTINEL_USER} token={SENTINEL_TOKEN} API_KEY=sentinel-codex-key path={SENTINEL_PATH}"
        );
        for info in [
            codex_codes::CodexErrorInfo::HttpConnectionFailed {
                http_status_code: Some(401),
            },
            codex_codes::CodexErrorInfo::HttpConnectionFailed {
                http_status_code: Some(403),
            },
            codex_codes::CodexErrorInfo::ResponseStreamConnectionFailed {
                http_status_code: Some(401),
            },
            codex_codes::CodexErrorInfo::ResponseStreamConnectionFailed {
                http_status_code: Some(403),
            },
        ] {
            let error = codex_codes::TurnError {
                message: message.clone(),
                codex_error_info: Some(info.clone()),
                ..codex_codes::TurnError::default()
            };
            let refusal = turn_error(&error);
            assert_eq!(refusal.code, Refusal::HostAuthUnavailable, "{info:?}");
            assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE, "{info:?}");
            assert!(
                refusal.source.is_none() || refusal.diagnostic().is_some(),
                "{info:?} retained an unexpected source"
            );
            for secret in forbidden {
                assert!(
                    !refusal.message.contains(secret),
                    "{info:?} leaked a forbidden sentinel"
                );
            }
            for will_retry in [false, true] {
                let notification = codex_codes::ErrorNotification {
                    error: error.clone(),
                    thread_id: String::new(),
                    turn_id: String::new(),
                    will_retry,
                };
                let refusal = error_notification_refusal(&notification).unwrap_or_else(|| {
                    panic!("{info:?} will_retry={will_retry} was not classified")
                });
                assert_eq!(
                    refusal.code,
                    Refusal::HostAuthUnavailable,
                    "{info:?} will_retry={will_retry}"
                );
                assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
                assert!(refusal.source.is_none() || refusal.diagnostic().is_some());
                for secret in forbidden {
                    assert!(!refusal.message.contains(secret));
                }
            }
        }

        for error_info in [
            serde_json::json!({"httpConnectionFailed": {"httpStatusCode": 401}}),
            serde_json::json!({"httpConnectionFailed": {"httpStatusCode": 403}}),
            serde_json::json!({"responseStreamConnectionFailed": {"httpStatusCode": 401}}),
            serde_json::json!({"responseStreamConnectionFailed": {"httpStatusCode": 403}}),
        ] {
            let refusal = sdk_error(codex_codes::Error::JsonRpc {
                code: -32603,
                message: message.clone(),
                data: Some(serde_json::json!({
                    "codexErrorInfo": error_info,
                    "token": SENTINEL_TOKEN
                })),
            });
            assert_eq!(refusal.code, Refusal::HostAuthUnavailable, "{error_info}");
            assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
            assert!(refusal.source.is_none() || refusal.diagnostic().is_some());
            for secret in forbidden {
                assert!(!refusal.message.contains(secret));
            }
        }
    }

    #[test]
    fn non_auth_http_statuses_and_text_stay_protocol_errors() {
        for info in [
            codex_codes::CodexErrorInfo::HttpConnectionFailed {
                http_status_code: Some(500),
            },
            codex_codes::CodexErrorInfo::HttpConnectionFailed {
                http_status_code: None,
            },
            codex_codes::CodexErrorInfo::ResponseStreamConnectionFailed {
                http_status_code: Some(404),
            },
            codex_codes::CodexErrorInfo::ResponseStreamConnectionFailed {
                http_status_code: Some(502),
            },
        ] {
            let error = codex_codes::TurnError {
                message: "Authorization: sentinel-auth-header".to_owned(),
                codex_error_info: Some(info.clone()),
                ..codex_codes::TurnError::default()
            };
            assert_eq!(turn_error(&error).code, Refusal::ProtocolError, "{info:?}");
            let notification = codex_codes::ErrorNotification {
                error: error.clone(),
                thread_id: String::new(),
                turn_id: String::new(),
                will_retry: false,
            };
            assert!(
                error_notification_refusal(&notification).is_none(),
                "{info:?}"
            );
        }
        for error_info in [
            serde_json::json!({"httpConnectionFailed": {"httpStatusCode": 500}}),
            serde_json::json!({"responseStreamConnectionFailed": {"httpStatusCode": null}}),
        ] {
            let refusal = sdk_error(codex_codes::Error::JsonRpc {
                code: -32603,
                message: "Authorization: sentinel-auth-header".to_owned(),
                data: Some(serde_json::json!({"codexErrorInfo": error_info})),
            });
            assert_eq!(refusal.code, Refusal::ProtocolError, "{error_info}");
        }
    }

    #[test]
    fn account_read_classification_covers_all_branches_without_identity_leakage() {
        const SENTINEL_EMAIL: &str = "sentinel-email-value";
        const SENTINEL_USER: &str = "sentinel-user-id-7f3a";
        const SENTINEL_ACCOUNT: &str = "sentinel-account-id-91c2";
        const SENTINEL_TOKEN: &str = "sentinel-codex-token";
        const SENTINEL_PATH: &str = "/Users/sentinel-private/.codex/auth.json";
        let forbidden = [
            SENTINEL_EMAIL,
            SENTINEL_USER,
            SENTINEL_ACCOUNT,
            SENTINEL_TOKEN,
            SENTINEL_PATH,
        ];
        let response =
            |account_present: bool, requires_openai_auth: bool| codex_codes::GetAccountResponse {
                account: account_present.then(|| codex_codes::Account::Chatgpt {
                    email: Some(SENTINEL_EMAIL.to_owned()),
                    plan_type: codex_codes::PlanType::Plus,
                    workspace_name: Some(SENTINEL_ACCOUNT.to_owned()),
                }),
                requires_openai_auth,
                user_id: Some(SENTINEL_USER.to_owned()),
            };
        let assert_sanitized = |refusal: &Refused| {
            assert_eq!(refusal.code, Refusal::HostAuthUnavailable);
            assert_eq!(refusal.message, HOST_AUTH_UNAVAILABLE_MESSAGE);
            assert!(refusal.source.is_none() || refusal.diagnostic().is_some());
            for secret in forbidden {
                assert!(
                    !refusal.message.contains(secret),
                    "leaked a forbidden sentinel"
                );
            }
        };

        let cases = [
            (
                "account-ready",
                true,
                true,
                Ok(HostAuthStatus::Ready),
                HostAuthStatus::Ready,
            ),
            (
                "account-ready-no-openai-auth",
                true,
                false,
                Ok(HostAuthStatus::Ready),
                HostAuthStatus::Ready,
            ),
            (
                "openai-auth-unavailable",
                false,
                true,
                Err(Refusal::HostAuthUnavailable),
                HostAuthStatus::Unavailable,
            ),
            (
                "custom-provider-unobserved",
                false,
                false,
                Ok(HostAuthStatus::Unobserved),
                HostAuthStatus::Unobserved,
            ),
        ];
        for (name, account_present, requires_openai_auth, expected, expected_status) in cases {
            let outcome =
                classify_account_read(Ok(response(account_present, requires_openai_auth)));
            match expected {
                Ok(status) => assert_eq!(outcome.expect(name), status, "{name}"),
                Err(code) => {
                    let refusal = outcome.expect_err(name);
                    assert_eq!(refusal.code, code, "{name}");
                    assert_sanitized(&refusal);
                }
            }
            assert_eq!(
                classify_account_state(account_present, requires_openai_auth),
                expected_status,
                "{name}"
            );
        }

        let unsupported = classify_account_read(Err(codex_codes::Error::JsonRpc {
            code: -32601,
            message: format!("method not supported for {SENTINEL_EMAIL} path={SENTINEL_PATH}"),
            data: Some(serde_json::json!({
                "token": SENTINEL_TOKEN,
                "accountId": SENTINEL_ACCOUNT
            })),
        }));
        assert_eq!(
            unsupported.expect("unsupported account/read"),
            HostAuthStatus::Unobserved
        );

        let failure = classify_account_read(Err(codex_codes::Error::JsonRpc {
            code: -32603,
            message: format!(
                "peer echoed {SENTINEL_EMAIL} token={SENTINEL_TOKEN} path={SENTINEL_PATH}"
            ),
            data: None,
        }))
        .expect_err("generic account/read failure");
        assert_eq!(failure.code, Refusal::ProtocolError);
        assert_eq!(failure.stage(), Some(crate::FailureStage::AuthCheck));
        assert_eq!(failure.protocol_code(), Some(-32603));
        assert!(
            failure.source.is_none()
                || failure.diagnostic().is_some()
                || failure.protocol_code().is_some()
        );
        for secret in forbidden {
            assert!(
                !failure.message.contains(secret),
                "leaked a forbidden sentinel"
            );
        }
    }

    #[test]
    fn arbitrary_turn_text_does_not_classify_as_auth() {
        let refusal = turn_error(&codex_codes::TurnError {
            message: "Authentication required: API_KEY=sentinel-codex-key".to_owned(),
            ..codex_codes::TurnError::default()
        });
        assert_eq!(refusal.code, Refusal::ProtocolError);
    }

    #[test]
    fn peer_text_alone_does_not_classify_as_auth() {
        for error in [
            codex_codes::Error::JsonRpc {
                code: -32603,
                message: "Unauthorized: API_KEY=sentinel-codex-key".to_owned(),
                data: None,
            },
            codex_codes::Error::ProcessFailed(1, "Not logged in".to_owned()),
        ] {
            let refusal = sdk_error(error);
            assert_eq!(refusal.code, Refusal::ProtocolError);
            assert_eq!(refusal.message, "codex SDK request failed");
        }
    }

    #[test]
    fn model_provider_matching_never_aliases_the_synthetic_codex_id() {
        let selection = ModelSelection {
            provider: Some("codex".to_owned()),
            model_id: "gpt-5".to_owned(),
            reasoning_effort: None,
            service_tier: None,
        };
        assert_eq!(
            checked_thread(
                "thread/start",
                "thread-1".to_owned(),
                "gpt-5",
                "openai",
                Some(&selection),
                None,
            )
            .expect_err("synthetic provider must not be special-cased")
            .code,
            Refusal::CapabilityUnproven
        );
        let selection = ModelSelection {
            provider: Some("openai".to_owned()),
            model_id: "gpt-5".to_owned(),
            reasoning_effort: None,
            service_tier: None,
        };
        assert!(
            checked_thread(
                "thread/start",
                "thread-1".to_owned(),
                "gpt-5",
                "openai",
                Some(&selection),
                None,
            )
            .is_ok()
        );
    }

    #[test]
    fn non_shell_items_emit_tool_call_and_update_frames() {
        let mcp = codex_codes::ThreadItemPayload::McpToolCall {
            app_context: None,
            arguments: json!({"path": "README.md"}),
            duration_ms: None,
            environment_id: None,
            error: None,
            id: "mcp-1".to_owned(),
            mcp_app_resource_uri: None,
            mcp_app_ui: None,
            plugin_id: None,
            read_only_hint: Some(true),
            result: Some(codex_codes::McpToolCallResult {
                _meta: None,
                content: vec![json!({"type": "text", "text": "ok"})],
                structured_content: None,
            }),
            server: "docs".to_owned(),
            status: codex_codes::McpToolCallStatus::Completed,
            tool: "read".to_owned(),
        }
        .into();
        assert_eq!(
            item_frame(&mcp, true),
            Some(TurnFrame::ToolCall {
                id: "mcp-1".to_owned(),
                name: "mcpToolCall".to_owned(),
                input: json!({
                    "server": "docs",
                    "tool": "read",
                    "arguments": {"path": "README.md"},
                }),
            })
        );
        assert_eq!(
            item_frame(&mcp, false),
            Some(TurnFrame::ToolCallUpdate {
                id: "mcp-1".to_owned(),
                output: "ok".to_owned(),
                status: Some(ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: None,
            })
        );

        let file_change = codex_codes::ThreadItemPayload::FileChange {
            changes: vec![codex_codes::FileUpdateChange {
                diff: "+line".to_owned(),
                kind: codex_codes::PatchChangeKind::Add,
                path: "src/lib.rs".to_owned(),
                path_uri: None,
            }],
            id: "fc-1".to_owned(),
            status: codex_codes::PatchApplyStatus::Completed,
        }
        .into();
        assert_eq!(
            item_frame(&file_change, true),
            Some(TurnFrame::ToolCall {
                id: "fc-1".to_owned(),
                name: "fileChange".to_owned(),
                input: json!({
                    "changes": [{"path": "src/lib.rs", "kind": {"type": "add"}, "diff": "+line"}],
                }),
            })
        );
        assert_eq!(
            item_frame(&file_change, false),
            Some(TurnFrame::ToolCallUpdate {
                id: "fc-1".to_owned(),
                output: "completed".to_owned(),
                status: Some(ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: Some("+line".to_owned()),
            })
        );

        let dynamic = codex_codes::ThreadItemPayload::DynamicToolCall {
            arguments: json!({"q": "x"}),
            content_items: Some(vec![
                codex_codes::DynamicToolCallOutputContentItem::InputText {
                    text: "dyn-ok".to_owned(),
                },
            ]),
            duration_ms: None,
            id: "dyn-1".to_owned(),
            namespace: Some("ns".to_owned()),
            status: codex_codes::DynamicToolCallStatus::Completed,
            success: Some(true),
            tool: "lookup".to_owned(),
        }
        .into();
        assert_eq!(
            item_frame(&dynamic, true),
            Some(TurnFrame::ToolCall {
                id: "dyn-1".to_owned(),
                name: "dynamicToolCall".to_owned(),
                input: json!({"namespace": "ns", "tool": "lookup", "arguments": {"q": "x"}}),
            })
        );
        assert_eq!(
            item_frame(&dynamic, false),
            Some(TurnFrame::ToolCallUpdate {
                id: "dyn-1".to_owned(),
                output: "dyn-ok".to_owned(),
                status: Some(ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: None,
            })
        );

        let search = codex_codes::ThreadItemPayload::WebSearch {
            action: Some(codex_codes::WebSearchAction::Search {
                queries: None,
                query: Some("rust".to_owned()),
            }),
            id: "ws-1".to_owned(),
            query: "rust".to_owned(),
            results: Some(vec![json!({"title": "Rust"})]),
        }
        .into();
        assert_eq!(
            item_frame(&search, true),
            Some(TurnFrame::ToolCall {
                id: "ws-1".to_owned(),
                name: "webSearch".to_owned(),
                input: json!({"query": "rust", "action": {"type": "search", "query": "rust"}}),
            })
        );
        assert_eq!(
            item_frame(&search, false),
            Some(TurnFrame::ToolCallUpdate {
                id: "ws-1".to_owned(),
                output: r#"[{"title":"Rust"}]"#.to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            })
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn open_rejects_mismatched_explicit_binding_before_spawn() {
        let dir = tempfile::tempdir().expect("temp dir");
        let verified = crate::VerifiedRuntime::verify(
            "codex".to_owned(),
            vec![crate::ProfileBinding {
                id: "primary".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: codex_transport(),
            }],
            None,
            Path::new("/bin/sh"),
        )
        .expect("verified sh");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        let error = CodexDriver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.path())
                    .with_profile(SessionProfile::Agentic)
                    .with_binding(Some("missing".to_owned())),
            )
            .await
            .err()
            .expect("mismatched binding must refuse");
        assert_eq!(error.code, Refusal::Unsupported);
    }

    async fn test_session(tree: Option<TreeGuard>, proof: Option<ReclaimProof>) -> CodexSession {
        let reclaim = ReclaimCoordinator::new();
        if let Some(proof) = proof {
            reclaim.claim(async move { proof });
            reclaim.wait().await;
        }
        CodexSession {
            client: AsyncMutex::new(None),
            thread_id: "thread-fixture".to_owned(),
            thread_provider: StdMutex::new("fixture".to_owned()),
            tree: AsyncMutex::new(tree),
            mode: PermissionMode::DenyAll,
            approval_handler: None,
            profile: SessionProfile::Agentic,
            sandbox_policy: SandboxPolicy::HostDefault,
            cwd: PathBuf::new(),
            model: AsyncMutex::new(None),
            reasoning_effort: None,
            mcp_config: None,
            handle: SessionHandle::mint(),
            capabilities: CodexDriver.declared(),
            closed: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            prompt_dispatched: AtomicBool::new(false),
            startup: AtomicBool::new(false),
            active_turn: StdMutex::new(None),
            cancel_done: Arc::new(Notify::new()),
            cancel_outcome: StdMutex::new(None),
            interrupt_expired: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            close_notify: Arc::new(Notify::new()),
            cancel_notify: Arc::new(Notify::new()),
            reclaim,
            client_release_requested: AtomicBool::new(false),
            pending_steer: StdMutex::new(Vec::new()),
            steer_notify: Arc::new(Notify::new()),
            steer_in_flight: AtomicBool::new(false),
            steer_poisoned: AtomicBool::new(false),
        }
    }

    #[tokio::test]
    async fn repeated_close_validates_cached_proof() {
        let invalid = ReclaimProof {
            pgid: Some(1),
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::NotObserved,
            tree_exit: crate::supervise::TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Failed {
                detail: "fixture".to_owned(),
            },
        };
        let session = test_session(None, Some(invalid.clone())).await;
        for _ in 0..2 {
            let error = session
                .close()
                .await
                .expect_err("cached failed proof must refuse every close");
            assert_eq!(error.code, Refusal::ReclaimUnverified);
            assert_eq!(session.reclaim_proof().await, Some(invalid.clone()));
        }
    }

    #[cfg(unix)]
    async fn fixture_client() -> AsyncClient {
        let child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn fixture client");
        AsyncClient::new(child).expect("fixture client")
    }

    #[cfg(unix)]
    fn clean_proof() -> ReclaimProof {
        ReclaimProof {
            pgid: None,
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::NotObserved,
            tree_exit: crate::supervise::TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Done {
                escalated_to_kill: false,
            },
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reclaim_tree_releases_the_sdk_client() {
        let mut command = tokio::process::Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let spawned = Supervisor::new()
            .spawn_command(command)
            .await
            .expect("spawn sleep tree");
        let (child, tree) = spawned.hand_over();
        drop(child);
        let mut session = test_session(Some(tree), None).await;
        session.client = AsyncMutex::new(Some(fixture_client().await));
        let proof = session
            .reclaim_tree(ReclaimReason::Shutdown, AbortObservation::NotRequested)
            .await
            .expect("reclaim tree");
        assert!(ensure_reclaimed(proof).is_ok());
        assert!(session.client.lock().await.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cached_close_releases_the_sdk_client() {
        let mut session = test_session(None, Some(clean_proof())).await;
        session.client = AsyncMutex::new(Some(fixture_client().await));
        let proof = session.close().await.expect("cached close");
        assert!(ensure_reclaimed(proof).is_ok());
        assert!(session.client.lock().await.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn close_reclaims_without_waiting_on_a_held_client_lock() {
        let mut command = tokio::process::Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let spawned = Supervisor::new()
            .spawn_command(command)
            .await
            .expect("spawn sleep tree");
        let (child, tree) = spawned.hand_over();
        drop(child);
        let mut session = test_session(Some(tree), None).await;
        session.client = AsyncMutex::new(Some(fixture_client().await));
        let client_guard = session.client.lock().await;
        assert!(client_guard.is_some());
        let proof = tokio::time::timeout(Duration::from_secs(5), session.close())
            .await
            .expect("close must not block on a held client lock")
            .expect("close must reclaim the tree");
        assert!(ensure_reclaimed(proof).is_ok());
        assert!(client_guard.is_some());
        drop(client_guard);
        let _ = session
            .close()
            .await
            .expect("repeat close must release the client");
        assert!(session.client.lock().await.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn active_close_records_cancelled_reason_and_requested_abort() {
        let mut command = tokio::process::Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let spawned = Supervisor::new()
            .spawn_command(command)
            .await
            .expect("spawn sleep tree");
        let (child, tree) = spawned.hand_over();
        drop(child);
        let session = test_session(Some(tree), None).await;
        session.closed.store(true, Ordering::Release);
        session.startup.store(true, Ordering::Release);
        let proof = session.close().await.expect("active close reclaims");
        assert_eq!(proof.reason, ReclaimReason::Cancelled);
        assert_eq!(proof.abort, AbortObservation::Requested);
        assert!(ensure_reclaimed(&proof).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_turn_future_closes_session_and_reclaims() {
        let mut session = test_session(None, Some(clean_proof())).await;
        session.client = AsyncMutex::new(Some(fixture_client().await));
        let mut sink = ();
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
        assert!(!session.startup.load(Ordering::Acquire));
        assert!(lock_std(&session.active_turn).is_none());
        let error = session
            .cancel()
            .await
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
        let proof = session.close().await.expect("close cached proof");
        assert!(ensure_reclaimed(proof).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropped_turn_reclaims_live_tree_and_closes_handle() {
        let mut command = tokio::process::Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let spawned = Supervisor::new()
            .spawn_command(command)
            .await
            .expect("spawn sleep tree");
        let (child, tree) = spawned.hand_over();
        drop(child);
        let mut session = test_session(Some(tree), None).await;
        session.client = AsyncMutex::new(Some(fixture_client().await));
        let mut sink = ();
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
        let proof = session.close().await.expect("close reclaims the tree");
        assert!(ensure_reclaimed(proof).is_ok());
    }
    #[tokio::test]
    async fn public_preconditions_carry_prompt_cancel_and_catalog_stages() {
        let session = test_session(None, None).await;
        session.closed.store(true, Ordering::Release);
        let mut sink = ();
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut sink,
            )
            .await
            .expect_err("closed turn must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let error = session
            .steer("hello".to_owned())
            .await
            .expect_err("closed steer must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let error = session
            .cancel()
            .await
            .expect_err("closed cancel must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::Cancel));
        let error = session
            .set_model(ModelSelection::new("gpt-5"))
            .await
            .expect_err("closed model switch must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::Catalog));

        let session = test_session(None, None).await;
        let error = session
            .steer("hello".to_owned())
            .await
            .expect_err("inactive steer must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
        let error = session
            .cancel()
            .await
            .expect_err("inactive cancel must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::Cancel));
        *lock_std(&session.active_turn) = Some(("thread".to_owned(), "turn".to_owned()));
        session.cancel_requested.store(true, Ordering::Release);
        let error = session
            .cancel()
            .await
            .expect_err("duplicate cancel must refuse");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(error.stage(), Some(FailureStage::Cancel));
        session.cancel_requested.store(false, Ordering::Release);
        *lock_std(&session.active_turn) = None;

        let error = session
            .turn(
                TurnRequest::StructuredShot(crate::StructuredShotTask::new(
                    "hello",
                    json!({"type": "object"}),
                )),
                &mut sink,
            )
            .await
            .expect_err("unsupported request must refuse");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));

        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut sink,
            )
            .await
            .expect_err("missing client must refuse");
        assert_eq!(error.code, Refusal::HandleClosed);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));
    }

    #[test]
    fn diagnostic_codex_wiring_carries_stage_exit_and_protocol_code() {
        let thread = super::thread_error(
            "thread/start",
            codex_codes::Error::JsonRpc {
                code: -32603,
                message: "internal failure".to_owned(),
                data: None,
            },
        );
        assert_eq!(thread.stage(), Some(crate::FailureStage::SessionNew));
        assert_eq!(thread.protocol_code(), Some(-32603));
        let local_timeout = super::timeout_refusal(crate::FailureStage::Initialize);
        assert_eq!(local_timeout.code, Refusal::Timeout);
        assert_eq!(local_timeout.stage(), Some(crate::FailureStage::Initialize));
        assert_eq!(local_timeout.protocol_code(), None);
        assert_eq!(local_timeout.exit_code(), None);
        let sdk = super::sdk_error(codex_codes::Error::ProcessFailed(17, "exited".to_owned()));
        assert_eq!(sdk.exit_code(), Some(17));
        let auth = super::sdk_error(codex_codes::Error::JsonRpc {
            code: -32603,
            message: "Unauthorized".to_owned(),
            data: Some(serde_json::json!({"codexErrorInfo": "unauthorized"})),
        });
        assert_eq!(auth.stage(), Some(crate::FailureStage::AuthCheck));
        assert_eq!(auth.protocol_code(), Some(-32603));
        let thread_auth = super::thread_error(
            "thread/start",
            codex_codes::Error::JsonRpc {
                code: -32091,
                message: "not logged in".to_owned(),
                data: Some(serde_json::json!({"codexErrorInfo": "unauthorized"})),
            },
        );
        assert_eq!(thread_auth.code, Refusal::HostAuthUnavailable);
        assert_eq!(thread_auth.protocol_code(), Some(-32091));
    }

    #[test]
    fn thread_error_preserves_structured_codes_on_thread_resume() {
        for (info, expected) in [
            ("contextWindowExceeded", Refusal::ContextOverflow),
            ("rateLimitExceeded", Refusal::RateLimited),
            ("usageLimitExceeded", Refusal::QuotaExceeded),
            ("modelNotFound", Refusal::ModelNotFound),
        ] {
            let refusal = super::thread_error(
                "thread/resume",
                codex_codes::Error::JsonRpc {
                    code: -32603,
                    message: format!("upstream {info}"),
                    data: Some(serde_json::json!({ "codexErrorInfo": info })),
                },
            );
            assert_eq!(refusal.code, expected, "{info}");
        }
        let unstructured = super::thread_error(
            "thread/resume",
            codex_codes::Error::JsonRpc {
                code: -32603,
                message: "unknown resume error".to_owned(),
                data: None,
            },
        );
        assert_eq!(unstructured.code, Refusal::CapabilityUnproven);
    }
}
