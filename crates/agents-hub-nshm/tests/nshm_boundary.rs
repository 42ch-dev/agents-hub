use agents_hub::Refusal;
use agents_hub_nshm::{AgentsHub, RefusalCode, SessionProfileView};
use nsh_core::element::description::{ExportKind, SetDescription};

fn declarations() -> SetDescription {
    SetDescription::of(&agents_hub_nshm::registry()).expect("one specifier")
}

#[cfg(all(feature = "fixture", unix))]
static HOME_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(feature = "fixture")]
static FIXTURE_PLAN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(feature = "fixture")]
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

#[cfg(feature = "fixture")]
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
        assert!(
            !message.contains(value),
            "refusal leaked supplied value {value:?}: {message}"
        );
    }
    if let Some(root) = root {
        let root = root.to_string_lossy();
        assert!(
            !message.contains(root.as_ref()),
            "refusal leaked a host location: {message}"
        );
    }
    for word in FORBIDDEN_HOST_WORDS {
        assert!(
            !message.contains(word),
            "refusal leaked forbidden term {word:?}: {message}"
        );
    }
}

#[test]
fn exposes_only_the_documented_agents_hub_class() {
    let set = declarations();
    assert_eq!(set.specifier, "agents-hub");
    assert!(set.undocumented.is_empty(), "{:?}", set.undocumented);
    assert_eq!(
        set.exports_of(ExportKind::Class).collect::<Vec<_>>(),
        ["AgentsHub", "Session"]
    );
    assert_eq!(set.exports.len(), 2);
}

