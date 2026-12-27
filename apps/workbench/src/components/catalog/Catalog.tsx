import { Scroll, Text, View, linkedSignal, signal } from "nsh";
import { Button, Input } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import type { DestinationView, ModelCatalogView, ModelView, ProviderView } from "agents-hub";
import {
  adaptationCopy,
  catalogReasonLabel,
  catalogTierLabel,
  providerKindLabel,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import {
  catalogDestination,
  catalogReadonlyCopy,
  destinationInfoText,
  filteredCatalogProviderEntries,
  isLoopbackUrl,
} from "../../helpers/format";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "../common/CopyTooltip";
import { RefusalCard } from "../common/RefusalCard";
import { ToggleButton } from "../common/ToggleButton";

function CatalogModelRow(props: {
  providerId: string;
  providerIndex: number;
  model: () => ModelView;
  effectiveConsent: () => DestinationView;
  selectDestination: (destination: DestinationView, providerIndex: number) => void;
  loopbackLocalOnly: () => boolean;
  disabled: () => boolean;
}) {
  const destination = () => catalogDestination(props.providerId, props.model());
  const selectedModel = () => {
    const effective = props.effectiveConsent();
    const d = destination();
    return (
      effective.provider === d.provider &&
      effective.modelId === d.modelId &&
      effective.api === d.api &&
      effective.baseUrl === d.baseUrl
    );
  };
  const detail = () => {
    const entry = props.model();
    const title = entry.displayName ? `${entry.displayName} (${entry.modelId})` : entry.modelId;
    return `${title}${entry.api ? ` · ${entry.api}` : ""}${entry.baseUrl ? ` · ${entry.baseUrl}` : ""}`;
  };
  const metaText = () => {
    const entry = props.model();
    const parts: string[] = [];
    if (entry.isDefault) parts.push(t("catalog.defaultModel", { model: entry.modelId }));
    if (entry.contextWindow !== null && entry.contextWindow !== undefined) {
      parts.push(t("catalog.modelMeta.contextWindow", { tokens: entry.contextWindow }));
    }
    if (entry.capabilities.length > 0) {
      parts.push(
        t("catalog.modelMeta.capabilities", { capabilities: entry.capabilities.join(", ") }),
      );
    }
    return parts.join(" · ");
  };
  return (
    <View testID="catalog-model-row" style={styles.catalogModelRowWrap}>
      <Button
        testID={`catalog-model-${props.providerId}-${props.model().modelId}`}
        accessibilityLabel={detail()}
        disabled={
          props.disabled() ||
          (props.loopbackLocalOnly() && !isLoopbackUrl(props.model().baseUrl ?? ""))
        }
        selected={selectedModel()}
        style={[
          styles.catalogListRow,
          styles.catalogModelRow,
          selectedModel() && styles.catalogModelRowSelected,
        ]}
        selectedStyle={styles.catalogModelRowSelected}
        disabledStyle={styles.disabledStyle}
        onPress={() => props.selectDestination(destination(), props.providerIndex)}
      >
        <View style={styles.catalogDestination}>
          <Text style={[styles.catalogRowText, selectedModel() && styles.catalogRowTextSelected]}>
            {detail()}
          </Text>
          <If when={metaText() !== ""}>
            {() => <Text style={styles.muted}>{metaText()}</Text>}
          </If>
        </View>
        <If when={selectedModel()}>
          {() => (
            <Text
              testID={`catalog-model-selected-${props.providerId}-${props.model().modelId}`}
              style={styles.catalogSelectedCheck}
            >
              ✓
            </Text>
          )}
        </If>
      </Button>
    </View>
  );
}

function CatalogProviderRow(props: {
  provider: () => ProviderView;
  count: () => number;
  selected: () => boolean;
  onSelect: () => void;
  disabled: () => boolean;
}) {
  const selected = () => props.selected();
  const label = () =>
    `${props.provider().id} · ${t("catalog.modelCount", { count: props.count() })}`;
  const title = () => {
    const provider = props.provider();
    return provider.displayName ? `${provider.displayName} (${provider.id})` : provider.id;
  };
  const metaText = () => {
    const provider = props.provider();
    const kind = providerKindLabel(provider.kind);
    return provider.isDefault
      ? `${kind} · ${t("catalog.defaultProvider", { provider: provider.id })}`
      : kind;
  };
  return (
    <Button
      testID={`catalog-provider-${props.provider().id}`}
      accessibilityLabel={label()}
      selected={selected()}
      disabled={props.disabled()}
      style={[styles.catalogListRow, selected() && styles.catalogRowSelected]}
      selectedStyle={styles.catalogRowSelected}
      disabledStyle={styles.disabledStyle}
      onPress={props.onSelect}
    >
      <View style={styles.catalogDestination}>
        <Text
          style={[styles.catalogRowText, selected() && styles.catalogRowTextSelected]}
        >
          {title()}
        </Text>
        <Text
          testID={`catalog-provider-kind-${props.provider().id}`}
          style={styles.muted}
        >
          {metaText()}
        </Text>
      </View>
      <Text
        style={[
          styles.catalogProviderCount,
          selected() && styles.catalogRowCountSelected,
        ]}
      >
        {String(props.count())}
      </Text>
    </Button>
  );
}

export function Catalog(props: { store: WorkbenchStore }) {
  const store = props.store;
  const catalogQuery = linkedSignal(() => {
    // Track the host/mode/entry scope so switching hosts resets the search text.
    store.mode();
    store.selectedRuntime()?.handle;
    store.selected()?.spelling;
    return "";
  });
  const selectedProvider = signal<{
    catalog: ModelCatalogView;
    index: number;
    consentProvider: string;
  } | null>(null);
  const selected = () => store.selected();
  const selectedRuntime = () => store.selectedRuntime();
  const currentMode = () => store.mode();
  const selectedAdaptationRow = () => selectionAdaptationFor(store.discovery(), store.selected());
  const hostCatalogAvailable = () =>
    selectedRuntime() !== null &&
    (selectedAdaptationRow()?.catalogAvailable !== false ||
      selectedAdaptationRow()?.catalogTier === "default_only");
  const inputsEditable = () => store.inputsEditable();
  const catalogUnsupported = () =>
    store.catalogRefusal()?.code === "UNSUPPORTED" ||
    (selectedRuntime() !== null &&
      selectedAdaptationRow()?.catalogAvailable === false &&
      selectedAdaptationRow()?.catalogTier !== "default_only");
  const catalogDisabled = () => !hostCatalogAvailable() || catalogUnsupported();
  const catalogSourceLabel = () =>
    store.catalog()?.source ?? selectedAdaptationRow()?.catalogSource ?? null;
  function providerEntries() {
    const current = store.catalog();
    return current ? filteredCatalogProviderEntries(current, catalogQuery()) : [];
  }

  function activeEntryIndex(): number | null {
    const current = store.catalog();
    const entries = providerEntries();
    if (!current || entries.length === 0) return null;
    const wanted = store.effectiveConsent().provider;
    const chosen = selectedProvider();
    if (
      chosen !== null &&
      chosen.catalog === current &&
      chosen.consentProvider === wanted
    ) {
      const match = entries.findIndex((entry) => entry.index === chosen.index);
      if (match >= 0) return match;
    }
    if (catalogQuery().trim() === "") {
      const match = entries.findIndex((entry) => entry.provider.id === wanted);
      if (match >= 0) return match;
    }
    return 0;
  }

  function chooseCatalogProvider(index: number) {
    const current = store.catalog();
    if (!current) return;
    selectedProvider.set({
      catalog: current,
      index,
      consentProvider: store.effectiveConsent().provider,
    });
  }

  function activeEntry() {
    const entries = providerEntries();
    const index = activeEntryIndex();
    return index === null ? null : entries[index] ?? null;
  }

  function activeProvider(): ProviderView | null {
    return activeEntry()?.provider ?? null;
  }

  function selectCatalogDestination(destination: DestinationView, providerIndex: number) {
    store.selectCatalogDestination(destination);
    const current = store.catalog();
    if (current && providerIndex >= 0 && providerIndex < current.providers.length) {
      selectedProvider.set({
        catalog: current,
        index: providerIndex,
        consentProvider: destination.provider,
      });
    }
  }

  function catalogStatus(): {
    label: string;
    tone: "neutral" | "warn" | "bad" | "good";
  } {
    if (selectedRuntime() === null) {
      return { label: t("catalog.statusUnavailable"), tone: "warn" };
    }
    if (store.catalogLoading()) {
      return { label: t("catalog.statusLoading"), tone: "neutral" };
    }
    const refusal = store.catalogRefusal();
    if (refusal) {
      return {
        label:
          refusal.code === "UNSUPPORTED"
            ? t("catalog.statusUnsupported")
            : t("catalog.statusRefused"),
        tone: "bad",
      };
    }
    const tier = selectedAdaptationRow()?.catalogTier;
    if (tier === "default_only" || tier === "session_advertised" || tier === "unavailable") {
      return { label: catalogTierLabel(tier), tone: "warn" };
    }
    return { label: t("catalog.statusReady"), tone: "good" };
  }

  function targetSource(): string {
    if (store.override() !== null) {
      return store.customize() ? t("catalog.sourceCustomize") : t("catalog.sourceManual");
    }
    if (currentMode() === "loopback") return t("catalog.sourceLoopback");
    if (store.catalog() === null) return t("catalog.sourceManual");
    if (store.catalog()?.customizable !== true) return t("catalog.sourceReadonly");
    return t("catalog.sourceCatalog");
  }

  function catalogReasonText(): string {
    const adaptation = selectedAdaptationRow();
    const reason = adaptation ? catalogReasonLabel(adaptation.catalogReason) : "";
    if (reason) return reason;
    return catalogUnsupported() ? t("catalog.unsupported") : "";
  }

  function catalogDefaultText(current: ModelCatalogView): string {
    return `${t("catalog.defaultProvider", {
      provider: current.defaultProvider || t("catalog.notProvided"),
    })} · ${t("catalog.defaultModel", {
      model: current.defaultModel || t("catalog.notProvided"),
    })}`;
  }

  function targetSummaryText(): string {
    const effective = store.effectiveConsent();
    return t("catalog.targetSummary", {
      provider: effective.provider || t("catalog.notProvided"),
      modelId: effective.modelId || t("catalog.notProvided"),
      source: targetSource(),
    });
  }

  function selectedAdaptationText(): string {
    const adaptation = selectedAdaptationRow();
    return adaptation
      ? adaptationCopy(adaptation.status, adaptation.reason)
      : t("policy.selectRuntime");
  }

  function catalogRefreshTooltip(): JSX.Element | undefined {
    if (!selected()) {
      return (
        <CopyTooltip
          title={() => t("catalog.refreshUnavailable")}
          lines={() => [t("catalog.selectRuntime")]}
        />
      );
    }
    if (!selectedRuntime()) {
      return (
        <CopyTooltip
          title={() => t("catalog.refreshUnavailable")}
          lines={() => [selectedAdaptationText()]}
        />
      );
    }
    if (store.catalogLoading()) {
      return (
        <CopyTooltip
          title={() => t("catalog.refreshUnavailable")}
          lines={() => [t("catalog.refreshLoadingTooltip")]}
        />
      );
    }
    if (catalogUnsupported()) {
      return (
        <CopyTooltip
          title={() => t("catalog.refreshUnavailable")}
          lines={() => [t("catalog.refreshUnsupportedTooltip")]}
        />
      );
    }
    if (store.sessionOpen() || store.opening() || store.closing()) {
      return (
        <CopyTooltip
          title={() => t("catalog.refreshUnavailable")}
          lines={() => [t("catalog.refreshSessionOpenTooltip")]}
        />
      );
    }
    return undefined;
  }

  return (
    <View
      testID="catalog-card"
      style={[
        styles.card,
        catalogDisabled() && !store.hasEditableDestination() && styles.cardDisabled,
      ]}
    >
      <View style={styles.headerRow}>
        <View>
          <View style={styles.row}>
            <Text style={styles.sectionTitle}>{t("catalog.title")}</Text>
            <View
              style={[
                styles.tag,
                catalogStatus().tone === "warn"
                  ? styles.tagWarn
                  : catalogStatus().tone === "bad"
                    ? styles.tagBad
                    : catalogStatus().tone === "good"
                      ? styles.tagGood
                      : styles.tagNeutral,
              ]}
            >
              <Text
                testID="catalog-status"
                style={[
                  styles.tagText,
                  catalogStatus().tone === "warn"
                    ? styles.tagTextWarn
                    : catalogStatus().tone === "bad"
                      ? styles.tagTextBad
                      : catalogStatus().tone === "good"
                        ? styles.tagTextGood
                        : styles.tagTextNeutral,
                ]}
              >
                {catalogStatus().label}
              </Text>
            </View>
          </View>
          <If when={catalogSourceLabel() && !catalogUnsupported() ? catalogSourceLabel() : null}>
            {(source) => (
              <Text testID="catalog-source" style={styles.muted}>
                {t(
                  store.catalog()?.customizable === true
                    ? "catalog.sourceCustomizable"
                    : "catalog.source",
                  { source: source() },
                )}
              </Text>
            )}
          </If>
          <If when={selectedAdaptationRow()}>
            {(adaptation) => (
              <View style={styles.catalogDestination}>
                <Text testID="catalog-tier" style={styles.body}>
                  {catalogTierLabel(adaptation().catalogTier)}
                </Text>
                <If when={catalogReasonText()}>
                  {(reason) => (
                    <Text testID="catalog-reason" style={styles.muted}>
                      {reason()}
                    </Text>
                  )}
                </If>
              </View>
            )}
          </If>
        </View>
        <View style={styles.row}>
          <ToggleButton
            testID="catalog-customize"
            label={() => t("catalog.customize")}
            selected={store.customize()}
            disabled={
              store.catalog()?.customizable !== true ||
              catalogDisabled() ||
              store.sessionOpen() ||
              store.opening() ||
              store.closing()
            }
            onPress={() => store.toggleCustomize()}
          />
          <Button
            testID="catalog-refresh"
            onPress={() => void store.refreshCatalog()}
            disabled={
              !selectedRuntime() ||
              store.catalogLoading() ||
              !hostCatalogAvailable() ||
              catalogUnsupported() ||
              store.sessionOpen() ||
              store.opening() ||
              store.closing()
            }
            tooltip={catalogRefreshTooltip()}
            style={styles.button}
            disabledStyle={styles.disabledStyle}
          >
            <Text style={styles.buttonText}>
              {store.catalogLoading() ? t("catalog.refreshing") : t("catalog.refresh")}
            </Text>
          </Button>
        </View>
      </View>
      <If when={store.catalog()}>
        {() => (
          <View style={styles.catalogBody}>
            <Input
              testID="catalog-search"
              value={catalogQuery()}
              onChange={(event) => catalogQuery.set(event.value)}
              placeholder={t("catalog.searchPlaceholder")}
              readonly={catalogDisabled()}
              disabled={catalogDisabled()}
              style={[styles.input, catalogDisabled() && styles.readOnlyInput]}
              disabledStyle={styles.disabledInput}
            />
            <View testID="catalog-picker" style={styles.catalogPicker}>
              <View testID="catalog-provider-rail" style={styles.catalogRail}>
                <View style={styles.catalogColumnHeader}>
                  <Text style={styles.catalogColumnLabel}>{t("catalog.provider")}</Text>
                  <Text testID="catalog-provider-count" style={styles.catalogColumnCount}>
                    {String(providerEntries().length)}
                  </Text>
                </View>
                <Scroll testID="catalog-provider-scroll" style={styles.catalogListScroll}>
                  <Each
                    of={providerEntries()}
                    key={(entry) => `${entry.provider.id}-${String(entry.index)}`}
                  >
                    {(entry) => (
                      <CatalogProviderRow
                        provider={() => entry().provider}
                        count={() => entry().provider.models.length}
                        selected={() => activeEntry()?.index === entry().index}
                        onSelect={() => chooseCatalogProvider(entry().index)}
                        disabled={() =>
                          catalogDisabled() ||
                          store.sessionOpen() ||
                          store.opening() ||
                          store.closing()
                        }
                      />
                    )}
                  </Each>
                </Scroll>
              </View>
              <View testID="catalog-models" style={styles.catalogModelsColumn}>
                <View style={styles.catalogColumnHeader}>
                  <Text style={styles.catalogColumnLabel}>{t("catalog.modelId")}</Text>
                  <Text testID="catalog-model-count" style={styles.catalogColumnCount}>
                    {String(activeProvider()?.models.length ?? 0)}
                  </Text>
                </View>
                <Scroll testID="catalog-scroll" style={styles.catalogListScroll}>
                  <If when={activeEntry()}>
                    {(entry) => (
                      <Each
                        of={entry().provider.models}
                        key={(model, modelIndex) => `${model.modelId}-${String(modelIndex)}`}
                      >
                        {(model) => (
                          <CatalogModelRow
                            providerId={entry().provider.id}
                            providerIndex={entry().index}
                            model={model}
                            effectiveConsent={() => store.effectiveConsent()}
                            selectDestination={selectCatalogDestination}
                            loopbackLocalOnly={() =>
                              currentMode() === "loopback" &&
                              selected()?.entry !== "fixture-scripted"
                            }
                            disabled={() =>
                              catalogDisabled() ||
                              store.sessionOpen() ||
                              store.opening() ||
                              store.closing()
                            }
                          />
                        )}
                      </Each>
                    )}
                  </If>
                  <If when={activeEntry() === null}>
                    {() => (
                      <Text testID="catalog-no-matches" style={styles.catalogEmpty}>
                        {t("catalog.noMatches")}
                      </Text>
                    )}
                  </If>
                </Scroll>
              </View>
            </View>
          </View>
        )}
      </If>
      <If when={store.sessionAdvertisedModels().length > 0}>
        {() => (
          <View testID="session-advertised-models" style={styles.catalogDestination}>
            <Text style={styles.label}>{t("inspector.sessionAdvertisedModels")}</Text>
            <If when={store.sessionCurrentModel()}>
              {(current) => (
                <Text testID="catalog-session-current-model" style={styles.muted}>
                  {`${t("inspector.sessionCurrentModel")}: ${current().modelId}`}
                </Text>
              )}
            </If>
            <Text style={styles.muted}>{t("catalog.advertisedModelHint")}</Text>
            <Each
              of={store.sessionAdvertisedModels()}
              key={(model, index) => `${model.modelId}-${String(index)}`}
            >
              {(model) => {
                const label = () =>
                  model().displayName
                    ? `${model().displayName} (${model().modelId})`
                    : model().modelId;
                const highlighted = () =>
                  store.sessionCurrentModel()?.modelId === model().modelId ||
                  store.effectiveConsent().modelId === model().modelId;
                return (
                  <Button
                    testID={`session-advertised-model-${model().modelId}`}
                    accessibilityLabel={label()}
                    disabled={store.opening() || store.closing() || (store.sessionOpen() && store.consoleBinding()?.supportsSetModel !== true)}
                    selected={highlighted()}
                    style={[
                      styles.catalogListRow,
                      styles.catalogModelRow,
                      highlighted() && styles.catalogModelRowSelected,
                    ]}
                    selectedStyle={styles.catalogModelRowSelected}
                    disabledStyle={styles.disabledStyle}
                    onPress={() => void store.selectAdvertisedModel(model())}
                  >
                    <Text
                      style={[
                        styles.catalogRowText,
                        highlighted() && styles.catalogRowTextSelected,
                      ]}
                    >
                      {label()}
                    </Text>
                  </Button>
                );
              }}
            </Each>
          </View>
        )}
      </If>
      <View style={styles.catalogDestination}>
        <Text testID="catalog-target-summary" style={styles.body}>
          {targetSummaryText()}
        </Text>
        <Text testID="catalog-destination-info" style={styles.muted}>
          {destinationInfoText(store.effectiveConsent())}
        </Text>
        <If when={store.catalog()}>
          {(current) => (
            <Text testID="catalog-default-destination" style={styles.muted}>
              {catalogDefaultText(current())}
            </Text>
          )}
        </If>
        <If when={(store.catalog()?.droppedCount ?? 0) > 0}>
          {() => (
            <Text testID="catalog-dropped-count" style={styles.warningText}>
              {t("catalog.droppedCount", { count: store.catalog()?.droppedCount ?? 0 })}
            </Text>
          )}
        </If>
      </View>
      <If when={store.hasEditableDestination() || inputsEditable()}>
        {() => (
          <View style={styles.entryRow}>
            <If
              when={
                store.destinationFieldEditable("provider") ||
                store.destinationFieldEditable("modelId")
              }
            >
              {() => (
                <View style={styles.fieldRow}>
                  <If when={store.destinationFieldEditable("provider")}>
                    {() => (
                      <View style={styles.field}>
                        <Text style={styles.label}>{t("catalog.provider")}</Text>
                        <Input
                          testID="consent-provider"
                          value={store.effectiveConsent().provider}
                          disabled={!store.destinationFieldEditable("provider")}
                          onChange={(event) =>
                            store.editDestination("provider", event.value)
                          }
                          placeholder={t("catalog.providerPlaceholder")}
                          style={styles.input}
                          disabledStyle={styles.disabledInput}
                        />
                      </View>
                    )}
                  </If>
                  <If when={store.destinationFieldEditable("modelId")}>
                    {() => (
                      <View style={styles.field}>
                        <Text style={styles.label}>{t("catalog.modelId")}</Text>
                        <Input
                          testID="consent-modelId"
                          value={store.effectiveConsent().modelId}
                          disabled={!store.destinationFieldEditable("modelId")}
                          onChange={(event) =>
                            store.editDestination("modelId", event.value)
                          }
                          placeholder={t("catalog.modelIdPlaceholder")}
                          style={styles.input}
                          disabledStyle={styles.disabledInput}
                        />
                      </View>
                    )}
                  </If>
                </View>
              )}
            </If>
            <If
              when={
                store.destinationFieldEditable("api") ||
                store.destinationFieldEditable("baseUrl")
              }
            >
              {() => (
                <View style={styles.fieldRow}>
                  <If when={store.destinationFieldEditable("api")}>
                    {() => (
                      <View style={styles.field}>
                        <Text style={styles.label}>{t("catalog.api")}</Text>
                        <Input
                          testID="consent-api"
                          value={store.effectiveConsent().api}
                          disabled={!store.destinationFieldEditable("api")}
                          onChange={(event) => store.editDestination("api", event.value)}
                          placeholder={t("catalog.notProvided")}
                          style={styles.input}
                          disabledStyle={styles.disabledInput}
                        />
                      </View>
                    )}
                  </If>
                  <If when={store.destinationFieldEditable("baseUrl")}>
                    {() => (
                      <View style={styles.field}>
                        <Text style={styles.label}>{t("catalog.baseUrl")}</Text>
                        <Input
                          testID="consent-baseUrl"
                          value={store.effectiveConsent().baseUrl}
                          disabled={!store.destinationFieldEditable("baseUrl")}
                          onChange={(event) =>
                            store.editDestination("baseUrl", event.value)
                          }
                          placeholder={t("catalog.notProvided")}
                          style={styles.input}
                          disabledStyle={styles.disabledInput}
                        />
                      </View>
                    )}
                  </If>
                </View>
              )}
            </If>
          </View>
        )}
      </If>
      <If when={store.customizeError()}>
        {(error) => (
          <View testID="customize-error" style={styles.warningBox}>
            <Text style={styles.warningText}>{error()}</Text>
          </View>
        )}
      </If>
      <If when={store.catalog()}>
        {(current) => (
          <View style={styles.catalogDestination}>
            <If when={!current().customizable}>
              {() => (
                <View>
                  <If when={current().readonlyReason != null}>
                    {() => (
                      <Text testID="catalog-readonly" style={styles.muted}>
                        {catalogReadonlyCopy(current().readonlyReason ?? null)}
                      </Text>
                    )}
                  </If>
                  <If when={store.hasEditableDestination()}>
                    {() => (
                      <Text
                        testID={
                          current().readonlyReason != null
                            ? "catalog-readonly-override-hint"
                            : "catalog-readonly"
                        }
                        style={styles.muted}
                      >
                        {t(
                          store.destinationFieldEditable("provider")
                            ? "catalog.readonlyOverrideHint"
                            : "catalog.readonlyOverrideHintModelOnly",
                        )}
                      </Text>
                    )}
                  </If>
                </View>
              )}
            </If>
            <If when={current().customizable}>
              {() => (
                <Text style={styles.muted}>
                  {store.customize()
                    ? t("catalog.customizeEnabled")
                    : t("catalog.customizeHint")}
                </Text>
              )}
            </If>
            <If when={currentMode() === "loopback" && selected()?.entry !== "fixture-scripted"}>
              {() => (
                <Text testID="loopback-catalog-note" style={styles.muted}>
                  {t("catalog.loopbackNote")}
                </Text>
              )}
            </If>
          </View>
        )}
      </If>
      <If when={store.catalogLoading()}>
        {() => <Text style={styles.muted}>{t("catalog.loading")}</Text>}
      </If>
      <If when={store.catalogRefusal()}>
        {(refusal) =>
          refusal().code === "UNSUPPORTED" ? (
            <View testID="catalog-unsupported" style={styles.warningBox}>
              <Text style={styles.warningText}>{t("catalog.unsupported")}</Text>
            </View>
          ) : (
            <RefusalCard
              title={() => t("catalog.refusedTitle")}
              refusal={refusal()}
              testID="catalog-refusal"
            />
          )
        }
      </If>
      <If when={!selected()}>
        {() => <Text style={styles.muted}>{t("catalog.selectRuntime")}</Text>}
      </If>
    </View>
  );
}
