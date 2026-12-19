import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { AgentsHub } from "agents-hub";
import type { RuntimeView } from "agents-hub";
import { allowAll, denyAll, injectMcp, openForemanHub, runForemanTurn } from "./src/foreman-turn";

async function scripted(app: App) {
  const flow = await openForemanHub();
  const runtime = flow.discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
  if (!runtime) throw new Error("scripted runtime missing");
  return { ...flow, runtime };
}

test("scripted permission modes decide the turn and close returns proof", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["permission"]);
  const { hub, runtime } = await scripted(app);
  try {
    const allowedFrames: string[] = [];
    const allowed = await runForemanTurn(hub, runtime, allowAll, "run", (frame) => {
      if (frame.kind === "text") allowedFrames.push(frame.delta);
    });
    expect(allowed.outcome.stop.reason).toBe("end_turn");
    expect(allowed.proof).toEqual({
      reason: "shutdown",
      leaderExit: "gone",
      treeExit: "gone",
      survivors: 0,
      abort: "not_requested",
      cleanup: "skipped",
      escalatedToKill: false,
      class: "reclaimed",
    });
    expect(Object.keys(allowed.proof).sort()).toEqual([
      "abort", "class", "cleanup", "escalatedToKill", "leaderExit", "reason", "survivors", "treeExit",
    ]);

    const denied = await runForemanTurn(hub, runtime, denyAll, "run", () => {});
    expect(denied.outcome.stop.reason).toBe("cancelled");
    expect(denied.proof.class).toBe("reclaimed");
    console.log(`SCRIPTED_FOREMAN ${JSON.stringify({ allowed, denied, allowedFrames })}`);
  } finally {
    await hub.close();
  }
});

test("rejected turn closes the opened session before rethrowing", async () => {
  let closes = 0;
  const runtime = { handle: "rt_0000000000000000000000", entry: "fixture-scripted" } as unknown as RuntimeView;
  const hub = {
    probe: async () => ({ runtime, driver: "acp", negotiated: {}, handshakeMs: 0 }),
    openSession: async () => ({
      turn: async () => {
        throw new Error("turn refused");
      },
      close: async () => {
        closes += 1;
        return { class: "reclaimed" };
      },
    }),
  } as unknown as AgentsHub;
  let message = "";
  try {
    await runForemanTurn(hub, runtime, allowAll, "fail", () => {});
  } catch (error) {
    message = error instanceof Error ? error.message : String(error);
  }
  expect(message).toBe("turn refused");
  expect(closes).toBe(1);
});

test("rejected turn keeps close failure observable on the turn error", async () => {
  let closes = 0;
  const turnError = new Error("turn refused");
  const closeError = new Error("reclaim failed");
  const runtime = { handle: "rt_0000000000000000000000", entry: "fixture-scripted" } as unknown as RuntimeView;
  const hub = {
    probe: async () => ({ runtime, driver: "acp", negotiated: {}, handshakeMs: 0 }),
    openSession: async () => ({
      turn: async () => {
        throw turnError;
      },
      close: async () => {
        closes += 1;
        throw closeError;
      },
    }),
  } as unknown as AgentsHub;
  let caught: unknown;
  try {
    await runForemanTurn(hub, runtime, allowAll, "fail", () => {});
  } catch (error) {
    caught = error;
  }
  expect(closes).toBe(1);
  expect(caught).toBe(turnError);
  expect((caught as Error).message).toBe("turn refused");
  expect((caught as Error & { closeError?: unknown }).closeError).toBe(closeError);
});