#[test]
fn declarations_are_opaque_and_forbid_host_control() {
    let set = declarations();
    for signature in [
        "static refusalCodes(): (RefusalCode)[];",
        "static capabilityNames(): (string)[];",
        "static parseRuntime(token: string): RuntimeView | null",
        "static parseRefusal(error: unknown): RefusalView | null",
        "listModels(runtime: RuntimeView): Promise<ModelCatalogView>",
        "capabilitiesFor(runtime: RuntimeView, profile: SessionProfileView): CapabilityView",
        "capabilitySupportFor(runtime: RuntimeView, profile: SessionProfileView): CapabilitySupportView",
        "supportedProfiles(runtime: RuntimeView): (SessionProfileView)[]",
        "pureReasoningSupportFor(runtime: RuntimeView, profile: SessionProfileView): PureReasoningSupportView",
        "structuredShotSupportFor(runtime: RuntimeView, profile: SessionProfileView): StructuredShotSupportView",
        "probeFor(runtime: RuntimeView, profile: SessionProfileView): Promise<ProbeView>",
    ] {
        assert!(
            set.declarations.contains(signature),
            "missing signature {signature:?} in:\n{}",
            set.declarations
        );
    }
    for word in [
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
            !set.declarations.contains(word),
            "forbidden word {word:?} in:\n{}",
            set.declarations
        );
    }
    assert!(AgentsHub::refusal_codes().len() == Refusal::ALL.len());
    assert!(AgentsHub::capability_names().len() == 5);
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn probe_reports_the_verified_registry_entry_id() {
    use agents_hub_nshm::{AgentsHub, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let fixture = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let probed = AgentsHub::probe_for(
        instance.clone(),
        fixture.clone(),
        SessionProfileView::Agentic,
    )
    .await
    .expect("probe");
    assert_eq!(probed.runtime.handle, fixture.handle);
    assert_eq!(probed.runtime.entry, "fixture-scripted");
    assert_eq!(probed.driver, "acp");
    assert_eq!(probed.profile, SessionProfileView::Agentic);
    assert_eq!(probed.support.streaming, CapabilitySupport::Supported);
    assert_eq!(probed.support.cancel, CapabilitySupport::Supported);
    assert_eq!(
        probed.support.permission_policy,
        CapabilitySupport::Supported
    );
    assert_eq!(
        probed.support.mcp_injection,
        CapabilitySupport::NotImplemented
    );
    assert_eq!(probed.support.resume, CapabilitySupport::NotImplemented);
    assert_eq!(
        probed.supported_profiles,
        vec![
            SessionProfileView::Agentic,
            SessionProfileView::PureReasoning,
            SessionProfileView::StructuredShot,
        ]
    );
    assert_eq!(
        probed.pure_reasoning_support.zero_tool_seal,
        CapabilitySupport::Supported
    );
    assert_eq!(
        probed.pure_reasoning_support.destination_attestation,
        CapabilitySupport::Supported
    );
    assert_eq!(
        probed.structured_shot_support.output_schema,
        CapabilitySupport::Supported
    );

    let profiles =
        AgentsHub::supported_profiles(instance.clone(), fixture.clone()).expect("profiles");
    assert_eq!(profiles, probed.supported_profiles);
    let pure_reasoning_support = AgentsHub::pure_reasoning_support_for(
        instance.clone(),
        fixture.clone(),
        SessionProfileView::PureReasoning,
    )
    .expect("pure reasoning support");
    assert_eq!(pure_reasoning_support, probed.pure_reasoning_support);
    let structured_shot_support = AgentsHub::structured_shot_support_for(
        instance.clone(),
        fixture.clone(),
        SessionProfileView::Agentic,
    )
    .expect("one shot support");
    assert_eq!(structured_shot_support, probed.structured_shot_support);
    let support =
        AgentsHub::capability_support_for(instance.clone(), fixture, SessionProfileView::Agentic)
            .expect("capability support");
    assert_eq!(support, probed.support);
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn discover_adaptations_cover_manifest_entries_and_fixture() {
    use agents_hub::discovery::Discovery;
    use agents_hub_nshm::OpenOptions;
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    assert!(view.adaptations.len() > manifest.entries.len());
    for (entry, adaptation) in manifest.entries.iter().zip(&view.adaptations) {
        assert_eq!(adaptation.entry, entry.id);
    }
    let scripted = view
        .adaptations
        .iter()
        .find(|adaptation| adaptation.entry == "fixture-scripted")
        .expect("fixture adaptation");
    assert_eq!(
        (scripted.status.as_str(), scripted.reason.as_str()),
        ("ready", "none")
    );
    assert_eq!(
        scripted.supported_profiles,
        vec![
            SessionProfileView::Agentic,
            SessionProfileView::PureReasoning,
            SessionProfileView::StructuredShot,
        ]
    );
    assert_eq!(scripted.profile_bindings.len(), 3);
    for (row, expected_profile) in scripted.profile_bindings.iter().zip([
        SessionProfileView::Agentic,
        SessionProfileView::PureReasoning,
        SessionProfileView::StructuredShot,
    ]) {
        assert_eq!(row.binding, "fixture");
        assert_eq!(row.profile, expected_profile);
        assert_eq!(
            (row.status.as_str(), row.reason.as_str()),
            ("ready", "none")
        );
        assert_eq!(row.driver.as_deref(), Some("acp"));
        assert_eq!(row.support.streaming, CapabilitySupport::Supported);
        assert_eq!(
            row.pure_reasoning_support.zero_tool_seal,
            CapabilitySupport::Supported
        );
        assert_eq!(
            row.pure_reasoning_support.destination_attestation,
            CapabilitySupport::Supported
        );
        assert_eq!(
            row.structured_shot_support.output_schema,
            CapabilitySupport::Supported
        );
    }
    assert!(scripted.catalog_available);
    assert_eq!(scripted.catalog_source.as_deref(), Some("fixture"));
    let expected: Vec<(String, String)> = manifest
        .probe_commands()
        .into_iter()
        .map(|(entry_id, spelling)| (spelling, entry_id))
        .collect();
    let observed: Vec<(String, String)> = view
        .spellings
        .iter()
        .map(|row| (row.spelling.clone(), row.entry.clone()))
        .collect();
    assert_eq!(observed, expected);
    assert!(
        view.spellings
            .iter()
            .any(|row| row.spelling == "claude-code" && row.entry == "claude")
    );
    let manifest_ids: std::collections::BTreeSet<&str> = manifest
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    let manifest_order: std::collections::BTreeMap<&str, usize> = manifest
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.id.as_str(), index))
        .collect();
    let runtime_entries: std::collections::BTreeSet<&str> = view
        .runtimes
        .iter()
        .map(|runtime| runtime.entry.as_str())
        .collect();
    let mut handles = std::collections::BTreeSet::new();
    for runtime in &view.runtimes {
        assert!(
            handles.insert(runtime.handle.as_str()),
            "duplicate runtime handle {}",
            runtime.handle
        );
    }
    let mut bucket_ids = std::collections::BTreeSet::new();
    for bucket in [&view.not_installed, &view.probe_failed, &view.untrusted] {
        let mut previous = None;
        for id in bucket {
            assert!(
                manifest_ids.contains(id.as_str()),
                "bucket id {id} is not a canonical manifest entry id"
            );
            assert!(
                bucket_ids.insert(id.as_str()),
                "duplicate canonical bucket id {id}"
            );
            assert!(
                !runtime_entries.contains(id.as_str()),
                "entry {id} appears in both runtimes and a non-verified bucket"
            );
            let order = manifest_order[id.as_str()];
            if let Some(previous) = previous {
                assert!(previous < order, "bucket id {id} is out of manifest order");
            }
            previous = Some(order);
        }
    }
    AgentsHub::close(instance).await.expect("close hub");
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
    let entry = agents_hub::manifest::Entry {
        id: "no-driver".to_owned(),
        display_name: None,
        command: None,
        aliases: Vec::new(),
        bindings: vec![agents_hub::ProfileBinding {
            id: "agentic-binding".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport,
        }],
        catalog: None,
        probe: None,
    };
    let adaptation = agents_hub::classify(&entry, &Discovered::NotInstalled, &hub);
    let json = to_json(&agents_hub_nshm::AdaptationView::from(adaptation));
    assert_eq!(
        json,
        serde_json::json!({
            "entry": "no-driver",
            "status": "unadapted",
            "reason": "driver_not_registered",
            "supportedProfiles": [],
            "profileBindings": [{
                "binding": "agentic-binding",
                "profile": "agentic",
                "status": "unadapted",
                "reason": "driver_not_registered",
                "driver": null,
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
        })
    );
}

#[test]
fn discovery_view_documents_opaque_buckets() {
    let declarations = declarations().declarations;
    for field in [
        "notInstalled: (string)[]",
        "probeFailed: (string)[]",
        "untrusted: (string)[]",
        "adaptations: (AdaptationView)[]",
        "spellings: (SpellingView)[]",
    ] {
        assert!(
            declarations.contains(field),
            "missing discovery field {field}:\n{declarations}"
        );
    }
    assert!(
        !declarations.contains("detected:"),
        "detected bucket must be removed:\n{declarations}"
    );
}

#[test]
fn contract_view_carries_static_permission_mode_without_callbacks() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::ContractView>();
    assert_send_sync::<agents_hub_nshm::PermissionMode>();
    let declarations = declarations().declarations;
    assert!(declarations.contains("export type PermissionMode = \"denyAll\" | \"allowAll\";"));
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
}

#[test]
fn session_options_and_structured_shot_views_parse_strictly() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::ModelSelectionView>();
    assert_send_sync::<agents_hub_nshm::TurnRequestView>();
    let declarations = declarations().declarations;
    for field in [
        "export interface ModelSelectionView {",
        "provider?: string | null;",
        "modelId: string;",
        "cwd?: string | null;",
        "timeoutMs?: number | null;",
        "model?: ModelSelectionView | null;",
        "deadlineMs?: number | null;",
        "resume?: string | null;",
        "mcpServers?: (McpServerView)[] | null;",
    ] {
        assert!(
            declarations.contains(field),
            "missing session declaration {field}:\n{declarations}"
        );
    }
    let contract: agents_hub_nshm::ContractView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "structured_shot",
            "cwd": "/tmp/session",
            "timeoutMs": 1500,
            "model": {"provider": "provider", "modelId": "model"}
        }))
        .expect("options contract");
    assert_eq!(contract.cwd.as_deref(), Some("/tmp/session"));
    assert_eq!(contract.timeout_ms, Some(1500));
    assert_eq!(
        contract.model,
        Some(agents_hub_nshm::ModelSelectionView {
            provider: Some("provider".to_owned()),
            model_id: "model".to_owned(),
        })
    );
    let request: agents_hub_nshm::TurnRequestView =
        nsh_core::element::from_json(&serde_json::json!({
            "profile": "structured_shot",
            "prompt": "task",
            "outputSchema": {"type": "object"},
            "deadlineMs": 900
        }))
        .expect("one-shot request");
    assert_eq!(request.deadline_ms, Some(900));
    assert_eq!(
        request.output_schema,
        Some(serde_json::json!({"type": "object"}))
    );
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(
        &serde_json::json!({"profile": "agentic", "timeoutMs": 1.5}),
    )
    .expect_err("fractional duration must fail");
    assert!(error.0.contains("timeoutMs"), "unexpected: {}", error.0);
    let error =
        nsh_core::element::from_json::<agents_hub_nshm::TurnRequestView>(&serde_json::json!({
            "profile": "structured_shot",
            "prompt": "task",
            "deadlineMs": -1
        }))
        .expect_err("negative deadline must fail");
    assert!(error.0.contains("deadlineMs"), "unexpected: {}", error.0);
}

