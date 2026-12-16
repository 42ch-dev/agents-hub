//! Official Agent Client Protocol driver over a host-owned process tree.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, InitializeRequest, NewSessionRequest,
    PermissionOptionKind, PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, SessionId, SessionNotification,
    SessionUpdate, StopReason as AcpStopReason, TextContent, ToolCallContent, ToolCallUpdate,
};
use agent_client_protocol::{
    Agent, ByteStreams, Client, Error as AcpError, ErrorCode, on_receive_notification,
    on_receive_request,
};
use agents_hub_core::supervise::{
    AbortObservation, Cleanup, LeaderExit, ProcessTree, ReclaimProof, ReclaimRequest, SpawnSpec,
    StdioMode, Supervisor, TreeExit, TreeStdio,
};
use agents_hub_core::{
    Attestation, Capabilities, DenyAll, Driver, DriverId, FrameSink, PermissionDecision,
    PermissionPolicy, PermissionRequest, ProbeReport, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, Session, SessionHandle, SessionOptions, StopReason, Transport, TurnFrame,
    TurnOutcome, TurnRequest,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

/// Capabilities this driver can prove before a session is opened.
fn declared_capabilities() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        zero_tool_seal: false,
        destination_attestation: false,
        permission_policy: true,
        mcp_injection: false,
        resume: false,
    }
}

fn refused(code: Refusal, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
        source: None,
    }
}

fn map_acp_error(error: AcpError) -> Refused {
    let code = if error.code == ErrorCode::REQUEST_CANCELLED {
        Refusal::Cancelled
    } else {
        Refusal::ProtocolError
    };
    Refused {
        code,
        message: format!("ACP error: {}", error.message),
        source: Some(Box::new(error)),
    }
}

fn observed_from_agent(capabilities: &AgentCapabilities) -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        zero_tool_seal: false,
        destination_attestation: false,
        permission_policy: true,
        mcp_injection: false,
        resume: capabilities.load_session,
    }
}

fn map_stop(reason: AcpStopReason) -> StopReason {
    match reason {
        AcpStopReason::EndTurn => StopReason::EndTurn,
        AcpStopReason::MaxTurnRequests => StopReason::MaxTurns,
        AcpStopReason::Cancelled => StopReason::Cancelled,
        _ => StopReason::Refused(Refusal::Unsupported),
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
    }
    String::new()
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
            name: call
                .name
                .clone()
                .unwrap_or_else(|| call.title.clone()),
            input: call.raw_input.clone().unwrap_or_default(),
        }),
        SessionUpdate::ToolCallUpdate(update) => Some(TurnFrame::ToolCallUpdate {
            id: update.tool_call_id.0.to_string(),
            output: tool_update_output(update),
        }),
        SessionUpdate::Plan(plan) => Some(TurnFrame::Status {
            message: plan
                .entries
                .iter()
                .map(|entry| entry.content.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        }),
        _ => None,
    }
}

fn permission_response(
    request: &RequestPermissionRequest,
    policy: &PermissionPolicy,
) -> RequestPermissionResponse {
    let tool = request
        .tool_call
        .fields
        .name
        .as_deref()
        .or(request.tool_call.fields.title.as_deref())
        .unwrap_or("");
    let summary = request.tool_call.fields.title.as_deref().unwrap_or("");
    let decision = policy(&PermissionRequest { tool, summary });
    match decision {
        PermissionDecision::AllowOnce => {
            let option = request
                .options
                .iter()
                .find(|option| option.kind == PermissionOptionKind::AllowOnce);
            match option {
                Some(option) => RequestPermissionResponse::new(
                    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
                        option.option_id.clone(),
                    )),
                ),
                None => RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
            }
        }
        PermissionDecision::Deny => RequestPermissionResponse::new(
            RequestPermissionOutcome::Cancelled,
        ),
    }
}

enum TurnEvent {
    Frame(TurnFrame),
    Done(Result<TurnOutcome, Refused>),
}

struct SessionShared {
    session: Mutex<Option<SessionId>>,
    turn: Mutex<Option<(u64, mpsc::UnboundedSender<TurnEvent>)>>,
    next_turn: AtomicU64,
    active: watch::Sender<bool>,
}

fn map_notification(notification: &SessionNotification, shared: &SessionShared) -> Option<TurnFrame> {
    let expected = shared.session.lock().ok()?.clone()?;
    if notification.session_id != expected {
        return None;
    }
    map_update(&notification.update)
}

fn shutdown_request() -> ReclaimRequest {
    ReclaimRequest {
        reason: agents_hub_core::supervise::ReclaimReason::Shutdown,
        abort: AbortObservation::NotRequested,
        budget: agents_hub_core::supervise::ReclaimBudget::default(),
    }
}

