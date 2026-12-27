import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { setLocale, t } from "nsh/i18n";
import { AgentsHub } from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";
import enLocaleUrl from "./locales/en.yml?url";
import zhLocaleUrl from "./locales/zh-CN.yml?url";
import type {
  AdaptationView,
  ApprovalDecisionView,
  ApprovalRequestView,
  CapabilitySupportView,
  CapabilityView,
  CatalogReason,
  CatalogTier,
  ContentBlockView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ModelView,
  ProviderView,
  StructuredShotSupportView,
  ProbeView,
  ReclaimProofView,
  RuntimeView,
  SessionProfileView,
} from "agents-hub";
import {
  adaptationControls,
  adaptationFor,
  attentionRows,
  bindingForProfile,
  bindingsForProfile,
  bucketRows,
  canonicalBucketRows,
  canonicalRuntimeRows,
  capabilitySummary,
  capabilityTableRows,
  capabilityTasks,
  catalogDestinations,
  catalogProviderCount,
  createStore,
  defaultBindingIdForProfile,
  destinationDisplay,
  destinationInfoText,
  discoveryFailureForEntry,
  discoveryFailureReasonCopy,
  entryProfiles,
  filteredCatalogProviders,
  filterRowsByProfile,
  hostAuthLabel,
  inspectorProfile,
  loopbackDefaults,
  primaryProfile,
  probeMode,
  PROFILE_ORDER,
  resolveInspectorProfile,
  resolveSpelling,
  runtimeProfileGroups,
  taskReasonCategory,
  validateDestination,
  zeroCostBlock,
} from "./src/workbench";
import type { UserTaskRow } from "./src/workbench";
import {
  filteredCatalogProviderEntries,
  frameDetail,
  isBase64Data,
  validateAttachment,
} from "./src/helpers/format";
import type { WorkbenchRefusal } from "./src/helpers/format";
import {
  EMPTY_CATALOG,
  FIXTURE_RUNTIME,
  MIXED_PURE_SUPPORT,
  PARTIAL_STRUCTURED_SHOT_SUPPORT,
  READY_CAPABILITIES,
  READY_PURE_SUPPORT,
  READY_STRUCTURED_SHOT_SUPPORT,
  READY_SUPPORT,
  RECLAIM_PROOF,
  UNOBSERVED_PURE_SUPPORT,
  UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
  fakeHub,
  makeAdaptation,
  makeBinding,
  makeModel,
  makeProvider,
  profilesForEntry,
  readyDiscovery,
} from "./workbench.fakes";
import type { FakeSession } from "./workbench.fakes";

async function launch() {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "macos",
    host: { params: { devBackend: true } },
  });
  await app.waitFor("id:runtime-fixture-scripted", { timeout: 30_000 });
  return app;
}

async function launchHarness(scenario: string) {
  return open("./workbench.harness.tsx", {
    width: 1280,
    height: 900,
    platform: "macos",
    host: { params: { scenario } },
  });
}

function localeKeyPaths(source: string): string[] {
  const keys: string[] = [];
  const stack: { indent: number; key: string }[] = [];
  for (const line of source.split("\n")) {
    const match = /^(\s*)(?:"([^"]+)"|([A-Za-z0-9_-]+)):/.exec(line);
    if (!match) continue;
    const indent = match[1].length;
    const key = match[2] || match[3];
    if (!key) continue;
    while (stack.length > 0 && stack[stack.length - 1].indent >= indent) stack.pop();
    const path = [...stack.map((entry) => entry.key), key].join(".");
    if (key === "_version") continue;
    keys.push(path);
    stack.push({ indent, key });
  }
  return keys;
}

async function tooltipTexts(app: App, selector: string): Promise<string[]> {
  await app.hover(selector);
  await app.wait(300);
  return app.texts();
}

const CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000002",
  entry: "codex",
};
const OMP_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000003",
  entry: "omp",
};

const UNMANAGED_CAPABILITIES: CapabilityView = {
  streaming: true,
  cancel: true,
  permissionPolicy: false,
  mcpInjection: false,
  resume: false,
};

test("parseRefusal returns null for non-refusal unknowns", () => {
  const cyclic: Record<string, unknown> = {};
  cyclic.self = cyclic;
  const throwingGetter = {
    get code() {
      throw new Error("code getter failed");
    },
    message: "detail",
  };
  for (const value of [
    new Error("plain error"),
    new TypeError("plain type error"),
    null,
    undefined,
    {},
    { code: 1, message: "wrong code type" },
    { code: "UNKNOWN_RUNTIME" },
    { code: "UNKNOWN_RUNTIME", message: 1 },
    cyclic,
    throwingGetter,
  ]) {
    expect(AgentsHub.parseRefusal(value)).toBeNull();
  }
  expect(AgentsHub.parseRefusal({ code: "UNKNOWN_RUNTIME", message: "unknown runtime" })).toEqual({
    code: "UNKNOWN_RUNTIME",
    message: "unknown runtime",
    promptDispatched: false,
  });
});

const OMP_SUPPORT: CapabilitySupportView = {
  streaming: "supported",
  cancel: "supported",
  permissionPolicy: "not_implemented",
  mcpInjection: "not_implemented",
  resume: "not_implemented",
};
const UNMANAGED_SUPPORT: CapabilitySupportView = {
  ...READY_SUPPORT,
  permissionPolicy: "not_implemented",
};

type Deferred<T> = {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
};

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function settle(turns = 8) {
  for (let index = 0; index < turns; index += 1) await Promise.resolve();
}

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

test("auto-discovery renders legend, tooltip copy and probe flow", async () => {
  const app = await launch();
  const texts = app.texts();
  for (const label of ["Runtimes", "Not installed"]) {
    expect(texts).toContain(label);
  }
  expect(texts).not.toContain("untrusted");
  expect(texts).not.toContain("probeFailed");
  expect(texts).toContain("fixture-scripted");
  expect(texts.some((text) => /^rt_[0-9a-f]{8}…$/.test(text))).toBe(true);
  expect(texts.some((text) => /^rt_[0-9a-f]{32}$/.test(text))).toBe(false);
  expect(app.enabled("id:runtime-fixture-scripted")).toBe(false);
  expect(texts.some((text) => text.startsWith("Loopback helper defaults:"))).toBe(false);

  expect(app.shows("id:adaptation-legend")).toBe(true);
  expect(app.shows("id:mode-hint")).toBe(true);
  expect(app.shows("id:policy-hint")).toBe(true);
  expect(app.shows("id:profile-agentic")).toBe(true);
  expect(app.shows("id:profile-pure_reasoning")).toBe(true);
  expect(app.shows("id:profile-structured_shot")).toBe(true);
  expect(app.shows("id:loopback-helper-defaults")).toBe(false);

  const legendTags = ["ready", "unadapted", "probe_failed"];
  for (const tag of ["Ready", "Unadapted", "Probe failed"]) {
    expect(texts).toContain(tag);
  }
  for (const removed of ["Detection-only", "Model server", "Partial"]) {
    expect(texts).not.toContain(removed);
  }
  for (const status of legendTags) {
    expect(app.shows(`id:legend-tag-${status}`)).toBe(true);
    expect(app.count(`id:legend-tag-${status}`)).toBe(1);
    expect(app.shows(`id:legend-hint-${status}`)).toBe(true);
  }

  const readyTip = await tooltipTexts(app, "id:legend-tooltip-ready");
  expect(readyTip).toContain("Driver registered and runtime discovered; per-capability support is shown in the task list.");
  const unadaptedTip = await tooltipTexts(app, "id:legend-tooltip-unadapted");
  expect(unadaptedTip).toContain("not_installed: Not installed on this host.");
  expect(unadaptedTip).toContain("driver_not_registered: No headless driver is registered for this runtime in this build.");
  expect(unadaptedTip.some((text) => text.includes("no_headless_transport"))).toBe(false);
  const probeTip = await tooltipTexts(app, "id:legend-tooltip-probe_failed");
  expect(probeTip).toContain("untrusted_file: The runtime file failed trust checks.");
  expect(probeTip).toContain("discovery_probe_failed: Probe failed: capabilities are unconfirmed. Probe again.");

  const modeTip = await tooltipTexts(app, "id:mode-hint");
  expect(modeTip).toContain("Real discovered runtimes only. PureReasoning needs consent; agentic uses the selected permission mode.");
  expect(modeTip.some((text) => text.includes("Loopback helper defaults: http://127.0.0.1:43117/v1 · model synthetic-model · start with: bun scripts/loopback-server.ts"))).toBe(true);
  const policyTip = await tooltipTexts(app, "id:policy-hint");
  expect(policyTip.some((text) => text.includes("denyAll rejects every permission request the driver routes."))).toBe(true);

  expect(app.accessibility("id:bucket-notInstalled-toggle")?.expanded).toBe(false);
  expect(app.shows("id:adaptation-fixture-scripted")).toBe(true);
  await app.press("id:bucket-notInstalled-toggle");
  await app.waitUntil(
    () => app.accessibility("id:bucket-notInstalled-toggle")?.expanded === true,
    { timeout: 5_000 },
  );
  expect(app.shows("id:adaptation-hermes")).toBe(true);
  expect(app.shows("id:adaptation-devin")).toBe(true);
  expect(app.shows("id:adaptation-grok")).toBe(true);

  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:cap-permissionPolicy");
  expect(app.shows("id:selected-adaptation")).toBe(true);
  expect(app.accessibility("id:selected-adaptation")?.name).toBe("Ready");
  expect(app.texts()).toContain("Driver registered and runtime discovered; per-capability support is shown in the task list.");
  expect(app.shows("id:loopback-helper-defaults")).toBe(true);
  expect(app.texts().some((text) => text.includes("Loopback helper defaults: http://127.0.0.1:43117/v1 · model synthetic-model · start with: bun scripts/loopback-server.ts"))).toBe(true);
  expect(app.enabled("id:policy-allowAll")).toBe(true);
  expect(app.enabled("id:policy-none")).toBe(true);
  expect(app.enabled("id:policy-default")).toBe(true);
  expect(app.enabled("id:policy-denyAll")).toBe(true);
  expect(app.shows("id:inspector-host-auth-fixture-agentic")).toBe(true);
  expect(app.enabled("id:profile-agentic")).toBe(true);
  expect(app.enabled("id:profile-pure_reasoning")).toBe(true);
  expect(app.enabled("id:profile-structured_shot")).toBe(true);
  const loopbackTexts = app.texts();
  for (const label of [
    "Chat with streaming replies",
    "Stop a reply mid-way",
    "Permission mode: deny all / allow all",
    "Attach MCP tool servers",
    "Resume an earlier conversation",
  ]) {
    expect(loopbackTexts).toContain(label);
  }
  for (const hidden of [
    "Isolated no-tools reasoning",
    "Use tools in an agent session",
    "Keep isolated turns free of tools and history",
    "Verify the destination before each prompt",
    "Get a structured reply",
    "Finish within the time limit",
  ]) {
    expect(loopbackTexts).not.toContain(hidden);
  }
  for (const technicalId of [
    "streaming",
    "cancel",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]) {
    expect(loopbackTexts).not.toContain(technicalId);
  }
  expect(app.accessibility("id:cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:cap-reason-mcpInjection")?.name).toBe("Not implemented yet (planned)");
  expect(app.accessibility("id:cap-reason-resume")?.name).toBe("Not implemented yet (planned)");
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 5 capabilities",
  );

  await app.press("id:probe-button");
  await app.waitFor("id:probe-result", { timeout: 15_000 });
  const probeTexts = app.texts();
  expect(probeTexts).toContain("ProbeView");
  expect(probeTexts).toContain("driver: acp");
  expect(probeTexts.some((text) => text.startsWith("handshake: "))).toBe(true);
  expect(app.accessibility("id:probe-cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-mcpInjection")?.name).toBe(
    "Not implemented yet (planned)",
  );

  if (app.shows("id:runtime-omp")) {
    await app.press("id:runtime-omp");
    await app.waitUntil(
      () => app.shows("id:inspector-profile-badge-pure_reasoning"),
      { timeout: 15_000 },
    );
    expect(app.enabled("id:policy-allowAll")).toBe(false);
    expect(app.enabled("id:profile-agentic")).toBe(false);
    expect(app.enabled("id:profile-pure_reasoning")).toBe(true);
    expect(app.shows("id:inspector-profile-badge-agentic")).toBe(true);
    expect(app.shows("id:inspector-profile-badge-pure_reasoning")).toBe(true);
    await app.press("id:profile-filter-pure_reasoning");
    await app.waitFor("id:cap-reason-zeroToolSeal", { timeout: 15_000 });
    expect(app.accessibility("id:cap-reason-streaming")?.name).toBe("✓");
    expect(app.accessibility("id:cap-reason-zeroToolSeal")?.name).toBe("✓");
    expect(app.accessibility("id:cap-reason-destinationAttestation")?.name).toBe("✓");
    expect(app.accessibility("id:inspector-status")?.name).toBe(
      "Ready to chat · 3 of 3 capabilities",
    );
    expect(app.shows("id:cap-reason-agentic")).toBe(false);
    expect(app.shows("id:cap-reason-permissionPolicy")).toBe(false);
  }
});

test("omp switches Agentic and Pure Reasoning with host read-only catalog readable on both profiles", async () => {
  const app = await launchHarness("omp-probe");
  await app.waitFor("id:runtime-omp", { timeout: 30_000 });
  await app.waitFor("id:catalog-source", { timeout: 15_000 });

  // Default All filter shows omp primary Agentic without secondary sidebar badges; Inspector keeps profile badges.
  expect(app.shows("id:profile-group-agentic")).toBe(true);
  expect(app.shows("id:profile-badge-omp-pure_reasoning")).toBe(false);
  expect(app.shows("id:profile-badge-omp-structured_shot")).toBe(false);
  expect(app.shows("id:inspector-profile-badge-agentic")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-pure_reasoning")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-structured_shot")).toBe(true);
  expect(app.texts()).toContain("Host read-only catalog · source: omp_rpc_available_models");
  expect(app.accessibility("id:catalog-status")?.name).toBe("Ready");
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: agentic · profile: agentic · driver: acp",
  );
  expect(app.enabled("id:policy-allowAll")).toBe(true);

  // Switch Inspector filter to Pure Reasoning: binding switches to omp_rpc, host catalog stays readable, allowAll stays driven by Console profile (agentic).
  await app.press("id:profile-filter-pure_reasoning");
  await app.waitFor("id:cap-reason-zeroToolSeal", { timeout: 15_000 });
  expect(app.texts()).toContain("Ready to chat · 3 of 3 capabilities");
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: pure_reasoning · profile: pure_reasoning · driver: omp_rpc",
  );
  expect(app.texts()).toContain("Host read-only catalog · source: omp_rpc_available_models");
  expect(app.accessibility("id:catalog-status")?.name).toBe("Ready");
  expect(app.enabled("id:policy-allowAll")).toBe(true);
  for (const key of ["streaming", "zeroToolSeal", "destinationAttestation"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("✓");
  }
  for (const key of ["cancel", "permissionPolicy", "mcpInjection", "resume", "outputSchema", "deadline"]) {
    expect(app.shows(`id:cap-reason-${key}`)).toBe(false);
  }
  expect(app.texts()).not.toContain("Not possible with this runtime's protocol");

  // Probe captures the probed profile (pure_reasoning) and keeps it even after profileFilter changes.
  await app.press("id:probe-button");
  await app.waitFor("id:probe-result", { timeout: 15_000 });
  expect(app.accessibility("id:probe-profile")?.name).toBe("profile: pure_reasoning");
  expect(app.texts()).toContain("driver: omp_rpc");
  for (const key of ["streaming", "zeroToolSeal", "destinationAttestation"]) {
    expect(app.accessibility(`id:probe-cap-reason-${key}`)?.name).toBe("✓");
  }
  await app.press("id:profile-filter-agentic");
  await app.waitFor("id:cap-reason-permissionPolicy", { timeout: 15_000 });
  expect(app.accessibility("id:probe-profile")?.name).toBe("profile: pure_reasoning");
  expect(app.shows("id:probe-cap-reason-zeroToolSeal")).toBe(true);
  expect(app.shows("id:probe-cap-reason-permissionPolicy")).toBe(false);
  expect(app.texts()).toContain("Host read-only catalog · source: omp_rpc_available_models");
  expect(app.texts()).not.toContain("Not possible with this runtime's protocol");

  // Structured Schema Shot filter on omp uses the isolated omp_structured_shot binding.
  await app.press("id:profile-filter-structured_shot");
  await app.waitFor("id:cap-reason-outputSchema", { timeout: 15_000 });
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: structured_shot · profile: structured_shot · driver: omp_structured_shot",
  );
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 3 capabilities",
  );
  for (const key of ["streaming", "cancel", "outputSchema"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("✓");
  }
  expect(app.shows("id:cap-reason-deadline")).toBe(false);

  // Switching Console profile to pure_reasoning disables allowAll independently of profileFilter=structured_shot.
  await app.press("id:profile-pure_reasoning");
  await app.waitUntil(() => !app.enabled("id:policy-allowAll"), { timeout: 5_000 });
  expect(app.enabled("id:policy-allowAll")).toBe(false);

  // Switching to loopback mode locks omp to pure_reasoning (agentic disabled).
  await app.press("id:mode-loopback");
  await app.waitUntil(() => !app.enabled("id:profile-agentic"), { timeout: 5_000 });
  expect(app.enabled("id:profile-agentic")).toBe(false);
  expect(app.enabled("id:profile-pure_reasoning")).toBe(true);
  expect(app.enabled("id:profile-structured_shot")).toBe(false);
  expect(app.texts()).toContain("Host read-only catalog · source: omp_rpc_available_models");
});

test("fixture-scripted permission modes decide allowAll and denyAll with full reclaim proof", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.press("id:policy-allowAll");
  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.texts().some((text) => text.includes("mode allowAll"))).toBe(true);
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("stop.reason: end_turn");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
  let texts = app.texts();
  for (const value of ["ReclaimProofView", "shutdown", "unverified", "failed", "gone", "not_requested", "false"]) {
    expect(texts).toContain(value);
  }
  expect(texts).toContain("survivors");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

  await app.press("id:policy-denyAll");
  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.texts().some((text) => text.includes("mode denyAll"))).toBe(true);
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  texts = app.texts();
  expect(texts).toContain("stop.reason: cancelled");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
  expect(app.texts()).toContain("unverified");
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
  expect(app.shows("id:consent-provider")).toBe(false);
  const destinationInfo = app.accessibility("id:catalog-destination-info")?.name ?? "";
  expect(destinationInfo).toContain("provider fixture");
  expect(destinationInfo).toContain("model fixture-model");
  expect(destinationInfo).toContain("API fixture");
  expect(destinationInfo).toContain("Base URL https://fixture.invalid");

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

test("adaptation controls stay separated from permissionPolicy in Agentic tasks", () => {
  const tasks = capabilityTasks(UNMANAGED_SUPPORT, "agentic");
  expect(tasks.map((task) => task.key)).toEqual([
    "streaming",
    "cancel",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]);
  expect(tasks.find((task) => task.key === "streaming")?.category).toBe("supported");
  expect(tasks.find((task) => task.key === "permissionPolicy")?.category).toBe("not-implemented");

  expect(adaptationControls("ready")).toEqual({ probe: true, session: true });
  expect("policyCallbacks" in adaptationControls("ready")).toBe(false);
  expect(adaptationControls("probe_failed")).toEqual({ probe: true, session: false });
  expect(adaptationControls("unadapted")).toEqual({ probe: false, session: false });
  expect(adaptationControls("partial")).toEqual({ probe: false, session: false });
  expect(adaptationControls(null).session).toBe(false);
});

test("model catalog populates from hub.listModels with Refresh and gated Customize", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-source", { timeout: 15_000 });
  expect(app.texts()).toContain("Host read-only catalog · source: kimi_provider_list");
  const destinationInfo = () => app.accessibility("id:catalog-destination-info")?.name ?? "";
  expect(destinationInfo()).toContain("provider fixture");
  expect(destinationInfo()).toContain("model fixture-model");
  expect(destinationInfo()).toContain("API fixture");
  expect(destinationInfo()).toContain("Base URL https://fixture.invalid");
  expect(app.texts()).toContain("Read-only: Fixture-managed destination");
  expect(app.enabled("id:catalog-customize")).toBe(false);
  expect(app.shows("id:consent-provider")).toBe(false);
  expect(app.shows("id:consent-modelId")).toBe(false);
  expect(app.shows("id:consent-api")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);

  await app.fake("agents-hub", "script", ["catalog customizable"]);
  await app.press("id:catalog-refresh");
  await app.waitUntil(() => app.enabled("id:catalog-customize"), { timeout: 15_000 });
  expect(app.texts()).not.toContain("Read-only: Fixture-managed destination");
  expect(app.shows("id:consent-provider")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);

  // Loopback mode keeps provider/modelId locked to the local preset even with Customize on;
  // api/baseUrl stay gated on customizable && customize().
  await app.press("id:catalog-customize");
  expect(app.shows("id:consent-provider")).toBe(false);
  expect(app.shows("id:consent-modelId")).toBe(false);
  expect(app.enabled("id:consent-api")).toBe(true);
  expect(app.enabled("id:consent-baseUrl")).toBe(true);
  expect(app.value("id:consent-api")).toBe("fixture");
  expect(app.value("id:consent-baseUrl")).toBe("https://fixture.invalid");
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "http://127.0.0.1:49999/v1");
  expect(app.value("id:consent-baseUrl")).toBe("http://127.0.0.1:49999/v1");

  await app.press("id:catalog-refresh");
  await app.waitUntil(
    () =>
      app.enabled("id:catalog-customize") &&
      !app.shows("id:consent-baseUrl") &&
      destinationInfo().includes("model fixture-model"),
    { timeout: 15_000 },
  );
  expect(destinationInfo()).toContain("Base URL https://fixture.invalid");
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
  expect(app.shows("id:consent-provider")).toBe(false);
  const destinationInfo = app.accessibility("id:catalog-destination-info")?.name ?? "";
  expect(destinationInfo).toContain("provider fixture");
  expect(destinationInfo).toContain("model fixture-model");
  expect(app.texts()).toContain("Read-only: Fixture-managed destination");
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

test("catalog destinations map model fields and display placeholders", () => {
  const destinations = catalogDestinations(
    makeCatalog({
      providers: [
        makeProvider({
          id: "alpha",
          models: [
            makeModel({ modelId: "org/model-a", api: "openai-completions", baseUrl: "https://a.invalid/v1" }),
            makeModel({ modelId: "model-b", api: null, baseUrl: null }),
          ],
        }),
      ],
      customizable: true,
      readonlyReason: null,
    }),
  );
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
  expect(destinationDisplay("", false)).toBe("Not provided / runtime-managed");
  expect(destinationDisplay("", true)).toBe("");
  expect(destinationDisplay("https://a.invalid/v1", false)).toBe("https://a.invalid/v1");
  expect(
    destinationInfoText({
      provider: "alpha",
      modelId: "org/model-a",
      api: "openai-completions",
      baseUrl: "https://a.invalid/v1",
    }),
  ).toBe(
    "Destination: provider alpha · model org/model-a · API openai-completions · Base URL https://a.invalid/v1",
  );
  expect(
    destinationInfoText({ provider: "", modelId: "", api: "", baseUrl: "" }),
  ).toBe(
    "Destination: provider Not provided / runtime-managed · model Not provided / runtime-managed · API Not provided / runtime-managed · Base URL Not provided / runtime-managed",
  );
});

test("catalog provider filtering and counts split by provider and query including display names", () => {
  const catalog = makeCatalog({
    providers: [
      makeProvider({
        id: "alpha",
        displayName: "Alpha Pool",
        models: [
          makeModel({
            modelId: "model-a",
            displayName: "Aurora Chat",
            api: "openai-completions",
            baseUrl: "https://a.invalid/v1",
          }),
          makeModel({ modelId: "model-b", displayName: null, api: null, baseUrl: null }),
        ],
      }),
      makeProvider({
        id: "beta",
        displayName: "Beta Pool",
        models: [
          makeModel({
            modelId: "model-c",
            displayName: "Comet Pro",
            api: "openai-completions",
            baseUrl: "https://b.invalid/v1",
          }),
        ],
      }),
    ],
    customizable: true,
    readonlyReason: null,
  });
  expect(filteredCatalogProviders(catalog, "").length).toBe(2);
  expect(filteredCatalogProviders(catalog, "alpha").map((provider) => provider.id)).toEqual([
    "alpha",
  ]);
  expect(filteredCatalogProviders(catalog, "alpha")[0].models.length).toBe(2);
  expect(
    filteredCatalogProviders(catalog, "model-c").map((provider) => ({
      id: provider.id,
      models: provider.models.map((model) => model.modelId),
    })),
  ).toEqual([{ id: "beta", models: ["model-c"] }]);
  expect(filteredCatalogProviders(catalog, "no-match")).toEqual([]);
  expect(catalogProviderCount(catalog.providers[0], "")).toBe(2);
  expect(catalogProviderCount(catalog.providers[0], "alpha")).toBe(2);
  expect(catalogProviderCount(catalog.providers[0], "model-b")).toBe(1);
  expect(catalogProviderCount(catalog.providers[0], "model-c")).toBe(0);

  const byProviderDisplay = filteredCatalogProviderEntries(catalog, "beta pool");
  expect(byProviderDisplay.map((entry) => entry.index)).toEqual([1]);
  expect(byProviderDisplay[0].provider.models.map((model) => model.modelId)).toEqual(["model-c"]);
  expect(
    filteredCatalogProviderEntries(catalog, "  AURORA  ").map((entry) => ({
      index: entry.index,
      ids: entry.provider.models.map((model) => model.modelId),
    })),
  ).toEqual([{ index: 0, ids: ["model-a"] }]);
  expect(
    filteredCatalogProviderEntries(catalog, "comet pro").map((entry) => ({
      id: entry.provider.id,
      ids: entry.provider.models.map((model) => model.modelId),
    })),
  ).toEqual([{ id: "beta", ids: ["model-c"] }]);
  expect(catalogProviderCount(catalog.providers[0], "alpha pool")).toBe(2);
  expect(catalogProviderCount(catalog.providers[0], "aurora chat")).toBe(1);
  expect(catalogProviderCount(catalog.providers[0], "comet")).toBe(0);
  expect(catalogProviderCount(catalog.providers[1], "Beta Pool")).toBe(1);
  expect(catalogProviderCount(catalog.providers[1], "COMET PRO")).toBe(1);
});

test("bucket aliases resolve through spellings without reordering", () => {
  const discovery = {
    runtimes: [],
    notInstalled: ["claude-code", "hermes"],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
      makeAdaptation("hermes", { status: "unadapted", reason: "not_installed" }),
    ],
    spellings: [
      { spelling: "claude", entry: "claude" },
      { spelling: "claude-code", entry: "claude" },
      { spelling: "hermes", entry: "hermes" },
    ],
  };
  expect(resolveSpelling(discovery, "claude-code")).toBe("claude");
  expect(resolveSpelling(discovery, "unknown")).toBe("unknown");
  expect(adaptationFor(discovery, "claude-code")).toEqual(
    makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
  );
  const rows = bucketRows(discovery, "notInstalled");
  expect(rows.map((row) => row.spelling)).toEqual(["claude", "hermes"]);
  expect(rows[0].entry).toBe("claude");
  expect(rows[0].aliases).toEqual(["claude-code"]);
  expect(rows[0].adaptation?.reason).toBe("not_installed");
  expect(rows[1].entry).toBe("hermes");
  expect(rows[1].adaptation?.reason).toBe("not_installed");
});

test("zero-cost blocking matrix and probe retry mode", () => {
  const guardCopy =
    "Zero-cost mode runs fixture-scripted agentic, pure_reasoning, and structured_shot demos, plus local omp pure_reasoning with a 127.0.0.1/localhost loopback destination. Switch to Real (default) for non-fixture structured_shot or real agentic sessions.";
  const local = loopbackDefaults();
  const remote = { ...local, baseUrl: "https://api.example.com/v1" };
  expect(zeroCostBlock("real", "codex", "agentic", remote, profilesForEntry("codex"))).toBeNull();
  expect(
    zeroCostBlock("loopback", "fixture-scripted", "agentic", remote, profilesForEntry("fixture-scripted")),
  ).toBeNull();
  expect(
    zeroCostBlock("loopback", "fixture-scripted", "pure_reasoning", remote, profilesForEntry("fixture-scripted")),
  ).toBeNull();
  expect(
    zeroCostBlock("loopback", "fixture-scripted", "structured_shot", remote, profilesForEntry("fixture-scripted")),
  ).toBeNull();
  expect(
    zeroCostBlock("loopback", "fixture-scripted", "structured_shot", remote, ["agentic", "pure_reasoning"]),
  ).toBe(guardCopy);
  expect(zeroCostBlock("loopback", "omp", "pure_reasoning", local, profilesForEntry("omp"))).toBeNull();
  expect(zeroCostBlock("loopback", "omp", "agentic", local, profilesForEntry("omp"))).toBe(
    guardCopy,
  );
  expect(zeroCostBlock("loopback", "omp", "structured_shot", local, profilesForEntry("omp"))).toBe(
    guardCopy,
  );
  expect(zeroCostBlock("loopback", "omp", "pure_reasoning", remote, profilesForEntry("omp"))).toBe(
    guardCopy,
  );
  expect(zeroCostBlock("loopback", "codex", "agentic", local, profilesForEntry("codex"))).toBe(
    guardCopy,
  );
  expect(zeroCostBlock("loopback", null, "agentic", local, [])).toBe(guardCopy);
  expect(probeMode("probe_failed", false)).toBe("retry");
  expect(probeMode("probe_failed", true)).toBe("probe");
  expect(probeMode("ready", true)).toBe("probe");
  expect(probeMode("ready", false)).toBe("disabled");
  expect(probeMode("unadapted", false)).toBe("disabled");
});

test("zero-cost mode clears real selection and only keeps fixture or local omp", async () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, FIXTURE_RUNTIME, OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("codex"),
      makeAdaptation("fixture-scripted"),
      makeAdaptation("omp"),
    ],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "omp", entry: "omp" },
    ],
  };
  const session = { close: async () => RECLAIM_PROOF };
  const store = createStore(async () =>
    fakeHub(discovery, {
      capabilities: UNMANAGED_CAPABILITIES,
      support: UNMANAGED_SUPPORT,
      openSession: async () => session,
    }),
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
  expect(
    zeroCostBlock(
      "loopback",
      "fixture-scripted",
      "agentic",
      store.effectiveConsent(),
      profilesForEntry("fixture-scripted"),
    ),
  ).toBe(null);

  store.selectRuntime(CODEX_RUNTIME, "loopback");
  await store.openSession();
  expect(store.sessionOpen()).toBe(false);
  expect(store.openRefusal()?.message).toBe(
    "Zero-cost mode runs fixture-scripted agentic, pure_reasoning, and structured_shot demos, plus local omp pure_reasoning with a 127.0.0.1/localhost loopback destination. Switch to Real (default) for non-fixture structured_shot or real agentic sessions.",
  );

  store.selectRuntime(OMP_RUNTIME, "loopback");
  await settle();
  expect(store.effectiveConsent().baseUrl).toBe("http://127.0.0.1:43117/v1");
  expect(store.profile()).toBe("pure_reasoning");
  expect(store.policyChoice()).toBe("denyAll");
  expect(
    zeroCostBlock("loopback", "omp", store.profile(), store.effectiveConsent(), profilesForEntry("omp")),
  ).toBe(null);
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  store.dispose();
});

test("real mode selection resets an incompatible Console profile to a supported choice", async () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("codex"),
      makeAdaptation("omp", { supportedProfiles: ["pure_reasoning"] }),
    ],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "omp", entry: "omp" },
    ],
  };
  const store = createStore(async () => fakeHub(discovery));
  await store.discover();
  await settle();
  expect(store.mode()).toBe("real");
  expect(store.selectedRuntime()?.entry).toBe("codex");
  expect(store.profile()).toBe("agentic");
  store.selectRuntime(OMP_RUNTIME, "real");
  await settle();
  expect(store.profile()).toBe("pure_reasoning");
  store.selectRuntime(CODEX_RUNTIME, "real");
  await settle();
  expect(store.profile()).toBe("agentic");
  store.dispose();
});

