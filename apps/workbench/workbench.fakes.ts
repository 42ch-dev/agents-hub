import type {
  AdaptationView,
  AgentsHub,
  ApprovalDecisionView,
  ApprovalRequestView,
  CapabilitySupportView,
  CapabilityView,
  CatalogReason,
  CatalogSource,
  CatalogTier,
  DiscoveryView,
  DriverId,
  FrameView,
  ModelCatalogView,
  ModelView,
  ProbeView,
  ProfileBindingView,
  ProviderView,
  PureReasoningSupportView,
  ReclaimProofView,
  RuntimeView,
  SessionProfileView,
  StructuredShotSupportView,
} from "agents-hub";
import {
  unobservedPureReasoningSupport,
  unobservedStructuredShotSupport,
  unobservedSupport,
} from "./src/helpers/capabilities";

export const READY_CAPABILITIES: CapabilityView = {
  streaming: true,
  cancel: true,
  permissionPolicy: true,
  mcpInjection: false,
  resume: false,
};

export const READY_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "supported",
  mcpInjection: "not_implemented",
  resume: "not_implemented",
};

export const READY_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "supported",
  destinationAttestation: "supported",
};

export const UNOBSERVED_SUPPORT: CapabilitySupportView = unobservedSupport();

export const UNOBSERVED_PURE_SUPPORT: PureReasoningSupportView = unobservedPureReasoningSupport();

export const READY_STRUCTURED_SHOT_SUPPORT: StructuredShotSupportView = {
  outputSchema: "supported",
};

export const UNOBSERVED_STRUCTURED_SHOT_SUPPORT: StructuredShotSupportView =
  unobservedStructuredShotSupport();

export const MIXED_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "protocol_unsupported",
  destinationAttestation: "unobserved",
};

export const PARTIAL_STRUCTURED_SHOT_SUPPORT: StructuredShotSupportView = {
  outputSchema: "not_implemented",
};

export function profilesForEntry(entry: string): SessionProfileView[] {
  if (entry === "codex") return ["agentic", "structured_shot"];
  if (entry === "claude") return ["agentic", "structured_shot"];
  if (entry === "omp") return ["agentic", "pure_reasoning", "structured_shot"];
  if (entry === "partial-host") return ["pure_reasoning"];
  if (entry.startsWith("fixture-")) return ["agentic", "pure_reasoning", "structured_shot"];
  return ["agentic"];
}

export function driverForBinding(entry: string, profile: SessionProfileView): DriverId {
  if (entry === "omp") {
    if (profile === "pure_reasoning") return "omp_rpc";
    if (profile === "structured_shot") return "omp_structured_shot";
    return "acp";
  }
  if (entry === "codex") return "codex";
  if (entry === "claude") return "claude";
  if (entry === "dsh") return "dsh";
  if (entry === "pi" || entry === "pi-rpc") return "pi_rpc";
  if (entry === "partial-host") return "omp_rpc";
  return "acp";
}

export function catalogSourceFor(entry: string): CatalogSource | null {
  if (entry === "omp") return "omp_rpc_available_models";
  if (entry === "codex") return "codex_model_list";
  if (entry === "opencode") return "opencode_models";
  if (entry === "partial-host" || entry.startsWith("fixture-")) return "cli_recipe";
  return null;
}

export function makeBinding(
  entry: string,
  profile: SessionProfileView,
  overrides: Partial<ProfileBindingView> = {},
): ProfileBindingView {
  const driver = driverForBinding(entry, profile);
  const resolvedDriver = overrides.driver !== undefined ? overrides.driver : driver;
  const hasDriverFlag = (drivers: readonly DriverId[]) =>
    resolvedDriver !== null && drivers.includes(resolvedDriver);
  const supportsModelSelection = hasDriverFlag(["acp", "codex", "claude", "dsh", "pi_rpc", "omp_structured_shot"]);
  const acpAgentic = resolvedDriver === "acp" && profile === "agentic";
  const supportsModelProvider = acpAgentic || hasDriverFlag(["codex", "dsh", "pi_rpc", "omp_structured_shot"]);
  const supportsReasoningEffort = acpAgentic || hasDriverFlag(["codex", "claude", "dsh", "pi_rpc", "omp_structured_shot"]);
  const supportsServiceTier = hasDriverFlag(["codex"]);
  const capabilities = overrides.capabilities ?? READY_CAPABILITIES;
  return {
    binding: profile,
    profile,
    status: "ready",
    reason: "none",
    driver,
    capabilities,
    supportsModelSelection,
    supportsModelProvider,
    supportsReasoningEffort,
    supportsServiceTier,
    supportsMultimodal: hasDriverFlag(["acp", "codex", "claude", "dsh"]),
    supportsSteering: hasDriverFlag(["codex", "dsh", "pi_rpc"]),
    supportsSandboxPolicy: hasDriverFlag(["codex"]),
    supportsInstructions: hasDriverFlag(["acp", "codex", "claude"]),
    supportsMaxTurns: hasDriverFlag(["claude"]),
    supportsPersistSession: hasDriverFlag(["pi_rpc"]),
    supportsSessionEnv: hasDriverFlag(["acp", "codex", "claude", "dsh", "omp_rpc", "pi_rpc", "omp_structured_shot"]),
    supportsSetModel: hasDriverFlag(["acp", "codex", "pi_rpc"]),
    supportsInteractiveApproval: capabilities.permissionPolicy,
    support: READY_SUPPORT,
    hostAuth: "unobserved",
    pureReasoningSupport: profile === "pure_reasoning" ? READY_PURE_SUPPORT : UNOBSERVED_PURE_SUPPORT,
    structuredShotSupport:
      profile === "structured_shot" ? READY_STRUCTURED_SHOT_SUPPORT : UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    ...overrides,
  };
}

