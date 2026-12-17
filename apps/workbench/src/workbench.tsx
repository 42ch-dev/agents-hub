import { AgentsHub } from "agents-hub";
import type {
  AdaptationView,
  CapabilityView,
  ContractView,
  DestinationView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ModelView,
  ProbeView,
  ReclaimProofView,
  RefusalView,
  RuntimeView,
  Session,
  TurnOutcomeView,
  TurnRequestView,
} from "agents-hub";
import { Scroll, Text, View, effect, signal } from "nsh";
import { Button, Input, Tooltip } from "nsh/base";
import type { InputStyle, TextStyle, ViewStyle } from "nsh";
import type { JSX } from "nsh/jsx-runtime";

type ExecutionMode = "real" | "loopback";
type Profile = "agentic" | "pure_reasoning";
type PolicyChoice = "none" | "allowOnce" | "denyAll";
type BucketName = "runtimes" | "detected" | "notInstalled" | "untrusted" | "probeFailed";

type SessionInfo = {
  entry: string;
  handle: string;
  profile: Profile;
  policy: PolicyChoice;
};

type Selection = {
  entry: string;
  spelling: string;
  handle: string | null;
};

const COLORS = {
  background: "#f5f5f7",
  panel: "#ffffff",
  border: "#d2d2d7",
  hairline: "#e5e5ea",
  text: "#1d1d1f",
  muted: "#6e6e73",
  accent: "#007aff",
  accentSoft: "#e8f0fe",
  green: "#1f8f4e",
  greenSoft: "#e7f6ed",
  red: "#c62828",
  redSoft: "#fdecec",
  neutralSoft: "#f2f2f7",
};

const styles = {
  root: {
    flex: 1,
    flexDirection: "row",
    backgroundColor: COLORS.background,
  } satisfies ViewStyle,
  sidebar: {
    width: 360,
    backgroundColor: COLORS.background,
    borderRightWidth: 1,
    borderColor: COLORS.border,
    padding: 14,
    gap: 10,
  } satisfies ViewStyle,
  main: {
    flex: 1,
    backgroundColor: COLORS.panel,
  } satisfies ViewStyle,
  mainContent: {
    padding: 14,
    gap: 10,
  } satisfies ViewStyle,
  headerRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
  } satisfies ViewStyle,
  title: {
    fontSize: 18,
    fontWeight: "bold",
    color: COLORS.text,
  } satisfies TextStyle,
  subtitle: {
    fontSize: 11,
    color: COLORS.muted,
  } satisfies TextStyle,
  sectionTitle: {
    fontSize: 13,
    fontWeight: "bold",
    color: COLORS.text,
  } satisfies TextStyle,
  label: {
    fontSize: 11,
    fontWeight: "bold",
    color: COLORS.muted,
  } satisfies TextStyle,
  body: {
    fontSize: 12,
    color: COLORS.text,
  } satisfies TextStyle,
  muted: {
    fontSize: 11,
    color: COLORS.muted,
  } satisfies TextStyle,
  mono: {
    fontSize: 11,
    color: COLORS.text,
    fontFamily: "Menlo",
  } satisfies TextStyle,
  card: {
    backgroundColor: COLORS.panel,
    borderWidth: 1,
    borderColor: COLORS.hairline,
    borderRadius: 10,
    padding: 12,
    gap: 8,
  } satisfies ViewStyle,
  sidebarCard: {
    backgroundColor: COLORS.panel,
    borderWidth: 1,
    borderColor: COLORS.hairline,
    borderRadius: 8,
    padding: 10,
    gap: 6,
  } satisfies ViewStyle,
  row: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  } satisfies ViewStyle,
  wrapRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 6,
  } satisfies ViewStyle,
  legendRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  } satisfies ViewStyle,
  legendItem: {
    flexDirection: "row",
    alignItems: "center",
    gap: 3,
  } satisfies ViewStyle,
  hintBadge: {
    width: 13,
    height: 13,
    borderRadius: 7,
    backgroundColor: COLORS.neutralSoft,
    borderWidth: 1,
    borderColor: COLORS.border,
    alignItems: "center",
    justifyContent: "center",
  } satisfies ViewStyle,
  hintText: {
    fontSize: 9,
    fontWeight: "bold",
    color: COLORS.muted,
  } satisfies TextStyle,
  tooltip: {
    maxWidth: 360,
    backgroundColor: COLORS.panel,
    borderWidth: 1,
    borderColor: COLORS.border,
    borderRadius: 8,
    paddingHorizontal: 10,
    paddingVertical: 8,
  } satisfies ViewStyle,
  tooltipContent: {
    gap: 4,
    maxWidth: 340,
  } satisfies ViewStyle,
  tooltipTitle: {
    fontSize: 11,
    fontWeight: "bold",
    color: COLORS.text,
  } satisfies TextStyle,
  tooltipText: {
    fontSize: 11,
    color: COLORS.text,
  } satisfies TextStyle,
  spacer: {
    flex: 1,
  } satisfies ViewStyle,
  button: {
    backgroundColor: COLORS.neutralSoft,
    borderWidth: 1,
    borderColor: COLORS.border,
    borderRadius: 6,
    paddingHorizontal: 10,
    paddingVertical: 6,
  } satisfies ViewStyle,
  buttonSelected: {
    backgroundColor: COLORS.accentSoft,
    borderColor: COLORS.accent,
  } satisfies ViewStyle,
  buttonText: {
    fontSize: 12,
    color: COLORS.text,
  } satisfies TextStyle,
  buttonTextSelected: {
    color: COLORS.accent,
    fontWeight: "bold",
  } satisfies TextStyle,
  primaryButton: {
    backgroundColor: COLORS.accent,
    borderColor: COLORS.accent,
    borderRadius: 6,
    paddingHorizontal: 12,
    paddingVertical: 7,
  } satisfies ViewStyle,
  primaryButtonText: {
    fontSize: 12,
    fontWeight: "bold",
    color: "#ffffff",
  } satisfies TextStyle,
  dangerButton: {
    backgroundColor: COLORS.redSoft,
    borderColor: COLORS.red,
    borderRadius: 6,
    paddingHorizontal: 10,
    paddingVertical: 6,
  } satisfies ViewStyle,
  dangerButtonText: {
    fontSize: 12,
    fontWeight: "bold",
    color: COLORS.red,
  } satisfies TextStyle,
  disabledStyle: {
    opacity: 0.4,
  } satisfies ViewStyle,
  runtimeRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    backgroundColor: COLORS.neutralSoft,
    borderWidth: 1,
    borderColor: COLORS.hairline,
    borderRadius: 6,
    paddingHorizontal: 8,
    paddingVertical: 6,
  } satisfies ViewStyle,
  runtimeRowSelected: {
    backgroundColor: COLORS.accentSoft,
    borderColor: COLORS.accent,
  } satisfies ViewStyle,
  pill: {
    borderRadius: 999,
    paddingHorizontal: 8,
    paddingVertical: 3,
    borderWidth: 1,
  } satisfies ViewStyle,
  pillOn: {
    backgroundColor: COLORS.greenSoft,
    borderColor: COLORS.green,
  } satisfies ViewStyle,
  pillOff: {
    backgroundColor: COLORS.redSoft,
    borderColor: COLORS.red,
  } satisfies ViewStyle,
  pillTextOn: {
    fontSize: 11,
    color: COLORS.green,
    fontWeight: "bold",
  } satisfies TextStyle,
  pillTextOff: {
    fontSize: 11,
    color: COLORS.red,
    fontWeight: "bold",
  } satisfies TextStyle,
  badge: {
    borderRadius: 999,
    paddingHorizontal: 7,
    paddingVertical: 2,
    backgroundColor: COLORS.neutralSoft,
    borderWidth: 1,
    borderColor: COLORS.border,
  } satisfies ViewStyle,
  badgeText: {
    fontSize: 10,
    color: COLORS.muted,
    fontWeight: "bold",
  } satisfies TextStyle,
  tag: {
    borderRadius: 999,
    paddingHorizontal: 7,
    paddingVertical: 2,
    borderWidth: 1,
  } satisfies ViewStyle,
  tagGood: {
    backgroundColor: COLORS.greenSoft,
    borderColor: COLORS.green,
  } satisfies ViewStyle,
  tagWarn: {
    backgroundColor: "#fff8e6",
    borderColor: "#e0b252",
  } satisfies ViewStyle,
  tagBad: {
    backgroundColor: COLORS.redSoft,
    borderColor: COLORS.red,
  } satisfies ViewStyle,
  tagText: {
    fontSize: 10,
    fontWeight: "bold",
  } satisfies TextStyle,
  tagTextGood: {
    color: COLORS.green,
  } satisfies TextStyle,
  tagTextWarn: {
    color: "#7a5300",
  } satisfies TextStyle,
  tagTextBad: {
    color: COLORS.red,
  } satisfies TextStyle,
  entryRow: {
    gap: 2,
  } satisfies ViewStyle,
  infoBox: {
    backgroundColor: COLORS.neutralSoft,
    borderRadius: 6,
    padding: 8,
    gap: 4,
  } satisfies ViewStyle,
  warningBox: {
    backgroundColor: "#fff8e6",
    borderWidth: 1,
    borderColor: "#e0b252",
    borderRadius: 6,
    padding: 8,
    gap: 4,
  } satisfies ViewStyle,
  warningText: {
    fontSize: 11,
    color: "#7a5300",
  } satisfies TextStyle,
  refusalCard: {
    backgroundColor: COLORS.redSoft,
    borderWidth: 1,
    borderColor: COLORS.red,
    borderRadius: 8,
    padding: 10,
    gap: 4,
  } satisfies ViewStyle,
  refusalTitle: {
    fontSize: 11,
    fontWeight: "bold",
    color: COLORS.red,
  } satisfies TextStyle,
  refusalCode: {
    fontSize: 13,
    fontWeight: "bold",
    color: COLORS.red,
    fontFamily: "Menlo",
  } satisfies TextStyle,
  refusalMessage: {
    fontSize: 12,
    color: COLORS.text,
  } satisfies TextStyle,
  input: {
    height: 30,
    paddingHorizontal: 8,
    paddingVertical: 4,
    borderRadius: 6,
    borderWidth: 1,
    borderColor: "#c7c7cc",
    backgroundColor: "#ffffff",
    color: COLORS.text,
    placeholderColor: COLORS.muted,
    fontSize: 12,
  } satisfies InputStyle,
  readOnlyInput: {
    backgroundColor: COLORS.neutralSoft,
  } satisfies InputStyle,
  promptInput: {
    height: 64,
    paddingHorizontal: 8,
    paddingVertical: 6,
    borderRadius: 6,
    borderWidth: 1,
    borderColor: "#c7c7cc",
    backgroundColor: "#ffffff",
    color: COLORS.text,
    placeholderColor: COLORS.muted,
    fontSize: 12,
  } satisfies InputStyle,
  field: {
    flex: 1,
    gap: 3,
  } satisfies ViewStyle,
  fieldRow: {
    flexDirection: "row",
    gap: 8,
  } satisfies ViewStyle,
  frameRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
    paddingVertical: 4,
    borderBottomWidth: 1,
    borderBottomColor: COLORS.hairline,
  } satisfies ViewStyle,
  frameSeq: {
    fontSize: 11,
    color: COLORS.muted,
    fontFamily: "Menlo",
    width: 34,
  } satisfies TextStyle,
  frameKind: {
    fontSize: 11,
    fontWeight: "bold",
    color: COLORS.accent,
    fontFamily: "Menlo",
    width: 112,
  } satisfies TextStyle,
  frameDetail: {
    fontSize: 11,
    color: COLORS.text,
    fontFamily: "Menlo",
    flex: 1,
  } satisfies TextStyle,
  feedBox: {
    minHeight: 120,
    maxHeight: 260,
    backgroundColor: "#fafafa",
    borderWidth: 1,
    borderColor: COLORS.hairline,
    borderRadius: 8,
    paddingHorizontal: 10,
    paddingVertical: 6,
  } satisfies ViewStyle,
  proofRow: {
    flexDirection: "row",
    justifyContent: "space-between",
    gap: 12,
    paddingVertical: 2,
  } satisfies ViewStyle,
  proofKey: {
    fontSize: 11,
    color: COLORS.muted,
    fontFamily: "Menlo",
  } satisfies TextStyle,
  proofValue: {
    fontSize: 11,
    color: COLORS.text,
    fontFamily: "Menlo",
  } satisfies TextStyle,
  successBox: {
    backgroundColor: COLORS.greenSoft,
    borderWidth: 1,
    borderColor: COLORS.green,
    borderRadius: 8,
    padding: 10,
    gap: 4,
  } satisfies ViewStyle,
  successTitle: {
    fontSize: 12,
    fontWeight: "bold",
    color: COLORS.green,
  } satisfies TextStyle,
  selectedBadge: {
    backgroundColor: COLORS.greenSoft,
    borderColor: COLORS.green,
  } satisfies ViewStyle,
  selectedBadgeText: {
    color: COLORS.green,
  } satisfies TextStyle,
  errorBadge: {
    backgroundColor: COLORS.redSoft,
    borderColor: COLORS.red,
  } satisfies ViewStyle,
  errorBadgeText: {
    color: COLORS.red,
  } satisfies TextStyle,
};

