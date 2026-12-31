import { Text, View, signal } from "nsh";
import { Button, Collapsible } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import type {
  CapabilitySupportView,
  ProbeView,
  ProfileBindingView,
  PureReasoningSupportView,
  StructuredShotSupportView,
} from "agents-hub";
import {
  BINDING_FLAG_ROWS,
  adaptationCopy,
  bindingForProfile,
  bindingsForProfile,
  capabilitySummary,
  capabilityTableRows,
  capabilityTasks,
  categoryLabel,
  categoryTextStyle,
  categoryToneStyle,
  catalogReasonLabel,
  catalogTierLabel,
  discoveryFailureForEntry,
  discoveryFailureReasonCopy,
  hostAuthLabel,
  hostAuthTextStyle,
  hostAuthToneStyle,
  probeMode,
  resolveInspectorProfile,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import type { ReasonCategory } from "../../helpers/capabilities";
import { handlePrefix } from "../../helpers/format";
import type { Profile } from "../../helpers/format";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { AdaptationTag } from "../common/AdaptationTag";
import { CopyTooltip } from "../common/CopyTooltip";
import { HarnessIcon, harnessDisplayName, harnessMetaFor } from "../common/HarnessIcon";
import { HintBadge } from "../common/HintBadge";
import { RefusalCard } from "../common/RefusalCard";
import { UserTaskList } from "../common/UserTaskList";
import { profileLabel } from "../sidebar/ProfileGroup";

function CapabilityTable(props: {
  support: () => CapabilitySupportView | null;
  pureSupport: () => PureReasoningSupportView | null;
  structuredShotSupport: () => StructuredShotSupportView | null;
  profile: () => Profile;
  overrideCategory: () => ReasonCategory | null;
}) {
  const tasks = () =>
    capabilityTasks(
      props.support(),
      props.profile(),
      props.overrideCategory(),
      props.pureSupport(),
      props.structuredShotSupport(),
    );
  return (
    <View testID="capability-table" style={styles.entryRow}>
      <View style={styles.tableRow}>
        <View style={styles.tableCellCapability}>
          <Text style={styles.label}>{t("capabilities.columnTask")}</Text>
        </View>
        <View style={styles.tableCellState}>
          <Text style={styles.label}>{t("capabilities.columnState")}</Text>
        </View>
        <View style={styles.tableCellFlex}>
          <Text style={styles.label}>{t("capabilities.columnOn")}</Text>
        </View>
        <View style={styles.tableCellFlex}>
          <Text style={styles.label}>{t("capabilities.columnOff")}</Text>
        </View>
      </View>
      <Each
        of={capabilityTableRows(props.profile())}
        key={(row, index) => `${row.key}-${row.label}-${String(index)}`}
      >
        {(row) => {
          const item = row();
          const category = () =>
            tasks().find((task) => task.key === item.key)?.category ?? "unobserved";
          return (
            <View testID={`capability-row-${item.key}`} style={styles.tableRow}>
              <View style={[styles.tableCellCapability, styles.row]}>
                <Text style={styles.body}>{item.label}</Text>
                <HintBadge
                  testID={`capability-tip-${item.key}`}
                  title={item.technicalId}
                  lines={[item.label]}
                />
              </View>
              <View style={styles.tableCellState}>
                <If when={category() === "supported"}>
                  {() => (
                    <Text testID={`capability-state-${item.key}`} style={styles.selectedMark}>
                      {categoryLabel("supported")}
                    </Text>
                  )}
                </If>
                <If when={category() !== "supported"}>
                  {() => (
                    <View
                      testID={`capability-reason-${item.key}`}
                      style={[styles.tag, categoryToneStyle(category())]}
                    >
                      <Text
                        testID={`capability-state-${item.key}`}
                        style={[styles.tagText, categoryTextStyle(category())]}
                      >
                        {categoryLabel(category())}
                      </Text>
                    </View>
                  )}
                </If>
              </View>
              <View style={styles.tableCellFlex}>
                <Text style={styles.body}>{item.onText}</Text>
              </View>
              <View style={styles.tableCellFlex}>
                <Text style={styles.body}>{item.offText}</Text>
              </View>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

function ProbeResult(props: { probe: ProbeView }) {
  return (
    <View testID="probe-result" style={styles.infoBox}>
      <Text style={styles.sectionTitle}>ProbeView</Text>
      <Text style={styles.body}>
        {t("inspector.probeRuntime", {
          entry: props.probe.runtime.entry,
          handle: handlePrefix(props.probe.runtime.handle),
        })}
      </Text>
      <Text style={styles.body}>{t("inspector.probeDriver", { driver: props.probe.driver })}</Text>
      <Text testID="probe-profile" style={styles.body}>
        {t("inspector.probeProfile", { profile: props.probe.profile })}
      </Text>
      <Text testID="probe-host-auth" style={styles.body}>
        {`${t("inspector.hostAuth.label")}: ${hostAuthLabel(props.probe.hostAuth)}`}
      </Text>
      <Text style={styles.body}>
        {t("inspector.probeHandshake", { ms: props.probe.handshakeMs.toFixed(1) })}
      </Text>
      <UserTaskList
        support={() => props.probe.support}
        pureSupport={() => props.probe.pureReasoningSupport}
        structuredShotSupport={() => props.probe.structuredShotSupport}
        profile={() => props.probe.profile}
        testIDPrefix="probe-cap"
      />
    </View>
  );
}

export function Inspector(props: { store: WorkbenchStore }) {
  const store = props.store;
  const capabilitiesOpen = signal(false);
  const selected = () => store.selected();
  const selectedRuntime = () => store.selectedRuntime();
  const selectedAdaptationRow = () => selectionAdaptationFor(store.discovery(), store.selected());
  const selectedProfiles = (): readonly Profile[] | null => {
    const profiles =
      store.supportedProfiles() ?? selectedAdaptationRow()?.supportedProfiles ?? null;
    return profiles && profiles.length > 0 ? profiles : null;
  };
  const activeProfile = (): Profile =>
    resolveInspectorProfile(store.profileFilter(), selectedProfiles(), selectedAdaptationRow());
  const activeBinding = (): ProfileBindingView | null => {
    const adaptation = selectedAdaptationRow();
    const profile = activeProfile();
    const candidates = bindingsForProfile(adaptation, profile);
    const selected = store.selectedBinding();
    const bindingId = candidates.some((row) => row.binding === selected) ? selected : null;
    return bindingForProfile(adaptation, profile, bindingId);
  };
  function bindingHostAuth(row: ProfileBindingView): ProfileBindingView["hostAuth"] {
    const result = store.probe();
    if (
      result &&
      result.runtime.handle === store.selected()?.handle &&
      result.profile === row.profile &&
      result.driver === row.driver
    ) {
      return result.hostAuth;
    }
    return row.hostAuth;
  }

  function effectiveAdaptationStatus(): string | null {
    if (!selectedRuntime()) return selectedAdaptationRow()?.status ?? null;
    return activeBinding()?.status ?? selectedAdaptationRow()?.status ?? null;
  }

  function effectiveAdaptationReason(): string {
    if (!selectedRuntime()) return selectedAdaptationRow()?.reason ?? "none";
    return activeBinding()?.reason ?? selectedAdaptationRow()?.reason ?? "none";
  }

  function inspectorCapabilitySupport(): CapabilitySupportView | null {
    if (selectedRuntime()) return store.capabilitySupport();
    return activeBinding()?.support ?? null;
  }

  function inspectorPureSupport(): PureReasoningSupportView | null {
    if (selectedRuntime()) return store.pureReasoningSupport();
    return activeBinding()?.pureReasoningSupport ?? null;
  }

  function inspectorStructuredShotSupport(): StructuredShotSupportView | null {
    if (selectedRuntime()) return store.structuredShotSupport();
    return activeBinding()?.structuredShotSupport ?? null;
  }

  function inspectorOverrideCategory(): ReasonCategory | null {
    const status = effectiveAdaptationStatus();
    const reason = effectiveAdaptationReason();
    if (!status) return null;
    if (status === "ready") return null;
    if (status === "probe_failed") return "failed";
    if (status === "unadapted") {
      if (reason === "not_installed") return "not-installed";
      if (reason === "driver_not_registered") return "not-implemented";
    }
    return null;
  }

  function inspectorFailureCause(): string | null {
    if (inspectorOverrideCategory() !== "failed") return null;
    const status = effectiveAdaptationStatus();
    return status ? adaptationCopy(status, effectiveAdaptationReason()) : null;
  }

  function inspectorStatusText(): string {
    const summary = capabilitySummary(
      inspectorCapabilitySupport(),
      activeProfile(),
      inspectorOverrideCategory(),
      inspectorPureSupport(),
      inspectorStructuredShotSupport(),
    );
    return summary.ready
      ? t("inspector.status.ready", { supported: summary.supported, total: summary.total })
      : t("inspector.status.notReady", { supported: summary.supported, total: summary.total });
  }

  function probeState(): "probe" | "retry" | "disabled" {
    return probeMode(
      effectiveAdaptationStatus(),
      selectedRuntime() !== null,
      effectiveAdaptationReason(),
    );
  }

  function selectedAdaptationText(): string {
    const status = effectiveAdaptationStatus();
    return status
      ? adaptationCopy(status, effectiveAdaptationReason())
      : t("policy.selectRuntime");
  }

  function selectedHarnessLabel(): string {
    const current = selected();
    return current ? harnessDisplayName(current.entry, current.spelling) : "";
  }

  function selectedHarnessMeta() {
    const current = selected();
    return current ? harnessMetaFor(current.entry) : null;
  }

  function inspectorDefaultModelText(): string {
    const catalog = store.catalog();
    if (!catalog) return t("catalog.notProvided");
    const model = catalog.defaultModel ?? "";
    const provider = catalog.defaultProvider ?? "";
    if (provider && model) return `${provider}/${model}`;
    return model || t("catalog.notProvided");
  }

  function inspectorSessionModelsText(): string | null {
    const current = store.sessionCurrentModel();
    const advertised = store.sessionAdvertisedModels();
    if (!current && advertised.length === 0) return null;
    const parts: string[] = [];
    if (current) {
      parts.push(`${t("inspector.sessionCurrentModel")}: ${current.modelId}`);
    }
    if (advertised.length > 0) {
      parts.push(
        `${t("inspector.sessionAdvertisedModels")}: ${advertised.map((m) => m.modelId).join(", ")}`,
      );
    }
    return parts.join(" · ");
  }

  function probeTooltip(): JSX.Element | undefined {
    if (!selected()) {
      return (
        <CopyTooltip
          title={() => t("inspector.probeUnavailable")}
          lines={() => [t("inspector.probeSelectRuntime")]}
        />
      );
    }
    if (probeState() === "disabled") {
      return (
        <CopyTooltip
          title={() => t("inspector.probeUnavailable")}
          lines={() => [selectedAdaptationText()]}
        />
      );
    }
    return undefined;
  }

  return (
    <View testID="inspector-card" style={styles.card}>
      <View style={styles.headerRow}>
        <View>
          <Text style={styles.sectionTitle}>{t("inspector.title")}</Text>
          <If when={selected()}>
            {(current) => (
              <View testID="inspector-harness" style={styles.harnessHeader}>
                <HarnessIcon
                  entry={current().entry}
                  displayName={current().spelling}
                  size={28}
                  mode="accent"
                  testID="inspector-harness-icon"
                />
                <View style={styles.field}>
                  <Text testID="inspector-harness-name" style={styles.harnessHeaderName}>
                    {selectedHarnessLabel()}
                  </Text>
                  <If when={selectedHarnessMeta()}>
                    {(meta) => (
                      <View style={styles.fieldRow}>
                        <Text testID="inspector-harness-short-name" style={styles.label}>
                          {meta().shortName}
                        </Text>
                        <Text testID="inspector-harness-vendor" style={styles.muted}>
                          {meta().vendor}
                        </Text>
                      </View>
                    )}
                  </If>
                  <If when={selectedHarnessMeta()}>
                    {(meta) => (
                      <View testID="inspector-harness-guidance" style={styles.harnessGuidance}>
                        <Text testID="inspector-harness-homepage" style={styles.muted}>
                          {t("inspector.harnessHomepage", { homepage: meta().homepage })}
                        </Text>
                        <If when={meta().installHint ?? null}>
                          {(hint) => (
                            <Text testID="inspector-harness-install-hint" style={styles.muted}>
                              {t("inspector.harnessInstallHint", { hint: hint() })}
                            </Text>
                          )}
                        </If>
                        <If when={meta().loginHint ?? null}>
                          {(hint) => (
                            <Text testID="inspector-harness-login-hint" style={styles.muted}>
                              {t("inspector.harnessLoginHint", { hint: hint() })}
                            </Text>
                          )}
                        </If>
                      </View>
                    )}
                  </If>
                </View>
              </View>
            )}
          </If>
          <If when={selected()}>
            {(current) => (
              <Text testID="selected-runtime" style={styles.body}>
                {current().handle
                  ? t("inspector.selectedRuntimeHandle", {
                      entry: current().entry,
                      handle: handlePrefix(current().handle ?? ""),
                    })
                  : t("inspector.selectedRuntimeInspection", {
                      spelling: current().spelling,
                    })}
              </Text>
            )}
          </If>
          <If when={!selected()}>
            {() => <Text style={styles.muted}>{t("inspector.noRuntime")}</Text>}
          </If>
          <If when={selected()}>
            {() => (
              <Text testID="inspector-status" style={styles.body}>
                {inspectorStatusText()}
              </Text>
            )}
          </If>
          <If when={selectedProfiles()}>
            {(profiles) => (
              <View
                testID="inspector-profile-badges"
                accessibilityLabel={t("inspector.supportedProfiles")}
                style={styles.row}
              >
                <Each of={profiles()} key={(profile) => profile}>
                  {(profile) => (
                    <View
                      testID={`inspector-profile-badge-${profile()}`}
                      style={[
                        styles.badge,
                        activeProfile() === profile() ? styles.badgeSelected : styles.badge,
                      ]}
                    >
                      <Text
                        style={
                          activeProfile() === profile()
                            ? styles.badgeTextSelected
                            : styles.badgeText
                        }
                      >
                        {profileLabel(profile())}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            )}
          </If>
        </View>
        <Button
          testID="probe-button"
          onPress={() => void store.runProbe()}
          disabled={
            !selected() ||
            store.probing() ||
            store.discovering() ||
            probeState() === "disabled"
          }
          tooltip={probeTooltip()}
          style={styles.primaryButton}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.primaryButtonText}>
            {store.probing()
              ? t("inspector.probing")
              : probeState() === "retry"
                ? t("inspector.retryProbe")
                : t("inspector.probe")}
          </Text>
        </Button>
      </View>
      <If when={selectedAdaptationRow()}>
        {() => (
          <View testID="selected-adaptation-box" style={styles.infoBox}>
            <View style={styles.row}>
              <Text style={styles.label}>{t("inspector.adaptation")}</Text>
              <AdaptationTag
                status={() => effectiveAdaptationStatus() ?? ""}
                testID="selected-adaptation"
              />
            </View>
            <If when={activeBinding()}>
              {(binding) => (
                <Text testID="inspector-binding-meta" style={styles.muted}>
                  {binding().driver
                    ? t("inspector.bindingMeta", {
                        binding: binding().binding,
                        profile: binding().profile,
                        driver: binding().driver ?? "",
                      })
                    : t("inspector.bindingMetaNoDriver", {
                        binding: binding().binding,
                        profile: binding().profile,
                      })}
                </Text>
              )}
            </If>
            <If when={selectedRuntime() ? store.inspectorBinding() ?? activeBinding() : activeBinding()}>
              {(binding) => (
                <View testID="inspector-binding-support-flags" style={styles.catalogDestination}>
                  <Text testID="inspector-active-host-auth" style={styles.body}>
                    {`${t("inspector.hostAuth.label")}: ${hostAuthLabel(bindingHostAuth(binding()))}`}
                  </Text>
                  <Text testID="inspector-flag-model-selection" style={styles.muted}>
                    {`${t("inspector.modelSelection")}: ${binding().supportsModelSelection ? t("inspector.supported") : t("inspector.unsupported")}`}
                  </Text>
                  <Text testID="inspector-flag-model-provider" style={styles.muted}>
                    {`${t("inspector.modelProvider")}: ${binding().supportsModelProvider ? t("inspector.supported") : t("inspector.unsupported")}`}
                  </Text>
                  <Text testID="inspector-flag-reasoning-effort" style={styles.muted}>
                    {`${t("inspector.reasoningEffort")}: ${binding().supportsReasoningEffort ? t("inspector.supported") : t("inspector.unsupported")}`}
                  </Text>
                  <Text testID="inspector-flag-service-tier" style={styles.muted}>
                    {`${t("inspector.serviceTier")}: ${binding().supportsServiceTier ? t("inspector.supported") : t("inspector.unsupported")}`}
                  </Text>
                  <Each of={BINDING_FLAG_ROWS} key={(row) => row.testID}>
                    {(row) => {
                      const enabled = () => binding()[row().flag] === true;
                      return (
                        <View style={styles.row}>
                          <Text style={styles.muted}>{t(row().labelKey)}</Text>
                          <If when={enabled()}>
                            {() => (
                              <Text testID={`inspector-flag-${row().testID}`} style={[styles.tagText, styles.tagTextGood]}>
                                {t("inspector.supported")}
                              </Text>
                            )}
                          </If>
                          <If when={!enabled()}>
                            {() => (
                              <Text testID={`inspector-flag-${row().testID}`} style={[styles.tagText, styles.tagTextNeutral]}>
                                {t("inspector.unsupported")}
                              </Text>
                            )}
                          </If>
                        </View>
                      );
                    }}
                  </Each>
                </View>
              )}
            </If>
            <If when={(selectedAdaptationRow()?.profileBindings.length ?? 0) > 0}>
              {() => (
                <View testID="inspector-binding-list" style={styles.entryRow}>
                  <Each
                    of={selectedAdaptationRow()?.profileBindings ?? []}
                    key={(row, index) => `${row.binding}-${row.profile}-${String(index)}`}
                  >
                    {(row) => (
                      <View
                        testID={`inspector-binding-row-${row().binding}-${row().profile}`}
                        style={styles.entryRow}
                      >
                        <View style={styles.row}>
                          <Text style={styles.muted}>
                            {`${row().binding} · ${row().profile}`}
                          </Text>
                          <View
                            testID={`inspector-host-auth-${row().binding}-${row().profile}`}
                            style={[styles.tag, hostAuthToneStyle(bindingHostAuth(row()))]}
                          >
                            <Text
                              style={[
                                styles.tagText,
                                hostAuthTextStyle(bindingHostAuth(row())),
                              ]}
                            >
                              {`${t("inspector.hostAuth.label")}: ${hostAuthLabel(bindingHostAuth(row()))}`}
                            </Text>
                          </View>
                        </View>
                        <If when={bindingHostAuth(row()) === "unavailable"}>
                          {() => (
                            <Text
                              testID={`inspector-host-auth-guidance-${row().binding}-${row().profile}`}
                              style={styles.warningText}
                            >
                              {t("inspector.hostAuth.unavailableCopy")}
                            </Text>
                          )}
                        </If>
                      </View>
                    )}
                  </Each>
                </View>
              )}
            </If>
            <Text testID="selected-adaptation-copy" style={styles.body}>
              {adaptationCopy(effectiveAdaptationStatus() ?? "", effectiveAdaptationReason())}
            </Text>
            <If when={discoveryFailureForEntry(store.discovery(), selected()?.entry)}>
              {(failure) => (
                <Text testID="inspector-discovery-failure-reason" style={styles.taskCause}>
                  {t("inspector.discoveryFailureReason", {
                    entry: failure().entry,
                    reason: discoveryFailureReasonCopy(failure().reason),
                  })}
                </Text>
              )}
            </If>
            <If when={selectedAdaptationRow()}>
              {(adaptation) => (
                <>
                  <Text testID="inspector-catalog-tier" style={styles.body}>
                    {`${t("inspector.catalogTier")}: ${catalogTierLabel(adaptation().catalogTier)}`}
                  </Text>
                  <If when={catalogReasonLabel(adaptation().catalogReason) !== ""}>
                    {() => (
                      <Text style={styles.muted}>
                        {`${t("inspector.catalogReason")}: ${catalogReasonLabel(adaptation().catalogReason)}`}
                      </Text>
                    )}
                  </If>
                </>
              )}
            </If>
            <Text testID="inspector-default-model" style={styles.body}>
              {t("inspector.defaultModel", { model: inspectorDefaultModelText() })}
            </Text>
            <If when={inspectorSessionModelsText()}>
              {(text) => (
                <Text testID="inspector-session-models" style={styles.body}>
                  {text()}
                </Text>
              )}
            </If>
          </View>
        )}
      </If>
      <If when={selected()}>
        {() => (
          <UserTaskList
            support={() => inspectorCapabilitySupport()}
            pureSupport={() => inspectorPureSupport()}
            structuredShotSupport={() => inspectorStructuredShotSupport()}
            profile={activeProfile}
            overrideCategory={() => inspectorOverrideCategory()}
          />
        )}
      </If>
      <If when={inspectorFailureCause()}>
        {(cause) => (
          <Text testID="inspector-task-cause" style={styles.taskCause}>
            {cause()}
          </Text>
        )}
      </If>
      <If when={!store.capabilities() && !activeBinding()}>
        {() => (
          <Text style={styles.muted}>
            {selectedRuntime() ? t("inspector.selectRuntime") : t("inspector.inspectionOnly")}
          </Text>
        )}
      </If>
      <If when={!selectedRuntime() && activeBinding() !== null}>
        {() => <Text style={styles.muted}>{t("inspector.inspectionOnly")}</Text>}
      </If>
      <Collapsible open={capabilitiesOpen()}>
        <Button
          testID="capability-table-toggle"
          onPress={() => capabilitiesOpen.set(!capabilitiesOpen())}
          accessibilityState={{ expanded: capabilitiesOpen() }}
          expanded={capabilitiesOpen()}
          style={styles.button}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.buttonText}>{t("inspector.capabilityTable")}</Text>
        </Button>
        <If when={capabilitiesOpen()}>
          {() => (
            <CapabilityTable
              support={() => inspectorCapabilitySupport()}
              pureSupport={() => inspectorPureSupport()}
              structuredShotSupport={() => inspectorStructuredShotSupport()}
              profile={activeProfile}
              overrideCategory={() => inspectorOverrideCategory()}
            />
          )}
        </If>
      </Collapsible>
      <If when={store.capabilityError()}>
        {(error) => (
          <RefusalCard
            title={() => t("inspector.capabilitiesRefused")}
            refusal={error()}
            testID="capability-refusal"
          />
        )}
      </If>
      <If when={store.probe()}>
        {(result) => <ProbeResult probe={result()} />}
      </If>
      <If when={store.probeRefusal()}>
        {(error) => (
          <RefusalCard
            title={() => t("inspector.probeRefused")}
            refusal={error()}
            testID="probe-refusal"
          />
        )}
      </If>
    </View>
  );
}
