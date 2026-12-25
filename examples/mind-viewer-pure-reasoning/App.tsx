import { mount, signal, Text, View } from "nsh";
import { syntheticConsent } from "./src/pure-reasoning";

function App() {
  const status = signal(
    `PureReasoning contract prototype · ${syntheticConsent.provider}/${syntheticConsent.modelId}`,
  );
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-background">
      <Text class="text-xl text-foreground">{status()}</Text>
    </View>
  );
}

mount(App);
