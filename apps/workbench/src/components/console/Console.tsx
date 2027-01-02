import { Clipboard, Scroll, Text, View, computed } from "nsh";
import { Button, Input } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import { t } from "nsh/i18n";
import type { FrameView } from "agents-hub";
import {
  adaptationControls,
  adaptationCopy,
  selectionAdaptationFor,
} from "../../helpers/capabilities";
import {
  attachmentSummary,
  entryProfiles,
  frameDetail,
  isFixtureEntry,
  zeroCostBlock,
} from "../../helpers/format";
import type { Profile } from "../../helpers/format";
import { effectiveProviderOverride } from "../../store/create-store";
import type { WorkbenchStore } from "../../store/create-store";
import { styles } from "../../theme/styles";
import { CopyTooltip } from "../common/CopyTooltip";
import { ReclaimCard } from "../common/ReclaimCard";
import { RefusalCard } from "../common/RefusalCard";
import { ToggleButton } from "../common/ToggleButton";

const frameKeyIds = new WeakMap<FrameView, number>();
let nextFrameKeyId = 0;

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
    const binding = store.consoleBinding();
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

  const contractControlsDisabled = () =>
    consoleDisabled() || store.sessionOpen() || store.opening() || store.closing();
  const steerDisabled = () =>
    consoleDisabled() || store.closing() || store.consoleBinding()?.supportsSteering !== true;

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

      <If when={store.pendingApproval()}>
        {(approval) => (
          <View testID="approval-prompt" style={styles.warningBox}>
            <Text testID="approval-kind" style={styles.label}>
              {approval().kind}
            </Text>
            <Text testID="approval-title" style={styles.sectionTitle}>
              {approval().title}
            </Text>
            <If when={approval().detail !== null && approval().detail !== undefined}>
              {() => (
                <Text testID="approval-detail" style={styles.body}>
                  {typeof approval().detail === "string"
                    ? String(approval().detail)
                    : (JSON.stringify(approval().detail) ?? String(approval().detail))}
                </Text>
              )}
            </If>
            <View style={styles.row}>
              <Each of={approval().options} key={(option, index) => `${option.id}-${String(index)}`}>
                {(option) => (
                  <Button
                    testID={`approval-option-${option().id}`}
                    onPress={() => store.resolveApproval(option().decision)}
                    style={styles.button}
                    disabledStyle={styles.disabledStyle}
                  >
                    <Text style={styles.buttonText}>{option().label}</Text>
                  </Button>
                )}
              </Each>
            </View>
            <If when={approval().kind === "user_input"}>
              {() => (
                <View style={styles.entryRow}>
                  <Input
                    testID="approval-user-input"
                    value={store.approvalInput()}
                    onChange={(event) => store.approvalInput.set(event.value)}
                    onSubmit={() =>
                      store.resolveApproval({ kind: "user_input", text: store.approvalInput() })
                    }
                    style={styles.input}
                  />
                  <Button
                    testID="approval-user-input-submit"
                    onPress={() =>
                      store.resolveApproval({ kind: "user_input", text: store.approvalInput() })
                    }
                    style={styles.primaryButton}
                    disabledStyle={styles.disabledStyle}
                  >
                    <Text style={styles.primaryButtonText}>{t("console.approvalSubmitInput")}</Text>
                  </Button>
                </View>
              )}
            </If>
            <Button
              testID="approval-cancel"
              onPress={() => store.resolveApproval({ kind: "cancel" })}
              style={styles.button}
              disabledStyle={styles.disabledStyle}
            >
              <Text style={styles.buttonText}>{t("console.approvalCancel")}</Text>
            </Button>
          </View>
        )}
      </If>

      <If when={store.resumeToken() !== null || store.resumePrefill() !== null}>
        {() => (
          <View testID="resume-panel" style={styles.infoBox}>
            <If when={store.resumeToken()}>
              {(token) => (
                <>
                  <Text testID="resume-token" style={styles.mono}>
                    {token()}
                  </Text>
                  <View style={styles.row}>
                    <Button
                      testID="resume-copy"
                      onPress={() => {
                        void Clipboard.writeText(token()).catch(() => undefined);
                      }}
                      style={styles.button}
                      disabledStyle={styles.disabledStyle}
                    >
                      <Text style={styles.buttonText}>{t("console.copyResumeToken")}</Text>
                    </Button>
                    <Button
                      testID="resume-button"
                      onPress={() => store.applyResume()}
                      style={styles.primaryButton}
                      disabledStyle={styles.disabledStyle}
                    >
                      <Text style={styles.primaryButtonText}>{t("console.resume")}</Text>
                    </Button>
                  </View>
                </>
              )}
            </If>
            <If when={store.resumePrefill()}>
              {(prefill) => (
                <>
                  <Text testID="resume-prefill" style={styles.body}>
                    {t("console.resumePrefill", { token: prefill() })}
                  </Text>
                  <Button
                    testID="resume-clear"
                    onPress={() => store.clearResume()}
                    style={styles.button}
                    disabledStyle={styles.disabledStyle}
                  >
                    <Text style={styles.buttonText}>{t("console.resumeClear")}</Text>
                  </Button>
                </>
              )}
            </If>
          </View>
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
      <If when={store.profile() === "agentic"}>
        {() => (
          <>
            <Text style={styles.label}>{t("console.sandboxPolicy")}</Text>
            <View testID="sandbox-policy" style={styles.row}>
              <ToggleButton
                testID="sandbox-policy-host_default"
                label="host_default"
                selected={store.sandboxPolicy() === "host_default"}
                disabled={contractControlsDisabled() || store.consoleBinding()?.supportsSandboxPolicy !== true}
                onPress={() => store.sandboxPolicy.set("host_default")}
              />
              <ToggleButton
                testID="sandbox-policy-read_only"
                label="read_only"
                selected={store.sandboxPolicy() === "read_only"}
                disabled={contractControlsDisabled() || store.consoleBinding()?.supportsSandboxPolicy !== true}
                onPress={() => store.sandboxPolicy.set("read_only")}
              />
              <ToggleButton
                testID="sandbox-policy-workspace_write"
                label="workspace_write"
                selected={store.sandboxPolicy() === "workspace_write"}
                disabled={contractControlsDisabled() || store.consoleBinding()?.supportsSandboxPolicy !== true}
                onPress={() => store.sandboxPolicy.set("workspace_write")}
              />
              <ToggleButton
                testID="sandbox-policy-full_access"
                label="full_access"
                selected={store.sandboxPolicy() === "full_access"}
                disabled={contractControlsDisabled() || store.consoleBinding()?.supportsSandboxPolicy !== true}
                onPress={() => store.sandboxPolicy.set("full_access")}
              />
              <ToggleButton
                testID="sandbox-policy-clear"
                label={() => t("console.sandboxOmit")}
                selected={store.sandboxPolicy() === null}
                disabled={contractControlsDisabled() || store.consoleBinding()?.supportsSandboxPolicy !== true}
                onPress={() => store.sandboxPolicy.set(null)}
              />
            </View>
            <Text style={styles.label}>{t("console.instructions")}</Text>
            <Input
              testID="instructions"
              value={store.instructions()}
              onChange={(event) => store.instructions.set(event.value)}
              readonly={contractControlsDisabled() || store.consoleBinding()?.supportsInstructions !== true}
              disabled={contractControlsDisabled() || store.consoleBinding()?.supportsInstructions !== true}
              style={[styles.input, (contractControlsDisabled() || store.consoleBinding()?.supportsInstructions !== true) && styles.readOnlyInput]}
              disabledStyle={styles.disabledInput}
            />
            <Text style={styles.label}>{t("console.maxTurns")}</Text>
            <Input
              testID="max-turns"
              keyboardType="numeric"
              value={store.maxTurns()}
              onChange={(event) => store.maxTurns.set(event.value)}
              placeholder={t("console.maxTurnsPlaceholder")}
              readonly={contractControlsDisabled() || store.consoleBinding()?.supportsMaxTurns !== true}
              disabled={contractControlsDisabled() || store.consoleBinding()?.supportsMaxTurns !== true}
              style={[styles.input, (contractControlsDisabled() || store.consoleBinding()?.supportsMaxTurns !== true) && styles.readOnlyInput]}
              disabledStyle={styles.disabledInput}
            />
            <Text style={styles.label}>{t("console.approvalTimeout")}</Text>
            <Input
              testID="approval-timeout-ms"
              keyboardType="numeric"
              value={store.approvalTimeoutMs()}
              onChange={(event) => store.approvalTimeoutMs.set(event.value)}
              placeholder={t("console.approvalTimeoutPlaceholder")}
              readonly={contractControlsDisabled() || store.consoleBinding()?.supportsInteractiveApproval !== true}
              disabled={contractControlsDisabled() || store.consoleBinding()?.supportsInteractiveApproval !== true}
              style={[styles.input, (contractControlsDisabled() || store.consoleBinding()?.supportsInteractiveApproval !== true) && styles.readOnlyInput]}
              disabledStyle={styles.disabledInput}
            />

            <Text style={styles.label}>{t("console.attachments")}</Text>
            <If when={store.consoleBinding()?.supportsMultimodal !== true}>
              {() => <Text testID="multimodal-unsupported-note" style={styles.muted}>{t("console.multimodalUnsupported")}</Text>}
            </If>
            <View testID="attachment-composer" style={styles.entryRow}>
              <View testID="attachment-kind" style={styles.row}>
                <ToggleButton
                  testID="attachment-kind-text"
                  label="text"
                  selected={store.attachmentKind() === "text"}
                  disabled={consoleDisabled() || store.consoleBinding()?.supportsMultimodal !== true}
                  onPress={() => store.attachmentKind.set("text")}
                />
                <ToggleButton
                  testID="attachment-kind-image_base64"
                  label="image_base64"
                  selected={store.attachmentKind() === "image_base64"}
                  disabled={consoleDisabled() || store.consoleBinding()?.supportsMultimodal !== true}
                  onPress={() => store.attachmentKind.set("image_base64")}
                />
                <ToggleButton
                  testID="attachment-kind-image_path"
                  label="image_path"
                  selected={store.attachmentKind() === "image_path"}
                  disabled={consoleDisabled() || store.consoleBinding()?.supportsMultimodal !== true}
                  onPress={() => store.attachmentKind.set("image_path")}
                />
                <ToggleButton
                  testID="attachment-kind-file_ref"
                  label="file_ref"
                  selected={store.attachmentKind() === "file_ref"}
                  disabled={consoleDisabled() || store.consoleBinding()?.supportsMultimodal !== true}
                  onPress={() => store.attachmentKind.set("file_ref")}
                />
              </View>
              <If when={store.attachmentKind() === "text"}>
                {() => (
                  <Input
                    testID="attachment-text"
                    value={store.attachmentText()}
                    onChange={(event) => store.attachmentText.set(event.value)}
                    placeholder={t("console.attachmentTextPlaceholder")}
                    style={styles.input}
                  />
                )}
              </If>
              <If when={store.attachmentKind() === "image_base64"}>
                {() => (
                  <>
                    <Input
                      testID="attachment-media-type"
                      value={store.attachmentMediaType()}
                      onChange={(event) => store.attachmentMediaType.set(event.value)}
                      placeholder="image/png"
                      style={styles.input}
                    />
                    <Input
                      testID="attachment-data"
                      value={store.attachmentData()}
                      onChange={(event) => store.attachmentData.set(event.value)}
                      placeholder="base64"
                      style={styles.input}
                    />
                  </>
                )}
              </If>
              <If
                when={
                  store.attachmentKind() === "image_path" || store.attachmentKind() === "file_ref"
                }
              >
                {() => (
                  <Input
                    testID="attachment-path"
                    value={store.attachmentPath()}
                    onChange={(event) => store.attachmentPath.set(event.value)}
                    placeholder={t("console.attachmentPathPlaceholder")}
                    style={styles.input}
                  />
                )}
              </If>
              <If when={store.attachmentKind() === "file_ref"}>
                {() => (
                  <Input
                    testID="attachment-mime-type"
                    value={store.attachmentMimeType()}
                    onChange={(event) => store.attachmentMimeType.set(event.value)}
                    placeholder={t("console.attachmentMimeTypePlaceholder")}
                    style={styles.input}
                  />
                )}
              </If>
              <Button
                testID="attachment-add"
                onPress={() => store.addAttachment()}
                disabled={consoleDisabled() || store.consoleBinding()?.supportsMultimodal !== true}
                style={styles.button}
                disabledStyle={styles.disabledStyle}
              >
                <Text style={styles.buttonText}>{t("console.attachmentAdd")}</Text>
              </Button>
              <View testID="attachment-list" style={styles.entryRow}>
                <Each of={store.attachments()} key="index">
                  {(block, index) => (
                    <View testID={`attachment-row-${String(index())}`} style={styles.runtimeRow}>
                      <View style={styles.field}>
                        <Text style={styles.muted}>{block().type}</Text>
                        <Text
                          testID={`attachment-summary-${String(index())}`}
                          style={styles.body}
                        >
                          {attachmentSummary(block())}
                        </Text>
                      </View>
                      <Button
                        testID={`attachment-remove-${String(index())}`}
                        onPress={() => store.removeAttachment(index())}
                        style={styles.button}
                        disabledStyle={styles.disabledStyle}
                      >
                        <Text style={styles.buttonText}>{t("console.attachmentRemove")}</Text>
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </View>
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
          disabled={consoleDisabled() || !store.sending() || store.cancelling() || store.closing()}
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

      <If when={store.consoleBinding()?.supportsSteering !== true}>
        {() => <Text testID="steering-unsupported-note" style={styles.muted}>{t("console.steeringUnsupported")}</Text>}
      </If>
      <View style={styles.row}>
        <Input
          testID="steer-input"
          value={store.steerText()}
          onChange={(event) => store.steerText.set(event.value)}
          onSubmit={() => void store.steer()}
          placeholder={t("console.steerPlaceholder")}
          readonly={steerDisabled()}
          disabled={steerDisabled()}
          style={[styles.input, steerDisabled() && styles.readOnlyInput]}
          disabledStyle={styles.disabledInput}
        />
        <Button
          testID="steer-send"
          onPress={() => void store.steer()}
          disabled={steerDisabled()}
          style={styles.button}
          disabledStyle={styles.disabledStyle}
        >
          <Text style={styles.buttonText}>{t("console.steer")}</Text>
        </Button>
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
            key={(frame) => {
              let id = frameKeyIds.get(frame);
              if (id === undefined) {
                nextFrameKeyId += 1;
                id = nextFrameKeyId;
                frameKeyIds.set(frame, id);
              }
              return `${String(frame.seq)}-${frame.kind}-${String(id)}`;
            }}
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
                <If
                  when={
                    frame().kind === "tool_call_update"
                      ? (frame() as Extract<FrameView, { kind: "tool_call_update" }>)
                      : null
                  }
                >
                  {(update) => (
                    <View testID="tool-update-structured" style={styles.entryRow}>
                      <If when={update().status != null}>
                        {() => (
                          <Text testID="tool-update-status" style={styles.muted}>
                            {t("console.toolStatus", { value: update().status ?? "" })}
                          </Text>
                        )}
                      </If>
                      <If when={update().isError != null}>
                        {() => (
                          <Text testID="tool-update-is-error" style={styles.muted}>
                            {t("console.toolIsError", { value: String(update().isError) })}
                          </Text>
                        )}
                      </If>
                      <If when={update().exitCode != null}>
                        {() => (
                          <Text testID="tool-update-exit-code" style={styles.muted}>
                            {t("console.toolExitCode", { value: update().exitCode ?? 0 })}
                          </Text>
                        )}
                      </If>
                      <If when={update().diff != null}>
                        {() => (
                          <Text testID="tool-update-diff" style={styles.mono}>
                            {t("console.toolDiff", { diff: update().diff ?? "" })}
                          </Text>
                        )}
                      </If>
                    </View>
                  )}
                </If>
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
            <If when={result().usage}>
              {(usage) => (
                <View testID="outcome-usage-details" style={styles.entryRow}>
                  <If when={usage().cacheReadTokens != null}>
                    {() => (
                      <Text testID="usage-cache-read" style={styles.body}>
                        {t("console.usageCacheRead", { value: usage().cacheReadTokens ?? 0 })}
                      </Text>
                    )}
                  </If>
                  <If when={usage().cacheWriteTokens != null}>
                    {() => (
                      <Text testID="usage-cache-write" style={styles.body}>
                        {t("console.usageCacheWrite", { value: usage().cacheWriteTokens ?? 0 })}
                      </Text>
                    )}
                  </If>
                  <If when={usage().reasoningTokens != null}>
                    {() => (
                      <Text testID="usage-reasoning" style={styles.body}>
                        {t("console.usageReasoning", { value: usage().reasoningTokens ?? 0 })}
                      </Text>
                    )}
                  </If>
                  <If when={usage().costUsd != null}>
                    {() => (
                      <Text testID="usage-cost" style={styles.body}>
                        {t("console.usageCost", { value: String(usage().costUsd) })}
                      </Text>
                    )}
                  </If>
                  <If when={usage().contextWindowUsed != null}>
                    {() => (
                      <Text testID="usage-context-used" style={styles.body}>
                        {t("console.usageContextUsed", { value: usage().contextWindowUsed ?? 0 })}
                      </Text>
                    )}
                  </If>
                  <If when={usage().contextWindowSize != null}>
                    {() => (
                      <Text testID="usage-context-size" style={styles.body}>
                        {t("console.usageContextSize", { value: usage().contextWindowSize ?? 0 })}
                      </Text>
                    )}
                  </If>
                </View>
              )}
            </If>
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
