import type {
  AdaptationView,
  CapabilitySupport,
  CapabilitySupportView,
  CatalogReason,
  CatalogTier,
  DiscoveryFailureReason,
  DiscoveryFailureView,
  DiscoveryView,
  HostAuthStatus,
  ProfileBindingView,
  ProviderKind,
  PureReasoningSupportView,
  StructuredShotSupportView,
} from "agents-hub";
import { t } from "nsh/i18n";
import { styles } from "../theme/styles";
import type { Profile, ProfileFilter, Selection } from "./format";

export const ADAPTATION_ORDER: AdaptationStatus[] = ["ready", "unadapted", "probe_failed"];
export const PROFILE_ORDER: Profile[] = ["agentic", "structured_shot", "pure_reasoning"];
type TaskKey =
  | keyof CapabilitySupportView
  | keyof PureReasoningSupportView
  | keyof StructuredShotSupportView;
const AGENTIC_CORE_KEYS: TaskKey[] = [
  "streaming",
  "cancel",
  "permissionPolicy",
  "mcpInjection",
  "resume",
];
const PURE_REASONING_TASK_KEYS: TaskKey[] = [
  "streaming",
  "zeroToolSeal",
  "destinationAttestation",
];
const STRUCTURED_SHOT_TASK_KEYS: TaskKey[] = ["streaming", "cancel", "outputSchema"];
const PROFILE_TASK_KEYS: Record<Profile, readonly TaskKey[]> = {
  agentic: AGENTIC_CORE_KEYS,
  pure_reasoning: PURE_REASONING_TASK_KEYS,
  structured_shot: STRUCTURED_SHOT_TASK_KEYS,
};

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

export function unobservedStructuredShotSupport(): StructuredShotSupportView {
  return {
    outputSchema: "unobserved",
  };
}

export function bindingsForProfile(
  adaptation: AdaptationView | null,
  profile: Profile,
): ProfileBindingView[] {
  if (!adaptation) return [];
  return adaptation.profileBindings.filter((row) => row.profile === profile);
}

export function defaultBindingIdForProfile(
  adaptation: AdaptationView | null,
  profile: Profile,
): string | null {
  const candidates = bindingsForProfile(adaptation, profile);
  if (candidates.length === 0) return null;
  return candidates.find((row) => row.status === "ready")?.binding ?? candidates[0].binding;
}

export function bindingForProfile(
  adaptation: AdaptationView | null,
  profile: Profile,
  bindingId?: string | null,
): ProfileBindingView | null {
  const candidates = bindingsForProfile(adaptation, profile);
  if (candidates.length === 0) return null;
  if (bindingId) {
    return candidates.find((row) => row.binding === bindingId) ?? null;
  }
  return candidates.find((row) => row.status === "ready") ?? candidates[0];
}

export function catalogTierLabel(tier: CatalogTier): string {
  switch (tier) {
    case "catalog":
      return t("catalog.tier.catalog");
    case "default_only":
      return t("catalog.tier.default_only");
    case "session_advertised":
      return t("catalog.tier.session_advertised");
    case "unavailable":
      return t("catalog.tier.unavailable");
  }
}

export function catalogReasonLabel(reason: CatalogReason | null | undefined): string {
  switch (reason) {
    case "no_recipe":
      return t("catalog.reason.no_recipe");
    case "driver_not_registered":
      return t("catalog.reason.driver_not_registered");
    case "source_unsupported":
      return t("catalog.reason.source_unsupported");
    case "runtime_unverified":
      return t("catalog.reason.runtime_unverified");
    case "protocol_has_no_listing":
      return t("catalog.reason.protocol_has_no_listing");
    default:
      return "";
  }
}

export function providerKindLabel(kind: ProviderKind): string {
  return kind === "host_managed" ? t("catalog.providerKind.host_managed") : t("catalog.providerKind.real");
}

export function hostAuthLabel(status: HostAuthStatus): string {
  switch (status) {
    case "ready":
      return t("inspector.hostAuth.ready");
    case "unavailable":
      return t("inspector.hostAuth.unavailable");
    default:
      return t("inspector.hostAuth.unobserved");
  }
}

export function hostAuthToneStyle(status: HostAuthStatus) {
  if (status === "ready") return styles.tagGood;
  if (status === "unavailable") return styles.tagWarn;
  return styles.tagNeutral;
}

export function hostAuthTextStyle(status: HostAuthStatus) {
  if (status === "ready") return styles.tagTextGood;
  if (status === "unavailable") return styles.tagTextWarn;
  return styles.tagTextNeutral;
}

