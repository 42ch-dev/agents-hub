//! Scripted development driver and Native Shell fake used by local tests.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::{
    Attestation, Capabilities, CapabilitySupport, CatalogSource, Destination, Driver, DriverId,
    FrameSink, ModelCatalog, ModelInfo, ProbeReport, ProviderInfo, PureReasoningSupport, Refusal,
    Refused, RuntimeRegistry, Session, SessionHandle, SessionOptions, SessionProfile, SessionSeal,
    StopReason, StructuredShotSupport, Transport, TurnFrame, TurnOutcome, TurnRequest,
};
use async_trait::async_trait;
use nsh_core::fake::Fake;
use serde_json::{Value, json};
use tokio::sync::Notify;

#[derive(Debug, Clone)]
enum Plan {
    Stream {
        frames: usize,
        bytes: usize,
        interval: Duration,
    },
    Hang,
    Permission,
    StructuredEvents,
    Attest(AttestField),
    FramesThenFail {
        frames: usize,
    },
    Catalog {
        customizable: bool,
    },
    CatalogUnsupported,
}

#[derive(Debug, Clone, Copy)]
enum AttestField {
    Ok,
    State,
    SystemPrompt,
    Tools,
    History,
    Model,
    List,
    Destination,
    Upstream,
}

struct State {
    plan: Mutex<Option<Plan>>,
    prompt_count: AtomicU64,
    cancel_count: AtomicU64,
    cancel_latency: Mutex<Vec<f64>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            plan: Mutex::new(None),
            prompt_count: AtomicU64::new(0),
            cancel_count: AtomicU64::new(0),
            cancel_latency: Mutex::new(Vec::new()),
        }
    }
}

static STATE: std::sync::LazyLock<Arc<State>> =
    std::sync::LazyLock::new(|| Arc::new(State::default()));

/// Test control surface for the scripted development driver.
pub struct HubFake;

impl Fake for HubFake {
    fn install(&self) {
        STATE.plan.lock().expect("script plan").take();
        STATE.prompt_count.store(0, Ordering::SeqCst);
        STATE.cancel_count.store(0, Ordering::SeqCst);
        STATE.cancel_latency.lock().expect("cancel samples").clear();
    }

    fn call(&self, method: &str, args: &[Value]) -> Result<Value, String> {
        match method {
            "script" => {
                let words: Vec<&str> = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or("script plan required")?
                    .split_whitespace()
                    .collect();
                let plan = match words.as_slice() {
                    ["stream", frames, bytes, interval] => Plan::Stream {
                        frames: frames.parse().map_err(|_| "invalid frame count")?,
                        bytes: bytes.parse().map_err(|_| "invalid byte count")?,
                        interval: Duration::from_millis(
                            interval.parse().map_err(|_| "invalid interval")?,
                        ),
                    },
                    ["hang"] => Plan::Hang,
                    ["permission"] => Plan::Permission,
                    ["structured-events"] => Plan::StructuredEvents,
                    ["attest", field] => Plan::Attest(match *field {
                        "state" => AttestField::State,
                        "system_prompt" => AttestField::SystemPrompt,
                        "tools" => AttestField::Tools,
                        "history" => AttestField::History,
                        "model" => AttestField::Model,
                        "list" => AttestField::List,
                        "destination" => AttestField::Destination,
                        "upstream" => AttestField::Upstream,
                        _ => AttestField::Ok,
                    }),
                    ["frames-then-fail"] => Plan::FramesThenFail { frames: 4 },
                    ["frames-then-fail", frames] => Plan::FramesThenFail {
                        frames: frames.parse().map_err(|_| "invalid frame count")?,
                    },
                    ["catalog", "customizable"] => Plan::Catalog { customizable: true },
                    ["catalog", "unsupported"] => Plan::CatalogUnsupported,
                    _ => return Err("unknown script".to_owned()),
                };
                *STATE.plan.lock().expect("script plan") = Some(plan);
                STATE.prompt_count.store(0, Ordering::SeqCst);
                STATE.cancel_latency.lock().expect("cancel samples").clear();
                Ok(Value::Null)
            }
            "prompt_count" => Ok(json!(STATE.prompt_count.load(Ordering::SeqCst))),
            "cancel_count" => Ok(json!(STATE.cancel_count.load(Ordering::SeqCst))),
            "cancel_report" => {
                let cancel = STATE.cancel_latency.lock().expect("cancel samples");
                Ok(json!({
                    "done": cancel.len() >= 200,
                    "cancel": summarize(&cancel),
                }))
            }
            _ => Err(format!("unknown fake method {method}")),
        }
    }
}

