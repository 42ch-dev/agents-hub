import { expect, open, test } from "nsh/test";
import type { FrameView, TurnOutcomeView } from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";
import type { DevSession } from "agents-hub-dev";

const SAMPLES = 30;
const FRAMES = 20;
const GUARDRAIL_NS = 20_000_000;
const RUN_ID = crypto.randomUUID();

type LatencyReport = {
  frames: { seq: number; boundaryNs: number; jsAckNs: number }[];
  cancelNs?: number | null;
  finalPostAfterDriverCompletion?: boolean | null;
};

type Sample = { ns: number[] };
type LatencyKind = "stream" | "boundary" | "js_ack" | "cancel";

function percentile(sorted: number[], p: number): number {
  return sorted[Math.ceil(sorted.length * p) - 1];
}

function summary(samples: Sample[]) {
  const values = samples.flatMap((sample) => sample.ns).sort((a, b) => a - b);
  return {
    samples: values.length,
    p50: percentile(values, 0.5),
    p95: percentile(values, 0.95),
    p99: percentile(values, 0.99),
    max: values[values.length - 1],
  };
}

function emit(kind: LatencyKind, index: number, frames: number, elapsed: number[]) {
  const stats = summary(elapsed.map((ns) => ({ ns: [ns] })));
  console.log(`LATENCY run=${RUN_ID} ${kind} ${index} ${frames} ${elapsed.join(",")} ${stats.p50} ${stats.p95} ${stats.p99} ${stats.max}`);
}

async function measuredTurn(session: DevSession, prompt: string, hang: boolean): Promise<{ outcome: TurnOutcomeView; report: LatencyReport }> {
  expect(session.beginLatencyTurn()).toBe(0);
  const gate = Promise.withResolvers<void>();
  let frames = 0;
  const outcomePromise = session.turn({ prompt }, (frame: FrameView) => {
    frames += 1;
    session.ackLatencyFrame(frame.seq);
    if (hang && frames === 1) gate.resolve();
  });
  if (hang) {
    await Promise.race([
      gate.promise,
      outcomePromise.then(() => { throw new Error("hang turn ended before cancel"); }),
    ]);
    await session.cancel();
  }
  const outcome = await outcomePromise;
  const report = session.takeLatencyReport();
  expect(report).not.toBeNull();
  return { outcome, report: report! };
}

