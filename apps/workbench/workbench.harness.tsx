import { host, mount } from "nsh";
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
  TurnOutcomeView,
} from "agents-hub";
import { App } from "./src/workbench";

const READY_CAPABILITIES: CapabilityView = {
  streaming: true,
  cancel: true,
  permissionPolicy: true,
  mcpInjection: false,
  resume: false,
};

const READY_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "supported",
  mcpInjection: "not_implemented",
  resume: "not_implemented",
};

const READY_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "supported",
  destinationAttestation: "supported",
};

const UNOBSERVED_SUPPORT: CapabilitySupportView = {
  streaming: "unobserved",
  cancel: "unobserved",
  permissionPolicy: "unobserved",
  mcpInjection: "unobserved",
  resume: "unobserved",
};

const UNOBSERVED_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "unobserved",
  destinationAttestation: "unobserved",
};

const READY_STRUCTURED_SHOT_SUPPORT: StructuredShotSupportView = {
  outputSchema: "supported",
};

const UNOBSERVED_STRUCTURED_SHOT_SUPPORT: StructuredShotSupportView = {
  outputSchema: "unobserved",
};

const MIXED_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "protocol_unsupported",
  destinationAttestation: "unobserved",
};

const PARTIAL_STRUCTURED_SHOT_SUPPORT: StructuredShotSupportView = {
  outputSchema: "not_implemented",
};

function profilesForEntry(entry: string): SessionProfileView[] {
  if (entry === "codex") return ["agentic", "structured_shot"];
  if (entry === "omp") return ["agentic", "pure_reasoning", "structured_shot"];
  if (entry === "partial-host") return ["pure_reasoning"];
  if (entry.startsWith("fixture-")) return ["agentic", "pure_reasoning", "structured_shot"];
  return ["agentic"];
}

function driverForBinding(entry: string, profile: SessionProfileView): string {
  if (entry === "omp") {
    if (profile === "pure_reasoning") return "omp_rpc";
    if (profile === "structured_shot") return "omp_structured_shot";
    return "acp";
  }
  if (entry === "codex") return "codex";
  if (entry === "partial-host") return "omp_rpc";
  return "acp";
}

function catalogSourceFor(entry: string): string | null {
  if (entry === "omp") return "omp_rpc_available_models";
  if (entry === "codex") return "codex_model_list";
  if (entry === "opencode") return "opencode_models";
  if (entry === "partial-host" || entry.startsWith("fixture-")) return "fixture";
  return null;
}

function makeBinding(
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

function makeAdaptation(
  entry: string,
  overrides: Partial<AdaptationView> = {},
): AdaptationView {
  const supportedProfiles = overrides.supportedProfiles ?? profilesForEntry(entry);
  const status = overrides.status ?? "ready";
  const reason = overrides.reason ?? "none";
  const source = overrides.catalogSource !== undefined ? overrides.catalogSource : catalogSourceFor(entry);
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
    catalogAvailable: overrides.catalogAvailable ?? source !== null,
    catalogSource: source,
  };
}

const MIXED_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "unobserved",
  permissionPolicy: "not_implemented",
  mcpInjection: "protocol_unsupported",
  resume: "not_implemented",
};

const MIXED_CAPABILITIES: CapabilityView = {
  streaming: true,
  cancel: false,
  permissionPolicy: false,
  mcpInjection: false,
  resume: false,
};

const EMPTY_CATALOG: ModelCatalogView = {
  providers: [],
  source: "fixture",
  customizable: false,
  readonlyReason: "fixture_managed_destination",
};

const RECLAIM_PROOF: ReclaimProofView = {
  reason: "shutdown",
  leaderExit: "gone",
  treeExit: "gone",
  survivors: 0,
  abort: "not_requested",
  cleanup: "skipped",
  escalatedToKill: false,
  class: "reclaimed",
};

type FakeSession = {
  turn: (request: unknown, onFrame?: (frame: FrameView) => void) => Promise<TurnOutcomeView>;
  cancel: () => Promise<void>;
  close: () => Promise<ReclaimProofView>;
};

