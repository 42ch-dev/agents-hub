//! Public TurnStream regression tests with a deterministic mock session.

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use agents_hub::{
    AbortObservation, Attestation, Capabilities, Cleanup, FailureStage, FrameSink, LeaderExit,
    ReclaimProof, ReclaimReason, Refusal, Refused, Session, SessionHandle, StopReason, TreeExit,
    TurnFrame, TurnOutcome, TurnRequest, TurnStream,
};
use tokio::sync::Notify;

struct MockFailure {
    stage: FailureStage,
    exit_code: i32,
    protocol_code: i64,
}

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
    hold_cancel: bool,
    cancel_entered: AtomicBool,
    cancel_entries: AtomicUsize,
    close_waits_for_turn: bool,
    pause_after: Option<usize>,
    pause_gate: Option<Arc<Notify>>,
    pause_reached: AtomicBool,
    signal: Notify,
    failure: Option<MockFailure>,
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
            hold_cancel: false,
            cancel_entered: AtomicBool::new(false),
            cancel_entries: AtomicUsize::new(0),
            close_waits_for_turn: false,
            pause_after: None,
            pause_gate: None,
            pause_reached: AtomicBool::new(false),
            signal: Notify::new(),
            failure: None,
        })
    }

    fn failing(stage: FailureStage, exit_code: i32, protocol_code: i64) -> Arc<Self> {
        let mut session = Self::with_options(0, false, false, false, None);
        let inner = Arc::get_mut(&mut session).expect("unique mock session");
        inner.failure = Some(MockFailure {
            stage,
            exit_code,
            protocol_code,
        });
        session
    }

    fn holding_cancel(total: usize, pause_after: usize, gate: Arc<Notify>) -> Arc<Self> {
        let mut session = Self::burst(total);
        let inner = Arc::get_mut(&mut session).expect("unique mock session");
        inner.hold_cancel = true;
        inner.pause_after = Some(pause_after);
        inner.pause_gate = Some(gate);
        session
    }

    fn close_waits(total: usize) -> Arc<Self> {
        let mut session = Self::burst(total);
        let inner = Arc::get_mut(&mut session).expect("unique mock session");
        inner.close_waits_for_turn = true;
        session
    }

    fn streaming(total: usize) -> Arc<Self> {
        Self::with_options(total, false, true, true, None)
    }

    fn burst(total: usize) -> Arc<Self> {
        Self::with_options(total, false, false, true, None)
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
        if let Some(failure) = &self.failure {
            return Err(Refused::from(Refusal::ProtocolError)
                .with_stage(failure.stage)
                .with_exit_code(failure.exit_code)
                .with_protocol_code(failure.protocol_code));
        }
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
            if self.pause_after == Some(index + 1) {
                self.pause_reached.store(true, Ordering::SeqCst);
                if let Some(gate) = &self.pause_gate {
                    gate.notified().await;
                }
            }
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
        if self.hold_cancel {
            self.cancel_entries.fetch_add(1, Ordering::SeqCst);
            self.cancel_entered.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
        }
        self.cancel_requested.store(true, Ordering::SeqCst);
        self.signal.notify_one();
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
        if self.close_waits_for_turn {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
            while self.turn_active.load(Ordering::SeqCst) {
                if tokio::time::Instant::now() >= deadline {
                    return Err(Refusal::Timeout.into());
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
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

async fn wait_for_paused(session: &MockSession) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !session.pause_reached.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("turn did not reach pause point");
}

async fn wait_for_turn_dropped(session: &MockSession) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !session.turn_dropped.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("dropping the stream must drop the in-flight turn future");
    assert!(!session.turn_active.load(Ordering::SeqCst));
}

fn text_frame(index: usize) -> TurnFrame {
    TurnFrame::Text {
        delta: format!("frame-{index}"),
    }
}

fn expected_frames_with_steer(total: usize, steer_after: usize) -> Vec<TurnFrame> {
    let mut frames: Vec<TurnFrame> = (0..=steer_after).map(text_frame).collect();
    frames.push(TurnFrame::Text {
        delta: "steered".to_owned(),
    });
    frames.extend((steer_after + 1..total).map(text_frame));
    frames
}

async fn drain_frames(stream: &mut TurnStream, label: &str) -> Vec<TurnFrame> {
    let mut frames = Vec::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(2), stream.next_frame())
            .await
            .expect(label)
            .expect("frame stream");
        assert!(stream.buffered_frames() <= stream.capacity());
        match frame {
            Some(frame) => frames.push(frame),
            None => break,
        }
    }
    frames
}

