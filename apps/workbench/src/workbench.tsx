import { AgentsHub } from "agents-hub";
import type {
  AdaptationView,
  CapabilitySupport,
  CapabilitySupportView,
  CapabilityView,
  ContractView,
  DestinationView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ModelView,
  PermissionMode,
  ProviderView,
  ProbeView,
  ReclaimProofView,
  RefusalCode,
  RefusalView,
  RuntimeView,
  Session,
  TurnOutcomeView,
  TurnRequestView,
} from "agents-hub";
import { Scroll, Text, View, effect, signal } from "nsh";
import { Button, Collapsible, Input, Tooltip } from "nsh/base";
import { setLocale, t } from "nsh/i18n";
import type { InputStyle, TextStyle, ViewStyle } from "nsh";
import type { JSX } from "nsh/jsx-runtime";

type ExecutionMode = "real" | "loopback";
type Profile = "agentic" | "pure_reasoning" | "one_shot";
type PolicyChoice = "none" | "allowAll" | "denyAll";
type BucketName = "runtimes" | "notInstalled" | "untrusted" | "probeFailed" | "attention";

const ONE_SHOT_DEADLINE_MS = 30_000;
const MAX_FRAMES = 500;

type SessionInfo = {
  entry: string;
  handle: string;
  profile: Profile;
  mode: PermissionMode | null;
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
  bucketRows: {
    marginTop: 6,
    gap: 6,
  } satisfies ViewStyle,
  attentionRow: {
    gap: 4,
    paddingVertical: 4,
  } satisfies ViewStyle,
  row: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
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
  tagNeutral: {
    backgroundColor: COLORS.neutralSoft,
    borderColor: COLORS.border,
  } satisfies ViewStyle,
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
  tagTextNeutral: {
    color: COLORS.muted,
  } satisfies TextStyle,
  taskRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
    paddingVertical: 3,
  } satisfies ViewStyle,
  taskCause: {
    fontSize: 11,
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
  cardDisabled: {
    opacity: 0.45,
  } satisfies ViewStyle,
  disabledInput: {
    backgroundColor: COLORS.neutralSoft,
    color: COLORS.muted,
    placeholderColor: COLORS.muted,
  } satisfies InputStyle,
  catalogScroll: {
    maxHeight: 320,
  } satisfies ViewStyle,
  catalogProviderScroll: {
    maxHeight: 180,
  } satisfies ViewStyle,
  selectedMark: {
    fontSize: 12,
    fontWeight: "bold",
    color: COLORS.green,
  } satisfies TextStyle,
  tableRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
    paddingVertical: 4,
    borderBottomWidth: 1,
    borderBottomColor: COLORS.hairline,
  } satisfies ViewStyle,
  tableCellCapability: {
    width: 170,
  } satisfies ViewStyle,
  tableCellState: {
    width: 180,
  } satisfies ViewStyle,
  tableCellFlex: {
    flex: 1,
  } satisfies ViewStyle,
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
  "Model catalog unavailable for this runtime (UNSUPPORTED). Provider & Model cannot be read; sessions may still be available.";

export const NOT_PROVIDED_DESTINATION = "Not provided / runtime-managed";

export const ZERO_COST_GUARD_COPY =
  "Zero-cost mode only runs fixture-scripted agentic or pure_reasoning demos and local omp pure_reasoning with a 127.0.0.1/localhost loopback destination. Switch to Real (default) for one_shot or real agentic sessions.";

export function destinationDisplay(value: string, editable: boolean): string {
  if (!editable && value === "") return t("catalog.notProvided");
  return value;
}

export function destinationInfoText(destination: DestinationView): string {
  return t("catalog.destinationInfo", {
    provider: destination.provider || t("catalog.notProvided"),
    modelId: destination.modelId || t("catalog.notProvided"),
    api: destinationDisplay(destination.api, false),
    baseUrl: destinationDisplay(destination.baseUrl, false),
  });
}

