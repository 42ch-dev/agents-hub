import { host, mount } from "nsh";
import type {
  AgentsHub,
  CapabilityView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ReclaimProofView,
  RuntimeView,
  TurnOutcomeView,
} from "agents-hub";
import { App } from "./src/workbench";

const READY_CAPABILITIES: CapabilityView = {
  streaming: true,
  cancel: true,
  zeroToolSeal: true,
  destinationAttestation: true,
  permissionPolicy: true,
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
  catalog?: ModelCatalogView;
  openSession?: () => Promise<FakeSession>;
};

function fakeHub(discovery: DiscoveryView, options: FakeHubOptions = {}): AgentsHub {
  const hub = {
    discover: async () => discovery,
    capabilities: () => READY_CAPABILITIES,
    listModels: async () => options.catalog ?? EMPTY_CATALOG,
    probe: async () => {
      throw new Error("probe not scripted");
    },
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
    adaptations: [{ entry: runtime.entry, status: "ready", reason: "none" }],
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
  { entry: "omp", status: "ready", reason: "none" },
  { entry: "kimi", status: "unadapted", reason: "not_installed" },
  { entry: "claude", status: "unadapted", reason: "not_installed" },
  { entry: "dsh", status: "unadapted", reason: "not_installed" },
  { entry: "grok", status: "probe_failed", reason: "untrusted_file" },
  { entry: "hermes", status: "probe_failed", reason: "discovery_probe_failed" },
  { entry: "pi", status: "probe_failed", reason: "discovery_probe_failed" },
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
    { entry: "kimi", status: "unadapted", reason: "not_installed" },
    { entry: "grok", status: "probe_failed", reason: "untrusted_file" },
    { entry: "hermes", status: "probe_failed", reason: "discovery_probe_failed" },
  ],
  spellings: [
    { spelling: "kimi", entry: "kimi" },
    { spelling: "grok", entry: "grok" },
    { spelling: "hermes", entry: "hermes" },
  ],
};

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
    default:
      return fakeHub(INSPECTION_DISCOVERY);
  }
}

const hub = createScenarioHub();

mount(App, { openHub: async () => hub });
