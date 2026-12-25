import { mount, signal, Text, View } from "nsh";
import { EXAMPLE_MCP_SERVERS, EXAMPLE_REMOTE_MCP_SERVERS } from "./src/foreman-turn";

function App() {
  const status = signal(
    `Agentic session contract prototype · ${EXAMPLE_MCP_SERVERS.length} stdio / ${EXAMPLE_REMOTE_MCP_SERVERS.length} remote MCP examples`,
  );
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-background">
      <Text class="text-xl text-foreground">{status()}</Text>
    </View>
  );
}

mount(App);
