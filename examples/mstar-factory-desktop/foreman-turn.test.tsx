import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";
import { AgentsHub } from "agents-hub";
import type { RuntimeView } from "agents-hub";
import {
  EXAMPLE_MCP_SERVERS,
  EXAMPLE_REMOTE_MCP_SERVERS,
  McpInjectionRefusal,
  agenticBinding,
  allowAll,
  denyAll,
  foremanRefusal,
  injectMcp,
  openForemanHub,
  runForemanTurn,
  runStructuredShotTurn,
  sessionModelSnapshot,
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
      leaderExit: "not_observed",
      treeExit: "gone",
      survivors: 0,
      abort: "not_requested",
      cleanup: "not_needed",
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

test("rejected runOnce turn rethrows the turn error after the probe", async () => {
  const turnError = new Error("turn refused");
  const runtime = { handle: "rt_0000000000000000000000", entry: "fixture-scripted" } as unknown as RuntimeView;
  let probes = 0;
  let runOnceCalls = 0;
  const hub = {
    inspectProfile: () => ({ binding: "fixture" }),
    inspectProfileBinding: () => ({ binding: "fixture" }),
    probeForBinding: async () => {
      probes += 1;
      return {
        runtime,
        driver: "acp",
        profile: "agentic",
        negotiated: {},
        structuredShotSupport: {
          outputSchema: "protocol_unsupported",
        },
        handshakeMs: 0,
      };
    },
    runOnce: async () => {
      runOnceCalls += 1;
      throw turnError;
    },
  } as unknown as AgentsHub;
  let caught: unknown;
  try {
    await runForemanTurn(hub, runtime, allowAll, "fail", () => {});
  } catch (error) {
    caught = error;
  }
  expect(probes).toBe(1);
  expect(runOnceCalls).toBe(1);
  expect(caught).toBe(turnError);
  expect((caught as Error).message).toBe("turn refused");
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
  if (server.transport !== "stdio") throw new Error("expected stdio MCP server");
  expect(server.program.includes("/")).toBe(false);
  expect(EXAMPLE_REMOTE_MCP_SERVERS).toEqual([
    {
      transport: "http",
      name: "mstar-http",
      url: "https://mcp.example.invalid/http",
      headerEnvKeys: ["MSTAR_HTTP_TOKEN"],
    },
    { transport: "sse", name: "mstar-sse", url: "https://mcp.example.invalid/sse" },
  ]);

  const runtime = { handle: "rt_0000000000000000000000", entry: "codex" } as unknown as RuntimeView;
  let capturedContract: Record<string, unknown> | null = null;
  const supportedHub = {
    inspectProfile: () => ({ binding: "agentic", capabilities: { mcpInjection: true } }),
    inspectProfileBinding: () => ({ binding: "agentic" }),
    probeForBinding: async () => ({
      runtime,
      driver: "codex",
      profile: "agentic",
      negotiated: {},
      structuredShotSupport: { outputSchema: "protocol_unsupported" },
      handshakeMs: 0,
    }),
    runOnce: async (_runtime: RuntimeView, contract: Record<string, unknown>) => {
      capturedContract = contract;
      return {
        outcome: { stop: { reason: "end_turn" }, usage: null },
        proof: { class: "reclaimed" },
      };
    },
  } as unknown as AgentsHub;

  const contract = injectMcp(supportedHub, runtime);
  expect(contract).toEqual({
    profile: "agentic",
    mcpServers: [...EXAMPLE_MCP_SERVERS],
  });
  expect(injectMcp(supportedHub, runtime, EXAMPLE_REMOTE_MCP_SERVERS)).toEqual({
    profile: "agentic",
    mcpServers: [...EXAMPLE_REMOTE_MCP_SERVERS],
  });
  await runForemanTurn(supportedHub, runtime, denyAll, "check-mcp", () => {}, contract.mcpServers);
  expect(capturedContract).toEqual({
    profile: "agentic",
    permissionMode: "denyAll",
    mcpServers: [...EXAMPLE_MCP_SERVERS],
  });

  const unsupportedHub = {
    inspectProfile: () => ({ binding: "agentic", capabilities: { mcpInjection: false } }),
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
        // Opening without spawning reports not_needed cleanup, which core classifies as reclaimed.
        expect(proof.class).toBe("reclaimed");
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

test("0.5.x binding, catalog tier, structured-shot instructions, promptDispatched and session model surface", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["permission"]);
  const { hub, discovery } = await openForemanHub();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
  if (!runtime) throw new Error("scripted runtime missing");
  try {
    const adaptation = discovery.adaptations.find((row) => row.entry === "fixture-scripted");
    expect(adaptation?.catalogTier).toBe("catalog");
    expect(adaptation?.catalogSource).toBe("kimi_provider_list");
    const catalog = await hub.listModels(runtime);
    expect(catalog.source).toBe("kimi_provider_list");
    expect(catalog.providers[0]?.id).toBe("fixture");
    expect(catalog.providers[0]?.models[0]?.modelId).toBe("fixture-model");

    const binding = agenticBinding(hub, runtime);
    expect(binding.binding).toBe("fixture");
    expect(binding.status).toBe("ready");
    expect(binding.driver).toBe("acp");
    expect(binding.supportsReasoningEffort).toBe(false);
    expect(binding.supportsServiceTier).toBe(false);
    const probe = await hub.probeForBinding(runtime, binding.binding, "agentic");
    expect(probe.profile).toBe("agentic");
    expect(probe.driver).toBe("acp");

    const shot = await runStructuredShotTurn(hub, runtime, '{"ok":true}', "Return one JSON object.", () => {});
    expect(shot.probe.profile).toBe("structured_shot");
    expect(shot.outcome.stop.reason).toBe("end_turn");
    expect(await app.fake("agents-hub", "prompt_count")).toBe(1);

    const session = await hub.openSession(runtime, { profile: "agentic" });
    try {
      const snapshot = await sessionModelSnapshot(session);
      expect(snapshot.id.startsWith("ses_")).toBe(true);
      expect(snapshot.capabilities.streaming).toBe(true);
      expect(snapshot.advertised).toEqual([]);
      expect(snapshot.current).toBeNull();
    } finally {
      await session.close();
    }

    expect(foremanRefusal({ code: "UNSUPPORTED", message: "preflight" }).promptDispatched).toBe(false);
    expect(
      foremanRefusal({ code: "INTERNAL", message: "post-send", promptDispatched: true }).promptDispatched,
    ).toBe(true);
    let unknownRefusal = null;
    try {
      await hub.openSession(
        { handle: "rt_00000000000000000000000000000000", entry: "missing" },
        { profile: "agentic" },
      );
    } catch (error) {
      unknownRefusal = foremanRefusal(error);
    }
    expect(unknownRefusal?.code).toBe("UNKNOWN_RUNTIME");
    expect(unknownRefusal?.promptDispatched).toBe(false);
  } finally {
    await hub.close();
  }
});

test("App.tsx runs agentic allowAll, denyAll, MCP gate and structured_shot flows", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["permission"]);
  expect(app.shows("id:run-allow-turn")).toBe(true);
  expect(app.shows("id:run-deny-turn")).toBe(true);

  await app.press("id:run-allow-turn");
  await app.waitUntil(
    () => app.enabled("id:run-deny-turn") && app.texts().some((text) => text.includes("permissionMode=allowAll") && text.includes("stop=end_turn")),
    { timeout: 30_000 },
  );
  expect(app.texts().some((text) => text.includes("mcp=refused code=UNSUPPORTED"))).toBe(true);
  expect(app.texts().some((text) => text.includes("reclaim=shutdown"))).toBe(true);

  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:run-deny-turn");
  await app.waitUntil(
    () => app.enabled("id:run-shot-turn") && app.texts().some((text) => text.includes("permissionMode=denyAll") && text.includes("stop=cancelled")),
    { timeout: 30_000 },
  );

  await app.fake("agents-hub", "script", ["permission"]);
  await app.press("id:run-shot-turn");
  await app.waitUntil(
    () => app.texts().some((text) => text.includes("structured_shot probe=") && text.includes("stop=end_turn")),
    { timeout: 30_000 },
  );
}, 90_000);

test("AgentsHub.open exposes the opaque 0.5.x hub factory", async () => {
  const hub = await AgentsHub.open();
  try {
    expect(typeof hub.discover).toBe("function");
    expect("command" in hub).toBe(false);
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
    const binding = agenticBinding(hub, runtime);
    expect(binding.binding.length).toBeGreaterThan(0);
    const probe = await hub.probeForBinding(runtime, binding.binding, "agentic");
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