test("loopback disables Pure Reasoning when supportedProfiles excludes it", async () => {
  const app = await launchHarness("loopback-agentic");
  await app.waitFor("id:mode-loopback", { timeout: 30_000 });
  await app.press("id:mode-loopback");
  await app.waitFor("id:cap-permissionPolicy");
  expect(app.enabled("id:profile-agentic")).toBe(true);
  expect(app.enabled("id:profile-pure_reasoning")).toBe(false);
  expect(app.enabled("id:profile-structured_shot")).toBe(false);
});

test("unmanaged runtime keeps agentic controls and surfaces probe refusal", async () => {
  const discovery: DiscoveryView = {
    runtimes: [OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("omp", { supportedProfiles: ["pure_reasoning"] })],
    spellings: [{ spelling: "omp", entry: "omp" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      capabilities: UNMANAGED_CAPABILITIES,
      support: UNMANAGED_SUPPORT,
      probeFor: async () => {
        throw { code: "CONSENT_MISSING", message: "consent missing" };
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("omp");
  expect(store.capabilitySupport()).toEqual(UNMANAGED_SUPPORT);
  expect(inspectorProfile("all", store.supportedProfiles())).toBe("pure_reasoning");
  expect(inspectorProfile("structured_shot", store.supportedProfiles())).toBe("pure_reasoning");
  const tasks = capabilityTasks(
    store.capabilitySupport(),
    inspectorProfile("all", store.supportedProfiles()),
    null,
    store.pureReasoningSupport(),
    store.structuredShotSupport(),
  );
  expect(tasks.map((task) => task.key)).toEqual([
    "streaming",
    "zeroToolSeal",
    "destinationAttestation",
  ]);
  expect(tasks.every((task) => task.category === "supported")).toBe(true);
  expect(tasks.find((task) => task.key === "permissionPolicy")).toBe(undefined);
  expect(adaptationFor(store.discovery(), "omp")?.status).toBe("ready");
  expect(adaptationControls("ready")).toEqual({ probe: true, session: true });
  expect(store.policyChoice()).toBe("denyAll");
  store.policyChoice.set("allowAll");
  store.selectRuntime(OMP_RUNTIME, "real");
  expect(store.policyChoice()).toBe("denyAll");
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
  expect(app.shows("id:consent-modelId")).toBe(false);
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "http://127.0.0.1:49999/v1");
  expect(app.value("id:consent-baseUrl")).toBe("http://127.0.0.1:49999/v1");

  const destinationInfo = () => app.accessibility("id:catalog-destination-info")?.name ?? "";
  await app.press("id:catalog-customize");
  expect(app.shows("id:consent-modelId")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);
  expect(destinationInfo()).toContain("model fixture-model");
  expect(destinationInfo()).toContain("Base URL https://fixture.invalid");

  await app.press("id:catalog-customize");
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "http://127.0.0.1:49998/v1");
  expect(app.value("id:consent-baseUrl")).toBe("http://127.0.0.1:49998/v1");
  await app.fake("agents-hub", "script", ["catalog unsupported"]);
  await app.press("id:catalog-refresh");
  await app.waitFor("id:catalog-unsupported", { timeout: 15_000 });
  expect(app.shows("id:consent-modelId")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);
  expect(destinationInfo()).toContain("model fixture-model");
  expect(destinationInfo()).toContain("Base URL https://fixture.invalid");
  expect(app.enabled("id:catalog-customize")).toBe(false);
});

test("non-refresh loadCatalog preserves in-progress manual overrides while refresh reverts them", async () => {
  const runtime: RuntimeView = {
    handle: "rt_00000000000000000000000000000062",
    entry: "codex",
  };
  const catalog = makeCatalog({
    customizable: true,
    readonlyReason: null,
    providers: [
      makeProvider({ id: "real-pool", models: [makeModel({ modelId: "catalog-model" })] }),
    ],
  });
  const loads: Deferred<ModelCatalogView>[] = [];
  const store = createStore(async () =>
    fakeHub(readyDiscovery(runtime), {
      listModels: () => {
        const next = deferred<ModelCatalogView>();
        loads.push(next);
        return next.promise;
      },
    }),
  );
  try {
    await store.discover();
    expect(store.catalogLoading()).toBe(true);
    expect(loads.length).toBe(1);

    expect(store.destinationFieldEditable("modelId")).toBe(true);
    expect(store.destinationFieldEditable("provider")).toBe(true);
    store.editDestination("modelId", "in-progress-model");
    store.editDestination("provider", "in-progress-provider");

    loads[0].resolve(catalog);
    await settle(16);
    expect(store.catalogLoading()).toBe(false);
    expect(store.override()).not.toBe(null);
    expect(store.effectiveConsent().modelId).toBe("in-progress-model");
    expect(store.effectiveConsent().provider).toBe("in-progress-provider");

    store.selectRuntime(runtime, "real");
    expect(loads.length).toBe(2);
    expect(store.catalogLoading()).toBe(true);
    store.editDestination("modelId", "kept-on-reject");
    store.editDestination("provider", "kept-provider-on-reject");
    loads[1].reject(new Error("catalog backend down"));
    await settle(16);
    expect(store.catalogLoading()).toBe(false);
    expect(store.catalogRefusal()?.code).toBe("INTERNAL");
    expect(store.effectiveConsent().modelId).toBe("kept-on-reject");
    expect(store.effectiveConsent().provider).toBe("kept-provider-on-reject");

    const refreshRun = store.refreshCatalog();
    expect(loads.length).toBe(3);
    expect(store.catalogLoading()).toBe(true);
    expect(store.override()).toBe(null);
    expect(store.effectiveConsent().modelId).not.toBe("kept-on-reject");
    expect(store.effectiveConsent().provider).not.toBe("kept-provider-on-reject");

    store.editDestination("modelId", "typed-during-refresh");
    store.editDestination("provider", "typed-provider-refresh");
    loads[2].resolve(catalog);
    await refreshRun;
    await settle();
    expect(store.catalogLoading()).toBe(false);
    expect(store.override()).toBe(null);
    expect(store.effectiveConsent().modelId).not.toBe("typed-during-refresh");
    expect(store.effectiveConsent().provider).not.toBe("typed-provider-refresh");
    expect(store.catalog()?.providers[0].id).toBe("real-pool");
  } finally {
    store.dispose();
  }
});

test("null catalog fields display not provided and loopback preset stays concrete", async () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, FIXTURE_RUNTIME, OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("codex"),
      makeAdaptation("fixture-scripted"),
      makeAdaptation("omp"),
    ],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "omp", entry: "omp" },
    ],
  };
  const catalog = makeCatalog({
    providers: [
      makeProvider({
        id: "openai",
        models: [makeModel({ modelId: "gpt-5", api: null, baseUrl: null })],
      }),
    ],
    source: "codex_model_list",
    harnessId: "codex",
  });
  const store = createStore(async () =>
    fakeHub(discovery, { capabilities: UNMANAGED_CAPABILITIES, support: UNMANAGED_SUPPORT, catalog }),
  );
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("codex");
  expect(store.catalog()?.readonlyReason).toBe("runtime_managed_destination");
  const destination = store.effectiveConsent();
  expect(destination.api).toBe("");
  expect(destination.baseUrl).toBe("");
  expect(destinationDisplay(destination.api, false)).toBe("Not provided / runtime-managed");
  expect(destinationDisplay(destination.baseUrl, false)).toBe("Not provided / runtime-managed");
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
    notInstalled: ["grok"],
    probeFailed: ["hermes"],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("fixture-scripted"),
      makeAdaptation("grok", { status: "unadapted", reason: "not_installed" }),
      makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
    ],
    spellings: [
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "grok", entry: "grok" },
      { spelling: "hermes", entry: "hermes" },
    ],
  };
  const store = createStore(async () => fakeHub(discovery));
  await store.discover();
  await settle();

  store.selectInspection("grok");
  expect(store.selected()).toEqual({ entry: "grok", spelling: "grok", handle: null });
  expect(store.selectedRuntime()).toBe(null);
  expect(store.capabilities()).toBe(null);
  expect(store.catalog()).toBe(null);
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  expect(adaptationFor(store.discovery(), "grok")).toEqual(
    makeAdaptation("grok", { status: "unadapted", reason: "not_installed" }),
  );
  expect(adaptationControls("unadapted")).toEqual({
    probe: false,
    session: false,
  });

  store.selectInspection("hermes");
  expect(store.selected()).toEqual({ entry: "hermes", spelling: "hermes", handle: null });
  expect(store.selectedRuntime()).toBe(null);
  expect(store.capabilities()).toBe(null);
  expect(store.catalog()).toBe(null);
  expect(adaptationFor(store.discovery(), "hermes")).toEqual(
    makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
  );
  expect(adaptationControls("probe_failed")).toEqual({
    probe: true,
    session: false,
  });
  store.dispose();
});

test("stale probe completions cannot repopulate inspection selection", async () => {
  const runtime = { handle: "rt_0123456789abcdef0123456789abcdef", entry: "omp" };
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: ["grok"],
    probeFailed: ["hermes"],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("omp", { status: "ready", reason: "none" }),
      makeAdaptation("grok", { status: "unadapted", reason: "not_installed" }),
      makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
    ],
    spellings: [
      { spelling: "omp", entry: "omp" },
      { spelling: "grok", entry: "grok" },
      { spelling: "hermes", entry: "hermes" },
    ],
  };
  const capabilities = {
    streaming: true,
    cancel: true,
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
    inspectProfile: (runtime: RuntimeView, profile: SessionProfileView) => {
      const binding = discovery.adaptations
        .find((item) => item.entry === runtime.entry)
        ?.profileBindings.find((item) => item.profile === profile);
      if (!binding) throw new Error(`profile binding unavailable: ${runtime.entry}/${profile}`);
      return {
        ...binding,
        capabilities,
        support: READY_SUPPORT,
        pureReasoningSupport: READY_PURE_SUPPORT,
        structuredShotSupport: UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
      };
    },
    listModels: async () => makeCatalog(),
    probeFor: () => {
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
  store.selectInspection("grok");
  expect(store.selection()?.handle).toBe(null);
  expect(store.probing()).toBe(false);
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  const probeView: ProbeView = {
    runtime,
    driver: "acp",
    profile: "agentic",
    negotiated: capabilities,
    support: READY_SUPPORT,
    supportedProfiles: profilesForEntry(runtime.entry),
    pureReasoningSupport: READY_PURE_SUPPORT,
    structuredShotSupport: UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    hostAuth: "unobserved",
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
  store.selectInspection("grok");
  pending[1].reject(new Error("stale probe refusal"));
  await rejectionRun;
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  expect(store.probing()).toBe(false);

  store.selectRuntime(runtime, "real");
  const staleRun = store.runProbe();
  expect(pending.length).toBe(3);
  store.selectInspection("grok");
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

  store.selectInspection("hermes");
  expect(store.selection()?.handle).toBe(null);
  expect(store.probing()).toBe(false);
  expect(store.probe()).toBe(null);
  expect(store.probeRefusal()).toBe(null);
  const status = adaptationFor(store.discovery(), "hermes")?.status ?? null;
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
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("fixture-scripted"),
      makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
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
  expect(adaptationFor(store.discovery(), "claude-code")).toEqual(
    makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
  );
  expect(adaptationControls("unadapted")).toEqual({
    probe: false,
    session: false,
  });
  store.dispose();
});

test("refused session close keeps the session open and retry succeeds", async () => {
  const discovery: DiscoveryView = {
    runtimes: [FIXTURE_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("fixture-scripted")],
    spellings: [{ spelling: "fixture-scripted", entry: "fixture-scripted" }],
  };
  let closeAttempts = 0;
  const session = {
    advertisedModels: async () => [makeModel({ modelId: "sess-model" })],
    currentModel: async () => makeModel({ modelId: "sess-model" }),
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
  await settle();
  expect(store.sessionAdvertisedModels().map((model) => model.modelId)).toEqual(["sess-model"]);
  expect(store.sessionCurrentModel()?.modelId).toBe("sess-model");

  await store.closeSession();
  expect(closeAttempts).toBe(1);
  expect(store.closeRefusal()?.code).toBe("RECLAIM_UNVERIFIED");
  expect(store.closeRefusal()?.message).toBe("reclaim could not be proven");
  expect(store.sessionOpen()).toBe(true);
  expect(store.sessionInfo()?.entry).toBe("fixture-scripted");
  expect(store.closing()).toBe(false);
  expect(store.reclaim()).toBe(null);
  expect(store.sessionAdvertisedModels().map((model) => model.modelId)).toEqual(["sess-model"]);
  expect(store.sessionCurrentModel()?.modelId).toBe("sess-model");

  await store.closeSession();
  expect(closeAttempts).toBe(2);
  expect(store.sessionOpen()).toBe(false);
  expect(store.sessionInfo()).toBe(null);
  expect(store.closeRefusal()).toBe(null);
  expect(store.closing()).toBe(false);
  expect(store.reclaim()).toEqual(RECLAIM_PROOF);
  expect(store.sessionAdvertisedModels().map((model) => model.modelId)).toEqual(["sess-model"]);
  expect(store.sessionCurrentModel()?.modelId).toBe("sess-model");
  store.dispose();
});

test("refused close during sending preserves turn state, frames and outcome", async () => {
  const turnGate = deferred<void>();
  const cancelGate = deferred<void>();
  let closeAttempts = 0;
  const session: FakeSession = {
    turn: async (_request, onFrame) => {
      onFrame?.({ kind: "text", seq: 1, delta: "before close" });
      await turnGate.promise;
      onFrame?.({ kind: "text", seq: 2, delta: "after close refusal" });
      return { stop: { reason: "end_turn" }, usage: null };
    },
    cancel: () => cancelGate.promise,
    close: async () => {
      closeAttempts += 1;
      if (closeAttempts === 1) {
        throw { code: "RECLAIM_UNVERIFIED", message: "reclaim could not be proven" };
      }
      return RECLAIM_PROOF;
    },
  };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(), { openSession: async () => session }),
  );
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);

  const turnRun = store.sendPrompt();
  expect(store.sending()).toBe(true);
  expect(store.frames().length).toBe(1);

  const cancelRun = store.cancelTurn();
  expect(store.cancelling()).toBe(true);

  const closeRun = store.closeSession();
  expect(store.closing()).toBe(true);
  expect(store.sending()).toBe(true);
  expect(store.cancelling()).toBe(true);
  await closeRun;

  expect(closeAttempts).toBe(1);
  expect(store.closeRefusal()?.code).toBe("RECLAIM_UNVERIFIED");
  expect(store.sessionOpen()).toBe(true);
  expect(store.sessionInfo()).not.toBe(null);
  expect(store.closing()).toBe(false);
  expect(store.sending()).toBe(true);
  expect(store.cancelling()).toBe(true);
  expect(store.frames().length).toBe(1);
  expect(store.outcome()).toBe(null);
  expect(store.turnRefusal()).toBe(null);

  cancelGate.resolve();
  await cancelRun;
  expect(store.cancelling()).toBe(false);
  expect(store.sending()).toBe(true);

  turnGate.resolve();
  await turnRun;
  expect(store.sending()).toBe(false);
  expect(store.sessionOpen()).toBe(true);
  expect(store.frames().length).toBe(2);
  expect(store.frames()[1]).toEqual({ kind: "text", seq: 2, delta: "after close refusal" });
  expect(store.outcome()?.stop.reason).toBe("end_turn");
  expect(store.turnRefusal()).toBe(null);

  await store.closeSession();
  expect(closeAttempts).toBe(2);
  expect(store.sessionOpen()).toBe(false);
  expect(store.closeRefusal()).toBe(null);
  store.dispose();
});

test("successful close during sending clears sending and ignores late turn settlement", async () => {
  const turnGate = deferred<void>();
  const closeGate = deferred<ReclaimProofView>();
  const session: FakeSession = {
    turn: async (_request, onFrame) => {
      onFrame?.({ kind: "text", seq: 1, delta: "in flight" });
      await turnGate.promise;
      onFrame?.({ kind: "text", seq: 2, delta: "late frame" });
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: () => closeGate.promise,
  };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(), { openSession: async () => session }),
  );
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  await store.openSession();

  const turnRun = store.sendPrompt();
  expect(store.sending()).toBe(true);
  const closingRun = store.closeSession();
  expect(store.closing()).toBe(true);
  expect(store.sending()).toBe(true);

  closeGate.resolve(RECLAIM_PROOF);
  await closingRun;
  expect(store.sessionOpen()).toBe(false);
  expect(store.sessionInfo()).toBe(null);
  expect(store.sending()).toBe(false);
  expect(store.cancelling()).toBe(false);
  expect(store.closing()).toBe(false);
  expect(store.reclaim()).toEqual(RECLAIM_PROOF);

  turnGate.resolve();
  await turnRun;
  expect(store.sending()).toBe(false);
  expect(store.outcome()).toBe(null);
  expect(store.frames().length).toBe(1);
  store.dispose();
});

test("cancelTurn during an in-progress closeSession is a no-op", async () => {
  const turnGate = deferred<void>();
  const closeGate = deferred<ReclaimProofView>();
  let cancelCalls = 0;
  const session: FakeSession = {
    turn: async () => {
      await turnGate.promise;
      return { stop: { reason: "end_turn" }, usage: null };
    },
    cancel: async () => {
      cancelCalls += 1;
    },
    close: () => closeGate.promise,
  };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(), { openSession: async () => session }),
  );
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  await store.openSession();

  const turnRun = store.sendPrompt();
  expect(store.sending()).toBe(true);
  const closingRun = store.closeSession();
  expect(store.closing()).toBe(true);

  await store.cancelTurn();
  expect(cancelCalls).toBe(0);
  expect(store.cancelling()).toBe(false);

  closeGate.resolve(RECLAIM_PROOF);
  await closingRun;
  turnGate.resolve();
  await turnRun;
  expect(store.sessionOpen()).toBe(false);
  expect(store.sending()).toBe(false);
  expect(store.cancelling()).toBe(false);
  store.dispose();
});

test("structured_shot turns send outputSchema without deadlineMs and agentic sends permissionMode", async () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, FIXTURE_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("codex"), makeAdaptation("fixture-scripted")],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
    ],
  };
  const contracts: unknown[] = [];
  const requests: unknown[] = [];
  const session = {
    turn: async (request: unknown) => {
      requests.push(request);
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: async () => RECLAIM_PROOF,
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      capabilities: READY_CAPABILITIES,
      openSession: async (_runtime, contract) => {
        contracts.push(contract);
        return session;
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.mode()).toBe("real");
  expect(store.selected()?.entry).toBe("codex");

  store.profile.set("structured_shot");
  store.policyChoice.set("denyAll");
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  expect(contracts[0]).toEqual({ profile: "structured_shot", timeoutMs: 30_000 });
  expect(store.sessionInfo()?.mode).toBe(null);
  await store.sendPrompt();
  expect(requests[0]).toEqual({
    profile: "structured_shot",
    prompt: '{"ok":true}',
    outputSchema: { type: "object" },
  });
  await store.closeSession();

  store.chooseMode("loopback");
  await settle();
  expect(store.mode()).toBe("loopback");
  expect(store.selected()?.entry).toBe("fixture-scripted");
  store.profile.set("structured_shot");
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  expect(contracts[1]).toEqual({ profile: "structured_shot", timeoutMs: 30_000 });
  await store.sendPrompt();
  expect(requests[1]).toEqual({
    profile: "structured_shot",
    prompt: '{"ok":true}',
    outputSchema: { type: "object" },
  });
  await store.closeSession();

  store.profile.set("agentic");
  store.policyChoice.set("allowAll");
  await store.openSession();
  expect(contracts[2]).toEqual({
    profile: "agentic",
    permissionMode: "allowAll",
    timeoutMs: 30_000,
  });
  expect(store.sessionInfo()?.mode).toBe("allowAll");
  await store.closeSession();
  store.dispose();
});

