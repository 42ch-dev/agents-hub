use agents_hub::Refusal;
use nsh_core::element::description::{ExportKind, SetDescription};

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
fn opaque_declaration_surface_has_only_the_two_classes() {
    let set = declarations();
    assert_eq!(set.specifier, "agents-hub");
    assert!(
        set.undocumented.is_empty(),
        "undocumented: {:?}",
        set.undocumented
    );
    assert_eq!(
        set.exports_of(ExportKind::Class).collect::<Vec<_>>(),
        ["AgentsHub", "Session"]
    );
    let dts = set.declarations;
    assert!(
        !dts.contains("detected:"),
        "discovery view must drop the detected bucket:\n{dts}"
    );
    for field in [
        "entry: string;",
        "status: string;",
        "reason: string;",
        "supportedProfiles: (SessionProfileView)[];",
        "profileBindings: (ProfileBindingView)[];",
        "catalogAvailable: boolean;",
        "catalogSource?: string | null;",
    ] {
        assert!(
            dts.contains(field),
            "missing adaptation view field {field}:\n{dts}"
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
            !dts.contains(word),
            "declaration exposes forbidden term {word}:\n{dts}"
        );
    }
    for signature in [
        "static open(options?: OpenOptions | null): Promise<AgentsHub>",
        "discover(): Promise<DiscoveryView>",
        "inspectProfile(runtime: RuntimeView, profile: SessionProfileView): ProfileBindingView",
        "probeFor(runtime: RuntimeView, profile: SessionProfileView): Promise<ProbeView>",
        "listModels(runtime: RuntimeView): Promise<ModelCatalogView>",
        "openSession(runtime: RuntimeView, contract: ContractView): Promise<Session>",
        "runOnce(runtime: RuntimeView, contract: ContractView, request: TurnRequestView, onFrame?: ((onFrame: FrameView) => void) | null): Promise<RunOnceResultView>",
        "registerAcpAgent(spec: AcpAgentSpecView): Promise<RuntimeView>",
        "close(): Promise<void>",
        "turn(request: TurnRequestView, onFrame?: ((onFrame: FrameView) => void) | null): Promise<TurnOutcomeView>",
        "cancel(): Promise<void>",
        "close(): Promise<ReclaimProofView>",
        "advertisedModels(): Promise<(ModelView)[]>",
        "currentModel(): Promise<ModelView | null>",
    ] {
        assert!(
            dts.contains(signature),
            "missing signature {signature}:\n{dts}"
        );
    }
    assert_eq!(
        dts.matches("private constructor();").count(),
        2,
        "constructors must be private:\n{dts}"
    );
    assert!(
        dts.contains("permissionPolicy: boolean"),
        "missing capability field:\n{dts}"
    );
    assert!(
        dts.contains("export type PermissionMode = \"denyAll\" | \"allowAll\" | \"default\";"),
        "missing PermissionMode union declaration:\n{dts}"
    );
    assert!(
        dts.contains(
            "export type CapabilitySupport = \"supported\" | \"not_implemented\" | \"protocol_unsupported\" | \"unobserved\";"
        ),
        "missing CapabilitySupport union declaration:\n{dts}"
    );
    assert!(
        dts.contains(
            "export type SessionProfileView = \"agentic\" | \"pure_reasoning\" | \"structured_shot\";"
        ),
        "missing SessionProfileView union declaration:\n{dts}"
    );
    assert!(
        dts.contains("permissionMode?: PermissionMode | null;"),
        "missing ContractView permission mode field:\n{dts}"
    );
    assert!(
        dts.contains("export type McpTransportView = \"stdio\" | \"http\" | \"sse\";"),
        "missing McpTransportView union declaration:\n{dts}"
    );
    assert!(
        dts.contains("export type ProviderKind = \"real\" | \"host_managed\";"),
        "missing ProviderKind union declaration:\n{dts}"
    );
    assert!(
        dts.contains(
            "export type CatalogTier = \"catalog\" | \"default_only\" | \"session_advertised\" | \"unavailable\";"
        ),
        "missing CatalogTier union declaration:\n{dts}"
    );
    assert!(
        dts.contains(
            "export type CatalogReason = \"no_recipe\" | \"driver_not_registered\" | \"source_unsupported\" | \"runtime_unverified\" | \"protocol_has_no_listing\";"
        ),
        "missing CatalogReason union declaration:\n{dts}"
    );
    for removed in [
        "PolicyCallback",
        "PermissionRequestView",
        "PermissionDecisionView",
    ] {
        assert!(
            !dts.contains(removed),
            "removed permission callback type {removed} remains:\n{dts}"
        );
    }
    assert!(
        dts.contains("adaptations: (AdaptationView)[]"),
        "missing discovery adaptation declaration:\n{dts}"
    );
    assert!(
        dts.contains("spellings: (SpellingView)[]"),
        "missing discovery spellings declaration:\n{dts}"
    );
    let expectations: [(&str, &[&str]); 19] = [
        ("SpellingView", &["spelling: string;", "entry: string;"]),
        (
            "CapabilityView",
            &[
                "streaming: boolean;",
                "cancel: boolean;",
                "permissionPolicy: boolean;",
                "mcpInjection: boolean;",
                "resume: boolean;",
            ],
        ),
        (
            "AdaptationView",
            &[
                "entry: string;",
                "status: string;",
                "reason: string;",
                "supportedProfiles: (SessionProfileView)[];",
                "profileBindings: (ProfileBindingView)[];",
                "catalogAvailable: boolean;",
                "catalogSource?: string | null;",
                "catalogTier: CatalogTier;",
                "catalogReason?: CatalogReason | null;",
            ],
        ),
        (
            "ProfileBindingView",
            &[
                "binding: string;",
                "profile: SessionProfileView;",
                "status: string;",
                "reason: string;",
                "driver?: string | null;",
                "capabilities: CapabilityView;",
                "supportsModelSelection: boolean;",
                "supportsModelProvider: boolean;",
                "support: CapabilitySupportView;",
                "pureReasoningSupport: PureReasoningSupportView;",
                "structuredShotSupport: StructuredShotSupportView;",
                "hostAuth: HostAuthStatus;",
            ],
        ),
        (
            "StructuredShotSupportView",
            &["outputSchema: CapabilitySupport;"],
        ),
        (
            "ProbeView",
            &[
                "runtime: RuntimeView;",
                "driver: string;",
                "profile: SessionProfileView;",
                "negotiated: CapabilityView;",
                "support: CapabilitySupportView;",
                "supportedProfiles: (SessionProfileView)[];",
                "pureReasoningSupport: PureReasoningSupportView;",
                "structuredShotSupport: StructuredShotSupportView;",
                "hostAuth: HostAuthStatus;",
                "handshakeMs: number;",
            ],
        ),
        (
            "CapabilitySupportView",
            &[
                "streaming: CapabilitySupport;",
                "cancel: CapabilitySupport;",
                "permissionPolicy: CapabilitySupport;",
                "mcpInjection: CapabilitySupport;",
                "resume: CapabilitySupport;",
            ],
        ),
        (
            "PureReasoningSupportView",
            &[
                "zeroToolSeal: CapabilitySupport;",
                "destinationAttestation: CapabilitySupport;",
            ],
        ),
        (
            "ModelCatalogView",
            &[
                "providers: (ProviderView)[];",
                "source: string;",
                "customizable: boolean;",
                "readonlyReason?: string | null;",
                "harnessId: string;",
                "defaultProvider?: string | null;",
                "defaultModel?: string | null;",
                "droppedCount: number;",
            ],
        ),
        (
            "ProviderView",
            &[
                "id: string;",
                "models: (ModelView)[];",
                "kind: ProviderKind;",
                "displayName?: string | null;",
                "providerType?: string | null;",
                "baseUrl?: string | null;",
                "isDefault: boolean;",
                "canEdit: boolean;",
            ],
        ),
        (
            "ModelView",
            &[
                "modelId: string;",
                "api?: string | null;",
                "baseUrl?: string | null;",
                "displayName?: string | null;",
                "description?: string | null;",
                "isDefault: boolean;",
                "contextWindow?: number | null;",
                "maxOutputTokens?: number | null;",
                "capabilities: (string)[];",
                "inputModalities: (string)[];",
                "reasoningEfforts: (string)[];",
                "defaultReasoningEffort?: string | null;",
                "serviceTiers: (string)[];",
                "upgrade?: string | null;",
            ],
        ),
        (
            "ModelSelectionView",
            &["modelId: string;", "provider?: string | null;"],
        ),
        ("ClientInfoView", &["name: string;", "version: string;"]),
        (
            "AcpAgentSpecView",
            &[
                "id: string;",
                "program: string;",
                "argv: (string)[];",
                "clientInfo?: ClientInfoView | null;",
            ],
        ),
        (
            "McpServerView",
            &[
                "name: string;",
                "transport: McpTransportView;",
                "program?: string | null;",
                "args?: (string)[] | null;",
                "envKeys?: (string)[] | null;",
                "url?: string | null;",
            ],
        ),
        (
            "ContractView",
            &[
                "profile: SessionProfileView;",
                "binding?: string | null;",
                "permissionMode?: PermissionMode | null;",
                "cwd?: string | null;",
                "timeoutMs?: number | null;",
                "model?: ModelSelectionView | null;",
                "resume?: string | null;",
                "mcpServers?: (McpServerView)[] | null;",
            ],
        ),
        (
            "TurnRequestView",
            &[
                "profile?: SessionProfileView | null;",
                "consent?: DestinationView | null;",
                "prompt: string;",
                "outputSchema?: unknown | null;",
                "instructions?: string | null;",
            ],
        ),
        (
            "UsageView",
            &["inputTokens: number;", "outputTokens: number;"],
        ),
        (
            "RunOnceResultView",
            &["outcome: TurnOutcomeView;", "proof: ReclaimProofView;"],
        ),
    ];
    for (interface, expected) in expectations {
        let block = interface_fields(&dts, interface);
        let mut fields: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|field| field.ends_with(';'))
            .collect();
        let mut expected = expected.to_vec();
        fields.sort_unstable();
        expected.sort_unstable();
        assert_eq!(fields, expected, "unexpected {interface} fields:\n{block}");
    }
}

