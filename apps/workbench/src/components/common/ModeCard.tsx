import { Text, View } from "nsh";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import {
  adaptationControls,
  adaptationCopy,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import { executionModeCopy, loopbackHelperCopy } from "../../helpers/format";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "./CopyTooltip";
import { HintBadge } from "./HintBadge";
import { ToggleButton } from "./ToggleButton";

export function ModeCard(props: { store: WorkbenchStore }) {
  const store = props.store;
  const currentMode = () => store.mode();
  const selectedAdaptationRow = () => selectionAdaptationFor(store.discovery(), store.selected());
  const sessionTargetAvailable = () =>
    store.selectedRuntime() !== null &&
    adaptationControls(selectedAdaptationRow()?.status ?? null).session;

  function policyNote(): string {
    if (store.policyChoice() === "none") return t("policy.noteNone");
    if (store.policyChoice() === "allowAll") return t("policy.noteAllowAll");
    if (store.policyChoice() === "interactive") return t("policy.noteInteractive");
    if (store.policyChoice() === "default") return t("policy.noteDefault");
    return t("policy.noteDenyAll");
  }

  function policyTooltipLines(): string[] {
    const adaptation = selectedAdaptationRow();
    return [
      policyNote(),
      adaptation
        ? adaptationCopy(adaptation.status, adaptation.reason)
        : t("policy.selectRuntime"),
    ];
  }

  function allowAllTooltip(): JSX.Element {
    return (
      <CopyTooltip
        title={() => t("policy.allowAllUnavailable")}
        lines={() => [t("policy.allowAllRequires")]}
      />
    );
  }

  function policyDisabled(): boolean {
    return (
      !sessionTargetAvailable() ||
      store.profile() !== "agentic" ||
      store.sessionOpen() ||
      store.opening() ||
      store.closing()
    );
  }

  return (
    <View testID="mode-card" style={styles.card}>
      <View style={styles.headerRow}>
        <View style={styles.row}>
          <Text style={styles.sectionTitle}>{t("mode.title")}</Text>
          <HintBadge
            testID="mode-hint"
            title={() => t("mode.title")}
            lines={() => [executionModeCopy(currentMode()), loopbackHelperCopy()]}
          />
        </View>
        <View style={styles.row}>
          <ToggleButton
            testID="mode-real"
            label={() => t("mode.real")}
            selected={currentMode() === "real"}
            disabled={store.sessionOpen() || store.opening() || store.closing()}
            onPress={() => store.chooseMode("real")}
          />
          <ToggleButton
            testID="mode-loopback"
            label={() => t("mode.loopback")}
            selected={currentMode() === "loopback"}
            disabled={store.sessionOpen() || store.opening() || store.closing()}
            onPress={() => store.chooseMode("loopback")}
          />
        </View>
      </View>
      <If when={currentMode() === "loopback"}>
        {() => (
          <View style={styles.infoBox}>
            <Text testID="loopback-helper-defaults" style={styles.muted}>
              {loopbackHelperCopy()}
            </Text>
          </View>
        )}
      </If>
      <View style={styles.row}>
        <Text style={styles.label}>{t("policy.title")}</Text>
        <HintBadge
          testID="policy-hint"
          title={() => t("policy.title")}
          lines={() => policyTooltipLines()}
        />
        <ToggleButton
          testID="policy-none"
          label="none"
          selected={store.policyChoice() === "none"}
          disabled={policyDisabled()}
          onPress={() => store.policyChoice.set("none")}
        />
        <ToggleButton
          testID="policy-denyAll"
          label="denyAll"
          selected={store.policyChoice() === "denyAll"}
          disabled={policyDisabled()}
          onPress={() => store.policyChoice.set("denyAll")}
        />
        <ToggleButton
          testID="policy-default"
          label="default"
          selected={store.policyChoice() === "default"}
          disabled={policyDisabled()}
          onPress={() => store.policyChoice.set("default")}
        />
        <ToggleButton
          testID="policy-allowAll"
          label="allowAll"
          selected={store.policyChoice() === "allowAll"}
          disabled={policyDisabled() || store.consoleCapabilities()?.permissionPolicy !== true}
          tooltip={
            store.consoleCapabilities()?.permissionPolicy !== true ? allowAllTooltip() : undefined
          }
          onPress={() => store.policyChoice.set("allowAll")}
        />
        <ToggleButton
          testID="policy-interactive"
          label="interactive"
          selected={store.policyChoice() === "interactive"}
          disabled={policyDisabled() || store.consoleBinding()?.supportsInteractiveApproval !== true}
          onPress={() => store.policyChoice.set("interactive")}
        />
      </View>
      <If when={currentMode() === "loopback"}>
        {() => (
          <View style={styles.entryRow}>
            <View testID="zero-cost-guard" style={styles.warningBox}>
              <Text style={styles.warningText}>{t("policy.zeroCostGuard")}</Text>
            </View>
            <Text testID="fixture-plan-note" style={styles.muted}>
              {t("mode.fixturePlanNote")}
            </Text>
          </View>
        )}
      </If>
    </View>
  );
}
