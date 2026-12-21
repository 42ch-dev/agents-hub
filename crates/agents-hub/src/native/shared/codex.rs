//! Codex app-server implementation using the native SDK for protocol access.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::catalog::{CatalogCwd, DEFAULT_CATALOG_BUDGET, safe_catalog_model_id};
use crate::supervise::{
    AbortObservation, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest, Supervisor,
    TreeGuard, apply_non_secret_env,
};
#[cfg(feature = "codex")]
use crate::{
    Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, Driver,
    DriverId, FrameSink, McpServer, McpTransport, ModelCatalog, ModelInfo, ModelSelection,
    PermissionMode, ProbeReport, ProviderInfo, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Session, SessionHandle, SessionOptions, SessionProfile,
    StopReason, StructuredShotSupport, StructuredShotTask, Transport, TurnFrame, TurnOutcome,
    TurnRequest, Usage, readonly_reason,
};
#[cfg(feature = "codex")]
use async_trait::async_trait;
#[cfg(feature = "codex")]
use codex_codes::{
    AppServerBuilder, AsyncClient, ClientInfo, InitializeParams, ModelListParams,
    ModelListResponse, Notification, ServerMessage, ThreadResumeParams, ThreadStartParams,
    TurnInterruptParams, TurnStartParams, TurnStatus, UserInput,
};
#[cfg(feature = "codex")]
use serde_json::json;
#[cfg(feature = "codex")]
use tokio::sync::{Mutex as AsyncMutex, Notify};

#[cfg(feature = "codex")]
use crate::native::agentic::respond_request;

const HANDSHAKE_BUDGET: Duration = Duration::from_secs(10);
const HANDSHAKE_REQUEST_BUDGET: Duration = Duration::from_secs(5);
const MAX_MODEL_LIST_PAGES: usize = 16;
const CANCEL_DRAIN_BUDGET: Duration = Duration::from_secs(1);
const CANCEL_WAIT_BUDGET: Duration = Duration::from_secs(5);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};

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

fn codex_mcp_config(servers: &[McpServer]) -> Result<Option<serde_json::Value>, Refused> {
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
                        std::env::var(key)
                            .ok()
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
                });
            }
            McpTransport::Sse { .. } => {
                return Err(Refused {
                    code: Refusal::Unsupported,
                    message: "Codex MCP config does not support SSE transport".to_owned(),
                    source: None,
                });
            }
        };
        configured.insert(server.name.clone(), entry);
    }
    Ok(Some(json!({
        "mcp_servers": serde_json::Value::Object(configured)
    })))
}

fn thread_error(stage: &str, error: codex_codes::Error) -> Refused {
    let code = match error {
        codex_codes::Error::BinaryNotFound { .. } => Refusal::NotInstalled,
        _ if stage == "thread/resume" => Refusal::CapabilityUnproven,
        _ => Refusal::ProtocolError,
    };
    // Peer text may echo request config values; never retain it in the public chain.
    Refused {
        code,
        message: format!("Codex {stage} failed"),
        source: None,
    }
}

/// Omits the synthetic `"codex"` catalog bucket so `thread/start` and
/// `thread/resume` use the host's configured `model_provider` instead of
/// failing with `Model provider 'codex' not found`.
fn effective_model_selection(selection: &ModelSelection) -> ModelSelection {
    ModelSelection {
        provider: selection.provider.clone().filter(|p| p != "codex"),
        model_id: selection.model_id.clone(),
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
        });
    }
    if let Some(expected) = expected_thread_id
        && thread_id != expected
    {
        return Err(Refused {
            code: Refusal::ProtocolError,
            message: format!("Codex {stage} returned a different thread id"),
            source: None,
        });
    }
    if let Some(selection) = requested_model {
        let provider_matches = selection
            .provider
            .as_deref()
            .is_none_or(|provider| model_provider == provider);
        if model != selection.model_id || !provider_matches {
            return Err(Refusal::CapabilityUnproven.into());
        }
    }
    Ok(thread_id)
}

#[async_trait]
impl Driver for CodexDriver {
    fn id(&self) -> DriverId {
        DriverId::Codex
    }

