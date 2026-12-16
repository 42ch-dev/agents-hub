import { AgentsHub } from "agents-hub";
import type { FrameView, PermissionDecisionView, PermissionRequestView, ProbeView, ReclaimProofView, RuntimeView, TurnOutcomeView } from "agents-hub";

export type Policy = (request: PermissionRequestView) => PermissionDecisionView;
export const denyAll: Policy = () => ({ allow: false });
export const allowOnce: Policy = () => ({ allow: true });

export async function openForemanHub() {
  const hub = await AgentsHub.open();
  const discovery = await hub.discover();
  return { hub, discovery };
}

export async function runForemanTurn(
  hub: AgentsHub,
  runtime: RuntimeView,
  policy: Policy,
  prompt: string,
  onFrame: (frame: FrameView) => void,
): Promise<{ probe: ProbeView; outcome: TurnOutcomeView; proof: ReclaimProofView }> {
  const probe = await hub.probe(runtime);
  const session = await hub.openSession(runtime, { profile: "agentic", policy });
  let outcome: TurnOutcomeView;
  try {
    outcome = await session.turn({ profile: "agentic", prompt }, onFrame);
  } catch (error) {
    try {
      await session.close();
    } catch (closeError) {
      (error as Error & { closeError?: unknown }).closeError = closeError;
    }
    throw error;
  }
  const proof = await session.close();
  return { probe, outcome, proof };
}

// Placeholder: the NSHM contract exposes no MCP injection request yet.
export class McpInjectionRefusal extends Error {
  code = "UNSUPPORTED";
}

export function injectMcp(_hub: AgentsHub, _runtime: RuntimeView): never {
  throw new McpInjectionRefusal("MCP injection is unsupported");
}