function envString(key: string): string {
  const value = process.env[key];
  return typeof value === "string" ? value : "";
}

export function loopbackDefaults(): DestinationView {
  return {
    provider: "loopback",
    modelId: envString("AGENTS_HUB_LOOPBACK_MODEL") || "synthetic-model",
    api: "openai-completions",
    baseUrl: envString("AGENTS_HUB_LOOPBACK_BASE_URL") || "http://127.0.0.1:43117/v1",
  };
}

function fixtureConsent(): DestinationView {
  return {
    provider: "fixture",
    modelId: "fixture-model",
    api: "fixture",
    baseUrl: "https://fixture.invalid",
  };
}

function realDefaults(): DestinationView {
  return {
    provider: "",
    modelId: "",
    api: "",
    baseUrl: "",
  };
}

export const CATALOG_UNSUPPORTED_COPY =
  "Model catalog unavailable for this runtime (UNSUPPORTED). Provider & Model cannot be read; a no-policy session may still be available.";

export const NOT_PROVIDED_DESTINATION = "Not provided / runtime-managed";

export const ZERO_COST_GUARD_COPY =
  "Zero-cost mode only runs fixture-scripted flows and local omp pure_reasoning with a 127.0.0.1/localhost loopback destination. Switch to Real (default) for real agentic sessions.";

export function destinationDisplay(value: string, editable: boolean): string {
  if (!editable && value === "") return NOT_PROVIDED_DESTINATION;
  return value;
}

function isLoopbackUrl(url: string): boolean {
  return /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?(\/|$)/i.test(url.trim());
}

export function zeroCostBlock(
  mode: ExecutionMode,
  entry: string | null,
  profile: Profile,
  consent: DestinationView,
): string | null {
  if (mode !== "loopback") return null;
  if (entry === null) return ZERO_COST_GUARD_COPY;
  if (isFixtureEntry(entry)) return null;
  if (entry === "omp" && profile === "pure_reasoning" && isLoopbackUrl(consent.baseUrl)) {
    return null;
  }
  return ZERO_COST_GUARD_COPY;
}

function catalogDestination(providerId: string, model: ModelView): DestinationView {
  return {
    provider: providerId,
    modelId: model.modelId,
    api: model.api ?? "",
    baseUrl: model.baseUrl ?? "",
  };
}

export function catalogDestinations(
  catalog: ModelCatalogView,
): { provider: string; model: ModelView; destination: DestinationView }[] {
  return catalog.providers.flatMap((provider) =>
    provider.models.map((model) => ({
      provider: provider.id,
      model,
      destination: catalogDestination(provider.id, model),
    })),
  );
}

export function catalogReadonlyCopy(readonlyReason: string | null): string {
  return `Read-only: ${readonlyReason ?? ""}`;
}

function isFixtureEntry(entry: string): boolean {
  return entry.startsWith("fixture-");
}

function allowedRuntimes(mode: ExecutionMode, discovery: DiscoveryView | null): RuntimeView[] {
  if (!discovery) return [];
  if (mode === "real") return discovery.runtimes.filter((runtime) => !isFixtureEntry(runtime.entry));
  const list = discovery.runtimes.filter(
    (runtime) => runtime.entry === "fixture-scripted" || runtime.entry === "omp",
  );
  return [...list].sort((a, b) => {
    if (a.entry === "fixture-scripted" && b.entry !== "fixture-scripted") return -1;
    if (b.entry === "fixture-scripted" && a.entry !== "fixture-scripted") return 1;
    return 0;
  });
}

function handlePrefix(handle: string): string {
  return handle.length > 11 ? `${handle.slice(0, 11)}…` : handle;
}

type AdaptationStatus = "ready" | "partial" | "unadapted" | "detection_only" | "model_server" | "probe_failed";
type AdaptationTone = "good" | "warn" | "bad";
export type AdaptationControls = { probe: boolean; session: boolean; policyCallbacks: boolean };

const ADAPTATION_ORDER: AdaptationStatus[] = [
  "ready",
  "partial",
  "unadapted",
  "detection_only",
  "model_server",
  "probe_failed",
];

const ADAPTATION_META: Record<AdaptationStatus, { label: string; tone: AdaptationTone }> = {
  ready: { label: "Ready", tone: "good" },
  partial: { label: "Partial", tone: "warn" },
  unadapted: { label: "Unadapted", tone: "bad" },
  detection_only: { label: "Detection-only", tone: "bad" },
  model_server: { label: "Model server", tone: "warn" },
  probe_failed: { label: "Probe failed", tone: "bad" },
};

function normalizeAdaptationStatus(status: string | null | undefined): AdaptationStatus | null {
  if (!status) return null;
  return status in ADAPTATION_META ? (status as AdaptationStatus) : "unadapted";
}

export function adaptationCopy(status: string, reason: string): string {
  switch (normalizeAdaptationStatus(status)) {
    case "ready":
      return "Fully adapted: every declared capability is available, including JS permission callbacks.";
    case "partial":
      return "No-policy agentic turns are available. nsh-core 0.10 cannot route JS permission callbacks on real drivers; sessions run with DenyAll.";
    case "unadapted":
      if (reason === "not_installed") return "Not installed on this host.";
      if (reason === "driver_not_registered") return "No headless driver is registered for this runtime in this build.";
      return "Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.";
    case "detection_only":
      return "Detection-only: the CLI exposes no headless protocol, so no session or model catalog is available.";
    case "model_server":
      return "Model server: this entry serves models and is not an agent runtime.";
    case "probe_failed":
      return reason === "untrusted_file"
        ? "The runtime file failed trust checks."
        : "Probe failed: capabilities are unconfirmed. Probe again.";
    default:
      return "Not yet adapted: this runtime has no headless driver. Sessions and the model catalog are unavailable.";
  }
}

