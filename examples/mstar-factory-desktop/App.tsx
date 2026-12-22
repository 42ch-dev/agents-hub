import { mount, signal, Text, View } from "nsh";

function App() {
  const status = signal("Agentic session contract prototype");
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-background">
      <Text class="text-xl text-foreground">{status()}</Text>
    </View>
  );
}

mount(App);
