//! Public contract tests for the kernel foundation types.

use std::error::Error;
use std::path::PathBuf;
use std::time::Duration;

use agents_hub::{
    AgenticSession, Attestation, Capabilities, CatalogSource, Destination, DriverId, McpServer,
    McpTransport, ModelCatalog, ModelInfo, ModelSelection, OneShotTask, PermissionMode,
    ProviderInfo, PureReasoning, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Sdk,
    SessionBounds, SessionHandle, SessionOptions, SessionProfile, SessionSeal, Transport,
    TurnFrame, TurnHandle, readonly_reason,
};
use serde_json::json;

fn destination() -> Destination {
    Destination {
        provider: "fixture".into(),
        model_id: "fixture-model".into(),
        api: "responses".into(),
        base_url: "https://fixture.invalid/v1".into(),
    }
}

#[test]
fn every_refusal_round_trips_through_wire_and_json() {
    assert_eq!(Refusal::ALL.len(), 24);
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
    };
    assert!(refused.to_string().starts_with("INTERNAL: "));
    assert!(refused.source().is_some());
}

#[test]
fn narrow_never_raises_a_declared_capability() {
    let declared = Capabilities {
        streaming: true,
        cancel: false,
        zero_tool_seal: true,
        destination_attestation: false,
        permission_policy: true,
        mcp_injection: false,
        resume: true,
    };
    let observed = Capabilities {
        streaming: false,
        cancel: true,
        zero_tool_seal: true,
        destination_attestation: true,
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
            zero_tool_seal: true,
            destination_attestation: false,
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
            value.zero_tool_seal,
            value.destination_attestation,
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
            "zero_tool_seal",
            "destination_attestation",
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
        zero_tool_seal: true,
        destination_attestation: true,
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
            zero_tool_seal: true,
            ..Capabilities::default()
        },
        Capabilities {
            destination_attestation: true,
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
                2 => available.zero_tool_seal = false,
                3 => available.destination_attestation = false,
                4 => available.permission_policy = false,
                5 => available.mcp_injection = false,
                6 => available.resume = false,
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
    use agents_hub::VerifiedRuntime;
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
            Transport::Rpc {
                protocol: "fixture".to_owned(),
                args: vec![],
            },
            &link,
            vec![],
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
        let changed = Destination {
            base_url: base_url.into(),
            ..valid.clone()
        };
        assert!(!changed.is_readable(), "{base_url}");
    }
    assert!(
        Destination {
            base_url: " https://fixture.invalid ".into(),
            ..valid
        }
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

    let blank_consent = Destination {
        provider: " \t".into(),
        ..consent.clone()
    };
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
        Some(Destination {
            base_url: "not-a-url".into(),
            ..consent.clone()
        }),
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
        Some(vec![Destination {
            api: "different".into(),
            ..consent.clone()
        }]),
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
        Destination {
            provider: "other".into(),
            ..consent.clone()
        },
        Destination {
            model_id: "other".into(),
            ..consent.clone()
        },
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
        Destination {
            api: "other".into(),
            ..consent.clone()
        },
        Destination {
            base_url: "https://other.invalid/v1".into(),
            ..consent.clone()
        },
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
fn pure_reasoning_validates_consent_and_single_object_prompt() {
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
    for prompt in ["", "not json", "[]", "null", "{} {}"] {
        assert_eq!(
            PureReasoning::new(destination(), prompt.into(), json!({}))
                .unwrap_err()
                .code,
            Refusal::InvalidInput,
        );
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
            zero_tool_seal: true,
            destination_attestation: true,
            ..Capabilities::default()
        }
    );
}

#[test]
fn permission_mode_defaults_to_deny_all() {
    let mode = PermissionMode::default();
    assert_eq!(mode, PermissionMode::DenyAll);
    assert_ne!(mode, PermissionMode::AllowAll);
}

#[test]
fn agentic_session_requires_streaming_and_cancel_only() {
    let session = AgenticSession::new(Vec::new()).expect("empty MCP list");
    assert_eq!(
        *session.bounds(),
        SessionBounds {
            max_turns: 16,
            idle: Duration::from_secs(300),
            working_set: 8
        }
    );
    assert!(session.mcp_servers().is_empty());
    assert_eq!(
        AgenticSession::required_capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    );
    let server = McpServer {
        name: "fixture".into(),
        transport: McpTransport::Stdio {
            command: "fixture".into(),
            args: vec![],
        },
    };
    assert_eq!(
        AgenticSession::new(vec![server]).unwrap_err().code,
        Refusal::Unsupported,
    );
}

#[test]
fn agentic_session_bounds_are_configurable() {
    let bounds = SessionBounds {
        max_turns: 3,
        idle: Duration::from_secs(15),
        working_set: 2,
    };
    let session = AgenticSession::new(Vec::new())
        .expect("empty MCP list")
        .with_bounds(bounds);
    assert_eq!(*session.bounds(), bounds);
}

#[test]
#[cfg(unix)]
fn verified_runtime_constructor_registers_through_public_ingress() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use agents_hub::VerifiedRuntime;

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
            Transport::Rpc {
                protocol: "fixture".into(),
                args: vec![],
            },
            &executable,
            vec!["--fixture".into()],
        )
        .expect("verify fixture"),
    );
    let runtime = registry.resolve(&handle).expect("resolve issued handle");
    assert_eq!(runtime.entry_id, "fixture");
    assert_eq!(runtime.canonical, canonical);
    assert_eq!(runtime.args, vec!["--fixture".to_owned()]);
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
    let minters: [Minter; 3] = [
        ("rt_", || RuntimeHandle::mint().as_str().to_owned()),
        ("ses_", || SessionHandle::mint().as_str().to_owned()),
        ("turn_", || TurnHandle::mint().as_str().to_owned()),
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
    let providers = vec![ProviderInfo {
        id: "codex".into(),
        models: vec![ModelInfo {
            model_id: "gpt-fixture".into(),
            api: None,
            base_url: None,
        }],
    }];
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
    assert_eq!(
        readonly_reason::DRIVER_PINNED_DESTINATION,
        "driver_pinned_destination"
    );
    assert_eq!(
        readonly_reason::FIXTURE_MANAGED_DESTINATION,
        "fixture_managed_destination"
    );
}