export const ADAPTATION_LEGEND_GROUPS: Record<AdaptationStatus, { reason: string; copy: string }[]> = {
  ready: [{ reason: "none", copy: adaptationCopy("ready", "none") }],
  partial: [
    {
      reason: "js_permission_callbacks_unsupported",
      copy: adaptationCopy("partial", "js_permission_callbacks_unsupported"),
    },
  ],
  unadapted: [
    { reason: "not_installed", copy: adaptationCopy("unadapted", "not_installed") },
    { reason: "driver_not_registered", copy: adaptationCopy("unadapted", "driver_not_registered") },
    { reason: "no_headless_transport", copy: adaptationCopy("unadapted", "no_headless_transport") },
  ],
  detection_only: [
    { reason: "no_headless_transport", copy: adaptationCopy("detection_only", "no_headless_transport") },
  ],
  model_server: [{ reason: "model_server", copy: adaptationCopy("model_server", "model_server") }],
  probe_failed: [
    { reason: "untrusted_file", copy: adaptationCopy("probe_failed", "untrusted_file") },
    { reason: "discovery_probe_failed", copy: adaptationCopy("probe_failed", "discovery_probe_failed") },
  ],
};

function executionModeCopy(mode: ExecutionMode): string {
  return mode === "real"
    ? "Real discovered runtimes only. PureReasoning needs consent; agentic uses the runtime's own policy."
    : "Zero-cost: built-in fixture-scripted plus local omp pure_reasoning with the 127.0.0.1 loopback SSE helper.";
}

function loopbackHelperCopy(): string {
  return `Loopback helper defaults: ${envString("AGENTS_HUB_LOOPBACK_BASE_URL") || "http://127.0.0.1:43117/v1"} · model ${envString("AGENTS_HUB_LOOPBACK_MODEL") || "synthetic-model"} · start with: bun scripts/loopback-server.ts`;
}

function CopyTooltip(props: { title: string; lines: string[] }) {
  return (
    <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
      <View style={styles.tooltipContent}>
        <Text style={styles.tooltipTitle}>{props.title}</Text>
        <Each of={props.lines} key={(line) => line}>
          {(line) => <Text style={styles.tooltipText}>{line()}</Text>}
        </Each>
      </View>
    </Tooltip>
  );
}

function HintBadge(props: { testID: string; title: string; lines: string[] }) {
  return (
    <View
      testID={props.testID}
      style={styles.legendItem}
      tooltip={<CopyTooltip title={props.title} lines={props.lines} />}
    >
      <View style={styles.hintBadge}>
        <Text style={styles.hintText}>!</Text>
      </View>
    </View>
  );
}

export function adaptationControls(status: string | null): AdaptationControls {
  const normalized = normalizeAdaptationStatus(status);
  if (normalized === "ready") return { probe: true, session: true, policyCallbacks: true };
  if (normalized === "partial") return { probe: true, session: true, policyCallbacks: false };
  if (normalized === "probe_failed") return { probe: true, session: false, policyCallbacks: false };
  return { probe: false, session: false, policyCallbacks: false };
}

export function resolveSpelling(discovery: DiscoveryView | null, spelling: string): string {
  return discovery?.spellings?.find((row) => row.spelling === spelling)?.entry ?? spelling;
}

export function adaptationFor(discovery: DiscoveryView | null, spelling: string): AdaptationView | null {
  const entry = resolveSpelling(discovery, spelling);
  return discovery?.adaptations.find((item) => item.entry === entry) ?? null;
}

export type BucketRow = {
  spelling: string;
  entry: string;
  adaptation: AdaptationView | null;
};

export function bucketRows(
  discovery: DiscoveryView | null,
  bucket: "detected" | "notInstalled" | "untrusted" | "probeFailed",
): BucketRow[] {
  if (!discovery) return [];
  return discovery[bucket].map((spelling) => ({
    spelling,
    entry: resolveSpelling(discovery, spelling),
    adaptation: adaptationFor(discovery, spelling),
  }));
}

export function probeMode(
  status: string | null,
  hasHandle: boolean,
): "probe" | "retry" | "disabled" {
  if (!adaptationControls(status).probe) return "disabled";
  if (hasHandle) return "probe";
  return normalizeAdaptationStatus(status) === "probe_failed" ? "retry" : "disabled";
}

function toRefusal(error: unknown): RefusalView {
  const refusal = AgentsHub.parseRefusal(error);
  if (refusal) return refusal;
  if (error instanceof Error) return { code: "INTERNAL", message: error.message };
  return { code: "INTERNAL", message: String(error) };
}

function frameDetail(frame: FrameView): string {
  switch (frame.kind) {
    case "text":
    case "thought":
      return frame.delta;
    case "tool_call":
      return `${frame.name} ${JSON.stringify(frame.input) ?? String(frame.input)}`;
    case "tool_call_update":
      return `${frame.id} ${frame.output}`;
    case "status":
      return frame.message;
  }
}

type PillSpec = { key: string; label: string; on: boolean; derived?: boolean };

export function capabilityPills(capabilities: CapabilityView): PillSpec[] {
  return [
    {
      key: "pureReasoning",
      label: "pureReasoning",
      on: capabilities.streaming && capabilities.zeroToolSeal && capabilities.destinationAttestation,
      derived: true,
    },
    {
      key: "agentic",
      label: "agentic",
      on: capabilities.streaming && capabilities.cancel,
      derived: true,
    },
    { key: "streaming", label: "streaming", on: capabilities.streaming },
    { key: "cancel", label: "cancel", on: capabilities.cancel },
    { key: "zeroToolSeal", label: "zeroToolSeal", on: capabilities.zeroToolSeal },
    { key: "destinationAttestation", label: "destinationAttestation", on: capabilities.destinationAttestation },
    { key: "permissionPolicy", label: "permissionPolicy", on: capabilities.permissionPolicy },
    { key: "mcpInjection", label: "mcpInjection", on: capabilities.mcpInjection },
    { key: "resume", label: "resume", on: capabilities.resume },
  ];
}

function Pill(props: { spec: PillSpec }) {
  return (
    <View
      testID={`cap-${props.spec.key}`}
      style={[styles.pill, props.spec.on ? styles.pillOn : styles.pillOff]}
    >
      <Text style={props.spec.on ? styles.pillTextOn : styles.pillTextOff}>
        {`${props.spec.label} ${props.spec.on ? "✓" : "✗"}`}
      </Text>
    </View>
  );
}

function Pills(props: { specs: PillSpec[] }) {
  return (
    <View style={styles.wrapRow}>
      <Each of={props.specs} key={(spec) => spec.key}>
        {(spec) => <Pill spec={spec()} />}
      </Each>
    </View>
  );
}

function AdaptationTag(props: { status: string; testID?: string }) {
  const meta = ADAPTATION_META[normalizeAdaptationStatus(props.status) ?? "unadapted"];
  const toneStyle = meta.tone === "good" ? styles.tagGood : meta.tone === "warn" ? styles.tagWarn : styles.tagBad;
  const textTone = meta.tone === "good" ? styles.tagTextGood : meta.tone === "warn" ? styles.tagTextWarn : styles.tagTextBad;
  return (
    <View style={[styles.tag, toneStyle]}>
      <Text testID={props.testID} style={[styles.tagText, textTone]}>{meta.label}</Text>
    </View>
  );
}

function AdaptationLegend() {
  return (
    <View testID="adaptation-legend" style={styles.card}>
      <Text style={styles.sectionTitle}>Adaptation status legend</Text>
      <View style={styles.legendRow}>
        <Each of={ADAPTATION_ORDER} key={(status) => status}>
          {(status) => {
            const current = status();
            const meta = ADAPTATION_META[current];
            const rows = ADAPTATION_LEGEND_GROUPS[current];
            return (
              <View
                testID={`legend-tooltip-${current}`}
                style={styles.legendItem}
                tooltip={
                  <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
                    <View style={styles.tooltipContent}>
                      <Text style={styles.tooltipTitle}>{meta.label}</Text>
                      <Each of={rows} key={(row) => row.reason}>
                        {(row) => (
                          <Text style={styles.tooltipText}>
                            {rows.length > 1 ? `${row().reason}: ${row().copy}` : row().copy}
                          </Text>
                        )}
                      </Each>
                    </View>
                  </Tooltip>
                }
              >
                <AdaptationTag status={current} testID={`legend-tag-${current}`} />
                <View testID={`legend-hint-${current}`} style={styles.hintBadge}>
                  <Text style={styles.hintText}>!</Text>
                </View>
              </View>
            );
          }}
        </Each>
      </View>
    </View>
  );
}

