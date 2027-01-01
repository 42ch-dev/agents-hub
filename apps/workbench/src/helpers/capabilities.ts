import type {
  AdaptationView, CapabilitySupport, CapabilitySupportView, CatalogReason, CatalogTier,
  DiscoveryFailureReason, DiscoveryFailureView, DiscoveryView, HostAuthStatus, ProfileBindingView,
  ProviderKind, PureReasoningSupportView, StructuredShotSupportView,
} from "agents-hub";
import { t } from "nsh/i18n";
import { styles } from "../theme/styles";
import type { Profile, ProfileFilter, Selection } from "./format";

export type AdaptationStatus = "ready" | "unadapted" | "probe_failed";
type AdaptationTone = "good" | "bad";
type AdaptationControls = { probe: boolean; session: boolean };
type TaskKey = keyof CapabilitySupportView | keyof PureReasoningSupportView | keyof StructuredShotSupportView;

export const ADAPTATION_ORDER: AdaptationStatus[] = ["ready", "unadapted", "probe_failed"];
export const PROFILE_ORDER: Profile[] = ["agentic", "structured_shot", "pure_reasoning"];
export const ADAPTATION_TONES: Record<AdaptationStatus, AdaptationTone> = { ready: "good", unadapted: "bad", probe_failed: "bad" };
const PROFILE_TASK_KEYS: Record<Profile, readonly TaskKey[]> = {
  agentic: ["streaming", "cancel", "permissionPolicy", "mcpInjection", "resume"],
  pure_reasoning: ["streaming", "zeroToolSeal", "destinationAttestation"],
  structured_shot: ["streaming", "cancel", "outputSchema"],
};
export const ADAPTATION_REASONS: Record<AdaptationStatus, string[]> = {
  ready: ["none"],
  unadapted: ["not_installed", "driver_not_registered"],
  probe_failed: ["untrusted_file", "discovery_probe_failed"],
};

export function normalizeAdaptationStatus(status: string | null | undefined): AdaptationStatus | null {
  if (!status) return null;
  return status in ADAPTATION_TONES ? (status as AdaptationStatus) : "unadapted";
}

export function adaptationLabel(status: string | null | undefined): string {
  switch (normalizeAdaptationStatus(status) ?? "unadapted") {
    case "ready": return t("legend.status.ready");
    case "probe_failed": return t("legend.status.probe_failed");
    default: return t("legend.status.unadapted");
  }
}

export function adaptationCopy(status: string, reason: string): string {
  switch (normalizeAdaptationStatus(status)) {
    case "ready": return t("adaptation.reason.none");
    case "unadapted":
      return reason === "not_installed" ? t("adaptation.reason.not_installed") : t("adaptation.reason.driver_not_registered");
    case "probe_failed":
      return reason === "untrusted_file" ? t("adaptation.reason.untrusted_file") : t("adaptation.reason.discovery_probe_failed");
    default: return t("adaptation.reason.driver_not_registered");
  }
}

export function adaptationControls(status: string | null): AdaptationControls {
  const normalized = normalizeAdaptationStatus(status);
  return { probe: normalized === "ready" || normalized === "probe_failed", session: normalized === "ready" };
}

export function resolveSpelling(discovery: DiscoveryView | null, spelling: string): string {
  return discovery?.spellings?.find((row) => row.spelling === spelling)?.entry ?? spelling;
}

export function adaptationFor(discovery: DiscoveryView | null, spelling: string): AdaptationView | null {
  const entry = resolveSpelling(discovery, spelling);
  return discovery?.adaptations.find((item) => item.entry === entry) ?? null;
}

export function unobservedSupport(): CapabilitySupportView {
  return { streaming: "unobserved", cancel: "unobserved", permissionPolicy: "unobserved", mcpInjection: "unobserved", resume: "unobserved" };
}
export function unobservedPureReasoningSupport(): PureReasoningSupportView {
  return { zeroToolSeal: "unobserved", destinationAttestation: "unobserved" };
}
export function unobservedStructuredShotSupport(): StructuredShotSupportView { return { outputSchema: "unobserved" }; }

export function bindingsForProfile(adaptation: AdaptationView | null, profile: Profile): ProfileBindingView[] {
  return adaptation ? adaptation.profileBindings.filter((row) => row.profile === profile) : [];
}

