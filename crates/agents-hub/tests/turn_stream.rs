//! Public TurnStream regression tests with a deterministic mock session.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use agents_hub::{
    AbortObservation, Attestation, Capabilities, Cleanup, FrameSink, LeaderExit, ReclaimProof,
    ReclaimReason, Refusal, Refused, Session, SessionHandle, StopReason, TreeExit, TurnFrame,
    TurnOutcome, TurnRequest, TurnStream,
};
use tokio::sync::Notify;

struct MockSession {
    id: SessionHandle,
    total: usize,
    wait_for_signals: bool,
    yield_between: bool,
    initial_frame: bool,
    gate: Option<Arc<Notify>>,
    pushed: AtomicUsize,
    turn_active: AtomicBool,
    turn_dropped: AtomicBool,
    steered: AtomicBool,
    steer_delivered: AtomicUsize,
    cancel_requested: AtomicBool,
    signal: Notify,
}

impl MockSession {
    fn with_options(
        total: usize,
        wait_for_signals: bool,
        yield_between: bool,
        initial_frame: bool,
        gate: Option<Arc<Notify>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id: SessionHandle::mint(),
            total,
            wait_for_signals,
            yield_between,
            initial_frame,
            gate,
            pushed: AtomicUsize::new(0),
            turn_active: AtomicBool::new(false),
            turn_dropped: AtomicBool::new(false),
            steered: AtomicBool::new(false),
            steer_delivered: AtomicUsize::new(0),
            cancel_requested: AtomicBool::new(false),
            signal: Notify::new(),
        })
    }

    fn streaming(total: usize) -> Arc<Self> {
        Self::with_options(total, false, true, true, None)
    }

    fn burst(total: usize) -> Arc<Self> {
        Self::with_options(total, false, false, true, None)
    }

    fn burst_waiting(total: usize) -> Arc<Self> {
        Self::with_options(total, true, false, false, None)
    }

    fn observe_signals(&self, sink: &mut dyn FrameSink) -> Result<bool, Refused> {
        if self.cancel_requested.load(Ordering::SeqCst) {
            self.turn_active.store(false, Ordering::SeqCst);
            return Ok(true);
        }
        if self.steered.swap(false, Ordering::SeqCst) {
            sink.push(TurnFrame::Text {
                delta: "steered".to_owned(),
            })?;
            self.pushed.fetch_add(1, Ordering::SeqCst);
            self.steer_delivered.fetch_add(1, Ordering::SeqCst);
        }
        Ok(false)
    }

    fn waiting() -> Arc<Self> {
        Self::with_options(0, true, true, true, None)
    }

    fn delayed() -> Arc<Self> {
        Self::with_options(0, true, true, false, None)
    }

    fn gated(total: usize, gate: Arc<Notify>) -> Arc<Self> {
        Self::with_options(total, false, false, true, Some(gate))
    }
}

struct ActiveFlag<'a> {
    active: &'a AtomicBool,
    dropped: &'a AtomicBool,
}

impl Drop for ActiveFlag<'_> {
    fn drop(&mut self) {
        if self.active.swap(false, Ordering::SeqCst) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }
}

#[async_trait::async_trait]
impl Session for MockSession {
    fn id(&self) -> SessionHandle {
        self.id.clone()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        self.turn_dropped.store(false, Ordering::SeqCst);
        self.turn_active.store(true, Ordering::SeqCst);
        let _active = ActiveFlag {
            active: &self.turn_active,
            dropped: &self.turn_dropped,
        };
        if let Some(gate) = &self.gate {
            gate.notified().await;
        }
        if self.wait_for_signals {
            for index in 0..self.total {
                if self.observe_signals(sink)? {
                    return Ok(TurnOutcome {
                        stop: StopReason::Cancelled,
                        usage: None,
                    });
                }
                sink.push(TurnFrame::Text {
                    delta: format!("frame-{index}"),
                })?;
                self.pushed.fetch_add(1, Ordering::SeqCst);
            }
            if self.initial_frame && self.total == 0 {
                sink.push(TurnFrame::Text {
                    delta: "ready".to_owned(),
                })?;
                self.pushed.fetch_add(1, Ordering::SeqCst);
            }
            loop {
                if self.observe_signals(sink)? {
                    return Ok(TurnOutcome {
                        stop: StopReason::Cancelled,
                        usage: None,
                    });
                }
                self.signal.notified().await;
            }
        }
        for index in 0..self.total {
            if self.observe_signals(sink)? {
                return Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            sink.push(TurnFrame::Text {
                delta: format!("frame-{index}"),
            })?;
            self.pushed.fetch_add(1, Ordering::SeqCst);
            if self.yield_between {
                tokio::task::yield_now().await;
            }
        }
        self.turn_active.store(false, Ordering::SeqCst);
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        if !self.turn_active.load(Ordering::SeqCst) {
            return Err(Refusal::InvalidInput.into());
        }
        self.cancel_requested.store(true, Ordering::SeqCst);
        self.signal.notify_one();
        // Native drivers wait for the turn future to settle before returning.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if !self.turn_active.load(Ordering::SeqCst) {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refusal::Timeout.into());
            }
            tokio::time::sleep(Duration::from_millis(1).min(remaining)).await;
        }
    }

    async fn steer(&self, _prompt: String) -> Result<(), Refused> {
        if !self.turn_active.load(Ordering::SeqCst) {
            return Err(Refusal::InvalidInput.into());
        }
        let target = self.steer_delivered.load(Ordering::SeqCst) + 1;
        self.steered.store(true, Ordering::SeqCst);
        self.signal.notify_one();
        // Native drivers wait for the turn loop to deliver the steer.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if self.steer_delivered.load(Ordering::SeqCst) >= target {
                return Ok(());
            }
            if !self.turn_active.load(Ordering::SeqCst) {
                return Err(Refused::new(
                    Refusal::InvalidInput,
                    "turn ended before steer was delivered",
                ));
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(Refusal::Timeout.into());
            }
            tokio::time::sleep(Duration::from_millis(1).min(remaining)).await;
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Ok(ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::NotObserved,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::NotNeeded,
        ))
    }
}

