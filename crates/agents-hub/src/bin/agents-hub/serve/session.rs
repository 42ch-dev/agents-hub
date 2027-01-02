//! Session table, interactive approval handler and session JSON-RPC methods.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, ContentBlock, ModelSelection,
    PermissionMode, Refusal, Refused, Session, SessionOptions, SessionProfile, ToolCallStatus,
    TurnFrame, TurnRequest,
};
use serde_json::{Map, Value, json};
use tokio::sync::OwnedSemaphorePermit;

use super::Server;
use super::rpc::{
    ApprovalChannel, RpcError, optional_str, optional_u64, params_object, required_str,
};
use super::views::{capability_view, model_view, reclaim_view};
use crate::redact::{RedactStream, Redactor, ToolStreamMap};

/// Default wait for a client approval response.
const DEFAULT_APPROVAL_TIMEOUT_MS: u64 = 300_000;

/// Streamed text/thought/tool carry buffers for one session.
struct FrameStreams {
    text: RedactStream,
    thought: RedactStream,
    tools: ToolStreamMap,
}

impl FrameStreams {
    fn new() -> Self {
        let redactor = Redactor::shared();
        Self {
            text: RedactStream::with_redactor(Arc::clone(&redactor)),
            thought: RedactStream::with_redactor(Arc::clone(&redactor)),
            tools: ToolStreamMap::new(redactor),
        }
    }

    fn accept(&mut self, frame: TurnFrame) -> Vec<TurnFrame> {
        match frame {
            TurnFrame::Text { delta } => {
                let delta = self.text.push(&delta);
                if delta.is_empty() {
                    Vec::new()
                } else {
                    vec![TurnFrame::Text { delta }]
                }
            }
            TurnFrame::Thought { delta } => {
                let delta = self.thought.push(&delta);
                if delta.is_empty() {
                    Vec::new()
                } else {
                    vec![TurnFrame::Thought { delta }]
                }
            }
            TurnFrame::ToolCallUpdate {
                id,
                output,
                status,
                is_error,
                exit_code,
                diff,
            } => {
                let mut frames = self.take_stream_frames();
                let terminal = matches!(
                    status,
                    Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                );
                let (evicted, output, diff) =
                    self.tools.push(&id, &output, diff.as_deref(), terminal);
                for tool in evicted {
                    frames.push(TurnFrame::ToolCallUpdate {
                        id: tool.id,
                        output: tool.output,
                        status: None,
                        is_error: None,
                        exit_code: None,
                        diff: tool.diff,
                    });
                }
                frames.push(TurnFrame::ToolCallUpdate {
                    id,
                    output,
                    status,
                    is_error,
                    exit_code,
                    diff,
                });
                frames
            }
            other => {
                let mut frames = self.take_stream_frames();
                frames.push(other);
                frames
            }
        }
    }

    fn take_stream_frames(&mut self) -> Vec<TurnFrame> {
        let mut frames = Vec::new();
        let text = self.text.finish();
        if !text.is_empty() {
            frames.push(TurnFrame::Text { delta: text });
        }
        let thought = self.thought.finish();
        if !thought.is_empty() {
            frames.push(TurnFrame::Thought { delta: thought });
        }
        frames
    }

    fn take_frames(&mut self) -> Vec<TurnFrame> {
        let mut frames = self.take_stream_frames();
        for tool in self.tools.flush_all() {
            frames.push(TurnFrame::ToolCallUpdate {
                id: tool.id,
                output: tool.output,
                status: None,
                is_error: None,
                exit_code: None,
                diff: tool.diff,
            });
        }
        frames
    }
}

/// One open session owned by the server.
pub struct SessionEntry {
    pub(crate) session: Arc<dyn Session>,
    pub(crate) profile: SessionProfile,
    pub(crate) busy: AtomicBool,
    frames: Mutex<FrameStreams>,
    _slot: OwnedSemaphorePermit,
}

/// Approval handler that brokers decisions over `session/approval_request`.
pub struct ServeApprovalHandler {
    approvals: Arc<ApprovalChannel>,
    session_id: String,
    timeout: Duration,
}

impl ServeApprovalHandler {
    fn new(approvals: Arc<ApprovalChannel>, session_id: String, timeout: Duration) -> Self {
        Self {
            approvals,
            session_id,
            timeout,
        }
    }
}

impl ApprovalHandler for ServeApprovalHandler {
    fn approve<'life0, 'async_trait>(
        &'life0 self,
        request: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalDecision, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            Ok(self
                .approvals
                .request(&self.session_id, request, self.timeout)
                .await)
        })
    }
}