#[test]
fn frame_declarations_expose_only_exact_tagged_fields() {
    let dts = declarations().declarations;
    for kind in [
        "text",
        "thought",
        "tool_call",
        "tool_call_update",
        "status",
        "plan",
    ] {
        assert!(
            dts.contains(&format!("kind: \"{kind}\"")),
            "missing event kind {kind}:\n{dts}"
        );
    }
    for field in [
        "delta: string",
        "id: string",
        "name: string",
        "input: unknown",
        "output: string",
        "text: string",
    ] {
        assert!(dts.contains(field), "missing event field {field}:\n{dts}");
    }
    assert!(
        dts.contains("export type FrameView ="),
        "missing tagged union:\n{dts}"
    );
    assert!(
        dts.contains("\"starting\" | \"running\" | \"cancelling\" | \"completed\" | \"failed\""),
        "missing fixed status vocabulary:\n{dts}"
    );
    let frame = dts
        .split("export type FrameView =")
        .nth(1)
        .expect("FrameView declaration");
    let union = frame
        .split("\nexport interface ")
        .next()
        .expect("event union only");
    assert_eq!(union.matches("seq: number;").count(), 6);
    for forbidden in [
        "delta?:",
        "input_preview",
        "output_preview",
        "message?:",
        "arbitrary",
    ] {
        assert!(
            !union.contains(forbidden),
            "forbidden event field {forbidden}:\n{union}"
        );
    }
}

#[test]
fn refusal_codes_match_the_kernel_contract() {
    let codes = agents_hub_nshm::AgentsHub::refusal_codes();
    let kernel: Vec<&str> = Refusal::ALL
        .iter()
        .map(|refusal| refusal.as_str())
        .collect();
    let exposed: Vec<&str> = codes.iter().map(|code| code.as_str()).collect();
    assert_eq!(exposed, kernel);
}