fn agentic() -> TurnRequest {
    TurnRequest::Agentic {
        prompt: "stream".to_owned(),
    }
}

async fn wait_for_buffered(stream: &TurnStream, expected: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while stream.buffered_frames() != expected {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("producer did not reach expected buffer level");
}

async fn wait_for_active(session: &MockSession) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !session.turn_active.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("turn did not become active");
}

#[tokio::test]
async fn turn_stream_delivers_frames_in_order_and_finishes_with_outcome() {
    let session = MockSession::streaming(3);
    let mut stream = TurnStream::from_arc(session.clone(), agentic());
    let mut frames = Vec::new();
    while let Some(frame) = stream.next_frame().await.expect("frame stream") {
        frames.push(frame);
    }
    assert_eq!(
        frames,
        vec![
            TurnFrame::Text {
                delta: "frame-0".to_owned()
            },
            TurnFrame::Text {
                delta: "frame-1".to_owned()
            },
            TurnFrame::Text {
                delta: "frame-2".to_owned()
            },
        ]
    );
    let outcome = stream.finish().await.expect("outcome");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(!session.turn_dropped.load(Ordering::SeqCst));

    let boxed: Arc<dyn Session> = Arc::new(MockSession::streaming(3));
    let mut stream = TurnStream::from_arc(boxed, agentic());
    assert!(stream.next_frame().await.expect("frame").is_some());
    assert_eq!(
        stream.finish().await.expect("boxed outcome").stop,
        StopReason::EndTurn
    );

    let owned = MockSession::streaming(3);
    let mut stream = owned.turn_stream(agentic());
    assert!(stream.next_frame().await.expect("frame").is_some());
    assert_eq!(
        stream.finish().await.expect("arc outcome").stop,
        StopReason::EndTurn
    );
}

#[tokio::test]
async fn turn_stream_applies_bounded_backpressure_and_drops_turn_future() {
    let session = MockSession::streaming(100);
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    let first = stream
        .next_frame()
        .await
        .expect("frame")
        .expect("first frame");
    assert_eq!(
        first,
        TurnFrame::Text {
            delta: "frame-0".to_owned()
        }
    );
    assert!(stream.buffered_frames() <= stream.capacity());
    wait_for_buffered(&stream, stream.capacity()).await;
    let pushed = session.pushed.load(Ordering::SeqCst);
    assert!(
        pushed <= stream.capacity() + 1,
        "producer ran ahead of the bounded buffer: {pushed}"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        pushed,
        "producer must pause while the consumer is not pulling frames"
    );
    assert!(stream.buffered_frames() <= stream.capacity());
    drop(stream);
    assert!(
        session.turn_dropped.load(Ordering::SeqCst),
        "dropping the stream must drop the in-flight turn future"
    );
    assert!(!session.turn_active.load(Ordering::SeqCst));
}

#[tokio::test]
async fn turn_stream_bounds_synchronous_frame_burst_to_capacity() {
    let session = MockSession::burst(256);
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    assert!(stream.buffered_frames() <= stream.capacity());
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        stream.buffered_frames(),
        stream.capacity(),
        "a synchronous burst must not exceed the bounded buffer"
    );
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        stream.capacity(),
        "producer must pause before buffering past capacity"
    );
    let first = stream
        .next_frame()
        .await
        .expect("frame")
        .expect("first frame");
    assert_eq!(
        first,
        TurnFrame::Text {
            delta: "frame-0".to_owned()
        }
    );
    assert!(stream.buffered_frames() <= stream.capacity());
    wait_for_buffered(&stream, stream.capacity()).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(stream.buffered_frames() <= stream.capacity());
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        stream.capacity() + 1,
        "only one consumed slot may be refilled"
    );
    assert_eq!(
        stream.finish().await.expect("outcome").stop,
        StopReason::EndTurn
    );
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        256,
        "every burst frame must be delivered"
    );
}

