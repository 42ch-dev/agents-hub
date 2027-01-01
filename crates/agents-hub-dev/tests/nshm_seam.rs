use std::path::PathBuf;

use agents_hub_dev::{DevAgentsHub, DevSession, HubFake};
use agents_hub_nshm::{
    AdaptationReason, AdaptationStatus, CatalogSource, ContractView, DestinationView,
    DiscoveryOptionsView, DiscoveryView, DriverId, HostAuthStatus, ModelSelectionView,
    RuntimeStatus, RuntimeView, SessionProfileView, StopReason, TurnRequestView,
};
use nsh_core::element::Instance;
use nsh_core::fake::Fake;
use serde_json::json;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn agentic_contract() -> ContractView {
    ContractView::new(SessionProfileView::Agentic)
        .with_permission_mode(None)
        .with_cwd(None)
        .with_timeout_ms(None)
        .with_model(None)
        .with_resume(None)
        .with_mcp_servers(None)
}

fn pure_reasoning_contract() -> ContractView {
    agentic_contract().with_profile(SessionProfileView::PureReasoning)
}

fn structured_shot_contract(timeout_ms: u64) -> ContractView {
    agentic_contract()
        .with_profile(SessionProfileView::StructuredShot)
        .with_timeout_ms(Some(timeout_ms))
}

fn pure_reasoning_request() -> TurnRequestView {
    TurnRequestView::new(r#"{"ok":true}"#.to_owned())
        .with_profile(Some(SessionProfileView::PureReasoning))
        .with_consent(Some(DestinationView::new(
            "fixture".to_owned(),
            "fixture-model".to_owned(),
            "fixture".to_owned(),
            "https://fixture.invalid".to_owned(),
        )))
        .with_output_schema(None)
}

fn structured_shot_request() -> TurnRequestView {
    TurnRequestView::new("{}".to_owned())
        .with_profile(Some(SessionProfileView::StructuredShot))
        .with_consent(None)
        .with_output_schema(Some(json!({"type": "object"})))
}

fn runtime(view: &DiscoveryView, entry: &str) -> RuntimeView {
    view.runtimes
        .iter()
        .find(|runtime| runtime.entry == entry)
        .cloned()
        .unwrap_or_else(|| panic!("missing runtime {entry}"))
}

struct ScriptedFixtureGuard;

impl ScriptedFixtureGuard {
    fn install(plan: Option<&str>) -> Self {
        HubFake.install();
        if let Some(plan) = plan {
            HubFake.call("script", &[json!(plan)]).expect("script plan");
        }
        Self
    }
}

impl Drop for ScriptedFixtureGuard {
    fn drop(&mut self) {
        HubFake.install();
    }
}

async fn open_scripted_hub(
    plan: Option<&str>,
) -> (Instance<DevAgentsHub>, RuntimeView, ScriptedFixtureGuard) {
    let fake = ScriptedFixtureGuard::install(plan);
    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");
    (hub, scripted, fake)
}

async fn open_latency_hub() -> (Instance<DevAgentsHub>, RuntimeView) {
    let helper = PathBuf::from(env!("CARGO_BIN_EXE_nshm-latency-fixture"));
    let hub = Instance::new(
        DevAgentsHub::open_with_latency_fixture(None, Some(helper))
            .await
            .expect("open latency dev hub"),
    );
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    let latency = runtime(&discovery, "fixture-latency-process");
    (hub, latency)
}

#[tokio::test]
async fn dev_hub_discovers_opens_and_runs_fixture_runtime() {
    let _guard = TEST_LOCK.lock().await;
    let (hub, scripted, _fake) = open_scripted_hub(Some("structured-events")).await;
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");

    let adaptation = discovery
        .adaptations
        .iter()
        .find(|adaptation| adaptation.entry == "fixture-scripted")
        .expect("scripted adaptation");
    assert!(adaptation.catalog_available);
    assert_eq!(
        adaptation.catalog_source,
        Some(CatalogSource::KimiProviderList)
    );
    assert_eq!(adaptation.supported_profiles.len(), 3);

    let probed =
        DevAgentsHub::probe_for(hub.clone(), scripted.clone(), SessionProfileView::Agentic)
            .await
            .expect("probe scripted runtime");
    assert_eq!(probed.runtime.entry, "fixture-scripted");
    assert_eq!(probed.driver, DriverId::Acp);

    let inspected = DevAgentsHub::inspect_profile(
        hub.clone(),
        scripted.clone(),
        SessionProfileView::PureReasoning,
    )
    .expect("inspect scripted runtime");
    assert_eq!(
        inspected.pure_reasoning_support.zero_tool_seal,
        agents_hub_nshm::CapabilitySupport::Supported
    );

    let catalog = DevAgentsHub::list_models(hub.clone(), scripted.clone())
        .await
        .expect("list fixture catalog");
    assert_eq!(catalog.source, CatalogSource::KimiProviderList);
    assert_eq!(catalog.providers[0].id, "fixture");
    assert_eq!(catalog.providers[0].models[0].model_id, "fixture-model");

    let forged = RuntimeView {
        handle: "rt_00000000000000000000000000000000".to_owned(),
        entry: "fixture-scripted".to_owned(),
    };
    let error = DevAgentsHub::list_models(hub.clone(), forged)
        .await
        .expect_err("forged fixture handle must not bypass validation");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));

    let mut invalid = agentic_contract();
    invalid.resume = Some("bad token".to_owned());
    let error = match DevAgentsHub::open_session(hub.clone(), scripted.clone(), invalid).await {
        Ok(_) => panic!("invalid resume must fail"),
        Err(error) => error,
    };
    assert_eq!(error.code(), Some("INVALID_INPUT"));

    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, agentic_contract())
            .await
            .expect("open fixture session"),
    );
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView::new("events".to_owned())
            .with_profile(Some(SessionProfileView::Agentic))
            .with_consent(None)
            .with_output_schema(None),
        None,
        None,
    )
    .await
    .expect("run fixture turn");
    assert_eq!(outcome.stop.reason, StopReason::EndTurn);
    let error = DevSession::close(session)
        .await
        .expect_err("close without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    let error = DevAgentsHub::close(hub)
        .await
        .expect_err("close hub must refuse failed reclaims");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
}

