//! Public contract tests for the kernel foundation types.

use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "all-drivers")]
use agents_hub::AgentsHub;
use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalOption, ApprovalRequest, Attestation,
    Capabilities, CatalogSource, ContentBlock, Destination, Driver, DriverId, FrameSink, McpServer,
    McpTransport, ModelCatalog, ModelInfo, ModelSelection, PermissionMode, ProbeReport,
    ProviderInfo, PureReasoning, ReclaimProof, RecoveryClass, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, SandboxPolicy, Sdk, Session, SessionHandle, SessionOptions, SessionProfile,
    SessionSeal, StructuredShotTask, ToolCallStatus, Transport, TurnFrame, TurnOutcome,
    TurnRequest, Usage, UsageFrame, readonly_reason, validate_mcp_server,
};
use serde_json::json;

fn destination() -> Destination {
    Destination::new(
        "fixture".to_owned(),
        "fixture-model".to_owned(),
        "responses".to_owned(),
        "https://fixture.invalid/v1".to_owned(),
    )
}

#[test]
fn every_refusal_round_trips_through_wire_and_json() {
    assert_eq!(Refusal::ALL.len(), 29);
    assert_eq!(
        Refusal::parse("PROTOCOL_ERROR"),
        Some(Refusal::ProtocolError)
    );
    assert_eq!(
        Refusal::ProtocolError.to_string(),
        "harness broke its protocol or ended unexpectedly",
    );
    for code in Refusal::ALL {
        assert_eq!(
            Refusal::parse(code.as_str()),
            Some(*code),
            "{}",
            code.as_str()
        );
        let encoded = serde_json::to_string(code).expect("serialize refusal");
        assert_eq!(encoded, format!("\"{}\"", code.as_str()));
        let decoded: Refusal = serde_json::from_str(&encoded).expect("deserialize refusal");
        assert_eq!(decoded, *code);
    }
    assert_eq!(Refusal::parse("not_installed"), None);
    assert_eq!(Refusal::parse(""), None);
}

#[test]
fn refusal_display_starts_with_its_code_and_keeps_its_source() {
    let source = std::io::Error::other("fixture detail");
    let refused = Refused {
        code: Refusal::Internal,
        message: "fixture failure".into(),
        source: Some(Box::new(source)),
        prompt_dispatched: false,
    };
    assert!(refused.to_string().starts_with("INTERNAL: "));
    assert!(refused.source().is_some());
    assert!(!refused.prompt_dispatched);
    let dispatched = Refused::new(Refusal::InvalidInput, "bad").with_prompt_dispatched(true);
    assert_eq!(dispatched.code, Refusal::InvalidInput);
    assert!(dispatched.prompt_dispatched);
    assert!(!Refused::from(Refusal::Timeout).prompt_dispatched);
}

#[test]
fn narrow_never_raises_a_declared_capability() {
    let declared = Capabilities {
        streaming: true,
        cancel: false,
        permission_policy: true,
        mcp_injection: false,
        resume: true,
    };
    let observed = Capabilities {
        streaming: false,
        cancel: true,
        permission_policy: false,
        mcp_injection: true,
        resume: true,
    };
    let negotiated = declared.narrow(observed);
    assert_eq!(
        negotiated,
        Capabilities {
            streaming: false,
            cancel: false,
            permission_policy: false,
            mcp_injection: false,
            resume: true,
        }
    );
    assert_eq!(
        declared.narrow(Capabilities::default()),
        Capabilities::default()
    );

    let fields = |value: Capabilities| {
        [
            value.streaming,
            value.cancel,
            value.permission_policy,
            value.mcp_injection,
            value.resume,
        ]
    };
    for (before, after) in fields(declared).into_iter().zip(fields(negotiated)) {
        assert!(!after || before, "narrow raised {before} to {after}");
    }
    assert_eq!(
        Capabilities::NAMES,
        [
            "streaming",
            "cancel",
            "permission_policy",
            "mcp_injection",
            "resume",
        ]
    );
}