    fn transport(&self) -> Transport {
        Transport::NativeSdk {
            sdk: crate::Sdk::Codex,
            args: Vec::new(),
        }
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

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        let started = Instant::now();
        let reclaim_file = fixture_reclaim_file(None);
        let (mut client, tree) = spawn_app_client(
            runtime,
            registry,
            &std::env::temp_dir(),
            None,
            Some(profile),
        )
        .await?;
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
            .map_err(|_| Refused::from(Refusal::Timeout))?
            .map_err(sdk_error)?;
            Ok::<_, Refused>(())
        })
        .await;
        match result {
            Ok(Ok(())) => {
                let proof = tree
                    .reclaim(ReclaimRequest {
                        reason: ReclaimReason::Shutdown,
                        abort: AbortObservation::NotRequested,
                        budget: RECLAIM_BUDGET,
                    })
                    .await;
                write_reclaim_witness(reclaim_file.as_deref(), b"reclaimed");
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
                    host_auth: CapabilitySupport::Unobserved,
                    handshake: started.elapsed(),
                })
            }
            Ok(Err(error)) => {
                Err(
                    reclaim_handshake_failure(tree, error, reclaim_file.as_deref(), || {
                        drop(client);
                    })
                    .await,
                )
            }
            Err(_) => Err(reclaim_handshake_failure(
                tree,
                Refusal::Timeout.into(),
                reclaim_file.as_deref(),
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
        list_codex_models(runtime, registry, None).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        crate::contracts::validate_session_options(self, &options)?;
        let mcp_config = codex_mcp_config(&options.mcp_servers)?;
        let connected = spawn_connected(
            runtime,
            registry,
            &options.cwd,
            options.permission_mode,
            options.model.as_ref(),
            options.resume.as_deref(),
            mcp_config,
            options.profile,
        )
        .await?;
        Ok(Box::new(CodexSession {
            client: AsyncMutex::new(connected.client),
            thread_id: connected.thread_id,
            tree: AsyncMutex::new(Some(connected.tree)),
            mode: connected.mode,
            handle: SessionHandle::mint(),
            capabilities: self.declared(),
            closed: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            startup: AtomicBool::new(false),
            active_turn: AsyncMutex::new(None),
            cancel_done: Arc::new(Notify::new()),
            cancel_outcome: AsyncMutex::new(None),
            interrupt_expired: AtomicBool::new(false),
            turning: AsyncMutex::new(()),
            close_notify: Arc::new(Notify::new()),
            cancel_notify: Arc::new(Notify::new()),
            close_proof: AsyncMutex::new(None),
        }))
    }
}

pub struct Connected {
    client: AsyncClient,
    thread_id: String,
    tree: TreeGuard,
    mode: PermissionMode,
}

// Fixture hooks are limited to test/debug builds; release builds compile them out
// so the published crate never exposes a fixture Cargo feature.
#[cfg(any(test, debug_assertions))]
type AppClient = TestClient;
#[cfg(not(any(test, debug_assertions)))]
type AppClient = AsyncClient;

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
        Err(Refusal::Unsupported.into())
    }
}

