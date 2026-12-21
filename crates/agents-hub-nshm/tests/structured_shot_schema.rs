//! Pre-implementation acceptance tests for the StructuredShot NSHM contract.

use agents_hub::{
    CapabilitySupport as CoreCapabilitySupport, SessionProfile, StructuredShotSupport,
};
use agents_hub_nshm::{
    CapabilitySupport, SessionProfileView, StructuredShotSupportView, TurnRequestView,
};
use nsh_core::element::description::SetDescription;
use serde_json::{Value, json};

#[cfg(feature = "fixture")]
mod support;

fn declarations() -> SetDescription {
    SetDescription::of(&agents_hub_nshm::registry()).expect("agents-hub registry")
}

fn interface_fields<'a>(dts: &'a str, interface: &str) -> &'a str {
    let header = format!("export interface {interface} {{");
    let (_, body) = dts
        .split_once(&header)
        .unwrap_or_else(|| panic!("missing interface {interface}:\n{dts}"));
    let (fields, _) = body
        .split_once("\n}")
        .unwrap_or_else(|| panic!("unterminated interface {interface}:\n{dts}"));
    fields
}

#[test]
fn structured_shot_profile_and_support_views_use_the_new_names() {
    assert_eq!(
        SessionProfileView::from(SessionProfile::StructuredShot),
        SessionProfileView::StructuredShot
    );
    assert_eq!(
        SessionProfile::from(SessionProfileView::StructuredShot),
        SessionProfile::StructuredShot
    );
    let view: StructuredShotSupportView =
        StructuredShotSupport::all(CoreCapabilitySupport::Supported).into();
    assert_eq!(view.output_schema, CapabilitySupport::Supported);
    assert_eq!(
        nsh_core::element::to_json(&view).expect("serialize structured shot support view"),
        json!({"outputSchema": "supported"})
    );
}

#[test]
fn structured_shot_declarations_expose_only_the_new_contract() {
    let dts = declarations().declarations;
    assert!(
        dts.contains(
            "export type SessionProfileView = \"agentic\" | \"pure_reasoning\" | \"structured_shot\";"
        ),
        "missing StructuredShot profile union:\n{dts}"
    );
    assert!(
        dts.contains("export interface StructuredShotSupportView {"),
        "missing StructuredShotSupportView:\n{dts}"
    );
    let support_fields: Vec<_> = interface_fields(&dts, "StructuredShotSupportView")
        .lines()
        .map(str::trim)
        .filter(|line| line.ends_with(';'))
        .collect();
    assert_eq!(support_fields, ["outputSchema: CapabilitySupport;"]);
    for interface in ["ProfileBindingView", "ProbeView"] {
        assert!(
            interface_fields(&dts, interface)
                .contains("structuredShotSupport: StructuredShotSupportView;"),
            "missing structuredShotSupport field in {interface}:\n{dts}"
        );
    }
    assert!(
        dts.contains("structuredShotSupportFor(runtime: RuntimeView, profile: SessionProfileView): StructuredShotSupportView"),
        "missing structuredShotSupportFor method:\n{dts}"
    );
    let request = interface_fields(&dts, "TurnRequestView");
    assert!(
        request.contains("outputSchema?: unknown | null;"),
        "missing optional outputSchema field:\n{dts}"
    );
    assert!(
        request.contains("deadlineMs?: number | null;"),
        "missing optional deadlineMs field:\n{dts}"
    );
    for legacy in [
        "OneShotSupportView",
        "oneShotSupport",
        "oneShotSupportFor",
        "\"one_shot\"",
    ] {
        assert!(
            !dts.contains(legacy),
            "legacy StructuredShot declaration {legacy} remains:\n{dts}"
        );
    }
}

#[test]
fn structured_shot_turn_request_parses_an_optional_deadline() {
    for (deadline, expected) in [
        (None, None),
        (Some(Value::Null), None),
        (Some(json!(1_500)), Some(1_500)),
    ] {
        let mut request = json!({
            "profile": "structured_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"},
        });
        if let Some(deadline) = deadline {
            request["deadlineMs"] = deadline;
        }
        let parsed: TurnRequestView =
            nsh_core::element::from_json(&request).expect("parse structured shot request");
        assert_eq!(parsed.deadline_ms, expected);
        assert_eq!(
            parsed.output_schema,
            Some(json!({"type": "object"})),
            "request={request}"
        );
    }
    for invalid in [json!(-1), json!(1.5)] {
        let error = nsh_core::element::from_json::<TurnRequestView>(&json!({
            "profile": "structured_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"},
            "deadlineMs": invalid,
        }))
        .expect_err("invalid deadlineMs must fail");
        assert!(
            error.0.contains("deadlineMs"),
            "unexpected deadlineMs error: {}",
            error.0
        );
    }
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn structured_shot_turn_request_enforces_deadline_bounds() {
    use agents_hub_nshm::{AgentsHub, ContractView, OpenOptions, Session, TurnRequestView};
    use nsh_core::element::Instance;

    use support::{JsonTestHost, noop_frame_callback};

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let hub = Instance::new(hub);
    let view = AgentsHub::discover(hub.clone()).await.expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let session = AgentsHub::open_session(
        hub.clone(),
        runtime,
        ContractView {
            profile: "structured_shot".to_owned(),
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    .expect("structured shot session");
    let session = Instance::new(session);
    let host = JsonTestHost::new();
    let request = |deadline_ms| TurnRequestView {
        profile: "structured_shot".to_owned(),
        consent: None,
        prompt: "task".to_owned(),
        output_schema: Some(json!({"type": "object"})),
        deadline_ms: Some(deadline_ms),
    };

    for deadline_ms in [0, 3_600_001] {
        let error = Session::turn(
            session.clone(),
            request(deadline_ms),
            noop_frame_callback(&host),
        )
        .await
        .expect_err("out-of-range structured shot deadline");
        assert_eq!(
            error.code(),
            Some("INVALID_INPUT"),
            "deadlineMs={deadline_ms}: {error:?}"
        );
    }
    for deadline_ms in [1, 3_600_000] {
        let outcome = Session::turn(
            session.clone(),
            request(deadline_ms),
            noop_frame_callback(&host),
        )
        .await
        .expect("inclusive structured shot deadline endpoint");
        assert_eq!(outcome.stop.reason, "end_turn", "deadlineMs={deadline_ms}");
    }

    Session::close(session).await.expect("close session");
    AgentsHub::close(hub).await.expect("close hub");
}
