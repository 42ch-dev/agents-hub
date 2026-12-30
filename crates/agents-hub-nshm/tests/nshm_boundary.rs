use agents_hub::Refusal;
use agents_hub_nshm::{AgentsHub, RefusalCode, SessionProfileView};
use nsh_core::element::description::SetDescription;

fn declarations() -> SetDescription {
    SetDescription::of(&agents_hub_nshm::registry()).expect("one specifier")
}

#[cfg(all(feature = "acp", unix))]
static HOME_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const FORBIDDEN_HOST_WORDS: &[&str] = &[
    "command",
    "shell",
    "path",
    "exec",
    "spawn",
    "environ",
    "credential",
    "pid",
];

fn assert_refusal_redacted(
    error: &nsh_core::element::JsError,
    supplied: &[&str],
    root: Option<&std::path::Path>,
) {
    let message = error.message();
    for value in supplied {
        if value.is_empty() {
            continue;
        }
        assert!(!message.contains(value), "refusal leaked a supplied value");
    }
    if let Some(root) = root {
        let root = root.to_string_lossy();
        assert!(
            !message.contains(root.as_ref()),
            "refusal leaked a host location"
        );
    }
    for word in FORBIDDEN_HOST_WORDS {
        assert!(!message.contains(word), "refusal leaked a forbidden term");
    }
}

#[test]
fn adaptation_without_driver_serializes_unobserved_profile_metadata() {
    use agents_hub::discovery::Discovered;
    use agents_hub::{AgentsHub as CoreAgentsHub, SessionProfile, Transport};

    let hub = CoreAgentsHub::new();
    let transport = Transport::Rpc {
        protocol: "unregistered-nshm-boundary".to_owned(),
        args: Vec::new(),
    };
    let entry = agents_hub::manifest::Entry::new(
        "no-driver".to_owned(),
        None,
        None,
        Vec::new(),
        vec![agents_hub::ProfileBinding::new(
            "agentic-binding".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )],
        None,
    );
    let adaptation = agents_hub::classify(&entry, &Discovered::NotInstalled, &hub);
    let json = to_json(&agents_hub_nshm::AdaptationView::from(adaptation));
    assert_eq!(
        json,
        serde_json::json!({
            "entry": "no-driver",
            "displayName": null,
            "homepage": null,
            "loginHint": null,
            "installHint": null,
            "status": "unadapted",
            "reason": "driver_not_registered",
            "supportedProfiles": [],
            "profileBindings": [{
                "binding": "agentic-binding",
                "profile": "agentic",
                "status": "unadapted",
                "reason": "driver_not_registered",
                "driver": null,
                "capabilities": {
                    "streaming": false,
                    "cancel": false,
                    "permissionPolicy": false,
                    "mcpInjection": false,
                    "resume": false,
                },
                "supportsModelSelection": false,
                "supportsModelProvider": false,
                "supportsReasoningEffort": false,
                "supportsServiceTier": false,
                "supportsMultimodal": false,
                "supportsSteering": false,
                "supportsSandboxPolicy": false,
                "supportsInstructions": false,
                "supportsPersistSession": false,
                "supportsMaxTurns": false,
                "supportsSessionEnv": false,
                "supportsSetModel": false,
                "supportsInteractiveApproval": false,
                "support": {
                    "streaming": "unobserved",
                    "cancel": "unobserved",
                    "permissionPolicy": "unobserved",
                    "mcpInjection": "unobserved",
                    "resume": "unobserved",
                },
                "pureReasoningSupport": {
                    "zeroToolSeal": "unobserved",
                    "destinationAttestation": "unobserved",
                },
                "structuredShotSupport": {
                    "outputSchema": "unobserved",
                },
                "hostAuth": "unobserved",
            }],
            "catalogAvailable": false,
            "catalogSource": null,
            "catalogTier": "unavailable",
            "catalogReason": "runtime_unverified",
        })
    );
}

#[test]
fn binding_view_projects_model_selection_capability() {
    use agents_hub::{
        AdaptationReason, AdaptationStatus, CapabilitySupport, CapabilitySupportSet,
        HostAuthStatus as CoreHostAuthStatus, ProfileBindingAdaptation, PureReasoningSupport,
        SessionProfile, StructuredShotSupport,
    };

    for supported in [false, true] {
        let adaptation = ProfileBindingAdaptation::new(
            "binding".to_owned(),
            SessionProfile::Agentic,
            AdaptationStatus::Ready,
            AdaptationReason::None,
            None,
            CapabilitySupportSet::all(CapabilitySupport::Unobserved),
            supported,
            !supported,
            !supported,
            supported,
            supported,
            supported,
            PureReasoningSupport::all(CapabilitySupport::Unobserved),
            StructuredShotSupport::all(CapabilitySupport::Unobserved),
            CoreHostAuthStatus::Unobserved,
        )
        .with_supports_sandbox_policy(supported)
        .with_supports_instructions(supported)
        .with_supports_max_turns(supported)
        .with_supports_session_env(supported)
        .with_supports_set_model(supported)
        .with_supports_interactive_approval(supported);
        let view = agents_hub_nshm::ProfileBindingView::from(adaptation);
        assert_eq!(view.status, agents_hub_nshm::AdaptationStatus::Ready);
        assert_eq!(view.reason, agents_hub_nshm::AdaptationReason::None);
        let json = to_json(&view);
        assert_eq!(json["supportsModelSelection"], supported);
        assert_eq!(json["supportsModelProvider"], !supported);
        assert_eq!(json["supportsReasoningEffort"], !supported);
        assert_eq!(json["supportsServiceTier"], supported);
        assert_eq!(view.supports_multimodal, Some(supported));
        assert_eq!(view.supports_steering, Some(supported));
        assert_eq!(view.supports_sandbox_policy, Some(supported));
        assert_eq!(view.supports_instructions, Some(supported));
        assert_eq!(view.supports_max_turns, Some(supported));
        assert_eq!(view.supports_session_env, Some(supported));
        assert_eq!(view.supports_set_model, Some(supported));
        assert_eq!(view.supports_interactive_approval, Some(supported));
        for field in [
            "supportsMultimodal",
            "supportsSteering",
            "supportsSandboxPolicy",
            "supportsInstructions",
            "supportsMaxTurns",
            "supportsSessionEnv",
            "supportsSetModel",
            "supportsInteractiveApproval",
        ] {
            assert_eq!(json[field], supported, "unexpected {field}");
        }
    }
}

#[test]
fn contract_view_carries_static_permission_mode_without_callbacks() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::ContractView>();
    assert_send_sync::<agents_hub_nshm::PermissionMode>();
    let declarations = declarations().declarations;
    assert!(declarations.contains(
        "export type PermissionMode = \"denyAll\" | \"allowAll\" | \"default\" | \"interactive\";"
    ));
    assert!(declarations.contains("permissionMode?: PermissionMode | null;"));
    for removed in [
        "PolicyCallback",
        "PermissionRequestView",
        "PermissionDecisionView",
    ] {
        assert!(!declarations.contains(removed));
    }
    let absent: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({"profile": "agentic"}))
            .expect("absent mode");
    assert!(absent.permission_mode.is_none());
    let allow: agents_hub_nshm::ContractView = nsh_core::element::from_json(
        &serde_json::json!({"profile": "agentic", "permissionMode": "allowAll"}),
    )
    .expect("allow all");
    assert_eq!(
        allow.permission_mode,
        Some(agents_hub_nshm::PermissionMode::AllowAll)
    );
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "permissionMode": "bogus"}),
    )
    .expect_err("unknown permission mode must fail");
    assert!(
        error.0.contains("permissionMode"),
        "unexpected: {}",
        error.0
    );
    assert!(error.0.contains("one of"), "unexpected: {}", error.0);
    assert_eq!(
        to_json(&agents_hub_nshm::PermissionMode::AllowAll),
        serde_json::json!("allowAll")
    );
    assert_eq!(
        to_json(&agents_hub_nshm::PermissionMode::DenyAll),
        serde_json::json!("denyAll")
    );
    assert_eq!(
        to_json(&agents_hub_nshm::PermissionMode::Interactive),
        serde_json::json!("interactive")
    );
    let interactive: agents_hub_nshm::ContractView = nsh_core::element::from_json(
        &serde_json::json!({"profile": "agentic", "permissionMode": "interactive"}),
    )
    .expect("interactive mode");
    assert_eq!(
        interactive.permission_mode,
        Some(agents_hub_nshm::PermissionMode::Interactive)
    );
    assert_eq!(
        agents_hub::PermissionMode::from(agents_hub_nshm::PermissionMode::Interactive),
        agents_hub::PermissionMode::Interactive
    );
    assert_eq!(
        agents_hub::PermissionMode::from(agents_hub_nshm::PermissionMode::AllowAll),
        agents_hub::PermissionMode::AllowAll
    );
    assert_eq!(
        agents_hub_nshm::PermissionMode::from(agents_hub::PermissionMode::DenyAll),
        agents_hub_nshm::PermissionMode::DenyAll
    );
    assert_eq!(
        agents_hub_nshm::PermissionMode::from(agents_hub::PermissionMode::Interactive),
        agents_hub_nshm::PermissionMode::Interactive
    );
}

#[test]
fn session_options_and_structured_shot_views_parse_strictly() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::ModelSelectionView>();
    assert_send_sync::<agents_hub_nshm::TurnRequestView>();
    use agents_hub::{
        CapabilitySupport as CoreCapabilitySupport, SessionProfile, StructuredShotSupport,
    };
    use agents_hub_nshm::{CapabilitySupport, SessionProfileView, StructuredShotSupportView};
    assert_eq!(
        SessionProfileView::from(SessionProfile::StructuredShot),
        SessionProfileView::StructuredShot
    );
    assert_eq!(
        SessionProfile::from(SessionProfileView::StructuredShot),
        SessionProfile::StructuredShot
    );
    let support: StructuredShotSupportView =
        StructuredShotSupport::all(CoreCapabilitySupport::Supported).into();
    assert_eq!(support.output_schema, CapabilitySupport::Supported);
    assert_eq!(
        to_json(&support),
        serde_json::json!({"outputSchema": "supported"})
    );
    let contract: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "structured_shot",
            "cwd": "/tmp/session",
            "timeoutMs": 1500,
            "approvalTimeoutMs": 1200,
            "persistSession": true,
            "model": {"provider": "provider", "modelId": "model"}
        }))
        .expect("options contract");
    assert_eq!(contract.cwd.as_deref(), Some("/tmp/session"));
    assert_eq!(contract.timeout_ms, Some(1500));
    assert_eq!(contract.approval_timeout_ms, Some(1200));
    assert_eq!(contract.persist_session, Some(true));
    assert_eq!(
        contract.model,
        Some(
            agents_hub_nshm::ModelSelectionView::new("model".to_owned())
                .with_provider(Some("provider".to_owned()))
        )
    );
    let request: agents_hub_nshm::TurnRequestView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "structured_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"},
            "instructions": "caller @ instruction"
        }))
        .expect("one-shot request");
    assert_eq!(
        request.output_schema,
        Some(serde_json::json!({"type": "object"}))
    );
    assert_eq!(
        request.instructions.as_deref(),
        Some("caller @ instruction")
    );
    let without: agents_hub_nshm::TurnRequestView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "structured_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"}
        }))
        .expect("structured-shot request without instructions");
    assert_eq!(without.instructions, None);
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "timeoutMs": 1.5}),
    )
    .expect_err("fractional duration must fail");
    assert!(error.0.contains("timeoutMs"), "unexpected: {}", error.0);
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "approvalTimeoutMs": 1.5}),
    )
    .expect_err("fractional approval timeout must fail");
    assert!(
        error.0.contains("approvalTimeoutMs"),
        "unexpected: {}",
        error.0
    );
    for invalid in [
        serde_json::json!(null),
        serde_json::json!(1_500),
        serde_json::json!(0),
        serde_json::json!(-1),
        serde_json::json!(1.5),
    ] {
        let error =
            nsh_core::element::from_json::<agents_hub_nshm::TurnRequestView>(&serde_json::json!({
                "profile": "structured_shot",
                "prompt": "task",
                "deadlineMs": invalid
            }))
            .expect_err("removed request deadline field must be rejected");
        assert!(error.0.contains("deadlineMs"), "unexpected: {}", error.0);
    }
}

#[test]
fn contract_view_parses_resume_and_mcp_servers_strictly() {
    use agents_hub_nshm::McpServerView;

    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<McpServerView>();
    let contract: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "agentic",
            "resume": "resume-token",
            "mcpServers": [
                {
                    "name": "stdio",
                    "transport": "stdio",
                    "program": "fixture-mcp",
                    "args": ["--stdio"],
                    "envKeys": ["CUSTOM_MODE"]
                },
                {
                    "name": "http",
                    "transport": "http",
                    "url": "https://fixture.invalid/mcp",
                    "headerEnvKeys": ["MCP_AUTH_TOKEN"]
                },
                {"name": "sse", "transport": "sse", "url": "https://fixture.invalid/sse"}
            ]
        }))
        .expect("contract with resume and mcp servers");
    assert_eq!(contract.resume.as_deref(), Some("resume-token"));
    let views = contract.mcp_servers.expect("mcp servers");
    assert_eq!(views.len(), 3);
    match &views[0] {
        McpServerView::Stdio {
            name,
            program,
            args,
            env_keys,
        } => {
            assert_eq!(name, "stdio");
            assert_eq!(program, "fixture-mcp");
            assert_eq!(args, &["--stdio"]);
            assert_eq!(env_keys, &["CUSTOM_MODE"]);
        }
        other => panic!("expected stdio arm, got {other:?}"),
    }
    match &views[1] {
        McpServerView::Http {
            name,
            url,
            header_env_keys,
        } => {
            assert_eq!(name, "http");
            assert_eq!(url, "https://fixture.invalid/mcp");
            assert_eq!(header_env_keys, &["MCP_AUTH_TOKEN"]);
        }
        other => panic!("expected http arm, got {other:?}"),
    }
    match &views[2] {
        McpServerView::Sse {
            name,
            url,
            header_env_keys,
        } => {
            assert_eq!(name, "sse");
            assert_eq!(url, "https://fixture.invalid/sse");
            assert!(header_env_keys.is_empty());
        }
        other => panic!("expected sse arm, got {other:?}"),
    }
    let converted: Vec<agents_hub::McpServer> = views.clone().into_iter().map(Into::into).collect();
    assert_eq!(
        converted[0],
        agents_hub::McpServer::new(
            "stdio".to_owned(),
            agents_hub::McpTransport::Stdio {
                command: "fixture-mcp".to_owned(),
                args: vec!["--stdio".to_owned()],
                env_keys: vec!["CUSTOM_MODE".to_owned()],
            },
        )
    );
    assert_eq!(
        converted[1].transport,
        agents_hub::McpTransport::Http {
            url: "https://fixture.invalid/mcp".into(),
            header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
        }
    );
    assert_eq!(
        converted[2].transport,
        agents_hub::McpTransport::Sse {
            url: "https://fixture.invalid/sse".into(),
            header_env_keys: Vec::new(),
        }
    );
    for (label, server, expected) in [
        (
            "stdio with url",
            serde_json::json!({
                "name": "bad",
                "transport": "stdio",
                "program": "fixture-mcp",
                "args": [],
                "envKeys": [],
                "url": "https://fixture.invalid/mcp"
            }),
            "url",
        ),
        (
            "http with program",
            serde_json::json!({
                "name": "bad",
                "transport": "http",
                "url": "https://fixture.invalid/mcp",
                "program": "fixture-mcp"
            }),
            "program",
        ),
        (
            "stdio missing program",
            serde_json::json!({
                "name": "bad",
                "transport": "stdio",
                "args": [],
                "envKeys": []
            }),
            "program",
        ),
        (
            "http missing url",
            serde_json::json!({"name": "bad", "transport": "http"}),
            "url",
        ),
        (
            "http unknown field",
            serde_json::json!({
                "name": "bad",
                "transport": "http",
                "url": "https://fixture.invalid/mcp",
                "envValues": ["x"]
            }),
            "envValues",
        ),
    ] {
        let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
            &serde_json::json!({"profile": "agentic", "mcpServers": [server]}),
        )
        .expect_err("mismatched transport fields must fail loudly");
        assert!(
            error.0.contains(expected) || error.0.contains("unknown"),
            "{label}: unexpected error {}",
            error.0
        );
    }
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(&serde_json::json!({
        "profile": "agentic",
        "mcpServers": [{"name": "bad", "transport": "websocket"}]
    }))
    .expect_err("unknown transport must fail");
    assert!(error.0.contains("transport"), "unexpected: {}", error.0);
    let constructed: Vec<agents_hub::McpServer> = vec![
        McpServerView::stdio(
            "stdio".to_owned(),
            "fixture-mcp".to_owned(),
            vec!["--stdio".to_owned()],
            vec!["CUSTOM_MODE".to_owned()],
        ),
        McpServerView::Http {
            name: "http".to_owned(),
            url: "https://fixture.invalid/mcp".to_owned(),
            header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
        },
        McpServerView::sse("sse".to_owned(), "https://fixture.invalid/sse".to_owned()),
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    assert_eq!(constructed, converted);
    let debug = format!("{:?}", views);
    assert!(!debug.contains("secret"), "view debug must stay key-only");
    let json = to_json(&views);
    assert_eq!(
        json[1]["headerEnvKeys"],
        serde_json::json!(["MCP_AUTH_TOKEN"])
    );
    assert_eq!(json[2]["headerEnvKeys"], serde_json::json!([]));
    let serialized = json.to_string();
    assert!(
        !serialized.contains("headerValues") && !serialized.contains("headerEnvValues"),
        "header values must never be part of the view"
    );
}

#[test]
fn contract_view_round_trips_v0_5_fields_with_redacted_env() {
    use agents_hub_nshm::{EnvVarView, SandboxPolicyView};
    let contract: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "agentic",
            "sandboxPolicy": "workspace_write",
            "instructions": "keep changes small",
            "maxTurns": 7,
            "env": [
                {"key": "API_TOKEN", "value": "super-secret-env-value"},
                {"key": "MODE", "value": "test"}
            ],
            "model": {"modelId": "model-1", "reasoningEffort": "none"}
        }))
        .expect("contract with v0.5 fields");
    assert_eq!(
        contract.sandbox_policy,
        Some(SandboxPolicyView::WorkspaceWrite)
    );
    assert_eq!(contract.instructions.as_deref(), Some("keep changes small"));
    assert_eq!(contract.max_turns, Some(7));
    assert_eq!(
        contract
            .model
            .as_ref()
            .and_then(|model| model.reasoning_effort.as_deref()),
        Some("none")
    );
    let env = contract.env.clone().expect("env overlay");
    assert_eq!(
        env,
        vec![
            EnvVarView::new("API_TOKEN".to_owned(), "super-secret-env-value".to_owned()),
            EnvVarView::new("MODE".to_owned(), "test".to_owned()),
        ]
    );
    let debug = format!("{contract:?}");
    assert!(debug.contains("API_TOKEN"), "contract debug missed env key");
    assert!(
        debug.contains("[redacted]"),
        "contract debug missed redaction"
    );
    assert!(
        !debug.contains("super-secret-env-value"),
        "contract debug leaked env value"
    );
    let pairs: Vec<(String, String)> = env.into_iter().map(Into::into).collect();
    assert_eq!(
        pairs,
        vec![
            ("API_TOKEN".to_owned(), "super-secret-env-value".to_owned()),
            ("MODE".to_owned(), "test".to_owned()),
        ]
    );
    for (wire, expected) in [
        ("host_default", SandboxPolicyView::HostDefault),
        ("read_only", SandboxPolicyView::ReadOnly),
        ("workspace_write", SandboxPolicyView::WorkspaceWrite),
        ("full_access", SandboxPolicyView::FullAccess),
    ] {
        assert_eq!(to_json(&expected), serde_json::json!(wire));
        let core: agents_hub::SandboxPolicy = expected.into();
        assert_eq!(SandboxPolicyView::from(core), expected);
    }
    assert_eq!(
        agents_hub::SandboxPolicy::from(SandboxPolicyView::FullAccess),
        agents_hub::SandboxPolicy::FullAccess
    );
    let absent: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({"profile": "agentic"}))
            .expect("absent v0.5 fields");
    assert_eq!(absent.sandbox_policy, None);
    assert_eq!(absent.instructions, None);
    assert_eq!(absent.max_turns, None);
    assert_eq!(absent.env, None);
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "sandboxPolicy": "bogus"}),
    )
    .expect_err("unknown sandbox policy must fail");
    assert!(error.0.contains("sandboxPolicy"), "unexpected: {}", error.0);
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(&serde_json::json!({
        "profile": "agentic",
        "env": [{"key": "MODE", "value": "test", "extra": true}]
    }))
    .expect_err("unknown env field must fail");
    assert!(error.0.contains("extra"), "unexpected: {}", error.0);
}

#[test]
fn turn_request_view_accepts_multimodal_attachments_and_validates_shape() {
    use agents_hub_nshm::{ContentBlockView, TurnRequestView};
    let request: TurnRequestView = nsh_core::element::from_json(&serde_json::json!({
        "prompt": "describe the attachments",
        "attachments": [
            {"type": "text", "text": "caption"},
            {"type": "image_base64", "mediaType": "image/png", "data": "AAAA"},
            {"type": "image_path", "path": "shot.png"},
            {"type": "file_ref", "path": "notes.txt", "mimeType": "text/plain"}
        ]
    }))
    .expect("multimodal request");
    assert_eq!(request.prompt, "describe the attachments");
    assert_eq!(
        request.attachments,
        vec![
            ContentBlockView::Text {
                text: "caption".to_owned()
            },
            ContentBlockView::ImageBase64 {
                media_type: "image/png".to_owned(),
                data: "AAAA".to_owned(),
            },
            ContentBlockView::ImagePath {
                path: "shot.png".to_owned()
            },
            ContentBlockView::FileRef {
                path: "notes.txt".to_owned(),
                mime_type: Some("text/plain".to_owned()),
            },
        ]
    );
    let converted: Vec<agents_hub::ContentBlock> = request
        .attachments
        .clone()
        .into_iter()
        .map(Into::into)
        .collect();
    assert_eq!(
        converted,
        vec![
            agents_hub::ContentBlock::text("caption"),
            agents_hub::ContentBlock::image_base64("image/png", "AAAA"),
            agents_hub::ContentBlock::image_path("shot.png"),
            agents_hub::ContentBlock::file_ref("notes.txt", Some("text/plain".to_owned())),
        ]
    );
    let plain: TurnRequestView =
        nsh_core::element::from_json(&serde_json::json!({"prompt": "hello"}))
            .expect("plain request");
    assert!(plain.attachments.is_empty());
    let error = nsh_core::element::from_json::<TurnRequestView>(&serde_json::json!({
        "prompt": "hello",
        "attachments": [{"type": "video", "path": "clip.mp4"}]
    }))
    .expect_err("unknown attachment type must fail");
    assert!(
        error.0.contains("video") || error.0.contains("type"),
        "unexpected: {}",
        error.0
    );
    let error = nsh_core::element::from_json::<TurnRequestView>(&serde_json::json!({
        "prompt": "hello",
        "attachments": [{"type": "image_base64", "mediaType": "image/png"}]
    }))
    .expect_err("missing attachment payload must fail");
    assert!(error.0.contains("data"), "unexpected: {}", error.0);
}