test("Real mode passes selected catalog model to structured_shot on model-selection drivers and preserves host PureReasoning consent", async () => {
  const ompDiscovery: DiscoveryView = {
    runtimes: [OMP_RUNTIME, CODEX_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("omp", {
        profileBindings: [
          makeBinding("omp", "agentic", { driver: "acp" }),
          makeBinding("omp", "pure_reasoning", {
            driver: "omp_rpc",
            pureReasoningSupport: READY_PURE_SUPPORT,
          }),
          makeBinding("omp", "structured_shot", {
            driver: "omp_structured_shot",
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
        catalogAvailable: true,
        catalogSource: "omp_rpc_available_models",
      }),
      makeAdaptation("codex", {
        profileBindings: [
          makeBinding("codex", "agentic", { driver: "codex" }),
          makeBinding("codex", "structured_shot", {
            driver: "codex",
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
        catalogAvailable: true,
        catalogSource: "codex_model_list",
      }),
    ],
    spellings: [
      { spelling: "omp", entry: "omp" },
      { spelling: "codex", entry: "codex" },
    ],
  };
  const contracts: unknown[] = [];
  const requests: unknown[] = [];
  const session = {
    turn: async (request: unknown) => {
      requests.push(request);
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: async () => RECLAIM_PROOF,
  };
  const hostCatalog = makeCatalog({
    providers: [
      makeProvider({
        id: "stepfun-cn",
        models: [
          makeModel({
            modelId: "step-5",
            api: "anthropic-messages",
            baseUrl: "https://api.stepfun.com/step_plan",
          }),
        ],
      }),
      makeProvider({
        id: "",
        models: [makeModel({ modelId: "providerless-model" })],
      }),
    ],
    source: "omp_rpc_available_models",
    harnessId: "omp",
    customizable: true,
    readonlyReason: null,
  });
  const codexCatalog = makeCatalog({
    providers: [
      makeProvider({
        id: "openai",
        models: [makeModel({ modelId: "gpt-6.3-astra", api: null, baseUrl: null })],
      }),
    ],
    source: "codex_model_list",
    harnessId: "codex",
  });
  const store = createStore(async () =>
    fakeHub(ompDiscovery, {
      listModels: async (runtime) => runtime.entry === "codex" ? codexCatalog : hostCatalog,
      capabilities: READY_CAPABILITIES,
      openSession: async (_runtime, contract) => {
        contracts.push(contract);
        return session;
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.mode()).toBe("real");
  expect(store.selected()?.entry).toBe("omp");

  // Real mode leaves the catalog default unset until an explicit selection.
  store.profile.set("structured_shot");
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  expect(store.effectiveConsent()).toEqual({ provider: "", modelId: "", api: "", baseUrl: "" });
  expect(contracts[0]).toEqual({ profile: "structured_shot", timeoutMs: 30_000 });
  await store.closeSession();

  // Real mode structured_shot passes an explicitly selected catalog { provider, modelId }.
  store.selectCatalogDestination({
    provider: "stepfun-cn",
    modelId: "step-5",
    api: "anthropic-messages",
    baseUrl: "https://api.stepfun.com/step_plan",
  });
  await store.openSession();
  expect(contracts[1]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { provider: "stepfun-cn", modelId: "step-5" },
  });
  await store.closeSession();

  // Provider-less catalog entry omits empty provider string.
  store.selectCatalogDestination({
    provider: "",
    modelId: "providerless-model",
    api: "",
    baseUrl: "",
  });
  await store.openSession();
  expect(contracts[2]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { modelId: "providerless-model" },
  });
  await store.closeSession();

  // Real mode pure_reasoning keeps the host catalog destination without loopback override.
  store.selectCatalogDestination({
    provider: "stepfun-cn",
    modelId: "step-5",
    api: "anthropic-messages",
    baseUrl: "https://api.stepfun.com/step_plan",
  });
  store.profile.set("pure_reasoning");
  await store.openSession();
  expect(contracts[3]).toEqual({ profile: "pure_reasoning", timeoutMs: 30_000 });
  await store.sendPrompt();
  expect(requests[0]).toEqual({
    profile: "pure_reasoning",
    consent: {
      provider: "stepfun-cn",
      modelId: "step-5",
      api: "anthropic-messages",
      baseUrl: "https://api.stepfun.com/step_plan",
    },
    prompt: '{"ok":true}',
    outputSchema: { type: "object" },
  });
  await store.closeSession();

  // Switching to read-only codex structured_shot still forwards its real provider openai.
  store.selectRuntime(CODEX_RUNTIME, "real");
  await settle();
  expect(store.catalog()).toEqual(codexCatalog);
  expect(store.effectiveConsent().provider).toBe("");
  store.profile.set("structured_shot");
  store.selectCatalogDestination({
    provider: "openai",
    modelId: "gpt-6.3-astra",
    api: "",
    baseUrl: "",
  });
  await store.openSession();
  expect(contracts[4]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { provider: "openai", modelId: "gpt-6.3-astra" },
  });
  await store.closeSession();

  // Switching to loopback stays strictly isolated on pure_reasoning with loopback defaults.
  store.chooseMode("loopback");
  await settle();
  expect(store.selected()?.entry).toBe("omp");
  expect(store.profile()).toBe("pure_reasoning");
  expect(store.effectiveConsent().provider).toBe("loopback");
  store.dispose();
});

test("Real structured_shot forwards provider from catalog-tier catalogs with real providers regardless of customizable", async () => {
  for (const customizable of [false, true]) {
    const discovery = readyDiscovery(CODEX_RUNTIME);
    discovery.adaptations = [
      makeAdaptation("codex", {
        supportedProfiles: ["structured_shot"],
        catalogAvailable: true,
        catalogSource: "codex_model_list",
        catalogTier: "catalog",
        profileBindings: [
          makeBinding("codex", "structured_shot", {
            supportsModelSelection: true,
            supportsModelProvider: true,
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
      }),
    ];
    const catalog = makeCatalog({
      customizable,
      readonlyReason: customizable ? null : "runtime_managed_destination",
      source: "codex_model_list",
      harnessId: "codex",
      providers: [makeProvider({ id: "openai", models: [makeModel({ modelId: "gpt-5" })] })],
    });
    const contracts: Record<string, unknown>[] = [];
    const store = createStore(async () =>
      fakeHub(discovery, {
        catalog,
        openSession: async (_runtime, contract) => {
          contracts.push(contract as Record<string, unknown>);
          return {
            turn: async () => ({ stop: { reason: "end_turn" } }),
            close: async () => RECLAIM_PROOF,
          };
        },
      }),
    );
    try {
      await store.discover();
      await settle();
      store.profile.set("structured_shot");
      expect(store.destinationFieldEditable("provider")).toBe(true);
      store.selectCatalogDestination({
        provider: "openai",
        modelId: "gpt-5",
        api: "",
        baseUrl: "",
      });
      await store.openSession();
      expect(store.sessionOpen()).toBe(true);
      expect(contracts[0].model).toEqual({ provider: "openai", modelId: "gpt-5" });
      await store.closeSession();
    } finally {
      store.dispose();
    }
  }
});

test("Real mode forwards structured_shot model exactly when the selected binding supports model selection", async () => {
  const dshRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000011",
    entry: "dsh",
  };
  const claudeRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000012",
    entry: "claude",
  };
  const opencodeRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000013",
    entry: "opencode",
  };
  const acpFlagRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000014",
    entry: "acp-flag",
  };
  const discovery: DiscoveryView = {
    runtimes: [dshRuntime, claudeRuntime, opencodeRuntime, CODEX_RUNTIME, acpFlagRuntime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("dsh", {
        supportedProfiles: ["agentic", "structured_shot"],
        catalogSource: "cli_recipe",
        profileBindings: [
          makeBinding("dsh", "agentic", { driver: "dsh" }),
          makeBinding("dsh", "structured_shot", {
            driver: "dsh",
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
      }),
      makeAdaptation("claude", {
        supportedProfiles: ["agentic", "pure_reasoning", "structured_shot"],
        catalogSource: "cli_recipe",
        profileBindings: [
          makeBinding("claude", "agentic", { driver: "claude" }),
          makeBinding("claude", "pure_reasoning", {
            driver: "claude",
            pureReasoningSupport: READY_PURE_SUPPORT,
          }),
          makeBinding("claude", "structured_shot", {
            driver: "claude",
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
      }),
      makeAdaptation("opencode", {
        supportedProfiles: ["agentic", "structured_shot"],
        catalogSource: "cli_recipe",
        profileBindings: [
          makeBinding("opencode", "agentic", { driver: "acp" }),
          makeBinding("opencode", "structured_shot", {
            driver: "acp",
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
      }),
      makeAdaptation("codex", {
        profileBindings: [
          makeBinding("codex", "agentic", { driver: "codex" }),
          makeBinding("codex", "structured_shot", {
            driver: "codex",
            supportsModelSelection: false,
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
        catalogSource: "cli_recipe",
      }),
      makeAdaptation("acp-flag", {
        supportedProfiles: ["agentic", "structured_shot"],
        catalogSource: "cli_recipe",
        profileBindings: [
          makeBinding("acp-flag", "agentic", { driver: "acp" }),
          makeBinding("acp-flag", "structured_shot", {
            driver: "acp",
            supportsModelSelection: true,
            supportsModelProvider: true,
            structuredShotSupport: READY_STRUCTURED_SHOT_SUPPORT,
          }),
        ],
      }),
    ],
    spellings: [
      { spelling: "dsh", entry: "dsh" },
      { spelling: "claude", entry: "claude" },
      { spelling: "opencode", entry: "opencode" },
      { spelling: "codex", entry: "codex" },
      { spelling: "acp-flag", entry: "acp-flag" },
    ],
  };
  const contracts: Record<string, unknown>[] = [];
  const session = {
    turn: async () => ({ stop: { reason: "end_turn" }, usage: null }),
    close: async () => RECLAIM_PROOF,
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      listModels: async () =>
        makeCatalog({
          customizable: true,
          readonlyReason: null,
          providers: [
            makeProvider({ id: "dsh", models: [makeModel({ modelId: "dsh-model" })] }),
            makeProvider({ id: "acp", models: [makeModel({ modelId: "acp-model" })] }),
          ],
        }),
      openSession: async (_runtime, contract) => {
        contracts.push(contract as Record<string, unknown>);
        return session;
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.selected()?.entry).toBe("dsh");

  const openStructuredShot = async (
    runtime: RuntimeView,
    provider: string,
    modelId: string,
  ) => {
    store.selectRuntime(runtime, "real");
    await settle();
    store.profile.set("structured_shot");
    store.selectCatalogDestination({ provider, modelId, api: "", baseUrl: "" });
    await store.openSession();
    expect(store.sessionOpen()).toBe(true);
    await store.closeSession();
  };

  // dsh and claude report supportsModelSelection: true; only dsh supports provider.
  await openStructuredShot(dshRuntime, "dsh", "dsh-model");
  expect(contracts[0]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { provider: "dsh", modelId: "dsh-model" },
  });
  await openStructuredShot(claudeRuntime, "claude", "claude-model");
  expect(contracts[1]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { modelId: "claude-model" },
  });

  // ACP bindings support model selection by default without provider: only modelId is forwarded.
  await openStructuredShot(opencodeRuntime, "opencode", "opencode-model");
  expect(contracts[2]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { modelId: "opencode-model" },
  });

  // Driver names never decide: codex with the flag off omits the model.
  await openStructuredShot(CODEX_RUNTIME, "codex", "gpt-6");
  expect(contracts[3]).toEqual({ profile: "structured_shot", timeoutMs: 30_000 });

  // acp with the flag on forwards the model.
  await openStructuredShot(acpFlagRuntime, "acp", "acp-model");
  expect(contracts[4]).toEqual({
    profile: "structured_shot",
    timeoutMs: 30_000,
    model: { provider: "acp", modelId: "acp-model" },
  });

  // The profile-level model gate stays independent of supportsModelSelection.
  store.selectRuntime(claudeRuntime, "real");
  await settle();
  store.profile.set("pure_reasoning");
  store.selectCatalogDestination({ provider: "claude", modelId: "claude-model", api: "", baseUrl: "" });
  await store.openSession();
  expect(contracts[5]).toEqual({ profile: "pure_reasoning", timeoutMs: 30_000 });
  await store.closeSession();
  store.dispose();
});

test("canonical sidebar aggregates aliases, suppresses verified entries and never marks non-verified buckets Ready", () => {
  const spellings = [
    { spelling: "omp", entry: "omp" },
    { spelling: "oh-my-pi", entry: "omp" },
    { spelling: "kimi", entry: "kimi" },
    { spelling: "kimi-code", entry: "kimi" },
    { spelling: "kimicodecli", entry: "kimi" },
    { spelling: "claude", entry: "claude" },
    { spelling: "claude-code", entry: "claude" },
    { spelling: "hermes", entry: "hermes" },
    { spelling: "probe-x", entry: "probe-x" },
  ];
  const adaptations: AdaptationView[] = [
    makeAdaptation("omp"),
    makeAdaptation("kimi"),
    makeAdaptation("claude", { status: "unadapted", reason: "not_installed" }),
    makeAdaptation("hermes", { status: "probe_failed", reason: "untrusted_file" }),
    makeAdaptation("probe-x"),
  ];
  const runtime = {
    handle: "rt_00000000000000000000000000000001",
    entry: "omp",
  };
  const raw: DiscoveryView = {
    runtimes: [runtime, { handle: "rt_00000000000000000000000000000002", entry: "omp" }],
    notInstalled: [
      "oh-my-pi",
      "kimi",
      "kimi-code",
      "kimicodecli",
      "claude",
      "claude-code",
      "claude-code",
    ],
    untrusted: ["oh-my-pi", "hermes", "probe-x"],
    untrustedReasons: [],
    probeFailed: ["probe-x", "probe-x"],
    probeFailedReasons: [],
    adaptations,
    spellings,
  };
  const deduped: DiscoveryView = {
    ...raw,
    runtimes: [runtime],
    notInstalled: ["kimi", "claude"],
    untrusted: ["hermes", "probe-x"],
    probeFailed: ["probe-x"],
  };

  const runtimeRows = canonicalRuntimeRows(raw);
  expect(runtimeRows.length).toBe(1);
  expect(runtimeRows[0].entry).toBe("omp");
  expect(runtimeRows[0].handle).toBe(runtime.handle);
  expect(runtimeRows[0].aliases).toEqual(["oh-my-pi"]);
  expect(runtimeRows[0].adaptation?.status).toBe("ready");

  const notInstalled = canonicalBucketRows(raw, "notInstalled");
  expect(notInstalled.map((row) => row.spelling)).toEqual(["kimi", "claude"]);
  expect(notInstalled.map((row) => row.entry)).toEqual(["kimi", "claude"]);
  expect(notInstalled[0].aliases).toEqual(["kimi-code", "kimicodecli"]);
  expect(notInstalled[1].aliases).toEqual(["claude-code"]);
  for (const row of notInstalled) {
    expect(row.adaptation?.status).toBe("unadapted");
    expect(row.adaptation?.reason).toBe("not_installed");
  }

  const untrusted = canonicalBucketRows(raw, "untrusted");
  expect(untrusted.map((row) => row.entry)).toEqual(["hermes", "probe-x"]);
  expect(untrusted.every((row) => row.adaptation?.status === "probe_failed")).toBe(true);
  expect(untrusted.every((row) => row.adaptation?.reason === "untrusted_file")).toBe(true);

  const probeFailed = canonicalBucketRows(raw, "probeFailed");
  expect(probeFailed.map((row) => row.entry)).toEqual(["probe-x"]);
  expect(probeFailed[0].adaptation?.status).toBe("probe_failed");
  expect(probeFailed[0].adaptation?.reason).toBe("discovery_probe_failed");

  const attention = attentionRows(raw);
  expect(attention).toEqual(attentionRows(deduped));
  expect(attention.map((row) => row.entry)).toEqual(["hermes", "probe-x"]);
  expect(attention.map((row) => row.bucket)).toEqual(["untrusted", "untrusted"]);
  expect(attention.every((row) => row.adaptation?.reason === "untrusted_file")).toBe(true);
  const probeOnly = attentionRows({
    runtimes: [],
    notInstalled: [],
    probeFailed: ["hermes"],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" })],
    spellings: [{ spelling: "hermes", entry: "hermes" }],
  });
  expect(probeOnly[0].bucket).toBe("probeFailed");
  expect(probeOnly[0].adaptation?.reason).toBe("discovery_probe_failed");

  for (const bucket of ["notInstalled", "untrusted", "probeFailed"] as const) {
    const rawRows = canonicalBucketRows(raw, bucket);
    const dedupedRows = canonicalBucketRows(deduped, bucket);
    expect(rawRows).toEqual(dedupedRows);
    expect(bucketRows(raw, bucket)).toEqual(rawRows);
    expect(rawRows.some((row) => row.entry === "omp")).toBe(false);
    expect(rawRows.some((row) => row.adaptation?.status === "ready")).toBe(false);
  }
});

test("canonical sidebar mounts identical raw and pre-deduplicated discovery rows with explicit expectations", async () => {
  const expected = {
    runtimes: [{ entry: "omp", aliases: ["oh-my-pi"] }],
    notInstalled: [
      { entry: "kimi", aliases: ["kimi-code", "kimicodecli"] },
      { entry: "claude", aliases: ["claude-code"] },
      { entry: "dsh", aliases: [] as string[] },
    ],
    attention: [
      { entry: "grok", aliases: ["grok-cli"], retry: false, reason: "untrusted_file" },
      { entry: "hermes", aliases: ["hermes-cli"], retry: true, reason: "discovery_probe_failed" },
      { entry: "pi", aliases: [] as string[], retry: true, reason: "discovery_probe_failed" },
    ],
  };
  const suppressed = [
    "bucket-row-notInstalled-omp",
    "bucket-row-notInstalled-oh-my-pi",
    "bucket-row-notInstalled-kimi-code",
    "bucket-row-notInstalled-kimicodecli",
    "bucket-row-notInstalled-claude-code",
    "bucket-row-attention-grok-cli",
    "bucket-row-attention-hermes-cli",
  ];
  const raw = await launchHarness("discovery-raw");
  await raw.waitFor("id:bucket-runtimes", { timeout: 30_000 });
  const deduped = await launchHarness("discovery-deduped");
  await deduped.waitFor("id:bucket-runtimes", { timeout: 30_000 });
  for (const app of [raw, deduped]) {
    const texts = app.texts();
    expect(texts).toContain("Discovered 1 verified · 3 not installed · 3 need attention");
    expect(texts).not.toContain("untrusted");
    expect(texts).not.toContain("probeFailed");
    expect(app.shows("id:bucket-untrusted")).toBe(false);
    expect(app.shows("id:bucket-probeFailed")).toBe(false);
    for (const [label, count] of [
      ["Runtimes", 1],
      ["Not installed", 3],
      ["Needs attention", 3],
    ] as const) {
      const index = texts.indexOf(label);
      expect(index).toBeGreaterThanOrEqual(0);
      expect(texts[index + 1]).toBe(String(count));
    }
    expect(app.accessibility("id:bucket-notInstalled-toggle")?.expanded).toBe(false);
    expect(app.shows("id:bucket-notInstalled")).toBe(true);
    expect(app.shows("id:bucket-row-notInstalled-kimi")).toBe(false);
    for (const row of expected.runtimes) {
      expect(app.count(`id:runtime-${row.entry}`)).toBe(1);
      expect(app.accessibility(`id:adaptation-${row.entry}`)?.name).toBe("Ready");
      expect(app.shows(`id:runtime-aliases-${row.entry}`)).toBe(true);
      expect(texts).toContain(`aliases: ${row.aliases.join(", ")}`);
    }
    await app.press("id:bucket-notInstalled-toggle");
    await app.waitFor("id:bucket-row-notInstalled-kimi");
    expect(app.accessibility("id:bucket-notInstalled-toggle")?.expanded).toBe(true);
    const expandedTexts = app.texts();
    for (const row of expected.notInstalled) {
      expect(app.count(`id:bucket-row-notInstalled-${row.entry}`)).toBe(1);
      expect(app.shows(`id:adaptation-${row.entry}`)).toBe(true);
      expect(app.accessibility(`id:adaptation-${row.entry}`)?.name).not.toBe("Ready");
      if (row.aliases.length > 0) {
        expect(app.shows(`id:bucket-aliases-notInstalled-${row.entry}`)).toBe(true);
        expect(expandedTexts).toContain(`aliases: ${row.aliases.join(", ")}`);
      } else {
        expect(app.shows(`id:bucket-aliases-notInstalled-${row.entry}`)).toBe(false);
      }
      for (const alias of row.aliases) {
        expect(app.shows(`id:bucket-row-notInstalled-${alias}`)).toBe(false);
      }
    }
    for (const row of expected.attention) {
      expect(app.count(`id:bucket-row-attention-${row.entry}`)).toBe(1);
      expect(app.shows(`id:adaptation-${row.entry}`)).toBe(true);
      expect(app.accessibility(`id:adaptation-${row.entry}`)?.name).not.toBe("Ready");
      if (row.aliases.length > 0) {
        expect(app.shows(`id:bucket-aliases-attention-${row.entry}`)).toBe(true);
        expect(expandedTexts).toContain(`aliases: ${row.aliases.join(", ")}`);
      } else {
        expect(app.shows(`id:bucket-aliases-attention-${row.entry}`)).toBe(false);
      }
      expect(app.shows(`id:attention-retry-${row.entry}`)).toBe(row.retry);
      expect(app.shows(`id:attention-cause-${row.entry}`)).toBe(true);
      expect(app.shows(`id:attention-remediation-${row.entry}`)).toBe(true);
      expect(expandedTexts).toContain(
        row.reason === "untrusted_file"
          ? "Unsafe file permissions or an untrusted executable: the runtime file failed trust checks."
          : "Startup handshake failed: the runtime did not answer, so its capabilities are unconfirmed.",
      );
      expect(expandedTexts).toContain(
        row.reason === "untrusted_file"
          ? "Fix this runtime's file permissions, then press Refresh."
          : "Press Retry to run discovery again.",
      );
      for (const alias of row.aliases) {
        expect(app.shows(`id:bucket-row-attention-${alias}`)).toBe(false);
      }
    }
    for (const selector of suppressed) {
      expect(app.shows(`id:${selector}`)).toBe(false);
    }
  }
  expect(raw.texts()).toEqual(deduped.texts());
});

test("inspection selection disables console, permission and prompt for not-installed and attention rows with bucket-specific probe state", async () => {
  const app = await launchHarness("inspection-matrix");
  await app.waitFor("id:bucket-runtimes", { timeout: 30_000 });
  expect(app.shows("id:bucket-row-notInstalled-kimi")).toBe(false);
  await app.press("id:bucket-notInstalled-toggle");
  await app.waitFor("id:bucket-row-notInstalled-kimi");
  const cases = [
    { bucket: "notInstalled", entry: "kimi", probeLabel: "Probe", probeEnabled: false },
    { bucket: "attention", entry: "grok", probeLabel: "Probe", probeEnabled: false },
    { bucket: "attention", entry: "hermes", probeLabel: "Retry Probe", probeEnabled: true },
  ] as const;
  for (const item of cases) {
    await app.waitFor(`id:bucket-row-${item.bucket}-${item.entry}`, { timeout: 30_000 });
    await app.press(`id:bucket-row-${item.bucket}-${item.entry}`);
    await app.waitUntil(
      () => app.texts().some((text) => text.includes(`${item.entry} · inspection only (no runtime handle)`)),
      { timeout: 5_000 },
    );
    await app.waitFor("id:selected-adaptation-copy");
    const texts = app.texts();
    expect(texts).toContain(
      "Inspection only: no runtime handle; Probe, Open Session and the catalog follow the adaptation status.",
    );
    expect(texts).not.toContain("Select a runtime to inspect capabilities.");
    for (const id of [
      "profile-agentic",
      "profile-pure_reasoning",
      "profile-structured_shot",
      "open-session",
      "close-session",
      "send-button",
      "cancel-button",
      "prompt-input",
      "policy-none",
      "policy-allowAll",
      "policy-default",
      "policy-denyAll",
      "catalog-customize",
      "catalog-refresh",
    ]) {
      expect(app.enabled(`id:${id}`)).toBe(false);
    }
    expect(app.shows("id:consent-provider")).toBe(false);
    expect(app.shows("id:consent-modelId")).toBe(false);
    expect(app.accessibility("id:probe-button")?.name).toBe(item.probeLabel);
    expect(app.enabled("id:probe-button")).toBe(item.probeEnabled);
    if (!item.probeEnabled) expect(texts).not.toContain("Retry Probe");
    expect(app.accessibility("id:catalog-status")?.name).toBe("Unavailable");
  }
});

test("profile selector groups hosts and filters strictly from DTO profiles", async () => {
  const app = await launchHarness("capture");
  await app.waitFor("id:runtime-codex", { timeout: 30_000 });
  await app.waitFor("id:runtime-omp");
  expect(app.shows("id:profile-selector")).toBe(true);
  for (const filter of ["all", "agentic", "structured_shot", "pure_reasoning"]) {
    expect(app.shows(`id:profile-filter-${filter}`)).toBe(true);
  }
  expect(app.texts()).toContain("All");
  expect(app.texts()).toContain("Agentic");
  expect(app.texts()).toContain("Structured Schema Shot");
  expect(app.texts()).toContain("Pure Reasoning");

  // All: one row per host under its primary profile, without secondary sidebar badges.
  expect(app.shows("id:profile-group-agentic")).toBe(true);
  expect(app.shows("id:profile-group-pure_reasoning")).toBe(false);
  expect(app.shows("id:profile-group-structured_shot")).toBe(false);
  expect(app.count("id:runtime-codex")).toBe(1);
  expect(app.count("id:runtime-omp")).toBe(1);
  expect(app.shows("id:profile-badge-codex-structured_shot")).toBe(false);
  expect(app.shows("id:profile-badge-omp-pure_reasoning")).toBe(false);
  expect(app.shows("id:profile-badge-omp-structured_shot")).toBe(false);
  expect(app.accessibility("id:bucket-notInstalled-toggle")?.expanded).toBe(false);

  // Pure Reasoning: strict filter, only omp remains; empty attention is hidden.
  await app.press("id:profile-filter-pure_reasoning");
  await app.waitUntil(() => !app.shows("id:runtime-codex"), { timeout: 5_000 });
  expect(app.shows("id:profile-group-pure_reasoning")).toBe(true);
  expect(app.shows("id:profile-group-agentic")).toBe(false);
  expect(app.shows("id:runtime-omp")).toBe(true);
  expect(app.shows("id:profile-badge-omp-pure_reasoning")).toBe(false);
  expect(app.shows("id:runtime-opencode")).toBe(false);
  expect(app.shows("id:bucket-attention")).toBe(false);
  expect(app.texts()).toContain("Discovered 1 verified · 0 not installed · 0 need attention");

  // Structured Schema Shot: codex and omp, no secondary badge inside a specific Profile tab.
  await app.press("id:profile-filter-structured_shot");
  await app.waitUntil(
    () => app.shows("id:runtime-codex") && app.shows("id:runtime-omp"),
    { timeout: 5_000 },
  );
  expect(app.shows("id:profile-group-structured_shot")).toBe(true);
  expect(app.shows("id:profile-group-agentic")).toBe(false);
  expect(app.count("id:runtime-codex")).toBe(1);
  expect(app.count("id:runtime-omp")).toBe(1);
  expect(app.shows("id:profile-badge-codex-structured_shot")).toBe(false);
  expect(app.shows("id:profile-badge-omp-structured_shot")).toBe(false);
  expect(app.shows("id:runtime-opencode")).toBe(false);

  // Agentic: omp + codex + opencode, not-installed stays collapsed, attention stays conditional.
  await app.press("id:profile-filter-agentic");
  await app.waitUntil(
    () => app.shows("id:runtime-opencode") && app.shows("id:runtime-omp"),
    { timeout: 5_000 },
  );
  expect(app.shows("id:runtime-codex")).toBe(true);
  expect(app.shows("id:profile-badge-codex-structured_shot")).toBe(false);
  expect(app.shows("id:profile-badge-omp-pure_reasoning")).toBe(false);
  expect(app.shows("id:profile-badge-omp-structured_shot")).toBe(false);
  expect(app.accessibility("id:bucket-notInstalled-toggle")?.expanded).toBe(false);
  expect(app.texts()).toContain("Discovered 3 verified · 3 not installed · 3 need attention");
  await app.press("id:bucket-notInstalled-toggle");
  await app.waitFor("id:bucket-row-notInstalled-kimi");

  // All restores single rows without secondary badges.
  await app.press("id:profile-filter-all");
  await app.waitUntil(
    () => app.shows("id:runtime-omp") && app.shows("id:runtime-opencode"),
    { timeout: 5_000 },
  );
  expect(app.count("id:runtime-codex")).toBe(1);
  expect(app.count("id:runtime-omp")).toBe(1);
  expect(app.shows("id:profile-badge-codex-structured_shot")).toBe(false);
  expect(app.shows("id:profile-badge-omp-pure_reasoning")).toBe(false);
  expect(app.shows("id:profile-badge-omp-structured_shot")).toBe(false);
  expect(app.shows("id:profile-group-structured_shot")).toBe(false);
  expect(app.shows("id:bucket-attention")).toBe(true);
});

test("Profile-scoped Inspector renders 5/5 Agentic, 3/3 PureReasoning and 3/3 Structured Schema Shot without noise", async () => {
  const app = await launchHarness("ac5");
  await app.waitFor("id:runtime-codex", { timeout: 30_000 });
  await app.waitFor("id:cap-reason-streaming");

  // Agentic: 5 core capabilities only; codex PureReasoning protocol_unsupported never leaks.
  expect(app.shows("id:inspector-profile-badge-agentic")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-structured_shot")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-pure_reasoning")).toBe(false);
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 5 of 5 capabilities",
  );
  for (const key of ["streaming", "cancel", "permissionPolicy", "mcpInjection", "resume"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("✓");
  }
  for (const key of ["zeroToolSeal", "destinationAttestation", "outputSchema", "deadline"]) {
    expect(app.shows(`id:cap-${key}`)).toBe(false);
  }
  expect(app.texts()).not.toContain("Not possible with this runtime's protocol");

  // Structured Schema Shot: streaming + cancel + outputSchema, no deadline capability row.
  await app.press("id:profile-filter-structured_shot");
  await app.waitFor("id:cap-reason-outputSchema");
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 3 capabilities",
  );
  for (const key of ["streaming", "cancel", "outputSchema"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("✓");
  }
  for (const key of ["permissionPolicy", "resume", "zeroToolSeal", "destinationAttestation", "deadline"]) {
    expect(app.shows(`id:cap-reason-${key}`)).toBe(false);
  }
  expect(app.texts()).not.toContain("Not possible with this runtime's protocol");

  // PureReasoning: only for omp (DTO supportedProfiles).
  await app.press("id:profile-filter-pure_reasoning");
  await app.press("id:runtime-omp");
  await app.waitFor("id:cap-reason-zeroToolSeal");
  expect(app.shows("id:inspector-profile-badge-pure_reasoning")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-agentic")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-structured_shot")).toBe(true);
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 3 capabilities",
  );
  for (const key of ["streaming", "zeroToolSeal", "destinationAttestation"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("✓");
  }
  for (const key of ["cancel", "permissionPolicy", "mcpInjection", "resume", "outputSchema", "deadline"]) {
    expect(app.shows(`id:cap-reason-${key}`)).toBe(false);
  }
  expect(app.texts()).not.toContain("Not possible with this runtime's protocol");

  expect(app.accessibility("id:capability-table-toggle")?.expanded).toBe(false);
  await app.press("id:capability-table-toggle");
  await app.waitFor("id:capability-table");
  expect(app.accessibility("id:capability-table-toggle")?.expanded).toBe(true);
  for (const key of ["streaming", "zeroToolSeal", "destinationAttestation"]) {
    expect(app.count(`id:capability-row-${key}`)).toBe(1);
  }
  for (const key of ["cancel", "permissionPolicy", "outputSchema", "deadline"]) {
    expect(app.shows(`id:capability-row-${key}`)).toBe(false);
  }

  await app.press("id:profile-filter-structured_shot");
  await app.waitFor("id:cap-reason-outputSchema");
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 3 capabilities",
  );
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: structured_shot · profile: structured_shot · driver: omp_structured_shot",
  );
  for (const key of ["streaming", "cancel", "outputSchema"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("✓");
  }
  expect(app.shows("id:cap-reason-deadline")).toBe(false);
});

test("runtimeProfileGroups derives primary groups and strict filters from supportedProfiles", () => {
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME, OMP_RUNTIME, FIXTURE_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("codex"),
      makeAdaptation("omp"),
      makeAdaptation("fixture-scripted"),
    ],
    spellings: [
      { spelling: "codex", entry: "codex" },
      { spelling: "omp", entry: "omp" },
      { spelling: "oh-my-pi", entry: "omp" },
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
    ],
  };
  expect(PROFILE_ORDER).toEqual(["agentic", "structured_shot", "pure_reasoning"]);
  expect(primaryProfile([])).toBe("agentic");
  expect(entryProfiles(discovery, "oh-my-pi")).toEqual([
    "agentic",
    "pure_reasoning",
    "structured_shot",
  ]);
  const entries = (filter: "all" | "agentic" | "structured_shot" | "pure_reasoning") =>
    runtimeProfileGroups(discovery, filter).map((group) => ({
      profile: group.profile,
      entries: group.rows.map((row) => row.entry),
    }));
  expect(entries("all")).toEqual([
    { profile: "agentic", entries: ["codex", "omp", "fixture-scripted"] },
  ]);
  expect(entries("agentic")).toEqual([
    { profile: "agentic", entries: ["codex", "omp", "fixture-scripted"] },
  ]);
  expect(entries("structured_shot")).toEqual([
    { profile: "structured_shot", entries: ["codex", "omp", "fixture-scripted"] },
  ]);
  expect(entries("pure_reasoning")).toEqual([
    { profile: "pure_reasoning", entries: ["omp", "fixture-scripted"] },
  ]);
  expect(
    filterRowsByProfile(canonicalRuntimeRows(discovery), "pure_reasoning").map((row) => row.entry),
  ).toEqual(["omp", "fixture-scripted"]);
});

test("Needs attention group is hidden when no attention rows exist", async () => {
  const app = await launchHarness("catalog-381");
  await app.waitFor("id:runtime-codex", { timeout: 30_000 });
  const texts = app.texts();
  expect(texts).toContain("Runtimes");
  expect(texts).toContain("Not installed");
  expect(texts).toContain("Discovered 1 verified · 0 not installed · 0 need attention");
  expect(texts).not.toContain("Needs attention");
  expect(app.shows("id:bucket-attention")).toBe(false);
  expect(app.accessibility("id:bucket-notInstalled-toggle")?.expanded).toBe(false);
});

test("Needs attention Retry re-runs discovery and untrusted rows have no Retry", async () => {
  const app = await launchHarness("attention-retry");
  await app.waitFor("id:bucket-row-attention-hermes", { timeout: 30_000 });
  expect(app.texts()).toContain("Discovered 0 verified · 0 not installed · 2 need attention");
  expect(app.shows("id:attention-retry-grok")).toBe(false);
  expect(app.shows("id:attention-retry-hermes")).toBe(true);
  await app.press("id:attention-retry-hermes");
  await app.waitFor("id:runtime-hermes", { timeout: 5_000 });
  expect(app.shows("id:bucket-row-attention-hermes")).toBe(false);
  expect(app.shows("id:bucket-row-attention-grok")).toBe(true);
  expect(app.texts()).toContain("Discovered 1 verified · 0 not installed · 1 need attention");
});

test("sidebar labels, cause and remediation localize with locale switches", async () => {
  const app = await launchHarness("discovery-raw");
  await app.waitFor("id:bucket-row-attention-grok", { timeout: 30_000 });
  expect(app.texts()).toContain("Runtimes");
  expect(app.texts()).toContain("Not installed");
  expect(app.texts()).toContain("Needs attention");
  await app.press("id:language-zh-CN");
  await app.waitUntil(
    () => app.texts().includes("运行时") && app.texts().includes("需要处理"),
    { timeout: 5_000 },
  );
  const zh = app.texts();
  expect(zh).toContain("未安装");
  expect(zh).toContain("已发现 1 个已验证 · 3 个未安装 · 3 个需要处理");
  expect(zh).toContain("文件权限不安全或可执行文件不受信任：运行时文件未通过信任检查。");
  expect(zh).toContain("修复该运行时的文件权限，然后按“刷新”。");
  expect(zh).toContain("启动握手失败：运行时没有响应，因此其能力尚未确认。");
  expect(zh).toContain("按“重试”重新运行发现。");
  await app.press("id:language-en");
  await app.waitUntil(
    () =>
      app.texts().includes("Needs attention") &&
      app.texts().includes("Discovered 1 verified · 3 not installed · 3 need attention"),
    { timeout: 5_000 },
  );
  expect(app.texts()).toContain("Runtimes");
});

test("UNSUPPORTED catalog disables the whole Provider & Model card with status tag", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-source", { timeout: 15_000 });
  expect(app.accessibility("id:catalog-status")?.name).toBe("Ready");
  await app.fake("agents-hub", "script", ["catalog unsupported"]);
  await app.press("id:catalog-refresh");
  await app.waitFor("id:catalog-unsupported", { timeout: 15_000 });
  expect(app.accessibility("id:catalog-status")?.name).toBe("Unsupported");
  expect(app.accessibility("id:cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:cap-reason-permissionPolicy")?.name).toBe("✓");
  expect(app.texts()).toContain(
    "Model catalog unavailable for this runtime (UNSUPPORTED). Provider & Model cannot be read; sessions may still be available.",
  );
  for (const id of ["catalog-customize", "catalog-refresh"]) {
    expect(app.enabled(`id:${id}`)).toBe(false);
  }
  const unsupportedTip = await tooltipTexts(app, "id:catalog-refresh");
  expect(unsupportedTip).toContain("Refresh unavailable");
  expect(unsupportedTip).toContain(
    "Model catalog is unsupported for this runtime, so refresh is unavailable.",
  );
  try {
    await app.press("id:language-zh-CN");
    await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "不支持", {
      timeout: 5_000,
    });
  } finally {
    await app.press("id:language-en");
  }
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Unsupported", {
    timeout: 5_000,
  });
  expect(app.shows("id:consent-provider")).toBe(false);
  expect(app.shows("id:consent-modelId")).toBe(false);
  expect(app.shows("id:catalog-search")).toBe(false);
  expect(app.shows("id:catalog-provider-scroll")).toBe(false);
  expect(app.shows("id:catalog-scroll")).toBe(false);
  expect(app.shows("id:catalog-source")).toBe(false);
  expect(app.enabled("id:open-session")).toBe(true);
});

test("catalog badge priority shows loading, refusal, Ready, override hint and displayName search", async () => {
  const app = await launchHarness("catalog-badge-states");
  await app.waitFor("id:catalog-status", { timeout: 30_000 });
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Loading…", {
    timeout: 15_000,
  });
  expect(app.enabled("id:catalog-refresh")).toBe(false);
  const loadingTip = await tooltipTexts(app, "id:catalog-refresh");
  expect(loadingTip).toContain("Refresh unavailable");
  expect(loadingTip).toContain(
    "Model catalog is still loading; refresh is available once loading finishes.",
  );

  await app.host.send("resolve-initial-catalog");
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Ready", {
    timeout: 15_000,
  });
  const enHint =
    "Provider and Model ID overrides remain manually editable; only API and Base URL are read-only.";
  expect(app.accessibility("id:catalog-readonly")?.name).toBe(enHint);
  expect(app.shows("id:catalog-readonly-override-hint")).toBe(false);
  expect(app.enabled("id:consent-provider")).toBe(true);
  expect(app.enabled("id:consent-modelId")).toBe(true);

  await app.clear("id:catalog-search");
  await app.type("id:catalog-search", "Other Pool");
  await app.waitUntil(() => app.accessibility("id:catalog-provider-count")?.name === "1", {
    timeout: 5_000,
  });
  expect(app.accessibility("id:catalog-model-count")?.name).toBe("1");
  await app.clear("id:catalog-search");
  await app.type("id:catalog-search", "alpha turbo");
  await app.waitUntil(() => app.accessibility("id:catalog-model-count")?.name === "1", {
    timeout: 5_000,
  });
  expect(app.shows("id:catalog-model-real-pool-m-alpha")).toBe(true);
  expect(app.shows("id:catalog-model-real-pool-m-beta")).toBe(false);

  try {
    await app.press("id:language-zh-CN");
    await app.waitUntil(
      () =>
        app.accessibility("id:catalog-readonly")?.name ===
        "Provider（提供方）与 Model ID（模型 ID）覆盖仍可手动编辑，仅 API 与 Base URL（基础 URL）为只读。",
      { timeout: 5_000 },
    );
  } finally {
    if (app.shows("id:language-en")) await app.press("id:language-en");
  }

  await app.press("id:catalog-refresh");
  await app.waitFor("id:catalog-refusal", { timeout: 15_000 });
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Refused", {
    timeout: 5_000,
  });
  expect(app.shows("id:catalog-unsupported")).toBe(false);
  try {
    await app.press("id:language-zh-CN");
    await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "被拒绝", {
      timeout: 5_000,
    });
  } finally {
    if (app.shows("id:language-en")) await app.press("id:language-en");
  }
});

test("capability table is collapsed by default and expands to five Agentic user-language rows", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-source", { timeout: 15_000 });
  expect(app.shows("id:capability-table")).toBe(false);
  expect(app.shows("id:capability-row-streaming")).toBe(false);
  expect(app.accessibility("id:capability-table-toggle")?.expanded).toBe(false);
  await app.press("id:capability-table-toggle");
  await app.waitFor("id:capability-table");
  expect(app.accessibility("id:capability-table-toggle")?.expanded).toBe(true);
  const rows = capabilityTableRows();
  expect(rows.map((row) => row.key)).toEqual([
    "streaming",
    "cancel",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]);
  const texts = app.texts();
  for (const header of ["Task", "Current state", "What you can do", "What you cannot do"]) {
    expect(texts).toContain(header);
  }
  for (const row of rows) {
    expect(app.count(`id:capability-row-${row.key}`)).toBe(1);
    const supported = row.key !== "mcpInjection" && row.key !== "resume";
    expect(app.accessibility(`id:capability-state-${row.key}`)?.name).toBe(
      supported ? "✓" : "Not implemented yet (planned)",
    );
    expect(app.shows(`id:capability-reason-${row.key}`)).toBe(!supported);
    expect(row.technicalId.length).toBeGreaterThan(0);
    expect(row.label.length).toBeGreaterThan(0);
    expect(row.onText.length).toBeGreaterThan(0);
    expect(row.offText.length).toBeGreaterThan(0);
    expect(texts).toContain(row.label);
    expect(texts).toContain(row.onText);
    expect(texts).toContain(row.offText);
  }
  expect(app.shows("id:capability-tip-streaming")).toBe(true);
  for (const technicalId of [
    "streaming",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]) {
    expect(texts).not.toContain(technicalId);
  }
  await app.scroll("id:main-scroll", 800);
  const tableTip = await tooltipTexts(app, "id:capability-tip-streaming");
  expect(tableTip).toContain("streaming");
});

test("model selection marker and target summary react to click and Customize drafts", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:catalog-model-fixture-fixture-model", { timeout: 15_000 });
  expect(app.shows("id:catalog-model-selected-fixture-fixture-model")).toBe(true);
  expect(app.accessibility("id:catalog-target-summary")?.name).toBe(
    "Selected: fixture / fixture-model · Loopback default",
  );

  await app.fake("agents-hub", "script", ["catalog customizable"]);
  await app.press("id:catalog-refresh");
  await app.waitUntil(() => app.enabled("id:catalog-customize"), { timeout: 15_000 });
  await app.press("id:catalog-customize");
  expect(app.shows("id:consent-modelId")).toBe(false);
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "http://127.0.0.1:49999/v1");
  expect(app.value("id:consent-baseUrl")).toBe("http://127.0.0.1:49999/v1");
  expect(app.shows("id:catalog-model-selected-fixture-fixture-model")).toBe(false);
  expect(app.accessibility("id:catalog-target-summary")?.name).toBe(
    "Selected: fixture / fixture-model · Customize override",
  );

  await app.press("id:catalog-model-fixture-fixture-model");
  await app.waitFor("id:catalog-model-selected-fixture-fixture-model", { timeout: 5_000 });
  expect(app.shows("id:consent-baseUrl")).toBe(false);
  expect(app.shows("id:consent-modelId")).toBe(false);
  expect(app.accessibility("id:catalog-target-summary")?.name).toBe(
    "Selected: fixture / fixture-model · Loopback default",
  );
});

