import { AgentsHub } from "agents-hub";
import type {
  CapabilitySupportView,
  CapabilityView,
  ContractView,
  DestinationView,
  DiscoveryView,
  FrameView,
  ModelCatalogView,
  PermissionMode,
  ProbeView,
  PureReasoningSupportView,
  ReclaimProofView,
  RefusalView,
  RuntimeView,
  Session,
  StructuredShotSupportView,
  TurnOutcomeView,
  TurnRequestView,
} from "agents-hub";
import { signal } from "nsh";
import type { Signal } from "nsh";
import { t } from "nsh/i18n";
import {
  adaptationControls,
  adaptationFor,
  bindingForProfile,
  canonicalBucketRows,
  probeMode,
  resolveInspectorProfile,
  resolveSpelling,
  selectionAdaptation,
} from "../helpers/capabilities";
import {
  MAX_FRAMES,
  STRUCTURED_SHOT_DEADLINE_MS,
  allowedRuntimes,
  catalogDestinations,
  entryProfiles,
  fixtureConsent,
  isFixtureEntry,
  loopbackDefaults,
  realDefaults,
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
  policyChoice: Signal<PolicyChoice>;
  consent: Signal<DestinationView>;
  override: Signal<DestinationView | null>;
  catalog: Signal<ModelCatalogView | null>;
  catalogRefusal: Signal<RefusalView | null>;
  catalogLoading: Signal<boolean>;
  customize: Signal<boolean>;
  sessionOpen: Signal<boolean>;
  sessionInfo: Signal<SessionInfo | null>;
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
  effectiveConsent: () => DestinationView;
  inputsEditable: () => boolean;
  customizeError: () => string | null;
  selected: () => Selection | null;
  selectedRuntime: () => RuntimeView | null;
  selectRuntime: (runtime: RuntimeView | null, nextMode: ExecutionMode) => void;
  selectInspection: (spelling: string) => void;
  setProfileFilter: (next: ProfileFilter) => void;
  setProfile: (next: Profile) => void;
  toggleCustomize: () => void;
  editDestination: (field: keyof DestinationView, value: string) => void;
  chooseMode: (next: ExecutionMode) => void;
  discover: () => Promise<void>;
  refreshCatalog: () => Promise<void>;
  selectCatalogDestination: (destination: DestinationView) => void;
  runProbe: () => Promise<void>;
  openSession: () => Promise<void>;
  sendPrompt: () => Promise<void>;
  cancelTurn: () => Promise<void>;
  closeSession: () => Promise<void>;
  start: () => Promise<void>;
  dispose: () => void;
}

const PROFILE_PREFERENCE: Profile[] = ["agentic", "pure_reasoning", "structured_shot"];
const LOOPBACK_PROFILE_PREFERENCE: Profile[] = ["pure_reasoning", "agentic", "structured_shot"];
// Drivers that both declare StructuredShot and support model selection.
const STRUCTURED_SHOT_MODEL_DRIVERS = new Set(["codex", "omp_structured_shot"]);

function toRefusal(error: unknown): RefusalView {
  const refusal = AgentsHub.parseRefusal(error);
  if (refusal) return refusal;
  if (error instanceof Error) return { code: "INTERNAL", message: error.message };
  return { code: "INTERNAL", message: String(error) };
}