#[tokio::test]
async fn structured_shot_refuses_missing_plan_and_times_out() {
    let _guard = TEST_LOCK.lock().await;
    for (plan, timeout_ms, expected_code) in
        [(None, 100, "UNSUPPORTED"), (Some("hang"), 20, "TIMEOUT")]
    {
        let (hub, scripted, _fake) = open_scripted_hub(plan).await;
        let session = Instance::new(
            DevAgentsHub::open_session(hub.clone(), scripted, structured_shot_contract(timeout_ms))
                .await
                .expect("open structured shot session"),
        );
        let error = DevSession::turn(session.clone(), structured_shot_request(), None, None)
            .await
            .expect_err("structured shot refusal");
        assert_eq!(error.code(), Some(expected_code), "plan={plan:?}");
        let error = DevSession::close(session)
            .await
            .expect_err("close without reclaim must refuse");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        let error = DevAgentsHub::close(hub)
            .await
            .expect_err("close hub must refuse failed reclaims");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn missing_latency_helper_is_reported_as_not_installed() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temporary host directory");
    let executable = directory.path().join("host");
    std::fs::write(&executable, b"host").expect("write host");
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
        .expect("chmod host");
    let hub = Instance::new(
        DevAgentsHub::open_with_host_executable(None, executable, None)
            .await
            .expect("open dev hub"),
    );
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    assert!(
        discovery
            .runtimes
            .iter()
            .all(|runtime| runtime.entry != "fixture-latency-process")
    );
    assert!(
        discovery
            .not_installed
            .iter()
            .any(|entry| entry == "fixture-latency-process")
    );
    let adaptation = discovery
        .adaptations
        .iter()
        .find(|adaptation| adaptation.entry == "fixture-latency-process")
        .expect("latency adaptation");
    assert_eq!(adaptation.status, AdaptationStatus::Unadapted);
    assert_eq!(adaptation.reason, AdaptationReason::NotInstalled);

    let summaries = DevAgentsHub::discover_summary(hub.clone(), None)
        .await
        .expect("discover summary");
    let summary = summaries
        .iter()
        .find(|summary| summary.entry == "fixture-latency-process")
        .expect("latency summary");
    assert_eq!(summary.status, RuntimeStatus::NotInstalled);
    assert!(summary.runtime.is_none());
    assert_eq!(summary.adaptation.status, AdaptationStatus::Unadapted);
    assert_eq!(summary.adaptation.reason, AdaptationReason::NotInstalled);
    assert_eq!(summary.profile_bindings, adaptation.profile_bindings);
    assert_eq!(summary.host_auth, HostAuthStatus::Unobserved);
    assert_eq!(summary.catalog_tier, adaptation.catalog_tier);

    let report = DevAgentsHub::doctor(hub.clone(), None)
        .await
        .expect("doctor");
    let doctor = report
        .entries
        .iter()
        .find(|entry| entry.entry == "fixture-latency-process")
        .expect("latency doctor entry");
    assert_eq!(doctor.status, RuntimeStatus::NotInstalled);
    assert_eq!(doctor.adaptation.status, AdaptationStatus::Unadapted);
    assert_eq!(doctor.adaptation.reason, AdaptationReason::NotInstalled);
    assert_eq!(doctor.profile_bindings, adaptation.profile_bindings);
    assert_eq!(doctor.host_auth, HostAuthStatus::Unobserved);
    assert_eq!(doctor.catalog_tier, adaptation.catalog_tier);
    assert!(doctor.fix_hint.is_some());
    DevAgentsHub::close(hub).await.expect("close hub");
}

#[tokio::test(flavor = "current_thread")]
async fn close_during_streaming_settles_the_turn_without_panicking() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let _guard = TEST_LOCK.lock().await;
            let (hub, scripted, _fake) = open_scripted_hub(Some("stream 20 1 5")).await;
            let session = Instance::new(
                DevAgentsHub::open_session(hub.clone(), scripted, pure_reasoning_contract())
                    .await
                    .expect("open pure reasoning session"),
            );
            let turn_session = session.clone();
            let turn = tokio::task::spawn_local(async move {
                DevSession::turn(turn_session, pure_reasoning_request(), None, None).await
            });
            while HubFake.call("prompt_count", &[]).expect("prompt count") != json!(1) {
                tokio::task::yield_now().await;
            }
            let error = DevSession::close(session)
                .await
                .expect_err("close without reclaim must refuse");
            assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
            let outcome = turn.await.expect("turn task").expect("turn settles");
            assert_eq!(outcome.stop.reason, StopReason::EndTurn);
            let error = DevAgentsHub::close(hub)
                .await
                .expect_err("close hub must refuse failed reclaims");
            assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        })
        .await;
}

