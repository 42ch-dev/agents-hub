import type {
  ContentBlockView,
  DestinationView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ModelView,
  PermissionMode,
  ProviderView,
  RefusalCode,
  RuntimeView,
} from "agents-hub";
import { t } from "nsh/i18n";

export type ExecutionMode = "real" | "loopback";
export type Profile = "agentic" | "pure_reasoning" | "structured_shot";
export type ProfileFilter = "all" | Profile;
export type PolicyChoice = "none" | "denyAll" | "default" | "allowAll" | "interactive";
export type BucketName = "runtimes" | "notInstalled" | "untrusted" | "probeFailed" | "attention";

export const MAX_FRAMES = 500;

export type SessionInfo = {
  entry: string;
  handle: string;
  profile: Profile;
  binding: string | null;
  mode: PermissionMode | null;
};

export type Selection = {
  entry: string;
  spelling: string;
  handle: string | null;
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

export function fixtureConsent(): DestinationView {
  return {
    provider: "fixture",
    modelId: "fixture-model",
    api: "fixture",
    baseUrl: "https://fixture.invalid",
  };
}

export function realDefaults(): DestinationView {
  return {
    provider: "",
    modelId: "",
    api: "",
    baseUrl: "",
  };
}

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

export function isLoopbackUrl(url: string): boolean {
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
  if (loopbackOnly && parsed.hostname !== "127.0.0.1" && parsed.hostname !== "localhost") {
    return t("catalog.invalidLoopback");
  }
  return null;
}

export function entryProfiles(discovery: DiscoveryView | null, entry: string | null): Profile[] {
  if (!discovery || entry === null) return [];
  const resolved = discovery.spellings?.find((row) => row.spelling === entry)?.entry ?? entry;
  return discovery.adaptations.find((item) => item.entry === resolved)?.supportedProfiles ?? [];
}

export function zeroCostBlock(
  mode: ExecutionMode,
  entry: string | null,
  profile: Profile,
  consent: DestinationView,
  profiles: readonly Profile[],
): string | null {
  if (mode !== "loopback") return null;
  const copy = t("policy.zeroCostGuard");
  if (entry === null) return copy;
  if (isFixtureEntry(entry)) return profiles.includes(profile) ? null : copy;
  if (profile === "pure_reasoning" && profiles.includes("pure_reasoning") && isLoopbackUrl(consent.baseUrl)) {
    return null;
  }
  return copy;
}

export function catalogDestination(providerId: string, model: ModelView): DestinationView {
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
    case "host_managed_destination":
      return t("readonly_reason.host_managed_destination");
    default:
      return readonlyReason;
  }
}

export function catalogReadonlyCopy(readonlyReason: string | null): string {
  return t("catalog.readonly", { reason: readonlyReasonCopy(readonlyReason) });
}

export function isFixtureEntry(entry: string): boolean {
  return entry.startsWith("fixture-");
}

export function allowedRuntimes(mode: ExecutionMode, discovery: DiscoveryView | null): RuntimeView[] {
  if (!discovery) return [];
  if (mode === "real") return discovery.runtimes.filter((runtime) => !isFixtureEntry(runtime.entry));
  const list = discovery.runtimes.filter(
    (runtime) =>
      runtime.entry === "fixture-scripted" ||
      entryProfiles(discovery, runtime.entry).includes("pure_reasoning"),
  );
  return [...list].sort((a, b) => {
    if (a.entry === "fixture-scripted" && b.entry !== "fixture-scripted") return -1;
    if (b.entry === "fixture-scripted" && a.entry !== "fixture-scripted") return 1;
    return 0;
  });
}

export function handlePrefix(handle: string): string {
  return handle.length > 11 ? `${handle.slice(0, 11)}…` : handle;
}

export function frameDetail(frame: FrameView): string {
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
    case "plan":
      return frame.text;
  }
}

