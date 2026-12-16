//! Codex app-server implementation using the native SDK for protocol access.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use agents_hub_core::supervise::{
    AbortObservation, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest, Supervisor,
    TreeGuard,
};
use agents_hub_core::{
    Attestation, Capabilities, DenyAll, Driver, DriverId, FrameSink, OneShotTask,
    PermissionDecision, PermissionPolicy, PermissionRequest, ProbeReport, PureReasoning, Refusal,
    Refused, RuntimeHandle, RuntimeRegistry, Session, SessionHandle, SessionOptions, StopReason,
    Transport, TurnFrame, TurnOutcome, TurnRequest, Usage,
};
use async_trait::async_trait;
use codex_codes::{
    AppServerBuilder, AsyncClient, ClientInfo, InitializeParams, Notification, ServerMessage,
    ServerRequest, ThreadStartParams, TurnInterruptParams, TurnStartParams, TurnStatus, UserInput,
};
use serde_json::json;
use tokio::sync::{Mutex as AsyncMutex, Notify};

const HANDSHAKE_BUDGET: Duration = Duration::from_secs(10);
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};

/// Driver for the Codex app-server.
#[derive(Debug, Default, Clone, Copy)]
pub struct CodexDriver;

#[async_trait]
impl Driver for CodexDriver {
    fn id(&self) -> DriverId {
        DriverId::Codex
    }