async fn spawn_app_client(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    catalog_home: Option<&Path>,
    profile: Option<SessionProfile>,
) -> Result<(AppClient, TreeGuard), Refused> {
    let verified = registry.resolve(runtime)?;
    registry.revalidate(runtime)?;
    let transport = match profile {
        Some(profile) => {
            &verified
                .binding_for_profile(profile)
                .ok_or_else(|| Refused::from(Refusal::Unsupported))?
                .transport
        }
        None => {
            &verified
                .catalog_binding()
                .ok_or_else(|| Refused::from(Refusal::Unsupported))?
                .transport
        }
    };
    validate_transport(transport)?;
    let builder = AppServerBuilder::new()
        .command(verified.canonical.clone())
        .working_directory(cwd)
        .extra_args(transport.args().iter().cloned());
    let mut command = builder.build_command().map_err(sdk_error)?;
    apply_non_secret_env(&mut command);
    #[cfg(any(test, debug_assertions))]
    if catalog_home.is_none() {
        apply_fixture_environment(&mut command);
    }
    if let Some(home) = catalog_home {
        command.env("HOME", home);
        command.env_remove("CODEX_HOME");
    }

    let spawned = Supervisor::new().spawn_command(command).await?;

    let (child, tree) = spawned.hand_over();
    let reclaim_file = fixture_reclaim_file(catalog_home);
    let client = match AsyncClient::new(child) {
        Ok(client) => client,
        Err(error) => {
            return Err(reclaim_handshake_failure(
                tree,
                sdk_error(error),
                reclaim_file.as_deref(),
                || {},
            )
            .await);
        }
    };
    Ok((wrap_client(client, reclaim_file), tree))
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
) -> Result<Connected, Refused> {
    let reclaim_file = fixture_reclaim_file(None);
    let (mut client, tree) = spawn_app_client(runtime, registry, cwd, None, Some(profile)).await?;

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
        .map_err(|_| Refused::from(Refusal::Timeout))?
        .map_err(sdk_error)?;

        tokio::time::timeout(
            HANDSHAKE_REQUEST_BUDGET,
            client.request::<_, ModelListResponse>(
                codex_codes::protocol::methods::MODEL_LIST,
                &ModelListParams::default(),
            ),
        )
        .await
        .map_err(|_| Refused::from(Refusal::Timeout))?
        .map_err(sdk_error)?;

        let effective_model = model.map(effective_model_selection);
        let effective_model = effective_model.as_ref();

        // A timed-out start or resume may already have created/loaded a thread, so
        // never retry either call.
        let thread_id = if let Some(token) = resume {
            let resumed = tokio::time::timeout(
                HANDSHAKE_REQUEST_BUDGET,
                client.thread_resume(&ThreadResumeParams {
                    thread_id: token.to_owned(),
                    cwd: Some(cwd.to_string_lossy().into_owned()),
                    approval_policy: Some(codex_codes::AskForApproval::OnRequest),
                    model: effective_model.map(|selection| selection.model_id.clone()),
                    model_provider: effective_model
                        .and_then(|selection| selection.provider.clone()),
                    config: mcp_config,
                    ..Default::default()
                }),
            )
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?
            .map_err(|error| thread_error("thread/resume", error))?;
            checked_thread(
                "thread/resume",
                resumed.thread.id,
                &resumed.model,
                &resumed.model_provider,
                effective_model,
                Some(token),
            )?
        } else {
            let started = tokio::time::timeout(
                HANDSHAKE_REQUEST_BUDGET,
                client.thread_start(&ThreadStartParams {
                    cwd: Some(cwd.to_string_lossy().into_owned()),
                    approval_policy: Some(codex_codes::AskForApproval::OnRequest),
                    model: effective_model.map(|selection| selection.model_id.clone()),
                    model_provider: effective_model
                        .and_then(|selection| selection.provider.clone()),
                    config: mcp_config,
                    ..Default::default()
                }),
            )
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?
            .map_err(|error| thread_error("thread/start", error))?;
            checked_thread(
                "thread/start",
                started.thread.id,
                &started.model,
                &started.model_provider,
                effective_model,
                None,
            )?
        };

        Ok::<_, Refused>(thread_id)
    })
    .await;
    match result {
        Ok(Ok(thread_id)) => Ok(Connected {
            client: client.into_inner(),
            thread_id,
            tree,
            mode,
        }),
        Ok(Err(error)) => {
            Err(
                reclaim_handshake_failure(tree, error, reclaim_file.as_deref(), || drop(client))
                    .await,
            )
        }
        Err(_) => Err(reclaim_handshake_failure(
            tree,
            Refusal::Timeout.into(),
            reclaim_file.as_deref(),
            || drop(client),
        )
        .await),
    }
}

async fn list_codex_models(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    catalog_home: Option<&Path>,
) -> Result<ModelCatalog, Refused> {
    let cwd = CatalogCwd::new()?;
    let reclaim_file = fixture_reclaim_file(catalog_home);
    let (mut client, tree) =
        spawn_app_client(runtime, registry, cwd.path(), catalog_home, None).await?;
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
        .map_err(|_| Refused::from(Refusal::Timeout))?
        .map_err(sdk_error)?;

        let mut models: Vec<ModelInfo> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0_usize;
        loop {
            if pages == MAX_MODEL_LIST_PAGES {
                return Err(Refused {
                    code: Refusal::ProtocolError,
                    message: "Codex model/list exceeded the page bound".to_owned(),
                    source: None,
                });
            }
            pages += 1;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Refused::from(Refusal::Timeout));
            }
            let page_budget = HANDSHAKE_REQUEST_BUDGET.min(remaining);
            let response = tokio::time::timeout(
                page_budget,
                client.request::<_, ModelListResponse>(
                    codex_codes::protocol::methods::MODEL_LIST,
                    &ModelListParams {
                        cursor: cursor.clone(),
                        ..ModelListParams::default()
                    },
                ),
            )
            .await
            .map_err(|_| Refused::from(Refusal::Timeout))?
            .map_err(sdk_error)?;
            let ModelListResponse { data, next_cursor } = response;
            models.extend(
                data.into_iter()
                    .filter(|model| !model.hidden && safe_catalog_model_id(&model.id))
                    .map(|model| ModelInfo {
                        model_id: model.id,
                        api: None,
                        base_url: None,
                    }),
            );
            let Some(next) = next_cursor.filter(|value| !value.is_empty()) else {
                break;
            };
            if cursor.as_deref() == Some(next.as_str()) {
                return Err(Refused {
                    code: Refusal::ProtocolError,
                    message: "Codex model/list repeated its cursor".to_owned(),
                    source: None,
                });
            }
            cursor = Some(next);
        }
        Ok(models)
    })
    .await;

    let models = match result {
        Ok(Ok(models)) => models,
        Ok(Err(error)) => {
            return Err(
                reclaim_handshake_failure(tree, error, reclaim_file.as_deref(), || drop(client))
                    .await,
            );
        }
        Err(_) => {
            return Err(reclaim_handshake_failure(
                tree,
                Refusal::Timeout.into(),
                reclaim_file.as_deref(),
                || drop(client),
            )
            .await);
        }
    };
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: RECLAIM_BUDGET,
        })
        .await;
    write_reclaim_witness(reclaim_file.as_deref(), b"reclaimed");
    drop(client);
    ensure_reclaimed(proof)?;
    Ok(ModelCatalog::readonly(
        CatalogSource::CodexModelList,
        vec![ProviderInfo {
            id: "codex".to_owned(),
            models,
        }],
        readonly_reason::RUNTIME_MANAGED_DESTINATION,
    ))
}