test("event feed retains a bounded frame window in order", async () => {
  const emitted: FrameView[] = Array.from({ length: 505 }, (_, index) => ({
    kind: "text",
    seq: index + 1,
    delta: `delta-${index + 1}`,
  }));
  const session: FakeSession = {
    turn: async (_request, onFrame) => {
      for (const frame of emitted) onFrame?.(frame);
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: async () => RECLAIM_PROOF,
  };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(), { openSession: async () => session }),
  );
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("fixture-scripted");
  await store.openSession();
  await store.sendPrompt();
  expect(store.outcome()?.stop.reason).toBe("end_turn");
  expect(store.frames().length).toBe(500);
  expect(store.frames()[0].seq).toBe(6);
  expect(store.frames()[499].seq).toBe(505);
  expect(store.frames().every((frame, index) => frame.seq === index + 6)).toBe(true);
  store.dispose();

  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.press("id:profile-pure_reasoning");
  await app.fake("agents-hub", "script", ["structured-events"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.shows("id:event-feed-scroll")).toBe(true);
  expect(app.shows("id:event-feed")).toBe(true);
  expect(app.texts().filter((text) => /^#\d+$/.test(text))).toEqual([
    "#1",
    "#2",
    "#3",
    "#4",
    "#5",
    "#6",
    "#7",
    "#8",
  ]);
  expect(app.accessibility("id:frame-count")?.name).toBe("8 frame(s)");
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
});

test("mounted 381-model catalog renders provider counts, search and selection", async () => {
  const app = await launchHarness("catalog-381");
  await app.waitFor("id:catalog-provider-provider-0", { timeout: 30_000 });
  for (const [provider, count] of [
    ["provider-0", 128],
    ["provider-1", 128],
    ["provider-2", 125],
  ] as const) {
    expect(app.count(`id:catalog-provider-${provider}`)).toBe(1);
    expect(app.accessibility(`id:catalog-provider-${provider}`)?.name).toBe(
      `${provider} · models: ${count}`,
    );
  }
  expect(app.count("id:catalog-provider-scroll")).toBe(1);
  expect(app.count("id:catalog-model-row")).toBe(128);
  expect(app.shows("id:catalog-model-provider-1-model-1-0")).toBe(false);
  expect(app.accessibility("id:catalog-target-summary")?.name).toBe(
    "Selected: Not provided / runtime-managed / Not provided / runtime-managed · Catalog",
  );
  expect(app.shows("id:catalog-model-selected-provider-0-model-0-0")).toBe(false);
  expect(app.shows("id:catalog-destination-info")).toBe(true);
  // Real-mode codex binding supports model selection, so provider/modelId stay editable without Customize.
  expect(app.shows("id:consent-provider")).toBe(true);
  expect(app.shows("id:consent-modelId")).toBe(true);
  expect(app.shows("id:consent-api")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);

  await app.press("id:catalog-provider-provider-1");
  await app.waitUntil(
    () =>
      app.shows("id:catalog-model-provider-1-model-1-0") &&
      !app.shows("id:catalog-model-provider-0-model-0-0"),
    { timeout: 5_000 },
  );
  expect(app.shows("id:catalog-model-provider-2-model-2-0")).toBe(false);
  expect(app.accessibility("id:catalog-target-summary")?.name).toBe(
    "Selected: Not provided / runtime-managed / Not provided / runtime-managed · Catalog",
  );
  expect(app.shows("id:catalog-model-selected-provider-0-model-0-0")).toBe(false);
  await app.press("id:catalog-model-provider-1-model-1-0");
  await app.waitFor("id:catalog-model-selected-provider-1-model-1-0", { timeout: 5_000 });
  await app.waitUntil(
    () =>
      app.accessibility("id:catalog-target-summary")?.name ===
      "Selected: provider-1 / model-1-0 · Catalog",
    { timeout: 5_000 },
  );
  expect(app.shows("id:catalog-model-selected-provider-0-model-0-0")).toBe(false);
  expect(app.value("id:consent-provider")).toBe("provider-1");
  expect(app.value("id:consent-modelId")).toBe("model-1-0");

  await app.type("id:catalog-search", "model-1-127");
  await app.waitUntil(
    () =>
      app.shows("id:catalog-model-provider-1-model-1-127") &&
      app.count("id:catalog-model-row") === 1,
    { timeout: 5_000 },
  );
  expect(app.shows("id:catalog-provider-provider-0")).toBe(false);
  expect(app.shows("id:catalog-provider-provider-2")).toBe(false);
  expect(app.accessibility("id:catalog-provider-provider-1")?.name).toBe(
    "provider-1 · models: 1",
  );
  expect(app.shows("id:catalog-provider-scroll")).toBe(true);
  expect(app.shows("id:catalog-scroll")).toBe(true);
  expect(app.shows("id:catalog-model-provider-0-model-0-0")).toBe(false);
  await app.clear("id:catalog-search");
  await app.waitFor("id:catalog-provider-provider-0");
  await app.waitUntil(() => app.shows("id:catalog-model-provider-1-model-1-0"), {
    timeout: 5_000,
  });

  await app.type("id:catalog-search", "no-such-model");
  await app.waitFor("id:catalog-no-matches", { timeout: 5_000 });
  expect(app.shows("id:catalog-model-provider-0-model-0-0")).toBe(false);
  expect(app.shows("id:catalog-provider-scroll")).toBe(true);
  await app.clear("id:catalog-search");
  await app.waitFor("id:catalog-provider-provider-0");
  await app.waitUntil(() => app.shows("id:catalog-model-provider-1-model-1-0"), {
    timeout: 5_000,
  });

  await app.type("id:catalog-search", "provider-2");
  await app.waitUntil(
    () =>
      app.shows("id:catalog-model-provider-2-model-2-124") &&
      app.count("id:catalog-model-row") === 125,
    { timeout: 5_000 },
  );
  expect(app.shows("id:catalog-provider-provider-0")).toBe(false);
  expect(app.shows("id:catalog-provider-provider-1")).toBe(false);
  expect(app.accessibility("id:catalog-provider-provider-2")?.name).toBe(
    "provider-2 · models: 125",
  );
  expect(app.accessibility("id:catalog-target-summary")?.name).toBe(
    "Selected: provider-1 / model-1-0 · Catalog",
  );
  expect(app.shows("id:catalog-model-provider-0-model-0-0")).toBe(false);
  await app.clear("id:catalog-search");
  await app.waitFor("id:catalog-provider-provider-0");
  await app.waitUntil(() => app.shows("id:catalog-model-provider-1-model-1-0"), {
    timeout: 5_000,
  });
});

test("mounted duplicate provider, model and frame rows preserve duplicate ids", async () => {
  const app = await launchHarness("duplicates");
  await app.waitFor("id:catalog-provider-dup", { timeout: 30_000 });
  expect(app.count("id:catalog-provider-dup")).toBe(2);
  expect(app.count("id:catalog-provider-rail")).toBe(1);
  expect(app.count("id:catalog-model-row")).toBe(2);
  expect(app.count("id:catalog-model-dup-same")).toBe(2);
  const catalogTexts = app.texts();
  expect(catalogTexts.filter((text) => text === "same · a · https://one.invalid/v1").length).toBe(1);
  expect(catalogTexts.filter((text) => text === "same · b · https://two.invalid/v1").length).toBe(1);
  await app.type("id:catalog-search", "same");
  await app.waitUntil(() => app.count("id:catalog-model-dup-same") === 2, { timeout: 5_000 });
  expect(app.count("id:catalog-provider-dup")).toBe(2);
  expect(app.count("id:catalog-model-row")).toBe(2);
  const searchTexts = app.texts();
  expect(searchTexts.filter((text) => text === "same · a · https://one.invalid/v1").length).toBe(1);
  expect(searchTexts.filter((text) => text === "same · b · https://two.invalid/v1").length).toBe(1);
  await app.clear("id:catalog-search");
  await app.waitFor("id:catalog-provider-dup");

  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.count("id:frame-row")).toBe(3);
  const frameTexts = app.texts();
  expect(frameTexts.filter((text) => text === "#1").length).toBe(3);
  expect(frameTexts).toContain("first");
  expect(frameTexts).toContain("second");
  expect(frameTexts).toContain("third");
  expect(app.accessibility("id:frame-count")?.name).toBe("3 frame(s)");
});

test("validateDestination and probeMode enforce loopback, URL and untrusted-probe rules", () => {
  const loop = loopbackDefaults();
  expect(validateDestination(loop, "loopback", "omp")).toBeNull();
  expect(validateDestination({ ...loop, baseUrl: "http://localhost:8888/v1" }, "loopback", "omp")).toBeNull();
  expect(validateDestination({ ...loop, baseUrl: "https://api.example.com/v1" }, "loopback", "omp")).toBe(
    "Loopback mode requires a 127.0.0.1 or localhost URL.",
  );
  expect(validateDestination({ ...loop, baseUrl: "" }, "loopback", "omp")).toBe(
    "Loopback mode requires a 127.0.0.1 or localhost URL.",
  );
  expect(validateDestination({ ...loop, baseUrl: "http://127.0.0.1:9/v1" }, "loopback", null)).toBeNull();
  expect(validateDestination({ ...loop, baseUrl: "https://api.example.com/v1" }, "loopback", null)).toBe(
    "Loopback mode requires a 127.0.0.1 or localhost URL.",
  );
  expect(
    validateDestination({ ...loop, baseUrl: "https://fixture.invalid" }, "loopback", "fixture-scripted"),
  ).toBeNull();
  expect(validateDestination({ ...loop, baseUrl: "" }, "loopback", "fixture-scripted")).toBeNull();
  expect(validateDestination({ ...loop, baseUrl: "not-a-url" }, "loopback", "fixture-scripted")).toBe(
    "Base URL must be an http:// or https:// URL.",
  );
  expect(
    validateDestination({ ...loop, baseUrl: "ftp://example.com/v1" }, "loopback", "fixture-scripted"),
  ).toBe("Base URL must be an http:// or https:// URL.");
  expect(validateDestination({ provider: "", modelId: "", api: "", baseUrl: "" }, "real", "codex")).toBeNull();
  expect(
    validateDestination(
      { provider: "", modelId: "", api: "", baseUrl: "https://api.example.com/v1" },
      "real",
      "codex",
    ),
  ).toBeNull();
  expect(
    validateDestination({ provider: "", modelId: "", api: "", baseUrl: "not-a-url" }, "real", "codex"),
  ).toBe("Base URL must be an http:// or https:// URL.");
  expect(
    validateDestination({ ...loop, baseUrl: "http://127.0.0.1:65536/v1" }, "loopback", "omp"),
  ).toBe("Base URL must be an http:// or https:// URL.");
  expect(
    validateDestination({ ...loop, baseUrl: "http://localhost:65536/v1" }, "loopback", null),
  ).toBe("Base URL must be an http:// or https:// URL.");
  expect(
    validateDestination(
      { provider: "", modelId: "", api: "", baseUrl: "http://127.0.0.1:65536/v1" },
      "real",
      "codex",
    ),
  ).toBe("Base URL must be an http:// or https:// URL.");
  expect(probeMode("probe_failed", false, "untrusted_file")).toBe("disabled");
  expect(probeMode("probe_failed", false, "discovery_probe_failed")).toBe("retry");
  expect(probeMode("probe_failed", false)).toBe("retry");
});

test("support DTO maps reason categories and profile-scoped tasks stay exact", () => {
  expect(taskReasonCategory("supported")).toBe("supported");
  expect(taskReasonCategory("not_implemented")).toBe("not-implemented");
  expect(taskReasonCategory("protocol_unsupported")).toBe("protocol-unsupported");
  expect(taskReasonCategory("unobserved")).toBe("unobserved");
  expect(taskReasonCategory(null)).toBe("unobserved");

  const mixedSupport: CapabilitySupportView = {
    streaming: "supported",
    cancel: "unobserved",
    permissionPolicy: "not_implemented",
    mcpInjection: "protocol_unsupported",
    resume: "not_implemented",
  };
  const tasks = capabilityTasks(
    mixedSupport,
    "agentic",
    null,
    MIXED_PURE_SUPPORT,
    READY_STRUCTURED_SHOT_SUPPORT,
  );
  const byKey = (rows: UserTaskRow[], key: string) => rows.find((row) => row.key === key);
  expect(tasks.map((row) => row.key)).toEqual([
    "streaming",
    "cancel",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]);
  expect(byKey(tasks, "streaming")).toMatchObject({ status: "supported", category: "supported" });
  expect(byKey(tasks, "cancel")).toMatchObject({ status: "blocked", category: "unobserved" });
  expect(byKey(tasks, "permissionPolicy")?.category).toBe("not-implemented");
  expect(byKey(tasks, "mcpInjection")?.category).toBe("protocol-unsupported");
  expect(byKey(tasks, "resume")?.category).toBe("not-implemented");
  for (const absent of [
    "agentic",
    "pureReasoning",
    "zeroToolSeal",
    "destinationAttestation",
    "outputSchema",
    "deadline",
  ]) {
    expect(byKey(tasks, absent)).toBe(undefined);
  }

  const pureTasks = capabilityTasks(
    OMP_SUPPORT,
    "pure_reasoning",
    null,
    READY_PURE_SUPPORT,
    UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
  );
  expect(pureTasks.map((row) => row.key)).toEqual([
    "streaming",
    "zeroToolSeal",
    "destinationAttestation",
  ]);
  expect(pureTasks.every((row) => row.category === "supported")).toBe(true);

  const blockedPure = capabilityTasks(
    READY_SUPPORT,
    "pure_reasoning",
    null,
    {
      ...READY_PURE_SUPPORT,
      zeroToolSeal: "not_implemented",
    },
    UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
  );
  expect(byKey(blockedPure, "zeroToolSeal")?.category).toBe("not-implemented");
  expect(byKey(blockedPure, "streaming")?.category).toBe("supported");
  const mixedPure = capabilityTasks(
    READY_SUPPORT,
    "pure_reasoning",
    null,
    MIXED_PURE_SUPPORT,
    UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
  );
  expect(byKey(mixedPure, "zeroToolSeal")?.category).toBe("protocol-unsupported");
  expect(byKey(mixedPure, "destinationAttestation")?.category).toBe("unobserved");

  const structuredShotTasks = capabilityTasks(
    READY_SUPPORT,
    "structured_shot",
    null,
    UNOBSERVED_PURE_SUPPORT,
    READY_STRUCTURED_SHOT_SUPPORT,
  );
  expect(structuredShotTasks.map((row) => row.key)).toEqual([
    "streaming",
    "cancel",
    "outputSchema",
  ]);
  expect(structuredShotTasks.every((row) => row.category === "supported")).toBe(true);
  expect(byKey(structuredShotTasks, "deadline")).toBe(undefined);
  expect(Object.keys(UNOBSERVED_STRUCTURED_SHOT_SUPPORT)).toEqual(["outputSchema"]);

  const partialStructuredShotTasks = capabilityTasks(
    READY_SUPPORT,
    "structured_shot",
    null,
    UNOBSERVED_PURE_SUPPORT,
    PARTIAL_STRUCTURED_SHOT_SUPPORT,
  );
  expect(byKey(partialStructuredShotTasks, "streaming")?.category).toBe("supported");
  expect(byKey(partialStructuredShotTasks, "cancel")?.category).toBe("supported");
  expect(byKey(partialStructuredShotTasks, "outputSchema")?.category).toBe("not-implemented");
  expect(byKey(partialStructuredShotTasks, "deadline")).toBe(undefined);

  const unconfirmedAgentic = capabilityTasks(
    { ...READY_SUPPORT, streaming: "unobserved", cancel: "not_implemented" },
    "agentic",
  );
  expect(byKey(unconfirmedAgentic, "streaming")?.category).toBe("unobserved");
  expect(byKey(unconfirmedAgentic, "cancel")?.category).toBe("not-implemented");

  expect(inspectorProfile("all", profilesForEntry("codex"))).toBe("agentic");
  expect(inspectorProfile("structured_shot", profilesForEntry("codex"))).toBe("structured_shot");
  expect(inspectorProfile("pure_reasoning", profilesForEntry("codex"))).toBe("agentic");
  expect(inspectorProfile("all", ["pure_reasoning"])).toBe("pure_reasoning");
  expect(inspectorProfile("structured_shot", ["pure_reasoning"])).toBe("pure_reasoning");
  expect(inspectorProfile("pure_reasoning", ["pure_reasoning"])).toBe("pure_reasoning");

  const failed = capabilityTasks(mixedSupport, "agentic", "failed");
  expect(failed.length).toBe(5);
  expect(failed.every((row) => row.category === "failed" && row.status === "blocked")).toBe(true);
  const notInstalled = capabilityTasks(mixedSupport, "agentic", "not-installed");
  expect(notInstalled.every((row) => row.category === "not-installed")).toBe(true);

  expect(
    capabilitySummary(
      OMP_SUPPORT,
      "pure_reasoning",
      null,
      READY_PURE_SUPPORT,
      UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({ ready: true, supported: 3, total: 3 });
  expect(capabilitySummary(READY_SUPPORT, "agentic")).toEqual({
    ready: true,
    supported: 3,
    total: 5,
  });
  expect(
    capabilitySummary(
      READY_SUPPORT,
      "structured_shot",
      null,
      UNOBSERVED_PURE_SUPPORT,
      READY_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({
    ready: true,
    supported: 3,
    total: 3,
  });
  expect(
    capabilitySummary(
      READY_SUPPORT,
      "structured_shot",
      null,
      UNOBSERVED_PURE_SUPPORT,
      PARTIAL_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({
    ready: true,
    supported: 2,
    total: 3,
  });
  expect(
    capabilitySummary(
      OMP_SUPPORT,
      "pure_reasoning",
      "failed",
      READY_PURE_SUPPORT,
      UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({ ready: false, supported: 0, total: 3 });
  expect(
    capabilitySummary(
      OMP_SUPPORT,
      "pure_reasoning",
      "not-installed",
      READY_PURE_SUPPORT,
      UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({ ready: false, supported: 0, total: 3 });
  expect(
    capabilitySummary(
      OMP_SUPPORT,
      "pure_reasoning",
      "not-implemented",
      READY_PURE_SUPPORT,
      UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({ ready: false, supported: 0, total: 3 });
  expect(
    capabilitySummary(
      { ...READY_SUPPORT, streaming: "unobserved" },
      "agentic",
      null,
      READY_PURE_SUPPORT,
      UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    ),
  ).toEqual({ ready: false, supported: 2, total: 5 });

  const rows = capabilityTableRows();
  expect(rows.map((row) => row.key)).toEqual([
    "streaming",
    "cancel",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]);
  expect(capabilityTableRows("pure_reasoning").map((row) => row.key)).toEqual([
    "streaming",
    "zeroToolSeal",
    "destinationAttestation",
  ]);
  expect(capabilityTableRows("structured_shot").map((row) => row.key)).toEqual([
    "streaming",
    "cancel",
    "outputSchema",
  ]);
  expect(capabilityTableRows("structured_shot").some((row) => row.key === "deadline")).toBe(false);
  for (const row of [
    ...rows,
    ...capabilityTableRows("pure_reasoning"),
    ...capabilityTableRows("structured_shot"),
  ]) {
    expect(row.label.length).toBeGreaterThan(0);
    expect(row.onText.length).toBeGreaterThan(0);
    expect(row.offText.length).toBeGreaterThan(0);
    expect(row.onText).not.toBe(row.offText);
    expect(row.label).not.toBe(row.technicalId);
  }
});

test("Inspector renders support categories with header status and technical-id tooltips", async () => {
  const app = await launchHarness("support-mixed");
  await app.waitFor("id:cap-reason-streaming", { timeout: 30_000 });
  const texts = app.texts();
  expect(texts).toContain("Ready to chat · 1 of 5 capabilities");
  for (const label of [
    "Chat with streaming replies",
    "Stop a reply mid-way",
    "Permission mode: deny all / allow all",
    "Attach MCP tool servers",
    "Resume an earlier conversation",
  ]) {
    expect(texts).toContain(label);
  }
  for (const hidden of [
    "Isolated no-tools reasoning",
    "Use tools in an agent session",
    "Keep isolated turns free of tools and history",
    "Verify the destination before each prompt",
    "Get a structured reply",
    "Finish within the time limit",
  ]) {
    expect(texts).not.toContain(hidden);
  }
  for (const technicalId of [
    "streaming",
    "cancel",
    "permissionPolicy",
    "mcpInjection",
    "resume",
  ]) {
    expect(texts).not.toContain(technicalId);
  }
  expect(app.accessibility("id:cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:cap-reason-cancel")?.name).toBe(
    "Not confirmed on this machine — click Probe",
  );
  expect(app.accessibility("id:cap-reason-permissionPolicy")?.name).toBe(
    "Not implemented yet (planned)",
  );
  expect(app.accessibility("id:cap-reason-mcpInjection")?.name).toBe(
    "Not possible with this runtime's protocol",
  );
  expect(app.accessibility("id:cap-reason-resume")?.name).toBe(
    "Not implemented yet (planned)",
  );
  expect(app.shows("id:cap-reason-zeroToolSeal")).toBe(false);
  expect(app.shows("id:cap-reason-agentic")).toBe(false);
  const techTip = await tooltipTexts(app, "id:cap-streaming");
  expect(techTip).toContain("streaming");

  await app.press("id:probe-button");
  await app.waitFor("id:probe-result", { timeout: 15_000 });
  expect(app.accessibility("id:probe-cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-cancel")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-permissionPolicy")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-mcpInjection")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-resume")?.name).toBe(
    "Not implemented yet (planned)",
  );
  expect(app.shows("id:probe-cap-reason-zeroToolSeal")).toBe(false);
  expect(app.shows("id:probe-cap-reason-outputSchema")).toBe(false);
});

test("inspection selections render Not installed and failure categories with cause", async () => {
  const app = await launchHarness("inspection-matrix");
  await app.waitFor("id:bucket-runtimes", { timeout: 30_000 });
  await app.press("id:bucket-notInstalled-toggle");
  await app.waitFor("id:bucket-row-notInstalled-kimi");
  await app.press("id:bucket-row-notInstalled-kimi");
  await app.waitFor("id:cap-reason-streaming");
  const taskKeys = ["streaming", "cancel", "permissionPolicy", "mcpInjection", "resume"];
  for (const key of taskKeys) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("Not installed");
  }
  expect(app.shows("id:cap-reason-zeroToolSeal")).toBe(false);
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Not ready to chat · 0 of 5 capabilities",
  );
  expect(app.shows("id:inspector-task-cause")).toBe(false);

  await app.press("id:bucket-row-attention-grok");
  await app.waitUntil(() => app.texts().includes("Failed on this machine"), { timeout: 5_000 });
  for (const key of taskKeys) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("Failed on this machine");
  }
  expect(app.shows("id:inspector-task-cause")).toBe(true);
  expect(app.texts()).toContain("The runtime file failed trust checks.");
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Not ready to chat · 0 of 5 capabilities",
  );

  await app.press("id:bucket-row-attention-hermes");
  await app.waitUntil(
    () => app.texts().includes("Probe failed: capabilities are unconfirmed. Probe again."),
    { timeout: 5_000 },
  );
  expect(app.accessibility("id:cap-reason-streaming")?.name).toBe("Failed on this machine");
});

test("driver_not_registered inspection stays neutral and not-ready", async () => {
  const app = await launchHarness("driver-not-registered");
  await app.waitFor("id:bucket-runtimes", { timeout: 30_000 });
  await app.press("id:bucket-notInstalled-toggle");
  await app.waitFor("id:bucket-row-notInstalled-devin");
  await app.press("id:bucket-row-notInstalled-devin");
  await app.waitFor("id:cap-reason-streaming");
  const taskKeys = ["streaming", "cancel", "permissionPolicy", "mcpInjection", "resume"];
  const texts = app.texts();
  expect(texts).not.toContain("Failed on this machine");
  expect(app.shows("id:inspector-task-cause")).toBe(false);
  for (const key of taskKeys) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("Not implemented yet (planned)");
  }
  expect(texts).toContain("No headless driver is registered for this runtime in this build.");
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Not ready to chat · 0 of 5 capabilities",
  );
});

test("untrusted and probe_failed inspection states stay handle-less and disable session controls", async () => {
  const discovery: DiscoveryView = {
    runtimes: [],
    notInstalled: ["kimi"],
    probeFailed: ["hermes"],
    probeFailedReasons: [],
    untrusted: ["grok"],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("kimi", { status: "unadapted", reason: "not_installed" }),
      makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
      makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
    ],
    spellings: [
      { spelling: "kimi", entry: "kimi" },
      { spelling: "hermes", entry: "hermes" },
      { spelling: "grok", entry: "grok" },
    ],
  };
  const store = createStore(async () => fakeHub(discovery));
  await store.discover();
  await settle();
  expect(store.selectedRuntime()).toBe(null);
  for (const [entry, reason] of [
    ["grok", "untrusted_file"],
    ["hermes", "discovery_probe_failed"],
  ] as const) {
    store.selectInspection(entry);
    expect(store.selected()).toEqual({ entry, spelling: entry, handle: null });
    expect(store.selectedRuntime()).toBe(null);
    expect(store.capabilities()).toBe(null);
    expect(store.sessionOpen()).toBe(false);
    const adaptation = adaptationFor(store.discovery(), entry);
    expect(adaptation?.status).toBe("probe_failed");
    expect(adaptation?.reason).toBe(reason);
    expect(adaptationControls(adaptation?.status ?? null)).toEqual({ probe: true, session: false });
    expect(probeMode(adaptation?.status ?? null, store.selectedRuntime() !== null, adaptation?.reason)).toBe(
      reason === "untrusted_file" ? "disabled" : "retry",
    );
  }
  store.selectInspection("kimi");
  expect(adaptationControls("unadapted")).toEqual({ probe: false, session: false });
  expect(probeMode("unadapted", false, "not_installed")).toBe("disabled");
  store.dispose();
});

test("stale discover completions cannot overwrite newer discovery or selection", async () => {
  const first = deferred<DiscoveryView>();
  const second = deferred<DiscoveryView>();
  const initial: DiscoveryView = {
    runtimes: [{ handle: "rt_00000000000000000000000000000010", entry: "initial-runtime" }],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("initial-runtime")],
    spellings: [{ spelling: "initial-runtime", entry: "initial-runtime" }],
  };
  const older: DiscoveryView = {
    runtimes: [{ handle: "rt_00000000000000000000000000000011", entry: "older-runtime" }],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("older-runtime")],
    spellings: [{ spelling: "older-runtime", entry: "older-runtime" }],
  };
  const newer: DiscoveryView = {
    runtimes: [{ handle: "rt_00000000000000000000000000000012", entry: "newer-runtime" }],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("newer-runtime")],
    spellings: [{ spelling: "newer-runtime", entry: "newer-runtime" }],
  };
  let calls = 0;
  const hub = fakeHub(initial, {
    discover: () => {
      calls += 1;
      if (calls === 1) return Promise.resolve(initial);
      if (calls === 2) return first.promise;
      return second.promise;
    },
  });
  const store = createStore(async () => hub);
  await store.discover();
  await settle();
  expect(store.selected()?.entry).toBe("initial-runtime");
  const staleRun = store.discover();
  await settle();
  const freshRun = store.discover();
  await settle();
  expect(calls).toBe(3);
  second.resolve(newer);
  await freshRun;
  expect(store.discovery()).toEqual(newer);
  expect(store.selected()?.entry).toBe("newer-runtime");
  first.resolve(older);
  await staleRun;
  expect(store.discovery()).toEqual(newer);
  expect(store.selected()?.entry).toBe("newer-runtime");
  store.dispose();
});

test("discovery completion does not replace selection while a session is opening", async () => {
  const openGate = deferred<FakeSession>();
  const discoverGate = deferred<DiscoveryView>();
  const initial = readyDiscovery();
  const different: DiscoveryView = {
    runtimes: [{ handle: "rt_00000000000000000000000000000021", entry: "other-runtime" }],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("other-runtime")],
    spellings: [{ spelling: "other-runtime", entry: "other-runtime" }],
  };
  let calls = 0;
  const hub = fakeHub(initial, {
    discover: () => {
      calls += 1;
      return calls === 1 ? Promise.resolve(initial) : discoverGate.promise;
    },
    openSession: () => openGate.promise,
  });
  const store = createStore(async () => hub);
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("fixture-scripted");
  const openingRun = store.openSession();
  expect(store.opening()).toBe(true);
  const discoverRun = store.discover();
  discoverGate.resolve(different);
  await discoverRun;
  expect(store.opening()).toBe(true);
  expect(store.selected()?.entry).toBe("fixture-scripted");
  expect(store.discovery()).toEqual(different);
  openGate.resolve({ close: async () => RECLAIM_PROOF });
  await openingRun;
  expect(store.sessionOpen()).toBe(true);
  await store.closeSession();
  store.dispose();
});

test("sendPrompt refuses while a session is closing", async () => {
  const closeGate = deferred<ReclaimProofView>();
  let turnCalls = 0;
  const session: FakeSession = {
    turn: async () => {
      turnCalls += 1;
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: () => closeGate.promise,
  };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(), { openSession: async () => session }),
  );
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  const closingRun = store.closeSession();
  expect(store.closing()).toBe(true);
  await store.sendPrompt();
  expect(turnCalls).toBe(0);
  expect(store.sending()).toBe(false);
  expect(store.frames().length).toBe(0);
  expect(store.turnRefusal()).toBe(null);
  closeGate.resolve(RECLAIM_PROOF);
  await closingRun;
  expect(store.sessionOpen()).toBe(false);
  expect(store.reclaim()).toEqual(RECLAIM_PROOF);
  store.dispose();
});

test("stale loadCatalog completions cannot clobber an open session or a newer selection", async () => {
  const runtimeA: RuntimeView = {
    handle: "rt_00000000000000000000000000000031",
    entry: "alpha-runtime",
  };
  const runtimeB: RuntimeView = {
    handle: "rt_00000000000000000000000000000032",
    entry: "beta-runtime",
  };
  const discovery: DiscoveryView = {
    runtimes: [runtimeA, runtimeB],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("alpha-runtime", { catalogAvailable: true, catalogSource: "cli_recipe" }),
      makeAdaptation("beta-runtime", { catalogAvailable: true, catalogSource: "cli_recipe" }),
    ],
    spellings: [
      { spelling: "alpha-runtime", entry: "alpha-runtime" },
      { spelling: "beta-runtime", entry: "beta-runtime" },
    ],
  };
  const catalogA = makeCatalog({
    providers: [
      makeProvider({
        id: "alpha",
        models: [makeModel({ modelId: "a1", api: "a", baseUrl: "https://alpha.invalid/v1" })],
      }),
    ],
  });
  const catalogB = makeCatalog({
    providers: [
      makeProvider({
        id: "beta",
        models: [makeModel({ modelId: "b1", api: "b", baseUrl: "https://beta.invalid/v1" })],
      }),
    ],
  });
  const firstA = deferred<ModelCatalogView>();
  const secondA = deferred<ModelCatalogView>();
  let alphaCalls = 0;
  const hub = fakeHub(discovery, {
    listModels: (runtime) => {
      if (runtime.entry === "beta-runtime") return Promise.resolve(catalogB);
      alphaCalls += 1;
      return alphaCalls === 1 ? firstA.promise : secondA.promise;
    },
    openSession: async () => ({ close: async () => RECLAIM_PROOF }),
  });
  const store = createStore(async () => hub);
  await store.discover();
  await settle();
  expect(store.selectedRuntime()?.entry).toBe("alpha-runtime");
  expect(store.catalogLoading()).toBe(true);

  store.selectRuntime(runtimeB, "real");
  expect(store.selectedRuntime()?.entry).toBe("beta-runtime");
  await settle();
  expect(store.catalog()?.providers[0].id).toBe("beta");
  expect(store.effectiveConsent().provider).toBe("");
  store.selectCatalogDestination({
    provider: "beta",
    modelId: "b1",
    api: "b",
    baseUrl: "https://beta.invalid/v1",
  });
  firstA.resolve(catalogA);
  await settle();
  expect(store.catalog()?.providers[0].id).toBe("beta");
  expect(store.effectiveConsent().provider).toBe("beta");

  store.selectRuntime(runtimeA, "real");
  expect(store.catalog()).toBe(null);
  expect(store.catalogLoading()).toBe(true);
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  secondA.resolve(catalogA);
  await settle();
  expect(store.catalog()).toBe(null);
  expect(store.effectiveConsent().provider).toBe("");
  await store.closeSession();
  store.dispose();
});

test("stale cancelTurn rejection does not set turnRefusal", async () => {
  const cancelGate = deferred<void>();
  let turnCalls = 0;
  const session: FakeSession = {
    turn: async () => {
      turnCalls += 1;
      return { stop: { reason: "end_turn" }, usage: null };
    },
    cancel: () => cancelGate.promise,
    close: async () => RECLAIM_PROOF,
  };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(), { openSession: async () => session }),
  );
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  await store.openSession();
  const firstSend = store.sendPrompt();
  expect(store.sending()).toBe(true);
  const cancelRun = store.cancelTurn();
  await firstSend;
  expect(turnCalls).toBe(1);
  expect(store.turnRefusal()).toBe(null);
  await store.sendPrompt();
  expect(turnCalls).toBe(2);
  expect(store.sending()).toBe(false);
  cancelGate.reject(new Error("stale cancel refusal"));
  await cancelRun;
  expect(store.turnRefusal()).toBe(null);
  expect(store.cancelling()).toBe(false);
  await store.closeSession();
  store.dispose();
});