#[tokio::test]
async fn concurrent_dev_sessions_keep_latency_measurements_isolated() {
    let (hub, latency) = open_latency_hub().await;
    let first = Instance::new(
        DevAgentsHub::open_session(hub.clone(), latency.clone(), agentic_contract())
            .await
            .expect("open first latency session"),
    );
    let second = Instance::new(
        DevAgentsHub::open_session(hub.clone(), latency, agentic_contract())
            .await
            .expect("open second latency session"),
    );
    assert_ne!(
        DevSession::id(first.clone()).expect("first session id"),
        DevSession::id(second.clone()).expect("second session id")
    );
    DevSession::begin_latency_turn(first.clone()).expect("begin first latency");
    DevSession::begin_latency_turn(second.clone()).expect("begin second latency");
    let first_turn = DevSession::turn(
        first.clone(),
        TurnRequestView::new(r#"{"frames":3}"#.to_owned())
            .with_profile(Some(SessionProfileView::Agentic))
            .with_consent(None)
            .with_output_schema(None),
        None,
        None,
    );
    let second_turn = DevSession::turn(
        second.clone(),
        TurnRequestView::new(r#"{"frames":5}"#.to_owned())
            .with_profile(Some(SessionProfileView::Agentic))
            .with_consent(None)
            .with_output_schema(None),
        None,
        None,
    );
    let (first_outcome, second_outcome) = tokio::join!(first_turn, second_turn);
    assert_eq!(
        first_outcome.expect("first latency turn").stop.reason,
        StopReason::EndTurn
    );
    assert_eq!(
        second_outcome.expect("second latency turn").stop.reason,
        StopReason::EndTurn
    );
    for seq in 1..=3 {
        DevSession::ack_latency_frame(first.clone(), seq);
    }
    for seq in 1..=5 {
        DevSession::ack_latency_frame(second.clone(), seq);
    }
    let second_report = DevSession::take_latency_report(second.clone()).expect("second report");
    let first_report = DevSession::take_latency_report(first.clone()).expect("first report");
    assert_eq!(
        first_report
            .frames
            .iter()
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        second_report
            .frames
            .iter()
            .map(|frame| frame.seq)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    assert_eq!(first_report.final_post_after_driver_completion, None);
    assert_eq!(second_report.final_post_after_driver_completion, None);
    DevSession::close(first)
        .await
        .expect("close first latency session");
    DevSession::close(second)
        .await
        .expect("close second latency session");
    DevAgentsHub::close(hub).await.expect("close latency hub");
}

#[tokio::test]
async fn dev_hub_supports_multi_binding_usage_host_auth_default_mode_and_run_once() {
    let _guard = TEST_LOCK.lock().await;
    let (hub, scripted, _fake) = open_scripted_hub(None).await;
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");

    let adaptation = discovery
        .adaptations
        .iter()
        .find(|item| item.entry == "fixture-scripted")
        .expect("scripted adaptation");
    let agentic_bindings: Vec<_> = adaptation
        .profile_bindings
        .iter()
        .filter(|row| row.profile == SessionProfileView::Agentic)
        .collect();
    assert_eq!(agentic_bindings.len(), 2);
    assert_eq!(agentic_bindings[0].binding, "fixture");
    assert_eq!(agentic_bindings[0].driver, Some(DriverId::Acp));
    assert!(!agentic_bindings[0].supports_model_provider);
    assert_eq!(agentic_bindings[1].binding, "fixture-fallback");
    assert_eq!(agentic_bindings[1].driver, Some(DriverId::PiRpc));
    assert!(agentic_bindings[1].supports_model_provider);

    let initial =
        DevAgentsHub::inspect_profile(hub.clone(), scripted.clone(), SessionProfileView::Agentic)
            .expect("inspect initial");
    assert_eq!(
        initial.host_auth,
        agents_hub_nshm::HostAuthStatus::Unobserved
    );

    HubFake
        .call("host_auth", &[json!("ready")])
        .expect("host_auth ready");
    let probed =
        DevAgentsHub::probe_for(hub.clone(), scripted.clone(), SessionProfileView::Agentic)
            .await
            .expect("probe ready");
    assert_eq!(probed.host_auth, agents_hub_nshm::HostAuthStatus::Ready);
    let ready =
        DevAgentsHub::inspect_profile(hub.clone(), scripted.clone(), SessionProfileView::Agentic)
            .expect("inspect ready");
    assert_eq!(ready.host_auth, agents_hub_nshm::HostAuthStatus::Ready);

    HubFake
        .call("script", &[json!("usage 11 22")])
        .expect("usage plan");
    let error = DevAgentsHub::run_once(
        hub.clone(),
        scripted.clone(),
        agentic_contract().with_binding(Some("fixture-fallback".to_owned())),
        TurnRequestView::new("usage".to_owned()).with_profile(Some(SessionProfileView::Agentic)),
        None,
        None,
    )
    .await
    .expect_err("run_once without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    assert_eq!(
        HubFake.call("last_binding", &[]).expect("last binding"),
        json!("fixture-fallback")
    );
    let session = Instance::new(
        DevAgentsHub::open_session(
            hub.clone(),
            scripted.clone(),
            agentic_contract().with_binding(Some("fixture-fallback".to_owned())),
        )
        .await
        .expect("open usage session"),
    );
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView::new("usage".to_owned()).with_profile(Some(SessionProfileView::Agentic)),
        None,
        None,
    )
    .await
    .expect("usage turn");
    assert_eq!(outcome.stop.reason, StopReason::EndTurn);
    let usage = outcome.usage.expect("usage view");
    assert_eq!(usage.input_tokens, 11);
    assert_eq!(usage.output_tokens, 22);
    let error = DevSession::close(session)
        .await
        .expect_err("close without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));

    HubFake
        .call("script", &[json!("permission")])
        .expect("permission plan");
    let error = DevAgentsHub::run_once(
        hub.clone(),
        scripted.clone(),
        agentic_contract().with_permission_mode(Some(agents_hub_nshm::PermissionMode::Default)),
        TurnRequestView::new("permission".to_owned())
            .with_profile(Some(SessionProfileView::Agentic)),
        None,
        None,
    )
    .await
    .expect_err("run_once without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    assert_eq!(
        HubFake
            .call("last_permission_mode", &[])
            .expect("last permission mode"),
        json!("default")
    );
    assert_eq!(
        HubFake.call("last_binding", &[]).expect("primary binding"),
        json!("fixture")
    );
    let session = Instance::new(
        DevAgentsHub::open_session(
            hub.clone(),
            scripted.clone(),
            agentic_contract()
                .with_permission_mode(Some(agents_hub_nshm::PermissionMode::Default)),
        )
        .await
        .expect("open permission session"),
    );
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView::new("permission".to_owned())
            .with_profile(Some(SessionProfileView::Agentic)),
        None,
        None,
    )
    .await
    .expect("default permission turn");
    assert_eq!(outcome.stop.reason, StopReason::EndTurn);
    let error = DevSession::close(session)
        .await
        .expect_err("close without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));

    HubFake
        .call("script", &[json!("host-auth-unavailable")])
        .expect("host auth unavailable plan");
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted.clone(), agentic_contract())
            .await
            .expect("open auth session"),
    );
    let err = DevSession::turn(
        session.clone(),
        TurnRequestView::new("auth".to_owned()).with_profile(Some(SessionProfileView::Agentic)),
        None,
        None,
    )
    .await
    .expect_err("host auth unavailable");
    assert_eq!(err.code(), Some("HOST_AUTH_UNAVAILABLE"));
    let error = DevSession::close(session)
        .await
        .expect_err("close without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    let unavailable =
        DevAgentsHub::inspect_profile(hub.clone(), scripted, SessionProfileView::Agentic)
            .expect("inspect unavailable");
    assert_eq!(
        unavailable.host_auth,
        agents_hub_nshm::HostAuthStatus::Unavailable
    );

    let error = DevAgentsHub::close(hub)
        .await
        .expect_err("close hub must refuse failed reclaims");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
}

#[tokio::test]
async fn dev_hub_exposes_binding_session_helpers_and_handle_closed() {
    let _guard = TEST_LOCK.lock().await;
    let _fake = ScriptedFixtureGuard::install(None);
    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone(), Some(DiscoveryOptionsView::default()))
        .await
        .expect("discover with default options");
    let scripted = runtime(&discovery, "fixture-scripted");
    let row = DevAgentsHub::inspect_profile_binding(
        hub.clone(),
        scripted.clone(),
        "fixture-fallback".to_owned(),
        SessionProfileView::Agentic,
    )
    .expect("inspect named binding");
    assert_eq!(row.binding, "fixture-fallback");
    assert_eq!(row.driver, Some(DriverId::PiRpc));
    let probed = DevAgentsHub::probe_for_binding(
        hub.clone(),
        scripted.clone(),
        "fixture-fallback".to_owned(),
        SessionProfileView::Agentic,
    )
    .await
    .expect("probe named binding");
    assert_eq!(probed.driver, DriverId::PiRpc);
    let error = DevAgentsHub::probe_for_binding(
        hub.clone(),
        scripted.clone(),
        "missing".to_owned(),
        SessionProfileView::Agentic,
    )
    .await
    .expect_err("unknown binding");
    assert_eq!(error.code(), Some("INVALID_INPUT"));

    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, agentic_contract())
            .await
            .expect("open fixture session"),
    );
    let id = DevSession::id(session.clone()).expect("dev session id");
    assert!(id.starts_with("ses_"));
    let capabilities = DevSession::capabilities(session.clone()).expect("dev session capabilities");
    assert!(capabilities.streaming);
    let error = DevSession::set_model(
        session.clone(),
        ModelSelectionView::new("bad model".to_owned()),
    )
    .await
    .expect_err("invalid model selection");
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    let error = DevSession::set_model(
        session.clone(),
        ModelSelectionView::new("fixture-model".to_owned()),
    )
    .await
    .expect_err("scripted session does not switch models");
    assert_eq!(error.code(), Some("UNSUPPORTED"));
    let error = DevSession::close(session.clone())
        .await
        .expect_err("close without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    let error = DevSession::id(session.clone()).expect_err("disposed dev session id");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error =
        DevSession::capabilities(session.clone()).expect_err("disposed dev session capabilities");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));

    let error = DevAgentsHub::close(hub.clone())
        .await
        .expect_err("close hub must refuse failed reclaims");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    let error = DevAgentsHub::discover(hub, None)
        .await
        .expect_err("disposed dev hub discover");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
}