type FakeHubOptions = {
  capabilities?: CapabilityView;
  support?: CapabilitySupportView;
  pureSupport?: PureReasoningSupportView;
  structuredShotSupport?: StructuredShotSupportView;
  inspectCapabilities?: (runtime: RuntimeView, profile: SessionProfileView) => CapabilityView;
  inspectSupport?: (runtime: RuntimeView, profile: SessionProfileView) => CapabilitySupportView;
  inspectPureReasoningSupport?: (runtime: RuntimeView, profile: SessionProfileView) => PureReasoningSupportView;
  inspectStructuredShotSupport?: (runtime: RuntimeView, profile: SessionProfileView) => StructuredShotSupportView;
  catalog?: ModelCatalogView;
  listModels?: (runtime: RuntimeView) => Promise<ModelCatalogView>;
  discover?: () => Promise<DiscoveryView>;
  probeFor?: (runtime: RuntimeView, profile: SessionProfileView) => Promise<ProbeView>;
  openSession?: (runtime: RuntimeView, contract: unknown) => Promise<FakeSession>;
};

function fakeHub(discovery: DiscoveryView, options: FakeHubOptions = {}): AgentsHub {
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

const CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000101",
  entry: "codex",
};

function readyDiscovery(runtime: RuntimeView): DiscoveryView {
  return {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    untrusted: [],
    adaptations: [makeAdaptation(runtime.entry)],
    spellings: [{ spelling: runtime.entry, entry: runtime.entry }],
  };
}

function catalog381(source = "fixture"): ModelCatalogView {
  const counts = [128, 128, 125];
  return {
    providers: counts.map((count, providerIndex) => ({
      id: `provider-${providerIndex}`,
      models: Array.from({ length: count }, (_, modelIndex) => ({
        modelId: `model-${providerIndex}-${modelIndex}`,
        api: "openai-completions",
        baseUrl: `https://provider-${providerIndex}.invalid/v1`,
      })),
    })),
    source,
    customizable: true,
    readonlyReason: null,
  };
}

const DUPLICATE_CATALOG: ModelCatalogView = {
  providers: [
    {
      id: "dup",
      models: [
        { modelId: "same", api: "a", baseUrl: "https://one.invalid/v1" },
        { modelId: "same", api: "b", baseUrl: "https://two.invalid/v1" },
      ],
    },
    {
      id: "dup",
      models: [{ modelId: "same", api: "a", baseUrl: "https://one.invalid/v1" }],
    },
  ],
  source: "fixture",
  customizable: true,
  readonlyReason: null,
};

const DUPLICATE_FRAME_SESSION: FakeSession = {
  turn: async (_request, onFrame) => {
    onFrame?.({ kind: "text", seq: 1, delta: "first" });
    onFrame?.({ kind: "text", seq: 1, delta: "second" });
    onFrame?.({ kind: "text", seq: 1, delta: "third" });
    return { stop: { reason: "end_turn" } };
  },
  cancel: async () => undefined,
  close: async () => RECLAIM_PROOF,
};

const DISCOVERY_SPELLINGS = [
  { spelling: "omp", entry: "omp" },
  { spelling: "oh-my-pi", entry: "omp" },
  { spelling: "kimi", entry: "kimi" },
  { spelling: "kimi-code", entry: "kimi" },
  { spelling: "kimicodecli", entry: "kimi" },
  { spelling: "claude", entry: "claude" },
  { spelling: "claude-code", entry: "claude" },
  { spelling: "dsh", entry: "dsh" },
  { spelling: "grok", entry: "grok" },
  { spelling: "grok-cli", entry: "grok" },
  { spelling: "hermes", entry: "hermes" },
  { spelling: "hermes-cli", entry: "hermes" },
  { spelling: "pi", entry: "pi" },
];

