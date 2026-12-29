#![cfg(feature = "tracing")]

//! Sanitized tracing event tests: emitted fields carry only closed-set values.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::manifest::Manifest;
use agents_hub::{
    AbortObservation, AgentsHub, Attestation, Capabilities, Cleanup, Driver, DriverId, FrameSink,
    HostAuthStatus, LeaderExit, ProbeReport, ProfileBinding, PureReasoningSupport, ReclaimProof,
    ReclaimReason, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionHandle, SessionOptions,
    SessionProfile, StopReason, StructuredShotSupport, Transport, TreeExit, TurnOutcome,
    TurnRequest, VerifiedRuntime,
};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const PROMPT_SENTINEL: &str = "PROMPT_SENTINEL_do_not_log";
const ENV_SENTINEL: &str = "ENV_SENTINEL_do_not_log";
const PATH_SENTINEL: &str = "/private/secret/path/sentinel";
const TOKEN_SENTINEL: &str = "secret-token-sentinel";

#[derive(Default)]
struct Capture {
    metadata: Mutex<Vec<String>>,
}

struct FieldRecorder<'a>(&'a mut Vec<(String, String)>);

impl Visit for FieldRecorder<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0.push((field.name().to_owned(), format!("{value:?}")));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.push((field.name().to_owned(), value.to_owned()));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.0.push((field.name().to_owned(), value.to_string()));
    }
}

impl Subscriber for Capture {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let mut fields = Vec::new();
        span.record(&mut FieldRecorder(&mut fields));
        let mut capture = self.metadata.lock().expect("capture lock");
        capture.push(format!("span:{}", span.metadata().name()));
        for (name, value) in fields {
            capture.push(format!("span.{name}={value}"));
        }
        drop(capture);
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Vec::new();
        event.record(&mut FieldRecorder(&mut fields));
        let mut capture = self.metadata.lock().expect("capture lock");
        capture.push(format!("event:{}", event.metadata().name()));
        capture.extend(
            fields
                .into_iter()
                .map(|(name, value)| format!("{name}={value}")),
        );
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

struct StubSession {
    proof: ReclaimProof,
}

#[async_trait::async_trait]
impl Session for StubSession {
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
        Ok(Attestation {
            session: None,
            models: None,
        })
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Ok(self.proof.clone())
    }
}

struct StubDriver;

#[async_trait::async_trait]
impl Driver for StubDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Acp { args: Vec::new() }
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic]
    }

    fn supports_session_env(&self) -> bool {
        true
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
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
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        Ok(Box::new(StubSession {
            proof: ReclaimProof::new(
                Some(4242),
                ReclaimReason::Shutdown,
                LeaderExit::Exited,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ),
        }))
    }
}

fn fixture_runtime(hub: &AgentsHub) -> RuntimeHandle {
    let directory = tempfile::tempdir().expect("fixture directory");
    let executable = directory.path().join("fixture");
    std::fs::write(&executable, b"#!/bin/sh\n").expect("write fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("mark fixture executable");
    }
    let binding = ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    );
    let runtime = VerifiedRuntime::verify("fixture".to_owned(), vec![binding], None, &executable)
        .expect("verify fixture");
    let _ = directory.keep();
    hub.registry().issue(runtime)
}

#[tokio::test]
async fn lifecycle_events_are_sanitized_and_carry_no_secret_payloads() {
    let subscriber = Arc::new(Capture::default());
    let dispatch = tracing::Dispatch::new(Arc::clone(&subscriber));
    let _guard = tracing::dispatcher::set_default(&dispatch);

    let hub = AgentsHub::with_drivers(vec![Arc::new(StubDriver)], PathBuf::from(PATH_SENTINEL))
        .with_manifest(Manifest::new(2, Vec::new()));
    let env = ProbeEnv::new(
        PathBuf::from(PATH_SENTINEL),
        PathBuf::from(PATH_SENTINEL),
        0,
        Duration::from_secs(1),
        HashMap::from([(ENV_SENTINEL.to_owned(), TOKEN_SENTINEL.to_owned())]),
    );
    hub.discover(&env).await.expect("discover");

    let runtime = fixture_runtime(&hub);
    hub.probe_for(&runtime, SessionProfile::Agentic)
        .await
        .expect("probe");
    let missing_cwd = hub
        .open_session(
            &runtime,
            SessionOptions::new(PathBuf::from(PATH_SENTINEL).join("missing-dir")),
        )
        .await
        .err()
        .expect("missing cwd refusal");
    assert_eq!(missing_cwd.code, agents_hub::Refusal::InvalidInput);
    let cwd = tempfile::tempdir().expect("session cwd");
    let options = SessionOptions::new(cwd.path())
        .with_env(vec![(ENV_SENTINEL.to_owned(), TOKEN_SENTINEL.to_owned())]);
    let session = hub
        .open_session(&runtime, options)
        .await
        .expect("open session");
    session
        .turn(
            TurnRequest::Agentic {
                prompt: PROMPT_SENTINEL.to_owned(),
            },
            &mut (),
        )
        .await
        .expect("turn");
    session.cancel().await.expect("cancel");
    session.close().await.expect("close");
    hub.close_all().await.expect("close all");

    let captured = subscriber.metadata.lock().expect("capture lock");
    let mut operations = Vec::new();
    for line in captured.iter() {
        if let Some(operation) = line.strip_prefix("operation=") {
            operations.push(operation.to_owned());
        }
        for sentinel in [PROMPT_SENTINEL, ENV_SENTINEL, PATH_SENTINEL, TOKEN_SENTINEL] {
            assert!(
                !line.contains(sentinel),
                "tracing field leaked {sentinel}: {line}"
            );
        }
    }
    for operation in ["discover", "probe", "open", "turn", "cancel", "close"] {
        assert!(
            operations.iter().any(|seen| seen == operation),
            "missing sanitized {operation} event: {operations:?}"
        );
    }
    for field in [
        "entry_id",
        "binding",
        "profile",
        "stage",
        "duration_ms",
        "refusal_code",
        "reclaim_class",
    ] {
        assert!(
            captured
                .iter()
                .any(|line| line.starts_with(&format!("{field}="))),
            "missing sanitized field {field}: {captured:?}"
        );
    }
}