fn summarize(samples: &[f64]) -> Value {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let percentile = |p: f64| {
        sorted
            .get(((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1))
            .copied()
            .unwrap_or(0.0)
    };
    json!({"samples": sorted.len(), "p50": percentile(0.5), "p95": percentile(0.95), "p99": percentile(0.99), "max": sorted.last().copied().unwrap_or(0.0)})
}

/// Scripted driver used only by development and test builds.
pub struct ScriptedDriver;

#[async_trait]
impl Driver for ScriptedDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        }
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            ..Capabilities::default()
        }
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![
            SessionProfile::Agentic,
            SessionProfile::PureReasoning,
            SessionProfile::StructuredShot,
        ]
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::all(CapabilitySupport::Supported)
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        StructuredShotSupport::all(CapabilitySupport::Supported)
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        matches!(source, CatalogSource::Fixture)
    }

    async fn probe(
        &self,
        runtime: &agents_hub::RuntimeHandle,
        _registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: DriverId::Acp,
            profile,
            negotiated: self.declared(),
            support: self.support(),
            supported_profiles: self.supported_profiles(),
            pure_reasoning_support: self.pure_reasoning_support(),
            structured_shot_support: self.structured_shot_support(),
            host_auth: agents_hub::CapabilitySupport::Unobserved,
            handshake: Duration::ZERO,
        })
    }

    async fn list_models(
        &self,
        _runtime: &agents_hub::RuntimeHandle,
        _registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        let customizable = match STATE.plan.lock().expect("script plan").clone() {
            Some(Plan::CatalogUnsupported) => return Err(Refusal::Unsupported.into()),
            Some(Plan::Catalog { customizable }) => customizable,
            _ => false,
        };
        let providers = vec![ProviderInfo {
            id: "fixture".to_owned(),
            models: vec![ModelInfo {
                model_id: "fixture-model".to_owned(),
                api: Some("fixture".to_owned()),
                base_url: Some("https://fixture.invalid".to_owned()),
            }],
        }];
        if customizable {
            Ok(ModelCatalog::customizable(
                CatalogSource::Fixture,
                providers,
            ))
        } else {
            Ok(ModelCatalog::readonly(
                CatalogSource::Fixture,
                providers,
                agents_hub::readonly_reason::FIXTURE_MANAGED_DESTINATION,
            ))
        }
    }

    async fn open(
        &self,
        _runtime: &agents_hub::RuntimeHandle,
        _registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        agents_hub::open_bounded(self, options, |options| async move {
            Ok(Box::new(ScriptedSession {
                handle: SessionHandle::mint(),
                cancel: Arc::new(Notify::new()),
                cancel_started: Mutex::new(None),
                mode: options.permission_mode,
            }) as Box<dyn Session>)
        })
        .await
    }
}

struct ScriptedSession {
    handle: SessionHandle,
    cancel: Arc<Notify>,
    cancel_started: Mutex<Option<Instant>>,
    mode: agents_hub::PermissionMode,
}

#[async_trait]
impl Session for ScriptedSession {
    fn id(&self) -> SessionHandle {
        self.handle.clone()
    }

