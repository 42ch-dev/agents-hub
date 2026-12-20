import { host, mount } from "nsh";
import type {
  AgentsHub,
  CapabilitySupportView,
  CapabilityView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ProbeView,
  PureReasoningSupportView,
  ReclaimProofView,
  RuntimeView,
  SessionProfileView,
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

const MIXED_PURE_SUPPORT: PureReasoningSupportView = {
  zeroToolSeal: "protocol_unsupported",
  destinationAttestation: "unobserved",
};

function profilesForEntry(entry: string): SessionProfileView[] {
  if (entry === "codex") return ["agentic", "one_shot"];
  if (entry === "omp") return ["pure_reasoning"];
  if (entry.startsWith("fixture-")) return ["agentic", "pure_reasoning"];
  return ["agentic"];
}

function adaptationExtra(entry: string) {
  return {
    supportedProfiles: profilesForEntry(entry),
    pureReasoningSupport: READY_PURE_SUPPORT,
  };
}

const ADAPTATION_EXTRA = {
  supportedProfiles: profilesForEntry("acp"),
  pureReasoningSupport: READY_PURE_SUPPORT,
};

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
  capabilitiesFor?: (runtime: RuntimeView) => CapabilityView;
  supportFor?: (runtime: RuntimeView) => CapabilitySupportView;
  pureSupportFor?: (runtime: RuntimeView) => PureReasoningSupportView;
  catalog?: ModelCatalogView;
  listModels?: (runtime: RuntimeView) => Promise<ModelCatalogView>;
  discover?: () => Promise<DiscoveryView>;
  probe?: () => Promise<ProbeView>;
  openSession?: () => Promise<FakeSession>;
};

function fakeHub(discovery: DiscoveryView, options: FakeHubOptions = {}): AgentsHub {
  const hub = {
    discover: options.discover ?? (async () => discovery),
    capabilities: (runtime: RuntimeView) =>
      options.capabilitiesFor?.(runtime) ?? options.capabilities ?? READY_CAPABILITIES,
    capabilitySupport: (runtime: RuntimeView) =>
      options.supportFor?.(runtime) ?? options.support ?? READY_SUPPORT,
    supportedProfiles: (runtime: RuntimeView) => profilesForEntry(runtime.entry),
    pureReasoningSupport: (runtime: RuntimeView) =>
      options.pureSupportFor?.(runtime) ?? options.pureSupport ?? READY_PURE_SUPPORT,
    listModels: options.listModels ?? (async () => options.catalog ?? EMPTY_CATALOG),
    probe:
      options.probe ??
      (async () => {
        throw new Error("probe not scripted");
      }),
    openSession:
      options.openSession ??
      (async () => {
        throw new Error("open session not scripted");
      }),
    ack: () => undefined,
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
    adaptations: [
      { entry: runtime.entry, status: "ready", reason: "none", support: READY_SUPPORT, ...adaptationExtra(runtime.entry) },
    ],
    spellings: [{ spelling: runtime.entry, entry: runtime.entry }],
  };
}

