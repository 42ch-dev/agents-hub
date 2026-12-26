use std::path::PathBuf;

use agents_hub_dev::{DevAgentsHub, DevSession, HubFake};
use agents_hub_nshm::{
    AdaptationReason, AdaptationStatus, CatalogSource, ContractView, DestinationView,
    DiscoveryOptionsView, DiscoveryView, DriverId, ModelSelectionView, ReclaimClass, RuntimeView,
    SessionProfileView, StopReason, TreeExit, TurnRequestView,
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

#[tokio::test]
async fn dev_hub_discovers_opens_and_runs_fixture_runtime() {
    let _guard = TEST_LOCK.lock().await;
    HubFake.install();
    HubFake
        .call("script", &[json!("structured-events")])
        .expect("structured events plan");

    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");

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
    )
    .await
    .expect("run fixture turn");
    assert_eq!(outcome.stop.reason, StopReason::EndTurn);
    let proof = DevSession::close(session)
        .await
        .expect("close fixture session");
    assert_eq!(proof.class, ReclaimClass::Unverified);
    DevAgentsHub::close(hub).await.expect("close dev hub");
    HubFake.install();
}

#[tokio::test]
async fn structured_shot_without_a_plan_returns_unsupported() {
    let _guard = TEST_LOCK.lock().await;
    HubFake.install();
    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, structured_shot_contract(100))
            .await
            .expect("open structured shot session"),
    );
    let error = DevSession::turn(session.clone(), structured_shot_request(), None)
        .await
        .expect_err("missing script plan refusal");
    assert_eq!(error.code(), Some("UNSUPPORTED"));
    DevSession::close(session).await.expect("close session");
    DevAgentsHub::close(hub).await.expect("close hub");
    HubFake.install();
}

#[tokio::test]
async fn structured_shot_uses_the_session_timeout_through_the_dev_seam() {
    let _guard = TEST_LOCK.lock().await;
    HubFake.install();
    HubFake.call("script", &[json!("hang")]).expect("hang plan");

    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, structured_shot_contract(20))
            .await
            .expect("open structured shot session"),
    );
    let error = DevSession::turn(session.clone(), structured_shot_request(), None)
        .await
        .expect_err("structured shot timeout");
    assert_eq!(error.code(), Some("TIMEOUT"));
    DevSession::close(session).await.expect("close session");
    DevAgentsHub::close(hub).await.expect("close hub");
    HubFake.install();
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
    DevAgentsHub::close(hub).await.expect("close hub");
}

#[tokio::test(flavor = "current_thread")]
async fn close_during_streaming_settles_the_turn_without_panicking() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let _guard = TEST_LOCK.lock().await;
            HubFake.install();
            HubFake
                .call("script", &[json!("stream 20 1 5")])
                .expect("stream plan");
            let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
            let discovery = DevAgentsHub::discover(hub.clone(), None)
                .await
                .expect("discover");
            let scripted = runtime(&discovery, "fixture-scripted");
            let session = Instance::new(
                DevAgentsHub::open_session(hub.clone(), scripted, pure_reasoning_contract())
                    .await
                    .expect("open pure reasoning session"),
            );
            let turn_session = session.clone();
            let turn = tokio::task::spawn_local(async move {
                DevSession::turn(turn_session, pure_reasoning_request(), None).await
            });
            while HubFake.call("prompt_count", &[]).expect("prompt count") != json!(1) {
                tokio::task::yield_now().await;
            }
            let proof = DevSession::close(session)
                .await
                .expect("close during stream");
            assert_eq!(proof.class, ReclaimClass::Unverified);
            let outcome = turn.await.expect("turn task").expect("turn settles");
            assert_eq!(outcome.stop.reason, StopReason::EndTurn);
            DevAgentsHub::close(hub).await.expect("close hub");
            HubFake.install();
        })
        .await;
}

