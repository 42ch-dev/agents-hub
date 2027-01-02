//! Fixture-only supervised JSON-lines process driver for NSHM latency measurements.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::supervise::{
    AbortObservation, ProcessTree, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest,
    SpawnSpec, StdioMode, Supervisor, TreeExit,
};
use agents_hub::{
    Capabilities, CapabilitySupport, Cleanup, Driver, DriverId, FrameSink, HostAuthStatus,
    ProbeReport, ProfileBinding, PureReasoningSupport, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, Session, SessionHandle, SessionOptions, SessionProfile, StopReason, Transport,
    TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, Notify};

pub const PROTOCOL: &str = "agents-hub-latency-fixture";

pub struct LatencyDriver {
    fixture: Option<PathBuf>,
}

impl Default for LatencyDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl LatencyDriver {
    /// Creates a driver that resolves its helper beside the host executable.
    #[must_use]
    pub fn new() -> Self {
        Self { fixture: None }
    }

    /// Uses an explicit helper executable, primarily for Rust integration tests.
    #[must_use]
    pub fn with_fixture(mut self, fixture: impl Into<PathBuf>) -> Self {
        self.fixture = Some(fixture.into());
        self
    }
}

#[async_trait]
impl Driver for LatencyDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Rpc {
            protocol: PROTOCOL.to_owned(),
            args: Vec::new(),
        }
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic]
    }
    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    }
    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        registry.revalidate(runtime)?;
        Ok(ProbeReport::new(
            runtime.clone(),
            self.id(),
            profile,
            self.declared(),
            self.support(),
            self.supported_profiles(),
            self.pure_reasoning_support(),
            self.structured_shot_support(),
            HostAuthStatus::Unobserved,
            Duration::ZERO,
        ))
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        agents_hub::open_bounded(self, options, |options| async move {
            registry.revalidate(runtime)?;
            let cwd = if options.cwd.as_os_str().is_empty() {
                std::env::temp_dir()
            } else {
                options.cwd
            };
            Ok(Box::new(LatencySession {
                id: SessionHandle::mint(),
                process: Arc::new(Mutex::new(None)),
                cancel_requested: Arc::new(AtomicBool::new(false)),
                cancel_notify: Arc::new(Notify::new()),
                cancel_done: Arc::new(Mutex::new(None)),
                cancel_done_notify: Arc::new(Notify::new()),
                last_proof: Mutex::new(None),
                reclaim_lock: Mutex::new(()),
                turning: Mutex::new(()),
                fixture: self.fixture.clone(),
                cwd,
            }) as Box<dyn Session>)
        })
        .await
    }
}

struct LatencySession {
    id: SessionHandle,
    process: Arc<Mutex<Option<ProcessTree>>>,
    cancel_requested: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
    cancel_done: Arc<Mutex<Option<Result<(), Refused>>>>,
    cancel_done_notify: Arc<Notify>,
    last_proof: Mutex<Option<ReclaimProof>>,
    reclaim_lock: Mutex<()>,
    turning: Mutex<()>,
    fixture: Option<PathBuf>,
    cwd: PathBuf,
}

impl LatencySession {
    async fn finish_cancel(&self, result: Result<(), Refused>) {
        *self.cancel_done.lock().await = Some(result);
        self.cancel_done_notify.notify_one();
    }

    fn drain_cancel_notify(&self) {
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let notified = self.cancel_notify.notified();
        tokio::pin!(notified);
        let _ = std::future::Future::poll(notified, &mut cx);
    }
}

#[async_trait]
impl Session for LatencySession {
    fn id(&self) -> SessionHandle {
        self.id.clone()
    }

    fn capabilities(&self) -> Capabilities {
        LatencyDriver::new().declared()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        LatencyDriver::new().pure_reasoning_support()
    }