test("discovered real drivers keep MCP false and refuse unsupported contracts", async () => {
  const app = await open("./App.tsx");
  const { hub, discovery } = await scripted(app);
  try {
    const real = discovery.runtimes.filter((runtime) => runtime.entry !== "fixture-scripted" && runtime.entry !== "fixture-latency-process");
    const probes = [];
    for (const runtime of real) {
      let capabilities = null;
      let capabilityCode = null;
      let supportedProfiles = null;
      try {
        capabilities = hub.capabilities(runtime);
      } catch (error) {
        capabilityCode = AgentsHub.parseRefusal(error)?.code;
      }
      if (capabilities) {
        expect(capabilities.mcpInjection).toBe(false);
        expect(hub.capabilitySupport(runtime).mcpInjection).not.toBe("supported");
        const pureReasoningSupport = hub.pureReasoningSupport(runtime);
        supportedProfiles = hub.supportedProfiles(runtime);
        if (runtime.entry === "omp") {
          expect(pureReasoningSupport).toEqual({
            zeroToolSeal: "supported",
            destinationAttestation: "supported",
          });
          expect(supportedProfiles).toContain("pure_reasoning");
        } else {
          expect(
            pureReasoningSupport.zeroToolSeal === "supported" &&
              pureReasoningSupport.destinationAttestation === "supported",
          ).toBe(false);
          expect(supportedProfiles).not.toContain("pure_reasoning");
        }
      } else {
        expect(capabilityCode).toBe("UNSUPPORTED");
      }
      console.log(`REAL_CAPABILITIES ${runtime.entry} ${JSON.stringify({ capabilities, capabilityCode })}`);
      let mcpCode = null;
      try {
        injectMcp(hub, runtime);
      } catch (error) {
        if (error !== null && typeof error === "object" && "code" in error) {
          const code = error.code;
          if (typeof code === "string") mcpCode = code;
        }
      }
      expect(mcpCode).toBe("UNSUPPORTED");
      let pureCode = null;
      let opened = null;
      try {
        opened = await hub.openSession(runtime, { profile: "pure_reasoning" });
      } catch (error) {
        pureCode = AgentsHub.parseRefusal(error)?.code;
      }
      if (runtime.entry === "omp") {
        if (opened === null) throw new Error(`omp session refused: ${pureCode}`);
        const proof = await opened.close();
        expect(proof.class).toBe("reclaimed");
      } else {
        expect(pureCode).toBe("UNSUPPORTED");
      }
      if (capabilities && !capabilities.permissionPolicy && supportedProfiles?.includes("agentic")) {
        let policyCode = null;
        try {
          await hub.openSession(runtime, { profile: "agentic", permissionMode: allowAll });
        } catch (error) {
          policyCode = AgentsHub.parseRefusal(error)?.code;
        }
        expect(policyCode).toBe("UNSUPPORTED");
      }
    }
    for (const runtime of real.slice(0, 2)) {
      try {
        const probe = await hub.probe(runtime);
        probes.push({ entry: runtime.entry, driver: probe.driver, handshakeMs: probe.handshakeMs });
      } catch (error) {
        probes.push({ entry: runtime.entry, refusal: AgentsHub.parseRefusal(error)?.code });
      }
    }
    console.log(`REAL_FOREMAN_PROBES ${JSON.stringify(probes)}`);
    console.log(`REAL_FOREMAN_REFUSALS ${JSON.stringify({ pureReasoning: real.length, mcp: real.length })}`);
  } finally {
    await hub.close();
  }
});

test("installed codex SDK completes real probe AgenticSession and close without a model prompt", async () => {
  await open("./App.tsx");
  const { hub, discovery } = await openForemanHub();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "codex");
  if (!runtime) {
    console.log("FACTORY_REAL_RUNTIME SKIPPED_NO_RUNTIME");
    await hub.close();
    return;
  }
  try {
    expect(hub.capabilities(runtime).permissionPolicy).toBe(true);
    const probe = await hub.probe(runtime);
    const session = await hub.openSession(runtime, { profile: "agentic", permissionMode: allowAll });
    const proof = await session.close();
    expect(probe.driver).toBe("codex");
    expect(proof.reason).toBe("shutdown");
    expect(["gone", "zombies_only"]).toContain(proof.treeExit);
    expect(proof.survivors).toBe(0);
    expect(proof.abort).toBe("not_requested");
    expect(proof.cleanup).toBe("done");
    expect(proof.class).toBe("reclaimed");
    console.log(`REAL_PROCESS_FOREMAN ${JSON.stringify({ probe, proof, promptWrites: 0 })}`);
  } finally {
    await hub.close();
  }
}, 120_000);
