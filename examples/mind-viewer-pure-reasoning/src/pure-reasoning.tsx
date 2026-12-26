import { AgentsHub } from "agents-hub";
import type {
  FrameView,
  McpServerView,
  ProbeView,
  ProfileBindingView,
  RuntimeView,
  Session,
  TurnOutcomeView,
  TurnRequestView,
} from "agents-hub";
import type { DevAgentsHub, DevSession } from "agents-hub-dev";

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

export const PURE_REASONING_MCP_SERVERS: readonly McpServerView[] = [
  {
    transport: "http",
    name: "mstar-http",
    url: "https://mcp.example.invalid/http",
  },
];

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

export async function openPureReasoning(hub: AgentsHub | DevAgentsHub, runtime: RuntimeView, cwd?: string) {
  const session: Session | DevSession = await hub.openSession(
    runtime,
    cwd ? { profile: "pure_reasoning", cwd } : { profile: "pure_reasoning" },
  );
  return { hub, session };
}

export function pureReasoningBinding(hub: AgentsHub | DevAgentsHub, runtime: RuntimeView): ProfileBindingView {
  const row = hub.inspectProfile(runtime, "pure_reasoning");
  return hub.inspectProfileBinding(runtime, row.binding, "pure_reasoning");
}

export function probePureReasoningBinding(hub: AgentsHub | DevAgentsHub, runtime: RuntimeView): Promise<ProbeView> {
  const binding = pureReasoningBinding(hub, runtime);
  return hub.probeForBinding(runtime, binding.binding, "pure_reasoning");
}

export function turnPureReasoning(
  session: Session | DevSession,
  prompt: string,
  onFrame: (frame: FrameView) => void,
  consent = syntheticConsent,
  instructions?: string,
) {
  const request: TurnRequestView = {
    profile: "pure_reasoning",
    consent,
    prompt,
    outputSchema: { type: "object" },
  };
  if (instructions) request.instructions = instructions;
  return session.turn(request, onFrame);
}

export async function pureReasoningSessionSnapshot(session: Session | DevSession) {
  return {
    id: session.id(),
    capabilities: session.capabilities(),
    advertised: await session.advertisedModels(),
    current: await session.currentModel(),
  };
}

export function pureRefusal(error: unknown) {
  const refusal = AgentsHub.parseRefusal(error);
  if (!refusal) throw error;
  return refusal;
}

export type PureReasoningTurn = TurnOutcomeView;
