import { Scroll, Text, View, signal } from "nsh";
import { Button, Input } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import type { DestinationView, ModelCatalogView, ModelView, ProviderView } from "agents-hub";
import {
  adaptationControls,
  adaptationCopy,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import {
  catalogDestination,
  catalogProviderCount,
  catalogReadonlyCopy,
  destinationInfoText,
  filteredCatalogProviders,
  isLoopbackUrl,
} from "../../helpers/format";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "../common/CopyTooltip";
import { RefusalCard } from "../common/RefusalCard";
import { ToggleButton } from "../common/ToggleButton";

function CatalogModelRow(props: {
  providerId: string;
  model: () => ModelView;
  effectiveConsent: () => DestinationView;
  selectDestination: (destination: DestinationView) => void;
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
    return `${entry.modelId}${entry.api ? ` · ${entry.api}` : ""}${entry.baseUrl ? ` · ${entry.baseUrl}` : ""}`;
  };
  return (
    <View style={styles.row}>
      <ToggleButton
        testID={`catalog-model-${props.providerId}-${props.model().modelId}`}
        label={detail}
        selected={selectedModel}
        disabled={() =>
          props.disabled() ||
          (props.loopbackLocalOnly() && !isLoopbackUrl(props.model().baseUrl ?? ""))
        }
        onPress={() => props.selectDestination(destination())}
      />
      <If when={selectedModel()}>
        {() => (
          <Text
            testID={`catalog-model-selected-${props.providerId}-${props.model().modelId}`}
            style={styles.selectedMark}
          >
            ✓
          </Text>
        )}
      </If>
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
  return (
    <ToggleButton
      testID={`catalog-provider-${props.provider().id}`}
      label={() => `${props.provider().id} · ${t("catalog.modelCount", { count: props.count() })}`}
      selected={props.selected}
      disabled={props.disabled}
      onPress={props.onSelect}
    />
  );
}

export function Catalog(props: { store: WorkbenchStore }) {
  const store = props.store;
  const catalogQuery = signal("");
  const selectedProvider = signal<{
    catalog: ModelCatalogView;
    index: number;
    consentProvider: string;
  } | null>(null);
  const selected = () => store.selected();
  const selectedRuntime = () => store.selectedRuntime();
  const currentMode = () => store.mode();
  const selectedAdaptationRow = () => selectionAdaptationFor(store.discovery(), store.selected());
  const selectedControls = () => adaptationControls(selectedAdaptationRow()?.status ?? null);
  const sessionTargetAvailable = () =>
    selectedRuntime() !== null && selectedControls().session;
  const inputsEditable = () => store.inputsEditable();
  const catalogUnsupported = () => store.catalogRefusal()?.code === "UNSUPPORTED";
  const catalogDisabled = () => !sessionTargetAvailable() || catalogUnsupported();
  const destinationInputsDisabled = () =>
    !inputsEditable() ||
    catalogDisabled() ||
    store.sessionOpen() ||
    store.opening() ||
    store.closing();

  function filteredProviders(): ProviderView[] {
    const current = store.catalog();
    return current ? filteredCatalogProviders(current, catalogQuery()) : [];
  }

  function activeProviderIndex(): number | null {
    const current = store.catalog();
    if (!current || current.providers.length === 0) return null;
    const wanted = store.effectiveConsent().provider;
    const chosen = selectedProvider();
    if (
      chosen !== null &&
      chosen.catalog === current &&
      chosen.consentProvider === wanted &&
      chosen.index >= 0 &&
      chosen.index < current.providers.length
    ) {
      return chosen.index;
    }
    const match = current.providers.findIndex((provider) => provider.id === wanted);
    return match >= 0 ? match : 0;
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

  function activeProvider(): ProviderView | null {
    const current = store.catalog();
    const index = activeProviderIndex();
    if (!current || index === null) return null;
    return current.providers[index] ?? null;
  }

  function selectCatalogDestination(destination: DestinationView) {
    const current = store.catalog();
    const index = current
      ? current.providers.findIndex((provider) => provider.id === destination.provider)
      : -1;
    store.selectCatalogDestination(destination);
    if (current && index >= 0) {
      selectedProvider.set({
        catalog: current,
        index,
        consentProvider: destination.provider,
      });
    }
  }

  function catalogStatusLabel(): string {
    if (!sessionTargetAvailable()) return t("catalog.statusUnavailable");
    if (catalogUnsupported()) return t("catalog.statusUnsupported");
    return t("catalog.statusReady");
  }

  function targetSource(): string {
    if (store.customize() && store.override() !== null) return t("catalog.sourceCustomize");
    if (currentMode() === "loopback") return t("catalog.sourceLoopback");
    if (store.catalog() && store.catalog()?.customizable !== true) return t("catalog.sourceReadonly");
    return t("catalog.sourceCatalog");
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
    if (!selectedControls().session || !selectedRuntime()) {
      return (
        <CopyTooltip
          title={() => t("catalog.refreshUnavailable")}
          lines={() => [selectedAdaptationText()]}
        />
      );
    }
    return undefined;
  }

  return (
    <View testID="catalog-card" style={[styles.card, catalogDisabled() && styles.cardDisabled]}>
      <View style={styles.headerRow}>
        <View>
          <View style={styles.row}>
            <Text style={styles.sectionTitle}>{t("catalog.title")}</Text>
            <View
              style={[
                styles.tag,
                !sessionTargetAvailable()
                  ? styles.tagWarn
                  : catalogUnsupported()
                    ? styles.tagBad
                    : styles.tagGood,
              ]}
            >
              <Text
                testID="catalog-status"
                style={[
                  styles.tagText,
                  !sessionTargetAvailable()
                    ? styles.tagTextWarn
                    : catalogUnsupported()
                      ? styles.tagTextBad
                      : styles.tagTextGood,
                ]}
              >
                {catalogStatusLabel()}
              </Text>
            </View>
          </View>
          <If when={store.catalog()}>
            {(current) => (
              <Text testID="catalog-source" style={styles.muted}>
                {t("catalog.source", { source: current().source })}
              </Text>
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
              !selectedControls().session ||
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
      <Text testID="catalog-target-summary" style={styles.body}>
        {targetSummaryText()}
      </Text>
      <Text testID="catalog-destination-info" style={styles.muted}>
        {destinationInfoText(store.effectiveConsent())}
      </Text>
      <If when={inputsEditable()}>
        {() => (
          <View style={styles.entryRow}>
            <View style={styles.fieldRow}>
              <View style={styles.field}>
                <Text style={styles.label}>{t("catalog.provider")}</Text>
                <Input
                  testID="consent-provider"
                  value={store.effectiveConsent().provider}
                  disabled={destinationInputsDisabled()}
                  onChange={(event) => store.editDestination("provider", event.value)}
                  placeholder={t("catalog.providerPlaceholder")}
                  style={[styles.input, destinationInputsDisabled() && styles.readOnlyInput]}
                  disabledStyle={styles.disabledInput}
                />
              </View>
              <View style={styles.field}>
                <Text style={styles.label}>{t("catalog.modelId")}</Text>
                <Input
                  testID="consent-modelId"
                  value={store.effectiveConsent().modelId}
                  disabled={destinationInputsDisabled()}
                  onChange={(event) => store.editDestination("modelId", event.value)}
                  placeholder={t("catalog.modelIdPlaceholder")}
                  style={[styles.input, destinationInputsDisabled() && styles.readOnlyInput]}
                  disabledStyle={styles.disabledInput}
                />
              </View>
            </View>
            <View style={styles.fieldRow}>
              <View style={styles.field}>
                <Text style={styles.label}>{t("catalog.api")}</Text>
                <Input
                  testID="consent-api"
                  value={store.effectiveConsent().api}
                  disabled={destinationInputsDisabled()}
                  onChange={(event) => store.editDestination("api", event.value)}
                  placeholder={t("catalog.notProvided")}
                  style={[styles.input, destinationInputsDisabled() && styles.readOnlyInput]}
                  disabledStyle={styles.disabledInput}
                />
              </View>
              <View style={styles.field}>
                <Text style={styles.label}>{t("catalog.baseUrl")}</Text>
                <Input
                  testID="consent-baseUrl"
                  value={store.effectiveConsent().baseUrl}
                  disabled={destinationInputsDisabled()}
                  onChange={(event) => store.editDestination("baseUrl", event.value)}
                  placeholder={t("catalog.notProvided")}
                  style={[styles.input, destinationInputsDisabled() && styles.readOnlyInput]}
                  disabledStyle={styles.disabledInput}
                />
              </View>
            </View>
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
          <View style={styles.entryRow}>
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
            <If
              when={
                filteredCatalogProviders(current(), catalogQuery()).length === 0 &&
                catalogQuery().trim().length > 0
              }
            >
              {() => (
                <Text testID="catalog-no-matches" style={styles.muted}>
                  {t("catalog.noMatches")}
                </Text>
              )}
            </If>
            <If when={catalogQuery().trim().length > 0}>
              {() => (
                <Scroll
                  testID="catalog-scroll"
                  style={styles.catalogScroll}
                  contentStyle={{ gap: 6 }}
                >
                  <Each
                    of={filteredProviders()}
                    key={(provider, index) => `${provider.id}-${String(index)}`}
                  >
                    {(provider) => (
                      <View style={styles.entryRow}>
                        <Text style={styles.label}>
                          {t("catalog.providerGroup", { provider: provider().id })}
                        </Text>
                        <Each
                          of={provider().models}
                          key={(model, modelIndex) => `${model.modelId}-${String(modelIndex)}`}
                        >
                          {(model) => (
                            <CatalogModelRow
                              providerId={provider().id}
                              model={model}
                              effectiveConsent={() => store.effectiveConsent()}
                              selectDestination={(destination) =>
                                selectCatalogDestination(destination)
                              }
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
                      </View>
                    )}
                  </Each>
                </Scroll>
              )}
            </If>
            <If when={catalogQuery().trim().length === 0}>
              {() => (
                <View style={styles.entryRow}>
                  <Scroll
                    testID="catalog-provider-scroll"
                    style={styles.catalogProviderScroll}
                    contentStyle={{ gap: 4 }}
                  >
                    <Each
                      of={current().providers}
                      key={(provider, index) => `${provider.id}-${String(index)}`}
                    >
                      {(provider, index) => (
                        <CatalogProviderRow
                          provider={provider}
                          count={() => catalogProviderCount(provider(), "")}
                          selected={() => activeProviderIndex() === index()}
                          onSelect={() => chooseCatalogProvider(index())}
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
                  <Scroll
                    testID="catalog-scroll"
                    style={styles.catalogScroll}
                    contentStyle={{ gap: 6 }}
                  >
                    <If when={activeProvider()}>
                      {(provider) => (
                        <Each
                          of={provider().models}
                          key={(model, modelIndex) => `${model.modelId}-${String(modelIndex)}`}
                        >
                          {(model) => (
                            <CatalogModelRow
                              providerId={provider().id}
                              model={model}
                              effectiveConsent={() => store.effectiveConsent()}
                              selectDestination={(destination) =>
                                selectCatalogDestination(destination)
                              }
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
                  </Scroll>
                </View>
              )}
            </If>
            <If when={!current().customizable}>
              {() => (
                <Text testID="catalog-readonly" style={styles.muted}>
                  {catalogReadonlyCopy(current().readonlyReason ?? null)}
                </Text>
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
