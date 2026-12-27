import { mount, signal, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import { DevAgentsHub } from "agents-hub-dev";
import {
  loopbackConsent,
  openPureReasoning,
  probePureReasoningBinding,
  pureReasoningBinding,
  pureReasoningSessionSnapshot,
  pureRefusal,
  scriptedConsent,
  syntheticConsent,
  turnPureReasoning,
} from "./src/pure-reasoning";

function describeError(error: unknown): string {
  try {
    const refusal = pureRefusal(error);
    return `refusal=${refusal.code} promptDispatched=${refusal.promptDispatched}`;
  } catch {
    return `error=${error instanceof Error ? error.message : String(error)}`;
  }
}

function App() {
  const status = signal("idle");
  const running = signal(false);
  const useSynthetic = signal(false);
  const summary = signal(
    "Press a flow button to run a pure_reasoning session against the local scripted fixture or a 127.0.0.1 loopback server. No external provider or credential is used.",
  );

  async function runFixtureTurn() {
    if (running()) return;
    running.set(true);
    status.set("running");
    try {
      const consent = useSynthetic() ? syntheticConsent : scriptedConsent;
      const hub = await DevAgentsHub.open();
      try {
        const discovery = await hub.discover();
        const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
        if (!runtime) {
          status.set("unavailable");
          summary.set("fixture-scripted runtime is not present in discovery.");
          return;
        }
        const binding = pureReasoningBinding(hub, runtime);
        const probe = await probePureReasoningBinding(hub, runtime);
        const { session } = await openPureReasoning(hub, runtime);
        const snapshot = await pureReasoningSessionSnapshot(session);
        const chunks: string[] = [];
        let outcome = null;
        let turnError = "";
        try {
          outcome = await turnPureReasoning(session, '{"ok":true}', (frame) => {
            if (frame.kind === "text") chunks.push(frame.delta);
          }, consent, "Answer with JSON only.");
        } catch (error) {
          turnError = describeError(error);
        }
        const proof = await session.close();
        const lines = [
          `session=${snapshot.id} streaming=${snapshot.capabilities.streaming}`,
          `binding=${binding.binding} status=${binding.status} probe=${probe.driver}/${probe.profile}`,
          `consent=${consent.provider}/${consent.modelId} ${consent.baseUrl}`,
        ];
        if (outcome) {
          lines.push(`stop=${outcome.stop.reason} frames=${chunks.join("") || "(none)"}`);
          status.set("done");
        } else {
          lines.push(`turn refused: ${turnError}`);
          status.set("refused");
        }
        lines.push(`reclaim=${proof.reason} tree=${proof.treeExit} survivors=${proof.survivors} cleanup=${proof.cleanup} class=${proof.class}`);
        summary.set(lines.join("\n"));
      } finally {
        await hub.close();
      }
    } catch (error) {
      status.set("error");
      summary.set(describeError(error));
    } finally {
      running.set(false);
    }
  }

  async function runLoopbackTurn() {
    if (running()) return;
    running.set(true);
    status.set("running");
    try {
      const consent = loopbackConsent();
      const hub = await DevAgentsHub.open();
      try {
        const discovery = await hub.discover();
        const runtime = discovery.runtimes.find((candidate) => candidate.entry === "omp-loopback");
        if (!runtime) {
          status.set("unavailable");
          summary.set("omp-loopback runtime was not discovered; start the private loopback launcher first.");
          return;
        }
        const { session } = await openPureReasoning(hub, runtime, "/tmp");
        let outcome = null;
        let turnError = "";
        const chunks: string[] = [];
        try {
          outcome = await turnPureReasoning(session, '{"ok":true}', (frame) => {
            if (frame.kind === "text") chunks.push(frame.delta);
          }, consent);
        } catch (error) {
          turnError = describeError(error);
        }
        const proof = await session.close();
        const lines = [`loopback consent=${consent.provider}/${consent.modelId} ${consent.baseUrl}`];
        if (outcome) {
          lines.push(`stop=${outcome.stop.reason} frames=${chunks.join("") || "(none)"}`);
          status.set("done");
        } else {
          lines.push(`turn refused: ${turnError}`);
          status.set("refused");
        }
        lines.push(`reclaim=${proof.reason} tree=${proof.treeExit} survivors=${proof.survivors} cleanup=${proof.cleanup} class=${proof.class}`);
        summary.set(lines.join("\n"));
      } finally {
        await hub.close();
      }
    } catch (error) {
      status.set("unavailable");
      summary.set(`${describeError(error)} — set AGENTS_HUB_LOOPBACK_BASE_URL, AGENTS_HUB_LOOPBACK_MODEL and AGENTS_HUB_LOOPBACK_PROGRAM via the loopback launcher to run the live loopback turn.`);
    } finally {
      running.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <View style={{ padding: 20, gap: 12 }}>
        <Text style={{ fontSize: 20, fontWeight: "bold" }}>PureReasoning consent flow</Text>
        <Text style={{ fontSize: 13, color: "#444444" }}>
          Loopback/synthetic default: {syntheticConsent.provider}/{syntheticConsent.modelId} ({syntheticConsent.baseUrl}). Fixture consent: {scriptedConsent.provider}/{scriptedConsent.modelId}.
        </Text>
        <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
          <Button testID="consent-scripted" selected={!useSynthetic()} onPress={() => useSynthetic.set(false)}>
            <Text>Fixture consent</Text>
          </Button>
          <Button testID="consent-synthetic" selected={useSynthetic()} onPress={() => useSynthetic.set(true)}>
            <Text>Synthetic consent (refusal)</Text>
          </Button>
        </View>
        <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
          <Button testID="run-scripted-turn" disabled={running()} onPress={() => { void runFixtureTurn(); }}>
            <Text>Run fixture turn</Text>
          </Button>
          <Button testID="run-loopback-turn" disabled={running()} onPress={() => { void runLoopbackTurn(); }}>
            <Text>Run loopback turn</Text>
          </Button>
        </View>
        <Text testID="flow-status" style={{ fontSize: 13, fontWeight: "bold" }}>status: {status()}</Text>
        <Text testID="flow-summary" style={{ fontSize: 12 }}>{summary()}</Text>
      </View>
    </Scroll>
  );
}

mount(App);
