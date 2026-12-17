//! Opaque session streaming, cancellation and frame delivery for Native Shell.

#[cfg(feature = "fixture")]
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::{
    Destination, FrameSink, PermissionDecision, PermissionRequest, PureReasoning, Refusal, Refused,
    Session as DriverSession, TurnFrame, TurnRequest,
};
#[cfg(feature = "fixture")]
use nsh_core::element::JsObject;
use nsh_core::element::{Callback, Instance, JsError, class};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::events::{EventMapper, FrameView, MAX_BYTES_PER_TURN, MAX_FRAMES_PER_TURN};
#[cfg(feature = "fixture")]
use crate::latency;
#[cfg(feature = "fixture")]
use crate::latency::LatencyTurnView;
#[cfg(feature = "fixture")]
use crate::views::{PermissionDecisionView, PermissionRequestView};
use crate::views::{ReclaimProofView, TurnOutcomeView, TurnRequestView, refusal_to_js_error};
struct CancelState {
    handle: tokio::task::JoinHandle<Result<(), Refused>>,
}

async fn take_finished_cancel(slot: &mut Option<CancelState>) -> Option<Result<(), Refused>> {
    if !slot
        .as_ref()
        .is_some_and(|state| state.handle.is_finished())
    {
        return None;
    }
    slot.take().expect("finished cancel").handle.await.ok()
}

/// Opaque live session with streaming and cancellation.
#[class]
pub struct Session {
    pub(crate) session: Arc<dyn DriverSession>,
    cancel: Arc<AsyncMutex<Option<CancelState>>>,
    late_cancel_error: Arc<AsyncMutex<Option<Refused>>>,
    #[cfg(feature = "fixture")]
    scripted: Option<Rc<ScriptedTurn>>,
    #[cfg(feature = "fixture")]
    latency: Arc<latency::LatencyState>,
}

#[cfg(feature = "fixture")]
struct ScriptedTurn {
    policy: Option<Callback<PermissionRequestView, PermissionDecisionView>>,
}

/// Fixture-only counts of flushed RPC writes and their prompt subset.
#[cfg(feature = "fixture")]
#[derive(Debug, Clone, Copy, JsObject)]
#[prop(exact)]
pub struct RpcWriteView {
    /// Total RPC lines flushed to the child process.
    pub writes: u64,
    /// RPC lines that carry a consumer prompt.
    pub prompts: u64,
}

impl Session {
    pub(crate) fn new(session: Box<dyn DriverSession>) -> Self {
        Self {
            session: Arc::from(session),
            cancel: Arc::new(AsyncMutex::new(None)),
            late_cancel_error: Arc::new(AsyncMutex::new(None)),
            #[cfg(feature = "fixture")]
            scripted: None,
            #[cfg(feature = "fixture")]
            latency: Arc::new(latency::LatencyState::default()),
        }
    }

    #[cfg(feature = "fixture")]
    pub(crate) fn scripted(
        session: Box<dyn DriverSession>,
        policy: Option<Callback<PermissionRequestView, PermissionDecisionView>>,
    ) -> Self {
        Self {
            session: Arc::from(session),
            cancel: Arc::new(AsyncMutex::new(None)),
            late_cancel_error: Arc::new(AsyncMutex::new(None)),
            scripted: Some(Rc::new(ScriptedTurn { policy })),
            #[cfg(feature = "fixture")]
            latency: Arc::new(latency::LatencyState::default()),
        }
    }

