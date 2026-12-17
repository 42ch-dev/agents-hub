import { AgentsHub } from "agents-hub";
import type { FrameView, RuntimeView, Session, TurnOutcomeView } from "agents-hub";

export type PureReasoningConsent = {
  provider: string;
  modelId: string;
  api: string;
  baseUrl: string;
};

export const scriptedConsent: PureReasoningConsent = {
  provider: "fixture",
  modelId: "fixture-model",
  api: "fixture",
  baseUrl: "https://fixture.invalid",
};

export const syntheticConsent: PureReasoningConsent = {
  provider: "loopback",
  modelId: "synthetic-model",
  api: "openai-completions",
  baseUrl: "http://127.0.0.1:43117/v1",
};

export function loopbackConsent(caseName?: string): PureReasoningConsent {
  const baseUrl = process.env.AGENTS_HUB_LOOPBACK_BASE_URL;
  const modelId = process.env.AGENTS_HUB_LOOPBACK_MODEL;
  if (!baseUrl || !modelId) throw new Error("loopback hook is absent");
  return {
    provider: "loopback",
    modelId,
    api: "openai-completions",
    baseUrl: caseName ? `${baseUrl}/__omp_case__/${caseName}` : baseUrl,
  };
}

export async function openPureReasoning(runtime: RuntimeView, cwd?: string) {
  const hub = await AgentsHub.open(cwd ? { cwd } : undefined);
  let session: Session;
  try {
    session = await hub.openSession(runtime, { profile: "pure_reasoning" });
  } catch (error) {
    await hub.close();
    throw error;
  }
  return { hub, session };
}

export function turnPureReasoning(
  session: Session,
  prompt: string,
  onFrame: (frame: FrameView) => void,
  consent = syntheticConsent,
) {
  return session.turn({
    profile: "pure_reasoning",
    consent,
    prompt,
    outputSchema: { type: "object" },
  }, onFrame);
}

export function pureRefusal(error: unknown) {
  const refusal = AgentsHub.parseRefusal(error);
  if (!refusal) throw error;
  return refusal;
}

export type PureReasoningTurn = TurnOutcomeView;
