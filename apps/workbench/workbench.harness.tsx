import { host, mount } from "nsh";
import type {
  AdaptationView,
  AgentsHub,
  CapabilitySupportView,
  CapabilityView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  PureReasoningSupportView,
  RuntimeView,
  TurnOutcomeView,
} from "agents-hub";
import { App } from "./src/workbench";
import {
  EMPTY_CATALOG,
  MIXED_PURE_SUPPORT,
  PARTIAL_STRUCTURED_SHOT_SUPPORT,
  READY_CAPABILITIES,
  READY_PURE_SUPPORT,
  READY_STRUCTURED_SHOT_SUPPORT,
  READY_SUPPORT,
  RECLAIM_PROOF,
  UNOBSERVED_PURE_SUPPORT,
  UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
  UNOBSERVED_SUPPORT,
  fakeHub,
  makeAdaptation,
  makeBinding,
  makeModel,
  makeProvider,
  profilesForEntry,
  readyDiscovery,
} from "./workbench.fakes";
import type { FakeSession } from "./workbench.fakes";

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

const CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000101",
  entry: "codex",
};

function makeCatalog(overrides: Partial<ModelCatalogView> = {}): ModelCatalogView {
  return {
    providers: [],
    source: "cli_recipe",
    customizable: false,
    readonlyReason: "runtime_managed_destination",
    harnessId: "fixture-scripted",
    defaultProvider: null,
    defaultModel: null,
    droppedCount: 0,
    ...overrides,
  };
}

function catalog381(source = "codex_model_list"): ModelCatalogView {
  const counts = [128, 128, 125];
  return makeCatalog({
    providers: counts.map((count, providerIndex) =>
      makeProvider({
        id: `provider-${providerIndex}`,
        models: Array.from({ length: count }, (_, modelIndex) =>
          makeModel({
            modelId: `model-${providerIndex}-${modelIndex}`,
            api: "openai-completions",
            baseUrl: `https://provider-${providerIndex}.invalid/v1`,
          }),
        ),
      }),
    ),
    source,
    customizable: true,
    readonlyReason: null,
    harnessId: "codex",
  });
}

const DUPLICATE_CATALOG: ModelCatalogView = makeCatalog({
  providers: [
    makeProvider({
      id: "dup",
      models: [
        makeModel({ modelId: "same", api: "a", baseUrl: "https://one.invalid/v1" }),
        makeModel({ modelId: "same", api: "b", baseUrl: "https://two.invalid/v1" }),
      ],
    }),
    makeProvider({
      id: "dup",
      models: [makeModel({ modelId: "same", api: "a", baseUrl: "https://one.invalid/v1" })],
    }),
  ],
  customizable: true,
  readonlyReason: null,
});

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

const PLAN_FRAME_SESSION: FakeSession = {
  turn: async (_request, onFrame) => {
    onFrame?.({ kind: "plan", seq: 1, text: "Step one\nStep two" });
    return { stop: { reason: "end_turn" } };
  },
  cancel: async () => undefined,
  close: async () => RECLAIM_PROOF,
};