    /// Converts one turn request and enforces the pre-turn seal check.
    ///
    /// # Errors
    /// Returns a deterministic refusal or an invalid request error.
    pub(crate) async fn prepare_turn(
        session: &Arc<dyn DriverSession>,
        request: TurnRequestView,
    ) -> Result<TurnRequest, JsError> {
        let request = match request.profile.as_str() {
            #[cfg(feature = "fixture")]
            "latency" if request.consent.is_none() && request.output_schema.is_none() => {
                TurnRequest::Agentic {
                    prompt: request.prompt,
                }
            }
            "agentic" if request.consent.is_none() && request.output_schema.is_none() => {
                TurnRequest::Agentic {
                    prompt: request.prompt,
                }
            }
            "pure_reasoning" => {
                let consent = request
                    .consent
                    .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::ConsentMissing)))?;
                TurnRequest::PureReasoning(
                    PureReasoning::new(
                        Destination {
                            provider: consent.provider,
                            model_id: consent.model_id,
                            api: consent.api,
                            base_url: consent.base_url,
                        },
                        request.prompt,
                        request.output_schema.unwrap_or(Value::Null),
                    )
                    .map_err(refusal_to_js_error)?,
                )
            }
            _ => return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput))),
        };
        if let TurnRequest::PureReasoning(pure) = &request {
            let capabilities = session.capabilities();
            if !(capabilities.zero_tool_seal && capabilities.destination_attestation) {
                session
                    .attest()
                    .await
                    .map_err(refusal_to_js_error)?
                    .check_prelude(&pure.destination)
                    .map_err(refusal_to_js_error)?;
            }
        }
        Ok(request)
    }
}