#[test]
fn capabilities_cover_every_required_field_independently() {
    let all = Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        mcp_injection: true,
        resume: true,
    };
    let required_fields = [
        Capabilities {
            streaming: true,
            ..Capabilities::default()
        },
        Capabilities {
            cancel: true,
            ..Capabilities::default()
        },
        Capabilities {
            permission_policy: true,
            ..Capabilities::default()
        },
        Capabilities {
            mcp_injection: true,
            ..Capabilities::default()
        },
        Capabilities {
            resume: true,
            ..Capabilities::default()
        },
    ];
    assert_eq!(required_fields.len(), Capabilities::NAMES.len());
    assert!(all.covers(all));
    assert!(all.covers(Capabilities::default()));
    assert!(!Capabilities::default().covers(all));
    for (required, name) in required_fields.into_iter().zip(Capabilities::NAMES) {
        assert!(all.covers(required), "{name}");
        for (index, field) in Capabilities::NAMES.iter().enumerate() {
            let mut available = all;
            match index {
                0 => available.streaming = false,
                1 => available.cancel = false,
                2 => available.permission_policy = false,
                3 => available.mcp_injection = false,
                4 => available.resume = false,
                _ => unreachable!(),
            }
            assert_eq!(
                available.covers(required),
                field != name,
                "{field} / {name}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn runtime_trust_pins_canonical_registration_retargeting_and_changed_identity() {
    use agents_hub::{ProfileBinding, VerifiedRuntime};
    use std::os::unix::fs::{PermissionsExt, symlink};

    let root = tempfile::tempdir().expect("temporary directory");
    let first = root.path().join("first");
    let second = root.path().join("second");
    for (path, body) in [
        (&first, "#!/bin/sh\nexit 0\n"),
        (&second, "#!/bin/sh\nexit 1\n"),
    ] {
        std::fs::write(path, body).expect("write executable");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("executable mode");
    }
    let link = root.path().join("runtime");
    symlink(&first, &link).expect("runtime symlink");
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(
        VerifiedRuntime::verify(
            "fixture".to_owned(),
            vec![ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Rpc {
                    protocol: "fixture".to_owned(),
                    args: vec![],
                },
            )],
            None,
            &link,
        )
        .expect("verify symlink"),
    );
    let runtime = registry.resolve(&handle).expect("registered runtime");
    assert_eq!(
        runtime.canonical,
        std::fs::canonicalize(&first).expect("canonical target")
    );
    registry.revalidate(&handle).expect("unchanged runtime");
    std::fs::remove_file(&link).expect("remove symlink");
    symlink(&second, &link).expect("retarget symlink");
    registry
        .revalidate(&handle)
        .expect("registered canonical path is unchanged");
    std::fs::remove_file(&link).expect("remove retargeted symlink");
    symlink(&first, &link).expect("restore symlink");
    std::fs::write(&first, "#!/bin/sh\nexit 22\n").expect("replace executable contents");
    assert_eq!(
        registry
            .revalidate(&handle)
            .expect_err("changed file identity")
            .code,
        Refusal::UntrustedFile
    );
}

#[test]
fn destination_readability_checks_blank_fields_and_url_shape() {
    let valid = destination();
    assert!(!valid.has_blank_field());
    assert!(valid.is_readable());
    for (field, value) in [
        ("provider", " \t"),
        ("model_id", ""),
        ("api", "\n"),
        ("base_url", "  "),
    ] {
        let mut changed = valid.clone();
        match field {
            "provider" => changed.provider = value.into(),
            "model_id" => changed.model_id = value.into(),
            "api" => changed.api = value.into(),
            "base_url" => changed.base_url = value.into(),
            _ => unreachable!(),
        }
        assert!(changed.has_blank_field(), "{field}");
        assert!(!changed.is_readable(), "{field}");
    }
    for base_url in ["fixture.invalid/v1", "://host", "https:///v1", "https://"] {
        let changed = valid.clone().with_base_url(base_url.to_owned());
        assert!(!changed.is_readable(), "{base_url}");
    }
    assert!(
        valid
            .with_base_url(" https://fixture.invalid ".to_owned())
            .is_readable()
    );
}

#[test]
fn prelude_checks_each_field_in_fail_closed_order() {
    let consent = destination();
    let seal = || SessionSeal {
        system_prompt_len: Some(0),
        tools_len: Some(0),
        message_count: Some(0),
        model: Some(consent.clone()),
    };
    let valid = || Attestation {
        session: Some(seal()),
        models: Some(vec![consent.clone()]),
    };
    valid()
        .check_prelude(&consent)
        .expect("complete attestation passes");

    let blank_consent = consent.clone().with_provider(" \t".to_owned());
    assert_eq!(
        Attestation {
            session: None,
            models: None
        }
        .check_prelude(&blank_consent)
        .unwrap_err()
        .code,
        Refusal::ConsentMissing,
    );
    assert_eq!(
        Attestation {
            session: None,
            models: None
        }
        .check_prelude(&consent)
        .unwrap_err()
        .code,
        Refusal::PreludeStateMissing,
    );
    for (field, missing, non_empty, expected) in [
        (
            "system_prompt",
            SessionSeal {
                system_prompt_len: None,
                ..seal()
            },
            SessionSeal {
                system_prompt_len: Some(1),
                ..seal()
            },
            Refusal::SealSystemPromptNotEmpty,
        ),
        (
            "tools",
            SessionSeal {
                tools_len: None,
                ..seal()
            },
            SessionSeal {
                tools_len: Some(1),
                ..seal()
            },
            Refusal::SealToolsNotEmpty,
        ),
        (
            "history",
            SessionSeal {
                message_count: None,
                ..seal()
            },
            SessionSeal {
                message_count: Some(1),
                ..seal()
            },
            Refusal::SealHistoryNotEmpty,
        ),
    ] {
        for session in [missing, non_empty] {
            let attestation = Attestation {
                session: Some(session),
                models: Some(vec![consent.clone()]),
            };
            assert_eq!(
                attestation.check_prelude(&consent).unwrap_err().code,
                expected,
                "{field}"
            );
        }
    }
    for model in [
        None,
        Some(consent.clone().with_base_url("not-a-url".to_owned())),
    ] {
        let attestation = Attestation {
            session: Some(SessionSeal { model, ..seal() }),
            models: Some(vec![consent.clone()]),
        };
        assert_eq!(
            attestation.check_prelude(&consent).unwrap_err().code,
            Refusal::PreludeModelUnreadable
        );
    }
    for models in [
        None,
        Some(vec![]),
        Some(vec![consent.clone(), consent.clone()]),
        Some(vec![consent.clone().with_api("different".to_owned())]),
    ] {
        let attestation = Attestation {
            session: Some(seal()),
            models,
        };
        assert_eq!(
            attestation.check_prelude(&consent).unwrap_err().code,
            Refusal::PreludeModelListNotPinned
        );
    }
    for model in [
        consent.clone().with_provider("other".to_owned()),
        consent.clone().with_model_id("other".to_owned()),
    ] {
        let attestation = Attestation {
            session: Some(SessionSeal {
                model: Some(model.clone()),
                ..seal()
            }),
            models: Some(vec![model]),
        };
        assert_eq!(
            attestation.check_prelude(&consent).unwrap_err().code,
            Refusal::DestinationChanged
        );
    }
    for model in [
        consent.clone().with_api("other".to_owned()),
        consent
            .clone()
            .with_base_url("https://other.invalid/v1".to_owned()),
    ] {
        let attestation = Attestation {
            session: Some(SessionSeal {
                model: Some(model.clone()),
                ..seal()
            }),
            models: Some(vec![model]),
        };
        assert_eq!(
            attestation.check_prelude(&consent).unwrap_err().code,
            Refusal::UpstreamChanged
        );
    }

    let first_failure = Attestation {
        session: Some(SessionSeal {
            system_prompt_len: None,
            tools_len: None,
            message_count: None,
            model: None,
        }),
        models: None,
    };
    assert_eq!(
        first_failure.check_prelude(&consent).unwrap_err().code,
        Refusal::SealSystemPromptNotEmpty
    );
}

#[test]
fn pure_reasoning_validates_consent_and_accepts_plain_text_prompt() {
    for field in ["provider", "model_id", "api", "base_url"] {
        for blank in ["", " \t"] {
            let mut incomplete = destination();
            match field {
                "provider" => incomplete.provider = blank.into(),
                "model_id" => incomplete.model_id = blank.into(),
                "api" => incomplete.api = blank.into(),
                "base_url" => incomplete.base_url = blank.into(),
                _ => unreachable!(),
            }
            assert_eq!(
                PureReasoning::new(incomplete, "{}".into(), json!({}))
                    .unwrap_err()
                    .code,
                Refusal::ConsentMissing,
                "{field}",
            );
        }
    }
    for prompt in ["", " \t\n"] {
        assert_eq!(
            PureReasoning::new(destination(), prompt.into(), json!({}))
                .unwrap_err()
                .code,
            Refusal::InvalidInput,
        );
    }
    for prompt in ["plain text prompt", "@mention", "[]", "{} {}"] {
        let turn = PureReasoning::new(destination(), prompt.into(), json!({}))
            .expect("non-empty prompt accepted");
        assert_eq!(turn.prompt, prompt);
    }
    let turn = PureReasoning::new(
        destination(),
        "{\"question\":\"why\"}".into(),
        json!({
            "type": "object"
        }),
    )
    .expect("valid reasoning turn");
    assert_eq!(turn.prompt, "{\"question\":\"why\"}");
    assert_eq!(
        PureReasoning::required_capabilities(),
        Capabilities {
            streaming: true,
            ..Capabilities::default()
        }
    );
}

#[test]
fn sandbox_policy_defaults_to_host_default_and_round_trips() {
    assert_eq!(SandboxPolicy::default(), SandboxPolicy::HostDefault);
    for (policy, literal) in [
        (SandboxPolicy::HostDefault, "host_default"),
        (SandboxPolicy::ReadOnly, "read_only"),
        (SandboxPolicy::WorkspaceWrite, "workspace_write"),
        (SandboxPolicy::FullAccess, "full_access"),
    ] {
        let encoded = serde_json::to_string(&policy).expect("serialize sandbox policy");
        assert_eq!(encoded, format!("\"{literal}\""));
        assert_eq!(
            serde_json::from_str::<SandboxPolicy>(&encoded).expect("parse sandbox policy"),
            policy
        );
    }
}

#[test]
fn new_refusal_variants_keep_prompt_dispatched_false_by_default() {
    for (code, literal) in [
        (Refusal::RateLimited, "RATE_LIMITED"),
        (Refusal::QuotaExceeded, "QUOTA_EXCEEDED"),
        (Refusal::ModelNotFound, "MODEL_NOT_FOUND"),
        (Refusal::ContextOverflow, "CONTEXT_OVERFLOW"),
    ] {
        assert_eq!(code.as_str(), literal);
        assert_eq!(Refusal::parse(literal), Some(code));
        let refused = Refused::from(code);
        assert_eq!(refused.code, code);
        assert!(!refused.prompt_dispatched);
        assert!(!Refused::new(code, "detail").prompt_dispatched);
    }
}

#[test]
fn content_blocks_keep_plain_text_ergonomics_and_round_trip() {
    assert_eq!(ContentBlock::from("hello").as_text(), Some("hello"));
    assert_eq!(
        ContentBlock::plain_text(&[ContentBlock::text("a"), "b".into()]),
        Some("ab".to_owned())
    );
    let image = ContentBlock::image_base64("image/png", "AAAA");
    assert!(!image.is_text());
    assert_eq!(
        ContentBlock::plain_text(&[ContentBlock::text("a"), image.clone()]),
        None
    );
    let encoded = serde_json::to_value(&image).expect("serialize content block");
    assert_eq!(
        serde_json::from_value::<ContentBlock>(encoded).expect("parse content block"),
        image
    );
    assert_eq!(
        ContentBlock::file_ref("notes.txt", None),
        ContentBlock::FileRef {
            path: "notes.txt".to_owned(),
            mime_type: None,
        }
    );
    assert_eq!(
        ContentBlock::image_path("a.png"),
        ContentBlock::ImagePath {
            path: "a.png".to_owned(),
        }
    );
}

#[test]
fn approval_vocabulary_round_trips_and_handles_user_input() {
    let request = ApprovalRequest::new("req-1", ApprovalKind::ToolCall, "run tool")
        .with_detail(Some(json!({"tool": "read"})))
        .with_options(vec![ApprovalOption::new(
            "allow",
            "Allow",
            ApprovalDecision::AllowOnce,
        )]);
    let encoded = serde_json::to_value(&request).expect("serialize approval request");
    assert_eq!(
        serde_json::from_value::<ApprovalRequest>(encoded).expect("parse approval request"),
        request
    );
    let input = ApprovalDecision::UserInput {
        text: "answer".to_owned(),
    };
    let encoded = serde_json::to_value(&input).expect("serialize approval decision");
    assert_eq!(
        serde_json::from_value::<ApprovalDecision>(encoded).expect("parse approval decision"),
        input
    );
}

#[test]
fn turn_frame_plan_and_tool_update_optional_fields_round_trip() {
    let plan = TurnFrame::Plan {
        text: "1. inspect\n2. fix".to_owned(),
    };
    let encoded = serde_json::to_value(&plan).expect("serialize plan");
    assert_eq!(
        encoded,
        json!({"kind": "plan", "text": "1. inspect\n2. fix"})
    );
    assert_eq!(
        serde_json::from_value::<TurnFrame>(encoded).expect("parse plan"),
        plan
    );

    let update = TurnFrame::ToolCallUpdate {
        id: "call-1".to_owned(),
        output: "failed".to_owned(),
        status: Some(ToolCallStatus::Failed),
        is_error: Some(true),
        exit_code: Some(2),
        diff: Some("-old\n+new".to_owned()),
    };
    let encoded = serde_json::to_value(&update).expect("serialize update");
    assert_eq!(
        serde_json::from_value::<TurnFrame>(encoded).expect("parse update"),
        update
    );
    let old = serde_json::from_value::<TurnFrame>(json!({
        "kind": "tool_call_update",
        "id": "call-1",
        "output": "done"
    }))
    .expect("parse old update");
    assert_eq!(
        old,
        TurnFrame::ToolCallUpdate {
            id: "call-1".to_owned(),
            output: "done".to_owned(),
            status: None,
            is_error: None,
            exit_code: None,
            diff: None,
        }
    );
}

#[test]
fn usage_optional_fields_round_trip_and_defaults_are_empty() {
    let usage = Usage {
        input_tokens: 100,
        output_tokens: 20,
        cache_read_tokens: Some(40),
        cache_write_tokens: Some(10),
        reasoning_tokens: Some(5),
        cost_usd: Some(0.25),
        context_window_used: Some(120),
        context_window_size: Some(200_000),
    };
    let encoded = serde_json::to_value(usage).expect("serialize usage");
    assert_eq!(
        serde_json::from_value::<Usage>(encoded).expect("parse usage"),
        usage
    );
    let old = serde_json::from_value::<Usage>(json!({"input_tokens": 1, "output_tokens": 2}))
        .expect("parse old usage");
    assert_eq!(old, Usage::new(1, 2));
    assert_eq!(Usage::default(), Usage::new(0, 0));
}

#[test]
fn turn_frame_and_usage_frame_are_eq_and_round_trip() {
    fn assert_eq_traits<T: PartialEq + Eq>() {}
    assert_eq_traits::<TurnFrame>();
    assert_eq_traits::<UsageFrame>();

    let usage = Usage {
        input_tokens: 100,
        output_tokens: 20,
        cache_read_tokens: Some(40),
        cache_write_tokens: Some(10),
        reasoning_tokens: Some(5),
        cost_usd: Some(0.25),
        context_window_used: Some(120),
        context_window_size: Some(200_000),
    };
    let frame = TurnFrame::Usage {
        usage: UsageFrame::from(usage),
    };
    let encoded = serde_json::to_value(&frame).expect("serialize usage frame");
    assert_eq!(encoded["kind"], "usage");
    assert_eq!(
        serde_json::from_value::<TurnFrame>(encoded.clone()).expect("parse usage frame"),
        frame
    );
    assert_eq!(frame, frame.clone());
    let TurnFrame::Usage { usage: parsed } = frame else {
        unreachable!("constructed Usage frame");
    };
    assert_eq!(parsed.to_usage(), usage);
    assert_eq!(Usage::from(parsed), usage);

    let other_cost = Usage {
        cost_usd: Some(0.5),
        ..usage
    };
    assert_ne!(
        UsageFrame::from(usage),
        UsageFrame::from(other_cost),
        "cost must participate in equality"
    );
}

struct DummyApprovalHandler;

#[async_trait::async_trait]
impl ApprovalHandler for DummyApprovalHandler {
    async fn approve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, Refused> {
        let _ = request;
        Ok(ApprovalDecision::AllowOnce)
    }
}

#[test]
fn session_options_debug_never_prints_env_values_or_handler_internals() {
    let handler: Arc<dyn ApprovalHandler> = Arc::new(DummyApprovalHandler);
    let options = SessionOptions::new("/tmp/fixture")
        .with_permission_mode(PermissionMode::Interactive)
        .with_approval_handler(Some(handler))
        .with_sandbox_policy(SandboxPolicy::ReadOnly)
        .with_instructions(Some("be strict".to_owned()))
        .with_max_turns(Some(4))
        .with_env(vec![
            ("API_KEY".to_owned(), "env-secret-value".to_owned()),
            ("DEBUG".to_owned(), "another-secret".to_owned()),
        ]);
    assert!(options.approval_handler.is_some());
    assert_eq!(options.sandbox_policy, SandboxPolicy::ReadOnly);
    assert_eq!(options.instructions.as_deref(), Some("be strict"));
    assert_eq!(options.max_turns, Some(4));
    assert_eq!(options.env.len(), 2);
    let debug = format!("{options:?}");
    for secret in ["env-secret-value", "another-secret", "DummyApprovalHandler"] {
        assert!(!debug.contains(secret), "Debug leaked {secret}: {debug}");
    }
    assert!(debug.contains("sandbox_policy: ReadOnly"));
    assert!(debug.contains("has_approval_handler: true"));
    assert!(debug.contains("API_KEY"));
}

struct DefaultContractSession;

#[async_trait::async_trait]
impl Session for DefaultContractSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Err(Refusal::Unsupported.into())
    }
}

