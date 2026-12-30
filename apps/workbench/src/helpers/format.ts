import type {
  ContentBlockView, DestinationView, DiscoveryView, FrameView, ModelCatalogView, ModelView,
  PermissionMode, ProviderView, RecoveryClass, RefusalCode, RefusalView, RuntimeView,
  TrustFailureReason,
} from "agents-hub";
import { t } from "nsh/i18n";

export type ExecutionMode = "real" | "loopback";
export type Profile = "agentic" | "pure_reasoning" | "structured_shot";
export type ProfileFilter = "all" | Profile;
export type PolicyChoice = "none" | "denyAll" | "default" | "allowAll" | "interactive";
export type BucketName = "runtimes" | "notInstalled" | "untrusted" | "probeFailed" | "attention";
export const MAX_FRAMES = 500;

export type SessionInfo = {
  entry: string; handle: string; profile: Profile; binding: string | null; mode: PermissionMode | null;
};
export type Selection = { entry: string; spelling: string; handle: string | null };

function envString(key: string): string {
  const value = process.env[key];
  return typeof value === "string" ? value : "";
}

function loopbackModelAndUrl() {
  return {
    model: envString("AGENTS_HUB_LOOPBACK_MODEL") || "synthetic-model",
    baseUrl: envString("AGENTS_HUB_LOOPBACK_BASE_URL") || "http://127.0.0.1:43117/v1",
  };
}

export function loopbackDefaults(): DestinationView {
  const { model, baseUrl } = loopbackModelAndUrl();
  return { provider: "loopback", modelId: model, api: "openai-completions", baseUrl };
}

export function fixtureConsent(): DestinationView {
  return { provider: "fixture", modelId: "fixture-model", api: "fixture", baseUrl: "https://fixture.invalid" };
}

export function realDefaults(): DestinationView {
  return { provider: "", modelId: "", api: "", baseUrl: "" };
}

export function destinationDisplay(value: string, editable: boolean): string {
  return !editable && value === "" ? t("catalog.notProvided") : value;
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
    return (parsed.protocol === "http:" || parsed.protocol === "https:") && parsed.hostname ? parsed : null;
  } catch {
    return null;
  }
}

export function isLoopbackUrl(url: string): boolean {
  const hostname = parseHttpUrl(url)?.hostname;
  return hostname === "127.0.0.1" || hostname === "localhost";
}

export function isFixtureEntry(entry: string): boolean {
  return entry.startsWith("fixture-");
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
  return loopbackOnly && parsed.hostname !== "127.0.0.1" && parsed.hostname !== "localhost"
    ? t("catalog.invalidLoopback") : null;
}

export function entryProfiles(discovery: DiscoveryView | null, entry: string | null): Profile[] {
  if (!discovery || entry === null) return [];
  const resolved = discovery.spellings?.find((row) => row.spelling === entry)?.entry ?? entry;
  return discovery.adaptations.find((item) => item.entry === resolved)?.supportedProfiles ?? [];
}

export function zeroCostBlock(
  mode: ExecutionMode, entry: string | null, profile: Profile,
  consent: DestinationView, profiles: readonly Profile[],
): string | null {
  if (mode !== "loopback") return null;
  const copy = t("policy.zeroCostGuard");
  if (entry === null) return copy;
  if (isFixtureEntry(entry)) return profiles.includes(profile) ? null : copy;
  return profile === "pure_reasoning" && profiles.includes("pure_reasoning") && isLoopbackUrl(consent.baseUrl)
    ? null : copy;
}

export function catalogDestination(providerId: string, model: ModelView): DestinationView {
  return { provider: providerId, modelId: model.modelId, api: model.api ?? "", baseUrl: model.baseUrl ?? "" };
}

export function catalogDestinations(
  catalog: ModelCatalogView,
): { provider: string; model: ModelView; destination: DestinationView }[] {
  return catalog.providers.flatMap((provider) =>
    provider.models.map((model) => ({
      provider: provider.id, model, destination: catalogDestination(provider.id, model),
    })),
  );
}

export function catalogReadonlyCopy(readonlyReason: string | null): string {
  const reason = readonlyReason === null ? "" :
    readonlyReason === "fixture_managed_destination" ? t("readonly_reason.fixture_managed_destination") :
    readonlyReason === "runtime_managed_destination" ? t("readonly_reason.runtime_managed_destination") :
    readonlyReason === "host_managed_destination" ? t("readonly_reason.host_managed_destination") : readonlyReason;
  return t("catalog.readonly", { reason });
}