function catalog381(): ModelCatalogView {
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
    source: "fixture",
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
    return { stop: { reason: "end_turn", code: null } };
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

const DISCOVERY_ADAPTATIONS = [
  { entry: "omp", status: "ready", reason: "none", support: READY_SUPPORT, ...adaptationExtra("omp") },
  { entry: "kimi", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
  { entry: "claude", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
  { entry: "dsh", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
  { entry: "grok", status: "probe_failed", reason: "untrusted_file", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
  { entry: "hermes", status: "probe_failed", reason: "discovery_probe_failed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
  { entry: "pi", status: "probe_failed", reason: "discovery_probe_failed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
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
    { entry: "kimi", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "grok", status: "probe_failed", reason: "untrusted_file", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "hermes", status: "probe_failed", reason: "discovery_probe_failed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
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
    { entry: "grok", status: "probe_failed", reason: "untrusted_file", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "hermes", status: "probe_failed", reason: "discovery_probe_failed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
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
    { entry: "grok", status: "probe_failed", reason: "untrusted_file", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "hermes", status: "ready", reason: "none", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
  ],
};

// Capture fixture: omp/codex/opencode runtimes with distinct support categories,
// a 381-model omp catalog, collapsed not-installed rows and Needs attention rows.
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

const OMP_CAPTURE_SUPPORT: CapabilitySupportView = {
  ...READY_SUPPORT,
  permissionPolicy: "not_implemented",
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

const CAPTURE_SUPPORTS: Record<string, CapabilitySupportView> = {
  omp: OMP_CAPTURE_SUPPORT,
  codex: CODEX_CAPTURE_SUPPORT,
  opencode: OPENCODE_CAPTURE_SUPPORT,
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
    { entry: "omp", status: "ready", reason: "none", support: OMP_CAPTURE_SUPPORT, ...adaptationExtra("omp") },
    { entry: "codex", status: "ready", reason: "none", support: CODEX_CAPTURE_SUPPORT, ...adaptationExtra("codex") },
    { entry: "opencode", status: "ready", reason: "none", support: OPENCODE_CAPTURE_SUPPORT, ...adaptationExtra("opencode") },
    { entry: "kimi", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "claude", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "dsh", status: "unadapted", reason: "not_installed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "grok", status: "probe_failed", reason: "untrusted_file", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "hermes", status: "probe_failed", reason: "discovery_probe_failed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
    { entry: "pi", status: "probe_failed", reason: "discovery_probe_failed", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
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
const AC5_OMP_SUPPORT: CapabilitySupportView = {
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
    {
      entry: "codex",
      status: "ready",
      reason: "none",
      support: AC5_AGENTIC_SUPPORT,
      supportedProfiles: profilesForEntry("codex"),
      pureReasoningSupport: AC5_CODEX_PURE_SUPPORT,
    },
    {
      entry: "omp",
      status: "ready",
      reason: "none",
      support: AC5_OMP_SUPPORT,
      supportedProfiles: profilesForEntry("omp"),
      pureReasoningSupport: READY_PURE_SUPPORT,
    },
  ],
  spellings: [
    { spelling: "codex", entry: "codex" },
    { spelling: "omp", entry: "omp" },
  ],
};

function captureHub(): AgentsHub {
  return fakeHub(CAPTURE_DISCOVERY, {
    supportFor: (runtime) => CAPTURE_SUPPORTS[runtime.entry] ?? READY_SUPPORT,
    pureSupportFor: (runtime) => CAPTURE_PURE_SUPPORTS[runtime.entry] ?? READY_PURE_SUPPORT,
    listModels: async (runtime) =>
      runtime.entry === "omp" ? catalog381() : EMPTY_CATALOG,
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
          { entry: "devin", status: "unadapted", reason: "driver_not_registered", support: READY_SUPPORT, ...ADAPTATION_EXTRA },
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
    case "loopback-agentic":
      return fakeHub({
        runtimes: [{ handle: "rt_00000000000000000000000000000206", entry: "fixture-scripted" }],
        notInstalled: [],
        probeFailed: [],
        untrusted: [],
        adaptations: [
          {
            entry: "fixture-scripted",
            status: "ready",
            reason: "none",
            support: READY_SUPPORT,
            supportedProfiles: ["agentic"],
            pureReasoningSupport: READY_PURE_SUPPORT,
          },
        ],
        spellings: [{ spelling: "fixture-scripted", entry: "fixture-scripted" }],
      });
    case "omp-probe":
      return fakeHub(readyDiscovery(OMP_RUNTIME), {
        capabilities: { ...READY_CAPABILITIES, permissionPolicy: false },
        support: OMP_CAPTURE_SUPPORT,
        probe: async () => ({
          runtime: OMP_RUNTIME,
          driver: "omp-rpc",
          negotiated: { ...READY_CAPABILITIES, permissionPolicy: false },
          support: OMP_CAPTURE_SUPPORT,
          supportedProfiles: profilesForEntry(OMP_RUNTIME.entry),
          pureReasoningSupport: READY_PURE_SUPPORT,
          handshakeMs: 7.5,
        }),
      });
    case "ac5":
      return fakeHub(AC5_DISCOVERY, {
        supportFor: (runtime) =>
          runtime.entry === "omp" ? AC5_OMP_SUPPORT : AC5_AGENTIC_SUPPORT,
        pureSupportFor: (runtime) =>
          runtime.entry === "omp" ? READY_PURE_SUPPORT : AC5_CODEX_PURE_SUPPORT,
      });
    case "support-mixed":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        capabilities: MIXED_CAPABILITIES,
        support: MIXED_SUPPORT,
        pureSupport: MIXED_PURE_SUPPORT,
        probe: async () => ({
          runtime: CODEX_RUNTIME,
          driver: "acp",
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
          handshakeMs: 12.5,
        }),
      });
    default:
      return captureHub();
  }
}

const hub = createScenarioHub();

mount(App, { openHub: async () => hub });