struct DefaultContractDriver;

#[async_trait::async_trait]
impl Driver for DefaultContractDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Acp { args: Vec::new() }
    }

    fn declared(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        Err(Refusal::Unsupported.into())
    }
}

#[tokio::test]
async fn default_session_and_driver_vocabulary_is_honest() {
    let session = DefaultContractSession;
    assert_eq!(session.resume_token(), None);
    let refused = session
        .steer("steer".to_owned())
        .await
        .expect_err("default steer refuses");
    assert_eq!(refused.code, Refusal::Unsupported);
    let driver = DefaultContractDriver;
    assert!(!driver.supports_multimodal());
    assert!(!driver.supports_steering());
}

#[test]
fn permission_mode_defaults_to_deny_all() {
    let mode = PermissionMode::default();
    assert_eq!(mode, PermissionMode::DenyAll);
    assert_ne!(mode, PermissionMode::AllowAll);
    assert_ne!(mode, PermissionMode::Default);
    assert_eq!(
        serde_json::to_value(PermissionMode::Default).expect("serialize default mode"),
        json!("default")
    );
}

#[test]
fn destination_builds_from_model_info_and_frame_sinks_accept_conveniences() {
    let info = ModelInfo::new(
        "model-1".to_owned(),
        Some("responses".to_owned()),
        Some("https://gateway.example/v1".to_owned()),
    );
    assert_eq!(
        Destination::from_model_info("provider-1", &info),
        Some(Destination::new(
            "provider-1".to_owned(),
            "model-1".to_owned(),
            "responses".to_owned(),
            "https://gateway.example/v1".to_owned()
        ))
    );
    assert_eq!(
        Destination::from_model_info(
            "provider-1",
            &ModelInfo::new(
                "model-1".to_owned(),
                None,
                Some("https://gateway.example/v1".to_owned())
            )
        ),
        None
    );
    let frame = TurnFrame::Text {
        delta: "x".to_owned(),
    };
    ().push(frame.clone()).expect("unit sink");
    let mut collected: Vec<TurnFrame> = Vec::new();
    FrameSink::push(&mut collected, frame.clone()).expect("vec sink");
    assert_eq!(collected.as_slice(), std::slice::from_ref(&frame));
    let mut captured: Vec<TurnFrame> = Vec::new();
    let mut sink = |frame: TurnFrame| -> Result<(), Refused> {
        captured.push(frame);
        Ok(())
    };
    sink.push(frame.clone()).expect("closure sink");
    let mut seen = std::sync::Mutex::new(Vec::new());
    seen.push(frame.clone()).expect("mutex vec sink");
    assert_eq!(seen.lock().expect("seen lock").len(), 1);
}