export function makeAdaptation(
  entry: string,
  overrides: Partial<AdaptationView> = {},
): AdaptationView {
  const supportedProfiles = overrides.supportedProfiles ?? profilesForEntry(entry);
  const status = overrides.status ?? "ready";
  const reason = overrides.reason ?? "none";
  const catalogSource =
    overrides.catalogSource !== undefined ? overrides.catalogSource : catalogSourceFor(entry);
  const profileBindings =
    overrides.profileBindings ??
    supportedProfiles.map((profile) =>
      makeBinding(entry, profile, {
        status,
        reason,
        driver: status === "ready" ? driverForBinding(entry, profile) : null,
      }),
    );
  const catalogTier: CatalogTier =
    overrides.catalogTier ?? (catalogSource !== null ? "catalog" : "unavailable");
  const catalogReason: CatalogReason | null =
    overrides.catalogReason !== undefined
      ? overrides.catalogReason
      : catalogSource !== null
        ? null
        : "no_recipe";
  return {
    entry,
    status,
    reason,
    supportedProfiles,
    profileBindings,
    catalogAvailable: overrides.catalogAvailable ?? catalogSource !== null,
    catalogSource,
    catalogTier,
    catalogReason,
  };
}

export function makeModel(overrides: Partial<ModelView> = {}): ModelView {
  return {
    modelId: "model-default",
    api: null,
    baseUrl: null,
    displayName: null,
    description: null,
    isDefault: false,
    contextWindow: null,
    maxOutputTokens: null,
    capabilities: [],
    inputModalities: [],
    reasoningEfforts: [],
    defaultReasoningEffort: null,
    serviceTiers: [],
    upgrade: null,
    ...overrides,
  };
}

export function makeProvider(overrides: Partial<ProviderView> = {}): ProviderView {
  return {
    id: "provider-default",
    models: [],
    kind: "real",
    displayName: null,
    providerType: null,
    baseUrl: null,
    isDefault: false,
    canEdit: true,
    ...overrides,
  };
}

export const EMPTY_CATALOG: ModelCatalogView = {
  providers: [],
  source: "cli_recipe",
  customizable: false,
  readonlyReason: "runtime_managed_destination",
  harnessId: "fixture-scripted",
  defaultProvider: null,
  defaultModel: null,
  droppedCount: 0,
};

export const RECLAIM_PROOF: ReclaimProofView = {
  reason: "shutdown",
  leaderExit: "gone",
  treeExit: "gone",
  survivors: 0,
  abort: "not_requested",
  cleanup: "done",
  escalatedToKill: false,
  class: "reclaimed",
};

export type FakeSession = {
  turn?: (
    request: unknown,
    onFrame?: (frame: FrameView) => void,
    onApproval?: (request: ApprovalRequestView) => Promise<ApprovalDecisionView>,
  ) => Promise<unknown>;
  resumeToken?: () => string | null;
  steer?: (prompt: string) => Promise<void>;
  advertisedModels?: () => Promise<ModelView[]>;
  currentModel?: () => Promise<ModelView | null>;
  setModel?: (selection: { modelId: string; provider?: string | null }) => Promise<void>;
  cancel?: () => Promise<void>;
  close: () => Promise<ReclaimProofView>;
};

