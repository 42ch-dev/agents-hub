//! Structured refusal diagnostics contract tests.

use std::error::Error;

use agents_hub::{
    DiagnosticContext, FailureStage, Refusal, Refused, SessionProfile, Transport,
    TrustFailureReason, VerifiedRuntime,
};

#[test]
fn failure_stage_all_literals_round_trip_and_display() {
    let expected = [
        (FailureStage::Discovery, "discovery"),
        (FailureStage::Trust, "trust"),
        (FailureStage::Spawn, "spawn"),
        (FailureStage::Startup, "startup"),
        (FailureStage::Initialize, "initialize"),
        (FailureStage::SessionNew, "session_new"),
        (FailureStage::AuthCheck, "auth_check"),
        (FailureStage::PreludeSeal, "prelude_seal"),
        (FailureStage::PromptDispatch, "prompt_dispatch"),
        (FailureStage::Stream, "stream"),
        (FailureStage::Approval, "approval"),
        (FailureStage::Cancel, "cancel"),
        (FailureStage::Reclaim, "reclaim"),
        (FailureStage::Catalog, "catalog"),
    ];
    assert_eq!(FailureStage::ALL.len(), 14);
    assert_eq!(FailureStage::ALL.len(), expected.len());
    for (index, (stage, literal)) in expected.iter().enumerate() {
        assert_eq!(FailureStage::ALL[index], *stage);
        assert_eq!(stage.as_str(), *literal);
        assert_eq!(stage.to_string(), *literal);
        let json = serde_json::to_string(stage).expect("serialize stage");
        assert_eq!(json, format!("\"{literal}\""));
        let decoded: FailureStage = serde_json::from_str(&json).expect("deserialize stage");
        assert_eq!(decoded, *stage);
    }
}

#[test]
fn diagnostic_context_serializes_and_displays_only_sanitized_fields() {
    let context = DiagnosticContext::new(FailureStage::Startup)
        .with_exit_code(127)
        .with_protocol_code(-32603);
    assert_eq!(context.stage, FailureStage::Startup);
    assert_eq!(context.exit_code, Some(127));
    assert_eq!(context.protocol_code, Some(-32603));
    assert_eq!(
        context.to_string(),
        "stage=startup, exit_code=127, protocol_code=-32603"
    );
    let json = serde_json::to_value(context).expect("serialize context");
    assert_eq!(
        json,
        serde_json::json!({
            "stage": "startup",
            "exit_code": 127,
            "protocol_code": -32603
        })
    );
    let decoded: DiagnosticContext = serde_json::from_value(json).expect("deserialize context");
    assert_eq!(decoded, context);
    let minimal = DiagnosticContext::new(FailureStage::Trust);
    assert_eq!(minimal.to_string(), "stage=trust");
    let decoded: DiagnosticContext =
        serde_json::from_value(serde_json::json!({"stage": "trust"})).expect("minimal context");
    assert_eq!(decoded, minimal);
}

#[test]
fn refused_diagnostic_display_and_debug_never_leak_secret_cause_text() {
    let forbidden = [
        "/private/secret-token.json",
        "API_KEY=fixture-value",
        "--argv-secret",
        "raw stderr sentinel",
        "peer text sentinel",
    ];
    let cause = std::io::Error::other(forbidden.join(" "));
    let refused = Refused {
        code: Refusal::SpawnFailed,
        message: "fixture failure".to_owned(),
        source: Some(Box::new(cause)),
        prompt_dispatched: false,
    }
    .with_diagnostic(
        DiagnosticContext::new(FailureStage::Spawn)
            .with_exit_code(9)
            .with_protocol_code(-32000),
    );
    assert_eq!(refused.stage(), Some(FailureStage::Spawn));
    assert_eq!(refused.exit_code(), Some(9));
    assert_eq!(refused.protocol_code(), Some(-32000));
    assert_eq!(refused.diagnostic(), refused.diagnostic());
    let display = refused.to_string();
    let debug = format!("{refused:?}");
    let context_debug = format!("{:?}", refused.diagnostic().expect("diagnostic"));
    for leaked in forbidden {
        assert!(!display.contains(leaked), "Display leaked {leaked}");
        assert!(!debug.contains(leaked), "Debug leaked {leaked}");
        assert!(
            !context_debug.contains(leaked),
            "context Debug leaked {leaked}"
        );
    }
    assert!(display.starts_with("SPAWN_FAILED: "));
    assert!(debug.contains("FailureStage::Spawn") || debug.contains("Spawn"));
    assert!(refused.diagnostic().is_some());
    let chained = refused.source().expect("sanitized wrapper present");
    assert_eq!(
        chained.to_string(),
        "diagnostic: stage=spawn, exit_code=9, protocol_code=-32000"
    );
    let original = chained
        .source()
        .expect("original cause chained under wrapper");
    assert!(original.to_string().contains("/private/secret-token.json"));
}