#[test]
#[cfg(unix)]
fn verified_runtime_constructor_registers_through_public_ingress() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use agents_hub::{ProfileBinding, VerifiedRuntime};

    let directory = tempfile::tempdir().expect("create fixture directory");
    let executable = directory.path().join("fixture");
    fs::write(&executable, b"#!/bin/sh\n").expect("write fixture");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
        .expect("mark fixture executable");
    let canonical = fs::canonicalize(&executable).expect("canonicalize fixture");
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(
        VerifiedRuntime::verify(
            "fixture".into(),
            vec![ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Rpc {
                    protocol: "fixture".into(),
                    args: vec!["--fixture".into()],
                },
            )],
            None,
            &executable,
        )
        .expect("verify fixture"),
    );
    let runtime = registry.resolve(&handle).expect("resolve issued handle");
    assert_eq!(runtime.entry_id, "fixture");
    assert_eq!(runtime.canonical, canonical);
    assert_eq!(runtime.bindings.len(), 1);
    assert_eq!(runtime.bindings[0].id, "agentic");
    assert_eq!(runtime.bindings[0].profiles, vec![SessionProfile::Agentic]);
    assert_eq!(runtime.bindings[0].transport.args(), ["--fixture"]);
    registry
        .revalidate(&handle)
        .expect("unchanged fixture is trusted");
    registry.invalidate(&handle);
    assert_eq!(
        registry.resolve(&handle).unwrap_err().code,
        Refusal::UnknownRuntime
    );
}

#[test]
fn registry_refuses_handles_that_were_never_issued() {
    let unknown: RuntimeHandle =
        serde_json::from_value(json!("rt_00000000000000000000000000000000"))
            .expect("deserialize opaque handle");
    let registry = RuntimeRegistry::new();
    assert_eq!(
        registry.resolve(&unknown).unwrap_err().code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        registry.revalidate(&unknown).unwrap_err().code,
        Refusal::UnknownRuntime
    );
    assert!(registry.list().is_empty());
}