#[cfg(unix)]
mod approval_passthrough {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    use agents_hub::{
        ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalOption, ApprovalRequest,
        Attestation, Capabilities, Driver, DriverId, FrameSink, ProfileBinding, ReclaimProof,
        Refusal, Refused, RuntimeRegistry, Session as DriverSession, SessionHandle, SessionOptions,
        SessionProfile, Transport, TurnOutcome, TurnRequest, VerifiedRuntime,
    };
    use agents_hub_dev::{DevAgentsHub, DevSession};
    use agents_hub_nshm::{
        AgentsHub, ApprovalAnswer, ApprovalRequestView, ContractView, ExtraRuntime, PermissionMode,
        RuntimeView, SessionProfileView, StopReason, TurnRequestView,
    };
    use async_trait::async_trait;
    use nsh_core::element::{
        Arg, Callback, CallbackHandle, Exception, Instance, JsCall, JsHost, JsIn, JsKind, JsRaw,
    };
    use serde_json::{Value, json};

    use super::{TEST_LOCK, agentic_contract};

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum RecordedApproval {
        Decision(ApprovalDecision),
        Error { code: Refusal, message: String },
    }

    #[derive(Default)]
    struct ApprovalCapture {
        decision: Mutex<Option<RecordedApproval>>,
    }

