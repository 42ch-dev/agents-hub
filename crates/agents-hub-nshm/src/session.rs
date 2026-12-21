//! Opaque session streaming, cancellation and frame delivery for Native Shell.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::{
    Destination, FrameSink, PureReasoning, Refusal, Refused, Session as DriverSession,
    StructuredShotTask, TurnFrame, TurnRequest,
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
use crate::views::{
    ReclaimProofView, SessionProfileView, TurnOutcomeView, TurnRequestView, refusal_to_js_error,
};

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
    profile: SessionProfileView,
    cancel: Arc<AsyncMutex<Option<CancelState>>>,
    late_cancel_error: Arc<AsyncMutex<Option<Refused>>>,
    #[cfg(feature = "fixture")]
    latency: Arc<latency::LatencyState>,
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
    pub(crate) fn new(session: Box<dyn DriverSession>, profile: SessionProfileView) -> Self {
        Self {
            session: Arc::from(session),
            profile,
            cancel: Arc::new(AsyncMutex::new(None)),
            late_cancel_error: Arc::new(AsyncMutex::new(None)),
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
        profile: SessionProfileView,
        request: TurnRequestView,
    ) -> Result<TurnRequest, JsError> {
        if request.profile.is_some_and(|requested| requested != profile) {
            return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
        }
        let invalid = || refusal_to_js_error(Refused::from(Refusal::InvalidInput));
        let request = match profile {
            SessionProfileView::Agentic => {
                if request.consent.is_some() || request.output_schema.is_some() {
                    return Err(invalid());
                }
                TurnRequest::Agentic {
                    prompt: request.prompt,
                }
            }
            SessionProfileView::PureReasoning => {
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
            SessionProfileView::StructuredShot => {
                if request.consent.is_some() {
                    return Err(invalid());
                }
                let output_schema = request.output_schema.ok_or_else(invalid)?;
                TurnRequest::StructuredShot(StructuredShotTask {
                    prompt: request.prompt,
                    output_schema,
                })
            }
        };
        if let TurnRequest::PureReasoning(pure) = &request
            && !session.pure_reasoning_support().is_supported()
        {
            session
                .attest()
                .await
                .map_err(refusal_to_js_error)?
                .check_prelude(&pure.destination)
                .map_err(refusal_to_js_error)?;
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
        #[args(on_frame)] on_frame: Option<Callback<FrameView, ()>>,
    ) -> Result<TurnOutcomeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        #[cfg(feature = "fixture")]
        let (session, profile, latency) = this.with(|value| {
            (
                value.session.clone(),
                value.profile.clone(),
                value.latency.clone(),
            )
        });
        #[cfg(not(feature = "fixture"))]
        let (session, profile) = this.with(|value| (value.session.clone(), value.profile.clone()));
        let request = Self::prepare_turn(&session, profile, request).await?;
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: latency.frame_state(),
        };
        let turn = session.turn(request, &mut sink);
        tokio::pin!(turn);

        loop {
            tokio::select! {
                result = &mut turn => {

                    let mapped = result
                        .map(TurnOutcomeView::from)
                        .map_err(refusal_to_js_error);
                    #[cfg(feature = "fixture")]
                    latency.finish();
                    receiver.close();
                    while let Ok(frame) = receiver.try_recv() {
                        if let Some(on_frame) = &on_frame {
                            on_frame.post(frame);
                        }
                        #[cfg(feature = "fixture")]
                        latency.post_enqueued();
                    }
                    return mapped;
                }
                frame = receiver.recv() => {
                    let Some(frame) = frame else {
                        #[cfg(feature = "fixture")]
                        latency.finish();
                        return turn.await.map(TurnOutcomeView::from).map_err(refusal_to_js_error);
                    };
                    if let Some(on_frame) = &on_frame {
                        on_frame.post(frame);
                    }
                    #[cfg(feature = "fixture")]
                    latency.post_enqueued();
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
        let latency = this.with(|value| {
            value.latency.cancel_started();
            value.latency.clone()
        });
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
        latency.cancel_acknowledged();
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
        let late_cancel_error = this.with(|value| value.late_cancel_error.clone());
        let mut pending = cancel.lock().await.take();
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
        this.dispose();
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
}

impl FrameSink for JsFrameSink {
    #[cfg(feature = "fixture")]
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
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

#[cfg(all(test, feature = "fixture"))]
mod tests {
    use super::*;
    use agents_hub::supervise::{
        AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit,
    };
    use agents_hub::{
        Attestation, Capabilities, CapabilitySupport, PureReasoningSupport, SessionHandle,
        TurnOutcome,
    };
    use async_trait::async_trait;
    use serde_json::json;
    use tokio::sync::Notify;

    struct GatedDriver {
        cancel_entered: Arc<Notify>,
        close_entered: Arc<Notify>,
        release_cancel: Arc<Notify>,
        release_close: Arc<Notify>,
        pure_reasoning_support: PureReasoningSupport,
    }

    #[async_trait]
    impl DriverSession for GatedDriver {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            self.pure_reasoning_support
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.cancel_entered.notify_one();
            self.release_cancel.notified().await;
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.close_entered.notify_one();
            self.release_close.notified().await;
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Done {
                    escalated_to_kill: false,
                },
            })
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_after_close_releases_lock_does_not_panic_past_dispose() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let cancel_entered = Arc::new(Notify::new());
                let close_entered = Arc::new(Notify::new());
                let release_cancel = Arc::new(Notify::new());
                let release_close = Arc::new(Notify::new());
                let instance = Instance::new(Session::new(
                    Box::new(GatedDriver {
                        cancel_entered: cancel_entered.clone(),
                        close_entered: close_entered.clone(),
                        release_cancel: release_cancel.clone(),
                        release_close: release_close.clone(),
                        pure_reasoning_support: PureReasoningSupport::all(
                            CapabilitySupport::ProtocolUnsupported,
                        ),
                    }),
                    SessionProfileView::Agentic,
                ));
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { Session::close(close_instance).await });
                close_entered.notified().await;
                let cancel_instance = instance.clone();
                let cancel =
                    tokio::task::spawn_local(async move { Session::cancel(cancel_instance).await });
                cancel_entered.notified().await;
                release_close.notify_one();
                let proof = close.await.expect("close task").expect("close proof");
                assert_eq!(proof.tree_exit, "gone");
                release_cancel.notify_one();
                cancel
                    .await
                    .expect("cancel task")
                    .expect("cancel after dispose");
            })
            .await;
    }

    #[tokio::test]
    async fn prepare_structured_shot_preserves_payload_canaries() {
        let prompt = "\\ /Users/private/file api_key".to_owned();
        let output_schema = json!({"data": "x".repeat(70 * 1024)});
        let driver = Arc::new(GatedDriver {
            cancel_entered: Arc::new(Notify::new()),
            close_entered: Arc::new(Notify::new()),
            release_cancel: Arc::new(Notify::new()),
            release_close: Arc::new(Notify::new()),
            pure_reasoning_support: PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        }) as Arc<dyn DriverSession>;
        let prepared = Session::prepare_turn(
            &driver,
            SessionProfileView::StructuredShot,
            TurnRequestView {
                profile: Some(SessionProfileView::StructuredShot),
                consent: None,
                prompt: prompt.clone(),
                output_schema: Some(output_schema.clone()),
            },
        )
        .await
        .expect("structured shot request prepares");
        let TurnRequest::StructuredShot(task) = prepared else {
            panic!("expected StructuredShot request");
        };
        assert_eq!(task.prompt, prompt);
        assert_eq!(task.output_schema, output_schema);
    }

    #[tokio::test]
    async fn prepare_turn_uses_pure_reasoning_support_for_prelude_gate() {
        let request = || TurnRequestView {
            profile: Some(SessionProfileView::PureReasoning),
            consent: Some(crate::views::DestinationView {
                provider: "fixture".to_owned(),
                model_id: "fixture-model".to_owned(),
                api: "fixture".to_owned(),
                base_url: "https://fixture.invalid".to_owned(),
            }),
            prompt: "{}".to_owned(),
            output_schema: None,
        };
        let driver = |support| {
            Arc::new(GatedDriver {
                cancel_entered: Arc::new(Notify::new()),
                close_entered: Arc::new(Notify::new()),
                release_cancel: Arc::new(Notify::new()),
                release_close: Arc::new(Notify::new()),
                pure_reasoning_support: support,
            }) as Arc<dyn DriverSession>
        };

        let supported = driver(PureReasoningSupport::all(CapabilitySupport::Supported));
        let prepared = Session::prepare_turn(
            &supported,
            SessionProfileView::PureReasoning,
            request(),
        )
            .await
            .expect("supported PureReasoning session skips prelude attestation");
        assert!(matches!(prepared, TurnRequest::PureReasoning(_)));

        let unsupported = driver(PureReasoningSupport::all(
            CapabilitySupport::ProtocolUnsupported,
        ));
        let error = Session::prepare_turn(
            &unsupported,
            SessionProfileView::PureReasoning,
            request(),
        )
            .await
            .expect_err("unsupported PureReasoning session must attest");
        assert_eq!(error.code(), Some("UNSUPPORTED"));
    }
}