#[test]
fn refused_diagnostic_context_survives_wrapping_and_chains_existing_sources() {
    let inner = Refused::from(Refusal::ProtocolError)
        .with_stage(FailureStage::Initialize)
        .with_protocol_code(-32603);
    let wrapped = Refused {
        code: Refusal::ReclaimUnverified,
        message: "reclaim failed".to_owned(),
        source: Some(Box::new(inner)),
        prompt_dispatched: true,
    };
    assert_eq!(wrapped.stage(), Some(FailureStage::Initialize));
    assert_eq!(wrapped.protocol_code(), Some(-32603));
    let source = wrapped.source().expect("inner refusal chained");
    let inner_refused = source
        .downcast_ref::<Refused>()
        .expect("source stays the inner Refused");
    assert_eq!(inner_refused.code, Refusal::ProtocolError);
    assert_eq!(inner_refused.stage(), Some(FailureStage::Initialize));

    let overwritten =
        wrapped.with_diagnostic(DiagnosticContext::new(FailureStage::Reclaim).with_exit_code(137));
    assert_eq!(overwritten.stage(), Some(FailureStage::Reclaim));
    assert_eq!(overwritten.exit_code(), Some(137));
    assert_eq!(overwritten.protocol_code(), Some(-32603));
    assert!(overwritten.prompt_dispatched);
    let wrapper = overwritten.source().expect("sanitized wrapper");
    let inner_refused = wrapper
        .source()
        .expect("inner refusal chained under wrapper")
        .downcast_ref::<Refused>()
        .expect("wrapping keeps inner Refused as wrapper source");
    assert_eq!(inner_refused.code, Refusal::ProtocolError);

    let rebuilt = overwritten
        .with_stage(FailureStage::Reclaim)
        .with_protocol_code(-32000);
    assert_eq!(rebuilt.stage(), Some(FailureStage::Reclaim));
    assert_eq!(rebuilt.exit_code(), Some(137));
    assert_eq!(rebuilt.protocol_code(), Some(-32000));
    let wrapper = rebuilt.source().expect("sanitized wrapper");
    assert!(
        wrapper
            .source()
            .expect("inner refusal")
            .downcast_ref::<Refused>()
            .is_some()
    );
}

#[test]
fn diagnostic_trust_refusal_carries_trust_stage_without_leaking_path() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path().join("not-executable");
    std::fs::write(&path, b"#!/bin/sh\n").expect("write fixture");
    let error = VerifiedRuntime::verify(
        "fixture".to_owned(),
        vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )],
        None,
        &path,
    )
    .expect_err("non-executable fixture is refused");
    assert_eq!(error.code, Refusal::UntrustedFile);
    assert_eq!(error.stage(), Some(FailureStage::Trust));
    let wrapper = error.source().expect("diagnostic wrapper");
    assert_eq!(
        wrapper
            .source()
            .and_then(|source| source.downcast_ref::<TrustFailureReason>()),
        Some(&TrustFailureReason::NotExecutable)
    );
    let rendered = format!("{error} / {error:?}");
    assert!(!rendered.contains(&directory.path().to_string_lossy().to_string()));
}