#[test]
fn discovery_failure_reasons_serialize_as_stable_categories() {
    use agents_hub_nshm::{DiscoveryFailureReason, DiscoveryFailureView};
    for (reason, wire) in [
        (
            DiscoveryFailureReason::UntrustedExecutable,
            "untrusted_executable",
        ),
        (
            DiscoveryFailureReason::ProbeBatchesFailed,
            "probe_batches_failed",
        ),
        (DiscoveryFailureReason::ProbeTimeout, "probe_timeout"),
        (DiscoveryFailureReason::ProbeExited, "probe_exited"),
        (
            DiscoveryFailureReason::ProbeOutputLimit,
            "probe_output_limit",
        ),
        (
            DiscoveryFailureReason::ProbeSpawnFailed,
            "probe_spawn_failed",
        ),
        (DiscoveryFailureReason::ProbeFailed, "probe_failed"),
    ] {
        let view: DiscoveryFailureView = nsh_core::element::from_json(&serde_json::json!({
            "entry": "tool",
            "reason": wire
        }))
        .expect("failure view");
        assert_eq!(view.reason, reason);
        assert_eq!(view.trust_reason, None);
        assert_eq!(
            to_json(&view),
            serde_json::json!({"entry": "tool", "reason": wire, "trustReason": null})
        );
    }
    use agents_hub_nshm::TrustFailureReason;
    let parsed: DiscoveryFailureView = nsh_core::element::from_json(&serde_json::json!({
        "entry": "tool",
        "reason": "untrusted_executable",
        "trustReason": "world_writable"
    }))
    .expect("failure view with trust reason");
    assert_eq!(parsed.trust_reason, Some(TrustFailureReason::WorldWritable));
    let built = parsed.with_trust_reason(Some(TrustFailureReason::EmptyShebang));
    assert_eq!(built.trust_reason, Some(TrustFailureReason::EmptyShebang));
    assert_eq!(
        to_json(&built),
        serde_json::json!({
            "entry": "tool",
            "reason": "untrusted_executable",
            "trustReason": "empty_shebang"
        })
    );
}

#[tokio::test]
async fn register_acp_agent_accepts_and_returns_an_opaque_runtime_view() {
    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(
        OpenOptions::new().with_cwd(Some(root.path().display().to_string())),
    ))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = AcpAgentSpecView::new("custom-acp-nshm".to_owned(), "ls".to_owned())
        .with_argv(vec![
            "--nshm-argv-marker".to_owned(),
            "arg-value-marker".to_owned(),
        ])
        .with_client_info(Some(ClientInfoView::new(
            "nshm-client-marker".to_owned(),
            "0.0.0-fixture".to_owned(),
        )));
    let view = AgentsHub::register_acp_agent(instance.clone(), spec.clone())
        .await
        .expect("register custom agent");
    assert_eq!(view.entry, "custom-acp-nshm");
    assert!(view.handle.starts_with("rt_"));
    assert_eq!(view.handle.len(), 35);
    let repeated = AgentsHub::register_acp_agent(instance.clone(), spec.clone())
        .await
        .expect("identical registration");
    assert_eq!(repeated, view);
    let json = to_json(&view);
    assert_eq!(
        json,
        serde_json::json!({"handle": view.handle, "entry": "custom-acp-nshm"})
    );
    let text = json.to_string();
    for word in FORBIDDEN_HOST_WORDS {
        assert!(!text.contains(word), "runtime view leaked a forbidden term");
    }
    for value in [
        "ls",
        "--nshm-argv-marker",
        "arg-value-marker",
        "nshm-client-marker",
        "0.0.0-fixture",
        root.path().to_string_lossy().as_ref(),
    ] {
        assert!(
            !text.contains(value),
            "runtime view leaked a supplied value"
        );
    }
    let mut conflicting = spec;
    conflicting
        .argv
        .as_mut()
        .expect("argv set")
        .push("--conflicting-argv-marker".to_owned());
    let error = AgentsHub::register_acp_agent(instance.clone(), conflicting)
        .await
        .expect_err("conflicting registration");
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    assert_refusal_redacted(
        &error,
        &["ls", "--nshm-argv-marker", "--conflicting-argv-marker"],
        Some(root.path()),
    );
    #[cfg(feature = "acp")]
    {
        let capabilities =
            AgentsHub::inspect_profile(instance.clone(), view.clone(), SessionProfileView::Agentic)
                .expect("profile inspection")
                .capabilities;
        assert!(capabilities.streaming);
    }
    AgentsHub::close(instance).await.expect("close hub");
}

#[tokio::test]
async fn register_acp_agent_mirrors_the_invalid_spec_matrix() {
    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(
        OpenOptions::new().with_cwd(Some(root.path().display().to_string())),
    ))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let base = AcpAgentSpecView::new("custom-acp-nshm".to_owned(), "ls".to_owned())
        .with_argv(vec!["--secret-argv-marker".to_owned()])
        .with_client_info(Some(ClientInfoView::new(
            "client-marker".to_owned(),
            "0.0.0-fixture".to_owned(),
        )));
    let mut cases = Vec::new();
    let mut push = |label: &'static str, mutate: fn(&mut AcpAgentSpecView)| {
        let mut spec = base.clone();
        mutate(&mut spec);
        cases.push((label, spec));
    };
    push("empty id", |spec| spec.id.clear());
    push("long id", |spec| spec.id = "a".repeat(65));
    push("uppercase id", |spec| spec.id = "Custom".to_owned());
    push("leading dash id", |spec| spec.id = "-custom".to_owned());
    push("space in id", |spec| spec.id = "custom agent".to_owned());
    push("slash in id", |spec| spec.id = "custom/agent".to_owned());
    push("newline in id", |spec| spec.id = "custom\nagent".to_owned());
    push("control id", |spec| spec.id = "custom\u{7}agent".to_owned());
    push("built-in id", |spec| spec.id = "claude".to_owned());
    push("built-in command", |spec| spec.id = "codex".to_owned());
    push("built-in alias", |spec| spec.id = "claude-code".to_owned());
    push("built-in alias spelling", |spec| {
        spec.id = "oh-my-pi".to_owned();
    });
    push("empty program", |spec| spec.program.clear());
    push("dot program", |spec| spec.program = ".".to_owned());
    push("dotdot program", |spec| spec.program = "..".to_owned());
    push("relative program", |spec| {
        spec.program = "bin/tool".to_owned()
    });
    push("absolute traversal program", |spec| {
        spec.program = "/usr/bin/../bin/env".to_owned()
    });
    push("long program", |spec| spec.program = "p".repeat(1025));
    push("nul in argv", |spec| {
        spec.argv = Some(vec!["safe-arg".to_owned(), "bad\0argv-marker".to_owned()])
    });
    push("empty client name", |spec| {
        spec.client_info = Some(ClientInfoView::new(String::new(), "1".to_owned()));
    });
    push("long client name", |spec| {
        spec.client_info = Some(ClientInfoView::new("n".repeat(129), "1".to_owned()));
    });
    push("control client name", |spec| {
        spec.client_info = Some(ClientInfoView::new("bad\nname".to_owned(), "1".to_owned()));
    });
    push("empty client version", |spec| {
        spec.client_info = Some(ClientInfoView::new("client".to_owned(), String::new()));
    });
    push("long client version", |spec| {
        spec.client_info = Some(ClientInfoView::new("client".to_owned(), "v".repeat(129)));
    });
    push("control client version", |spec| {
        spec.client_info = Some(ClientInfoView::new(
            "client".to_owned(),
            "1\u{7}".to_owned(),
        ));
    });
    let invalid_id_cases = [
        "empty id",
        "long id",
        "uppercase id",
        "leading dash id",
        "space in id",
        "slash in id",
        "newline in id",
        "control id",
    ];
    for (label, spec) in cases {
        let id = spec.id.clone();
        let program = spec.program.clone();
        let argv: Vec<String> = spec.argv.clone().unwrap_or_default();
        let error = AgentsHub::register_acp_agent(instance.clone(), spec)
            .await
            .expect_err(label);
        assert_eq!(error.code(), Some("INVALID_INPUT"), "{label}: {error:?}");
        if invalid_id_cases.contains(&label) {
            let message = error.message();
            assert!(
                message.starts_with("entry id: "),
                "{label} did not use fixed rule wording: {message}"
            );
            if !id.is_empty() {
                assert!(
                    !message.contains(&id),
                    "{label} echoed the supplied id: {message}"
                );
            }
        }
        let mut supplied: Vec<&str> = vec![program.as_str()];
        supplied.extend(argv.iter().map(String::as_str));
        assert_refusal_redacted(&error, &supplied, Some(root.path()));
    }
    AgentsHub::close(instance).await.expect("close hub");
}

#[tokio::test]
async fn register_acp_agent_refuses_missing_and_failed_probes() {
    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(
        OpenOptions::new().with_cwd(Some(root.path().display().to_string())),
    ))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = |program: &str, argv: &str| {
        AcpAgentSpecView::new("custom-acp-nshm".to_owned(), program.to_owned())
            .with_argv(vec![argv.to_owned()])
            .with_client_info(Some(ClientInfoView::new(
                "client-marker".to_owned(),
                "0.0.0-fixture".to_owned(),
            )))
    };
    let error = AgentsHub::register_acp_agent(
        instance.clone(),
        spec("missing-nshm-custom-acp-program", "--missing-argv-marker"),
    )
    .await
    .expect_err("missing program");
    assert_eq!(error.code(), Some("NOT_INSTALLED"));
    assert_refusal_redacted(
        &error,
        &["missing-nshm-custom-acp-program", "--missing-argv-marker"],
        Some(root.path()),
    );
    let error =
        AgentsHub::register_acp_agent(instance.clone(), spec("\0", "--probe-failed-argv-marker"))
            .await
            .expect_err("nul program");
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    assert_refusal_redacted(
        &error,
        &["\0", "--probe-failed-argv-marker"],
        Some(root.path()),
    );
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(unix)]
#[tokio::test]
async fn register_acp_agent_refuses_an_untrusted_program_without_host_details() {
    use std::os::unix::fs::PermissionsExt;

    use agents_hub_nshm::{AcpAgentSpecView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let program = root.path().join("untrusted-nshm-program");
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").expect("write program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o777))
        .expect("program mode");
    let program_text = program.display().to_string();
    let hub = AgentsHub::open(Some(
        OpenOptions::new().with_cwd(Some(root.path().display().to_string())),
    ))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = AcpAgentSpecView::new("custom-acp-nshm".to_owned(), program_text.clone())
        .with_argv(vec!["--untrusted-argv-marker".to_owned()])
        .with_client_info(None);
    let error = AgentsHub::register_acp_agent(instance.clone(), spec)
        .await
        .expect_err("untrusted program");
    assert_eq!(error.code(), Some("UNTRUSTED_FILE"));
    assert_refusal_redacted(
        &error,
        &[program_text.as_str(), "--untrusted-argv-marker"],
        Some(root.path()),
    );
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(all(feature = "acp", unix))]
#[tokio::test]
async fn register_acp_agent_fixture_round_trip() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, ContractView, OpenOptions};
    use nsh_core::prelude::Instance;

    let Some(fixture) = std::env::var_os("AGENTS_HUB_TEST_ACP_FIXTURE") else {
        return;
    };
    let fixture = PathBuf::from(fixture);
    assert!(
        fixture.is_file(),
        "AGENTS_HUB_TEST_ACP_FIXTURE must name the built acp-peer-fixture binary"
    );
    let _guard = HOME_ENV_LOCK.lock().await;
    let root = tempfile::tempdir().expect("temporary directory");
    let home = root.path().join("home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("bin directory");
    let program = bin.join("acp-peer-fixture");
    std::fs::copy(&fixture, &program).expect("copy fixture");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .expect("fixture mode");
    let cwd = root.path().join("work");
    std::fs::create_dir_all(&cwd).expect("working directory");
    let previous_home = std::env::var_os("HOME");
    // SAFETY: HOME_ENV_LOCK serializes process-environment mutation in this test binary.
    unsafe {
        std::env::set_var("HOME", &home);
    }
    let hub = AgentsHub::open(Some(
        OpenOptions::new().with_cwd(Some(cwd.display().to_string())),
    ))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = AcpAgentSpecView::new(
        "nshm-acp-roundtrip".to_owned(),
        "acp-peer-fixture".to_owned(),
    )
    .with_argv(Vec::new())
    .with_client_info(Some(ClientInfoView::new(
        "nshm-client-marker".to_owned(),
        "0.0.0-fixture".to_owned(),
    )));
    let registered = AgentsHub::register_acp_agent(instance.clone(), spec.clone()).await;
    // SAFETY: restore the process environment under the same lock.
    unsafe {
        match previous_home {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
    }
    let view = registered.expect("register fixture");
    assert_eq!(view.entry, "nshm-acp-roundtrip");
    assert!(view.handle.starts_with("rt_"));
    assert_eq!(view.handle.len(), 35);
    let json = to_json(&view);
    assert_eq!(
        json,
        serde_json::json!({"handle": view.handle, "entry": "nshm-acp-roundtrip"})
    );
    let text = json.to_string();
    for word in FORBIDDEN_HOST_WORDS {
        assert!(!text.contains(word), "runtime view leaked a forbidden term");
    }
    for value in [
        "acp-peer-fixture",
        "nshm-client-marker",
        "0.0.0-fixture",
        root.path().to_string_lossy().as_ref(),
    ] {
        assert!(
            !text.contains(value),
            "runtime view leaked a supplied value"
        );
    }
    let repeated = AgentsHub::register_acp_agent(instance.clone(), spec)
        .await
        .expect("identical registration");
    assert_eq!(repeated, view);
    let capabilities =
        AgentsHub::inspect_profile(instance.clone(), view.clone(), SessionProfileView::Agentic)
            .expect("profile inspection")
            .capabilities;
    assert!(capabilities.streaming);
    assert!(capabilities.cancel);
    assert!(capabilities.permission_policy);
    let probed = AgentsHub::probe_for(instance.clone(), view.clone(), SessionProfileView::Agentic)
        .await
        .expect("probe fixture");
    assert_eq!(probed.runtime.handle, view.handle);
    assert_eq!(probed.runtime.entry, "nshm-acp-roundtrip");
    assert_eq!(probed.driver, agents_hub_nshm::DriverId::Acp);
    assert_eq!(probed.profile, SessionProfileView::Agentic);
    assert!(probed.negotiated.streaming);
    let session = AgentsHub::open_session(
        instance.clone(),
        view,
        ContractView::new(SessionProfileView::Agentic)
            .with_permission_mode(None)
            .with_cwd(None)
            .with_timeout_ms(None)
            .with_model(None)
            .with_resume(None)
            .with_mcp_servers(None),
    )
    .await
    .expect("open fixture session");
    let proof = agents_hub_nshm::Session::close(Instance::new(session))
        .await
        .expect("close and reclaim");
    assert!(
        matches!(
            proof.class,
            agents_hub_nshm::ReclaimClass::Reclaimed | agents_hub_nshm::ReclaimClass::Cancelled
        ),
        "unexpected reclaim class: {:?}",
        proof.class
    );
    assert_eq!(proof.survivors, 0);
    assert!(
        matches!(
            proof.tree_exit,
            agents_hub_nshm::TreeExit::Gone | agents_hub_nshm::TreeExit::ZombiesOnly
        ),
        "unexpected tree exit: {:?}",
        proof.tree_exit
    );
    assert_eq!(proof.cleanup, agents_hub_nshm::Cleanup::Done);
    AgentsHub::close(instance).await.expect("close hub");
}

#[tokio::test]
async fn register_acp_agent_keeps_unknown_runtime_refusals_stable() {
    use agents_hub_nshm::{OpenOptions, RuntimeView};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(
        OpenOptions::new().with_cwd(Some(root.path().display().to_string())),
    ))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let unknown = RuntimeView {
        handle: "rt_00000000000000000000000000000000".to_owned(),
        entry: "custom-acp-nshm".to_owned(),
    };
    let error = AgentsHub::probe_for(
        instance.clone(),
        unknown.clone(),
        SessionProfileView::Agentic,
    )
    .await
    .expect_err("unknown runtime probe");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    assert_eq!(error.message(), "unknown runtime handle");
    let error = AgentsHub::inspect_profile(
        instance.clone(),
        unknown.clone(),
        SessionProfileView::Agentic,
    )
    .expect_err("unknown runtime inspection");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    let error = AgentsHub::list_models(instance.clone(), unknown)
        .await
        .expect_err("unknown runtime models");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    assert_refusal_redacted(&error, &[], Some(root.path()));
    AgentsHub::close(instance).await.expect("close hub");
}

#[test]
fn runtime_tokens_are_opaque_and_shape_checked() {
    for token in [
        "rt_00000000000000000000000000000000",
        "rt_0123456789abcdef0123456789abcdef",
    ] {
        let view = AgentsHub::parse_runtime(token.to_owned()).expect("runtime shape");
        assert_eq!(view.handle, token);
    }
    for token in [
        "",
        "rt_",
        "rt_0123456789abcdef0123456789abcde",
        "rt_0123456789abcdef0123456789abcdef0",
        "rt_0123456789abcdef0123456789abcdeg",
        "rt_0123456789ABCDEF0123456789ABCDEF",
        "ses_0123456789abcdef0123456789abcdef",
        "/tmp/rt_0123456789abcdef0123456789abcdef",
    ] {
        assert!(
            AgentsHub::parse_runtime(token.to_owned()).is_none(),
            "accepted invalid token {token:?}"
        );
    }
}

#[test]
fn refusal_probes_require_a_known_code_and_message() {
    let view = AgentsHub::parse_refusal(agents_hub_nshm::RefusalProbe {
        code: Some("UNKNOWN_RUNTIME".to_owned()),
        message: Some("unknown runtime handle".to_owned()),
        prompt_dispatched: false,
    })
    .expect("known refusal");
    assert_eq!(view.code, RefusalCode::UnknownRuntime);
    assert_eq!(view.message, "unknown runtime handle");
    assert!(!view.prompt_dispatched);
    assert!(
        AgentsHub::parse_refusal(agents_hub_nshm::RefusalProbe {
            code: Some("NOT_A_CODE".to_owned()),
            message: Some("detail".to_owned()),
            prompt_dispatched: false,
        })
        .is_none()
    );
    let probe = agents_hub_nshm::RefusalProbe {
        code: Some("PROTOCOL_ERROR".to_owned()),
        message: Some("post-send failure".to_owned()),
        prompt_dispatched: true,
    };
    let dispatched = AgentsHub::parse_refusal(probe.clone()).expect("post-send refusal");
    assert!(dispatched.prompt_dispatched);
    let json = to_json(&dispatched);
    assert_eq!(
        json,
        serde_json::json!({
            "code": "PROTOCOL_ERROR",
            "message": "post-send failure",
            "promptDispatched": true,
        })
    );
    assert!(AgentsHub::refusal_retryable(probe.clone()));
    assert_eq!(
        AgentsHub::refusal_recovery_class(probe.clone()),
        agents_hub_nshm::RecoveryClass::Retry
    );
    assert_eq!(
        AgentsHub::refusal_trust_reason(agents_hub_nshm::RefusalTrustProbe::new(
            probe.code.clone(),
            None
        )),
        None
    );

    let plain: agents_hub_nshm::RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": "UNKNOWN_RUNTIME",
        "message": "unknown runtime handle"
    }))
    .expect("plain refusal object");
    let parsed = AgentsHub::parse_refusal(plain).expect("plain refusal");
    assert_eq!(parsed.code, RefusalCode::UnknownRuntime);
    assert!(!parsed.prompt_dispatched);

    let dispatched: agents_hub_nshm::RefusalProbe =
        nsh_core::element::from_json(&serde_json::json!({
            "code": "PROTOCOL_ERROR",
            "message": "post-send failure",
            "promptDispatched": true
        }))
        .expect("dispatched refusal object");
    let parsed = AgentsHub::parse_refusal(dispatched).expect("dispatched refusal");
    assert_eq!(parsed.code, RefusalCode::ProtocolError);
    assert!(parsed.prompt_dispatched);
    assert_eq!(to_json(&parsed)["promptDispatched"], true);
}

#[test]
fn host_auth_status_has_its_own_wire_literals() {
    use agents_hub::HostAuthStatus as CoreHostAuthStatus;
    use agents_hub_nshm::HostAuthStatus;
    use nsh_core::element::PropEnum;

    assert_eq!(
        HostAuthStatus::from(CoreHostAuthStatus::Unobserved),
        HostAuthStatus::Unobserved
    );
    assert_eq!(
        HostAuthStatus::from(CoreHostAuthStatus::Ready),
        HostAuthStatus::Ready
    );
    assert_eq!(
        HostAuthStatus::from(CoreHostAuthStatus::Unavailable),
        HostAuthStatus::Unavailable
    );
    assert_eq!(HostAuthStatus::Unobserved.js_name(), "unobserved");
    assert_eq!(HostAuthStatus::Ready.js_name(), "ready");
    assert_eq!(HostAuthStatus::Unavailable.js_name(), "unavailable");
}