#[class]
impl Session {
    /// Streams one turn, posting sanitized frames before resolving the outcome.
    ///
    /// # Errors
    /// Returns a deterministic refusal or a disposal type error.
    pub async fn turn(
        this: Instance<Self>,
        request: TurnRequestView,
        #[args(on_frame)] on_frame: Callback<FrameView, ()>,
    ) -> Result<TurnOutcomeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        let request = Self::prepare_turn(&session, request).await?;
        #[cfg(feature = "fixture")]
        let mut permissions = this
            .with(|value| value.scripted.clone())
            .filter(|_| matches!(request, TurnRequest::Agentic { .. }))
            .map(|_| {
                let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
                (sender, receiver)
            });
        let (sender, mut receiver) = mpsc::unbounded_channel();
        #[cfg(feature = "fixture")]
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: this.with(|value| value.latency.frame_state()),
            permissions: permissions.as_ref().map(|(sender, _)| sender.clone()),
        };
        #[cfg(not(feature = "fixture"))]
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: this.with(|value| value.latency.frame_state()),
        };
        let turn = session.turn(request, &sink);
        tokio::pin!(turn);

        loop {
            tokio::select! {
                result = &mut turn => {

                    let mapped = result
                        .map(TurnOutcomeView::from)
                        .map_err(refusal_to_js_error);
                    #[cfg(feature = "fixture")]
                    this.with(|value| value.latency.finish());
                    receiver.close();
                    while let Ok(frame) = receiver.try_recv() {
                        on_frame.post(frame);
                        #[cfg(feature = "fixture")]
                        this.with(|value| value.latency.post_enqueued());
                    }
                    return mapped;
                }
                permission = async {
                    #[cfg(feature = "fixture")]
                    match permissions.as_mut() {
                        Some((_, receiver)) => receiver.recv().await,
                        None => std::future::pending().await,
                    }
                    #[cfg(not(feature = "fixture"))]
                    std::future::pending::<Option<(PermissionRequest, tokio::sync::oneshot::Sender<PermissionDecision>)>>().await
                } => {
                    let Some((request, answer)) = permission else { continue; };
                    #[cfg(not(feature = "fixture"))]
                    let _ = request;
                    #[cfg(feature = "fixture")]
                    let scripted = this.with(|value| value.scripted.as_ref().cloned());
                    #[cfg(feature = "fixture")]
                    let decision = if let Some(policy) = scripted.as_ref().and_then(|scripted| scripted.policy.as_ref()) {
                        let decision = policy.call_async(PermissionRequestView {
                            tool: request.tool,
                            summary: request.summary,
                        }).await.map_err(|message| refusal_to_js_error(Refused {
                            code: Refusal::Internal,
                            message,
                            source: None,
                        }))?;
                        if decision.allow { PermissionDecision::AllowOnce } else { PermissionDecision::Deny }
                    } else {
                        PermissionDecision::Deny
                    };
                    #[cfg(not(feature = "fixture"))]
                    let decision = PermissionDecision::Deny;
                    let _ = answer.send(decision);
                }
                frame = receiver.recv() => {
                    let Some(frame) = frame else {
                        #[cfg(feature = "fixture")]
                        this.with(|value| value.latency.finish());
                        return turn.await.map(TurnOutcomeView::from).map_err(refusal_to_js_error);
                    };
                    on_frame.post(frame);
                    #[cfg(feature = "fixture")]
                    this.with(|value| value.latency.post_enqueued());
                }
            }
        }
    }

    /// Requests cancellation and waits for the active turn to settle.
    ///
    /// # Errors
    /// Returns the driver's deterministic cancellation refusal, or `TIMEOUT` when
    /// the five-second cancellation deadline elapses.
    pub async fn cancel(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        #[cfg(feature = "fixture")]
        this.with(|value| value.latency.cancel_started());
        let cancel = this.with(|value| value.cancel.clone());
        let mut slot = cancel.lock().await;
        if slot
            .as_ref()
            .is_some_and(|state| !state.handle.is_finished())
        {
            return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
        }
        if let Some(Err(error)) = take_finished_cancel(&mut slot).await {
            return Err(refusal_to_js_error(error));
        }
        let driver = session.clone();
        let operation = tokio::spawn(async move { driver.cancel().await });
        *slot = Some(CancelState { handle: operation });
        let outcome = match tokio::time::timeout(
            Duration::from_secs(5),
            &mut slot.as_mut().expect("cancel operation").handle,
        )
        .await
        {
            Ok(Ok(result)) => {
                *slot = None;
                result.map_err(refusal_to_js_error)
            }
            Ok(Err(_)) => {
                *slot = None;
                Err(refusal_to_js_error(Refused::from(Refusal::Internal)))
            }
            Err(_) => match take_finished_cancel(&mut slot).await {
                Some(Err(error)) => Err(refusal_to_js_error(error)),
                Some(Ok(())) | None => Err(refusal_to_js_error(Refused::from(Refusal::Timeout))),
            },
        };
        #[cfg(feature = "fixture")]
        this.with(|value| value.latency.cancel_acknowledged());
        outcome
    }

    /// Starts a fixture-only Rust monotonic clock for the next measured turn.
    #[cfg(feature = "fixture")]
    pub fn begin_latency_turn(this: Instance<Self>) -> Result<u64, JsError> {
        this.with(|value| value.latency.begin())
            .map_err(refusal_to_js_error)
    }

    /// Records a JavaScript acknowledgement on the active Rust clock.
    #[cfg(feature = "fixture")]
    pub fn ack_latency_frame(this: Instance<Self>, seq: u64) {
        this.with(|value| value.latency.ack(seq));
    }

    /// Takes the completed fixture-only latency report.
    #[cfg(feature = "fixture")]
    pub fn take_latency_report(this: Instance<Self>) -> Option<LatencyTurnView> {
        this.with(|value| value.latency.take())
    }

    /// Returns fixture-only transport write counts for an omp RPC session.
    #[cfg(feature = "fixture")]
    pub fn rpc_writes(this: Instance<Self>) -> Option<RpcWriteView> {
        this.with(|value| {
            let _session = value.session.as_ref();
            #[cfg(feature = "omp-rpc")]
            if let Some(driver) = _session
                .as_any()
                .downcast_ref::<agents_hub::OmpRpcSession>()
            {
                let observation = driver.rpc_writes();
                return Some(RpcWriteView {
                    writes: observation.writes(),
                    prompts: observation.prompts(),
                });
            }
            None
        })
    }

    /// Reclaims the session and returns the driver's real proof.
    ///
    /// # Errors
    /// Returns a deterministic refusal when reclaim cannot be proven.
    pub async fn close(this: Instance<Self>) -> Result<ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        let cancel = this.with(|value| value.cancel.clone());
        let mut pending = cancel.lock().await.take();
        let late_cancel_error = this.with(|value| value.late_cancel_error.clone());
        let stored_cancel_error = late_cancel_error.lock().await.take();
        let close = session.close();
        tokio::pin!(close);
        let mut proof = None;
        let mut cancel_error = None;
        if let Some(mut state) = pending.take() {
            let mut consumed = false;
            if state.handle.is_finished() {
                cancel_error = match (&mut state.handle).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(Refused::from(Refusal::Internal)),
                };
                consumed = true;
            } else {
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    tokio::select! {
                        biased;
                        result = &mut close => {
                            proof = Some(result);
                        }
                        result = &mut state.handle => {
                            cancel_error = match result {
                                Ok(result) => result.err(),
                                Err(_) => Some(Refused::from(Refusal::Internal)),
                            };
                            consumed = true;
                        }
                    }
                })
                .await;
            }
            if state.handle.is_finished() && !consumed {
                cancel_error = match (&mut state.handle).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(Refused::from(Refusal::Internal)),
                };
                consumed = true;
            }
            if !consumed {
                pending = Some(state);
            }
        }
        let proof = match proof {
            Some(proof) => proof,
            None => close.await,
        };
        if let Some(CancelState { handle }) = pending {
            let late_cancel_error = late_cancel_error.clone();
            tokio::spawn(async move {
                let error = match handle.await {
                    Ok(Err(error)) => Some(error),
                    Ok(Ok(())) | Err(_) => None,
                };
                if let Some(error) = error {
                    *late_cancel_error.lock().await = Some(error);
                }
            });
        }
        let proof = proof
            .map(ReclaimProofView::from)
            .map_err(refusal_to_js_error)?;
        if let Some(error) = cancel_error.or(stored_cancel_error) {
            return Err(refusal_to_js_error(error));
        }
        Ok(proof)
    }
}

