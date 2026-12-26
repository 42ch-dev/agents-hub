//! Pre-implementation acceptance tests for the StructuredShot core contract.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::discovery::Discovered;
use agents_hub::manifest::Entry;
use agents_hub::{
    AbortObservation, AgentsHub, Attestation, Capabilities, CapabilitySupport, Cleanup, Driver,
    DriverId, FrameSink, HostAuthStatus, LeaderExit, ProbeReport, ProfileBinding, ReclaimProof,
    ReclaimReason, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionHandle,
    SessionOptions, SessionProfile, StopReason, StructuredShotSupport, StructuredShotTask,
    Transport, TreeExit, TurnOutcome, TurnRequest, VerifiedRuntime, classify,
};
use serde_json::json;
use tokio::sync::Notify;

const SHORT_DEADLINE: Duration = Duration::from_millis(20);

#[derive(Default)]
struct TurnState {
    started: AtomicUsize,
    cancelled: AtomicUsize,
    turn_started: Notify,
    cancel_entered: Notify,
    requests: Mutex<Vec<TurnRequest>>,
}

struct ContractDriver {
    transport: Transport,
    declared: Capabilities,
    structured_shot_support: StructuredShotSupport,
    hang: bool,
    state: Arc<TurnState>,
}

impl ContractDriver {
    fn new(
        declared: Capabilities,
        structured_shot_support: StructuredShotSupport,
        hang: bool,
    ) -> (Self, Arc<TurnState>) {
        let state = Arc::new(TurnState::default());
        (
            Self {
                transport: fixture_transport(),
                declared,
                structured_shot_support,
                hang,
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

#[async_trait::async_trait]
impl Driver for ContractDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        self.declared
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        self.structured_shot_support
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        Ok(ProbeReport::new(
            runtime.clone(),
            self.id(),
            profile,
            self.declared,
            self.support(),
            self.supported_profiles(),
            self.pure_reasoning_support(),
            self.structured_shot_support,
            HostAuthStatus::Unobserved,
            Duration::ZERO,
        ))
    }

    async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        agents_hub::open_bounded(self, options, |_| async move {
            Ok(Box::new(ContractSession {
                declared: self.declared,
                hang: self.hang,
                state: Arc::clone(&self.state),
            }) as Box<dyn Session>)
        })
        .await
    }
}

struct ContractSession {
    declared: Capabilities,
    hang: bool,
    state: Arc<TurnState>,
}

#[async_trait::async_trait]
impl Session for ContractSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        self.declared
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        self.state.started.fetch_add(1, Ordering::SeqCst);
        self.state
            .requests
            .lock()
            .expect("turn request lock")
            .push(request);
        self.state.turn_started.notify_one();
        if self.hang {
            std::future::pending::<Result<TurnOutcome, Refused>>().await
        } else {
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        self.state.cancelled.fetch_add(1, Ordering::SeqCst);
        self.state.cancel_entered.notify_one();
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Ok(ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::Gone,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::Failed {
                detail: "session did not run reclaim".to_owned(),
            },
        ))
    }
}

struct NoopSink;

impl FrameSink for NoopSink {
    fn push(&mut self, _frame: agents_hub::TurnFrame) -> Result<(), Refused> {
        Ok(())
    }
}

fn fixture_transport() -> Transport {
    Transport::Rpc {
        protocol: "structured-shot-contract".to_owned(),
        args: Vec::new(),
    }
}

fn fixture_binding() -> ProfileBinding {
    ProfileBinding::new(
        "structured-shot".to_owned(),
        vec![SessionProfile::StructuredShot],
        fixture_transport(),
    )
}

fn issue_runtime(hub: &AgentsHub, binding: ProfileBinding) -> RuntimeHandle {
    let directory = tempfile::tempdir().expect("fixture directory");
    let executable = directory.path().join("fixture");
    std::fs::write(&executable, b"#!/bin/sh\nexit 0\n").expect("write fixture executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("mark fixture executable");
    }
    let runtime = VerifiedRuntime::verify(
        "structured-shot-fixture".to_owned(),
        vec![binding],
        None,
        &executable,
    )
    .expect("verify fixture executable");
    hub.registry().issue(runtime)
}

async fn open_structured_shot(
    session_timeout: Option<Duration>,
    hang: bool,
) -> (Box<dyn Session>, Arc<TurnState>) {
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let (driver, state) = ContractDriver::new(
        declared,
        StructuredShotSupport::all(CapabilitySupport::Supported),
        hang,
    );
    let hub = AgentsHub::with_drivers(vec![Arc::new(driver)], std::env::temp_dir());
    let runtime = issue_runtime(&hub, fixture_binding());
    let mut options = SessionOptions::new(hub.cwd()).with_profile(SessionProfile::StructuredShot);
    options.timeout = session_timeout;
    let session = hub
        .open_session(&runtime, options)
        .await
        .expect("open structured shot session");
    (session, state)
}

