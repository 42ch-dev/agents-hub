import { expect, open, test } from "nsh/test";

async function launch() {
  const app = await open("./App.tsx", { width: 1280, height: 900, platform: "macos" });
  await app.waitFor("id:runtime-fixture-scripted", { timeout: 30_000 });
  return app;
}

test("auto-discovery renders all five buckets with opaque handle prefixes and capabilities", async () => {
  const app = await launch();
  const texts = app.texts();
  for (const bucket of ["runtimes", "detected", "notInstalled", "untrusted", "probeFailed"]) {
    expect(texts).toContain(bucket);
  }
  expect(texts).toContain("fixture-scripted");
  expect(texts.some((text) => /^rt_[0-9a-f]{8}…$/.test(text))).toBe(true);
  expect(texts.some((text) => /^rt_[0-9a-f]{32}$/.test(text))).toBe(false);
  expect(app.enabled("id:runtime-fixture-scripted")).toBe(false);
  expect(texts.some((text) => text.includes("nsh-core 0.10 refuses JS permission callbacks on real drivers (UNSUPPORTED)"))).toBe(true);

  await app.press("id:mode-loopback");
  await app.press("id:runtime-fixture-scripted");
  await app.waitFor("id:cap-permissionPolicy");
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

  if (app.shows("id:runtime-omp")) {
    await app.press("id:mode-real");
    await app.press("id:runtime-omp");
    await app.press("id:probe-button");
    await app.waitFor("id:probe-refusal", { timeout: 15_000 });
    expect(app.texts()).toContain("CONSENT_MISSING");
  } else {
    console.log("OMP_PROBE_REFUSAL_SKIPPED reason=omp-not-discovered");
  }
});