function parseHttpUrl(url: string): URL | null {
  try {
    const parsed = new URL(url.trim());
    if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || !parsed.hostname) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

function isLoopbackUrl(url: string): boolean {
  const parsed = parseHttpUrl(url);
  return parsed !== null && (parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost");
}

export function validateDestination(
  destination: DestinationView,
  mode: ExecutionMode,
  entry: string | null,
): string | null {
  const baseUrl = destination.baseUrl.trim();
  const loopbackOnly = mode === "loopback" && (entry === null || !isFixtureEntry(entry));
  if (baseUrl === "") return loopbackOnly ? t("catalog.invalidLoopback") : null;
  const parsed = parseHttpUrl(baseUrl);
  if (parsed === null) return t("catalog.invalidUrl");
  if (
    loopbackOnly &&
    parsed.hostname !== "127.0.0.1" &&
    parsed.hostname !== "localhost"
  ) {
    return t("catalog.invalidLoopback");
  }
  return null;
}

export function zeroCostBlock(
  mode: ExecutionMode,
  entry: string | null,
  profile: Profile,
  consent: DestinationView,
): string | null {
  if (mode !== "loopback") return null;
  const copy = t("policy.zeroCostGuard");
  if (entry === null) return copy;
  if (isFixtureEntry(entry)) return profile === "one_shot" ? copy : null;
  if (entry === "omp" && profile === "pure_reasoning" && isLoopbackUrl(consent.baseUrl)) {
    return null;
  }
  return copy;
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

function readonlyReasonCopy(readonlyReason: string | null): string {
  if (readonlyReason === null) return "";
  switch (readonlyReason) {
    case "fixture_managed_destination":
      return t("readonly_reason.fixture_managed_destination");
    case "runtime_managed_destination":
      return t("readonly_reason.runtime_managed_destination");
    case "driver_pinned_destination":
      return t("readonly_reason.driver_pinned_destination");
    default:
      return readonlyReason;
  }
}

export function catalogReadonlyCopy(readonlyReason: string | null): string {
  return t("catalog.readonly", { reason: readonlyReasonCopy(readonlyReason) });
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

type AdaptationStatus = "ready" | "unadapted" | "probe_failed";
type AdaptationTone = "good" | "bad";
export type AdaptationControls = { probe: boolean; session: boolean };

const ADAPTATION_ORDER: AdaptationStatus[] = [
  "ready",
  "unadapted",
  "probe_failed",
];

const ADAPTATION_TONES: Record<AdaptationStatus, AdaptationTone> = {
  ready: "good",
  unadapted: "bad",
  probe_failed: "bad",
};

function normalizeAdaptationStatus(status: string | null | undefined): AdaptationStatus | null {
  if (!status) return null;
  return status in ADAPTATION_TONES ? (status as AdaptationStatus) : "unadapted";
}

function adaptationLabel(status: string | null | undefined): string {
  const normalized = normalizeAdaptationStatus(status) ?? "unadapted";
  switch (normalized) {
    case "ready":
      return t("legend.status.ready");
    case "probe_failed":
      return t("legend.status.probe_failed");
    default:
      return t("legend.status.unadapted");
  }
}

export function adaptationCopy(status: string, reason: string): string {
  switch (normalizeAdaptationStatus(status)) {
    case "ready":
      return t("adaptation.reason.none");
    case "unadapted":
      return reason === "not_installed"
        ? t("adaptation.reason.not_installed")
        : t("adaptation.reason.driver_not_registered");
    case "probe_failed":
      return reason === "untrusted_file"
        ? t("adaptation.reason.untrusted_file")
        : t("adaptation.reason.discovery_probe_failed");
    default:
      return t("adaptation.reason.driver_not_registered");
  }
}

function legendRow(status: AdaptationStatus, reason: string) {
  return {
    reason,
    get copy(): string {
      return adaptationCopy(status, reason);
    },
  };
}

export const ADAPTATION_LEGEND_GROUPS: Record<AdaptationStatus, { reason: string; copy: string }[]> = {
  ready: [legendRow("ready", "none")],
  unadapted: [
    legendRow("unadapted", "not_installed"),
    legendRow("unadapted", "driver_not_registered"),
  ],
  probe_failed: [
    legendRow("probe_failed", "untrusted_file"),
    legendRow("probe_failed", "discovery_probe_failed"),
  ],
};

const ADAPTATION_REASONS: Record<AdaptationStatus, string[]> = {
  ready: ["none"],
  unadapted: ["not_installed", "driver_not_registered"],
  probe_failed: ["untrusted_file", "discovery_probe_failed"],
};

function executionModeCopy(mode: ExecutionMode): string {
  return mode === "real" ? t("mode.realCopy") : t("mode.loopbackCopy");
}

function loopbackHelperCopy(): string {
  const baseUrl = envString("AGENTS_HUB_LOOPBACK_BASE_URL") || "http://127.0.0.1:43117/v1";
  const model = envString("AGENTS_HUB_LOOPBACK_MODEL") || "synthetic-model";
  return t("mode.loopbackHelper", { baseUrl, model });
}

function CopyTooltip(props: { title: string | (() => string); lines: string[] | (() => string[]) }) {
  const readTitle = () => (typeof props.title === "function" ? props.title() : props.title);
  const readLines = () => (typeof props.lines === "function" ? props.lines() : props.lines);
  return (
    <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
      <View style={styles.tooltipContent}>
        <Text style={styles.tooltipTitle}>{readTitle()}</Text>
        <Each of={readLines()} key="index">
          {(line) => <Text style={styles.tooltipText}>{line()}</Text>}
        </Each>
      </View>
    </Tooltip>
  );
}

function HintBadge(props: {
  testID: string;
  title: string | (() => string);
  lines: string[] | (() => string[]);
}) {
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
  if (normalized === "ready") return { probe: true, session: true };
  if (normalized === "probe_failed") return { probe: true, session: false };
  return { probe: false, session: false };
}

export function resolveSpelling(discovery: DiscoveryView | null, spelling: string): string {
  return discovery?.spellings?.find((row) => row.spelling === spelling)?.entry ?? spelling;
}

export function adaptationFor(discovery: DiscoveryView | null, spelling: string): AdaptationView | null {
  const entry = resolveSpelling(discovery, spelling);
  return discovery?.adaptations.find((item) => item.entry === entry) ?? null;
}

function unobservedSupport(): CapabilitySupportView {
  return {
    streaming: "unobserved",
    cancel: "unobserved",
    zeroToolSeal: "unobserved",
    destinationAttestation: "unobserved",
    permissionPolicy: "unobserved",
    mcpInjection: "unobserved",
    resume: "unobserved",
  };
}

export type CanonicalRuntimeRow = {
  entry: string;
  handle: string;
  aliases: string[];
  adaptation: AdaptationView | null;
};

export type BucketRow = {
  spelling: string;
  entry: string;
  aliases: string[];
  adaptation: AdaptationView | null;
};

function aliasesForEntry(discovery: DiscoveryView, entry: string): string[] {
  const aliases: string[] = [];
  for (const row of discovery.spellings ?? []) {
    if (row.entry !== entry || row.spelling === entry || aliases.includes(row.spelling)) continue;
    aliases.push(row.spelling);
  }
  return aliases;
}

export function canonicalRuntimeRows(discovery: DiscoveryView | null): CanonicalRuntimeRow[] {
  if (!discovery) return [];
  const seen = new Set<string>();
  const rows: CanonicalRuntimeRow[] = [];
  for (const runtime of discovery.runtimes) {
    if (seen.has(runtime.entry)) continue;
    seen.add(runtime.entry);
    rows.push({
      entry: runtime.entry,
      handle: runtime.handle,
      aliases: aliasesForEntry(discovery, runtime.entry),
      adaptation: discovery.adaptations.find((item) => item.entry === runtime.entry) ?? null,
    });
  }
  return rows;
}

function bucketAdaptation(
  bucket: "notInstalled" | "untrusted" | "probeFailed",
  entry: string,
  adaptation: AdaptationView | null,
): AdaptationView | null {
  if (adaptation && adaptation.status !== "ready") return adaptation;
  if (bucket === "notInstalled") {
    return {
      entry,
      status: "unadapted",
      reason: adaptation?.reason && adaptation.reason !== "none" ? adaptation.reason : "not_installed",
      support: adaptation?.support ?? unobservedSupport(),
    };
  }
  const fallback = bucket === "untrusted" ? "untrusted_file" : "discovery_probe_failed";
  const reason = adaptation?.reason && adaptation.reason !== "none" ? adaptation.reason : fallback;
  return { entry, status: "probe_failed", reason, support: adaptation?.support ?? unobservedSupport() };
}

export function canonicalBucketRows(
  discovery: DiscoveryView | null,
  bucket: "notInstalled" | "untrusted" | "probeFailed",
): BucketRow[] {
  if (!discovery) return [];
  const verified = new Set(discovery.runtimes.map((runtime) => runtime.entry));
  const seen = new Set<string>();
  const rows: BucketRow[] = [];
  for (const rawSpelling of discovery[bucket]) {
    const entry = resolveSpelling(discovery, rawSpelling);
    if (verified.has(entry) || seen.has(entry)) continue;
    seen.add(entry);
    rows.push({
      spelling: entry,
      entry,
      aliases: aliasesForEntry(discovery, entry),
      adaptation: bucketAdaptation(
        bucket,
        entry,
        discovery.adaptations.find((item) => item.entry === entry) ?? null,
      ),
    });
  }
  return rows;
}

export function bucketRows(
  discovery: DiscoveryView | null,
  bucket: "notInstalled" | "untrusted" | "probeFailed",
): BucketRow[] {
  return canonicalBucketRows(discovery, bucket);
}

export type AttentionRow = BucketRow & {
  bucket: "untrusted" | "probeFailed";
};

export function attentionRows(discovery: DiscoveryView | null): AttentionRow[] {
  if (!discovery) return [];
  const rows: AttentionRow[] = [];
  const seen = new Set<string>();
  for (const bucket of ["untrusted", "probeFailed"] as const) {
    for (const row of canonicalBucketRows(discovery, bucket)) {
      if (seen.has(row.entry)) continue;
      seen.add(row.entry);
      rows.push({ ...row, bucket });
    }
  }
  return rows;
}

function attentionReason(row: AttentionRow): "untrusted_file" | "discovery_probe_failed" {
  const reason = row.adaptation?.reason;
  if (reason === "untrusted_file" || reason === "discovery_probe_failed") return reason;
  return row.bucket === "untrusted" ? "untrusted_file" : "discovery_probe_failed";
}

function selectionAdaptation(discovery: DiscoveryView | null, spelling: string): AdaptationView | null {
  if (!discovery) return null;
  const entry = resolveSpelling(discovery, spelling);
  if (discovery.runtimes.some((runtime) => runtime.entry === entry)) {
    return adaptationFor(discovery, spelling);
  }
  for (const bucket of ["notInstalled", "untrusted", "probeFailed"] as const) {
    if (discovery[bucket].some((raw) => resolveSpelling(discovery, raw) === entry)) {
      return bucketAdaptation(bucket, entry, adaptationFor(discovery, spelling));
    }
  }
  return adaptationFor(discovery, spelling);
}

export function probeMode(
  status: string | null,
  hasHandle: boolean,
  reason?: string | null,
): "probe" | "retry" | "disabled" {
  if (!adaptationControls(status).probe) return "disabled";
  if (hasHandle) return "probe";
  if (normalizeAdaptationStatus(status) === "probe_failed") {
    return reason === "untrusted_file" ? "disabled" : "retry";
  }
  return "disabled";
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

export type ReasonCategory =
  | "supported"
  | "not-implemented"
  | "protocol-unsupported"
  | "unobserved"
  | "failed"
  | "not-installed";

export type UserTaskRow = {
  key: string;
  technicalId: string;
  label: string;
  status: "supported" | "blocked";
  category: ReasonCategory;
};

type SupportCapability = keyof CapabilitySupportView;

const CORE_SUPPORT_KEYS: SupportCapability[] = [
  "streaming",
  "cancel",
  "zeroToolSeal",
  "destinationAttestation",
  "permissionPolicy",
  "mcpInjection",
  "resume",
];

const CATEGORY_STRENGTH: Record<ReasonCategory, number> = {
  supported: 0,
  "not-implemented": 1,
  "protocol-unsupported": 1,
  unobserved: 2,
  failed: 3,
  "not-installed": 3,
};

export function taskReasonCategory(support: CapabilitySupport | null | undefined): ReasonCategory {
  switch (support) {
    case "supported":
      return "supported";
    case "not_implemented":
      return "not-implemented";
    case "protocol_unsupported":
      return "protocol-unsupported";
    case "unobserved":
      return "unobserved";
    default:
      return "unobserved";
  }
}

function strongestCategory(categories: ReasonCategory[]): ReasonCategory {
  let strongest: ReasonCategory = "supported";
  for (const category of categories) {
    if (CATEGORY_STRENGTH[category] > CATEGORY_STRENGTH[strongest]) strongest = category;
  }
  return strongest;
}

function taskLabel(key: string): string {
  switch (key) {
    case "pureReasoning":
      return t("inspector.tasks.pureReasoning");
    case "agentic":
      return t("inspector.tasks.agentic");
    case "streaming":
      return t("inspector.tasks.streaming");
    case "cancel":
      return t("inspector.tasks.cancel");
    case "zeroToolSeal":
      return t("inspector.tasks.zeroToolSeal");
    case "destinationAttestation":
      return t("inspector.tasks.destinationAttestation");
    case "permissionPolicy":
      return t("inspector.tasks.permissionPolicy");
    case "mcpInjection":
      return t("inspector.tasks.mcpInjection");
    default:
      return t("inspector.tasks.resume");
  }
}

export function categoryLabel(category: ReasonCategory): string {
  switch (category) {
    case "supported":
      return "✓";
    case "not-implemented":
      return t("inspector.categories.notImplemented");
    case "protocol-unsupported":
      return t("inspector.categories.protocolUnsupported");
    case "unobserved":
      return t("inspector.categories.unobserved");
    case "failed":
      return t("inspector.categories.failed");
    case "not-installed":
      return t("inspector.categories.notInstalled");
  }
}

function categoryToneStyle(category: ReasonCategory) {
  if (category === "supported") return styles.tagGood;
  if (category === "unobserved") return styles.tagWarn;
  if (category === "failed") return styles.tagBad;
  return styles.tagNeutral;
}

function categoryTextStyle(category: ReasonCategory) {
  if (category === "supported") return styles.tagTextGood;
  if (category === "unobserved") return styles.tagTextWarn;
  if (category === "failed") return styles.tagTextBad;
  return styles.tagTextNeutral;
}

const TASK_DEFINITIONS: {
  key: string;
  technicalId: string;
  components: SupportCapability[];
}[] = [
  {
    key: "pureReasoning",
    technicalId: "pureReasoning",
    components: ["streaming", "zeroToolSeal", "destinationAttestation"],
  },
  { key: "agentic", technicalId: "agentic", components: ["streaming", "cancel"] },
  ...CORE_SUPPORT_KEYS.map((key) => ({ key, technicalId: key, components: [key] })),
];

export function capabilityTasks(
  capabilities: CapabilityView | null,
  support: CapabilitySupportView | null,
  entry?: string | null,
  overrideCategory: ReasonCategory | null = null,
): UserTaskRow[] {
  void capabilities;
  return TASK_DEFINITIONS.map((definition) => {
    // omp-rpc admits PureReasoning sessions only; agentic is not eligible for omp.
    const admissionBlocked =
      definition.key === "agentic" && entry === "omp" ? "protocol-unsupported" : null;
    const category =
      overrideCategory ??
      admissionBlocked ??
      strongestCategory(
        definition.components.map((component) =>
          taskReasonCategory(support ? support[component] : null),
        ),
      );
    return {
      key: definition.key,
      technicalId: definition.technicalId,
      label: taskLabel(definition.key),
      status: category === "supported" ? "supported" : "blocked",
      category,
    };
  });
}

export function capabilitySummary(
  capabilities: CapabilityView | null,
  support: CapabilitySupportView | null,
  entry?: string | null,
  overrideCategory: ReasonCategory | null = null,
): { ready: boolean; supported: number; total: number } {
  void capabilities;
  void entry;
  const total = CORE_SUPPORT_KEYS.length;
  if (
    overrideCategory === "failed" ||
    overrideCategory === "not-installed" ||
    overrideCategory === "not-implemented"
  ) {
    return { ready: false, supported: 0, total };
  }
  if (!support) return { ready: false, supported: 0, total };
  const supported = CORE_SUPPORT_KEYS.filter(
    (key) => taskReasonCategory(support[key]) === "supported",
  ).length;
  return {
    ready: taskReasonCategory(support.streaming) === "supported",
    supported,
    total,
  };
}

export type CapabilityTableRow = {
  key: string;
  technicalId: string;
  label: string;
  onText: string;
  offText: string;
};

export function capabilityTableRows(): CapabilityTableRow[] {
  return [
    {
      key: "pureReasoning",
      technicalId: "pureReasoning",
      label: t("capabilities.pureReasoning.label"),
      onText: t("capabilities.pureReasoning.on"),
      offText: t("capabilities.pureReasoning.off"),
    },
    {
      key: "agentic",
      technicalId: "agentic",
      label: t("capabilities.agentic.label"),
      onText: t("capabilities.agentic.on"),
      offText: t("capabilities.agentic.off"),
    },
    {
      key: "streaming",
      technicalId: "streaming",
      label: t("capabilities.streaming.label"),
      onText: t("capabilities.streaming.on"),
      offText: t("capabilities.streaming.off"),
    },
    {
      key: "cancel",
      technicalId: "cancel",
      label: t("capabilities.cancel.label"),
      onText: t("capabilities.cancel.on"),
      offText: t("capabilities.cancel.off"),
    },
    {
      key: "zeroToolSeal",
      technicalId: "zeroToolSeal",
      label: t("capabilities.zeroToolSeal.label"),
      onText: t("capabilities.zeroToolSeal.on"),
      offText: t("capabilities.zeroToolSeal.off"),
    },
    {
      key: "destinationAttestation",
      technicalId: "destinationAttestation",
      label: t("capabilities.destinationAttestation.label"),
      onText: t("capabilities.destinationAttestation.on"),
      offText: t("capabilities.destinationAttestation.off"),
    },
    {
      key: "permissionPolicy",
      technicalId: "permissionPolicy",
      label: t("capabilities.permissionPolicy.label"),
      onText: t("capabilities.permissionPolicy.on"),
      offText: t("capabilities.permissionPolicy.off"),
    },
    {
      key: "mcpInjection",
      technicalId: "mcpInjection",
      label: t("capabilities.mcpInjection.label"),
      onText: t("capabilities.mcpInjection.on"),
      offText: t("capabilities.mcpInjection.off"),
    },
    {
      key: "resume",
      technicalId: "resume",
      label: t("capabilities.resume.label"),
      onText: t("capabilities.resume.on"),
      offText: t("capabilities.resume.off"),
    },
  ];
}

function UserTaskList(props: {
  capabilities: () => CapabilityView | null;
  support: () => CapabilitySupportView | null;
  entry: () => string | null;
  overrideCategory?: () => ReasonCategory | null;
  testIDPrefix?: string;
}) {
  const prefix = () => props.testIDPrefix ?? "cap";
  const tasks = () =>
    capabilityTasks(
      props.capabilities(),
      props.support(),
      props.entry(),
      props.overrideCategory?.() ?? null,
    );
  return (
    <View style={styles.entryRow}>
      <Each of={tasks()} key={(task) => task.key}>
        {(task) => (
          <View
            testID={`${prefix()}-${task().key}`}
            style={styles.taskRow}
            tooltip={
              <CopyTooltip
                title={() => task().technicalId}
                lines={() => [task().label]}
              />
            }
          >
            <Text style={styles.body}>{task().label}</Text>
            <View
              testID={`${prefix()}-reason-${task().key}`}
              style={[styles.tag, categoryToneStyle(task().category)]}
            >
              <Text style={[styles.tagText, categoryTextStyle(task().category)]}>
                {categoryLabel(task().category)}
              </Text>
            </View>
          </View>
        )}
      </Each>
    </View>
  );
}

function AdaptationTag(props: { status: string | (() => string); testID?: string }) {
  const readStatus = () => (typeof props.status === "function" ? props.status() : props.status);
  const tone = () => ADAPTATION_TONES[normalizeAdaptationStatus(readStatus()) ?? "unadapted"];
  return (
    <View style={[styles.tag, tone() === "good" ? styles.tagGood : styles.tagBad]}>
      <Text testID={props.testID} style={[styles.tagText, tone() === "good" ? styles.tagTextGood : styles.tagTextBad]}>
        {adaptationLabel(readStatus())}
      </Text>
    </View>
  );
}

function AdaptationLegendTooltip(props: { status: AdaptationStatus }) {
  const reasons = ADAPTATION_REASONS[props.status];
  return (
    <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
      <View style={styles.tooltipContent}>
        <Text style={styles.tooltipTitle}>{adaptationLabel(props.status)}</Text>
        <Each of={reasons} key="index">
          {(reason) => (
            <Text style={styles.tooltipText}>
              {reasons.length > 1
                ? `${reason()}: ${adaptationCopy(props.status, reason())}`
                : adaptationCopy(props.status, reason())}
            </Text>
          )}
        </Each>
      </View>
    </Tooltip>
  );
}

function AdaptationLegend() {
  return (
    <View testID="adaptation-legend" style={styles.card}>
      <Text style={styles.sectionTitle}>{t("legend.title")}</Text>
      <View style={styles.legendRow}>
        <Each of={ADAPTATION_ORDER} key={(status, index) => `${status}-${String(index)}`}>
          {(status) => (
            <View
              testID={`legend-tooltip-${status()}`}
              style={styles.legendItem}
              tooltip={<AdaptationLegendTooltip status={status()} />}
            >
              <AdaptationTag status={status} testID={`legend-tag-${status()}`} />
              <View testID={`legend-hint-${status()}`} style={styles.hintBadge}>
                <Text style={styles.hintText}>!</Text>
              </View>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}

function AdaptationEntryRow(props: {
  bucket: BucketName;
  row: () => BucketRow;
  selected: boolean | (() => boolean);
  disabled: boolean | (() => boolean);
  onPress: () => void;
}) {
  const readSelected = () => (typeof props.selected === "function" ? props.selected() : props.selected);
  const readDisabled = () => (typeof props.disabled === "function" ? props.disabled() : props.disabled);
  return (
    <Button
      testID={`bucket-row-${props.bucket}-${props.row().spelling}`}
      onPress={props.onPress}
      disabled={readDisabled()}
      selected={readSelected()}
      style={[styles.runtimeRow, readSelected() && styles.runtimeRowSelected]}
      disabledStyle={styles.disabledStyle}
    >
      <View style={styles.field}>
        <Text style={styles.body}>{props.row().entry}</Text>
        <If when={props.row().aliases.length > 0 ? props.row().aliases : null}>
          {(aliases) => (
            <Text
              testID={`bucket-aliases-${props.bucket}-${props.row().entry}`}
              style={styles.muted}
            >
              {t("discovery.aliases", { aliases: aliases().join(", ") })}
            </Text>
          )}
        </If>
      </View>
      <If when={props.row().adaptation}>
        {(adaptation) => (
          <View
            testID={`adaptation-tooltip-${props.row().spelling}`}
            style={styles.legendItem}
            tooltip={
              <Tooltip placement="bottom" delay={150} style={styles.tooltip}>
                <View style={styles.tooltipContent}>
                  <Text style={styles.tooltipTitle}>{props.row().spelling}</Text>
                  <Text style={styles.tooltipText}>
                    {adaptationCopy(adaptation().status, adaptation().reason)}
                  </Text>
                </View>
              </Tooltip>
            }
          >
            <AdaptationTag
              status={() => adaptation().status}
              testID={`adaptation-${props.row().spelling}`}
            />
            <View testID={`adaptation-hint-${props.row().spelling}`} style={styles.hintBadge}>
              <Text style={styles.hintText}>!</Text>
            </View>
          </View>
        )}
      </If>
    </Button>
  );
}

function AttentionEntryRow(props: {
  row: () => AttentionRow;
  selected: boolean | (() => boolean);
  disabled: boolean | (() => boolean);
  retryDisabled: boolean | (() => boolean);
  onPress: () => void;
  onRetry: () => void;
}) {
  const readSelected = () => (typeof props.selected === "function" ? props.selected() : props.selected);
  const readDisabled = () => (typeof props.disabled === "function" ? props.disabled() : props.disabled);
  const readRetryDisabled = () =>
    typeof props.retryDisabled === "function" ? props.retryDisabled() : props.retryDisabled;
  const reason = () => attentionReason(props.row());
  return (
    <View style={styles.attentionRow}>
      <Button
        testID={`bucket-row-attention-${props.row().entry}`}
        onPress={props.onPress}
        disabled={readDisabled()}
        selected={readSelected()}
        style={[styles.runtimeRow, readSelected() && styles.runtimeRowSelected]}
        disabledStyle={styles.disabledStyle}
      >
        <View style={styles.field}>
          <Text style={styles.body}>{props.row().entry}</Text>
          <If when={props.row().aliases.length > 0 ? props.row().aliases : null}>
            {(aliases) => (
              <Text
                testID={`bucket-aliases-attention-${props.row().entry}`}
                style={styles.muted}
              >
                {t("discovery.aliases", { aliases: aliases().join(", ") })}
              </Text>
            )}
          </If>
        </View>
        <AdaptationTag
          status={() => props.row().adaptation?.status ?? ""}
          testID={`adaptation-${props.row().spelling}`}
        />
      </Button>
      <Text testID={`attention-cause-${props.row().entry}`} style={styles.body}>
        {reason() === "untrusted_file"
          ? t("discovery.needsAttention.cause.untrusted_file")
          : t("discovery.needsAttention.cause.discovery_probe_failed")}
      </Text>
      <Text testID={`attention-remediation-${props.row().entry}`} style={styles.muted}>
        {reason() === "untrusted_file"
          ? t("discovery.needsAttention.remediation.untrusted_file")
          : t("discovery.needsAttention.remediation.discovery_probe_failed")}
      </Text>
      <If when={reason() === "discovery_probe_failed"}>
        {() => (
          <Button
            testID={`attention-retry-${props.row().entry}`}
            onPress={props.onRetry}
            disabled={readRetryDisabled()}
            style={styles.button}
            disabledStyle={styles.disabledStyle}
          >
            <Text style={styles.buttonText}>{t("discovery.needsAttention.retry")}</Text>
          </Button>
        )}
      </If>
    </View>
  );
}

function refusalCopy(code: RefusalCode): string {
  switch (code) {
    case "NOT_INSTALLED":
      return t("refusal.NOT_INSTALLED");
    case "PROBE_FAILED":
      return t("refusal.PROBE_FAILED");
    case "UNTRUSTED_FILE":
      return t("refusal.UNTRUSTED_FILE");
    case "UNKNOWN_RUNTIME":
      return t("refusal.UNKNOWN_RUNTIME");
    case "UNSUPPORTED":
      return t("refusal.UNSUPPORTED");
    case "CAPABILITY_UNPROVEN":
      return t("refusal.CAPABILITY_UNPROVEN");
    case "CONSENT_MISSING":
      return t("refusal.CONSENT_MISSING");
    case "PRELUDE_STATE_MISSING":
      return t("refusal.PRELUDE_STATE_MISSING");
    case "SEAL_SYSTEM_PROMPT_NOT_EMPTY":
      return t("refusal.SEAL_SYSTEM_PROMPT_NOT_EMPTY");
    case "SEAL_TOOLS_NOT_EMPTY":
      return t("refusal.SEAL_TOOLS_NOT_EMPTY");
    case "SEAL_HISTORY_NOT_EMPTY":
      return t("refusal.SEAL_HISTORY_NOT_EMPTY");
    case "PRELUDE_MODEL_UNREADABLE":
      return t("refusal.PRELUDE_MODEL_UNREADABLE");
    case "PRELUDE_MODEL_LIST_NOT_PINNED":
      return t("refusal.PRELUDE_MODEL_LIST_NOT_PINNED");
    case "DESTINATION_CHANGED":
      return t("refusal.DESTINATION_CHANGED");
    case "UPSTREAM_CHANGED":
      return t("refusal.UPSTREAM_CHANGED");
    case "SPAWN_FAILED":
      return t("refusal.SPAWN_FAILED");
    case "PROTOCOL_ERROR":
      return t("refusal.PROTOCOL_ERROR");
    case "TIMEOUT":
      return t("refusal.TIMEOUT");
    case "CANCELLED":
      return t("refusal.CANCELLED");
    case "DESCENDANTS_ALIVE":
      return t("refusal.DESCENDANTS_ALIVE");
    case "RECLAIM_UNVERIFIED":
      return t("refusal.RECLAIM_UNVERIFIED");
    case "INVALID_INPUT":
      return t("refusal.INVALID_INPUT");
    case "HANDLE_CLOSED":
      return t("refusal.HANDLE_CLOSED");
    case "INTERNAL":
      return t("refusal.INTERNAL");
  }
}

function RefusalCard(props: { title: string | (() => string); refusal: RefusalView; testID: string }) {
  const readTitle = () => (typeof props.title === "function" ? props.title() : props.title);
  return (
    <View testID={props.testID} style={styles.refusalCard}>
      <Text style={styles.refusalTitle}>{readTitle()}</Text>
      <Text testID={`${props.testID}-code`} style={styles.refusalCode}>
        {props.refusal.code}
      </Text>
      <Text testID={`${props.testID}-human`} style={styles.refusalMessage}>
        {refusalCopy(props.refusal.code)}
      </Text>
      <Text style={styles.refusalMessage}>{props.refusal.message}</Text>
    </View>
  );
}

function Bucket(props: {
  name: "runtimes" | "attention";
  count: number | (() => number);
  children?: JSX.Element;
}) {
  const readCount = () => (typeof props.count === "function" ? props.count() : props.count);
  return (
    <View testID={`bucket-${props.name}`} style={styles.sidebarCard}>
      <View style={styles.row}>
        <Text style={styles.label}>
          {props.name === "runtimes"
            ? t("discovery.buckets.runtimes")
            : t("discovery.buckets.needsAttention")}
        </Text>
        <View style={styles.spacer} />
        <Text style={styles.muted}>{String(readCount())}</Text>
      </View>
      {props.children}
    </View>
  );
}

function EmptyBucket() {
  return <Text style={styles.muted}>{t("discovery.empty")}</Text>;
}

function ToggleButton(props: {
  testID: string;
  label: string | (() => string);
  selected: boolean | (() => boolean);
  disabled?: boolean | (() => boolean);
  tooltip?: JSX.Element;
  onPress: () => void;
}) {
  const readLabel = () => (typeof props.label === "function" ? props.label() : props.label);
  const readSelected = () => (typeof props.selected === "function" ? props.selected() : props.selected);
  const readDisabled = () => (typeof props.disabled === "function" ? props.disabled() : props.disabled);
  return (
    <Button
      testID={props.testID}
      onPress={props.onPress}
      disabled={readDisabled()}
      selected={readSelected()}
      tooltip={props.tooltip}
      style={[styles.button, readSelected() && styles.buttonSelected]}
      selectedStyle={styles.buttonSelected}
      disabledStyle={styles.disabledStyle}
    >
      <Text style={[styles.buttonText, readSelected() && styles.buttonTextSelected]}>
        {readLabel()}
      </Text>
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
        support={() => props.probe.support}
        entry={() => props.probe.runtime.entry}
        testIDPrefix="probe-cap"
      />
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
  const capabilitySupport = signal<CapabilitySupportView | null>(null);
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
  const setCapabilitySupport = capabilitySupport.set;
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
  let hubOpening: Promise<AgentsHub> | null = null;
  let session: Session | null = null;
  let disposed = false;
  let catalogToken = 0;
  let probeToken = 0;
  let discoverToken = 0;
  let openToken = 0;
  let turnToken = 0;
  let closeToken = 0;

  function effectiveConsent(): DestinationView {
    return override() ?? consent();
  }

  function inputsEditable(): boolean {
    return catalog()?.customizable === true && customize();
  }

  function customizeError(): string | null {
    if (override() === null) return null;
    return validateDestination(effectiveConsent(), mode(), selected()?.entry ?? null);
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
    setCapabilitySupport(null);
    setCapabilityError(null);
    setConsent(nextMode === "loopback" ? loopbackDefaults() : realDefaults());
    setFrames([]);
    setOutcome(null);
    setReclaim(null);
    setOpenRefusal(null);
    setTurnRefusal(null);
    setCloseRefusal(null);
  }

  function selectInspection(spelling: string) {
    if (sessionOpen() || opening() || closing()) return;
    const current = discovery();
    const entry = resolveSpelling(current, spelling);
    resetTarget(mode());
    setSelection({ entry, spelling, handle: null });
    if (mode() === "loopback") {
      const controls = adaptationControls(selectionAdaptation(current, spelling)?.status ?? null);
      if (controls.session && entry === "fixture-scripted") setConsent(fixtureConsent());
      else if (!controls.session) setConsent(realDefaults());
    }
    policyChoice.set("none");
  }

  function selectRuntime(runtime: RuntimeView | null, nextMode: ExecutionMode) {
    if (sessionOpen() || opening() || closing()) return;
    resetTarget(nextMode);
    if (nextMode === "loopback") {
      if (runtime?.entry === "omp") {
        profile.set("pure_reasoning");
      } else if (profile() === "one_shot") {
        profile.set("agentic");
      }
    }
    if (!runtime) {
      setSelection(null);
      policyChoice.set("none");
      return;
    }
    setSelection({ entry: runtime.entry, spelling: runtime.entry, handle: runtime.handle });
    if (nextMode === "loopback" && runtime.entry === "omp") {
      setConsent(loopbackDefaults());
    } else if (nextMode === "loopback" && runtime.entry === "fixture-scripted") {
      setConsent(fixtureConsent());
    }
    if (hub) {
      try {
        const nextCapabilities = hub.capabilities(runtime);
        const nextSupport = hub.capabilitySupport(runtime);
        setCapabilities(nextCapabilities);
        setCapabilitySupport(nextSupport);
        setCapabilityError(null);
        if (!nextCapabilities.permissionPolicy && policyChoice() === "allowAll") {
          policyChoice.set("none");
        }
      } catch (error) {
        setCapabilities(null);
        setCapabilitySupport(null);
        setCapabilityError(toRefusal(error));
        if (policyChoice() === "allowAll") policyChoice.set("none");
      }
    } else if (policyChoice() === "allowAll") {
      policyChoice.set("none");
    }
    if (hub) void loadCatalog(runtime, nextMode);
  }

  async function loadCatalog(runtime: RuntimeView, nextMode: ExecutionMode, refresh = false) {
    if (!hub) return;
    if (sessionOpen() || opening() || closing()) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    if (!adaptationControls(adaptation?.status ?? null).session) return;
    const token = ++catalogToken;
    setCatalogLoading(true);
    setCatalogRefusal(null);
    setCatalog(null);
    if (refresh) setCustomize(false);
    setOverride(null);
    const stillCurrent = () =>
      !disposed &&
      token === catalogToken &&
      !sessionOpen() &&
      !opening() &&
      !closing() &&
      selectedRuntime()?.handle === runtime.handle &&
      selectedRuntime()?.entry === runtime.entry;
    try {
      const result = await hub.listModels(runtime);
      if (!stillCurrent()) return;
      setCatalog(result);
      setCustomize(false);
      setOverride(null);
      if (nextMode === "loopback") {
        setConsent(runtime.entry === "fixture-scripted" ? fixtureConsent() : loopbackDefaults());
      } else {
        setConsent(catalogDestinations(result)[0]?.destination ?? realDefaults());
      }
    } catch (error) {
      if (!stillCurrent()) return;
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
    if (!hub || !runtime || catalogLoading() || sessionOpen() || opening() || closing()) return;
    await loadCatalog(runtime, mode(), true);
  }

  function selectCatalogDestination(destination: DestinationView) {
    if (sessionOpen() || opening() || closing()) return;
    setConsent(destination);
    setOverride(null);
    setCustomize(false);
  }

  function toggleCustomize() {
    if (catalog()?.customizable !== true || sessionOpen() || opening() || closing()) return;
    setCustomize(!customize());
    setOverride(null);
  }

  function editDestination(field: keyof DestinationView, value: string) {
    if (!inputsEditable()) return;
    setOverride({ ...effectiveConsent(), [field]: value });
  }

  function chooseMode(next: ExecutionMode) {
    if (sessionOpen() || opening() || closing()) return;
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
    const token = ++discoverToken;
    if (!hub) {
      if (hubOpening) {
        try {
          await hubOpening;
        } catch (error) {
          if (!disposed && token === discoverToken) setDiscoveryError(toRefusal(error));
          return;
        }
        if (disposed || token !== discoverToken) return;
      } else {
        const pending = (openHub ?? (() => AgentsHub.open()))();
        hubOpening = pending;
        try {
          const opened = await pending;
          hubOpening = null;
          if (disposed) {
            await opened.close().catch(() => undefined);
            return;
          }
          if (!hub) hub = opened;
          else if (opened !== hub) await opened.close().catch(() => undefined);
        } catch (error) {
          hubOpening = null;
          if (!disposed && token === discoverToken) setDiscoveryError(toRefusal(error));
          return;
        }
        if (token !== discoverToken) return;
      }
      if (!hub) return;
    }
    setDiscovering(true);
    setDiscoveryError(null);
    try {
      const activeHub = hub;
      if (!activeHub) return;
      const result = await activeHub.discover();
      if (disposed || token !== discoverToken) return;
      setDiscovery(result);
      if (sessionOpen() || opening()) return;
      const list = allowedRuntimes(mode(), result);
      const currentSelection = selection();
      if (currentSelection && !currentSelection.handle) {
        const spelling = currentSelection.spelling;
        const mapped = resolveSpelling(result, spelling);
        const stillInBucket = (
          ["notInstalled", "untrusted", "probeFailed"] as const
        ).some((bucket) =>
          canonicalBucketRows(result, bucket).some((row) => row.entry === mapped),
        );
        if (stillInBucket) {
          selectInspection(spelling);
          return;
        }
        const promoted = list.find((runtime) => runtime.entry === mapped) ?? list[0] ?? null;
        selectRuntime(promoted, mode());
        return;
      }
      const currentHandle = currentSelection?.handle ?? null;
      const nextRuntime =
        list.find((runtime) => runtime.handle === currentHandle) ?? list[0] ?? null;
      selectRuntime(nextRuntime, mode());
    } catch (error) {
      if (!disposed && token === discoverToken) setDiscoveryError(toRefusal(error));
    } finally {
      if (!disposed && token === discoverToken) setDiscovering(false);
    }
  }

  async function runProbe() {
    if (probing() || discovering()) return;
    const active = selection();
    const runtime = selectedRuntime();
    const activeAdaptation = active ? selectionAdaptation(discovery(), active.spelling) : null;
    const modeForInspection =
      active && !runtime
        ? probeMode(activeAdaptation?.status ?? null, false, activeAdaptation?.reason ?? null)
        : "disabled";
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
    if (!hub || !runtime || sessionOpen() || opening() || closing()) return;
    if (!adaptationControls(adaptationFor(discovery(), runtime.entry)?.status ?? null).session) {
      return;
    }
    const invalid = customizeError();
    if (invalid) {
      setOpenRefusal({ code: "INVALID_INPUT", message: invalid });
      return;
    }
    const blocked = zeroCostBlock(mode(), runtime.entry, profile(), effectiveConsent());
    if (blocked) {
      setOpenRefusal({ code: "UNSUPPORTED", message: blocked });
      return;
    }
    const destinationInvalid = validateDestination(effectiveConsent(), mode(), runtime.entry);
    if (destinationInvalid) {
      setOpenRefusal({ code: "INVALID_INPUT", message: destinationInvalid });
      return;
    }
    const token = ++openToken;
    setOpening(true);
    setOpenRefusal(null);
    setTurnRefusal(null);
    setCloseRefusal(null);
    setOutcome(null);
    setReclaim(null);
    setFrames([]);
    const requestedProfile = profile();
    const requestedPolicy = requestedProfile === "agentic" ? policyChoice() : "none";
    const requestedMode: PermissionMode | null =
      requestedProfile !== "agentic"
        ? null
        : requestedPolicy === "allowAll"
          ? "allowAll"
          : "denyAll";
    const contract: ContractView = { profile: requestedProfile };
    if (requestedProfile === "agentic" && requestedPolicy !== "none") {
      contract.permissionMode = requestedMode ?? "denyAll";
    }
    try {
      const opened = await hub.openSession(runtime, contract);
      if (disposed || token !== openToken) {
        await opened.close().catch(() => undefined);
        return;
      }
      session = opened;
      setSessionInfo({
        entry: runtime.entry,
        handle: runtime.handle,
        profile: requestedProfile,
        mode: requestedMode,
      });
      setSessionOpen(true);
    } catch (error) {
      if (!disposed && token === openToken) setOpenRefusal(toRefusal(error));
    } finally {
      if (!disposed && token === openToken) setOpening(false);
    }
  }

  async function sendPrompt() {
    if (!hub || !session || sending() || closing() || opening()) return;
    const invalid = customizeError();
    if (invalid) {
      setTurnRefusal({ code: "INVALID_INPUT", message: invalid });
      return;
    }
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
    const destinationInvalid = validateDestination(
      effectiveConsent(),
      mode(),
      info?.entry ?? selected()?.entry ?? null,
    );
    if (destinationInvalid) {
      setTurnRefusal({ code: "INVALID_INPUT", message: destinationInvalid });
      return;
    }
    const request: TurnRequestView = { profile: requestedProfile, prompt: prompt() };
    if (requestedProfile === "pure_reasoning") {
      request.consent = effectiveConsent();
      request.outputSchema = { type: "object" };
    } else if (requestedProfile === "one_shot") {
      request.outputSchema = { type: "object" };
      request.deadlineMs = ONE_SHOT_DEADLINE_MS;
    }
    const token = ++turnToken;
    setSending(true);
    setCancelling(false);
    setTurnRefusal(null);
    setOutcome(null);
    setFrames([]);
    const activeHub = hub;
    const activeSession = session;
    try {
      const result = await activeSession.turn(request, (frame) => {
        if (disposed) return;
        try {
          activeHub.ack(frame.seq);
        } catch {
          // Ack errors must not abort a turn that is already streaming.
        }
        if (!disposed) {
          frames.update((previous) => {
            const next = previous.length >= MAX_FRAMES ? previous.slice(1) : previous.slice();
            next.push(frame);
            return next;
          });
        }
      });
      if (!disposed && token === turnToken && session === activeSession) setOutcome(result);
    } catch (error) {
      if (!disposed && token === turnToken && session === activeSession) {
        setTurnRefusal(toRefusal(error));
      }
    } finally {
      if (!disposed && token === turnToken && session === activeSession) setSending(false);
    }
  }

  async function cancelTurn() {
    if (!session || !sending() || cancelling()) return;
    const activeSession = session;
    const token = turnToken;
    setCancelling(true);
    try {
      await activeSession.cancel();
    } catch (error) {
      if (!disposed && token === turnToken && session === activeSession) {
        setTurnRefusal(toRefusal(error));
      }
    } finally {
      if (!disposed && token === turnToken && session === activeSession) setCancelling(false);
    }
  }

  async function closeSession() {
    if (!session || closing() || sending()) return;
    const activeSession = session;
    const token = ++closeToken;
    turnToken += 1;
    setClosing(true);
    setCloseRefusal(null);
    setReclaim(null);
    try {
      const proof = await activeSession.close();
      if (disposed || token !== closeToken) return;
      if (session === activeSession) session = null;
      setReclaim(proof);
      setSessionOpen(false);
      setSessionInfo(null);
    } catch (error) {
      if (!disposed && token === closeToken) setCloseRefusal(toRefusal(error));
    } finally {
      if (!disposed && token === closeToken) setClosing(false);
    }
  }

  async function start() {
    await discover();
  }

  function dispose() {
    disposed = true;
    hubOpening = null;
    discoverToken += 1;
    catalogToken += 1;
    probeToken += 1;
    openToken += 1;
    turnToken += 1;
    closeToken += 1;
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
    capabilitySupport,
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
    customizeError,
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

export function filteredCatalogProviders(catalog: ModelCatalogView, query: string): ProviderView[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return catalog.providers;
  const result: ProviderView[] = [];
  for (const provider of catalog.providers) {
    const providerMatch = provider.id.toLowerCase().includes(needle);
    const models = providerMatch
      ? provider.models
      : provider.models.filter((model) => model.modelId.toLowerCase().includes(needle));
    if (providerMatch || models.length > 0) {
      result.push({ id: provider.id, models });
    }
  }
  return result;
}

export function catalogProviderCount(provider: ProviderView, query: string): number {
  const needle = query.trim().toLowerCase();
  if (!needle || provider.id.toLowerCase().includes(needle)) return provider.models.length;
  return provider.models.filter((model) => model.modelId.toLowerCase().includes(needle)).length;
}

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
      label={() =>
        `${props.provider().id} · ${t("catalog.modelCount", { count: props.count() })}`
      }
      selected={props.selected}
      disabled={props.disabled}
      onPress={props.onSelect}
    />
  );
}

function CapabilityTable(props: {
  capabilities: () => CapabilityView | null;
  support: () => CapabilitySupportView | null;
  entry: () => string | null;
  overrideCategory: () => ReasonCategory | null;
}) {
  const tasks = () =>
    capabilityTasks(
      props.capabilities(),
      props.support(),
      props.entry(),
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
      <Each
        of={capabilityTableRows()}
        key={(row, index) => `${row.key}-${String(index)}`}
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

export function App(props: { openHub?: () => Promise<AgentsHub> } = {}) {
  const store = createStore(props.openHub);
  const selected = () => store.selected();
  const selectedRuntime = () => store.selectedRuntime();
  const currentMode = () => store.mode();
  const language = signal<"en" | "zh-CN">("en");
  const catalogQuery = signal("");
  const selectedProvider = signal<{
    catalog: ModelCatalogView;
    index: number;
    consentProvider: string;
  } | null>(null);
  const capabilitiesOpen = signal(false);
  const notInstalledOpen = signal(false);
  setLocale(language());

  function selectLanguage(next: "en" | "zh-CN") {
    language.set(next);
    setLocale(next);
  }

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

  function selectedAdaptationRow(): AdaptationView | null {
    const current = selected();
    if (!current) return null;
    return selectionAdaptation(store.discovery(), current.spelling);
  }

  function inspectorSupport(): CapabilitySupportView | null {
    if (selectedRuntime()) return store.capabilitySupport();
    const current = selected();
    if (!current) return null;
    return adaptationFor(store.discovery(), current.entry)?.support ?? selectedAdaptationRow()?.support ?? null;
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
      selected()?.entry ?? null,
      inspectorOverrideCategory(),
    );
    return summary.ready
      ? t("inspector.status.ready", { supported: summary.supported, total: summary.total })
      : t("inspector.status.notReady", { supported: summary.supported, total: summary.total });
  }

  function selectedControls(): AdaptationControls {
    return adaptationControls(selectedAdaptationRow()?.status ?? null);
  }

  function sessionTargetAvailable(): boolean {
    return selectedRuntime() !== null && selectedControls().session;
  }

  function inputsEditable(): boolean {
    return store.inputsEditable();
  }

  function catalogUnsupported(): boolean {
    return store.catalogRefusal()?.code === "UNSUPPORTED";
  }

  function catalogDisabled(): boolean {
    return !sessionTargetAvailable() || catalogUnsupported();
  }

  function catalogStatusLabel(): string {
    if (!sessionTargetAvailable()) return t("catalog.statusUnavailable");
    if (catalogUnsupported()) return t("catalog.statusUnsupported");
    return t("catalog.statusReady");
  }

  function consoleDisabled(): boolean {
    return !sessionTargetAvailable();
  }

  function destinationInputsDisabled(): boolean {
    return (
      !inputsEditable() ||
      catalogDisabled() ||
      store.sessionOpen() ||
      store.opening() ||
      store.closing()
    );
  }

  function policyDisabled(): boolean {
    return (
      consoleDisabled() ||
      store.profile() !== "agentic" ||
      store.sessionOpen() ||
      store.opening() ||
      store.closing()
    );
  }

  function probeState(): "probe" | "retry" | "disabled" {
    const adaptation = selectedAdaptationRow();
    return probeMode(adaptation?.status ?? null, selectedRuntime() !== null, adaptation?.reason ?? null);
  }

  function zeroCostProfileLocked(profile: Profile): boolean {
    if (currentMode() !== "loopback") return false;
    const entry = selected()?.entry ?? null;
    if (entry === "omp") return profile !== "pure_reasoning";
    return entry !== null && isFixtureEntry(entry) && profile === "one_shot";
  }

  effect(() => {
    void store.start();
    return () => store.dispose();
  });

  function bucketRowSelected(spelling: string): boolean {
    const current = selected();
    return current !== null && current.handle === null && (current.spelling === spelling || current.entry === spelling);
  }

  function discoverySummaryText(): string {
    if (store.discovering()) return t("discovery.discovering");
    const current = store.discovery();
    if (!current) return t("discovery.waiting");
    return t("discovery.status", {
      verified: canonicalRuntimeRows(current).length,
      notInstalled: canonicalBucketRows(current, "notInstalled").length,
      attention: attentionRows(current).length,
    });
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

  function policyNote(): string {
    if (store.policyChoice() === "none") return t("policy.noteNone");
    if (store.policyChoice() === "allowAll") return t("policy.noteAllowAll");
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

  function openSessionTooltip(): JSX.Element | undefined {
    const zeroCost =
      selectedRuntime() !== null
        ? zeroCostBlock(currentMode(), selected()?.entry ?? null, store.profile(), store.effectiveConsent())
        : null;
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
    <View style={styles.root}>
      <View testID="discovery-panel" style={styles.sidebar}>
        <View style={styles.headerRow}>
          <View>
            <Text style={styles.title}>{t("discovery.title")}</Text>
            <Text style={styles.subtitle}>{t("discovery.subtitle")}</Text>
          </View>
          <Button
            testID="refresh-discovery"
            onPress={() => void store.discover()}
            disabled={store.discovering() || store.sessionOpen() || store.opening() || store.closing()}
            style={styles.button}
            disabledStyle={styles.disabledStyle}
          >
            <Text style={styles.buttonText}>
              {store.discovering() ? t("app.refreshing") : t("app.refresh")}
            </Text>
          </Button>
        </View>
        <Text testID="discovery-status" style={styles.muted}>
          {discoverySummaryText()}
        </Text>
        <If when={store.discoveryError()}>
          {(error) => (
            <RefusalCard
              title={() => t("discovery.errorTitle")}
              refusal={error()}
              testID="discovery-error"
            />
          )}
        </If>
        <Scroll testID="discovery-scroll" style={styles.spacer} contentStyle={{ gap: 8 }}>
          <Bucket name="runtimes" count={() => canonicalRuntimeRows(store.discovery()).length}>
            <Each
              of={canonicalRuntimeRows(store.discovery())}
              key={(runtime, index) => `${runtime.entry}-${String(index)}`}
            >
              {(runtime) => (
                <Button
                  testID={`runtime-${runtime().entry}`}
                  onPress={() =>
                    store.selectRuntime(
                      { handle: runtime().handle, entry: runtime().entry },
                      store.mode(),
                    )
                  }
                  disabled={
                    store.sessionOpen() ||
                    store.opening() ||
                    store.closing() ||
                    (store.mode() === "real" && isFixtureEntry(runtime().entry)) ||
                    (store.mode() === "loopback" &&
                      runtime().entry !== "fixture-scripted" &&
                      runtime().entry !== "omp") ||
                    runtime().entry === "fixture-latency-process"
                  }
                  style={[
                    styles.runtimeRow,
                    selected()?.handle === runtime().handle && styles.runtimeRowSelected,
                  ]}
                  disabledStyle={styles.disabledStyle}
                >
                  <View style={styles.field}>
                    <Text style={styles.body}>{runtime().entry}</Text>
                    <Text style={styles.mono}>{handlePrefix(runtime().handle)}</Text>
                    <If when={runtime().aliases.length > 0 ? runtime().aliases : null}>
                      {(aliases) => (
                        <Text
                          testID={`runtime-aliases-${runtime().entry}`}
                          style={styles.muted}
                        >
                          {t("discovery.aliases", { aliases: aliases().join(", ") })}
                        </Text>
                      )}
                    </If>
                  </View>
                  <AdaptationTag
                    status={() => runtime().adaptation?.status ?? ""}
                    testID={`adaptation-${runtime().entry}`}
                  />
                  <View style={styles.badge}>
                    <Text style={styles.badgeText}>
                      {isFixtureEntry(runtime().entry) ? t("discovery.fixture") : t("discovery.real")}
                    </Text>
                  </View>
                </Button>
              )}
            </Each>
            <If when={canonicalRuntimeRows(store.discovery()).length === 0}>
              {() => <EmptyBucket />}
            </If>
          </Bucket>

          <View testID="bucket-notInstalled" style={styles.sidebarCard}>
            <Collapsible
              open={notInstalledOpen()}
              content={
                <View style={styles.bucketRows}>
                  <Each
                    of={canonicalBucketRows(store.discovery(), "notInstalled")}
                    key={(row, index) => `${row.entry}-${String(index)}`}
                  >
                    {(row) => (
                      <AdaptationEntryRow
                        bucket="notInstalled"
                        row={row}
                        selected={() => bucketRowSelected(row().spelling)}
                        disabled={() => store.sessionOpen() || store.opening() || store.closing()}
                        onPress={() => store.selectInspection(row().spelling)}
                      />
                    )}
                  </Each>
                  <If when={canonicalBucketRows(store.discovery(), "notInstalled").length === 0}>
                    {() => <EmptyBucket />}
                  </If>
                </View>
              }
            >
              <Button
                testID="bucket-notInstalled-toggle"
                onPress={() => notInstalledOpen.set(!notInstalledOpen())}
                accessibilityState={{ expanded: notInstalledOpen() }}
                expanded={notInstalledOpen()}
                style={styles.row}
              >
                <View style={[styles.row, styles.spacer]}>
                  <Text style={styles.label}>{t("discovery.buckets.notInstalled")}</Text>
                  <View style={styles.spacer} />
                  <Text style={styles.muted}>
                    {String(canonicalBucketRows(store.discovery(), "notInstalled").length)}
                  </Text>
                </View>
              </Button>
            </Collapsible>
          </View>

          <If when={attentionRows(store.discovery()).length > 0}>
            {() => (
              <Bucket name="attention" count={() => attentionRows(store.discovery()).length}>
                <Each
                  of={attentionRows(store.discovery())}
                  key={(row, index) => `${row.entry}-${String(index)}`}
                >
                  {(row) => (
                    <AttentionEntryRow
                      row={row}
                      selected={() => bucketRowSelected(row().spelling)}
                      disabled={() => store.sessionOpen() || store.opening() || store.closing()}
                      retryDisabled={() =>
                        store.discovering() ||
                        store.sessionOpen() ||
                        store.opening() ||
                        store.closing()
                      }
                      onPress={() => store.selectInspection(row().spelling)}
                      onRetry={() => void store.discover()}
                    />
                  )}
                </Each>
              </Bucket>
            )}
          </If>
        </Scroll>
      </View>

      <View style={styles.main}>
        <Scroll testID="main-scroll" style={styles.spacer} contentStyle={styles.mainContent}>
          <View style={styles.headerRow}>
            <View>
              <Text style={styles.title}>{t("app.title")}</Text>
              <Text style={styles.subtitle}>{t("app.subtitle")}</Text>
            </View>
            <View style={styles.row}>
              <View style={styles.badge}>
                <Text style={styles.badgeText}>{t("app.badge")}</Text>
              </View>
              <ToggleButton
                testID="language-en"
                label={() => t("language.en")}
                selected={() => language() === "en"}
                onPress={() => selectLanguage("en")}
              />
              <ToggleButton
                testID="language-zh-CN"
                label={() => t("language.zh-CN")}
                selected={() => language() === "zh-CN"}
                onPress={() => selectLanguage("zh-CN")}
              />
            </View>
          </View>

          <AdaptationLegend />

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
                testID="policy-allowAll"
                label="allowAll"
                selected={store.policyChoice() === "allowAll"}
                disabled={policyDisabled() || store.capabilities()?.permissionPolicy !== true}
                tooltip={
                  store.capabilities()?.permissionPolicy !== true ? allowAllTooltip() : undefined
                }
                onPress={() => store.policyChoice.set("allowAll")}
              />
              <ToggleButton
                testID="policy-denyAll"
                label="denyAll"
                selected={store.policyChoice() === "denyAll"}
                disabled={policyDisabled()}
                onPress={() => store.policyChoice.set("denyAll")}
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
                  <If when={filteredCatalogProviders(current(), catalogQuery()).length === 0 && catalogQuery().trim().length > 0}>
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
                                key={(model, modelIndex) =>
                                  `${model.modelId}-${String(modelIndex)}`
                                }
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
                                key={(model, modelIndex) =>
                                  `${model.modelId}-${String(modelIndex)}`
                                }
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
              {() => (
                <Text style={styles.muted}>{t("catalog.selectRuntime")}</Text>
              )}
            </If>
          </View>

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
                  entry={() => selectedRuntime()?.entry ?? current().entry}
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
                    entry={() => selectedRuntime()?.entry ?? selected()?.entry ?? null}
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

          <View testID="console-card" style={[styles.card, consoleDisabled() && styles.cardDisabled]}>
            <View style={styles.headerRow}>
              <View>
                <Text style={styles.sectionTitle}>{t("console.title")}</Text>
                <If when={store.sessionInfo()}>
                  {(info) => (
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
                  onPress={() => store.profile.set("agentic")}
                />
                <ToggleButton
                  testID="profile-pure_reasoning"
                  label="pure_reasoning"
                  selected={store.profile() === "pure_reasoning"}
                  disabled={
                    consoleDisabled() ||
                    store.sessionOpen() ||
                    store.opening() ||
                    store.closing()
                  }
                  onPress={() => store.profile.set("pure_reasoning")}
                />
                <ToggleButton
                  testID="profile-one_shot"
                  label="one_shot"
                  selected={store.profile() === "one_shot"}
                  disabled={
                    consoleDisabled() ||
                    store.sessionOpen() ||
                    store.opening() ||
                    store.closing() ||
                    zeroCostProfileLocked("one_shot")
                  }
                  onPress={() => store.profile.set("one_shot")}
                />
              </View>
            </View>

            <If when={selectedRuntime() !== null && zeroCostBlock(currentMode(), selected()?.entry ?? null, store.profile(), store.effectiveConsent()) !== null}>
              {() => (
                <View testID="zero-cost-session-note" style={styles.warningBox}>
                  <Text style={styles.warningText}>
                    {zeroCostBlock(
                      currentMode(),
                      selected()?.entry ?? null,
                      store.profile(),
                      store.effectiveConsent(),
                    )}
                  </Text>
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
                  {store.opening() ? t("console.opening") : t("console.openSession")}
                </Text>
              </Button>
              <Button
                testID="close-session"
                onPress={() => void store.closeSession()}
                disabled={
                  consoleDisabled() ||
                  !store.sessionOpen() ||
                  store.closing() ||
                  store.sending()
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
                  key={(frame, index) =>
                    `${String(frame.seq)}-${frame.kind}-${String(index)}`
                  }
                >
                  {(frame) => (
                    <View testID="frame-row" style={styles.frameRow}>
                      <Text style={styles.frameSeq}>{`#${String(frame().seq)}`}</Text>
                      <Text style={styles.frameKind}>{frame().kind}</Text>
                      <Text style={styles.frameDetail}>{frameDetail(frame())}</Text>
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
                  <Text style={styles.sectionTitle}>TurnOutcomeView</Text>
                  <Text testID="outcome-reason" style={styles.body}>
                    {result().stop.code
                      ? t("console.stopReasonCode", {
                          reason: result().stop.reason,
                          code: result().stop.code ?? "",
                        })
                      : t("console.stopReason", { reason: result().stop.reason })}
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
        </Scroll>
      </View>
    </View>
  );
}