    fn transport(&self) -> Transport {
        Transport::NativeSdk {
            sdk: agents_hub_core::Sdk::Codex,
            args: Vec::new(),
        }
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            zero_tool_seal: false,
            destination_attestation: false,
            permission_policy: true,
            mcp_injection: false,
            resume: true,
        }
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ProbeReport, Refused> {
        let started = Instant::now();
        let connected = spawn_connected(runtime, registry, &std::env::temp_dir(), None).await?;
        let proof = connected.reclaim(ReclaimReason::Shutdown).await;
        ensure_reclaimed(proof)?;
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
        let connected =
            spawn_connected(runtime, registry, &options.cwd, Some(options.policy)).await?;
        Ok(Box::new(CodexSession {
            client: AsyncMutex::new(connected.client),
            thread_id: connected.thread_id,
            tree: AsyncMutex::new(Some(connected.tree)),
            policy: connected.policy,
            handle: SessionHandle::mint(),
            capabilities: self.declared(),
            closed: AtomicBool::new(false),
            active_turn: AsyncMutex::new(None),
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
    policy: PermissionPolicy,
}

impl Connected {
    async fn reclaim(self, reason: ReclaimReason) -> ReclaimProof {
        self.tree
            .reclaim(ReclaimRequest {
                reason,
                abort: AbortObservation::NotRequested,
                budget: RECLAIM_BUDGET,
            })
            .await
    }
}

/// Spawns and initializes a verified Codex app-server through the supervisor.
///
/// The SDK owns the child and the supervisor retains its process-group identity.
/// Reclaim the tree before dropping the client so SDK cleanup cannot race the ladder.
pub(crate) async fn spawn_connected(
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    policy: Option<PermissionPolicy>,
) -> Result<Connected, Refused> {
    let verified = registry.resolve(runtime)?;
    registry.revalidate(runtime)?;
    let builder = AppServerBuilder::new()
        .command(verified.canonical.clone())
        .working_directory(cwd)
        .extra_args(verified.args.iter().cloned());
    let mut command = builder.build_command().map_err(sdk_error)?;
    apply_fixture_environment(&mut command);

    let spawned = Supervisor::new().spawn_command(command).await?;

    let (child, tree) = spawned.hand_over();
    let mut client = AsyncClient::new(child).map_err(sdk_error)?;

    let policy = policy.unwrap_or_else(DenyAll::policy);
    let result = tokio::time::timeout(HANDSHAKE_BUDGET, async {
        client
            .initialize(&InitializeParams {
                client_info: ClientInfo {
                    name: "agents-hub".to_owned(),
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    title: None,
                },
                capabilities: None,
            })
            .await
            .map_err(sdk_error)?;

        let thread = client
            .thread_start(&ThreadStartParams {
                cwd: Some(cwd.to_string_lossy().into_owned()),
                approval_policy: Some(codex_codes::AskForApproval::OnRequest),
                ..Default::default()
            })
            .await
            .map_err(sdk_error)?;

        Ok::<_, Refused>(thread.thread.id)
    })
    .await;
    match result {
        Ok(Ok(thread_id)) => Ok(Connected {
            client,
            thread_id,
            tree,
            policy,
        }),
        Ok(Err(error)) => {
            drop(client);
            let proof = tree
                .reclaim(ReclaimRequest {
                    reason: ReclaimReason::Shutdown,
                    abort: AbortObservation::NotRequested,
                    budget: RECLAIM_BUDGET,
                })
                .await;
            let _ = ensure_reclaimed(proof);
            Err(error)
        }
        Err(_) => {
            drop(client);
            let proof = tree
                .reclaim(ReclaimRequest {
                    reason: ReclaimReason::Shutdown,
                    abort: AbortObservation::NotRequested,
                    budget: RECLAIM_BUDGET,
                })
                .await;
            let _ = ensure_reclaimed(proof);
            Err(Refusal::Timeout.into())
        }
    }
}

fn apply_fixture_environment(command: &mut tokio::process::Command) {
    for name in ["FIXTURE_PLAN", "FIXTURE_PLAN_FILE", "FIXTURE_PID_FILE"] {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
}

fn ensure_reclaimed(proof: ReclaimProof) -> Result<(), Refused> {
    use agents_hub_core::supervise::{Cleanup, TreeExit};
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
    policy: PermissionPolicy,
    handle: SessionHandle,
    capabilities: Capabilities,
    closed: AtomicBool,
    active_turn: AsyncMutex<Option<(String, String)>>,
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
        let (prompt, schema) = match request {
            TurnRequest::Agentic { prompt } => (prompt, None),
            TurnRequest::PureReasoning(PureReasoning { .. }) => {
                return Err(Refusal::Unsupported.into());
            }
            TurnRequest::OneShot(OneShotTask {
                prompt,
                output_schema,
                ..
            }) => (prompt, Some(output_schema)),
        };
        let mut client = self.client.lock().await;
        let response = client
            .turn_start(&TurnStartParams {
                thread_id: self.thread_id.clone(),
                input: vec![UserInput::Text {
                    text: prompt,
                    text_elements: None,
                }],
                output_schema: schema,
                ..Default::default()
            })
            .await
            .map_err(sdk_error)?;
        *self.active_turn.lock().await = Some((self.thread_id.clone(), response.turn.id));
        let result = tokio::select! {
            result = stream_turn(&mut client, &self.policy, sink) => result,
            () = self.close_notify.notified() => Ok(cancelled_outcome()),
            () = self.cancel_notify.notified() => Ok(cancelled_outcome()),
        };
        *self.active_turn.lock().await = None;
        result
    }

    async fn cancel(&self) -> Result<(), Refused> {
        let active = self.active_turn.lock().await.clone();
        let Some((thread_id, turn_id)) = active else {
            return Err(Refusal::InvalidInput.into());
        };
        self.cancel_notify.notify_one();
        self.client
            .lock()
            .await
            .turn_interrupt(&TurnInterruptParams { thread_id, turn_id })
            .await
            .map_err(sdk_error)?;
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        if let Some(proof) = self.close_proof.lock().await.clone() {
            return Ok(proof);
        }
        self.close_notify.notify_waiters();
        let _turning = tokio::time::timeout(Duration::from_secs(2), self.turning.lock())
            .await
            .map_err(|_| Refusal::Timeout)?;
        self.close_notify.notify_waiters();
        drop(self.client.lock().await);
        let tree = self.tree.lock().await.take().ok_or(Refusal::HandleClosed)?;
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
            leader_exit: agents_hub_core::supervise::LeaderExit::NotObserved,
            tree_exit: agents_hub_core::supervise::TreeExit::Unverified,
            abort: AbortObservation::NotRequested,
            cleanup: agents_hub_core::supervise::Cleanup::Failed {
                detail: "reclaim deadline elapsed".to_owned(),
            },
        });
        *self.close_proof.lock().await = Some(proof.clone());
        ensure_reclaimed(proof.clone())?;
        Ok(proof)
    }
}

fn cancelled_outcome() -> TurnOutcome {
    TurnOutcome {
        stop: StopReason::Cancelled,
        usage: None,
    }
}

async fn respond_request(
    client: &mut AsyncClient,
    id: codex_codes::RequestId,
    request: ServerRequest,
    policy: &PermissionPolicy,
) -> Result<(), Refused> {
    let decision = permission_decision(&request, policy).await;
    match request {
        ServerRequest::CmdExecApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::CommandExecutionRequestApprovalResponse::accept()
            } else {
                codex_codes::CommandExecutionRequestApprovalResponse::decline()
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::FileChangeApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::FileChangeRequestApprovalResponse::accept()
            } else {
                codex_codes::FileChangeRequestApprovalResponse::decline()
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::ApplyPatchApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::ApplyPatchApprovalResponse::approved()
            } else {
                codex_codes::ApplyPatchApprovalResponse::denied("denied by permission policy")
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::ExecCommandApproval(_) => {
            let response = if decision == PermissionDecision::AllowOnce {
                codex_codes::ExecCommandApprovalResponse::approved()
            } else {
                codex_codes::ExecCommandApprovalResponse::denied("denied by permission policy")
            };
            client.respond(id, &response).await.map_err(sdk_error)
        }
        ServerRequest::PermissionsRequestApproval(_) => client
            .respond(
                id,
                &codex_codes::PermissionsRequestApprovalResponse {
                    permissions: codex_codes::GrantedPermissionProfile::default(),
                    scope: None,
                    strict_auto_review: None,
                },
            )
            .await
            .map_err(sdk_error),
        ServerRequest::ToolRequestUserInput(_) => client
            .respond(id, &codex_codes::ToolRequestUserInputResponse::default())
            .await
            .map_err(sdk_error),
        ServerRequest::ItemToolCall(_) => client
            .respond(
                id,
                &codex_codes::DynamicToolCallResponse {
                    success: false,
                    ..Default::default()
                },
            )
            .await
            .map_err(sdk_error),
        ServerRequest::ChatgptAuthTokensRefresh(_) => client
            .respond_error(id, -32000, "credentials are owned by the harness")
            .await
            .map_err(sdk_error),
        ServerRequest::AttestationGenerate(_) => client
            .respond_error(id, -32001, "destination attestation is unsupported")
            .await
            .map_err(sdk_error),
        _ => client
            .respond_error(id, -32601, "method not supported")
            .await
            .map_err(sdk_error),
    }
}

async fn permission_decision(request: &ServerRequest, policy: &PermissionPolicy) -> PermissionDecision {
    let exec_summary;
    let (tool, summary) = match request {
        ServerRequest::CmdExecApproval(params) => (
            "commandExecution",
            params.command.as_deref().unwrap_or("command approval"),
        ),
        ServerRequest::FileChangeApproval(_) => ("fileChange", "file change approval"),
        ServerRequest::ApplyPatchApproval(_) => ("applyPatch", "patch approval"),
        ServerRequest::ExecCommandApproval(params) => {
            exec_summary = params.command.join(" ");
            ("execCommand", exec_summary.as_str())
        }
        _ => return PermissionDecision::Deny,
    };
    policy(PermissionRequest { tool: tool.to_owned(), summary: summary.to_owned() }).wait().await
}

async fn stream_turn(
    client: &mut AsyncClient,
    policy: &PermissionPolicy,
    sink: &dyn FrameSink,
) -> Result<TurnOutcome, Refused> {
    let mut usage = None;
    loop {
        let Some(message) = client.next_message().await.map_err(sdk_error)? else {
            return Err(Refusal::ProtocolError.into());
        };
        match message {
            ServerMessage::Request { id, request } => {
                respond_request(client, id, request, policy).await?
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

fn sdk_error(error: codex_codes::Error) -> Refused {
    let code = match error {
        codex_codes::Error::BinaryNotFound { .. } => Refusal::NotInstalled,
        _ => Refusal::ProtocolError,
    };
    Refused {
        code,
        message: format!("Codex SDK error: {error}"),
        source: Some(Box::new(error)),
    }
}