#[derive(Debug, Clone)]
pub struct CodexCatalogDriver {
    catalog_home: std::path::PathBuf,
}

impl CodexDriver {
    /// Creates a test driver whose catalog read uses `home` instead of the inherited `HOME`.
    #[must_use]
    pub fn with_catalog_home(home: impl Into<std::path::PathBuf>) -> CodexCatalogDriver {
        CodexCatalogDriver {
            catalog_home: home.into(),
        }
    }
}

#[async_trait]
impl Driver for CodexCatalogDriver {
    fn id(&self) -> DriverId {
        CodexDriver.id()
    }

    fn transport(&self) -> Transport {
        CodexDriver.transport()
    }

    fn declared(&self) -> Capabilities {
        CodexDriver.declared()
    }

    fn support(&self) -> CapabilitySupportSet {
        CodexDriver.support()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        CodexDriver.supported_profiles()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        CodexDriver.pure_reasoning_support()
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        CodexDriver.structured_shot_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        CodexDriver.supports_catalog(source)
    }

    fn supports_model_selection(&self) -> bool {
        CodexDriver.supports_model_selection()
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        CodexDriver.probe(runtime, registry, profile).await
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        list_codex_models(runtime, registry, Some(&self.catalog_home)).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        CodexDriver.open(runtime, registry, options).await
    }
}

#[cfg(any(test, debug_assertions))]
struct TestClient {
    inner: Option<AsyncClient>,
    reclaimed: Option<std::path::PathBuf>,
}

// TestClient mirrors AsyncClient's SDK error type.
#[allow(clippy::result_large_err)]
#[cfg(any(test, debug_assertions))]
impl TestClient {
    async fn initialize(&mut self, params: &InitializeParams) -> Result<(), codex_codes::Error> {
        self.inner
            .as_mut()
            .expect("live client")
            .initialize(params)
            .await
            .map(|_| ())
    }

    async fn thread_start(
        &mut self,
        params: &ThreadStartParams,
    ) -> Result<codex_codes::ThreadStartResponse, codex_codes::Error> {
        self.inner
            .as_mut()
            .expect("live client")
            .thread_start(params)
            .await
    }

    async fn thread_resume(
        &mut self,
        params: &ThreadResumeParams,
    ) -> Result<codex_codes::ThreadResumeResponse, codex_codes::Error> {
        self.inner
            .as_mut()
            .expect("live client")
            .thread_resume(params)
            .await
    }

    async fn request<P: serde::Serialize, R: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        params: &P,
    ) -> Result<R, codex_codes::Error> {
        self.inner
            .as_mut()
            .expect("live client")
            .request(method, params)
            .await
    }
}

#[cfg(any(test, debug_assertions))]
impl Drop for TestClient {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        if let Some(path) = &self.reclaimed {
            let reclaimed = std::fs::metadata(path).is_ok_and(|metadata| metadata.size() > 0);
            let witness = path.with_extension("drop");
            let _ = std::fs::write(
                witness,
                if reclaimed {
                    b"after-reclaim".as_slice()
                } else {
                    b"before-reclaim".as_slice()
                },
            );
        }
    }
}