async fn spawn_acp(
    supervisor: &Supervisor,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
) -> Result<(ProcessTree, TreeStdio, RuntimeHandle), Refused> {
    registry.revalidate(runtime)?;
    let verified = registry.resolve(runtime)?;
    let Transport::Acp { args } = &verified.transport else {
        return Err(refused(Refusal::Unsupported, "runtime transport is not ACP"));
    };
    let program = verified.canonical.clone();
    let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let env: Vec<(String, OsString)> = ["FIXTURE_PLAN", "FIXTURE_PID_FILE"]
        .into_iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (key.to_owned(), value)))
        .collect();
    let spec = SpawnSpec {
        program: &program,
        args: &os_args,
        cwd,
        env: &env,
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Null,
    };
    let spawned = supervisor.spawn(spec).await?;
    let (tree, stdio) = spawned.into_parts();
    Ok((tree, stdio, runtime.clone()))
}

/// The ACP driver implementing the foundation driver contract.
#[derive(Debug, Default, Clone, Copy)]
pub struct AcpDriver {
    supervisor: Supervisor,
}

impl AcpDriver {
    /// Creates an ACP driver backed by the host supervisor.
    #[must_use]
    pub fn new() -> Self {
        Self {
            supervisor: Supervisor::new(),
        }
    }