export const defaultBindingIdForProfile = (adaptation: AdaptationView | null, profile: Profile): string | null =>
  bindingForProfile(adaptation, profile)?.binding ?? null;

export function bindingForProfile(
  adaptation: AdaptationView | null, profile: Profile, bindingId?: string | null,
): ProfileBindingView | null {
  const candidates = bindingsForProfile(adaptation, profile);
  if (candidates.length === 0) return null;
  if (bindingId) return candidates.find((row) => row.binding === bindingId) ?? null;
  return candidates.find((row) => row.status === "ready") ?? candidates[0];
}

export function catalogTierLabel(tier: CatalogTier): string {
  return t(`catalog.tier.${tier}`);
}

export function catalogReasonLabel(reason: CatalogReason | null | undefined): string {
  return reason ? t(`catalog.reason.${reason}`) : "";
}

export function providerKindLabel(kind: ProviderKind): string {
  return kind === "host_managed" ? t("catalog.providerKind.host_managed") : t("catalog.providerKind.real");
}

export function hostAuthLabel(status: HostAuthStatus): string {
  return t(`inspector.hostAuth.${status}`);
}
export function hostAuthToneStyle(status: HostAuthStatus) {
  return status === "ready" ? styles.tagGood : status === "unavailable" ? styles.tagWarn : styles.tagNeutral;
}
export function hostAuthTextStyle(status: HostAuthStatus) {
  return status === "ready" ? styles.tagTextGood : status === "unavailable" ? styles.tagTextWarn : styles.tagTextNeutral;
}

export function primaryProfile(profiles: readonly Profile[]): Profile {
  return profiles[0] ?? PROFILE_ORDER[0];
}

export function inspectorProfile(filter: ProfileFilter, supportedProfiles: readonly Profile[] | null | undefined): Profile {
  if (filter !== "all" && (supportedProfiles == null || supportedProfiles.includes(filter))) return filter;
  return primaryProfile(supportedProfiles ?? []);
}

export function resolveInspectorProfile(
  filter: ProfileFilter, supportedProfiles: readonly Profile[] | null | undefined,
  adaptation?: AdaptationView | null,
): Profile {
  return filter !== "all" && bindingForProfile(adaptation ?? null, filter)
    ? filter : inspectorProfile(filter, supportedProfiles);
}

export type CanonicalRuntimeRow = { entry: string; handle: string; aliases: string[]; adaptation: AdaptationView | null };
export type BucketRow = {
  spelling: string; entry: string; aliases: string[];
  adaptation: AdaptationView | null; failureReason?: DiscoveryFailureReason | null;
};
export type AttentionRow = BucketRow & { bucket: "untrusted" | "probeFailed" };

export function discoveryFailureForEntry(
  discovery: DiscoveryView | null, entry: string | null | undefined,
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
  return t(`discovery.failureReason.${reason}`);
}

function aliasesForEntry(discovery: DiscoveryView, entry: string): string[] {
  const aliases: string[] = [];
  for (const row of discovery.spellings ?? []) {
    if (row.entry !== entry || row.spelling === entry || aliases.includes(row.spelling)) continue;
    aliases.push(row.spelling);
  }
  return aliases;
}

export function filterRowsByProfile<T extends { adaptation: AdaptationView | null }>(
  rows: readonly T[], filter: ProfileFilter,
): T[] {
  return filter === "all" ? [...rows] : rows.filter((row) => (row.adaptation?.supportedProfiles ?? []).includes(filter));
}