#[cfg(any(test, debug_assertions))]
fn wrap_client(client: AsyncClient, reclaimed: Option<std::path::PathBuf>) -> AppClient {
    TestClient {
        inner: Some(client),
        reclaimed,
    }
}

#[cfg(not(any(test, debug_assertions)))]
fn wrap_client(client: AsyncClient, _reclaimed: Option<std::path::PathBuf>) -> AppClient {
    client
}

#[cfg(any(test, debug_assertions))]
fn fixture_reclaim_file(catalog_home: Option<&Path>) -> Option<std::path::PathBuf> {
    catalog_home
        .map(|home| home.join("fixture-reclaimed"))
        .or_else(|| std::env::var_os("FIXTURE_RECLAIM_FILE").map(std::path::PathBuf::from))
}

#[cfg(not(any(test, debug_assertions)))]
fn fixture_reclaim_file(_catalog_home: Option<&Path>) -> Option<std::path::PathBuf> {
    None
}

#[cfg(any(test, debug_assertions))]
fn write_reclaim_witness(path: Option<&Path>, content: &[u8]) {
    if let Some(path) = path {
        let _ = std::fs::write(path, content);
    }
}

#[cfg(not(any(test, debug_assertions)))]
fn write_reclaim_witness(_path: Option<&Path>, _content: &[u8]) {}

async fn reclaim_handshake_failure(
    tree: TreeGuard,
    cause: Refused,
    reclaim_file: Option<&Path>,
    before_drop: impl FnOnce(),
) -> Refused {
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: RECLAIM_BUDGET,
        })
        .await;
    write_reclaim_witness(reclaim_file, b"reclaimed");
    before_drop();
    classify_reclaim(proof, cause)
}

fn classify_reclaim(proof: ReclaimProof, cause: Refused) -> Refused {
    match ensure_reclaimed(proof) {
        Ok(()) => cause,
        Err(reclaim) => Refused {
            source: Some(Box::new(cause)),
            ..reclaim
        },
    }
}

trait IntoInner {
    fn into_inner(self) -> AsyncClient;
}

impl IntoInner for AsyncClient {
    fn into_inner(self) -> AsyncClient {
        self
    }
}

#[cfg(any(test, debug_assertions))]
impl IntoInner for TestClient {
    fn into_inner(mut self) -> AsyncClient {
        self.inner.take().expect("live client")
    }
}

#[cfg(any(test, debug_assertions))]
fn apply_fixture_environment(command: &mut tokio::process::Command) {
    for name in [
        "FIXTURE_PLAN",
        "FIXTURE_PLAN_FILE",
        "FIXTURE_PID_FILE",
        "FIXTURE_REQUESTS_FILE",
    ] {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
}

fn ensure_reclaimed(proof: ReclaimProof) -> Result<(), Refused> {
    use crate::supervise::{Cleanup, TreeExit};
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Alive { .. }, _) => Err(Refusal::DescendantsAlive.into()),
        _ => Err(Refusal::ReclaimUnverified.into()),
    }
}

/// A resident Codex thread.
pub struct CodexSession {
    client: AsyncMutex<AsyncClient>,
    thread_id: String,
    tree: AsyncMutex<Option<TreeGuard>>,
    mode: PermissionMode,
    handle: SessionHandle,
    capabilities: Capabilities,
    closed: AtomicBool,
    cancel_requested: AtomicBool,
    startup: AtomicBool,
    active_turn: AsyncMutex<Option<(String, String)>>,
    cancel_done: Arc<Notify>,
    cancel_outcome: AsyncMutex<Option<Result<(), Refused>>>,
    interrupt_expired: AtomicBool,
    turning: AsyncMutex<()>,
    close_notify: Arc<Notify>,
    cancel_notify: Arc<Notify>,
    close_proof: AsyncMutex<Option<ReclaimProof>>,
}

impl CodexSession {
    /// Returns the final reclaim proof after [`Session::close`].
    pub async fn reclaim_proof(&self) -> Option<ReclaimProof> {
        self.close_proof.lock().await.clone()
    }

