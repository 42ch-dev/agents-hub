import { AgentsHub } from "agents-hub";
import type { ContractView, FrameView, PermissionMode, ProbeView, ReclaimProofView, RuntimeView, TurnOutcomeView } from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";

export const denyAll: PermissionMode = "denyAll";
export const allowAll: PermissionMode = "allowAll";

export async function openForemanHub() {
  const hub = await DevAgentsHub.open();
  const discovery = await hub.discover();
  return { hub: hub as unknown as AgentsHub, discovery };
}

export async function runForemanTurn(
  hub: AgentsHub,
  runtime: RuntimeView,
  mode?: PermissionMode,
  prompt = '{"frames":2}',
  onFrame: (frame: FrameView) => void = () => {},
): Promise<{ probe: ProbeView; outcome: TurnOutcomeView; proof: ReclaimProofView }> {
  const probe = await hub.probeFor(runtime, "agentic");
  const contract: ContractView = { profile: "agentic" };
  if (mode) contract.permissionMode = mode;
  const session = await hub.openSession(runtime, contract);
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

export function injectMcp(hub: AgentsHub, runtime: RuntimeView): never {
  if (!hub.inspectProfile(runtime, "agentic").capabilities.mcpInjection) {
    throw new McpInjectionRefusal("MCP injection is unsupported");
  }
  throw new McpInjectionRefusal("the NSHM contract exposes no MCP injection request");
}

export class McpInjectionRefusal extends Error {
  code = "UNSUPPORTED";
}