#[tokio::test]
async fn turn_stream_cancel_settles_sequentially_without_next_frame() {
    let session = MockSession::waiting();
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("ready frame"),
        TurnFrame::Text {
            delta: "ready".to_owned()
        }
    );
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("cancel must not starve the turn future")
        .expect("cancel");
    assert_eq!(stream.next_frame().await.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_steer_settles_sequentially_without_next_frame() {
    let session = MockSession::waiting();
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("ready frame"),
        TurnFrame::Text {
            delta: "ready".to_owned()
        }
    );
    tokio::time::timeout(Duration::from_secs(2), stream.steer("redirect".to_owned()))
        .await
        .expect("steer must not starve the turn future")
        .expect("steer");
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("steered frame"),
        TurnFrame::Text {
            delta: "steered".to_owned()
        }
    );
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("cancel")
        .expect("cancel");
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_cancel_before_first_frame_observes_active_turn() {
    let session = MockSession::delayed();
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("cancel before first frame")
        .expect("cancel");
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        0,
        "turn must not push a frame before the first-frame cancel"
    );
    let mut stream = stream;
    assert_eq!(stream.next_frame().await.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_steer_before_first_frame_delivers_steer() {
    let session = MockSession::delayed();
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    tokio::time::timeout(Duration::from_secs(2), stream.steer("redirect".to_owned()))
        .await
        .expect("steer before first frame")
        .expect("steer");
    let mut stream = stream;
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("steered frame"),
        TurnFrame::Text {
            delta: "steered".to_owned()
        }
    );
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("cancel")
        .expect("cancel");
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_external_cancel_with_idle_consumer_settles() {
    let session = MockSession::waiting();
    let session_handle = Arc::clone(&session) as Arc<dyn Session>;
    let mut stream = TurnStream::from_arc(Arc::clone(&session_handle), agentic());
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("ready frame"),
        TurnFrame::Text {
            delta: "ready".to_owned()
        }
    );
    // The consumer is idle: only the independent producer drives the turn.
    tokio::time::timeout(Duration::from_secs(2), session_handle.cancel())
        .await
        .expect("external cancel must settle while the consumer is idle")
        .expect("cancel");
    assert_eq!(stream.next_frame().await.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn arc_turn_stream_cancel_settles_sequentially() {
    let session = MockSession::waiting();
    let mut stream = session.turn_stream(agentic());
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("ready frame"),
        TurnFrame::Text {
            delta: "ready".to_owned()
        }
    );
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("borrowed cancel must settle")
        .expect("cancel");
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_supports_concurrent_steer_and_cancel() {
    let session = MockSession::waiting();
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("ready frame"),
        TurnFrame::Text {
            delta: "ready".to_owned()
        }
    );

    let steer_session = Arc::clone(&session) as Arc<dyn Session>;
    let steer = async move { steer_session.steer("redirect".to_owned()).await };
    let (frame, steer_result) = tokio::join!(stream.next_frame(), steer);
    steer_result.expect("steer");
    assert_eq!(
        frame.expect("frame").expect("steered frame"),
        TurnFrame::Text {
            delta: "steered".to_owned()
        }
    );

    let cancel_session = Arc::clone(&session) as Arc<dyn Session>;
    let cancel = async move { cancel_session.cancel().await };
    let (frame, cancel_result) = tokio::join!(stream.next_frame(), cancel);
    cancel_result.expect("cancel");
    assert_eq!(frame.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_external_cancel_before_first_frame_with_idle_consumer_settles() {
    let session = MockSession::delayed();
    let session_handle = Arc::clone(&session) as Arc<dyn Session>;
    let mut stream = TurnStream::from_arc(Arc::clone(&session_handle), agentic());
    wait_for_active(&session).await;
    // The consumer is idle and no frame has been pushed yet.
    tokio::time::timeout(Duration::from_secs(2), session_handle.cancel())
        .await
        .expect("external cancel must settle while the consumer is idle")
        .expect("cancel");
    assert_eq!(stream.next_frame().await.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test(flavor = "current_thread")]
async fn turn_stream_current_thread_returns_before_delayed_first_frame() {
    let gate = Arc::new(Notify::new());
    let session = MockSession::gated(1, Arc::clone(&gate));
    let gate_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        gate.notify_one();
    });
    // On a current_thread runtime a blocking constructor would park this sole
    // runtime thread before the gate task could release the turn's first frame.
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    let frame = tokio::time::timeout(Duration::from_secs(2), stream.next_frame())
        .await
        .expect("delayed first frame must arrive on current_thread runtime")
        .expect("frame")
        .expect("first frame");
    assert_eq!(
        frame,
        TurnFrame::Text {
            delta: "frame-0".to_owned()
        }
    );
    gate_task.await.expect("gate task");
    assert_eq!(
        stream.finish().await.expect("outcome").stop,
        StopReason::EndTurn
    );
}

#[tokio::test]
async fn forgotten_turn_stream_keeps_owned_session_alive_until_turn_finishes() {
    let gate = Arc::new(Notify::new());
    let session = MockSession::gated(1, Arc::clone(&gate));
    let weak = Arc::downgrade(&session);
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    std::mem::forget(stream);
    drop(session);
    gate.notify_one();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(session) = weak.upgrade()
                && session.pushed.load(Ordering::SeqCst) == 1
                && !session.turn_active.load(Ordering::SeqCst)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("forgotten stream producer must finish safely without Drop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_stream_pre_first_frame_controls_settle_on_multi_thread_runtime() {
    let session = MockSession::delayed();
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    tokio::time::timeout(Duration::from_secs(2), stream.steer("redirect".to_owned()))
        .await
        .expect("steer before first frame")
        .expect("steer");
    let mut stream = stream;
    assert_eq!(
        stream
            .next_frame()
            .await
            .expect("frame")
            .expect("steered frame"),
        TurnFrame::Text {
            delta: "steered".to_owned()
        }
    );
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("sequential cancel")
        .expect("cancel");
    assert_eq!(stream.next_frame().await.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_stream_external_cancel_with_idle_consumer_on_multi_thread_runtime() {
    let session = MockSession::delayed();
    let session_handle = Arc::clone(&session) as Arc<dyn Session>;
    let mut stream = TurnStream::from_arc(Arc::clone(&session_handle), agentic());
    wait_for_active(&session).await;
    tokio::time::timeout(Duration::from_secs(2), session_handle.cancel())
        .await
        .expect("external cancel must settle while the consumer is idle")
        .expect("cancel");
    assert_eq!(stream.next_frame().await.expect("completed stream"), None);
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_full_buffer_cancel_settles_sequentially_without_next_frame() {
    let session = MockSession::burst(256);
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("full-buffer cancel must not deadlock")
        .expect("cancel");
    assert!(!session.turn_active.load(Ordering::SeqCst));
    assert_eq!(stream.buffered_frames(), stream.capacity());
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        stream.capacity() + 1,
        "only the frame blocked on the full buffer may be discarded"
    );
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_full_buffer_steer_settles_sequentially_without_next_frame() {
    let session = MockSession::burst_waiting(64);
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    tokio::time::timeout(Duration::from_secs(2), stream.steer("redirect".to_owned()))
        .await
        .expect("full-buffer steer must not deadlock")
        .expect("steer");
    assert_eq!(session.steer_delivered.load(Ordering::SeqCst), 1);
    assert!(session.turn_active.load(Ordering::SeqCst));
    assert_eq!(stream.buffered_frames(), stream.capacity());
    tokio::time::timeout(Duration::from_secs(2), stream.cancel())
        .await
        .expect("cancel after steer")
        .expect("cancel");
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_full_buffer_external_cancel_settles() {
    let session = MockSession::burst(256);
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    let session_handle = stream.session_arc();
    let cancel = tokio::spawn(async move { session_handle.cancel().await });
    tokio::time::timeout(Duration::from_secs(2), async {
        cancel.await.expect("cancel task").expect("cancel")
    })
    .await
    .expect("external cancel under a full buffer must settle");
    assert!(!session.turn_active.load(Ordering::SeqCst));
    assert_eq!(stream.buffered_frames(), stream.capacity());
    assert_eq!(
        stream.finish().await.expect("cancelled outcome").stop,
        StopReason::Cancelled
    );
}

#[tokio::test]
async fn turn_stream_is_callable_on_trait_object_and_concrete_arc_handles() {
    let concrete = MockSession::streaming(3);
    let stream = concrete.turn_stream(agentic());
    assert_eq!(
        stream.finish().await.expect("concrete arc outcome").stop,
        StopReason::EndTurn
    );

    let boxed: Box<dyn Session> = Box::new(MockSession::streaming(3));
    let stream = boxed.turn_stream(agentic());
    assert_eq!(
        stream.finish().await.expect("boxed handle outcome").stop,
        StopReason::EndTurn
    );

    let boxed: Box<dyn Session> = Box::new(MockSession::streaming(3));
    let handle: Arc<dyn Session> = Arc::from(boxed);
    let stream = handle.turn_stream(agentic());
    assert_eq!(
        stream.finish().await.expect("arc dyn outcome").stop,
        StopReason::EndTurn
    );
}