const DISCOVERY_ADAPTATIONS: AdaptationView[] = [
  makeAdaptation("omp"),
  makeAdaptation("kimi", { status: "unadapted", reason: "not_installed" }),
  makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
  makeAdaptation("dsh", { status: "unadapted", reason: "not_installed" }),
  makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
  makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
  makeAdaptation("pi", { status: "probe_failed", reason: "discovery_probe_failed" }),
];

const DISCOVERY_TEMPLATE: DiscoveryView = {
  runtimes: [{ handle: "rt_00000000000000000000000000000201", entry: "omp" }],
  notInstalled: ["kimi", "claude", "dsh"],
  probeFailed: ["hermes", "pi"],
  untrusted: ["grok"],
  adaptations: DISCOVERY_ADAPTATIONS,
  spellings: DISCOVERY_SPELLINGS,
};

const DISCOVERY_RAW: DiscoveryView = {
  ...DISCOVERY_TEMPLATE,
  notInstalled: [
    "omp",
    "oh-my-pi",
    "kimi",
    "kimi-code",
    "kimicodecli",
    "claude",
    "claude-code",
    "dsh",
  ],
  probeFailed: ["hermes", "hermes-cli", "pi"],
  untrusted: ["grok", "grok-cli"],
};

const DISCOVERY_DEDUPED: DiscoveryView = DISCOVERY_TEMPLATE;

const INSPECTION_DISCOVERY: DiscoveryView = {
  runtimes: [],
  notInstalled: ["kimi"],
  probeFailed: ["hermes"],
  untrusted: ["grok"],
  adaptations: [
    makeAdaptation("kimi", { status: "unadapted", reason: "not_installed" }),
    makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
    makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
  ],
  spellings: [
    { spelling: "kimi", entry: "kimi" },
    { spelling: "grok", entry: "grok" },
    { spelling: "hermes", entry: "hermes" },
  ],
};

const ATTENTION_RETRY_INITIAL: DiscoveryView = {
  runtimes: [],
  notInstalled: [],
  probeFailed: ["hermes"],
  untrusted: ["grok"],
  adaptations: [
    makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
    makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
  ],
  spellings: [
    { spelling: "grok", entry: "grok" },
    { spelling: "hermes", entry: "hermes" },
  ],
};

const ATTENTION_RETRY_REFRESHED: DiscoveryView = {
  ...ATTENTION_RETRY_INITIAL,
  runtimes: [{ handle: "rt_00000000000000000000000000000301", entry: "hermes" }],
  probeFailed: [],
  adaptations: [
    makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
    makeAdaptation("hermes", { status: "ready", reason: "none" }),
  ],
};

const OMP_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000201",
  entry: "omp",
};
const CAPTURE_CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000202",
  entry: "codex",
};
const OPENCODE_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000203",
  entry: "opencode",
};
const PARTIAL_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000207",
  entry: "partial-host",
};

const OMP_AGENTIC_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "supported",
  mcpInjection: "not_implemented",
  resume: "not_implemented",
};

const OMP_PURE_SUPPORT: CapabilitySupportView = {
  ...READY_SUPPORT,
  permissionPolicy: "not_implemented",
};

const OMP_STRUCTURED_SHOT_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "protocol_unsupported",
  mcpInjection: "protocol_unsupported",
  resume: "protocol_unsupported",
};

const CODEX_CAPTURE_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "unobserved",
  permissionPolicy: "supported",
  mcpInjection: "protocol_unsupported",
  resume: "not_implemented",
};

const OPENCODE_CAPTURE_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "not_implemented",
  mcpInjection: "not_implemented",
  resume: "not_implemented",
};

const CAPTURE_PURE_SUPPORTS: Record<string, PureReasoningSupportView> = {
  omp: READY_PURE_SUPPORT,
  codex: { zeroToolSeal: "protocol_unsupported", destinationAttestation: "unobserved" },
  opencode: { zeroToolSeal: "not_implemented", destinationAttestation: "not_implemented" },
};