export function resolveInspectorProfile(
  filter: ProfileFilter,
  supportedProfiles: readonly Profile[] | null | undefined,
  adaptation?: AdaptationView | null,
): Profile {
  if (filter !== "all" && bindingForProfile(adaptation ?? null, filter)) {
    return filter;
  }
  return inspectorProfile(filter, supportedProfiles);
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
  failureReason?: DiscoveryFailureReason | null;
};

export function discoveryFailureForEntry(
  discovery: DiscoveryView | null,
  entry: string | null | undefined,
): DiscoveryFailureView | null {
  if (!discovery || !entry) return null;
  const target = resolveSpelling(discovery, entry);
  for (const list of [discovery.probeFailedReasons ?? [], discovery.untrustedReasons ?? []]) {
    const match = list.find((row) => resolveSpelling(discovery, row.entry) === target);
    if (match) return match;
  }
  return null;
}

export function discoveryFailureReasonCopy(reason: DiscoveryFailureReason): string {
  switch (reason) {
    case "untrusted_executable":
      return t("discovery.failureReason.untrusted_executable");
    case "probe_batches_failed":
      return t("discovery.failureReason.probe_batches_failed");
    case "probe_timeout":
      return t("discovery.failureReason.probe_timeout");
    case "probe_exited":
      return t("discovery.failureReason.probe_exited");
    case "probe_output_limit":
      return t("discovery.failureReason.probe_output_limit");
    case "probe_spawn_failed":
      return t("discovery.failureReason.probe_spawn_failed");
    case "probe_failed":
      return t("discovery.failureReason.probe_failed");
  }
}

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

