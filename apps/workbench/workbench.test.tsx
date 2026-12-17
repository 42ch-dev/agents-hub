import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import type {
  AgentsHub,
  CapabilityView,
  DiscoveryView,
  ModelCatalogView,
  ProbeView,
  ReclaimProofView,
  RuntimeView,
} from "agents-hub";
import {
  ADAPTATION_LEGEND_GROUPS,
  CATALOG_UNSUPPORTED_COPY,
  NOT_PROVIDED_DESTINATION,
  ZERO_COST_GUARD_COPY,
  adaptationControls,
  adaptationCopy,
  adaptationFor,
  bucketRows,
  capabilityPills,
  catalogDestinations,
  catalogReadonlyCopy,
  createStore,
  destinationDisplay,
  loopbackDefaults,
  probeMode,
  resolveSpelling,
  zeroCostBlock,
} from "./src/workbench";

async function launch() {
  const app = await open("./App.tsx", { width: 1280, height: 900, platform: "macos" });
  await app.waitFor("id:runtime-fixture-scripted", { timeout: 30_000 });
  return app;
}

async function tooltipTexts(app: App, selector: string): Promise<string[]> {
  await app.hover(selector);
  await app.wait(300);
  return app.texts();
}

const FIXTURE_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000001",
  entry: "fixture-scripted",
};
const CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000002",
  entry: "codex",
};
const OMP_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000003",
  entry: "omp",
};

const PARTIAL_CAPABILITIES: CapabilityView = {
  streaming: true,
  cancel: true,
  zeroToolSeal: true,
  destinationAttestation: true,
  permissionPolicy: false,
  mcpInjection: false,
  resume: false,
};
const READY_CAPABILITIES: CapabilityView = { ...PARTIAL_CAPABILITIES, permissionPolicy: true };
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

type FakeHubOptions = {
  capabilities?: CapabilityView;
  catalog?: ModelCatalogView;
  probe?: () => Promise<ProbeView>;
  openSession?: () => Promise<{ close: () => Promise<ReclaimProofView> }>;
};