#[derive(Default)]
pub(crate) struct FrameBudget {
    frames: usize,
    bytes: usize,
}

pub(crate) struct JsFrameSink {
    pub(crate) sender: mpsc::UnboundedSender<FrameView>,
    pub(crate) mapper: Mutex<EventMapper>,
    pub(crate) budget: Mutex<FrameBudget>,
    #[cfg(feature = "fixture")]
    pub(crate) latency: Option<Arc<latency::FrameMeasurement>>,
    #[cfg(feature = "fixture")]
    pub(crate) permissions: Option<
        tokio::sync::mpsc::UnboundedSender<(
            PermissionRequest,
            tokio::sync::oneshot::Sender<PermissionDecision>,
        )>,
    >,
}

#[cfg(feature = "fixture")]
impl JsFrameSink {
    pub(crate) fn permission_sender(
        &self,
    ) -> Option<
        &tokio::sync::mpsc::UnboundedSender<(
            PermissionRequest,
            tokio::sync::oneshot::Sender<PermissionDecision>,
        )>,
    > {
        self.permissions.as_ref()
    }
}

impl FrameSink for JsFrameSink {
    #[cfg(feature = "fixture")]
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        let mut mapper = self.mapper.lock().expect("event mapper poisoned");
        let frame = mapper.map(frame);
        let bytes = frame.budget_bytes();
        let mut budget = self.budget.lock().expect("frame budget poisoned");
        let frames = budget.frames.saturating_add(1);
        let total_bytes = budget.bytes.saturating_add(bytes);
        if frames > MAX_FRAMES_PER_TURN || total_bytes > MAX_BYTES_PER_TURN {
            return Err(Refusal::ProtocolError.into());
        }
        budget.frames = frames;
        budget.bytes = total_bytes;
        drop(budget);
        #[cfg(feature = "fixture")]
        if let Some(latency) = &self.latency {
            latency.boundary(frame.seq());
        }
        self.sender
            .send(frame)
            .map_err(|_| Refusal::Cancelled.into())
    }
}