    struct ApprovalDriver {
        capture: Arc<ApprovalCapture>,
    }

    #[async_trait]
    impl Driver for ApprovalDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-approval-dev".to_owned(),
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
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<agents_hub::ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            Ok(Box::new(ApprovalSession {
                handler: options.approval_handler,
                capture: Arc::clone(&self.capture),
            }))
        }
    }

    struct ApprovalSession {
        handler: Option<Arc<dyn ApprovalHandler>>,
        capture: Arc<ApprovalCapture>,
    }

    #[async_trait]
    impl DriverSession for ApprovalSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                permission_policy: true,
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
            let request = ApprovalRequest::new("req-1", ApprovalKind::ToolCall, "Run tool")
                .with_detail(Some(json!({"tool": "demo"})))
                .with_options(vec![
                    ApprovalOption::new("allow-once", "Allow once", ApprovalDecision::AllowOnce),
                    ApprovalOption::new("deny-once", "Deny once", ApprovalDecision::DenyOnce),
                ]);
            let outcome = match &self.handler {
                Some(handler) => handler.approve(request).await,
                None => Err(Refusal::Cancelled.into()),
            };
            *self.capture.decision.lock().expect("decision") = Some(match outcome {
                Ok(decision) => RecordedApproval::Decision(decision),
                Err(error) => RecordedApproval::Error {
                    code: error.code,
                    message: error.message,
                },
            });
            Ok(TurnOutcome {
                stop: agents_hub::StopReason::EndTurn,
                usage: None,
            })
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Ok(ReclaimProof::new(
                None,
                agents_hub::ReclaimReason::Shutdown,
                agents_hub::LeaderExit::Gone,
                agents_hub::TreeExit::Gone,
                agents_hub::AbortObservation::NotRequested,
                agents_hub::Cleanup::Done {
                    escalated_to_kill: false,
                },
            ))
        }
    }

    #[derive(Clone)]
    struct TestHost {
        values: Rc<RefCell<Vec<Value>>>,
        requests: Rc<RefCell<Vec<Value>>>,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                values: Rc::new(RefCell::new(Vec::new())),
                requests: Rc::new(RefCell::new(Vec::new())),
            }
        }

        fn put(&self, value: Value) -> JsRaw {
            let mut values = self.values.borrow_mut();
            values.push(value);
            JsRaw([(values.len() - 1) as u64, 0])
        }

        fn get(&self, raw: JsRaw) -> Value {
            self.values.borrow()[raw.0[0] as usize].clone()
        }

        fn requests(&self) -> Vec<Value> {
            self.requests.borrow().clone()
        }
    }

    impl JsHost for TestHost {
        fn kind(&self, v: JsRaw) -> JsKind {
            match self.get(v) {
                Value::Null => JsKind::Null,
                Value::Bool(_) => JsKind::Bool,
                Value::Number(_) => JsKind::Number,
                Value::String(_) => JsKind::String,
                Value::Array(_) => JsKind::Array,
                Value::Object(_) => JsKind::Object,
            }
        }

        fn bool(&self, v: JsRaw) -> Option<bool> {
            self.get(v).as_bool()
        }

        fn number(&self, v: JsRaw) -> Option<f64> {
            self.get(v).as_f64()
        }

        fn string(&self, v: JsRaw) -> Option<String> {
            self.get(v).as_str().map(str::to_owned)
        }

        fn bytes(&self, _v: JsRaw) -> Option<Vec<u8>> {
            None
        }

        fn len(&self, v: JsRaw) -> Result<Option<usize>, nsh_core::element::PropError> {
            Ok(self.get(v).as_array().map(Vec::len))
        }

        fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, nsh_core::element::PropError> {
            let value = self
                .get(v)
                .as_array()
                .and_then(|items| items.get(i))
                .cloned()
                .unwrap_or(Value::Null);
            Ok(self.put(value))
        }

        fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, nsh_core::element::PropError> {
            let value = self.get(v).get(key).cloned().unwrap_or(Value::Null);
            Ok(self.put(value))
        }

        fn keys(&self, v: JsRaw) -> Result<Vec<String>, nsh_core::element::PropError> {
            Ok(self
                .get(v)
                .as_object()
                .map(|map| map.keys().cloned().collect())
                .unwrap_or_default())
        }

        fn date(&self, _v: JsRaw) -> Option<f64> {
            None
        }

        fn to_json(&self, v: JsRaw) -> Result<nsh_core::JsonValue, nsh_core::element::PropError> {
            Ok(self.get(v))
        }

        fn describe(&self, v: JsRaw) -> String {
            self.get(v).to_string()
        }

        fn style(&self, _v: JsRaw) -> Result<nsh_core::StylePatch, nsh_core::element::PropError> {
            unimplemented!()
        }

        fn node(&self, _v: JsRaw) -> Option<nsh_core::NodeId> {
            None
        }

        fn node_value(&self, _id: nsh_core::NodeId) -> JsRaw {
            unimplemented!()
        }

        fn instance(&self, _v: JsRaw) -> Option<Rc<dyn nsh_core::element::ClassInstance>> {
            None
        }

        fn callback(&self, v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
            let mode = self
                .get(v)
                .get("__approval")
                .and_then(Value::as_str)?
                .to_owned();
            Some(Rc::new(ApprovalCallback {
                host: self.clone(),
                mode,
            }))
        }

        fn free(&self, _v: JsRaw) {}

        fn undefined(&self) -> JsRaw {
            self.put(Value::Null)
        }

        fn null(&self) -> JsRaw {
            self.put(Value::Null)
        }

        fn new_bool(&self, b: bool) -> JsRaw {
            self.put(Value::Bool(b))
        }

        fn new_number(&self, n: f64) -> JsRaw {
            self.put(json!(n))
        }

        fn new_string(&self, s: &str) -> Result<JsRaw, nsh_core::element::PropError> {
            Ok(self.put(Value::String(s.to_owned())))
        }

        fn new_bytes(&self, _bytes: &[u8]) -> Result<JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }

        fn new_date(&self, _millis: f64) -> Result<JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }

        fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, nsh_core::element::PropError> {
            let values: Vec<Value> = items.into_iter().map(|item| self.get(item)).collect();
            Ok(self.put(Value::Array(values)))
        }

        fn new_object(&self) -> Result<JsRaw, nsh_core::element::PropError> {
            Ok(self.put(Value::Object(serde_json::Map::new())))
        }

        fn set_field(
            &self,
            obj: JsRaw,
            key: &str,
            value: JsRaw,
        ) -> Result<(), nsh_core::element::PropError> {
            let mut values = self.values.borrow_mut();
            let field = values
                .get(value.0[0] as usize)
                .cloned()
                .expect("field value");
            let target = values.get_mut(obj.0[0] as usize).expect("object slot");
            let Some(map) = target.as_object_mut() else {
                panic!("set_field on a non-object");
            };
            map.insert(key.to_owned(), field);
            Ok(())
        }

        fn json(&self, v: &nsh_core::JsonValue) -> Result<JsRaw, nsh_core::element::PropError> {
            Ok(self.put(v.clone()))
        }

        fn wrap(
            &self,
            _instance: Rc<dyn nsh_core::element::ClassInstance>,
        ) -> Result<JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }

        fn arg(&self, _i: usize) -> JsRaw {
            unimplemented!()
        }

        fn this(&self) -> JsRaw {
            unimplemented!()
        }

        fn construct(
            &self,
            _instance: Rc<dyn nsh_core::element::ClassInstance>,
        ) -> Result<JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
    }

    struct ApprovalCallback {
        host: TestHost,
        mode: String,
    }

    impl ApprovalCallback {
        fn handle(&self, mut call: JsCall) {
            if let Ok(args) = call.args(&self.host) {
                for arg in args {
                    let request = self.host.get(arg.into_raw());
                    self.host.requests.borrow_mut().push(request);
                }
            }
            match self.mode.as_str() {
                "allow_once" => self.respond(call, json!({"kind": "allow_once"})),
                "deny_once" => self.respond(call, json!({"kind": "deny_once"})),
                "user_input" => {
                    self.respond(call, json!({"kind": "user_input", "text": "operator text"}))
                }
                "throw" => call.reply(Err(Exception::from("approval callback threw".to_owned()))),
                "rejected" => {
                    call.reply(Err(Exception::from("approval promise rejected".to_owned())))
                }
                "invalid" => self.respond(call, json!({"kind": "unknown"})),
                other => panic!("unknown approval mode: {other}"),
            }
        }

        fn respond(&self, call: JsCall, decision: Value) {
            let raw = self.host.put(decision);
            call.reply(Ok(JsIn::new(&self.host, raw)));
        }
    }

    impl CallbackHandle for ApprovalCallback {
        fn call_now(&self, call: JsCall) {
            self.handle(call);
        }

        fn post(&self, call: JsCall) {
            self.handle(call);
        }
    }

    fn approval_callback(
        host: &TestHost,
        mode: &str,
    ) -> Callback<ApprovalRequestView, ApprovalAnswer> {
        let raw = host.put(json!({"__approval": mode}));
        <Callback<ApprovalRequestView, ApprovalAnswer> as Arg>::from_js(JsIn::new(host, raw))
            .expect("approval callback")
    }

    async fn approval_hub() -> (
        Instance<DevAgentsHub>,
        RuntimeView,
        tempfile::TempDir,
        Arc<ApprovalCapture>,
    ) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("tempdir");
        let script = directory.path().join("approval-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("script mode");
        let transport = Transport::Rpc {
            protocol: "agents-hub-approval-dev".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )];
        let entry = agents_hub::manifest::Entry::new(
            "approval-dev".to_owned(),
            None,
            None,
            Vec::new(),
            bindings.clone(),
            None,
        );
        let runtime = VerifiedRuntime::verify("approval-dev".to_owned(), bindings, None, &script)
            .expect("verified runtime");
        let capture = Arc::new(ApprovalCapture::default());
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(ApprovalDriver {
                capture: Arc::clone(&capture),
            }) as Arc<dyn Driver>],
            directory.path(),
            vec![ExtraRuntime::new(entry, runtime)],
        );
        let hub = Instance::new(DevAgentsHub::with_nshm_hub(hub));
        let discovery = DevAgentsHub::discover(hub.clone(), None)
            .await
            .expect("discover approval runtime");
        let runtime = discovery
            .runtimes
            .iter()
            .find(|runtime| runtime.entry == "approval-dev")
            .cloned()
            .expect("approval runtime view");
        (hub, runtime, directory, capture)
    }

    fn interactive_contract() -> ContractView {
        agentic_contract().with_permission_mode(Some(PermissionMode::Interactive))
    }

    fn approval_request() -> TurnRequestView {
        TurnRequestView::new("hello".to_owned()).with_profile(Some(SessionProfileView::Agentic))
    }

    fn recorded_error(capture: &ApprovalCapture) -> (Refusal, String) {
        match capture.decision.lock().expect("decision").as_ref() {
            Some(RecordedApproval::Error { code, message }) => (*code, message.clone()),
            other => panic!("expected recorded approval error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn dev_hub_run_once_and_session_turn_forward_approval_callbacks() {
        let _guard = TEST_LOCK.lock().await;
        let (hub, runtime, _directory, capture) = approval_hub().await;

        for (mode, expected) in [
            ("allow_once", ApprovalDecision::AllowOnce),
            ("deny_once", ApprovalDecision::DenyOnce),
            (
                "user_input",
                ApprovalDecision::UserInput {
                    text: "operator text".to_owned(),
                },
            ),
        ] {
            let host = TestHost::new();
            let callback = approval_callback(&host, mode);
            let result = DevAgentsHub::run_once(
                hub.clone(),
                runtime.clone(),
                interactive_contract(),
                approval_request(),
                None,
                Some(callback),
            )
            .await
            .expect("run_once interactive approval");
            assert_eq!(result.outcome.stop.reason, StopReason::EndTurn);
            assert_eq!(
                capture.decision.lock().expect("decision").as_ref(),
                Some(&RecordedApproval::Decision(expected))
            );
            let requests = host.requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(
                requests[0],
                json!({
                    "id": "req-1",
                    "kind": "tool_call",
                    "title": "Run tool",
                    "detail": {"tool": "demo"},
                    "options": [
                        {
                            "id": "allow-once",
                            "label": "Allow once",
                            "decision": {"kind": "allow_once"},
                        },
                        {
                            "id": "deny-once",
                            "label": "Deny once",
                            "decision": {"kind": "deny_once"},
                        },
                    ],
                })
            );
        }

        let session = Instance::new(
            DevAgentsHub::open_session(hub.clone(), runtime.clone(), interactive_contract())
                .await
                .expect("open approval session"),
        );
        let host = TestHost::new();
        let callback = approval_callback(&host, "allow_once");
        let outcome = DevSession::turn(session.clone(), approval_request(), None, Some(callback))
            .await
            .expect("session turn interactive approval");
        assert_eq!(outcome.stop.reason, StopReason::EndTurn);
        assert_eq!(
            capture.decision.lock().expect("decision").as_ref(),
            Some(&RecordedApproval::Decision(ApprovalDecision::AllowOnce))
        );
        assert_eq!(host.requests().len(), 1);
        DevSession::close(session)
            .await
            .expect("close approval session");

        let result = DevAgentsHub::run_once(
            hub.clone(),
            runtime.clone(),
            interactive_contract(),
            approval_request(),
            None,
            None,
        )
        .await
        .expect("run_once without approval callback");
        assert_eq!(result.outcome.stop.reason, StopReason::EndTurn);
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Cancelled);
        assert_eq!(message, "approval callback unavailable");
        DevAgentsHub::close(hub).await.expect("close dev hub");
    }

    #[tokio::test]
    async fn dev_boundary_approval_callback_errors_are_fail_closed() {
        let _guard = TEST_LOCK.lock().await;
        let (hub, runtime, _directory, capture) = approval_hub().await;

        for (mode, detail) in [
            ("throw", Some("approval callback threw")),
            ("rejected", Some("approval promise rejected")),
            ("invalid", None),
        ] {
            let session = Instance::new(
                DevAgentsHub::open_session(hub.clone(), runtime.clone(), interactive_contract())
                    .await
                    .expect("open approval session"),
            );
            let host = TestHost::new();
            let callback = approval_callback(&host, mode);
            let outcome =
                DevSession::turn(session.clone(), approval_request(), None, Some(callback))
                    .await
                    .expect("turn settles fail-closed");
            assert_eq!(outcome.stop.reason, StopReason::EndTurn);
            let (code, message) = recorded_error(&capture);
            assert_eq!(
                code,
                Refusal::Internal,
                "{mode} must propagate callback failure"
            );
            assert!(
                message.starts_with("approval callback failed:"),
                "{mode} must identify the callback failure: {message}"
            );
            assert!(
                !message.contains("approval callback unavailable"),
                "{mode} must not be reported as a missing callback: {message}"
            );
            if let Some(detail) = detail {
                assert!(
                    message.contains(detail),
                    "{mode} must preserve the JS error detail: {message}"
                );
            }
            assert_eq!(host.requests().len(), 1);
            DevSession::close(session)
                .await
                .expect("close approval session");
        }

        let host = TestHost::new();
        let callback = approval_callback(&host, "invalid");
        let result = DevAgentsHub::run_once(
            hub.clone(),
            runtime.clone(),
            interactive_contract(),
            approval_request(),
            None,
            Some(callback),
        )
        .await
        .expect("run_once settles fail-closed");
        assert_eq!(result.outcome.stop.reason, StopReason::EndTurn);
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Internal);
        assert!(message.starts_with("approval callback failed:"));
        assert_eq!(host.requests().len(), 1);
        DevAgentsHub::close(hub).await.expect("close dev hub");
    }
}