export function isBase64Data(value: string): boolean {
  const trimmed = value.trim();
  return (
    trimmed.length > 0 &&
    trimmed.length % 4 === 0 &&
    /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(trimmed)
  );
}

export function validateAttachment(block: ContentBlockView): string | null {
  switch (block.type) {
    case "text":
      return block.text.trim() === "" ? t("console.attachmentTextRequired") : null;
    case "image_base64":
      if (block.mediaType.trim() === "") return t("console.attachmentMediaTypeRequired");
      if (block.data.trim() === "") return t("console.attachmentDataRequired");
      return isBase64Data(block.data) ? null : t("console.attachmentInvalidBase64");
    case "image_path":
      return block.path.trim() === "" ? t("console.attachmentPathRequired") : null;
    case "file_ref":
      return block.path.trim() === "" ? t("console.attachmentPathRequired") : null;
  }
}

export function attachmentSummary(block: ContentBlockView): string {
  switch (block.type) {
    case "text":
      return block.text;
    case "image_base64":
      return `${block.mediaType} · ${block.data.length}`;
    case "image_path":
      return block.path;
    case "file_ref":
      return block.mimeType ? `${block.path} (${block.mimeType})` : block.path;
  }
}

export function refusalCopy(code: RefusalCode): string {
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
    case "HOST_AUTH_UNAVAILABLE":
      return t("refusal.HOST_AUTH_UNAVAILABLE");
    case "INTERNAL":
      return t("refusal.INTERNAL");
    case "RATE_LIMITED":
      return t("refusal.RATE_LIMITED");
    case "QUOTA_EXCEEDED":
      return t("refusal.QUOTA_EXCEEDED");
    case "MODEL_NOT_FOUND":
      return t("refusal.MODEL_NOT_FOUND");
    case "CONTEXT_OVERFLOW":
      return t("refusal.CONTEXT_OVERFLOW");
  }
}

export function executionModeCopy(mode: ExecutionMode): string {
  return mode === "real" ? t("mode.realCopy") : t("mode.loopbackCopy");
}

export function loopbackHelperCopy(): string {
  const baseUrl = envString("AGENTS_HUB_LOOPBACK_BASE_URL") || "http://127.0.0.1:43117/v1";
  const model = envString("AGENTS_HUB_LOOPBACK_MODEL") || "synthetic-model";
  return t("mode.loopbackHelper", { baseUrl, model });
}

type CatalogProviderEntry = { index: number; provider: ProviderView };

function catalogProviderMatches(provider: ProviderView, needle: string): boolean {
  return (
    provider.id.toLowerCase().includes(needle) ||
    (provider.displayName?.toLowerCase().includes(needle) ?? false)
  );
}

function catalogModelMatches(model: ModelView, needle: string): boolean {
  return (
    model.modelId.toLowerCase().includes(needle) ||
    (model.displayName?.toLowerCase().includes(needle) ?? false)
  );
}

export function filteredCatalogProviderEntries(
  catalog: ModelCatalogView,
  query: string,
): CatalogProviderEntry[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return catalog.providers.map((provider, index) => ({ index, provider }));
  const result: CatalogProviderEntry[] = [];
  catalog.providers.forEach((provider, index) => {
    const providerMatch = catalogProviderMatches(provider, needle);
    const models = providerMatch
      ? provider.models
      : provider.models.filter((model) => catalogModelMatches(model, needle));
    if (providerMatch || models.length > 0) {
      result.push({ index, provider: { ...provider, models } });
    }
  });
  return result;
}

export function filteredCatalogProviders(catalog: ModelCatalogView, query: string): ProviderView[] {
  return filteredCatalogProviderEntries(catalog, query).map((entry) => entry.provider);
}

export function catalogProviderCount(provider: ProviderView, query: string): number {
  const needle = query.trim().toLowerCase();
  if (!needle || catalogProviderMatches(provider, needle)) return provider.models.length;
  return provider.models.filter((model) => catalogModelMatches(model, needle)).length;
}