export type FakeHubOptions = {
  capabilities?: CapabilityView;
  support?: CapabilitySupportView;
  pureSupport?: PureReasoningSupportView;
  structuredShotSupport?: StructuredShotSupportView;
  inspectCapabilities?: (runtime: RuntimeView, profile: SessionProfileView) => CapabilityView;
  inspectSupport?: (runtime: RuntimeView, profile: SessionProfileView) => CapabilitySupportView;
  inspectPureReasoningSupport?: (runtime: RuntimeView, profile: SessionProfileView) => PureReasoningSupportView;
  inspectStructuredShotSupport?: (runtime: RuntimeView, profile: SessionProfileView) => StructuredShotSupportView;
  inspectBinding?: (
    runtime: RuntimeView,
    binding: string,
    profile: SessionProfileView,
  ) => Partial<ProfileBindingView> | undefined;
  catalog?: ModelCatalogView;
  discover?: () => Promise<DiscoveryView>;
  listModels?: (runtime: RuntimeView) => Promise<ModelCatalogView>;
  probeFor?: (runtime: RuntimeView, profile: SessionProfileView) => Promise<ProbeView>;
  openSession?: (runtime: RuntimeView, contract: unknown) => Promise<FakeSession>;
};

export function fakeHub(discovery: DiscoveryView, options: FakeHubOptions = {}): AgentsHub {
  const inspect = (
    runtime: RuntimeView,
    profile: SessionProfileView,
    bindingId?: string,
  ) => {
    const binding = discovery.adaptations
      .find((item) => item.entry === runtime.entry)
      ?.profileBindings.find(
        (item) =>
          item.profile === profile && (bindingId === undefined || item.binding === bindingId),
      );
    if (!binding) {
      throw new Error(
        `profile binding unavailable: ${runtime.entry}/${bindingId ?? ""}/${profile}`,
      );
    }
    return {
      ...binding,
      capabilities:
        options.inspectCapabilities?.(runtime, profile) ?? options.capabilities ?? binding.capabilities,
      support: options.inspectSupport?.(runtime, profile) ?? options.support ?? binding.support,
      pureReasoningSupport:
        options.inspectPureReasoningSupport?.(runtime, profile) ?? options.pureSupport ?? binding.pureReasoningSupport,
      structuredShotSupport:
        options.inspectStructuredShotSupport?.(runtime, profile) ??
        options.structuredShotSupport ??
        binding.structuredShotSupport,
      ...options.inspectBinding?.(runtime, binding.binding, profile),
    };
  };
  const probeFor = options.probeFor ?? (async () => {
    throw new Error("probe not scripted");
  });
  const hub = {
    discover: options.discover ?? (async () => discovery),
    inspectProfile: (runtime: RuntimeView, profile: SessionProfileView) =>
      inspect(runtime, profile),
    inspectProfileBinding: (runtime: RuntimeView, binding: string, profile: SessionProfileView) =>
      inspect(runtime, profile, binding),
    listModels: options.listModels ?? (async () => options.catalog ?? EMPTY_CATALOG),
    probeFor,
    probeForBinding: (runtime: RuntimeView, _binding: string, profile: SessionProfileView) =>
      probeFor(runtime, profile),
    openSession:
      options.openSession ??
      (async () => {
        throw new Error("open session not scripted");
      }),
    close: async () => undefined,
  };
  return hub as unknown as AgentsHub;
}

export const FIXTURE_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000001",
  entry: "fixture-scripted",
};

export function makeDiscovery(
  overrides: Partial<DiscoveryView> = {},
): DiscoveryView {
  const runtimes = overrides.runtimes ?? [];
  const notInstalled = overrides.notInstalled ?? [];
  const probeFailed = overrides.probeFailed ?? [];
  const untrusted = overrides.untrusted ?? [];
  const adaptations = overrides.adaptations ?? [];
  const spellings =
    overrides.spellings ??
    Array.from(
      new Set([
        ...runtimes.map((runtime) => runtime.entry),
        ...notInstalled,
        ...probeFailed,
        ...untrusted,
        ...adaptations.map((adaptation) => adaptation.entry),
      ]),
    ).map((entry) => ({ spelling: entry, entry }));
  return {
    runtimes,
    notInstalled,
    probeFailed,
    probeFailedReasons: overrides.probeFailedReasons ?? [],
    untrusted,
    untrustedReasons: overrides.untrustedReasons ?? [],
    adaptations,
    spellings,
  };
}

export function readyDiscovery(runtime: RuntimeView = FIXTURE_RUNTIME): DiscoveryView {
  return makeDiscovery({
    runtimes: [runtime],
    adaptations: [makeAdaptation(runtime.entry)],
  });
}
