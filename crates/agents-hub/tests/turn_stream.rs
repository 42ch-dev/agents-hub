//! Public TurnStream regression tests with a deterministic mock session.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
    pushed: AtomicUsize,
    turn_active: AtomicBool,
    turn_dropped: AtomicBool,
    steered: AtomicBool,
    cancel_requested: AtomicBool,
    signal: Notify,
}

impl MockSession {
    fn streaming(total: usize) -> Arc<Self> {
        Arc::new(Self {
            id: SessionHandle::mint(),
            total,
            wait_for_signals: false,
            pushed: AtomicUsize::new(0),
            turn_active: AtomicBool::new(false),
            turn_dropped: AtomicBool::new(false),
            steered: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            signal: Notify::new(),
        })
    }

    fn waiting() -> Arc<Self> {
        Arc::new(Self {
            id: SessionHandle::mint(),
            total: 0,
            wait_for_signals: true,
            pushed: AtomicUsize::new(0),
            turn_active: AtomicBool::new(false),
            turn_dropped: AtomicBool::new(false),
            steered: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
            signal: Notify::new(),
        })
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
        if self.wait_for_signals {
            sink.push(TurnFrame::Text {
                delta: "ready".to_owned(),
            })?;
            self.pushed.fetch_add(1, Ordering::SeqCst);
            loop {
                if self.cancel_requested.load(Ordering::SeqCst) {
                    self.turn_active.store(false, Ordering::SeqCst);
                    return Ok(TurnOutcome {
                        stop: StopReason::Cancelled,
                        usage: None,
                    });
                }
                if self.steered.swap(false, Ordering::SeqCst) {
                    sink.push(TurnFrame::Text {
                        delta: "steered".to_owned(),
                    })?;
                    self.pushed.fetch_add(1, Ordering::SeqCst);
                }
                self.signal.notified().await;
            }
        }
        for index in 0..self.total {
            sink.push(TurnFrame::Text {
                delta: format!("frame-{index}"),
            })?;
            self.pushed.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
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
        Ok(())
    }

    async fn steer(&self, _prompt: String) -> Result<(), Refused> {
        if !self.turn_active.load(Ordering::SeqCst) {
            return Err(Refusal::InvalidInput.into());
        }
        self.steered.store(true, Ordering::SeqCst);
        self.signal.notify_one();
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

fn agentic() -> TurnRequest {
    TurnRequest::Agentic {
        prompt: "stream".to_owned(),
    }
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

    let boxed: Box<dyn Session> = Box::new(MockSession::streaming(3));
    let mut stream = boxed.turn_stream(agentic());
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
    let pushed = session.pushed.load(Ordering::SeqCst);
    assert!(
        pushed <= stream.capacity(),
        "producer ran ahead of the bounded buffer: {pushed}"
    );
    tokio::task::yield_now().await;
    assert_eq!(
        session.pushed.load(Ordering::SeqCst),
        pushed,
        "producer must pause while the consumer is not pulling frames"
    );
    drop(stream);
    assert!(
        session.turn_dropped.load(Ordering::SeqCst),
        "dropping the stream must drop the in-flight turn future"
    );
    assert!(!session.turn_active.load(Ordering::SeqCst));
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
