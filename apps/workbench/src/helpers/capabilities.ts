import type {
  AdaptationView,
  CapabilitySupport,
  CapabilitySupportView,
  CapabilityView,
  DiscoveryView,
  PureReasoningSupportView,
} from "agents-hub";
import { t } from "nsh/i18n";
import { styles } from "../theme/styles";
import type { Profile, ProfileFilter, Selection } from "./format";

export const ADAPTATION_ORDER: AdaptationStatus[] = ["ready", "unadapted", "probe_failed"];
export const PROFILE_ORDER: Profile[] = ["agentic", "one_shot", "pure_reasoning"];

export type AdaptationStatus = "ready" | "unadapted" | "probe_failed";
export type AdaptationTone = "good" | "bad";
export type AdaptationControls = { probe: boolean; session: boolean };

export const ADAPTATION_TONES: Record<AdaptationStatus, AdaptationTone> = {
  ready: "good",
  unadapted: "bad",
  probe_failed: "bad",
};

export function normalizeAdaptationStatus(status: string | null | undefined): AdaptationStatus | null {
  if (!status) return null;
  return status in ADAPTATION_TONES ? (status as AdaptationStatus) : "unadapted";
}

export function adaptationLabel(status: string | null | undefined): string {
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

export const ADAPTATION_REASONS: Record<AdaptationStatus, string[]> = {
  ready: ["none"],
  unadapted: ["not_installed", "driver_not_registered"],
  probe_failed: ["untrusted_file", "discovery_probe_failed"],
};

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

export function unobservedSupport(): CapabilitySupportView {
  return {
    streaming: "unobserved",
    cancel: "unobserved",
    permissionPolicy: "unobserved",
    mcpInjection: "unobserved",
    resume: "unobserved",
  };
}

export function unobservedPureReasoningSupport(): PureReasoningSupportView {
  return {
    zeroToolSeal: "unobserved",
    destinationAttestation: "unobserved",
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

export function primaryProfile(profiles: readonly Profile[]): Profile {
  return profiles[0] ?? PROFILE_ORDER[0];
}

export function filterRowsByProfile<T extends { adaptation: AdaptationView | null }>(
  rows: readonly T[],
  filter: ProfileFilter,
): T[] {
  if (filter === "all") return [...rows];
  return rows.filter((row) => (row.adaptation?.supportedProfiles ?? []).includes(filter));
}

export function runtimeProfileGroups(
  discovery: DiscoveryView | null,
  filter: ProfileFilter,
): { profile: Profile; rows: CanonicalRuntimeRow[] }[] {
  const rows = canonicalRuntimeRows(discovery);
  return PROFILE_ORDER.map((profile) => ({
    profile,
    rows: rows.filter((row) => {
      const supported = row.adaptation?.supportedProfiles ?? [];
      return filter === "all"
        ? primaryProfile(supported) === profile
        : filter === profile && supported.includes(filter);
    }),
  })).filter((group) => group.rows.length > 0);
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
      supportedProfiles: adaptation?.supportedProfiles ?? [],
      pureReasoningSupport: adaptation?.pureReasoningSupport ?? unobservedPureReasoningSupport(),
    };
  }
  const fallback = bucket === "untrusted" ? "untrusted_file" : "discovery_probe_failed";
  const reason = adaptation?.reason && adaptation.reason !== "none" ? adaptation.reason : fallback;
  return {
    entry,
    status: "probe_failed",
    reason,
    support: adaptation?.support ?? unobservedSupport(),
    supportedProfiles: adaptation?.supportedProfiles ?? [],
    pureReasoningSupport: adaptation?.pureReasoningSupport ?? unobservedPureReasoningSupport(),
  };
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

export function attentionReason(row: AttentionRow): "untrusted_file" | "discovery_probe_failed" {
  const reason = row.adaptation?.reason;
  if (reason === "untrusted_file" || reason === "discovery_probe_failed") return reason;
  return row.bucket === "untrusted" ? "untrusted_file" : "discovery_probe_failed";
}

export function selectionAdaptation(discovery: DiscoveryView | null, spelling: string): AdaptationView | null {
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

export function selectionAdaptationFor(
  discovery: DiscoveryView | null,
  selection: Selection | null,
): AdaptationView | null {
  return selection ? selectionAdaptation(discovery, selection.spelling) : null;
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
type TaskSupportKey = SupportCapability | keyof PureReasoningSupportView;
export type TaskSupport = CapabilitySupportView & PureReasoningSupportView;

const TASK_SUPPORT_KEYS: TaskSupportKey[] = [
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

export function categoryToneStyle(category: ReasonCategory) {
  if (category === "supported") return styles.tagGood;
  if (category === "unobserved") return styles.tagWarn;
  if (category === "failed") return styles.tagBad;
  return styles.tagNeutral;
}

export function categoryTextStyle(category: ReasonCategory) {
  if (category === "supported") return styles.tagTextGood;
  if (category === "unobserved") return styles.tagTextWarn;
  if (category === "failed") return styles.tagTextBad;
  return styles.tagTextNeutral;
}

export function combineSupport(
  support: CapabilitySupportView | TaskSupport | null | undefined,
  pureSupport?: PureReasoningSupportView | null,
): TaskSupport | null {
  if (!support && !pureSupport) return null;
  const base = support ?? unobservedSupport();
  const candidate = support as Partial<TaskSupport> | null | undefined;
  const pure = pureSupport ?? {
    zeroToolSeal: candidate?.zeroToolSeal ?? "unobserved",
    destinationAttestation: candidate?.destinationAttestation ?? "unobserved",
  };
  return {
    streaming: base.streaming,
    cancel: base.cancel,
    zeroToolSeal: pure.zeroToolSeal,
    destinationAttestation: pure.destinationAttestation,
    permissionPolicy: base.permissionPolicy,
    mcpInjection: base.mcpInjection,
    resume: base.resume,
  };
}

const TASK_DEFINITIONS: {
  key: string;
  technicalId: string;
  components: TaskSupportKey[];
}[] = [
  {
    key: "pureReasoning",
    technicalId: "pureReasoning",
    components: ["streaming", "zeroToolSeal", "destinationAttestation"],
  },
  { key: "agentic", technicalId: "agentic", components: ["streaming", "cancel"] },
  ...TASK_SUPPORT_KEYS.map((key) => ({ key, technicalId: key, components: [key] })),
];

export function capabilityTasks(
  capabilities: CapabilityView | null,
  support: CapabilitySupportView | TaskSupport | null,
  supportedProfiles: readonly Profile[] | null = null,
  overrideCategory: ReasonCategory | null = null,
  pureSupport?: PureReasoningSupportView | null,
): UserTaskRow[] {
  void capabilities;
  const combined = combineSupport(support, pureSupport);
  return TASK_DEFINITIONS.map((definition) => {
    // Agentic is only admitted when the DTO says the runtime supports it.
    const admissionBlocked: ReasonCategory | null =
      definition.key === "agentic" &&
      supportedProfiles !== null &&
      !supportedProfiles.includes("agentic")
        ? "protocol-unsupported"
        : null;
    const category =
      overrideCategory ??
      admissionBlocked ??
      strongestCategory(
        definition.components.map((component) =>
          taskReasonCategory(combined ? combined[component] : null),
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
  support: CapabilitySupportView | TaskSupport | null,
  supportedProfiles?: readonly Profile[] | null,
  overrideCategory: ReasonCategory | null = null,
  pureSupport?: PureReasoningSupportView | null,
): { ready: boolean; supported: number; total: number } {
  void capabilities;
  void supportedProfiles;
  const total = TASK_SUPPORT_KEYS.length;
  if (
    overrideCategory === "failed" ||
    overrideCategory === "not-installed" ||
    overrideCategory === "not-implemented"
  ) {
    return { ready: false, supported: 0, total };
  }
  const combined = combineSupport(support, pureSupport);
  if (!combined) return { ready: false, supported: 0, total };
  const supported = TASK_SUPPORT_KEYS.filter(
    (key) => taskReasonCategory(combined[key]) === "supported",
  ).length;
  return {
    ready: taskReasonCategory(combined.streaming) === "supported",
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