async fn assert_pre_first_frame_controls_settle() {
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

async fn assert_external_cancel_before_first_frame_settles() {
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
    let expected_pushed = stream.capacity() + 1;
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.pushed.load(Ordering::SeqCst) < expected_pushed {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("producer did not finish recording pushed frames");
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        expected_pushed,
        "producer ran ahead of the bounded buffer"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        expected_pushed,
        "producer must pause while the consumer is not pulling frames"
    );
    assert!(stream.buffered_frames() <= stream.capacity());
    drop(stream);
    wait_for_turn_dropped(&session).await;
}

async fn assert_select_early_drop_completes(session: Arc<MockSession>) {
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_active(&session).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::select! {
            frame = stream.next_frame() => {
                panic!("stream produced an unexpected frame: {frame:?}");
            }
            () = async {
                tokio::time::sleep(Duration::from_millis(20)).await;
            } => {
                drop(stream);
            }
        }
    })
    .await
    .expect("early Drop inside tokio::select! must not hang the async worker");
    tokio::time::timeout(Duration::from_secs(2), tokio::task::yield_now())
        .await
        .expect("worker must remain responsive after TurnStream Drop");
    wait_for_turn_dropped(&session).await;
}

#[tokio::test(flavor = "current_thread")]
async fn turn_stream_select_early_drop_on_current_thread_runs_drop_guard() {
    assert_select_early_drop_completes(MockSession::delayed()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_stream_select_early_drop_on_multi_thread_runs_drop_guard() {
    assert_select_early_drop_completes(MockSession::delayed()).await;
}

#[tokio::test(flavor = "current_thread")]
async fn turn_stream_full_buffer_early_drop_on_current_thread_runs_drop_guard() {
    let session = MockSession::burst(256);
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    tokio::time::timeout(Duration::from_secs(2), async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(stream);
    })
    .await
    .expect("full-buffer Drop on current_thread must not hang the async worker");
    tokio::time::timeout(Duration::from_secs(2), tokio::task::yield_now())
        .await
        .expect("worker must remain responsive after TurnStream Drop");
    wait_for_turn_dropped(&session).await;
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
    assert_pre_first_frame_controls_settle().await;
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
    assert_external_cancel_before_first_frame_settles().await;
}

#[tokio::test(flavor = "current_thread")]
async fn turn_stream_current_thread_returns_before_delayed_first_frame() {
    let gate = Arc::new(Notify::new());
    let session = MockSession::gated(1, Arc::clone(&gate));
    let gate_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        gate.notify_one();
    });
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
    assert_pre_first_frame_controls_settle().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_stream_external_cancel_with_idle_consumer_on_multi_thread_runtime() {
    assert_external_cancel_before_first_frame_settles().await;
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
async fn turn_stream_full_buffer_steer_preserves_frames_under_backpressure() {
    let session = MockSession::burst(64);
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    let session_handle = stream.session_arc();
    let steer = async move { session_handle.steer("redirect".to_owned()).await };
    let (steer_result, frames) = tokio::join!(
        steer,
        drain_frames(
            &mut stream,
            "full-buffer steer must not stall frame delivery"
        )
    );
    steer_result.expect("steer");
    assert_eq!(session.steer_delivered.load(Ordering::SeqCst), 1);
    assert_eq!(
        frames,
        expected_frames_with_steer(64, 16),
        "steer must not discard any turn frames"
    );
    assert!(!session.turn_dropped.load(Ordering::SeqCst));
    assert_eq!(
        stream.finish().await.expect("outcome").stop,
        StopReason::EndTurn
    );
}

#[tokio::test]
async fn turn_stream_timed_out_steer_future_preserves_lossless_bounded_delivery() {
    let session = MockSession::burst(64);
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    let timed_out = tokio::time::timeout(
        Duration::from_millis(20),
        stream.steer("redirect".to_owned()),
    )
    .await;
    assert!(
        timed_out.is_err(),
        "full-buffer steer must wait under backpressure"
    );
    let frames = drain_frames(&mut stream, "dropped steer future must not stall frames").await;
    assert_eq!(
        frames,
        expected_frames_with_steer(64, 16),
        "a dropped steer future must not leave a frame-drop mode"
    );
    assert_eq!(session.steer_delivered.load(Ordering::SeqCst), 1);
    assert_eq!(
        stream.finish().await.expect("outcome").stop,
        StopReason::EndTurn
    );
}

#[tokio::test]
async fn turn_stream_timed_out_cancel_future_restores_lossless_bounded_delivery() {
    let gate = Arc::new(Notify::new());
    let session = MockSession::holding_cancel(32, 16, Arc::clone(&gate));
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    wait_for_paused(&session).await;
    let timed_out = tokio::time::timeout(Duration::from_millis(20), stream.cancel()).await;
    assert!(timed_out.is_err(), "held cancel must time out");
    assert!(session.cancel_entered.load(Ordering::SeqCst));
    assert!(stream.buffered_frames() <= stream.capacity());
    gate.notify_one();
    let frames = drain_frames(
        &mut stream,
        "dropped cancel future must restore frame delivery",
    )
    .await;
    let expected: Vec<TurnFrame> = (0..32).map(text_frame).collect();
    assert_eq!(
        frames, expected,
        "a dropped cancel future must not leave a frame-drop mode"
    );
    assert_eq!(session.pushed.load(Ordering::SeqCst), 32);
    assert_eq!(
        stream.finish().await.expect("outcome").stop,
        StopReason::EndTurn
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
async fn turn_stream_preserves_refusal_diagnostics_on_next_frame_and_finish() {
    let mut stream = TurnStream::from_arc(
        MockSession::failing(FailureStage::Stream, 17, -32042),
        agentic(),
    );
    let error = stream.next_frame().await.expect_err("failed turn");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.stage(), Some(FailureStage::Stream));
    assert_eq!(error.exit_code(), Some(17));
    assert_eq!(error.protocol_code(), Some(-32042));

    let stream = TurnStream::from_arc(
        MockSession::failing(FailureStage::Cancel, 9, -32000),
        agentic(),
    );
    let error = stream.finish().await.expect_err("failed finish");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.stage(), Some(FailureStage::Cancel));
    assert_eq!(error.exit_code(), Some(9));
    assert_eq!(error.protocol_code(), Some(-32000));
}

struct SlowFirstPollSession {
    id: SessionHandle,
    started: Arc<AtomicBool>,
    turn_active: AtomicBool,
    delay: Duration,
}

impl SlowFirstPollSession {
    fn new(started: Arc<AtomicBool>, delay: Duration) -> Self {
        Self {
            id: SessionHandle::mint(),
            started,
            turn_active: AtomicBool::new(false),
            delay,
        }
    }
}

#[async_trait::async_trait]
impl Session for SlowFirstPollSession {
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
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        self.turn_active.store(true, Ordering::SeqCst);
        self.started.store(true, Ordering::SeqCst);
        std::thread::sleep(self.delay);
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
        Ok(())
    }

    async fn steer(&self, _prompt: String) -> Result<(), Refused> {
        if !self.turn_active.load(Ordering::SeqCst) {
            return Err(Refusal::InvalidInput.into());
        }
        Ok(())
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

struct SourceFailureSession;

#[async_trait::async_trait]
impl Session for SourceFailureSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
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
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Err(Refused {
            code: Refusal::ProtocolError,
            message: "proxy failure".to_owned(),
            source: Some(Box::new(
                Refused::new(Refusal::RateLimited, "upstream detail")
                    .with_stage(FailureStage::Stream),
            )),
            prompt_dispatched: false,
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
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

#[tokio::test]
async fn turn_stream_drop_before_first_poll_releases_cancel_and_steer() {
    let started = Arc::new(AtomicBool::new(false));
    let session = Arc::new(SlowFirstPollSession::new(
        Arc::clone(&started),
        Duration::from_millis(300),
    ));
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    let handle = stream.session_arc();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !started.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("producer entered first poll");
    drop(stream);
    tokio::time::timeout(Duration::from_millis(100), handle.cancel())
        .await
        .expect("cancel must not wait for the producer first poll")
        .expect("cancel result");
    tokio::time::timeout(
        Duration::from_millis(100),
        handle.steer("redirect".to_owned()),
    )
    .await
    .expect("steer must not wait for the producer first poll")
    .expect("steer result");
}

#[tokio::test]
async fn turn_stream_close_wakes_producer_blocked_on_full_buffer() {
    let session = MockSession::close_waits(40);
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    let handle = stream.session_arc();
    tokio::time::timeout(Duration::from_secs(1), handle.close())
        .await
        .expect("close must wake a producer blocked on the full buffer")
        .expect("close result");
    assert!(!session.turn_active.load(Ordering::SeqCst));
}

#[tokio::test]
async fn turn_stream_concurrent_cancel_refcount_keeps_producer_released() {
    let gate = Arc::new(Notify::new());
    let session = MockSession::holding_cancel(32, 16, Arc::clone(&gate));
    let stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, stream.capacity()).await;
    wait_for_paused(&session).await;
    let handle = stream.session_arc();
    let first = tokio::spawn({
        let handle = Arc::clone(&handle);
        async move { handle.cancel().await }
    });
    let second = tokio::spawn({
        let handle = Arc::clone(&handle);
        async move { handle.cancel().await }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.cancel_entries.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("both cancels entered the session");
    first.abort();
    let _ = first.await;
    gate.notify_one();
    tokio::time::timeout(Duration::from_secs(2), async {
        while session.turn_active.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("producer must stay released while a second cancel is still in flight");
    second.abort();
    let _ = second.await;
    drop(stream);
}

#[tokio::test]
async fn turn_stream_clones_refusal_source_chain() {
    let stream = TurnStream::from_arc(Arc::new(SourceFailureSession), agentic());
    let error = stream.finish().await.expect_err("failed turn");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.stage(), Some(FailureStage::Stream));
    let mut found_rate_limited = false;
    let mut cursor: Option<&(dyn std::error::Error + 'static)> = error.source();
    while let Some(source) = cursor {
        if let Some(refused) = source.downcast_ref::<Refused>()
            && refused.code == Refusal::RateLimited
        {
            found_rate_limited = true;
        }
        cursor = source.source();
    }
    assert!(
        found_rate_limited,
        "TurnStream must retain the refusal source chain"
    );
}

#[tokio::test]
async fn turn_stream_next_frame_after_close_does_not_hang() {
    let session = MockSession::waiting();
    let mut stream = TurnStream::from_arc(Arc::clone(&session) as Arc<dyn Session>, agentic());
    wait_for_buffered(&stream, 1).await;
    tokio::time::timeout(Duration::from_secs(1), stream.session_arc().close())
        .await
        .expect("close must settle")
        .expect("close result");
    let frame = tokio::time::timeout(Duration::from_secs(2), stream.next_frame())
        .await
        .expect("buffered frame after close must settle")
        .expect("frame result");
    assert_eq!(
        frame,
        Some(TurnFrame::Text {
            delta: "ready".to_owned()
        })
    );
    let error = tokio::time::timeout(Duration::from_secs(2), stream.next_frame())
        .await
        .expect("next_frame after close must settle")
        .expect_err("closed stream must refuse");
    assert_eq!(error.code, Refusal::Cancelled);
    let error = tokio::time::timeout(Duration::from_secs(2), stream.next_frame())
        .await
        .expect("subsequent next_frame after close must settle")
        .expect_err("closed stream must still refuse");
    assert_eq!(error.code, Refusal::Cancelled);
    let error = tokio::time::timeout(Duration::from_secs(2), stream.finish())
        .await
        .expect("finish after close must settle")
        .expect_err("closed stream finish must refuse");
    assert_eq!(error.code, Refusal::Cancelled);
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
