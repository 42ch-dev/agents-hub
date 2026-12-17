import { expect, open, test } from "nsh/test";
import { AgentsHub } from "agents-hub";
import type { FrameView } from "agents-hub";
import { loopbackConsent, openPureReasoning, pureRefusal, scriptedConsent, syntheticConsent, turnPureReasoning } from "./src/pure-reasoning";
import type { PureReasoningConsent } from "./src/pure-reasoning";

const acpEntries: Record<string, boolean> = { opencode: true, kimi: true, agy: true };
const nativeEntries: Record<string, boolean> = { codex: true, claude: true, dsh: true };

type DiscoverySnapshot = {
  runtimes: { entry: string; handle: string }[];
  notInstalled: string[];
  probeFailed: string[];
  untrusted: string[];
  detected: string[];
};

function ompRuntimeOrExplicitSkip(discovery: DiscoverySnapshot, label: string) {
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "omp");
  if (runtime) return runtime;
  const failureClasses = [
    discovery.probeFailed.includes("omp") ? "PROBE_FAILED" : null,
    discovery.untrusted.includes("omp") ? "UNTRUSTED_FILE" : null,
    discovery.detected.includes("omp") ? "DETECTED" : null,
  ].filter((value): value is string => value !== null);
  if (failureClasses.length > 0) {
    const classification = failureClasses.join("+");
    console.log(`${label} DISCOVERY_FAILED classification=${classification}`);
    throw new Error(`${label} discovery failed for omp: ${classification}`);
  }
  if (discovery.notInstalled.includes("omp")) {
    return null;
  }
  console.log(`${label} DISCOVERY_FAILED classification=ABSENT_FROM_ALL_LISTS`);
  throw new Error(`${label} omp is absent from every discovery list; expected explicit NOT_INSTALLED`);
}

async function discovered() {
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  return { hub, discovery };
}

test("discovered drivers refuse PureReasoning instead of downgrading", async () => {
  await open("./App.tsx");
  const { hub, discovery } = await discovered();
  try {
    const selected = discovery.runtimes.filter((runtime) => acpEntries[runtime.entry] || nativeEntries[runtime.entry]);
    const refusals = [];
    for (const runtime of selected) {
      let refusal = null;
      try {
        await hub.openSession(runtime, { profile: "pure_reasoning" });
      } catch (error) {
        refusal = pureRefusal(error);
      }
      expect(refusal?.code).toBe("UNSUPPORTED");
      refusals.push({ entry: runtime.entry, code: refusal?.code });
    }
    console.log(`REAL_DRIVER_REFUSALS ${JSON.stringify(refusals)}`);
  } finally {
    await hub.close();
  }
});

test("scripted prelude refusal matrix sends no prompt or frame", async () => {
  const app = await open("./App.tsx");
  const { hub, discovery } = await discovered();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
  if (!runtime) throw new Error("scripted runtime missing");
  const { session } = await openPureReasoning(runtime);
  try {
    for (const [field, code] of [
      ["state", "PRELUDE_STATE_MISSING"],
      ["system_prompt", "SEAL_SYSTEM_PROMPT_NOT_EMPTY"],
      ["tools", "SEAL_TOOLS_NOT_EMPTY"],
      ["history", "SEAL_HISTORY_NOT_EMPTY"],
      ["model", "PRELUDE_MODEL_UNREADABLE"],
      ["list", "PRELUDE_MODEL_LIST_NOT_PINNED"],
      ["destination", "DESTINATION_CHANGED"],
      ["upstream", "UPSTREAM_CHANGED"],
    ] as const) {
      await app.fake("agents-hub", "script", [`attest ${field}`]);
      const frames: string[] = [];
      let refusal = null;
      try {
        await turnPureReasoning(session, '{"ok":true}', (frame) => {
          if (frame.kind === "text") frames.push(frame.delta);
        }, scriptedConsent);
      } catch (error) {
        refusal = pureRefusal(error);
      }
      expect(refusal?.code).toBe(code);
      expect(frames).toEqual([]);
      expect(await app.fake("agents-hub", "prompt_count")).toBe(0);
    }
  } finally {
    await session.close();
    await hub.close();
  }
});

test("matching scripted attestation writes exactly one prompt", async () => {
  const app = await open("./App.tsx");
  await app.fake("agents-hub", "script", ["attest ok"]);
  const { hub, discovery } = await discovered();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
  if (!runtime) throw new Error("scripted runtime missing");
  const { session } = await openPureReasoning(runtime);
  try {
    const frames: string[] = [];
    const outcome = await turnPureReasoning(session, '{"ok":true}', (frame) => {
      if (frame.kind === "text") frames.push(frame.delta);
    }, scriptedConsent);
    expect(outcome.stop.reason).toBe("end_turn");
    expect(frames).toEqual(['{"ok":true}']);
    expect(await app.fake("agents-hub", "prompt_count")).toBe(1);
  } finally {
    expect((await session.close()).cleanup).toBe("skipped");
    await hub.close();
  }
});

