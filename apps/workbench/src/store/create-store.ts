import { AgentsHub } from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";
import type {
  AdaptationView, ApprovalDecisionView, ApprovalRequestView, CapabilitySupportView, CapabilityView,
  ContentBlockView, ContractView, DestinationView, DiscoveryView, FrameView, ModelCatalogView,
  ModelView, PermissionMode, ProbeView, ProfileBindingView, PureReasoningSupportView, ReclaimProofView,
  RefusalCode, RefusalView, RuntimeView, SandboxPolicyView, Session, StructuredShotSupportView,
  TurnOutcomeView, TurnRequestView,
} from "agents-hub";
import { appInfo, host, signal } from "nsh";
import type { Signal } from "nsh";
import { t } from "nsh/i18n";
import {
  adaptationControls, adaptationFor, bindingForProfile, bindingsForProfile, canonicalBucketRows,
  defaultBindingIdForProfile, probeMode, resolveInspectorProfile, resolveSpelling,
  selectionAdaptation, selectionAdaptationFor,
} from "../helpers/capabilities";
import {
  MAX_FRAMES, allowedRuntimes, entryProfiles, fixtureConsent, isFixtureEntry, loopbackDefaults,
  realDefaults, validateAttachment, validateDestination, zeroCostBlock,
} from "../helpers/format";
import type {
  ExecutionMode, PolicyChoice, Profile, ProfileFilter, Selection, SessionInfo, WorkbenchRefusal,
} from "../helpers/format";

export interface WorkbenchStore {
  mode: Signal<ExecutionMode>; discovery: Signal<DiscoveryView | null>; discovering: Signal<boolean>;
  discoveryError: Signal<RefusalView | null>; selection: Signal<Selection | null>; capabilities: Signal<CapabilityView | null>;
  inspectorBinding: Signal<ProfileBindingView | null>; consoleCapabilities: Signal<CapabilityView | null>;
  capabilitySupport: Signal<CapabilitySupportView | null>; pureReasoningSupport: Signal<PureReasoningSupportView | null>;
  structuredShotSupport: Signal<StructuredShotSupportView | null>; supportedProfiles: Signal<Profile[] | null>;
  capabilityError: Signal<RefusalView | null>; probing: Signal<boolean>; probe: Signal<ProbeView | null>;
  probeRefusal: Signal<RefusalView | null>; profile: Signal<Profile>; profileFilter: Signal<ProfileFilter>;
  selectedBinding: Signal<string | null>; policyChoice: Signal<PolicyChoice>; consent: Signal<DestinationView>;
  override: Signal<DestinationView | null>; catalog: Signal<ModelCatalogView | null>;
  catalogRefusal: Signal<RefusalView | null>; catalogLoading: Signal<boolean>; customize: Signal<boolean>;
  sessionOpen: Signal<boolean>; sessionInfo: Signal<SessionInfo | null>; sessionAdvertisedModels: Signal<ModelView[]>;
  sessionCurrentModel: Signal<ModelView | null>; opening: Signal<boolean>; closing: Signal<boolean>;
  sending: Signal<boolean>; cancelling: Signal<boolean>; openRefusal: Signal<RefusalView | null>;
  turnRefusal: Signal<RefusalView | null>; closeRefusal: Signal<RefusalView | null>;
  outcome: Signal<TurnOutcomeView | null>; reclaim: Signal<ReclaimProofView | null>; frames: Signal<FrameView[]>;
  prompt: Signal<string>; outputSchema: Signal<string>; instructions: Signal<string>;
  pendingApproval: Signal<ApprovalRequestView | null>; approvalInput: Signal<string>;
  attachments: Signal<ContentBlockView[]>; attachmentKind: Signal<ContentBlockView["type"]>;
  attachmentText: Signal<string>; attachmentMediaType: Signal<string>; attachmentData: Signal<string>;
  attachmentPath: Signal<string>; attachmentMimeType: Signal<string>; resumeToken: Signal<string | null>;
  resumePrefill: Signal<string | null>; sandboxPolicy: Signal<SandboxPolicyView | null>;
  maxTurns: Signal<string>; steerText: Signal<string>; approvalTimeoutMs: Signal<string>;
  effectiveConsent: () => DestinationView;
  inputsEditable: () => boolean;
  destinationFieldEditable: (field: keyof DestinationView) => boolean;
  hasEditableDestination: () => boolean;
  customizeError: () => string | null;
  selected: () => Selection | null;
  selectedRuntime: () => RuntimeView | null;
  availableBindings: () => ProfileBindingView[];
  consoleBinding: () => ProfileBindingView | null;
  selectRuntime: (runtime: RuntimeView | null, nextMode: ExecutionMode) => void;
  selectInspection: (spelling: string) => void;
  setProfileFilter: (next: ProfileFilter) => void;
  setProfile: (next: Profile) => void;
  setBinding: (next: string | null) => void;
  toggleCustomize: () => void;
  editDestination: (field: keyof DestinationView, value: string) => void;
  chooseMode: (next: ExecutionMode) => void;
  discover: () => Promise<void>;
  refreshCatalog: () => Promise<void>;
  selectCatalogDestination: (destination: DestinationView) => void;
  selectAdvertisedModel: (model: ModelView) => Promise<void>;
  runProbe: () => Promise<void>;
  openSession: () => Promise<void>;
  sendPrompt: () => Promise<void>;
  resolveApproval: (decision: ApprovalDecisionView) => void;
  addAttachment: (block?: ContentBlockView) => boolean;
  removeAttachment: (index: number) => void;
  applyResume: () => void;
  clearResume: () => void;
  steer: (text?: string) => Promise<void>;
  cancelTurn: () => Promise<void>;
  closeSession: () => Promise<void>;
  start: () => Promise<void>;
  dispose: () => void;
}