    async fn attest(&self) -> Result<agents_hub::Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let _turning = self.turning.lock().await;
        // Clear cancellation state and any stale Notify permit before spawning
        // so an early cancel() is never lost and a prior turn's permit cannot leak.
        self.cancel_requested.store(false, Ordering::Release);
        *self.cancel_done.lock().await = None;
        self.drain_cancel_notify();
        let TurnRequest::Agentic { prompt } = request else {
            let err = Refused::from(Refusal::Unsupported);
            self.finish_cancel(Err(Refused::from(err.code))).await;
            return Err(err);
        };
        let plan: Value = match serde_json::from_str(&prompt) {
            Ok(plan) => plan,
            Err(_) => {
                let err = Refused::from(Refusal::InvalidInput);
                self.finish_cancel(Err(Refused::from(err.code))).await;
                return Err(err);
            }
        };
        let frames = plan
            .get("frames")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(1000);
        let hang = plan.get("hang").and_then(Value::as_bool).unwrap_or(false);
        let cancel_delay_ms = plan
            .get("cancel_delay_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if self.cancel_requested.load(Ordering::Acquire) {
            self.finish_cancel(Ok(())).await;
            return Ok(TurnOutcome {
                stop: StopReason::Cancelled,
                usage: None,
            });
        }
        let verified = match current_fixture(self.fixture.as_deref()) {
            Ok(verified) => verified,
            Err(err) => {
                self.finish_cancel(Err(Refused::from(err.code))).await;
                return Err(err);
            }
        };
        let supervisor = Supervisor::new();
        let spawned = match supervisor
            .spawn_isolated(SpawnSpec {
                program: &verified.canonical,
                args: &[
                    OsString::from(frames.to_string()),
                    OsString::from(if hang { "hang" } else { "stream" }),
                    OsString::from(cancel_delay_ms.to_string()),
                ],
                cwd: &self.cwd,
                env: &[],
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
        {
            Ok(spawned) => spawned,
            Err(err) => {
                self.finish_cancel(Err(Refused::from(err.code))).await;
                return Err(err);
            }
        };
        let (tree, mut stdio) = spawned.into_parts();

        *self.process.lock().await = Some(tree);
        if self.cancel_requested.load(Ordering::Acquire) {
            drop(stdio.stdin);
            reclaim(self).await;
            self.finish_cancel(Ok(())).await;
            return Ok(TurnOutcome {
                stop: StopReason::Cancelled,
                usage: None,
            });
        }
        let start = if hang {
            b"hang\n".to_vec()
        } else {
            b"stream\n".to_vec()
        };
        if stdio.stdin.write_all(&start).await.is_err() || stdio.stdin.flush().await.is_err() {
            drop(stdio.stdin);
            reclaim(self).await;
            let err = Refused::from(Refusal::ProtocolError);
            self.finish_cancel(Err(Refused::from(err.code))).await;
            return Err(err);
        }
        let mut lines = tokio::io::BufReader::new(stdio.stdout).lines();
        let measurement = crate::latency::measurement_for_session(self.id.as_str());

        if hang {
            let mut hang_error = None;
            loop {
                if self.cancel_requested.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = self.cancel_notify.notified() => {
                        if self.cancel_requested.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    line = lines.next_line() => match line {
                        Ok(Some(line)) => {
                            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                                hang_error = Some(Refused::from(Refusal::ProtocolError));
                                break;
                            };
                            if value.get("type").and_then(Value::as_str) == Some("frame") {
                                let delta = value
                                    .get("delta")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned();
                                if let Some(measurement) = &measurement {
                                    measurement.produce();
                                    measurement.boundary(1);
                                }
                                if let Err(err) = sink.push(TurnFrame::Text { delta }) {
                                    hang_error = Some(err);
                                }
                                break;
                            }
                        }
                        Ok(None) | Err(_) => break,
                    },
                }
            }
            if let Some(err) = hang_error {
                drop(stdio.stdin);
                reclaim(self).await;
                self.finish_cancel(Err(Refused::from(err.code))).await;
                return Err(err);
            }
            while !self.cancel_requested.load(Ordering::Acquire) {
                self.cancel_notify.notified().await;
            }
            let outcome = Ok(TurnOutcome {
                stop: StopReason::Cancelled,
                usage: None,
            });
            self.finish_cancel(Ok(())).await;
            drop(stdio.stdin);
            if cancel_delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(cancel_delay_ms)).await;
            }
            reclaim(self).await;
            return outcome;
        }

        let mut emitted = 0_u64;
        let result = loop {
            if self.cancel_requested.load(Ordering::Acquire) {
                break Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            tokio::select! {
                biased;
                _ = self.cancel_notify.notified() => {
                    if self.cancel_requested.load(Ordering::Acquire) {
                        break Ok(TurnOutcome { stop: StopReason::Cancelled, usage: None });
                    }
                }
                line = lines.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            let line: String = line;
                            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                                break Err(Refusal::ProtocolError.into());
                            };
                            if value.get("type").and_then(Value::as_str) != Some("frame") {
                                continue;
                            }
                            let delta = value.get("delta").and_then(Value::as_str).unwrap_or_default().to_owned();
                            if let Some(measurement) = &measurement {
                                measurement.produce();
                                measurement.boundary(emitted + 1);
                            }
                            if let Err(error) = sink.push(TurnFrame::Text { delta }) {
                                break Err(error);
                            }
                            emitted += 1;
                            if emitted == frames {
                                break Ok(TurnOutcome { stop: StopReason::EndTurn, usage: None });
                            }
                        }
                        Ok(None) => break Err(Refusal::ProtocolError.into()),
                        Err(_) => break Err(Refusal::ProtocolError.into()),
                    }
                }
            }
        };
        drop(stdio.stdin);
        reclaim(self).await;
        self.finish_cancel(
            result
                .as_ref()
                .map(|_| ())
                .map_err(|error| Refused::from(error.code)),
        )
        .await;
        result
    }

    async fn cancel(&self) -> Result<(), Refused> {
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.cancel_done_notify.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            let result = self.cancel_done.lock().await.take();
            if let Some(result) = result {
                return result;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Err(Refusal::Timeout.into());
            }
        }
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        self.cancel_requested.store(true, Ordering::Release);
        self.cancel_notify.notify_one();
        classify_close_proof(reclaim(self).await)
    }
}

