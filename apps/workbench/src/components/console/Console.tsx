import { Scroll, Text, View, computed } from "nsh";
import { Button, Input } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import {
  adaptationControls,
  adaptationCopy,
  bindingForProfile,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import { entryProfiles, frameDetail, isFixtureEntry, zeroCostBlock } from "../../helpers/format";
import type { Profile } from "../../helpers/format";
import { effectiveProviderOverride } from "../../store/create-store";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "../common/CopyTooltip";
import { ReclaimCard } from "../common/ReclaimCard";
import { RefusalCard } from "../common/RefusalCard";
import { ToggleButton } from "../common/ToggleButton";

export function Console(props: { store: WorkbenchStore }) {
  const store = props.store;
  const selected = () => store.selected();
  const selectedRuntime = () => store.selectedRuntime();
  const currentMode = () => store.mode();
  const selectedAdaptationRow = () => selectionAdaptationFor(store.discovery(), store.selected());
  const selectedControls = () => adaptationControls(selectedAdaptationRow()?.status ?? null);
  const sessionTargetAvailable = () =>
    selectedRuntime() !== null && selectedControls().session;
  const consoleDisabled = () => !sessionTargetAvailable();
  const profilesForEntry = (entry: string | null) => entryProfiles(store.discovery(), entry);
  const availableBindings = () => store.availableBindings();
  const activeModelBinding = () =>
    bindingForProfile(
      selectedAdaptationRow(),
      store.profile(),
      availableBindings().length > 1 ? store.selectedBinding() : null,
    );
  const zeroCostNote = computed(() =>
    selectedRuntime() !== null
      ? zeroCostBlock(
          currentMode(),
          selected()?.entry ?? null,
          store.profile(),
          store.effectiveConsent(),
          profilesForEntry(selected()?.entry ?? null),
        )
      : null,
  );

  function modelOverrideNote(): string | null {
    if (selectedRuntime() === null || consoleDisabled()) {
      return null;
    }
    const profile = store.profile();
    if (currentMode() !== "real" || (profile !== "agentic" && profile !== "structured_shot")) {
      return null;
    }
    const binding = activeModelBinding();
    if (!binding) return null;
    if (!binding.supportsModelSelection) return t("console.modelOverrideUnsupported");
    const effective = store.effectiveConsent();
    const modelId = effective.modelId.trim();
    if (!modelId) return t("console.modelOverrideNone");
    const provider =
      effectiveProviderOverride(binding, store.catalog(), effective.provider) ?? "";
    const model = provider ? `${provider}/${modelId}` : modelId;
    return t("console.modelOverride", { model });
  }

  function selectedAdaptationText(): string {
    const adaptation = selectedAdaptationRow();
    return adaptation
      ? adaptationCopy(adaptation.status, adaptation.reason)
      : t("policy.selectRuntime");
  }

  function zeroCostProfileLocked(profile: Profile): boolean {
    if (currentMode() !== "loopback") return false;
    const entry = selected()?.entry ?? null;
    if (entry === null) return false;
    const profiles = profilesForEntry(entry);
    if (!isFixtureEntry(entry)) {
      return profile !== "pure_reasoning" || !profiles.includes("pure_reasoning");
    }
    return !profiles.includes(profile);
  }

  function openSessionTooltip(): JSX.Element | undefined {
    const zeroCost = zeroCostNote();
    if (selected() && zeroCost !== null) {
      return (
        <CopyTooltip
          title={() => t("console.openSessionUnavailable")}
          lines={() => [zeroCost]}
        />
      );
    }
    if (selected() && !selectedControls().session) {
      return (
        <CopyTooltip
          title={() => t("console.openSessionUnavailable")}
          lines={() => [selectedAdaptationText()]}
        />
      );
    }
    if (!selectedRuntime()) {
      return (
        <CopyTooltip
          title={() => t("console.openSessionUnavailable")}
          lines={() => [t("console.selectRuntimeOpen")]}
        />
      );
    }
    return undefined;
  }

  function sessionStatusText(): string {
    if (store.closing()) return t("console.closing");
    if (store.sending()) return store.cancelling() ? t("console.cancelling") : t("console.turnActive");
    if (store.sessionOpen()) return t("console.sessionOpenStatus");
    return t("console.noSession");
  }

  return (
    <View testID="console-card" style={[styles.card, consoleDisabled() && styles.cardDisabled]}>
      <View style={styles.headerRow}>
        <View>
          <Text style={styles.sectionTitle}>{t("console.title")}</Text>
          <If when={store.sessionInfo()}>
            {(info) => (
              <>
                <Text testID="session-open-badge" style={styles.muted}>
                  {info().mode
                    ? t("console.sessionOpen", {
                        entry: info().entry,
                        profile: info().profile,
                        mode: info().mode ?? "",
                      })
                    : t("console.sessionOpenNoMode", {
                        entry: info().entry,
                        profile: info().profile,
                      })}
                </Text>
                <If when={info().binding !== null}>
                  {() => (
                    <Text testID="session-open-binding" style={styles.muted}>
                      {t("console.sessionOpenBinding", { binding: info().binding ?? "" })}
                    </Text>
                  )}
                </If>
              </>
            )}
          </If>
          <If when={!store.sessionInfo()}>
            {() => <Text style={styles.muted}>{sessionStatusText()}</Text>}
          </If>
        </View>
        <View style={styles.row}>
          <ToggleButton
            testID="profile-agentic"
            label="agentic"
            selected={store.profile() === "agentic"}
            disabled={
              consoleDisabled() ||
              store.sessionOpen() ||
              store.opening() ||
              store.closing() ||
              zeroCostProfileLocked("agentic")
            }
            onPress={() => store.setProfile("agentic")}
          />
          <ToggleButton
            testID="profile-pure_reasoning"
            label="pure_reasoning"
            selected={store.profile() === "pure_reasoning"}
            disabled={
              consoleDisabled() ||
              store.sessionOpen() ||
              store.opening() ||
              store.closing() ||
              zeroCostProfileLocked("pure_reasoning")
            }
            onPress={() => store.setProfile("pure_reasoning")}
          />
          <ToggleButton
            testID="profile-structured_shot"
            label="structured_shot"
            selected={store.profile() === "structured_shot"}
            disabled={
              consoleDisabled() ||
              store.sessionOpen() ||
              store.opening() ||
              store.closing() ||
              zeroCostProfileLocked("structured_shot")
            }
            onPress={() => store.setProfile("structured_shot")}
          />
        </View>
      </View>

      <If when={availableBindings().length > 1}>
        {() => (
          <View testID="binding-selector" style={styles.row}>
            <Text style={styles.label}>{t("console.binding")}</Text>
            <Each of={availableBindings()} key={(row) => row.binding}>
              {(row) => (
                <ToggleButton
                  testID={`binding-${row().binding}`}
                  label={`${row().binding} (${row().status})`}
                  selected={store.selectedBinding() === row().binding}
                  disabled={
                    consoleDisabled() ||
                    store.sessionOpen() ||
                    store.opening() ||
                    store.closing()
                  }
                  onPress={() => store.setBinding(row().binding)}
                />
              )}
            </Each>
          </View>
        )}
      </If>

      <If when={modelOverrideNote()}>
        {(note) => (
          <Text testID="model-override-note" style={styles.muted}>
            {note()}
          </Text>
        )}
      </If>

      <If when={zeroCostNote() !== null}>
        {() => (
          <View testID="zero-cost-session-note" style={styles.warningBox}>
            <Text style={styles.warningText}>{zeroCostNote()}</Text>
          </View>
        )}
      </If>

      <View style={styles.row}>
        <Button
          testID="open-session"
          onPress={() => void store.openSession()}
          disabled={
            consoleDisabled() ||
            store.sessionOpen() ||
            store.opening() ||
            store.closing() ||
            store.customizeError() !== null ||
            zeroCostNote() !== null
          }
          tooltip={openSessionTooltip()}
          style={styles.primaryButton}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.primaryButtonText}>
            {store.opening() ? t("console.opening") : t("console.openSession")}
          </Text>
        </Button>
        <Button
          testID="close-session"
          onPress={() => void store.closeSession()}
          disabled={
            consoleDisabled() ||
            !store.sessionOpen() ||
            store.closing()
          }
          style={styles.button}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.buttonText}>
            {store.closing() ? t("console.closing") : t("console.closeSession")}
          </Text>
        </Button>
        <View style={styles.spacer} />
        <View
          style={[
            styles.badge,
            store.sessionOpen() && styles.selectedBadge,
            (store.openRefusal() || store.turnRefusal() || store.closeRefusal()) && styles.errorBadge,
          ]}
        >
          <Text
            style={[
              styles.badgeText,
              store.sessionOpen() && styles.selectedBadgeText,
              (store.openRefusal() || store.turnRefusal() || store.closeRefusal()) &&
                styles.errorBadgeText,
            ]}
          >
            {sessionStatusText()}
          </Text>
        </View>
      </View>

      <If when={store.openRefusal()}>
        {(error) => (
          <RefusalCard
            title={() => t("console.openRefused")}
            refusal={error()}
            testID="open-refusal"
          />
        )}
      </If>

      <Text style={styles.label}>{t("console.prompt")}</Text>
      <Input
        testID="prompt-input"
        value={store.prompt()}
        onChange={(event) => store.prompt.set(event.value)}
        multiline
        placeholder='{"ok":true}'
        readonly={consoleDisabled()}
        disabled={consoleDisabled()}
        style={[styles.promptInput, consoleDisabled() && styles.readOnlyInput]}
        disabledStyle={styles.disabledInput}
      />
      <If when={store.profile() === "structured_shot"}>
        {() => (
          <>
            <Text style={styles.label}>{t("console.outputSchema")}</Text>
            <Input
              testID="output-schema-input"
              value={store.outputSchema()}
              onChange={(event) => store.outputSchema.set(event.value)}
              placeholder='{"type":"object"}'
              readonly={consoleDisabled()}
              disabled={consoleDisabled()}
              style={[styles.input, consoleDisabled() && styles.readOnlyInput]}
              disabledStyle={styles.disabledInput}
            />
          </>
        )}
      </If>
      <If when={store.profile() === "pure_reasoning" || store.profile() === "structured_shot"}>
        {() => (
          <>
            <Text style={styles.label}>{t("console.instructions")}</Text>
            <Input
              testID="instructions-input"
              value={store.instructions()}
              onChange={(event) => store.instructions.set(event.value)}
              readonly={consoleDisabled()}
              disabled={consoleDisabled()}
              style={[styles.input, consoleDisabled() && styles.readOnlyInput]}
              disabledStyle={styles.disabledInput}
            />
          </>
        )}
      </If>
      <View style={styles.row}>
        <Button
          testID="send-button"
          onPress={() => void store.sendPrompt()}
          disabled={
            consoleDisabled() ||
            !store.sessionOpen() ||
            store.sending() ||
            store.closing() ||
            store.opening() ||
            store.customizeError() !== null ||
            zeroCostNote() !== null
          }
          style={styles.primaryButton}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.primaryButtonText}>
            {store.sending() ? t("console.streaming") : t("console.send")}
          </Text>
        </Button>
        <Button
          testID="cancel-button"
          onPress={() => void store.cancelTurn()}
          disabled={consoleDisabled() || !store.sending() || store.cancelling()}
          style={styles.dangerButton}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.dangerButtonText}>
            {store.cancelling() ? t("console.cancelling") : t("console.cancel")}
          </Text>
        </Button>
        <View style={styles.spacer} />
        <Text testID="frame-count" style={styles.muted}>
          {t("console.frameCount", { count: store.frames().length })}
        </Text>
      </View>

      <Text style={styles.label}>{t("console.eventsLabel")}</Text>
      <Scroll
        testID="event-feed-scroll"
        style={styles.feedBox}
        contentStyle={{ gap: 0 }}
      >
        <View testID="event-feed">
          <Each
            of={store.frames()}
            key={(frame, index) => `${String(frame.seq)}-${frame.kind}-${String(index)}`}
          >
            {(frame) => (
              <View testID="frame-row" style={styles.frameRow}>
                <Text style={styles.frameSeq}>{`#${String(frame().seq)}`}</Text>
                <Text style={styles.frameKind}>
                  {frame().kind === "plan" ? t("console.plan") : frame().kind}
                </Text>
                <Text
                  testID={frame().kind === "plan" ? "frame-plan" : "frame-detail"}
                  style={styles.frameDetail}
                >
                  {frameDetail(frame())}
                </Text>
              </View>
            )}
          </Each>
          <If when={store.frames().length === 0}>
            {() => <Text style={styles.muted}>{t("console.noFrames")}</Text>}
          </If>
        </View>
      </Scroll>

      <If when={store.turnRefusal()}>
        {(error) => (
          <RefusalCard
            title={() => t("console.turnRefused")}
            refusal={error()}
            testID="turn-refusal"
          />
        )}
      </If>

      <If when={store.outcome()}>
        {(result) => (
          <View testID="turn-outcome" style={styles.infoBox}>
            <View style={styles.headerRow}>
              <Text style={styles.sectionTitle}>TurnOutcomeView</Text>
              <If when={result().usage}>
                {(usage) => (
                  <View testID="outcome-usage" style={[styles.tag, styles.tagNeutral]}>
                    <Text testID="outcome-usage-text" style={[styles.tagText, styles.tagTextNeutral]}>
                      {t("console.usageSummary", {
                        inputTokens: usage().inputTokens,
                        outputTokens: usage().outputTokens,
                      })}
                    </Text>
                  </View>
                )}
              </If>
            </View>
            <Text testID="outcome-reason" style={styles.body}>
              {t("console.stopReason", { reason: result().stop.reason })}
            </Text>
          </View>
        )}
      </If>

      <If when={store.reclaim()}>
        {(proof) => <ReclaimCard proof={proof()} />}
      </If>
      <If when={store.closeRefusal()}>
        {(error) => (
          <RefusalCard
            title={() => t("console.closeRefused")}
            refusal={error()}
            testID="close-refusal"
          />
        )}
      </If>
    </View>
  );
}