const PROFILE_PREFERENCE: Profile[] = ["agentic", "pure_reasoning", "structured_shot"];
const LOOPBACK_PROFILE_PREFERENCE: Profile[] = ["pure_reasoning", "agentic", "structured_shot"];

function providerOverridePermitted(binding: ProfileBindingView | null | undefined, catalog: ModelCatalogView | null | undefined): boolean {
  return binding?.supportsModelProvider === true && !(catalog && !catalog.providers.some((row) => row.kind === "real"));
}

export function effectiveProviderOverride(
  binding: ProfileBindingView | null | undefined, catalog: ModelCatalogView | null | undefined, provider: string,
): string | null {
  if (!providerOverridePermitted(binding, catalog)) return null;
  const trimmed = provider.trim();
  return trimmed === "" || trimmed === "host_managed" ? null : trimmed;
}

function refusal(code: RefusalCode, message: string): RefusalView {
  return { code, message, promptDispatched: false };
}

async function openWorkbenchHub(): Promise<AgentsHub> {
  return appInfo().development || host.params.devBackend === true ? DevAgentsHub.open() : AgentsHub.open();
}

function toRefusal(error: unknown): WorkbenchRefusal {
  const parsed = AgentsHub.parseRefusal(error) ?? refusal("INTERNAL", error instanceof Error ? error.message : String(error));
  const trustReason = AgentsHub.refusalTrustReason(error);
  return {
    ...parsed,
    ...(trustReason ? { trustReason } : {}),
    recoveryClass: AgentsHub.refusalRecoveryClass(parsed),
    retryable: AgentsHub.refusalRetryable(parsed),
  };
}

function modeConsent(entry: string, nextMode: ExecutionMode): DestinationView {
  if (nextMode !== "loopback") return realDefaults();
  return entry === "fixture-scripted" ? fixtureConsent() : loopbackDefaults();
}

