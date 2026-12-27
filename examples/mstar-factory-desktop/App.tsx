import { mount, signal, Scroll, Text, View } from "nsh";
import { Button } from "nsh/base";
import type { PermissionMode } from "agents-hub";
import {
  EXAMPLE_MCP_SERVERS,
  EXAMPLE_REMOTE_MCP_SERVERS,
  McpInjectionRefusal,
  agenticBinding,
  allowAll,
  denyAll,
  injectMcp,
  openForemanHub,
  runForemanTurn,
  runStructuredShotTurn,
} from "./src/foreman-turn";

function App() {
  const status = signal("idle");
  const running = signal(false);
  const summary = signal(
    `Agentic probe/session/MCP/reclaim flow on fixture-scripted. Declared MCP presets: ${EXAMPLE_MCP_SERVERS.length} stdio / ${EXAMPLE_REMOTE_MCP_SERVERS.length} remote (injectMcp gates on mcpInjection).`,
  );

  async function runAgentic(mode: PermissionMode) {
    if (running()) return;
    running.set(true);
    status.set("running");
    try {
      const { hub, discovery } = await openForemanHub();
      try {
        const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
        if (!runtime) {
          status.set("unavailable");
          summary.set("fixture-scripted runtime is not present in discovery.");
          return;
        }
        const binding = agenticBinding(hub, runtime);
        const result = await runForemanTurn(hub, runtime, mode, '{"frames":2}');
        let mcpLine = "";
        try {
          const contract = injectMcp(hub, runtime, EXAMPLE_MCP_SERVERS);
          mcpLine = `mcp=accepted servers=${contract.mcpServers?.length ?? 0}`;
        } catch (error) {
          if (error instanceof McpInjectionRefusal) {
            mcpLine = `mcp=refused code=${error.code}`;
          } else {
            throw error;
          }
        }
        const { proof } = result;
        status.set("done");
        summary.set([
          `permissionMode=${mode} binding=${binding.binding} probe=${result.probe.driver}/${result.probe.profile}`,
          `stop=${result.outcome.stop.reason}`,
          mcpLine,
          `reclaim=${proof.reason} tree=${proof.treeExit} survivors=${proof.survivors} cleanup=${proof.cleanup} class=${proof.class}`,
        ].join("\n"));
      } finally {
        await hub.close();
      }
    } catch (error) {
      status.set("error");
      summary.set(`error=${error instanceof Error ? error.message : String(error)}`);
    } finally {
      running.set(false);
    }
  }

  async function runShot() {
    if (running()) return;
    running.set(true);
    status.set("running");
    try {
      const { hub, discovery } = await openForemanHub();
      try {
        const runtime = discovery.runtimes.find((candidate) => candidate.entry === "fixture-scripted");
        if (!runtime) {
          status.set("unavailable");
          summary.set("fixture-scripted runtime is not present in discovery.");
          return;
        }
        const result = await runStructuredShotTurn(hub, runtime, '{"ok":true}', "Return one JSON object.");
        status.set("done");
        summary.set([
          `structured_shot probe=${result.probe.driver}/${result.probe.profile} stop=${result.outcome.stop.reason}`,
          `reclaim=${result.proof.reason} tree=${result.proof.treeExit} survivors=${result.proof.survivors} cleanup=${result.proof.cleanup} class=${result.proof.class}`,
        ].join("\n"));
      } finally {
        await hub.close();
      }
    } catch (error) {
      status.set("error");
      summary.set(`error=${error instanceof Error ? error.message : String(error)}`);
    } finally {
      running.set(false);
    }
  }

  return (
    <Scroll style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <View style={{ padding: 20, gap: 12 }}>
        <Text style={{ fontSize: 20, fontWeight: "bold" }}>Agentic session, MCP and reclaim</Text>
        <Text style={{ fontSize: 13, color: "#444444" }}>
          Exercises probe → runOnce (permission policy) → MCP capability gate → ReclaimProofView on the local scripted runtime. No model prompt or network call is made.
        </Text>
        <View style={{ flexDirection: "row", gap: 8, flexWrap: "wrap" }}>
          <Button testID="run-allow-turn" disabled={running()} onPress={() => { void runAgentic(allowAll); }}>
            <Text>Run allowAll turn</Text>
          </Button>
          <Button testID="run-deny-turn" disabled={running()} onPress={() => { void runAgentic(denyAll); }}>
            <Text>Run denyAll turn</Text>
          </Button>
          <Button testID="run-shot-turn" disabled={running()} onPress={() => { void runShot(); }}>
            <Text>Run structured_shot</Text>
          </Button>
        </View>
        <Text testID="flow-status" style={{ fontSize: 13, fontWeight: "bold" }}>status: {status()}</Text>
        <Text testID="flow-summary" style={{ fontSize: 12 }}>{summary()}</Text>
      </View>
    </Scroll>
  );
}

mount(App);