function AdaptationEntryRow(props: {
  bucket: BucketName;
  row: BucketRow;
  selected: boolean;
  disabled: boolean;
  onPress: () => void;
}) {
  return (
    <Button
      testID={`bucket-row-${props.bucket}-${props.row.spelling}`}
      onPress={props.onPress}
      disabled={props.disabled}
      selected={props.selected}
      style={[styles.runtimeRow, props.selected && styles.runtimeRowSelected]}
      disabledStyle={styles.disabledStyle}
    >
      <Text style={styles.body}>{props.row.spelling}</Text>
      <If when={props.row.adaptation}>
        {(adaptation) => (
          <View
            testID={`adaptation-tooltip-${props.row.spelling}`}
            style={styles.legendItem}
            tooltip={
              <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
                <View style={styles.tooltipContent}>
                  <Text style={styles.tooltipTitle}>{props.row.spelling}</Text>
                  <Text style={styles.tooltipText}>
                    {adaptationCopy(adaptation().status, adaptation().reason)}
                  </Text>
                </View>
              </Tooltip>
            }
          >
            <AdaptationTag
              status={adaptation().status}
              testID={`adaptation-${props.row.spelling}`}
            />
            <View testID={`adaptation-hint-${props.row.spelling}`} style={styles.hintBadge}>
              <Text style={styles.hintText}>!</Text>
            </View>
          </View>
        )}
      </If>
    </Button>
  );
}

function RefusalCard(props: { title: string; refusal: RefusalView; testID: string }) {
  return (
    <View testID={props.testID} style={styles.refusalCard}>
      <Text style={styles.refusalTitle}>{props.title}</Text>
      <Text testID={`${props.testID}-code`} style={styles.refusalCode}>
        {props.refusal.code}
      </Text>
      <Text style={styles.refusalMessage}>{props.refusal.message}</Text>
    </View>
  );
}

function Bucket(props: { name: BucketName; count: number; children?: JSX.Element }) {
  return (
    <View testID={`bucket-${props.name}`} style={styles.sidebarCard}>
      <View style={styles.row}>
        <Text style={styles.label}>{props.name}</Text>
        <View style={styles.spacer} />
        <Text style={styles.muted}>{String(props.count)}</Text>
      </View>
      {props.children}
    </View>
  );
}

function EmptyBucket() {
  return <Text style={styles.muted}>none</Text>;
}

function ToggleButton(props: {
  testID: string;
  label: string;
  selected: boolean;
  disabled?: boolean;
  tooltip?: JSX.Element;
  onPress: () => void;
}) {
  return (
    <Button
      testID={props.testID}
      onPress={props.onPress}
      disabled={props.disabled}
      selected={props.selected}
      tooltip={props.tooltip}
      style={[styles.button, props.selected && styles.buttonSelected]}
      disabledStyle={styles.disabledStyle}
    >
      <Text style={[styles.buttonText, props.selected && styles.buttonTextSelected]}>{props.label}</Text>
    </Button>
  );
}

function ProofRow(props: { field: string; value: string }) {
  return (
    <View style={styles.proofRow}>
      <Text style={styles.proofKey}>{props.field}</Text>
      <Text testID={`reclaim-${props.field}`} style={styles.proofValue}>
        {props.value}
      </Text>
    </View>
  );
}

function ReclaimCard(props: { proof: ReclaimProofView }) {
  return (
    <View testID="reclaim-proof" style={styles.successBox}>
      <Text style={styles.successTitle}>ReclaimProofView</Text>
      <ProofRow field="reason" value={props.proof.reason} />
      <ProofRow field="class" value={props.proof.class} />
      <ProofRow field="cleanup" value={props.proof.cleanup} />
      <ProofRow field="treeExit" value={props.proof.treeExit} />
      <ProofRow field="survivors" value={String(props.proof.survivors)} />
      <ProofRow field="leaderExit" value={props.proof.leaderExit} />
      <ProofRow field="abort" value={props.proof.abort} />
      <ProofRow field="escalatedToKill" value={String(props.proof.escalatedToKill)} />
    </View>
  );
}

function ProbeResult(props: { probe: ProbeView }) {
  return (
    <View testID="probe-result" style={styles.infoBox}>
      <Text style={styles.sectionTitle}>ProbeView</Text>
      <Text style={styles.body}>{`runtime: ${props.probe.runtime.entry} · ${handlePrefix(props.probe.runtime.handle)}`}</Text>
      <Text style={styles.body}>{`driver: ${props.probe.driver}`}</Text>
      <Text style={styles.body}>{`handshake: ${props.probe.handshakeMs.toFixed(1)} ms`}</Text>
      <Pills specs={capabilityPills(props.probe.negotiated)} />
    </View>
  );
}

