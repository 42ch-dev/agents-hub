import type { AgentsHub } from "agents-hub";
import { Scroll, View, effect, signal } from "nsh";
import { setLocale } from "nsh/i18n";
import { Catalog } from "./components/catalog/Catalog";
import { AppHeader } from "./components/common/AppHeader";
import { ModeCard } from "./components/common/ModeCard";
import { Console } from "./components/console/Console";
import { Inspector } from "./components/inspector/Inspector";
import { AdaptationLegend, Sidebar } from "./components/sidebar/Sidebar";
import { createStore } from "./store/create-store";
import { styles } from "./theme/styles";

export function App(props: { openHub?: () => Promise<AgentsHub> } = {}) {
  const store = createStore(props.openHub);
  const language = signal<"en" | "zh-CN">("en");
  setLocale(language());

  function selectLanguage(next: "en" | "zh-CN") {
    language.set(next);
    setLocale(next);
  }

  effect(() => {
    void store.start();
    return () => store.dispose();
  });

  return (
    <View style={styles.root}>
      <Sidebar store={store} />
      <View style={styles.main}>
        <Scroll testID="main-scroll" style={styles.spacer} contentStyle={styles.mainContent}>
          <AppHeader language={language} selectLanguage={selectLanguage} />
          <AdaptationLegend />
          <ModeCard store={store} />
          <Catalog store={store} />
          <Inspector store={store} />
          <Console store={store} />
        </Scroll>
      </View>
    </View>
  );
}

export {
  ADAPTATION_LEGEND_GROUPS,
  adaptationControls,
  adaptationCopy,
  adaptationFor,
  attentionRows,
  bindingForProfile,
  bindingsForProfile,
  bucketRows,
  canonicalBucketRows,
  canonicalRuntimeRows,
  capabilitySummary,
  capabilityTableRows,
  capabilityTasks,
  defaultBindingIdForProfile,
  discoveryFailureForEntry,
  discoveryFailureReasonCopy,
  filterRowsByProfile,
  hostAuthLabel,
  inspectorProfile,
  primaryProfile,
  probeMode,
  PROFILE_ORDER,
  resolveInspectorProfile,
  resolveSpelling,
  runtimeProfileGroups,
  taskReasonCategory,
  unobservedPureReasoningSupport,
  unobservedStructuredShotSupport,
  unobservedSupport,
} from "./helpers/capabilities";
export type { UserTaskRow } from "./helpers/capabilities";
export {
  attachmentSummary,
  catalogDestinations,
  catalogProviderCount,
  catalogReadonlyCopy,
  destinationDisplay,
  destinationInfoText,
  entryProfiles,
  filteredCatalogProviders,
  isBase64Data,
  loopbackDefaults,
  validateAttachment,
  validateDestination,
  zeroCostBlock,
} from "./helpers/format";
export type { ProfileFilter } from "./helpers/format";
export { createStore } from "./store/create-store";
