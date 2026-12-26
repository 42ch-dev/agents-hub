import { AgentsHub } from "agents-hub";
import type {
  ContractView,
  FrameView,
  McpServerView,
  PermissionMode,
  ProbeView,
  ProfileBindingView,
  ReclaimProofView,
  RuntimeView,
  Session,
  TurnOutcomeView,
  TurnRequestView,
} from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";
import type { DevSession } from "agents-hub-dev";

export const denyAll: PermissionMode = "denyAll";
export const allowAll: PermissionMode = "allowAll";

export const EXAMPLE_MCP_SERVERS: readonly McpServerView[] = [
  {
    transport: "stdio",
    name: "mstar-tools",
    program: "npx",
    args: ["-y", "@modelcontextprotocol/server-filesystem", "."],
    envKeys: [],
  },
];

export const EXAMPLE_REMOTE_MCP_SERVERS: readonly McpServerView[] = [
  {
    transport: "http",
    name: "mstar-http",
    url: "https://mcp.example.invalid/http",
    headerEnvKeys: ["MSTAR_HTTP_TOKEN"],
  },
  {
    transport: "sse",
    name: "mstar-sse",
    url: "https://mcp.example.invalid/sse",
  },
];

export async function openForemanHub() {
  const hub = await DevAgentsHub.open();
  const discovery = await hub.discover();
  return { hub, discovery };
}

export function agenticBinding(hub: AgentsHub | DevAgentsHub, runtime: RuntimeView): ProfileBindingView {
  const row = hub.inspectProfile(runtime, "agentic");
  return hub.inspectProfileBinding(runtime, row.binding, "agentic");
}

export async function runForemanTurn(
  hub: AgentsHub | DevAgentsHub,
  runtime: RuntimeView,
  mode?: PermissionMode,
  prompt = '{"frames":2}',
  onFrame: (frame: FrameView) => void = () => {},
  mcpServers?: readonly McpServerView[] | null,
): Promise<{ probe: ProbeView; outcome: TurnOutcomeView; proof: ReclaimProofView }> {
  const binding = agenticBinding(hub, runtime);
  const probe = await hub.probeForBinding(runtime, binding.binding, "agentic");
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

export async function runStructuredShotTurn(
  hub: AgentsHub | DevAgentsHub,
  runtime: RuntimeView,
  prompt = '{"frames":2}',
  instructions?: string,
  onFrame: (frame: FrameView) => void = () => {},
): Promise<{ probe: ProbeView; outcome: TurnOutcomeView; proof: ReclaimProofView }> {
  const row = hub.inspectProfile(runtime, "structured_shot");
  const binding = hub.inspectProfileBinding(runtime, row.binding, "structured_shot");
  const probe = await hub.probeForBinding(runtime, binding.binding, "structured_shot");
  const request: TurnRequestView = {
    profile: "structured_shot",
    prompt,
    outputSchema: { type: "object" },
  };
  if (instructions) request.instructions = instructions;
  const { outcome, proof } = await hub.runOnce(
    runtime,
    { profile: "structured_shot" },
    request,
    onFrame,
  );
  return { probe, outcome, proof };
}

export async function sessionModelSnapshot(session: Session | DevSession) {
  return {
    id: session.id(),
    capabilities: session.capabilities(),
    advertised: await session.advertisedModels(),
    current: await session.currentModel(),
  };
}

export function foremanRefusal(error: unknown) {
  const refusal = AgentsHub.parseRefusal(error);
  if (!refusal) throw error;
  return refusal;
}

export function injectMcp(
  hub: AgentsHub | DevAgentsHub,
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