#[test]
fn minted_handles_are_128_bit_lowercase_hex_and_unique() {
    use std::collections::BTreeSet;

    type Minter = (&'static str, fn() -> String);
    let minters: [Minter; 2] = [
        ("rt_", || RuntimeHandle::mint().as_str().to_owned()),
        ("ses_", || SessionHandle::mint().as_str().to_owned()),
    ];
    for (prefix, mint) in minters {
        let mut seen = BTreeSet::new();
        for _ in 0..8 {
            let token = mint();
            assert!(token.starts_with(prefix));
            let hex = &token[prefix.len()..];
            assert_eq!(hex.len(), 32);
            assert!(
                hex.bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
            assert!(seen.insert(token), "duplicate token minted for {prefix}");
        }
    }
}

#[test]
fn model_catalog_constructors_keep_the_customizable_invariant() {
    let providers = vec![ProviderInfo::new(
        "openai".to_owned(),
        vec![ModelInfo::new("gpt-fixture".to_owned(), None, None)],
    )];
    let readonly = ModelCatalog::readonly(
        CatalogSource::CodexModelList,
        providers.clone(),
        readonly_reason::RUNTIME_MANAGED_DESTINATION,
    );
    assert!(!readonly.customizable);
    assert_eq!(
        readonly.readonly_reason.as_deref(),
        Some("runtime_managed_destination")
    );
    assert_eq!(readonly.customizable, readonly.readonly_reason.is_none());

    let customizable = ModelCatalog::customizable(CatalogSource::OmpRpcAvailableModels, providers);
    assert!(customizable.customizable);
    assert_eq!(customizable.readonly_reason, None);
    assert_eq!(
        customizable.customizable,
        customizable.readonly_reason.is_none()
    );

    assert_eq!(
        readonly_reason::RUNTIME_MANAGED_DESTINATION,
        "runtime_managed_destination"
    );
}

#[test]
fn model_catalog_wire_shape_is_closed_and_snake_case() {
    let catalogs = [
        CatalogSource::CodexModelList,
        CatalogSource::OmpRpcAvailableModels,
        CatalogSource::KimiProviderList,
        CatalogSource::OpencodeModels,
    ];
    let sources: Vec<String> = catalogs
        .iter()
        .map(|source| serde_json::to_value(source).expect("serialize source"))
        .map(|value| value.as_str().expect("source string").to_owned())
        .collect();
    assert_eq!(
        sources,
        [
            "codex_model_list",
            "omp_rpc_available_models",
            "kimi_provider_list",
            "opencode_models"
        ]
    );
    for source in catalogs {
        let encoded = serde_json::to_value(source).expect("serialize source");
        assert_eq!(
            serde_json::from_value::<CatalogSource>(encoded).expect("deserialize source"),
            source
        );
    }
    assert!(serde_json::from_value::<CatalogSource>(json!("acp")).is_err());

    let catalog = ModelCatalog::customizable(
        CatalogSource::OmpRpcAvailableModels,
        vec![ProviderInfo::new(
            "provider-fixture".to_owned(),
            vec![ModelInfo::new(
                "model-fixture".to_owned(),
                Some("responses".to_owned()),
                Some("https://fixture.invalid/v1".to_owned()),
            )],
        )],
    );
    let encoded = serde_json::to_value(&catalog).expect("serialize catalog");
    assert_eq!(
        encoded,
        json!({
            "providers": [{
                "id": "provider-fixture",
                "models": [{
                    "model_id": "model-fixture",
                    "provider": null,
                    "api": "responses",
                    "base_url": "https://fixture.invalid/v1",
                    "display_name": null,
                    "description": null,
                    "is_default": false,
                    "context_window": null,
                    "max_output_tokens": null,
                    "capabilities": [],
                    "input_modalities": [],
                    "reasoning_efforts": [],
                    "default_reasoning_effort": null,
                    "service_tiers": [],
                    "upgrade": null
                }],
                "kind": "real",
                "display_name": null,
                "provider_type": null,
                "base_url": null,
                "is_default": false,
                "can_edit": true
            }],
            "source": "omp_rpc_available_models",
            "customizable": true,
            "readonly_reason": null,
            "harness_id": "",
            "default_provider": null,
            "default_model": null,
            "dropped_count": 0
        })
    );
    assert_eq!(
        serde_json::from_value::<ModelCatalog>(encoded).expect("deserialize catalog"),
        catalog
    );
}

#[test]
fn structured_shot_and_wire_contracts_keep_their_shapes() {
    assert_eq!(
        StructuredShotTask::required_capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    );
    let task = StructuredShotTask::new("prompt", json!({"type": "object"}));
    assert_eq!(task.instructions, None);
    let task = task.with_instructions(Some("be strict".to_owned()));
    assert_eq!(task.instructions.as_deref(), Some("be strict"));
    let frame = TurnFrame::ToolCall {
        id: "call-1".into(),
        name: "fixture".into(),
        input: json!({"x": 1}),
    };
    let encoded = serde_json::to_value(&frame).expect("serialize frame");
    assert_eq!(
        encoded,
        json!({"kind": "tool_call", "id": "call-1", "name": "fixture", "input": {"x": 1}})
    );
    assert_eq!(
        serde_json::from_value::<TurnFrame>(encoded).expect("deserialize frame"),
        frame
    );
    let acp = Transport::Acp { args: vec![] };
    assert_eq!(
        serde_json::to_value(&acp).expect("serialize transport"),
        json!({"acp": {"args": []}})
    );
    assert!(acp.args().is_empty());
    assert_eq!(
        Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: vec!["--fixture".into()],
        }
        .args(),
        ["--fixture"]
    );
    for transport in [
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: vec!["--fixture".into()],
        },
        Transport::Headless {
            protocol: "omp-headless".to_owned(),
            args: vec!["--fixture".into()],
        },
    ] {
        assert_eq!(transport.args(), ["--fixture"]);
    }
    assert_eq!(
        serde_json::from_value::<Transport>(json!({"rpc": {"protocol": "fixture"}}))
            .expect("default args"),
        Transport::Rpc {
            protocol: "fixture".into(),
            args: vec![]
        }
    );
    assert!(serde_json::from_value::<Transport>(json!({"tui": true})).is_err());
    assert_eq!(
        DriverId::Codex,
        serde_json::from_value(json!("codex")).expect("driver id")
    );
    assert_eq!(
        Sdk::Codex,
        serde_json::from_value(json!("codex")).expect("sdk")
    );
    assert_eq!(
        DriverId::Dsh,
        serde_json::from_value(json!("dsh")).expect("driver id")
    );
    assert_eq!(
        DriverId::PiRpc,
        serde_json::from_value(json!("pi_rpc")).expect("driver id")
    );
    assert_eq!(
        serde_json::to_value(DriverId::PiRpc).expect("serialize pi rpc driver id"),
        json!("pi_rpc")
    );
    assert_eq!(Sdk::Dsh, serde_json::from_value(json!("dsh")).expect("sdk"));
    for sdk in [Sdk::Claude, Sdk::Codex, Sdk::Dsh] {
        let transport = Transport::NativeSdk {
            sdk,
            args: Vec::new(),
        };
        let encoded = serde_json::to_value(&transport).expect("serialize SDK transport");
        assert_eq!(
            serde_json::from_value::<Transport>(encoded).expect("deserialize SDK transport"),
            transport
        );
    }
    assert_eq!(
        serde_json::to_value(&Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: Vec::new()
        })
        .expect("codex recipe"),
        json!({"native_sdk": {"sdk": "codex", "args": []}})
    );
}