#[tokio::test]
async fn close_refuses_scripted_session_that_never_ran_reclaim() {
    let _guard = TEST_LOCK.lock().await;
    let (hub, scripted, _fake) = open_scripted_hub(None).await;
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, agentic_contract())
            .await
            .expect("open scripted session"),
    );
    let error = DevSession::close(session)
        .await
        .expect_err("close without reclaim must refuse");
    assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
}

#[cfg(unix)]
#[tokio::test]
async fn latency_session_uses_the_session_cwd() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    use agents_hub::{Driver, ProfileBinding, SessionProfile, VerifiedRuntime, manifest::Entry};
    use agents_hub_dev::LatencyDriver;
    use agents_hub_nshm::{AgentsHub, ExtraRuntime};

    let _guard = TEST_LOCK.lock().await;
    let directory = tempfile::tempdir().expect("tempdir");
    let expected = std::fs::canonicalize(directory.path()).expect("canonical cwd");
    let script = directory.path().join("cwd-check-fixture");
    let body = format!(
        "#!/bin/sh\nif [ \"$PWD\" != '{}' ]; then exit 3; fi\nIFS= read -r _line\necho '{{\"type\":\"frame\",\"delta\":\"ok\"}}'\n",
        expected.display()
    );
    std::fs::write(&script, body).expect("write cwd fixture");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod cwd fixture");
    let transport = LatencyDriver::new().transport();
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        transport,
    )];
    let entry = Entry::new(
        "fixture-latency-process".to_owned(),
        None,
        None,
        Vec::new(),
        bindings.clone(),
        None,
    );
    let verified = VerifiedRuntime::verify(entry.id.clone(), bindings, None, &script)
        .expect("verified cwd fixture");
    let hub = AgentsHub::with_extra_runtimes(
        vec![Arc::new(LatencyDriver::new().with_fixture(&script)) as Arc<dyn Driver>],
        directory.path(),
        vec![ExtraRuntime::new(entry, verified)],
    );
    let hub = Instance::new(DevAgentsHub::with_nshm_hub(hub));
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover cwd fixture");
    let latency = runtime(&discovery, "fixture-latency-process");
    let contract = agentic_contract().with_cwd(Some(expected.display().to_string()));
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), latency, contract)
            .await
            .expect("open cwd latency session"),
    );
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView::new(r#"{"frames":1}"#.to_owned())
            .with_profile(Some(SessionProfileView::Agentic))
            .with_consent(None)
            .with_output_schema(None),
        None,
        None,
    )
    .await
    .expect("turn in session cwd");
    assert_eq!(outcome.stop.reason, StopReason::EndTurn);
    DevSession::close(session)
        .await
        .expect("close cwd latency session");
    DevAgentsHub::close(hub).await.expect("close cwd hub");
}