fn classify_close_proof(proof: ReclaimProof) -> Result<ReclaimProof, Refused> {
    if matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly)
        && !matches!(proof.cleanup, Cleanup::Failed { .. })
    {
        Ok(proof)
    } else if matches!(proof.tree_exit, TreeExit::Alive { .. }) {
        Err(Refusal::DescendantsAlive.into())
    } else {
        Err(Refusal::ReclaimUnverified.into())
    }
}

async fn reclaim(session: &LatencySession) -> ReclaimProof {
    let _reclaim = session.reclaim_lock.lock().await;
    if let Some(tree) = session.process.lock().await.take() {
        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Shutdown,
                abort: AbortObservation::Requested,
                budget: ReclaimBudget::default(),
            })
            .await;
        *session.last_proof.lock().await = Some(proof.clone());
        return proof;
    }
    if let Some(proof) = session.last_proof.lock().await.clone() {
        return proof;
    }
    ReclaimProof::new(
        None,
        ReclaimReason::Shutdown,
        agents_hub::LeaderExit::NotObserved,
        TreeExit::Gone,
        AbortObservation::NotRequested,
        Cleanup::NotNeeded,
    )
}

fn current_fixture(fixture: Option<&Path>) -> Result<VerifiedRuntime, Refused> {
    if let Some(fixture) = fixture {
        return verify_fixture(fixture);
    }
    let executable = std::env::current_exe().map_err(|_| Refusal::UntrustedFile)?;
    optional_fixture(&executable).ok_or(Refusal::UntrustedFile.into())
}

fn verify_fixture(fixture: &Path) -> Result<VerifiedRuntime, Refused> {
    VerifiedRuntime::verify(
        "fixture-latency-process".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            LatencyDriver::new().transport(),
        )],
        None,
        fixture,
    )
    .map_err(|_| Refusal::UntrustedFile.into())
}

pub(crate) fn fixture_path(executable: &Path) -> Option<PathBuf> {
    executable.parent().map(|parent| {
        parent.join(format!(
            "nshm-latency-fixture{}",
            std::env::consts::EXE_SUFFIX
        ))
    })
}