export function createStore(openHub?: () => Promise<AgentsHub>) {
  const mode = signal<ExecutionMode>("real");
  const discovery = signal<DiscoveryView | null>(null);
  const discovering = signal(false);
  const discoveryError = signal<RefusalView | null>(null);
  const selection = signal<Selection | null>(null);
  const capabilities = signal<CapabilityView | null>(null);
  const capabilityError = signal<RefusalView | null>(null);
  const probing = signal(false);
  const probe = signal<ProbeView | null>(null);
  const probeRefusal = signal<RefusalView | null>(null);
  const profile = signal<Profile>("agentic");
  const policyChoice = signal<PolicyChoice>("none");
  const consent = signal<DestinationView>(realDefaults());
  const override = signal<DestinationView | null>(null);
  const catalog = signal<ModelCatalogView | null>(null);
  const catalogRefusal = signal<RefusalView | null>(null);
  const catalogLoading = signal(false);
  const customize = signal(false);
  const sessionOpen = signal(false);
  const sessionInfo = signal<SessionInfo | null>(null);
  const opening = signal(false);
  const closing = signal(false);
  const sending = signal(false);
  const cancelling = signal(false);
  const openRefusal = signal<RefusalView | null>(null);
  const turnRefusal = signal<RefusalView | null>(null);
  const closeRefusal = signal<RefusalView | null>(null);
  const outcome = signal<TurnOutcomeView | null>(null);
  const reclaim = signal<ReclaimProofView | null>(null);
  const frames = signal<FrameView[]>([]);
  const prompt = signal('{"ok":true}');

  const setSelection = selection.set;
  const setCapabilities = capabilities.set;
  const setCapabilityError = capabilityError.set;
  const setProbe = probe.set;
  const setProbeRefusal = probeRefusal.set;
  const setProbing = probing.set;
  const setDiscovery = discovery.set;
  const setDiscovering = discovering.set;
  const setDiscoveryError = discoveryError.set;
  const setOpening = opening.set;
  const setOpenRefusal = openRefusal.set;
  const setTurnRefusal = turnRefusal.set;
  const setCloseRefusal = closeRefusal.set;
  const setOutcome = outcome.set;
  const setReclaim = reclaim.set;
  const setFrames = frames.set;
  const setSessionOpen = sessionOpen.set;
  const setSessionInfo = sessionInfo.set;
  const setConsent = consent.set;
  const setOverride = override.set;
  const setCatalog = catalog.set;
  const setCatalogRefusal = catalogRefusal.set;
  const setCatalogLoading = catalogLoading.set;
  const setCustomize = customize.set;
  const setSending = sending.set;
  const setCancelling = cancelling.set;
  const setClosing = closing.set;

  let hub: AgentsHub | null = null;
  let session: Session | null = null;
  let disposed = false;
  let catalogToken = 0;
  let probeToken = 0;

  function effectiveConsent(): DestinationView {
    return override() ?? consent();
  }

  function inputsEditable(): boolean {
    return catalog()?.customizable === true && customize();
  }

  function selected(): Selection | null {
    return selection();
  }

  function selectedRuntime(): RuntimeView | null {
    const current = discovery();
    const handle = selection()?.handle;
    if (!current || !handle) return null;
    return current.runtimes.find((runtime) => runtime.handle === handle) ?? null;
  }

  function resetTarget(nextMode: ExecutionMode) {
    catalogToken += 1;
    probeToken += 1;
    setProbing(false);
    setProbe(null);
    setProbeRefusal(null);
    setCatalog(null);
    setCatalogRefusal(null);
    setCatalogLoading(false);
    setCustomize(false);
    setOverride(null);
    setCapabilities(null);
    setCapabilityError(null);
    setConsent(nextMode === "loopback" ? loopbackDefaults() : realDefaults());
  }

  function selectInspection(spelling: string) {
    if (sessionOpen() || opening()) return;
    const current = discovery();
    const entry = resolveSpelling(current, spelling);
    resetTarget(mode());
    setSelection({ entry, spelling, handle: null });
    if (mode() === "loopback" && entry === "fixture-scripted") setConsent(fixtureConsent());
    if (!adaptationControls(adaptationFor(current, spelling)?.status ?? null).policyCallbacks) {
      policyChoice.set("none");
    }
  }

  function selectRuntime(runtime: RuntimeView | null, nextMode: ExecutionMode) {
    resetTarget(nextMode);
    if (!runtime) {
      setSelection(null);
      return;
    }
    setSelection({ entry: runtime.entry, spelling: runtime.entry, handle: runtime.handle });
    const adaptation = adaptationFor(discovery(), runtime.entry);
    if (!adaptationControls(adaptation?.status ?? null).policyCallbacks) {
      policyChoice.set("none");
    }
    if (nextMode === "loopback" && runtime.entry === "omp") {
      profile.set("pure_reasoning");
      setConsent(loopbackDefaults());
    } else if (nextMode === "loopback" && runtime.entry === "fixture-scripted") {
      setConsent(fixtureConsent());
    }
    if (hub) {
      try {
        setCapabilities(hub.capabilities(runtime));
        setCapabilityError(null);
      } catch (error) {
        setCapabilities(null);
        setCapabilityError(toRefusal(error));
      }
    }
    if (hub) void loadCatalog(runtime, nextMode);
  }

  async function loadCatalog(runtime: RuntimeView, nextMode: ExecutionMode, refresh = false) {
    if (!hub) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    if (!adaptationControls(adaptation?.status ?? null).session) return;
    const token = ++catalogToken;
    setCatalogLoading(true);
    setCatalogRefusal(null);
    setCatalog(null);
    if (refresh) setCustomize(false);
    setOverride(null);
    try {
      const result = await hub.listModels(runtime);
      if (disposed || token !== catalogToken) return;
      setCatalog(result);
      setCustomize(false);
      setOverride(null);
      if (nextMode === "loopback") {
        setConsent(runtime.entry === "fixture-scripted" ? fixtureConsent() : loopbackDefaults());
      } else {
        setConsent(catalogDestinations(result)[0]?.destination ?? realDefaults());
      }
    } catch (error) {
      if (disposed || token !== catalogToken) return;
      setCatalog(null);
      setCatalogRefusal(toRefusal(error));
      setCustomize(false);
      setOverride(null);
      if (nextMode === "loopback" && runtime.entry === "fixture-scripted") {
        setConsent(fixtureConsent());
      } else if (nextMode === "loopback") {
        setConsent(loopbackDefaults());
      } else {
        setConsent(realDefaults());
      }
    } finally {
      if (!disposed && token === catalogToken) setCatalogLoading(false);
    }
  }

  async function refreshCatalog() {
    const runtime = selectedRuntime();
    if (!hub || !runtime || catalogLoading() || sessionOpen() || opening()) return;
    await loadCatalog(runtime, mode(), true);
  }

  function selectCatalogDestination(destination: DestinationView) {
    if (sessionOpen() || opening()) return;
    setConsent(destination);
    setOverride(null);
    setCustomize(false);
  }

  function toggleCustomize() {
    if (catalog()?.customizable !== true || sessionOpen() || opening()) return;
    setCustomize(!customize());
    setOverride(null);
  }

  function editDestination(field: keyof DestinationView, value: string) {
    if (!inputsEditable()) return;
    setOverride({ ...effectiveConsent(), [field]: value });
  }

  function chooseMode(next: ExecutionMode) {
    if (sessionOpen() || opening()) return;
    mode.set(next);
    const list = allowedRuntimes(next, discovery());
    const current = selectedRuntime();
    const nextRuntime =
      current && list.some((runtime) => runtime.handle === current.handle)
        ? current
        : (list[0] ?? null);
    selectRuntime(nextRuntime, next);
  }

  async function discover() {
    if (disposed) return;
    if (!hub) {
      try {
        hub = await (openHub ?? (() => AgentsHub.open()))();
      } catch (error) {
        setDiscoveryError(toRefusal(error));
        return;
      }
    }
    setDiscovering(true);
    setDiscoveryError(null);
    try {
      const result = await hub.discover();
      if (disposed) return;
      setDiscovery(result);
      const list = allowedRuntimes(mode(), result);
      const currentSelection = selection();
      if (currentSelection && !currentSelection.handle) {
        const spelling = currentSelection.spelling;
        const stillInBucket = (
          ["detected", "notInstalled", "untrusted", "probeFailed"] as const
        ).some((bucket) => result[bucket].includes(spelling));
        if (stillInBucket) {
          selectInspection(spelling);
          return;
        }
        const mapped = resolveSpelling(result, spelling);
        const promoted = list.find((runtime) => runtime.entry === mapped) ?? list[0] ?? null;
        selectRuntime(promoted, mode());
        return;
      }
      const currentHandle = currentSelection?.handle ?? null;
      const nextRuntime =
        list.find((runtime) => runtime.handle === currentHandle) ?? list[0] ?? null;
      selectRuntime(nextRuntime, mode());
    } catch (error) {
      if (!disposed) setDiscoveryError(toRefusal(error));
    } finally {
      if (!disposed) setDiscovering(false);
    }
  }

  async function runProbe() {
    if (probing() || discovering()) return;
    const active = selection();
    const runtime = selectedRuntime();
    const modeForInspection =
      active && !runtime ? probeMode(adaptationFor(discovery(), active.spelling)?.status ?? null, false) : "disabled";
    if (!runtime) {
      if (modeForInspection === "retry") await discover();
      return;
    }
    if (!hub || probing()) return;
    const token = ++probeToken;
    setProbing(true);
    setProbe(null);
    setProbeRefusal(null);
    try {
      const result = await hub.probe(runtime);
      if (!disposed && token === probeToken && selectedRuntime()?.handle === runtime.handle) {
        setProbe(result);
      }
    } catch (error) {
      if (!disposed && token === probeToken && selectedRuntime()?.handle === runtime.handle) {
        setProbeRefusal(toRefusal(error));
      }
    } finally {
      if (!disposed && token === probeToken && selectedRuntime()?.handle === runtime.handle) {
        setProbing(false);
      }
    }
  }

  async function openSession() {
    const runtime = selectedRuntime();
    if (!hub || !runtime || sessionOpen() || opening()) return;
    if (!adaptationControls(adaptationFor(discovery(), runtime.entry)?.status ?? null).session) {
      return;
    }
    const blocked = zeroCostBlock(mode(), runtime.entry, profile(), effectiveConsent());
    if (blocked) {
      setOpenRefusal({ code: "UNSUPPORTED", message: blocked });
      return;
    }
    setOpening(true);
    setOpenRefusal(null);
    setTurnRefusal(null);
    setCloseRefusal(null);
    setOutcome(null);
    setReclaim(null);
    setFrames([]);
    const requestedProfile = profile();
    const requestedPolicy = requestedProfile === "agentic" ? policyChoice() : "none";
    const contract: ContractView = { profile: requestedProfile };
    if (requestedPolicy !== "none") {
      const allow = requestedPolicy === "allowOnce";
      contract.policy = () => ({ allow });
    }
    try {
      const opened = await hub.openSession(runtime, contract);
      if (disposed) {
        await opened.close().catch(() => undefined);
        return;
      }
      session = opened;
      setSessionInfo({
        entry: runtime.entry,
        handle: runtime.handle,
        profile: requestedProfile,
        policy: requestedPolicy,
      });
      setSessionOpen(true);
    } catch (error) {
      if (!disposed) setOpenRefusal(toRefusal(error));
    } finally {
      if (!disposed) setOpening(false);
    }
  }

  async function sendPrompt() {
    if (!hub || !session || sending()) return;
    const info = sessionInfo();
    const requestedProfile = info?.profile ?? profile();
    const blocked = zeroCostBlock(
      mode(),
      info?.entry ?? selected()?.entry ?? null,
      requestedProfile,
      effectiveConsent(),
    );
    if (blocked) {
      setTurnRefusal({ code: "UNSUPPORTED", message: blocked });
      return;
    }
    const request: TurnRequestView = { profile: requestedProfile, prompt: prompt() };
    if (requestedProfile === "pure_reasoning") {
      request.consent = effectiveConsent();
      request.outputSchema = { type: "object" };
    }
    setSending(true);
    setCancelling(false);
    setTurnRefusal(null);
    setOutcome(null);
    setFrames([]);
    const activeHub = hub;
    const activeSession = session;
    try {
      const result = await activeSession.turn(request, (frame) => {
        activeHub.ack(frame.seq);
        if (!disposed) frames.update((previous) => [...previous, frame]);
      });
      if (!disposed) setOutcome(result);
    } catch (error) {
      if (!disposed) setTurnRefusal(toRefusal(error));
    } finally {
      if (!disposed) setSending(false);
    }
  }

  async function cancelTurn() {
    if (!session || !sending() || cancelling()) return;
    setCancelling(true);
    try {
      await session.cancel();
    } catch (error) {
      if (!disposed) setTurnRefusal(toRefusal(error));
    } finally {
      if (!disposed) setCancelling(false);
    }
  }

  async function closeSession() {
    if (!session || closing() || sending()) return;
    setClosing(true);
    setCloseRefusal(null);
    setReclaim(null);
    try {
      const proof = await session.close();
      session = null;
      if (!disposed) {
        setReclaim(proof);
        setSessionOpen(false);
        setSessionInfo(null);
      }
    } catch (error) {
      if (!disposed) setCloseRefusal(toRefusal(error));
    } finally {
      if (!disposed) setClosing(false);
    }
  }

  async function start() {
    await discover();
  }

  function dispose() {
    disposed = true;
    const activeSession = session;
    const activeHub = hub;
    session = null;
    hub = null;
    if (activeSession) void activeSession.close().catch(() => undefined);
    if (activeHub) void activeHub.close().catch(() => undefined);
  }

  return {
    mode,
    discovery,
    discovering,
    discoveryError,
    selection,
    capabilities,
    capabilityError,
    probing,
    probe,
    probeRefusal,
    profile,
    policyChoice,
    consent,
    override,
    catalog,
    catalogRefusal,
    catalogLoading,
    customize,
    sessionOpen,
    sessionInfo,
    opening,
    closing,
    sending,
    cancelling,
    openRefusal,
    turnRefusal,
    closeRefusal,
    outcome,
    reclaim,
    frames,
    prompt,
    effectiveConsent,
    inputsEditable,
    selected,
    selectedRuntime,
    selectRuntime,
    selectInspection,
    toggleCustomize,
    editDestination,
    chooseMode,
    discover,
    refreshCatalog,
    selectCatalogDestination,
    runProbe,
    openSession,
    sendPrompt,
    cancelTurn,
    closeSession,
    start,
    dispose,
  };
}

