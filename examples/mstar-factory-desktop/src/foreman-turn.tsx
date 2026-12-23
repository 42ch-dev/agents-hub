import { AgentsHub } from "agents-hub";
import type {
  ContractView,
  FrameView,
  McpServerView,
  PermissionMode,
  ProbeView,
  ReclaimProofView,
  RuntimeView,
  TurnOutcomeView,
} from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";

export const denyAll: PermissionMode = "denyAll";
export const allowAll: PermissionMode = "allowAll";

export const EXAMPLE_MCP_SERVERS: readonly McpServerView[] = [
  {
    name: "mstar-tools",
    transport: "stdio",
    program: "npx",
    args: ["-y", "@modelcontextprotocol/server-filesystem", "."],
    envKeys: [],
  },
];

export async function openForemanHub() {
  const hub = await DevAgentsHub.open();
  const discovery = await hub.discover();
  return { hub, discovery };
}

export async function runForemanTurn(
  hub: AgentsHub,
  runtime: RuntimeView,
  mode?: PermissionMode,
  prompt = '{"frames":2}',
  onFrame: (frame: FrameView) => void = () => {},
  mcpServers?: readonly McpServerView[] | null,
): Promise<{ probe: ProbeView; outcome: TurnOutcomeView; proof: ReclaimProofView }> {
  const probe = await hub.probeFor(runtime, "agentic");
  const contract: ContractView = { profile: "agentic" };
  if (mode) contract.permissionMode = mode;
  if (mcpServers && mcpServers.length > 0) contract.mcpServers = [...mcpServers];
  const { outcome, proof } = await hub.runOnce(
    runtime,
    contract,
    { profile: "agentic", prompt },
    onFrame,
  );
  return { probe, outcome, proof };
}

export function injectMcp(
  hub: AgentsHub,
  runtime: RuntimeView,
  servers: readonly McpServerView[] = EXAMPLE_MCP_SERVERS,
): ContractView {
  if (!hub.inspectProfile(runtime, "agentic").capabilities.mcpInjection) {
    throw new McpInjectionRefusal("MCP injection is unsupported");
  }
  return {
    profile: "agentic",
    mcpServers: [...servers],
  };
}

export class McpInjectionRefusal extends Error {
  code = "UNSUPPORTED";
}
