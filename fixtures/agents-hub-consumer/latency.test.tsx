import { expect, open, test } from "nsh/test";
import { AgentsHub } from "agents-hub";
import type { FrameView, Session, TurnOutcomeView } from "agents-hub";

const SAMPLES = 30;
const FRAMES = 20;
const GUARDRAIL_NS = 20_000_000;

type LatencyReport = {
  frames: { seq: number; boundaryNs: number; jsAckNs: number }[];
  cancelNs: number | null;

};

type Sample = { ns: number[] };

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

function emit(kind: "stream" | "cancel", index: number, frames: number, elapsed: number[], all: Sample[]) {
  const stats = summary(all);
  console.log(`LATENCY ${kind} ${index} ${frames} ${elapsed.join(",")} ${stats.p50} ${stats.p95} ${stats.p99} ${stats.max}`);
}

async function measuredTurn(session: Session, prompt: string, hang: boolean): Promise<{ outcome: TurnOutcomeView; report: LatencyReport }> {
  expect(session.beginLatencyTurn()).toBe(0);
  const gate = Promise.withResolvers<void>();
  let frames = 0;
  const outcomePromise = session.turn({ profile: "latency", prompt }, (frame: FrameView) => {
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
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-latency-process");
  expect(runtime).toBeDefined();
  console.log(`LATENCY_ENV os=${process.platform} arch=${process.arch} warmup=1 stream_samples=${SAMPLES} cancel_samples=${SAMPLES} frames=${FRAMES} producer_interval_ms=5 clock=rust-instant`);
  const session = await hub.openSession(runtime!, { profile: "latency" });

  const warmup = await measuredTurn(session, JSON.stringify({ frames: FRAMES }), false);
  expect(warmup.outcome.stop.reason).toBe("end_turn");
  expect(warmup.report.frames.length).toBe(FRAMES);

  const stream: Sample[] = [];
  for (let index = 1; index <= SAMPLES; index += 1) {
    const { outcome, report } = await measuredTurn(session, JSON.stringify({ frames: FRAMES }), false);
    expect(outcome.stop.reason).toBe("end_turn");
    expect(report.frames.length).toBe(FRAMES);
    const elapsed = report.frames.map((frame) => frame.boundaryNs + frame.jsAckNs);
    const boundary = report.frames.map((frame) => frame.boundaryNs);
    const jsAck = report.frames.map((frame) => frame.jsAckNs);
    stream.push({ ns: elapsed });
    emit("stream", index, FRAMES, elapsed, stream);
    emit("boundary", index, FRAMES, boundary, stream);
    emit("js_ack", index, FRAMES, jsAck, stream);
  }

  const cancel: Sample[] = [];

  for (let index = 1; index <= SAMPLES; index += 1) {
    const { outcome, report } = await measuredTurn(session, JSON.stringify({ hang: true }), true);
    expect(outcome.stop.reason).toBe("cancelled");
    expect(report.cancelNs).not.toBeNull();
    cancel.push({ ns: [report.cancelNs!] });
    emit("cancel", index, 0, [report.cancelNs!], cancel);

  }

  const streamStats = summary(stream);
  const cancelStats = summary(cancel);

  console.log(`LATENCY_STREAM samples=${streamStats.samples} p50_ns=${streamStats.p50} p95_ns=${streamStats.p95} p99_ns=${streamStats.p99} max_ns=${streamStats.max} verdict=${streamStats.p95 <= GUARDRAIL_NS ? "PASS" : "FAIL"}`);
  console.log(`LATENCY_CANCEL samples=${cancelStats.samples} p50_ns=${cancelStats.p50} p95_ns=${cancelStats.p95} p99_ns=${cancelStats.p99} max_ns=${cancelStats.max} verdict=${cancelStats.p95 <= GUARDRAIL_NS ? "PASS" : "FAIL"}`);

  expect(streamStats.p95).toBeLessThanOrEqual(GUARDRAIL_NS);
  expect(cancelStats.p95).toBeLessThanOrEqual(GUARDRAIL_NS);
  const proof = await session.close();
  expect(proof.class).toBe("reclaimed");
  await hub.close();
});
