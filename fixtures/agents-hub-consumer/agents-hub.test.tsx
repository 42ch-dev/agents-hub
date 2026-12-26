import { expect, open, test } from "nsh/test";
import { AgentsHub } from "agents-hub";
import type {
  ContractView,
  FrameView,
  McpServerView,
  RuntimeView,
  TurnRequestView,
} from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";
import type { DevSession } from "agents-hub-dev";
async function openHub() {
  return DevAgentsHub.open();
}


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

test("using disposes an open session", async () => {
  const hub = await openHub();
  try {
    const discovery = await hub.discover();
    const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
    if (!runtime) throw new Error("fixture-scripted runtime missing");
    let disposed: DevSession | null = null;
    {
      using session = await hub.openSession(runtime, { profile: "agentic" });
      disposed = session;
    }
    let refusal: unknown = null;
    try {
      await disposed.close();
    } catch (error) {
      refusal = error;
    }
    expect(refusal instanceof Error).toBe(true);
    const parsed = AgentsHub.parseRefusal(refusal);
    expect(parsed?.code).toBe("HANDLE_CLOSED");
    expect(parsed?.promptDispatched).toBe(false);
  } finally {
    await hub.close();
  }
});

test("opaque discovery and real-driver PureReasoning refusal", async () => {
  const app = await open("./App.tsx");
  const hub = await openHub();
  const discovery = await hub.discover();
  const real = discovery.runtimes.filter(
    (runtime) => runtime.entry !== "fixture-scripted" && runtime.entry !== "fixture-latency-process",
  );
  const refusals = [];
  expect(Object.keys(discovery).sort()).toEqual([
    "adaptations",
    "notInstalled",
    "probeFailed",
    "probeFailedReasons",
    "runtimes",
    "spellings",
    "untrusted",
    "untrustedReasons",
  ]);
  for (const runtime of discovery.runtimes) {
    expect(Object.keys(runtime).sort()).toEqual(["entry", "handle"]);
  }
  for (const failure of [...discovery.probeFailedReasons, ...discovery.untrustedReasons]) {
    expect(Object.keys(failure).sort()).toEqual(["entry", "reason"]);
  }
  if (real.length > 0) {
    for (const runtime of real) {
      let pureReady = false;
      try {
        pureReady = hub.inspectProfile(runtime, "pure_reasoning").status === "ready";
      } catch {
        pureReady = false;
      }
      if (pureReady) {
        console.log(`REAL_PURE_REASONING_SUPPORTED entry=${runtime.entry}`);
        continue;
      }
      let refusal = null;
      try {
        const session = await hub.openSession(runtime, { profile: "pure_reasoning" });
        await session.close();
      } catch (error) {
        refusal = AgentsHub.parseRefusal(error);
      }
      expect(Object.keys(refusal ?? {}).sort()).toEqual(["code", "message", "promptDispatched"]);
      expect(refusal?.code).toBe("UNSUPPORTED");
      refusals.push(refusal);
    }
  } else {
    console.log("REAL_RUNTIME_SKIPPED reason=no-real-runtime-discovered");
  }
  const forbiddenKeys = ["command", "shell", "exec", "spawn", "environ", "environment", "credential", "pid", "path"];
  const checkOpaque = (value: unknown) => {
    if (typeof value === "string") {
      expect(/(?:\/Users\/|\/home\/|\/tmp\/|\/var\/folders\/)/.test(value)).toBe(false);
    } else if (Array.isArray(value)) {
      value.forEach(checkOpaque);
    } else if (value !== null && typeof value === "object") {
      for (const [key, nested] of Object.entries(value)) {
        expect(forbiddenKeys.includes(key.toLowerCase())).toBe(false);
        checkOpaque(nested);
      }
    }
  };
  checkOpaque({ discovery, refusals });
  await hub.close();
});

test("scripted attestation refusal preserves zero prompt count", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["attest state"]);
  const hub = await openHub();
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
  expect((await session.close()).cleanup).toBe("failed");
  await hub.close();
});