test("installed omp RPC runs loopback positive turn and full refusal matrix", async () => {
  await open("./App.tsx");
  const { hub, discovery } = await discovered();
  const runtime = ompRuntimeOrExplicitSkip(discovery, "OMP_REAL_RUNTIME");
  if (!runtime) {
    console.log("OMP_LOOPBACK SKIPPED_NO_RUNTIME classification=NOT_INSTALLED");
    await hub.close();
    return;
  }
  let baseConsent: PureReasoningConsent;
  try {
    baseConsent = loopbackConsent();
  } catch {
    console.log("OMP_LOOPBACK SKIPPED_NO_LOOPBACK_HOOK");
    await hub.close();
    return;
  }
  try {
    const positive = await openPureReasoning(runtime, "/tmp");
    try {
      const frames: FrameView[] = [];
      const outcome = await turnPureReasoning(positive.session, '{"ok":true}', (frame) => {
        frames.push(frame);
      }, baseConsent);
      expect(outcome.stop.reason).toBe("end_turn");
      expect(frames.map((frame) => (frame.kind === "text" ? frame.delta : frame.kind))).toEqual(["loopback"]);
      const writes = positive.session.rpcWrites();
      expect(writes).not.toBeNull();
      expect(writes!.prompts).toBe(1);
      expect(writes!.writes).toBeGreaterThan(1);
      const proof = await positive.session.close();
      expect(proof.cleanup).toBe("done");
      expect(["gone", "zombies_only"]).toContain(proof.treeExit);
      expect(proof.class).toBe("reclaimed");
      console.log(`OMP_LOOPBACK_POSITIVE promptWrites=${writes!.prompts} rpcWrites=${writes!.writes} observedFrames=${frames.length} frameKinds=${frames.map((frame) => frame.kind).join(",")} close=${proof.cleanup}/${proof.treeExit}`);
    } finally {
      await positive.hub.close();
    }

    for (const [caseName, code] of [
      ["state-missing", "PRELUDE_STATE_MISSING"],
      ["system-prompt", "SEAL_SYSTEM_PROMPT_NOT_EMPTY"],
      ["tools", "SEAL_TOOLS_NOT_EMPTY"],
      ["history", "SEAL_HISTORY_NOT_EMPTY"],
      ["model-unreadable", "PRELUDE_MODEL_UNREADABLE"],
      ["model-list-not-pinned", "PRELUDE_MODEL_LIST_NOT_PINNED"],
      ["destination-changed", "DESTINATION_CHANGED"],
      ["upstream-changed", "UPSTREAM_CHANGED"],
    ] as const) {
      const real = await openPureReasoning(runtime, "/tmp");
      try {
        const { session } = real;
        const frames: FrameView[] = [];
        let refusal = null;
        const consent = caseName === "model-unreadable" ? { ...baseConsent, baseUrl: "http://127.0.0.1:99999/v1" } : loopbackConsent(caseName);
        try {
          await turnPureReasoning(session, '{"ok":true}', (frame) => {
            frames.push(frame);
          }, consent);
        } catch (error) {
          refusal = pureRefusal(error);
        }
        expect(refusal?.code).toBe(code);
        expect(frames).toEqual([]);
        const writes = session.rpcWrites();
        expect(writes).not.toBeNull();
        expect(writes!.prompts).toBe(0);
        expect(writes!.writes).toBeGreaterThan(0);
        const proof = await session.close();
        expect(proof.cleanup).toBe("done");
        expect(["gone", "zombies_only"]).toContain(proof.treeExit);
        expect(proof.class).toBe("reclaimed");
        console.log(`OMP_LOOPBACK_REFUSAL case=${caseName} code=${refusal?.code} promptWrites=${writes!.prompts} rpcWrites=${writes!.writes} observedFrames=${frames.length} close=${proof.cleanup}/${proof.treeExit}`);
      } finally {
        await real.hub.close();
      }
    }
    console.log("OMP_LOOPBACK_MATRIX positive=pass refusals=8 refusalPromptWrites=0 refusalFrames=0");
  } finally {
    await hub.close();
  }
}, 180_000);

test("installed omp RPC early-exit launch returns the original refusal and clean close proof", async () => {
  const app = await open("./App.tsx");
  const { hub, discovery } = await discovered();
  const runtime = ompRuntimeOrExplicitSkip(discovery, "OMP_EARLY_EXIT");
  if (!runtime) {
    console.log("OMP_EARLY_EXIT SKIPPED_NO_RUNTIME classification=NOT_INSTALLED");
    await hub.close();
    return;
  }
  const real = await openPureReasoning(runtime, "/tmp");
  const hubWithCwd = real.hub;
  try {
    const { session } = real;
    const frames: FrameView[] = [];
    let refusal = null;
    try {
      await turnPureReasoning(
        session,
        '{"ok":true}',
        (frame) => {
          frames.push(frame);
        },
        { ...syntheticConsent, api: "unsupported-api" },
      );
    } catch (error) {
      refusal = pureRefusal(error);
    }
    expect(refusal?.code).toBe("PROTOCOL_ERROR");
    expect(frames).toEqual([]);
    const writes = session.rpcWrites();
    expect(writes).not.toBeNull();
    expect(writes!.prompts).toBe(0);
    expect(writes!.writes).toBe(0);
    const proof = await session.close();
    expect(proof.cleanup).toBe("done");
    expect(["gone", "zombies_only"]).toContain(proof.treeExit);
    expect(proof.class).toBe("reclaimed");
    console.log(`OMP_EARLY_EXIT entry=omp launch=sealed promptWrites=${writes!.prompts} rpcWrites=${writes!.writes} refusal=${refusal?.code} close=${proof.cleanup}/${proof.treeExit} positiveTurn=false`);
  } finally {
    await hubWithCwd.close();
    await hub.close();
  }
}, 120_000);
