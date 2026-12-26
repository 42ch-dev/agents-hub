import { AgentsHub } from "agents-hub";
import { DevAgentsHub } from "agents-hub-dev";
import type {
  AdaptationView,
  ApprovalDecisionView,
  ApprovalRequestView,
  CapabilitySupportView,
  CapabilityView,
  ContentBlockView,
  ContractView,
  DestinationView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  ModelView,
  PermissionMode,
  ProbeView,
  ProfileBindingView,
  PureReasoningSupportView,
  ReclaimProofView,
  RefusalView,
  RuntimeView,
  SandboxPolicyView,
  Session,
  StructuredShotSupportView,
  TurnOutcomeView,
  TurnRequestView,
} from "agents-hub";
import { appInfo, host, signal } from "nsh";
import type { Signal } from "nsh";
import { t } from "nsh/i18n";
import {
  adaptationControls,
  adaptationFor,
  bindingForProfile,
  bindingsForProfile,
  canonicalBucketRows,
  defaultBindingIdForProfile,
  probeMode,
  resolveInspectorProfile,
  resolveSpelling,
  selectionAdaptation,
  selectionAdaptationFor,
} from "../helpers/capabilities";
import {
  MAX_FRAMES,
  allowedRuntimes,
  entryProfiles,
  fixtureConsent,
  isFixtureEntry,
  loopbackDefaults,
  realDefaults,
  validateAttachment,
  validateDestination,
  zeroCostBlock,
} from "../helpers/format";
import type {
  ExecutionMode,
  PolicyChoice,
  Profile,
  ProfileFilter,
  Selection,
  SessionInfo,
} from "../helpers/format";