    async fn reclaim_tree(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Ok(proof);
        }
        let tree = match self.tree.lock().await.take() {
            Some(tree) => tree,
            None => return Err(Refusal::HandleClosed.into()),
        };
        let proof = tokio::time::timeout(
            Duration::from_secs(2),
            tree.reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::NotRequested,
                budget: RECLAIM_BUDGET,
            }),
        )
        .await
        .unwrap_or_else(|_| ReclaimProof {
            pgid: None,
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::NotObserved,
            tree_exit: crate::supervise::TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Failed {
                detail: "reclaim deadline elapsed".to_owned(),
            },
        });
        *self.close_proof.lock().await = Some(proof.clone());
        ensure_reclaimed(proof.clone())?;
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

    async fn attest(&self) -> Result<Attestation, Refused> {
        crate::native::pure::attest().await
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
        if let TurnRequest::StructuredShot(task) = &request
            && task.deadline.is_some_and(|deadline| {
                deadline.is_zero() || deadline > crate::hub::MAX_TURN_TIMEOUT
            })
        {
            return Err(Refusal::InvalidInput.into());
        }
        let (prompt, schema) = match request {
            TurnRequest::Agentic { prompt } => (prompt, None),
            TurnRequest::PureReasoning(_) => {
                return Err(crate::native::pure::unsupported_turn());
            }
            TurnRequest::StructuredShot(StructuredShotTask {
                prompt,
                output_schema,
                ..
            }) => (prompt, Some(output_schema)),
        };
        self.cancel_requested.store(false, Ordering::Release);
        self.interrupt_expired.store(false, Ordering::Release);
        *self.cancel_outcome.lock().await = None;
        let mut client = self.client.lock().await;
        enum Startup {
            Done(Result<String, Refused>),
            Close,
            Cancel,
        }
        let startup = {
            {
                let _active = self.active_turn.lock().await;
                self.startup.store(true, Ordering::Release);
            }
            let params = TurnStartParams {
                thread_id: self.thread_id.clone(),
                input: vec![UserInput::Text {
                    text: prompt,
                    text_elements: None,
                }],
                output_schema: schema,
                ..Default::default()
            };
            let start = client.turn_start(&params);
            tokio::pin!(start);
            tokio::select! {
                result = &mut start => Startup::Done(
                    result
                        .map(|response| response.turn.id)
                        .map_err(sdk_error),
                ),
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
        let turn_id = match startup {
            Startup::Done(Ok(turn_id)) => {
                let mut active = self.active_turn.lock().await;
                *active = Some((self.thread_id.clone(), turn_id.clone()));
                self.startup.store(false, Ordering::Release);
                drop(active);
                turn_id
            }
            Startup::Done(Err(refusal)) => {
                {
                    let _active = self.active_turn.lock().await;
                    self.startup.store(false, Ordering::Release);
                }
                if self.cancel_requested.load(Ordering::Acquire) {
                    *self.cancel_outcome.lock().await = Some(Err(Refused {
                        code: refusal.code,
                        message: refusal.message.clone(),
                        source: None,
                    }));
                    self.cancel_done.notify_one();
                }
                return Err(refusal);
            }
            Startup::Close => {
                {
                    let _active = self.active_turn.lock().await;
                    self.startup.store(false, Ordering::Release);
                }
                drop(client);
                return Ok(cancelled_outcome());
            }
            Startup::Cancel => {
                {
                    let _active = self.active_turn.lock().await;
                    self.startup.store(false, Ordering::Release);
                }
                drop(client);
                self.closed.store(true, Ordering::Release);
                let cancel_result = match self.reclaim_tree().await {
                    Ok(_) => Ok(()),
                    Err(error) => Err(Refused {
                        code: error.code,
                        message: error.message.clone(),
                        source: None,
                    }),
                };
                *self.cancel_outcome.lock().await = Some(cancel_result);
                self.cancel_done.notify_one();
                return Ok(cancelled_outcome());
            }
        };
        let result = {
            enum Phase {
                Done(Result<TurnOutcome, Refused>),
                Cancel,
                Close,
            }
            let phase = tokio::select! {
                result = stream_turn(&mut client, self.mode, sink) => Phase::Done(result),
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
                Phase::Done(result) => result,
                Phase::Close => Ok(cancelled_outcome()),
                Phase::Cancel => {
                    *self.active_turn.lock().await = None;
                    if self.closed.load(Ordering::Acquire) {
                        Ok(cancelled_outcome())
                    } else {
                        let interrupt = async {
                            client
                                .turn_interrupt(&TurnInterruptParams {
                                    thread_id: self.thread_id.clone(),
                                    turn_id: turn_id.clone(),
                                })
                                .await
                                .map_err(sdk_error)?;
                            stream_turn(&mut client, self.mode, sink).await
                        };
                        tokio::select! {
                            result = tokio::time::timeout(CANCEL_DRAIN_BUDGET, interrupt) => {
                                match result {
                                    Ok(result) => result,
                                    Err(_) => {
                                        self.interrupt_expired.store(true, Ordering::Release);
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
        *self.active_turn.lock().await = None;
        if self.cancel_requested.load(Ordering::Acquire) {
            let cancel_result = if self.interrupt_expired.load(Ordering::Acquire) {
                Err(Refusal::Timeout.into())
            } else {
                result.as_ref().map(|_| ()).map_err(|error| Refused {
                    code: error.code,
                    message: error.message.clone(),
                    source: None,
                })
            };
            *self.cancel_outcome.lock().await = Some(cancel_result);
            self.cancel_done.notify_one();
        }
        result
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Refusal::HandleClosed.into());
        }
        let active = self.active_turn.lock().await;
        if active.is_none() && !self.startup.load(Ordering::Acquire) {
            return Err(Refusal::InvalidInput.into());
        }
        if self.cancel_requested.swap(true, Ordering::AcqRel) {
            return Err(Refusal::InvalidInput.into());
        }
        drop(active);
        let settled = self.cancel_done.notified();
        tokio::pin!(settled);
        self.cancel_notify.notify_one();
        tokio::select! {
            () = &mut settled => self.cancel_outcome.lock().await.take()
                .ok_or_else(|| Refused::from(Refusal::Timeout))
                .and_then(std::convert::identity),
            () = self.close_notify.notified() => Err(Refusal::HandleClosed.into()),
            () = tokio::time::sleep(CANCEL_WAIT_BUDGET) => Err(Refusal::Timeout.into()),
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Ok(proof);
        }
        self.closed.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
        self.close_notify.notify_one();
        let _turning = tokio::time::timeout(Duration::from_secs(2), self.turning.lock())
            .await
            .map_err(|_| Refusal::Timeout)?;
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Ok(proof);
        }
        self.close_notify.notify_waiters();
        self.close_notify.notify_one();
        *self.active_turn.lock().await = None;
        *self.cancel_outcome.lock().await = Some(Ok(()));
        self.cancel_done.notify_one();
        let proof = self.reclaim_tree().await?;
        drop(self.client.lock().await);
        Ok(proof)
    }
}

fn cancelled_outcome() -> TurnOutcome {
    TurnOutcome {
        stop: StopReason::Cancelled,
        usage: None,
    }
}

async fn stream_turn(
    client: &mut AsyncClient,
    mode: PermissionMode,
    sink: &dyn FrameSink,
) -> Result<TurnOutcome, Refused> {
    let mut usage = None;
    loop {
        let Some(message) = client.next_message().await.map_err(sdk_error)? else {
            return Err(Refusal::ProtocolError.into());
        };
        match message {
            ServerMessage::Request { id, request } => {
                respond_request(client, id, request, mode).await?
            }
            ServerMessage::Notification(notification) => {
                if let Notification::ThreadTokenUsageUpdated(update) = &notification {
                    let last = &update.token_usage.last;
                    usage = Some(Usage {
                        input_tokens: u64::try_from(last.input_tokens).unwrap_or(0),
                        output_tokens: u64::try_from(last.output_tokens).unwrap_or(0),
                    });
                }
                if let Some(frame) = notification_frame(&notification) {
                    sink.push(frame)?;
                }
                if let Notification::TurnCompleted(completed) = notification {
                    return Ok(TurnOutcome {
                        stop: match completed.turn.status {
                            TurnStatus::Completed => StopReason::EndTurn,
                            TurnStatus::Interrupted => StopReason::Cancelled,
                            TurnStatus::Failed => StopReason::Refused(Refusal::ProtocolError),
                            TurnStatus::InProgress => return Err(Refusal::ProtocolError.into()),
                        },
                        usage,
                    });
                }
            }
        }
    }
}

fn notification_frame(notification: &Notification) -> Option<TurnFrame> {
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
        Notification::ItemStarted(item) => item_frame(&item.item, true),
        Notification::ItemCompleted(item) => item_frame(&item.item, false),
        _ => None,
    }
}

fn item_frame(item: &codex_codes::ThreadItem, started: bool) -> Option<TurnFrame> {
    match &item.payload {
        codex_codes::ThreadItemPayload::CommandExecution {
            id,
            command,
            aggregated_output,
            ..
        } => {
            if started {
                Some(TurnFrame::ToolCall {
                    id: id.clone(),
                    name: "commandExecution".to_owned(),
                    input: json!({ "command": command }),
                })
            } else {
                Some(TurnFrame::ToolCallUpdate {
                    id: id.clone(),
                    output: aggregated_output.clone().unwrap_or_default(),
                })
            }
        }
        _ => None,
    }
}

pub(crate) fn sdk_error(error: codex_codes::Error) -> Refused {
    let code = match error {
        codex_codes::Error::BinaryNotFound { .. } => Refusal::NotInstalled,
        _ => Refusal::ProtocolError,
    };
    Refused {
        code,
        message: match code {
            Refusal::NotInstalled => "codex runtime is not installed".to_owned(),
            _ => "codex SDK request failed".to_owned(),
        },
        source: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(code: Refusal) -> Refused {
        code.into()
    }

    #[test]
    fn successful_reclaim_preserves_original_cause() {
        let clean = ReclaimProof {
            pgid: Some(1),
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::Exited,
            tree_exit: crate::supervise::TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Done {
                escalated_to_kill: false,
            },
        };
        assert!(ensure_reclaimed(clean.clone()).is_ok());
        assert_eq!(
            classify_reclaim(clean.clone(), refusal(Refusal::ProtocolError)).code,
            Refusal::ProtocolError
        );
        assert_eq!(
            classify_reclaim(clean, refusal(Refusal::Timeout)).code,
            Refusal::Timeout
        );
    }

    #[test]
    fn survivor_refusal_takes_precedence_and_retains_cause() {
        let alive = ReclaimProof {
            pgid: Some(1),
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::Exited,
            tree_exit: crate::supervise::TreeExit::Alive {
                survivors: vec![crate::supervise::Survivor {
                    pid: 2,
                    ppid: 1,
                    comm: "fixture".to_owned(),
                }],
            },
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Failed {
                detail: "fixture".to_owned(),
            },
        };
        assert_eq!(
            ensure_reclaimed(alive.clone()).expect_err("survivors").code,
            Refusal::DescendantsAlive
        );
        let error = classify_reclaim(alive, refusal(Refusal::ProtocolError));
        assert_eq!(error.code, Refusal::DescendantsAlive);
        assert!(error.source.is_some());
        let unverified = ReclaimProof {
            pgid: None,
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::NotObserved,
            tree_exit: crate::supervise::TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Failed {
                detail: "fixture".to_owned(),
            },
        };
        assert_eq!(
            ensure_reclaimed(unverified).expect_err("unverified").code,
            Refusal::ReclaimUnverified
        );
        let survivor = ReclaimProof {
            pgid: Some(1),
            reason: ReclaimReason::Shutdown,
            leader_exit: crate::supervise::LeaderExit::Exited,
            tree_exit: crate::supervise::TreeExit::Alive {
                survivors: vec![crate::supervise::Survivor {
                    pid: 2,
                    ppid: 1,
                    comm: "fixture".to_owned(),
                }],
            },
            abort: AbortObservation::NotRequested,
            cleanup: crate::supervise::Cleanup::Failed {
                detail: "fixture".to_owned(),
            },
        };
        assert_eq!(
            ensure_reclaimed(survivor.clone())
                .expect_err("timeout survivors")
                .code,
            Refusal::DescendantsAlive
        );
        let error = classify_reclaim(survivor, refusal(Refusal::Timeout));
        assert_eq!(error.code, Refusal::DescendantsAlive);
        assert!(error.source.is_some());
    }

    #[test]
    fn effective_model_selection_omits_synthetic_codex_provider() {
        let synthetic = effective_model_selection(&ModelSelection {
            provider: Some("codex".to_owned()),
            model_id: "gpt-5".to_owned(),
        });
        assert_eq!(synthetic.provider, None);
        assert_eq!(synthetic.model_id, "gpt-5");
        assert!(
            checked_thread(
                "thread/start",
                "thread-1".to_owned(),
                "gpt-5",
                "openai",
                Some(&synthetic),
                None,
            )
            .is_ok()
        );

        let explicit = effective_model_selection(&ModelSelection {
            provider: Some("requested-provider".to_owned()),
            model_id: "gpt-5".to_owned(),
        });
        assert_eq!(explicit.provider.as_deref(), Some("requested-provider"));
        assert_eq!(explicit.model_id, "gpt-5");
        assert_eq!(
            checked_thread(
                "thread/start",
                "thread-1".to_owned(),
                "gpt-5",
                "other-provider",
                Some(&explicit),
                None,
            )
            .expect_err("explicit provider mismatch must fail")
            .code,
            Refusal::CapabilityUnproven
        );
    }
}