struct BusyGuard<'a> {
    busy: &'a AtomicBool,
    approvals: Arc<ApprovalChannel>,
    session_id: String,
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        // A turn that errors or is abandoned must not leave approval waiters pending.
        self.approvals.fail_session(&self.session_id);
        self.busy.store(false, Ordering::Release);
    }
}

fn parse_permission(value: &str) -> Option<PermissionMode> {
    // Accept both the CLI kebab-case spellings and the NSHM camelCase values.
    match value {
        "deny-all" | "deny_all" | "denyAll" => Some(PermissionMode::DenyAll),
        "allow-all" | "allow_all" | "allowAll" => Some(PermissionMode::AllowAll),
        "default" => Some(PermissionMode::Default),
        "interactive" => Some(PermissionMode::Interactive),
        _ => None,
    }
}

fn permission_literal(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::DenyAll => "deny-all",
        PermissionMode::AllowAll => "allow-all",
        PermissionMode::Default => "default",
        PermissionMode::Interactive => "interactive",
        _ => "deny-all",
    }
}

/// Parses the `model` parameter: CLI string or NSHM `ModelSelectionView` object.
fn parse_model(obj: &Map<String, Value>) -> Result<Option<ModelSelection>, RpcError> {
    match obj.get("model") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => {
            Ok(Some(ModelSelection::new(value.clone())))
        }
        Some(Value::String(_)) => Err(RpcError::InvalidParams("missing model")),
        Some(Value::Object(model)) => {
            let mut selection = ModelSelection::new(required_str(model, "modelId")?);
            if let Some(provider) = optional_str(model, "provider")? {
                selection = selection.with_provider(Some(provider.to_owned()));
            }
            if let Some(effort) = optional_str(model, "reasoningEffort")? {
                selection = selection.with_reasoning_effort(Some(effort.to_owned()));
            }
            if let Some(tier) = optional_str(model, "serviceTier")? {
                selection = selection.with_service_tier(Some(tier.to_owned()));
            }
            Ok(Some(selection))
        }
        Some(_) => Err(RpcError::InvalidParams(
            "parameter must be a string or model object",
        )),
    }
}

/// Accepts the kernel snake_case block fields plus NSHM camelCase `mediaType`/`mimeType`.
fn parse_attachment(value: Value) -> Result<ContentBlock, RpcError> {
    let value = match value {
        Value::Object(mut map) => {
            for (camel, snake) in [("mediaType", "media_type"), ("mimeType", "mime_type")] {
                if !map.contains_key(snake)
                    && let Some(field) = map.remove(camel)
                {
                    map.insert(snake.to_owned(), field);
                }
            }
            Value::Object(map)
        }
        other => other,
    };
    serde_json::from_value(value).map_err(|_| RpcError::InvalidParams("invalid attachments"))
}