test("real process driver stream/cancel latency", async () => {
  await open("./App.tsx");
  const hub = await DevAgentsHub.open();
  const discovery = await hub.discover();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-latency-process");
  expect(runtime).toBeDefined();
  console.log(`LATENCY_RUN_ID ${RUN_ID}`);
  console.log(`LATENCY_ENV os=${process.platform} arch=${process.arch} warmup=1 stream_samples=${SAMPLES} cancel_samples=${SAMPLES} frames=${FRAMES} producer_interval_ms=5 clock=rust-instant`);
  const session = await hub.openSession(runtime!, { profile: "agentic" });

  const warmup = await measuredTurn(session, JSON.stringify({ frames: FRAMES }), false);
  expect(warmup.outcome.stop.reason).toBe("end_turn");
  expect(warmup.report.frames.length).toBe(FRAMES);

  const stream: Sample[] = [];
  const boundarySamples: Sample[] = [];
  const jsAckSamples: Sample[] = [];
  const lastFrameOrder = { before: 0, after: 0, unknown: 0 };
  for (let index = 1; index <= SAMPLES; index += 1) {
    const { outcome, report } = await measuredTurn(session, JSON.stringify({ frames: FRAMES }), false);
    expect(outcome.stop.reason).toBe("end_turn");
    expect(report.frames.length).toBe(FRAMES);
    const elapsed = report.frames.map((frame) => frame.boundaryNs + frame.jsAckNs);
    const boundary = report.frames.map((frame) => frame.boundaryNs);
    const jsAck = report.frames.map((frame) => frame.jsAckNs);
    stream.push({ ns: elapsed });
    boundarySamples.push({ ns: boundary });
    jsAckSamples.push({ ns: jsAck });
    emit("stream", index, FRAMES, elapsed);
    emit("boundary", index, FRAMES, boundary);
    emit("js_ack", index, FRAMES, jsAck);
    const lastFrame = report.frames[report.frames.length - 1];
    const postOrder = report.finalPostAfterDriverCompletion == null
      ? "unknown"
      : report.finalPostAfterDriverCompletion ? "after" : "before";
    if (postOrder === "before") lastFrameOrder.before += 1;
    else if (postOrder === "after") lastFrameOrder.after += 1;
    else lastFrameOrder.unknown += 1;
    console.log(`LATENCY_LAST_FRAME_BOUNDARY run=${RUN_ID} turn=${index} seq=${lastFrame.seq} boundary_ns=${lastFrame.boundaryNs} final_post_enqueue=${postOrder}_driver_completion`);
    console.log(`LATENCY_LAST_FRAME_JS_ACK run=${RUN_ID} turn=${index} seq=${lastFrame.seq} js_ack_ns=${lastFrame.jsAckNs} final_post_enqueue=${postOrder}_driver_completion`);
  }
  console.log(`LATENCY_LAST_FRAME_ORDER run=${RUN_ID} turns=${SAMPLES} before_driver_completion=${lastFrameOrder.before} after_driver_completion=${lastFrameOrder.after} unknown=${lastFrameOrder.unknown}`);

  const cancel: Sample[] = [];

  for (let index = 1; index <= SAMPLES; index += 1) {
    const { outcome, report } = await measuredTurn(session, JSON.stringify({ hang: true }), true);
    expect(outcome.stop.reason).toBe("cancelled");
    expect(report.cancelNs).toBeDefined();
    expect(report.cancelNs).not.toBeNull();
    const delayed = await measuredTurn(session, JSON.stringify({ hang: true, cancel_delay_ms: 50 }), true);
    expect(delayed.outcome.stop.reason).toBe("cancelled");
    expect(delayed.report.cancelNs).toBeDefined();
    expect(delayed.report.cancelNs).not.toBeNull();
    expect(delayed.report.cancelNs!).toBeGreaterThanOrEqual(50_000_000);
    expect(report.cancelNs).toBeDefined();
    expect(report.cancelNs).not.toBeNull();
    cancel.push({ ns: [report.cancelNs!] });
    emit("cancel", index, 0, [report.cancelNs!]);

  }

  const streamStats = summary(stream);
  const boundaryStats = summary(boundarySamples);
  const jsAckStats = summary(jsAckSamples);
  const cancelStats = summary(cancel);

  console.log(`LATENCY_STREAM run=${RUN_ID} samples=${streamStats.samples} p50_ns=${streamStats.p50} p95_ns=${streamStats.p95} p99_ns=${streamStats.p99} max_ns=${streamStats.max} verdict=${streamStats.p95 <= GUARDRAIL_NS ? "PASS" : "FAIL"}`);
  console.log(`LATENCY_BOUNDARY run=${RUN_ID} samples=${boundaryStats.samples} p50_ns=${boundaryStats.p50} p95_ns=${boundaryStats.p95} p99_ns=${boundaryStats.p99} max_ns=${boundaryStats.max}`);
  console.log(`LATENCY_JS_ACK run=${RUN_ID} samples=${jsAckStats.samples} p50_ns=${jsAckStats.p50} p95_ns=${jsAckStats.p95} p99_ns=${jsAckStats.p99} max_ns=${jsAckStats.max}`);
  console.log(`LATENCY_CANCEL run=${RUN_ID} samples=${cancelStats.samples} p50_ns=${cancelStats.p50} p95_ns=${cancelStats.p95} p99_ns=${cancelStats.p99} max_ns=${cancelStats.max} verdict=${cancelStats.p95 <= GUARDRAIL_NS ? "PASS" : "FAIL"}`);

  expect(streamStats.p95).toBeLessThanOrEqual(GUARDRAIL_NS);
  expect(cancelStats.p95).toBeLessThanOrEqual(GUARDRAIL_NS);
  const proof = await session.close();
  expect(proof.class).toBe("unverified");
  await hub.close();
});