function fakeHub(discovery: DiscoveryView, options: FakeHubOptions = {}): AgentsHub {
  const hub = {
    discover: async () => discovery,
    capabilities: () => options.capabilities ?? READY_CAPABILITIES,
    listModels: async () => options.catalog ?? EMPTY_CATALOG,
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

async function settle(turns = 8) {
  for (let index = 0; index < turns; index += 1) await Promise.resolve();
}

test("auto-discovery renders compact single-row legend and tooltip copy", async () => {
  const app = await launch();
  const texts = app.texts();
  for (const bucket of ["runtimes", "detected", "notInstalled", "untrusted", "probeFailed"]) {
    expect(texts).toContain(bucket);
  }
  expect(texts).toContain("fixture-scripted");
  expect(texts.some((text) => /^rt_[0-9a-f]{8}…$/.test(text))).toBe(true);
  expect(texts.some((text) => /^rt_[0-9a-f]{32}$/.test(text))).toBe(false);
  expect(app.enabled("id:runtime-fixture-scripted")).toBe(false);
  expect(texts.some((text) => text.startsWith("Loopback helper defaults:"))).toBe(false);

  expect(app.shows("id:adaptation-legend")).toBe(true);
  expect(app.layout("id:adaptation-legend")!.height).toBeLessThan(100);
  expect(app.shows("id:mode-hint")).toBe(true);
  expect(app.shows("id:policy-hint")).toBe(true);
  expect(app.shows("id:loopback-helper-defaults")).toBe(false);
  expect(texts.some((text) => text.includes("nsh-core 0.10 refuses JS permission callbacks on real drivers (UNSUPPORTED)"))).toBe(false);
  expect(texts.some((text) => text.includes("No-policy agentic turns still run with DenyAll."))).toBe(false);
  expect(texts.some((text) => text.startsWith("Real discovered runtimes only."))).toBe(false);

  const legendTags = ["ready", "partial", "unadapted", "detection_only", "model_server", "probe_failed"];
  for (const tag of ["Ready", "Partial", "Unadapted", "Detection-only", "Model server", "Probe failed"]) {
    expect(texts).toContain(tag);
  }
  const legendTop = app.layout("id:legend-tag-ready")!.y;
  for (const status of legendTags) {
    expect(app.shows(`id:legend-tag-${status}`)).toBe(true);
    expect(app.count(`id:legend-tag-${status}`)).toBe(1);
    expect(app.shows(`id:legend-hint-${status}`)).toBe(true);
    expect(Math.abs(app.layout(`id:legend-tag-${status}`)!.y - legendTop) <= 1).toBe(true);
  }
  expect(texts).toContain("No-policy agentic turns are available. nsh-core 0.10 cannot route JS permission callbacks on real drivers; sessions run with DenyAll.");
  expect(app.accessibility("id:selected-adaptation")?.name).toBe("Partial");
  for (const copy of [
    "Fully adapted: every declared capability is available, including JS permission callbacks.",
    "Not installed on this host.",
    "No headless driver is registered for this runtime in this build.",
    "Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.",
    "Detection-only: the CLI exposes no headless protocol, so no session or model catalog is available.",
    "Model server: this entry serves models and is not an agent runtime.",
    "The runtime file failed trust checks.",
    "Probe failed: capabilities are unconfirmed. Probe again.",
  ]) {
    expect(texts).not.toContain(copy);
  }

  const readyTip = await tooltipTexts(app, "id:legend-tooltip-ready");
  expect(readyTip).toContain("Fully adapted: every declared capability is available, including JS permission callbacks.");
  const partialTip = await tooltipTexts(app, "id:legend-tooltip-partial");
  expect(partialTip).toContain("No-policy agentic turns are available. nsh-core 0.10 cannot route JS permission callbacks on real drivers; sessions run with DenyAll.");
  const unadaptedTip = await tooltipTexts(app, "id:legend-tooltip-unadapted");
  expect(unadaptedTip).toContain("not_installed: Not installed on this host.");
  expect(unadaptedTip).toContain("driver_not_registered: No headless driver is registered for this runtime in this build.");
  expect(unadaptedTip).toContain("no_headless_transport: Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.");
  const detectionTip = await tooltipTexts(app, "id:legend-tooltip-detection_only");
  expect(detectionTip).toContain("Detection-only: the CLI exposes no headless protocol, so no session or model catalog is available.");
  const modelServerTip = await tooltipTexts(app, "id:legend-tooltip-model_server");
  expect(modelServerTip).toContain("Model server: this entry serves models and is not an agent runtime.");
  const probeTip = await tooltipTexts(app, "id:legend-tooltip-probe_failed");
  expect(probeTip).toContain("untrusted_file: The runtime file failed trust checks.");
  expect(probeTip).toContain("discovery_probe_failed: Probe failed: capabilities are unconfirmed. Probe again.");

  const modeTip = await tooltipTexts(app, "id:mode-hint");
  expect(modeTip).toContain("Real discovered runtimes only. PureReasoning needs consent; agentic uses the runtime's own policy.");
  expect(modeTip.some((text) => text.includes("Loopback helper defaults: http://127.0.0.1:43117/v1 · model synthetic-model · start with: bun scripts/loopback-server.ts"))).toBe(true);
  const policyTip = await tooltipTexts(app, "id:policy-hint");
  expect(policyTip.some((text) => text.includes("nsh-core 0.10 refuses JS permission callbacks on real drivers (UNSUPPORTED)"))).toBe(true);
  expect(policyTip.some((text) => text.includes("No-policy agentic turns still run with DenyAll."))).toBe(true);

  expect(app.shows("id:adaptation-fixture-scripted")).toBe(true);
  expect(app.shows("id:adaptation-vela")).toBe(true);
  expect(app.shows("id:adaptation-crush")).toBe(true);
  expect(app.shows("id:adaptation-ollama")).toBe(true);

  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:cap-permissionPolicy");
  expect(app.shows("id:selected-adaptation")).toBe(true);
  expect(app.accessibility("id:selected-adaptation")?.name).toBe("Ready");
  expect(app.texts()).toContain("Fully adapted: every declared capability is available, including JS permission callbacks.");
  expect(app.shows("id:loopback-helper-defaults")).toBe(true);
  expect(app.texts().some((text) => text.includes("Loopback helper defaults: http://127.0.0.1:43117/v1 · model synthetic-model · start with: bun scripts/loopback-server.ts"))).toBe(true);
  expect(app.enabled("id:policy-allowOnce")).toBe(true);
  expect(app.enabled("id:policy-none")).toBe(true);
  const loopbackTexts = app.texts();
  for (const pill of [
    "pureReasoning ✓",
    "agentic ✓",
    "streaming ✓",
    "cancel ✓",
    "zeroToolSeal ✓",
    "destinationAttestation ✓",
    "permissionPolicy ✓",
    "mcpInjection ✗",
    "resume ✗",
  ]) {
    expect(loopbackTexts).toContain(pill);
  }

  await app.press("id:probe-button");
  await app.waitFor("id:probe-result", { timeout: 15_000 });
  const probeTexts = app.texts();
  expect(probeTexts).toContain("ProbeView");
  expect(probeTexts).toContain("driver: acp");
  expect(probeTexts.some((text) => text.startsWith("handshake: "))).toBe(true);
});

test("fixture-scripted permission policy decides allowOnce and denyAll with full reclaim proof", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.press("id:policy-allowOnce");
  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("stop.reason: end_turn");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
  let texts = app.texts();
  for (const value of ["ReclaimProofView", "shutdown", "reclaimed", "skipped", "gone", "not_requested", "false"]) {
    expect(texts).toContain(value);
  }
  expect(texts).toContain("survivors");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

  await app.press("id:policy-denyAll");
  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  texts = app.texts();
  expect(texts).toContain("stop.reason: cancelled");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
  expect(app.texts()).toContain("reclaimed");
});

test("cancel button stops an active fixture turn", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.fake("agents-hub", "script", ["hang"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitUntil(() => app.enabled("id:cancel-button"), { timeout: 5_000 });
  await app.press("id:cancel-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("stop.reason: cancelled");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
});

test("streaming frames, pure_reasoning refusal cards and probe refusal render structured views", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.press("id:profile-pure_reasoning");
  expect(app.value("id:consent-provider")).toBe("fixture");
  expect(app.value("id:consent-modelId")).toBe("fixture-model");
  expect(app.value("id:consent-api")).toBe("fixture");
  expect(app.value("id:consent-baseUrl")).toBe("https://fixture.invalid");

  await app.fake("agents-hub", "script", ["structured-events"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  const texts = app.texts();
  expect(texts).toContain("stop.reason: end_turn");
  for (const kind of ["thought", "status", "tool_call", "tool_call_update", "text"]) {
    expect(texts).toContain(kind);
  }
  expect(texts).toContain("#8");
  expect(app.count("id:frame-row")).toBe(8);
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

  await app.fake("agents-hub", "script", ["attest state"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-refusal", { timeout: 15_000 });
  const refusalTexts = app.texts();
  expect(refusalTexts).toContain("PRELUDE_STATE_MISSING");
  expect(refusalTexts).toContain("Turn refused");
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

});

test("adaptation controls and agentic pill stay separated from permissionPolicy", () => {
  const pills = capabilityPills({
    streaming: true,
    cancel: true,
    zeroToolSeal: true,
    destinationAttestation: true,
    permissionPolicy: false,
    mcpInjection: false,
    resume: false,
  });
  expect(pills.find((pill) => pill.key === "agentic")?.on).toBe(true);
  expect(pills.find((pill) => pill.key === "permissionPolicy")?.on).toBe(false);

  expect(adaptationControls("ready").probe).toBe(true);
  expect(adaptationControls("ready").session).toBe(true);
  expect(adaptationControls("ready").policyCallbacks).toBe(true);

  expect(adaptationControls("partial").probe).toBe(true);
  expect(adaptationControls("partial").session).toBe(true);
  expect(adaptationControls("partial").policyCallbacks).toBe(false);

  expect(adaptationControls("probe_failed").probe).toBe(true);
  expect(adaptationControls("probe_failed").session).toBe(false);
  expect(adaptationControls("probe_failed").policyCallbacks).toBe(false);

  for (const status of ["unadapted", "detection_only", "model_server"]) {
    expect(adaptationControls(status).probe).toBe(false);
    expect(adaptationControls(status).session).toBe(false);
    expect(adaptationControls(status).policyCallbacks).toBe(false);
  }
  expect(adaptationControls(null).session).toBe(false);

  expect(adaptationCopy("unadapted", "not_installed")).toBe("Not installed on this host.");
  expect(adaptationCopy("unadapted", "driver_not_registered")).toBe(
    "No headless driver is registered for this runtime in this build.",
  );
  expect(adaptationCopy("unadapted", "no_headless_transport")).toBe(
    "Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.",
  );
  expect(adaptationCopy("probe_failed", "untrusted_file")).toBe("The runtime file failed trust checks.");
  expect(adaptationCopy("probe_failed", "discovery_probe_failed")).toBe(
    "Probe failed: capabilities are unconfirmed. Probe again.",
  );
});

test("adaptation legend groups keep every reason copy intact", () => {
  const expected = [
    { status: "ready", reason: "none", copy: "Fully adapted: every declared capability is available, including JS permission callbacks." },
    {
      status: "partial",
      reason: "js_permission_callbacks_unsupported",
      copy: "No-policy agentic turns are available. nsh-core 0.10 cannot route JS permission callbacks on real drivers; sessions run with DenyAll.",
    },
    { status: "unadapted", reason: "not_installed", copy: "Not installed on this host." },
    {
      status: "unadapted",
      reason: "driver_not_registered",
      copy: "No headless driver is registered for this runtime in this build.",
    },
    {
      status: "unadapted",
      reason: "no_headless_transport",
      copy: "Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.",
    },
    {
      status: "detection_only",
      reason: "no_headless_transport",
      copy: "Detection-only: the CLI exposes no headless protocol, so no session or model catalog is available.",
    },
    { status: "model_server", reason: "model_server", copy: "Model server: this entry serves models and is not an agent runtime." },
    { status: "probe_failed", reason: "untrusted_file", copy: "The runtime file failed trust checks." },
    {
      status: "probe_failed",
      reason: "discovery_probe_failed",
      copy: "Probe failed: capabilities are unconfirmed. Probe again.",
    },
  ] as const;
  expect(Object.keys(ADAPTATION_LEGEND_GROUPS).length).toBe(6);
  for (const row of expected) {
    const group = ADAPTATION_LEGEND_GROUPS[row.status].find((item) => item.reason === row.reason);
    expect(group?.copy).toBe(row.copy);
    expect(group?.copy).toBe(adaptationCopy(row.status, row.reason));
  }
});

test("model catalog populates from hub.listModels with Refresh and gated Customize", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-source", { timeout: 15_000 });
  expect(app.texts()).toContain("source: fixture");
  expect(app.value("id:consent-provider")).toBe("fixture");
  expect(app.value("id:consent-modelId")).toBe("fixture-model");
  expect(app.value("id:consent-api")).toBe("fixture");
  expect(app.value("id:consent-baseUrl")).toBe("https://fixture.invalid");
  expect(app.texts()).toContain("Read-only: fixture_managed_destination");
  expect(app.enabled("id:catalog-customize")).toBe(false);
  expect(app.enabled("id:consent-provider")).toBe(false);
  expect(app.enabled("id:consent-modelId")).toBe(false);
  expect(app.enabled("id:consent-api")).toBe(false);
  expect(app.enabled("id:consent-baseUrl")).toBe(false);

  await app.fake("agents-hub", "script", ["catalog customizable"]);
  await app.press("id:catalog-refresh");
  await app.waitUntil(() => app.enabled("id:catalog-customize"), { timeout: 15_000 });
  expect(app.texts()).not.toContain("Read-only: fixture_managed_destination");
  expect(app.enabled("id:consent-provider")).toBe(false);

  await app.press("id:catalog-customize");
  expect(app.enabled("id:consent-provider")).toBe(true);
  expect(app.enabled("id:consent-modelId")).toBe(true);
  expect(app.enabled("id:consent-api")).toBe(true);
  expect(app.enabled("id:consent-baseUrl")).toBe(true);
  await app.clear("id:consent-modelId");
  await app.type("id:consent-modelId", "override-model");
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "http://127.0.0.1:49999/v1");
  expect(app.value("id:consent-modelId")).toBe("override-model");
  expect(app.value("id:consent-baseUrl")).toBe("http://127.0.0.1:49999/v1");

  await app.press("id:catalog-refresh");
  await app.waitUntil(
    () =>
      app.enabled("id:catalog-customize") &&
      !app.enabled("id:consent-modelId") &&
      app.value("id:consent-modelId") === "fixture-model",
    { timeout: 15_000 },
  );
  expect(app.value("id:consent-baseUrl")).toBe("https://fixture.invalid");
});

test("unsupported model catalog shows explicit reason and disables Customize without changing pills", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-source", { timeout: 15_000 });
  expect(app.texts()).toContain("agentic ✓");
  expect(app.texts()).toContain("permissionPolicy ✓");

  await app.fake("agents-hub", "script", ["catalog unsupported"]);
  await app.press("id:catalog-refresh");
  await app.waitFor("id:catalog-unsupported", { timeout: 15_000 });
  const texts = app.texts();
  expect(texts).toContain(CATALOG_UNSUPPORTED_COPY);
  expect(texts).toContain("agentic ✓");
  expect(texts).toContain("permissionPolicy ✓");
  expect(app.enabled("id:catalog-customize")).toBe(false);
  expect(app.enabled("id:consent-provider")).toBe(false);
  expect(app.shows("id:catalog-source")).toBe(false);
});

test("loopback defaults and fixture-scripted flow stay zero-cost with read-only catalog", async () => {
  expect(loopbackDefaults()).toEqual({
    provider: "loopback",
    modelId: "synthetic-model",
    api: "openai-completions",
    baseUrl: "http://127.0.0.1:43117/v1",
  });
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-model-fixture-fixture-model", { timeout: 15_000 });
  expect(app.value("id:consent-provider")).toBe("fixture");
  expect(app.value("id:consent-modelId")).toBe("fixture-model");
  expect(app.texts()).toContain("Read-only: fixture_managed_destination");
  expect(app.enabled("id:consent-provider")).toBe(false);
  expect(app.enabled("id:catalog-customize")).toBe(false);

  await app.press("id:profile-pure_reasoning");
  await app.fake("agents-hub", "script", ["structured-events"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("stop.reason: end_turn");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
});

test("catalog destinations and readonly copy follow the pinned contract", () => {
  const destinations = catalogDestinations({
    providers: [
      {
        id: "alpha",
        models: [
          { modelId: "org/model-a", api: "openai-completions", baseUrl: "https://a.invalid/v1" },
          { modelId: "model-b", api: null, baseUrl: null },
        ],
      },
    ],
    source: "fixture",
    customizable: true,
    readonlyReason: null,
  });
  expect(destinations.length).toBe(2);
  expect(destinations[0].destination).toEqual({
    provider: "alpha",
    modelId: "org/model-a",
    api: "openai-completions",
    baseUrl: "https://a.invalid/v1",
  });
  expect(destinations[1].destination).toEqual({
    provider: "alpha",
    modelId: "model-b",
    api: "",
    baseUrl: "",
  });
  expect(catalogReadonlyCopy("fixture_managed_destination")).toBe("Read-only: fixture_managed_destination");
  expect(catalogReadonlyCopy("runtime_managed_destination")).toBe("Read-only: runtime_managed_destination");
  expect(destinationDisplay("", false)).toBe(NOT_PROVIDED_DESTINATION);
  expect(destinationDisplay("", true)).toBe("");
  expect(destinationDisplay("https://a.invalid/v1", false)).toBe("https://a.invalid/v1");
});

test("bucket aliases resolve through spellings without reordering", () => {
  const discovery = {
    runtimes: [],
    notInstalled: ["claude-code", "vela"],
    probeFailed: [],
    untrusted: [],
    detected: [],
    adaptations: [
      { entry: "claude", status: "unadapted", reason: "not_installed" },
      { entry: "vela", status: "unadapted", reason: "no_headless_transport" },
    ],
    spellings: [
      { spelling: "claude", entry: "claude" },
      { spelling: "claude-code", entry: "claude" },
      { spelling: "vela", entry: "vela" },
    ],
  };
  expect(resolveSpelling(discovery, "claude-code")).toBe("claude");
  expect(resolveSpelling(discovery, "unknown")).toBe("unknown");
  expect(adaptationFor(discovery, "claude-code")).toEqual({
    entry: "claude",
    status: "unadapted",
    reason: "not_installed",
  });
  const rows = bucketRows(discovery, "notInstalled");
  expect(rows.map((row) => row.spelling)).toEqual(["claude-code", "vela"]);
  expect(rows[0].entry).toBe("claude");
  expect(rows[0].adaptation?.reason).toBe("not_installed");
  expect(rows[1].adaptation?.reason).toBe("no_headless_transport");
});

test("zero-cost blocking matrix and probe retry mode", () => {
  const local = loopbackDefaults();
  const remote = { ...local, baseUrl: "https://api.example.com/v1" };
  expect(zeroCostBlock("real", "codex", "agentic", remote)).toBeNull();
  expect(zeroCostBlock("loopback", "fixture-scripted", "agentic", remote)).toBeNull();
  expect(zeroCostBlock("loopback", "omp", "pure_reasoning", local)).toBeNull();
  expect(zeroCostBlock("loopback", "omp", "agentic", local)).toBe(ZERO_COST_GUARD_COPY);
  expect(zeroCostBlock("loopback", "omp", "pure_reasoning", remote)).toBe(ZERO_COST_GUARD_COPY);
  expect(zeroCostBlock("loopback", "codex", "agentic", local)).toBe(ZERO_COST_GUARD_COPY);
  expect(zeroCostBlock("loopback", null, "agentic", local)).toBe(ZERO_COST_GUARD_COPY);
  expect(probeMode("probe_failed", false)).toBe("retry");
  expect(probeMode("probe_failed", true)).toBe("probe");
  expect(probeMode("partial", true)).toBe("probe");
  expect(probeMode("partial", false)).toBe("disabled");
  expect(probeMode("unadapted", false)).toBe("disabled");
  expect(probeMode("ready", false)).toBe("disabled");
});

test("zero-cost mode clears real selection and only keeps fixture or local omp", async () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, FIXTURE_RUNTIME, OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    untrusted: [],
    detected: [],
    adaptations: [
      { entry: "codex", status: "partial", reason: "js_permission_callbacks_unsupported" },
      { entry: "fixture-scripted", status: "ready", reason: "none" },
      { entry: "omp", status: "partial", reason: "js_permission_callbacks_unsupported" },
    ],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "omp", entry: "omp" },
    ],
  };
  const session = { close: async () => RECLAIM_PROOF };
  const store = createStore(async () =>
    fakeHub(discovery, { capabilities: PARTIAL_CAPABILITIES, openSession: async () => session }),
  );
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("codex");

  store.chooseMode("loopback");
  await settle();
  expect(store.mode()).toBe("loopback");
  expect(store.selected()?.entry).toBe("fixture-scripted");
  expect(store.effectiveConsent()).toEqual({
    provider: "fixture",
    modelId: "fixture-model",
    api: "fixture",
    baseUrl: "https://fixture.invalid",
  });
  expect(adaptationControls("ready").session).toBe(true);
  expect(zeroCostBlock("loopback", "fixture-scripted", "agentic", store.effectiveConsent())).toBe(null);

  store.selectRuntime(CODEX_RUNTIME, "loopback");
  await store.openSession();
  expect(store.sessionOpen()).toBe(false);
  expect(store.openRefusal()?.message).toBe(ZERO_COST_GUARD_COPY);

  store.selectRuntime(OMP_RUNTIME, "loopback");
  await settle();
  expect(store.effectiveConsent().baseUrl).toBe("http://127.0.0.1:43117/v1");
  expect(store.profile()).toBe("pure_reasoning");
  expect(adaptationControls("partial").policyCallbacks).toBe(false);
  expect(zeroCostBlock("loopback", "omp", store.profile(), store.effectiveConsent())).toBe(null);
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  store.dispose();
});

test("partial runtime keeps no-policy agentic controls and surfaces probe refusal", async () => {
  const discovery: DiscoveryView = {
    runtimes: [OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    untrusted: [],
    detected: [],
    adaptations: [
      { entry: "omp", status: "partial", reason: "js_permission_callbacks_unsupported" },
    ],
    spellings: [{ spelling: "omp", entry: "omp" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      capabilities: PARTIAL_CAPABILITIES,
      probe: async () => {
        throw { code: "CONSENT_MISSING", message: "consent missing" };
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("omp");
  const pills = capabilityPills(store.capabilities()!);
  expect(pills.find((pill) => pill.key === "agentic")?.on).toBe(true);
  expect(pills.find((pill) => pill.key === "permissionPolicy")?.on).toBe(false);
  expect(adaptationFor(store.discovery(), "omp")?.status).toBe("partial");
  expect(adaptationControls("partial")).toEqual({ probe: true, session: true, policyCallbacks: false });
  expect(adaptationCopy("partial", "js_permission_callbacks_unsupported")).toBe(
    "No-policy agentic turns are available. nsh-core 0.10 cannot route JS permission callbacks on real drivers; sessions run with DenyAll.",
  );
  expect(store.policyChoice()).toBe("none");
  await store.runProbe();
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()?.code).toBe("CONSENT_MISSING");
  expect(store.probing()).toBe(false);
  store.dispose();
});

test("customize drafts revert on toggle-off and rejected refresh", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-source", { timeout: 15_000 });
  await app.fake("agents-hub", "script", ["catalog customizable"]);
  await app.press("id:catalog-refresh");
  await app.waitUntil(() => app.enabled("id:catalog-customize"), { timeout: 15_000 });
  await app.press("id:catalog-customize");
  await app.clear("id:consent-modelId");
  await app.type("id:consent-modelId", "draft-model");
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "http://127.0.0.1:49999/v1");
  expect(app.value("id:consent-modelId")).toBe("draft-model");

  await app.press("id:catalog-customize");
  expect(app.value("id:consent-modelId")).toBe("fixture-model");
  expect(app.value("id:consent-baseUrl")).toBe("https://fixture.invalid");
  expect(app.enabled("id:consent-modelId")).toBe(false);

  await app.press("id:catalog-customize");
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "https://override.invalid/v1");
  expect(app.value("id:consent-baseUrl")).toBe("https://override.invalid/v1");
  await app.fake("agents-hub", "script", ["catalog unsupported"]);
  await app.press("id:catalog-refresh");
  await app.waitFor("id:catalog-unsupported", { timeout: 15_000 });
  expect(app.value("id:consent-modelId")).toBe("fixture-model");
  expect(app.value("id:consent-baseUrl")).toBe("https://fixture.invalid");
  expect(app.enabled("id:catalog-customize")).toBe(false);
  expect(app.enabled("id:consent-baseUrl")).toBe(false);
});

test("null catalog fields display not provided and loopback preset stays concrete", async () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, FIXTURE_RUNTIME, OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    untrusted: [],
    detected: [],
    adaptations: [
      { entry: "codex", status: "partial", reason: "js_permission_callbacks_unsupported" },
      { entry: "fixture-scripted", status: "ready", reason: "none" },
      { entry: "omp", status: "partial", reason: "js_permission_callbacks_unsupported" },
    ],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "omp", entry: "omp" },
    ],
  };
  const catalog: ModelCatalogView = {
    providers: [{ id: "codex", models: [{ modelId: "gpt-5", api: null, baseUrl: null }] }],
    source: "codex_model_list",
    customizable: false,
    readonlyReason: "runtime_managed_destination",
  };
  const store = createStore(async () =>
    fakeHub(discovery, { capabilities: PARTIAL_CAPABILITIES, catalog }),
  );
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("codex");
  expect(store.catalog()?.readonlyReason).toBe("runtime_managed_destination");
  const destination = store.effectiveConsent();
  expect(destination.api).toBe("");
  expect(destination.baseUrl).toBe("");
  expect(destinationDisplay(destination.api, false)).toBe(NOT_PROVIDED_DESTINATION);
  expect(destinationDisplay(destination.baseUrl, false)).toBe(NOT_PROVIDED_DESTINATION);
  expect(destination.baseUrl).not.toContain("127.0.0.1");

  store.chooseMode("loopback");
  await settle();
  store.selectRuntime(OMP_RUNTIME, "loopback");
  await settle();
  expect(store.effectiveConsent().baseUrl).toBe("http://127.0.0.1:43117/v1");
  expect(store.effectiveConsent().api).toBe("openai-completions");
  expect(store.profile()).toBe("pure_reasoning");
  store.dispose();
});