#[test]
fn session_profile_parses_and_converts() {
    assert_eq!(
        SessionProfile::ALL,
        [
            SessionProfile::Agentic,
            SessionProfile::PureReasoning,
            SessionProfile::StructuredShot,
        ]
    );
    for (profile, literal) in [
        (SessionProfile::Agentic, "agentic"),
        (SessionProfile::PureReasoning, "pure_reasoning"),
        (SessionProfile::StructuredShot, "structured_shot"),
    ] {
        assert_eq!(profile.as_str(), literal);
        assert_eq!(<&'static str>::from(profile), literal);
        assert_eq!(String::from(profile), literal);
        assert_eq!(profile.to_string(), literal);
        assert_eq!(SessionProfile::parse(literal).expect("parse"), profile);
        assert_eq!(
            serde_json::to_string(&profile).expect("serialize profile"),
            format!("\"{literal}\"")
        );
        assert_eq!(
            literal.parse::<SessionProfile>().expect("from_str"),
            profile
        );
    }
    for bad in ["", "Agentic", "pure-reasoning", "latency", "one_shot"] {
        assert_eq!(
            SessionProfile::parse(bad)
                .expect_err("unknown profile")
                .code,
            Refusal::InvalidInput
        );
        assert_eq!(
            bad.parse::<SessionProfile>()
                .expect_err("unknown profile")
                .code,
            Refusal::InvalidInput
        );
    }
}

#[test]
fn model_selection_builders_preserve_reasoning_effort_and_service_tier() {
    let selection = ModelSelection::new("model")
        .with_provider(Some("provider".to_owned()))
        .with_reasoning_effort(Some("high".to_owned()))
        .with_service_tier(Some("priority".to_owned()));
    assert_eq!(selection.provider.as_deref(), Some("provider"));
    assert_eq!(selection.reasoning_effort.as_deref(), Some("high"));
    for level in ["off", "none", "low"] {
        let selection =
            ModelSelection::new("model-1").with_reasoning_effort(Some(level.to_owned()));
        assert_eq!(selection.reasoning_effort.as_deref(), Some(level));
    }
    assert_eq!(selection.service_tier.as_deref(), Some("priority"));
    let cleared = selection
        .with_reasoning_effort(None)
        .with_service_tier(None);
    assert_eq!(cleared.reasoning_effort, None);
    assert_eq!(cleared.service_tier, None);
}

#[test]
fn session_options_v2_defaults_and_builder() {
    let options = SessionOptions::new("/tmp/fixture");
    assert_eq!(options.profile, SessionProfile::Agentic);
    assert_eq!(options.permission_mode, PermissionMode::DenyAll);
    assert_eq!(options.cwd, PathBuf::from("/tmp/fixture"));
    assert_eq!(options.timeout, None);
    assert_eq!(options.model, None);
    assert_eq!(options.reasoning_effort, None);
    assert_eq!(options.resume, None);
    assert!(!options.persist_session);
    assert!(options.mcp_servers.is_empty());
    let server = mcp_stdio("fixture-mcp", Vec::new(), Vec::new());
    let options = options
        .with_profile(SessionProfile::StructuredShot)
        .with_resume(Some("resume-token".into()))
        .with_mcp_servers(vec![server.clone()]);
    assert_eq!(options.profile, SessionProfile::StructuredShot);
    assert_eq!(options.resume.as_deref(), Some("resume-token"));
    assert_eq!(options.mcp_servers, vec![server]);
    let options = options.with_resume(None).with_persist_session(true);
    assert_eq!(options.resume, None);
    assert!(options.persist_session);
    let debug = format!("{options:?}");
    assert!(debug.contains("persist_session: true"));
    assert!(debug.contains("profile: StructuredShot"));
    assert!(debug.contains("timeout: None"));
    assert!(debug.contains("model: None"));
    let selection =
        ModelSelection::new("model".to_owned()).with_provider(Some("provider".to_owned()));
    let options = SessionOptions::new("/tmp/other")
        .with_timeout(Some(Duration::from_millis(50)))
        .with_model(Some(selection.clone()))
        .with_reasoning_effort(Some("high".to_owned()));
    assert_eq!(options.model, Some(selection));
    assert_eq!(options.reasoning_effort.as_deref(), Some("high"));
    let debug = format!("{options:?}");
    assert!(debug.contains("reasoning_effort: Some(\"high\")"));
    assert_eq!(options.with_reasoning_effort(None).reasoning_effort, None);
}

#[tokio::test]
async fn open_bounded_admits_valid_options_and_refuses_invalid_cases_before_raw() {
    use agents_hub::open_bounded;

    struct EffortDriver {
        effort: bool,
    }

    #[async_trait::async_trait]
    impl Driver for EffortDriver {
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

        fn supports_reasoning_effort(&self) -> bool {
            self.effort
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    async fn raw(_options: SessionOptions) -> Result<Box<dyn Session>, Refused> {
        Err(Refused::new(Refusal::HandleClosed, "raw reached"))
    }

    let capable = EffortDriver { effort: true };

    let admitted = open_bounded(
        &capable,
        SessionOptions::new("/tmp/fixture").with_reasoning_effort(Some("high".to_owned())),
        raw,
    )
    .await
    .err()
    .expect("raw stub refuses after admission");
    assert_eq!(admitted.message, "raw reached");

    let cases = [
        (
            false,
            SessionOptions::new("/tmp/fixture").with_reasoning_effort(Some("high".to_owned())),
            Refusal::Unsupported,
        ),
        (
            true,
            SessionOptions::new("/tmp/fixture")
                .with_reasoning_effort(Some("high".to_owned()))
                .with_model(Some(
                    ModelSelection::new("model-1").with_reasoning_effort(Some("low".to_owned())),
                )),
            Refusal::InvalidInput,
        ),
        (
            true,
            SessionOptions::new("/tmp/fixture")
                .with_profile(SessionProfile::PureReasoning)
                .with_reasoning_effort(Some("high".to_owned())),
            Refusal::InvalidInput,
        ),
        (
            true,
            SessionOptions::new("/tmp/fixture")
                .with_reasoning_effort(Some("bad effort".to_owned())),
            Refusal::InvalidInput,
        ),
    ];
    for (effort, options, expected) in cases {
        let driver = EffortDriver { effort };
        let refused = open_bounded(&driver, options, raw)
            .await
            .err()
            .expect("open_bounded must refuse before raw");
        assert_eq!(refused.code, expected);
    }
}

fn mcp_stdio(command: &str, args: Vec<String>, env_keys: Vec<String>) -> McpServer {
    McpServer::new(
        "fixture".to_owned(),
        McpTransport::Stdio {
            command: command.into(),
            args,
            env_keys,
        },
    )
}

fn assert_invalid(server: &McpServer, label: &str, forbidden: &[&str]) {
    let error = validate_mcp_server(server).expect_err(label);
    assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
    for value in forbidden {
        if value.is_empty() {
            continue;
        }
        assert!(
            !error.message.contains(value),
            "{label} leaked a supplied value in: {}",
            error.message
        );
    }
}

#[test]
fn mcp_server_validation_accepts_valid_transports_and_limits() {
    let max_name = "a".repeat(64);
    let max_program = "p".repeat(1024);
    let args: Vec<String> = (0..64).map(|_| "arg".to_owned()).collect();
    let env_keys: Vec<String> = (0..32).map(|index| format!("VAR_{index}")).collect();
    let stdio = McpServer::new(
        max_name,
        McpTransport::Stdio {
            command: max_program,
            args,
            env_keys,
        },
    );
    validate_mcp_server(&stdio).expect("stdio at limits");
    for url in [
        "http://127.0.0.1:8080/mcp",
        "https://fixture.invalid/mcp",
        "http://[::1]:9000/mcp",
        "https://fixture.invalid/mcp?q=1",
    ] {
        validate_mcp_server(&McpServer::new(
            "http-server".to_owned(),
            McpTransport::Http {
                url: url.to_owned(),
                header_env_keys: Vec::new(),
            },
        ))
        .expect("valid http url");
        validate_mcp_server(&McpServer::new(
            "sse-server".to_owned(),
            McpTransport::Sse {
                url: url.to_owned(),
                header_env_keys: Vec::new(),
            },
        ))
        .expect("valid sse url");
    }
    for transport in [
        McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
            header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
        },
        McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
            header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
        },
    ] {
        validate_mcp_server(&McpServer::new("header-server".to_owned(), transport))
            .expect("valid header env key");
    }
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        validate_mcp_server(&mcp_stdio("fixture-mcp", Vec::new(), vec![key.to_owned()]))
            .expect("proxy and CA env keys are allowed");
        validate_mcp_server(&McpServer::new(
            "proxy-header".to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec![key.to_owned()],
            },
        ))
        .expect("proxy env key may be named as a header source");
    }
    let max_arg = "a".repeat(4096);
    validate_mcp_server(&mcp_stdio(
        "fixture-mcp",
        vec![max_arg],
        vec!["CUSTOM_MODE".into()],
    ))
    .expect("custom env key not on the ACP extension allowlist is allowed");
    for key in [
        "Authorization=MCP_AUTH_TOKEN",
        "X-Api-Key=CUSTOM_MODE",
        "Authorization=AWS_ACCESS_KEY_ID",
    ] {
        validate_mcp_server(&McpServer::new(
            "explicit-header".to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec![key.to_owned()],
            },
        ))
        .expect("explicit Header-Name=ENV_VAR_NAME syntax is valid");
    }
}