const CAPTURE_DISCOVERY: DiscoveryView = {
  runtimes: [OMP_RUNTIME, CAPTURE_CODEX_RUNTIME, OPENCODE_RUNTIME],
  notInstalled: ["kimi", "claude", "dsh"],
  probeFailed: ["hermes", "pi"],
  untrusted: ["grok"],
  adaptations: [
    makeAdaptation("omp", {
      profileBindings: [
        makeBinding("omp", "agentic", {
          driver: "acp",
          support: OMP_AGENTIC_SUPPORT,
        }),
        makeBinding("omp", "pure_reasoning", {
          driver: "omp_rpc",
          support: OMP_PURE_SUPPORT,
          pureReasoningSupport: READY_PURE_SUPPORT,
        }),
        makeBinding("omp", "structured_shot", {
          driver: "omp_structured_shot",
          support: OMP_STRUCTURED_SHOT_SUPPORT,
        }),
      ],
      catalogAvailable: true,
      catalogSource: "omp_rpc_available_models",
    }),
    makeAdaptation("codex", {
      profileBindings: [
        makeBinding("codex", "agentic", {
          driver: "codex",
          support: CODEX_CAPTURE_SUPPORT,
          pureReasoningSupport: CAPTURE_PURE_SUPPORTS.codex,
        }),
        makeBinding("codex", "structured_shot", {
          driver: "codex",
          support: CODEX_CAPTURE_SUPPORT,
          structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
        }),
      ],
      catalogAvailable: true,
      catalogSource: "codex_model_list",
    }),
    makeAdaptation("opencode", {
      profileBindings: [
        makeBinding("opencode", "agentic", {
          driver: "acp",
          support: OPENCODE_CAPTURE_SUPPORT,
          pureReasoningSupport: CAPTURE_PURE_SUPPORTS.opencode,
        }),
      ],
      catalogAvailable: true,
      catalogSource: "opencode_models",
    }),
    makeAdaptation("kimi", { status: "unadapted", reason: "not_installed" }),
    makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
    makeAdaptation("dsh", { status: "unadapted", reason: "not_installed" }),
    makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
    makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
    makeAdaptation("pi", { status: "probe_failed", reason: "discovery_probe_failed" }),
  ],
  spellings: [
    ...DISCOVERY_SPELLINGS,
    { spelling: "opencode", entry: "opencode" },
  ],
};

const AC5_CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000204",
  entry: "codex",
};
const AC5_OMP_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000205",
  entry: "omp",
};
const AC5_AGENTIC_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "supported",
  mcpInjection: "supported",
  resume: "supported",
};
const AC5_OMP_PURE_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "not_implemented",
  mcpInjection: "not_implemented",
  resume: "not_implemented",
};
const AC5_CODEX_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "protocol_unsupported",
  destinationAttestation: "protocol_unsupported",
};
const AC5_DISCOVERY: DiscoveryView = {
  runtimes: [AC5_CODEX_RUNTIME, AC5_OMP_RUNTIME],
  notInstalled: [],
  probeFailed: [],
  untrusted: [],
  adaptations: [
    makeAdaptation("codex", {
      profileBindings: [
        makeBinding("codex", "agentic", {
          driver: "codex",
          support: AC5_AGENTIC_SUPPORT,
          pureReasoningSupport: AC5_CODEX_PURE_SUPPORT,
        }),
        makeBinding("codex", "structured_shot", {
          driver: "codex",
          support: AC5_AGENTIC_SUPPORT,
          structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
        }),
      ],
    }),
    makeAdaptation("omp", {
      profileBindings: [
        makeBinding("omp", "agentic", {
          driver: "acp",
          support: AC5_AGENTIC_SUPPORT,
        }),
        makeBinding("omp", "pure_reasoning", {
          driver: "omp_rpc",
          support: AC5_OMP_PURE_SUPPORT,
          pureReasoningSupport: READY_PURE_SUPPORT,
        }),
        makeBinding("omp", "structured_shot", {
          driver: "omp_structured_shot",
          support: AC5_AGENTIC_SUPPORT,
          structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
        }),
      ],
    }),
  ],
  spellings: [
    { spelling: "codex", entry: "codex" },
    { spelling: "omp", entry: "omp" },
  ],
};