export function runtimeProfileGroups(discovery: DiscoveryView | null, filter: ProfileFilter) {
  const rows = canonicalRuntimeRows(discovery);
  return PROFILE_ORDER.map((profile) => ({
    profile,
    rows: rows.filter((row) => {
      const supported = row.adaptation?.supportedProfiles ?? [];
      return filter === "all" ? primaryProfile(supported) === profile : filter === profile && supported.includes(filter);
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
      entry: runtime.entry, handle: runtime.handle, aliases: aliasesForEntry(discovery, runtime.entry),
      adaptation: discovery.adaptations.find((item) => item.entry === runtime.entry) ?? null,
    });
  }
  return rows;
}

type BucketKind = "notInstalled" | "untrusted" | "probeFailed";

function bucketAdaptation(bucket: BucketKind, entry: string, adaptation: AdaptationView | null): AdaptationView | null {
  if (adaptation && adaptation.status !== "ready") return adaptation;
  const fallback = bucket === "notInstalled" ? "not_installed" : bucket === "untrusted" ? "untrusted_file" : "discovery_probe_failed";
  return {
    entry,
    status: bucket === "notInstalled" ? "unadapted" : "probe_failed",
    reason: adaptation?.reason && adaptation.reason !== "none" ? adaptation.reason : fallback,
    supportedProfiles: adaptation?.supportedProfiles ?? [],
    profileBindings: adaptation?.profileBindings ?? [],
    catalogAvailable: adaptation?.catalogAvailable ?? false,
    catalogSource: adaptation?.catalogSource ?? null,
    catalogTier: adaptation?.catalogTier ?? "unavailable",
    catalogReason: adaptation ? (adaptation.catalogReason ?? null) : "no_recipe",
  };
}

export function canonicalBucketRows(discovery: DiscoveryView | null, bucket: BucketKind): BucketRow[] {
  if (!discovery) return [];
  const verified = new Set(discovery.runtimes.map((runtime) => runtime.entry));
  const seen = new Set<string>();
  const rows: BucketRow[] = [];
  const failureReasons = bucket === "probeFailed" ? (discovery.probeFailedReasons ?? []) : bucket === "untrusted" ? (discovery.untrustedReasons ?? []) : [];
  for (const rawSpelling of discovery[bucket]) {
    const entry = resolveSpelling(discovery, rawSpelling);
    if (verified.has(entry) || seen.has(entry)) continue;
    seen.add(entry);
    const failureReason = failureReasons.find((row) => resolveSpelling(discovery, row.entry) === entry)?.reason;
    rows.push({
      spelling: entry, entry, aliases: aliasesForEntry(discovery, entry),
      adaptation: bucketAdaptation(bucket, entry, discovery.adaptations.find((item) => item.entry === entry) ?? null),
      ...(failureReason ? { failureReason } : {}),
    });
  }
  return rows;
}

export const bucketRows = canonicalBucketRows;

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
  const adaptation = adaptationFor(discovery, spelling);
  if (discovery.runtimes.some((runtime) => runtime.entry === entry)) return adaptation;
  for (const bucket of ["notInstalled", "untrusted", "probeFailed"] as const) {
    if (discovery[bucket].some((raw) => resolveSpelling(discovery, raw) === entry)) {
      return bucketAdaptation(bucket, entry, adaptation);
    }
  }
  return adaptation;
}

export function selectionAdaptationFor(discovery: DiscoveryView | null, selection: Selection | null): AdaptationView | null {
  return selection ? selectionAdaptation(discovery, selection.spelling) : null;
}

export function probeMode(status: string | null, hasHandle: boolean, reason?: string | null): "probe" | "retry" | "disabled" {
  if (!adaptationControls(status).probe) return "disabled";
  if (hasHandle) return "probe";
  return normalizeAdaptationStatus(status) === "probe_failed" && reason !== "untrusted_file" ? "retry" : "disabled";
}

export type ReasonCategory =
  | "supported" | "not-implemented" | "protocol-unsupported" | "unobserved" | "failed" | "not-installed";
export type UserTaskRow = { key: string; technicalId: string; label: string; status: "supported" | "blocked"; category: ReasonCategory };
type TaskSupport = CapabilitySupportView & PureReasoningSupportView & StructuredShotSupportView;

export function taskReasonCategory(support: CapabilitySupport | null | undefined): ReasonCategory {
  switch (support) {
    case "supported": return "supported";
    case "not_implemented": return "not-implemented";
    case "protocol_unsupported": return "protocol-unsupported";
    default: return "unobserved";
  }
}

function taskLabel(key: TaskKey): string {
  return t(`inspector.tasks.${key}`);
}

export function categoryLabel(category: ReasonCategory): string {
  switch (category) {
    case "supported": return "✓";
    case "not-implemented": return t("inspector.categories.notImplemented");
    case "protocol-unsupported": return t("inspector.categories.protocolUnsupported");
    case "unobserved": return t("inspector.categories.unobserved");
    case "failed": return t("inspector.categories.failed");
    case "not-installed": return t("inspector.categories.notInstalled");
  }
}

export function categoryToneStyle(category: ReasonCategory) {
  return category === "supported" ? styles.tagGood : category === "unobserved" ? styles.tagWarn : category === "failed" ? styles.tagBad : styles.tagNeutral;
}
export function categoryTextStyle(category: ReasonCategory) {
  return category === "supported" ? styles.tagTextGood : category === "unobserved" ? styles.tagTextWarn : category === "failed" ? styles.tagTextBad : styles.tagTextNeutral;
}

function combineSupport(
  support: CapabilitySupportView | TaskSupport | null | undefined,
  pureSupport?: PureReasoningSupportView | null,
  structuredShotSupport?: StructuredShotSupportView | null,
): Partial<TaskSupport> | null {
  if (!support && !pureSupport && !structuredShotSupport) return null;
  return {
    streaming: support?.streaming ?? "unobserved",
    cancel: support?.cancel ?? "unobserved",
    permissionPolicy: support?.permissionPolicy ?? "unobserved",
    mcpInjection: support?.mcpInjection ?? "unobserved",
    resume: support?.resume ?? "unobserved",
    zeroToolSeal: pureSupport?.zeroToolSeal ?? (support as Partial<TaskSupport>)?.zeroToolSeal ?? "unobserved",
    destinationAttestation: pureSupport?.destinationAttestation ?? (support as Partial<TaskSupport>)?.destinationAttestation ?? "unobserved",
    outputSchema: structuredShotSupport?.outputSchema ?? (support as Partial<TaskSupport>)?.outputSchema ?? "unobserved",
  };
}

export function capabilityTasks(
  support: CapabilitySupportView | TaskSupport | null, profile: Profile = "agentic",
  overrideCategory: ReasonCategory | null = null, pureSupport?: PureReasoningSupportView | null,
  structuredShotSupport?: StructuredShotSupportView | null,
): UserTaskRow[] {
  const combined = combineSupport(support, pureSupport, structuredShotSupport);
  return PROFILE_TASK_KEYS[profile].map((key) => {
    const category = overrideCategory ?? taskReasonCategory(combined?.[key] as CapabilitySupport | undefined);
    return { key, technicalId: key, label: taskLabel(key), status: category === "supported" ? "supported" : "blocked", category };
  });
}

export function capabilitySummary(
  support: CapabilitySupportView | TaskSupport | null, profile: Profile = "agentic",
  overrideCategory: ReasonCategory | null = null, pureSupport?: PureReasoningSupportView | null,
  structuredShotSupport?: StructuredShotSupportView | null,
): { ready: boolean; supported: number; total: number } {
  const rows = capabilityTasks(support, profile, null, pureSupport, structuredShotSupport);
  if (overrideCategory) return { ready: false, supported: 0, total: rows.length };
  const combined = combineSupport(support, pureSupport, structuredShotSupport);
  if (!combined) return { ready: false, supported: 0, total: rows.length };
  return {
    ready: taskReasonCategory(combined.streaming) === "supported",
    supported: rows.filter((row) => row.category === "supported").length,
    total: rows.length,
  };
}

type CapabilityTableRow = { key: string; technicalId: string; label: string; onText: string; offText: string };

function capabilityTableRow(key: TaskKey): CapabilityTableRow {
  return {
    key, technicalId: key,
    label: t(`capabilities.${key}.label`), onText: t(`capabilities.${key}.on`), offText: t(`capabilities.${key}.off`),
  };
}

export const BINDING_FLAG_ROWS = [
  { flag: "supportsMultimodal", testID: "multimodal", labelKey: "inspector.multimodal" },
  { flag: "supportsSteering", testID: "steering", labelKey: "inspector.steering" },
  { flag: "supportsSandboxPolicy", testID: "sandbox-policy", labelKey: "inspector.sandboxPolicy" },
  { flag: "supportsInstructions", testID: "instructions", labelKey: "inspector.instructions" },
  { flag: "supportsMaxTurns", testID: "max-turns", labelKey: "inspector.maxTurns" },
  { flag: "supportsPersistSession", testID: "persist-session", labelKey: "inspector.persistSession" },
  { flag: "supportsSessionEnv", testID: "session-env", labelKey: "inspector.sessionEnv" },
  { flag: "supportsSetModel", testID: "set-model", labelKey: "inspector.setModel" },
  { flag: "supportsInteractiveApproval", testID: "interactive-approval", labelKey: "inspector.interactiveApproval" },
] as const;

export function capabilityTableRows(profile: Profile = "agentic"): CapabilityTableRow[] {
  return PROFILE_TASK_KEYS[profile].map(capabilityTableRow);
}