export function inspectorProfile(
  filter: ProfileFilter,
  supportedProfiles: readonly Profile[] | null | undefined,
): Profile {
  if (
    filter !== "all" &&
    (supportedProfiles === null || supportedProfiles === undefined || supportedProfiles.includes(filter))
  ) {
    return filter;
  }
  return primaryProfile(supportedProfiles ?? []);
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
      supportedProfiles: adaptation?.supportedProfiles ?? [],
      profileBindings: adaptation?.profileBindings ?? [],
      catalogAvailable: adaptation?.catalogAvailable ?? false,
      catalogSource: adaptation?.catalogSource ?? null,
      catalogTier: adaptation?.catalogTier ?? "unavailable",
      catalogReason: adaptation ? (adaptation.catalogReason ?? null) : "no_recipe",
    };
  }
  const fallback = bucket === "untrusted" ? "untrusted_file" : "discovery_probe_failed";
  const reason = adaptation?.reason && adaptation.reason !== "none" ? adaptation.reason : fallback;
  return {
    entry,
    status: "probe_failed",
    reason,
    supportedProfiles: adaptation?.supportedProfiles ?? [],
    profileBindings: adaptation?.profileBindings ?? [],
    catalogAvailable: adaptation?.catalogAvailable ?? false,
    catalogSource: adaptation?.catalogSource ?? null,
    catalogTier: adaptation?.catalogTier ?? "unavailable",
    catalogReason: adaptation ? (adaptation.catalogReason ?? null) : "no_recipe",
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
  const failureReasons =
    bucket === "probeFailed"
      ? (discovery.probeFailedReasons ?? [])
      : bucket === "untrusted"
        ? (discovery.untrustedReasons ?? [])
        : [];
  for (const rawSpelling of discovery[bucket]) {
    const entry = resolveSpelling(discovery, rawSpelling);
    if (verified.has(entry) || seen.has(entry)) continue;
    seen.add(entry);
    const failureReason = failureReasons.find(
      (row) => resolveSpelling(discovery, row.entry) === entry,
    )?.reason;
    rows.push({
      spelling: entry,
      entry,
      aliases: aliasesForEntry(discovery, entry),
      adaptation: bucketAdaptation(
        bucket,
        entry,
        discovery.adaptations.find((item) => item.entry === entry) ?? null,
      ),
      ...(failureReason ? { failureReason } : {}),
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

type TaskSupport = CapabilitySupportView & PureReasoningSupportView & StructuredShotSupportView;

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

function taskLabel(key: TaskKey): string {
  switch (key) {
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
    case "resume":
      return t("inspector.tasks.resume");
    case "outputSchema":
      return t("inspector.tasks.outputSchema");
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

function combineSupport(
  support: CapabilitySupportView | TaskSupport | null | undefined,
  pureSupport?: PureReasoningSupportView | null,
  structuredShotSupport?: StructuredShotSupportView | null,
): TaskSupport | null {
  if (!support && !pureSupport && !structuredShotSupport) return null;
  const base = support ?? unobservedSupport();
  const candidate = support as Partial<TaskSupport> | null | undefined;
  const pure = pureSupport ?? {
    zeroToolSeal: candidate?.zeroToolSeal ?? "unobserved",
    destinationAttestation: candidate?.destinationAttestation ?? "unobserved",
  };
  const structuredShot = structuredShotSupport ?? {
    outputSchema: candidate?.outputSchema ?? "unobserved",
  };
  return {
    streaming: base.streaming,
    cancel: base.cancel,
    zeroToolSeal: pure.zeroToolSeal,
    destinationAttestation: pure.destinationAttestation,
    permissionPolicy: base.permissionPolicy,
    mcpInjection: base.mcpInjection,
    resume: base.resume,
    outputSchema: structuredShot.outputSchema,
  };
}

export function capabilityTasks(
  support: CapabilitySupportView | TaskSupport | null,
  profile: Profile = "agentic",
  overrideCategory: ReasonCategory | null = null,
  pureSupport?: PureReasoningSupportView | null,
  structuredShotSupport?: StructuredShotSupportView | null,
): UserTaskRow[] {
  const combined = combineSupport(support, pureSupport, structuredShotSupport);
  return PROFILE_TASK_KEYS[profile].map((key) => {
    const category =
      overrideCategory ?? taskReasonCategory(combined ? combined[key] : null);
    return {
      key,
      technicalId: key,
      label: taskLabel(key),
      status: category === "supported" ? "supported" : "blocked",
      category,
    };
  });
}

export function capabilitySummary(
  support: CapabilitySupportView | TaskSupport | null,
  profile: Profile = "agentic",
  overrideCategory: ReasonCategory | null = null,
  pureSupport?: PureReasoningSupportView | null,
  structuredShotSupport?: StructuredShotSupportView | null,
): { ready: boolean; supported: number; total: number } {
  const rows = capabilityTasks(support, profile, null, pureSupport, structuredShotSupport);
  const total = rows.length;
  if (overrideCategory) {
    return { ready: false, supported: 0, total };
  }
  const combined = combineSupport(support, pureSupport, structuredShotSupport);
  if (!combined) return { ready: false, supported: 0, total };
  const supported = rows.filter((row) => row.category === "supported").length;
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

function capabilityTableRow(key: TaskKey): CapabilityTableRow {
  switch (key) {
    case "streaming":
      return {
        key,
        technicalId: key,
        label: t("capabilities.streaming.label"),
        onText: t("capabilities.streaming.on"),
        offText: t("capabilities.streaming.off"),
      };
    case "cancel":
      return {
        key,
        technicalId: key,
        label: t("capabilities.cancel.label"),
        onText: t("capabilities.cancel.on"),
        offText: t("capabilities.cancel.off"),
      };
    case "permissionPolicy":
      return {
        key,
        technicalId: key,
        label: t("capabilities.permissionPolicy.label"),
        onText: t("capabilities.permissionPolicy.on"),
        offText: t("capabilities.permissionPolicy.off"),
      };
    case "mcpInjection":
      return {
        key,
        technicalId: key,
        label: t("capabilities.mcpInjection.label"),
        onText: t("capabilities.mcpInjection.on"),
        offText: t("capabilities.mcpInjection.off"),
      };
    case "resume":
      return {
        key,
        technicalId: key,
        label: t("capabilities.resume.label"),
        onText: t("capabilities.resume.on"),
        offText: t("capabilities.resume.off"),
      };
    case "zeroToolSeal":
      return {
        key,
        technicalId: key,
        label: t("capabilities.zeroToolSeal.label"),
        onText: t("capabilities.zeroToolSeal.on"),
        offText: t("capabilities.zeroToolSeal.off"),
      };
    case "destinationAttestation":
      return {
        key,
        technicalId: key,
        label: t("capabilities.destinationAttestation.label"),
        onText: t("capabilities.destinationAttestation.on"),
        offText: t("capabilities.destinationAttestation.off"),
      };
    case "outputSchema":
      return {
        key,
        technicalId: key,
        label: t("capabilities.outputSchema.label"),
        onText: t("capabilities.outputSchema.on"),
        offText: t("capabilities.outputSchema.off"),
      };
  }
}

export function capabilityTableRows(profile: Profile = "agentic"): CapabilityTableRow[] {
  return PROFILE_TASK_KEYS[profile].map(capabilityTableRow);
}