test("scripted permission modes decide and unmanaged allowAll refuses", async () => {
  const app = await open("./App.tsx");
  const hub = await openHub();
  const discovery = await hub.discover();
  const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
  await app.fake("agents-hub", "script", ["permission"]);
  expect(hub.inspectProfile(fixture, "agentic").capabilities.permissionPolicy).toBe(true);
  const allow = await hub.openSession(fixture, { profile: "agentic", permissionMode: "allowAll" });
  const allowed = await allow.turn({ profile: "agentic", prompt: "run" }, () => {});
  const deny = await hub.openSession(fixture, { profile: "agentic", permissionMode: "denyAll" });
  const denied = await deny.turn({ profile: "agentic", prompt: "run" }, () => {});
  expect(allowed.stop.reason).toBe("end_turn");
  expect(denied.stop.reason).toBe("cancelled");
  await allow.close();
  await deny.close();
  let unmanaged: RuntimeView | null = null;
  for (const runtime of discovery.runtimes) {
    if (runtime.entry === "fixture-scripted" || runtime.entry === "fixture-latency-process") continue;
    try {
      if (!hub.inspectProfile(runtime, "agentic").capabilities.permissionPolicy) {
        unmanaged = runtime;
        break;
      }
    } catch {
      // Drivers absent from this feature build are not candidates.
    }
  }
  if (unmanaged) {
    let realRefusal = null;
    try {
      await hub.openSession(unmanaged, { profile: "agentic", permissionMode: "allowAll" });
    } catch (error) {
      realRefusal = AgentsHub.parseRefusal(error);
    }
    expect(realRefusal?.code).toBe("UNSUPPORTED");
  } else {
    console.log("PERMISSION_UNMANAGED_SKIPPED reason=no-unmanaged-runtime-discovered");
  }
  await hub.close();
});

test("structured events preserve order, sequence and payload canaries", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["structured-events"]);
  const hub = await openHub();
  const discovery = await hub.discover();
  const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
  const session = await hub.openSession(fixture, { profile: "pure_reasoning" });
  const frames: FrameView[] = [];
  const outcome = await session.turn(pureRequest, (frame) => {
    frames.push(frame);
  });
  expect(outcome.stop.reason).toBe("end_turn");
  expect(frames.map((frame) => frame.seq)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  expect(frames.map((frame) => frame.kind)).toEqual([
    "thought", "status", "tool_call", "tool_call_update", "text", "status", "text", "plan",
  ]);
  expect(frames[0]).toEqual({ seq: 1, kind: "thought", delta: "reason" });
  expect(frames[1]).toEqual({ seq: 2, kind: "status", message: "running" });
  expect(frames[2]).toEqual({
    seq: 3,
    kind: "tool_call",
    id: "call-1",
    name: "read",
    input: { nested: { password: "canary-password", api_key: "canary-key", keep: "yes" } },
  });
  expect(frames[3]).toEqual({ seq: 4, kind: "tool_call_update", id: "call-1", output: "done" });
  expect(frames[4]).toEqual({ seq: 5, kind: "text", delta: "answer" });
  expect(frames[5]).toEqual({ seq: 6, kind: "status", message: "failed" });
  expect(frames[6]).toEqual({ seq: 7, kind: "text", delta: "/Users/canary/private" });
  expect(frames[7]).toEqual({ seq: 8, kind: "plan", text: "arbitrary driver status" });
  const serialized = JSON.stringify(frames);
  for (const canary of ["canary-password", "canary-key", "/Users/canary/private"]) {
    expect(serialized.includes(canary)).toBe(true);
  }
  const resetFrames: FrameView[] = [];
  const first = await session.turn(pureRequest, (frame) => resetFrames.push(frame));
  const second = await session.turn(pureRequest, (frame) => resetFrames.push(frame));
  expect(first.stop.reason).toBe("end_turn");
  expect(second.stop.reason).toBe("end_turn");
  expect(resetFrames.slice(0, 8).map((frame) => frame.seq)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  expect(resetFrames.slice(8).map((frame) => frame.seq)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
  await session.close();
  await hub.close();
});

test("turn error drains frames posted before the refusal", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["frames-then-fail 3"]);
  const hub = await openHub();
  const discovery = await hub.discover();
  const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
  const session = await hub.openSession(fixture, { profile: "pure_reasoning" });
  const frames: string[] = [];
  let refusal = null;
  try {
    await session.turn(pureRequest, (frame) => {
      if (frame.kind === "text") frames.push(frame.delta);
    });
  } catch (error) {
    refusal = AgentsHub.parseRefusal(error);
  }
  expect(refusal?.code).toBe("INTERNAL");
  expect(frames).toEqual(["frame-0", "frame-1", "frame-2"]);
  await session.close();
  await hub.close();
});

