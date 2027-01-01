use agents_hub_dev::DevAgentsHub;
use agents_hub_nshm::{AgentsHub, FailureStage, RefusalDiagnosticProbe};
use nsh_core::element::from_json;
use serde_json::json;

fn diagnostic_probe() -> RefusalDiagnosticProbe {
    from_json(&json!({
        "code": "DESCENDANTS_ALIVE",
        "stage": "reclaim",
        "exitCode": 23,
        "protocolCode": -32001
    }))
    .expect("diagnostic probe")
}

#[test]
fn dev_hub_forwards_refusal_diagnostics_like_agents_hub() {
    let probe = diagnostic_probe();
    assert_eq!(
        DevAgentsHub::refusal_stage(probe.clone()),
        Some(FailureStage::Reclaim)
    );
    assert_eq!(
        DevAgentsHub::refusal_stage(probe.clone()),
        AgentsHub::refusal_stage(probe.clone())
    );
    assert_eq!(DevAgentsHub::refusal_exit_code(probe.clone()), Some(23));
    assert_eq!(
        DevAgentsHub::refusal_exit_code(probe.clone()),
        AgentsHub::refusal_exit_code(probe.clone())
    );
    assert_eq!(
        DevAgentsHub::refusal_protocol_code(probe.clone()),
        Some(-32001)
    );
    assert_eq!(
        DevAgentsHub::refusal_protocol_code(probe.clone()),
        AgentsHub::refusal_protocol_code(probe.clone())
    );
}

#[test]
fn dev_hub_validates_output_schema_like_agents_hub() {
    let invalid = json!({
        "type": "object",
        "properties": {"a": {"$ref": "#/x"}},
        "required": ["a"],
        "additionalProperties": false
    });
    let error = DevAgentsHub::validate_output_schema(invalid.clone())
        .expect_err("invalid schema must be rejected");
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    assert!(AgentsHub::validate_output_schema(invalid).is_err());

    let valid = json!({
        "type": "object",
        "properties": {"a": {"type": "string"}},
        "required": ["a"],
        "additionalProperties": false
    });
    DevAgentsHub::validate_output_schema(valid.clone()).expect("valid schema");
    assert!(AgentsHub::validate_output_schema(valid).is_ok());
}