#[tokio::test(flavor = "current_thread")]
async fn latency_cancel_does_not_wait_on_a_timer_poll() {
    use std::time::{Duration, Instant};

    tokio::task::LocalSet::new()
        .run_until(async {
            let (hub, latency) = open_latency_hub().await;
            let session = Instance::new(
                DevAgentsHub::open_session(hub.clone(), latency, agentic_contract())
                    .await
                    .expect("open latency session"),
            );
            let mut fastest = Duration::MAX;
            for _ in 0..10 {
                let turn_session = session.clone();
                let turn = tokio::task::spawn_local(async move {
                    DevSession::turn(
                        turn_session,
                        TurnRequestView::new(r#"{"hang":true}"#.to_owned())
                            .with_profile(Some(SessionProfileView::Agentic))
                            .with_consent(None)
                            .with_output_schema(None),
                        None,
                        None,
                    )
                    .await
                });
                tokio::time::sleep(Duration::from_millis(100)).await;
                let started = Instant::now();
                DevSession::cancel(session.clone())
                    .await
                    .expect("cancel hanging latency turn");
                fastest = fastest.min(started.elapsed());
                let outcome = turn.await.expect("turn task").expect("turn settles");
                assert_eq!(outcome.stop.reason, StopReason::Cancelled);
            }
            assert!(
                fastest < Duration::from_micros(500),
                "fastest cancel took {fastest:?}, expected prompt notification"
            );
            DevSession::close(session)
                .await
                .expect("close latency session");
            DevAgentsHub::close(hub).await.expect("close latency hub");
        })
        .await;
}