    /// Opens a session returning the concrete session with its reclaim handle.
    ///
    /// # Errors
    ///
    /// Returns a deterministic refusal when the runtime cannot be resolved, spawned or handshaken.
    pub async fn open_session(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<AcpSession, Refused> {
        let declared = declared_capabilities();
        let (tree, stdio, runtime_handle) =
            spawn_acp(&self.supervisor, runtime, registry, &options.cwd).await?;
        let pgid = tree.id().pgid;
        let active = watch::channel(false).0;
        let shared = Arc::new(SessionShared {
            session: Mutex::new(None),
            turn: Mutex::new(None),
            next_turn: AtomicU64::new(0),
            active: active.clone(),
        });
        let (ready_tx, ready_rx) =
            oneshot::channel::<Result<(ConnectionTo<Agent>, SessionId, Capabilities), Refused>>();
        let policy = options.policy.clone();
        let cwd = options.cwd.clone();
        let notify_shared = shared.clone();
        let init_shared = shared.clone();
        let builder = Client
            .v1()
            .name("agents-hub")
            .on_receive_notification(
                async move |notification: SessionNotification, _cx| {
                    if let Some(frame) = map_notification(&notification, &notify_shared) {
                        let slot = notify_shared.turn.lock().expect("turn slot lock");
                        if let Some((_, tx)) = slot.as_ref() {
                            let _ = tx.send(TurnEvent::Frame(frame));
                        }
                    }
                    Ok(())
                },
                on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _cx| {
                    responder.respond(permission_response(&request, &policy))
                },
                on_receive_request!(),
            );
        let transport = ByteStreams::new(stdio.stdin.compat_write(), stdio.stdout.compat());
        let join = tokio::spawn(async move {
            let result = builder
                .connect_with(
                    transport,
                    |connection: ConnectionTo<Agent>| async move {
                        let init = match connection
                            .send_request(InitializeRequest::new(ProtocolVersion::V1))
                            .block_task()
                            .await
                        {
                            Ok(response) => response,
                            Err(error) => {
                                let _ = ready_tx.send(Err(map_acp_error(error)));
                                return Ok(());
                            }
                        };
                        let negotiated =
                            declared.narrow(observed_from_agent(&init.agent_capabilities));
                        let new_session = match connection
                            .send_request(NewSessionRequest::new(cwd))
                            .block_task()
                            .await
                        {
                            Ok(response) => response,
                            Err(error) => {
                                let _ = ready_tx.send(Err(map_acp_error(error)));
                                return Ok(());
                            }
                        };
                        *init_shared.session.lock().expect("session slot lock") =
                            Some(new_session.session_id.clone());
                        let _ = ready_tx.send(Ok((
                            connection.clone(),
                            new_session.session_id,
                            negotiated,
                        )));
                        connection.incoming_closed().await;
                        Ok(())
                    },
                )
                .await;
            let _ = result;
        });
        match ready_rx.await {
            Ok(Ok((connection, session_id, negotiated))) => Ok(AcpSession {
                id: SessionHandle::mint(),
                negotiated,
                connection,
                session_id,
                shared,
                process: Mutex::new(Some(tree)),
                connection_task: Mutex::new(Some(join)),
                pgid: Some(pgid),
                runtime: runtime_handle,
                closed: AtomicBool::new(false),
            }),
            Ok(Err(refusal)) => {
                join.abort();
                let _ = tree.reclaim(shutdown_request()).await;
                Err(refusal)
            }
            Err(_) => {
                join.abort();
                let _ = tree.reclaim(shutdown_request()).await;
                Err(refused(
                    Refusal::ProtocolError,
                    "ACP connection ended during handshake",
                ))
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

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ProbeReport, Refused> {
        let declared = declared_capabilities();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let (tree, stdio, runtime_handle) =
            spawn_acp(&self.supervisor, runtime, registry, &cwd).await?;
        let policy = DenyAll::policy();
        let builder = Client
            .v1()
            .name("agents-hub")
            .on_receive_notification(
                async move |_notification: SessionNotification, _cx| Ok(()),
                on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _cx| {
                    responder.respond(permission_response(&request, &policy))
                },
                on_receive_request!(),
            );
        let transport = ByteStreams::new(stdio.stdin.compat_write(), stdio.stdout.compat());
        let result = builder
            .connect_with(
                transport,
                |connection: ConnectionTo<Agent>| async move {
                    let started = Instant::now();
                    let init = connection
                        .send_request(InitializeRequest::new(ProtocolVersion::V1))
                        .block_task()
                        .await?;
                    let handshake = started.elapsed();
                    Ok::<_, AcpError>((
                        handshake,
                        declared.narrow(observed_from_agent(&init.agent_capabilities)),
                    ))
                },
            )
            .await;
        let _ = tree.reclaim(shutdown_request()).await;
        match result {
            Ok((handshake, negotiated)) => Ok(ProbeReport {
                runtime: runtime_handle,
                driver: DriverId::Acp,
                negotiated,
                handshake,
            }),
            Err(error) => Err(map_acp_error(error)),
        }
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        Ok(Box::new(self.open_session(runtime, registry, options).await?))
    }
}

/// A live ACP session with an explicit reclaim handle.
pub struct AcpSession {
    id: SessionHandle,
    negotiated: Capabilities,
    connection: ConnectionTo<Agent>,
    session_id: SessionId,
    shared: Arc<SessionShared>,
    process: Mutex<Option<ProcessTree>>,
    connection_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pgid: Option<u32>,
    runtime: RuntimeHandle,
    closed: AtomicBool,
}

impl AcpSession {
    /// Returns the runtime handle this session was opened on.
    #[must_use]
    pub fn runtime(&self) -> &RuntimeHandle {
        &self.runtime
    }

    /// Reclaims the process tree and returns the supervisor's proof.
    pub async fn reclaim(&self, request: ReclaimRequest) -> ReclaimProof {
        let tree = self.process.lock().expect("process lock").take();
        let proof = match tree {
            Some(tree) => tree.reclaim(request).await,
            None => ReclaimProof {
                pgid: self.pgid,
                reason: request.reason,
                leader_exit: LeaderExit::Gone,
                tree_exit: TreeExit::Gone,
                abort: request.abort,
                cleanup: Cleanup::Skipped,
            },
        };
        if let Some(handle) = self.connection_task.lock().expect("task lock").take() {
            handle.abort();
        }
        proof
    }
}

#[async_trait::async_trait]
impl Session for AcpSession {
    fn id(&self) -> SessionHandle {
        self.id.clone()
    }

    fn capabilities(&self) -> Capabilities {
        self.negotiated
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Refusal::HandleClosed.into());
        }
        let prompt = match request {
            TurnRequest::PureReasoning(pure) => {
                let attestation = self.attest().await?;
                attestation.check_prelude(&pure.destination)?;
                pure.prompt
            }
            TurnRequest::Agentic { prompt } => prompt,
            TurnRequest::OneShot(task) => task.prompt,
        };
        let turn_id = self.shared.next_turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, mut rx) = mpsc::unbounded_channel();
        {
            let mut slot = self.shared.turn.lock().expect("turn slot lock");
            if slot.is_some() {
                return Err(refused(Refusal::InvalidInput, "a turn is already in progress"));
            }
            *slot = Some((turn_id, tx.clone()));
        }
        self.shared.active.send_replace(true);
        let shared = self.shared.clone();
        let connection = self.connection.clone();
        let session_id = self.session_id.clone();
        tokio::spawn(async move {
            let result = connection
                .send_request(PromptRequest::new(
                    session_id,
                    vec![ContentBlock::Text(TextContent::new(prompt))],
                ))
                .block_task()
                .await
                .map(|response| TurnOutcome {
                    stop: map_stop(response.stop_reason),
                    usage: None,
                })
                .map_err(map_acp_error);
            {
                let mut slot = shared.turn.lock().expect("turn slot lock");
                if slot.as_ref().is_some_and(|(id, _)| *id == turn_id) {
                    *slot = None;
                }
            }
            shared.active.send_replace(false);
            let _ = tx.send(TurnEvent::Done(result));
        });
        loop {
            match rx.recv().await {
                Some(TurnEvent::Frame(frame)) => sink.push(frame)?,
                Some(TurnEvent::Done(result)) => return result,
                None => {
                    return Err(refused(
                        Refusal::ProtocolError,
                        "turn event channel closed before the outcome",
                    ));
                }
            }
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Refusal::HandleClosed.into());
        }
        self.connection
            .send_notification_to(Agent, CancelNotification::new(self.session_id.clone()))
            .map_err(map_acp_error)?;
        let mut active = self.shared.active.subscribe();
        if *active.borrow() {
            let _ = active.wait_for(|active| !*active).await;
        }
        Ok(())
    }

    async fn close(&self) -> Result<(), Refused> {
        self.closed.store(true, Ordering::SeqCst);
        let tree = self.process.lock().expect("process lock").take();
        if let Some(tree) = tree {
            let _ = tree.reclaim(shutdown_request()).await;
        }
        if let Some(handle) = self.connection_task.lock().expect("task lock").take() {
            handle.abort();
        }
        Ok(())
    }
}