test("bucket rows enter inspection state without a runtime handle", async () => {
  const discovery: DiscoveryView = {
    runtimes: [FIXTURE_RUNTIME],
    notInstalled: ["vela"],
    probeFailed: [],
    untrusted: [],
    detected: ["ollama"],
    adaptations: [
      { entry: "fixture-scripted", status: "ready", reason: "none" },
      { entry: "vela", status: "unadapted", reason: "no_headless_transport" },
      { entry: "ollama", status: "model_server", reason: "model_server" },
    ],
    spellings: [
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "vela", entry: "vela" },
      { spelling: "ollama", entry: "ollama" },
    ],
  };
  const store = createStore(async () => fakeHub(discovery));
  await store.discover();
  await settle();

  store.selectInspection("vela");
  expect(store.selected()).toEqual({ entry: "vela", spelling: "vela", handle: null });
  expect(store.selectedRuntime()).toBe(null);
  expect(store.capabilities()).toBe(null);
  expect(store.catalog()).toBe(null);
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  expect(adaptationFor(store.discovery(), "vela")).toEqual({
    entry: "vela",
    status: "unadapted",
    reason: "no_headless_transport",
  });
  expect(adaptationCopy("unadapted", "no_headless_transport")).toBe(
    "Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.",
  );
  expect(adaptationControls("unadapted")).toEqual({
    probe: false,
    session: false,
    policyCallbacks: false,
  });

  store.selectInspection("ollama");
  expect(store.selected()).toEqual({ entry: "ollama", spelling: "ollama", handle: null });
  expect(store.selectedRuntime()).toBe(null);
  expect(store.capabilities()).toBe(null);
  expect(store.catalog()).toBe(null);
  expect(adaptationFor(store.discovery(), "ollama")).toEqual({
    entry: "ollama",
    status: "model_server",
    reason: "model_server",
  });
  expect(adaptationCopy("model_server", "model_server")).toBe(
    "Model server: this entry serves models and is not an agent runtime.",
  );
  expect(adaptationControls("model_server")).toEqual({
    probe: false,
    session: false,
    policyCallbacks: false,
  });
  store.dispose();
});