export function allowedRuntimes(mode: ExecutionMode, discovery: DiscoveryView | null): RuntimeView[] {
  if (!discovery) return [];
  if (mode === "real") return discovery.runtimes.filter((runtime) => !isFixtureEntry(runtime.entry));
  return discovery.runtimes
    .filter((runtime) => runtime.entry === "fixture-scripted" || entryProfiles(discovery, runtime.entry).includes("pure_reasoning"))
    .sort((a, b) => Number(b.entry === "fixture-scripted") - Number(a.entry === "fixture-scripted"));
}

export function handlePrefix(handle: string): string {
  return handle.length > 11 ? `${handle.slice(0, 11)}…` : handle;
}

export function frameDetail(frame: FrameView): string {
  switch (frame.kind) {
    case "text": case "thought": return frame.delta;
    case "tool_call": return `${frame.name} ${JSON.stringify(frame.input) ?? String(frame.input)}`;
    case "tool_call_update": return `${frame.id} ${frame.output}`;
    case "status": return frame.message;
    case "plan": return frame.text;
    case "usage": return t("console.usageSummary", {
      inputTokens: frame.usage.inputTokens,
      outputTokens: frame.usage.outputTokens,
    });
  }
}

export function isBase64Data(value: string): boolean {
  const trimmed = value.trim();
  return trimmed.length > 0 && trimmed.length % 4 === 0 &&
    /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(trimmed);
}

export function validateAttachment(block: ContentBlockView): string | null {
  switch (block.type) {
    case "text": return block.text.trim() === "" ? t("console.attachmentTextRequired") : null;
    case "image_base64":
      if (block.mediaType.trim() === "") return t("console.attachmentMediaTypeRequired");
      if (block.data.trim() === "") return t("console.attachmentDataRequired");
      return isBase64Data(block.data) ? null : t("console.attachmentInvalidBase64");
    case "image_path": case "file_ref":
      return block.path.trim() === "" ? t("console.attachmentPathRequired") : null;
  }
}

export function attachmentSummary(block: ContentBlockView): string {
  switch (block.type) {
    case "text": return block.text;
    case "image_base64": return `${block.mediaType} · ${block.data.length}`;
    case "image_path": return block.path;
    case "file_ref": return block.mimeType ? `${block.path} (${block.mimeType})` : block.path;
  }
}

export type WorkbenchRefusal = RefusalView & {
  trustReason?: TrustFailureReason | null;
  recoveryClass?: RecoveryClass;
  retryable?: boolean;
};

export function refusalCopy(code: RefusalCode): string {
  return t(`refusal.${code}`);
}

export function trustFailureReasonCopy(reason: TrustFailureReason): string {
  return t(`refusal.trustReason.${reason}`);
}

export function recoveryClassCopy(recoveryClass: RecoveryClass): string {
  return t(`refusal.recoveryClass.${recoveryClass}`);
}

export function executionModeCopy(mode: ExecutionMode): string {
  return mode === "real" ? t("mode.realCopy") : t("mode.loopbackCopy");
}

export function loopbackHelperCopy(): string {
  const { model, baseUrl } = loopbackModelAndUrl();
  return t("mode.loopbackHelper", { baseUrl, model });
}

type CatalogProviderEntry = { index: number; provider: ProviderView };

function catalogProviderMatches(provider: ProviderView, needle: string): boolean {
  return provider.id.toLowerCase().includes(needle) || (provider.displayName?.toLowerCase().includes(needle) ?? false);
}

function catalogModelMatches(model: ModelView, needle: string): boolean {
  return model.modelId.toLowerCase().includes(needle) || (model.displayName?.toLowerCase().includes(needle) ?? false);
}

export function filteredCatalogProviderEntries(
  catalog: ModelCatalogView, query: string,
): CatalogProviderEntry[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return catalog.providers.map((provider, index) => ({ index, provider }));
  const result: CatalogProviderEntry[] = [];
  catalog.providers.forEach((provider, index) => {
    const providerMatch = catalogProviderMatches(provider, needle);
    const models = providerMatch ? provider.models : provider.models.filter((model) => catalogModelMatches(model, needle));
    if (providerMatch || models.length > 0) result.push({ index, provider: { ...provider, models } });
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