export interface WorkbenchStore {
  mode: Signal<ExecutionMode>;
  discovery: Signal<DiscoveryView | null>;
  discovering: Signal<boolean>;
  discoveryError: Signal<RefusalView | null>;
  selection: Signal<Selection | null>;
  capabilities: Signal<CapabilityView | null>;
  inspectorBinding: Signal<ProfileBindingView | null>;
  consoleCapabilities: Signal<CapabilityView | null>;
  capabilitySupport: Signal<CapabilitySupportView | null>;
  pureReasoningSupport: Signal<PureReasoningSupportView | null>;
  structuredShotSupport: Signal<StructuredShotSupportView | null>;
  supportedProfiles: Signal<Profile[] | null>;
  capabilityError: Signal<RefusalView | null>;
  probing: Signal<boolean>;
  probe: Signal<ProbeView | null>;
  probeRefusal: Signal<RefusalView | null>;
  profile: Signal<Profile>;
  profileFilter: Signal<ProfileFilter>;
  selectedBinding: Signal<string | null>;
  policyChoice: Signal<PolicyChoice>;
  consent: Signal<DestinationView>;
  override: Signal<DestinationView | null>;
  catalog: Signal<ModelCatalogView | null>;
  catalogRefusal: Signal<RefusalView | null>;
  catalogLoading: Signal<boolean>;
  customize: Signal<boolean>;
  sessionOpen: Signal<boolean>;
  sessionInfo: Signal<SessionInfo | null>;
  sessionAdvertisedModels: Signal<ModelView[]>;
  sessionCurrentModel: Signal<ModelView | null>;
  opening: Signal<boolean>;
  closing: Signal<boolean>;
  sending: Signal<boolean>;
  cancelling: Signal<boolean>;
  openRefusal: Signal<RefusalView | null>;
  turnRefusal: Signal<RefusalView | null>;
  closeRefusal: Signal<RefusalView | null>;
  outcome: Signal<TurnOutcomeView | null>;
  reclaim: Signal<ReclaimProofView | null>;
  frames: Signal<FrameView[]>;
  prompt: Signal<string>;
  outputSchema: Signal<string>;
  instructions: Signal<string>;
  pendingApproval: Signal<ApprovalRequestView | null>;
  approvalInput: Signal<string>;
  attachments: Signal<ContentBlockView[]>;
  attachmentKind: Signal<ContentBlockView["type"]>;
  attachmentText: Signal<string>;
  attachmentMediaType: Signal<string>;
  attachmentData: Signal<string>;
  attachmentPath: Signal<string>;
  attachmentMimeType: Signal<string>;
  resumeToken: Signal<string | null>;
  resumePrefill: Signal<string | null>;
  sandboxPolicy: Signal<SandboxPolicyView | null>;
  maxTurns: Signal<string>;
  steerText: Signal<string>;
  effectiveConsent: () => DestinationView;
  inputsEditable: () => boolean;
  destinationFieldEditable: (field: keyof DestinationView) => boolean;
  hasEditableDestination: () => boolean;
  customizeError: () => string | null;
  selected: () => Selection | null;
  selectedRuntime: () => RuntimeView | null;
  availableBindings: () => ProfileBindingView[];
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

function providerOverridePermitted(
  binding: ProfileBindingView | null | undefined,
  catalog: ModelCatalogView | null | undefined,
): boolean {
  if (!binding || binding.supportsModelProvider !== true) return false;
  if (catalog && !catalog.providers.some((row) => row.kind === "real")) return false;
  return true;
}

export function effectiveProviderOverride(
  binding: ProfileBindingView | null | undefined,
  catalog: ModelCatalogView | null | undefined,
  provider: string,
): string | null {
  if (!providerOverridePermitted(binding, catalog)) return null;
  const trimmed = provider.trim();
  if (trimmed === "" || trimmed === "host_managed") return null;
  return trimmed;
}

async function openWorkbenchHub(): Promise<AgentsHub> {
  if (appInfo().development || host.params.devBackend === true) {
    return DevAgentsHub.open();
  }
  return AgentsHub.open();
}

function toRefusal(error: unknown): RefusalView {
  const refusal = AgentsHub.parseRefusal(error);
  if (refusal) return refusal;
  if (error instanceof Error) {
    return { code: "INTERNAL", message: error.message, promptDispatched: false };
  }
  return { code: "INTERNAL", message: String(error), promptDispatched: false };
}

export function createStore(openHub?: () => Promise<AgentsHub>): WorkbenchStore {
  const mode = signal<ExecutionMode>("real");
  const discovery = signal<DiscoveryView | null>(null);
  const discovering = signal(false);
  const discoveryError = signal<RefusalView | null>(null);
  const selection = signal<Selection | null>(null);
  const capabilities = signal<CapabilityView | null>(null);
  const inspectorBinding = signal<ProfileBindingView | null>(null);
  const consoleCapabilities = signal<CapabilityView | null>(null);
  const capabilitySupport = signal<CapabilitySupportView | null>(null);
  const pureReasoningSupport = signal<PureReasoningSupportView | null>(null);
  const structuredShotSupport = signal<StructuredShotSupportView | null>(null);
  const supportedProfiles = signal<Profile[] | null>(null);
  const capabilityError = signal<RefusalView | null>(null);
  const probing = signal(false);
  const probe = signal<ProbeView | null>(null);
  const probeRefusal = signal<RefusalView | null>(null);
  const profile = signal<Profile>("agentic");
  const profileFilter = signal<ProfileFilter>("all");
  const selectedBinding = signal<string | null>(null);
  const policyChoice = signal<PolicyChoice>("denyAll");
  const consent = signal<DestinationView>(realDefaults());
  const override = signal<DestinationView | null>(null);
  const catalog = signal<ModelCatalogView | null>(null);
  const catalogRefusal = signal<RefusalView | null>(null);
  const catalogLoading = signal(false);
  const customize = signal(false);
  const sessionOpen = signal(false);
  const sessionInfo = signal<SessionInfo | null>(null);
  const sessionAdvertisedModels = signal<ModelView[]>([]);
  const sessionCurrentModel = signal<ModelView | null>(null);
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
  const outputSchema = signal('{"type":"object"}');
  const instructions = signal("");
  const pendingApproval = signal<ApprovalRequestView | null>(null);
  const approvalInput = signal("");
  const attachments = signal<ContentBlockView[]>([]);
  const attachmentKind = signal<ContentBlockView["type"]>("text");
  const attachmentText = signal("");
  const attachmentMediaType = signal("image/png");
  const attachmentData = signal("");
  const attachmentPath = signal("");
  const attachmentMimeType = signal("");
  const resumeToken = signal<string | null>(null);
  const resumePrefill = signal<string | null>(null);
  const sandboxPolicy = signal<SandboxPolicyView | null>(null);
  const maxTurns = signal("");
  const steerText = signal("");

  const setSelection = selection.set;
  const setCapabilities = capabilities.set;
  const setInspectorBinding = inspectorBinding.set;
  const setConsoleCapabilities = consoleCapabilities.set;
  const setCapabilitySupport = capabilitySupport.set;
  const setPureReasoningSupport = pureReasoningSupport.set;
  const setStructuredShotSupport = structuredShotSupport.set;
  const setSupportedProfiles = supportedProfiles.set;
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
  const setOutputSchema = outputSchema.set;
  const setInstructions = instructions.set;
  const setSessionOpen = sessionOpen.set;
  const setSessionInfo = sessionInfo.set;
  const setSessionAdvertisedModels = sessionAdvertisedModels.set;
  const setSessionCurrentModel = sessionCurrentModel.set;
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
  let sessionModelsToken = 0;
  let approvalSettler: ((decision: ApprovalDecisionView) => void) | null = null;

  function settlePendingApproval(decision: ApprovalDecisionView = { kind: "cancel" }) {
    const settle = approvalSettler;
    approvalSettler = null;
    if (pendingApproval() !== null) pendingApproval.set(null);
    if (approvalInput() !== "") approvalInput.set("");
    settle?.(decision);
  }

  function resolveApproval(decision: ApprovalDecisionView) {
    settlePendingApproval(decision);
  }

  function readResumeToken(activeSession: Session) {
    if (disposed || session !== activeSession) return;
    try {
      const token = activeSession.resumeToken?.() ?? null;
      resumeToken.set(token && token.trim() !== "" ? token : null);
    } catch {
      // Resume tokens are optional per driver.
    }
  }

  function effectiveConsent(): DestinationView {
    return override() ?? consent();
  }

  function inputsEditable(): boolean {
    return catalog()?.customizable === true && customize();
  }

  function destinationFieldEditable(field: keyof DestinationView): boolean {
    const runtime = selectedRuntime();
    if (!runtime || sessionOpen() || opening() || closing()) return false;
    if (field === "api" || field === "baseUrl") return inputsEditable();
    if (field !== "modelId" && field !== "provider") return false;
    if (mode() !== "real") return false;
    const currentProfile = profile();
    if (currentProfile === "pure_reasoning") return inputsEditable();
    const binding = bindingForProfile(
      selectionAdaptationFor(discovery(), selected()),
      currentProfile,
      availableBindings().length > 1 ? selectedBinding() : null,
    );
    if (binding?.supportsModelSelection !== true) return false;
    if (field === "modelId") return true;
    return providerOverridePermitted(binding, catalog());
  }

  function hasEditableDestination(): boolean {
    return (
      destinationFieldEditable("provider") ||
      destinationFieldEditable("modelId") ||
      destinationFieldEditable("api") ||
      destinationFieldEditable("baseUrl")
    );
  }

  function clearSessionModels() {
    sessionModelsToken += 1;
    setSessionAdvertisedModels([]);
    setSessionCurrentModel(null);
  }

  async function loadSessionModels(activeSession: Session) {
    const token = sessionModelsToken;
    const stillCurrent = () =>
      !disposed && token === sessionModelsToken && session === activeSession && sessionOpen();
    await Promise.all([
      (async () => {
        try {
          const models = await activeSession.advertisedModels?.();
          if (stillCurrent() && models) setSessionAdvertisedModels(models);
        } catch {
          // Session-advertised models are optional; refusals are ignored.
        }
      })(),
      (async () => {
        try {
          const current = await activeSession.currentModel?.();
          if (stillCurrent()) setSessionCurrentModel(current ?? null);
        } catch {
          // Current model is optional; refusals are ignored.
        }
      })(),
    ]);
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

  function availableBindings(): ProfileBindingView[] {
    const runtime = selectedRuntime();
    if (!runtime) return [];
    return bindingsForProfile(adaptationFor(discovery(), runtime.entry), profile());
  }

  function syncSelectedBinding(adaptation: AdaptationView | null, nextProfile: Profile) {
    const candidates = bindingsForProfile(adaptation, nextProfile);
    selectedBinding.set(
      candidates.length > 1 ? defaultBindingIdForProfile(adaptation, nextProfile) : null,
    );
  }

  function resetTarget(nextMode: ExecutionMode) {
    catalogToken += 1;
    probeToken += 1;
    clearSessionModels();
    setProbing(false);
    setProbe(null);
    setProbeRefusal(null);
    setCatalog(null);
    setCatalogRefusal(null);
    setCatalogLoading(false);
    setCustomize(false);
    setOverride(null);
    setCapabilities(null);
    setConsoleCapabilities(null);
    setCapabilitySupport(null);
    setPureReasoningSupport(null);
    setStructuredShotSupport(null);
    setSupportedProfiles(null);
    setCapabilityError(null);
    setConsent(nextMode === "loopback" ? loopbackDefaults() : realDefaults());
    setFrames([]);
    setOutputSchema('{"type":"object"}');
    setInstructions("");
    settlePendingApproval();
    attachments.set([]);
    resumeToken.set(null);
    resumePrefill.set(null);
    sandboxPolicy.set(null);
    maxTurns.set("");
    steerText.set("");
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
    policyChoice.set("denyAll");
    selectedBinding.set(null);
  }

  function inspectBindingRow(
    runtime: RuntimeView,
    targetProfile: Profile,
  ): ProfileBindingView {
    const activeHub = hub;
    if (!activeHub) throw new Error("hub unavailable");
    const adaptation = adaptationFor(discovery(), runtime.entry);
    const binding = bindingForProfile(adaptation, targetProfile, selectedBinding());
    if (binding) {
      return activeHub.inspectProfileBinding(runtime, binding.binding, targetProfile);
    }
    return activeHub.inspectProfile(runtime, targetProfile);
  }

  function loadInspectorCapabilities(runtime: RuntimeView, filter: ProfileFilter) {
    if (!hub) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    const hostProfiles = adaptation?.supportedProfiles ?? [];
    setSupportedProfiles(hostProfiles.length > 0 ? hostProfiles : null);
    const targetProfile = resolveInspectorProfile(filter, hostProfiles, adaptation);
    try {
      const inspection = inspectBindingRow(runtime, targetProfile);
      setInspectorBinding(inspection);
      setCapabilities(inspection.capabilities);
      setCapabilitySupport(inspection.support);
      setPureReasoningSupport(inspection.pureReasoningSupport);
      setStructuredShotSupport(inspection.structuredShotSupport);
      setCapabilityError(null);
    } catch (error) {
      setInspectorBinding(null);
      setCapabilities(null);
      setCapabilitySupport(null);
      setPureReasoningSupport(null);
      setStructuredShotSupport(null);
      setCapabilityError(toRefusal(error));
    }
  }

  function loadConsoleCapabilities(runtime: RuntimeView | null, nextProfile: Profile) {
    if (!hub || !runtime) {
      setConsoleCapabilities(null);
      if (policyChoice() === "allowAll") policyChoice.set("denyAll");
      return;
    }
    try {
      const next = inspectBindingRow(runtime, nextProfile).capabilities;
      setConsoleCapabilities(next);
      if (!next.permissionPolicy && policyChoice() === "allowAll") {
        policyChoice.set("denyAll");
      }
    } catch {
      setConsoleCapabilities(null);
      if (policyChoice() === "allowAll") policyChoice.set("denyAll");
    }
  }

  function setProfileFilter(next: ProfileFilter) {
    profileFilter.set(next);
    const runtime = selectedRuntime();
    if (hub && runtime) {
      loadInspectorCapabilities(runtime, next);
    }
  }

  function setProfile(next: Profile) {
    if (sessionOpen() || opening() || closing()) return;
    profile.set(next);
    resumePrefill.set(null);
    const runtime = selectedRuntime();
    syncSelectedBinding(runtime ? adaptationFor(discovery(), runtime.entry) : null, next);
    loadConsoleCapabilities(runtime, next);
    if (runtime) loadInspectorCapabilities(runtime, profileFilter());
  }

  function setBinding(next: string | null) {
    if (sessionOpen() || opening() || closing()) return;
    selectedBinding.set(next);
    const runtime = selectedRuntime();
    if (!runtime) return;
    loadConsoleCapabilities(runtime, profile());
    loadInspectorCapabilities(runtime, profileFilter());
  }

  function selectRuntime(runtime: RuntimeView | null, nextMode: ExecutionMode) {
    if (sessionOpen() || opening() || closing()) return;
    resetTarget(nextMode);
    if (runtime) {
      const profiles = entryProfiles(discovery(), runtime.entry);
      const mustLockPureReasoning =
        nextMode === "loopback" &&
        !isFixtureEntry(runtime.entry) &&
        profiles.includes("pure_reasoning");
      if (mustLockPureReasoning) {
        if (profile() !== "pure_reasoning") profile.set("pure_reasoning");
      } else if (profiles.length > 0 && !profiles.includes(profile())) {
        const preference =
          nextMode === "loopback" && !isFixtureEntry(runtime.entry)
            ? LOOPBACK_PROFILE_PREFERENCE
            : PROFILE_PREFERENCE;
        const nextProfile = preference.find((candidate) => profiles.includes(candidate));
        if (nextProfile) profile.set(nextProfile);
      }
    }
    if (!runtime) {
      setSelection(null);
      selectedBinding.set(null);
      policyChoice.set("denyAll");
      return;
    }
    setSelection({ entry: runtime.entry, spelling: runtime.entry, handle: runtime.handle });
    syncSelectedBinding(adaptationFor(discovery(), runtime.entry), profile());
    if (nextMode === "loopback") {
      if (runtime.entry === "fixture-scripted") {
        setConsent(fixtureConsent());
      } else if (entryProfiles(discovery(), runtime.entry).includes("pure_reasoning")) {
        setConsent(loopbackDefaults());
      }
    }
    if (hub) {
      loadInspectorCapabilities(runtime, profileFilter());
      loadConsoleCapabilities(runtime, profile());
    } else if (policyChoice() === "allowAll") {
      policyChoice.set("denyAll");
    }
    if (hub) void loadCatalog(runtime, nextMode);
  }

  async function loadCatalog(runtime: RuntimeView, nextMode: ExecutionMode, refresh = false) {
    if (!hub) return;
    if (sessionOpen() || opening() || closing()) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    if (adaptation?.catalogAvailable === false && adaptation.catalogTier !== "default_only") {
      catalogToken += 1;
      setCatalogLoading(false);
      setCatalog(null);
      setCatalogRefusal(null);
      setCustomize(false);
      if (refresh) setOverride(null);
      if (nextMode === "loopback" && runtime.entry === "fixture-scripted") {
        setConsent(fixtureConsent());
      } else if (nextMode === "loopback") {
        setConsent(loopbackDefaults());
      } else {
        setConsent(realDefaults());
      }
      return;
    }
    const token = ++catalogToken;
    setCatalogLoading(true);
    setCatalogRefusal(null);
    setCatalog(null);
    if (refresh) {
      setCustomize(false);
      setOverride(null);
    }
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
      if (refresh) setOverride(null);
      if (nextMode === "loopback") {
        setConsent(runtime.entry === "fixture-scripted" ? fixtureConsent() : loopbackDefaults());
      }
    } catch (error) {
      if (!stillCurrent()) return;
      setCatalog(null);
      setCatalogRefusal(toRefusal(error));
      setCustomize(false);
      if (refresh) setOverride(null);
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

  async function selectAdvertisedModel(model: ModelView) {
    if (disposed || closing()) return;
    const effective = effectiveConsent();
    const modelProvider = model.provider?.trim() ?? "";
    setOverride(
      modelProvider !== ""
        ? { ...effective, modelId: model.modelId, provider: modelProvider }
        : { ...effective, modelId: model.modelId },
    );
    if (sending() || !session || !sessionOpen()) return;
    const info = sessionInfo();
    const adaptation = info ? adaptationFor(discovery(), info.entry) : null;
    const driver = bindingForProfile(
      adaptation,
      info?.profile ?? profile(),
      info?.binding,
    )?.driver;
    let selection: Parameters<Session["setModel"]>[0] | null = null;
    if (driver === "acp") {
      selection = { modelId: model.modelId };
    } else if (driver === "pi_rpc") {
      const provider = modelProvider !== "" ? modelProvider : effective.provider.trim();
      if (provider !== "" && provider !== "host_managed") {
        selection = { provider, modelId: model.modelId };
      }
    }
    if (!selection) return;
    const activeSession = session;
    try {
      await activeSession.setModel(selection);
      if (!disposed && session === activeSession && sessionOpen()) {
        setSessionCurrentModel(model);
        setTurnRefusal(null);
      }
    } catch (error) {
      if (!disposed && session === activeSession) setTurnRefusal(toRefusal(error));
    }
  }

  function toggleCustomize() {
    if (catalog()?.customizable !== true || sessionOpen() || opening() || closing()) return;
    const nextCustomize = !customize();
    if (!nextCustomize && override() !== null) {
      const effective = effectiveConsent();
      const base = consent();
      setOverride(
        effective.modelId !== base.modelId || effective.provider !== base.provider
          ? { ...base, modelId: effective.modelId, provider: effective.provider }
          : null,
      );
    }
    setCustomize(nextCustomize);
  }

  function editDestination(field: keyof DestinationView, value: string) {
    if (!destinationFieldEditable(field)) return;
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
        const pending = (openHub ?? openWorkbenchHub)();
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
      const adaptation = adaptationFor(discovery(), runtime.entry);
      const hostProfiles = supportedProfiles() ?? adaptation?.supportedProfiles ?? [];
      const targetProfile = resolveInspectorProfile(profileFilter(), hostProfiles, adaptation);
      const result = await hub.probeFor(runtime, targetProfile);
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
    const invalid = validateDestination(effectiveConsent(), mode(), runtime.entry);
    if (invalid) {
      setOpenRefusal({ code: "INVALID_INPUT", message: invalid, promptDispatched: false });
      return;
    }
    const blocked = zeroCostBlock(
      mode(),
      runtime.entry,
      profile(),
      effectiveConsent(),
      entryProfiles(discovery(), runtime.entry),
    );
    if (blocked) {
      setOpenRefusal({ code: "UNSUPPORTED", message: blocked, promptDispatched: false });
      return;
    }
    const maxTurnsRaw = maxTurns().trim();
    let parsedMaxTurns: number | null = null;
    if (profile() === "agentic" && maxTurnsRaw !== "") {
      const value = Number(maxTurnsRaw);
      if (!Number.isInteger(value) || value <= 0) {
        setOpenRefusal({
          code: "INVALID_INPUT",
          message: t("console.invalidMaxTurns"),
          promptDispatched: false,
        });
        return;
      }
      parsedMaxTurns = value;
    }
    const token = ++openToken;
    settlePendingApproval();
    resumeToken.set(null);
    setOpening(true);
    setOpenRefusal(null);
    setTurnRefusal(null);
    setCloseRefusal(null);
    setOutcome(null);
    setReclaim(null);
    setFrames([]);
    sessionModelsToken += 1;
    const requestedProfile = profile();
    const adaptation = adaptationFor(discovery(), runtime.entry);
    const bindingCandidates = bindingsForProfile(adaptation, requestedProfile);
    const effectiveBindingId =
      bindingCandidates.length > 1
        ? (selectedBinding() ?? defaultBindingIdForProfile(adaptation, requestedProfile))
        : null;
    const requestedPolicy = requestedProfile === "agentic" ? policyChoice() : "none";
    const requestedMode: PermissionMode | null =
      requestedProfile !== "agentic" || requestedPolicy === "none" ? null : requestedPolicy;
    const contract: ContractView = { profile: requestedProfile, timeoutMs: 30_000 };
    if (effectiveBindingId) {
      contract.binding = effectiveBindingId;
    }
    if (requestedProfile === "agentic" && requestedMode !== null) {
      contract.permissionMode = requestedMode;
    }
    if ((requestedProfile === "structured_shot" || requestedProfile === "agentic") && mode() === "real") {
      const binding = bindingForProfile(adaptation, requestedProfile, effectiveBindingId);
      const effective = effectiveConsent();
      const modelId = effective.modelId.trim();
      const provider = effectiveProviderOverride(binding, catalog(), effective.provider);
      if (binding?.supportsModelSelection && modelId !== "") {
        contract.model = provider !== null ? { provider, modelId } : { modelId };
      }
    }
    const resumeValue = resumePrefill()?.trim() ?? "";
    if (resumeValue) contract.resume = resumeValue;
    if (requestedProfile === "agentic") {
      const sandbox = sandboxPolicy();
      if (sandbox !== null) contract.sandboxPolicy = sandbox;
      const agentInstructions = instructions().trim();
      if (agentInstructions) contract.instructions = agentInstructions;
      if (parsedMaxTurns !== null) contract.maxTurns = parsedMaxTurns;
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
        binding: effectiveBindingId,
        mode: requestedMode,
      });
      setSessionOpen(true);
      resumePrefill.set(null);
      readResumeToken(opened);
      void loadSessionModels(opened);
    } catch (error) {
      if (!disposed && token === openToken) setOpenRefusal(toRefusal(error));
    } finally {
      if (!disposed && token === openToken) setOpening(false);
    }
  }

  async function sendPrompt() {
    if (!hub || !session || sending() || closing() || opening()) return;
    const info = sessionInfo();
    const requestedProfile = info?.profile ?? profile();
    const targetEntry = info?.entry ?? selected()?.entry ?? null;
    const invalid = validateDestination(effectiveConsent(), mode(), targetEntry);
    if (invalid) {
      setTurnRefusal({ code: "INVALID_INPUT", message: invalid, promptDispatched: false });
      return;
    }
    const blocked = zeroCostBlock(
      mode(),
      targetEntry,
      requestedProfile,
      effectiveConsent(),
      entryProfiles(discovery(), targetEntry),
    );
    if (blocked) {
      setTurnRefusal({ code: "UNSUPPORTED", message: blocked, promptDispatched: false });
      return;
    }
    const attachmentBlocks = attachments();
    if (attachmentBlocks.length > 0) {
      const attachmentError =
        requestedProfile !== "agentic"
          ? t("console.attachmentsAgenticOnly")
          : attachmentBlocks.map(validateAttachment).find((message) => message !== null);
      if (attachmentError) {
        setTurnRefusal({ code: "INVALID_INPUT", message: attachmentError, promptDispatched: false });
        return;
      }
    }
    const request: TurnRequestView = { profile: requestedProfile, prompt: prompt() };
    const instructionsText = instructions().trim();
    if (requestedProfile === "pure_reasoning") {
      request.consent = effectiveConsent();
      request.outputSchema = { type: "object" };
      if (instructionsText) request.instructions = instructionsText;
    } else if (requestedProfile === "structured_shot") {
      let parsed: unknown = null;
      try {
        parsed = JSON.parse(outputSchema());
      } catch {
        parsed = null;
      }
      if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
        setTurnRefusal({
          code: "INVALID_INPUT",
          message: t("console.invalidOutputSchema"),
          promptDispatched: false,
        });
        return;
      }
      request.outputSchema = parsed;
      if (instructionsText) request.instructions = instructionsText;
    }
    if (requestedProfile === "agentic" && attachmentBlocks.length > 0) {
      request.attachments = attachmentBlocks;
    }
    const token = ++turnToken;
    settlePendingApproval();
    setSending(true);
    setCancelling(false);
    setTurnRefusal(null);
    setOutcome(null);
    setFrames([]);
    const activeSession = session;
    const onApproval = (approvalRequest: ApprovalRequestView): Promise<ApprovalDecisionView> => {
      if (disposed || token !== turnToken || session !== activeSession) {
        return Promise.resolve({ kind: "cancel" });
      }
      settlePendingApproval();
      pendingApproval.set(approvalRequest);
      return new Promise<ApprovalDecisionView>((resolve) => {
        approvalSettler = resolve;
      });
    };
    try {
      const result = await activeSession.turn(
        request,
        (frame) => {
          if (disposed || token !== turnToken) return;
          frames.update((previous) => {
            const next = previous.length >= MAX_FRAMES ? previous.slice(1) : previous.slice();
            next.push(frame);
            return next;
          });
        },
        onApproval,
      );
      if (!disposed && token === turnToken && session === activeSession) setOutcome(result);
    } catch (error) {
      if (!disposed && token === turnToken && session === activeSession) {
        setTurnRefusal(toRefusal(error));
      }
    } finally {
      if (!disposed && token === turnToken && session === activeSession) {
        settlePendingApproval();
        readResumeToken(activeSession);
        setSending(false);
      }
    }
  }

