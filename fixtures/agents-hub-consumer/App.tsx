import { mount, signal, Text, View } from "nsh";
import { DevAgentsHub } from "agents-hub-dev";

function App() {
  const status = signal("boundary ready");
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-background">
      <Text class="text-xl text-foreground">{status()}</Text>
    </View>
  );
}

void DevAgentsHub.open();

mount(App);