#[test]
fn mcp_header_env_keys_reject_malformed_explicit_mappings() {
    for key in [
        "=MCP_AUTH_TOKEN",
        "Authorization=",
        "Bad Header=MCP_AUTH_TOKEN",
        "Authorization=bad-lower",
        "Authorization=PATH",
        "Authorization=AUTH\n:TOKEN",
        "Authorization=MCP_AUTH_TOKEN=EXTRA",
    ] {
        let server = McpServer::new(
            "fixture".to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec![key.to_owned()],
            },
        );
        assert_invalid(&server, "malformed explicit header mapping", &[key]);
    }
    let duplicate = McpServer::new(
        "fixture".to_owned(),
        McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
            header_env_keys: vec![
                "Authorization=TOKEN_A".to_owned(),
                "authorization=TOKEN_B".to_owned(),
            ],
        },
    );
    assert_invalid(&duplicate, "duplicate resolved header", &["TOKEN_A"]);
}

#[test]
fn mcp_server_validation_rejects_names_and_stdio_limits() {
    for (label, name) in [
        ("empty name", ""),
        ("long name", &"a".repeat(65)),
        ("uppercase name", "Fixture"),
        ("dash name", "-fixture"),
        ("space name", "bad name"),
        ("slash name", "bad/name"),
    ] {
        let server = McpServer::new(
            name.to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".into(),
                header_env_keys: Vec::new(),
            },
        );
        assert_invalid(&server, label, &[name]);
        let error = validate_mcp_server(&server).expect_err(label);
        assert!(
            error.message.contains("mcp_servers:"),
            "{label}: {}",
            error.message
        );
        assert!(
            !error.message.contains("entry id"),
            "{label}: {}",
            error.message
        );
    }
    for (label, program) in [
        ("empty program", String::new()),
        ("dot program", ".".to_owned()),
        ("dotdot program", "..".to_owned()),
        ("relative program", "bin/tool".to_owned()),
        (
            "traversal absolute program",
            "/usr/bin/../bin/env".to_owned(),
        ),
        ("long program", "p".repeat(1025)),
        ("nul program", "bad\0program-marker".to_owned()),
    ] {
        let server = mcp_stdio(&program, Vec::new(), Vec::new());
        assert_invalid(&server, label, &[program.as_str()]);
    }
    let too_many = mcp_stdio("fixture-mcp", vec!["secret-arg".into(); 65], Vec::new());
    assert_invalid(&too_many, "too many args", &["secret-arg"]);
    let long_arg = mcp_stdio("fixture-mcp", vec!["a".repeat(4097)], Vec::new());
    assert_invalid(&long_arg, "long arg", &["aaaa"]);
    let nul_arg = mcp_stdio("fixture-mcp", vec!["bad\0arg-marker".into()], Vec::new());
    assert_invalid(&nul_arg, "nul arg", &["arg-marker"]);
    let too_many_keys = mcp_stdio(
        "fixture-mcp",
        Vec::new(),
        (0..33).map(|index| format!("VAR_{index}")).collect(),
    );
    assert_invalid(&too_many_keys, "too many env keys", &["VAR_32"]);
    for key in [
        "custom".to_owned(),
        "1TOKEN".to_owned(),
        "CUSTOM-KEY".to_owned(),
        String::new(),
        "A".repeat(129),
    ] {
        let server = mcp_stdio("fixture-mcp", Vec::new(), vec![key.clone()]);
        assert_invalid(&server, "invalid env key", &[key.as_str()]);
    }
    let duplicate = mcp_stdio(
        "fixture-mcp",
        Vec::new(),
        vec!["CUSTOM_MODE".into(), "CUSTOM_MODE".into()],
    );
    assert_invalid(&duplicate, "duplicate env key", &["CUSTOM_MODE"]);
    for key in [
        "PATH",
        "HOME",
        "XDG_CONFIG_HOME",
        "CODEX_HOME",
        "FIXTURE_PLAN",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
    ] {
        let server = mcp_stdio("fixture-mcp", Vec::new(), vec![key.to_owned()]);
        assert_invalid(&server, key, &[key]);
    }
    for key in [
        "OPENAI_API_KEY",
        "SESSION_TOKEN",
        "CLIENT_SECRET",
        "AWS_CREDENTIAL",
        "AWS_ACCESS_KEY_ID",
        "DB_PASSWORD",
        "AUTH_HEADER",
    ] {
        validate_mcp_server(&mcp_stdio("fixture-mcp", Vec::new(), vec![key.to_owned()]))
            .expect("credential-shaped env key forwards by name only");
        validate_mcp_server(&McpServer::new(
            "credential-header".to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec![key.to_owned()],
            },
        ))
        .expect("credential-shaped header env key forwards by name only");
    }
    let too_many_headers = McpServer::new(
        "fixture".to_owned(),
        McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
            header_env_keys: (0..33).map(|index| format!("HEADER_{index}")).collect(),
        },
    );
    assert_invalid(
        &too_many_headers,
        "too many header env keys",
        &["HEADER_32"],
    );
    for key in [
        "custom".to_owned(),
        "1TOKEN".to_owned(),
        "CUSTOM-KEY".to_owned(),
        "_LEADING".to_owned(),
        "TRAILING_".to_owned(),
        String::new(),
        "A".repeat(129),
    ] {
        let server = McpServer::new(
            "fixture".to_owned(),
            McpTransport::Sse {
                url: "https://fixture.invalid/sse".to_owned(),
                header_env_keys: vec![key.clone()],
            },
        );
        assert_invalid(&server, "invalid header env key", &[key.as_str()]);
    }
    let duplicate_headers = McpServer::new(
        "fixture".to_owned(),
        McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
            header_env_keys: vec!["CUSTOM_MODE".into(), "CUSTOM_MODE".into()],
        },
    );
    assert_invalid(
        &duplicate_headers,
        "duplicate header env key",
        &["CUSTOM_MODE"],
    );
    for key in [
        "PATH",
        "HOME",
        "XDG_CONFIG_HOME",
        "CODEX_HOME",
        "FIXTURE_PLAN",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
    ] {
        let server = McpServer::new(
            "fixture".to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec![key.to_owned()],
            },
        );
        assert_invalid(&server, key, &[key]);
    }
    let header_debug = format!(
        "{:?}",
        McpServer::new(
            "fixture".to_owned(),
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
            },
        )
    );
    assert!(header_debug.contains("MCP_AUTH_TOKEN"));
    assert!(!header_debug.contains("Bearer"));
    for server in [too_many, long_arg, nul_arg, too_many_keys, duplicate] {
        let error = validate_mcp_server(&server).expect_err("invalid stdio");
        assert!(
            error.message.contains("fixture"),
            "error must name the server: {}",
            error.message
        );
    }
}

#[cfg(unix)]
#[test]
fn mcp_server_validation_accepts_a_trusted_absolute_program_path() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("fixture directory");
    let program = directory.path().join("mcp-tool");
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").expect("write program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o775))
        .expect("group-writable mode");
    let trusted = mcp_stdio(program.to_str().expect("utf8 path"), Vec::new(), Vec::new());
    validate_mcp_server(&trusted).expect("trusted absolute program is allowed");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o777))
        .expect("world-writable mode");
    let error = validate_mcp_server(&trusted).expect_err("world-writable absolute program");
    assert_eq!(error.code, Refusal::UntrustedFile);
    assert!(!error.message.contains(program.to_str().expect("utf8 path")));
}