test("selection and mode changes are ignored during open and close transitions", async () => {
  const runtimeA: RuntimeView = {
    handle: "rt_00000000000000000000000000000041",
    entry: "runtime-a",
  };
  const runtimeB: RuntimeView = {
    handle: "rt_00000000000000000000000000000042",
    entry: "runtime-b",
  };
  const discovery: DiscoveryView = {
    runtimes: [runtimeA, runtimeB],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("runtime-a"), makeAdaptation("runtime-b")],
    spellings: [
      { spelling: "runtime-a", entry: "runtime-a" },
      { spelling: "runtime-b", entry: "runtime-b" },
    ],
  };
  const openGate = deferred<FakeSession>();
  const closeGate = deferred<ReclaimProofView>();
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: () => openGate.promise,
    }),
  );
  await store.discover();
  await settle();
  expect(store.selected()?.entry).toBe("runtime-a");
  const openingRun = store.openSession();
  expect(store.opening()).toBe(true);
  store.selectRuntime(runtimeB, "real");
  store.selectInspection("runtime-b");
  store.chooseMode("loopback");
  expect(store.selected()?.entry).toBe("runtime-a");
  expect(store.mode()).toBe("real");
  openGate.resolve({ close: () => closeGate.promise });
  await openingRun;
  expect(store.opening()).toBe(false);
  expect(store.sessionOpen()).toBe(true);
  store.selectRuntime(runtimeB, "real");
  store.chooseMode("loopback");
  expect(store.selected()?.entry).toBe("runtime-a");
  expect(store.mode()).toBe("real");
  const closingRun = store.closeSession();
  expect(store.closing()).toBe(true);
  store.selectRuntime(runtimeB, "real");
  store.selectInspection("runtime-b");
  store.chooseMode("loopback");
  expect(store.selected()?.entry).toBe("runtime-a");
  expect(store.mode()).toBe("real");
  closeGate.resolve(RECLAIM_PROOF);
  await closingRun;
  expect(store.sessionOpen()).toBe(false);
  store.selectRuntime(runtimeB, "real");
  expect(store.selected()?.entry).toBe("runtime-b");
  store.dispose();
});

test("resetTarget clears frames, outcome, reclaim and refusal state", async () => {
  const discovery: DiscoveryView = {
    runtimes: [FIXTURE_RUNTIME],
    notInstalled: ["grok"],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("fixture-scripted"),
      makeAdaptation("grok", { status: "unadapted", reason: "not_installed" }),
    ],
    spellings: [
      { spelling: "fixture-scripted", entry: "fixture-scripted" },
      { spelling: "grok", entry: "grok" },
    ],
  };
  const session: FakeSession = {
    turn: async (_request, onFrame) => {
      onFrame?.({ kind: "text", seq: 1, delta: "hello" });
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: async () => RECLAIM_PROOF,
  };
  const store = createStore(async () => fakeHub(discovery, { openSession: async () => session }));
  store.chooseMode("loopback");
  await store.discover();
  await settle();
  await store.openSession();
  await store.sendPrompt();
  expect(store.frames().length).toBe(1);
  expect(store.outcome()?.stop.reason).toBe("end_turn");
  await store.closeSession();
  expect(store.reclaim()).toEqual(RECLAIM_PROOF);
  expect(store.sessionOpen()).toBe(false);
  store.openRefusal.set({ code: "INVALID_INPUT", message: "open refused", promptDispatched: false });
  store.turnRefusal.set({ code: "INVALID_INPUT", message: "turn refused", promptDispatched: false });
  store.closeRefusal.set({ code: "INVALID_INPUT", message: "close refused", promptDispatched: false });
  store.probe.set({
    runtime: FIXTURE_RUNTIME,
    driver: "acp",
    profile: "agentic",
    negotiated: READY_CAPABILITIES,
    support: READY_SUPPORT,
    supportedProfiles: profilesForEntry(FIXTURE_RUNTIME.entry),
    pureReasoningSupport: READY_PURE_SUPPORT,
    structuredShotSupport: UNOBSERVED_STRUCTURED_SHOT_SUPPORT,
    hostAuth: "unobserved",
    handshakeMs: 1,
  });
  store.selectInspection("grok");
  expect(store.frames()).toEqual([]);
  expect(store.outcome()).toBe(null);
  expect(store.reclaim()).toBe(null);
  expect(store.openRefusal()).toBe(null);
  expect(store.turnRefusal()).toBe(null);
  expect(store.closeRefusal()).toBe(null);
  expect(store.probe()).toBe(null);
  expect(store.capabilities()).toBe(null);
  expect(store.catalog()).toBe(null);
  expect(store.effectiveConsent()).toEqual({ provider: "", modelId: "", api: "", baseUrl: "" });
  expect(store.selected()).toEqual({ entry: "grok", spelling: "grok", handle: null });
  store.dispose();
});

test("loopback mode resets unsupported structured_shot profiles and never autofills destinations for uninstalled inspection", async () => {
  const discovery: DiscoveryView = {
    runtimes: [OMP_RUNTIME],
    notInstalled: ["grok"],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("omp"),
      makeAdaptation("grok", { status: "unadapted", reason: "not_installed" }),
    ],
    spellings: [
      { spelling: "omp", entry: "omp" },
      { spelling: "grok", entry: "grok" },
    ],
  };
  const store = createStore(async () => fakeHub(discovery));
  await store.discover();
  await settle();
  expect(store.mode()).toBe("real");
  expect(store.selectedRuntime()?.entry).toBe("omp");
  store.profile.set("structured_shot");
  store.chooseMode("loopback");
  await settle();
  expect(store.mode()).toBe("loopback");
  expect(store.selectedRuntime()?.entry).toBe("omp");
  expect(store.profile()).toBe("pure_reasoning");
  expect(store.effectiveConsent().baseUrl).toBe("http://127.0.0.1:43117/v1");
  store.selectInspection("grok");
  expect(store.selected()).toEqual({ entry: "grok", spelling: "grok", handle: null });
  expect(store.selectedRuntime()).toBe(null);
  expect(store.effectiveConsent()).toEqual({ provider: "", modelId: "", api: "", baseUrl: "" });
  expect(store.customizeError()).toBe(null);
  store.dispose();

  const fixtureStore = createStore(async () => fakeHub(readyDiscovery()));
  await fixtureStore.discover();
  await settle();
  fixtureStore.profile.set("structured_shot");
  fixtureStore.chooseMode("loopback");
  await settle();
  expect(fixtureStore.profile()).toBe("structured_shot");
  fixtureStore.dispose();
});

test("customize destination validation rejects invalid URLs before opening and locks edits during sessions", async () => {
  const discovery: DiscoveryView = {
    runtimes: [OMP_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("omp")],
    spellings: [{ spelling: "omp", entry: "omp" }],
  };
  const catalog = makeCatalog({
    providers: [
      makeProvider({
        id: "omp",
        models: [
          makeModel({
            modelId: "m1",
            api: "openai-completions",
            baseUrl: "http://127.0.0.1:43117/v1",
          }),
        ],
      }),
    ],
    customizable: true,
    readonlyReason: null,
  });
  const store = createStore(async () =>
    fakeHub(discovery, {
      catalog,
      openSession: async () => ({ close: async () => RECLAIM_PROOF }),
    }),
  );
  await store.discover();
  await settle();
  store.chooseMode("loopback");
  await settle();
  expect(store.catalog()?.customizable).toBe(true);
  expect(store.inputsEditable()).toBe(false);
  store.toggleCustomize();
  expect(store.inputsEditable()).toBe(true);
  store.editDestination("baseUrl", "https://api.example.com/v1");
  expect(store.customizeError()).toBe("Loopback mode requires a 127.0.0.1 or localhost URL.");
  expect(store.effectiveConsent().baseUrl).toBe("https://api.example.com/v1");
  await store.openSession();
  expect(store.sessionOpen()).toBe(false);
  expect(store.openRefusal()).toEqual({
    code: "INVALID_INPUT",
    message: "Loopback mode requires a 127.0.0.1 or localhost URL.",
    promptDispatched: false,
  });
  store.editDestination("baseUrl", "http://127.0.0.1:43117/v1");
  expect(store.customizeError()).toBe(null);
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  expect(store.destinationFieldEditable("baseUrl")).toBe(false);
  expect(store.destinationFieldEditable("api")).toBe(false);
  store.editDestination("baseUrl", "https://api.example.com/v1");
  expect(store.effectiveConsent().baseUrl).toBe("http://127.0.0.1:43117/v1");
  expect(store.customizeError()).toBe(null);
  await store.closeSession();
  store.dispose();
});

test("language switch en -> zh-CN -> en localizes copy while testIDs and protocol literals stay", async () => {
  const app = await launch();
  try {
    await app.press("id:mode-loopback");
    await app.press("id:runtime-fixture-scripted");
    await app.waitFor("id:catalog-source", { timeout: 15_000 });
    for (const text of [
      "agents-hub workbench",
      "Read-only: Fixture-managed destination",
      "Driver registered and runtime discovered; per-capability support is shown in the task list.",
      "Ready to chat · 3 of 5 capabilities",
      "Chat with streaming replies",
      "Not implemented yet (planned)",
    ]) {
      expect(app.texts()).toContain(text);
    }

    await app.press("id:language-zh-CN");
    await app.waitUntil(
      () =>
        app.texts().includes("agents-hub 工作台") &&
        app.texts().includes("只读：夹具管理目的地"),
      { timeout: 5_000 },
    );
    const zhTexts = app.texts();
    for (const text of [
      "全部",
      "智能体",
      "结构化 Schema 单轮",
      "纯推理",
      "发现",
      "运行时检查器",
      "能力说明表",
      "只读：夹具管理目的地",
      "已注册驱动并发现运行时；各项能力支持情况见任务列表。",
      "可以开始聊天 · 5 项能力中 3 项可用",
      "流式回复聊天",
      "尚未实现（计划中）",
      "已选择：fixture / fixture-model · 回环默认值",
      "目的地：提供方 fixture · 模型 fixture-model · API fixture · 基础 URL https://fixture.invalid",
    ]) {
      expect(zhTexts).toContain(text);
    }
    for (const absent of ["Read-only: Fixture-managed destination", "Selected: fixture / fixture-model"]) {
      expect(zhTexts).not.toContain(absent);
    }
    for (const id of [
      "discovery-panel",
      "runtime-fixture-scripted",
      "mode-loopback",
      "profile-filter-all",
      "profile-agentic",
      "profile-pure_reasoning",
      "profile-structured_shot",
      "policy-none",
      "policy-allowAll",
      "policy-default",
      "policy-denyAll",
      "catalog-card",
      "console-card",
      "capability-table-toggle",
    ]) {
      expect(app.shows(`id:${id}`)).toBe(true);
    }
    for (const literal of ["agentic", "pure_reasoning", "structured_shot", "none", "allowAll", "default", "denyAll"]) {
      expect(zhTexts).toContain(literal);
    }
    await app.press("id:capability-table-toggle");
    await app.waitFor("id:capability-table");
    const zhTableTexts = app.texts();
    for (const text of ["任务", "当前状态", "你可以做什么", "你不能做什么", "挂载 MCP 工具服务器"]) {
      expect(zhTableTexts).toContain(text);
    }
    expect(zhTableTexts).not.toContain("What you can do");

    await app.press("id:profile-pure_reasoning");
    await app.fake("agents-hub", "script", ["attest state"]);
    await app.press("id:open-session");
    await app.waitFor("id:session-open-badge", { timeout: 15_000 });
    await app.press("id:send-button");
    await app.waitFor("id:turn-refusal", { timeout: 15_000 });
    expect(app.accessibility("id:turn-refusal-code")?.name).toBe("PRELUDE_STATE_MISSING");
    expect(app.accessibility("id:turn-refusal-human")?.name).toBe("缺少运行时预置状态。");
    await app.press("id:close-session");
    await app.waitFor("id:reclaim-proof", { timeout: 15_000 });

    await app.press("id:language-en");
    await app.waitUntil(
      () =>
        app.texts().includes("agents-hub workbench") &&
        app.texts().includes("Read-only: Fixture-managed destination"),
      { timeout: 5_000 },
    );
    const enTexts = app.texts();
    for (const text of [
      "Runtime Inspector",
      "All",
      "Structured Schema Shot",
      "Pure Reasoning",
      "Read-only: Fixture-managed destination",
      "Ready to chat · 3 of 5 capabilities",
      "Chat with streaming replies",
      "Not implemented yet (planned)",
      "What you can do",
      "Attach MCP tool servers",
      "Selected: fixture / fixture-model · Loopback default",
      "Destination: provider fixture · model fixture-model · API fixture · Base URL https://fixture.invalid",
      "Driver registered and runtime discovered; per-capability support is shown in the task list.",
      "The runtime prelude state is missing.",
      "PRELUDE_STATE_MISSING",
    ]) {
      expect(enTexts).toContain(text);
    }
    expect(enTexts).not.toContain("挂载 MCP 工具服务器");
    expect(enTexts).not.toContain("你可以做什么");
    expect(app.shows("id:discovery-panel")).toBe(true);
  } finally {
    if (app.shows("id:language-en")) await app.press("id:language-en");
  }
});

test("codex structured_shot Inspector and ProbeResult consume real StructuredShotSupportView levels", async () => {
  const app = await launchHarness("codex-structured-shot-partial");
  await app.waitFor("id:runtime-codex", { timeout: 30_000 });
  await app.waitFor("id:cap-reason-streaming", { timeout: 15_000 });
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 5 capabilities",
  );

  // Switch Inspector filter to structured_shot: rows come from DTO, and no deadline capability row exists.
  await app.press("id:profile-filter-structured_shot");
  await app.waitFor("id:cap-reason-outputSchema", { timeout: 15_000 });
  expect(app.accessibility("id:cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:cap-reason-cancel")?.name).toBe("✓");
  expect(app.accessibility("id:cap-reason-outputSchema")?.name).toBe(
    "Not implemented yet (planned)",
  );
  expect(app.shows("id:cap-reason-deadline")).toBe(false);
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 2 of 3 capabilities",
  );

  // Probe captures structured_shot profile & structuredShotSupport; stays pinned after profileFilter changes.
  await app.press("id:probe-button");
  await app.waitFor("id:probe-result", { timeout: 15_000 });
  expect(app.accessibility("id:probe-profile")?.name).toBe("profile: structured_shot");
  expect(app.accessibility("id:probe-cap-reason-streaming")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-cancel")?.name).toBe("✓");
  expect(app.accessibility("id:probe-cap-reason-outputSchema")?.name).toBe(
    "Not implemented yet (planned)",
  );
  expect(app.shows("id:probe-cap-reason-deadline")).toBe(false);

  await app.press("id:profile-filter-agentic");
  await app.waitFor("id:cap-reason-permissionPolicy", { timeout: 15_000 });
  expect(app.accessibility("id:probe-profile")?.name).toBe("profile: structured_shot");
  expect(app.accessibility("id:probe-cap-reason-outputSchema")?.name).toBe(
    "Not implemented yet (planned)",
  );
  expect(app.shows("id:probe-cap-reason-deadline")).toBe(false);
});

test("partial-driver multi-binding host groups under ready profile and shows neutral unadapted binding without refusal card", async () => {
  const app = await launchHarness("partial-binding");
  await app.waitFor("id:runtime-partial-host", { timeout: 30_000 });
  await app.waitFor("id:cap-reason-zeroToolSeal", { timeout: 15_000 });

  // Sidebar groups strictly under supportedProfiles (["pure_reasoning"]).
  expect(app.shows("id:profile-group-pure_reasoning")).toBe(true);
  expect(app.shows("id:profile-group-agentic")).toBe(false);
  expect(app.shows("id:inspector-profile-badge-pure_reasoning")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-agentic")).toBe(false);
  expect(app.accessibility("id:selected-adaptation")?.name).toBe("Ready");
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: pure_reasoning · profile: pure_reasoning · driver: omp_rpc",
  );
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Ready to chat · 3 of 3 capabilities",
  );
  expect(app.accessibility("id:catalog-status")?.name).toBe("Ready");
  expect(app.texts()).toContain("Host read-only catalog · source: cli_recipe");

  // Switch Inspector filter to agentic: host stays selected via binding row, neutral unadapted, no red error card.
  await app.press("id:profile-filter-agentic");
  await app.waitFor("id:cap-reason-permissionPolicy", { timeout: 15_000 });
  expect(app.shows("id:capability-refusal")).toBe(false);
  expect(app.shows("id:inspector-profile-badge-pure_reasoning")).toBe(true);
  expect(app.shows("id:inspector-profile-badge-agentic")).toBe(false);
  expect(app.accessibility("id:selected-adaptation")?.name).toBe("Unadapted");
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: agentic · profile: agentic · driver: none",
  );
  expect(app.texts()).toContain("No headless driver is registered for this runtime in this build.");
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Not ready to chat · 0 of 5 capabilities",
  );
  expect(app.enabled("id:probe-button")).toBe(false);
  for (const key of ["streaming", "cancel", "permissionPolicy", "mcpInjection", "resume"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe("Not implemented yet (planned)");
  }
  expect(app.shows("id:inspector-task-cause")).toBe(false);
  expect(app.accessibility("id:catalog-status")?.name).toBe("Ready");
});

test("catalogAvailable false on non-default_only tiers skips listModels spawn and allowAll follows Console profile independently of profileFilter", async () => {
  let listModelsCalls = 0;
  const partialRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000099",
    entry: "omp",
  };
  const adaptation = makeAdaptation("omp", {
    catalogAvailable: false,
    catalogSource: null,
  });
  const discovery: DiscoveryView = {
    runtimes: [partialRuntime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [adaptation],
    spellings: [{ spelling: "omp", entry: "omp" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      inspectCapabilities: (_runtime, profile) => ({
        ...READY_CAPABILITIES,
        permissionPolicy: profile === "agentic",
      }),
      listModels: async () => {
        listModelsCalls += 1;
        return EMPTY_CATALOG;
      },
    }),
  );
  await store.discover();
  await settle();
  expect(listModelsCalls).toBe(0);
  expect(store.catalog()).toBe(null);
  expect(store.catalogRefusal()).toBe(null);
  expect(store.catalogLoading()).toBe(false);

  // Console profile is agentic (permissionPolicy: true), Inspector filter is pure_reasoning (permissionPolicy: false).
  expect(store.profile()).toBe("agentic");
  expect(store.consoleCapabilities()?.permissionPolicy).toBe(true);
  store.setProfileFilter("pure_reasoning");
  expect(store.capabilities()?.permissionPolicy).toBe(false);
  expect(store.consoleCapabilities()?.permissionPolicy).toBe(true);
  store.policyChoice.set("allowAll");
  expect(store.policyChoice()).toBe("allowAll");

  // Changing Console profile to pure_reasoning clears allowAll independently of profileFilter.
  store.setProfileFilter("agentic");
  expect(store.capabilities()?.permissionPolicy).toBe(true);
  store.setProfile("pure_reasoning");
  expect(store.consoleCapabilities()?.permissionPolicy).toBe(false);
  expect(store.policyChoice()).toBe("denyAll");

  expect(bindingForProfile(adaptation, "pure_reasoning")?.driver).toBe("omp_rpc");
  expect(bindingForProfile(adaptation, "agentic")?.driver).toBe("acp");
  expect(resolveInspectorProfile("structured_shot", ["agentic", "pure_reasoning"], adaptation)).toBe(
    "structured_shot",
  );
  expect(resolveInspectorProfile("structured_shot", ["agentic", "pure_reasoning"], null)).toBe(
    "agentic",
  );
  store.dispose();
});

test("dsh default_only loadCatalog calls listModels and keeps explicit UNSUPPORTED refusals", async () => {
  const runtime: RuntimeView = {
    handle: "rt_00000000000000000000000000000075",
    entry: "dsh",
  };
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("dsh", {
        supportedProfiles: ["agentic"],
        catalogAvailable: false,
        catalogSource: "dsh_dump_config",
        catalogTier: "default_only",
        catalogReason: null,
        profileBindings: [
          makeBinding("dsh", "agentic", {
            supportsModelSelection: true,
            supportsModelProvider: true,
          }),
        ],
      }),
    ],
    spellings: [{ spelling: "dsh", entry: "dsh" }],
  };
  let listModelsCalls = 0;
  const store = createStore(async () =>
    fakeHub(discovery, {
      listModels: async () => {
        listModelsCalls += 1;
        return makeCatalog({
          providers: [
            makeProvider({ id: "deepseek", models: [makeModel({ modelId: "deepseek-chat" })] }),
          ],
          source: "dsh_dump_config",
          customizable: true,
          readonlyReason: null,
          harnessId: "dsh",
          defaultProvider: "deepseek",
          defaultModel: "deepseek-chat",
        });
      },
    }),
  );
  await store.discover();
  await settle(16);
  expect(listModelsCalls).toBe(1);
  expect(store.catalog()?.defaultProvider).toBe("deepseek");
  expect(store.catalog()?.defaultModel).toBe("deepseek-chat");
  expect(store.catalogRefusal()).toBe(null);
  expect(store.destinationFieldEditable("provider")).toBe(true);
  store.dispose();

  const refusedStore = createStore(async () =>
    fakeHub(discovery, {
      listModels: async () => {
        throw { code: "UNSUPPORTED", message: "catalog listing unsupported" };
      },
    }),
  );
  await refusedStore.discover();
  await settle(16);
  expect(refusedStore.catalog()).toBe(null);
  expect(refusedStore.catalogRefusal()?.code).toBe("UNSUPPORTED");
  expect(refusedStore.destinationFieldEditable("provider")).toBe(true);
  expect(refusedStore.destinationFieldEditable("modelId")).toBe(true);
  refusedStore.dispose();
});

test("structured_shot selection consumes inspectStructuredShotSupport and renders only outputSchema", async () => {
  const codexSupportCalls: string[] = [];
  const discovery: DiscoveryView = {
    runtimes: [CODEX_RUNTIME],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("codex")],
    spellings: [{ spelling: "codex", entry: "codex" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      inspectStructuredShotSupport: (_runtime, profile) => {
        codexSupportCalls.push(profile);
        return READY_STRUCTURED_SHOT_SUPPORT;
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.supportedProfiles()).toEqual(["agentic", "structured_shot"]);
  codexSupportCalls.length = 0;
  store.setProfileFilter("structured_shot");
  expect(codexSupportCalls).toEqual(["structured_shot"]);
  expect(store.structuredShotSupport()).toEqual({ outputSchema: "supported" });
  expect(Object.keys(store.structuredShotSupport() ?? {})).toEqual(["outputSchema"]);
  const tasks = capabilityTasks(
    store.capabilitySupport(),
    "structured_shot",
    null,
    store.pureReasoningSupport(),
    store.structuredShotSupport(),
  );
  expect(tasks.map((row) => row.key)).toEqual(["streaming", "cancel", "outputSchema"]);
  expect(tasks.some((row) => row.key === "deadline")).toBe(false);

  store.setProfile("structured_shot");
  expect(store.profile()).toBe("structured_shot");
  expect(store.consoleCapabilities()?.permissionPolicy).toBe(true);
  expect(store.policyChoice()).toBe("denyAll");
  store.dispose();
});

test("dev backend reports the optional latency runtime as not installed when its helper is absent", async () => {
  // DevAgentsHub.open() resolves the optional helper beside the running headless-runner
  // executable; the explicit-path Rust hook open_with_host_executable is not exposed to JS.
  // nsh test does not build the helper next to the runner, so the absent-helper path is
  // exercised here and this assertion holds for standard worktrees.
  const hub = await DevAgentsHub.open();
  try {
    const discovery = await hub.discover();
    expect(discovery.runtimes.some((runtime) => runtime.entry === "fixture-latency-process")).toBe(false);
    expect(discovery.notInstalled).toContain("fixture-latency-process");
    const adaptation = discovery.adaptations.find(
      (item) => item.entry === "fixture-latency-process",
    );
    expect(adaptation?.status).toBe("unadapted");
    expect(adaptation?.reason).toBe("not_installed");
  } finally {
    await hub.close();
  }
});

test("structured_shot NSHM turn rejects the removed request deadlineMs", async () => {
  const hub = await DevAgentsHub.open();
  try {
    const discovery = await hub.discover();
    const runtime = discovery.runtimes.find((item) => item.entry === "fixture-scripted");
    if (!runtime) throw new Error("fixture-scripted runtime missing");
    expect(
      discovery.adaptations.find((item) => item.entry === runtime.entry)?.supportedProfiles,
    ).toContain("structured_shot");
    expect(hub.inspectProfile(runtime, "structured_shot").structuredShotSupport).toEqual({
      outputSchema: "supported",
    });
    const session = await hub.openSession(runtime, { profile: "structured_shot" });
    try {
      let code: string | undefined;
      try {
        await session.turn(
          { profile: "structured_shot", prompt: '{"task":true}', outputSchema: { type: "object" } },
          () => undefined,
        );
      } catch (error) {
        code = (error as { code?: string }).code;
      }
      expect(code).toBe("UNSUPPORTED");
    } finally {
      await session.close();
    }
  } finally {
    await hub.close();
  }
});

test("en and zh-CN locale key paths match for structured-shot copy", async () => {
  const enKeys = localeKeyPaths(await (await fetch(enLocaleUrl)).text());
  const zhKeys = localeKeyPaths(await (await fetch(zhLocaleUrl)).text());
  expect(enKeys).toEqual(zhKeys);
  expect(enKeys).toContain("profile.structured_shot");
  for (const key of [
    "capabilities.streaming.on",
    "capabilities.streaming.off",
    "capabilities.outputSchema.on",
    "capabilities.outputSchema.off",
  ]) {
    expect(enKeys).toContain(key);
    expect(zhKeys).toContain(key);
  }
});

test("non-UNSUPPORTED capability refusal does not fall back to static binding support", async () => {
  const app = await launchHarness("capability-refusal-with-binding");
  await app.waitFor("id:runtime-codex", { timeout: 30_000 });
  await app.waitFor("id:capability-refusal", { timeout: 15_000 });

  expect(app.shows("id:capability-refusal")).toBe(true);
  expect(app.accessibility("id:inspector-status")?.name).toBe(
    "Not ready to chat · 0 of 5 capabilities",
  );
  for (const key of ["streaming", "cancel", "permissionPolicy", "mcpInjection", "resume"]) {
    expect(app.accessibility(`id:cap-reason-${key}`)?.name).toBe(
      "Not confirmed on this machine — click Probe",
    );
  }
});

test("wave2: agentic supports PermissionMode::Default, model override, and multi-binding fallback", async () => {
  const dshRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000021",
    entry: "dsh",
  };
  const dshAdaptation = makeAdaptation("dsh", {
    supportedProfiles: ["agentic"],
    catalogSource: "cli_recipe",
    profileBindings: [
      makeBinding("dsh", "agentic", {
        binding: "agentic",
        status: "unadapted",
        reason: "driver_not_registered",
        driver: null,
        supportsModelSelection: true,
        hostAuth: "unobserved",
      }),
      makeBinding("dsh", "agentic", {
        binding: "acp",
        status: "ready",
        reason: "none",
        driver: "acp",
        supportsModelSelection: true,
        hostAuth: "unavailable",
      }),
    ],
  });
  const opencodeRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000022",
    entry: "opencode",
  };
  const claudeRuntime: RuntimeView = {
    handle: "rt_00000000000000000000000000000023",
    entry: "claude",
  };
  const discovery: DiscoveryView = {
    runtimes: [dshRuntime, opencodeRuntime, claudeRuntime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      dshAdaptation,
      makeAdaptation("opencode", {
        supportedProfiles: ["agentic"],
        catalogSource: "cli_recipe",
        profileBindings: [
          makeBinding("opencode", "agentic", {
            binding: "agentic",
            driver: "acp",
            supportsModelSelection: false,
            hostAuth: "ready",
          }),
        ],
      }),
      makeAdaptation("claude", {
        supportedProfiles: ["agentic"],
        catalogSource: "cli_recipe",
        profileBindings: [
          makeBinding("claude", "agentic", {
            binding: "agentic",
            driver: "claude",
            supportsModelSelection: true,
            supportsModelProvider: false,
            hostAuth: "ready",
          }),
        ],
      }),
    ],
    spellings: [
      { spelling: "dsh", entry: "dsh" },
      { spelling: "opencode", entry: "opencode" },
      { spelling: "claude", entry: "claude" },
    ],
  };

  expect(bindingsForProfile(dshAdaptation, "agentic").map((row) => row.binding)).toEqual([
    "agentic",
    "acp",
  ]);
  expect(defaultBindingIdForProfile(dshAdaptation, "agentic")).toBe("acp");
  expect(hostAuthLabel("ready")).toBe("ready");
  expect(hostAuthLabel("unavailable")).toBe("unavailable");
  expect(hostAuthLabel("unobserved")).toBe("unobserved");

  const contracts: Record<string, unknown>[] = [];
  const store = createStore(async () =>
    fakeHub(discovery, {
      listModels: async () =>
        makeCatalog({
          customizable: true,
          readonlyReason: null,
          providers: [makeProvider({ id: "deepseek", models: [makeModel({ modelId: "deepseek-chat" })] })],
        }),
      openSession: async (_runtime, contract) => {
        contracts.push(contract as Record<string, unknown>);
        return {
          turn: async () => ({
            stop: { reason: "end_turn" },
            usage: { inputTokens: 120, outputTokens: 45 },
          }),
          close: async () => RECLAIM_PROOF,
        };
      },
    }),
  );
  await store.discover();
  await settle();

  // Default permission policy is denyAll; multi-binding defaults to first runnable ("acp").
  expect(store.policyChoice()).toBe("denyAll");
  expect(store.availableBindings().length).toBe(2);
  expect(store.selectedBinding()).toBe("acp");

  store.selectCatalogDestination({ provider: "deepseek", modelId: "deepseek-chat", api: "", baseUrl: "" });
  store.policyChoice.set("default");
  await store.openSession();
  expect(contracts[0]).toEqual({
    profile: "agentic",
    binding: "acp",
    permissionMode: "default",
    timeoutMs: 30_000,
    model: { provider: "deepseek", modelId: "deepseek-chat" },
  });
  await store.sendPrompt();
  expect(store.outcome()?.usage).toEqual({ inputTokens: 120, outputTokens: 45 });
  await store.closeSession();

  // Unset model omits model override; explicit binding override passes through.
  store.selectCatalogDestination({ provider: "", modelId: "", api: "", baseUrl: "" });
  store.setBinding("agentic");
  await store.openSession();
  expect(contracts[1]).toEqual({
    profile: "agentic",
    binding: "agentic",
    permissionMode: "default",
    timeoutMs: 30_000,
  });
  await store.closeSession();

  // Single-binding driver with supportsModelSelection: false omits binding and model.
  store.selectRuntime(opencodeRuntime, "real");
  await settle();
  expect(store.availableBindings().length).toBe(1);
  expect(store.selectedBinding()).toBe(null);
  store.selectCatalogDestination({ provider: "openai", modelId: "gpt-test", api: "", baseUrl: "" });
  await store.openSession();
  expect(contracts[2]).toEqual({
    profile: "agentic",
    permissionMode: "default",
    timeoutMs: 30_000,
  });
  await store.closeSession();

  // supportsModelSelection: true with supportsModelProvider: false omits provider.
  store.selectRuntime(claudeRuntime, "real");
  await settle();
  store.selectCatalogDestination({ provider: "anthropic", modelId: "claude-test", api: "", baseUrl: "" });
  await store.openSession();
  expect(contracts[3]).toEqual({
    profile: "agentic",
    permissionMode: "default",
    timeoutMs: 30_000,
    model: { modelId: "claude-test" },
  });
  await store.closeSession();
  store.dispose();
});

test("wave2: usage chip hides when outcome.usage is absent and hostAuth badge renders in Inspector", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:inspector-binding-list", { timeout: 15_000 });
  expect(app.shows("id:inspector-host-auth-fixture-agentic")).toBe(true);
  expect(app.shows("id:inspector-host-auth-fixture-fallback-agentic")).toBe(true);
  expect(app.shows("id:policy-default")).toBe(true);
  expect(app.shows("id:binding-selector")).toBe(true);
  expect(app.shows("id:binding-fixture")).toBe(true);
  expect(app.shows("id:binding-fixture-fallback")).toBe(true);

  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.shows("id:outcome-usage")).toBe(false);
  await app.press("id:close-session");
  await app.waitFor("id:reclaim-proof", { timeout: 15_000 });
});