#[test]
fn refusal_conversion_preserves_code_and_detail() {
    let auth = agents_hub_nshm::refusal_to_js_error(Refusal::HostAuthUnavailable.into());
    let nsh_core::element::JsError::Fields(fields) = auth else {
        panic!("host auth refusal must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("HOST_AUTH_UNAVAILABLE"))
    );

    let error = agents_hub_nshm::refusal_to_js_error(Refusal::InvalidInput.into());
    assert_eq!(error.message(), "invalid input");
    let nsh_core::element::JsError::Fields(fields) = error else {
        panic!("refusal conversion must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("INVALID_INPUT"))
    );
    assert_eq!(
        fields.field("promptDispatched"),
        Some(&serde_json::json!(false))
    );

    let error = agents_hub_nshm::refusal_to_js_error(
        agents_hub::Refused::from(Refusal::ProtocolError).with_prompt_dispatched(true),
    );
    assert_eq!(
        error.message(),
        "harness broke its protocol or ended unexpectedly"
    );
    let nsh_core::element::JsError::Fields(fields) = error else {
        panic!("post-send refusal conversion must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("PROTOCOL_ERROR"))
    );
    assert_eq!(
        fields.field("promptDispatched"),
        Some(&serde_json::json!(true))
    );
}

#[test]
fn trust_failure_and_recovery_literals_match_core() {
    use agents_hub::{
        RecoveryClass as CoreRecoveryClass, TrustFailureReason as CoreTrustFailureReason,
    };
    use agents_hub_nshm::{RecoveryClass, TrustFailureReason};

    for (core, view, literal) in [
        (
            CoreTrustFailureReason::Unreadable,
            TrustFailureReason::Unreadable,
            "unreadable",
        ),
        (
            CoreTrustFailureReason::NotRegularFile,
            TrustFailureReason::NotRegularFile,
            "not_regular_file",
        ),
        (
            CoreTrustFailureReason::NotExecutable,
            TrustFailureReason::NotExecutable,
            "not_executable",
        ),
        (
            CoreTrustFailureReason::WorldWritable,
            TrustFailureReason::WorldWritable,
            "world_writable",
        ),
        (
            CoreTrustFailureReason::ForeignOwner,
            TrustFailureReason::ForeignOwner,
            "foreign_owner",
        ),
        (
            CoreTrustFailureReason::IdentityUnobservable,
            TrustFailureReason::IdentityUnobservable,
            "identity_unobservable",
        ),
        (
            CoreTrustFailureReason::IdentityChanged,
            TrustFailureReason::IdentityChanged,
            "identity_changed",
        ),
        (
            CoreTrustFailureReason::ShebangChainTooDeep,
            TrustFailureReason::ShebangChainTooDeep,
            "shebang_chain_too_deep",
        ),
        (
            CoreTrustFailureReason::ShebangLineTooLong,
            TrustFailureReason::ShebangLineTooLong,
            "shebang_line_too_long",
        ),
        (
            CoreTrustFailureReason::ShebangNotUtf8,
            TrustFailureReason::ShebangNotUtf8,
            "shebang_not_utf8",
        ),
        (
            CoreTrustFailureReason::EmptyShebang,
            TrustFailureReason::EmptyShebang,
            "empty_shebang",
        ),
        (
            CoreTrustFailureReason::ShebangNotAbsolute,
            TrustFailureReason::ShebangNotAbsolute,
            "shebang_not_absolute",
        ),
        (
            CoreTrustFailureReason::DaclUnreadable,
            TrustFailureReason::DaclUnreadable,
            "dacl_unreadable",
        ),
        (
            CoreTrustFailureReason::UntrustedDacl,
            TrustFailureReason::UntrustedDacl,
            "untrusted_dacl",
        ),
        (
            CoreTrustFailureReason::UntrustedOwner,
            TrustFailureReason::UntrustedOwner,
            "untrusted_owner",
        ),
        (
            CoreTrustFailureReason::UnsupportedPlatform,
            TrustFailureReason::UnsupportedPlatform,
            "unsupported_platform",
        ),
    ] {
        assert_eq!(core.as_str(), literal);
        assert_eq!(view.as_str(), literal);
        assert_eq!(TrustFailureReason::parse(literal), Some(view));
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    assert_eq!(TrustFailureReason::parse("/private/bin/tool"), None);
    assert_eq!(TrustFailureReason::parse("WORLD_WRITABLE"), None);
    for (core, view, literal) in [
        (CoreRecoveryClass::Retry, RecoveryClass::Retry, "retry"),
        (
            CoreRecoveryClass::CallerAction,
            RecoveryClass::CallerAction,
            "caller_action",
        ),
        (
            CoreRecoveryClass::ExternalAction,
            RecoveryClass::ExternalAction,
            "external_action",
        ),
        (
            CoreRecoveryClass::Permanent,
            RecoveryClass::Permanent,
            "permanent",
        ),
    ] {
        assert_eq!(core.as_str(), literal);
        assert_eq!(to_json(&view), serde_json::json!(literal));
        assert_eq!(RecoveryClass::from(core), view);
    }
}

#[test]
fn refusal_view_projects_retryability_and_recovery_class() {
    use agents_hub::Refusal;
    use agents_hub_nshm::{RecoveryClass, RefusalProbe, RefusalTrustProbe};

    for refusal in Refusal::ALL {
        let probe: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
            "code": refusal.as_str(),
            "message": "detail"
        }))
        .expect("refusal probe");
        let view = AgentsHub::parse_refusal(probe.clone()).expect("parsed refusal");
        assert_eq!(view.code.as_str(), refusal.as_str());
        assert!(!view.prompt_dispatched);
        assert_eq!(
            AgentsHub::refusal_retryable(probe.clone()),
            refusal.is_retryable(),
            "{refusal:?}"
        );
        assert_eq!(
            AgentsHub::refusal_recovery_class(probe.clone()),
            RecoveryClass::from(refusal.recovery_class()),
            "{refusal:?}"
        );
        let trust: RefusalTrustProbe = nsh_core::element::from_json(&serde_json::json!({
            "code": refusal.as_str(),
            "message": "detail"
        }))
        .expect("trust probe");
        assert_eq!(AgentsHub::refusal_trust_reason(trust), None);
        assert_eq!(
            AgentsHub::refusal_retryable(probe.clone()),
            AgentsHub::refusal_recovery_class(probe) == RecoveryClass::Retry
        );
    }
    for (literal, class, retryable) in [
        ("TIMEOUT", RecoveryClass::Retry, true),
        ("RATE_LIMITED", RecoveryClass::Retry, true),
        ("INVALID_INPUT", RecoveryClass::CallerAction, false),
        ("QUOTA_EXCEEDED", RecoveryClass::ExternalAction, false),
        ("UNSUPPORTED", RecoveryClass::Permanent, false),
    ] {
        let probe: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
            "code": literal,
            "message": "detail"
        }))
        .expect("refusal probe");
        assert_eq!(
            AgentsHub::refusal_recovery_class(probe.clone()),
            class,
            "{literal}"
        );
        assert_eq!(AgentsHub::refusal_retryable(probe), retryable, "{literal}");
    }
    let unknown: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": "NOT_A_CODE",
        "message": "detail"
    }))
    .expect("unknown refusal probe");
    assert!(!AgentsHub::refusal_retryable(unknown.clone()));
    assert_eq!(
        AgentsHub::refusal_recovery_class(unknown.clone()),
        RecoveryClass::Permanent
    );
    assert_eq!(
        AgentsHub::refusal_trust_reason(RefusalTrustProbe::new(
            Some("NOT_A_CODE".to_owned()),
            None
        )),
        None
    );
}

#[test]
fn untrusted_refusal_projects_sanitized_trust_reason_fail_closed() {
    use agents_hub::{Refusal, Refused, TrustFailureReason as CoreTrustFailureReason};
    use agents_hub_nshm::{
        RecoveryClass, RefusalCode, RefusalProbe, RefusalTrustProbe, TrustFailureReason,
    };

    let error = agents_hub_nshm::refusal_to_js_error(Refused {
        code: Refusal::UntrustedFile,
        message: "file is not trusted: world writable".to_owned(),
        source: Some(Box::new(CoreTrustFailureReason::WorldWritable)),
        prompt_dispatched: false,
    });
    let nsh_core::element::JsError::Fields(fields) = &error else {
        panic!("untrusted refusal must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("UNTRUSTED_FILE"))
    );
    assert_eq!(
        fields.field("trustReason"),
        Some(&serde_json::json!("world_writable"))
    );
    let refusal: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": fields.field("code").cloned().unwrap_or(serde_json::Value::Null),
        "message": fields.message.clone(),
        "promptDispatched": fields.field("promptDispatched").cloned().unwrap_or(serde_json::Value::Null),
    }))
    .expect("untrusted probe");
    let probe: RefusalTrustProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": fields.field("code").cloned().unwrap_or(serde_json::Value::Null),
        "trustReason": fields.field("trustReason").cloned().unwrap_or(serde_json::Value::Null),
    }))
    .expect("untrusted trust probe");
    let view = AgentsHub::parse_refusal(refusal.clone()).expect("parsed untrusted refusal");
    assert_eq!(view.code, RefusalCode::UntrustedFile);
    assert_eq!(
        AgentsHub::refusal_trust_reason(probe),
        Some(TrustFailureReason::WorldWritable)
    );
    assert_eq!(
        AgentsHub::refusal_recovery_class(refusal.clone()),
        RecoveryClass::ExternalAction
    );
    assert!(!AgentsHub::refusal_retryable(refusal));
    assert_eq!(to_json(&view).get("trustReason"), None);

    let plain = agents_hub_nshm::refusal_to_js_error(Refusal::UntrustedFile.into());
    let nsh_core::element::JsError::Fields(fields) = &plain else {
        panic!("untrusted refusal must attach fields");
    };
    assert_eq!(fields.field("trustReason"), None);

    for bogus in ["/private/bin/tool", "world writable", "WORLD_WRITABLE"] {
        let probe: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
            "code": "UNTRUSTED_FILE",
            "message": "detail",
            "trustReason": bogus
        }))
        .expect("probe with unrecognized trust reason");
        let trust: RefusalTrustProbe = nsh_core::element::from_json(&serde_json::json!({
            "code": "UNTRUSTED_FILE",
            "trustReason": bogus
        }))
        .expect("trust probe with unrecognized reason");
        let view = AgentsHub::parse_refusal(probe).expect("parsed refusal");
        assert_eq!(AgentsHub::refusal_trust_reason(trust), None, "{bogus}");
        let json = to_json(&view);
        assert_eq!(json.get("trustReason"), None);
        assert!(!json.to_string().contains(bogus), "{bogus}");
    }

    let mismatched: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": "TIMEOUT",
        "message": "detail",
        "trustReason": "world_writable"
    }))
    .expect("mismatched probe");
    let mismatched_trust: RefusalTrustProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": "TIMEOUT",
        "trustReason": "world_writable"
    }))
    .expect("mismatched trust probe");
    let view = AgentsHub::parse_refusal(mismatched.clone()).expect("parsed timeout");
    assert_eq!(view.code, RefusalCode::Timeout);
    assert_eq!(AgentsHub::refusal_trust_reason(mismatched_trust), None);
    assert_eq!(
        AgentsHub::refusal_recovery_class(mismatched),
        RecoveryClass::Retry
    );
}

fn assert_handle_closed_refusal(error: &nsh_core::element::JsError) {
    use agents_hub_nshm::RefusalProbe;

    let nsh_core::element::JsError::Fields(fields) = error else {
        panic!("disposed refusal must attach fields");
    };
    let probe: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": fields.field("code").cloned().unwrap_or(serde_json::Value::Null),
        "message": fields.message.clone(),
        "promptDispatched": fields.field("promptDispatched").cloned().unwrap_or(serde_json::Value::Null),
    }))
    .expect("handle closed probe");
    let parsed = AgentsHub::parse_refusal(probe).expect("handle closed parsed");
    assert_eq!(parsed.code, RefusalCode::HandleClosed);
    assert!(!parsed.prompt_dispatched);
}

#[tokio::test]
async fn disposed_hub_methods_throw_parseable_handle_closed() {
    use agents_hub_nshm::{
        AcpAgentSpecView, ContractView, RuntimeView, SessionProfileView, TurnRequestView,
    };
    use nsh_core::prelude::Instance;

    let hub = Instance::new(AgentsHub::open(None).await.expect("open hub"));
    let runtime = RuntimeView {
        handle: "rt_00000000000000000000000000000000".to_owned(),
        entry: "unknown".to_owned(),
    };
    let contract = ContractView::new(SessionProfileView::Agentic);
    let request = TurnRequestView::new("hello".to_owned());
    hub.dispose();

    let error = AgentsHub::discover(hub.clone(), None)
        .await
        .expect_err("disposed discover");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::register_acp_agent(
        hub.clone(),
        AcpAgentSpecView::new("custom".to_owned(), "ls".to_owned()),
    )
    .await
    .expect_err("disposed register");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::find_runtime(hub.clone(), "codex".to_owned(), None)
        .await
        .expect_err("disposed find runtime");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error =
        AgentsHub::inspect_profile(hub.clone(), runtime.clone(), SessionProfileView::Agentic)
            .expect_err("disposed inspect");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::inspect_profile_binding(
        hub.clone(),
        runtime.clone(),
        "agentic".to_owned(),
        SessionProfileView::Agentic,
    )
    .expect_err("disposed inspect binding");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::probe_for(hub.clone(), runtime.clone(), SessionProfileView::Agentic)
        .await
        .expect_err("disposed probe");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::probe_for_binding(
        hub.clone(),
        runtime.clone(),
        "agentic".to_owned(),
        SessionProfileView::Agentic,
    )
    .await
    .expect_err("disposed probe binding");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::list_models(hub.clone(), runtime.clone())
        .await
        .expect_err("disposed list models");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = match AgentsHub::open_session(hub.clone(), runtime.clone(), contract.clone()).await
    {
        Ok(_) => panic!("disposed open must refuse"),
        Err(error) => error,
    };
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::run_once(hub.clone(), runtime, contract, request, None, None)
        .await
        .expect_err("disposed run once");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    let error = AgentsHub::close(hub).await.expect_err("disposed close");
    assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    assert_eq!(error.message(), "handle is closed");
    assert_handle_closed_refusal(&error);
}