#[test]
fn model_catalog_wire_shape_is_closed_and_snake_case() {
    let catalogs = [
        CatalogSource::CodexModelList,
        CatalogSource::OmpRpcAvailableModels,
        CatalogSource::DshDriverProfile,
        CatalogSource::Fixture,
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
            "dsh_driver_profile",
            "fixture",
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
        vec![ProviderInfo {
            id: "provider-fixture".into(),
            models: vec![ModelInfo {
                model_id: "model-fixture".into(),
                api: Some("responses".into()),
                base_url: Some("https://fixture.invalid/v1".into()),
            }],
        }],
    );
    let encoded = serde_json::to_value(&catalog).expect("serialize catalog");
    assert_eq!(
        encoded,
        json!({
            "providers": [{
                "id": "provider-fixture",
                "models": [{
                    "model_id": "model-fixture",
                    "api": "responses",
                    "base_url": "https://fixture.invalid/v1"
                }]
            }],
            "source": "omp_rpc_available_models",
            "customizable": true,
            "readonly_reason": null
        })
    );
    assert_eq!(
        serde_json::from_value::<ModelCatalog>(encoded).expect("deserialize catalog"),
        catalog
    );
}

#[test]
fn one_shot_and_wire_contracts_keep_their_shapes() {
    assert_eq!(
        OneShotTask::required_capabilities(),
        Capabilities {
            streaming: true,
            ..Capabilities::default()
        }
    );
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
    for sdk in [Sdk::Claude, Sdk::Codex, Sdk::Dsh, Sdk::OmpRpc] {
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
    for (profile, literal) in [
        (SessionProfile::Agentic, "agentic"),
        (SessionProfile::PureReasoning, "pure_reasoning"),
        (SessionProfile::OneShot, "one_shot"),
    ] {
        assert_eq!(profile.as_str(), literal);
        assert_eq!(<&'static str>::from(profile), literal);
        assert_eq!(String::from(profile), literal);
        assert_eq!(profile.to_string(), literal);
        assert_eq!(SessionProfile::parse(literal).expect("parse"), profile);
        assert_eq!(
            literal.parse::<SessionProfile>().expect("from_str"),
            profile
        );
    }
    for bad in ["", "Agentic", "pure-reasoning", "latency"] {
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
fn session_options_v2_defaults_and_builder() {
    let options = SessionOptions::new("/tmp/fixture");
    assert_eq!(options.profile, SessionProfile::Agentic);
    assert_eq!(options.permission_mode, PermissionMode::DenyAll);
    assert_eq!(options.cwd, PathBuf::from("/tmp/fixture"));
    assert_eq!(options.timeout, None);
    assert_eq!(options.model, None);
    let options = options.with_profile(SessionProfile::OneShot);
    assert_eq!(options.profile, SessionProfile::OneShot);
    let debug = format!("{options:?}");
    assert!(debug.contains("profile: OneShot"));
    assert!(debug.contains("timeout: None"));
    assert!(debug.contains("model: None"));
    let selection = ModelSelection {
        provider: Some("provider".into()),
        model_id: "model".into(),
    };
    let options = SessionOptions {
        timeout: Some(Duration::from_millis(50)),
        model: Some(selection.clone()),
        ..SessionOptions::new("/tmp/other")
    };
    assert_eq!(options.model, Some(selection));
}