const REFUSAL_DISPATCHED_SESSION: FakeSession = {
  turn: async () => {
    throw {
      code: "PROTOCOL_ERROR",
      message: "stream failed after prompt send",
      promptDispatched: true,
    };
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
  probeFailedReasons: [],
  untrusted: ["grok"],
  untrustedReasons: [],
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
  probeFailedReasons: [],
  untrusted: ["grok"],
  untrustedReasons: [],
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
  probeFailedReasons: [],
  untrusted: ["grok"],
  untrustedReasons: [],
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
  probeFailedReasons: [],
  untrusted: ["grok"],
  untrustedReasons: [],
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
  probeFailedReasons: [],
  untrusted: [],
  untrustedReasons: [],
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
  probeFailedReasons: [],
  untrusted: [],
  untrustedReasons: [],
  adaptations: [
    makeAdaptation("partial-host", {
      status: "ready",
      reason: "none",
      supportedProfiles: ["pure_reasoning"],
      catalogAvailable: true,
      catalogSource: "cli_recipe",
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
    case "plan-frame":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        openSession: async () => PLAN_FRAME_SESSION,
      });
    case "refusal-dispatched":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        openSession: async () => REFUSAL_DISPATCHED_SESSION,
      });
    case "v050-hitl": {
      let turnCalls = 0;
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        openSession: async () => ({
          turn: async (_request, onFrame, onApproval) => {
            turnCalls += 1;
            if (!onApproval) throw new Error("missing onApproval");
            if (turnCalls % 2 === 0) {
              const decision = await onApproval({
                id: "req-input",
                kind: "user_input",
                title: "Operator input required",
                detail: { question: "Region?" },
                options: [],
              });
              onFrame?.({
                kind: "text",
                seq: turnCalls,
                delta:
                  decision.kind === "user_input"
                    ? `input:${decision.text}`
                    : `decision:${decision.kind}`,
              });
            } else {
              const decision = await onApproval({
                id: "req-tool",
                kind: "command_execution",
                title: "Run shell command",
                detail: "echo hello",
                options: [
                  { id: "allow_once", label: "Allow once", decision: { kind: "allow_once" } },
                  { id: "allow_always", label: "Allow always", decision: { kind: "allow_always" } },
                  { id: "deny_once", label: "Deny once", decision: { kind: "deny_once" } },
                  { id: "deny_always", label: "Deny always", decision: { kind: "deny_always" } },
                  { id: "cancel", label: "Cancel", decision: { kind: "cancel" } },
                ],
              });
              onFrame?.({ kind: "text", seq: turnCalls, delta: `decision:${decision.kind}` });
            }
            return { stop: { reason: "end_turn" }, usage: null };
          },
          cancel: async () => undefined,
          close: async () => RECLAIM_PROOF,
        }),
      });
    }
    case "v050-attachments":
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        openSession: async () => ({
          turn: async (rawRequest, onFrame) => {
            const count =
              rawRequest !== null &&
              typeof rawRequest === "object" &&
              "attachments" in rawRequest &&
              Array.isArray(rawRequest.attachments)
                ? rawRequest.attachments.length
                : 0;
            onFrame?.({ kind: "text", seq: 1, delta: `attachments:${String(count)}` });
            return { stop: { reason: "end_turn" }, usage: null };
          },
          close: async () => RECLAIM_PROOF,
        }),
      });
    case "v050-frames-usage": {
      const discovery = readyDiscovery(CODEX_RUNTIME);
      discovery.adaptations = [
        makeAdaptation("codex", {
          profileBindings: [
            makeBinding("codex", "agentic", { supportsMaxTurns: true }),
            makeBinding("codex", "structured_shot"),
          ],
        }),
      ];
      return fakeHub(discovery, {
        openSession: async () => ({
          turn: async (_request, onFrame) => {
            onFrame?.({ kind: "plan", seq: 1, text: "Inspect\nPatch" });
            onFrame?.({
              kind: "tool_call_update",
              seq: 2,
              id: "call-1",
              output: "build failed",
              status: "failed",
              isError: true,
              exitCode: 7,
              diff: "-old line\n+new line",
            });
            return {
              stop: { reason: "end_turn" },
              usage: {
                inputTokens: 120,
                outputTokens: 45,
                cacheReadTokens: 30,
                cacheWriteTokens: 12,
                reasoningTokens: 18,
                costUsd: 0.025,
                contextWindowUsed: 210,
                contextWindowSize: 8192,
              },
            };
          },
          resumeToken: () => "resume-token-v050",
          close: async () => RECLAIM_PROOF,
        }),
      });
    }
    case "capability-flags-gating": {
      const allFlags = (enabled: boolean) => ({
        supportsMultimodal: enabled,
        supportsSteering: enabled,
        supportsSandboxPolicy: enabled,
        supportsInstructions: enabled,
        supportsMaxTurns: enabled,
        supportsSessionEnv: enabled,
        supportsSetModel: enabled,
        supportsInteractiveApproval: enabled,
      });
      const flaglessRuntime: RuntimeView = { handle: "rt_00000000000000000000000000000301", entry: "flagless" };
      const flaggedRuntime: RuntimeView = { handle: "rt_00000000000000000000000000000302", entry: "flagged" };
      return fakeHub(
        {
          runtimes: [flaglessRuntime, flaggedRuntime],
          notInstalled: [],
          probeFailed: [],
          probeFailedReasons: [],
          untrusted: [],
          untrustedReasons: [],
          adaptations: [
            makeAdaptation("flagless", {
              supportedProfiles: ["agentic"],
              catalogAvailable: false,
              catalogSource: null,
              profileBindings: [
                makeBinding("flagless", "agentic", {
                  driver: "codex",
                  supportsModelSelection: false,
                  supportsModelProvider: false,
                  ...allFlags(false),
                }),
              ],
            }),
            makeAdaptation("flagged", {
              supportedProfiles: ["agentic"],
              catalogAvailable: false,
              catalogSource: null,
              profileBindings: [
                makeBinding("flagged", "agentic", {
                  driver: "codex",
                  ...allFlags(true),
                }),
              ],
            }),
          ],
          spellings: [
            { spelling: "flagless", entry: "flagless" },
            { spelling: "flagged", entry: "flagged" },
          ],
        },
        {
          catalog: EMPTY_CATALOG,
          openSession: async () => ({
            turn: async () => ({ stop: { reason: "end_turn" } }),
            close: async () => RECLAIM_PROOF,
          }),
        },
      );
    }
    case "trust-refusal": {
      const untrustedRuntime: RuntimeView = { handle: "rt_00000000000000000000000000000303", entry: "trust-fail" };
      const limitedRuntime: RuntimeView = { handle: "rt_00000000000000000000000000000304", entry: "rate-limit" };
      const base = readyDiscovery(CODEX_RUNTIME);
      return fakeHub(
        {
          ...base,
          runtimes: [untrustedRuntime, limitedRuntime],
          adaptations: [makeAdaptation("trust-fail"), makeAdaptation("rate-limit")],
          spellings: [
            { spelling: "trust-fail", entry: "trust-fail" },
            { spelling: "rate-limit", entry: "rate-limit" },
          ],
        },
        {
          openSession: async (runtime) => {
            if (runtime.entry === "trust-fail") {
              throw {
                code: "UNTRUSTED_FILE",
                message: "executable is world-writable",
                promptDispatched: false,
                trustReason: "world_writable",
              };
            }
            throw { code: "RATE_LIMITED", message: "retry later", promptDispatched: false };
          },
        },
      );
    }
    case "v050-steer": {
      let steerSeq = 10;
      let activeFrame: ((frame: FrameView) => void) | undefined;
      let resolveTurn: ((outcome: TurnOutcomeView) => void) | undefined;
      return fakeHub(readyDiscovery(CODEX_RUNTIME), {
        openSession: async () => ({
          turn: (_request, onFrame) => {
            activeFrame = onFrame;
            return new Promise<TurnOutcomeView>((resolve) => {
              resolveTurn = resolve;
            });
          },
          steer: async (prompt) => {
            if (prompt === "fail-steer") throw new Error("steer rejected");
            activeFrame?.({ kind: "text", seq: steerSeq++, delta: `steered:${prompt}` });
          },
          cancel: async () => {
            resolveTurn?.({ stop: { reason: "cancelled" }, usage: null });
          },
          close: async () => {
            resolveTurn?.({ stop: { reason: "cancelled" }, usage: null });
            return RECLAIM_PROOF;
          },
        }),
      });
    }
    case "v050-discovery-reasons":
      return fakeHub({
        runtimes: [],
        notInstalled: [],
        probeFailed: ["hermes"],
        probeFailedReasons: [{ entry: "hermes", reason: "probe_timeout" }],
        untrusted: ["grok"],
        untrustedReasons: [{ entry: "grok", reason: "untrusted_executable" }],
        adaptations: [
          makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
          makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
        ],
        spellings: [
          { spelling: "hermes", entry: "hermes" },
          { spelling: "grok", entry: "grok" },
        ],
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
        catalog: makeCatalog({
          providers: [
            makeProvider({
              id: "fixture",
              models: [
                makeModel({
                  modelId: "partial-model",
                  api: "openai-completions",
                  baseUrl: "http://127.0.0.1:43117/v1",
                }),
              ],
            }),
          ],
        }),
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
            catalogSource: "cli_recipe",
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
          catalog: makeCatalog({
            providers: [
              makeProvider({
                id: "omp",
                models: [
                  makeModel({
                    modelId: "omp-default",
                    api: "openai-completions",
                    baseUrl: "http://127.0.0.1:43117/v1",
                  }),
                ],
              }),
            ],
            source: "omp_rpc_available_models",
            harnessId: "omp",
          }),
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
        catalog: makeCatalog({
          providers: [
            makeProvider({
              id: "openai",
              models: [makeModel({ modelId: "gpt-5", api: null, baseUrl: null })],
            }),
          ],
          source: "codex_model_list",
          harnessId: "codex",
        }),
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
              catalogSource: "cli_recipe",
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
              supportedProfiles: ["agentic", "pure_reasoning"],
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
                makeBinding("codex", "pure_reasoning", {
                  binding: "gamma",
                  driver: "omp_rpc",
                  hostAuth: "ready",
                }),
              ],
              catalogAvailable: true,
              catalogSource: "cli_recipe",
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
              catalogSource: "cli_recipe",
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
              catalogSource: "cli_recipe",
            }),
          ],
          spellings: [
            { spelling: "codex", entry: "codex" },
            { spelling: "idle", entry: "idle" },
          ],
        },
        {
          catalog: makeCatalog({
            providers: [
              makeProvider({
                id: "codex",
                models: [makeModel({ modelId: "codex-default", api: null, baseUrl: null })],
              }),
            ],
            harnessId: "codex",
          }),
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
    case "manual-override-no-catalog": {
      const runtime: RuntimeView = {
        handle: "rt_00000000000000000000000000000071",
        entry: "pi",
      };
      return fakeHub(
        {
          runtimes: [runtime],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("pi", {
              supportedProfiles: ["agentic"],
              catalogAvailable: false,
              catalogSource: null,
              catalogTier: "unavailable",
              catalogReason: "no_recipe",
              profileBindings: [
                makeBinding("pi", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "pi", entry: "pi" }],
        },
        {
          openSession: async (_runtime, contract) => {
            const model =
              contract && typeof contract === "object" && "model" in contract
                ? contract.model
                : null;
            const value = model as { provider?: string; modelId?: string } | null;
            const manualProviderExpected =
              value?.modelId === "pi-model-override" &&
              value.provider === "pi-manual-provider";
            const blockedProviderExpected =
              value?.modelId === "pi-model-only" &&
              value.provider === undefined &&
              !("provider" in value);
            if (!manualProviderExpected && !blockedProviderExpected) {
              throw new Error("Unexpected provider/modelId override in openSession");
            }
            return DUPLICATE_FRAME_SESSION;
          },
        },
      );
    }
    case "manual-override-catalog":
      return fakeHub(
        {
          runtimes: [CODEX_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              catalogAvailable: true,
              catalogSource: "codex_model_list",
              profileBindings: [
                makeBinding("codex", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "codex", entry: "codex" }],
        },
        {
          catalog: makeCatalog({
            customizable: true,
            readonlyReason: null,
            source: "codex_model_list",
            harnessId: "codex",
            providers: [
              makeProvider({
                id: "real-pool",
                models: [
                  makeModel({
                    modelId: "cat-model",
                    baseUrl: "https://cat.invalid/v1",
                  }),
                ],
              }),
            ],
          }),
        },
      );
    case "catalog-badge-states": {
      let resolveInitial!: (catalog: ModelCatalogView) => void;
      const initialLoad = new Promise<ModelCatalogView>((resolve) => {
        resolveInitial = resolve;
      });
      host.on("resolve-initial-catalog", () => {
        resolveInitial(
          makeCatalog({
            customizable: false,
            readonlyReason: null,
            source: "cli_recipe",
            harnessId: "codex",
            providers: [
              makeProvider({
                id: "real-pool",
                displayName: "Acme Pool",
                models: [
                  makeModel({ modelId: "m-alpha", displayName: "Alpha Turbo" }),
                  makeModel({ modelId: "m-beta", displayName: "Beta Lite" }),
                ],
              }),
              makeProvider({
                id: "other-pool",
                displayName: "Other Pool",
                models: [makeModel({ modelId: "m-other", displayName: "Gamma Max" })],
              }),
            ],
          }),
        );
      });
      let listModelsCalls = 0;
      return fakeHub(
        {
          runtimes: [CODEX_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              catalogAvailable: true,
              catalogSource: "cli_recipe",
              catalogTier: "catalog",
              catalogReason: null,
              profileBindings: [
                makeBinding("codex", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "codex", entry: "codex" }],
        },
        {
          listModels: async () => {
            listModelsCalls += 1;
            if (listModelsCalls === 1) return initialLoad;
            throw { code: "INTERNAL", message: "catalog backend failed" };
          },
          openSession: async () => DUPLICATE_FRAME_SESSION,
        },
      );
    }
    case "dsh-default-only": {
      const runtime: RuntimeView = {
        handle: "rt_00000000000000000000000000000073",
        entry: "dsh",
      };
      return fakeHub(
        {
          runtimes: [runtime],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("dsh", {
              supportedProfiles: ["agentic"],
              catalogAvailable: false,
              catalogSource: "dsh_dump_config",
              catalogTier: "default_only",
              catalogReason: "no_recipe",
              profileBindings: [
                makeBinding("dsh", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "dsh", entry: "dsh" }],
        },
        {
          listModels: async () =>
            makeCatalog({
              providers: [
                makeProvider({
                  id: "deepseek",
                  isDefault: true,
                  models: [makeModel({ modelId: "deepseek-chat", isDefault: true })],
                }),
              ],
              source: "dsh_dump_config",
              customizable: true,
              readonlyReason: null,
              harnessId: "dsh",
              defaultProvider: "deepseek",
              defaultModel: "deepseek-chat",
            }),
        },
      );
    }
    case "codex-readonly-provider-override": {
      return fakeHub(
        {
          runtimes: [CODEX_RUNTIME],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("codex", {
              supportedProfiles: ["agentic"],
              catalogAvailable: true,
              catalogSource: "codex_model_list",
              catalogTier: "catalog",
              catalogReason: null,
              profileBindings: [
                makeBinding("codex", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "codex", entry: "codex" }],
        },
        {
          catalog: makeCatalog({
            customizable: false,
            readonlyReason: "runtime_managed_destination",
            source: "codex_model_list",
            harnessId: "codex",
            providers: [
              makeProvider({
                id: "openai",
                models: [makeModel({ modelId: "gpt-5", isDefault: true })],
              }),
            ],
          }),
          openSession: async (_runtime, contract) => {
            const model =
              contract && typeof contract === "object" && "model" in contract
                ? contract.model
                : null;
            const value = model as { provider?: string; modelId?: string } | null;
            if (value?.provider !== "openai" || value?.modelId !== "gpt-5") {
              throw new Error("Expected provider openai override from read-only catalog");
            }
            return DUPLICATE_FRAME_SESSION;
          },
        },
      );
    }
    case "kimi-readonly-model-only": {
      const runtime: RuntimeView = {
        handle: "rt_00000000000000000000000000000075",
        entry: "kimi",
      };
      return fakeHub(
        {
          runtimes: [runtime],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("kimi", {
              supportedProfiles: ["agentic"],
              catalogAvailable: true,
              catalogSource: "cli_recipe",
              catalogTier: "catalog",
              catalogReason: null,
              profileBindings: [
                makeBinding("kimi", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: false,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "kimi", entry: "kimi" }],
        },
        {
          catalog: makeCatalog({
            customizable: false,
            readonlyReason: "runtime_managed_destination",
            source: "cli_recipe",
            harnessId: "kimi",
            providers: [
              makeProvider({
                id: "kimi",
                models: [makeModel({ modelId: "k2", isDefault: true })],
              }),
            ],
          }),
          openSession: async () => DUPLICATE_FRAME_SESSION,
        },
      );
    }
    case "pi-customizable-catalog": {
      const runtime: RuntimeView = {
        handle: "rt_00000000000000000000000000000074",
        entry: "pi",
      };
      return fakeHub(
        {
          runtimes: [runtime],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("pi", {
              supportedProfiles: ["agentic"],
              catalogAvailable: true,
              catalogSource: "pi_rpc_available_models",
              catalogTier: "catalog",
              catalogReason: null,
              profileBindings: [
                makeBinding("pi", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: true,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "pi", entry: "pi" }],
        },
        {
          catalog: makeCatalog({
            customizable: true,
            readonlyReason: null,
            source: "pi_rpc_available_models",
            harnessId: "pi",
            providers: [
              makeProvider({
                id: "real-pi",
                models: [makeModel({ modelId: "pi-model" })],
              }),
            ],
          }),
        },
      );
    }
    case "manual-override-unsupported": {
      const runtime: RuntimeView = {
        handle: "rt_00000000000000000000000000000072",
        entry: "claude",
      };
      return fakeHub(
        {
          runtimes: [runtime],
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: [
            makeAdaptation("claude", {
              supportedProfiles: ["agentic"],
              catalogAvailable: false,
              catalogSource: null,
              catalogTier: "unavailable",
              catalogReason: "source_unsupported",
              profileBindings: [
                makeBinding("claude", "agentic", {
                  supportsModelSelection: true,
                  supportsModelProvider: false,
                }),
              ],
            }),
          ],
          spellings: [{ spelling: "claude", entry: "claude" }],
        },
        {
          listModels: async () => {
            throw { code: "UNSUPPORTED", message: "catalog listing unsupported" };
          },
        },
      );
    }
    case "layered-catalog": {
      const tierRows = [
        {
          entry: "codex",
          tier: "catalog",
          reason: null,
        },
        {
          entry: "omp",
          tier: "default_only",
          reason: "no_recipe",
        },
        {
          entry: "opencode",
          tier: "session_advertised",
          reason: "driver_not_registered",
        },
        {
          entry: "pi",
          tier: "unavailable",
          reason: "source_unsupported",
        },
        {
          entry: "dsh",
          tier: "default_only",
          reason: "runtime_unverified",
        },
        {
          entry: "claude",
          tier: "unavailable",
          reason: "protocol_has_no_listing",
        },
      ] as const;
      const runtimes = tierRows.map((row, index) => ({
        handle: `rt_0000000000000000000000000000${String(80 + index)}`,
        entry: row.entry,
      }));
      const richCatalog = makeCatalog({
        providers: [
          makeProvider({
            id: "host-pool",
            kind: "host_managed",
            displayName: "Host Pool",
            models: [
              makeModel({
                modelId: "host-model-a",
                displayName: "Host Model A",
                isDefault: true,
                contextWindow: 64000,
                capabilities: ["tools", "json"],
              }),
            ],
          }),
          makeProvider({
            id: "real-pool",
            kind: "real",
            displayName: "Real Pool",
            isDefault: true,
            models: [
              makeModel({
                modelId: "real-model-a",
                displayName: "Real Model A",
                api: "openai-completions",
                baseUrl: "https://real.invalid/v1",
                contextWindow: 128000,
                capabilities: ["streaming", "tools"],
              }),
            ],
          }),
        ],
        source: "codex_model_list",
        customizable: false,
        readonlyReason: "runtime_managed_destination",
        harnessId: "codex",
        defaultProvider: "real-pool",
        defaultModel: "real-model-a",
        droppedCount: 3,
      });
      return fakeHub(
        {
          runtimes,
          notInstalled: [],
          probeFailed: [],
          untrusted: [],
          adaptations: tierRows.map((row, index) =>
            makeAdaptation(row.entry, {
              supportedProfiles: ["agentic"],
              catalogAvailable: row.tier === "catalog",
              catalogSource: row.entry === "codex" ? "codex_model_list" : "cli_recipe",
              catalogTier: row.tier,
              catalogReason: row.reason,
              profileBindings: [
                makeBinding(row.entry, "agentic", {
                  supportsModelSelection: index === 0,
                  supportsModelProvider: index === 0,
                }),
              ],
            }),
          ),
          spellings: tierRows.map((row) => ({ spelling: row.entry, entry: row.entry })),
        },
        {
          listModels: async (runtime) =>
            runtime.entry === "codex"
              ? richCatalog
              : makeCatalog({ source: "cli_recipe", harnessId: runtime.entry }),
        },
      );
    }
    case "console-note-unsupported-binding": {
      const discovery = readyDiscovery(CODEX_RUNTIME);
      discovery.adaptations = [
        makeAdaptation("codex", {
          profileBindings: [
            makeBinding("codex", "agentic", {
              supportsModelSelection: false,
              supportsModelProvider: false,
            }),
          ],
        }),
      ];
      return fakeHub(discovery, {
        catalog: makeCatalog({ source: "codex_model_list", harnessId: "codex" }),
      });
    }
    case "inspector-session-models": {
      const discovery = readyDiscovery(CODEX_RUNTIME);
      discovery.adaptations = [
        makeAdaptation("codex", {
          catalogAvailable: false,
          catalogSource: null,
          catalogTier: "session_advertised",
          catalogReason: null,
        }),
      ];
      return fakeHub(discovery, {
        catalog: makeCatalog({
          providers: [
            makeProvider({
              id: "openai",
              models: [makeModel({ modelId: "gpt-default" })],
            }),
          ],
          source: "codex_model_list",
          harnessId: "codex",
          defaultProvider: "openai",
          defaultModel: "gpt-default",
        }),
        openSession: async () => ({
          turn: async () => ({ stop: { reason: "end_turn" }, usage: null }),
          advertisedModels: async () => [
            makeModel({ modelId: "adv-model-1" }),
            makeModel({ modelId: "adv-model-2" }),
          ],
          currentModel: async () => makeModel({ modelId: "adv-model-1" }),
          close: async () => RECLAIM_PROOF,
        }),
      });
    }
    default:
      return captureHub();
  }
}

const hub = createScenarioHub();

mount(App, { openHub: async () => hub });