pub(crate) fn optional_fixture(executable: &Path) -> Option<VerifiedRuntime> {
    let sibling = fixture_path(executable)?;
    verify_fixture(&sibling).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_omits_missing_and_rejected_optional_helper() {
        let directory = tempfile::tempdir().expect("temporary executable directory");
        let executable = directory.path().join("nshm-host");
        std::fs::write(&executable, b"host").expect("host executable");
        assert!(optional_fixture(&executable).is_none());

        let helper = directory.path().join(format!(
            "nshm-latency-fixture{}",
            std::env::consts::EXE_SUFFIX
        ));
        std::fs::write(&helper, b"not executable").expect("rejected helper");
        assert!(optional_fixture(&executable).is_none());
        let error = VerifiedRuntime::verify(
            "fixture-latency-process".to_owned(),
            vec![ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                LatencyDriver::new().transport(),
            )],
            None,
            &helper,
        )
        .expect_err("rejected helper");
        assert_eq!(error.code, Refusal::UntrustedFile);
        assert!(
            !error
                .to_string()
                .contains(directory.path().to_string_lossy().as_ref())
        );
    }

    #[test]
    fn driver_declares_agentic_only_without_pure_reasoning_support() {
        assert_eq!(
            LatencyDriver::new().supported_profiles(),
            vec![SessionProfile::Agentic]
        );
        assert_eq!(
            LatencyDriver::new().pure_reasoning_support(),
            PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
        );
    }

    fn proof(tree_exit: TreeExit, cleanup: Cleanup) -> ReclaimProof {
        ReclaimProof::new(
            Some(42),
            ReclaimReason::Shutdown,
            agents_hub::LeaderExit::NotObserved,
            tree_exit,
            AbortObservation::NotRequested,
            cleanup,
        )
    }

    fn done() -> Cleanup {
        Cleanup::Done {
            escalated_to_kill: false,
        }
    }

    #[test]
    fn close_accepts_gone_tree_with_done_cleanup() {
        let proof = proof(TreeExit::Gone, done());
        let accepted = classify_close_proof(proof.clone()).expect("gone tree is reclaimed");
        assert_eq!(accepted, proof);
    }

    #[test]
    fn close_accepts_zombies_only_tree_with_done_cleanup() {
        let proof = proof(TreeExit::ZombiesOnly, done());
        let accepted = classify_close_proof(proof.clone()).expect("zombies-only tree is reclaimed");
        assert_eq!(accepted, proof);
    }

    #[test]
    fn close_rejects_failed_cleanup_as_reclaim_unverified() {
        let proof = proof(
            TreeExit::Gone,
            Cleanup::Failed {
                detail: "cleanup failed".to_owned(),
            },
        );
        let error = classify_close_proof(proof).expect_err("failed cleanup must refuse");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
    }

    #[test]
    fn close_rejects_alive_tree_as_descendants_alive() {
        let proof = proof(
            TreeExit::Alive {
                survivors: Vec::new(),
            },
            done(),
        );
        let error = classify_close_proof(proof).expect_err("alive tree must refuse");
        assert_eq!(error.code, Refusal::DescendantsAlive);
    }

    #[tokio::test]
    async fn stale_cancel_notify_permit_is_drained_before_waiting() {
        let session = LatencySession {
            id: SessionHandle::mint(),
            process: Arc::new(Mutex::new(None)),
            cancel_requested: Arc::new(AtomicBool::new(false)),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Arc::new(Mutex::new(None)),
            cancel_done_notify: Arc::new(Notify::new()),
            last_proof: Mutex::new(None),
            reclaim_lock: Mutex::new(()),
            turning: Mutex::new(()),
            fixture: None,
            cwd: std::env::temp_dir(),
        };
        // Simulate an early-cancel leaving a stored Notify permit behind.
        session.cancel_requested.store(true, Ordering::Release);
        session.cancel_notify.notify_one();
        session.cancel_requested.store(false, Ordering::Release);
        session.drain_cancel_notify();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), session.cancel_notify.notified())
                .await
                .is_err(),
            "stale cancel_notify permit must be drained"
        );
    }

    #[tokio::test]
    async fn close_without_turns_returns_never_spawned_not_needed_proof() {
        let session = LatencySession {
            id: SessionHandle::mint(),
            process: Arc::new(Mutex::new(None)),
            cancel_requested: Arc::new(AtomicBool::new(false)),
            cancel_notify: Arc::new(Notify::new()),
            cancel_done: Arc::new(Mutex::new(None)),
            cancel_done_notify: Arc::new(Notify::new()),
            last_proof: Mutex::new(None),
            reclaim_lock: Mutex::new(()),
            turning: Mutex::new(()),
            fixture: None,
            cwd: std::env::temp_dir(),
        };
        let proof = session
            .close()
            .await
            .expect("never-spawned session closes honestly");
        assert_eq!(proof.pgid, None);
        assert_eq!(proof.tree_exit, TreeExit::Gone);
        assert_eq!(proof.cleanup, Cleanup::NotNeeded);
        assert_eq!(proof.class(), agents_hub::ReclaimClass::Reclaimed);
    }
}
