use std::path::PathBuf;

use agents_hub_dev::{DevAgentsHub, DevSession, HubFake};
use agents_hub_nshm::{
    ContractView, DestinationView, DiscoveryView, RuntimeView, SessionProfileView, TurnRequestView,
};
use nsh_core::element::Instance;
use nsh_core::fake::Fake;
use serde_json::json;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn agentic_contract() -> ContractView {
    ContractView {
        profile: SessionProfileView::Agentic,
        permission_mode: None,
        cwd: None,
        timeout_ms: None,
        model: None,
        resume: None,
        mcp_servers: None,
    }
}

fn pure_reasoning_contract() -> ContractView {
    ContractView {
        profile: SessionProfileView::PureReasoning,
        ..agentic_contract()
    }
}

fn structured_shot_contract(timeout_ms: u64) -> ContractView {
    ContractView {
        profile: SessionProfileView::StructuredShot,
        timeout_ms: Some(timeout_ms),
        ..agentic_contract()
    }
}

fn pure_reasoning_request() -> TurnRequestView {
    TurnRequestView {
        profile: Some(SessionProfileView::PureReasoning),
        consent: Some(DestinationView {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "fixture".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        }),
        prompt: r#"{"ok":true}"#.to_owned(),
        output_schema: None,
    }
}

fn structured_shot_request() -> TurnRequestView {
    TurnRequestView {
        profile: Some(SessionProfileView::StructuredShot),
        consent: None,
        prompt: "{}".to_owned(),
        output_schema: Some(json!({"type": "object"})),
    }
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
    let discovery = DevAgentsHub::discover(hub.clone()).await.expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");

    let adaptation = discovery
        .adaptations
        .iter()
        .find(|adaptation| adaptation.entry == "fixture-scripted")
        .expect("scripted adaptation");
    assert!(adaptation.catalog_available);
    assert_eq!(adaptation.catalog_source.as_deref(), Some("fixture"));
    assert_eq!(adaptation.supported_profiles.len(), 3);

    let probed =
        DevAgentsHub::probe_for(hub.clone(), scripted.clone(), SessionProfileView::Agentic)
            .await
            .expect("probe scripted runtime");
    assert_eq!(probed.runtime.entry, "fixture-scripted");
    assert_eq!(probed.driver, "acp");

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
    assert_eq!(catalog.source, "fixture");
    assert_eq!(catalog.providers[0].id, "fixture");
    assert_eq!(catalog.providers[0].models[0].model_id, "fixture-model");

    let forged = RuntimeView {
        handle: "rt_00000000000000000000000000000000".to_owned(),
        entry: "fixture-scripted".to_owned(),
    };
    let error = DevAgentsHub::list_models(hub.clone(), forged)
        .await
        .err()
        .expect("forged fixture handle must not bypass validation");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));

    let mut invalid = agentic_contract();
    invalid.resume = Some("bad token".to_owned());
    let error = DevAgentsHub::open_session(hub.clone(), scripted.clone(), invalid)
        .await
        .err()
        .expect("invalid resume");
    assert_eq!(error.code(), Some("INVALID_INPUT"));

    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, agentic_contract())
            .await
            .expect("open fixture session"),
    );
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView {
            profile: Some(SessionProfileView::Agentic),
            consent: None,
            prompt: "events".to_owned(),
            output_schema: None,
        },
        None,
    )
    .await
    .expect("run fixture turn");
    assert_eq!(outcome.stop.reason, "end_turn");
    let proof = DevSession::close(session)
        .await
        .expect("close fixture session");
    assert_eq!(proof.class, "reclaimed");
    DevAgentsHub::close(hub).await.expect("close dev hub");
    HubFake.install();
}

#[tokio::test]
async fn structured_shot_without_a_plan_returns_unsupported() {
    let _guard = TEST_LOCK.lock().await;
    HubFake.install();
    let hub = Instance::new(DevAgentsHub::open(None).await.expect("open dev hub"));
    let discovery = DevAgentsHub::discover(hub.clone()).await.expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, structured_shot_contract(100))
            .await
            .expect("open structured shot session"),
    );
    let error = DevSession::turn(session.clone(), structured_shot_request(), None)
        .await
        .err()
        .expect("missing script plan refusal");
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
    let discovery = DevAgentsHub::discover(hub.clone()).await.expect("discover");
    let scripted = runtime(&discovery, "fixture-scripted");
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), scripted, structured_shot_contract(20))
            .await
            .expect("open structured shot session"),
    );
    let error = DevSession::turn(session.clone(), structured_shot_request(), None)
        .await
        .err()
        .expect("structured shot timeout");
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
    let discovery = DevAgentsHub::discover(hub.clone()).await.expect("discover");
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
    assert_eq!(adaptation.status.as_str(), "unadapted");
    assert_eq!(adaptation.reason.as_str(), "not_installed");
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
            let discovery = DevAgentsHub::discover(hub.clone()).await.expect("discover");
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
            assert_eq!(proof.class, "reclaimed");
            let outcome = turn.await.expect("turn task").expect("turn settles");
            assert_eq!(outcome.stop.reason, "end_turn");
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
    let discovery = DevAgentsHub::discover(hub.clone()).await.expect("discover");
    let latency = runtime(&discovery, "fixture-latency-process");
    let session = Instance::new(
        DevAgentsHub::open_session(hub.clone(), latency, agentic_contract())
            .await
            .expect("open latency session"),
    );
    DevSession::begin_latency_turn(session.clone()).expect("begin latency");
    let outcome = DevSession::turn(
        session.clone(),
        TurnRequestView {
            profile: Some(SessionProfileView::Agentic),
            consent: None,
            prompt: r#"{"frames":2}"#.to_owned(),
            output_schema: None,
        },
        None,
    )
    .await
    .expect("latency turn");
    assert_eq!(outcome.stop.reason, "end_turn");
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
