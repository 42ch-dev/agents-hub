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
    assert_eq!(set.exports.len(), 2);
    assert_eq!(agents_hub_nshm::AgentsHub::capability_names().len(), 5);
    let dts = set.declarations;
    assert!(
        !dts.contains("detected:"),
        "discovery view must drop the detected bucket:\n{dts}"
    );
    for field in [
        "entry: string;",
        "status: AdaptationStatus;",
        "reason: AdaptationReason;",
        "supportedProfiles: (SessionProfileView)[];",
        "profileBindings: (ProfileBindingView)[];",
        "catalogAvailable: boolean;",
        "catalogSource?: CatalogSource | null;",
    ] {
        assert!(
            dts.contains(field),
            "missing adaptation view field {field}:\n{dts}"
        );
    }
    // `FailureStage` is the one approved declaration carrying the sanitized
    // `"spawn"` stage literal; every other host-detail token stays forbidden.
    let host_surface: String = dts
        .lines()
        .filter(|line| !line.starts_with("export type FailureStage ="))
        .collect::<Vec<_>>()
        .join("\n");
    let tokens: Vec<&str> = host_surface
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .collect();
    for word in [
        "command",
        "shell",
        "exec",
        "spawn",
        "environ",
        "credential",
        "pid",
    ] {
        assert!(
            !tokens.contains(&word),
            "declaration exposes forbidden term {word}:\n{dts}"
        );
    }
    for signature in [
        "static open(options?: OpenOptions | null): Promise<AgentsHub>",
        "discover(options?: DiscoveryOptionsView | null): Promise<DiscoveryView>",
        "discoverSummary(options?: DiscoveryOptionsView | null): Promise<(RuntimeSummaryView)[]>",
        "doctor(options?: DoctorOptionsView | null): Promise<DoctorReportView>",
        "findRuntime(entry: string, options?: DiscoveryOptionsView | null): Promise<RuntimeView | null>",
        "inspectProfile(runtime: RuntimeView, profile: SessionProfileView): ProfileBindingView",
        "inspectProfileBinding(runtime: RuntimeView, binding: string, profile: SessionProfileView): ProfileBindingView",
        "probeFor(runtime: RuntimeView, profile: SessionProfileView): Promise<ProbeView>",
        "probeForBinding(runtime: RuntimeView, binding: string, profile: SessionProfileView): Promise<ProbeView>",
        "listModels(runtime: RuntimeView): Promise<ModelCatalogView>",
        "openSession(runtime: RuntimeView, contract: ContractView): Promise<Session>",
        "runOnce(runtime: RuntimeView, contract: ContractView, request: TurnRequestView, onFrame?: ((onFrame: FrameView) => void) | null, onApproval?: ((request: ApprovalRequestView) => ApprovalDecisionView | Promise<ApprovalDecisionView>) | null): Promise<RunOnceResultView>",
        "registerAcpAgent(spec: AcpAgentSpecView): Promise<RuntimeView>",
        "static refusalRetryable(error: unknown): boolean",
        "static refusalRecoveryClass(error: unknown): RecoveryClass",
        "static refusalTrustReason(error: unknown): TrustFailureReason | null",
        "static refusalStage(error: unknown): FailureStage | null",
        "static refusalExitCode(error: unknown): number | null",
        "static refusalProtocolCode(error: unknown): number | null",
        "static validateOutputSchema(schema: unknown): void",
        "close(): Promise<void>",
        "closeAll(): Promise<ReclaimProofView>",
        "turn(request: TurnRequestView, onFrame?: ((onFrame: FrameView) => void) | null, onApproval?: ((request: ApprovalRequestView) => ApprovalDecisionView | Promise<ApprovalDecisionView>) | null): Promise<TurnOutcomeView>",
        "id(): string",
        "resumeToken(): string | null",
        "steer(prompt: string): Promise<void>",
        "capabilities(): CapabilityView",
        "setModel(selection: ModelSelectionView): Promise<void>",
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
        dts.contains(
            "export type PermissionMode = \"denyAll\" | \"allowAll\" | \"default\" | \"interactive\";"
        ),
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
        dts.contains("signal?: AbortSignal | null;"),
        "missing TurnRequestView signal field:\n{dts}"
    );
    for declaration in [
        "export type AdaptationStatus = \"ready\" | \"unadapted\" | \"probe_failed\";",
        "export type AdaptationReason = \"none\" | \"not_installed\" | \"driver_not_registered\" | \"untrusted_file\" | \"discovery_probe_failed\";",
        "export type DriverId = \"acp\" | \"claude\" | \"codex\" | \"dsh\" | \"omp_rpc\" | \"omp_structured_shot\" | \"pi_rpc\";",
        "export type StopReason = \"end_turn\" | \"max_turns\" | \"cancelled\";",
        "export type CatalogSource = \"codex_model_list\" | \"omp_rpc_available_models\" | \"kimi_provider_list\" | \"opencode_models\" | \"pi_rpc_available_models\" | \"dsh_dump_config\" | \"cli_recipe\";",
        "export type ReclaimReason = \"cancelled\" | \"timeout\" | \"shutdown\";",
        "export type LeaderExit = \"not_observed\" | \"exited\" | \"gone\";",
        "export type TreeExit = \"gone\" | \"zombies_only\" | \"alive\" | \"unverified\";",
        "export type AbortObservation = \"not_requested\" | \"requested\" | \"observed\";",
        "export type Cleanup = \"done\" | \"failed\" | \"skipped\" | \"not_needed\";",
        "export type ReclaimClass = \"reclaimed\" | \"cancelled\" | \"timeout\" | \"descendants_alive\" | \"unverified\";",
        "export type McpServerView =",
        "| { transport: \"stdio\"; name: string; program: string; args: (string)[]; envKeys: (string)[] }",
        "| { transport: \"http\"; name: string; url: string; headerEnvKeys?: (string)[] }",
        "| { transport: \"sse\"; name: string; url: string; headerEnvKeys?: (string)[] };",
        "export type SandboxPolicyView = \"host_default\" | \"read_only\" | \"workspace_write\" | \"full_access\";",
        "export type ContentBlockView =",
        "| { type: \"text\"; text: string }",
        "| { type: \"image_base64\"; mediaType: string; data: string }",
        "| { type: \"image_path\"; path: string }",
        "| { type: \"file_ref\"; path: string; mimeType?: string | null };",
        "export type DiscoveryFailureReason = \"untrusted_executable\" | \"probe_batches_failed\" | \"probe_timeout\" | \"probe_exited\" | \"probe_output_limit\" | \"probe_spawn_failed\" | \"probe_failed\";",
        "export type TrustFailureReason = \"unreadable\" | \"not_regular_file\" | \"not_executable\" | \"world_writable\" | \"foreign_owner\" | \"identity_unobservable\" | \"identity_changed\" | \"shebang_chain_too_deep\" | \"shebang_line_too_long\" | \"shebang_not_utf8\" | \"empty_shebang\" | \"shebang_not_absolute\" | \"dacl_unreadable\" | \"untrusted_dacl\" | \"untrusted_owner\" | \"unsupported_platform\";",
        "export type RecoveryClass = \"retry\" | \"caller_action\" | \"external_action\" | \"permanent\";",
        "export type ApprovalKindView = \"tool_call\" | \"command_execution\" | \"file_change\" | \"permissions\" | \"user_input\" | \"other\";",
        "export type RuntimeStatus = \"verified\" | \"not_installed\" | \"probe_failed\" | \"untrusted\";",
        "export type FailureStage = \"discovery\" | \"trust\" | \"spawn\" | \"startup\" | \"initialize\" | \"session_new\" | \"auth_check\" | \"prelude_seal\" | \"prompt_dispatch\" | \"stream\" | \"approval\" | \"cancel\" | \"reclaim\" | \"catalog\";",
        "export type ApprovalDecisionView =",
        "| { kind: \"allow_once\" }",
        "| { kind: \"allow_always\" }",
        "| { kind: \"deny_once\" }",
        "| { kind: \"deny_always\" }",
        "| { kind: \"cancel\" }",
        "| { kind: \"user_input\"; text: string };",
    ] {
        assert!(
            dts.contains(declaration),
            "missing declaration {declaration}:\n{dts}"
        );
    }
    assert!(
        !dts.contains("export interface McpServerView"),
        "McpServerView must be a tagged union, not an interface:\n{dts}"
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
        "OneShotSupportView",
        "oneShotSupport",
        "oneShotSupportFor",
        "\"one_shot\"",
        "deadlineMs",
    ] {
        assert!(
            !dts.contains(removed),
            "removed declaration {removed} remains:\n{dts}"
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
    let expectations: [(&str, &[&str]); 31] = [
        (
            "DiscoveryView",
            &[
                "runtimes: (RuntimeView)[];",
                "notInstalled: (string)[];",
                "probeFailed: (string)[];",
                "probeFailedReasons: (DiscoveryFailureView)[];",
                "untrusted: (string)[];",
                "untrustedReasons: (DiscoveryFailureView)[];",
                "adaptations: (AdaptationView)[];",
                "spellings: (SpellingView)[];",
            ],
        ),
        (
            "DiscoveryFailureView",
            &[
                "entry: string;",
                "reason: DiscoveryFailureReason;",
                "trustReason?: TrustFailureReason | null;",
            ],
        ),
        ("EnvVarView", &["key: string;", "value: string;"]),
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
                "displayName?: string | null;",
                "homepage?: string | null;",
                "loginHint?: string | null;",
                "installHint?: string | null;",
                "status: AdaptationStatus;",
                "reason: AdaptationReason;",
                "supportedProfiles: (SessionProfileView)[];",
                "profileBindings: (ProfileBindingView)[];",
                "catalogAvailable: boolean;",
                "catalogSource?: CatalogSource | null;",
                "catalogTier: CatalogTier;",
                "catalogReason?: CatalogReason | null;",
            ],
        ),
        (
            "ProfileBindingView",
            &[
                "binding: string;",
                "profile: SessionProfileView;",
                "status: AdaptationStatus;",
                "reason: AdaptationReason;",
                "driver?: DriverId | null;",
                "capabilities: CapabilityView;",
                "supportsModelSelection: boolean;",
                "supportsModelProvider: boolean;",
                "supportsReasoningEffort: boolean;",
                "supportsServiceTier: boolean;",
                "supportsMultimodal?: boolean | null;",
                "supportsSteering?: boolean | null;",
                "supportsSandboxPolicy?: boolean | null;",
                "supportsInstructions?: boolean | null;",
                "supportsPersistSession?: boolean | null;",
                "supportsMaxTurns?: boolean | null;",
                "supportsSessionEnv?: boolean | null;",
                "supportsSetModel?: boolean | null;",
                "supportsInteractiveApproval?: boolean | null;",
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
                "driver: DriverId;",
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
                "source: CatalogSource;",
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
                "provider?: string | null;",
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
            &[
                "modelId: string;",
                "provider?: string | null;",
                "reasoningEffort?: string | null;",
                "serviceTier?: string | null;",
            ],
        ),
        ("ClientInfoView", &["name: string;", "version: string;"]),
        (
            "AcpAgentSpecView",
            &[
                "id: string;",
                "program: string;",
                "argv?: (string)[] | null;",
                "clientInfo?: ClientInfoView | null;",
            ],
        ),
        (
            "DiscoveryOptionsView",
            &["loginShell?: boolean;", "extraDirs?: (string)[];"],
        ),
        (
            "RefusalView",
            &[
                "code: RefusalCode;",
                "message: string;",
                "promptDispatched: boolean;",
            ],
        ),
        ("StopView", &["reason: StopReason;"]),
        (
            "ReclaimProofView",
            &[
                "reason: ReclaimReason;",
                "leaderExit: LeaderExit;",
                "treeExit: TreeExit;",
                "survivors: number;",
                "abort: AbortObservation;",
                "cleanup: Cleanup;",
                "escalatedToKill: boolean;",
                "class: ReclaimClass;",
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
                "approvalTimeoutMs?: number | null;",
                "model?: ModelSelectionView | null;",
                "reasoningEffort?: string | null;",
                "resume?: string | null;",
                "persistSession?: boolean | null;",
                "mcpServers?: (McpServerView)[] | null;",
                "sandboxPolicy?: SandboxPolicyView | null;",
                "instructions?: string | null;",
                "maxTurns?: number | null;",
                "env?: (EnvVarView)[] | null;",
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
                "attachments?: (ContentBlockView)[];",
                "signal?: AbortSignal | null;",
            ],
        ),
        (
            "RuntimeSummaryView",
            &[
                "entry: string;",
                "displayName?: string | null;",
                "homepage?: string | null;",
                "loginHint?: string | null;",
                "installHint?: string | null;",
                "status: RuntimeStatus;",
                "runtime?: RuntimeView | null;",
                "trustFailureReason?: TrustFailureReason | null;",
                "adaptation: AdaptationView;",
                "profileBindings: (ProfileBindingView)[];",
                "hostAuth: HostAuthStatus;",
                "catalogTier: CatalogTier;",
            ],
        ),
        (
            "DoctorOptionsView",
            &[
                "discovery?: DiscoveryOptionsView | null;",
                "probe?: boolean | null;",
                "entry?: string | null;",
            ],
        ),
        ("DoctorReportView", &["entries: (DoctorEntryView)[];"]),
        (
            "DoctorEntryView",
            &[
                "entry: string;",
                "displayName?: string | null;",
                "homepage?: string | null;",
                "loginHint?: string | null;",
                "installHint?: string | null;",
                "status: RuntimeStatus;",
                "runtime?: RuntimeView | null;",
                "trustFailureReason?: TrustFailureReason | null;",
                "fixHint?: string | null;",
                "adaptation: AdaptationView;",
                "profileBindings: (ProfileBindingView)[];",
                "hostAuth: HostAuthStatus;",
                "catalogTier: CatalogTier;",
                "probeProfile?: SessionProfileView | null;",
                "probeLatencyMs?: number | null;",
                "probeHostAuth?: HostAuthStatus | null;",
                "probeFailureStage?: FailureStage | null;",
                "probeRefusal?: RefusalCode | null;",
            ],
        ),
        (
            "UsageView",
            &[
                "inputTokens: number;",
                "outputTokens: number;",
                "cacheReadTokens?: number | null;",
                "cacheWriteTokens?: number | null;",
                "reasoningTokens?: number | null;",
                "costUsd?: number | null;",
                "contextWindowUsed?: number | null;",
                "contextWindowSize?: number | null;",
            ],
        ),
        (
            "RunOnceResultView",
            &["outcome: TurnOutcomeView;", "proof: ReclaimProofView;"],
        ),
        (
            "ApprovalRequestView",
            &[
                "id: string;",
                "kind: ApprovalKindView;",
                "title: string;",
                "detail?: unknown | null;",
                "options: (ApprovalOptionView)[];",
            ],
        ),
        (
            "ApprovalOptionView",
            &[
                "id: string;",
                "label: string;",
                "decision: ApprovalDecisionView;",
            ],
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
        "usage",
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
        "status?: ToolCallStatusView | null;",
        "isError?: boolean | null;",
        "exitCode?: number | null;",
        "diff?: string | null;",
    ] {
        assert!(dts.contains(field), "missing event field {field}:\n{dts}");
    }
    assert!(
        dts.contains(
            "export type ToolCallStatusView = \"pending\" | \"running\" | \"completed\" | \"failed\";"
        ),
        "missing tool call status union:\n{dts}"
    );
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
    assert_eq!(union.matches("seq: number;").count(), 7);
    assert!(
        union.contains("usage: UsageView;"),
        "missing live usage frame payload:\n{union}"
    );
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
    assert_eq!(codes.len(), 29);
    for literal in [
        "RATE_LIMITED",
        "QUOTA_EXCEEDED",
        "MODEL_NOT_FOUND",
        "CONTEXT_OVERFLOW",
    ] {
        assert!(
            exposed.contains(&literal),
            "missing refusal literal {literal}: {exposed:?}"
        );
    }
    for (code, refusal) in codes.iter().zip(Refusal::ALL) {
        assert_eq!(code.as_str(), refusal.as_str());
        assert_eq!(Refusal::parse(code.as_str()), Some(*refusal));
    }
}