#[tokio::test]
async fn diagnostic_catalog_refusal_carries_catalog_stage() {
    let hub = agents_hub::AgentsHub::new();
    let directory = tempfile::tempdir().expect("fixture directory");
    let path = directory.path().join("fixture");
    std::fs::write(&path, b"#!/bin/sh\n").expect("write fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("fixture permissions");
    }
    let runtime = VerifiedRuntime::verify(
        "fixture".to_owned(),
        vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )],
        None,
        &path,
    )
    .expect("verify fixture");
    let handle = hub.registry().issue(runtime);
    let error = hub
        .list_models(&handle)
        .await
        .expect_err("unbound catalog refused");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(error.stage(), Some(FailureStage::Catalog));
    let _ = directory.keep();
}

#[test]
fn code_builders_preserve_real_stages_and_never_fabricate_startup() {
    let staged = Refused::from(Refusal::Timeout)
        .with_stage(FailureStage::Initialize)
        .with_exit_code(17)
        .with_protocol_code(-32000);
    assert_eq!(staged.stage(), Some(FailureStage::Initialize));
    assert_eq!(staged.exit_code(), Some(17));
    assert_eq!(staged.protocol_code(), Some(-32000));

    let spawn = Refused::from(Refusal::SpawnFailed)
        .with_exit_code(127)
        .with_stage(FailureStage::Spawn)
        .with_protocol_code(-32001);
    assert_eq!(spawn.stage(), Some(FailureStage::Spawn));
    assert_eq!(spawn.exit_code(), Some(127));
    assert_eq!(spawn.protocol_code(), Some(-32001));

    let no_stage = Refused::from(Refusal::Timeout)
        .with_exit_code(1)
        .with_protocol_code(-32002);
    assert_eq!(no_stage.stage(), None, "codes must not fabricate Startup");
    assert_eq!(no_stage.exit_code(), Some(1));
    assert_eq!(no_stage.protocol_code(), Some(-32002));
    assert!(no_stage.diagnostic().is_none());
}

#[test]
fn exported_sanitizer_redacts_compact_json_quoted_basic_and_bidi() {
    let raw = r#"{"code":429,"api_key":"secret-value","authorization":"Bearer abc123"}"#;
    let sanitized = agents_hub::sanitize_untrusted_detail(raw).unwrap_or_default();
    assert!(!sanitized.contains("secret-value"));
    assert!(!sanitized.contains("abc123"));
    let prefixed = format!("failed {raw}");
    let sanitized = agents_hub::sanitize_untrusted_detail(&prefixed).expect("prefix remains");
    assert!(sanitized.contains("[redacted]"));
    assert!(!sanitized.contains("secret-value"));
    assert!(!sanitized.contains("abc123"));
    let basic = agents_hub::sanitize_untrusted_detail("Authorization:\"Basic dXNlcjpwYXNz\"")
        .unwrap_or_default();
    assert!(!basic.contains("dXNlcjpwYXNz"));
    let bidi = agents_hub::sanitize_untrusted_detail("failed \u{2066}opaque\u{2069} \u{061C}tail")
        .expect("non-sensitive prefix remains");
    assert!(!bidi.contains('\u{2066}'));
    assert!(!bidi.contains('\u{2069}'));
    assert!(!bidi.contains('\u{061C}'));

    let curly_double = agents_hub::sanitize_untrusted_detail(
        "Authorization:\u{201c}Basic secret-token\u{201d} retryable",
    )
    .expect("trailing text after closing curly double quote must remain");
    assert!(!curly_double.contains("secret-token"), "{curly_double:?}");
    assert!(curly_double.contains("retryable"), "{curly_double:?}");

    let curly_single = agents_hub::sanitize_untrusted_detail(
        "Authorization:\u{2018}Bearer secret-token\u{2019} retryable",
    )
    .expect("trailing text after closing curly single quote must remain");
    assert!(!curly_single.contains("secret-token"), "{curly_single:?}");
    assert!(curly_single.contains("retryable"), "{curly_single:?}");
}
