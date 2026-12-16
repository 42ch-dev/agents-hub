import { AgentsHub } from "agents-hub";
import type { DestinationView, FrameView, Session, TurnOutcomeView } from "agents-hub";

export const consent: DestinationView = {
  provider: "fixture",
  modelId: "fixture-model",
  api: "fixture",
  baseUrl: "https://fixture.invalid",
};

export async function openPureReasoning(entry = "fixture-scripted") {
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  const runtime = discovery.runtimes.find((candidate) => candidate.entry === entry);
  if (!runtime) throw new Error(`runtime not discovered: ${entry}`);
  const session = await hub.openSession(runtime, { profile: "pure_reasoning" });
  return { hub, discovery, runtime, session };
}

export function turnPureReasoning(
  session: Session,
  onFrame: (frame: FrameView) => void,
  destination = consent,
  prompt = '{"ok":true}',
) {
  return session.turn({
    profile: "pure_reasoning",
    consent: destination,
    prompt,
    outputSchema: { type: "object" },
  }, onFrame);
}

export type PureReasoningTurn = TurnOutcomeView;