export function App() {
  const store = createStore();
  const selected = () => store.selected();
  const selectedRuntime = () => store.selectedRuntime();
  const currentMode = () => store.mode();

  function selectedAdaptationRow(): AdaptationView | null {
    const current = selected();
    if (!current) return null;
    return adaptationFor(store.discovery(), current.spelling);
  }

  function selectedControls(): AdaptationControls {
    return adaptationControls(selectedAdaptationRow()?.status ?? null);
  }

  function inputsEditable(): boolean {
    return store.inputsEditable();
  }

  function probeState(): "probe" | "retry" | "disabled" {
    return probeMode(selectedAdaptationRow()?.status ?? null, selectedRuntime() !== null);
  }

  function zeroCostProfileLocked(): boolean {
    return currentMode() === "loopback" && selected()?.entry === "omp";
  }

  effect(() => {
    void store.start();
    return () => store.dispose();
  });

  function bucketRowSelected(spelling: string): boolean {
    const current = selected();
    return current !== null && current.handle === null && current.spelling === spelling;
  }

  function policyNote(): string {
    if (store.policyChoice() === "none") return "No JS callback (kernel DenyAll policy).";
    if (currentMode() === "loopback") {
      return store.selectedRuntime()?.entry === "fixture-scripted"
        ? `Fixture callback: ${store.policyChoice()} (agentic permission demo).`
        : `JS policy callback selected: nsh-core 0.10 refuses JS permission callbacks on real drivers (UNSUPPORTED).`;
    }
    return "nsh-core 0.10 refuses JS permission callbacks on real drivers (UNSUPPORTED).";
  }

  function policyBoundaryText(): string {
    return `nsh-core 0.10 refuses JS permission callbacks on real drivers (UNSUPPORTED). No-policy agentic turns still run with DenyAll. ${policyNote()}`;
  }

  function policyTooltipLines(): string[] {
    const adaptation = selectedAdaptationRow();
    return [
      policyBoundaryText(),
      adaptation
        ? adaptationCopy(adaptation.status, adaptation.reason)
        : "Select a runtime to inspect adaptation status.",
    ];
  }

  function policyCallbacksTooltip(): JSX.Element {
    return <CopyTooltip title="Permission policy callbacks unavailable" lines={policyTooltipLines()} />;
  }

  function selectedAdaptationText(): string {
    const adaptation = selectedAdaptationRow();
    return adaptation
      ? adaptationCopy(adaptation.status, adaptation.reason)
      : "Select a runtime to inspect adaptation status.";
  }

  function probeTooltip(): JSX.Element | undefined {
    if (!selected()) {
      return <CopyTooltip title="Probe unavailable" lines={["Select a runtime to inspect before probing."]} />;
    }
    if (probeState() === "disabled") {
      return <CopyTooltip title="Probe unavailable" lines={[selectedAdaptationText()]} />;
    }
    return undefined;
  }

  function catalogRefreshTooltip(): JSX.Element | undefined {
    if (!selected()) {
      return <CopyTooltip title="Refresh unavailable" lines={["Select a runtime to read its model catalog."]} />;
    }
    if (!selectedControls().session || !selectedRuntime()) {
      return <CopyTooltip title="Refresh unavailable" lines={[selectedAdaptationText()]} />;
    }
    return undefined;
  }

  function openSessionTooltip(): JSX.Element | undefined {
    const zeroCost =
      selectedRuntime() !== null
        ? zeroCostBlock(currentMode(), selected()?.entry ?? null, store.profile(), store.effectiveConsent())
        : null;
    if (selected() && zeroCost !== null) {
      return <CopyTooltip title="Open Session unavailable" lines={[zeroCost]} />;
    }
    if (selected() && !selectedControls().session) {
      return <CopyTooltip title="Open Session unavailable" lines={[selectedAdaptationText()]} />;
    }
    if (!selectedRuntime()) {
      return <CopyTooltip title="Open Session unavailable" lines={["Select a runtime before opening a session."]} />;
    }
    return undefined;
  }

  function sessionStatusText(): string {
    if (store.closing()) return "Closing…";
    if (store.sending()) return store.cancelling() ? "Cancelling…" : "Turn active…";
    if (store.sessionOpen()) return "Session open";
    return "No session";
  }

  return (
    <View style={styles.root}>
      <View testID="discovery-panel" style={styles.sidebar}>
        <View style={styles.headerRow}>
          <View>
            <Text style={styles.title}>Discovery</Text>
            <Text style={styles.subtitle}>opaque runtime boundary · auto on launch</Text>
          </View>
          <Button
            testID="refresh-discovery"
            onPress={() => void store.discover()}
            disabled={store.discovering() || store.sessionOpen() || store.opening()}
            style={styles.button}
            disabledStyle={styles.disabledStyle}
          >
            <Text style={styles.buttonText}>{store.discovering() ? "Refreshing…" : "Refresh"}</Text>
          </Button>
        </View>
        <Text testID="discovery-status" style={styles.muted}>
          {store.discovering()
            ? "Discovering runtimes…"
            : store.discovery()
              ? `Discovered ${String(store.discovery()!.runtimes.length)} verified · ${String(store.discovery()!.notInstalled.length)} not installed · ${String(store.discovery()!.untrusted.length)} untrusted · ${String(store.discovery()!.probeFailed.length)} probe failed · ${String(store.discovery()!.detected.length)} detected`
              : "Waiting for discovery"}
        </Text>
        <If when={store.discoveryError()}>
          {(error) => (
            <RefusalCard title="Discovery error" refusal={error()} testID="discovery-error" />
          )}
        </If>
        <Scroll testID="discovery-scroll" style={styles.spacer} contentStyle={{ gap: 8 }}>
          <Bucket name="runtimes" count={store.discovery()?.runtimes.length ?? 0}>
            <If
              when={(store.discovery()?.runtimes.length ?? 0) > 0}
              else={<EmptyBucket />}
            >
              <Each
                of={store.discovery()?.runtimes ?? []}
                key={(runtime) => runtime.handle}
              >
                {(runtime) => {
                  const item = runtime();
                  return (
                    <Button
                      testID={`runtime-${item.entry}`}
                      onPress={() => store.selectRuntime(item, store.mode())}
                      disabled={
                        store.sessionOpen() ||
                        store.opening() ||
                        (store.mode() === "real" && isFixtureEntry(item.entry)) ||
                        (store.mode() === "loopback" &&
                          item.entry !== "fixture-scripted" &&
                          item.entry !== "omp") ||
                        item.entry === "fixture-latency-process"
                      }
                      style={[
                        styles.runtimeRow,
                        selected()?.handle === item.handle && styles.runtimeRowSelected,
                      ]}
                      disabledStyle={styles.disabledStyle}
                    >
                      <View style={styles.field}>
                        <Text style={styles.body}>{item.entry}</Text>
                        <Text style={styles.mono}>{handlePrefix(item.handle)}</Text>
                      </View>
                      <AdaptationTag
                        status={adaptationFor(store.discovery(), item.entry)?.status ?? ""}
                        testID={`adaptation-${item.entry}`}
                      />
                      <View style={styles.badge}>
                        <Text style={styles.badgeText}>
                          {isFixtureEntry(item.entry) ? "fixture" : "real"}
                        </Text>
                      </View>
                    </Button>
                  );
                }}
              </Each>
            </If>
          </Bucket>

          <Bucket name="detected" count={bucketRows(store.discovery(), "detected").length}>
            <If
              when={bucketRows(store.discovery(), "detected").length > 0}
              else={<EmptyBucket />}
            >
              <Each of={bucketRows(store.discovery(), "detected")} key={(row) => row.spelling}>
                {(row) => (
                  <AdaptationEntryRow
                    bucket="detected"
                    row={row()}
                    selected={bucketRowSelected(row().spelling)}
                    disabled={store.sessionOpen() || store.opening()}
                    onPress={() => store.selectInspection(row().spelling)}
                  />
                )}
              </Each>
            </If>
          </Bucket>

          <Bucket name="notInstalled" count={bucketRows(store.discovery(), "notInstalled").length}>
            <If
              when={bucketRows(store.discovery(), "notInstalled").length > 0}
              else={<EmptyBucket />}
            >
              <Each of={bucketRows(store.discovery(), "notInstalled")} key={(row) => row.spelling}>
                {(row) => (
                  <AdaptationEntryRow
                    bucket="notInstalled"
                    row={row()}
                    selected={bucketRowSelected(row().spelling)}
                    disabled={store.sessionOpen() || store.opening()}
                    onPress={() => store.selectInspection(row().spelling)}
                  />
                )}
              </Each>
            </If>
          </Bucket>

          <Bucket name="untrusted" count={bucketRows(store.discovery(), "untrusted").length}>
            <If
              when={bucketRows(store.discovery(), "untrusted").length > 0}
              else={<EmptyBucket />}
            >
              <Each of={bucketRows(store.discovery(), "untrusted")} key={(row) => row.spelling}>
                {(row) => (
                  <AdaptationEntryRow
                    bucket="untrusted"
                    row={row()}
                    selected={bucketRowSelected(row().spelling)}
                    disabled={store.sessionOpen() || store.opening()}
                    onPress={() => store.selectInspection(row().spelling)}
                  />
                )}
              </Each>
            </If>
          </Bucket>

          <Bucket name="probeFailed" count={bucketRows(store.discovery(), "probeFailed").length}>
            <If
              when={bucketRows(store.discovery(), "probeFailed").length > 0}
              else={<EmptyBucket />}
            >
              <Each of={bucketRows(store.discovery(), "probeFailed")} key={(row) => row.spelling}>
                {(row) => (
                  <AdaptationEntryRow
                    bucket="probeFailed"
                    row={row()}
                    selected={bucketRowSelected(row().spelling)}
                    disabled={store.sessionOpen() || store.opening()}
                    onPress={() => store.selectInspection(row().spelling)}
                  />
                )}
              </Each>
            </If>
          </Bucket>
        </Scroll>
      </View>

      <View style={styles.main}>
        <Scroll testID="main-scroll" style={styles.spacer} contentStyle={styles.mainContent}>
          <View style={styles.headerRow}>
            <View>
              <Text style={styles.title}>agents-hub workbench</Text>
              <Text style={styles.subtitle}>
                Native Shell 0.10 · opaque handles · zero PTY/TUI/OSC scraping
              </Text>
            </View>
            <View style={styles.badge}>
              <Text style={styles.badgeText}>desktop acceptance</Text>
            </View>
          </View>

          <AdaptationLegend />

          <View testID="mode-card" style={styles.card}>
            <View style={styles.headerRow}>
              <View style={styles.row}>
                <Text style={styles.sectionTitle}>Execution Mode</Text>
                <HintBadge
                  testID="mode-hint"
                  title="Execution Mode"
                  lines={[executionModeCopy(currentMode()), loopbackHelperCopy()]}
                />
              </View>
              <View style={styles.row}>
                <ToggleButton
                  testID="mode-real"
                  label="Real (default)"
                  selected={currentMode() === "real"}
                  disabled={store.sessionOpen() || store.opening()}
                  onPress={() => store.chooseMode("real")}
                />
                <ToggleButton
                  testID="mode-loopback"
                  label="Loopback / Mock (zero-cost)"
                  selected={currentMode() === "loopback"}
                  disabled={store.sessionOpen() || store.opening()}
                  onPress={() => store.chooseMode("loopback")}
                />
              </View>
            </View>
            <If when={currentMode() === "loopback"}>
              <View style={styles.infoBox}>
                <Text testID="loopback-helper-defaults" style={styles.muted}>
                  {loopbackHelperCopy()}
                </Text>
              </View>
            </If>
            <View style={styles.row}>
              <Text style={styles.label}>Permission policy</Text>
              <HintBadge testID="policy-hint" title="Permission policy" lines={policyTooltipLines()} />
              <ToggleButton
                testID="policy-none"
                label="none"
                selected={store.policyChoice() === "none"}
                disabled={store.sessionOpen() || store.opening()}
                onPress={() => store.policyChoice.set("none")}
              />
              <ToggleButton
                testID="policy-allowOnce"
                label="allowOnce"
                selected={store.policyChoice() === "allowOnce"}
                disabled={store.sessionOpen() || store.opening() || !selectedControls().policyCallbacks}
                tooltip={!selectedControls().policyCallbacks ? policyCallbacksTooltip() : undefined}
                onPress={() => store.policyChoice.set("allowOnce")}
              />
              <ToggleButton
                testID="policy-denyAll"
                label="denyAll"
                selected={store.policyChoice() === "denyAll"}
                disabled={store.sessionOpen() || store.opening() || !selectedControls().policyCallbacks}
                tooltip={!selectedControls().policyCallbacks ? policyCallbacksTooltip() : undefined}
                onPress={() => store.policyChoice.set("denyAll")}
              />
            </View>
            <If when={currentMode() === "loopback"}>
              <View testID="zero-cost-guard" style={styles.warningBox}>
                <Text style={styles.warningText}>{ZERO_COST_GUARD_COPY}</Text>
              </View>
              <Text testID="fixture-plan-note" style={styles.muted}>
                fixture-scripted plans are installed by nsh test via app.fake("agents-hub", "script", [...]); nsh dev leaves the plan unset and shows an INTERNAL refusal. Use real omp + the loopback helper for interactive zero-cost turns.
              </Text>
            </If>
          </View>

          <View testID="catalog-card" style={styles.card}>
            <View style={styles.headerRow}>
              <View>
                <Text style={styles.sectionTitle}>Provider & Model</Text>
                <If when={store.catalog()}>
                  {(current) => (
                    <Text testID="catalog-source" style={styles.muted}>
                      {`source: ${current().source}`}
                    </Text>
                  )}
                </If>
              </View>
              <View style={styles.row}>
                <ToggleButton
                  testID="catalog-customize"
                  label="Customize"
                  selected={store.customize()}
                  disabled={store.catalog()?.customizable !== true || store.sessionOpen() || store.opening()}
                  onPress={() => store.toggleCustomize()}
                />
                <Button
                  testID="catalog-refresh"
                  onPress={() => void store.refreshCatalog()}
                  disabled={
                    !selectedRuntime() ||
                    store.catalogLoading() ||
                    !selectedControls().session ||
                    store.sessionOpen() ||
                    store.opening()
                  }
                  tooltip={catalogRefreshTooltip()}
                  style={styles.button}
                  disabledStyle={styles.disabledStyle}
                >
                  <Text style={styles.buttonText}>
                    {store.catalogLoading() ? "Refreshing…" : "Refresh"}
                  </Text>
                </Button>
              </View>
            </View>
            <View style={styles.fieldRow}>
              <View style={styles.field}>
                <Text style={styles.label}>Provider</Text>
                <Input
                  testID="consent-provider"
                  value={store.effectiveConsent().provider}
                  readonly={!inputsEditable()}
                  onChange={(event) => store.editDestination("provider", event.value)}
                  placeholder="provider"
                  style={[styles.input, !inputsEditable() && styles.readOnlyInput]}
                />
              </View>
              <View style={styles.field}>
                <Text style={styles.label}>Model ID</Text>
                <Input
                  testID="consent-modelId"
                  value={store.effectiveConsent().modelId}
                  readonly={!inputsEditable()}
                  onChange={(event) => store.editDestination("modelId", event.value)}
                  placeholder="model-id"
                  style={[styles.input, !inputsEditable() && styles.readOnlyInput]}
                />
              </View>
            </View>
            <View style={styles.fieldRow}>
              <View style={styles.field}>
                <Text style={styles.label}>API</Text>
                <Input
                  testID="consent-api"
                  value={destinationDisplay(store.effectiveConsent().api, inputsEditable())}
                  readonly={!inputsEditable()}
                  onChange={(event) => store.editDestination("api", event.value)}
                  placeholder={NOT_PROVIDED_DESTINATION}
                  style={[styles.input, !inputsEditable() && styles.readOnlyInput]}
                />
              </View>
              <View style={styles.field}>
                <Text style={styles.label}>Base URL</Text>
                <Input
                  testID="consent-baseUrl"
                  value={destinationDisplay(store.effectiveConsent().baseUrl, inputsEditable())}
                  readonly={!inputsEditable()}
                  onChange={(event) => store.editDestination("baseUrl", event.value)}
                  placeholder={NOT_PROVIDED_DESTINATION}
                  style={[styles.input, !inputsEditable() && styles.readOnlyInput]}
                />
              </View>
            </View>
            <If when={store.catalog()}>
              {(current) => (
                <View style={styles.entryRow}>
                  <Each of={current().providers} key={(provider) => provider.id}>
                    {(provider) => {
                      const item = provider();
                      return (
                        <View style={styles.entryRow}>
                          <Text style={styles.label}>{`provider: ${item.id}`}</Text>
                          <Each of={item.models} key={(model) => model.modelId}>
                            {(model) => {
                              const entry = model();
                              const destination = catalogDestination(item.id, entry);
                              const effective = store.effectiveConsent();
                              const selectedModel =
                                effective.provider === destination.provider &&
                                effective.modelId === destination.modelId &&
                                effective.api === destination.api &&
                                effective.baseUrl === destination.baseUrl;
                              const detail = `${entry.modelId}${entry.api ? ` · ${entry.api}` : ""}${entry.baseUrl ? ` · ${entry.baseUrl}` : ""}`;
                              const loopbackLocalOnly =
                                currentMode() === "loopback" && selected()?.entry !== "fixture-scripted";
                              return (
                                <ToggleButton
                                  testID={`catalog-model-${item.id}-${entry.modelId}`}
                                  label={detail}
                                  selected={selectedModel}
                                  disabled={
                                    store.sessionOpen() ||
                                    store.opening() ||
                                    (loopbackLocalOnly && !isLoopbackUrl(destination.baseUrl))
                                  }
                                  onPress={() => store.selectCatalogDestination(destination)}
                                />
                              );
                            }}
                          </Each>
                        </View>
                      );
                    }}
                  </Each>
                  <If when={!current().customizable}>
                    <Text testID="catalog-readonly" style={styles.muted}>
                      {catalogReadonlyCopy(current().readonlyReason ?? null)}
                    </Text>
                  </If>
                  <If when={current().customizable}>
                    <Text style={styles.muted}>
                      {store.customize()
                        ? "Customize enabled: editing the four destination fields above overrides the catalog entry until Customize is turned off, the selection changes or Refresh runs."
                        : "Customizable catalog: toggle Customize to override Provider, Model ID, API and Base URL."}
                    </Text>
                  </If>
                  <If when={currentMode() === "loopback" && selected()?.entry !== "fixture-scripted"}>
                    <Text testID="loopback-catalog-note" style={styles.muted}>
                      Zero-cost mode keeps local omp on the loopback destination; non-local catalog entries are disabled. Customize accepts only a 127.0.0.1/localhost URL.
                    </Text>
                  </If>
                </View>
              )}
            </If>
            <If when={store.catalogLoading()}>
              <Text style={styles.muted}>Loading model catalog…</Text>
            </If>
            <If when={store.catalogRefusal()}>
              {(refusal) => {
                const current = refusal();
                return current.code === "UNSUPPORTED" ? (
                  <View testID="catalog-unsupported" style={styles.warningBox}>
                    <Text style={styles.warningText}>{CATALOG_UNSUPPORTED_COPY}</Text>
                  </View>
                ) : (
                  <RefusalCard title="Model catalog refused" refusal={current} testID="catalog-refusal" />
                );
              }}
            </If>
            <If when={!selected()}>
              <Text style={styles.muted}>Select a runtime to read its model catalog.</Text>
            </If>
          </View>

          <View testID="inspector-card" style={styles.card}>
            <View style={styles.headerRow}>
              <View>
                <Text style={styles.sectionTitle}>Runtime Inspector</Text>
                <If when={selected()} else={<Text style={styles.muted}>No runtime selected</Text>}>
                  {(current) => (
                    <Text testID="selected-runtime" style={styles.body}>
                      {current().handle
                        ? `${current().entry} · ${handlePrefix(current().handle ?? "")}`
                        : `${current().spelling} · inspection only (no runtime handle)`}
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
                  {store.probing() ? "Probing…" : probeState() === "retry" ? "Retry Probe" : "Probe"}
                </Text>
              </Button>
            </View>
            <If when={selectedAdaptationRow()}>
              <View testID="selected-adaptation-box" style={styles.infoBox}>
                <View style={styles.row}>
                  <Text style={styles.label}>adaptation</Text>
                  <Each
                    of={[selectedAdaptationRow()?.status ?? "unadapted"]}
                    key={(status) => status}
                  >
                    {(status) => <AdaptationTag status={status()} testID="selected-adaptation" />}
                  </Each>
                </View>
                <Text testID="selected-adaptation-copy" style={styles.body}>
                  {adaptationCopy(selectedAdaptationRow()?.status ?? "", selectedAdaptationRow()?.reason ?? "")}
                </Text>
              </View>
            </If>
            <If
              when={store.capabilities()}
              else={
                <Text style={styles.muted}>
                  {selectedRuntime()
                    ? "Select a runtime to inspect capabilities."
                    : "Inspection only: no runtime handle; Probe, Open Session and the catalog follow the adaptation status."}
                </Text>
              }
            >
              {(caps) => <Pills specs={capabilityPills(caps())} />}
            </If>
            <Text style={styles.muted}>
              pureReasoning is derived from streaming && zeroToolSeal && destinationAttestation; agentic from streaming && cancel (permissionPolicy is reported independently).
            </Text>
            <If when={store.capabilityError()}>
              {(error) => (
                <RefusalCard
                  title="Capabilities refused"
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
                <RefusalCard title="Probe refused" refusal={error()} testID="probe-refusal" />
              )}
            </If>
          </View>

          <View testID="console-card" style={styles.card}>
            <View style={styles.headerRow}>
              <View>
                <Text style={styles.sectionTitle}>Interactive Session Console</Text>
                <If when={store.sessionInfo()}>
                  {(info) => (
                    <Text testID="session-open-badge" style={styles.muted}>
                      {`Session open · ${info().entry} · ${info().profile} · policy ${info().policy}`}
                    </Text>
                  )}
                </If>
                <If when={!store.sessionInfo()}>
                  <Text style={styles.muted}>{sessionStatusText()}</Text>
                </If>
              </View>
              <View style={styles.row}>
                <ToggleButton
                  testID="profile-agentic"
                  label="agentic"
                  selected={store.profile() === "agentic"}
                  disabled={store.sessionOpen() || store.opening() || zeroCostProfileLocked()}
                  onPress={() => store.profile.set("agentic")}
                />
                <ToggleButton
                  testID="profile-pure_reasoning"
                  label="pure_reasoning"
                  selected={store.profile() === "pure_reasoning"}
                  disabled={store.sessionOpen() || store.opening()}
                  onPress={() => store.profile.set("pure_reasoning")}
                />
              </View>
            </View>

            <If when={selectedRuntime() !== null && zeroCostBlock(currentMode(), selected()?.entry ?? null, store.profile(), store.effectiveConsent()) !== null}>
              <View testID="zero-cost-session-note" style={styles.warningBox}>
                <Text style={styles.warningText}>
                  {zeroCostBlock(currentMode(), selected()?.entry ?? null, store.profile(), store.effectiveConsent())}
                </Text>
              </View>
            </If>

            <View style={styles.row}>
              <Button
                testID="open-session"
                onPress={() => void store.openSession()}
                disabled={
                  !selectedRuntime() ||
                  store.sessionOpen() ||
                  store.opening() ||
                  !selectedControls().session ||
                  zeroCostBlock(
                    currentMode(),
                    selected()?.entry ?? null,
                    store.profile(),
                    store.effectiveConsent(),
                  ) !== null
                }
                tooltip={openSessionTooltip()}
                style={styles.primaryButton}
                disabledStyle={styles.disabledStyle}
              >
                <Text style={styles.primaryButtonText}>
                  {store.opening() ? "Opening…" : "Open Session"}
                </Text>
              </Button>
              <Button
                testID="close-session"
                onPress={() => void store.closeSession()}
                disabled={!store.sessionOpen() || store.closing() || store.sending()}
                style={styles.button}
                disabledStyle={styles.disabledStyle}
              >
                <Text style={styles.buttonText}>
                  {store.closing() ? "Closing…" : "Close Session"}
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
                <RefusalCard title="Open session refused" refusal={error()} testID="open-refusal" />
              )}
            </If>

            <Text style={styles.label}>Prompt</Text>
            <Input
              testID="prompt-input"
              value={store.prompt()}
              onChange={(event) => store.prompt.set(event.value)}
              multiline
              placeholder='{"ok":true}'
              style={styles.promptInput}
            />
            <View style={styles.row}>
              <Button
                testID="send-button"
                onPress={() => void store.sendPrompt()}
                disabled={
                  !store.sessionOpen() ||
                  store.sending() ||
                  zeroCostBlock(
                    currentMode(),
                    store.sessionInfo()?.entry ?? selected()?.entry ?? null,
                    store.sessionInfo()?.profile ?? store.profile(),
                    store.effectiveConsent(),
                  ) !== null
                }
                style={styles.primaryButton}
                disabledStyle={styles.disabledStyle}
              >
                <Text style={styles.primaryButtonText}>
                  {store.sending() ? "Streaming…" : "Send"}
                </Text>
              </Button>
              <Button
                testID="cancel-button"
                onPress={() => void store.cancelTurn()}
                disabled={!store.sending() || store.cancelling()}
                style={styles.dangerButton}
                disabledStyle={styles.disabledStyle}
              >
                <Text style={styles.dangerButtonText}>
                  {store.cancelling() ? "Cancelling…" : "Cancel"}
                </Text>
              </Button>
              <View style={styles.spacer} />
              <Text testID="frame-count" style={styles.muted}>
                {`${String(store.frames().length)} frame(s)`}
              </Text>
            </View>

            <Text style={styles.label}>Streaming events (hub.ack on each frame)</Text>
            <View testID="event-feed" style={styles.feedBox}>
              <If when={store.frames().length > 0} else={<Text style={styles.muted}>No frames yet.</Text>}>
                <Each of={store.frames()} key={(frame) => `${String(frame.seq)}-${frame.kind}`}>
                  {(frame) => {
                    const item = frame();
                    return (
                      <View testID="frame-row" style={styles.frameRow}>
                        <Text style={styles.frameSeq}>{`#${String(item.seq)}`}</Text>
                        <Text style={styles.frameKind}>{item.kind}</Text>
                        <Text style={styles.frameDetail}>{frameDetail(item)}</Text>
                      </View>
                    );
                  }}
                </Each>
              </If>
            </View>

            <If when={store.turnRefusal()}>
              {(error) => (
                <RefusalCard title="Turn refused" refusal={error()} testID="turn-refusal" />
              )}
            </If>

            <If when={store.outcome()}>
              {(result) => (
                <View testID="turn-outcome" style={styles.infoBox}>
                  <Text style={styles.sectionTitle}>TurnOutcomeView</Text>
                  <Text testID="outcome-reason" style={styles.body}>
                    {`stop.reason: ${result().stop.reason}${result().stop.code ? ` · code: ${result().stop.code}` : ""}`}
                  </Text>
                </View>
              )}
            </If>

            <If when={store.reclaim()}>
              {(proof) => <ReclaimCard proof={proof()} />}
            </If>
            <If when={store.closeRefusal()}>
              {(error) => (
                <RefusalCard title="Close refused" refusal={error()} testID="close-refusal" />
              )}
            </If>
          </View>
        </Scroll>
      </View>
    </View>
  );
}
