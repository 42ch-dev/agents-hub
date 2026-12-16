import { expect, open, test } from "nsh/test";
import { AgentsHub } from "agents-hub";

const pureRequest = {
  profile: "pure_reasoning" as const,
  consent: { provider: "fixture", modelId: "fixture-model", api: "fixture", baseUrl: "https://fixture.invalid" },
  prompt: '{"ok":true}',
  outputSchema: { type: "object" },
};

async function setup() {
  const app = await open("./App.tsx");
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  const fixture = discovery.runtimes.find((runtime) => runtime.entry === "fixture-scripted")!;
  return { app, hub, fixture };
}

test("streams and acknowledges 1000 frames across the NSHM boundary", async () => {
  const { app, hub, fixture } = await setup();
  await app.fake("agents-hub", "script", ["stream 1000 256 2"]);
  const session = await hub.openSession(fixture, { profile: "pure_reasoning" });
  let frames = 0;
  const outcome = await session.turn(pureRequest, (frame) => {
    frames += 1;
    hub.ack(frame.seq);
  });
  expect(frames).toBe(1000);
  expect(outcome.stop.reason).toBe("end_turn");
  const report = await app.fake("agents-hub", "latency_report") as {
    done: boolean;
    stream: { samples: number; p50: number; p95: number; p99: number; max: number };
    cancel: { samples: number; p50: number; p95: number; p99: number; max: number };
  };
  expect(report.done).toBe(true);
  expect(report.stream.samples).toBe(900);
  console.log(`LATENCY ${JSON.stringify(report)}`);
  await session.close();
  await hub.close();
});

test("cancel settles a hanging scripted turn", async () => {
  const { app, hub, fixture } = await setup();
  await app.fake("agents-hub", "script", ["hang"]);
  const session = await hub.openSession(fixture, { profile: "agentic" });
  const turn = session.turn({ profile: "agentic", prompt: "hang" }, () => {});
  await app.wait(50);
  await session.cancel();
  const outcome = await turn;
  expect(outcome.stop.reason).toBe("cancelled");
  await session.close();
  await hub.close();
});
