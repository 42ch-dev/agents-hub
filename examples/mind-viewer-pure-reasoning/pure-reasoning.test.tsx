import { expect, open, test } from "nsh/test";
import { AgentsHub } from "agents-hub";
import { openPureReasoning, turnPureReasoning } from "./src/pure-reasoning";

const acpEntries: Record<string, boolean> = { opencode: true, kimi: true, agy: true };
const nativeEntries: Record<string, boolean> = { codex: true, claude: true, dsh: true };

test("real drivers refuse PureReasoning instead of downgrading", async () => {
  const app = await open("./App.tsx");
  const { hub, discovery } = await openPureReasoning("fixture-scripted");
  try {
    const real = discovery.runtimes.filter((runtime) => runtime.entry !== "fixture-scripted");
    const selected = [
      real.find((runtime) => acpEntries[runtime.entry]),
      real.find((runtime) => nativeEntries[runtime.entry]),
    ].filter((runtime) => runtime !== undefined);
    const refusals = [];
    for (const runtime of selected) {
      try {
        await hub.openSession(runtime, { profile: "pure_reasoning" });
      } catch (error) {
        refusals.push({ entry: runtime.entry, ...AgentsHub.parseRefusal(error) });
      }
    }
    expect(refusals).toHaveLength(selected.length);
    for (const refusal of refusals) expect(refusal.code).toBe("UNSUPPORTED");
    console.log(`REAL_DRIVER_REFUSALS ${JSON.stringify(refusals)}`);
  } finally {
    await hub.close();
  }
});

test("scripted prelude refusal matrix sends no prompt or frame", async () => {
  const app = await open("./App.tsx");
  const { hub, session } = await openPureReasoning();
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
        await turnPureReasoning(session, (frame) => frames.push(frame.delta));
      } catch (error) {
        refusal = AgentsHub.parseRefusal(error);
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
  const { hub, session } = await openPureReasoning();
  try {
    const frames: string[] = [];
    const outcome = await turnPureReasoning(session, (frame) => frames.push(frame.delta));
    expect(outcome.stop.reason).toBe("end_turn");
    expect(frames).toEqual(['{"ok":true}']);
    expect(await app.fake("agents-hub", "prompt_count")).toBe(1);
  } finally {
    expect((await session.close()).cleanup).toBe("skipped");
    await hub.close();
  }
});