#[test]
fn contract_view_parses_resume_and_mcp_servers_strictly() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<agents_hub_nshm::McpServerView>();
    assert_send_sync::<agents_hub_nshm::McpTransportView>();
    let declarations = declarations().declarations;
    for field in [
        "export interface McpServerView {",
        "transport: McpTransportView;",
        "program?: string | null;",
        "args?: (string)[] | null;",
        "envKeys?: (string)[] | null;",
        "url?: string | null;",
        "resume?: string | null;",
        "mcpServers?: (McpServerView)[] | null;",
    ] {
        assert!(
            declarations.contains(field),
            "missing MCP declaration {field}:\n{declarations}"
        );
    }
    assert!(
        declarations.contains("export type McpTransportView = \"stdio\" | \"http\" | \"sse\";")
    );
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
                {"name": "http", "transport": "http", "url": "https://fixture.invalid/mcp"},
                {"name": "sse", "transport": "sse", "url": "https://fixture.invalid/sse"}
            ]
        }))
        .expect("contract with resume and mcp servers");
    assert_eq!(contract.resume.as_deref(), Some("resume-token"));
    let views = contract.mcp_servers.expect("mcp servers");
    assert_eq!(views.len(), 3);
    assert_eq!(views[0].name, "stdio");
    assert_eq!(views[0].transport, agents_hub_nshm::McpTransportView::Stdio);
    assert_eq!(views[0].program.as_deref(), Some("fixture-mcp"));
    assert_eq!(views[0].args, Some(vec!["--stdio".to_owned()]));
    assert_eq!(views[0].env_keys, Some(vec!["CUSTOM_MODE".to_owned()]));
    assert_eq!(views[0].url, None);
    assert_eq!(views[1].transport, agents_hub_nshm::McpTransportView::Http);
    assert_eq!(views[1].url.as_deref(), Some("https://fixture.invalid/mcp"));
    assert_eq!(views[2].transport, agents_hub_nshm::McpTransportView::Sse);
    let converted: Vec<agents_hub::McpServer> = views.into_iter().map(Into::into).collect();
    assert_eq!(
        converted[0],
        agents_hub::McpServer {
            name: "stdio".into(),
            transport: agents_hub::McpTransport::Stdio {
                command: "fixture-mcp".into(),
                args: vec!["--stdio".into()],
                env_keys: vec!["CUSTOM_MODE".into()],
            },
        }
    );
    assert_eq!(
        converted[1].transport,
        agents_hub::McpTransport::Http {
            url: "https://fixture.invalid/mcp".into(),
        }
    );
    assert_eq!(
        converted[2].transport,
        agents_hub::McpTransport::Sse {
            url: "https://fixture.invalid/sse".into(),
        }
    );
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(&serde_json::json!({
        "profile": "agentic",
        "mcpServers": [{"name": "bad", "transport": "websocket"}]
    }))
    .expect_err("unknown transport must fail");
    assert!(error.0.contains("transport"), "unexpected: {}", error.0);
    let error = nsh_core::element::from_json::<agents_hub_nshm::ContractView>(&serde_json::json!({
        "profile": "agentic",
        "mcpServers": [{
            "name": "bad",
            "transport": "http",
            "url": "https://fixture.invalid/mcp",
            "envValues": ["x"]
        }]
    }))
    .expect_err("unknown field must fail");
    assert!(
        error.0.contains("envValues") || error.0.contains("unknown"),
        "unexpected: {}",
        error.0
    );
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn open_session_rejects_invalid_and_unsupported_resume_and_mcp() {
    use agents_hub_nshm::{AgentsHub, ContractView, McpServerView, McpTransportView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let server = |name: &str| McpServerView {
        name: name.to_owned(),
        transport: McpTransportView::Http,
        program: None,
        args: None,
        env_keys: None,
        url: Some("https://fixture.invalid/mcp".to_owned()),
    };
    let contract = |profile: &str,
                    resume: Option<String>,
                    mcp_servers: Option<Vec<McpServerView>>| ContractView {
        profile: profile.to_owned(),
        permission_mode: None,
        cwd: None,
        timeout_ms: None,
        model: None,
        resume,
        mcp_servers,
    };
    let cases = [
        (
            contract("agentic", Some("bad token".to_owned()), None),
            "INVALID_INPUT",
            vec!["bad token"],
        ),
        (
            contract("agentic", Some("resume-token".to_owned()), None),
            "UNSUPPORTED",
            vec!["resume-token"],
        ),
        (
            contract("agentic", None, Some(vec![server("Bad Name")])),
            "INVALID_INPUT",
            vec!["Bad Name"],
        ),
        (
            contract("agentic", None, Some(vec![server("valid-mcp")])),
            "UNSUPPORTED",
            vec!["fixture.invalid"],
        ),
        (
            contract("pure_reasoning", Some("resume-token".to_owned()), None),
            "INVALID_INPUT",
            vec!["resume-token"],
        ),
        (
            contract("pure_reasoning", None, Some(vec![server("valid-mcp")])),
            "INVALID_INPUT",
            vec!["fixture.invalid"],
        ),
    ];
    for (contract, expected, supplied) in cases {
        let error = match AgentsHub::open_session(instance.clone(), runtime.clone(), contract).await
        {
            Ok(_) => panic!("invalid or unsupported resume/MCP must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some(expected));
        assert_refusal_redacted(&error, &supplied, Some(root.path()));
    }
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn register_acp_agent_accepts_and_returns_an_opaque_runtime_view() {
    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = AcpAgentSpecView {
        id: "custom-acp-nshm".to_owned(),
        program: "ls".to_owned(),
        argv: vec![
            "--nshm-argv-marker".to_owned(),
            "arg-value-marker".to_owned(),
        ],
        client_info: Some(ClientInfoView {
            name: "nshm-client-marker".to_owned(),
            version: "9.9.9".to_owned(),
        }),
        env_keys: vec!["AGENTS_HUB_TEST_FORWARD".to_owned()],
    };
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
        assert!(
            !text.contains(word),
            "runtime view leaked forbidden term {word:?}: {text}"
        );
    }
    for value in [
        "ls",
        "--nshm-argv-marker",
        "arg-value-marker",
        "nshm-client-marker",
        "9.9.9",
        "AGENTS_HUB_TEST_FORWARD",
        root.path().to_string_lossy().as_ref(),
    ] {
        assert!(
            !text.contains(value),
            "runtime view leaked supplied value {value:?}: {text}"
        );
    }
    let mut conflicting = spec;
    conflicting
        .argv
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
        let capabilities = AgentsHub::capabilities_for(
            instance.clone(),
            view.clone(),
            SessionProfileView::Agentic,
        )
        .expect("capabilities");
        assert!(capabilities.streaming);
    }
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn register_acp_agent_mirrors_the_invalid_spec_matrix() {
    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let base = AcpAgentSpecView {
        id: "custom-acp-nshm".to_owned(),
        program: "ls".to_owned(),
        argv: vec!["--secret-argv-marker".to_owned()],
        client_info: Some(ClientInfoView {
            name: "client-marker".to_owned(),
            version: "1.0".to_owned(),
        }),
        env_keys: vec!["AGENTS_HUB_TEST_FORWARD".to_owned()],
    };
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
    push("absolute program", |spec| {
        spec.program = "/usr/bin/env".to_owned()
    });
    push("long program", |spec| spec.program = "p".repeat(257));
    push("nul in argv", |spec| {
        spec.argv = vec!["safe-arg".to_owned(), "bad\0argv-marker".to_owned()]
    });
    push("empty client name", |spec| {
        spec.client_info = Some(ClientInfoView {
            name: String::new(),
            version: "1".to_owned(),
        });
    });
    push("long client name", |spec| {
        spec.client_info = Some(ClientInfoView {
            name: "n".repeat(129),
            version: "1".to_owned(),
        });
    });
    push("control client name", |spec| {
        spec.client_info = Some(ClientInfoView {
            name: "bad\nname".to_owned(),
            version: "1".to_owned(),
        });
    });
    push("empty client version", |spec| {
        spec.client_info = Some(ClientInfoView {
            name: "client".to_owned(),
            version: String::new(),
        });
    });
    push("long client version", |spec| {
        spec.client_info = Some(ClientInfoView {
            name: "client".to_owned(),
            version: "v".repeat(129),
        });
    });
    push("control client version", |spec| {
        spec.client_info = Some(ClientInfoView {
            name: "client".to_owned(),
            version: "1\u{7}".to_owned(),
        });
    });
    push("lowercase env key", |spec| {
        spec.env_keys = vec!["custom_token".to_owned()];
    });
    push("digit env key", |spec| {
        spec.env_keys = vec!["1TOKEN".to_owned()];
    });
    push("hyphen env key", |spec| {
        spec.env_keys = vec!["CUSTOM-TOKEN".to_owned()];
    });
    push("empty env key", |spec| spec.env_keys = vec![String::new()]);
    push("long env key", |spec| spec.env_keys = vec!["A".repeat(129)]);
    push("duplicate env key", |spec| {
        spec.env_keys = vec!["CUSTOM_TOKEN".to_owned(), "CUSTOM_TOKEN".to_owned()];
    });
    push("PATH env key", |spec| {
        spec.env_keys = vec!["PATH".to_owned()]
    });
    push("HOME env key", |spec| {
        spec.env_keys = vec!["HOME".to_owned()]
    });
    push("XDG env key", |spec| {
        spec.env_keys = vec!["XDG_CONFIG_HOME".to_owned()];
    });
    push("fixture env key", |spec| {
        spec.env_keys = vec!["FIXTURE_PLAN".to_owned()];
    });
    push("ld env key", |spec| {
        spec.env_keys = vec!["LD_PRELOAD".to_owned()];
    });
    push("dyld env key", |spec| {
        spec.env_keys = vec!["DYLD_INSERT_LIBRARIES".to_owned()];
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
        let argv: Vec<String> = spec.argv.clone();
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

#[cfg(feature = "fixture")]
#[tokio::test]
async fn register_acp_agent_refuses_missing_and_failed_probes() {
    use agents_hub_nshm::{AcpAgentSpecView, ClientInfoView, OpenOptions};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = |program: &str, argv: &str| AcpAgentSpecView {
        id: "custom-acp-nshm".to_owned(),
        program: program.to_owned(),
        argv: vec![argv.to_owned()],
        client_info: Some(ClientInfoView {
            name: "client-marker".to_owned(),
            version: "1.0".to_owned(),
        }),
        env_keys: vec!["AGENTS_HUB_TEST_FORWARD".to_owned()],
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
            .expect_err("probe failure");
    assert_eq!(error.code(), Some("PROBE_FAILED"));
    assert_refusal_redacted(
        &error,
        &["\0", "--probe-failed-argv-marker"],
        Some(root.path()),
    );
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(all(feature = "fixture", unix))]
#[tokio::test]
async fn register_acp_agent_refuses_an_untrusted_program_without_host_details() {
    use std::os::unix::fs::PermissionsExt;

    use agents_hub_nshm::{AcpAgentSpecView, OpenOptions};
    use nsh_core::prelude::Instance;

    let _guard = HOME_ENV_LOCK.lock().await;
    let root = tempfile::tempdir().expect("temporary directory");
    let home = root.path().join("home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("bin directory");
    let program = bin.join("untrusted-nshm-program");
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").expect("write program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o775))
        .expect("program mode");
    let previous_home = std::env::var_os("HOME");
    // SAFETY: the static lock serializes process-environment mutation in this test binary.
    unsafe {
        std::env::set_var("HOME", &home);
    }
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = AcpAgentSpecView {
        id: "custom-acp-nshm".to_owned(),
        program: "untrusted-nshm-program".to_owned(),
        argv: vec!["--untrusted-argv-marker".to_owned()],
        client_info: None,
        env_keys: Vec::new(),
    };
    let result = AgentsHub::register_acp_agent(instance.clone(), spec).await;
    // SAFETY: restore the process environment under the same lock.
    unsafe {
        match previous_home {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
    }
    let error = result.expect_err("untrusted program");
    assert_eq!(error.code(), Some("UNTRUSTED_FILE"));
    assert_refusal_redacted(
        &error,
        &["untrusted-nshm-program", "--untrusted-argv-marker"],
        Some(root.path()),
    );
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(all(feature = "fixture", feature = "acp", unix))]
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
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(cwd.display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let spec = AcpAgentSpecView {
        id: "nshm-acp-roundtrip".to_owned(),
        program: "acp-peer-fixture".to_owned(),
        argv: Vec::new(),
        client_info: Some(ClientInfoView {
            name: "nshm-client-marker".to_owned(),
            version: "1.0.0".to_owned(),
        }),
        env_keys: Vec::new(),
    };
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
        assert!(
            !text.contains(word),
            "runtime view leaked forbidden term {word:?}: {text}"
        );
    }
    for value in [
        "acp-peer-fixture",
        "nshm-client-marker",
        "1.0.0",
        root.path().to_string_lossy().as_ref(),
    ] {
        assert!(
            !text.contains(value),
            "runtime view leaked supplied value {value:?}: {text}"
        );
    }
    let repeated = AgentsHub::register_acp_agent(instance.clone(), spec)
        .await
        .expect("identical registration");
    assert_eq!(repeated, view);
    let capabilities =
        AgentsHub::capabilities_for(instance.clone(), view.clone(), SessionProfileView::Agentic)
            .expect("capabilities");
    assert!(capabilities.streaming);
    assert!(capabilities.cancel);
    assert!(capabilities.permission_policy);
    let probed = AgentsHub::probe_for(instance.clone(), view.clone(), SessionProfileView::Agentic)
        .await
        .expect("probe fixture");
    assert_eq!(probed.runtime.handle, view.handle);
    assert_eq!(probed.runtime.entry, "nshm-acp-roundtrip");
    assert_eq!(probed.driver, "acp");
    assert_eq!(probed.profile, SessionProfileView::Agentic);
    assert!(probed.negotiated.streaming);
    let session = AgentsHub::open_session(
        instance.clone(),
        view,
        ContractView {
            profile: "agentic".to_owned(),
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    .expect("open fixture session");
    let proof = agents_hub_nshm::Session::close(Instance::new(session))
        .await
        .expect("close and reclaim");
    assert!(
        matches!(proof.class.as_str(), "reclaimed" | "cancelled"),
        "unexpected reclaim class: {}",
        proof.class
    );
    assert_eq!(proof.survivors, 0);
    assert!(
        matches!(proof.tree_exit.as_str(), "gone" | "zombies_only"),
        "unexpected tree exit: {}",
        proof.tree_exit
    );
    assert_eq!(proof.cleanup, "done");
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn register_acp_agent_keeps_unknown_runtime_refusals_stable() {
    use agents_hub_nshm::{OpenOptions, RuntimeView};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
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
    let error = AgentsHub::capabilities_for(
        instance.clone(),
        unknown.clone(),
        SessionProfileView::Agentic,
    )
    .expect_err("unknown runtime capabilities");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    let error = AgentsHub::supported_profiles(instance.clone(), unknown.clone())
        .expect_err("unknown runtime profiles");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    let error = AgentsHub::pure_reasoning_support_for(
        instance.clone(),
        unknown.clone(),
        SessionProfileView::Agentic,
    )
    .expect_err("unknown runtime pure reasoning support");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    let error = AgentsHub::structured_shot_support_for(
        instance.clone(),
        unknown.clone(),
        SessionProfileView::Agentic,
    )
    .expect_err("unknown runtime one shot support");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    let error = AgentsHub::list_models(instance.clone(), unknown)
        .await
        .expect_err("unknown runtime models");
    assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
    assert_refusal_redacted(&error, &[], Some(root.path()));
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn permission_mode_on_pure_reasoning_is_invalid_input() {
    use agents_hub_nshm::{AgentsHub, ContractView, OpenOptions, PermissionMode};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let error = match AgentsHub::open_session(
        instance.clone(),
        runtime.clone(),
        ContractView {
            profile: "pure_reasoning".to_owned(),
            permission_mode: Some(PermissionMode::AllowAll),
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    {
        Ok(_) => panic!("mode on pure reasoning must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    let error = match AgentsHub::open_session(
        instance.clone(),
        runtime.clone(),
        ContractView {
            profile: "pure_reasoning".to_owned(),
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            model: Some(agents_hub_nshm::ModelSelectionView {
                provider: Some("provider".to_owned()),
                model_id: "model".to_owned(),
            }),
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    {
        Ok(_) => panic!("model on pure reasoning must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code(), Some("INVALID_INPUT"));
    let error = match AgentsHub::open_session(
        instance.clone(),
        runtime,
        ContractView {
            profile: "structured_shot".to_owned(),
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            model: Some(agents_hub_nshm::ModelSelectionView {
                provider: Some("provider".to_owned()),
                model_id: "model".to_owned(),
            }),
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    {
        Ok(_) => panic!("model on unsupported structured shot driver must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code(), Some("UNSUPPORTED"));
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn pure_reasoning_accepts_explicit_deny_all_and_close_disposes() {
    use agents_hub_nshm::{AgentsHub, ContractView, OpenOptions, PermissionMode, Session};
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let session = AgentsHub::open_session(
        instance.clone(),
        runtime,
        ContractView {
            profile: "pure_reasoning".to_owned(),
            permission_mode: Some(PermissionMode::DenyAll),
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    .expect("explicit denyAll pure reasoning session");
    let session = Instance::new(session);
    Session::close(session.clone())
        .await
        .expect("close session");
    let error = Session::close(session)
        .await
        .expect_err("successful close disposes session");
    assert_eq!(error.code(), None);
    assert_eq!(error.message(), "Session is disposed");
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn close_disposes_while_turn_streams_without_panic() {
    use agents_hub_nshm::{
        AgentsHub, ContractView, DestinationView, FrameView, OpenOptions, PermissionMode, Session,
        TurnRequestView,
    };
    use nsh_core::element::{Arg, Callback, Instance, JsIn, JsRaw};

    let _fixture_guard = FIXTURE_PLAN_LOCK.lock().await;
    let registry = agents_hub_nshm::registry();
    let fake = registry
        .fakes()
        .into_iter()
        .find(|(name, _)| *name == "agents-hub")
        .expect("agents-hub fake")
        .1;
    fake.install();
    fake.call("script", &[serde_json::json!("stream 2 1 5")])
        .expect("stream plan");

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let session = AgentsHub::open_session(
        instance.clone(),
        runtime,
        ContractView {
            profile: "pure_reasoning".to_owned(),
            permission_mode: Some(PermissionMode::DenyAll),
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    .expect("pure reasoning session");
    let session = Instance::new(session);
    let host = JsonTestHost::new();
    let input = JsIn::new(&host, JsRaw([0, 0]));
    let on_frame = <Callback<FrameView, ()> as Arg>::from_js(input).expect("frame callback");
    let request = TurnRequestView {
        profile: "pure_reasoning".to_owned(),
        consent: Some(DestinationView {
            provider: "fixture".to_owned(),
            model_id: "fixture-model".to_owned(),
            api: "fixture".to_owned(),
            base_url: "https://fixture.invalid".to_owned(),
        }),
        prompt: r#"{"ok":true}"#.to_owned(),
        output_schema: None,
        deadline_ms: None,
    };
    let (outcome, proof) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::task::LocalSet::new().run_until(async {
            let turn_instance = session.clone();
            let turn = tokio::task::spawn_local(async move {
                Session::turn(turn_instance, request, on_frame).await
            });
            while fake.call("prompt_count", &[]).expect("prompt count") != serde_json::json!(1) {
                tokio::task::yield_now().await;
            }
            let proof = Session::close(session).await.expect("close");
            let outcome = turn.await.expect("turn task").expect("turn settles");
            (outcome, proof)
        }),
    )
    .await
    .expect("turn and close must settle");
    assert_eq!(outcome.stop.reason, "end_turn");
    assert_eq!(proof.class, "reclaimed");
    assert_eq!(proof.tree_exit, "gone");
    fake.install();
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn latency_profile_rejects_allow_all_and_model_but_accepts_explicit_deny_all() {
    use agents_hub_nshm::{
        AgentsHub, ContractView, ModelSelectionView, OpenOptions, PermissionMode, Session,
    };
    use nsh_core::prelude::Instance;

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    for contract in [
        ContractView {
            profile: "latency".to_owned(),
            permission_mode: Some(PermissionMode::AllowAll),
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
        ContractView {
            profile: "latency".to_owned(),
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            model: Some(ModelSelectionView {
                provider: Some("provider".to_owned()),
                model_id: "model".to_owned(),
            }),
            resume: None,
            mcp_servers: None,
        },
    ] {
        let error = match AgentsHub::open_session(instance.clone(), runtime.clone(), contract).await
        {
            Ok(_) => panic!("latency non-agentic options must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
    }
    let session = AgentsHub::open_session(
        instance.clone(),
        runtime,
        ContractView {
            profile: "latency".to_owned(),
            permission_mode: Some(PermissionMode::DenyAll),
            cwd: None,
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        },
    )
    .await
    .expect("explicit denyAll latency session");
    Session::close(Instance::new(session))
        .await
        .expect("close latency session");
    AgentsHub::close(instance).await.expect("close hub");
}

#[cfg(feature = "fixture")]
#[tokio::test]
async fn scripted_agentic_permission_modes_open_and_run_through_the_nshm_hub() {
    use agents_hub_nshm::{
        AgentsHub, ContractView, FrameView, OpenOptions, PermissionMode, Session, TurnRequestView,
    };
    use nsh_core::element::{Arg, Callback, Instance, JsIn, JsRaw};

    let _fixture_guard = FIXTURE_PLAN_LOCK.lock().await;
    let registry = agents_hub_nshm::registry();
    let fake = registry
        .fakes()
        .into_iter()
        .find(|(name, _)| *name == "agents-hub")
        .expect("agents-hub fake")
        .1;
    fake.install();
    fake.call("script", &[serde_json::json!("permission")])
        .expect("permission plan");

    let root = tempfile::tempdir().expect("temporary directory");
    let hub = AgentsHub::open(Some(OpenOptions {
        cwd: Some(root.path().display().to_string()),
    }))
    .await
    .expect("open hub");
    let instance = Instance::new(hub);
    let view = AgentsHub::discover(instance.clone())
        .await
        .expect("discover");
    let runtime = view
        .runtimes
        .into_iter()
        .find(|runtime| runtime.entry == "fixture-scripted")
        .expect("scripted runtime");
    let host = JsonTestHost::new();
    for (mode, expected) in [
        (Some(PermissionMode::AllowAll), "end_turn"),
        (None, "cancelled"),
    ] {
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime.clone(),
            ContractView {
                profile: "agentic".to_owned(),
                permission_mode: mode,
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        .expect("agentic session");
        let session = Instance::new(session);
        let input = JsIn::new(&host, JsRaw([0, 0]));
        let on_frame = <Callback<FrameView, ()> as Arg>::from_js(input).expect("frame callback");
        let outcome = Session::turn(
            session.clone(),
            TurnRequestView {
                profile: "agentic".to_owned(),
                consent: None,
                prompt: "needs permission".to_owned(),
                output_schema: None,
                deadline_ms: None,
            },
            on_frame,
        )
        .await
        .expect("scripted turn");
        assert_eq!(outcome.stop.reason, expected);
        Session::close(session).await.expect("close session");
    }
    fake.install();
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
        code: "UNKNOWN_RUNTIME".to_owned(),
        message: "unknown runtime handle".to_owned(),
    })
    .expect("known refusal");
    assert_eq!(view.code, RefusalCode::UnknownRuntime);
    assert_eq!(view.message, "unknown runtime handle");
    assert!(
        AgentsHub::parse_refusal(agents_hub_nshm::RefusalProbe {
            code: "NOT_A_CODE".to_owned(),
            message: "detail".to_owned(),
        })
        .is_none()
    );
}

#[test]
fn refusal_codes_match_the_kernel_one_to_one() {
    let codes = AgentsHub::refusal_codes();
    assert_eq!(codes.len(), Refusal::ALL.len());
    assert_eq!(codes.len(), 25);
    for (code, refusal) in codes.iter().zip(Refusal::ALL) {
        assert_eq!(code.as_str(), refusal.as_str());
        assert_eq!(Refusal::parse(code.as_str()), Some(*refusal));
    }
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
}

struct NoopCallback;

impl nsh_core::element::CallbackHandle for NoopCallback {
    fn call_now(&self, _call: nsh_core::element::JsCall) {}
    fn post(&self, _call: nsh_core::element::JsCall) {}
}

struct JsonTestHost {
    values: std::cell::RefCell<Vec<serde_json::Value>>,
}

impl JsonTestHost {
    fn new() -> Self {
        Self {
            values: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn put(&self, value: serde_json::Value) -> nsh_core::element::JsRaw {
        let mut values = self.values.borrow_mut();
        values.push(value);
        nsh_core::element::JsRaw([(values.len() - 1) as u64, 0])
    }

    fn get(&self, raw: nsh_core::element::JsRaw) -> serde_json::Value {
        self.values.borrow()[raw.0[0] as usize].clone()
    }
}

impl nsh_core::element::JsHost for JsonTestHost {
    fn kind(&self, _v: nsh_core::element::JsRaw) -> nsh_core::element::JsKind {
        unimplemented!()
    }
    fn bool(&self, _v: nsh_core::element::JsRaw) -> Option<bool> {
        unimplemented!()
    }
    fn number(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
        unimplemented!()
    }
    fn string(&self, _v: nsh_core::element::JsRaw) -> Option<String> {
        unimplemented!()
    }
    fn bytes(&self, _v: nsh_core::element::JsRaw) -> Option<Vec<u8>> {
        unimplemented!()
    }
    fn len(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Result<Option<usize>, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn index(
        &self,
        _v: nsh_core::element::JsRaw,
        _i: usize,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn field(
        &self,
        _v: nsh_core::element::JsRaw,
        _key: &str,
    ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
        unimplemented!()
    }
    fn keys(
        &self,
        _v: nsh_core::element::JsRaw,
    ) -> Result<Vec<String>, nsh_core::element::PropError> {
        unimplemented!()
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
    fn describe(&self, _v: nsh_core::element::JsRaw) -> String {
        unimplemented!()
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
        _v: nsh_core::element::JsRaw,
    ) -> Option<std::rc::Rc<dyn nsh_core::element::CallbackHandle>> {
        Some(std::rc::Rc::new(NoopCallback))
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
    let view = ProbeView {
        runtime: RuntimeView {
            handle: "rt_0123456789abcdef0123456789abcdef".to_owned(),
            entry: "fixture-scripted".to_owned(),
        },
        driver: "acp".to_owned(),
        profile: SessionProfileView::PureReasoning,
        negotiated: negotiated.into(),
        support: CapabilitySupportView::from(support),
        supported_profiles: vec![
            SessionProfileView::Agentic,
            SessionProfileView::PureReasoning,
        ],
        pure_reasoning_support: agents_hub::PureReasoningSupport::all(
            agents_hub::CapabilitySupport::Supported,
        )
        .into(),
        structured_shot_support: agents_hub::StructuredShotSupport::all(
            agents_hub::CapabilitySupport::ProtocolUnsupported,
        )
        .into(),
        host_auth: agents_hub_nshm::CapabilitySupport::Unobserved,
        handshake_ms: 12.5,
    };
    let json = to_json(&view);
    assert_eq!(json["runtime"]["entry"], "fixture-scripted");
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
            "probe view leaks {forbidden:?}: {text}"
        );
    }
}

#[test]
fn model_catalog_view_serializes_without_host_details() {
    use agents_hub_nshm::{ModelCatalogView, ModelView, ProviderView};

    let view = ModelCatalogView {
        providers: vec![ProviderView {
            id: "fixture".to_owned(),
            models: vec![ModelView {
                model_id: "fixture-model".to_owned(),
                api: Some("fixture".to_owned()),
                base_url: Some("https://fixture.invalid".to_owned()),
            }],
        }],
        source: "fixture".to_owned(),
        customizable: false,
        readonly_reason: Some("fixture_managed_destination".to_owned()),
    };
    let json = to_json(&view);
    assert_eq!(json["providers"][0]["id"], "fixture");
    assert_eq!(
        json["providers"][0]["models"][0]["modelId"],
        "fixture-model"
    );
    assert_eq!(json["providers"][0]["models"][0]["api"], "fixture");
    assert_eq!(
        json["providers"][0]["models"][0]["baseUrl"],
        "https://fixture.invalid"
    );
    assert_eq!(json["source"], "fixture");
    assert_eq!(json["customizable"], false);
    assert_eq!(json["readonlyReason"], "fixture_managed_destination");

    let text = json.to_string();
    let without_url = text.replace("https://fixture.invalid", "");
    assert!(
        !without_url.contains('/'),
        "unexpected path separator in catalog:\n{text}"
    );
    assert!(!text.contains("--"), "unexpected flag in catalog:\n{text}");
    for name in ["HOME", "PATH", "SHELL", "USER", "TMPDIR"] {
        assert!(
            !text.contains(name),
            "environment name {name} leaked into catalog:\n{text}"
        );
    }
}

#[test]
fn model_catalog_conversion_filters_unsafe_values() {
    use agents_hub::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo};
    use agents_hub_nshm::{ModelCatalogView, ModelView};

    const KEY_48: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUV";
    let catalog = ModelCatalog::customizable(
        CatalogSource::OmpRpcAvailableModels,
        vec![
            ProviderInfo {
                id: "safe".to_owned(),
                models: vec![
                    ModelInfo {
                        model_id: "safe-model".to_owned(),
                        api: Some("openai-completions".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "openai/gpt-5".to_owned(),
                        api: Some("openai-completions".to_owned()),
                        base_url: Some("https://models.example/api/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "query".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1?api_key=secret".to_owned()),
                    },
                    ModelInfo {
                        model_id: "fragment".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1#token=secret".to_owned()),
                    },
                    ModelInfo {
                        model_id: "file".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("file://localhost/Users/alice/models".to_owned()),
                    },
                    ModelInfo {
                        model_id: "userinfo".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://user:pass@gateway.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "/Users/alice/private-model".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "credential-api".to_owned(),
                        api: Some("api_key=secret".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "traversal".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/../v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "key-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some(format!("https://gateway.example/api_key/{KEY_48}/v1")),
                    },
                    ModelInfo {
                        model_id: "secret-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/secret/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "password-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1/password".to_owned()),
                    },
                    ModelInfo {
                        model_id: "token-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1/token".to_owned()),
                    },
                    ModelInfo {
                        model_id: "auth-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/auth/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "bearer-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/v1/bearer".to_owned()),
                    },
                    ModelInfo {
                        model_id: "private-key-path".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://gateway.example/private_key/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: KEY_48.to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: format!("sk-proj-{KEY_48}"),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "prefixed-api".to_owned(),
                        api: Some(format!("sk-proj-{KEY_48}")),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "credential-word-api".to_owned(),
                        api: Some("secret".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "sk-ant-api03-test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ghp_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "gho_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ghu_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "github_pat_test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "xoxb-test".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "AKIASyntheticKey".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ASIASyntheticKey".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "AIzaSyntheticKey".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "ya29.synthetic".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                    ModelInfo {
                        model_id: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.payload".to_owned(),
                        api: Some("responses".to_owned()),
                        base_url: Some("https://alpha.example/v1".to_owned()),
                    },
                ],
            },
            ProviderInfo {
                id: "empty-after-filter".to_owned(),
                models: vec![ModelInfo {
                    model_id: "/Users/alice/private-model".to_owned(),
                    api: Some("responses".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
            ProviderInfo {
                id: "/Users/alice".to_owned(),
                models: vec![ModelInfo {
                    model_id: "safe-model".to_owned(),
                    api: Some("openai-completions".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
            ProviderInfo {
                id: KEY_48.to_owned(),
                models: vec![ModelInfo {
                    model_id: "safe-model".to_owned(),
                    api: Some("openai-completions".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
            ProviderInfo {
                id: "api-key".to_owned(),
                models: vec![ModelInfo {
                    model_id: "safe-model".to_owned(),
                    api: Some("openai-completions".to_owned()),
                    base_url: Some("https://alpha.example/v1".to_owned()),
                }],
            },
        ],
    );
    let view: ModelCatalogView = catalog.into();
    assert_eq!(view.providers.len(), 1);
    assert_eq!(view.providers[0].id, "safe");
    assert_eq!(
        view.providers[0].models,
        [
            ModelView {
                model_id: "safe-model".to_owned(),
                api: Some("openai-completions".to_owned()),
                base_url: Some("https://alpha.example/v1".to_owned()),
            },
            ModelView {
                model_id: "openai/gpt-5".to_owned(),
                api: Some("openai-completions".to_owned()),
                base_url: Some("https://models.example/api/v1".to_owned()),
            },
        ]
    );
    let text = to_json(&view).to_string();
    for marker in [
        "alice",
        "empty-after-filter",
        "api_key",
        "api-key",
        "secret",
        "password",
        "token",
        "credential",
        "bearer",
        "auth",
        "private_key",
        "file://",
        "user:pass",
        "gateway.example",
        "private-model",
        "../",
        KEY_48,
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "github_pat_",
        "xoxb-",
        "AKIA",
        "ASIA",
        "AIza",
        "ya29.",
        "eyJ",
    ] {
        assert!(
            !text.contains(marker),
            "unsafe catalog value leaked ({marker}):\n{text}"
        );
    }
}