const PARTIAL_BINDING_DISCOVERY: DiscoveryView = {
  runtimes: [PARTIAL_RUNTIME],
  notInstalled: [],
  probeFailed: [],
  untrusted: [],
  adaptations: [
    makeAdaptation("partial-host", {
      status: "ready",
      reason: "none",
      supportedProfiles: ["pure_reasoning"],
      catalogAvailable: true,
      catalogSource: "fixture",
      profileBindings: [
        makeBinding("partial-host", "agentic", {
          binding: "agentic",
          status: "unadapted",
          reason: "driver_not_registered",
          driver: null,
          capabilities: {
            streaming: false,
            cancel: false,
            permissionPolicy: false,
            mcpInjection: false,
            resume: false,
          },
          support: UNOBSERVED_SUPPORT,
          pureReasoningSupport: UNOBSERVED_PURE_SUPPORT,
          structuredShotSupport: UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
        }),
        makeBinding("partial-host", "pure_reasoning", {
          binding: "pure_reasoning",
          status: "ready",
          reason: "none",
          driver: "omp_rpc",
          support: OMP_PURE_SUPPORT,
          pureReasoningSupport: READY_PURE_SUPPORT,
          structuredShotSupport: UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
        }),
      ],
    }),
  ],
  spellings: [{ spelling: "partial-host", entry: "partial-host" }],
};

function captureHub(): AgentsHub {
  return fakeHub(CAPTURE_DISCOVERY, {
    inspectCapabilities: (runtime, profile) => {
      if (runtime.entry === "omp") {
        return {
          ...READY_CAPABILITIES,
          permissionPolicy: profile === "agentic",
        };
      }
      return READY_CAPABILITIES;
    },
    inspectSupport: (runtime, profile) => {
      if (runtime.entry === "omp") {
        if (profile === "pure_reasoning") return OMP_PURE_SUPPORT;
        if (profile === "structured_shot") return OMP_STRUCTURED_SHOT_SUPPORT;
        return OMP_AGENTIC_SUPPORT;
      }
      if (runtime.entry === "codex") return CODEX_CAPTURE_SUPPORT;
      if (runtime.entry === "opencode") return OPENCODE_CAPTURE_SUPPORT;
      return READY_SUPPORT;
    },
    inspectPureReasoningSupport: (runtime) => CAPTURE_PURE_SUPPORTS[runtime.entry] ?? READY_PURE_SUPPORT,
    inspectStructuredShotSupport: (runtime, profile) =>
      profile === "structured_shot" &&
      (runtime.entry === "codex" || runtime.entry === "omp" || runtime.entry.startsWith("fixture-"))
        ? READY_STRUCTURED_SHOT_SUPPORT
        : UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    listModels: async (runtime) =>
      runtime.entry === "omp" ? catalog381("omp_rpc_available_models") : EMPTY_CATALOG,
  });
}

