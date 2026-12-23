import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { AgentsHub } from "agents-hub";
import type { RuntimeView } from "agents-hub";
import {
  EXAMPLE_MCP_SERVERS,
  McpInjectionRefusal,
  allowAll,
  denyAll,
  injectMcp,
  openForemanHub,
  runForemanTurn,
} from "./src/foreman-turn";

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
      class: "unverified",
    });
    expect(Object.keys(allowed.proof).sort()).toEqual([
      "abort", "class", "cleanup", "escalatedToKill", "leaderExit", "reason", "survivors", "treeExit",
    ]);

    const denied = await runForemanTurn(hub, runtime, denyAll, "run", () => {});
    expect(denied.outcome.stop.reason).toBe("cancelled");
    expect(denied.proof.class).toBe("unverified");
    console.log(`SCRIPTED_FOREMAN ${JSON.stringify({ allowed, denied, allowedFrames })}`);
  } finally {
    await hub.close();
  }
});

test("rejected turn closes the opened session before rethrowing", async () => {
  let closes = 0;
  const runtime = { handle: "rt_0000000000000000000000", entry: "fixture-scripted" } as unknown as RuntimeView;
  const hub = {
    probeFor: async () => ({
      runtime,
      driver: "acp",
      profile: "agentic",
      negotiated: {},
      structuredShotSupport: {
        outputSchema: "protocol_unsupported",
      },
      handshakeMs: 0,
    }),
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
    probeFor: async () => ({
      runtime,
      driver: "acp",
      profile: "agentic",
      negotiated: {},
      structuredShotSupport: {
        outputSchema: "protocol_unsupported",
      },
      handshakeMs: 0,
    }),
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

test("mcpServers are validated, wired into ContractView, and gated on mcpInjection capability", async () => {
  expect(EXAMPLE_MCP_SERVERS.length).toBe(1);
  const server = EXAMPLE_MCP_SERVERS[0];
  expect(server).toEqual({
    name: "mstar-tools",
    transport: "stdio",
    program: "npx",
    args: ["-y", "@modelcontextprotocol/server-filesystem", "."],
    envKeys: [],
  });
  expect(server.program?.includes("/")).toBe(false);

  const runtime = { handle: "rt_0000000000000000000000", entry: "codex" } as unknown as RuntimeView;
  let capturedContract: Record<string, unknown> | null = null;
  const supportedHub = {
    inspectProfile: () => ({ capabilities: { mcpInjection: true } }),
    probeFor: async () => ({
      runtime,
      driver: "codex",
      profile: "agentic",
      negotiated: {},
      structuredShotSupport: { outputSchema: "protocol_unsupported" },
      handshakeMs: 0,
    }),
    openSession: async (_runtime: RuntimeView, contract: Record<string, unknown>) => {
      capturedContract = contract;
      return {
        turn: async () => ({ stop: { reason: "end_turn" }, usage: null }),
        close: async () => ({ class: "reclaimed" }),
      };
    },
  } as unknown as AgentsHub;

  const contract = injectMcp(supportedHub, runtime);
  expect(contract).toEqual({
    profile: "agentic",
    mcpServers: [...EXAMPLE_MCP_SERVERS],
  });
  await runForemanTurn(supportedHub, runtime, denyAll, "check-mcp", () => {}, contract.mcpServers);
  expect(capturedContract).toEqual({
    profile: "agentic",
    permissionMode: "denyAll",
    mcpServers: [...EXAMPLE_MCP_SERVERS],
  });

  const unsupportedHub = {
    inspectProfile: () => ({ capabilities: { mcpInjection: false } }),
  } as unknown as AgentsHub;
  let refusal: unknown;
  try {
    injectMcp(unsupportedHub, runtime);
  } catch (error) {
    refusal = error;
  }
  expect(refusal instanceof McpInjectionRefusal).toBe(true);
  expect((refusal as McpInjectionRefusal).code).toBe("UNSUPPORTED");
});

test("discovered real drivers report honest MCP and PureReasoning support and refuse unadmitted profiles", async () => {
  const app = await open("./App.tsx");
  const { hub, discovery } = await scripted(app);
  try {
    const real = discovery.runtimes.filter((runtime) => runtime.entry !== "fixture-scripted" && runtime.entry !== "fixture-latency-process");
    const probes = [];
    const pureReasoningRefusals: string[] = [];
    for (const runtime of real) {
      let capabilities = null;
      let capabilityCode = null;
      let supportedProfiles = null;
      try {
        const inspection = hub.inspectProfile(runtime, "agentic");
        capabilities = inspection.capabilities;
        expect(capabilities.mcpInjection).toBe(inspection.support.mcpInjection === "supported");
      } catch (error) {
        capabilityCode = AgentsHub.parseRefusal(error)?.code;
      }
      if (capabilities) {
        let pureReasoningSupport = null;
        let pureSupportCode = null;
        try {
          pureReasoningSupport = hub.inspectProfile(runtime, "pure_reasoning").pureReasoningSupport;
        } catch (error) {
          pureSupportCode = AgentsHub.parseRefusal(error)?.code;
        }
        supportedProfiles = discovery.adaptations.find((item) => item.entry === runtime.entry)?.supportedProfiles ?? null;
        if (runtime.entry === "omp") {
          expect(pureSupportCode).toBeNull();
          expect(pureReasoningSupport).toEqual({
            zeroToolSeal: "supported",
            destinationAttestation: "supported",
          });
          expect(supportedProfiles).toContain("agentic");
          expect(supportedProfiles).toContain("pure_reasoning");
        } else {
          expect(pureReasoningSupport).toBeNull();
          expect(pureSupportCode).toBe("UNSUPPORTED");
          expect(supportedProfiles).not.toContain("pure_reasoning");
        }
      } else {
        expect(capabilityCode).toBe("UNSUPPORTED");
      }
      console.log(`REAL_CAPABILITIES ${runtime.entry} ${JSON.stringify({ capabilities, capabilityCode })}`);
      let pureCode = null;
      let opened = null;
      try {
        opened = await hub.openSession(runtime, { profile: "pure_reasoning" });
      } catch (error) {
        pureCode = AgentsHub.parseRefusal(error)?.code;
        pureReasoningRefusals.push(runtime.entry);
      }
      if (runtime.entry === "omp") {
        if (opened === null) throw new Error(`omp session refused: ${pureCode}`);
        const proof = await opened.close();
        // Opening without spawning skips cleanup, which G3 classifies as unverified.
        expect(proof.class).toBe("unverified");
        expect(pureReasoningRefusals).not.toContain(runtime.entry);
      } else {
        expect(pureCode).toBe("UNSUPPORTED");
        expect(pureReasoningRefusals).toContain(runtime.entry);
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
        const probe = await hub.probeFor(runtime, "agentic");
        probes.push({ entry: runtime.entry, driver: probe.driver, profile: probe.profile, handshakeMs: probe.handshakeMs });
      } catch (error) {
        probes.push({ entry: runtime.entry, refusal: AgentsHub.parseRefusal(error)?.code });
      }
    }
    expect(pureReasoningRefusals).toEqual(
      real.filter((runtime) => runtime.entry !== "omp").map((runtime) => runtime.entry),
    );
    console.log(`REAL_FOREMAN_PROBES ${JSON.stringify(probes)}`);
    console.log(`REAL_FOREMAN_REFUSALS ${JSON.stringify({ pureReasoning: pureReasoningRefusals.length })}`);
  } finally {
    await hub.close();
  }
});

test("installed codex SDK completes real probe agentic session and close without a model prompt", async () => {
  await open("./App.tsx");
  const { hub, discovery } = await openForemanHub();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "codex");
  if (!runtime) {
    console.log("FACTORY_REAL_RUNTIME SKIPPED_NO_RUNTIME");
    await hub.close();
    return;
  }
  try {
    expect(hub.inspectProfile(runtime, "agentic").capabilities.permissionPolicy).toBe(true);
    const probe = await hub.probeFor(runtime, "agentic");
    const session = await hub.openSession(runtime, { profile: "agentic", permissionMode: allowAll });
    const proof = await session.close();
    expect(probe.driver).toBe("codex");
    expect(probe.profile).toBe("agentic");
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
