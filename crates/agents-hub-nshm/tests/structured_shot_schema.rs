//! Pre-implementation acceptance tests for the StructuredShot NSHM contract.

use agents_hub::{
    CapabilitySupport as CoreCapabilitySupport, SessionProfile, StructuredShotSupport,
};
use agents_hub_nshm::{
    CapabilitySupport, SessionProfileView, StructuredShotSupportView, TurnRequestView,
};
use nsh_core::element::description::SetDescription;
use serde_json::json;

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
        dts.contains(
            "inspectProfile(runtime: RuntimeView, profile: SessionProfileView): ProfileBindingView"
        ),
        "missing inspectProfile method:\n{dts}"
    );
    let request = interface_fields(&dts, "TurnRequestView");
    assert!(
        request.contains("outputSchema?: unknown | null;"),
        "missing optional outputSchema field:\n{dts}"
    );
    assert!(
        !request.contains("deadlineMs"),
        "request-level deadlineMs must be removed:\n{dts}"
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
fn structured_shot_turn_request_accepts_optional_instructions() {
    let request: TurnRequestView = nsh_core::element::from_json(&json!({
        "profile": "structured_shot",
        "prompt": "task",
        "outputSchema": {"type": "object"},
        "instructions": "caller @ instruction"
    }))
    .expect("structured-shot request with instructions");
    assert_eq!(
        request.instructions.as_deref(),
        Some("caller @ instruction")
    );
    let without: TurnRequestView = nsh_core::element::from_json(&json!({
        "profile": "structured_shot",
        "prompt": "task",
        "outputSchema": {"type": "object"}
    }))
    .expect("structured-shot request without instructions");
    assert_eq!(without.instructions, None);
    let dts = declarations().declarations;
    assert!(
        interface_fields(&dts, "TurnRequestView").contains("instructions?: string | null;"),
        "missing optional instructions field:\n{dts}"
    );
}

#[test]
fn structured_shot_turn_request_rejects_the_removed_deadline_field() {
    for invalid in [json!(null), json!(1_500), json!(0), json!(-1), json!(1.5)] {
        let error = nsh_core::element::from_json::<TurnRequestView>(&json!({
            "profile": "structured_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"},
            "deadlineMs": invalid,
        }))
        .expect_err("removed deadlineMs must fail");
        assert!(
            error.0.contains("deadlineMs"),
            "unexpected deadlineMs error: {}",
            error.0
        );
    }
}