test("Inspector binding metadata follows the Console binding selector", async () => {
  const app = await launchHarness("binding-sync");
  await app.waitFor("id:binding-selector", { timeout: 30_000 });
  expect(app.accessibility("id:inspector-binding-meta")?.name).toBe(
    "binding: alpha · profile: agentic · driver: acp",
  );
  await app.press("id:binding-beta");
  await app.waitUntil(
    () =>
      app.accessibility("id:inspector-binding-meta")?.name ===
      "binding: beta · profile: agentic · driver: codex",
    { timeout: 5_000 },
  );
  expect(app.accessibility("id:inspector-flag-model-selection")?.name).toBe(
    "Model selection: Supported",
  );
  expect(app.accessibility("id:inspector-flag-model-provider")?.name).toBe(
    "Model provider: Supported",
  );
  expect(app.shows("id:inspector-flag-reasoning-effort")).toBe(true);
  expect(app.shows("id:inspector-flag-service-tier")).toBe(true);
  expect(app.accessibility("id:inspector-active-host-auth")?.name).toBe("host auth: ready");
  // Switching the Inspector profile filter must not reuse a Console binding id from another profile.
  await app.press("id:profile-filter-pure_reasoning");
  await app.waitUntil(
    () =>
      app.accessibility("id:inspector-binding-meta")?.name ===
      "binding: gamma · profile: pure_reasoning · driver: omp_rpc",
    { timeout: 5_000 },
  );
});

test("ProbeResult renders probe hostAuth and supersedes stale discovery hostAuth guidance", async () => {
  const app = await launchHarness("probe-host-auth");
  await app.waitFor("id:inspector-host-auth-agentic-agentic", { timeout: 30_000 });
  expect(app.texts()).toContain("host auth: unavailable");
  expect(app.shows("id:inspector-host-auth-guidance-agentic-agentic")).toBe(true);
  await app.press("id:probe-button");
  await app.waitFor("id:probe-result", { timeout: 15_000 });
  expect(app.accessibility("id:probe-host-auth")?.name).toBe("host auth: ready");
  expect(app.texts()).not.toContain("host auth: unavailable");
  expect(app.shows("id:inspector-host-auth-guidance-agentic-agentic")).toBe(false);
});

test("Console model override note is gated on active runtime and enabled console", async () => {
  const app = await launchHarness("console-model-note");
  await app.waitFor("id:catalog-source", { timeout: 30_000 });
  expect(app.texts()).toContain("Model override: unset (runtime default)");
  await app.press("id:catalog-model-codex-codex-default");
  await app.waitUntil(
    () => app.texts().includes("Model override: codex/codex-default"),
    { timeout: 5_000 },
  );
  await app.press("id:runtime-idle");
  await app.waitUntil(() => !app.shows("id:model-override-note"), { timeout: 5_000 });
});

test("Console model override note stays visible when the catalog is unsupported", async () => {
  const app = await launchHarness("console-note-unsupported");
  await app.waitFor("id:catalog-status", { timeout: 30_000 });
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Unavailable", {
    timeout: 15_000,
  });
  expect(app.shows("id:catalog-unsupported")).toBe(false);
  expect(app.shows("id:model-override-note")).toBe(true);
  expect(app.accessibility("id:model-override-note")?.name).toBe(
    "Model override: unset (runtime default)",
  );
});

test("manual modelId and provider overrides stay decoupled and follow supportsModelProvider without catalog membership", async () => {
  const specs: { entry: string; supportsModelProvider: boolean }[] = [
    { entry: "claude", supportsModelProvider: false },
    { entry: "dsh", supportsModelProvider: true },
    { entry: "pi", supportsModelProvider: true },
    { entry: "acp", supportsModelProvider: false },
    { entry: "acp", supportsModelProvider: true },
  ];
  const modes = ["no-catalog", "readonly-catalog", "unsupported-skip", "unsupported-refusal"] as const;

  for (const mode of modes) {
    for (const spec of specs) {
      const hexSuffix = `${modes.indexOf(mode)}${specs.indexOf(spec)}`.padStart(32, "0");
      const runtime: RuntimeView = {
        handle: `rt_${hexSuffix}`,
        entry: spec.entry,
      };

      const discovery: DiscoveryView = {
        runtimes: [runtime],
        notInstalled: [],
        probeFailed: [],
        probeFailedReasons: [],
        untrusted: [],
        untrustedReasons: [],
        adaptations: [
          makeAdaptation(spec.entry, {
            supportedProfiles: ["agentic"],
            catalogAvailable: mode !== "unsupported-skip",
            catalogSource: mode === "unsupported-skip" ? null : "cli_recipe",
            catalogTier: mode === "unsupported-skip" ? "unavailable" : "catalog",
            profileBindings: [
              makeBinding(spec.entry, "agentic", {
                supportsModelSelection: true,
                supportsModelProvider: spec.supportsModelProvider,
              }),
            ],
          }),
        ],
        spellings: [{ spelling: spec.entry, entry: spec.entry }],
      };
      const contracts: Record<string, unknown>[] = [];
      let listModelsCalls = 0;
      const store = createStore(async () =>
        fakeHub(discovery, {
          listModels: async () => {
            listModelsCalls += 1;
            if (mode === "no-catalog") return new Promise<ModelCatalogView>(() => {});
            if (mode === "unsupported-refusal") {
              throw { code: "UNSUPPORTED", message: "catalog listing unsupported" };
            }
            const models: ModelView[] = [
              makeModel({ modelId: "catalog-model", api: "catalog-api", baseUrl: "https://cat.invalid" }),
            ];
            const providers: ProviderView[] = [
              makeProvider({ id: "catalog-provider", models }),
            ];
            return makeCatalog({
              providers,
              customizable: mode === "readonly-catalog" ? false : true,
              readonlyReason: mode === "readonly-catalog" ? "runtime_managed_destination" : null,
              harnessId: spec.entry,
            });
          },
          openSession: async (_runtime, contract) => {
            contracts.push(contract as Record<string, unknown>);
            return {
              turn: async () => ({ stop: { reason: "end_turn" } }),
              close: async () => RECLAIM_PROOF,
            };
          },
        }),
      );
      try {
        await store.discover();
        await settle(16);
        expect(store.selectedRuntime()?.entry).toBe(spec.entry);
        expect(store.mode()).toBe("real");
        expect(store.profile()).toBe("agentic");
        if (mode === "no-catalog" || mode === "unsupported-refusal" || mode === "unsupported-skip") {
          expect(store.catalog()).toBe(null);
        } else {
          expect(store.catalog()?.customizable).toBe(false);
        }
        if (mode === "unsupported-skip") {
          expect(listModelsCalls).toBe(0);
          expect(store.catalogRefusal()).toBe(null);
        } else if (mode === "unsupported-refusal") {
          expect(store.catalogRefusal()?.code).toBe("UNSUPPORTED");
        }

        const providerEditable = spec.supportsModelProvider;
        expect(store.destinationFieldEditable("modelId")).toBe(true);
        expect(store.destinationFieldEditable("provider")).toBe(providerEditable);
        expect(store.hasEditableDestination()).toBe(true);
        expect(store.inputsEditable()).toBe(false);
        expect(store.destinationFieldEditable("api")).toBe(false);
        expect(store.destinationFieldEditable("baseUrl")).toBe(false);

        store.toggleCustomize();
        expect(store.customize()).toBe(false);
        store.editDestination("api", "blocked-api");
        store.editDestination("baseUrl", "https://blocked.invalid");
        expect(store.effectiveConsent().api).toBe("");
        expect(store.effectiveConsent().baseUrl).toBe("");

        store.editDestination("modelId", "manual-model");
        expect(store.effectiveConsent().modelId).toBe("manual-model");
        store.editDestination("provider", "manual-provider");
        expect(store.effectiveConsent().provider).toBe(
          providerEditable ? "manual-provider" : "",
        );

        await store.openSession();
        expect(store.sessionOpen()).toBe(true);
        expect(contracts.length).toBe(1);
        expect(contracts[0].model).toEqual(
          providerEditable
            ? { provider: "manual-provider", modelId: "manual-model" }
            : { modelId: "manual-model" },
        );
        await store.closeSession();
        expect(store.sessionOpen()).toBe(false);

        const providerCases = [
          { provider: "host_managed", forwarded: false },
          { provider: spec.entry, forwarded: providerEditable },
        ];
        for (const row of providerCases) {
          store.selectCatalogDestination({
            provider: row.provider,
            modelId: "manual-model",
            api: "",
            baseUrl: "",
          });
          await store.openSession();
          expect(store.sessionOpen()).toBe(true);
          expect(contracts[contracts.length - 1].model).toEqual(
            row.forwarded
              ? { provider: row.provider, modelId: "manual-model" }
              : { modelId: "manual-model" },
          );
          await store.closeSession();
          expect(store.sessionOpen()).toBe(false);
        }
      } finally {
        store.dispose();
      }
    }
  }
});

test("manual provider override forwards typed providers on catalog and default_only tiers and blocks host_managed", async () => {
  const cases = [
    { supportsModelProvider: true, tier: "catalog" as CatalogTier, customizable: true, hostOnly: false, editable: true },
    { supportsModelProvider: false, tier: "catalog" as CatalogTier, customizable: true, hostOnly: false, editable: false },
    { supportsModelProvider: true, tier: "default_only" as CatalogTier, customizable: true, hostOnly: false, editable: true },
    { supportsModelProvider: true, tier: "catalog" as CatalogTier, customizable: false, hostOnly: false, editable: true },
    { supportsModelProvider: true, tier: "catalog" as CatalogTier, customizable: true, hostOnly: true, editable: false },
  ];
  for (const [index, row] of cases.entries()) {
    const runtime: RuntimeView = {
      handle: `rt_${String(index + 90).padStart(32, "0")}`,
      entry: "dsh",
    };
    const discovery: DiscoveryView = {
      runtimes: [runtime],
      notInstalled: [],
      probeFailed: [],
      probeFailedReasons: [],
      untrusted: [],
      untrustedReasons: [],
      adaptations: [
        makeAdaptation("dsh", {
          supportedProfiles: ["agentic"],
          catalogAvailable: row.tier === "catalog",
          catalogSource: "cli_recipe",
          catalogTier: row.tier,
          profileBindings: [
            makeBinding("dsh", "agentic", {
              supportsModelSelection: true,
              supportsModelProvider: row.supportsModelProvider,
            }),
          ],
        }),
      ],
      spellings: [{ spelling: "dsh", entry: "dsh" }],
    };
    const providers: ProviderView[] = row.hostOnly
      ? [makeProvider({ id: "host_managed", kind: "host_managed", canEdit: false })]
      : [
          makeProvider({ id: "real-pool-1", models: [makeModel({ modelId: "m-1" })] }),
          makeProvider({ id: "real-pool-2", models: [makeModel({ modelId: "m-1" })] }),
          makeProvider({ id: "host_managed", kind: "host_managed", canEdit: false }),
        ];
    const catalog = makeCatalog({
      providers,
      customizable: row.customizable,
      readonlyReason: row.customizable ? null : "runtime_managed_destination",
      harnessId: "dsh",
    });
    const contracts: Record<string, unknown>[] = [];
    const store = createStore(async () =>
      fakeHub(discovery, {
        catalog,
        openSession: async (_runtime, contract) => {
          contracts.push(contract as Record<string, unknown>);
          return {
            turn: async () => ({ stop: { reason: "end_turn" } }),
            close: async () => RECLAIM_PROOF,
          };
        },
      }),
    );
    try {
      await store.discover();
      await settle(16);
      expect(store.catalog()).not.toBe(null);
      expect(store.destinationFieldEditable("modelId")).toBe(true);
      expect(store.destinationFieldEditable("provider")).toBe(row.editable);

      store.editDestination("modelId", "m-1");
      store.editDestination("provider", "real-pool-2");
      await store.openSession();
      expect(store.sessionOpen()).toBe(true);
      expect(contracts[0].model).toEqual(
        row.editable ? { provider: "real-pool-2", modelId: "m-1" } : { modelId: "m-1" },
      );
      await store.closeSession();

      if (row.editable) {
        for (const forwarded of ["unknown-provider", "dsh"]) {
          store.editDestination("provider", forwarded);
          expect(store.effectiveConsent().provider).toBe(forwarded);
          await store.openSession();
          expect(contracts[contracts.length - 1].model).toEqual({
            provider: forwarded,
            modelId: "m-1",
          });
          await store.closeSession();
        }
        store.editDestination("provider", "host_managed");
        expect(store.effectiveConsent().provider).toBe("host_managed");
        await store.openSession();
        expect(contracts[contracts.length - 1].model).toEqual({ modelId: "m-1" });
        await store.closeSession();
      }
    } finally {
      store.dispose();
    }
  }
});

test("api and baseUrl overrides stay gated on customizable && customize in real mode", async () => {
  const discovery = readyDiscovery(OMP_RUNTIME);
  discovery.adaptations = [
    makeAdaptation("omp", {
      supportedProfiles: ["agentic"],
      catalogAvailable: true,
      catalogSource: "omp_rpc_available_models",
      profileBindings: [
        makeBinding("omp", "agentic", {
          supportsModelSelection: true,
          supportsModelProvider: true,
        }),
      ],
    }),
  ];
  const catalog = makeCatalog({
    customizable: true,
    readonlyReason: null,
    providers: [makeProvider({ id: "omp", models: [makeModel({ modelId: "m1" })] })],
  });
  const closeGate = deferred<ReclaimProofView>();
  const openGate = deferred<FakeSession>();
  const store = createStore(async () =>
    fakeHub(discovery, { catalog, openSession: () => openGate.promise }),
  );
  await store.discover();
  await settle();
  expect(store.catalog()?.customizable).toBe(true);
  expect(store.destinationFieldEditable("modelId")).toBe(true);
  expect(store.destinationFieldEditable("api")).toBe(false);
  expect(store.destinationFieldEditable("baseUrl")).toBe(false);
  store.editDestination("api", "edited-before-customize");
  expect(store.effectiveConsent().api).toBe("");

  store.editDestination("modelId", "manual-model");
  store.editDestination("provider", "manual-provider");
  store.toggleCustomize();
  expect(store.inputsEditable()).toBe(true);
  expect(store.destinationFieldEditable("api")).toBe(true);
  expect(store.destinationFieldEditable("baseUrl")).toBe(true);
  expect(store.effectiveConsent().modelId).toBe("manual-model");
  expect(store.effectiveConsent().provider).toBe("manual-provider");
  store.editDestination("api", "custom-api");
  store.editDestination("baseUrl", "https://custom.invalid/v1");
  expect(store.effectiveConsent().api).toBe("custom-api");
  expect(store.effectiveConsent().baseUrl).toBe("https://custom.invalid/v1");

  store.toggleCustomize();
  expect(store.destinationFieldEditable("api")).toBe(false);
  expect(store.destinationFieldEditable("baseUrl")).toBe(false);
  expect(store.destinationFieldEditable("modelId")).toBe(true);
  expect(store.effectiveConsent().modelId).toBe("manual-model");
  expect(store.effectiveConsent().provider).toBe("manual-provider");
  expect(store.effectiveConsent().api).toBe("");
  expect(store.effectiveConsent().baseUrl).toBe("");

  store.toggleCustomize();
  expect(store.customize()).toBe(true);
  expect(store.effectiveConsent().modelId).toBe("manual-model");
  expect(store.effectiveConsent().provider).toBe("manual-provider");
  store.toggleCustomize();
  expect(store.customize()).toBe(false);
  expect(store.effectiveConsent().modelId).toBe("manual-model");
  expect(store.effectiveConsent().provider).toBe("manual-provider");

  store.toggleCustomize();
  expect(store.destinationFieldEditable("api")).toBe(true);
  expect(store.destinationFieldEditable("baseUrl")).toBe(true);
  store.editDestination("api", "custom-api");
  store.editDestination("baseUrl", "https://custom.invalid/v1");
  expect(store.effectiveConsent().api).toBe("custom-api");
  expect(store.effectiveConsent().baseUrl).toBe("https://custom.invalid/v1");

  const openingRun = store.openSession();
  expect(store.opening()).toBe(true);
  expect(store.destinationFieldEditable("api")).toBe(false);
  expect(store.destinationFieldEditable("baseUrl")).toBe(false);
  store.editDestination("api", "blocked-during-opening");
  expect(store.effectiveConsent().api).toBe("custom-api");

  openGate.resolve({ close: () => closeGate.promise });
  await openingRun;
  expect(store.sessionOpen()).toBe(true);
  expect(store.destinationFieldEditable("api")).toBe(false);
  expect(store.destinationFieldEditable("baseUrl")).toBe(false);
  store.editDestination("baseUrl", "https://blocked.invalid/v1");
  expect(store.effectiveConsent().baseUrl).toBe("https://custom.invalid/v1");

  const closingRun = store.closeSession();
  expect(store.closing()).toBe(true);
  expect(store.destinationFieldEditable("api")).toBe(false);
  expect(store.destinationFieldEditable("baseUrl")).toBe(false);
  closeGate.resolve(RECLAIM_PROOF);
  await closingRun;
  expect(store.sessionOpen()).toBe(false);
  expect(store.destinationFieldEditable("api")).toBe(true);
  expect(store.destinationFieldEditable("baseUrl")).toBe(true);
  store.dispose();
});

test("manual override UI without catalog and under UNSUPPORTED shows manual source and note", async () => {
  const app = await launchHarness("manual-override-no-catalog");
  await app.waitFor("id:consent-modelId", { timeout: 30_000 });
  expect(app.accessibility("id:catalog-status")?.name).toBe("Unavailable");
  expect(app.shows("id:catalog-unsupported")).toBe(false);
  expect(app.enabled("id:consent-modelId")).toBe(true);
  expect(app.shows("id:consent-provider")).toBe(true);
  expect(app.enabled("id:consent-provider")).toBe(true);
  expect(app.enabled("id:catalog-refresh")).toBe(false);
  expect(app.enabled("id:catalog-customize")).toBe(false);
  expect(app.shows("id:consent-api")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);
  expect(app.accessibility("id:model-override-note")?.name).toBe(
    "Model override: unset (runtime default)",
  );
  expect(app.accessibility("id:inspector-default-model")?.name).toBe(
    "Default model: Not provided / runtime-managed",
  );
  const initialSummary = app.accessibility("id:catalog-target-summary")?.name ?? "";
  expect(initialSummary).toContain("Manual input");
  expect(initialSummary).not.toContain("· Catalog");

  await app.clear("id:consent-modelId");
  await app.type("id:consent-modelId", "pi-model-override");
  await app.clear("id:consent-provider");
  await app.type("id:consent-provider", "pi-manual-provider");
  await app.waitUntil(
    () =>
      app.accessibility("id:model-override-note")?.name ===
      "Model override: pi-manual-provider/pi-model-override",
    { timeout: 5_000 },
  );
  const draftSummary = app.accessibility("id:catalog-target-summary")?.name ?? "";
  expect(draftSummary).toContain("pi-model-override");
  expect(draftSummary).toContain("Manual input");
  expect(draftSummary).not.toContain("· Catalog");

  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

  await app.clear("id:consent-provider");
  await app.type("id:consent-provider", "host_managed");
  await app.clear("id:consent-modelId");
  await app.type("id:consent-modelId", "pi-model-only");
  await app.waitUntil(
    () =>
      app.accessibility("id:model-override-note")?.name ===
      "Model override: pi-model-only",
    { timeout: 5_000 },
  );
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

  const refusedApp = await launchHarness("manual-override-unsupported");
  await refusedApp.waitFor("id:catalog-status", { timeout: 30_000 });
  await refusedApp.waitUntil(() => refusedApp.accessibility("id:catalog-status")?.name === "Unavailable", {
    timeout: 15_000,
  });
  expect(refusedApp.shows("id:catalog-unsupported")).toBe(false);
  await refusedApp.waitFor("id:consent-modelId", { timeout: 15_000 });
  expect(refusedApp.enabled("id:consent-modelId")).toBe(true);
  expect(refusedApp.enabled("id:catalog-refresh")).toBe(false);
  expect(refusedApp.enabled("id:catalog-customize")).toBe(false);
  expect(refusedApp.shows("id:consent-provider")).toBe(false);
  expect(refusedApp.accessibility("id:model-override-note")?.name).toBe(
    "Model override: unset (runtime default)",
  );
  expect(refusedApp.accessibility("id:catalog-reason")?.name).toBe(
    "This catalog source is not supported by the driver.",
  );
  await refusedApp.clear("id:consent-modelId");
  await refusedApp.type("id:consent-modelId", "claude-manual");
  await refusedApp.waitUntil(
    () =>
      refusedApp.accessibility("id:model-override-note")?.name ===
      "Model override: claude-manual",
    { timeout: 5_000 },
  );
  const refusedSummary = refusedApp.accessibility("id:catalog-target-summary")?.name ?? "";
  expect(refusedSummary).toContain("Manual input");
  expect(refusedSummary).not.toContain("· Catalog");
});

test("manual override on a loaded customizable catalog survives Customize toggles", async () => {
  const app = await launchHarness("manual-override-catalog");
  await app.waitFor("id:consent-modelId", { timeout: 30_000 });
  await app.waitFor("id:catalog-model-real-pool-cat-model", { timeout: 15_000 });
  expect(app.enabled("id:consent-modelId")).toBe(true);
  expect(app.accessibility("id:catalog-target-summary")?.name).toContain("· Catalog");
  expect(app.texts()).toContain(
    "Customizable catalog: Model ID (and Provider when supported) can be edited directly per binding capability; toggle Customize to override API and Base URL.",
  );

  await app.clear("id:consent-provider");
  await app.type("id:consent-provider", "manual-provider");
  await app.clear("id:consent-modelId");
  await app.type("id:consent-modelId", "manual-loaded-model");
  const manualSummary = app.accessibility("id:catalog-target-summary")?.name ?? "";
  expect(manualSummary).toContain("manual-provider / manual-loaded-model");
  expect(manualSummary).toContain("· Manual input");
  expect(manualSummary).not.toContain("· Catalog");

  await app.press("id:catalog-customize");
  expect(app.enabled("id:consent-baseUrl")).toBe(true);
  expect(app.value("id:consent-modelId")).toBe("manual-loaded-model");
  expect(app.accessibility("id:catalog-target-summary")?.name).toContain("· Customize override");
  expect(app.texts()).toContain(
    "Customize enabled: API and Base URL edits override the catalog entry until Customize is turned off, the selection changes or Refresh runs. Model ID (and Provider when supported) can also be edited directly.",
  );
  await app.clear("id:consent-baseUrl");
  await app.type("id:consent-baseUrl", "https://draft.invalid/v1");
  expect(app.value("id:consent-baseUrl")).toBe("https://draft.invalid/v1");

  await app.press("id:catalog-customize");
  expect(app.shows("id:consent-baseUrl")).toBe(false);
  expect(app.value("id:consent-modelId")).toBe("manual-loaded-model");
  expect(app.value("id:consent-provider")).toBe("manual-provider");
  expect(app.accessibility("id:catalog-destination-info")?.name).not.toContain(
    "https://draft.invalid/v1",
  );
  const toggledSummary = app.accessibility("id:catalog-target-summary")?.name ?? "";
  expect(toggledSummary).toContain("manual-provider / manual-loaded-model");
  expect(toggledSummary).toContain("· Manual input");
  expect(toggledSummary).not.toContain("· Catalog");
});

test("dsh default_only renders loaded default destination with status and no UNSUPPORTED banner", async () => {
  const app = await launchHarness("dsh-default-only");
  await app.waitFor("id:catalog-default-destination", { timeout: 30_000 });
  await app.waitUntil(
    () =>
      app.accessibility("id:catalog-default-destination")?.name ===
      "Default provider: deepseek · Default model: deepseek-chat",
    { timeout: 10_000 },
  );
  expect(app.shows("id:catalog-unsupported")).toBe(false);
  expect(app.shows("id:catalog-refusal")).toBe(false);
  expect(app.texts()).not.toContain(
    "Model catalog unavailable for this runtime (UNSUPPORTED). Provider & Model cannot be read; sessions may still be available.",
  );
  expect(app.accessibility("id:catalog-status")?.name).toBe("Default model only");
  expect(app.accessibility("id:catalog-tier")?.name).toBe("Default model only");
  expect(app.accessibility("id:catalog-reason")?.name).toBe(
    "No catalog recipe configured for this binding.",
  );
  expect(app.shows("id:catalog-model-deepseek-deepseek-chat")).toBe(true);
  expect(app.enabled("id:consent-provider")).toBe(true);
  expect(app.enabled("id:catalog-refresh")).toBe(true);
  expect(app.accessibility("id:catalog-source")?.name).toBe(
    "Host catalog · source: dsh_dump_config",
  );
});

test("codex read-only catalog enables consent-provider and forwards provider openai on openSession", async () => {
  const app = await launchHarness("codex-readonly-provider-override");
  await app.waitFor("id:catalog-model-openai-gpt-5", { timeout: 30_000 });
  expect(app.accessibility("id:catalog-source")?.name).toBe(
    "Host read-only catalog · source: codex_model_list",
  );
  expect(app.enabled("id:catalog-customize")).toBe(false);
  expect(app.accessibility("id:catalog-readonly")?.name).toBe(
    "Read-only: Runtime-managed destination",
  );
  expect(app.accessibility("id:catalog-readonly-override-hint")?.name).toBe(
    "Provider and Model ID overrides remain manually editable; only API and Base URL are read-only.",
  );
  await app.press("id:catalog-model-openai-gpt-5");
  await app.waitUntil(
    () =>
      app.value("id:consent-provider") === "openai" &&
      app.value("id:consent-modelId") === "gpt-5",
    { timeout: 5_000 },
  );
  expect(app.enabled("id:consent-provider")).toBe(true);
  expect(app.shows("id:consent-api")).toBe(false);
  expect(app.shows("id:consent-baseUrl")).toBe(false);
  expect(app.accessibility("id:model-override-note")?.name).toBe(
    "Model override: openai/gpt-5",
  );
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.shows("id:consent-provider")).toBe(false);
  expect(app.shows("id:catalog-readonly-override-hint")).toBe(false);
  expect(app.enabled("id:catalog-refresh")).toBe(false);
  const sessionTip = await tooltipTexts(app, "id:catalog-refresh");
  expect(sessionTip).toContain("Refresh unavailable");
  expect(sessionTip).toContain(
    "A session is open or changing state; close it before refreshing the model catalog.",
  );
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });
  await app.waitFor("id:catalog-readonly-override-hint", { timeout: 15_000 });
});

test("read-only catalog without provider override shows Model-ID-only hint and hides it during session", async () => {
  const app = await launchHarness("kimi-readonly-model-only");
  await app.waitFor("id:catalog-model-kimi-k2", { timeout: 30_000 });
  const modelOnlyHint =
    "Model ID override remains manually editable; only API and Base URL are read-only.";
  expect(app.accessibility("id:catalog-readonly")?.name).toBe(
    "Read-only: Runtime-managed destination",
  );
  expect(app.accessibility("id:catalog-readonly-override-hint")?.name).toBe(modelOnlyHint);
  expect(app.shows("id:consent-provider")).toBe(false);
  expect(app.enabled("id:consent-modelId")).toBe(true);

  try {
    await app.press("id:language-zh-CN");
    await app.waitUntil(
      () =>
        app.accessibility("id:catalog-readonly-override-hint")?.name ===
        "Model ID（模型 ID）覆盖仍可手动编辑，仅 API 与 Base URL（基础 URL）为只读。",
      { timeout: 5_000 },
    );
  } finally {
    if (app.shows("id:language-en")) await app.press("id:language-en");
  }
  await app.waitUntil(
    () => app.accessibility("id:catalog-readonly-override-hint")?.name === modelOnlyHint,
    { timeout: 5_000 },
  );

  await app.press("id:catalog-model-kimi-k2");
  await app.waitUntil(() => app.value("id:consent-modelId") === "k2", { timeout: 5_000 });
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.shows("id:catalog-readonly-override-hint")).toBe(false);
  expect(app.accessibility("id:catalog-readonly")?.name).toBe(
    "Read-only: Runtime-managed destination",
  );
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });
  await app.waitFor("id:catalog-readonly-override-hint", { timeout: 15_000 });
});

test("pi customizable catalog uses customizable source copy in en and zh-CN", async () => {
  const app = await launchHarness("pi-customizable-catalog");
  await app.waitFor("id:catalog-source", { timeout: 30_000 });
  await app.waitUntil(
    () =>
      app.accessibility("id:catalog-source")?.name ===
      "Host catalog · source: pi_rpc_available_models",
    { timeout: 5_000 },
  );
  expect(app.texts()).not.toContain("Host read-only catalog · source: pi_rpc_available_models");
  try {
    await app.press("id:language-zh-CN");
    await app.waitUntil(
      () =>
        app.accessibility("id:catalog-source")?.name ===
        "主机目录 · 来源：pi_rpc_available_models",
      { timeout: 5_000 },
    );
  } finally {
    if (app.shows("id:language-en")) await app.press("id:language-en");
  }
});

test("Console model override note renders modelOverrideUnsupported for non-supporting bindings", async () => {
  const app = await launchHarness("console-note-unsupported-binding");
  await app.waitFor("id:model-override-note", { timeout: 30_000 });
  expect(app.accessibility("id:model-override-note")?.name).toBe(
    "Model override: unsupported by this binding",
  );
});

test("layered catalog renders tier/reason, host_managed vs real providers, metadata and droppedCount", async () => {
  const app = await launchHarness("layered-catalog");
  try {
    await app.waitFor("id:catalog-provider-host-pool", { timeout: 30_000 });
    expect(app.accessibility("id:catalog-tier")?.name).toBe("Catalog");
    expect(app.shows("id:catalog-reason")).toBe(false);
    expect(app.accessibility("id:catalog-provider-kind-host-pool")?.name).toBe("Host-managed");
    expect(app.accessibility("id:catalog-provider-kind-real-pool")?.name).toBe(
      "Real provider · Default provider: real-pool",
    );
    expect(app.texts()).toContain("Host Pool (host-pool)");
    expect(app.texts()).toContain("Real Pool (real-pool)");
    // harnessId ("codex") is never surfaced as a synthetic provider row.
    expect(app.shows("id:catalog-provider-codex")).toBe(false);
    expect(app.accessibility("id:catalog-provider-count")?.name).toBe("2");
    expect(app.accessibility("id:catalog-default-destination")?.name).toBe(
      "Default provider: real-pool · Default model: real-model-a",
    );
    expect(app.accessibility("id:catalog-dropped-count")?.name).toBe(
      "Omitted by sanitization: 3",
    );
    expect(app.texts()).toContain("Host Model A (host-model-a)");
    expect(app.texts()).toContain(
      "Default model: host-model-a · Context: 64000 · Capabilities: tools, json",
    );

    await app.press("id:catalog-provider-real-pool");
    await app.waitUntil(
      () => app.texts().some((text) => text.includes("Real Model A (real-model-a)")),
      { timeout: 5_000 },
    );
    expect(app.texts()).toContain("Context: 128000 · Capabilities: streaming, tools");

    const expectedRows = [
      {
        runtime: "omp",
        tier: "Default model only",
        status: "Default model only",
        reason: "No catalog recipe configured for this binding.",
      },
      {
        runtime: "opencode",
        tier: "Session-advertised",
        status: "Session-advertised",
        reason: "Catalog driver is not registered in this build.",
      },
      {
        runtime: "pi",
        tier: "Unavailable",
        status: "Unavailable",
        reason: "This catalog source is not supported by the driver.",
      },
      {
        runtime: "dsh",
        tier: "Default model only",
        status: "Default model only",
        reason: "Runtime discovery or probe has not verified this runtime.",
      },
      {
        runtime: "claude",
        tier: "Unavailable",
        status: "Unavailable",
        reason: "The runtime protocol has no model listing method.",
      },
    ];
    for (const row of expectedRows) {
      await app.press(`id:runtime-${row.runtime}`);
      await app.waitUntil(
        () =>
          app.accessibility("id:catalog-tier")?.name === row.tier &&
          app.accessibility("id:catalog-reason")?.name === row.reason,
        { timeout: 10_000 },
      );
      expect(app.accessibility("id:catalog-status")?.name).toBe(row.status);
      expect(app.shows("id:catalog-dropped-count")).toBe(false);
      if (row.tier === "Default model only") {
        await app.waitFor("id:catalog-picker", { timeout: 10_000 });
        expect(app.shows("id:catalog-picker")).toBe(true);
        expect(app.shows("id:catalog-default-destination")).toBe(true);
        expect(app.enabled("id:catalog-refresh")).toBe(true);
        expect(app.shows("id:catalog-unsupported")).toBe(false);
      } else {
        expect(app.shows("id:catalog-picker")).toBe(false);
        expect(app.enabled("id:catalog-refresh")).toBe(false);
      }
    }

    await app.press("id:runtime-codex");
    await app.waitUntil(
      () => app.accessibility("id:catalog-provider-kind-host-pool")?.name === "Host-managed",
      { timeout: 10_000 },
    );
    await app.press("id:language-zh-CN");
    await app.waitUntil(() => app.texts().includes("宿主托管"), { timeout: 5_000 });
    expect(app.accessibility("id:catalog-tier")?.name).toBe("模型目录");
    expect(app.accessibility("id:catalog-provider-kind-real-pool")?.name).toBe(
      "真实提供方 · 默认提供方：real-pool",
    );
    expect(app.accessibility("id:catalog-default-destination")?.name).toBe(
      "默认提供方：real-pool · 默认模型：real-model-a",
    );
    expect(app.accessibility("id:catalog-dropped-count")?.name).toBe("因脱敏省略：3 项");
    await app.press("id:runtime-omp");
    await app.waitUntil(
      () => app.accessibility("id:catalog-tier")?.name === "仅默认模型",
      { timeout: 5_000 },
    );
    expect(app.accessibility("id:catalog-status")?.name).toBe("仅默认模型");
    expect(app.accessibility("id:catalog-reason")?.name).toBe("此绑定未配置目录读取配方。");
    await app.press("id:runtime-claude");
    await app.waitUntil(
      () => app.accessibility("id:catalog-status")?.name === "不可用",
      { timeout: 5_000 },
    );
  } finally {
    if (app.shows("id:language-en")) await app.press("id:language-en");
  }
});