#[test]
fn closed_enum_wire_literals_match_core() {
    use agents_hub::{
        AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimReason, TreeExit,
    };
    use agents_hub_nshm::{
        AbortObservation as ViewAbortObservation, Cleanup as ViewCleanup,
        LeaderExit as ViewLeaderExit, ReclaimClass as ViewReclaimClass,
        ReclaimReason as ViewReclaimReason, TreeExit as ViewTreeExit,
    };

    for (view, literal) in [
        (ViewReclaimReason::Shutdown, "shutdown"),
        (ViewReclaimReason::Cancelled, "cancelled"),
        (ViewReclaimReason::Timeout, "timeout"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    for (view, literal) in [
        (ViewLeaderExit::NotObserved, "not_observed"),
        (ViewLeaderExit::Exited, "exited"),
        (ViewLeaderExit::Gone, "gone"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    for (view, literal) in [
        (ViewAbortObservation::NotRequested, "not_requested"),
        (ViewAbortObservation::Requested, "requested"),
        (ViewAbortObservation::Observed, "observed"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    for (view, literal) in [
        (ViewReclaimClass::Reclaimed, "reclaimed"),
        (ViewReclaimClass::Cancelled, "cancelled"),
        (ViewReclaimClass::Timeout, "timeout"),
        (ViewReclaimClass::DescendantsAlive, "descendants_alive"),
        (ViewReclaimClass::Unverified, "unverified"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    assert_eq!(
        to_json(&ViewReclaimReason::from(ReclaimReason::Shutdown)),
        serde_json::json!("shutdown")
    );
    assert_eq!(
        to_json(&ViewLeaderExit::from(LeaderExit::Gone)),
        serde_json::json!("gone")
    );
    assert_eq!(
        to_json(&ViewReclaimClass::from(ReclaimClass::Reclaimed)),
        serde_json::json!("reclaimed")
    );
    for (view, literal) in [
        (ViewCleanup::Done, "done"),
        (ViewCleanup::Failed, "failed"),
        (ViewCleanup::Skipped, "skipped"),
        (ViewCleanup::NotNeeded, "not_needed"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    for (core, view, literal) in [
        (TreeExit::Gone, ViewTreeExit::Gone, "gone"),
        (
            TreeExit::ZombiesOnly,
            ViewTreeExit::ZombiesOnly,
            "zombies_only",
        ),
        (
            TreeExit::Alive {
                survivors: Vec::new(),
            },
            ViewTreeExit::Alive,
            "alive",
        ),
        (TreeExit::Unverified, ViewTreeExit::Unverified, "unverified"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
        assert_eq!(
            to_json(&ViewTreeExit::from(&core)),
            serde_json::json!(literal)
        );
    }
    for (core, view, literal) in [
        (
            Cleanup::Done {
                escalated_to_kill: false,
            },
            ViewCleanup::Done,
            "done",
        ),
        (
            Cleanup::Failed {
                detail: String::new(),
            },
            ViewCleanup::Failed,
            "failed",
        ),
        (Cleanup::NotNeeded, ViewCleanup::NotNeeded, "not_needed"),
    ] {
        assert_eq!(to_json(&view), serde_json::json!(literal));
        assert_eq!(
            to_json(&ViewCleanup::from(&core)),
            serde_json::json!(literal)
        );
    }

    let proof = agents_hub::ReclaimProof::new(
        None,
        ReclaimReason::Shutdown,
        LeaderExit::Gone,
        TreeExit::Gone,
        AbortObservation::NotRequested,
        Cleanup::NotNeeded,
    );
    let view = agents_hub_nshm::ReclaimProofView::from(proof);
    assert_eq!(view.reason, ViewReclaimReason::Shutdown);
    assert_eq!(view.leader_exit, ViewLeaderExit::Gone);
    assert_eq!(view.tree_exit, ViewTreeExit::Gone);
    assert_eq!(view.abort, ViewAbortObservation::NotRequested);
    assert_eq!(view.cleanup, ViewCleanup::NotNeeded);
    assert_eq!(view.class, ViewReclaimClass::Reclaimed);
    assert!(!view.escalated_to_kill);
    let json = to_json(&view);
    assert_eq!(json["cleanup"], "not_needed");
    assert_eq!(json["class"], "reclaimed");
    assert_eq!(json["survivors"].as_f64(), Some(0.0));
}

#[test]
fn acp_agent_spec_view_argv_is_optional_and_defaults_empty() {
    use agents_hub_nshm::AcpAgentSpecView;

    let omitted: AcpAgentSpecView = nsh_core::element::from_json(&serde_json::json!({
        "id": "custom-acp",
        "program": "ls"
    }))
    .expect("argv omitted");
    assert_eq!(omitted.argv, None);
    let spec: agents_hub::AcpAgentSpec = omitted.into();
    assert!(spec.argv.is_empty());
    let explicit: AcpAgentSpecView = nsh_core::element::from_json(&serde_json::json!({
        "id": "custom-acp",
        "program": "ls",
        "argv": ["--flag"]
    }))
    .expect("argv explicit");
    assert_eq!(explicit.argv, Some(vec!["--flag".to_owned()]));
    let built = AcpAgentSpecView::new("custom-acp".to_owned(), "ls".to_owned());
    assert_eq!(built.argv, None);
    let built = built.with_argv(vec!["--flag".to_owned()]);
    assert_eq!(built.argv, Some(vec!["--flag".to_owned()]));
}

#[cfg(all(feature = "acp", unix))]
struct ApprovalControl {
    requests: std::cell::RefCell<Vec<serde_json::Value>>,
    post_threads: std::cell::RefCell<Vec<std::thread::ThreadId>>,
    pending: std::cell::RefCell<Vec<nsh_core::element::JsCall>>,
    events: tokio::sync::mpsc::UnboundedSender<()>,
}

#[cfg(all(feature = "acp", unix))]
impl ApprovalControl {
    fn new() -> (std::rc::Rc<Self>, tokio::sync::mpsc::UnboundedReceiver<()>) {
        let (events, receiver) = tokio::sync::mpsc::unbounded_channel();
        (
            std::rc::Rc::new(Self {
                requests: std::cell::RefCell::new(Vec::new()),
                post_threads: std::cell::RefCell::new(Vec::new()),
                pending: std::cell::RefCell::new(Vec::new()),
                events,
            }),
            receiver,
        )
    }
}

#[cfg(all(feature = "acp", unix))]
struct ApprovalCallback {
    host: JsonTestHost,
    mode: String,
    control: std::rc::Rc<ApprovalControl>,
}

#[cfg(all(feature = "acp", unix))]
impl ApprovalCallback {
    fn handle(&self, mut call: nsh_core::element::JsCall) {
        if let Ok(args) = call.args(&self.host) {
            for arg in args {
                self.control
                    .requests
                    .borrow_mut()
                    .push(self.host.get(arg.into_raw()));
            }
        }
        self.control
            .post_threads
            .borrow_mut()
            .push(std::thread::current().id());
        match self.mode.as_str() {
            "allow_once" => self.respond(call, serde_json::json!({"kind": "allow_once"})),
            "deny_once" => self.respond(call, serde_json::json!({"kind": "deny_once"})),
            "cancel" => self.respond(call, serde_json::json!({"kind": "cancel"})),
            "user_input" => self.respond(
                call,
                serde_json::json!({"kind": "user_input", "text": "operator text"}),
            ),
            "error" => call.reply(Err(nsh_core::element::Exception::from(
                "approval callback threw".to_owned(),
            ))),
            "rejected" => call.reply(Err(nsh_core::element::Exception::from(
                "approval promise rejected".to_owned(),
            ))),
            "invalid" => self.respond(call, serde_json::json!({"kind": "unknown"})),
            "secret_error" => call.reply(Err(nsh_core::element::Exception::from(
                "policy\u{202e}failed: Bearer sk-live-secret-123456 token=ghp_secret12345 password=hunter2 secret=topsecret".to_owned(),
            ))),
            "secret_invalid" => self.respond(
                call,
                serde_json::json!({
                    "kind": "user_input",
                    "text": {
                        "authorization": "Bearer sk-live-secret-123456",
                        "token": "ghp_secret12345",
                    },
                }),
            ),
            "deferred" | "hang" => {
                self.control.pending.borrow_mut().push(call);
                let _ = self.control.events.send(());
            }
            other => panic!("unknown approval mode: {other}"),
        }
    }

    fn respond(&self, call: nsh_core::element::JsCall, decision: serde_json::Value) {
        let raw = self.host.put(decision);
        call.reply(Ok(nsh_core::element::JsIn::new(&self.host, raw)));
    }
}

#[cfg(all(feature = "acp", unix))]
impl nsh_core::element::CallbackHandle for ApprovalCallback {
    fn call_now(&self, call: nsh_core::element::JsCall) {
        self.handle(call);
    }
    fn post(&self, call: nsh_core::element::JsCall) {
        self.handle(call);
    }
}

type HostFunctions = std::rc::Rc<std::cell::RefCell<Vec<std::rc::Rc<dyn Fn()>>>>;

#[derive(Clone)]
struct JsonTestHost {
    values: std::rc::Rc<std::cell::RefCell<Vec<serde_json::Value>>>,
    functions: HostFunctions,
    frames: std::rc::Rc<std::cell::RefCell<Vec<serde_json::Value>>>,
    post_threads: std::rc::Rc<std::cell::RefCell<Vec<std::thread::ThreadId>>>,
    #[cfg(all(feature = "acp", unix))]
    approval: Option<std::rc::Rc<ApprovalControl>>,
}

impl JsonTestHost {
    fn new() -> Self {
        Self {
            values: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            functions: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            frames: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            post_threads: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            #[cfg(all(feature = "acp", unix))]
            approval: None,
        }
    }

    #[cfg(all(feature = "acp", unix))]
    fn with_approval(approval: std::rc::Rc<ApprovalControl>) -> Self {
        Self {
            values: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            functions: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            frames: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            post_threads: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            approval: Some(approval),
        }
    }

    fn frames(&self) -> Vec<serde_json::Value> {
        self.frames.borrow().clone()
    }

    fn post_threads(&self) -> Vec<std::thread::ThreadId> {
        self.post_threads.borrow().clone()
    }

    fn put(&self, value: serde_json::Value) -> nsh_core::element::JsRaw {
        let mut values = self.values.borrow_mut();
        values.push(value);
        nsh_core::element::JsRaw([(values.len() - 1) as u64, 0])
    }

    fn get(&self, raw: nsh_core::element::JsRaw) -> serde_json::Value {
        self.values.borrow()[raw.0[0] as usize].clone()
    }

    fn call_registered_listener(&self, signal: nsh_core::element::JsRaw) {
        let id = self
            .get(signal)
            .get("__listener")
            .and_then(serde_json::Value::as_u64)
            .expect("registered listener");
        let function = self
            .functions
            .borrow()
            .get(id as usize)
            .cloned()
            .expect("listener function");
        function();
    }
}

struct RecordingCallback {
    host: JsonTestHost,
    frames: std::rc::Rc<std::cell::RefCell<Vec<serde_json::Value>>>,
    post_threads: std::rc::Rc<std::cell::RefCell<Vec<std::thread::ThreadId>>>,
}

impl RecordingCallback {
    fn record(&self, call: &mut nsh_core::element::JsCall) {
        let Ok(args) = call.args(&self.host) else {
            return;
        };
        for arg in args {
            self.frames.borrow_mut().push(self.host.get(arg.into_raw()));
            self.post_threads
                .borrow_mut()
                .push(std::thread::current().id());
        }
    }
}

impl nsh_core::element::CallbackHandle for RecordingCallback {
    fn call_now(&self, mut call: nsh_core::element::JsCall) {
        self.record(&mut call);
    }
    fn post(&self, mut call: nsh_core::element::JsCall) {
        self.record(&mut call);
    }
}

impl nsh_core::element::JsHost for JsonTestHost {
    fn kind(&self, v: nsh_core::element::JsRaw) -> nsh_core::element::JsKind {
        use nsh_core::element::JsKind;
        match self.get(v) {
            serde_json::Value::Null => JsKind::Null,
            serde_json::Value::Bool(_) => JsKind::Bool,
            serde_json::Value::Number(_) => JsKind::Number,
            serde_json::Value::String(_) => JsKind::String,
            serde_json::Value::Array(_) => JsKind::Array,
            serde_json::Value::Object(_) => JsKind::Object,
        }
    }
    fn bool(&self, v: nsh_core::element::JsRaw) -> Option<bool> {
        self.get(v).as_bool()
    }
    fn number(&self, v: nsh_core::element::JsRaw) -> Option<f64> {
        self.get(v).as_f64()
    }
    fn string(&self, v: nsh_core::element::JsRaw) -> Option<String> {
        self.get(v).as_str().map(str::to_owned)
    }
    fn bytes(&self, _v: nsh_core::element::JsRaw) -> Option<Vec<u8>> {
        unimplemented!()
    }
    fn len(
        &self,
        v: nsh_core::element::JsRaw,
    ) -> Result<Option<usize>, nsh_core::element::PropError> {
        Ok(self.get(v).as_array().map(Vec::len))
    }
    fn index(
        &self,
        v: nsh_core::element::JsRaw,
        i: usize,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        let value = self
            .get(v)
            .as_array()
            .and_then(|items| items.get(i))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        Ok(self.put(value))
    }
    fn field(
        &self,
        v: nsh_core::element::JsRaw,
        key: &str,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        let value = self
            .get(v)
            .get(key)
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        Ok(self.put(value))
    }
    fn keys(
        &self,
        v: nsh_core::element::JsRaw,
    ) -> Result<Vec<String>, nsh_core::element::PropError> {
        Ok(self
            .get(v)
            .as_object()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default())
    }
    fn date(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
        unimplemented!()
    }
    fn to_json(
        &self,
        v: nsh_core::element::JsRaw,
    ) -> Result<nsh_core::JsonValue, nsh_core::element::PropError> {
        Ok(self.get(v))
    }
    fn describe(&self, v: nsh_core::element::JsRaw) -> String {
        self.get(v).to_string()
    }
    fn style(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Result<nsh_core::StylePatch, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn node(&self, _v: nsh_core::element::JsRaw) -> Option<nsh_core::NodeId> {
        unimplemented!()
    }
    fn node_value(&self, _id: nsh_core::NodeId) -> nsh_core::element::JsRaw {
        unimplemented!()
    }
    fn instance(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Option<std::rc::Rc<dyn nsh_core::element::ClassInstance>> {
        unimplemented!()
    }
    fn callback(
        &self,
        v: nsh_core::element::JsRaw,
    ) -> Option<std::rc::Rc<dyn nsh_core::element::CallbackHandle>> {
        let _ = v;
        #[cfg(all(feature = "acp", unix))]
        if let Some(mode) = self
            .get(v)
            .get("__approval")
            .and_then(serde_json::Value::as_str)
        {
            let control = self.approval.clone().expect("approval control");
            return Some(std::rc::Rc::new(ApprovalCallback {
                host: self.clone(),
                mode: mode.to_owned(),
                control,
            }));
        }
        Some(std::rc::Rc::new(RecordingCallback {
            host: self.clone(),
            frames: self.frames.clone(),
            post_threads: self.post_threads.clone(),
        }))
    }
    fn free(&self, _v: nsh_core::element::JsRaw) {}
    fn undefined(&self) -> nsh_core::element::JsRaw {
        self.put(serde_json::Value::Null)
    }
    fn null(&self) -> nsh_core::element::JsRaw {
        self.put(serde_json::Value::Null)
    }
    fn new_bool(&self, b: bool) -> nsh_core::element::JsRaw {
        self.put(serde_json::Value::Bool(b))
    }
    fn new_number(&self, n: f64) -> nsh_core::element::JsRaw {
        self.put(serde_json::json!(n))
    }
    fn new_string(
        &self,
        s: &str,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        Ok(self.put(serde_json::Value::String(s.to_owned())))
    }
    fn new_bytes(
        &self,
        _bytes: &[u8],
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn new_date(
        &self,
        _millis: f64,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn new_array(
        &self,
        items: Vec<nsh_core::element::JsRaw>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        let values: Vec<serde_json::Value> = items.into_iter().map(|item| self.get(item)).collect();
        Ok(self.put(serde_json::Value::Array(values)))
    }
    fn new_object(&self) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        Ok(self.put(serde_json::Value::Object(serde_json::Map::new())))
    }
    fn new_function(
        &self,
        f: Box<dyn Fn()>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        let mut functions = self.functions.borrow_mut();
        functions.push(std::rc::Rc::from(f));
        let id = functions.len() - 1;
        drop(functions);
        Ok(self.put(serde_json::json!({"__function": id})))
    }
    fn invoke(
        &self,
        v: nsh_core::element::JsRaw,
        name: &str,
        args: &[nsh_core::element::JsRaw],
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        use nsh_core::element::PropError;
        if name == "addEventListener" {
            let listener = args
                .get(1)
                .copied()
                .ok_or_else(|| PropError("missing listener".into()))?;
            let listener = self
                .get(listener)
                .get("__function")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| PropError("listener is not a function".into()))?;
            let mut values = self.values.borrow_mut();
            let target = values
                .get_mut(v.0[0] as usize)
                .ok_or_else(|| PropError("signal is not an object".into()))?;
            let map = target
                .as_object_mut()
                .ok_or_else(|| PropError("signal is not an object".into()))?;
            map.insert("__listener".to_owned(), serde_json::Value::from(listener));
            drop(values);
            return Ok(self.put(serde_json::Value::Null));
        }
        Err(PropError(format!("method {name} is not available")))
    }
    fn set_field(
        &self,
        obj: nsh_core::element::JsRaw,
        key: &str,
        value: nsh_core::element::JsRaw,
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
    fn json(
        &self,
        v: &nsh_core::JsonValue,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        Ok(self.put(v.clone()))
    }
    fn wrap(
        &self,
        _instance: std::rc::Rc<dyn nsh_core::element::ClassInstance>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn arg(&self, _i: usize) -> nsh_core::element::JsRaw {
        unimplemented!()
    }
    fn this(&self) -> nsh_core::element::JsRaw {
        unimplemented!()
    }
    fn construct(
        &self,
        _instance: std::rc::Rc<dyn nsh_core::element::ClassInstance>,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
}

fn to_json<T: nsh_core::element::JsValue>(value: &T) -> serde_json::Value {
    let host = JsonTestHost::new();
    let raw = nsh_core::element::JsValue::to_js(value, &host)
        .expect("encode JS value")
        .into_raw();
    host.get(raw)
}

#[test]
fn probe_view_serializes_support_levels_without_host_details() {
    use agents_hub::Capabilities;
    use agents_hub_nshm::{CapabilitySupportView, ProbeView, RuntimeView};

    let negotiated = Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        ..Capabilities::default()
    };
    let support = agents_hub::CapabilitySupportSet {
        streaming: agents_hub::CapabilitySupport::Supported,
        cancel: agents_hub::CapabilitySupport::Supported,
        permission_policy: agents_hub::CapabilitySupport::Supported,
        mcp_injection: agents_hub::CapabilitySupport::NotImplemented,
        resume: agents_hub::CapabilitySupport::Unobserved,
    };
    let view = ProbeView::new(
        RuntimeView {
            handle: "rt_0123456789abcdef0123456789abcdef".to_owned(),
            entry: "test-runtime".to_owned(),
        },
        agents_hub_nshm::DriverId::Acp,
        SessionProfileView::PureReasoning,
        negotiated.into(),
        CapabilitySupportView::from(support),
        vec![
            SessionProfileView::Agentic,
            SessionProfileView::PureReasoning,
        ],
        agents_hub::PureReasoningSupport::all(agents_hub::CapabilitySupport::Supported).into(),
        agents_hub::StructuredShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported)
            .into(),
        agents_hub_nshm::HostAuthStatus::Unobserved,
        12.5,
    );
    let json = to_json(&view);
    assert_eq!(json["runtime"]["entry"], "test-runtime");
    assert_eq!(json["driver"], "acp");
    assert_eq!(json["profile"], "pure_reasoning");
    assert_eq!(json["negotiated"]["permissionPolicy"], true);
    assert_eq!(
        json["negotiated"],
        serde_json::json!({
            "streaming": true,
            "cancel": true,
            "permissionPolicy": true,
            "mcpInjection": false,
            "resume": false,
        })
    );
    assert_eq!(
        json["support"],
        serde_json::json!({
            "streaming": "supported",
            "cancel": "supported",
            "permissionPolicy": "supported",
            "mcpInjection": "not_implemented",
            "resume": "unobserved",
        })
    );
    assert_eq!(
        json["supportedProfiles"],
        serde_json::json!(["agentic", "pure_reasoning"])
    );
    assert_eq!(
        json["pureReasoningSupport"],
        serde_json::json!({
            "zeroToolSeal": "supported",
            "destinationAttestation": "supported",
        })
    );
    assert_eq!(
        json["structuredShotSupport"],
        serde_json::json!({
            "outputSchema": "protocol_unsupported",
        })
    );
    assert_eq!(json["handshakeMs"], 12.5);
    assert_eq!(json["hostAuth"], "unobserved");
    let text = json.to_string();
    for forbidden in [
        "/",
        "--",
        "command",
        "shell",
        "path",
        "exec",
        "spawn",
        "environ",
        "credential",
        "pid",
    ] {
        assert!(
            !text.contains(forbidden),
            "probe view leaks a forbidden term"
        );
    }
}

#[test]
fn model_catalog_view_serializes_without_host_details() {
    use agents_hub_nshm::{ModelCatalogView, ModelView, ProviderView};

    let view = ModelCatalogView::new(
        vec![ProviderView::new(
            "test".to_owned(),
            vec![ModelView::new(
                "test-model".to_owned(),
                Some("test".to_owned()),
                Some("https://test.invalid".to_owned()),
            )],
        )],
        agents_hub_nshm::CatalogSource::OmpRpcAvailableModels,
        false,
        Some("test_managed_destination".to_owned()),
    );
    let json = to_json(&view);
    assert_eq!(json["providers"][0]["id"], "test");
    assert_eq!(json["providers"][0]["models"][0]["modelId"], "test-model");
    assert_eq!(json["providers"][0]["models"][0]["api"], "test");
    assert_eq!(
        json["providers"][0]["models"][0]["baseUrl"],
        "https://test.invalid"
    );
    assert_eq!(json["source"], "omp_rpc_available_models");
    assert_eq!(json["customizable"], false);
    assert_eq!(json["readonlyReason"], "test_managed_destination");

    let text = json.to_string();
    let without_url = text.replace("https://test.invalid", "");
    assert!(
        !without_url.contains('/'),
        "unexpected path separator in catalog"
    );
    assert!(!text.contains("--"), "unexpected flag in catalog");
    for name in ["HOME", "PATH", "SHELL", "USER", "TMPDIR"] {
        assert!(!text.contains(name), "environment name leaked into catalog");
    }
}

#[cfg(unix)]
mod acp_frame_boundary {
    use std::sync::{Arc, Mutex};

    use agents_hub::manifest::Entry;
    use agents_hub::{
        AbortObservation, Attestation, Capabilities, Cleanup, Driver, DriverId, FrameSink,
        LeaderExit, ProfileBinding, ReclaimProof, ReclaimReason, Refusal, Refused, RuntimeHandle,
        RuntimeRegistry, Session as DriverSession, SessionHandle, SessionOptions, SessionProfile,
        StopReason, Transport, TreeExit, TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime,
    };
    use agents_hub_nshm::{
        AgentsHub, ContractView, ExtraRuntime, FrameView, Session, SessionProfileView,
        TurnRequestView,
    };
    use async_trait::async_trait;
    use nsh_core::element::{Arg, Callback, Instance, JsIn};
    use serde_json::json;

    use super::JsonTestHost;

    #[derive(Default)]
    struct Captured {
        options: Mutex<Option<CapturedOptions>>,
        options_debug: Mutex<Option<String>>,
        request: Mutex<Option<TurnRequest>>,
        steer: Mutex<Option<String>>,
        set_model: Mutex<Option<agents_hub::ModelSelection>>,
    }

    #[derive(Default)]
    struct CapturedOptions {
        sandbox_policy: agents_hub::SandboxPolicy,
        instructions: Option<String>,
        max_turns: Option<u32>,
        env: Vec<(String, String)>,
        model: Option<agents_hub::ModelSelection>,
        reasoning_effort: Option<String>,
        resume: Option<String>,
        persist_session: bool,
        mcp_servers: Vec<agents_hub::McpServer>,
    }

    struct FrameDriver {
        frames: Vec<TurnFrame>,
        capture: Arc<Captured>,
        resume_token: Option<String>,
        steer_refusal: Option<Refusal>,
    }

    #[async_trait]
    impl Driver for FrameDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-acp-frame-boundary".to_owned(),
                args: Vec::new(),
            }
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                permission_policy: true,
                mcp_injection: true,
                resume: true,
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        fn supports_model_selection(&self) -> bool {
            true
        }

        fn supports_reasoning_effort(&self) -> bool {
            true
        }

        fn supports_multimodal(&self) -> bool {
            true
        }

        fn supports_steering(&self) -> bool {
            true
        }

        fn supports_sandbox_policy(&self) -> bool {
            true
        }

        fn supports_instructions(&self) -> bool {
            true
        }

        fn supports_max_turns(&self) -> bool {
            true
        }

        fn supports_session_env(&self) -> bool {
            true
        }

        fn supports_persist_session(&self) -> bool {
            true
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<agents_hub::ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            *self.capture.options_debug.lock().expect("options debug") =
                Some(format!("{options:?}"));
            *self.capture.options.lock().expect("options") = Some(CapturedOptions {
                sandbox_policy: options.sandbox_policy,
                instructions: options.instructions.clone(),
                max_turns: options.max_turns,
                env: options.env.clone(),
                model: options.model.clone(),
                reasoning_effort: options.reasoning_effort.clone(),
                resume: options.resume.clone(),
                persist_session: options.persist_session,
                mcp_servers: options.mcp_servers.clone(),
            });
            Ok(Box::new(FrameSession {
                frames: self.frames.clone(),
                capture: Arc::clone(&self.capture),
                resume_token: self.resume_token.clone(),
                steer_refusal: self.steer_refusal,
            }))
        }
    }

    struct FrameSession {
        frames: Vec<TurnFrame>,
        capture: Arc<Captured>,
        resume_token: Option<String>,
        steer_refusal: Option<Refusal>,
    }

    #[async_trait]
    impl DriverSession for FrameSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                permission_policy: true,
                mcp_injection: true,
                resume: true,
            }
        }

        fn resume_token(&self) -> Option<String> {
            self.resume_token.clone()
        }

        async fn set_model(&self, selection: agents_hub::ModelSelection) -> Result<(), Refused> {
            *self.capture.set_model.lock().expect("set model") = Some(selection);
            Ok(())
        }

        async fn steer(&self, prompt: String) -> Result<(), Refused> {
            *self.capture.steer.lock().expect("steer") = Some(prompt);
            match &self.steer_refusal {
                Some(refusal) => Err((*refusal).into()),
                None => Ok(()),
            }
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            request: TurnRequest,
            sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            *self.capture.request.lock().expect("request") = Some(request);
            for frame in &self.frames {
                sink.push(frame.clone())?;
            }
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Ok(ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Failed {
                    detail: "session did not run reclaim".to_owned(),
                },
            ))
        }
    }

    async fn frame_hub(
        frames: Vec<TurnFrame>,
    ) -> (
        Instance<AgentsHub>,
        agents_hub_nshm::RuntimeView,
        tempfile::TempDir,
    ) {
        let (instance, runtime, directory, _capture) = frame_hub_with(frames, None).await;
        (instance, runtime, directory)
    }

    async fn frame_hub_with(
        frames: Vec<TurnFrame>,
        steer_refusal: Option<Refusal>,
    ) -> (
        Instance<AgentsHub>,
        agents_hub_nshm::RuntimeView,
        tempfile::TempDir,
        Arc<Captured>,
    ) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("tempdir");
        let script = directory.path().join("acp-frame-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("script mode");
        let transport = Transport::Rpc {
            protocol: "agents-hub-acp-frame-boundary".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )];
        let entry = Entry::new(
            "acp-frame-boundary".to_owned(),
            None,
            None,
            Vec::new(),
            bindings.clone(),
            None,
        );
        let runtime =
            VerifiedRuntime::verify("acp-frame-boundary".to_owned(), bindings, None, &script)
                .expect("verified runtime");
        let capture = Arc::new(Captured::default());
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(FrameDriver {
                frames,
                capture: Arc::clone(&capture),
                resume_token: Some("resume-token-1".to_owned()),
                steer_refusal,
            }) as Arc<dyn Driver>],
            directory.path(),
            vec![ExtraRuntime::new(entry, runtime)],
        );
        let instance = Instance::new(hub);
        let discovery = AgentsHub::discover(instance.clone(), None)
            .await
            .expect("discover frame runtime");
        let runtime = discovery
            .runtimes
            .iter()
            .find(|runtime| runtime.entry == "acp-frame-boundary")
            .cloned()
            .expect("frame runtime view");
        (instance, runtime, directory, capture)
    }

    fn recording_callback(host: &JsonTestHost) -> Callback<FrameView, ()> {
        let raw = host.put(serde_json::Value::Null);
        <Callback<FrameView, ()> as Arg>::from_js(JsIn::new(host, raw)).expect("recording callback")
    }

    async fn run_session_frames(frames: Vec<TurnFrame>) -> Vec<serde_json::Value> {
        let (instance, runtime, _directory) = frame_hub(frames).await;
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime,
            ContractView::new(SessionProfileView::Agentic),
        )
        .await
        .expect("open session");
        let session = Instance::new(session);
        let host = JsonTestHost::new();
        let callback = recording_callback(&host);
        let outcome = Session::turn(
            session.clone(),
            TurnRequestView::new("hello".to_owned()),
            Some(callback),
            None,
        )
        .await
        .expect("turn");
        assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
        let recorded = host.frames();
        let proof = Session::close(session).await.expect("close session");
        assert_eq!(proof.survivors, 0);
        AgentsHub::close(instance).await.expect("close hub");
        recorded
    }

    #[tokio::test]
    async fn run_once_preserves_acp_plan_and_resolves_prefixed_tool_names() {
        let frames = vec![
            TurnFrame::Status {
                message: "1. Inspect the workspace\n2. Apply the fix".to_owned(),
            },
            TurnFrame::ToolCall {
                id: "call-1".to_owned(),
                name: "mcp:github/create_issue".to_owned(),
                input: json!({"title": "bug"}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-1".to_owned(),
                output: "created".to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCall {
                id: "call-2".to_owned(),
                name: "Run the fixture tool".to_owned(),
                input: json!({}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-2".to_owned(),
                output: "ran".to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCall {
                id: "call-3".to_owned(),
                name: "server/tool:v1".to_owned(),
                input: json!({}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-3".to_owned(),
                output: "ok".to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::Status {
                message: "working".to_owned(),
            },
        ];
        let (instance, runtime, _directory) = frame_hub(frames).await;
        let host = JsonTestHost::new();
        let callback = recording_callback(&host);
        let result = AgentsHub::run_once(
            instance.clone(),
            runtime,
            ContractView::new(SessionProfileView::Agentic),
            TurnRequestView::new("hello".to_owned()),
            Some(callback),
            None,
        )
        .await
        .expect("run once");
        assert_eq!(
            result.outcome.stop.reason,
            agents_hub_nshm::StopReason::EndTurn
        );
        assert_eq!(result.proof.survivors, 0);
        assert_eq!(
            host.frames(),
            vec![
                json!({"seq": 1.0, "kind": "plan", "text": "1. Inspect the workspace\n2. Apply the fix"}),
                json!({"seq": 2.0, "kind": "tool_call", "id": "call-1", "name": "mcp:github/create_issue", "input": {"title": "bug"}}),
                json!({"seq": 3.0, "kind": "tool_call_update", "id": "call-1", "output": "created"}),
                json!({"seq": 4.0, "kind": "tool_call", "id": "call-2", "name": "Run the fixture tool", "input": {}}),
                json!({"seq": 5.0, "kind": "tool_call_update", "id": "call-2", "output": "ran"}),
                json!({"seq": 6.0, "kind": "tool_call", "id": "call-3", "name": "server/tool:v1", "input": {}}),
                json!({"seq": 7.0, "kind": "tool_call_update", "id": "call-3", "output": "ok"}),
                json!({"seq": 8.0, "kind": "plan", "text": "working"}),
            ]
        );
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn session_turn_preserves_tool_ids_and_rejects_structural_metadata() {
        let invalid_ids = vec![
            "x".repeat(65 * 1024),
            "bad\nid".to_owned(),
            "bad\u{202e}id".to_owned(),
            "bad\u{2028}id".to_owned(),
        ];
        let long_run = "a".repeat(48);
        let padded_token = format!("?{}%74oken=canary", "ab-".repeat(30));
        let spaced_sig = format!("?{}sig=canary", " ".repeat(70));
        let payload_ids = vec![
            "/opt/tool/config".to_owned(),
            "password: hunter2".to_owned(),
            "gho_abcdefghijklmnopqrstuvwxyz".to_owned(),
            long_run,
            padded_token,
            spaced_sig,
            "call/../x".to_owned(),
            "a:1".to_owned(),
            "toolu_01A09q90qw90lq917835lq9".to_owned(),
            "call_abc123".to_owned(),
            "550e8400-e29b-41d4-a716-446655440000".to_owned(),
        ];
        let mut frames = Vec::new();
        for id in &invalid_ids {
            frames.push(TurnFrame::ToolCall {
                id: id.clone(),
                name: "read".to_owned(),
                input: json!({}),
            });
        }
        for id in &payload_ids {
            frames.push(TurnFrame::ToolCall {
                id: id.clone(),
                name: "read".to_owned(),
                input: json!({}),
            });
            frames.push(TurnFrame::ToolCallUpdate {
                id: id.clone(),
                output: "ok".to_owned(),
                status: None,
                is_error: None,
                exit_code: None,
                diff: None,
            });
        }
        frames.push(TurnFrame::ToolCallUpdate {
            id: "bad\nid".to_owned(),
            output: "ok".to_owned(),
            status: None,
            is_error: None,
            exit_code: None,
            diff: None,
        });
        let frames = run_session_frames(frames).await;
        assert_eq!(frames.len(), invalid_ids.len() + payload_ids.len() * 2 + 1);
        for (index, frame) in frames[..invalid_ids.len()].iter().enumerate() {
            assert_eq!(frame["kind"], "status");
            assert_eq!(frame["message"], "failed");
            assert_eq!(frame["seq"].as_f64(), Some(index as f64 + 1.0));
        }
        for (index, id) in payload_ids.into_iter().enumerate() {
            let call = &frames[invalid_ids.len() + index * 2];
            assert_eq!(call["kind"], "tool_call");
            assert_eq!(call["id"], id);
            let update = &frames[invalid_ids.len() + index * 2 + 1];
            assert_eq!(update["kind"], "tool_call_update");
            assert_eq!(update["id"], id);
        }
        let last = &frames[frames.len() - 1];
        assert_eq!(last["kind"], "status");
        assert_eq!(last["message"], "failed");
    }

    #[tokio::test]
    async fn session_turn_preserves_plan_text_payloads_within_the_opaque_boundary() {
        let messages = [
            "## Token budget\n- 40k tokens",
            "## Key risks\n- release hold",
            "edit ./Cargo.toml",
            "https://example.invalid/docs?sort-key=asc#key-concepts",
            "password: hunter2",
            "auth: token-value",
            "/opt/tool/config",
            "see /etc/passwd",
            "C:/data/config.json",
            "read ../secret",
            "gho_abcdefghijklmnopqrstuvwxyz",
            "sk-live-4f9a2c7b8d1e6f0a",
            "https://user:pass@example.invalid/path",
            "参见（https://example.invalid/x）",
            "→https://example.invalid/x",
            "🚀https://example.invalid/x",
            "https://example.invalid/a(b)/c?view=full",
        ];
        let frames: Vec<TurnFrame> = messages
            .iter()
            .map(|message| TurnFrame::Status {
                message: (*message).to_owned(),
            })
            .collect();
        let recorded = run_session_frames(frames).await;
        let expected: Vec<serde_json::Value> = messages
            .iter()
            .enumerate()
            .map(|(index, message)| {
                json!({"seq": index as f64 + 1.0, "kind": "plan", "text": message})
            })
            .collect();
        assert_eq!(recorded, expected);
        let serialized = serde_json::Value::Array(recorded).to_string();
        assert!(!serialized.contains("[redacted]"));
        assert!(!serialized.contains("\"failed\""));
    }

    #[tokio::test]
    async fn disposed_session_turn_and_cancel_throw_parseable_handle_closed() {
        let (instance, runtime, _directory) = frame_hub(Vec::new()).await;
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime,
            ContractView::new(SessionProfileView::Agentic),
        )
        .await
        .expect("open session");
        let session = Instance::new(session);
        session.dispose();

        let error = Session::turn(
            session.clone(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect_err("disposed turn");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
        super::assert_handle_closed_refusal(&error);
        let error = Session::cancel(session).await.expect_err("disposed cancel");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
        super::assert_handle_closed_refusal(&error);
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn session_turn_maps_plan_and_structured_tool_call_update_losslessly() {
        let large_input = "x".repeat(300 * 1024);
        let large_output = "y".repeat(300 * 1024);
        let frames = vec![
            TurnFrame::Plan {
                text: "## Plan\n1. Inspect\n2. Patch".to_owned(),
            },
            TurnFrame::ToolCall {
                id: "call-1".to_owned(),
                name: "write".to_owned(),
                input: json!({"data": large_input}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-1".to_owned(),
                output: large_output.clone(),
                status: Some(agents_hub::ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: Some(0),
                diff: Some("--- a\n+++ b".to_owned()),
            },
        ];
        let frames = run_session_frames(frames).await;
        assert_eq!(frames.len(), 3);
        assert_eq!(
            frames[0],
            json!({"seq": 1.0, "kind": "plan", "text": "## Plan\n1. Inspect\n2. Patch"})
        );
        assert_eq!(
            frames[1],
            json!({"seq": 2.0, "kind": "tool_call", "id": "call-1", "name": "write", "input": {"data": large_input}})
        );
        assert_eq!(frames[2]["seq"], 3.0);
        assert_eq!(frames[2]["kind"], "tool_call_update");
        assert_eq!(frames[2]["id"], "call-1");
        assert_eq!(frames[2]["output"], large_output);
        assert_eq!(frames[2]["status"], "completed");
        assert_eq!(frames[2]["isError"], false);
        assert_eq!(frames[2]["exitCode"], 0.0);
        assert_eq!(frames[2]["diff"], "--- a\n+++ b");
        assert_eq!(frames[2].as_object().expect("object").len(), 8);
    }

    #[tokio::test]
    async fn session_turn_streams_more_than_8192_frames_without_failure() {
        let frames: Vec<TurnFrame> = (0..8193)
            .map(|_| TurnFrame::Text {
                delta: "x".to_owned(),
            })
            .collect();
        let frames = run_session_frames(frames).await;
        assert_eq!(frames.len(), 8193);
        assert!(frames.iter().all(|frame| frame["kind"] == "text"));
        assert_eq!(frames[0]["seq"], 1.0);
        assert_eq!(frames[8192]["seq"], 8193.0);
    }

    #[tokio::test]
    async fn open_session_projects_contract_fields_and_redacts_env_values() {
        use agents_hub_nshm::{EnvVarView, McpServerView, ModelSelectionView, SandboxPolicyView};

        let (instance, runtime, _directory, capture) = frame_hub_with(Vec::new(), None).await;
        let contract = ContractView::new(SessionProfileView::Agentic)
            .with_sandbox_policy(Some(SandboxPolicyView::WorkspaceWrite))
            .with_instructions(Some("keep changes small".to_owned()))
            .with_max_turns(Some(4))
            .with_env(Some(vec![EnvVarView::new(
                "API_TOKEN".to_owned(),
                "super-secret-env-value".to_owned(),
            )]))
            .with_model(Some(
                ModelSelectionView::new("model-1".to_owned())
                    .with_reasoning_effort(Some("low".to_owned())),
            ))
            .with_resume(Some("resume-token-0".to_owned()))
            .with_mcp_servers(Some(vec![McpServerView::Http {
                name: "remote".to_owned(),
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
            }]));
        let session = AgentsHub::open_session(instance.clone(), runtime, contract)
            .await
            .expect("open session");
        let session = Instance::new(session);
        let options = capture
            .options
            .lock()
            .expect("options")
            .take()
            .expect("captured options");
        assert_eq!(
            options.sandbox_policy,
            agents_hub::SandboxPolicy::WorkspaceWrite
        );
        assert_eq!(options.instructions.as_deref(), Some("keep changes small"));
        assert_eq!(options.max_turns, Some(4));
        assert_eq!(
            options.env,
            vec![("API_TOKEN".to_owned(), "super-secret-env-value".to_owned())]
        );
        assert_eq!(
            options
                .model
                .as_ref()
                .and_then(|model| model.reasoning_effort.as_deref()),
            Some("low")
        );
        assert_eq!(options.resume.as_deref(), Some("resume-token-0"));
        assert_eq!(options.mcp_servers.len(), 1);
        assert_eq!(
            options.mcp_servers[0].transport,
            agents_hub::McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
                header_env_keys: vec!["MCP_AUTH_TOKEN".to_owned()],
            }
        );
        let debug = capture
            .options_debug
            .lock()
            .expect("options debug")
            .clone()
            .expect("captured options debug");
        assert!(debug.contains("API_TOKEN"), "options debug missed env key");
        assert!(
            !debug.contains("super-secret-env-value"),
            "kernel options debug leaked env value"
        );
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn open_session_forwards_model_free_reasoning_effort() {
        let parsed: ContractView = nsh_core::element::from_json(&json!({
            "profile": "agentic",
            "reasoningEffort": "high"
        }))
        .expect("model-free reasoning effort parses");
        assert_eq!(parsed.reasoning_effort.as_deref(), Some("high"));
        let (instance, runtime, _directory, capture) = frame_hub_with(Vec::new(), None).await;
        let contract = ContractView::new(SessionProfileView::Agentic)
            .with_reasoning_effort(Some("high".to_owned()));
        let session = AgentsHub::open_session(instance.clone(), runtime, contract)
            .await
            .expect("open session with model-free reasoning effort");
        let session = Instance::new(session);
        let options = capture
            .options
            .lock()
            .expect("options")
            .take()
            .expect("captured options");
        assert_eq!(options.reasoning_effort.as_deref(), Some("high"));
        assert!(options.model.is_none(), "model must stay unset");
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn open_session_refuses_conflicting_reasoning_effort() {
        use agents_hub_nshm::ModelSelectionView;

        let (instance, runtime, _directory, _capture) = frame_hub_with(Vec::new(), None).await;
        let contract = ContractView::new(SessionProfileView::Agentic)
            .with_reasoning_effort(Some("high".to_owned()))
            .with_model(Some(
                ModelSelectionView::new("model-1".to_owned())
                    .with_reasoning_effort(Some("low".to_owned())),
            ));
        let error = match AgentsHub::open_session(instance.clone(), runtime, contract).await {
            Ok(_) => panic!("conflicting reasoning effort must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn open_session_refuses_invalid_env_without_leaking_value() {
        use agents_hub_nshm::EnvVarView;

        let (instance, runtime, _directory, _capture) = frame_hub_with(Vec::new(), None).await;
        let contract =
            ContractView::new(SessionProfileView::Agentic).with_env(Some(vec![EnvVarView::new(
                "BAD=KEY".to_owned(),
                "super-secret-env-value".to_owned(),
            )]));
        let error = match AgentsHub::open_session(instance.clone(), runtime, contract).await {
            Ok(_) => panic!("invalid env overlay must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        assert!(
            !error.message().contains("super-secret-env-value"),
            "refusal leaked env value"
        );
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn session_resume_token_and_steer_success_and_refusal_paths() {
        let (instance, runtime, _directory, capture) = frame_hub_with(Vec::new(), None).await;
        let session = Instance::new(
            AgentsHub::open_session(
                instance.clone(),
                runtime,
                ContractView::new(SessionProfileView::Agentic),
            )
            .await
            .expect("open session"),
        );
        assert_eq!(
            Session::resume_token(session.clone()).expect("resume token"),
            Some("resume-token-1".to_owned())
        );
        Session::steer(session.clone(), "focus on tests".to_owned())
            .await
            .expect("steer");
        assert_eq!(
            capture.steer.lock().expect("steer").as_deref(),
            Some("focus on tests")
        );
        Session::close(session.clone())
            .await
            .expect("close session");
        let error = Session::resume_token(session.clone()).expect_err("disposed resume token");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
        let error = Session::steer(session, "late".to_owned())
            .await
            .expect_err("disposed steer");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
        AgentsHub::close(instance).await.expect("close hub");

        let (instance, runtime, _directory, _capture) =
            frame_hub_with(Vec::new(), Some(Refusal::Unsupported)).await;
        let session = Instance::new(
            AgentsHub::open_session(
                instance.clone(),
                runtime,
                ContractView::new(SessionProfileView::Agentic),
            )
            .await
            .expect("open refusing session"),
        );
        let error = Session::steer(session.clone(), "no".to_owned())
            .await
            .expect_err("unsupported steer must refuse");
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn open_session_forwards_persist_session_for_resume_tokens() {
        let (instance, runtime, _directory, capture) = frame_hub_with(Vec::new(), None).await;
        let default_session = Instance::new(
            AgentsHub::open_session(
                instance.clone(),
                runtime.clone(),
                ContractView::new(SessionProfileView::Agentic),
            )
            .await
            .expect("open default session"),
        );
        assert!(
            !capture
                .options
                .lock()
                .expect("options")
                .as_ref()
                .expect("captured options")
                .persist_session
        );
        Session::close(default_session)
            .await
            .expect("close default session");

        let session = Instance::new(
            AgentsHub::open_session(
                instance.clone(),
                runtime,
                ContractView::new(SessionProfileView::Agentic).with_persist_session(Some(true)),
            )
            .await
            .expect("open persistent session"),
        );
        assert!(
            capture
                .options
                .lock()
                .expect("options")
                .as_ref()
                .expect("captured options")
                .persist_session
        );
        assert_eq!(
            Session::resume_token(session.clone()).expect("resume token"),
            Some("resume-token-1".to_owned())
        );
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn session_set_model_passes_through_reasoning_effort_literals() {
        use agents_hub_nshm::ModelSelectionView;

        let (instance, runtime, _directory, capture) = frame_hub_with(Vec::new(), None).await;
        let session = Instance::new(
            AgentsHub::open_session(
                instance.clone(),
                runtime,
                ContractView::new(SessionProfileView::Agentic),
            )
            .await
            .expect("open session"),
        );
        for effort in ["off", "none", "low"] {
            Session::set_model(
                session.clone(),
                ModelSelectionView::new("model-1".to_owned())
                    .with_reasoning_effort(Some(effort.to_owned())),
            )
            .await
            .expect("set model");
            let selection = capture
                .set_model
                .lock()
                .expect("set model")
                .clone()
                .expect("captured selection");
            assert_eq!(selection.model_id, "model-1");
            assert_eq!(selection.reasoning_effort.as_deref(), Some(effort));
        }
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn session_turn_projects_multimodal_attachments_and_rejects_invalid_ones() {
        use agents_hub_nshm::ContentBlockView;

        let (instance, runtime, _directory, capture) = frame_hub_with(Vec::new(), None).await;
        let session = Instance::new(
            AgentsHub::open_session(
                instance.clone(),
                runtime,
                ContractView::new(SessionProfileView::Agentic),
            )
            .await
            .expect("open session"),
        );
        let request = TurnRequestView::new("describe".to_owned()).with_attachments(vec![
            ContentBlockView::ImageBase64 {
                media_type: "image/png".to_owned(),
                data: "AAAA".to_owned(),
            },
            ContentBlockView::FileRef {
                path: "notes.txt".to_owned(),
                mime_type: None,
            },
        ]);
        Session::turn(session.clone(), request, None, None)
            .await
            .expect("multimodal turn");
        let captured = capture
            .request
            .lock()
            .expect("request")
            .take()
            .expect("captured turn request");
        assert_eq!(
            captured,
            TurnRequest::Multimodal {
                content: vec![
                    agents_hub::ContentBlock::text("describe"),
                    agents_hub::ContentBlock::image_base64("image/png", "AAAA"),
                    agents_hub::ContentBlock::file_ref("notes.txt", None),
                ],
            }
        );
        let error = Session::turn(
            session.clone(),
            TurnRequestView::new("describe".to_owned()).with_attachments(vec![
                ContentBlockView::ImagePath {
                    path: String::new(),
                },
            ]),
            None,
            None,
        )
        .await
        .expect_err("empty attachment path must be refused");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        assert!(
            capture.request.lock().expect("request").is_none(),
            "invalid attachment must not reach the driver"
        );
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }
}

#[test]
fn usage_view_projects_rich_usage_fields() {
    let outcome = agents_hub::TurnOutcome {
        stop: agents_hub::StopReason::EndTurn,
        usage: Some(agents_hub::Usage {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: Some(3),
            cache_write_tokens: Some(4),
            reasoning_tokens: Some(5),
            cost_usd: Some(0.0125),
            context_window_used: Some(900),
            context_window_size: Some(200_000),
        }),
    };
    let view = agents_hub_nshm::TurnOutcomeView::from(outcome);
    assert_eq!(
        to_json(&view),
        serde_json::json!({
            "stop": {"reason": "end_turn"},
            "usage": {
                "inputTokens": 10.0,
                "outputTokens": 20.0,
                "cacheReadTokens": 3.0,
                "cacheWriteTokens": 4.0,
                "reasoningTokens": 5.0,
                "costUsd": 0.0125,
                "contextWindowUsed": 900.0,
                "contextWindowSize": 200000.0
            }
        })
    );
}

#[test]
fn usage_frame_serializes_exact_usage_view_with_kind_and_seq() {
    use agents_hub_nshm::{FrameView, UsageView};

    let frame = FrameView::Usage {
        seq: 3,
        usage: UsageView {
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: Some(3),
            cache_write_tokens: Some(4),
            reasoning_tokens: Some(5),
            cost_usd: Some(0.0125),
            context_window_used: Some(900),
            context_window_size: Some(200_000),
        },
    };
    assert_eq!(frame.seq(), 3);
    assert_eq!(
        to_json(&frame),
        serde_json::json!({
            "kind": "usage",
            "seq": 3.0,
            "usage": {
                "inputTokens": 10.0,
                "outputTokens": 20.0,
                "cacheReadTokens": 3.0,
                "cacheWriteTokens": 4.0,
                "reasoningTokens": 5.0,
                "costUsd": 0.0125,
                "contextWindowUsed": 900.0,
                "contextWindowSize": 200000.0
            }
        })
    );
}

#[test]
fn failure_stage_matches_core_literals_and_parses_all_stages() {
    use agents_hub::FailureStage as CoreFailureStage;
    use agents_hub_nshm::FailureStage;
    use nsh_core::element::PropEnum;

    for (core, view, literal) in [
        (
            CoreFailureStage::Discovery,
            FailureStage::Discovery,
            "discovery",
        ),
        (CoreFailureStage::Trust, FailureStage::Trust, "trust"),
        (CoreFailureStage::Spawn, FailureStage::Spawn, "spawn"),
        (CoreFailureStage::Startup, FailureStage::Startup, "startup"),
        (
            CoreFailureStage::Initialize,
            FailureStage::Initialize,
            "initialize",
        ),
        (
            CoreFailureStage::SessionNew,
            FailureStage::SessionNew,
            "session_new",
        ),
        (
            CoreFailureStage::AuthCheck,
            FailureStage::AuthCheck,
            "auth_check",
        ),
        (
            CoreFailureStage::PreludeSeal,
            FailureStage::PreludeSeal,
            "prelude_seal",
        ),
        (
            CoreFailureStage::PromptDispatch,
            FailureStage::PromptDispatch,
            "prompt_dispatch",
        ),
        (CoreFailureStage::Stream, FailureStage::Stream, "stream"),
        (
            CoreFailureStage::Approval,
            FailureStage::Approval,
            "approval",
        ),
        (CoreFailureStage::Cancel, FailureStage::Cancel, "cancel"),
        (CoreFailureStage::Reclaim, FailureStage::Reclaim, "reclaim"),
        (CoreFailureStage::Catalog, FailureStage::Catalog, "catalog"),
    ] {
        assert_eq!(view.as_str(), literal);
        assert_eq!(view.js_name(), literal);
        assert_eq!(FailureStage::from(core), view);
        assert_eq!(FailureStage::parse(literal), Some(view));
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    assert_eq!(FailureStage::parse("bogus"), None);
    assert_eq!(FailureStage::parse("STREAM"), None);
    assert_eq!(FailureStage::parse("/private/bin/tool"), None);
}

#[test]
fn refusal_diagnostics_propagate_without_changing_refusal_view() {
    use agents_hub::{FailureStage as CoreFailureStage, Refusal, Refused};
    use agents_hub_nshm::{FailureStage, RefusalCode, RefusalDiagnosticProbe, RefusalProbe};

    let error = agents_hub_nshm::refusal_to_js_error(
        Refused::from(Refusal::ProtocolError)
            .with_prompt_dispatched(true)
            .with_stage(CoreFailureStage::Stream)
            .with_exit_code(17)
            .with_protocol_code(-32000),
    );
    let message = error.message().to_owned();
    let nsh_core::element::JsError::Fields(fields) = &error else {
        panic!("diagnostic refusal must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("PROTOCOL_ERROR"))
    );
    assert_eq!(
        fields.field("promptDispatched"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(fields.field("stage"), Some(&serde_json::json!("stream")));
    assert_eq!(fields.field("exitCode"), Some(&serde_json::json!(17)));
    assert_eq!(
        fields.field("protocolCode"),
        Some(&serde_json::json!(-32000))
    );

    let wire = serde_json::json!({
        "code": fields.field("code").cloned().unwrap_or(serde_json::Value::Null),
        "message": fields.message.clone(),
        "promptDispatched": fields.field("promptDispatched").cloned().unwrap_or(serde_json::Value::Null),
        "stage": fields.field("stage").cloned().unwrap_or(serde_json::Value::Null),
        "exitCode": fields.field("exitCode").cloned().unwrap_or(serde_json::Value::Null),
        "protocolCode": fields.field("protocolCode").cloned().unwrap_or(serde_json::Value::Null),
    });
    let probe: RefusalDiagnosticProbe =
        nsh_core::element::from_json(&wire).expect("diagnostic probe");
    assert_eq!(
        AgentsHub::refusal_stage(probe.clone()),
        Some(FailureStage::Stream)
    );
    assert_eq!(AgentsHub::refusal_exit_code(probe.clone()), Some(17));
    assert_eq!(AgentsHub::refusal_protocol_code(probe), Some(-32000));

    let refusal_probe: RefusalProbe = nsh_core::element::from_json(&wire).expect("refusal probe");
    let view = AgentsHub::parse_refusal(refusal_probe).expect("parsed refusal");
    assert_eq!(view.code, RefusalCode::ProtocolError);
    assert_eq!(view.message, message);
    assert!(view.prompt_dispatched);
    let view_json = to_json(&view);
    assert_eq!(
        view_json,
        serde_json::json!({
            "code": "PROTOCOL_ERROR",
            "message": message,
            "promptDispatched": true,
        })
    );
    assert_eq!(view_json.as_object().map(serde_json::Map::len), Some(3));

    let plain = agents_hub_nshm::refusal_to_js_error(Refusal::InvalidInput.into());
    let nsh_core::element::JsError::Fields(fields) = &plain else {
        panic!("plain refusal must attach fields");
    };
    assert_eq!(fields.field("stage"), None);
    assert_eq!(fields.field("exitCode"), None);
    assert_eq!(fields.field("protocolCode"), None);
    let probe: RefusalDiagnosticProbe =
        nsh_core::element::from_json(&serde_json::json!({"code": "INVALID_INPUT"}))
            .expect("plain diagnostic probe");
    assert_eq!(AgentsHub::refusal_stage(probe.clone()), None);
    assert_eq!(AgentsHub::refusal_exit_code(probe.clone()), None);
    assert_eq!(AgentsHub::refusal_protocol_code(probe), None);
}

#[cfg(unix)]
#[test]
fn verified_runtime_untrusted_refusal_exposes_trust_reason_and_stage() {
    use agents_hub::{ProfileBinding, SessionProfile, Transport, VerifiedRuntime};

    let directory = tempfile::tempdir().expect("tempdir");
    let file = directory.path().join("not-executable");
    std::fs::write(&file, "#!/bin/sh\n").expect("fixture");
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Rpc {
            protocol: "untrusted-fixture".to_owned(),
            args: Vec::new(),
        },
    )];
    let refused = VerifiedRuntime::verify("untrusted".to_owned(), bindings, None, &file)
        .expect_err("regular file is not executable");
    assert_eq!(refused.code, Refusal::UntrustedFile);
    let error = agents_hub_nshm::refusal_to_js_error(refused);
    let nsh_core::element::JsError::Fields(fields) = &error else {
        panic!("trust refusal must attach fields");
    };
    assert_eq!(
        fields.field("code"),
        Some(&serde_json::json!("UNTRUSTED_FILE"))
    );
    assert_eq!(fields.field("stage"), Some(&serde_json::json!("trust")));
    assert_eq!(
        fields.field("trustReason"),
        Some(&serde_json::json!("not_executable"))
    );
}

#[test]
fn refusal_diagnostic_helpers_reject_unknown_codes_and_malformed_fields() {
    use agents_hub_nshm::RefusalDiagnosticProbe;

    for wire in [
        serde_json::json!({
            "stage": "stream",
            "exitCode": 17,
            "protocolCode": -32000
        }),
        serde_json::json!({
            "code": "NOT_A_CODE",
            "stage": "stream",
            "exitCode": 17,
            "protocolCode": -32000
        }),
        serde_json::json!({
            "code": "/private/bin/tool",
            "stage": "stream",
            "exitCode": 17,
            "protocolCode": -32000
        }),
    ] {
        let probe: RefusalDiagnosticProbe =
            nsh_core::element::from_json(&wire).expect("diagnostic probe");
        assert_eq!(AgentsHub::refusal_stage(probe.clone()), None);
        assert_eq!(AgentsHub::refusal_exit_code(probe.clone()), None);
        assert_eq!(AgentsHub::refusal_protocol_code(probe), None);
    }

    let malformed: RefusalDiagnosticProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": "PROTOCOL_ERROR",
        "stage": "/private/bin/tool",
        "exitCode": "sk-secret",
        "protocolCode": 1.5
    }))
    .expect("malformed diagnostic probe");
    assert_eq!(AgentsHub::refusal_stage(malformed.clone()), None);
    assert_eq!(AgentsHub::refusal_exit_code(malformed.clone()), None);
    assert_eq!(AgentsHub::refusal_protocol_code(malformed.clone()), None);

    let out_of_range: RefusalDiagnosticProbe = nsh_core::element::from_json(&serde_json::json!({
        "code": "PROTOCOL_ERROR",
        "stage": 123,
        "exitCode": 2147483648_i64,
        "protocolCode": -1.5
    }))
    .expect("out-of-range diagnostic probe");
    assert_eq!(AgentsHub::refusal_stage(out_of_range.clone()), None);
    assert_eq!(AgentsHub::refusal_exit_code(out_of_range.clone()), None);
    assert_eq!(AgentsHub::refusal_protocol_code(out_of_range), None);

    let valid_code_malformed_fields: RefusalDiagnosticProbe =
        nsh_core::element::from_json(&serde_json::json!({
            "code": "PROTOCOL_ERROR",
            "stage": "not_a_stage",
            "exitCode": 17.5,
            "protocolCode": "secret"
        }))
        .expect("mixed diagnostic probe");
    assert_eq!(
        AgentsHub::refusal_stage(valid_code_malformed_fields.clone()),
        None
    );
    assert_eq!(
        AgentsHub::refusal_exit_code(valid_code_malformed_fields.clone()),
        None
    );
    assert_eq!(
        AgentsHub::refusal_protocol_code(valid_code_malformed_fields),
        None
    );
}

#[test]
fn actionable_refusal_codes_round_trip_with_prompt_dispatched() {
    use agents_hub::Refusal;
    use agents_hub_nshm::{RefusalCode, RefusalProbe, refusal_to_js_error};
    for (refusal, code, literal) in [
        (
            Refusal::RateLimited,
            RefusalCode::RateLimited,
            "RATE_LIMITED",
        ),
        (
            Refusal::QuotaExceeded,
            RefusalCode::QuotaExceeded,
            "QUOTA_EXCEEDED",
        ),
        (
            Refusal::ModelNotFound,
            RefusalCode::ModelNotFound,
            "MODEL_NOT_FOUND",
        ),
        (
            Refusal::ContextOverflow,
            RefusalCode::ContextOverflow,
            "CONTEXT_OVERFLOW",
        ),
    ] {
        for dispatched in [false, true] {
            let probe: RefusalProbe = nsh_core::element::from_json(&serde_json::json!({
                "code": literal,
                "message": "upstream detail",
                "promptDispatched": dispatched
            }))
            .expect("refusal probe");
            let view = AgentsHub::parse_refusal(probe).expect("parsed refusal");
            assert_eq!(view.code, code);
            assert_eq!(view.code.as_str(), literal);
            assert_eq!(view.prompt_dispatched, dispatched);
            let error = refusal_to_js_error(
                agents_hub::Refused::new(refusal, "upstream detail")
                    .with_prompt_dispatched(dispatched),
            );
            assert_eq!(error.code(), Some(literal));
            let nsh_core::element::JsError::Fields(fields) = &error else {
                panic!("refusal must attach fields");
            };
            assert_eq!(
                fields
                    .field("promptDispatched")
                    .and_then(serde_json::Value::as_bool),
                Some(dispatched)
            );
        }
    }
}

#[cfg(unix)]
mod offload_boundary {
    use std::sync::{Arc, Mutex};
    use std::thread::ThreadId;
    use std::time::Duration;

    use agents_hub::manifest::Entry;
    use agents_hub::{
        AbortObservation, Attestation, Capabilities, Cleanup, Driver, DriverId, FrameSink,
        LeaderExit, ProfileBinding, ReclaimProof, ReclaimReason, Refusal, Refused, RuntimeHandle,
        RuntimeRegistry, Session as DriverSession, SessionHandle, SessionOptions, SessionProfile,
        StopReason, Transport, TreeExit, TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime,
    };
    use agents_hub_nshm::{
        AgentsHub, ContractView, ExtraRuntime, FrameView, RuntimeView, Session, SessionProfileView,
        TurnRequestView,
    };
    use async_trait::async_trait;
    use nsh_core::element::{Arg, Callback, Instance, JsIn};
    use serde_json::json;
    use tokio::sync::Notify;

    use super::JsonTestHost;

    struct GatedFrameDriver {
        frames: Vec<TurnFrame>,
        entered: Arc<Notify>,
        release: Arc<Notify>,
        turn_thread: Arc<Mutex<Option<ThreadId>>>,
    }

    #[async_trait]
    impl Driver for GatedFrameDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-offload-boundary".to_owned(),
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
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<agents_hub::ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            Ok(Box::new(GatedFrameSession {
                frames: self.frames.clone(),
                entered: self.entered.clone(),
                release: self.release.clone(),
                turn_thread: self.turn_thread.clone(),
            }))
        }
    }

    struct GatedFrameSession {
        frames: Vec<TurnFrame>,
        entered: Arc<Notify>,
        release: Arc<Notify>,
        turn_thread: Arc<Mutex<Option<ThreadId>>>,
    }

    #[async_trait]
    impl DriverSession for GatedFrameSession {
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
            sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            *self.turn_thread.lock().expect("turn thread") = Some(std::thread::current().id());
            self.entered.notify_one();
            self.release.notified().await;
            for frame in &self.frames {
                sink.push(frame.clone())?;
            }
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Ok(ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ))
        }
    }

    async fn gated_hub(
        frames: Vec<TurnFrame>,
        entered: Arc<Notify>,
        release: Arc<Notify>,
        turn_thread: Arc<Mutex<Option<ThreadId>>>,
    ) -> (Instance<AgentsHub>, RuntimeView, tempfile::TempDir) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("tempdir");
        let script = directory.path().join("offload-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("script mode");
        let transport = Transport::Rpc {
            protocol: "agents-hub-offload-boundary".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )];
        let entry = Entry::new(
            "offload-boundary".to_owned(),
            None,
            None,
            Vec::new(),
            bindings.clone(),
            None,
        );
        let runtime =
            VerifiedRuntime::verify("offload-boundary".to_owned(), bindings, None, &script)
                .expect("verified runtime");
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(GatedFrameDriver {
                frames,
                entered,
                release,
                turn_thread,
            }) as Arc<dyn Driver>],
            directory.path(),
            vec![ExtraRuntime::new(entry, runtime)],
        );
        let instance = Instance::new(hub);
        let discovery = AgentsHub::discover(instance.clone(), None)
            .await
            .expect("discover offload runtime");
        let runtime = discovery
            .runtimes
            .iter()
            .find(|runtime| runtime.entry == "offload-boundary")
            .cloned()
            .expect("offload runtime view");
        (instance, runtime, directory)
    }

    fn recording_callback(host: &JsonTestHost) -> Callback<FrameView, ()> {
        let raw = host.put(serde_json::Value::Null);
        <Callback<FrameView, ()> as Arg>::from_js(JsIn::new(host, raw)).expect("recording callback")
    }

    fn expected_frames() -> Vec<serde_json::Value> {
        vec![
            json!({"seq": 1.0, "kind": "plan", "text": "first"}),
            json!({"seq": 2.0, "kind": "plan", "text": "second"}),
        ]
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_once_offloads_driver_turn_and_posts_frames_on_engine_thread() {
        let frames = vec![
            TurnFrame::Status {
                message: "first".to_owned(),
            },
            TurnFrame::Status {
                message: "second".to_owned(),
            },
        ];
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let turn_thread = Arc::new(Mutex::new(None));
        let (instance, runtime, _directory) = gated_hub(
            frames,
            entered.clone(),
            release.clone(),
            turn_thread.clone(),
        )
        .await;
        let engine_thread = std::thread::current().id();
        let host = JsonTestHost::new();
        let callback = recording_callback(&host);
        let outcome = tokio::task::LocalSet::new()
            .run_until(async {
                let run_instance = instance.clone();
                let run_runtime = runtime.clone();
                let run = tokio::task::spawn_local(async move {
                    AgentsHub::run_once(
                        run_instance,
                        run_runtime,
                        ContractView::new(SessionProfileView::Agentic),
                        TurnRequestView::new("hello".to_owned()),
                        Some(callback),
                        None,
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(2), entered.notified())
                    .await
                    .expect("driver turn started off the engine thread");
                assert!(
                    !run.is_finished(),
                    "run_once must await the driver off the engine thread"
                );
                release.notify_one();
                tokio::time::timeout(Duration::from_secs(2), run)
                    .await
                    .expect("run_once completion")
                    .expect("run_once task")
                    .expect("run_once result")
            })
            .await;
        assert_eq!(
            outcome.outcome.stop.reason,
            agents_hub_nshm::StopReason::EndTurn
        );
        assert_eq!(outcome.proof.survivors, 0);
        assert_eq!(
            outcome.proof.class,
            agents_hub_nshm::ReclaimClass::Reclaimed
        );
        assert_eq!(host.frames(), expected_frames());
        let driver_thread = turn_thread
            .lock()
            .expect("turn thread")
            .expect("driver turn ran");
        assert_ne!(
            driver_thread, engine_thread,
            "driver turn must run off the engine thread"
        );
        let post_threads = host.post_threads();
        assert_eq!(post_threads.len(), 2);
        assert!(
            post_threads.iter().all(|thread| *thread == engine_thread),
            "onFrame callbacks must post on the engine thread"
        );
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn session_turn_offloads_driver_turn_and_posts_frames_on_engine_thread() {
        let frames = vec![
            TurnFrame::Status {
                message: "first".to_owned(),
            },
            TurnFrame::Status {
                message: "second".to_owned(),
            },
        ];
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let turn_thread = Arc::new(Mutex::new(None));
        let (instance, runtime, _directory) = gated_hub(
            frames,
            entered.clone(),
            release.clone(),
            turn_thread.clone(),
        )
        .await;
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime,
            ContractView::new(SessionProfileView::Agentic),
        )
        .await
        .expect("open session");
        let session = Instance::new(session);
        let engine_thread = std::thread::current().id();
        let host = JsonTestHost::new();
        let callback = recording_callback(&host);
        let outcome = tokio::task::LocalSet::new()
            .run_until(async {
                let turn_session = session.clone();
                let turn = tokio::task::spawn_local(async move {
                    Session::turn(
                        turn_session,
                        TurnRequestView::new("hello".to_owned()),
                        Some(callback),
                        None,
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(2), entered.notified())
                    .await
                    .expect("driver turn started off the engine thread");
                assert!(
                    !turn.is_finished(),
                    "Session::turn must await the driver off the engine thread"
                );
                release.notify_one();
                tokio::time::timeout(Duration::from_secs(2), turn)
                    .await
                    .expect("turn completion")
                    .expect("turn task")
                    .expect("turn outcome")
            })
            .await;
        assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
        assert_eq!(host.frames(), expected_frames());
        let driver_thread = turn_thread
            .lock()
            .expect("turn thread")
            .expect("driver turn ran");
        assert_ne!(
            driver_thread, engine_thread,
            "driver turn must run off the engine thread"
        );
        let post_threads = host.post_threads();
        assert_eq!(post_threads.len(), 2);
        assert!(
            post_threads.iter().all(|thread| *thread == engine_thread),
            "onFrame callbacks must post on the engine thread"
        );
        let proof = Session::close(session).await.expect("close session");
        assert_eq!(proof.survivors, 0);
        assert_eq!(proof.class, agents_hub_nshm::ReclaimClass::Reclaimed);
        AgentsHub::close(instance).await.expect("close hub");
    }
}

#[test]
fn approval_views_round_trip_wire_literals() {
    use agents_hub::{ApprovalDecision, ApprovalKind, ApprovalOption, ApprovalRequest};
    use agents_hub_nshm::{
        ApprovalDecisionView, ApprovalKindView, ApprovalOptionView, ApprovalRequestView,
    };

    for (core, view, literal) in [
        (
            ApprovalKind::ToolCall,
            ApprovalKindView::ToolCall,
            "tool_call",
        ),
        (
            ApprovalKind::CommandExecution,
            ApprovalKindView::CommandExecution,
            "command_execution",
        ),
        (
            ApprovalKind::FileChange,
            ApprovalKindView::FileChange,
            "file_change",
        ),
        (
            ApprovalKind::Permissions,
            ApprovalKindView::Permissions,
            "permissions",
        ),
        (
            ApprovalKind::UserInput,
            ApprovalKindView::UserInput,
            "user_input",
        ),
        (ApprovalKind::Other, ApprovalKindView::Other, "other"),
    ] {
        assert_eq!(ApprovalKindView::from(core), view);
        assert_eq!(to_json(&view), serde_json::json!(literal));
    }
    for (decision, view, literal) in [
        (
            ApprovalDecision::AllowOnce,
            ApprovalDecisionView::AllowOnce,
            serde_json::json!({"kind": "allow_once"}),
        ),
        (
            ApprovalDecision::AllowAlways,
            ApprovalDecisionView::AllowAlways,
            serde_json::json!({"kind": "allow_always"}),
        ),
        (
            ApprovalDecision::DenyOnce,
            ApprovalDecisionView::DenyOnce,
            serde_json::json!({"kind": "deny_once"}),
        ),
        (
            ApprovalDecision::DenyAlways,
            ApprovalDecisionView::DenyAlways,
            serde_json::json!({"kind": "deny_always"}),
        ),
        (
            ApprovalDecision::Cancel,
            ApprovalDecisionView::Cancel,
            serde_json::json!({"kind": "cancel"}),
        ),
        (
            ApprovalDecision::UserInput {
                text: "operator text".to_owned(),
            },
            ApprovalDecisionView::UserInput {
                text: "operator text".to_owned(),
            },
            serde_json::json!({"kind": "user_input", "text": "operator text"}),
        ),
    ] {
        assert_eq!(to_json(&view), literal);
        let parsed: ApprovalDecisionView =
            nsh_core::element::from_json(&literal).expect("decision from wire");
        assert_eq!(parsed, view);
        assert_eq!(ApprovalDecision::from(parsed.clone()), decision);
        assert_eq!(ApprovalDecisionView::from(decision), view);
    }

    let request = ApprovalRequest::new("req-1", ApprovalKind::FileChange, "Apply patch")
        .with_detail(Some(serde_json::json!({"file": "notes.txt"})))
        .with_options(vec![ApprovalOption::new(
            "allow-once",
            "Allow once",
            ApprovalDecision::AllowOnce,
        )]);
    let view = ApprovalRequestView::from(request);
    assert_eq!(
        to_json(&view),
        serde_json::json!({
            "id": "req-1",
            "kind": "file_change",
            "title": "Apply patch",
            "detail": {"file": "notes.txt"},
            "options": [{
                "id": "allow-once",
                "label": "Allow once",
                "decision": {"kind": "allow_once"},
            }],
        })
    );
    let option = ApprovalOptionView::from(ApprovalOption::new(
        "deny-once",
        "Deny once",
        ApprovalDecision::DenyOnce,
    ));
    assert_eq!(
        to_json(&option),
        serde_json::json!({
            "id": "deny-once",
            "label": "Deny once",
            "decision": {"kind": "deny_once"},
        })
    );
}

#[cfg(all(feature = "acp", unix))]
mod approval_boundary_tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use agents_hub::{
        ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalOption, ApprovalRequest,
        Attestation, Capabilities, Driver, DriverId, FrameSink, ProfileBinding, ReclaimProof,
        Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session as DriverSession, SessionHandle,
        SessionOptions, SessionProfile, StopReason, Transport, TurnFrame, TurnOutcome, TurnRequest,
        VerifiedRuntime,
    };
    use agents_hub_nshm::{
        AbortSignal, AgentsHub, ApprovalAnswer, ApprovalRequestView, ContractView, ExtraRuntime,
        FrameView, PermissionMode, Session, SessionProfileView, TurnRequestView,
    };
    use async_trait::async_trait;
    use nsh_core::element::{Arg, Callback, Instance, JsIn};
    use serde_json::json;

    use super::{ApprovalControl, JsonTestHost};

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum RecordedApproval {
        Decision(ApprovalDecision),
        Error { code: Refusal, message: String },
    }

    #[derive(Default)]
    struct ApprovalCapture {
        permission_mode: Mutex<Option<agents_hub::PermissionMode>>,
        has_handler: Mutex<bool>,
        decision: Mutex<Option<RecordedApproval>>,
    }

    struct ApprovalDriver {
        frames: Vec<TurnFrame>,
        fail_on_approval_error: bool,
        hang_on_approval_error: bool,
        capture: Arc<ApprovalCapture>,
    }

    #[async_trait]
    impl Driver for ApprovalDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-approval-boundary".to_owned(),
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
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<agents_hub::ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            *self.capture.permission_mode.lock().expect("mode") = Some(options.permission_mode);
            *self.capture.has_handler.lock().expect("handler") = options.approval_handler.is_some();
            Ok(Box::new(ApprovalSession {
                handler: options.approval_handler,
                frames: self.frames.clone(),
                fail_on_approval_error: self.fail_on_approval_error,
                hang_on_approval_error: self.hang_on_approval_error,
                capture: Arc::clone(&self.capture),
            }))
        }
    }

    struct ApprovalSession {
        handler: Option<Arc<dyn ApprovalHandler>>,
        frames: Vec<TurnFrame>,
        fail_on_approval_error: bool,
        hang_on_approval_error: bool,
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
            sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            for frame in &self.frames {
                sink.push(frame.clone())?;
            }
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
            let recorded = match &outcome {
                Ok(decision) => RecordedApproval::Decision(decision.clone()),
                Err(error) => RecordedApproval::Error {
                    code: error.code,
                    message: error.message.clone(),
                },
            };
            *self.capture.decision.lock().expect("decision") = Some(recorded);
            match outcome {
                Ok(_) => {
                    sink.push(TurnFrame::Text {
                        delta: "after approval".to_owned(),
                    })?;
                    Ok(TurnOutcome {
                        stop: StopReason::EndTurn,
                        usage: None,
                    })
                }
                Err(error) if self.fail_on_approval_error => {
                    Err(error.with_prompt_dispatched(true))
                }
                Err(_) if self.hang_on_approval_error => std::future::pending().await,
                Err(_) => Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                }),
            }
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

    async fn approval_hub(
        frames: Vec<TurnFrame>,
        fail_on_approval_error: bool,
    ) -> (
        Instance<AgentsHub>,
        agents_hub_nshm::RuntimeView,
        tempfile::TempDir,
        Arc<ApprovalCapture>,
    ) {
        approval_hub_with(frames, fail_on_approval_error, false).await
    }

    async fn approval_hub_with(
        frames: Vec<TurnFrame>,
        fail_on_approval_error: bool,
        hang_on_approval_error: bool,
    ) -> (
        Instance<AgentsHub>,
        agents_hub_nshm::RuntimeView,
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
            protocol: "agents-hub-approval-boundary".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )];
        let entry = agents_hub::manifest::Entry::new(
            "approval-boundary".to_owned(),
            None,
            None,
            Vec::new(),
            bindings.clone(),
            None,
        );
        let runtime =
            VerifiedRuntime::verify("approval-boundary".to_owned(), bindings, None, &script)
                .expect("verified runtime");
        let capture = Arc::new(ApprovalCapture::default());
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(ApprovalDriver {
                frames,
                fail_on_approval_error,
                hang_on_approval_error,
                capture: Arc::clone(&capture),
            }) as Arc<dyn Driver>],
            directory.path(),
            vec![ExtraRuntime::new(entry, runtime)],
        );
        let instance = Instance::new(hub);
        let discovery = AgentsHub::discover(instance.clone(), None)
            .await
            .expect("discover approval runtime");
        let runtime = discovery
            .runtimes
            .iter()
            .find(|runtime| runtime.entry == "approval-boundary")
            .cloned()
            .expect("approval runtime view");
        (instance, runtime, directory, capture)
    }

    fn interactive_contract() -> ContractView {
        ContractView::new(SessionProfileView::Agentic)
            .with_permission_mode(Some(PermissionMode::Interactive))
    }

    fn frame_callback(host: &JsonTestHost) -> Callback<FrameView, ()> {
        let raw = host.put(serde_json::Value::Null);
        <Callback<FrameView, ()> as Arg>::from_js(JsIn::new(host, raw)).expect("frame callback")
    }

    fn approval_callback(
        host: &JsonTestHost,
        mode: &str,
    ) -> Callback<ApprovalRequestView, ApprovalAnswer> {
        let raw = host.put(json!({"__approval": mode}));
        <Callback<ApprovalRequestView, ApprovalAnswer> as Arg>::from_js(JsIn::new(host, raw))
            .expect("approval callback")
    }

    fn recorded_error(capture: &ApprovalCapture) -> (Refusal, String) {
        match capture.decision.lock().expect("decision").as_ref() {
            Some(RecordedApproval::Error { code, message }) => (*code, message.clone()),
            other => panic!("expected recorded approval error, got {other:?}"),
        }
    }

    async fn open_approval_session(
        frames: Vec<TurnFrame>,
        fail_on_approval_error: bool,
        hang_on_approval_error: bool,
        contract: ContractView,
    ) -> (
        Instance<AgentsHub>,
        Instance<Session>,
        tempfile::TempDir,
        Arc<ApprovalCapture>,
    ) {
        let (instance, runtime, directory, capture) =
            approval_hub_with(frames, fail_on_approval_error, hang_on_approval_error).await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, contract)
                .await
                .expect("open session"),
        );
        (instance, session, directory, capture)
    }

    async fn close_approval_session(instance: Instance<AgentsHub>, session: Instance<Session>) {
        Session::close(session).await.expect("close session");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn session_turn_bridges_sync_approval_decisions() {
        for (mode, expected) in [
            ("allow_once", ApprovalDecision::AllowOnce),
            ("deny_once", ApprovalDecision::DenyOnce),
            ("cancel", ApprovalDecision::Cancel),
            (
                "user_input",
                ApprovalDecision::UserInput {
                    text: "operator text".to_owned(),
                },
            ),
        ] {
            let (instance, session, _directory, capture) = open_approval_session(
                vec![TurnFrame::Text {
                    delta: "before approval".to_owned(),
                }],
                false,
                false,
                interactive_contract(),
            )
            .await;
            let (control, _events) = ApprovalControl::new();
            let host = JsonTestHost::with_approval(control.clone());
            let frames = frame_callback(&host);
            let callback = approval_callback(&host, mode);
            let outcome = Session::turn(
                session.clone(),
                TurnRequestView::new("hello".to_owned()),
                Some(frames),
                Some(callback),
            )
            .await
            .expect("turn");
            assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
            assert_eq!(
                *capture.permission_mode.lock().expect("mode"),
                Some(agents_hub::PermissionMode::Interactive)
            );
            assert!(*capture.has_handler.lock().expect("handler"));
            assert_eq!(
                capture.decision.lock().expect("decision").as_ref(),
                Some(&RecordedApproval::Decision(expected))
            );
            let requests = control.requests.borrow().clone();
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
            assert_eq!(
                host.frames(),
                vec![
                    json!({"seq": 1.0, "kind": "text", "delta": "before approval"}),
                    json!({"seq": 2.0, "kind": "text", "delta": "after approval"}),
                ]
            );
            close_approval_session(instance, session).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn approval_errors_and_rejections_are_fail_closed() {
        for (mode, detail) in [
            ("error", Some("approval callback threw")),
            ("rejected", Some("approval promise rejected")),
            ("invalid", None),
        ] {
            let (instance, session, _directory, capture) =
                open_approval_session(Vec::new(), false, false, interactive_contract()).await;
            let (control, _events) = ApprovalControl::new();
            let host = JsonTestHost::with_approval(control);
            let callback = approval_callback(&host, mode);
            let outcome = Session::turn(
                session.clone(),
                TurnRequestView::new("hello".to_owned()),
                None,
                Some(callback),
            )
            .await
            .expect("turn");
            assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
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
            close_approval_session(instance, session).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_approval_callback_is_fail_closed() {
        let (instance, session, _directory, capture) =
            open_approval_session(Vec::new(), false, false, interactive_contract()).await;
        let outcome = Session::turn(
            session.clone(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect("turn");
        assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Cancelled);
        assert_eq!(message, "approval callback unavailable");
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn approval_timeout_is_fail_closed() {
        let contract = interactive_contract()
            .with_timeout_ms(Some(5_000))
            .with_approval_timeout_ms(Some(60));
        let (instance, session, _directory, capture) =
            open_approval_session(Vec::new(), false, false, contract).await;
        let (control, _events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control);
        let callback = approval_callback(&host, "hang");
        let outcome = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(
                session.clone(),
                TurnRequestView::new("hello".to_owned()),
                None,
                Some(callback),
            ),
        )
        .await
        .expect("timeout must not hang the turn")
        .expect("turn");
        assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Timeout);
        assert_eq!(message, "approval callback timed out");
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn approval_timeout_does_not_disable_turn_timeout() {
        let contract = interactive_contract()
            .with_timeout_ms(Some(160))
            .with_approval_timeout_ms(Some(100));
        let (instance, session, _directory, capture) =
            open_approval_session(Vec::new(), false, true, contract).await;
        let (control, _events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control);
        let callback = approval_callback(&host, "hang");
        let started = tokio::time::Instant::now();
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(
                session.clone(),
                TurnRequestView::new("hello".to_owned()),
                None,
                Some(callback),
            ),
        )
        .await
        .expect("turn timeout must stay bounded after approval timeout")
        .expect_err("continued turn must time out");
        assert_eq!(error.code(), Some("TIMEOUT"));
        assert!(
            started.elapsed() >= Duration::from_millis(220),
            "turn timeout must resume after the approval pause: {:?}",
            started.elapsed()
        );
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Timeout);
        assert_eq!(message, "approval callback timed out");
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn approval_failures_redact_secrets() {
        const SECRETS: [&str; 4] = [
            "sk-live-secret-123456",
            "ghp_secret12345",
            "hunter2",
            "topsecret",
        ];
        for mode in ["secret_error", "secret_invalid"] {
            let (instance, session, _directory, capture) =
                open_approval_session(Vec::new(), true, false, interactive_contract()).await;
            let (control, _events) = ApprovalControl::new();
            let host = JsonTestHost::with_approval(control);
            let callback = approval_callback(&host, mode);
            let error = Session::turn(
                session.clone(),
                TurnRequestView::new("hello".to_owned()),
                None,
                Some(callback),
            )
            .await
            .expect_err("approval failure must refuse the turn");
            assert_eq!(error.code(), Some("INTERNAL"));
            let js_message = error.message();
            assert!(
                js_message.starts_with("approval callback failed:"),
                "{mode} must identify the callback failure: {js_message}"
            );
            let (code, message) = recorded_error(&capture);
            assert_eq!(code, Refusal::Internal);
            assert!(
                message.starts_with("approval callback failed:"),
                "{mode} must identify the callback failure: {message}"
            );
            for rendered in [js_message, message.as_str()] {
                for secret in SECRETS {
                    assert!(!rendered.contains(secret), "{mode} leaked a secret");
                }
                assert!(
                    !rendered.contains('\u{202e}'),
                    "{mode} kept a format character"
                );
            }
            close_approval_session(instance, session).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn short_turn_timeout_does_not_cut_approval_wait() {
        let contract = interactive_contract().with_timeout_ms(Some(60));
        let (instance, session, _directory, capture) =
            open_approval_session(Vec::new(), false, false, contract).await;
        let (control, mut events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control.clone());
        let callback = approval_callback(&host, "deferred");
        let turn_session = session.clone();
        let turn_host = host.clone();
        let turn_control = control.clone();
        let outcome = tokio::task::LocalSet::new()
            .run_until(async move {
                let turn = tokio::task::spawn_local(async move {
                    Session::turn(
                        turn_session,
                        TurnRequestView::new("hello".to_owned()),
                        None,
                        Some(callback),
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(2), events.recv())
                    .await
                    .expect("approval request posted")
                    .expect("approval event");
                tokio::time::sleep(Duration::from_millis(150)).await;
                assert!(
                    !turn.is_finished(),
                    "a short timeoutMs must not cut off a pending approval"
                );
                let call = turn_control
                    .pending
                    .borrow_mut()
                    .pop()
                    .expect("pending approval call");
                let raw = turn_host.put(json!({"kind": "allow_once"}));
                call.reply(Ok(JsIn::new(&turn_host, raw)));
                tokio::time::timeout(Duration::from_secs(2), turn)
                    .await
                    .expect("turn completion")
                    .expect("turn task")
                    .expect("turn outcome")
            })
            .await;
        assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
        assert_eq!(
            capture.decision.lock().expect("decision").as_ref(),
            Some(&RecordedApproval::Decision(ApprovalDecision::AllowOnce))
        );
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_turns_do_not_hijack_active_approval_channel() {
        let (instance, session, _directory, capture) =
            open_approval_session(Vec::new(), false, false, interactive_contract()).await;
        let (control1, mut events1) = ApprovalControl::new();
        let host1 = JsonTestHost::with_approval(control1.clone());
        let callback1 = approval_callback(&host1, "deferred");
        let (control2, mut events2) = ApprovalControl::new();
        let host2 = JsonTestHost::with_approval(control2.clone());
        let callback2 = approval_callback(&host2, "deferred");
        let turn_session1 = session.clone();
        let turn_session2 = session.clone();
        tokio::task::LocalSet::new()
            .run_until(async move {
                let turn1 = tokio::task::spawn_local(async move {
                    Session::turn(
                        turn_session1,
                        TurnRequestView::new("first".to_owned()),
                        None,
                        Some(callback1),
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(2), events1.recv())
                    .await
                    .expect("first approval posted")
                    .expect("first approval event");
                let turn2 = tokio::task::spawn_local(async move {
                    Session::turn(
                        turn_session2,
                        TurnRequestView::new("second".to_owned()),
                        None,
                        Some(callback2),
                    )
                    .await
                });
                assert!(
                    tokio::time::timeout(Duration::from_millis(150), events2.recv())
                        .await
                        .is_err(),
                    "the second turn must wait for turn admission"
                );
                assert!(!turn1.is_finished());
                assert!(!turn2.is_finished());
                assert!(control2.requests.borrow().is_empty());
                let call = control1
                    .pending
                    .borrow_mut()
                    .pop()
                    .expect("first pending approval");
                let raw = host1.put(json!({"kind": "deny_once"}));
                call.reply(Ok(JsIn::new(&host1, raw)));
                tokio::time::timeout(Duration::from_secs(2), turn1)
                    .await
                    .expect("first turn completion")
                    .expect("first turn task")
                    .expect("first turn outcome");
                tokio::time::timeout(Duration::from_secs(2), events2.recv())
                    .await
                    .expect("second approval posted")
                    .expect("second approval event");
                assert_eq!(control1.requests.borrow().len(), 1);
                assert_eq!(control2.requests.borrow().len(), 1);
                let call = control2
                    .pending
                    .borrow_mut()
                    .pop()
                    .expect("second pending approval");
                let raw = host2.put(json!({"kind": "allow_once"}));
                call.reply(Ok(JsIn::new(&host2, raw)));
                let second = tokio::time::timeout(Duration::from_secs(2), turn2)
                    .await
                    .expect("second turn completion")
                    .expect("second turn task")
                    .expect("second turn outcome");
                assert_eq!(second.stop.reason, agents_hub_nshm::StopReason::EndTurn);
            })
            .await;
        assert_eq!(
            capture.decision.lock().expect("decision").as_ref(),
            Some(&RecordedApproval::Decision(ApprovalDecision::AllowOnce))
        );
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn promise_resolved_approval_keeps_frames_pumping() {
        let (instance, session, _directory, capture) = open_approval_session(
            vec![
                TurnFrame::Text {
                    delta: "before approval".to_owned(),
                },
                TurnFrame::Thought {
                    delta: "still pumping".to_owned(),
                },
            ],
            false,
            false,
            interactive_contract(),
        )
        .await;
        let (control, mut events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control.clone());
        let frames = frame_callback(&host);
        let callback = approval_callback(&host, "deferred");
        let engine_thread = std::thread::current().id();
        let turn_session = session.clone();
        let turn_host = host.clone();
        let turn_control = control.clone();
        let outcome = tokio::task::LocalSet::new()
            .run_until(async move {
                let turn = tokio::task::spawn_local(async move {
                    Session::turn(
                        turn_session,
                        TurnRequestView::new("hello".to_owned()),
                        Some(frames),
                        Some(callback),
                    )
                    .await
                });
                tokio::time::timeout(Duration::from_secs(2), events.recv())
                    .await
                    .expect("approval request posted")
                    .expect("approval event");
                assert!(!turn.is_finished(), "turn must await the approval promise");
                assert_eq!(
                    turn_host.frames(),
                    vec![
                        json!({"seq": 1.0, "kind": "text", "delta": "before approval"}),
                        json!({"seq": 2.0, "kind": "thought", "delta": "still pumping"}),
                    ]
                );
                assert!(
                    turn_control
                        .post_threads
                        .borrow()
                        .iter()
                        .all(|thread| *thread == engine_thread),
                    "approval callbacks must post on the engine thread"
                );
                let call = turn_control
                    .pending
                    .borrow_mut()
                    .pop()
                    .expect("pending approval call");
                let raw = turn_host.put(json!({"kind": "allow_always"}));
                call.reply(Ok(JsIn::new(&turn_host, raw)));
                tokio::time::timeout(Duration::from_secs(2), turn)
                    .await
                    .expect("turn completion")
                    .expect("turn task")
                    .expect("turn outcome")
            })
            .await;
        assert_eq!(outcome.stop.reason, agents_hub_nshm::StopReason::EndTurn);
        assert_eq!(
            capture.decision.lock().expect("decision").as_ref(),
            Some(&RecordedApproval::Decision(ApprovalDecision::AllowAlways))
        );
        assert_eq!(host.frames().len(), 3);
        assert_eq!(host.frames()[2]["delta"], "after approval");
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn approval_failure_preserves_prompt_dispatched() {
        let (instance, session, _directory, capture) =
            open_approval_session(Vec::new(), true, false, interactive_contract()).await;
        let (control, _events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control);
        let callback = approval_callback(&host, "error");
        let error = Session::turn(
            session.clone(),
            TurnRequestView::new("hello".to_owned()),
            None,
            Some(callback),
        )
        .await
        .expect_err("approval failure must refuse the turn");
        assert_eq!(error.code(), Some("INTERNAL"));
        let nsh_core::element::JsError::Fields(fields) = &error else {
            panic!("approval refusal must attach fields");
        };
        assert_eq!(
            fields
                .field("promptDispatched")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Internal);
        assert!(
            message.contains("approval callback failed: approval callback threw"),
            "unexpected approval error: {message}"
        );
        close_approval_session(instance, session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_once_bridges_approval_and_closes_session() {
        let (instance, runtime, _directory, capture) = approval_hub(
            vec![TurnFrame::Text {
                delta: "before approval".to_owned(),
            }],
            false,
        )
        .await;
        let (control, _events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control);
        let frames = frame_callback(&host);
        let callback = approval_callback(&host, "allow_once");
        let result = AgentsHub::run_once(
            instance.clone(),
            runtime,
            interactive_contract(),
            TurnRequestView::new("hello".to_owned()),
            Some(frames),
            Some(callback),
        )
        .await
        .expect("run once");
        assert_eq!(
            result.outcome.stop.reason,
            agents_hub_nshm::StopReason::EndTurn
        );
        assert_eq!(result.proof.survivors, 0);
        assert_eq!(
            capture.decision.lock().expect("decision").as_ref(),
            Some(&RecordedApproval::Decision(ApprovalDecision::AllowOnce))
        );
        assert_eq!(host.frames().len(), 2);
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn run_once_without_on_approval_fails_closed() {
        let (instance, runtime, _directory, capture) = approval_hub(Vec::new(), false).await;
        let result = AgentsHub::run_once(
            instance.clone(),
            runtime,
            interactive_contract(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect("run once");
        assert_eq!(
            result.outcome.stop.reason,
            agents_hub_nshm::StopReason::EndTurn
        );
        let (code, message) = recorded_error(&capture);
        assert_eq!(code, Refusal::Cancelled);
        assert_eq!(message, "approval callback unavailable");
        AgentsHub::close(instance).await.expect("close hub");
    }

    struct AbortApprovalState {
        approval_done: tokio::sync::Notify,
        push_frames: tokio::sync::Notify,
        turn_dropped: tokio::sync::Notify,
        approval_result: Mutex<Option<Result<ApprovalDecision, Refused>>>,
        abort_signal: Mutex<Option<AbortSignal>>,
        turn_active: std::sync::atomic::AtomicBool,
    }

    impl AbortApprovalState {
        fn new() -> Self {
            Self {
                approval_done: tokio::sync::Notify::new(),
                push_frames: tokio::sync::Notify::new(),
                turn_dropped: tokio::sync::Notify::new(),
                approval_result: Mutex::new(None),
                abort_signal: Mutex::new(None),
                turn_active: std::sync::atomic::AtomicBool::new(false),
            }
        }
    }

    struct AbortApprovalDriver {
        state: Arc<AbortApprovalState>,
    }

    #[async_trait]
    impl Driver for AbortApprovalDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-abort-approval-boundary".to_owned(),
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
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<agents_hub::ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            Ok(Box::new(AbortApprovalSession {
                handler: options.approval_handler,
                state: Arc::clone(&self.state),
            }))
        }
    }

    struct AbortApprovalSession {
        handler: Option<Arc<dyn ApprovalHandler>>,
        state: Arc<AbortApprovalState>,
    }

    struct AbortTurnGuard(Arc<AbortApprovalState>);

    impl Drop for AbortTurnGuard {
        fn drop(&mut self) {
            self.0
                .turn_active
                .store(false, std::sync::atomic::Ordering::SeqCst);
            self.0.turn_dropped.notify_one();
        }
    }

    #[async_trait]
    impl DriverSession for AbortApprovalSession {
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
            sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            self.state
                .turn_active
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let _guard = AbortTurnGuard(Arc::clone(&self.state));
            let handler = self
                .handler
                .clone()
                .ok_or_else(|| Refused::from(Refusal::Cancelled))?;
            let state = Arc::clone(&self.state);
            tokio::spawn(async move {
                let request = ApprovalRequest::new("req-abort", ApprovalKind::ToolCall, "Run tool");
                let result = handler.approve(request).await;
                *state.approval_result.lock().expect("approval result") = Some(result);
                state.approval_done.notify_one();
            });
            let mut pushed = false;
            loop {
                tokio::select! {
                    biased;
                    () = self.state.push_frames.notified(), if !pushed => {
                        sink.push(TurnFrame::Text { delta: "late frame".to_owned() })?;
                        pushed = true;
                        let signal = self
                            .state
                            .abort_signal
                            .lock()
                            .expect("abort signal")
                            .clone();
                        if let Some(signal) = signal {
                            signal.abort();
                        }
                    }
                    () = std::future::pending::<()>() => {}
                }
            }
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

    async fn abort_approval_hub() -> (
        Instance<AgentsHub>,
        agents_hub_nshm::RuntimeView,
        tempfile::TempDir,
        Arc<AbortApprovalState>,
    ) {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("tempdir");
        let script = directory.path().join("abort-approval-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("script mode");
        let transport = Transport::Rpc {
            protocol: "agents-hub-abort-approval-boundary".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )];
        let entry = agents_hub::manifest::Entry::new(
            "abort-approval-boundary".to_owned(),
            None,
            None,
            Vec::new(),
            bindings.clone(),
            None,
        );
        let runtime = VerifiedRuntime::verify(
            "abort-approval-boundary".to_owned(),
            bindings,
            None,
            &script,
        )
        .expect("verified runtime");
        let state = Arc::new(AbortApprovalState::new());
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(AbortApprovalDriver {
                state: Arc::clone(&state),
            }) as Arc<dyn Driver>],
            directory.path(),
            vec![ExtraRuntime::new(entry, runtime)],
        );
        let instance = Instance::new(hub);
        let discovery = AgentsHub::discover(instance.clone(), None)
            .await
            .expect("discover abort approval runtime");
        let runtime = discovery
            .runtimes
            .iter()
            .find(|runtime| runtime.entry == "abort-approval-boundary")
            .cloned()
            .expect("abort approval runtime view");
        (instance, runtime, directory, state)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mid_turn_abort_cleans_up_queued_frames_and_pending_approval() {
        let (instance, runtime, _directory, state) = abort_approval_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, interactive_contract())
                .await
                .expect("open session"),
        );
        let (control, mut events) = ApprovalControl::new();
        let host = JsonTestHost::with_approval(control.clone());
        let frames = frame_callback(&host);
        let callback = approval_callback(&host, "deferred");
        let signal = AbortSignal::default();
        *state.abort_signal.lock().expect("abort signal") = Some(signal.clone());
        let request = TurnRequestView::new("hello".to_owned()).with_signal(Some(signal));
        let turn_session = session.clone();
        let turn_host = host.clone();
        let turn_control = control.clone();
        let turn_state = Arc::clone(&state);
        tokio::task::LocalSet::new()
            .run_until(async move {
                let turn = tokio::task::spawn_local(async move {
                    Session::turn(turn_session, request, Some(frames), Some(callback)).await
                });
                tokio::time::timeout(Duration::from_secs(2), events.recv())
                    .await
                    .expect("approval request posted")
                    .expect("approval event");
                assert!(!turn.is_finished());
                assert_eq!(turn_control.requests.borrow().len(), 1);
                assert!(turn_host.frames().is_empty());
                turn_state.push_frames.notify_one();
                let error = tokio::time::timeout(Duration::from_secs(2), turn)
                    .await
                    .expect("aborted turn settles")
                    .expect("turn task")
                    .expect_err("aborted turn refuses");
                assert_eq!(error.code(), Some("CANCELLED"));
                let nsh_core::element::JsError::Fields(fields) = &error else {
                    panic!("abort refusal must attach fields");
                };
                assert_eq!(
                    fields
                        .field("promptDispatched")
                        .and_then(serde_json::Value::as_bool),
                    Some(false)
                );
                assert!(
                    turn_host.frames().is_empty(),
                    "queued frames must not be delivered after abort"
                );
            })
            .await;
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("turn future dropped");
        assert!(!state.turn_active.load(std::sync::atomic::Ordering::SeqCst));
        tokio::time::timeout(Duration::from_secs(2), state.approval_done.notified())
            .await
            .expect("pending approval rejected");
        let approval = state
            .approval_result
            .lock()
            .expect("approval result")
            .take()
            .expect("approval outcome");
        let refused = approval.expect_err("pending approval must be rejected");
        assert_eq!(refused.code, Refusal::Cancelled);
        assert_eq!(refused.message, "approval callback unavailable");
        close_approval_session(instance, session).await;
    }
}

mod reclaim_and_abort_boundary {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use agents_hub::manifest::Entry;
    use agents_hub::{
        AbortObservation, Attestation, Capabilities, Cleanup, Driver, DriverId, FrameSink,
        LeaderExit, ModelSelection, ProfileBinding, ReclaimProof, ReclaimReason, Refusal, Refused,
        RuntimeHandle, RuntimeRegistry, Session as DriverSession, SessionHandle, SessionOptions,
        SessionProfile, StopReason, Transport, TreeExit, TurnOutcome, TurnRequest, VerifiedRuntime,
    };
    use agents_hub_nshm::{
        AbortSignal, AgentsHub, ContractView, ExtraRuntime, ModelSelectionView, ReclaimClass,
        RuntimeView, Session, SessionProfileView, TurnRequestView,
    };
    use async_trait::async_trait;
    use nsh_core::element::{Instance, JsError};
    use serde_json::json;
    use tokio::sync::Notify;

    #[derive(Default)]
    struct ReclaimState {
        turns: AtomicUsize,
        cancels: AtomicUsize,
        closes: AtomicUsize,
        close_failures: AtomicUsize,
        prompt_dispatched: AtomicBool,
        turn_active: AtomicBool,
        hang: AtomicBool,
        gate_open: AtomicBool,
        open_entered: Notify,
        release_open: Notify,
        gate_close: AtomicBool,
        close_entered: Notify,
        release_close: Notify,
        gate_before_reset: AtomicBool,
        before_reset_entered: Notify,
        release_reset: Notify,
        gate_dispatch: AtomicBool,
        before_dispatch_entered: Notify,
        release_dispatch: Notify,
        turn_entered: Notify,
        turn_dropped: Notify,
        release_turn: Notify,
        set_models: AtomicUsize,
        gate_set_model: AtomicBool,
        set_model_entered: Notify,
        release_set_model: Notify,
        burst_dispatch: AtomicBool,
        cancel_settles_turn: AtomicBool,
        cancel_settles_with_ok: AtomicBool,
        cancel_refused_dispatched: AtomicBool,
        cancel_invalid_input: AtomicBool,
        cancel_refused_not_dispatched: AtomicBool,
        before_reset_settles_error: AtomicBool,
        turn_cancel_requested: Notify,
    }

    struct ReclaimDriver {
        state: Arc<ReclaimState>,
    }

    #[async_trait]
    impl Driver for ReclaimDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-reclaim-boundary".to_owned(),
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
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<agents_hub::ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            if self.state.gate_open.load(Ordering::SeqCst) {
                self.state.open_entered.notify_one();
                self.state.release_open.notified().await;
            }
            Ok(Box::new(ReclaimSession {
                state: self.state.clone(),
            }))
        }
    }

    struct ReclaimSession {
        state: Arc<ReclaimState>,
    }

    struct TurnDrop(Arc<ReclaimState>);

    impl Drop for TurnDrop {
        fn drop(&mut self) {
            self.0.turn_active.store(false, Ordering::SeqCst);
            self.0.turn_dropped.notify_one();
        }
    }

    #[async_trait]
    impl DriverSession for ReclaimSession {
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

        fn prompt_dispatched(&self) -> bool {
            self.state.prompt_dispatched.load(Ordering::SeqCst)
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            self.state.turns.fetch_add(1, Ordering::SeqCst);
            self.state.turn_active.store(true, Ordering::SeqCst);
            let _turned = TurnDrop(self.state.clone());
            if self.state.gate_before_reset.load(Ordering::SeqCst) {
                self.state.before_reset_entered.notify_one();
                self.state.release_reset.notified().await;
                if self.state.before_reset_settles_error.load(Ordering::SeqCst) {
                    self.state.turn_cancel_requested.notified().await;
                    return Err(Refused::from(Refusal::Timeout).with_prompt_dispatched(false));
                }
            }
            if self.state.gate_dispatch.load(Ordering::SeqCst) {
                self.state.prompt_dispatched.store(false, Ordering::SeqCst);
                if !self.state.burst_dispatch.load(Ordering::SeqCst) {
                    self.state.before_dispatch_entered.notify_one();
                    self.state.release_dispatch.notified().await;
                }
            }
            self.state.prompt_dispatched.store(true, Ordering::SeqCst);
            self.state.turn_entered.notify_one();
            if self.state.hang.load(Ordering::SeqCst) {
                if !self.state.cancel_settles_turn.load(Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
                self.state.turn_cancel_requested.notified().await;
                if self.state.cancel_settles_with_ok.load(Ordering::SeqCst) {
                    return Ok(TurnOutcome {
                        stop: StopReason::EndTurn,
                        usage: None,
                    });
                }
                return Err(Refused::from(Refusal::Cancelled)
                    .with_prompt_dispatched(self.state.prompt_dispatched.load(Ordering::SeqCst)));
            }
            self.state.release_turn.notified().await;
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.state.cancels.fetch_add(1, Ordering::SeqCst);
            if self.state.cancel_invalid_input.load(Ordering::SeqCst) {
                return Err(Refused::from(Refusal::InvalidInput));
            }
            if self.state.cancel_refused_dispatched.load(Ordering::SeqCst) {
                return Err(Refused::from(Refusal::Timeout).with_prompt_dispatched(true));
            }
            if self
                .state
                .cancel_refused_not_dispatched
                .load(Ordering::SeqCst)
            {
                return Err(Refused::from(Refusal::Timeout));
            }
            if self.state.gate_before_reset.load(Ordering::SeqCst)
                && !self.state.before_reset_settles_error.load(Ordering::SeqCst)
            {
                return Err(Refused::from(Refusal::Timeout).with_prompt_dispatched(false));
            }
            if self.state.cancel_settles_turn.load(Ordering::SeqCst) {
                self.state.turn_cancel_requested.notify_one();
            }
            Ok(())
        }

        async fn set_model(&self, _selection: ModelSelection) -> Result<(), Refused> {
            if self.state.gate_set_model.load(Ordering::SeqCst) {
                self.state.set_model_entered.notify_one();
                self.state.release_set_model.notified().await;
            }
            self.state.set_models.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.state.closes.fetch_add(1, Ordering::SeqCst);
            if self.state.gate_close.load(Ordering::SeqCst) {
                self.state.close_entered.notify_one();
                self.state.release_close.notified().await;
            }
            if self.state.close_failures.swap(0, Ordering::SeqCst) > 0 {
                return Err(Refused::from(Refusal::ProtocolError));
            }
            Ok(ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ))
        }
    }

    async fn reclaim_hub() -> (
        Instance<AgentsHub>,
        RuntimeView,
        tempfile::TempDir,
        Arc<ReclaimState>,
    ) {
        let state = Arc::new(ReclaimState::default());
        let directory = tempfile::tempdir().expect("tempdir");
        let executable = std::env::current_exe().expect("current exe");
        let transport = Transport::Rpc {
            protocol: "agents-hub-reclaim-boundary".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport,
        )];
        let entry = Entry::new(
            "reclaim-boundary".to_owned(),
            None,
            None,
            Vec::new(),
            bindings.clone(),
            None,
        );
        let runtime =
            VerifiedRuntime::verify("reclaim-boundary".to_owned(), bindings, None, &executable)
                .expect("verified runtime");
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(ReclaimDriver {
                state: state.clone(),
            }) as Arc<dyn Driver>],
            directory.path(),
            vec![ExtraRuntime::new(entry, runtime)],
        );
        let instance = Instance::new(hub);
        let discovery = AgentsHub::discover(instance.clone(), None)
            .await
            .expect("discover reclaim runtime");
        let runtime = discovery
            .runtimes
            .iter()
            .find(|runtime| runtime.entry == "reclaim-boundary")
            .cloned()
            .expect("reclaim runtime view");
        (instance, runtime, directory, state)
    }

    fn agentic_contract() -> ContractView {
        ContractView::new(SessionProfileView::Agentic)
    }

    fn prompt_dispatched(error: &JsError) -> Option<bool> {
        let JsError::Fields(fields) = error else {
            return None;
        };
        fields
            .field("promptDispatched")
            .and_then(serde_json::Value::as_bool)
    }

    #[tokio::test]
    async fn hub_close_and_close_all_reclaim_live_sessions() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let _session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime.clone(), agentic_contract())
                .await
                .expect("open live session"),
        );
        let proof = AgentsHub::close_all(instance.clone())
            .await
            .expect("close all");
        assert_eq!(proof.survivors, 0);
        assert_eq!(proof.class, ReclaimClass::Reclaimed);
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
        assert!(!instance.is_disposed(), "closeAll must not dispose the hub");

        let _second = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open second session"),
        );
        AgentsHub::close(instance.clone())
            .await
            .expect("close reclaims and disposes");
        assert_eq!(state.closes.load(Ordering::SeqCst), 2);
        assert!(instance.is_disposed());
    }

    #[tokio::test]
    async fn hub_close_failure_does_not_dispose_for_retry() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let _session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open live session"),
        );
        state.close_failures.store(1, Ordering::SeqCst);
        let error = AgentsHub::close(instance.clone())
            .await
            .expect_err("reclaim failure must propagate");
        assert_eq!(error.code(), Some("PROTOCOL_ERROR"));
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
        assert!(!instance.is_disposed(), "reclaim failure must not dispose");

        AgentsHub::close(instance.clone())
            .await
            .expect("retry close succeeds");
        assert_eq!(state.closes.load(Ordering::SeqCst), 2);
        assert!(instance.is_disposed());
    }

    #[tokio::test]
    async fn close_all_retries_dropped_session_after_reclaim_failure() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
            .await
            .expect("open live session");
        drop(session);
        state.close_failures.store(1, Ordering::SeqCst);
        let error = AgentsHub::close_all(instance.clone())
            .await
            .expect_err("first reclaim fails");
        assert_eq!(error.code(), Some("PROTOCOL_ERROR"));
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
        assert!(!instance.is_disposed());

        let proof = AgentsHub::close_all(instance.clone())
            .await
            .expect("retry reclaims dropped session");
        assert_eq!(proof.class, ReclaimClass::Reclaimed);
        assert_eq!(proof.survivors, 0);
        assert_eq!(state.closes.load(Ordering::SeqCst), 2);
        assert!(!instance.is_disposed());
    }

    #[test]
    fn js_signal_listener_registration_triggers_abort() {
        use nsh_core::element::{JsIn, JsValue};

        let host = super::JsonTestHost::new();
        let raw = host.put(json!({"aborted": false}));
        let signal =
            <AbortSignal as JsValue>::from_js(JsIn::new(&host, raw)).expect("signal listener");
        assert!(!signal.aborted());
        host.call_registered_listener(raw);
        assert!(signal.aborted());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn concurrent_close_waits_for_in_flight_open_and_reclaims() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        state.gate_open.store(true, Ordering::SeqCst);
        tokio::task::LocalSet::new()
            .run_until(async {
                let open_instance = instance.clone();
                let open_runtime = runtime.clone();
                let open = tokio::task::spawn_local(async move {
                    AgentsHub::open_session(open_instance, open_runtime, agentic_contract()).await
                });
                state.open_entered.notified().await;
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { AgentsHub::close(close_instance).await });
                tokio::task::yield_now().await;
                tokio::task::yield_now().await;
                assert!(
                    !close.is_finished(),
                    "close must wait for an in-flight open"
                );
                assert!(!instance.is_disposed());
                state.release_open.notify_one();
                let session = open
                    .await
                    .expect("open task")
                    .expect("in-flight open completes");
                let _session = Instance::new(session);
                close
                    .await
                    .expect("close task")
                    .expect("close reclaims the in-flight session");
                assert!(instance.is_disposed());
                assert_eq!(state.closes.load(Ordering::SeqCst), 1);
                assert_eq!(state.turns.load(Ordering::SeqCst), 0);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn close_started_first_rejects_new_open() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let _live = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime.clone(), agentic_contract())
                .await
                .expect("live session"),
        );
        state.gate_close.store(true, Ordering::SeqCst);
        tokio::task::LocalSet::new()
            .run_until(async {
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { AgentsHub::close(close_instance).await });
                state.close_entered.notified().await;
                let open_instance = instance.clone();
                let open_runtime = runtime.clone();
                let open = tokio::task::spawn_local(async move {
                    AgentsHub::open_session(open_instance, open_runtime, agentic_contract()).await
                });
                tokio::task::yield_now().await;
                assert!(
                    !open.is_finished(),
                    "new open must wait for close to finish"
                );
                state.release_close.notify_one();
                close
                    .await
                    .expect("close task")
                    .expect("close disposes hub");
                let error = match open.await.expect("open task") {
                    Ok(_) => panic!("closed hub rejects a new open"),
                    Err(error) => error,
                };
                assert_eq!(error.code(), Some("HANDLE_CLOSED"));
                assert!(instance.is_disposed());
                assert_eq!(state.closes.load(Ordering::SeqCst), 1);
            })
            .await;
    }

    #[tokio::test]
    async fn reused_session_early_mid_turn_abort_reports_not_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.before_dispatch_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("early abort must settle")
        .expect_err("early aborted turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task dropped");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_abort_while_blocked_before_dispatch_reset_reports_not_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;

        state.gate_before_reset.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.before_reset_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("pre-dispatch abort must settle")
        .expect_err("blocked-before-reset reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task dropped");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_post_dispatch_abort_reports_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;
        state.turn_entered.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        state.hang.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.before_dispatch_entered.notified().await;
            abort_state.release_dispatch.notify_one();
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("reused post-dispatch abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task dropped");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_burst_reset_dispatch_abort_reports_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;
        state.turn_entered.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        state.burst_dispatch.store(true, Ordering::SeqCst);
        state.hang.store(true, Ordering::SeqCst);
        state.cancel_settles_turn.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("burst abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task settled");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_hung_turn_cancel_timeout_error_reports_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;
        state.turn_entered.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        state.burst_dispatch.store(true, Ordering::SeqCst);
        state.hang.store(true, Ordering::SeqCst);
        state
            .cancel_refused_dispatched
            .store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("hung abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task aborted");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_abort_pre_reset_settled_error_reports_not_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;

        state.gate_before_reset.store(true, Ordering::SeqCst);
        state
            .before_reset_settles_error
            .store(true, Ordering::SeqCst);
        state.cancel_settles_turn.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.before_reset_entered.notified().await;
            abort_signal.abort();
            abort_state.release_reset.notify_one();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("settled pre-reset error must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert!(
            state.prompt_dispatched.load(Ordering::SeqCst),
            "settled driver error must override stale previous-turn dispatch state"
        );
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task settled");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_abort_cancel_error_ignores_stale_session_dispatch() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;

        state.gate_before_reset.store(true, Ordering::SeqCst);
        state
            .before_reset_settles_error
            .store(true, Ordering::SeqCst);
        state
            .cancel_refused_not_dispatched
            .store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.before_reset_entered.notified().await;
            abort_signal.abort();
            abort_state.release_reset.notify_one();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("hung pre-reset abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert!(
            state.prompt_dispatched.load(Ordering::SeqCst),
            "stale previous-turn session state must not override cancel-error evidence"
        );
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task aborted");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_duplicate_cancel_abort_invalid_input_reports_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;
        state.turn_entered.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        state.burst_dispatch.store(true, Ordering::SeqCst);
        state.hang.store(true, Ordering::SeqCst);
        state.cancel_invalid_input.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("duplicate-cancel abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task aborted");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_hung_turn_cancel_ok_timeout_abort_reports_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        state.turn_dropped.notified().await;
        state.turn_entered.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        state.burst_dispatch.store(true, Ordering::SeqCst);
        state.hang.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("hung cancel-ok abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background task aborted on cancel-ok timeout");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reused_session_burst_reset_dispatch_ok_settlement_reports_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        state.turn_dropped.notified().await;
        state.turn_entered.notified().await;

        state.gate_dispatch.store(true, Ordering::SeqCst);
        state.burst_dispatch.store(true, Ordering::SeqCst);
        state.hang.store(true, Ordering::SeqCst);
        state.cancel_settles_turn.store(true, Ordering::SeqCst);
        state.cancel_settles_with_ok.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            Session::turn(session.clone(), request, None, None),
        )
        .await
        .expect("burst abort must settle")
        .expect_err("aborted reused turn must refuse");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 2);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task settled");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn concurrent_set_model_blocks_turn_and_abort_before_gate_skips_dispatch() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.gate_set_model.store(true, Ordering::SeqCst);
        tokio::task::LocalSet::new()
            .run_until(async {
                let model_session = session.clone();
                let model = tokio::task::spawn_local(async move {
                    Session::set_model(model_session, ModelSelectionView::new("model-1".to_owned()))
                        .await
                });
                state.set_model_entered.notified().await;
                let signal = AbortSignal::default();
                let request =
                    TurnRequestView::new("second".to_owned()).with_signal(Some(signal.clone()));
                let turn_session = session.clone();
                let turn = tokio::task::spawn_local(async move {
                    Session::turn(turn_session, request, None, None).await
                });
                tokio::task::yield_now().await;
                signal.abort();
                let error = tokio::time::timeout(Duration::from_secs(2), turn)
                    .await
                    .expect("aborted waiting turn settles")
                    .expect("turn task")
                    .expect_err("turn aborted before gate must refuse");
                assert_eq!(error.code(), Some("CANCELLED"));
                assert_eq!(prompt_dispatched(&error), Some(false));
                assert_eq!(state.turns.load(Ordering::SeqCst), 0);
                assert_eq!(state.cancels.load(Ordering::SeqCst), 0);
                state.release_set_model.notify_one();
                model.await.expect("model task").expect("set model");
                assert_eq!(state.set_models.load(Ordering::SeqCst), 1);
            })
            .await;
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn close_all_after_close_returns_handle_closed() {
        let (instance, _runtime, _directory, _state) = reclaim_hub().await;
        AgentsHub::close(instance.clone()).await.expect("close hub");
        let error = AgentsHub::close_all(instance)
            .await
            .expect_err("closed hub must refuse closeAll");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
    }

    #[test]
    fn turn_request_signal_field_accepts_aborted_signal_and_rejects_non_signal() {
        let request: TurnRequestView = nsh_core::element::from_json(&json!({
            "prompt": "hello",
            "signal": {"aborted": true}
        }))
        .expect("aborted signal request");
        assert!(request.signal.expect("signal").aborted());
        assert!(TurnRequestView::new("hello".to_owned()).signal.is_none());
        for bad in [json!({"aborted": "yes"}), json!(7)] {
            let error = nsh_core::element::from_json::<TurnRequestView>(&json!({
                "prompt": "hello",
                "signal": bad
            }))
            .expect_err("non-signal must fail");
            assert!(
                error.0.contains("signal") || error.0.contains("AbortSignal"),
                "unexpected: {}",
                error.0
            );
        }
    }

    #[tokio::test]
    async fn already_aborted_signal_cancels_session_turn_without_prompt_dispatch() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        let request: TurnRequestView = nsh_core::element::from_json(&json!({
            "prompt": "hello",
            "signal": {"aborted": true}
        }))
        .expect("aborted signal request");
        let error = Session::turn(session.clone(), request, None, None)
            .await
            .expect_err("already-aborted signal must refuse");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert_eq!(state.turns.load(Ordering::SeqCst), 0);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn already_aborted_signal_on_reused_session_reports_current_turn_not_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        state.release_turn.notify_one();
        Session::turn(
            session.clone(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first turn succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        assert_eq!(state.turns.load(Ordering::SeqCst), 1);

        let request: TurnRequestView = nsh_core::element::from_json(&json!({
            "prompt": "second",
            "signal": {"aborted": true}
        }))
        .expect("aborted signal request");
        let error = Session::turn(session.clone(), request, None, None)
            .await
            .expect_err("already-aborted signal must refuse on reused session");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert_eq!(state.turns.load(Ordering::SeqCst), 1);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn already_aborted_signal_cancels_run_once_without_prompt_dispatch() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        let request: TurnRequestView = nsh_core::element::from_json(&json!({
            "prompt": "hello",
            "signal": {"aborted": true}
        }))
        .expect("aborted signal request");
        let error = AgentsHub::run_once(
            instance.clone(),
            runtime,
            agentic_contract(),
            request,
            None,
            None,
        )
        .await
        .expect_err("already-aborted runOnce must refuse");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert_eq!(state.turns.load(Ordering::SeqCst), 0);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn already_aborted_signal_on_reused_run_once_reports_not_dispatched() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        state.release_turn.notify_one();
        AgentsHub::run_once(
            instance.clone(),
            runtime.clone(),
            agentic_contract(),
            TurnRequestView::new("first".to_owned()),
            None,
            None,
        )
        .await
        .expect("first runOnce succeeds");
        assert!(state.prompt_dispatched.load(Ordering::SeqCst));
        assert_eq!(state.turns.load(Ordering::SeqCst), 1);

        let request: TurnRequestView = nsh_core::element::from_json(&json!({
            "prompt": "second",
            "signal": {"aborted": true}
        }))
        .expect("aborted signal request");
        let error = AgentsHub::run_once(
            instance.clone(),
            runtime,
            agentic_contract(),
            request,
            None,
            None,
        )
        .await
        .expect_err("already-aborted runOnce must refuse on reused state");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(false));
        assert_eq!(state.turns.load(Ordering::SeqCst), 1);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        assert_eq!(state.closes.load(Ordering::SeqCst), 2);
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[tokio::test]
    async fn mid_turn_signal_abort_cancels_session_turn_and_settles() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        state.hang.store(true, Ordering::SeqCst);
        let session = Instance::new(
            AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
                .await
                .expect("open session"),
        );
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("hello".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = Session::turn(session.clone(), request, None, None)
            .await
            .expect_err("aborted session turn must settle");
        aborter.await.expect("aborter");
        assert!(signal.aborted());
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 1);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task aborted");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn mid_turn_signal_abort_cancels_run_once_and_settles() {
        let (instance, runtime, _directory, state) = reclaim_hub().await;
        state.hang.store(true, Ordering::SeqCst);
        let signal = AbortSignal::default();
        let request = TurnRequestView::new("hello".to_owned()).with_signal(Some(signal.clone()));
        let abort_state = state.clone();
        let abort_signal = signal.clone();
        let aborter = tokio::spawn(async move {
            abort_state.turn_entered.notified().await;
            abort_signal.abort();
        });
        let error = AgentsHub::run_once(
            instance.clone(),
            runtime,
            agentic_contract(),
            request,
            None,
            None,
        )
        .await
        .expect_err("aborted runOnce must settle");
        aborter.await.expect("aborter");
        assert_eq!(error.code(), Some("CANCELLED"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(state.turns.load(Ordering::SeqCst), 1);
        assert_eq!(state.cancels.load(Ordering::SeqCst), 1);
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), state.turn_dropped.notified())
            .await
            .expect("background turn task aborted");
        assert!(!state.turn_active.load(Ordering::SeqCst));
        AgentsHub::close(instance).await.expect("close hub");
    }
}