export function createStore(openHub?: () => Promise<AgentsHub>): WorkbenchStore {
  const mode = signal<ExecutionMode>("real");
  const discovery = signal<DiscoveryView | null>(null);
  const discovering = signal(false);
  const discoveryError = signal<RefusalView | null>(null);
  const selection = signal<Selection | null>(null);
  const capabilities = signal<CapabilityView | null>(null);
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
    setConsoleCapabilities(null);
    setCapabilitySupport(null);
    setPureReasoningSupport(null);
    setStructuredShotSupport(null);
    setSupportedProfiles(null);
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

  function loadInspectorCapabilities(runtime: RuntimeView, filter: ProfileFilter) {
    if (!hub) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    let hostProfiles: Profile[];
    try {
      hostProfiles = hub.supportedProfiles(runtime);
    } catch (error) {
      setCapabilities(null);
      setCapabilitySupport(null);
      setPureReasoningSupport(null);
      setStructuredShotSupport(null);
      setSupportedProfiles(null);
      setCapabilityError(toRefusal(error));
      return;
    }
    setSupportedProfiles(hostProfiles);
    const targetProfile = resolveInspectorProfile(filter, hostProfiles, adaptation);
    try {
      const nextCapabilities = hub.capabilitiesFor(runtime, targetProfile);
      const nextSupport = hub.capabilitySupportFor(runtime, targetProfile);
      const nextPureSupport = hub.pureReasoningSupportFor(runtime, targetProfile);
      const nextStructuredShotSupport = hub.structuredShotSupportFor(runtime, targetProfile);
      setCapabilities(nextCapabilities);
      setCapabilitySupport(nextSupport);
      setPureReasoningSupport(nextPureSupport);
      setStructuredShotSupport(nextStructuredShotSupport);
      setCapabilityError(null);
    } catch (error) {
      const refusal = toRefusal(error);
      const binding = bindingForProfile(adaptation, targetProfile);
      if (refusal.code === "UNSUPPORTED" && binding) {
        setCapabilities(null);
        setCapabilitySupport(binding.support);
        setPureReasoningSupport(binding.pureReasoningSupport);
        setStructuredShotSupport(binding.structuredShotSupport);
        setCapabilityError(null);
      } else {
        setCapabilities(null);
        setCapabilitySupport(null);
        setPureReasoningSupport(null);
        setStructuredShotSupport(null);
        setSupportedProfiles(null);
        setCapabilityError(refusal);
      }
    }
  }

  function loadConsoleCapabilities(runtime: RuntimeView | null, nextProfile: Profile) {
    if (!hub || !runtime) {
      setConsoleCapabilities(null);
      if (policyChoice() === "allowAll") policyChoice.set("none");
      return;
    }
    try {
      const next = hub.capabilitiesFor(runtime, nextProfile);
      setConsoleCapabilities(next);
      if (!next.permissionPolicy && policyChoice() === "allowAll") {
        policyChoice.set("none");
      }
    } catch {
      setConsoleCapabilities(null);
      if (policyChoice() === "allowAll") policyChoice.set("none");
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
    loadConsoleCapabilities(selectedRuntime(), next);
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
      policyChoice.set("none");
      return;
    }
    setSelection({ entry: runtime.entry, spelling: runtime.entry, handle: runtime.handle });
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
      policyChoice.set("none");
    }
    if (hub) void loadCatalog(runtime, nextMode);
  }

  async function loadCatalog(runtime: RuntimeView, nextMode: ExecutionMode, refresh = false) {
    if (!hub) return;
    if (sessionOpen() || opening() || closing()) return;
    const adaptation = adaptationFor(discovery(), runtime.entry);
    if (adaptation?.catalogAvailable === false) {
      catalogToken += 1;
      setCatalogLoading(false);
      setCatalog(null);
      setCatalogRefusal({ code: "UNSUPPORTED", message: t("catalog.unsupported") });
      setCustomize(false);
      setOverride(null);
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
    const invalid = customizeError();
    if (invalid) {
      setOpenRefusal({ code: "INVALID_INPUT", message: invalid });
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
    if (requestedProfile === "structured_shot" && mode() === "real") {
      const binding = bindingForProfile(adaptationFor(discovery(), runtime.entry), requestedProfile);
      const driver = binding?.driver ?? null;
      const effective = effectiveConsent();
      const modelId = effective.modelId.trim();
      const provider = effective.provider.trim();
      if (driver !== null && STRUCTURED_SHOT_MODEL_DRIVERS.has(driver) && modelId !== "") {
        contract.model = provider !== "" ? { provider, modelId } : { modelId };
      }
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
    const targetEntry = info?.entry ?? selected()?.entry ?? null;
    const blocked = zeroCostBlock(
      mode(),
      targetEntry,
      requestedProfile,
      effectiveConsent(),
      entryProfiles(discovery(), targetEntry),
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
    } else if (requestedProfile === "structured_shot") {
      request.outputSchema = { type: "object" };
      request.deadlineMs = STRUCTURED_SHOT_DEADLINE_MS;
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
    setProfileFilter,
    setProfile,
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