#[tokio::test]
async fn latency_driver_reports_measured_frames_through_the_dev_session() {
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
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), latency, agentic_contract())
            .await
            .expect("open latency session"),
    );
    DevSession::begin_latency_turn(session.clone()).expect("begin latency");
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView::new(r#"{"frames":2}"#.to_owned())
            .with_profile(Some(SessionProfileView::Agentic))
            .with_consent(None)
            .with_output_schema(None),
        None,
    )
    .await
    .expect("latency turn");
    assert_eq!(outcome.stop.reason, StopReason::EndTurn);
    DevSession::ack_latency_frame(session.clone(), 1);
    DevSession::ack_latency_frame(session.clone(), 2);
    let report = DevSession::take_latency_report(session.clone()).expect("latency report");
    assert_eq!(report.frames.len(), 2);
    assert_eq!(report.frames[0].seq, 1);
    assert_eq!(report.frames[1].seq, 2);
    assert_eq!(report.final_post_after_driver_completion, None);
    DevSession::close(session)
        .await
        .expect("close latency session");
    DevAgentsHub::close(hub).await.expect("close latency hub");
}

#[tokio::test]
async fn concurrent_dev_sessions_keep_latency_measurements_isolated() {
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
    );
    let second_turn = DevSession::turn(
        second.clone(),
        TurnRequestView::new(r#"{"frames":5}"#.to_owned())
            .with_profile(Some(SessionProfileView::Agentic))
            .with_consent(None)
            .with_output_schema(None),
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
    HubFake.install();
    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone(), None)
        .await
        .expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");

    // 1. Ordered multi-binding exposed in adaptation (primary + fallback).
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

    // 2. hostAuth transitions: unobserved -> ready -> unavailable.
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

    // 3. usage emission + fallback binding selection via run_once.
    HubFake
        .call("script", &[json!("usage 11 22")])
        .expect("usage plan");
    let result = DevAgentsHub::run_once(
        hub.clone(),
        scripted.clone(),
        agentic_contract().with_binding(Some("fixture-fallback".to_owned())),
        TurnRequestView::new("usage".to_owned()).with_profile(Some(SessionProfileView::Agentic)),
        None,
    )
    .await
    .expect("run_once usage");
    assert_eq!(result.outcome.stop.reason, StopReason::EndTurn);
    let usage = result.outcome.usage.expect("usage view");
    assert_eq!(usage.input_tokens, 11);
    assert_eq!(usage.output_tokens, 22);
    assert_eq!(result.proof.tree_exit, TreeExit::Gone);
    assert_eq!(
        HubFake.call("last_binding", &[]).expect("last binding"),
        json!("fixture-fallback")
    );

    // 4. PermissionMode::Default routing.
    HubFake
        .call("script", &[json!("permission")])
        .expect("permission plan");
    let result = DevAgentsHub::run_once(
        hub.clone(),
        scripted.clone(),
        agentic_contract().with_permission_mode(Some(agents_hub_nshm::PermissionMode::Default)),
        TurnRequestView::new("permission".to_owned())
            .with_profile(Some(SessionProfileView::Agentic)),
        None,
    )
    .await
    .expect("run_once default permission");
    assert_eq!(result.outcome.stop.reason, StopReason::EndTurn);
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

    // 5. host_auth unavailable transition via turn refusal (always closes session).
    HubFake
        .call("script", &[json!("host-auth-unavailable")])
        .expect("host auth unavailable plan");
    let err = DevAgentsHub::run_once(
        hub.clone(),
        scripted.clone(),
        agentic_contract(),
        TurnRequestView::new("auth".to_owned()).with_profile(Some(SessionProfileView::Agentic)),
        None,
    )
    .await
    .expect_err("host auth unavailable");
    assert_eq!(err.code(), Some("HOST_AUTH_UNAVAILABLE"));
    let unavailable =
        DevAgentsHub::inspect_profile(hub.clone(), scripted, SessionProfileView::Agentic)
            .expect("inspect unavailable");
    assert_eq!(
        unavailable.host_auth,
        agents_hub_nshm::HostAuthStatus::Unavailable
    );

    DevAgentsHub::close(hub).await.expect("close hub");
    HubFake.install();
}

#[tokio::test]
async fn dev_hub_exposes_binding_session_helpers_and_handle_closed() {
    let _guard = TEST_LOCK.lock().await;
    HubFake.install();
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
    DevSession::close(session.clone())
        .await
        .expect("close fixture session");
    let error = DevSession::id(session.clone()).expect_err("disposed dev session id");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error =
        DevSession::capabilities(session.clone()).expect_err("disposed dev session capabilities");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));

    DevAgentsHub::close(hub.clone())
        .await
        .expect("close dev hub");
    let error = DevAgentsHub::discover(hub, None)
        .await
        .expect_err("disposed dev hub discover");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    HubFake.install();
}