fn structured_shot_task() -> StructuredShotTask {
    StructuredShotTask::new(r#"{"task":true}"#.to_owned(), json!({"type": "object"}))
}

async fn assert_timeout_cancels(
    session: Box<dyn Session>,
    state: Arc<TurnState>,
    request: TurnRequest,
    expected: Duration,
) {
    let session: Arc<dyn Session> = Arc::from(session);
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move { turn_session.turn(request, &mut NoopSink).await });
    state.turn_started.notified().await;
    tokio::task::yield_now().await;
    assert_eq!(
        state.cancelled.load(Ordering::SeqCst),
        0,
        "structured shot turn cancelled before its deadline"
    );

    tokio::time::advance(expected - Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        state.cancelled.load(Ordering::SeqCst),
        0,
        "structured shot turn cancelled before its deadline"
    );

    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        state.cancelled.load(Ordering::SeqCst),
        1,
        "structured shot turn must cancel exactly once at its deadline"
    );
    let joined = turn.await.expect("structured shot turn joins");
    let error = joined.expect_err("expired structured shot turn refuses");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(state.cancelled.load(Ordering::SeqCst), 1);
    session
        .close()
        .await
        .expect("close structured shot session");
}

#[test]
fn structured_shot_profile_uses_the_new_literal_and_rejects_the_legacy_name() {
    assert_eq!(
        SessionProfile::ALL,
        &[
            SessionProfile::Agentic,
            SessionProfile::PureReasoning,
            SessionProfile::StructuredShot,
        ]
    );
    assert_eq!(SessionProfile::StructuredShot.as_str(), "structured_shot");
    assert_eq!(
        SessionProfile::parse("structured_shot").expect("parse structured shot"),
        SessionProfile::StructuredShot
    );
    assert_eq!(
        "structured_shot"
            .parse::<SessionProfile>()
            .expect("parse structured shot from str"),
        SessionProfile::StructuredShot
    );
    assert_eq!(
        serde_json::to_string(&SessionProfile::StructuredShot).expect("serialize profile"),
        r#""structured_shot""#
    );
    assert_eq!(
        SessionProfile::parse("one_shot")
            .expect_err("legacy profile literal is rejected")
            .code,
        Refusal::InvalidInput
    );
}

#[test]
fn structured_shot_support_serializes_its_only_field() {
    let support = StructuredShotSupport::all(CapabilitySupport::Supported);
    assert_eq!(support.output_schema, CapabilitySupport::Supported);
    assert!(support.is_supported());
    assert_eq!(
        serde_json::to_value(support).expect("serialize structured shot support"),
        json!({"output_schema": "supported"})
    );
    assert!(
        !StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported).is_supported(),
        "structured shot support must depend only on output schema"
    );
}

#[test]
fn structured_shot_admission_requires_streaming_cancel_and_output_schema_support() {
    assert_eq!(
        StructuredShotTask::required_capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    );
    let streaming_and_cancel = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let cases = [
        (streaming_and_cancel, CapabilitySupport::Supported, true),
        (
            Capabilities {
                cancel: true,
                ..Capabilities::default()
            },
            CapabilitySupport::Supported,
            false,
        ),
        (
            Capabilities {
                streaming: true,
                ..Capabilities::default()
            },
            CapabilitySupport::Supported,
            false,
        ),
        (
            streaming_and_cancel,
            CapabilitySupport::ProtocolUnsupported,
            false,
        ),
    ];
    for (declared, output_schema, expected) in cases {
        let (driver, _state) =
            ContractDriver::new(declared, StructuredShotSupport::all(output_schema), false);
        assert_eq!(
            driver
                .supported_profiles()
                .contains(&SessionProfile::StructuredShot),
            expected,
            "declared={declared:?}, output_schema={output_schema:?}"
        );
    }
}

#[tokio::test]
async fn hub_probe_and_adaptation_expose_structured_shot_support() {
    let support = StructuredShotSupport::all(CapabilitySupport::Supported);
    let (driver, _state) = ContractDriver::new(
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        },
        support,
        false,
    );
    let hub = AgentsHub::with_drivers(vec![Arc::new(driver)], std::env::temp_dir());
    let binding = fixture_binding();
    let runtime = issue_runtime(&hub, binding.clone());
    assert_eq!(
        hub.structured_shot_support_for(&runtime, SessionProfile::StructuredShot)
            .expect("structured shot support"),
        support
    );
    let report = hub
        .probe_for(&runtime, SessionProfile::StructuredShot)
        .await
        .expect("probe structured shot");
    assert_eq!(report.structured_shot_support, support);
    let entry = Entry::new(
        "structured-shot-fixture".to_owned(),
        None,
        None,
        Vec::new(),
        vec![binding],
        None,
    );
    let adaptation = classify(&entry, &Discovered::Verified(RuntimeHandle::mint()), &hub);
    assert_eq!(adaptation.profile_bindings.len(), 1);
    assert_eq!(
        adaptation.profile_bindings[0].structured_shot_support,
        support
    );
}

#[tokio::test]
async fn structured_shot_without_a_session_timeout_completes() {
    let (session, state) = open_structured_shot(None, false).await;
    let outcome = session
        .turn(
            TurnRequest::StructuredShot(structured_shot_task()),
            &mut NoopSink,
        )
        .await
        .expect("structured shot turn without session timeout");
    assert_eq!(
        outcome,
        TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        }
    );
    assert_eq!(state.started.load(Ordering::SeqCst), 1);
    assert_eq!(state.cancelled.load(Ordering::SeqCst), 0);
    session
        .close()
        .await
        .expect("close structured shot session");
}

#[tokio::test(start_paused = true)]
async fn session_timeout_cancels_structured_shot_on_expiry() {
    let (session, state) = open_structured_shot(Some(SHORT_DEADLINE), true).await;
    assert_timeout_cancels(
        session,
        state,
        TurnRequest::StructuredShot(structured_shot_task()),
        SHORT_DEADLINE,
    )
    .await;
}