    fn capabilities(&self) -> Capabilities {
        ScriptedDriver.declared()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        ScriptedDriver.pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        let field = match STATE.plan.lock().expect("script plan").clone() {
            Some(Plan::Attest(field)) => field,
            _ => AttestField::Ok,
        };
        let consent = Destination {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "fixture".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        };
        let mut attestation = Attestation {
            session: Some(SessionSeal {
                system_prompt_len: Some(0),
                tools_len: Some(0),
                message_count: Some(0),
                model: Some(consent.clone()),
            }),
            models: Some(vec![consent]),
        };
        match field {
            AttestField::State => attestation.session = None,
            AttestField::SystemPrompt => {
                attestation
                    .session
                    .as_mut()
                    .expect("session")
                    .system_prompt_len = None
            }
            AttestField::Tools => {
                attestation.session.as_mut().expect("session").tools_len = Some(1)
            }
            AttestField::History => {
                attestation.session.as_mut().expect("session").message_count = Some(2)
            }
            AttestField::Model => attestation.session.as_mut().expect("session").model = None,
            AttestField::List => attestation.models = Some(Vec::new()),
            AttestField::Destination => {
                attestation
                    .session
                    .as_mut()
                    .expect("session")
                    .model
                    .as_mut()
                    .expect("model")
                    .model_id = "other".to_owned();
                attestation.models.as_mut().expect("models")[0].model_id = "other".to_owned();
            }
            AttestField::Upstream => {
                attestation
                    .session
                    .as_mut()
                    .expect("session")
                    .model
                    .as_mut()
                    .expect("model")
                    .base_url = "https://other.invalid".to_owned();
                attestation.models.as_mut().expect("models")[0].base_url =
                    "https://other.invalid".to_owned();
            }
            AttestField::Ok => {}
        }
        Ok(attestation)
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        let plan = STATE.plan.lock().expect("script plan").clone();
        if let TurnRequest::StructuredShot(_) = &request {
            STATE.prompt_count.fetch_add(1, Ordering::SeqCst);
            match plan {
                None => return Err(Refusal::Unsupported.into()),
                Some(Plan::Hang) => {
                    self.cancel.notified().await;
                    return Ok(TurnOutcome {
                        stop: StopReason::Cancelled,
                        usage: None,
                    });
                }
                Some(_) => {}
            }
            return Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            });
        }
        let plan = plan.ok_or(Refusal::Unsupported)?;
        if matches!(plan, Plan::StructuredEvents) {
            for frame in [
                TurnFrame::Thought {
                    delta: "reason".to_owned(),
                },
                TurnFrame::Status {
                    message: "running".to_owned(),
                },
                TurnFrame::ToolCall {
                    id: "call-1".to_owned(),
                    name: "read".to_owned(),
                    input: json!({"nested": {"password": "canary-password", "api_key": "canary-key", "keep": "yes"}}),
                },
                TurnFrame::ToolCallUpdate {
                    id: "call-1".to_owned(),
                    output: "done".to_owned(),
                },
                TurnFrame::Text {
                    delta: "answer".to_owned(),
                },
                TurnFrame::ToolCallUpdate {
                    id: "unknown".to_owned(),
                    output: "stale".to_owned(),
                },
                TurnFrame::Text {
                    delta: "/Users/canary/private".to_owned(),
                },
                TurnFrame::Status {
                    message: "arbitrary driver status".to_owned(),
                },
            ] {
                sink.push(frame)?;
            }
            return Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            });
        }
        if matches!(plan, Plan::Hang) {
            self.cancel.notified().await;
            if let Some(started) = self.cancel_started.lock().expect("cancel clock").take() {
                STATE
                    .cancel_latency
                    .lock()
                    .expect("cancel samples")
                    .push(started.elapsed().as_secs_f64() * 1000.0);
            }
            return Ok(TurnOutcome {
                stop: StopReason::Cancelled,
                usage: None,
            });
        }
        if let Plan::FramesThenFail { frames } = &plan {
            for index in 0..*frames {
                sink.push(TurnFrame::Text {
                    delta: format!("frame-{index}"),
                })?;
            }
            return Err(Refusal::Internal.into());
        }
        let TurnRequest::PureReasoning(pure) = request else {
            return Ok(TurnOutcome {
                stop: if self.mode == agents_hub::PermissionMode::AllowAll {
                    StopReason::EndTurn
                } else {
                    StopReason::Cancelled
                },
                usage: None,
            });
        };
        self.attest().await?.check_prelude(&pure.destination)?;
        STATE.prompt_count.fetch_add(1, Ordering::SeqCst);
        if matches!(plan, Plan::Attest(_)) {
            sink.push(TurnFrame::Text { delta: pure.prompt })?;
            return Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            });
        }
        let Plan::Stream {
            frames,
            bytes,
            interval,
        } = plan
        else {
            return Err(Refusal::InvalidInput.into());
        };
        for _ in 0..frames {
            tokio::time::sleep(interval).await;
            sink.push(TurnFrame::Text {
                delta: "x".repeat(bytes),
            })?;
        }
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        *self.cancel_started.lock().expect("cancel clock") = Some(Instant::now());
        self.cancel.notify_one();
        STATE.cancel_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn close(&self) -> Result<agents_hub::supervise::ReclaimProof, Refused> {
        Ok(agents_hub::supervise::ReclaimProof {
            pgid: None,
            reason: agents_hub::supervise::ReclaimReason::Shutdown,
            leader_exit: agents_hub::supervise::LeaderExit::Gone,
            tree_exit: agents_hub::supervise::TreeExit::Gone,
            abort: agents_hub::supervise::AbortObservation::NotRequested,
            cleanup: agents_hub::supervise::Cleanup::Skipped,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use agents_hub::{CatalogBinding, ProfileBinding, RuntimeHandle, TurnFrame};

    static TEST_LOCK: std::sync::LazyLock<Mutex<()>> = std::sync::LazyLock::new(|| Mutex::new(()));

    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<TurnFrame>>);

    impl FrameSink for RecordingSink {
        fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
            self.0.lock().expect("sink lock").push(frame);
            Ok(())
        }
    }

    fn verified_runtime(
        hub: &agents_hub::AgentsHub,
        with_catalog: bool,
    ) -> (RuntimeHandle, tempfile::TempDir) {
        let directory = tempfile::tempdir().expect("temporary directory");
        let program = directory.path().join("scripted-runtime");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").expect("write runtime");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("chmod runtime");
        let bindings = vec![ProfileBinding {
            id: "scripted".to_owned(),
            profiles: ScriptedDriver.supported_profiles(),
            transport: ScriptedDriver.transport(),
        }];
        let catalog = with_catalog.then(|| CatalogBinding {
            binding: "scripted".to_owned(),
            source: CatalogSource::Fixture,
        });
        let verified = agents_hub::VerifiedRuntime::verify(
            "scripted-dev".to_owned(),
            bindings,
            catalog,
            &program,
        )
        .expect("verified runtime");
        let handle = hub.registry().issue(verified);
        (handle, directory)
    }

    #[tokio::test]
    async fn structured_events_and_permission_modes_reach_the_core_hub() {
        let _guard = TEST_LOCK.lock().expect("test lock");
        HubFake.install();
        HubFake
            .call("script", &[json!("structured-events")])
            .expect("structured events plan");
        let hub = agents_hub::AgentsHub::with_drivers(
            vec![Arc::new(ScriptedDriver)],
            std::env::temp_dir(),
        );
        let (runtime, directory) = verified_runtime(&hub, false);
        let session = hub
            .open_session(&runtime, SessionOptions::new(directory.path()))
            .await
            .expect("open structured session");
        let mut sink = RecordingSink::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "events".to_owned(),
                },
                &mut sink,
            )
            .await
            .expect("structured events turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(sink.0.lock().expect("sink lock").len(), 8);
        session.close().await.expect("close structured session");

        HubFake
            .call("script", &[json!("permission")])
            .expect("permission plan");
        for (mode, expected) in [
            (agents_hub::PermissionMode::AllowAll, StopReason::EndTurn),
            (agents_hub::PermissionMode::DenyAll, StopReason::Cancelled),
        ] {
            let mut options = SessionOptions::new(directory.path());
            options.permission_mode = mode;
            let session = hub
                .open_session(&runtime, options)
                .await
                .expect("open session");
            let outcome = session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "permission".to_owned(),
                    },
                    &mut RecordingSink::default(),
                )
                .await
                .expect("permission turn");
            assert_eq!(outcome.stop, expected);
            session.close().await.expect("close session");
        }
        HubFake.install();
    }

    #[tokio::test]
    async fn session_admission_keeps_resume_and_mcp_rules() {
        let hub = agents_hub::AgentsHub::with_drivers(
            vec![Arc::new(ScriptedDriver)],
            std::env::temp_dir(),
        );
        let (runtime, directory) = verified_runtime(&hub, false);
        let server = |name: &str| agents_hub::McpServer {
            name: name.to_owned(),
            transport: agents_hub::McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
            },
        };
        let cases = [
            (
                SessionOptions::new(directory.path()).with_resume(Some("bad token".to_owned())),
                Refusal::InvalidInput,
            ),
            (
                SessionOptions::new(directory.path()).with_resume(Some("resume-token".to_owned())),
                Refusal::Unsupported,
            ),
            (
                SessionOptions::new(directory.path()).with_mcp_servers(vec![server("Bad Name")]),
                Refusal::InvalidInput,
            ),
            (
                SessionOptions::new(directory.path()).with_mcp_servers(vec![server("valid-mcp")]),
                Refusal::Unsupported,
            ),
            (
                SessionOptions::new(directory.path())
                    .with_profile(SessionProfile::PureReasoning)
                    .with_resume(Some("resume-token".to_owned())),
                Refusal::InvalidInput,
            ),
            (
                SessionOptions::new(directory.path())
                    .with_profile(SessionProfile::PureReasoning)
                    .with_mcp_servers(vec![server("valid-mcp")]),
                Refusal::InvalidInput,
            ),
        ];
        for (options, expected) in cases {
            let error = hub
                .open_session(&runtime, options)
                .await
                .err()
                .expect("invalid admission");
            assert_eq!(error.code, expected);
        }

        let session = hub
            .open_session(
                &runtime,
                SessionOptions::new(directory.path()).with_profile(SessionProfile::PureReasoning),
            )
            .await
            .expect("explicit deny-all pure reasoning session");
        session.close().await.expect("close pure reasoning session");
    }

    #[tokio::test]
    async fn catalog_plans_remain_available_to_development_tests() {
        let _guard = TEST_LOCK.lock().expect("test lock");
        HubFake.install();
        let hub = agents_hub::AgentsHub::with_drivers(
            vec![Arc::new(ScriptedDriver)],
            std::env::temp_dir(),
        );
        let (runtime, _directory) = verified_runtime(&hub, true);

        let catalog = hub.list_models(&runtime).await.expect("default catalog");
        assert_eq!(catalog.source, CatalogSource::Fixture);
        assert!(!catalog.customizable);

        HubFake
            .call("script", &[json!("catalog customizable")])
            .expect("customizable plan");
        let catalog = hub
            .list_models(&runtime)
            .await
            .expect("customizable catalog");
        assert!(catalog.customizable);

        HubFake
            .call("script", &[json!("catalog unsupported")])
            .expect("unsupported plan");
        assert_eq!(
            hub.list_models(&runtime)
                .await
                .expect_err("unsupported catalog")
                .code,
            Refusal::Unsupported
        );
        HubFake.install();
    }
}