test("stale probe completions cannot repopulate inspection selection", async () => {
  const runtime = { handle: "rt_0123456789abcdef0123456789abcdef", entry: "omp" };
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: ["vela"],
    untrusted: [],
    detected: ["ollama"],
    adaptations: [
      { entry: "omp", status: "ready", reason: "" },
      { entry: "ollama", status: "detection_only", reason: "no_headless_transport" },
      { entry: "vela", status: "probe_failed", reason: "discovery_probe_failed" },
    ],
    spellings: [
      { spelling: "omp", entry: "omp" },
      { spelling: "ollama", entry: "ollama" },
      { spelling: "vela", entry: "vela" },
    ],
  };
  const capabilities = {
    streaming: true,
    cancel: true,
    zeroToolSeal: true,
    destinationAttestation: true,
    permissionPolicy: true,
    mcpInjection: false,
    resume: false,
  };
  const pending: { resolve: (value: ProbeView) => void; reject: (reason: unknown) => void }[] = [];
  let probeCalls = 0;
  let discoverCalls = 0;
  const hub = {
    discover: async () => {
      discoverCalls += 1;
      return discovery;
    },
    capabilities: () => capabilities,
    listModels: async () => ({
      providers: [],
      source: "fixture",
      customizable: false,
      readonlyReason: "runtime_managed_destination",
    }),
    probe: () => {
      probeCalls += 1;
      return new Promise<ProbeView>((resolve, reject) => {
        pending.push({ resolve, reject });
      });
    },
    close: async () => undefined,
  } as unknown as AgentsHub;
  const store = createStore(async () => hub);
  await store.discover();
  expect(store.selectedRuntime()?.handle).toBe(runtime.handle);

  const successRun = store.runProbe();
  expect(store.probing()).toBe(true);
  expect(pending.length).toBe(1);
  store.selectInspection("ollama");
  expect(store.selection()?.handle).toBe(null);
  expect(store.probing()).toBe(false);
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  const probeView: ProbeView = {
    runtime,
    driver: "acp",
    negotiated: capabilities,
    handshakeMs: 1,
  };
  pending[0].resolve(probeView);
  await successRun;
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  expect(store.probing()).toBe(false);

  store.selectRuntime(runtime, "real");
  const rejectionRun = store.runProbe();
  expect(store.probing()).toBe(true);
  expect(pending.length).toBe(2);
  store.selectInspection("ollama");
  pending[1].reject(new Error("stale probe refusal"));
  await rejectionRun;
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  expect(store.probing()).toBe(false);

  store.selectRuntime(runtime, "real");
  const staleRun = store.runProbe();
  expect(pending.length).toBe(3);
  store.selectInspection("ollama");
  store.selectRuntime(runtime, "real");
  const currentRun = store.runProbe();
  expect(pending.length).toBe(4);
  pending[2].resolve(probeView);
  await staleRun;
  expect(store.probing()).toBe(true);
  expect(store.probe()).toBe(null);
  pending[3].resolve(probeView);
  await currentRun;
  expect(store.probing()).toBe(false);
  expect(store.probe()?.runtime.handle).toBe(runtime.handle);

  store.selectInspection("vela");
  expect(store.selection()?.handle).toBe(null);
  expect(store.probing()).toBe(false);
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  const status = adaptationFor(store.discovery(), "vela")?.status ?? null;
  expect(probeMode(status, store.selectedRuntime() !== null)).toBe("retry");
  const probesBefore = probeCalls;
  const discoversBefore = discoverCalls;
  await store.runProbe();
  expect(discoverCalls).toBe(discoversBefore + 1);
  expect(probeCalls).toBe(probesBefore);
  store.dispose();
});