test("v0.5.0 refusal codes, rich contract views and usage shape", async () => {
  const app = await open("./App.tsx");
  const codes = AgentsHub.refusalCodes();
  for (const code of ["RATE_LIMITED", "QUOTA_EXCEEDED", "MODEL_NOT_FOUND", "CONTEXT_OVERFLOW"]) {
    expect(codes).toContain(code);
  }
  const remoteMcp: McpServerView = {
    transport: "http",
    name: "fixture-http",
    url: "https://mcp.example.invalid/http",
    headerEnvKeys: ["FIXTURE_HEADER_TOKEN"],
  };
  expect(remoteMcp.transport === "http" ? remoteMcp.headerEnvKeys : null).toEqual(["FIXTURE_HEADER_TOKEN"]);
  const contract: ContractView = {
    profile: "agentic",
    permissionMode: "allowAll",
    sandboxPolicy: "workspace_write",
    instructions: "Answer briefly.",
    maxTurns: 2,
    env: [{ key: "FIXTURE_MODE", value: "test" }],
  };
  await app.fake("agents-hub", "script", ["permission"]);
  const hub = await openHub();
  try {
    const discovery = await hub.discover();
    const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
    let contractRefusal = null;
    try {
      await hub.openSession(fixture, contract);
    } catch (error) {
      contractRefusal = AgentsHub.parseRefusal(error);
    }
    expect(contractRefusal?.code).toBe("UNSUPPORTED");
    expect(contractRefusal?.promptDispatched).toBe(false);
    const session = await hub.openSession(fixture, { profile: "agentic", permissionMode: "allowAll" });
    try {
      expect(session.resumeToken()).toBeNull();
      let steerRefusal = null;
      try {
        await session.steer("steer");
      } catch (error) {
        steerRefusal = AgentsHub.parseRefusal(error);
      }
      expect(steerRefusal?.code).toBe("UNSUPPORTED");
      const request: TurnRequestView = {
        profile: "agentic",
        prompt: "describe",
        attachments: [{ type: "text", text: "hello" }],
      };
      const outcome = await session.turn(request, () => {});
      expect(outcome.stop.reason).toBe("end_turn");
    } finally {
      await session.close();
    }
    await app.fake("agents-hub", "script", ["usage 12 34"]);
    const usageSession = await hub.openSession(fixture, { profile: "pure_reasoning" });
    try {
      const outcome = await usageSession.turn(pureRequest, () => {});
      expect(outcome.usage?.inputTokens).toBe(12);
      expect(outcome.usage?.outputTokens).toBe(34);
      expect(outcome.usage?.cacheReadTokens ?? null).toBeNull();
    } finally {
      await usageSession.close();
    }
  } finally {
    await hub.close();
  }
});

test("runtime surface has no arbitrary host operations", async () => {
  const hub = await openHub();
  for (const method of ["command", "shell", "exec", "spawn", "environ", "credential", "pid", "path"]) {
    expect(method in hub).toBe(false);
  }
  await hub.close();
});
