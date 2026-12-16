import { expect, open, test } from "nsh/test";
import { AgentsHub } from "agents-hub";
import { readFile } from "fs/promises";

const consent = {
  provider: "fixture",
  modelId: "fixture-model",
  api: "fixture",
  baseUrl: "https://fixture.invalid",
};

const pureRequest = {
  profile: "pure_reasoning" as const,
  consent,
  prompt: '{"ok":true}',
  outputSchema: { type: "object" },
};

test("opaque discovery and real-driver PureReasoning refusal", async () => {
  const app = await open("./App.tsx");
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  const real = discovery.runtimes.filter((runtime) => runtime.entry !== "fixture-scripted").slice(0, 2);
  const refusals = [];
  for (const runtime of real) {
    try {
      await hub.openSession(runtime, { profile: "pure_reasoning" });
    } catch (error) {
      refusals.push(AgentsHub.parseRefusal(error));
    }
  }
  const serialized = JSON.stringify({ discovery, refusals });
  expect(serialized.includes("/Users/")).toBe(false);
  expect(serialized.includes("command")).toBe(false);
  expect(serialized.includes("environ")).toBe(false);
  expect(refusals.length).toBeGreaterThanOrEqual(2);
  for (const refusal of refusals) expect(refusal?.code).toBe("UNSUPPORTED");
  await hub.close();
});

test("scripted attestation refusal preserves zero prompt count", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["attest state"]);
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
  const session = await hub.openSession(fixture, { profile: "pure_reasoning" });
  for (const [field, code] of [
    ["state", "PRELUDE_STATE_MISSING"],
    ["system_prompt", "SEAL_SYSTEM_PROMPT_NOT_EMPTY"],
    ["tools", "SEAL_TOOLS_NOT_EMPTY"],
    ["history", "SEAL_HISTORY_NOT_EMPTY"],
    ["model", "PRELUDE_MODEL_UNREADABLE"],
    ["list", "PRELUDE_MODEL_LIST_NOT_PINNED"],
    ["destination", "DESTINATION_CHANGED"],
    ["upstream", "UPSTREAM_CHANGED"],
  ]) {
    await app.fake("agents-hub", "script", [`attest ${field}`]);
    let parsed = null;
    try {
      await session.turn(pureRequest, () => {});
    } catch (error) {
      parsed = AgentsHub.parseRefusal(error);
    }
    expect(parsed?.code).toBe(code);
    expect(await app.fake("agents-hub", "prompt_count")).toBe(0);
  }
  await app.fake("agents-hub", "script", ["attest ok"]);
  const outcome = await session.turn(pureRequest, () => {});
  expect(outcome.stop.reason).toBe("end_turn");
  expect(await app.fake("agents-hub", "prompt_count")).toBe(1);
  expect((await session.close()).cleanup).toBe("skipped");
  await hub.close();
});

test("scripted permission callback decides and real callbacks refuse", async () => {
  const app = await open("./App.tsx");
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
  const real = discovery.runtimes.find((runtime) => runtime.entry !== "fixture-scripted")!;
  const allow = await hub.openSession(fixture, { profile: "agentic", policy: () => ({ allow: true }) });
  const allowed = await allow.turn({ profile: "agentic", prompt: "run" }, () => {});
  const deny = await hub.openSession(fixture, { profile: "agentic", policy: () => ({ allow: false }) });
  const denied = await deny.turn({ profile: "agentic", prompt: "run" }, () => {});
  let realCode = null;
  try {
    await hub.openSession(real, { profile: "agentic", policy: () => ({ allow: true }) });
  } catch (error) {
    realCode = AgentsHub.parseRefusal(error)?.code;
  }
  expect(allowed.stop.reason).toBe("end_turn");
  expect(denied.stop.reason).toBe("cancelled");
  expect(realCode).toBe("UNSUPPORTED");
  await allow.close();
  await deny.close();
  await hub.close();
});

test("generated declarations contain no host boundary terms", async () => {
  await open("./App.tsx");
  const dts = await readFile(".nsh/types/agents-hub.d.ts", "utf8");
  for (const word of ["command", "shell", "path", "exec", "spawn", "environ", "credential", "pid"]) {
    expect(dts.toLowerCase().includes(word)).toBe(false);
  }
  expect(dts).toContain("static open(options?: OpenOptions | null): Promise<AgentsHub>");
  expect(dts).toContain("openSession(runtime: RuntimeView, contract: ContractView): Promise<Session>");
});
