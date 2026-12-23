import type {
  AdaptationView,
  AgentsHub,
  CapabilitySupportView,
  CapabilityView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ProbeView,
  ProfileBindingView,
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
  if (entry === "omp") return ["agentic", "pure_reasoning", "structured_shot"];
  if (entry === "partial-host") return ["pure_reasoning"];
  if (entry.startsWith("fixture-")) return ["agentic", "pure_reasoning", "structured_shot"];
  return ["agentic"];
}

export function driverForBinding(entry: string, profile: SessionProfileView): string {
  if (entry === "omp") {
    if (profile === "pure_reasoning") return "omp_rpc";
    if (profile === "structured_shot") return "omp_structured_shot";
    return "acp";
  }
  if (entry === "codex") return "codex";
  if (entry === "partial-host") return "omp_rpc";
  return "acp";
}

export function catalogSourceFor(entry: string): string | null {
  if (entry === "omp") return "omp_rpc_available_models";
  if (entry === "codex") return "codex_model_list";
  if (entry === "opencode") return "opencode_models";
  if (entry === "partial-host" || entry.startsWith("fixture-")) return "fixture";
  return null;
}

export function makeBinding(
  entry: string,
  profile: SessionProfileView,
  overrides: Partial<ProfileBindingView> = {},
): ProfileBindingView {
  return {
    binding: profile,
    profile,
    status: "ready",
    reason: "none",
    driver: driverForBinding(entry, profile),
    capabilities: READY_CAPABILITIES,
    supportsModelSelection:
      entry === "codex" ||
      entry === "dsh" ||
      entry === "claude" ||
      (entry === "omp" && profile === "structured_shot"),
    supportsModelProvider:
      entry === "codex" ||
      entry === "dsh" ||
      (entry === "omp" && profile === "structured_shot"),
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
  return {
    entry,
    status,
    reason,
    supportedProfiles,
    profileBindings,
    catalogAvailable: overrides.catalogAvailable ?? catalogSource !== null,
    catalogSource,
  };
}

export const EMPTY_CATALOG: ModelCatalogView = {
  providers: [],
  source: "fixture",
  customizable: false,
  readonlyReason: "fixture_managed_destination",
};

export const RECLAIM_PROOF: ReclaimProofView = {
  reason: "shutdown",
  leaderExit: "gone",
  treeExit: "gone",
  survivors: 0,
  abort: "not_requested",
  cleanup: "skipped",
  escalatedToKill: false,
  class: "reclaimed",
};

export type FakeSession = {
  turn?: (request: unknown, onFrame?: (frame: FrameView) => void) => Promise<unknown>;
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
  catalog?: ModelCatalogView;
  discover?: () => Promise<DiscoveryView>;
  listModels?: (runtime: RuntimeView) => Promise<ModelCatalogView>;
  probeFor?: (runtime: RuntimeView, profile: SessionProfileView) => Promise<ProbeView>;
  openSession?: (runtime: RuntimeView, contract: unknown) => Promise<FakeSession>;
};

export function fakeHub(discovery: DiscoveryView, options: FakeHubOptions = {}): AgentsHub {
  const hub = {
    discover: options.discover ?? (async () => discovery),
    inspectProfile: (runtime: RuntimeView, profile: SessionProfileView) => {
      const binding = discovery.adaptations
        .find((item) => item.entry === runtime.entry)
        ?.profileBindings.find((item) => item.profile === profile);
      if (!binding) throw new Error(`profile binding unavailable: ${runtime.entry}/${profile}`);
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
      };
    },
    listModels: options.listModels ?? (async () => options.catalog ?? EMPTY_CATALOG),
    probeFor:
      options.probeFor ??
      (async () => {
        throw new Error("probe not scripted");
      }),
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

export function readyDiscovery(runtime: RuntimeView = FIXTURE_RUNTIME): DiscoveryView {
  return {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    untrusted: [],
    adaptations: [makeAdaptation(runtime.entry)],
    spellings: [{ spelling: runtime.entry, entry: runtime.entry }],
  };
}