  function addAttachment(block?: ContentBlockView): boolean {
    let candidate = block;
    if (!candidate) {
      switch (attachmentKind()) {
        case "text":
          candidate = { type: "text", text: attachmentText() };
          break;
        case "image_base64":
          candidate = {
            type: "image_base64",
            mediaType: attachmentMediaType().trim(),
            data: attachmentData().trim(),
          };
          break;
        case "image_path":
          candidate = { type: "image_path", path: attachmentPath().trim() };
          break;
        case "file_ref": {
          const mimeType = attachmentMimeType().trim();
          candidate = {
            type: "file_ref",
            path: attachmentPath().trim(),
            ...(mimeType ? { mimeType } : {}),
          };
          break;
        }
      }
    }
    const invalid = validateAttachment(candidate);
    if (invalid) {
      setTurnRefusal({ code: "INVALID_INPUT", message: invalid, promptDispatched: false });
      return false;
    }
    attachments.set([...attachments(), candidate]);
    if (!block) {
      attachmentText.set("");
      attachmentData.set("");
      attachmentPath.set("");
      attachmentMimeType.set("");
    }
    setTurnRefusal(null);
    return true;
  }

  function removeAttachment(index: number) {
    const list = attachments();
    if (index < 0 || index >= list.length) return;
    attachments.set(list.filter((_, position) => position !== index));
  }

