import { Text, View, signal } from "nsh";
import { Button, Collapsible } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import type { CapabilityView, ProbeView } from "agents-hub";
import {
  adaptationCopy,
  adaptationFor,
  capabilitySummary,
  capabilityTableRows,
  capabilityTasks,
  categoryLabel,
  categoryTextStyle,
  categoryToneStyle,
  combineSupport,
  probeMode,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import type { ReasonCategory, TaskSupport } from "../../helpers/capabilities";
import { handlePrefix } from "../../helpers/format";
import type { Profile } from "../../helpers/format";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { AdaptationTag } from "../common/AdaptationTag";
import { CopyTooltip } from "../common/CopyTooltip";
import { HintBadge } from "../common/HintBadge";
import { RefusalCard } from "../common/RefusalCard";
import { UserTaskList } from "../common/UserTaskList";

function CapabilityTable(props: {
  capabilities: () => CapabilityView | null;
  support: () => TaskSupport | null;
  supportedProfiles: () => readonly Profile[] | null;
  overrideCategory: () => ReasonCategory | null;
}) {
  const tasks = () =>
    capabilityTasks(
      props.capabilities(),
      props.support(),
      props.supportedProfiles(),
      props.overrideCategory(),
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
      <Each of={capabilityTableRows()} key={(row, index) => `${row.key}-${String(index)}`}>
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
      <Text style={styles.body}>
        {t("inspector.probeHandshake", { ms: props.probe.handshakeMs.toFixed(1) })}
      </Text>
      <UserTaskList
        capabilities={() => props.probe.negotiated}
        support={() => combineSupport(props.probe.support, props.probe.pureReasoningSupport)}
        supportedProfiles={() => props.probe.supportedProfiles}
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
  const selectedProfiles = (): readonly Profile[] | null =>
    store.supportedProfiles() ?? selectedAdaptationRow()?.supportedProfiles ?? null;

  function inspectorSupport(): TaskSupport | null {
    if (selectedRuntime()) {
      return combineSupport(store.capabilitySupport(), store.pureReasoningSupport());
    }
    const current = selected();
    if (!current) return null;
    const adaptation = adaptationFor(store.discovery(), current.entry) ?? selectedAdaptationRow();
    return adaptation ? combineSupport(adaptation.support, adaptation.pureReasoningSupport) : null;
  }

  function inspectorOverrideCategory(): ReasonCategory | null {
    if (selectedRuntime()) return null;
    const adaptation = selectedAdaptationRow();
    if (!adaptation) return null;
    if (adaptation.status === "probe_failed") return "failed";
    if (adaptation.status === "unadapted") {
      if (adaptation.reason === "not_installed") return "not-installed";
      if (adaptation.reason === "driver_not_registered") return "not-implemented";
    }
    return null;
  }

  function inspectorFailureCause(): string | null {
    if (inspectorOverrideCategory() !== "failed") return null;
    const adaptation = selectedAdaptationRow();
    return adaptation ? adaptationCopy(adaptation.status, adaptation.reason) : null;
  }

  function inspectorStatusText(): string {
    const summary = capabilitySummary(
      store.capabilities(),
      inspectorSupport(),
      selectedProfiles(),
      inspectorOverrideCategory(),
    );
    return summary.ready
      ? t("inspector.status.ready", { supported: summary.supported, total: summary.total })
      : t("inspector.status.notReady", { supported: summary.supported, total: summary.total });
  }

  function probeState(): "probe" | "retry" | "disabled" {
    const adaptation = selectedAdaptationRow();
    return probeMode(adaptation?.status ?? null, selectedRuntime() !== null, adaptation?.reason ?? null);
  }

  function selectedAdaptationText(): string {
    const adaptation = selectedAdaptationRow();
    return adaptation
      ? adaptationCopy(adaptation.status, adaptation.reason)
      : t("policy.selectRuntime");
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
        {(row) => (
          <View testID="selected-adaptation-box" style={styles.infoBox}>
            <View style={styles.row}>
              <Text style={styles.label}>{t("inspector.adaptation")}</Text>
              <AdaptationTag status={() => row().status} testID="selected-adaptation" />
            </View>
            <Text testID="selected-adaptation-copy" style={styles.body}>
              {adaptationCopy(row().status, row().reason)}
            </Text>
          </View>
        )}
      </If>
      <If when={selected()}>
        {(current) => (
          <UserTaskList
            capabilities={() => store.capabilities()}
            support={() => inspectorSupport()}
            supportedProfiles={selectedProfiles}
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
      <If when={!store.capabilities()}>
        {() => (
          <Text style={styles.muted}>
            {selectedRuntime() ? t("inspector.selectRuntime") : t("inspector.inspectionOnly")}
          </Text>
        )}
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
              capabilities={() => store.capabilities()}
              support={() => inspectorSupport()}
              supportedProfiles={selectedProfiles}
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