#[test]
fn mcp_server_validation_rejects_bad_urls() {
    let long_url = format!("https://fixture.invalid/{}", "a".repeat(2048));
    let invalid = [
        ("empty url", String::new()),
        ("long url", long_url),
        (
            "newline url",
            "https://fixture.invalid/mcp\nmarker".to_owned(),
        ),
        ("space url", "https://fixture.invalid/a b".to_owned()),
        ("tab url", "https://fixture.invalid/\tmarker".to_owned()),
        ("ftp scheme", "ftp://fixture.invalid/mcp".to_owned()),
        ("file scheme", "file:///tmp/mcp".to_owned()),
        ("missing scheme", "fixture.invalid/mcp".to_owned()),
        ("missing host", "http://".to_owned()),
        ("empty host", "https:///mcp".to_owned()),
        ("port only host", "http://:8080/mcp".to_owned()),
        ("user only", "http://user@fixture.invalid/mcp".to_owned()),
        (
            "user info",
            "https://user:password@fixture.invalid/mcp".to_owned(),
        ),
        (
            "fragment",
            "https://fixture.invalid/mcp#fragment-marker".to_owned(),
        ),
    ];
    for (label, url) in invalid {
        for transport in [
            McpTransport::Http {
                url: url.clone(),
                header_env_keys: Vec::new(),
            },
            McpTransport::Sse {
                url: url.clone(),
                header_env_keys: Vec::new(),
            },
        ] {
            let server = McpServer::new("fixture".to_owned(), transport);
            assert_invalid(&server, label, &[url.as_str()]);
            let error = validate_mcp_server(&server).expect_err(label);
            assert!(
                error.message.contains("fixture"),
                "{label} must name the server: {}",
                error.message
            );
        }
    }
}

#[test]
fn turn_request_multimodal_preserves_plain_text_ergonomics() {
    assert_eq!(
        TurnRequest::agentic("hello"),
        TurnRequest::Agentic {
            prompt: "hello".to_owned()
        }
    );
    assert_eq!(
        TurnRequest::agentic("hello").plain_prompt().as_deref(),
        Some("hello")
    );
    let blocks = vec![
        ContentBlock::text("look"),
        ContentBlock::image_base64("image/png", "AAAA"),
        ContentBlock::image_path("shot.png"),
        ContentBlock::file_ref("notes.txt", Some("text/plain".to_owned())),
    ];
    let request = TurnRequest::multimodal(blocks.clone());
    assert_eq!(request.clone().into_content_blocks(), Some(blocks));
    assert_eq!(request.plain_prompt(), None);
    let text = vec![ContentBlock::text("a"), ContentBlock::text("b")];
    assert_eq!(
        TurnRequest::multimodal(text).plain_prompt().as_deref(),
        Some("ab")
    );
    assert_eq!(
        TurnRequest::StructuredShot(StructuredShotTask::new("task", json!({"type": "object"})))
            .into_content_blocks(),
        None
    );
}

#[test]
fn refusal_recovery_classes_and_retryability_cover_every_variant() {
    for code in Refusal::ALL {
        let class = code.recovery_class();
        assert!(
            RecoveryClass::ALL.contains(&class),
            "{code:?} has an unknown class"
        );
        assert_eq!(
            code.is_retryable(),
            class == RecoveryClass::Retry,
            "{code:?}"
        );
    }
    assert_eq!(Refusal::RateLimited.recovery_class(), RecoveryClass::Retry);
    assert!(Refusal::Timeout.is_retryable());
    assert!(Refusal::SpawnFailed.is_retryable());
    assert!(!Refusal::InvalidInput.is_retryable());
    assert_eq!(
        Refusal::HostAuthUnavailable.recovery_class(),
        RecoveryClass::ExternalAction
    );
    assert_eq!(
        Refusal::ModelNotFound.recovery_class(),
        RecoveryClass::CallerAction
    );
    assert_eq!(
        Refusal::HandleClosed.recovery_class(),
        RecoveryClass::Permanent
    );
    assert_eq!(RecoveryClass::Retry.as_str(), "retry");
    assert_eq!(RecoveryClass::ALL.len(), 4);
}

#[cfg(feature = "all-drivers")]
#[test]
fn driver_full_capability_matrix_matches_declared_permission_policy() {
    let hub = AgentsHub::new();
    let cases = [
        (
            Transport::Acp { args: Vec::new() },
            (false, true, false, true, true, true, false),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Claude,
                args: Vec::new(),
            },
            (false, true, true, true, false, true, false),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Codex,
                args: Vec::new(),
            },
            (true, true, false, true, true, true, true),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            },
            (false, false, false, true, false, true, true),
        ),
        (
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            (false, false, false, true, false, false, false),
        ),
        (
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
            (false, false, false, true, true, false, true),
        ),
        (
            Transport::Headless {
                protocol: "omp-headless".to_owned(),
                args: Vec::new(),
            },
            (false, false, false, true, false, false, false),
        ),
    ];
    for (
        transport,
        (sandbox, instructions, max_turns, session_env, set_model, multimodal, steering),
    ) in cases
    {
        let driver = hub
            .driver(&transport)
            .expect("built-in driver is registered");
        assert_eq!(
            driver.supports_sandbox_policy(),
            sandbox,
            "sandbox {transport:?}"
        );
        assert_eq!(
            driver.supports_instructions(),
            instructions,
            "instructions {transport:?}"
        );
        assert_eq!(
            driver.supports_max_turns(),
            max_turns,
            "max_turns {transport:?}"
        );
        assert_eq!(
            driver.supports_session_env(),
            session_env,
            "session_env {transport:?}"
        );
        assert_eq!(
            driver.supports_set_model(),
            set_model,
            "set_model {transport:?}"
        );
        assert_eq!(
            driver.supports_multimodal(),
            multimodal,
            "multimodal {transport:?}"
        );
        assert_eq!(
            driver.supports_steering(),
            steering,
            "steering {transport:?}"
        );
        assert_eq!(
            driver.supports_interactive_approval(),
            driver.declared().permission_policy,
            "interactive approval {transport:?}"
        );
    }
}

#[cfg(feature = "all-drivers")]
#[test]
fn builtin_driver_persist_session_support_is_audited() {
    let hub = AgentsHub::new();
    let cases = [
        (Transport::Acp { args: Vec::new() }, false),
        (
            Transport::NativeSdk {
                sdk: Sdk::Claude,
                args: Vec::new(),
            },
            false,
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Codex,
                args: Vec::new(),
            },
            false,
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            },
            false,
        ),
        (
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            false,
        ),
        (
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
            true,
        ),
        (
            Transport::Headless {
                protocol: "omp-headless".to_owned(),
                args: Vec::new(),
            },
            false,
        ),
    ];
    for (transport, expected) in cases {
        let driver = hub
            .driver(&transport)
            .expect("built-in driver is registered");
        assert_eq!(
            driver.supports_persist_session(),
            expected,
            "persist_session {transport:?}"
        );
    }
}

#[test]
#[allow(deprecated)]
fn turn_frame_status_variant_remains_constructible_and_round_trips() {
    let frame = TurnFrame::Status {
        message: "legacy".to_owned(),
    };
    match &frame {
        TurnFrame::Status { message } => assert_eq!(message, "legacy"),
        other => panic!("unexpected frame: {other:?}"),
    }
    let json = serde_json::to_value(&frame).expect("serialize status frame");
    assert_eq!(json["kind"], "status");
}