export function createStore(openHub?: () => Promise<AgentsHub>): WorkbenchStore {
  const mode = signal<ExecutionMode>("real"), discovery = signal<DiscoveryView | null>(null);
  const discovering = signal(false), discoveryError = signal<RefusalView | null>(null);
  const selection = signal<Selection | null>(null), capabilities = signal<CapabilityView | null>(null);
  const inspectorBinding = signal<ProfileBindingView | null>(null), consoleCapabilities = signal<CapabilityView | null>(null);
  const capabilitySupport = signal<CapabilitySupportView | null>(null), pureReasoningSupport = signal<PureReasoningSupportView | null>(null);
  const structuredShotSupport = signal<StructuredShotSupportView | null>(null), supportedProfiles = signal<Profile[] | null>(null);
  const capabilityError = signal<RefusalView | null>(null), probing = signal(false);
  const probe = signal<ProbeView | null>(null), probeRefusal = signal<RefusalView | null>(null);
  const profile = signal<Profile>("agentic"), profileFilter = signal<ProfileFilter>("all");
  const selectedBinding = signal<string | null>(null), policyChoice = signal<PolicyChoice>("denyAll");
  const consent = signal<DestinationView>(realDefaults()), override = signal<DestinationView | null>(null);
  const catalog = signal<ModelCatalogView | null>(null), catalogRefusal = signal<RefusalView | null>(null);
  const catalogLoading = signal(false), customize = signal(false), sessionOpen = signal(false);
  const sessionInfo = signal<SessionInfo | null>(null), sessionAdvertisedModels = signal<ModelView[]>([]);
  const sessionCurrentModel = signal<ModelView | null>(null), opening = signal(false), closing = signal(false);
  const sending = signal(false), cancelling = signal(false);
  const openRefusal = signal<RefusalView | null>(null), turnRefusal = signal<RefusalView | null>(null), closeRefusal = signal<RefusalView | null>(null);
  const outcome = signal<TurnOutcomeView | null>(null), reclaim = signal<ReclaimProofView | null>(null);
  const frames = signal<FrameView[]>([]), prompt = signal('{"ok":true}');
  const outputSchema = signal('{"type":"object"}'), instructions = signal("");
  const pendingApproval = signal<ApprovalRequestView | null>(null), approvalInput = signal("");
  const attachments = signal<ContentBlockView[]>([]), attachmentKind = signal<ContentBlockView["type"]>("text");
  const attachmentText = signal(""), attachmentMediaType = signal("image/png"), attachmentData = signal("");
  const attachmentPath = signal(""), attachmentMimeType = signal("");
  const resumeToken = signal<string | null>(null), resumePrefill = signal<string | null>(null);
  const sandboxPolicy = signal<SandboxPolicyView | null>(null), maxTurns = signal(""), steerText = signal("");
  const approvalTimeoutMs = signal("");

  let hub: AgentsHub | null = null, hubOpening: Promise<AgentsHub> | null = null, session: Session | null = null;
  let disposed = false, catalogToken = 0, probeToken = 0, discoverToken = 0;
  let openToken = 0, turnToken = 0, closeToken = 0, sessionModelsToken = 0, modelSwitchToken = 0;
  let approvalSettler: ((decision: ApprovalDecisionView) => void) | null = null;
  let frameRing: FrameView[] = [], pendingStart = 0, pendingCount = 0;
  let flushScheduled = false, batchWindowOpen = false, flushToken = 0;

  function clearPendingFrames() {
    frameRing = [];
    pendingStart = 0;
    pendingCount = 0;
    flushScheduled = false;
    batchWindowOpen = false;
    flushToken += 1;
  }

  function flushFrames() {
    flushScheduled = false;
    batchWindowOpen = false;
    if (pendingCount === 0) return;
    const count = pendingCount;
    const batch = new Array<FrameView>(count);
    for (let index = 0; index < count; index += 1) {
      batch[index] = frameRing[(pendingStart + index) % MAX_FRAMES];
    }
    pendingStart = 0;
    pendingCount = 0;
    frameRing.length = 0;
    frames.update((previous) => {
      if (batch.length >= MAX_FRAMES) return batch;
      const overflow = previous.length + batch.length - MAX_FRAMES;
      if (overflow <= 0) {
        const next = previous.slice();
        for (let index = 0; index < batch.length; index += 1) next.push(batch[index]);
        return next;
      }
      const keep = previous.length - overflow;
      const next = new Array<FrameView>(keep + batch.length);
      for (let index = 0; index < keep; index += 1) next[index] = previous[overflow + index];
      for (let index = 0; index < batch.length; index += 1) next[keep + index] = batch[index];
      return next;
    });
  }

  function enqueueFrame(frame: FrameView) {
    if (!batchWindowOpen) {
      // Commit the leading frame synchronously so callers observe it immediately,
      // then coalesce subsequent frames from the same burst into one update.
      batchWindowOpen = true;
      frames.update((previous) => {
        if (previous.length === 0) return [frame];
        const keep = previous.length >= MAX_FRAMES ? MAX_FRAMES - 1 : previous.length;
        const start = previous.length - keep;
        const next = new Array<FrameView>(keep + 1);
        for (let index = 0; index < keep; index += 1) next[index] = previous[start + index];
        next[keep] = frame;
        return next;
      });
      if (!flushScheduled) {
        flushScheduled = true;
        const scheduledToken = flushToken;
        queueMicrotask(() => {
          if (scheduledToken !== flushToken || disposed) return;
          flushFrames();
        });
      }
      return;
    }
    if (pendingCount < MAX_FRAMES) {
      if (frameRing.length < MAX_FRAMES) {
        frameRing.push(frame);
      } else {
        frameRing[(pendingStart + pendingCount) % MAX_FRAMES] = frame;
      }
      pendingCount += 1;
    } else {
      frameRing[pendingStart] = frame;
      pendingStart = (pendingStart + 1) % MAX_FRAMES;
    }
    if (!flushScheduled) {
      flushScheduled = true;
      const scheduledToken = flushToken;
      queueMicrotask(() => {
        if (scheduledToken !== flushToken || disposed) return;
        flushFrames();
      });
    }
  }

  const busyTransition = () => sessionOpen() || opening() || closing();
  const alive = () => !disposed && !sessionOpen() && !opening() && !closing();

  function settlePendingApproval(decision: ApprovalDecisionView = { kind: "cancel" }) {
    const settle = approvalSettler;
    approvalSettler = null;
    pendingApproval.set(null);
    approvalInput.set("");
    settle?.(decision);
  }

  function readResumeToken(activeSession: Session) {
    if (disposed || session !== activeSession) return;
    try {
      const token = activeSession.resumeToken?.() ?? null;
      resumeToken.set(token && token.trim() !== "" ? token : null);
    } catch {}
  }

  const effectiveConsent = (): DestinationView => override() ?? consent();
  const inputsEditable = (): boolean => catalog()?.customizable === true && customize();

  function selectedRuntime(): RuntimeView | null {
    const handle = selection()?.handle;
    return discovery() && handle ? (discovery()!.runtimes.find((row) => row.handle === handle) ?? null) : null;
  }

  function availableBindings(): ProfileBindingView[] {
    const runtime = selectedRuntime();
    return runtime ? bindingsForProfile(adaptationFor(discovery(), runtime.entry), profile()) : [];
  }

  function consoleBinding(): ProfileBindingView | null {
    const adaptation = selectionAdaptationFor(discovery(), selection());
    const candidates = bindingsForProfile(adaptation, profile());
    return bindingForProfile(adaptation, profile(), candidates.length > 1 ? selectedBinding() : null);
  }

  function destinationFieldEditable(field: keyof DestinationView): boolean {
    if (!selectedRuntime() || busyTransition()) return false;
    if (field === "api" || field === "baseUrl") return inputsEditable();
    if ((field !== "modelId" && field !== "provider") || mode() !== "real") return false;
    if (profile() === "pure_reasoning") return inputsEditable();
    const binding = consoleBinding();
    if (binding?.supportsModelSelection !== true) return false;
    return field === "modelId" || providerOverridePermitted(binding, catalog());
  }

  function syncSelectedBinding(adaptation: AdaptationView | null, nextProfile: Profile) {
    const candidates = bindingsForProfile(adaptation, nextProfile);
    selectedBinding.set(candidates.length > 1 ? defaultBindingIdForProfile(adaptation, nextProfile) : null);
  }

  function clearSessionModels() {
    sessionModelsToken += 1;
    sessionAdvertisedModels.set([]);
    sessionCurrentModel.set(null);
  }

  async function loadSessionModels(activeSession: Session) {
    const token = sessionModelsToken;
    const current = () => !disposed && token === sessionModelsToken && session === activeSession && sessionOpen();
    await Promise.all([
      Promise.resolve(activeSession.advertisedModels?.()).then((models) => {
        if (current() && models) sessionAdvertisedModels.set(models);
      }).catch(() => undefined),
      Promise.resolve(activeSession.currentModel?.()).then((model) => {
        if (current()) sessionCurrentModel.set(model ?? null);
      }).catch(() => undefined),
    ]);
  }

  function resetTarget(nextMode: ExecutionMode) {
    catalogToken += 1; probeToken += 1;
    clearSessionModels();
    probing.set(false); probe.set(null); probeRefusal.set(null);
    catalog.set(null); catalogRefusal.set(null); catalogLoading.set(false);
    customize.set(false); override.set(null);
    capabilities.set(null); inspectorBinding.set(null); consoleCapabilities.set(null); capabilitySupport.set(null);
    pureReasoningSupport.set(null); structuredShotSupport.set(null); supportedProfiles.set(null); capabilityError.set(null);
    consent.set(nextMode === "loopback" ? loopbackDefaults() : realDefaults());
    clearPendingFrames(); frames.set([]); outputSchema.set('{"type":"object"}'); instructions.set("");
    settlePendingApproval();
    attachments.set([]); resumeToken.set(null); resumePrefill.set(null);
    sandboxPolicy.set(null); maxTurns.set(""); steerText.set(""); approvalTimeoutMs.set("");
    outcome.set(null); reclaim.set(null);
    openRefusal.set(null); turnRefusal.set(null); closeRefusal.set(null);
  }

  function selectInspection(spelling: string) {
    if (busyTransition()) return;
    const current = discovery(), entry = resolveSpelling(current, spelling);
    resetTarget(mode());
    selection.set({ entry, spelling, handle: null });
    if (mode() === "loopback") {
      const controls = adaptationControls(selectionAdaptation(current, spelling)?.status ?? null);
      if (controls.session && entry === "fixture-scripted") consent.set(fixtureConsent());
      else if (!controls.session) consent.set(realDefaults());
    }
    policyChoice.set("denyAll");
    selectedBinding.set(null);
  }

  function inspectBindingRow(runtime: RuntimeView, targetProfile: Profile): ProfileBindingView {
    if (!hub) throw new Error("hub unavailable");
    const binding = bindingForProfile(adaptationFor(discovery(), runtime.entry), targetProfile, selectedBinding());
    return binding ? hub.inspectProfileBinding(runtime, binding.binding, targetProfile) : hub.inspectProfile(runtime, targetProfile);
  }

  function loadInspectorCapabilities(runtime: RuntimeView, filter: ProfileFilter) {
    if (!hub) return;
    const adaptation = adaptationFor(discovery(), runtime.entry), hostProfiles = adaptation?.supportedProfiles ?? [];
    supportedProfiles.set(hostProfiles.length > 0 ? hostProfiles : null);
    try {
      const inspection = inspectBindingRow(runtime, resolveInspectorProfile(filter, hostProfiles, adaptation));
      inspectorBinding.set(inspection); capabilities.set(inspection.capabilities);
      capabilitySupport.set(inspection.support); pureReasoningSupport.set(inspection.pureReasoningSupport);
      structuredShotSupport.set(inspection.structuredShotSupport); capabilityError.set(null);
    } catch (error) {
      inspectorBinding.set(null); capabilities.set(null); capabilitySupport.set(null);
      pureReasoningSupport.set(null); structuredShotSupport.set(null); capabilityError.set(toRefusal(error));
    }
  }

  function loadConsoleCapabilities(runtime: RuntimeView | null, nextProfile: Profile) {
    let next: CapabilityView | null = null, supportsInteractive = false;
    if (hub && runtime) {
      try {
        const row = inspectBindingRow(runtime, nextProfile);
        next = row.capabilities; supportsInteractive = row.supportsInteractiveApproval === true;
      } catch { next = null; }
    }
    consoleCapabilities.set(next);
    if (!next?.permissionPolicy && policyChoice() === "allowAll") policyChoice.set("denyAll");
    if (!supportsInteractive && policyChoice() === "interactive") policyChoice.set("denyAll");
  }

  function setProfileFilter(next: ProfileFilter) {
    profileFilter.set(next);
    const runtime = selectedRuntime();
    if (hub && runtime) loadInspectorCapabilities(runtime, next);
  }

  function setProfile(next: Profile) {
    if (busyTransition()) return;
    profile.set(next); resumePrefill.set(null);
    const runtime = selectedRuntime();
    syncSelectedBinding(runtime ? adaptationFor(discovery(), runtime.entry) : null, next);
    loadConsoleCapabilities(runtime, next);
    if (runtime) loadInspectorCapabilities(runtime, profileFilter());
  }

  function setBinding(next: string | null) {
    if (busyTransition()) return;
    selectedBinding.set(next);
    const runtime = selectedRuntime();
    if (!runtime) return;
    loadConsoleCapabilities(runtime, profile());
    loadInspectorCapabilities(runtime, profileFilter());
  }

  function selectRuntime(runtime: RuntimeView | null, nextMode: ExecutionMode) {
    if (busyTransition()) return;
    resetTarget(nextMode);
    if (!runtime) {
      selection.set(null); selectedBinding.set(null); policyChoice.set("denyAll");
      return;
    }
    const profiles = entryProfiles(discovery(), runtime.entry), fixture = isFixtureEntry(runtime.entry);
    if (nextMode === "loopback" && !fixture && profiles.includes("pure_reasoning")) {
      profile.set("pure_reasoning");
    } else if (profiles.length > 0 && !profiles.includes(profile())) {
      const preference = nextMode === "loopback" && !fixture ? LOOPBACK_PROFILE_PREFERENCE : PROFILE_PREFERENCE;
      const nextProfile = preference.find((candidate) => profiles.includes(candidate));
      if (nextProfile) profile.set(nextProfile);
    }
    selection.set({ entry: runtime.entry, spelling: runtime.entry, handle: runtime.handle });
    syncSelectedBinding(adaptationFor(discovery(), runtime.entry), profile());
    if (nextMode === "loopback") {
      if (runtime.entry === "fixture-scripted") consent.set(fixtureConsent());
      else if (profiles.includes("pure_reasoning")) consent.set(loopbackDefaults());
    }
    if (hub) {
      loadInspectorCapabilities(runtime, profileFilter());
      loadConsoleCapabilities(runtime, profile());
      void loadCatalog(runtime, nextMode);
    } else if (policyChoice() === "allowAll") policyChoice.set("denyAll");
  }

  async function loadCatalog(runtime: RuntimeView, nextMode: ExecutionMode, refresh = false) {
    if (!hub || busyTransition()) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    if (adaptation?.catalogAvailable === false && adaptation.catalogTier !== "default_only") {
      catalogToken += 1;
      catalogLoading.set(false); catalog.set(null); catalogRefusal.set(null); customize.set(false);
      if (refresh) override.set(null);
      consent.set(modeConsent(runtime.entry, nextMode));
      return;
    }
    const token = ++catalogToken;
    catalogLoading.set(true); catalogRefusal.set(null); catalog.set(null);
    if (refresh) { customize.set(false); override.set(null); }
    const stillCurrent = () => !disposed && token === catalogToken && alive() && selectedRuntime()?.handle === runtime.handle && selectedRuntime()?.entry === runtime.entry;
    try {
      const result = await hub.listModels(runtime);
      if (!stillCurrent()) return;
      catalog.set(result); customize.set(false);
      if (refresh) override.set(null);
      if (nextMode === "loopback") consent.set(modeConsent(runtime.entry, nextMode));
    } catch (error) {
      if (!stillCurrent()) return;
      catalog.set(null); catalogRefusal.set(toRefusal(error)); customize.set(false);
      if (refresh) override.set(null);
      consent.set(modeConsent(runtime.entry, nextMode));
    } finally {
      if (!disposed && token === catalogToken) catalogLoading.set(false);
    }
  }

  async function refreshCatalog() {
    const runtime = selectedRuntime();
    if (!hub || !runtime || catalogLoading() || busyTransition()) return;
    await loadCatalog(runtime, mode(), true);
  }

  function selectCatalogDestination(destination: DestinationView) {
    if (busyTransition()) return;
    consent.set(destination); override.set(null); customize.set(false);
  }

  function sessionBinding(): ProfileBindingView | null {
    const info = sessionInfo();
    return info ? bindingForProfile(adaptationFor(discovery(), info.entry), info.profile, info.binding) : null;
  }

  async function selectAdvertisedModel(model: ModelView) {
    if (disposed || closing()) return;
    const token = ++modelSwitchToken;
    const effective = effectiveConsent(), modelProvider = model.provider?.trim() ?? "";
    const nextOverride = modelProvider !== "" ? { ...effective, modelId: model.modelId, provider: modelProvider } : { ...effective, modelId: model.modelId };
    if (sending() || !session || !sessionOpen()) {
      override.set(nextOverride);
      return;
    }
    const binding = sessionBinding() ?? consoleBinding();
    if (binding?.supportsSetModel !== true) {
      override.set(nextOverride);
      return;
    }
    const provider = (modelProvider || effective.provider).trim();
    const namedProvider = provider !== "" && provider !== "host_managed";
    const providerAware = binding.supportsModelProvider === true;
    const modelSelection: Parameters<Session["setModel"]>[0] =
      providerAware && namedProvider ? { provider, modelId: model.modelId } : { modelId: model.modelId };
    const activeSession = session;
    try {
      await activeSession.setModel(modelSelection);
      if (disposed || token !== modelSwitchToken || session !== activeSession || !sessionOpen()) return;
      override.set(nextOverride);
      sessionCurrentModel.set(model); turnRefusal.set(null);
    } catch (error) {
      if (disposed || token !== modelSwitchToken || session !== activeSession) return;
      const next = toRefusal(error);
      if (providerAware && !namedProvider && next.code === "INVALID_INPUT"
        && /require/i.test(next.message) && /provider/i.test(next.message)) return;
      turnRefusal.set(next);
    }
  }

  function toggleCustomize() {
    if (catalog()?.customizable !== true || busyTransition()) return;
    const nextCustomize = !customize();
    if (!nextCustomize && override() !== null) {
      const effective = effectiveConsent(), base = consent();
      override.set(effective.modelId !== base.modelId || effective.provider !== base.provider
        ? { ...base, modelId: effective.modelId, provider: effective.provider } : null);
    }
    customize.set(nextCustomize);
  }

  function editDestination(field: keyof DestinationView, value: string) {
    if (destinationFieldEditable(field)) override.set({ ...effectiveConsent(), [field]: value });
  }

  function chooseMode(next: ExecutionMode) {
    if (busyTransition()) return;
    mode.set(next);
    const list = allowedRuntimes(next, discovery()), current = selectedRuntime();
    selectRuntime(current && list.some((runtime) => runtime.handle === current.handle) ? current : (list[0] ?? null), next);
  }

  async function discover() {
    if (disposed) return;
    const token = ++discoverToken;
    if (!hub) {
      if (hubOpening) {
        try { await hubOpening; } catch (error) {
          if (!disposed && token === discoverToken) discoveryError.set(toRefusal(error));
          return;
        }
        if (disposed || token !== discoverToken) return;
      } else {
        const pending = (openHub ?? openWorkbenchHub)();
        hubOpening = pending;
        try {
          const opened = await pending;
          hubOpening = null;
          if (disposed) { await opened.close().catch(() => undefined); return; }
          if (!hub) hub = opened;
          else if (opened !== hub) await opened.close().catch(() => undefined);
        } catch (error) {
          hubOpening = null;
          if (!disposed && token === discoverToken) discoveryError.set(toRefusal(error));
          return;
        }
        if (token !== discoverToken) return;
      }
      if (!hub) return;
    }
    const activeHub = hub;
    discovering.set(true); discoveryError.set(null);
    try {
      const result = await activeHub.discover();
      if (disposed || token !== discoverToken) return;
      discovery.set(result);
      if (sessionOpen() || opening()) return;
      const list = allowedRuntimes(mode(), result), currentSelection = selection();
      if (currentSelection && !currentSelection.handle) {
        const mapped = resolveSpelling(result, currentSelection.spelling);
        const stillInBucket = (["notInstalled", "untrusted", "probeFailed"] as const).some((bucket) =>
          canonicalBucketRows(result, bucket).some((row) => row.entry === mapped));
        if (stillInBucket) { selectInspection(currentSelection.spelling); return; }
        selectRuntime(list.find((runtime) => runtime.entry === mapped) ?? list[0] ?? null, mode());
        return;
      }
      const currentHandle = currentSelection?.handle ?? null;
      const currentEntry = currentSelection?.entry ?? null;
      selectRuntime(list.find((runtime) => runtime.handle === currentHandle)
        ?? list.find((runtime) => runtime.entry === currentEntry)
        ?? list[0] ?? null, mode());
    } catch (error) {
      if (!disposed && token === discoverToken) discoveryError.set(toRefusal(error));
    } finally {
      if (!disposed && token === discoverToken) discovering.set(false);
    }
  }

  async function runProbe() {
    if (probing() || discovering()) return;
    const active = selection(), runtime = selectedRuntime();
    if (!runtime) {
      if (active && probeMode(selectionAdaptation(discovery(), active.spelling)?.status ?? null, false,
        selectionAdaptation(discovery(), active.spelling)?.reason ?? null) === "retry") await discover();
      return;
    }
    if (!hub) return;
    const token = ++probeToken, runtimeHandle = runtime.handle;
    probing.set(true); probe.set(null); probeRefusal.set(null);
    try {
      const adaptation = adaptationFor(discovery(), runtime.entry);
      const targetProfile = resolveInspectorProfile(profileFilter(), supportedProfiles() ?? adaptation?.supportedProfiles ?? [], adaptation);
      const binding = bindingForProfile(adaptation, targetProfile, selectedBinding())?.binding ?? null;
      const result = binding !== null
        ? await hub.probeForBinding(runtime, binding, targetProfile)
        : await hub.probeFor(runtime, targetProfile);
      if (!disposed && token === probeToken && selectedRuntime()?.handle === runtimeHandle) probe.set(result);
    } catch (error) {
      if (!disposed && token === probeToken && selectedRuntime()?.handle === runtimeHandle) probeRefusal.set(toRefusal(error));
    } finally {
      if (!disposed && token === probeToken && selectedRuntime()?.handle === runtimeHandle) probing.set(false);
    }
  }

  async function openSession() {
    const runtime = selectedRuntime();
    if (!hub || !runtime || busyTransition()) return;
    if (!adaptationControls(adaptationFor(discovery(), runtime.entry)?.status ?? null).session) return;
    const invalid = validateDestination(effectiveConsent(), mode(), runtime.entry);
    if (invalid) { openRefusal.set(refusal("INVALID_INPUT", invalid)); return; }
    const blocked = zeroCostBlock(mode(), runtime.entry, profile(), effectiveConsent(), entryProfiles(discovery(), runtime.entry));
    if (blocked) { openRefusal.set(refusal("UNSUPPORTED", blocked)); return; }
    const maxTurnsRaw = maxTurns().trim(), approvalTimeoutRaw = approvalTimeoutMs().trim();
    let parsedMaxTurns: number | null = null, parsedApprovalTimeout: number | null = null;
    if (profile() === "agentic" && maxTurnsRaw !== "") {
      const value = Number(maxTurnsRaw);
      if (!Number.isInteger(value) || value <= 0) { openRefusal.set(refusal("INVALID_INPUT", t("console.invalidMaxTurns"))); return; }
      parsedMaxTurns = value;
    }
    if (profile() === "agentic" && approvalTimeoutRaw !== "") {
      const value = Number(approvalTimeoutRaw);
      if (!Number.isSafeInteger(value) || value <= 0) { openRefusal.set(refusal("INVALID_INPUT", t("console.invalidApprovalTimeout"))); return; }
      parsedApprovalTimeout = value;
    }
    const token = ++openToken;
    settlePendingApproval();
    resumeToken.set(null); opening.set(true); openRefusal.set(null); turnRefusal.set(null);
    closeRefusal.set(null); outcome.set(null); reclaim.set(null); clearPendingFrames(); frames.set([]);
    sessionModelsToken += 1;
    const requestedProfile = profile(), adaptation = adaptationFor(discovery(), runtime.entry);
    const bindingCandidates = bindingsForProfile(adaptation, requestedProfile);
    const effectiveBindingId = bindingCandidates.length > 1 ? (selectedBinding() ?? defaultBindingIdForProfile(adaptation, requestedProfile)) : null;
    const requestedPolicy = requestedProfile === "agentic" ? policyChoice() : "none";
    const requestedMode: PermissionMode | null = requestedPolicy === "none" ? null : requestedPolicy;
    const contract: ContractView = { profile: requestedProfile, timeoutMs: 30_000 };
    if (effectiveBindingId) contract.binding = effectiveBindingId;
    if (requestedMode !== null) contract.permissionMode = requestedMode;
    if ((requestedProfile === "structured_shot" || requestedProfile === "agentic") && mode() === "real") {
      const binding = bindingForProfile(adaptation, requestedProfile, effectiveBindingId), effective = effectiveConsent();
      const modelId = effective.modelId.trim(), provider = effectiveProviderOverride(binding, catalog(), effective.provider);
      if (binding?.supportsModelSelection && modelId !== "") contract.model = provider !== null ? { provider, modelId } : { modelId };
    }
    const resumeValue = resumePrefill()?.trim() ?? "";
    if (resumeValue) contract.resume = resumeValue;
    if (requestedProfile === "agentic") {
      const sandbox = sandboxPolicy(), agentInstructions = instructions().trim();
      if (sandbox !== null) contract.sandboxPolicy = sandbox;
      if (agentInstructions) contract.instructions = agentInstructions;
      if (parsedMaxTurns !== null) contract.maxTurns = parsedMaxTurns;
      if (parsedApprovalTimeout !== null) contract.approvalTimeoutMs = parsedApprovalTimeout;
    }
    try {
      const opened = await hub.openSession(runtime, contract);
      if (disposed || token !== openToken) { await opened.close().catch(() => undefined); return; }
      session = opened;
      sessionInfo.set({ entry: runtime.entry, handle: runtime.handle, profile: requestedProfile, binding: effectiveBindingId, mode: requestedMode });
      sessionOpen.set(true); resumePrefill.set(null);
      readResumeToken(opened);
      void loadSessionModels(opened);
    } catch (error) {
      if (!disposed && token === openToken) openRefusal.set(toRefusal(error));
    } finally {
      if (!disposed && token === openToken) opening.set(false);
    }
  }

  async function sendPrompt() {
    if (!hub || !session || sending() || closing() || opening()) return;
    const info = sessionInfo(), requestedProfile = info?.profile ?? profile();
    const targetEntry = info?.entry ?? selection()?.entry ?? null;
    const invalid = validateDestination(effectiveConsent(), mode(), targetEntry);
    if (invalid) { turnRefusal.set(refusal("INVALID_INPUT", invalid)); return; }
    const blocked = zeroCostBlock(mode(), targetEntry, requestedProfile, effectiveConsent(), entryProfiles(discovery(), targetEntry));
    if (blocked) { turnRefusal.set(refusal("UNSUPPORTED", blocked)); return; }
    const attachmentBlocks = attachments();
    if (attachmentBlocks.length > 0) {
      const multimodalUnsupported = sessionBinding()?.supportsMultimodal !== true;
      const attachmentError = requestedProfile !== "agentic"
        ? t("console.attachmentsAgenticOnly")
        : multimodalUnsupported
          ? t("console.multimodalUnsupported")
          : attachmentBlocks.map(validateAttachment).find((message) => message !== null);
      if (attachmentError) { turnRefusal.set(refusal("INVALID_INPUT", attachmentError)); return; }
    }
    const request: TurnRequestView = { profile: requestedProfile, prompt: prompt() };
    const instructionsText = instructions().trim();
    if (requestedProfile === "pure_reasoning") {
      request.consent = effectiveConsent(); request.outputSchema = { type: "object" };
      if (instructionsText) request.instructions = instructionsText;
    } else if (requestedProfile === "structured_shot") {
      let parsed: unknown = null;
      try { parsed = JSON.parse(outputSchema()); } catch { parsed = null; }
      if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
        turnRefusal.set(refusal("INVALID_INPUT", t("console.invalidOutputSchema"))); return;
      }
      request.outputSchema = parsed;
      if (instructionsText) request.instructions = instructionsText;
    }
    if (requestedProfile === "agentic" && attachmentBlocks.length > 0) request.attachments = attachmentBlocks;
    const token = ++turnToken;
    settlePendingApproval();
    sending.set(true); cancelling.set(false); turnRefusal.set(null); outcome.set(null); clearPendingFrames(); frames.set([]);
    const activeSession = session;
    const onApproval = (approvalRequest: ApprovalRequestView): Promise<ApprovalDecisionView> => {
      if (disposed || token !== turnToken || session !== activeSession) return Promise.resolve({ kind: "cancel" });
      settlePendingApproval();
      pendingApproval.set(approvalRequest);
      return new Promise<ApprovalDecisionView>((resolve) => { approvalSettler = resolve; });
    };
    try {
      const result = await activeSession.turn(request, (frame) => {
        if (disposed || token !== turnToken) return;
        enqueueFrame(frame);
      }, onApproval);
      if (!disposed && token === turnToken && session === activeSession) {
        flushFrames();
        outcome.set(result);
      }
    } catch (error) {
      if (!disposed && token === turnToken && session === activeSession) {
        flushFrames();
        turnRefusal.set(toRefusal(error));
      }
    } finally {
      if (!disposed && token === turnToken && session === activeSession) {
        flushFrames();
        settlePendingApproval(); readResumeToken(activeSession); sending.set(false);
      }
    }
  }

  function addAttachment(block?: ContentBlockView): boolean {
    let candidate = block;
    if (!candidate) {
      switch (attachmentKind()) {
        case "text": candidate = { type: "text", text: attachmentText() }; break;
        case "image_base64": candidate = { type: "image_base64", mediaType: attachmentMediaType().trim(), data: attachmentData().trim() }; break;
        case "image_path": candidate = { type: "image_path", path: attachmentPath().trim() }; break;
        case "file_ref": {
          const mimeType = attachmentMimeType().trim();
          candidate = { type: "file_ref", path: attachmentPath().trim(), ...(mimeType ? { mimeType } : {}) };
          break;
        }
      }
    }
    const invalid = validateAttachment(candidate);
    if (invalid) { turnRefusal.set(refusal("INVALID_INPUT", invalid)); return false; }
    attachments.set([...attachments(), candidate]);
    if (!block) {
      attachmentText.set(""); attachmentData.set(""); attachmentPath.set(""); attachmentMimeType.set("");
    }
    turnRefusal.set(null);
    return true;
  }

  function removeAttachment(index: number) {
    if (index >= 0 && index < attachments().length) attachments.set(attachments().filter((_, position) => position !== index));
  }

  function applyResume() {
    const token = resumeToken()?.trim() ?? "";
    if (token) resumePrefill.set(token);
  }

  async function steer(text?: string): Promise<void> {
    const content = (text ?? steerText()).trim(), activeSession = session;
    if (!content) { turnRefusal.set(refusal("INVALID_INPUT", t("console.steerBlank"))); return; }
    if (!activeSession || !sending() || !sessionOpen() || disposed) {
      turnRefusal.set(refusal("INVALID_INPUT", t("console.steerInactive"))); return;
    }
    try {
      await activeSession.steer(content);
      if (!disposed && session === activeSession) { steerText.set(""); turnRefusal.set(null); }
    } catch (error) {
      if (!disposed && session === activeSession) turnRefusal.set(toRefusal(error));
    }
  }

  async function cancelTurn() {
    if (!session || !sending() || cancelling() || closing()) return;
    settlePendingApproval();
    const activeSession = session, token = turnToken;
    cancelling.set(true);
    try {
      await activeSession.cancel();
    } catch (error) {
      if (!disposed && token === turnToken && session === activeSession) turnRefusal.set(toRefusal(error));
    } finally {
      if (!disposed && token === turnToken && session === activeSession) cancelling.set(false);
    }
  }

  async function closeSession() {
    if (!session || closing()) return;
    settlePendingApproval();
    const activeSession = session, token = ++closeToken;
    closing.set(true); closeRefusal.set(null); reclaim.set(null);
    try {
      const proof = await activeSession.close();
      if (disposed || token !== closeToken) return;
      flushFrames();
      clearPendingFrames();
      turnToken += 1; sending.set(false); cancelling.set(false);
      if (session === activeSession) session = null;
      clearSessionModels();
      reclaim.set(proof); sessionOpen.set(false); sessionInfo.set(null);
    } catch (error) {
      if (!disposed && token === closeToken) closeRefusal.set(toRefusal(error));
    } finally {
      if (!disposed && token === closeToken) closing.set(false);
    }
  }

  function dispose() {
    disposed = true;
    clearPendingFrames();
    settlePendingApproval();
    hubOpening = null;
    discoverToken += 1; catalogToken += 1; probeToken += 1; openToken += 1;
    turnToken += 1; closeToken += 1; sessionModelsToken += 1; modelSwitchToken += 1;
    const activeSession = session, activeHub = hub;
    session = null; hub = null;
    void (async () => {
      if (activeSession) await activeSession.close().catch(() => undefined);
      if (activeHub) await activeHub.close().catch(() => undefined);
    })();
  }

  return {
    mode, discovery, discovering, discoveryError, selection, capabilities, inspectorBinding, consoleCapabilities,
    capabilitySupport, pureReasoningSupport, structuredShotSupport, supportedProfiles, capabilityError,
    probing, probe, probeRefusal, profile, profileFilter, selectedBinding, policyChoice, consent, override,
    catalog, catalogRefusal, catalogLoading, customize, sessionOpen, sessionInfo, sessionAdvertisedModels,
    sessionCurrentModel, opening, closing, sending, cancelling, openRefusal, turnRefusal, closeRefusal,
    outcome, reclaim, frames, prompt, outputSchema, instructions, pendingApproval, approvalInput,
    attachments, attachmentKind, attachmentText, attachmentMediaType, attachmentData, attachmentPath,
    attachmentMimeType, resumeToken, resumePrefill, sandboxPolicy, maxTurns, steerText, approvalTimeoutMs,
    effectiveConsent, inputsEditable, destinationFieldEditable,
    hasEditableDestination: () => (["provider", "modelId", "api", "baseUrl"] as const).some(destinationFieldEditable),
    customizeError: () => override() === null ? null : validateDestination(effectiveConsent(), mode(), selection()?.entry ?? null),
    selected: selection, selectedRuntime, availableBindings, consoleBinding, selectRuntime, selectInspection, setProfileFilter,
    setProfile, setBinding, toggleCustomize, editDestination, chooseMode, discover, refreshCatalog,
    selectCatalogDestination, selectAdvertisedModel, runProbe, openSession, sendPrompt,
    resolveApproval: settlePendingApproval, addAttachment, removeAttachment, applyResume,
    clearResume: () => resumePrefill.set(null), steer, cancelTurn, closeSession,
    start: async () => { await discover(); }, dispose,
  };
}