  function applyResume() {
    const token = resumeToken()?.trim() ?? "";
    if (token) resumePrefill.set(token);
  }

  function clearResume() {
    resumePrefill.set(null);
  }

  async function steer(text?: string): Promise<void> {
    const content = (text ?? steerText()).trim();
    const activeSession = session;
    if (!content) {
      setTurnRefusal({
        code: "INVALID_INPUT",
        message: t("console.steerBlank"),
        promptDispatched: false,
      });
      return;
    }
    if (!activeSession || !sending() || !sessionOpen() || disposed) {
      setTurnRefusal({
        code: "INVALID_INPUT",
        message: t("console.steerInactive"),
        promptDispatched: false,
      });
      return;
    }
    try {
      await activeSession.steer(content);
      if (!disposed && session === activeSession) {
        steerText.set("");
        setTurnRefusal(null);
      }
    } catch (error) {
      if (!disposed && session === activeSession) setTurnRefusal(toRefusal(error));
    }
  }

  async function cancelTurn() {
    if (!session || !sending() || cancelling() || closing()) return;
    settlePendingApproval();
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
    if (!session || closing()) return;
    settlePendingApproval();
    const activeSession = session;
    const token = ++closeToken;
    setClosing(true);
    setCloseRefusal(null);
    setReclaim(null);
    try {
      const proof = await activeSession.close();
      if (disposed || token !== closeToken) return;
      turnToken += 1;
      setSending(false);
      setCancelling(false);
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
    settlePendingApproval();
    hubOpening = null;
    discoverToken += 1;
    catalogToken += 1;
    probeToken += 1;
    openToken += 1;
    turnToken += 1;
    closeToken += 1;
    sessionModelsToken += 1;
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
    inspectorBinding,
    consoleCapabilities,
    capabilitySupport,
    pureReasoningSupport,
    structuredShotSupport,
    supportedProfiles,
    capabilityError,
    probing,
    probe,
    probeRefusal,
    profile,
    profileFilter,
    selectedBinding,
    policyChoice,
    consent,
    override,
    catalog,
    catalogRefusal,
    catalogLoading,
    customize,
    sessionOpen,
    sessionInfo,
    sessionAdvertisedModels,
    sessionCurrentModel,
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
    outputSchema,
    instructions,
    pendingApproval,
    approvalInput,
    attachments,
    attachmentKind,
    attachmentText,
    attachmentMediaType,
    attachmentData,
    attachmentPath,
    attachmentMimeType,
    resumeToken,
    resumePrefill,
    sandboxPolicy,
    maxTurns,
    steerText,
    effectiveConsent,
    inputsEditable,
    destinationFieldEditable,
    hasEditableDestination,
    customizeError,
    selected,
    selectedRuntime,
    availableBindings,
    selectRuntime,
    selectInspection,
    setProfileFilter,
    setProfile,
    setBinding,
    toggleCustomize,
    editDestination,
    chooseMode,
    discover,
    refreshCatalog,
    selectCatalogDestination,
    selectAdvertisedModel,
    runProbe,
    openSession,
    sendPrompt,
    resolveApproval,
    addAttachment,
    removeAttachment,
    applyResume,
    clearResume,
    steer,
    cancelTurn,
    closeSession,
    start,
    dispose,
  };
}