function createScenarioHub(): AgentsHub {
  switch (host.params.scenario) {
    case "catalog-381":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), { catalog: catalog381() });
    case "duplicates":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        catalog: DUPLICATE_CATALOG,
        openSession: async () => DUPLICATE_FRAME_SESSION,
      });
    case "discovery-raw":
      return fakeHub(DISCOVERY_RAW);
    case "discovery-deduped":
      return fakeHub(DISCOVERY_DEDUPED);
    case "inspection-matrix":
      return fakeHub(INSPECTION_DISCOVERY);
    case "driver-not-registered":
      return fakeHub({
        runtimes: [],
        notInstalled: ["devin"],
        probeFailed: [],
        untrusted: [],
        adaptations: [
          makeAdaptation("devin", {
            status: "unadapted",
            reason: "driver_not_registered",
            supportedProfiles: ["agentic"],
            catalogAvailable: false,
            catalogSource: null,
          }),
        ],
        spellings: [{ spelling: "devin", entry: "devin" }],
      });
    case "attention-retry": {
      let calls = 0;
      return fakeHub(ATTENTION_RETRY_INITIAL, {
        discover: async () => {
          calls += 1;
          return calls === 1 ? ATTENTION_RETRY_INITIAL : ATTENTION_RETRY_REFRESHED;
        },
      });
    }
    case "capture":
      return captureHub();
    case "capability-refusal-with-binding":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        inspectCapabilities: () => {
          throw { code: "PROTOCOL_ERROR", message: "capability fetch failed" };
        },
      });
    case "partial-binding":
      return fakeHub(PARTIAL_BINDING_DISCOVERY, {
        inspectSupport: (_runtime, profile) =>
          profile === "pure_reasoning" ? OMP_PURE_SUPPORT : UNOBSERVED_SUPPORT,
        inspectPureReasoningSupport: (_runtime, profile) =>
          profile === "pure_reasoning" ? READY_PURE_SUPPORT : UNOBSERVED_PURE_SUPPORT,
        inspectStructuredShotSupport: () => UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
        catalog: {
          providers: [
            {
              id: "fixture",
              models: [
                {
                  modelId: "partial-model",
                  api: "openai-completions",
                  baseUrl: "http://127.0.0.1:43117/v1",
                },
              ],
            },
          ],
          source: "fixture",
          customizable: false,
          readonlyReason: "fixture_managed_destination",
        },
      });
    case "loopback-agentic":
      return fakeHub({
        runtimes: [{ handle: "rt_00000000000000000000000000000206", entry: "fixture-scripted" }],
        notInstalled: [],
        probeFailed: [],
        untrusted: [],
        adaptations: [
          makeAdaptation("fixture-scripted", {
            supportedProfiles: ["agentic"],
            catalogAvailable: true,
            catalogSource: "fixture",
          }),
        ],
        spellings: [{ spelling: "fixture-scripted", entry: "fixture-scripted" }],
      });
    case "omp-probe":
      return fakeHub(
        {
          runtimes: [OMP_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("omp", {
              profileBindings: [
                makeBinding("omp", "agentic", {
                  driver: "acp",
                  support: OMP_AGENTIC_SUPPORT,
                }),
                makeBinding("omp", "pure_reasoning", {
                  driver: "omp_rpc",
                  support: OMP_PURE_SUPPORT,
                  pureReasoningSupport: READY_PURE_SUPPORT,
                }),
                makeBinding("omp", "structured_shot", {
                  driver: "omp_structured_shot",
                  support: OMP_STRUCTURED_SHOT_SUPPORT,
                }),
              ],
              catalogAvailable: true,
              catalogSource: "omp_rpc_available_models",
            }),
          ],
          spellings: [{ spelling: "omp", entry: "omp" }],
        },
        {
          inspectCapabilities: (_runtime, profile) => ({
            ...READY_CAPABILITIES,
            permissionPolicy: profile === "agentic",
          }),
          inspectSupport: (_runtime, profile) => {
            if (profile === "pure_reasoning") return OMP_PURE_SUPPORT;
            if (profile === "structured_shot") return OMP_STRUCTURED_SHOT_SUPPORT;
            return OMP_AGENTIC_SUPPORT;
          },
          inspectPureReasoningSupport: () => READY_PURE_SUPPORT,
          inspectStructuredShotSupport: (_runtime, profile) =>
            profile === "structured_shot"
              ? READY_STRUCTURED_SHOT_SUPPORT
              : UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
          catalog: {
            providers: [
              {
                id: "omp",
                models: [
                  {
                    modelId: "omp-default",
                    api: "openai-completions",
                    baseUrl: "http://127.0.0.1:43117/v1",
                  },
                ],
              },
            ],
            source: "omp_rpc_available_models",
            customizable: false,
            readonlyReason: "runtime_managed_destination",
          },
          probeFor: async (_runtime, profile) => ({
            runtime: OMP_RUNTIME,
            driver:
              profile === "pure_reasoning"
                ? "omp_rpc"
                : profile === "structured_shot"
                  ? "omp_structured_shot"
                  : "acp",
            profile,
            negotiated: {
              ...READY_CAPABILITIES,
              permissionPolicy: profile === "agentic",
            },
            support:
              profile === "pure_reasoning"
                ? OMP_PURE_SUPPORT
                : profile === "structured_shot"
                  ? OMP_STRUCTURED_SHOT_SUPPORT
                  : OMP_AGENTIC_SUPPORT,
            supportedProfiles: profilesForEntry(OMP_RUNTIME.entry),
            pureReasoningSupport: READY_PURE_SUPPORT,
            structuredShotSupport:
              profile === "structured_shot"
                ? READY_STRUCTURED_SHOT_SUPPORT
                : UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
            hostAuth: "ready",
            handshakeMs: 7.5,
          }),
        },
      );
    case "ac5":
      return fakeHub(AC5_DISCOVERY, {
        inspectSupport: (runtime, profile) => {
          if (runtime.entry === "omp") {
            return profile === "pure_reasoning" ? AC5_OMP_PURE_SUPPORT : AC5_AGENTIC_SUPPORT;
          }
          return AC5_AGENTIC_SUPPORT;
        },
        inspectPureReasoningSupport: (runtime) =>
          runtime.entry === "omp" ? READY_PURE_SUPPORT : AC5_CODEX_PURE_SUPPORT,
        inspectStructuredShotSupport: (runtime, profile) =>
          profile === "structured_shot" &&
          (runtime.entry === "codex" || runtime.entry === "omp")
            ? READY_STRUCTURED_SHOT_SUPPORT
            : UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
      });
    case "codex-catalog-structured-shot":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        catalog: {
          providers: [
            {
              id: "openai",
              models: [{ modelId: "gpt-5", api: null, baseUrl: null }],
            },
          ],
          source: "codex_model_list",
          customizable: false,
          readonlyReason: "runtime_managed_destination",
        },
        openSession: async (_runtime, contract) => {
          let provider: string | undefined;
          let modelId: string | undefined;
          if (contract && typeof contract === "object" && "model" in contract) {
            const model = contract.model;
            if (model && typeof model === "object") {
              if ("provider" in model && typeof model.provider === "string") provider = model.provider;
              if ("modelId" in model && typeof model.modelId === "string") modelId = model.modelId;
            }
          }
          if (provider !== "openai" || modelId !== "gpt-5") {
            throw new Error("Real Codex structured_shot did not use the host catalog provider");
          }
          return DUPLICATE_FRAME_SESSION;
        },
      });
    case "codex-structured-shot-partial":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        inspectStructuredShotSupport: (_runtime, profile) =>
          profile === "structured_shot"
            ? PARTIAL_STRUCTURED_SHOT_SUPPORT
            : UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
        probeFor: async (_runtime, profile) => ({
          runtime: CODEX_RUNTIME,
          driver: "codex",
          profile,
          negotiated: READY_CAPABILITIES,
          support: READY_SUPPORT,
          supportedProfiles: profilesForEntry(CODEX_RUNTIME.entry),
          pureReasoningSupport: UNOBSERVED_PURE_SUPPORT,
          structuredShotSupport: PARTIAL_STRUCTURED_SHOT_SUPPORT,
          hostAuth: "unobserved",
          handshakeMs: 9.0,
        }),
      });
    case "support-mixed":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        capabilities: MIXED_CAPABILITIES,
        support: MIXED_SUPPORT,
        pureSupport: MIXED_PURE_SUPPORT,
        structuredShotSupport: PARTIAL_STRUCTURED_SHOT_SUPPORT,
        probeFor: async (_runtime, profile) => ({
          runtime: CODEX_RUNTIME,
          driver: "codex",
          profile,
          negotiated: READY_CAPABILITIES,
          support: {
            streaming: "supported",
            cancel: "supported",
            permissionPolicy: "supported",
            mcpInjection: "supported",
            resume: "not_implemented",
          },
          supportedProfiles: profilesForEntry(CODEX_RUNTIME.entry),
          pureReasoningSupport: {
            zeroToolSeal: "protocol_unsupported",
            destinationAttestation: "protocol_unsupported",
          },
          structuredShotSupport: PARTIAL_STRUCTURED_SHOT_SUPPORT,
          hostAuth: "ready",
          handshakeMs: 12.5,
        }),
      });
    case "probe-host-auth":
      return fakeHub(
        {
          runtimes: [CODEX_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              profileBindings: [
                makeBinding("codex", "agentic", {
                  binding: "agentic",
                  driver: "codex",
                  supportsModelSelection: true,
                  hostAuth: "unavailable",
                }),
              ],
              catalogAvailable: true,
              catalogSource: "fixture",
            }),
          ],
          spellings: [{ spelling: "codex", entry: "codex" }],
        },
        {
          catalog: EMPTY_CATALOG,
          probeFor: async (_runtime, profile) => ({
            runtime: CODEX_RUNTIME,
            driver: "codex",
            profile,
            negotiated: READY_CAPABILITIES,
            support: READY_SUPPORT,
            supportedProfiles: profilesForEntry("codex"),
            pureReasoningSupport: UNOBSERVED_PURE_SUPPORT,
            structuredShotSupport: UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
            hostAuth: "ready",
            handshakeMs: 4.0,
          }),
        },
      );
    case "binding-sync":
      return fakeHub(
        {
          runtimes: [CODEX_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              profileBindings: [
                makeBinding("codex", "agentic", {
                  binding: "alpha",
                  driver: "acp",
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                  hostAuth: "ready",
                }),
                makeBinding("codex", "agentic", {
                  binding: "beta",
                  driver: "codex",
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                  hostAuth: "ready",
                }),
              ],
              catalogAvailable: true,
              catalogSource: "fixture",
            }),
          ],
          spellings: [{ spelling: "codex", entry: "codex" }],
        },
        { catalog: EMPTY_CATALOG },
      );
    case "console-model-note":
      return fakeHub(
        {
          runtimes: [
            CODEX_RUNTIME,
            { handle: "rt_00000000000000000000000000000061", entry: "idle" },
          ],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              profileBindings: [
                makeBinding("codex", "agentic", {
                  binding: "agentic",
                  driver: "codex",
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                  hostAuth: "ready",
                }),
              ],
              catalogAvailable: true,
              catalogSource: "fixture",
            }),
            makeAdaptation("idle", {
              status: "unadapted",
              reason: "driver_not_registered",
              supportedProfiles: ["agentic"],
              profileBindings: [
                makeBinding("idle", "agentic", {
                  binding: "agentic",
                  status: "unadapted",
                  reason: "driver_not_registered",
                  driver: null,
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                  hostAuth: "unobserved",
                }),
              ],
              catalogAvailable: true,
              catalogSource: "fixture",
            }),
          ],
          spellings: [
            { spelling: "codex", entry: "codex" },
            { spelling: "idle", entry: "idle" },
          ],
        },
        {
          catalog: {
            providers: [
              {
                id: "codex",
                models: [{ modelId: "codex-default", api: null, baseUrl: null }],
              },
            ],
            source: "fixture",
            customizable: false,
            readonlyReason: "fixture_managed_destination",
          },
        },
      );
    case "console-note-unsupported":
      return fakeHub(
        {
          runtimes: [CODEX_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              profileBindings: [
                makeBinding("codex", "agentic", {
                  binding: "agentic",
                  driver: "codex",
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                  hostAuth: "ready",
                }),
              ],
              catalogAvailable: false,
              catalogSource: null,
            }),
          ],
          spellings: [{ spelling: "codex", entry: "codex" }],
        },
      );
    default:
      return captureHub();
  }
}

const hub = createScenarioHub();

mount(App, { openHub: async () => hub });