test("Inspector renders default model, catalog tier and session advertised/current models", async () => {
  const app = await launchHarness("inspector-session-models");
  await app.waitFor("id:inspector-catalog-tier", { timeout: 30_000 });
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Session-advertised", {
    timeout: 15_000,
  });
  expect(app.shows("id:catalog-unsupported")).toBe(false);
  expect(app.shows("id:catalog-source")).toBe(false);
  expect(app.accessibility("id:inspector-catalog-tier")?.name).toBe(
    "Catalog tier: Session-advertised",
  );
  expect(app.accessibility("id:inspector-default-model")?.name).toBe(
    "Default model: Not provided / runtime-managed",
  );
  expect(app.shows("id:inspector-session-models")).toBe(false);

  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.waitFor("id:inspector-session-models", { timeout: 15_000 });
  const sessionModelsText = app.accessibility("id:inspector-session-models")?.name ?? "";
  expect(sessionModelsText).toContain("Session current model: adv-model-1");
  expect(sessionModelsText).toContain("Session advertised models: adv-model-1, adv-model-2");

  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });
  expect(app.shows("id:inspector-session-models")).toBe(true);
});

test("track4 Real pure_reasoning Customize edits provider/modelId and Loopback stays locked", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c1", entry: "omp" };
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("omp", {
        supportedProfiles: ["pure_reasoning"],
        catalogAvailable: true,
        catalogSource: "omp_rpc_available_models",
        catalogTier: "catalog",
        profileBindings: [
          makeBinding("omp", "pure_reasoning", {
            supportsModelSelection: false,
            supportsModelProvider: false,
          }),
        ],
      }),
    ],
    spellings: [{ spelling: "omp", entry: "omp" }],
  };
  const requests: Record<string, unknown>[] = [];
  const store = createStore(async () =>
    fakeHub(discovery, {
      catalog: makeCatalog({
        customizable: true,
        readonlyReason: null,
        harnessId: "omp",
        providers: [
          makeProvider({
            id: "real-pool",
            kind: "real",
            models: [makeModel({ modelId: "catalog-model" })],
          }),
        ],
      }),
      openSession: async () => ({
        turn: async (request) => {
          requests.push(request as Record<string, unknown>);
          return { stop: { reason: "end_turn" } };
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle();
  store.setProfile("pure_reasoning");
  expect(store.mode()).toBe("real");
  expect(store.destinationFieldEditable("provider")).toBe(false);
  expect(store.destinationFieldEditable("modelId")).toBe(false);

  store.toggleCustomize();
  expect(store.customize()).toBe(true);
  expect(store.destinationFieldEditable("provider")).toBe(true);
  expect(store.destinationFieldEditable("modelId")).toBe(true);
  store.editDestination("provider", "custom-provider");
  store.editDestination("modelId", "custom-model");
  expect(store.effectiveConsent().provider).toBe("custom-provider");
  expect(store.effectiveConsent().modelId).toBe("custom-model");

  store.instructions.set("Be concise");
  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  await store.sendPrompt();
  expect(requests[0]).toMatchObject({
    profile: "pure_reasoning",
    consent: {
      provider: "custom-provider",
      modelId: "custom-model",
    },
    instructions: "Be concise",
  });
  await store.closeSession();

  store.chooseMode("loopback");
  await settle();
  store.toggleCustomize();
  expect(store.destinationFieldEditable("provider")).toBe(false);
  expect(store.destinationFieldEditable("modelId")).toBe(false);
  store.dispose();
});

test("track4 multi-binding Inspector and Console follow inspectProfileBinding on switch", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c2", entry: "dsh" };
  const nativeSupport: CapabilitySupportView = {
    ...READY_SUPPORT,
    cancel: "not_implemented",
  };
  const acpSupport: CapabilitySupportView = {
    ...READY_SUPPORT,
    cancel: "supported",
  };
  const nativeCaps: CapabilityView = {
    ...READY_CAPABILITIES,
    permissionPolicy: true,
    cancel: false,
  };
  const acpCaps: CapabilityView = {
    ...READY_CAPABILITIES,
    permissionPolicy: false,
    cancel: true,
  };
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("dsh", {
        supportedProfiles: ["agentic"],
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        profileBindings: [
          makeBinding("dsh", "agentic", { binding: "native", driver: "dsh" }),
          makeBinding("dsh", "agentic", { binding: "acp", driver: "acp" }),
        ],
      }),
    ],
    spellings: [{ spelling: "dsh", entry: "dsh" }],
  };
  const inspectedIds: string[] = [];
  const store = createStore(async () =>
    fakeHub(discovery, {
      listModels: async () => EMPTY_CATALOG,
      inspectBinding: (_runtime, binding) => {
        inspectedIds.push(binding);
        return binding === "acp"
          ? {
              capabilities: acpCaps,
              support: acpSupport,
              hostAuth: "ready",
              supportsModelProvider: true,
              supportsReasoningEffort: true,
              supportsServiceTier: false,
            }
          : {
              capabilities: nativeCaps,
              support: nativeSupport,
              hostAuth: "unavailable",
              supportsModelProvider: false,
              supportsReasoningEffort: false,
              supportsServiceTier: false,
            };
      },
    }),
  );
  await store.discover();
  await settle();
  expect(store.selectedBinding()).toBe("native");
  expect(store.inspectorBinding()?.binding).toBe("native");
  expect(store.capabilitySupport()?.cancel).toBe("not_implemented");
  expect(store.inspectorBinding()?.hostAuth).toBe("unavailable");
  expect(store.consoleCapabilities()?.permissionPolicy).toBe(true);
  expect(inspectedIds).toContain("native");

  store.policyChoice.set("allowAll");
  store.setBinding("acp");
  expect(store.selectedBinding()).toBe("acp");
  expect(store.inspectorBinding()?.binding).toBe("acp");
  expect(store.capabilitySupport()?.cancel).toBe("supported");
  expect(store.inspectorBinding()?.capabilities.cancel).toBe(true);
  expect(store.inspectorBinding()?.hostAuth).toBe("ready");
  expect(store.inspectorBinding()?.supportsReasoningEffort).toBe(true);
  expect(store.inspectorBinding()?.supportsModelProvider).toBe(true);
  expect(store.consoleCapabilities()?.permissionPolicy).toBe(false);
  expect(store.policyChoice()).toBe("denyAll");
  store.dispose();
});

test("track4 session_advertised skips fake refusal and preserves/selects models across close", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c3", entry: "kimi" };
  const other: RuntimeView = { handle: "rt_000000000000000000000000000000c4", entry: "codex" };
  const m1 = makeModel({ modelId: "adv-1" });
  const m2 = makeModel({ modelId: "adv-2" });
  const setModelCalls: { modelId: string; provider?: string | null }[] = [];
  let listModelsCalls = 0;
  const discovery: DiscoveryView = {
    runtimes: [runtime, other],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("kimi", {
        supportedProfiles: ["agentic"],
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        catalogReason: "protocol_has_no_listing",
        profileBindings: [
          makeBinding("kimi", "agentic", {
            binding: "agentic",
            driver: "acp",
            supportsModelSelection: true,
            supportsModelProvider: true,
          }),
        ],
      }),
      makeAdaptation("codex"),
    ],
    spellings: [
      { spelling: "kimi", entry: "kimi" },
      { spelling: "codex", entry: "codex" },
    ],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      listModels: async () => {
        listModelsCalls += 1;
        return EMPTY_CATALOG;
      },
      openSession: async () => ({
        turn: async () => ({ stop: { reason: "end_turn" } }),
        advertisedModels: async () => [m1, m2],
        currentModel: async () => m1,
        setModel: async (selection) => {
          setModelCalls.push(selection);
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle(16);
  expect(listModelsCalls).toBe(0);
  expect(store.catalogRefusal()).toBe(null);

  await store.openSession();
  expect(store.sessionOpen()).toBe(true);
  await settle(16);
  expect(store.sessionAdvertisedModels().map((m) => m.modelId)).toEqual(["adv-1", "adv-2"]);
  await store.selectAdvertisedModel(m2);
  expect(setModelCalls).toEqual([{ modelId: "adv-2" }]);
  expect(store.sessionCurrentModel()?.modelId).toBe("adv-2");

  await store.closeSession();
  expect(store.sessionOpen()).toBe(false);
  expect(store.sessionAdvertisedModels().map((m) => m.modelId)).toEqual(["adv-1", "adv-2"]);
  expect(store.sessionCurrentModel()?.modelId).toBe("adv-2");

  await store.selectAdvertisedModel(m1);
  expect(store.effectiveConsent().modelId).toBe("adv-1");
  expect(setModelCalls).toEqual([{ modelId: "adv-2" }]);

  store.selectRuntime(other, "real");
  expect(store.sessionAdvertisedModels()).toEqual([]);
  expect(store.sessionCurrentModel()).toBe(null);
  store.dispose();

  const unavailableStore = createStore(async () =>
    fakeHub(
      {
        ...discovery,
        runtimes: [runtime],
        adaptations: [
          makeAdaptation("kimi", {
            catalogAvailable: false,
            catalogSource: null,
            catalogTier: "unavailable",
          }),
        ],
      },
      { listModels: async () => EMPTY_CATALOG },
    ),
  );
  await unavailableStore.discover();
  await settle(16);
  expect(unavailableStore.catalogRefusal()).toBe(null);
  unavailableStore.dispose();
});

test("track4 advertised click fills override on closed click, ACP setModel success and refusal fallback", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c6", entry: "opencode" };
  const m1 = makeModel({ modelId: "provider/model-one" });
  const m2 = makeModel({ modelId: "alibaba/deepseek-v4-flash-0731" });
  const m3 = makeModel({ modelId: "provider/model-three" });
  const setModelCalls: string[] = [];
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("opencode", {
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        profileBindings: [
          makeBinding("opencode", "agentic", {
            binding: "agentic",
            driver: "acp",
            supportsModelSelection: true,
          }),
        ],
      }),
    ],
    spellings: [{ spelling: "opencode", entry: "opencode" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: async () => ({
        turn: async () => ({ stop: { reason: "end_turn" } }),
        advertisedModels: async () => [m1, m2, m3],
        currentModel: async () => m1,
        setModel: async (selection) => {
          setModelCalls.push(selection.modelId);
          if (selection.modelId === m3.modelId) {
            throw { code: "INVALID_INPUT", message: "unsafe catalog name", promptDispatched: false };
          }
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle(16);

  await store.selectAdvertisedModel(m1);
  expect(store.override()?.modelId).toBe(m1.modelId);
  expect(store.effectiveConsent().modelId).toBe(m1.modelId);
  expect(setModelCalls).toEqual([]);

  await store.openSession();
  await settle(16);
  expect(store.sessionOpen()).toBe(true);
  expect(store.sessionCurrentModel()?.modelId).toBe(m1.modelId);

  await store.selectAdvertisedModel(m2);
  expect(setModelCalls).toEqual([m2.modelId]);
  expect(store.sessionCurrentModel()?.modelId).toBe(m2.modelId);
  expect(store.effectiveConsent().modelId).toBe(m2.modelId);
  expect(store.turnRefusal()).toBe(null);

  await store.selectAdvertisedModel(m3);
  expect(setModelCalls).toEqual([m2.modelId, m3.modelId]);
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(store.turnRefusal()?.message).toBe("unsafe catalog name");
  expect(store.override()?.modelId).toBe(m3.modelId);
  expect(store.effectiveConsent().modelId).toBe(m3.modelId);
  expect(store.sessionCurrentModel()?.modelId).toBe(m2.modelId);
  store.dispose();
});

test("track4 pi_rpc advertised click falls back cleanly on provider-less refusal and forwards explicit provider", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c7", entry: "pi" };
  const m1 = makeModel({ modelId: "pi-model-1" });
  const m2 = makeModel({ modelId: "pi-model-2" });
  const setModelCalls: { modelId: string; provider?: string | null }[] = [];
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("pi", {
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        profileBindings: [
          makeBinding("pi", "agentic", {
            binding: "agentic",
            driver: "pi_rpc",
            supportsModelSelection: true,
            supportsModelProvider: true,
          }),
        ],
      }),
    ],
    spellings: [{ spelling: "pi", entry: "pi" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: async () => ({
        turn: async () => ({ stop: { reason: "end_turn" } }),
        advertisedModels: async () => [m1, m2],
        currentModel: async () => m1,
        setModel: async (selection) => {
          setModelCalls.push(selection);
          if (selection.provider == null || selection.provider.trim() === "") {
            throw { code: "INVALID_INPUT", message: "pi RPC set_model requires an explicit provider", promptDispatched: false };
          }
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle(16);
  await store.openSession();
  await settle(16);
  expect(store.sessionOpen()).toBe(true);

  const setProvider = (provider: string) => {
    store.consent.set({ ...store.consent(), provider });
    store.override.set(null);
  };

  setProvider("");
  await store.selectAdvertisedModel(m2);
  expect(store.override()?.modelId).toBe(m2.modelId);
  expect(setModelCalls).toEqual([{ modelId: m2.modelId }]);
  expect(store.turnRefusal()).toBe(null);
  expect(store.sessionCurrentModel()?.modelId).toBe(m1.modelId);

  setProvider("   ");
  await store.selectAdvertisedModel(m2);
  expect(store.override()?.modelId).toBe(m2.modelId);
  expect(setModelCalls).toEqual([{ modelId: m2.modelId }, { modelId: m2.modelId }]);
  expect(store.turnRefusal()).toBe(null);

  setProvider("host_managed");
  await store.selectAdvertisedModel(m2);
  expect(store.override()?.modelId).toBe(m2.modelId);
  expect(setModelCalls).toEqual([{ modelId: m2.modelId }, { modelId: m2.modelId }, { modelId: m2.modelId }]);
  expect(store.turnRefusal()).toBe(null);
  expect(store.sessionCurrentModel()?.modelId).toBe(m1.modelId);

  setProvider("  openai  ");
  await store.selectAdvertisedModel(m2);
  expect(setModelCalls).toEqual([
    { modelId: m2.modelId },
    { modelId: m2.modelId },
    { modelId: m2.modelId },
    { provider: "openai", modelId: m2.modelId },
  ]);
  expect(store.sessionCurrentModel()?.modelId).toBe(m2.modelId);
  expect(store.turnRefusal()).toBe(null);

  store.dispose();
});

test("pi_rpc advertised click prefers model.provider and syncs override.provider", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c9", entry: "pi" };
  const m1 = makeModel({ modelId: "pi-model-1", provider: "openai" });
  const m2 = makeModel({ modelId: "pi-model-2", provider: "anthropic" });
  const m3 = makeModel({ modelId: "pi-model-3" });
  const setModelCalls: { modelId: string; provider?: string | null }[] = [];
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("pi", {
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        profileBindings: [
          makeBinding("pi", "agentic", {
            binding: "agentic",
            driver: "pi_rpc",
            supportsModelSelection: true,
            supportsModelProvider: true,
          }),
        ],
      }),
    ],
    spellings: [{ spelling: "pi", entry: "pi" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: async () => ({
        turn: async () => ({ stop: { reason: "end_turn" } }),
        advertisedModels: async () => [m1, m2, m3],
        currentModel: async () => m1,
        setModel: async (selection) => {
          setModelCalls.push(selection);
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle(16);

  store.consent.set({ ...store.consent(), provider: "" });
  store.override.set(null);
  await store.selectAdvertisedModel(m2);
  expect(store.override()?.provider).toBe("anthropic");
  expect(store.effectiveConsent().provider).toBe("anthropic");
  expect(setModelCalls).toEqual([]);

  store.consent.set({ ...store.consent(), provider: "openai" });
  store.override.set(null);
  await store.openSession();
  await settle(16);
  expect(store.sessionOpen()).toBe(true);

  await store.selectAdvertisedModel(m2);
  expect(setModelCalls).toEqual([{ provider: "anthropic", modelId: m2.modelId }]);
  expect(store.effectiveConsent().provider).toBe("anthropic");
  expect(store.override()?.provider).toBe("anthropic");
  expect(store.sessionCurrentModel()?.modelId).toBe(m2.modelId);
  expect(store.turnRefusal()).toBe(null);

  store.consent.set({ ...store.consent(), provider: "openai" });
  store.override.set(null);
  await store.selectAdvertisedModel(m3);
  expect(store.effectiveConsent().provider).toBe("openai");
  expect(setModelCalls).toEqual([
    { provider: "anthropic", modelId: m2.modelId },
    { provider: "openai", modelId: m3.modelId },
  ]);

  store.dispose();
});

test("track4 advertised click skips setModel while sending and clears turnRefusal on success", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c8", entry: "opencode" };
  const m1 = makeModel({ modelId: "adv-a" });
  const m2 = makeModel({ modelId: "adv-b" });
  const mBad = makeModel({ modelId: "bad/id" });
  const setModelCalls: { modelId: string; provider?: string | null }[] = [];
  const turnGate = deferred<void>();
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [
      makeAdaptation("opencode", {
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        profileBindings: [
          makeBinding("opencode", "agentic", {
            binding: "agentic",
            driver: "acp",
            supportsModelSelection: true,
          }),
        ],
      }),
    ],
    spellings: [{ spelling: "opencode", entry: "opencode" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: async () => ({
        turn: async () => {
          await turnGate.promise;
          return { stop: { reason: "end_turn" } };
        },
        advertisedModels: async () => [m1, m2, mBad],
        currentModel: async () => m1,
        setModel: async (selection) => {
          setModelCalls.push(selection);
          if (selection.modelId === mBad.modelId) {
            throw { code: "INVALID_INPUT", message: "refused switch", promptDispatched: false };
          }
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle(16);
  await store.openSession();
  await settle(16);

  const sendingPromise = store.sendPrompt();
  expect(store.sending()).toBe(true);
  await store.selectAdvertisedModel(m2);
  expect(store.effectiveConsent().modelId).toBe(m2.modelId);
  expect(setModelCalls).toEqual([]);
  turnGate.resolve(undefined);
  await sendingPromise;
  expect(store.sending()).toBe(false);

  await store.selectAdvertisedModel(mBad);
  expect(setModelCalls).toEqual([{ modelId: mBad.modelId }]);
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(store.sessionCurrentModel()?.modelId).toBe(m1.modelId);

  await store.selectAdvertisedModel(m2);
  expect(setModelCalls).toEqual([{ modelId: mBad.modelId }, { modelId: m2.modelId }]);
  expect(store.turnRefusal()).toBe(null);
  expect(store.sessionCurrentModel()?.modelId).toBe(m2.modelId);

  store.dispose();
});

test("track4 Console sends custom outputSchema/instructions and refuses invalid or non-object JSON before send", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000c5", entry: "codex" };
  const requests: Record<string, unknown>[] = [];
  const discovery: DiscoveryView = {
    runtimes: [runtime],
    notInstalled: [],
    probeFailed: [],
    probeFailedReasons: [],
    untrusted: [],
    untrustedReasons: [],
    adaptations: [makeAdaptation("codex")],
    spellings: [{ spelling: "codex", entry: "codex" }],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: async () => ({
        turn: async (request) => {
          requests.push(request as Record<string, unknown>);
          return { stop: { reason: "end_turn" } };
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle();
  store.setProfile("structured_shot");
  expect(JSON.parse(store.outputSchema())).toEqual({ type: "object" });
  await store.openSession();

  store.outputSchema.set('{"type":"object","required":["ok"]}');
  store.instructions.set("Only return ok");
  await store.sendPrompt();
  expect(requests[0]).toEqual({
    profile: "structured_shot",
    prompt: '{"ok":true}',
    outputSchema: { type: "object", required: ["ok"] },
    instructions: "Only return ok",
  });

  store.outputSchema.set("{not-json");
  await store.sendPrompt();
  expect(requests.length).toBe(1);
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(store.turnRefusal()?.message).toBe("Output schema must be a valid JSON object.");
  expect(store.turnRefusal()?.promptDispatched).toBe(false);

  for (const nonObject of ["null", "[]", "[1,2]", '"text"', "42", "true"]) {
    store.outputSchema.set(nonObject);
    await store.sendPrompt();
    expect(requests.length).toBe(1);
    expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
    expect(store.turnRefusal()?.message).toBe("Output schema must be a valid JSON object.");
    expect(store.turnRefusal()?.promptDispatched).toBe(false);
  }

  store.outputSchema.set('{"type":"object"}');
  store.instructions.set("   ");
  await store.sendPrompt();
  expect(requests.length).toBe(2);
  expect("instructions" in requests[1]).toBe(false);
  await store.closeSession();
  expect(frameDetail({ kind: "plan", seq: 1, text: "Step one\nStep two" })).toBe("Step one\nStep two");
  store.dispose();
});

test("track4 UI renders schema/instructions inputs, promptDispatched, binding info and close-while-sending", async () => {
  const app = await launch();
  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.press("id:profile-structured_shot");
  await app.waitFor("id:output-schema-input", { timeout: 15_000 });
  expect(app.value("id:output-schema-input")).toBe('{"type":"object"}');
  expect(app.shows("id:instructions-input")).toBe(true);

  await app.press("id:profile-pure_reasoning");
  await app.waitUntil(() => !app.shows("id:output-schema-input"), { timeout: 5_000 });
  expect(app.shows("id:instructions-input")).toBe(true);

  await app.press("id:profile-agentic");
  await app.waitUntil(() => !app.shows("id:instructions-input"), { timeout: 5_000 });
  await app.press("id:profile-structured_shot");
  await app.waitFor("id:output-schema-input");
  await app.clear("id:output-schema-input");
  await app.type("id:output-schema-input", "{broken");
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.enabled("id:send-button")).toBe(true);
  await app.press("id:send-button");
  await app.waitFor("id:turn-refusal-prompt-dispatched", { timeout: 15_000 });
  expect(app.accessibility("id:turn-refusal-prompt-dispatched")?.name).toContain("false");
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });

  await app.press("id:profile-agentic");
  await app.fake("agents-hub", "script", ["hang"]);
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.accessibility("id:session-open-binding")?.name).toContain("fixture");

  await app.press("id:send-button");
  await app.waitUntil(() => app.enabled("id:cancel-button"), { timeout: 10_000 });
  expect(app.enabled("id:close-session")).toBe(true);
  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 20_000 });
});

test("omp task-level instructions stay editable for pure_reasoning and structured_shot bindings", async () => {
  const app = await launchHarness("omp-probe");
  await app.waitFor("id:runtime-omp", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:profile-pure_reasoning"), { timeout: 15_000 });

  await app.press("id:profile-pure_reasoning");
  await app.waitFor("id:instructions-input", { timeout: 15_000 });
  expect(app.enabled("id:instructions-input")).toBe(true);
  await app.type("id:instructions-input", "Answer concisely");
  expect(app.value("id:instructions-input")).toBe("Answer concisely");

  await app.press("id:profile-structured_shot");
  await app.waitFor("id:output-schema-input", { timeout: 15_000 });
  expect(app.enabled("id:instructions-input")).toBe(true);
  await app.clear("id:instructions-input");
  await app.type("id:instructions-input", "Short JSON");
  expect(app.value("id:instructions-input")).toBe("Short JSON");
});

test("track4 UI shows session_advertised tier, clickable preserved models and resets search", async () => {
  const app = await launchHarness("inspector-session-models");
  await app.waitFor("id:catalog-status", { timeout: 30_000 });
  await app.waitUntil(() => app.accessibility("id:catalog-status")?.name === "Session-advertised", {
    timeout: 15_000,
  });
  expect(app.shows("id:catalog-unsupported")).toBe(false);
  expect(app.shows("id:catalog-refusal")).toBe(false);

  await app.press("id:open-session");
  await app.waitFor("id:session-advertised-models", { timeout: 15_000 });
  await app.press("id:session-advertised-model-adv-model-2");
  await app.waitUntil(
    () => (app.accessibility("id:catalog-target-summary")?.name ?? "").includes("adv-model-2"),
    { timeout: 5_000 },
  );
  expect(app.accessibility("id:catalog-session-current-model")?.name).toContain("adv-model-1");

  await app.press("id:close-session");
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 15_000 });
  expect(app.shows("id:session-advertised-models")).toBe(true);
  expect(app.shows("id:inspector-session-models")).toBe(true);

  await app.press("id:session-advertised-model-adv-model-1");
  await app.waitUntil(() => app.value("id:consent-modelId") === "adv-model-1", { timeout: 5_000 });
  expect(app.accessibility("id:catalog-target-summary")?.name).toContain("adv-model-1");

  const pickerApp = await launchHarness("layered-catalog");
  await pickerApp.waitFor("id:catalog-search", { timeout: 30_000 });
  await pickerApp.type("id:catalog-search", "host-model");
  await pickerApp.waitUntil(() => pickerApp.value("id:catalog-search") === "host-model", {
    timeout: 5_000,
  });
  await pickerApp.press("id:runtime-omp");
  await pickerApp.waitUntil(() => pickerApp.value("id:catalog-search") === "", { timeout: 10_000 });
});

test("track4 Console renders plan frames with their text", async () => {
  const app = await launchHarness("plan-frame");
  await app.waitFor("id:open-session", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:frame-plan", { timeout: 15_000 });
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });

  expect(app.count("id:frame-row")).toBe(1);
  const planText = app.accessibility("id:frame-plan")?.name ?? "";
  expect(planText).toContain("Step one");
  expect(planText).toContain("Step two");
  const texts = app.texts();
  expect(texts.join("\n")).toContain("Step one");
  expect(texts.join("\n")).toContain("Step two");
  expect(texts).toContain("Plan");
  expect(texts).not.toContain("failed");
  expect(planText).not.toContain("failed");
  expect(app.shows("id:turn-refusal")).toBe(false);
  expect(app.texts()).toContain("stop.reason: end_turn");
});

test("track4 Console renders promptDispatched true for post-send turn refusals", async () => {
  const app = await launchHarness("refusal-dispatched");
  await app.waitFor("id:open-session", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.press("id:send-button");
  await app.waitFor("id:turn-refusal-prompt-dispatched", { timeout: 15_000 });
  expect(app.accessibility("id:turn-refusal-prompt-dispatched")?.name).toContain("true");
  expect(app.shows("id:turn-refusal")).toBe(true);
});

const V050_CODEX_RUNTIME: RuntimeView = {
  handle: "rt_00000000000000000000000000000b01",
  entry: "codex",
};

async function setupV050Store(
  session: FakeSession,
  options: {
    profile?: "agentic" | "pure_reasoning" | "structured_shot";
    runtime?: RuntimeView;
  } = {},
) {
  const runtime = options.runtime ?? V050_CODEX_RUNTIME;
  const contracts: Record<string, unknown>[] = [];
  const store = createStore(async () =>
    fakeHub(readyDiscovery(runtime), {
      openSession: async (_runtime, contract) => {
        const snapshot: Record<string, unknown> =
          contract !== null && typeof contract === "object" ? { ...contract } : {};
        contracts.push(snapshot);
        return session;
      },
    }),
  );
  await store.discover();
  await settle();
  store.setProfile(options.profile ?? "agentic");
  return { store, contracts };
}

test("v0.5.0 G1 store passes onApproval and resolves option and user_input decisions once", async () => {
  const gates: Array<Deferred<unknown>> = [];
  let onApproval: ((req: ApprovalRequestView) => Promise<ApprovalDecisionView>) | undefined;
  const session: FakeSession = {
    turn: (_request, _onFrame, approvalHandler) => {
      onApproval = approvalHandler;
      const gate = deferred<unknown>();
      gates.push(gate);
      return gate.promise;
    },
    close: async () => RECLAIM_PROOF,
  };
  const { store, contracts } = await setupV050Store(session);
  store.policyChoice.set("interactive");
  await store.openSession();
  expect(store.policyChoice()).toBe("interactive");
  expect(contracts[0].permissionMode).toBe("interactive");

  const firstTurn = store.sendPrompt();
  await settle();
  expect(store.sending()).toBe(true);
  const invokeApproval = (request: ApprovalRequestView) => {
    const current = onApproval;
    if (!current) throw new Error("onApproval was not passed to Session.turn");
    return current(request);
  };
  expect(onApproval).toBeDefined();

  const optionRequest: ApprovalRequestView = {
    id: "req-opt",
    kind: "tool_call",
    title: "Allow edit?",
    detail: { file: "a.ts" },
    options: [
      { id: "ok", label: "Allow", decision: { kind: "allow_once" } },
      { id: "no", label: "Deny", decision: { kind: "deny_once" } },
    ],
  };
  const optionPromise = invokeApproval(optionRequest);
  await settle();
  expect(store.pendingApproval()?.id).toBe("req-opt");
  store.resolveApproval({ kind: "allow_once" });
  expect(await optionPromise).toEqual({ kind: "allow_once" });
  expect(store.pendingApproval()).toBe(null);
  store.resolveApproval({ kind: "deny_once" });
  gates[0].resolve({ stop: { reason: "end_turn" }, usage: null });
  await firstTurn;

  const secondTurn = store.sendPrompt();
  await settle();
  const inputRequest: ApprovalRequestView = {
    id: "req-input",
    kind: "user_input",
    title: "Choose region",
    options: [],
  };
  const inputPromise = invokeApproval(inputRequest);
  await settle();
  expect(store.pendingApproval()?.kind).toBe("user_input");
  store.approvalInput.set("eu-central-1");
  store.resolveApproval({ kind: "user_input", text: store.approvalInput() });
  expect(await inputPromise).toEqual({ kind: "user_input", text: "eu-central-1" });
  expect(store.pendingApproval()).toBe(null);
  expect(store.approvalInput()).toBe("");
  gates[1].resolve({ stop: { reason: "end_turn" }, usage: null });
  await secondTurn;
  store.dispose();
});

test("v0.5.0 G1 clears pending approval without dangling promise on refusal, cancel, close and dispose", async () => {
  const gates: Array<Deferred<unknown>> = [];
  let onApproval: ((req: ApprovalRequestView) => Promise<ApprovalDecisionView>) | undefined;
  const request: ApprovalRequestView = {
    id: "req-pending",
    kind: "permissions",
    title: "Grant access",
    options: [{ id: "yes", label: "Yes", decision: { kind: "allow_once" } }],
  };
  const session: FakeSession = {
    turn: (_req, _onFrame, approvalHandler) => {
      onApproval = approvalHandler;
      const gate = deferred<unknown>();
      gates.push(gate);
      return gate.promise;
    },
    cancel: async () => undefined,
    close: async () => RECLAIM_PROOF,
  };
  const { store } = await setupV050Store(session);
  await store.openSession();

  const turn1 = store.sendPrompt();
  await settle();
  const invokeApproval = () => {
    const current = onApproval;
    if (!current) throw new Error("onApproval was not passed to Session.turn");
    return current(request);
  };
  const approval1 = invokeApproval();
  await settle();
  expect(store.pendingApproval()).not.toBe(null);
  gates[0].reject({ code: "TIMEOUT", message: "turn timed out", promptDispatched: true });
  await turn1;
  expect(store.pendingApproval()).toBe(null);
  expect(store.sending()).toBe(false);
  expect(store.turnRefusal()?.code).toBe("TIMEOUT");
  expect(await approval1).toEqual({ kind: "cancel" });

  const turn2 = store.sendPrompt();
  await settle();
  const approval2 = invokeApproval();
  await settle();
  expect(store.pendingApproval()).not.toBe(null);
  await store.cancelTurn();
  expect(store.pendingApproval()).toBe(null);
  expect(await approval2).toEqual({ kind: "cancel" });
  gates[1].resolve({ stop: { reason: "cancelled" } });
  await turn2;

  const turn3 = store.sendPrompt();
  await settle();
  const approval3 = invokeApproval();
  await settle();
  expect(store.pendingApproval()).not.toBe(null);
  await store.closeSession();
  expect(store.pendingApproval()).toBe(null);
  expect(store.sessionOpen()).toBe(false);
  expect(store.sending()).toBe(false);
  expect(await approval3).toEqual({ kind: "cancel" });
  gates[2].resolve({ stop: { reason: "end_turn" } });
  await turn3;
  await settle();
  expect(store.outcome()).toBe(null);
  store.dispose();

  const fresh = await setupV050Store(session);
  await fresh.store.openSession();
  const turn4 = fresh.store.sendPrompt();
  await settle();
  const disposeHandler = onApproval;
  if (!disposeHandler) throw new Error("onApproval was not passed to Session.turn");
  const approval4 = disposeHandler(request);
  await settle();
  expect(fresh.store.pendingApproval()).not.toBe(null);
  fresh.store.dispose();
  expect(await approval4).toEqual({ kind: "cancel" });
  gates[3].resolve({ stop: { reason: "end_turn" } });
  await turn4;
});

test("v0.5.0 G1 UI renders interactive selector, option buttons, user_input and close cleanup", async () => {
  const app = await launchHarness("v050-hitl");
  await app.waitFor("id:policy-interactive", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:policy-interactive"), { timeout: 15_000 });
  await app.press("id:policy-interactive");
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  expect(app.accessibility("id:session-open-badge")?.name).toContain("interactive");

  await app.press("id:send-button");
  await app.waitFor("id:approval-prompt", { timeout: 15_000 });
  expect(app.accessibility("id:approval-title")?.name).toBe("Run shell command");
  for (const id of ["allow_once", "allow_always", "deny_once", "deny_always", "cancel"]) {
    expect(app.shows(`id:approval-option-${id}`)).toBe(true);
  }
  expect(app.shows("id:approval-user-input")).toBe(false);
  await app.press("id:approval-option-deny_once");
  await app.waitFor("id:approval-prompt", { state: "gone", timeout: 15_000 });
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("decision:deny_once");

  await app.press("id:send-button");
  await app.waitFor("id:approval-prompt", { timeout: 15_000 });
  await app.waitFor("id:approval-user-input", { timeout: 15_000 });
  await app.type("id:approval-user-input", "eu-central");
  await app.waitUntil(() => app.value("id:approval-user-input") === "eu-central", { timeout: 5_000 });
  await app.press("id:approval-user-input-submit");
  await app.waitFor("id:approval-prompt", { state: "gone", timeout: 15_000 });
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("input:eu-central");

  await app.press("id:send-button");
  await app.waitFor("id:approval-prompt", { timeout: 15_000 });
  await app.press("id:close-session");
  await app.waitFor("id:approval-prompt", { state: "gone", timeout: 15_000 });
  await app.waitFor("id:session-open-badge", { state: "gone", timeout: 20_000 });
});

test("v0.5.0 G2 store validates, adds, removes and forwards attachments only for agentic turns", async () => {
  const requests: Record<string, unknown>[] = [];
  const session: FakeSession = {
    turn: async (request) => {
      requests.push(
        request !== null && typeof request === "object" ? { ...request } : {},
      );
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: async () => RECLAIM_PROOF,
  };
  expect(isBase64Data("aGVsbG8=")).toBe(true);
  expect(isBase64Data("not base64")).toBe(false);
  expect(validateAttachment({ type: "text", text: "ok" })).toBe(null);
  expect(validateAttachment({ type: "image_base64", mediaType: "image/png", data: "!!" })).not.toBe(null);

  const { store } = await setupV050Store(session);
  await store.openSession();
  expect(store.addAttachment({ type: "text", text: "context" })).toBe(true);
  expect(
    store.addAttachment({ type: "image_base64", mediaType: "image/png", data: "aGVsbG8=" }),
  ).toBe(true);
  expect(store.addAttachment({ type: "image_path", path: "/tmp/pic.png" })).toBe(true);
  expect(store.addAttachment({ type: "file_ref", path: "src/main.ts" })).toBe(true);
  expect(store.attachments().length).toBe(4);

  const invalidBlocks: ContentBlockView[] = [
    { type: "text", text: "   " },
    { type: "image_base64", mediaType: "image/png", data: "" },
    { type: "image_base64", mediaType: "image/png", data: "%%%not-base64%%%" },
    { type: "image_base64", mediaType: "  ", data: "aGVsbG8=" },
    { type: "image_path", path: " " },
    { type: "file_ref", path: "" },
  ];
  for (const block of invalidBlocks) {
    expect(store.addAttachment(block)).toBe(false);
  }
  expect(store.attachments().length).toBe(4);
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(store.turnRefusal()?.promptDispatched).toBe(false);

  store.attachmentKind.set("file_ref");
  store.attachmentPath.set("  docs/guide.md  ");
  store.attachmentMimeType.set("text/markdown");
  expect(store.addAttachment()).toBe(true);
  expect(store.attachments()[4]).toEqual({
    type: "file_ref",
    path: "docs/guide.md",
    mimeType: "text/markdown",
  });

  store.removeAttachment(0);
  expect(store.attachments().length).toBe(4);
  expect(store.attachments()[0].type).toBe("image_base64");

  await store.sendPrompt();
  expect(requests.length).toBe(1);
  expect(requests[0].attachments).toEqual(store.attachments());

  store.attachments.set([{ type: "text", text: "" }]);
  await store.sendPrompt();
  expect(requests.length).toBe(1);
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");

  store.attachments.set([]);
  await store.sendPrompt();
  expect(requests.length).toBe(2);
  expect("attachments" in requests[1]).toBe(false);
  await store.closeSession();
  store.dispose();

  const nonAgenticRequests: Record<string, unknown>[] = [];
  const nonAgenticSession: FakeSession = {
    turn: async (request) => {
      nonAgenticRequests.push(request !== null && typeof request === "object" ? { ...request } : {});
      return { stop: { reason: "end_turn" }, usage: null };
    },
    close: async () => RECLAIM_PROOF,
  };
  const nonAgentic = await setupV050Store(nonAgenticSession, {
    profile: "structured_shot",
  });
  await nonAgentic.store.openSession();
  nonAgentic.store.attachments.set([{ type: "text", text: "not allowed" }]);
  await nonAgentic.store.sendPrompt();
  expect(nonAgenticRequests.length).toBe(0);
  expect(nonAgentic.store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(nonAgentic.store.turnRefusal()?.promptDispatched).toBe(false);
  nonAgentic.store.attachments.set([]);
  await nonAgentic.store.sendPrompt();
  expect(nonAgenticRequests.length).toBe(1);
  expect("attachments" in nonAgenticRequests[0]).toBe(false);
  nonAgentic.store.dispose();
});

test("v0.5.0 G2 UI composes attachment rows with validation, removal and forwarding", async () => {
  const app = await launchHarness("v050-attachments");
  await app.waitFor("id:attachment-add", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });

  await app.press("id:attachment-add");
  await app.waitFor("id:turn-refusal", { timeout: 5_000 });
  expect(app.accessibility("id:turn-refusal-code")?.name).toBe("INVALID_INPUT");

  await app.type("id:attachment-text", "context note");
  await app.press("id:attachment-add");
  await app.waitFor("id:attachment-row-0", { timeout: 5_000 });
  await app.waitUntil(() => !app.shows("id:turn-refusal"), { timeout: 5_000 });

  await app.press("id:attachment-kind-image_base64");
  await app.waitFor("id:attachment-data", { timeout: 5_000 });
  await app.type("id:attachment-data", "bad-base64!");
  await app.press("id:attachment-add");
  await app.waitFor("id:turn-refusal", { timeout: 5_000 });
  expect(app.shows("id:attachment-row-1")).toBe(false);
  await app.clear("id:attachment-data");
  await app.type("id:attachment-data", "aGVsbG8=");
  await app.press("id:attachment-add");
  await app.waitFor("id:attachment-row-1", { timeout: 5_000 });

  await app.press("id:attachment-kind-file_ref");
  await app.waitFor("id:attachment-path", { timeout: 5_000 });
  await app.type("id:attachment-path", "README.md");
  await app.press("id:attachment-add");
  await app.waitFor("id:attachment-row-2", { timeout: 5_000 });

  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.texts()).toContain("attachments:3");

  await app.press("id:attachment-remove-0");
  await app.waitUntil(() => !app.shows("id:attachment-row-2"), { timeout: 5_000 });
  expect(app.accessibility("id:attachment-summary-0")?.name).toContain("image/png");
});

test("v0.5.0 G3 store resume prefill lifecycle, agentic contract forwarding and steer safety", async () => {
  let currentToken: string | null = "tok-first";
  const steered: string[] = [];
  const gate = deferred<unknown>();
  const session: FakeSession = {
    turn: () => gate.promise,
    resumeToken: () => currentToken,
    steer: async (text) => {
      if (text === "reject") throw new Error("kernel steer rejected");
      steered.push(text);
    },
    close: async () => RECLAIM_PROOF,
  };
  const { store, contracts } = await setupV050Store(session);

  store.resumePrefill.set("tok-clear-profile");
  store.setProfile("structured_shot");
  expect(store.resumePrefill()).toBe(null);
  store.setProfile("agentic");
  store.resumePrefill.set("tok-clear-mode");
  store.chooseMode("real");
  expect(store.resumePrefill()).toBe(null);
  store.resumePrefill.set("tok-clear-host");
  store.selectRuntime({ handle: "rt_00000000000000000000000000000b02", entry: "codex" }, "real");
  expect(store.resumePrefill()).toBe(null);
  store.selectRuntime(V050_CODEX_RUNTIME, "real");

  await store.openSession();
  expect(contracts[0]).toMatchObject({ profile: "agentic", permissionMode: "denyAll" });
  expect("sandboxPolicy" in contracts[0]).toBe(false);
  expect("maxTurns" in contracts[0]).toBe(false);
  expect("instructions" in contracts[0]).toBe(false);
  expect("resume" in contracts[0]).toBe(false);
  expect(store.resumeToken()).toBe("tok-first");
  store.applyResume();
  expect(store.resumePrefill()).toBe("tok-first");
  store.clearResume();
  expect(store.resumePrefill()).toBe(null);
  store.applyResume();
  await store.closeSession();
  expect(store.resumePrefill()).toBe("tok-first");

  store.sandboxPolicy.set("workspace_write");
  store.instructions.set("Stay concise");
  store.maxTurns.set("3");
  await store.openSession();
  const forwarded = contracts[contracts.length - 1];
  expect(forwarded.resume).toBe("tok-first");
  expect(forwarded.sandboxPolicy).toBe("workspace_write");
  expect(forwarded.instructions).toBe("Stay concise");
  expect(forwarded.maxTurns).toBe(3);
  expect(store.resumePrefill()).toBe(null);
  currentToken = "tok-after-turn";
  await store.closeSession();

  store.maxTurns.set("0");
  const contractCount = contracts.length;
  await store.openSession();
  expect(store.openRefusal()?.code).toBe("INVALID_INPUT");
  expect(contracts.length).toBe(contractCount);
  store.maxTurns.set("2.5");
  await store.openSession();
  expect(store.openRefusal()?.code).toBe("INVALID_INPUT");
  expect(contracts.length).toBe(contractCount);
  store.maxTurns.set("");
  store.sandboxPolicy.set(null);
  store.instructions.set("");
  await store.openSession();
  const bare = contracts[contracts.length - 1];
  expect("resume" in bare).toBe(false);
  expect("sandboxPolicy" in bare).toBe(false);
  expect("instructions" in bare).toBe(false);
  expect("maxTurns" in bare).toBe(false);

  const turnRun = store.sendPrompt();
  await settle();
  expect(store.sending()).toBe(true);
  await store.steer("focus tests");
  expect(steered).toEqual(["focus tests"]);
  expect(store.steerText()).toBe("");
  expect(store.turnRefusal()).toBe(null);
  store.steerText.set("   ");
  await store.steer();
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(steered).toEqual(["focus tests"]);
  expect(store.sending()).toBe(true);
  await store.steer("reject");
  expect(store.turnRefusal()?.message).toContain("kernel steer rejected");
  expect(store.sending()).toBe(true);
  gate.resolve({ stop: { reason: "end_turn" }, usage: null });
  await turnRun;
  expect(store.sending()).toBe(false);
  expect(store.outcome()?.stop.reason).toBe("end_turn");
  expect(store.resumeToken()).toBe("tok-after-turn");
  await store.closeSession();
  store.dispose();

  const idle = await setupV050Store(session);
  await idle.store.steer("while closed");
  expect(idle.store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(steered).toEqual(["focus tests"]);
  idle.store.dispose();
});

test("v0.5.0 G3/G4 UI shows resume controls, Plan frame, structured tool update and rich usage", async () => {
  const app = await launchHarness("v050-frames-usage");
  await app.waitFor("id:open-session", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });
  expect(app.shows("id:sandbox-policy")).toBe(true);
  expect(app.shows("id:instructions")).toBe(true);
  expect(app.shows("id:max-turns")).toBe(true);
  await app.press("id:sandbox-policy-workspace_write");
  await app.clear("id:instructions");
  await app.type("id:instructions", "Be brief");
  await app.clear("id:max-turns");
  await app.type("id:max-turns", "4");
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });
  await app.waitFor("id:resume-token", { timeout: 15_000 });
  expect(app.accessibility("id:resume-token")?.name).toBe("resume-token-v050");
  await app.press("id:resume-copy");
  await app.press("id:resume-button");
  await app.waitFor("id:resume-prefill", { timeout: 5_000 });
  await app.press("id:resume-clear");
  await app.waitFor("id:resume-prefill", { state: "gone", timeout: 5_000 });

  await app.press("id:send-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.accessibility("id:frame-plan")?.name).toContain("Inspect");
  expect(app.texts()).toContain("Plan");
  expect(app.texts()).toContain("#1");
  expect(app.accessibility("id:frame-detail")?.name).toContain("call-1 build failed");
  expect(app.accessibility("id:tool-update-status")?.name).toContain("failed");
  expect(app.accessibility("id:tool-update-is-error")?.name).toContain("true");
  expect(app.accessibility("id:tool-update-exit-code")?.name).toContain("7");
  const diffText = app.accessibility("id:tool-update-diff")?.name ?? "";
  expect(diffText).toContain("-old line");
  expect(diffText).toContain("+new line");

  expect(app.accessibility("id:usage-cache-read")?.name).toContain("30");
  expect(app.accessibility("id:usage-cache-write")?.name).toContain("12");
  expect(app.accessibility("id:usage-reasoning")?.name).toContain("18");
  expect(app.accessibility("id:usage-cost")?.name).toContain("0.025");
  expect(app.accessibility("id:usage-context-used")?.name).toContain("210");
  expect(app.accessibility("id:usage-context-size")?.name).toContain("8192");

  await app.press("id:resume-button");
  await app.waitFor("id:resume-prefill", { timeout: 5_000 });
});

test("v0.5.0 G3 UI steer input drives Session.steer and refuses blank input without ending turn", async () => {
  const app = await launchHarness("v050-steer");
  await app.waitFor("id:open-session", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });
  await app.press("id:open-session");
  await app.waitFor("id:session-open-badge", { timeout: 15_000 });

  await app.press("id:steer-send");
  await app.waitFor("id:turn-refusal", { timeout: 5_000 });
  expect(app.accessibility("id:turn-refusal-code")?.name).toBe("INVALID_INPUT");

  await app.press("id:send-button");
  await app.waitUntil(() => app.enabled("id:cancel-button"), { timeout: 10_000 });
  await app.clear("id:steer-input");
  await app.type("id:steer-input", "keep going");
  await app.press("id:steer-send");
  await app.waitUntil(() => app.texts().some((text) => text.includes("steered:keep going")), {
    timeout: 10_000,
  });
  expect(app.shows("id:turn-outcome")).toBe(false);
  expect(app.shows("id:turn-refusal")).toBe(false);
  expect(app.value("id:steer-input")).toBe("");

  await app.press("id:steer-send");
  await app.waitFor("id:turn-refusal", { timeout: 5_000 });
  expect(app.shows("id:turn-outcome")).toBe(false);
  await app.press("id:cancel-button");
  await app.waitFor("id:turn-outcome", { timeout: 15_000 });
  expect(app.accessibility("id:outcome-reason")?.name).toContain("cancelled");
});

test("v0.5.0 G4 maps sanitized discovery failure reasons including spellings", () => {
  setLocale("en");
  const discovery: DiscoveryView = {
    runtimes: [],
    notInstalled: [],
    probeFailed: ["hermes-cli"],
    probeFailedReasons: [{ entry: "hermes", reason: "probe_spawn_failed" }],
    untrusted: ["grok"],
    untrustedReasons: [{ entry: "grok", reason: "untrusted_executable" }],
    adaptations: [
      makeAdaptation("hermes", { status: "probe_failed", reason: "discovery_probe_failed" }),
      makeAdaptation("grok", { status: "probe_failed", reason: "untrusted_file" }),
    ],
    spellings: [
      { spelling: "hermes", entry: "hermes" },
      { spelling: "hermes-cli", entry: "hermes" },
      { spelling: "grok", entry: "grok" },
    ],
  };
  const probeRows = canonicalBucketRows(discovery, "probeFailed");
  expect(probeRows[0].entry).toBe("hermes");
  expect(probeRows[0].failureReason).toBe("probe_spawn_failed");
  expect(canonicalBucketRows(discovery, "untrusted")[0].failureReason).toBe(
    "untrusted_executable",
  );
  expect(discoveryFailureForEntry(discovery, "hermes-cli")?.reason).toBe("probe_spawn_failed");
  expect(discoveryFailureForEntry(discovery, "omp")).toBe(null);
  for (const reason of [
    "untrusted_executable",
    "probe_batches_failed",
    "probe_timeout",
    "probe_exited",
    "probe_output_limit",
    "probe_spawn_failed",
    "probe_failed",
  ] as const) {
    expect(discoveryFailureReasonCopy(reason).length).toBeGreaterThan(0);
  }
});

test("v0.5.0 G4 UI surfaces sanitized discovery reasons in sidebar and Inspector copy", async () => {
  const app = await launchHarness("v050-discovery-reasons");
  await app.waitFor("id:attention-reason-hermes", { timeout: 30_000 });
  await app.waitFor("id:attention-reason-grok", { timeout: 15_000 });
  expect(app.accessibility("id:attention-reason-hermes")?.name).toContain("Startup probe timed out");
  expect(app.accessibility("id:attention-reason-grok")?.name).toContain(
    "Executable failed host trust checks",
  );

  await app.press("id:bucket-row-attention-hermes");
  await app.waitFor("id:inspector-discovery-failure-reason", { timeout: 15_000 });
  const inspectorReason = app.accessibility("id:inspector-discovery-failure-reason")?.name ?? "";
  expect(inspectorReason).toContain("hermes");
  expect(inspectorReason).toContain("Startup probe timed out");

  await app.press("id:language-zh-CN");
  await app.waitUntil(
    () => (app.accessibility("id:attention-reason-hermes")?.name ?? "").includes("启动探测超时"),
    { timeout: 10_000 },
  );
  expect(app.accessibility("id:inspector-discovery-failure-reason")?.name).toContain("启动探测超时");
  expect(app.accessibility("id:inspector-discovery-failure-reason")?.name).toContain("hermes");
  await app.press("id:language-en");
  await app.waitUntil(
    () =>
      (app.accessibility("id:attention-reason-hermes")?.name ?? "").includes(
        "Startup probe timed out",
      ),
    { timeout: 10_000 },
  );
});

test("theme toggle switches color scheme and resolved background tokens without hex assertions", async () => {
  const app = await launch();
  const cardBackground = () => app.viewStyle("id:console-card")?.backgroundColor ?? null;
  try {
    await app.waitFor("id:theme-light", { timeout: 15_000 });
    const lightSelected = app.accessibility("id:theme-light")?.selected === true;
    if (!lightSelected) {
      await app.press("id:theme-light");
      await app.waitUntil(() => app.accessibility("id:theme-light")?.selected === true, {
        timeout: 5_000,
      });
    }
    const lightBackground = cardBackground();
    expect(lightBackground).toBeTruthy();
    expect(app.accessibility("id:theme-light")?.selected).toBe(true);
    expect(app.accessibility("id:theme-dark")?.selected).toBe(false);

    await app.press("id:theme-dark");
    await app.waitUntil(
      () =>
        app.accessibility("id:theme-dark")?.selected === true &&
        cardBackground() !== null &&
        cardBackground() !== lightBackground,
      { timeout: 5_000 },
    );
    const darkBackground = cardBackground();
    expect(app.accessibility("id:theme-dark")?.selected).toBe(true);
    expect(app.accessibility("id:theme-light")?.selected).toBe(false);
    expect(darkBackground).not.toBe(lightBackground);

    await app.press("id:theme-light");
    await app.waitUntil(
      () =>
        app.accessibility("id:theme-light")?.selected === true &&
        cardBackground() === lightBackground,
      { timeout: 5_000 },
    );
    expect(app.accessibility("id:theme-light")?.selected).toBe(true);
    expect(app.accessibility("id:theme-dark")?.selected).toBe(false);
    expect(cardBackground()).toBe(lightBackground);
    expect(cardBackground()).not.toBe(darkBackground);
  } finally {
    if (app.accessibility("id:theme-dark")?.selected) await app.press("id:theme-light");
  }
});

test("AC-1 codex and non-hardcoded drivers switch models by supportsSetModel and supportsModelProvider", async () => {
  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000d1", entry: "codex" };
  const m1 = makeModel({ modelId: "codex-m1" });
  const m2 = makeModel({ modelId: "codex-m2", provider: "openai" });
  const m3 = makeModel({ modelId: "codex-m3" });
  const mBad = makeModel({ modelId: "codex-bad" });
  const calls: { modelId: string; provider?: string | null }[] = [];
  const discovery: DiscoveryView = {
    ...readyDiscovery(runtime),
    adaptations: [
      makeAdaptation("codex", {
        catalogAvailable: false,
        catalogSource: null,
        catalogTier: "session_advertised",
        profileBindings: [
          makeBinding("codex", "agentic", {
            driver: "dsh",
            supportsSetModel: true,
            supportsModelProvider: true,
          }),
        ],
      }),
    ],
  };
  const store = createStore(async () =>
    fakeHub(discovery, {
      openSession: async () => ({
        turn: async () => ({ stop: { reason: "end_turn" } }),
        advertisedModels: async () => [m1, m2, m3, mBad],
        currentModel: async () => m1,
        setModel: async (selection) => {
          calls.push(selection);
          if (selection.modelId === mBad.modelId) {
            throw { code: "INVALID_INPUT", message: "unsafe model id", promptDispatched: false };
          }
        },
        close: async () => RECLAIM_PROOF,
      }),
    }),
  );
  await store.discover();
  await settle(16);
  await store.openSession();
  await settle(16);

  await store.selectAdvertisedModel(m2);
  expect(calls).toEqual([{ provider: "openai", modelId: "codex-m2" }]);
  expect(store.sessionCurrentModel()?.modelId).toBe("codex-m2");

  await store.selectAdvertisedModel(m3);
  expect(calls).toEqual([
    { provider: "openai", modelId: "codex-m2" },
    { provider: "openai", modelId: "codex-m3" },
  ]);

  store.consent.set({ ...store.consent(), provider: "host_managed" });
  store.override.set(null);
  await store.selectAdvertisedModel(m1);
  expect(calls).toEqual([
    { provider: "openai", modelId: "codex-m2" },
    { provider: "openai", modelId: "codex-m3" },
    { modelId: "codex-m1" },
  ]);
  expect(store.override()?.modelId).toBe("codex-m1");
  expect(store.sessionCurrentModel()?.modelId).toBe("codex-m1");
  expect(store.turnRefusal()).toBe(null);

  store.consent.set({ ...store.consent(), provider: "" });
  store.override.set(null);
  await store.selectAdvertisedModel(m3);
  expect(calls).toEqual([
    { provider: "openai", modelId: "codex-m2" },
    { provider: "openai", modelId: "codex-m3" },
    { modelId: "codex-m1" },
    { modelId: "codex-m3" },
  ]);
  expect(store.sessionCurrentModel()?.modelId).toBe("codex-m3");

  await store.selectAdvertisedModel(mBad);
  expect(store.override()?.modelId).toBe("codex-bad");
  expect(store.turnRefusal()?.code).toBe("INVALID_INPUT");
  expect(store.turnRefusal()?.message).toBe("unsafe model id");
  expect(store.sessionCurrentModel()?.modelId).toBe("codex-m3");
  store.dispose();

  const gated = createStore(async () =>
    fakeHub(
      {
        ...discovery,
        adaptations: [
          makeAdaptation("codex", {
            catalogAvailable: false,
            catalogSource: null,
            catalogTier: "session_advertised",
            profileBindings: [
              makeBinding("codex", "agentic", {
                driver: "codex",
                supportsSetModel: false,
                supportsModelSelection: true,
              }),
            ],
          }),
        ],
      },
      {
        openSession: async () => ({
          turn: async () => ({ stop: { reason: "end_turn" } }),
          advertisedModels: async () => [m1, m2],
          currentModel: async () => m1,
          setModel: async (selection) => {
            calls.push(selection);
          },
          close: async () => RECLAIM_PROOF,
        }),
      },
    ),
  );
  await gated.discover();
  await settle(16);
  await gated.openSession();
  await settle(16);
  await gated.selectAdvertisedModel(m2);
  expect(calls).toHaveLength(5);
  expect(gated.effectiveConsent().modelId).toBe("codex-m2");
  expect(gated.sessionCurrentModel()?.modelId).toBe("codex-m1");
  gated.dispose();
});

test("AC-1 approvalTimeoutMs validates and forwards ContractView.approvalTimeoutMs and resets on target change", async () => {
  const session: FakeSession = { close: async () => RECLAIM_PROOF };
  const { store, contracts } = await setupV050Store(session);
  await store.openSession();
  expect("approvalTimeoutMs" in contracts[0]).toBe(false);
  await store.closeSession();

  store.approvalTimeoutMs.set(" 2500 ");
  await store.openSession();
  expect(contracts[1].approvalTimeoutMs).toBe(2500);
  await store.closeSession();

  for (const invalid of ["0", "-1", "1.5", "abc"]) {
    store.approvalTimeoutMs.set(invalid);
    await store.openSession();
    expect(store.sessionOpen()).toBe(false);
    expect(store.openRefusal()?.code).toBe("INVALID_INPUT");
    expect(store.openRefusal()?.message).toBe("Approval timeout must be a positive integer in milliseconds.");
  }
  expect(contracts.length).toBe(2);
  store.selectRuntime({ handle: "rt_000000000000000000000000000000d2", entry: "fixture-scripted" }, "loopback");
  expect(store.approvalTimeoutMs()).toBe("");
  expect(RECLAIM_PROOF.cleanup).toBe("done");
  store.dispose();
});

test("AC-1 refusal trustReason and recovery helpers surface structured metadata", async () => {
  setLocale("en");
  expect(AgentsHub.refusalTrustReason({ code: "UNTRUSTED_FILE", trustReason: "foreign_owner" })).toBe("foreign_owner");
  expect(AgentsHub.refusalTrustReason({ code: "TIMEOUT", trustReason: "foreign_owner" })).toBe(null);
  expect(AgentsHub.refusalRetryable({ code: "RATE_LIMITED" })).toBe(true);

  const runtime: RuntimeView = { handle: "rt_000000000000000000000000000000d3", entry: "codex" };
  const store = createStore(async () =>
    fakeHub(readyDiscovery(runtime), {
      openSession: async () => {
        throw { code: "UNTRUSTED_FILE", message: "foreign owner", promptDispatched: false, trustReason: "foreign_owner" };
      },
    }),
  );
  await store.discover();
  await settle(16);
  await store.openSession();
  const refusal = store.openRefusal() as WorkbenchRefusal | null;
  expect(refusal?.code).toBe("UNTRUSTED_FILE");
  expect(refusal?.trustReason).toBe("foreign_owner");
  expect(refusal?.recoveryClass).toBe("external_action");
  store.dispose();
});

test("AC-1 eight capability flags drive Console disable state and Inspector flag badges", async () => {
  const app = await launchHarness("capability-flags-gating");
  await app.waitFor("id:open-session", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });
  expect(app.accessibility("id:selected-runtime")?.name).toContain("flagless");

  const gatedIds = [
    "policy-interactive", "sandbox-policy-host_default", "sandbox-policy-clear",
    "instructions", "max-turns", "approval-timeout-ms", "attachment-kind-text",
    "attachment-kind-image_base64", "attachment-add", "steer-input", "steer-send",
  ];
  const flagTestIds = [
    "multimodal", "steering", "sandbox-policy", "instructions",
    "max-turns", "session-env", "set-model", "interactive-approval",
  ];
  for (const id of gatedIds) expect(app.enabled(`id:${id}`)).toBe(false);
  for (const flag of flagTestIds) {
    expect(app.shows(`id:inspector-flag-${flag}`)).toBe(true);
    expect(app.accessibility(`id:inspector-flag-${flag}`)?.name).toBe("Unsupported");
  }
  expect(app.shows("id:multimodal-unsupported-note")).toBe(true);
  expect(app.shows("id:steering-unsupported-note")).toBe(true);

  await app.press("id:runtime-flagged");
  await app.waitUntil(() => app.accessibility("id:selected-runtime")?.name?.includes("flagged") ?? false, { timeout: 5_000 });
  for (const id of gatedIds) expect(app.enabled(`id:${id}`)).toBe(true);
  for (const flag of flagTestIds) {
    expect(app.shows(`id:inspector-flag-${flag}`)).toBe(true);
    expect(app.accessibility(`id:inspector-flag-${flag}`)?.name).toBe("Supported");
  }
  expect(app.shows("id:multimodal-unsupported-note")).toBe(false);
  expect(app.shows("id:steering-unsupported-note")).toBe(false);

  await app.type("id:approval-timeout-ms", "4500");
  expect(app.value("id:approval-timeout-ms")).toBe("4500");
});

test("AC-1 RefusalCard renders TrustFailureReason and recovery class in en and zh-CN", async () => {
  const app = await launchHarness("trust-refusal");
  await app.waitFor("id:open-session", { timeout: 30_000 });
  await app.waitUntil(() => app.enabled("id:open-session"), { timeout: 15_000 });

  await app.press("id:open-session");
  await app.waitFor("id:open-refusal-trust-reason", { timeout: 15_000 });
  expect(app.accessibility("id:open-refusal-code")?.name).toBe("UNTRUSTED_FILE");
  expect(app.accessibility("id:open-refusal-trust-reason")?.name).toBe(
    "Trust failure reason: File is world-writable.",
  );
  expect(app.accessibility("id:open-refusal-recovery")?.name).toContain("Recovery:");

  await app.press("id:language-zh-CN");
  await app.waitUntil(
    () => app.accessibility("id:open-refusal-trust-reason")?.name?.includes("文件对所有用户可写") ?? false,
    { timeout: 5_000 },
  );
  expect(app.accessibility("id:open-refusal-recovery")?.name).toContain("恢复方式");
  await app.press("id:language-en");

  await app.press("id:runtime-rate-limit");
  await app.waitUntil(() => !app.shows("id:open-refusal"), { timeout: 5_000 });
  await app.press("id:open-session");
  await app.waitFor("id:open-refusal-recovery", { timeout: 15_000 });
  expect(app.accessibility("id:open-refusal-code")?.name).toBe("RATE_LIMITED");
  expect(app.shows("id:open-refusal-trust-reason")).toBe(false);
});