test("alias spelling inspection selects the mapped adaptation tag", async () => {
  const discovery: DiscoveryView = {
    runtimes: [FIXTURE_RUNTIME],
    notInstalled: ["claude-code"],
    probeFailed: [],
    untrusted: [],
    detected: [],
    adaptations: [
      { entry: "fixture-scripted", status: "ready", reason: "none" },
      { entry: "claude", status: "unadapted", reason: "not_installed" },
    ],
    spellings: [
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "claude", entry: "claude" },
      { spelling: "claude-code", entry: "claude" },
    ],
  };
  const store = createStore(async () => fakeHub(discovery));
  await store.discover();
  await settle();
  store.selectInspection("claude-code");
  expect(store.selected()).toEqual({ entry: "claude", spelling: "claude-code", handle: null });
  expect(store.selectedRuntime()).toBe(null);
  expect(adaptationFor(store.discovery(), "claude-code")).toEqual({
    entry: "claude",
    status: "unadapted",
    reason: "not_installed",
  });
  expect(adaptationCopy("unadapted", "not_installed")).toBe("Not installed on this host.");
  expect(adaptationControls("unadapted")).toEqual({
    probe: false,
    session: false,
    policyCallbacks: false,
  });
  store.dispose();
});

test("refused session close keeps the session open and retry succeeds", async () => {
  const discovery: DiscoveryView = {
    runtimes: [FIXTURE_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    untrusted: [],
    detected: [],
    adaptations: [{ entry: "fixture-scripted", status: "ready", reason: "none" }],
    spellings: [{ spelling: "fixture-scripted", entry: "fixture-scripted" }],
  };
  let closeAttempts = 0;
  const session = {
    close: async () => {
      closeAttempts += 1;
      if (closeAttempts === 1) {
        throw { code: "RECLAIM_UNVERIFIED", message: "reclaim could not be proven" };
      }
      return RECLAIM_PROOF;
    },
  };
  const store = createStore(async () =>
    fakeHub(discovery, { openSession: async () => session }),
  );
  await store.discover();
  await settle();
  store.chooseMode("loopback");
  await settle();
  expect(store.selected()?.entry).toBe("fixture-scripted");
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  expect(store.sessionInfo()?.entry).toBe("fixture-scripted");

  await store.closeSession();
  expect(closeAttempts).toBe(1);
  expect(store.closeRefusal()?.code).toBe("RECLAIM_UNVERIFIED");
  expect(store.closeRefusal()?.message).toBe("reclaim could not be proven");
  expect(store.sessionOpen()).toBe(true);
  expect(store.sessionInfo()?.entry).toBe("fixture-scripted");
  expect(store.closing()).toBe(false);
  expect(store.reclaim()).toBe(null);

  await store.closeSession();
  expect(closeAttempts).toBe(2);
  expect(store.sessionOpen()).toBe(false);
  expect(store.sessionInfo()).toBe(null);
  expect(store.closeRefusal()).toBe(null);
  expect(store.closing()).toBe(false);
  expect(store.reclaim()).toEqual(RECLAIM_PROOF);
  store.dispose();
});