impl Server {
    pub(crate) async fn session_open(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let runtime_id = required_str(obj, "runtime")?;
        let runtime = self.resolve_runtime(runtime_id)?;
        let profile = match optional_str(obj, "profile")? {
            Some(value) => super::parse_profile(value)?,
            None => SessionProfile::Agentic,
        };
        if profile != SessionProfile::Agentic {
            return Err(RpcError::Refusal(Refused::new(
                Refusal::Unsupported,
                "serve sessions support only the agentic profile",
            )));
        }
        let permission = match optional_str(obj, "permission")? {
            Some(value) => {
                parse_permission(value).ok_or(RpcError::InvalidParams("invalid permission mode"))?
            }
            None => PermissionMode::DenyAll,
        };
        let model = parse_model(obj)?;
        let effort = optional_str(obj, "effort")?;
        let timeout_ms = optional_u64(obj, "timeoutMs")?;
        let approval_timeout_ms = optional_u64(obj, "approvalTimeoutMs")?;
        let cwd = optional_str(obj, "cwd")?;
        let binding = optional_str(obj, "binding")?;
        let timeout = match timeout_ms {
            Some(ms) => {
                let duration = Duration::from_millis(ms);
                if duration.is_zero() || std::time::Instant::now().checked_add(duration).is_none() {
                    return Err(RpcError::InvalidParams("timeoutMs must be positive"));
                }
                Some(duration)
            }
            None => None,
        };
        let approval_timeout =
            Duration::from_millis(approval_timeout_ms.unwrap_or(DEFAULT_APPROVAL_TIMEOUT_MS));
        if approval_timeout.is_zero()
            || std::time::Instant::now()
                .checked_add(approval_timeout)
                .is_none()
        {
            return Err(RpcError::InvalidParams(
                "approvalTimeoutMs must be positive",
            ));
        }
        let session_id = self.next_session_id();
        let mut options = SessionOptions::new(self.hub.cwd())
            .with_profile(profile)
            .with_permission_mode(permission)
            .with_binding(binding.map(str::to_owned));
        if let Some(cwd) = cwd {
            options = options.with_cwd(PathBuf::from(cwd));
        }
        if let Some(model) = model {
            options = options.with_model(Some(model));
        }
        // `model.reasoning_effort` stays in `ModelSelection`; only the top-level
        // `effort` parameter sets the session option.
        if let Some(effort) = effort {
            options = options.with_reasoning_effort(Some(effort.to_owned()));
        }
        if let Some(duration) = timeout {
            options = options.with_timeout(Some(duration));
        }
        if permission == PermissionMode::Interactive {
            let handler: Arc<dyn ApprovalHandler> = Arc::new(ServeApprovalHandler::new(
                Arc::clone(&self.approvals),
                session_id.clone(),
                approval_timeout,
            ));
            options = options.with_approval_handler(Some(handler));
        }
        let slot = self
            .session_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| RpcError::InvalidParams("too many active sessions"))?;
        let session: Arc<dyn Session> = Arc::from(self.hub.open_session(&runtime, options).await?);
        let capabilities = session.capabilities();
        let entry = Arc::new(SessionEntry {
            session,
            profile,
            busy: AtomicBool::new(false),
            frames: Mutex::new(FrameStreams::new()),
            _slot: slot,
        });
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id.clone(), entry);
        // Wire shape: permission is the kernel kebab-case literal ("deny-all", ...).
        Ok(json!({
            "sessionId": session_id,
            "runtime": runtime_id,
            "profile": profile.as_str(),
            "permission": permission_literal(permission),
            "capabilities": capability_view(capabilities),
        }))
    }

    pub(crate) async fn session_turn(&self, mut params: Value) -> Result<Value, RpcError> {
        let obj = params_object(&params)?;
        let session_id = required_str(obj, "session")?.to_owned();
        let entry = self.session_entry(obj)?;
        if entry.profile != SessionProfile::Agentic {
            return Err(RpcError::InvalidParams(
                "session/turn supports agentic sessions only",
            ));
        }
        if let Some(profile) = obj.get("profile") {
            match profile {
                Value::String(value) => {
                    if super::parse_profile(value)? != SessionProfile::Agentic {
                        return Err(RpcError::Refusal(Refused::new(
                            Refusal::Unsupported,
                            "serve sessions support only the agentic profile",
                        )));
                    }
                }
                _ => return Err(RpcError::InvalidParams("invalid profile")),
            }
        }
        for unsupported in ["instructions", "outputSchema", "consent"] {
            if obj.get(unsupported).is_some_and(|value| !value.is_null()) {
                return Err(RpcError::InvalidParams("unsupported turn parameter"));
            }
        }
        let prompt = required_str(obj, "prompt")?.to_owned();
        let attachments = params
            .as_object_mut()
            .and_then(|map| map.remove("attachments"))
            .filter(|value| !value.is_null());
        let request = match attachments {
            Some(Value::Array(items)) => {
                let blocks: Vec<ContentBlock> = items
                    .into_iter()
                    .map(parse_attachment)
                    .collect::<Result<Vec<_>, _>>()?;
                let mut content = Vec::with_capacity(blocks.len() + 1);
                content.push(ContentBlock::text(prompt));
                content.extend(blocks);
                TurnRequest::multimodal(content)
            }
            Some(_) => return Err(RpcError::InvalidParams("invalid attachments")),
            None => TurnRequest::agentic(prompt),
        };
        if entry.busy.swap(true, Ordering::AcqRel) {
            return Err(RpcError::InvalidParams(
                "session already has an active turn",
            ));
        }
        let _busy = BusyGuard {
            busy: &entry.busy,
            approvals: Arc::clone(&self.approvals),
            session_id: session_id.clone(),
        };
        let mut stream = Arc::clone(&entry.session).turn_stream(request);
        let mut stream_error = None;
        let mut send_failed = false;
        loop {
            match stream.next_frame().await {
                Ok(Some(frame)) => {
                    let frames = entry
                        .frames
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .accept(frame);
                    for frame in frames {
                        if self.send_frame(&session_id, frame).await.is_err() {
                            send_failed = true;
                            break;
                        }
                    }
                    if send_failed {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    stream_error = Some(error);
                    break;
                }
            }
        }
        let _ = self.flush_session_frames(&session_id, &entry).await;
        if send_failed {
            return Err(RpcError::Internal);
        }
        let outcome = match stream_error {
            Some(error) => return Err(RpcError::Refusal(error)),
            None => stream.finish().await?,
        };
        // Wire shape: `stop` is a plain string and `session/frame` frames carry no `seq`.
        Ok(json!({
            "stop": serde_json::to_value(outcome.stop).map_err(|_| RpcError::Internal)?,
            "usage": serde_json::to_value(outcome.usage).map_err(|_| RpcError::Internal)?,
        }))
    }

    pub(crate) async fn session_steer(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let entry = self.session_entry(obj)?;
        let prompt = required_str(obj, "prompt")?.to_owned();
        entry.session.steer(prompt).await?;
        Ok(json!({}))
    }

    pub(crate) async fn session_cancel(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let session_id = required_str(obj, "session")?;
        let entry = self.session_entry(obj)?;
        self.approvals.fail_session(session_id);
        entry.session.cancel().await?;
        Ok(json!({}))
    }

    pub(crate) async fn session_set_model(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let entry = self.session_entry(obj)?;
        // `model` is the CLI spelling; `modelId` matches NSHM `ModelSelectionView.modelId`.
        let model = match optional_str(obj, "model")? {
            Some(value) if !value.trim().is_empty() => value.to_owned(),
            _ => optional_str(obj, "modelId")?
                .filter(|value| !value.trim().is_empty())
                .ok_or(RpcError::InvalidParams("missing model"))?
                .to_owned(),
        };
        let mut selection = ModelSelection::new(model)
            .with_provider(optional_str(obj, "provider")?.map(str::to_owned));
        if let Some(effort) = optional_str(obj, "reasoningEffort")? {
            selection = selection.with_reasoning_effort(Some(effort.to_owned()));
        }
        if let Some(tier) = optional_str(obj, "serviceTier")? {
            selection = selection.with_service_tier(Some(tier.to_owned()));
        }
        entry.session.set_model(selection).await?;
        Ok(json!({}))
    }

    pub(crate) async fn session_advertised_models(
        &self,
        params: &Value,
    ) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let entry = self.session_entry(obj)?;
        let models = entry.session.advertised_models().await?;
        Ok(Value::Array(models.iter().map(model_view).collect()))
    }

    pub(crate) async fn session_current_model(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let entry = self.session_entry(obj)?;
        let model = entry.session.current_model().await?;
        Ok(model.as_ref().map_or(Value::Null, model_view))
    }

    pub(crate) async fn session_close(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let session_id = required_str(obj, "session")?;
        let entry = self.session_entry(obj)?;
        let _ = self.flush_session_frames(session_id, &entry).await;
        self.approvals.fail_session(session_id);
        let proof = entry.session.close().await?;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        Ok(json!({"reclaim": reclaim_view(&proof)}))
    }

    fn session_entry(&self, obj: &Map<String, Value>) -> Result<Arc<SessionEntry>, RpcError> {
        let session_id = required_str(obj, "session")?;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned()
            .ok_or(RpcError::InvalidParams("unknown session"))
    }

    async fn send_frame(&self, session_id: &str, frame: TurnFrame) -> Result<(), RpcError> {
        let frame = serde_json::to_value(&frame).map_err(|_| RpcError::Internal)?;
        self.out
            .send_notification(
                "session/frame",
                json!({"sessionId": session_id, "frame": frame}),
            )
            .await
            .map_err(|_| RpcError::Internal)
    }

    async fn flush_session_frames(
        &self,
        session_id: &str,
        entry: &SessionEntry,
    ) -> Result<(), RpcError> {
        let frames = entry
            .frames
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_frames();
        for frame in frames {
            self.send_frame(session_id, frame).await?;
        }
        Ok(())
    }

    pub(crate) async fn flush_all_session_frames(&self) {
        let entries: Vec<(String, Arc<SessionEntry>)> = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(id, entry)| (id.clone(), Arc::clone(entry)))
            .collect();
        for (session_id, entry) in &entries {
            let _ = self.flush_session_frames(session_id, entry).await;
        }
    }
}
