//! Pre-implementation acceptance tests for the StructuredShot NSHM contract.

use agents_hub::{CapabilitySupport as CoreCapabilitySupport, SessionProfile, StructuredShotSupport};
use agents_hub_nshm::{CapabilitySupport, SessionProfileView, StructuredShotSupportView, TurnRequestView};
use nsh_core::element::description::SetDescription;
use serde_json::{Value, json};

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
            interface_fields(&dts, interface).contains("structuredShotSupport: StructuredShotSupportView;"),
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
