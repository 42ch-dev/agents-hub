//! Opaque runtime, capability and refusal values for Native Shell.

use std::collections::BTreeMap;
use std::path::PathBuf;
#[cfg(feature = "fixture")]
use std::rc::Rc;
#[cfg(feature = "fixture")]
use std::sync::atomic::AtomicU64;
#[cfg(any(feature = "fixture", test))]
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, Supervisor, TreeExit,
};
use agents_hub::{
    Capabilities, CatalogSource, Destination, Driver, FrameSink, ModelCatalog, ModelInfo,
    PermissionDecision, PermissionRequest, ProviderInfo, PureReasoning, Refusal, Refused,
    RuntimeRegistry, Session as DriverSession, SessionOptions, StopReason, Transport, TurnFrame,
    TurnOutcome, TurnRequest,
};
#[cfg(any(feature = "fixture", test))]
use agents_hub::{DriverId, ProbeReport, SessionHandle};
#[cfg(any(feature = "fixture", test))]
use async_trait::async_trait;
use nsh_core::element::{
    Callback, Instance, JsError, JsObject, PropEnum, Registry, class, native_module,
};
#[cfg(feature = "fixture")]
use nsh_core::fake::Fake;
use serde_json::Value;
#[cfg(feature = "fixture")]
use serde_json::json;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
pub mod callback;
mod events;
#[cfg(feature = "fixture")]
mod fixture_process;
#[cfg(feature = "fixture")]
mod latency;
use events::{EventMapper, MAX_BYTES_PER_TURN, MAX_FRAMES_PER_TURN};
pub use events::{FrameView, StatusMessage};
#[cfg(feature = "fixture")]
use latency::LatencyTurnView;

/// The native set imported as `agents-hub`.
#[native_module("agents-hub")]
fn native(registry: &mut Registry) {
    registry.class::<AgentsHub>();
    registry.class::<Session>();
    #[cfg(feature = "fixture")]
    {
        registry.fake("agents-hub", Arc::new(fixture::HubFake));
        backend()
            .expect("fixture backend")
            .add_driver(Arc::new(fixture_process::LatencyDriver));
    }
}

type DriverList = Vec<(Transport, Arc<dyn Driver>)>;

#[derive(Clone)]
struct Backend {
    registry: RuntimeRegistry,
    runtimes: Arc<Mutex<BTreeMap<String, Transport>>>,
    drivers: Arc<Mutex<DriverList>>,
}

impl Backend {
    fn new() -> Self {
        Self {
            registry: RuntimeRegistry::new(),
            runtimes: Arc::new(Mutex::new(BTreeMap::new())),
            drivers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn driver(&self, transport: &Transport) -> Result<Arc<dyn Driver>, Refused> {
        let drivers = self.drivers.lock().expect("driver registry poisoned");
        drivers
            .iter()
            .find(|(candidate, _)| same_transport(candidate, transport))
            .map(|(_, driver)| driver.clone())
            .ok_or(Refusal::Unsupported.into())
    }

    #[cfg(any(
        feature = "acp",
        feature = "codex",
        feature = "claude",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "fixture",
        test
    ))]
    fn add_driver(&self, driver: Arc<dyn Driver>) {
        self.drivers
            .lock()
            .expect("driver registry poisoned")
            .push((driver.transport(), driver));
    }

    fn runtime_handle(&self, token: &str) -> Result<agents_hub::RuntimeHandle, Refused> {
        self.registry
            .list()
            .into_iter()
            .find(|handle| handle.as_str() == token)
            .ok_or(Refusal::UnknownRuntime.into())
    }

    fn runtime_transport(&self, token: &str) -> Result<Transport, Refused> {
        self.runtimes
            .lock()
            .expect("runtime registry poisoned")
            .get(token)
            .cloned()
            .ok_or(Refusal::UnknownRuntime.into())
    }

    fn register(&self, token: String, transport: Transport) {
        self.runtimes
            .lock()
            .expect("runtime registry poisoned")
            .insert(token, transport);
    }
}

/// Compares driver identity: the variant plus `sdk` / `protocol`; launch `args` are not identity.
fn same_transport(a: &Transport, b: &Transport) -> bool {
    match (a, b) {
        (Transport::Acp { .. }, Transport::Acp { .. }) => true,
        (Transport::NativeSdk { sdk: x, .. }, Transport::NativeSdk { sdk: y, .. }) => x == y,
        (Transport::Rpc { protocol: x, .. }, Transport::Rpc { protocol: y, .. }) => x == y,
        _ => false,
    }
}

static BACKEND: std::sync::LazyLock<Mutex<Option<Backend>>> = std::sync::LazyLock::new(|| {
    let backend = Backend::new();
    #[cfg(feature = "acp")]
    backend.add_driver(Arc::new(agents_hub::AcpDriver::new()));
    #[cfg(feature = "codex")]
    backend.add_driver(Arc::new(agents_hub::CodexDriver));
    #[cfg(feature = "claude")]
    backend.add_driver(Arc::new(agents_hub::ClaudeDriver));
    #[cfg(feature = "dsh")]
    backend.add_driver(Arc::new(agents_hub::DshDriver::default()));
    #[cfg(feature = "omp-rpc")]
    backend.add_driver(Arc::new(agents_hub::OmpRpcDriver::new()));
    #[cfg(feature = "pi-rpc")]
    backend.add_driver(Arc::new(agents_hub::PiRpcDriver::default()));
    #[cfg(feature = "fixture")]
    backend.add_driver(Arc::new(fixture::ScriptedDriver));
    Mutex::new(Some(backend))
});

fn backend() -> Result<Backend, Refused> {
    BACKEND
        .lock()
        .expect("backend registry poisoned")
        .clone()
        .ok_or(Refusal::HandleClosed.into())
}

fn scripted_transport(transport: &Transport) -> bool {
    #[cfg(feature = "fixture")]
    {
        matches!(transport, Transport::Rpc { protocol, .. } if protocol == "agents-hub-fixture")
    }
    #[cfg(not(feature = "fixture"))]
    {
        let _ = transport;
        false
    }
}

/// Keeps the NSHM capability claim honest for real-driver callback routing.
fn nshm_capabilities(mut capabilities: Capabilities, scripted: bool) -> Capabilities {
    if !scripted {
        capabilities.permission_policy = false;
    }
    capabilities
}

const MODEL_SERVER_ENTRIES: &[&str] = &["ollama"];
// shortcut: local entry lists because the manifest has no kind field; upgrade to a manifest field when a third kind appears.
const DETECTION_ONLY_ENTRIES: &[&str] = &["crush", "dsh-tui"];

/// Adaptation facts for one manifest entry; no host details.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct AdaptationView {
    /// Manifest entry identifier.
    pub entry: String,
    /// Adaptation status literal.
    pub status: String,
    /// Stable machine-readable reason key.
    pub reason: String,
}

/// One discovery spelling and its manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct SpellingView {
    /// Original discovery spelling.
    pub spelling: String,
    /// Manifest entry identifier.
    pub entry: String,
}

fn classify(
    entry: &str,
    transport: Option<&Transport>,
    discovered: &Discovered,
    backend: &Backend,
) -> AdaptationView {
    let view = |status: &str, reason: &str| AdaptationView {
        entry: entry.to_owned(),
        status: status.to_owned(),
        reason: reason.to_owned(),
    };
    if matches!(discovered, Discovered::ProbeFailed(_)) {
        return view("probe_failed", "discovery_probe_failed");
    }
    if matches!(discovered, Discovered::UntrustedFile(_)) {
        return view("probe_failed", "untrusted_file");
    }
    let Some(transport) = transport else {
        if MODEL_SERVER_ENTRIES.contains(&entry) {
            return view("model_server", "model_server");
        }
        if DETECTION_ONLY_ENTRIES.contains(&entry) {
            return view("detection_only", "no_headless_transport");
        }
        return view("unadapted", "no_headless_transport");
    };
    let Ok(driver) = backend.driver(transport) else {
        return view("unadapted", "driver_not_registered");
    };
    if matches!(discovered, Discovered::NotInstalled) {
        return view("unadapted", "not_installed");
    }
    let scripted = scripted_transport(transport);
    if nshm_capabilities(driver.declared(), scripted).permission_policy {
        view("ready", "none")
    } else {
        view("partial", "js_permission_callbacks_unsupported")
    }
}
/// Collapses per-spelling discovery verdicts into one verdict per manifest entry.
/// A verified alias outranks any non-verified verdict for the same entry.
fn collapse_verdicts(
    manifest: &agents_hub::manifest::Manifest,
    candidates: &[(String, Discovered)],
) -> BTreeMap<String, Discovered> {
    let mut verdicts: BTreeMap<String, Discovered> = BTreeMap::new();
    for (command, discovered) in candidates {
        if let Some(entry) = manifest.normalize(command) {
            verdicts
                .entry(entry.id.clone())
                .and_modify(|current| {
                    if matches!(discovered, Discovered::Verified(_)) {
                        *current = discovered.clone();
                    }
                })
                .or_insert_with(|| discovered.clone());
        }
    }
    verdicts
}

/// Options accepted by the asynchronous factory.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct OpenOptions {
    /// Isolated working location for harness sessions.
    pub cwd: Option<String>,
}

/// Opaque discovery facts; host runtime details stay in the kernel.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct DiscoveryView {
    /// Verified runtime handles.
    pub runtimes: Vec<RuntimeView>,
    /// Command or alias spellings that were not installed.
    pub not_installed: Vec<String>,
    /// Command or alias spellings whose runtime probe failed.
    pub probe_failed: Vec<String>,
    /// Command or alias spellings whose runtime failed trust checks.
    pub untrusted: Vec<String>,
    /// Command or alias spellings detected without a verified transport.
    pub detected: Vec<String>,
    /// One adaptation verdict per manifest entry, in manifest order.
    pub adaptations: Vec<AdaptationView>,
    /// Discovery spellings in report order, mapped to manifest entries.
    pub spellings: Vec<SpellingView>,
}

/// Negotiated handshake facts without host runtime details.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
pub struct ProbeView {
    /// Runtime that completed the handshake.
    pub runtime: RuntimeView,
    /// Driver identifier.
    pub driver: String,
    /// Declared capabilities intersected with observations.
    pub negotiated: CapabilityView,
    /// Handshake duration in milliseconds.
    pub handshake_ms: f64,
}

/// Consent-bound destination supplied by the consumer.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct DestinationView {
    /// Provider identifier.
    pub provider: String,
    /// Pinned model identifier.
    pub model_id: String,
    /// API protocol identifier.
    pub api: String,
    /// Upstream base URL.
    pub base_url: String,
}

/// Tool permission details; tool inputs contain no host details.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct PermissionRequestView {
    /// Tool name.
    pub tool: String,
    /// Human-readable request summary.
    pub summary: String,
}

/// The consumer's answer to one tool permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct PermissionDecisionView {
    /// Whether this request is allowed.
    pub allow: bool,
}

impl From<PermissionDecisionView> for PermissionDecision {
    fn from(decision: PermissionDecisionView) -> Self {
        if decision.allow {
            Self::AllowOnce
        } else {
            Self::Deny
        }
    }
}

/// Exact session contract selector.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
pub struct ContractView {
    /// Requested profile.
    pub profile: String,
    /// Optional tool permission policy for agentic sessions; real-driver callbacks fail closed.
    pub policy: Option<callback::PolicyCallback<PermissionRequestView, PermissionDecisionView>>,
}

/// Exact turn request union.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
pub struct TurnRequestView {
    /// Requested profile.
    pub profile: String,
    /// Consent destination for a sealed turn.
    pub consent: Option<DestinationView>,
    /// Prompt sent to the harness.
    pub prompt: String,
    /// Consumer output schema for a sealed turn.
    pub output_schema: Option<Value>,
}

/// Stable final stop information.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct StopView {
    /// Stop reason variant name.
    pub reason: String,
    /// Refusal code when the turn stopped on a refusal.
    pub code: Option<RefusalCode>,
}

/// Exactly one final turn outcome.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct TurnOutcomeView {
    /// Stable stop information.
    pub stop: StopView,
}

impl From<TurnOutcome> for TurnOutcomeView {
    fn from(outcome: TurnOutcome) -> Self {
        let (reason, code) = match outcome.stop {
            StopReason::EndTurn => ("end_turn", None),
            StopReason::MaxTurns => ("max_turns", None),
            StopReason::Cancelled => ("cancelled", None),
            StopReason::Refused(refusal) => ("refused", RefusalCode::from_refusal(refusal)),
        };
        Self {
            stop: StopView {
                reason: reason.to_owned(),
                code,
            },
        }
    }
}

/// Reclaim facts without process names or identities.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct ReclaimProofView {
    /// Why reclaim was requested.
    pub reason: String,
    /// Separate leader-exit observation.
    pub leader_exit: String,
    /// Separate tree-exit observation.
    pub tree_exit: String,
    /// Number of surviving descendants.
    pub survivors: usize,
    /// Abort observation.
    pub abort: String,
    /// Cleanup observation.
    pub cleanup: String,
    /// Whether reclaim escalated to SIGKILL.
    pub escalated_to_kill: bool,
    /// Evidence class.
    pub class: String,
}

impl From<ReclaimProof> for ReclaimProofView {
    fn from(proof: ReclaimProof) -> Self {
        let class = match proof.class() {
            agents_hub::supervise::ReclaimClass::Reclaimed => "reclaimed",
            agents_hub::supervise::ReclaimClass::Cancelled => "cancelled",
            agents_hub::supervise::ReclaimClass::Timeout => "timeout",
            agents_hub::supervise::ReclaimClass::DescendantsAlive => "descendants_alive",
            agents_hub::supervise::ReclaimClass::Unverified => "unverified",
        };
        let (tree_exit, survivors) = match &proof.tree_exit {
            TreeExit::Gone => ("gone", 0),
            TreeExit::ZombiesOnly => ("zombies_only", 0),
            TreeExit::Alive { survivors } => ("alive", survivors.len()),
            TreeExit::Unverified => ("unverified", 0),
        };
        let (cleanup, escalated_to_kill) = match proof.cleanup {
            Cleanup::Done { escalated_to_kill } => ("done", escalated_to_kill),
            Cleanup::Failed { .. } => ("failed", false),
            Cleanup::Skipped => ("skipped", false),
        };
        Self {
            reason: match proof.reason {
                ReclaimReason::Shutdown => "shutdown",
                ReclaimReason::Cancelled => "cancelled",
                ReclaimReason::Timeout => "timeout",
            }
            .to_owned(),
            leader_exit: match proof.leader_exit {
                LeaderExit::NotObserved => "not_observed",
                LeaderExit::Exited => "exited",
                LeaderExit::Gone => "gone",
            }
            .to_owned(),
            tree_exit: tree_exit.to_owned(),
            survivors,
            abort: match proof.abort {
                AbortObservation::NotRequested => "not_requested",
                AbortObservation::Requested => "requested",
                AbortObservation::Observed => "observed",
            }
            .to_owned(),
            cleanup: cleanup.to_owned(),
            escalated_to_kill,
            class: class.to_owned(),
        }
    }
}

/// A stable refusal code exposed as a string literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum RefusalCode {
    /// The runtime is not installed.
    #[prop(rename = "NOT_INSTALLED")]
    NotInstalled,
    /// Runtime probing failed.
    #[prop(rename = "PROBE_FAILED")]
    ProbeFailed,
    /// The runtime file is not trusted.
    #[prop(rename = "UNTRUSTED_FILE")]
    UntrustedFile,
    /// The runtime handle is unknown.
    #[prop(rename = "UNKNOWN_RUNTIME")]
    UnknownRuntime,
    /// The capability is unsupported.
    #[prop(rename = "UNSUPPORTED")]
    Unsupported,
    /// The capability is unproven.
    #[prop(rename = "CAPABILITY_UNPROVEN")]
    CapabilityUnproven,
    /// Consent is missing.
    #[prop(rename = "CONSENT_MISSING")]
    ConsentMissing,
    /// Prelude state is missing.
    #[prop(rename = "PRELUDE_STATE_MISSING")]
    PreludeStateMissing,
    /// The sealed system prompt is not empty.
    #[prop(rename = "SEAL_SYSTEM_PROMPT_NOT_EMPTY")]
    SealSystemPromptNotEmpty,
    /// The sealed tool surface is not empty.
    #[prop(rename = "SEAL_TOOLS_NOT_EMPTY")]
    SealToolsNotEmpty,
    /// The sealed history is not empty.
    #[prop(rename = "SEAL_HISTORY_NOT_EMPTY")]
    SealHistoryNotEmpty,
    /// The session model is unreadable.
    #[prop(rename = "PRELUDE_MODEL_UNREADABLE")]
    PreludeModelUnreadable,
    /// The model list is not pinned.
    #[prop(rename = "PRELUDE_MODEL_LIST_NOT_PINNED")]
    PreludeModelListNotPinned,
    /// The destination differs from consent.
    #[prop(rename = "DESTINATION_CHANGED")]
    DestinationChanged,
    /// The upstream differs from consent.
    #[prop(rename = "UPSTREAM_CHANGED")]
    UpstreamChanged,
    /// The runtime failed to start.
    #[prop(rename = "SPAWN_FAILED")]
    SpawnFailed,
    /// The runtime protocol failed.
    #[prop(rename = "PROTOCOL_ERROR")]
    ProtocolError,
    /// The deadline elapsed.
    #[prop(rename = "TIMEOUT")]
    Timeout,
    /// Work was cancelled.
    #[prop(rename = "CANCELLED")]
    Cancelled,
    /// Descendants survived reclaim.
    #[prop(rename = "DESCENDANTS_ALIVE")]
    DescendantsAlive,
    /// Reclaim is unverified.
    #[prop(rename = "RECLAIM_UNVERIFIED")]
    ReclaimUnverified,
    /// Input is invalid.
    #[prop(rename = "INVALID_INPUT")]
    InvalidInput,
    /// The handle is closed.
    #[prop(rename = "HANDLE_CLOSED")]
    HandleClosed,
    /// An internal error occurred.
    #[prop(rename = "INTERNAL")]
    Internal,
}

impl RefusalCode {
    /// Returns the stable wire literal for this code.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NotInstalled => "NOT_INSTALLED",
            Self::ProbeFailed => "PROBE_FAILED",
            Self::UntrustedFile => "UNTRUSTED_FILE",
            Self::UnknownRuntime => "UNKNOWN_RUNTIME",
            Self::Unsupported => "UNSUPPORTED",
            Self::CapabilityUnproven => "CAPABILITY_UNPROVEN",
            Self::ConsentMissing => "CONSENT_MISSING",
            Self::PreludeStateMissing => "PRELUDE_STATE_MISSING",
            Self::SealSystemPromptNotEmpty => "SEAL_SYSTEM_PROMPT_NOT_EMPTY",
            Self::SealToolsNotEmpty => "SEAL_TOOLS_NOT_EMPTY",
            Self::SealHistoryNotEmpty => "SEAL_HISTORY_NOT_EMPTY",
            Self::PreludeModelUnreadable => "PRELUDE_MODEL_UNREADABLE",
            Self::PreludeModelListNotPinned => "PRELUDE_MODEL_LIST_NOT_PINNED",
            Self::DestinationChanged => "DESTINATION_CHANGED",
            Self::UpstreamChanged => "UPSTREAM_CHANGED",
            Self::SpawnFailed => "SPAWN_FAILED",
            Self::ProtocolError => "PROTOCOL_ERROR",
            Self::Timeout => "TIMEOUT",
            Self::Cancelled => "CANCELLED",
            Self::DescendantsAlive => "DESCENDANTS_ALIVE",
            Self::ReclaimUnverified => "RECLAIM_UNVERIFIED",
            Self::InvalidInput => "INVALID_INPUT",
            Self::HandleClosed => "HANDLE_CLOSED",
            Self::Internal => "INTERNAL",
        }
    }

    fn from_refusal(refusal: Refusal) -> Option<Self> {
        Some(match refusal {
            Refusal::NotInstalled => Self::NotInstalled,
            Refusal::ProbeFailed => Self::ProbeFailed,
            Refusal::UntrustedFile => Self::UntrustedFile,
            Refusal::UnknownRuntime => Self::UnknownRuntime,
            Refusal::Unsupported => Self::Unsupported,
            Refusal::CapabilityUnproven => Self::CapabilityUnproven,
            Refusal::ConsentMissing => Self::ConsentMissing,
            Refusal::PreludeStateMissing => Self::PreludeStateMissing,
            Refusal::SealSystemPromptNotEmpty => Self::SealSystemPromptNotEmpty,
            Refusal::SealToolsNotEmpty => Self::SealToolsNotEmpty,
            Refusal::SealHistoryNotEmpty => Self::SealHistoryNotEmpty,
            Refusal::PreludeModelUnreadable => Self::PreludeModelUnreadable,
            Refusal::PreludeModelListNotPinned => Self::PreludeModelListNotPinned,
            Refusal::DestinationChanged => Self::DestinationChanged,
            Refusal::UpstreamChanged => Self::UpstreamChanged,
            Refusal::SpawnFailed => Self::SpawnFailed,
            Refusal::ProtocolError => Self::ProtocolError,
            Refusal::Timeout => Self::Timeout,
            Refusal::Cancelled => Self::Cancelled,
            Refusal::DescendantsAlive => Self::DescendantsAlive,
            Refusal::ReclaimUnverified => Self::ReclaimUnverified,
            Refusal::InvalidInput => Self::InvalidInput,
            Refusal::HandleClosed => Self::HandleClosed,
            Refusal::Internal => Self::Internal,
            _ => return None,
        })
    }
}

/// Capabilities a driver can prove at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
pub struct CapabilityView {
    /// Text deltas can be streamed.
    pub streaming: bool,
    /// Cancellation can be requested.
    pub cancel: bool,
    /// The session reports an empty tool surface.
    pub zero_tool_seal: bool,
    /// The session attests its destination.
    pub destination_attestation: bool,
    /// Permission callbacks can be routed; false for real-driver NSHM sessions.
    pub permission_policy: bool,
    /// MCP servers can be injected.
    pub mcp_injection: bool,
    /// A prior session can be resumed.
    pub resume: bool,
}

impl From<Capabilities> for CapabilityView {
    fn from(capabilities: Capabilities) -> Self {
        Self {
            streaming: capabilities.streaming,
            cancel: capabilities.cancel,
            zero_tool_seal: capabilities.zero_tool_seal,
            destination_attestation: capabilities.destination_attestation,
            permission_policy: capabilities.permission_policy,
            mcp_injection: capabilities.mcp_injection,
            resume: capabilities.resume,
        }
    }
}

/// An opaque runtime token without host details.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct RuntimeView {
    /// The opaque runtime token.
    pub handle: String,
    /// Opaque manifest entry identifier.
    pub entry: String,
}

/// One provider and its models in a runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct ProviderView {
    /// Provider identifier.
    pub id: String,
    /// Models served by the provider.
    pub models: Vec<ModelView>,
}

/// One model entry in a runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct ModelView {
    /// Exact model identifier.
    pub model_id: String,
    /// API protocol identifier when the runtime reports one.
    pub api: Option<String>,
    /// Upstream base URL when the runtime reports one.
    pub base_url: Option<String>,
}

/// Opaque provider and model catalog for one runtime.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct ModelCatalogView {
    /// Providers in runtime order.
    pub providers: Vec<ProviderView>,
    /// Where the catalog was read from.
    pub source: String,
    /// Whether the consumer may supply provider, API or base URL overrides.
    pub customizable: bool,
    /// Why the catalog is read-only; absent when customizable.
    pub readonly_reason: Option<String>,
}

const MAX_CATALOG_NAME_BYTES: usize = 128;
const MAX_CATALOG_MODEL_BYTES: usize = 256;
const MAX_CATALOG_URL_BYTES: usize = 2048;
const MAX_CATALOG_UNBROKEN_ALNUM: usize = 32;

fn catalog_credential_prefixed(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    [
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "xoxc-",
        "xoxe-",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
        || segment.starts_with("AKIA")
        || segment.starts_with("ASIA")
        || segment.starts_with("AIza")
        || segment.starts_with("ya29.")
        || (segment.starts_with("eyJ") && segment.len() > 16)
}

fn catalog_credential_word(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if matches!(
        compact.as_str(),
        "apikey" | "privatekey" | "accesskey" | "secretkey" | "sessionkey"
    ) {
        return true;
    }
    let parts: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.iter().any(|part| {
        matches!(
            *part,
            "secret"
                | "password"
                | "passwd"
                | "token"
                | "credential"
                | "credentials"
                | "bearer"
                | "auth"
                | "authorization"
        )
    }) {
        return true;
    }
    parts.windows(2).any(|pair| {
        matches!(
            (pair[0], pair[1]),
            ("api", "key")
                | ("private", "key")
                | ("access", "key")
                | ("secret", "key")
                | ("session", "key")
        )
    })
}

fn catalog_long_unbroken_alnum(segment: &str) -> bool {
    let mut run = 0_usize;
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() {
            run += 1;
            if run >= MAX_CATALOG_UNBROKEN_ALNUM {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn catalog_credential_like(segment: &str) -> bool {
    catalog_credential_prefixed(segment)
        || catalog_credential_word(segment)
        || catalog_long_unbroken_alnum(segment)
}

fn safe_catalog_name(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_NAME_BYTES
        || value.trim() != value
        || value.starts_with('.')
        || value.ends_with('.')
        || value.contains("..")
        || catalog_credential_like(value)
    {
        return false;
    }
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+'))
}

fn safe_catalog_model_id(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_MODEL_BYTES
        || value.trim() != value
        || value.starts_with('/')
        || value.starts_with('.')
        || value.contains("..")
        || value.contains("://")
        || value.contains(":/")
    {
        return false;
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+' | b':' | b'/')
    }) {
        return false;
    }
    if value.split(['/', ':']).any(catalog_credential_like) {
        return false;
    }
    !value.split('/').any(str::is_empty)
}

fn safe_catalog_authority(authority: &str) -> bool {
    if authority.is_empty() {
        return false;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, suffix)) = rest.split_once(']') else {
            return false;
        };
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        return suffix.is_empty()
            || suffix
                .strip_prefix(':')
                .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.len() > 253
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
    {
        return false;
    }
    match port {
        Some(port) => port.parse::<u16>().is_ok_and(|port| port > 0),
        None => true,
    }
}

fn safe_catalog_base_url(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_URL_BYTES
        || value.trim() != value
        || value.chars().any(|ch| {
            ch.is_control() || ch.is_whitespace() || matches!(ch, '?' | '#' | '\\' | '@' | '%')
        })
    {
        return false;
    }
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, Some(path)),
        None => (rest, None),
    };
    if !safe_catalog_authority(authority) {
        return false;
    }
    let Some(path) = path else {
        return true;
    };
    if path.is_empty() {
        return true;
    }
    if path.starts_with('/') {
        return false;
    }
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        if segment == "." || segment == ".." {
            return false;
        }
        if segment.is_empty() && segments.peek().is_some() {
            return false;
        }
        if !segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'))
        {
            return false;
        }
        if catalog_credential_like(segment) {
            return false;
        }
    }
    true
}

impl ModelView {
    fn safe_from(model: ModelInfo) -> Option<Self> {
        if !safe_catalog_model_id(&model.model_id)
            || model
                .api
                .as_deref()
                .is_some_and(|api| !safe_catalog_name(api))
            || model
                .base_url
                .as_deref()
                .is_some_and(|url| !safe_catalog_base_url(url))
        {
            return None;
        }
        Some(Self {
            model_id: model.model_id,
            api: model.api,
            base_url: model.base_url,
        })
    }
}

impl ProviderView {
    fn safe_from(provider: ProviderInfo) -> Option<Self> {
        if !safe_catalog_name(&provider.id) {
            return None;
        }
        Some(Self {
            id: provider.id,
            models: provider
                .models
                .into_iter()
                .filter_map(ModelView::safe_from)
                .collect(),
        })
    }
}

impl From<ModelCatalog> for ModelCatalogView {
    fn from(catalog: ModelCatalog) -> Self {
        let source = match catalog.source {
            CatalogSource::CodexModelList => "codex_model_list",
            CatalogSource::OmpRpcAvailableModels => "omp_rpc_available_models",
            CatalogSource::DshDriverProfile => "dsh_driver_profile",
            CatalogSource::Fixture => "fixture",
        };
        Self {
            providers: catalog
                .providers
                .into_iter()
                .filter_map(ProviderView::safe_from)
                .collect(),
            source: source.to_owned(),
            customizable: catalog.customizable,
            readonly_reason: catalog.readonly_reason,
        }
    }
}

/// A stable refusal code with caller-facing detail.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct RefusalView {
    /// The stable programmatic code.
    pub code: RefusalCode,
    /// Human-readable detail.
    pub message: String,
}

/// A probe of a thrown refusal.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct RefusalProbe {
    /// The stable refusal code.
    pub code: String,
    /// The human-readable detail.
    pub message: String,
}

/// Reads a refusal code and message from a thrown error.
#[must_use]
pub fn parse_refusal(error: RefusalProbe) -> Option<RefusalView> {
    let refusal = Refusal::parse(&error.code)?;
    Some(RefusalView {
        code: RefusalCode::from_refusal(refusal)?,
        message: error.message,
    })
}

/// Converts a kernel refusal into a JavaScript error with its stable code.
#[must_use]
pub fn refusal_to_js_error(refused: agents_hub::Refused) -> JsError {
    JsError::Error(refused.message).with_code(refused.code.as_str())
}

/// Validates and returns an opaque runtime token without resolving it.
/// Only the lowercase 32-hex shape minted by the kernel is accepted.
#[must_use]
pub fn parse_runtime(token: String) -> Option<RuntimeView> {
    let hex = token.strip_prefix("rt_")?;
    (hex.len() == 32
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then(|| RuntimeView {
        handle: token,
        entry: String::new(),
    })
}

struct CancelState {
    handle: tokio::task::JoinHandle<Result<(), Refused>>,
}

async fn take_finished_cancel(slot: &mut Option<CancelState>) -> Option<Result<(), Refused>> {
    if !slot
        .as_ref()
        .is_some_and(|state| state.handle.is_finished())
    {
        return None;
    }
    slot.take().expect("finished cancel").handle.await.ok()
}

/// Opaque live session with streaming and cancellation.
#[class]
pub struct Session {
    session: Arc<dyn DriverSession>,
    cancel: Arc<AsyncMutex<Option<CancelState>>>,
    late_cancel_error: Arc<AsyncMutex<Option<Refused>>>,
    #[cfg(feature = "fixture")]
    scripted: Option<Rc<ScriptedTurn>>,
    #[cfg(feature = "fixture")]
    latency: Arc<latency::LatencyState>,
}

#[cfg(feature = "fixture")]
struct ScriptedTurn {
    policy: Option<Callback<PermissionRequestView, PermissionDecisionView>>,
}

/// Fixture-only counts of flushed RPC writes and their prompt subset.
#[cfg(feature = "fixture")]
#[derive(Debug, Clone, Copy, JsObject)]
#[prop(exact)]
pub struct RpcWriteView {
    /// Total RPC lines flushed to the child process.
    pub writes: u64,
    /// RPC lines that carry a consumer prompt.
    pub prompts: u64,
}

#[class]
impl Session {
    fn new(session: Box<dyn DriverSession>) -> Self {
        Self {
            session: Arc::from(session),
            cancel: Arc::new(AsyncMutex::new(None)),
            late_cancel_error: Arc::new(AsyncMutex::new(None)),
            #[cfg(feature = "fixture")]
            scripted: None,
            #[cfg(feature = "fixture")]
            latency: Arc::new(latency::LatencyState::default()),
        }
    }

    #[cfg(feature = "fixture")]
    fn scripted(
        session: Box<dyn DriverSession>,
        policy: Option<Callback<PermissionRequestView, PermissionDecisionView>>,
    ) -> Self {
        Self {
            session: Arc::from(session),
            cancel: Arc::new(AsyncMutex::new(None)),
            late_cancel_error: Arc::new(AsyncMutex::new(None)),
            scripted: Some(Rc::new(ScriptedTurn { policy })),
            #[cfg(feature = "fixture")]
            latency: Arc::new(latency::LatencyState::default()),
        }
    }

    /// Converts one turn request and enforces the pre-turn seal check.
    ///
    /// # Errors
    /// Returns a deterministic refusal or an invalid request error.
    async fn prepare_turn(
        session: &Arc<dyn DriverSession>,
        request: TurnRequestView,
    ) -> Result<TurnRequest, JsError> {
        let request = match request.profile.as_str() {
            #[cfg(feature = "fixture")]
            "latency" if request.consent.is_none() && request.output_schema.is_none() => {
                TurnRequest::Agentic {
                    prompt: request.prompt,
                }
            }
            "agentic" if request.consent.is_none() && request.output_schema.is_none() => {
                TurnRequest::Agentic {
                    prompt: request.prompt,
                }
            }
            "pure_reasoning" => {
                let consent = request
                    .consent
                    .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::ConsentMissing)))?;
                TurnRequest::PureReasoning(
                    PureReasoning::new(
                        Destination {
                            provider: consent.provider,
                            model_id: consent.model_id,
                            api: consent.api,
                            base_url: consent.base_url,
                        },
                        request.prompt,
                        request.output_schema.unwrap_or(Value::Null),
                    )
                    .map_err(refusal_to_js_error)?,
                )
            }
            _ => return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput))),
        };
        if let TurnRequest::PureReasoning(pure) = &request {
            let capabilities = session.capabilities();
            if !(capabilities.zero_tool_seal && capabilities.destination_attestation) {
                session
                    .attest()
                    .await
                    .map_err(refusal_to_js_error)?
                    .check_prelude(&pure.destination)
                    .map_err(refusal_to_js_error)?;
            }
        }
        Ok(request)
    }

    /// Streams one turn, posting sanitized frames before resolving the outcome.
    ///
    /// # Errors
    /// Returns a deterministic refusal or a disposal type error.
    pub async fn turn(
        this: Instance<Self>,
        request: TurnRequestView,
        #[args(on_frame)] on_frame: Callback<FrameView, ()>,
    ) -> Result<TurnOutcomeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        let request = Self::prepare_turn(&session, request).await?;
        #[cfg(feature = "fixture")]
        let mut permissions = this
            .with(|value| value.scripted.clone())
            .filter(|_| matches!(request, TurnRequest::Agentic { .. }))
            .map(|_| {
                let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
                (sender, receiver)
            });
        let (sender, mut receiver) = mpsc::unbounded_channel();
        #[cfg(feature = "fixture")]
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: this.with(|value| value.latency.frame_state()),
            permissions: permissions.as_ref().map(|(sender, _)| sender.clone()),
        };
        #[cfg(not(feature = "fixture"))]
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: this.with(|value| value.latency.frame_state()),
        };
        let turn = session.turn(request, &sink);
        tokio::pin!(turn);

        loop {
            tokio::select! {
                result = &mut turn => {

                    let mapped = result
                        .map(TurnOutcomeView::from)
                        .map_err(refusal_to_js_error);
                    #[cfg(feature = "fixture")]
                    this.with(|value| value.latency.finish());
                    receiver.close();
                    while let Ok(frame) = receiver.try_recv() {
                        on_frame.post(frame);
                        #[cfg(feature = "fixture")]
                        this.with(|value| value.latency.post_enqueued());
                    }
                    return mapped;
                }
                permission = async {
                    #[cfg(feature = "fixture")]
                    match permissions.as_mut() {
                        Some((_, receiver)) => receiver.recv().await,
                        None => std::future::pending().await,
                    }
                    #[cfg(not(feature = "fixture"))]
                    std::future::pending::<Option<(PermissionRequest, tokio::sync::oneshot::Sender<PermissionDecision>)>>().await
                } => {
                    let Some((request, answer)) = permission else { continue; };
                    #[cfg(not(feature = "fixture"))]
                    let _ = request;
                    #[cfg(feature = "fixture")]
                    let scripted = this.with(|value| value.scripted.as_ref().cloned());
                    #[cfg(feature = "fixture")]
                    let decision = if let Some(policy) = scripted.as_ref().and_then(|scripted| scripted.policy.as_ref()) {
                        let decision = policy.call_async(PermissionRequestView {
                            tool: request.tool,
                            summary: request.summary,
                        }).await.map_err(|message| refusal_to_js_error(Refused {
                            code: Refusal::Internal,
                            message,
                            source: None,
                        }))?;
                        if decision.allow { PermissionDecision::AllowOnce } else { PermissionDecision::Deny }
                    } else {
                        PermissionDecision::Deny
                    };
                    #[cfg(not(feature = "fixture"))]
                    let decision = PermissionDecision::Deny;
                    let _ = answer.send(decision);
                }
                frame = receiver.recv() => {
                    let Some(frame) = frame else {
                        #[cfg(feature = "fixture")]
                        this.with(|value| value.latency.finish());
                        return turn.await.map(TurnOutcomeView::from).map_err(refusal_to_js_error);
                    };
                    on_frame.post(frame);
                    #[cfg(feature = "fixture")]
                    this.with(|value| value.latency.post_enqueued());
                }
            }
        }
    }

    /// Requests cancellation and waits for the active turn to settle.
    ///
    /// # Errors
    /// Returns the driver's deterministic cancellation refusal, or `TIMEOUT` when
    /// the five-second cancellation deadline elapses.
    pub async fn cancel(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        #[cfg(feature = "fixture")]
        this.with(|value| value.latency.cancel_started());
        let cancel = this.with(|value| value.cancel.clone());
        let mut slot = cancel.lock().await;
        if slot
            .as_ref()
            .is_some_and(|state| !state.handle.is_finished())
        {
            return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
        }
        if let Some(Err(error)) = take_finished_cancel(&mut slot).await {
            return Err(refusal_to_js_error(error));
        }
        let driver = session.clone();
        let operation = tokio::spawn(async move { driver.cancel().await });
        *slot = Some(CancelState { handle: operation });
        let outcome = match tokio::time::timeout(
            Duration::from_secs(5),
            &mut slot.as_mut().expect("cancel operation").handle,
        )
        .await
        {
            Ok(Ok(result)) => {
                *slot = None;
                result.map_err(refusal_to_js_error)
            }
            Ok(Err(_)) => {
                *slot = None;
                Err(refusal_to_js_error(Refused::from(Refusal::Internal)))
            }
            Err(_) => match take_finished_cancel(&mut slot).await {
                Some(Err(error)) => Err(refusal_to_js_error(error)),
                Some(Ok(())) | None => Err(refusal_to_js_error(Refused::from(Refusal::Timeout))),
            },
        };
        #[cfg(feature = "fixture")]
        this.with(|value| value.latency.cancel_acknowledged());
        outcome
    }

    /// Starts a fixture-only Rust monotonic clock for the next measured turn.
    #[cfg(feature = "fixture")]
    pub fn begin_latency_turn(this: Instance<Self>) -> Result<u64, JsError> {
        this.with(|value| value.latency.begin())
            .map_err(refusal_to_js_error)
    }

    /// Records a JavaScript acknowledgement on the active Rust clock.
    #[cfg(feature = "fixture")]
    pub fn ack_latency_frame(this: Instance<Self>, seq: u64) {
        this.with(|value| value.latency.ack(seq));
    }

    /// Takes the completed fixture-only latency report.
    #[cfg(feature = "fixture")]
    pub fn take_latency_report(this: Instance<Self>) -> Option<LatencyTurnView> {
        this.with(|value| value.latency.take())
    }

    /// Returns fixture-only transport write counts for an omp RPC session.
    #[cfg(feature = "fixture")]
    pub fn rpc_writes(this: Instance<Self>) -> Option<RpcWriteView> {
        this.with(|value| {
            let _session = value.session.as_ref();
            #[cfg(feature = "omp-rpc")]
            if let Some(driver) = _session
                .as_any()
                .downcast_ref::<agents_hub::OmpRpcSession>()
            {
                let observation = driver.rpc_writes();
                return Some(RpcWriteView {
                    writes: observation.writes(),
                    prompts: observation.prompts(),
                });
            }
            None
        })
    }

    /// Reclaims the session and returns the driver's real proof.
    ///
    /// # Errors
    /// Returns a deterministic refusal when reclaim cannot be proven.
    pub async fn close(this: Instance<Self>) -> Result<ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("Session is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        let cancel = this.with(|value| value.cancel.clone());
        let mut pending = cancel.lock().await.take();
        let late_cancel_error = this.with(|value| value.late_cancel_error.clone());
        let stored_cancel_error = late_cancel_error.lock().await.take();
        let close = session.close();
        tokio::pin!(close);
        let mut proof = None;
        let mut cancel_error = None;
        if let Some(mut state) = pending.take() {
            let mut consumed = false;
            if state.handle.is_finished() {
                cancel_error = match (&mut state.handle).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(Refused::from(Refusal::Internal)),
                };
                consumed = true;
            } else {
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    tokio::select! {
                        biased;
                        result = &mut close => {
                            proof = Some(result);
                        }
                        result = &mut state.handle => {
                            cancel_error = match result {
                                Ok(result) => result.err(),
                                Err(_) => Some(Refused::from(Refusal::Internal)),
                            };
                            consumed = true;
                        }
                    }
                })
                .await;
            }
            if state.handle.is_finished() && !consumed {
                cancel_error = match (&mut state.handle).await {
                    Ok(result) => result.err(),
                    Err(_) => Some(Refused::from(Refusal::Internal)),
                };
                consumed = true;
            }
            if !consumed {
                pending = Some(state);
            }
        }
        let proof = match proof {
            Some(proof) => proof,
            None => close.await,
        };
        if let Some(CancelState { handle }) = pending {
            let late_cancel_error = late_cancel_error.clone();
            tokio::spawn(async move {
                let error = match handle.await {
                    Ok(Err(error)) => Some(error),
                    Ok(Ok(())) | Err(_) => None,
                };
                if let Some(error) = error {
                    *late_cancel_error.lock().await = Some(error);
                }
            });
        }
        let proof = proof
            .map(ReclaimProofView::from)
            .map_err(refusal_to_js_error)?;
        if let Some(error) = cancel_error.or(stored_cancel_error) {
            return Err(refusal_to_js_error(error));
        }
        Ok(proof)
    }
}

#[derive(Default)]
struct FrameBudget {
    frames: usize,
    bytes: usize,
}

struct JsFrameSink {
    sender: mpsc::UnboundedSender<FrameView>,
    mapper: Mutex<EventMapper>,
    budget: Mutex<FrameBudget>,
    #[cfg(feature = "fixture")]
    latency: Option<Arc<latency::FrameMeasurement>>,
    #[cfg(feature = "fixture")]
    permissions: Option<
        tokio::sync::mpsc::UnboundedSender<(
            PermissionRequest,
            tokio::sync::oneshot::Sender<PermissionDecision>,
        )>,
    >,
}

#[cfg(feature = "fixture")]
impl JsFrameSink {
    fn permission_sender(
        &self,
    ) -> Option<
        &tokio::sync::mpsc::UnboundedSender<(
            PermissionRequest,
            tokio::sync::oneshot::Sender<PermissionDecision>,
        )>,
    > {
        self.permissions.as_ref()
    }
}

impl FrameSink for JsFrameSink {
    #[cfg(feature = "fixture")]
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        let mut mapper = self.mapper.lock().expect("event mapper poisoned");
        let frame = mapper.map(frame);
        let bytes = frame.budget_bytes();
        let mut budget = self.budget.lock().expect("frame budget poisoned");
        let frames = budget.frames.saturating_add(1);
        let total_bytes = budget.bytes.saturating_add(bytes);
        if frames > MAX_FRAMES_PER_TURN || total_bytes > MAX_BYTES_PER_TURN {
            return Err(Refusal::ProtocolError.into());
        }
        budget.frames = frames;
        budget.bytes = total_bytes;
        drop(budget);
        #[cfg(feature = "fixture")]
        if let Some(latency) = &self.latency {
            latency.boundary(frame.seq());
        }
        self.sender
            .send(frame)
            .map_err(|_| Refusal::Cancelled.into())
    }
}

/// The static boundary for opaque kernel values.
#[class]
pub struct AgentsHub {
    backend: Backend,
    cwd: PathBuf,
    acked: Mutex<BTreeMap<u64, Instant>>,
}

#[class]
impl AgentsHub {
    /// Opens the asynchronous hub boundary.
    ///
    /// # Errors
    /// Returns a refusal when the backend registry is closed.
    pub async fn open(options: Option<OpenOptions>) -> Result<Self, JsError> {
        let cwd = options
            .and_then(|options| options.cwd)
            .map_or_else(std::env::temp_dir, PathBuf::from);
        Ok(Self {
            backend: backend().map_err(refusal_to_js_error)?,
            cwd,
            acked: Mutex::new(BTreeMap::new()),
        })
    }
    /// Returns every stable refusal code in wire order.
    #[must_use]
    pub fn refusal_codes() -> Vec<RefusalCode> {
        Refusal::ALL
            .iter()
            .copied()
            .filter_map(RefusalCode::from_refusal)
            .collect()
    }

    /// Returns the stable capability names in declaration order.
    #[must_use]
    pub fn capability_names() -> Vec<String> {
        Capabilities::NAMES
            .iter()
            .map(|name| (*name).to_owned())
            .collect()
    }

    /// Returns an opaque runtime view for a well-formed token.
    #[must_use]
    pub fn parse_runtime(token: String) -> Option<RuntimeView> {
        crate::parse_runtime(token)
    }

    /// Returns a refusal view when the error carries a stable code.
    #[must_use]
    #[overload(fn(error: serde_json::Value) -> Option<RefusalView>)]
    pub fn parse_refusal(error: RefusalProbe) -> Option<RefusalView> {
        crate::parse_refusal(error)
    }

    /// Discovers verified runtime handles without exposing host details.
    ///
    /// # Errors
    /// Returns a refusal when the built-in manifest cannot be read.
    pub async fn discover(this: Instance<Self>) -> Result<DiscoveryView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let backend = this.with(|value| value.backend.clone());
        let manifest = Discovery::builtin_manifest()
            .map_err(|error| Refused {
                code: Refusal::Internal,
                message: error.to_string(),
                source: None,
            })
            .map_err(refusal_to_js_error)?;
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
        let probe_env = ProbeEnv {
            shell: PathBuf::from(shell),
            home,
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: ["VOLTA_HOME", "NVM_DIR"]
                .into_iter()
                .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
                .collect(),
        };
        let report =
            Discovery::run(&manifest, &probe_env, &Supervisor::new(), &backend.registry).await;
        let spellings: Vec<SpellingView> = report
            .candidates
            .iter()
            .filter_map(|(spelling, _)| {
                manifest.normalize(spelling).map(|entry| SpellingView {
                    spelling: spelling.clone(),
                    entry: entry.id.clone(),
                })
            })
            .collect();
        let mut view = DiscoveryView {
            runtimes: Vec::new(),
            not_installed: Vec::new(),
            probe_failed: Vec::new(),
            untrusted: Vec::new(),
            detected: Vec::new(),
            adaptations: Vec::new(),
            spellings,
        };
        let verdicts = collapse_verdicts(&manifest, &report.candidates);
        let mut handles = std::collections::BTreeSet::new();
        for (command, discovered) in report.candidates {
            match discovered {
                Discovered::Verified(handle) => {
                    let entry = manifest
                        .normalize(&command)
                        .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::Unsupported)))?;
                    let transport = entry
                        .transport
                        .clone()
                        .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::Unsupported)))?;
                    let token = handle.as_str().to_owned();
                    backend.register(token.clone(), transport);
                    if handles.insert(token.clone()) {
                        view.runtimes.push(RuntimeView {
                            handle: token,
                            entry: entry.id.clone(),
                        });
                    }
                }
                Discovered::NotInstalled => view.not_installed.push(command),
                Discovered::ProbeFailed(_) => view.probe_failed.push(command),
                Discovered::UntrustedFile(_) => view.untrusted.push(command),
                Discovered::Detected => view.detected.push(command),
            }
        }
        for entry in &manifest.entries {
            let discovered = verdicts
                .get(&entry.id)
                .cloned()
                .unwrap_or(Discovered::NotInstalled);
            view.adaptations.push(classify(
                &entry.id,
                entry.transport.as_ref(),
                &discovered,
                &backend,
            ));
        }
        #[cfg(feature = "fixture")]
        {
            let executable = std::env::current_exe()
                .map_err(|_| Refused::from(Refusal::UntrustedFile))
                .map_err(refusal_to_js_error)?;
            let transport = Transport::Rpc {
                protocol: "agents-hub-fixture".to_owned(),
                args: Vec::new(),
            };
            let verified = agents_hub::VerifiedRuntime::verify(
                "fixture-scripted".to_owned(),
                transport.clone(),
                &executable,
                Vec::new(),
            )
            .map_err(refusal_to_js_error)?;
            let handle = backend.registry.issue(verified);
            let token = handle.as_str().to_owned();
            backend.register(token.clone(), transport.clone());
            view.runtimes.push(RuntimeView {
                handle: token,
                entry: "fixture-scripted".to_owned(),
            });
            view.adaptations.push(classify(
                "fixture-scripted",
                Some(&transport),
                &Discovered::Verified(handle),
                &backend,
            ));
            if let Some(verified) = fixture_process::optional_fixture(&executable) {
                let handle = backend.registry.issue(verified);
                let token = handle.as_str().to_owned();
                let transport = fixture_process::fixture_transport();
                backend.register(token.clone(), transport.clone());
                view.runtimes.push(RuntimeView {
                    handle: token,
                    entry: "fixture-latency-process".to_owned(),
                });
                view.adaptations.push(classify(
                    "fixture-latency-process",
                    Some(&transport),
                    &Discovered::Verified(handle),
                    &backend,
                ));
            }
        }
        Ok(view)
    }

    /// Returns a runtime driver's declared capabilities.
    ///
    /// # Errors
    /// Returns a refusal for an unknown runtime or unavailable driver.
    pub fn capabilities(
        this: Instance<Self>,
        runtime: RuntimeView,
    ) -> Result<CapabilityView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let backend = this.with(|value| value.backend.clone());
        let transport = backend
            .runtime_transport(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let scripted = scripted_transport(&transport);
        let declared = backend
            .driver(&transport)
            .map_err(refusal_to_js_error)?
            .declared();
        Ok(nshm_capabilities(declared, scripted).into())
    }

    /// Performs a handshake without sending a model prompt.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal.
    pub async fn probe(this: Instance<Self>, runtime: RuntimeView) -> Result<ProbeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let backend = this.with(|value| value.backend.clone());
        let transport = backend
            .runtime_transport(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let driver = backend.driver(&transport).map_err(refusal_to_js_error)?;
        let handle = backend
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let report = driver
            .probe(&handle, &backend.registry)
            .await
            .map_err(refusal_to_js_error)?;
        let verified = backend
            .registry
            .resolve(&report.runtime)
            .map_err(refusal_to_js_error)?;
        let negotiated = nshm_capabilities(report.negotiated, scripted_transport(&transport));
        Ok(ProbeView {
            runtime: RuntimeView {
                handle: report.runtime.as_str().to_owned(),
                entry: verified.entry_id.clone(),
            },
            driver: format!("{:?}", report.driver).to_ascii_lowercase(),
            negotiated: negotiated.into(),
            handshake_ms: report.handshake.as_secs_f64() * 1000.0,
        })
    }

    /// Lists the models reported by a runtime without sending a prompt.
    ///
    /// # Errors
    /// Returns a stable refusal when the runtime is unknown or its driver cannot read a catalog.
    pub async fn list_models(
        this: Instance<Self>,
        runtime: RuntimeView,
    ) -> Result<ModelCatalogView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let backend = this.with(|value| value.backend.clone());
        let transport = backend
            .runtime_transport(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let driver = backend.driver(&transport).map_err(refusal_to_js_error)?;
        let handle = backend
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let catalog = driver
            .list_models(&handle, &backend.registry)
            .await
            .map_err(refusal_to_js_error)?;
        Ok(catalog.into())
    }

    /// Opens an opaque session after checking the exact contract.
    ///
    /// # Errors
    /// Returns `UNSUPPORTED` for real-driver JS policies or uncovered contracts.
    pub async fn open_session(
        this: Instance<Self>,
        runtime: RuntimeView,
        contract: ContractView,
    ) -> Result<Session, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let (backend, cwd) = this.with(|value| (value.backend.clone(), value.cwd.clone()));
        let runtime = backend
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let transport = backend
            .runtime_transport(runtime.as_str())
            .map_err(refusal_to_js_error)?;
        let driver = backend.driver(&transport).map_err(refusal_to_js_error)?;
        let required = match contract.profile.as_str() {
            "pure_reasoning" if contract.policy.is_none() => PureReasoning::required_capabilities(),
            "agentic" => agents_hub::AgenticSession::required_capabilities(),
            #[cfg(feature = "fixture")]
            "latency" if contract.policy.is_none() => Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            },
            _ => return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput))),
        };
        let scripted = scripted_transport(&transport);
        if contract.policy.is_some() && !scripted {
            return Err(refusal_to_js_error(Refused {
                code: Refusal::Unsupported,
                message:
                    "nsh-core 0.10 lacks a public engine-thread scheduler for non-Send callbacks"
                        .to_owned(),
                source: None,
            }));
        }
        let declared = driver.declared();
        if !declared.covers(required) {
            return Err(refusal_to_js_error(Refused::from(Refusal::Unsupported)));
        }
        let session = driver
            .open(
                &runtime,
                &backend.registry,
                SessionOptions {
                    policy: agents_hub::DenyAll::policy(),
                    cwd,
                },
            )
            .await
            .map_err(refusal_to_js_error)?;
        #[cfg(feature = "fixture")]
        if scripted {
            return Ok(Session::scripted(
                session,
                contract.policy.map(|policy| policy.into_callback()),
            ));
        }
        Ok(Session::new(session))
    }

    /// Synchronously records the JavaScript acknowledgement clock reading.
    pub fn ack(this: Instance<Self>, seq: u64) {
        if this.is_disposed() {
            return;
        }
        this.with(|value| {
            value
                .acked
                .lock()
                .expect("ack clock poisoned")
                .insert(seq, Instant::now());
        });
        #[cfg(feature = "fixture")]
        fixture::acknowledge(seq);
    }

    /// Releases this hub boundary.
    ///
    /// # Errors
    /// Returns a disposal type error on reuse.
    pub async fn close(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        this.dispose();
        Ok(())
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: getuid takes no arguments and has no memory-safety preconditions.
    unsafe {
        unsafe extern "C" {
            fn getuid() -> u32;
        }
        getuid()
    }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

#[cfg(feature = "fixture")]
mod fixture {
    use super::*;
    use agents_hub::{Attestation, SessionSeal};
    use tokio::sync::Notify;

    #[derive(Debug, Clone)]
    enum Plan {
        Stream {
            frames: usize,
            bytes: usize,
            interval: Duration,
        },
        Hang,
        Permission,
        StructuredEvents,
        Attest(AttestField),
        FramesThenFail {
            frames: usize,
        },
        Catalog {
            customizable: bool,
        },
        CatalogUnsupported,
    }

    #[derive(Debug, Clone, Copy)]
    enum AttestField {
        Ok,
        State,
        SystemPrompt,
        Tools,
        History,
        Model,
        List,
        Destination,
        Upstream,
    }

    struct State {
        plan: Mutex<Option<Plan>>,
        prompt_count: AtomicU64,
        cancel_count: AtomicU64,
        stream_samples: Mutex<Vec<(Instant, u64)>>,
        acked: Mutex<BTreeMap<u64, Instant>>,
        cancel_latency: Mutex<Vec<f64>>,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                plan: Mutex::new(None),
                prompt_count: AtomicU64::new(0),
                cancel_count: AtomicU64::new(0),
                stream_samples: Mutex::new(Vec::new()),
                acked: Mutex::new(BTreeMap::new()),
                cancel_latency: Mutex::new(Vec::new()),
            }
        }
    }

    static STATE: std::sync::LazyLock<Arc<State>> =
        std::sync::LazyLock::new(|| Arc::new(State::default()));

    pub(super) struct HubFake;

    impl Fake for HubFake {
        fn install(&self) {
            STATE.plan.lock().expect("fixture plan").take();
            STATE.prompt_count.store(0, Ordering::SeqCst);
            STATE.cancel_count.store(0, Ordering::SeqCst);
            STATE.stream_samples.lock().expect("samples").clear();
            STATE.acked.lock().expect("acks").clear();
            STATE.cancel_latency.lock().expect("cancel samples").clear();
            backend()
                .expect("fixture backend")
                .add_driver(Arc::new(ScriptedDriver));
        }

        fn call(&self, method: &str, args: &[Value]) -> Result<Value, String> {
            match method {
                "script" => {
                    let words: Vec<&str> = args
                        .first()
                        .and_then(Value::as_str)
                        .ok_or("script plan required")?
                        .split_whitespace()
                        .collect();
                    let plan = match words.as_slice() {
                        ["stream", frames, bytes, interval] => Plan::Stream {
                            frames: frames.parse().map_err(|_| "invalid frame count")?,
                            bytes: bytes.parse().map_err(|_| "invalid byte count")?,
                            interval: Duration::from_millis(
                                interval.parse().map_err(|_| "invalid interval")?,
                            ),
                        },
                        ["hang"] => Plan::Hang,
                        ["permission"] => Plan::Permission,
                        ["structured-events"] => Plan::StructuredEvents,
                        ["attest", field] => Plan::Attest(match *field {
                            "state" => AttestField::State,
                            "system_prompt" => AttestField::SystemPrompt,
                            "tools" => AttestField::Tools,
                            "history" => AttestField::History,
                            "model" => AttestField::Model,
                            "list" => AttestField::List,
                            "destination" => AttestField::Destination,
                            "upstream" => AttestField::Upstream,
                            _ => AttestField::Ok,
                        }),
                        ["frames-then-fail"] => Plan::FramesThenFail { frames: 4 },
                        ["frames-then-fail", frames] => Plan::FramesThenFail {
                            frames: frames.parse().map_err(|_| "invalid frame count")?,
                        },
                        ["catalog", "customizable"] => Plan::Catalog { customizable: true },
                        ["catalog", "unsupported"] => Plan::CatalogUnsupported,
                        _ => return Err("unknown script".to_owned()),
                    };
                    *STATE.plan.lock().expect("fixture plan") = Some(plan);
                    STATE.prompt_count.store(0, Ordering::SeqCst);
                    STATE.stream_samples.lock().expect("samples").clear();
                    STATE.acked.lock().expect("acks").clear();
                    STATE.cancel_latency.lock().expect("cancel samples").clear();
                    Ok(Value::Null)
                }
                "prompt_count" => Ok(json!(STATE.prompt_count.load(Ordering::SeqCst))),
                "cancel_count" => Ok(json!(STATE.cancel_count.load(Ordering::SeqCst))),
                "ack" => {
                    let seq = args
                        .first()
                        .and_then(Value::as_u64)
                        .ok_or("ack requires seq")?;
                    STATE
                        .acked
                        .lock()
                        .expect("acks")
                        .insert(seq, Instant::now());
                    Ok(Value::Null)
                }
                "round" => {
                    let samples = STATE.stream_samples.lock().expect("samples").clone();
                    let acks = STATE.acked.lock().expect("acks");
                    let latencies: Vec<f64> = samples
                        .iter()
                        .skip(100)
                        .filter_map(|(emitted, seq)| {
                            acks.get(seq)
                                .map(|acked| acked.duration_since(*emitted).as_secs_f64() * 1000.0)
                        })
                        .collect();
                    Ok(json!({"done": latencies.len() >= 900, "stream": summarize(&latencies)}))
                }
                "cancel_report" => {
                    let cancel = STATE.cancel_latency.lock().expect("cancel samples");
                    Ok(json!({
                        "done": cancel.len() >= 200,
                        "cancel": summarize(&cancel),
                    }))
                }
                "latency_report" => {
                    let samples = STATE.stream_samples.lock().expect("samples");
                    let acks = STATE.acked.lock().expect("acks");
                    let latencies: Vec<f64> = samples
                        .iter()
                        .skip(100)
                        .filter_map(|(emitted, seq)| {
                            acks.get(seq)
                                .map(|acked| acked.duration_since(*emitted).as_secs_f64() * 1000.0)
                        })
                        .collect();
                    let cancel = STATE.cancel_latency.lock().expect("cancel samples");
                    Ok(json!({
                        "done": latencies.len() >= 900 && cancel.len() >= 200,
                        "stream": summarize(&latencies),
                        "cancel": summarize(&cancel),
                    }))
                }
                _ => Err(format!("unknown fake method {method}")),
            }
        }
    }

    pub(super) fn acknowledge(seq: u64) {
        STATE
            .acked
            .lock()
            .expect("acks")
            .insert(seq, Instant::now());
    }

    fn summarize(samples: &[f64]) -> Value {
        let mut sorted = samples.to_vec();
        sorted.sort_by(f64::total_cmp);
        let percentile = |p: f64| {
            sorted
                .get(((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1))
                .copied()
                .unwrap_or(0.0)
        };
        json!({"samples": sorted.len(), "p50": percentile(0.5), "p95": percentile(0.95), "p99": percentile(0.99), "max": sorted.last().copied().unwrap_or(0.0)})
    }

    pub(super) fn permission_sender(
        sink: &dyn FrameSink,
    ) -> Option<
        &tokio::sync::mpsc::UnboundedSender<(
            PermissionRequest,
            tokio::sync::oneshot::Sender<PermissionDecision>,
        )>,
    > {
        sink.as_any()
            .downcast_ref::<JsFrameSink>()
            .and_then(JsFrameSink::permission_sender)
    }

    pub(super) struct ScriptedDriver;

    #[async_trait]
    impl Driver for ScriptedDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }
        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-fixture".to_owned(),
                args: Vec::new(),
            }
        }
        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                zero_tool_seal: true,
                destination_attestation: true,
                permission_policy: true,
                ..Capabilities::default()
            }
        }
        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: DriverId::Acp,
                negotiated: self.declared(),
                handshake: Duration::ZERO,
            })
        }
        async fn list_models(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ModelCatalog, Refused> {
            let customizable = match STATE.plan.lock().expect("fixture plan").clone() {
                Some(Plan::CatalogUnsupported) => return Err(Refusal::Unsupported.into()),
                Some(Plan::Catalog { customizable }) => customizable,
                _ => false,
            };
            let providers = vec![ProviderInfo {
                id: "fixture".to_owned(),
                models: vec![ModelInfo {
                    model_id: "fixture-model".to_owned(),
                    api: Some("fixture".to_owned()),
                    base_url: Some("https://fixture.invalid".to_owned()),
                }],
            }];
            if customizable {
                Ok(ModelCatalog::customizable(
                    CatalogSource::Fixture,
                    providers,
                ))
            } else {
                Ok(ModelCatalog::readonly(
                    CatalogSource::Fixture,
                    providers,
                    agents_hub::readonly_reason::FIXTURE_MANAGED_DESTINATION,
                ))
            }
        }
        async fn open(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            Ok(Box::new(ScriptedSession {
                handle: SessionHandle::mint(),
                cancel: Arc::new(Notify::new()),
                cancel_started: Mutex::new(None),
            }))
        }
    }

    struct ScriptedSession {
        handle: SessionHandle,
        cancel: Arc<Notify>,
        cancel_started: Mutex<Option<Instant>>,
    }

    #[async_trait]
    impl DriverSession for ScriptedSession {
        fn id(&self) -> SessionHandle {
            self.handle.clone()
        }
        fn capabilities(&self) -> Capabilities {
            ScriptedDriver.declared()
        }
        async fn attest(&self) -> Result<Attestation, Refused> {
            let field = match STATE.plan.lock().expect("fixture plan").clone() {
                Some(Plan::Attest(field)) => field,
                _ => AttestField::Ok,
            };
            let consent = Destination {
                provider: "fixture".to_owned(),
                model_id: "fixture-model".to_owned(),
                api: "fixture".to_owned(),
                base_url: "https://fixture.invalid".to_owned(),
            };
            let mut attestation = Attestation {
                session: Some(SessionSeal {
                    system_prompt_len: Some(0),
                    tools_len: Some(0),
                    message_count: Some(0),
                    model: Some(consent.clone()),
                }),
                models: Some(vec![consent]),
            };
            match field {
                AttestField::State => attestation.session = None,
                AttestField::SystemPrompt => {
                    attestation
                        .session
                        .as_mut()
                        .expect("session")
                        .system_prompt_len = None
                }
                AttestField::Tools => {
                    attestation.session.as_mut().expect("session").tools_len = Some(1)
                }
                AttestField::History => {
                    attestation.session.as_mut().expect("session").message_count = Some(2)
                }
                AttestField::Model => attestation.session.as_mut().expect("session").model = None,
                AttestField::List => attestation.models = Some(Vec::new()),
                AttestField::Destination => {
                    attestation
                        .session
                        .as_mut()
                        .expect("session")
                        .model
                        .as_mut()
                        .expect("model")
                        .model_id = "other".to_owned();
                    attestation.models.as_mut().expect("models")[0].model_id = "other".to_owned();
                }
                AttestField::Upstream => {
                    attestation
                        .session
                        .as_mut()
                        .expect("session")
                        .model
                        .as_mut()
                        .expect("model")
                        .base_url = "https://other.invalid".to_owned();
                    attestation.models.as_mut().expect("models")[0].base_url =
                        "https://other.invalid".to_owned();
                }
                AttestField::Ok => {}
            }
            Ok(attestation)
        }
        async fn turn(
            &self,
            request: TurnRequest,
            sink: &dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            let plan = STATE
                .plan
                .lock()
                .expect("fixture plan")
                .clone()
                .ok_or(Refusal::Internal)?;
            if matches!(plan, Plan::StructuredEvents) {
                for frame in [
                    TurnFrame::Thought {
                        delta: "reason".to_owned(),
                    },
                    TurnFrame::Status {
                        message: "running".to_owned(),
                    },
                    TurnFrame::ToolCall {
                        id: "call-1".to_owned(),
                        name: "read".to_owned(),
                        input: json!({"nested": {"password": "canary-password", "api_key": "canary-key", "keep": "yes"}}),
                    },
                    TurnFrame::ToolCallUpdate {
                        id: "call-1".to_owned(),
                        output: "done".to_owned(),
                    },
                    TurnFrame::Text {
                        delta: "answer".to_owned(),
                    },
                    TurnFrame::ToolCallUpdate {
                        id: "unknown".to_owned(),
                        output: "stale".to_owned(),
                    },
                    TurnFrame::Text {
                        delta: "/Users/canary/private".to_owned(),
                    },
                    TurnFrame::Status {
                        message: "arbitrary driver status".to_owned(),
                    },
                ] {
                    sink.push(frame)?;
                }
                return Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                });
            }
            if matches!(plan, Plan::Hang) {
                self.cancel.notified().await;
                if let Some(started) = self.cancel_started.lock().expect("cancel clock").take() {
                    STATE
                        .cancel_latency
                        .lock()
                        .expect("cancel samples")
                        .push(started.elapsed().as_secs_f64() * 1000.0);
                }
                return Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            if let Plan::FramesThenFail { frames } = &plan {
                for index in 0..*frames {
                    sink.push(TurnFrame::Text {
                        delta: format!("frame-{index}"),
                    })?;
                }
                return Err(Refusal::Internal.into());
            }
            let TurnRequest::PureReasoning(pure) = request else {
                let permissions = fixture::permission_sender(sink).ok_or(Refusal::Unsupported)?;
                let (answer, receiver) = tokio::sync::oneshot::channel();
                let request = PermissionRequest {
                    tool: "fixture".to_owned(),
                    summary: "fixture permission".to_owned(),
                };
                permissions
                    .send((request, answer))
                    .map_err(|_| Refusal::Cancelled)?;
                let decision = receiver.await.unwrap_or(PermissionDecision::Deny);
                return Ok(TurnOutcome {
                    stop: if decision == PermissionDecision::AllowOnce {
                        StopReason::EndTurn
                    } else {
                        StopReason::Cancelled
                    },
                    usage: None,
                });
            };
            self.attest().await?.check_prelude(&pure.destination)?;
            STATE.prompt_count.fetch_add(1, Ordering::SeqCst);
            if matches!(plan, Plan::Attest(_)) {
                sink.push(TurnFrame::Text { delta: pure.prompt })?;
                return Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                });
            }
            let Plan::Stream {
                frames,
                bytes,
                interval,
            } = plan
            else {
                return Err(Refusal::InvalidInput.into());
            };
            for seq in 0..frames {
                tokio::time::sleep(interval).await;
                let emitted = Instant::now();
                sink.push(TurnFrame::Text {
                    delta: "x".repeat(bytes),
                })?;
                STATE
                    .stream_samples
                    .lock()
                    .expect("samples")
                    .push((emitted, seq as u64));
            }
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }
        async fn cancel(&self) -> Result<(), Refused> {
            *self.cancel_started.lock().expect("cancel clock") = Some(Instant::now());
            self.cancel.notify_one();
            STATE.cancel_count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Skipped,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agents_hub::Attestation;
    use serde_json::json;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    struct StubSession {
        state: Arc<CancelState>,
    }

    struct CancelState {
        calls: AtomicUsize,
        finished: AtomicBool,
        survivors: bool,
        cancel_error: Option<Refusal>,
        release_cancel: Option<Arc<tokio::sync::Barrier>>,
        release_close: std::sync::Mutex<Option<Arc<tokio::sync::Barrier>>>,
        close_ready: AtomicBool,
        cancel_completed: AtomicBool,
    }

    #[async_trait]
    impl DriverSession for StubSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.state.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(release) = &self.state.release_cancel {
                release.wait().await;
            }
            self.state.cancel_completed.store(true, Ordering::SeqCst);
            if let Some(code) = self.state.cancel_error {
                return Err(code.into());
            }
            if self.state.release_cancel.is_none() {
                return std::future::pending().await;
            }
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.state.finished.store(true, Ordering::SeqCst);
            self.state.close_ready.store(true, Ordering::SeqCst);
            let release_close = self.state.release_close.lock().expect("close gate").take();
            if let Some(release) = release_close {
                release.wait().await;
            }
            let (tree_exit, cleanup) = if self.state.survivors {
                (
                    TreeExit::Alive {
                        survivors: vec![agents_hub::supervise::Survivor {
                            pid: 4242,
                            ppid: 1,
                            comm: "fixture".to_owned(),
                        }],
                    },
                    Cleanup::Failed {
                        detail: "fixture survivor".to_owned(),
                    },
                )
            } else {
                (
                    TreeExit::Gone,
                    Cleanup::Done {
                        escalated_to_kill: false,
                    },
                )
            };
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit,
                abort: AbortObservation::NotRequested,
                cleanup,
            })
        }
    }

    fn test_session(state: Arc<CancelState>) -> Instance<Session> {
        Instance::new(Session::new(Box::new(StubSession { state })))
    }

    #[tokio::test]
    async fn cancel_maps_nonresponsive_driver_to_timeout_and_keeps_driver_alive() {
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: true,
            cancel_error: None,
            release_cancel: None,
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
        });
        let instance = test_session(state.clone());
        let started = Instant::now();
        let error = Session::cancel(instance.clone())
            .await
            .expect_err("cancel deadline");
        assert_eq!(error.code(), Some("TIMEOUT"));
        assert!(
            started.elapsed() >= Duration::from_secs(5)
                && started.elapsed() < Duration::from_secs(7)
        );
        assert_eq!(state.calls.load(Ordering::SeqCst), 1);
        assert!(!state.finished.load(Ordering::SeqCst));

        let proof = Session::close(instance)
            .await
            .expect("driver remains closable");
        assert!(state.finished.load(Ordering::SeqCst));
        assert_eq!(proof.tree_exit, "alive");
        assert_eq!(proof.survivors, 1);
        assert_eq!(proof.cleanup, "failed");
        assert_eq!(proof.class, "descendants_alive");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_observed_before_deadline_wins_over_timeout() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(true),
            survivors: false,
            cancel_error: None,
            release_cancel: Some(release.clone()),
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
        });
        let instance = test_session(state.clone());
        let cancel_instance = instance.clone();
        tokio::task::LocalSet::new()
            .run_until(async {
                let cancel =
                    tokio::task::spawn_local(async move { Session::cancel(cancel_instance).await });
                tokio::task::yield_now().await;
                release.wait().await;
                cancel
                    .await
                    .expect("cancel task")
                    .expect("observed cancellation");
            })
            .await;
        assert_eq!(state.calls.load(Ordering::SeqCst), 1);
        assert!(state.finished.load(Ordering::SeqCst));
        let proof = Session::close(instance)
            .await
            .expect("close after consumed cancel");
        assert_eq!(proof.tree_exit, "gone");
    }

    #[tokio::test]
    async fn cancel_released_after_timeout_completes_before_close() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: false,
            cancel_error: None,
            release_cancel: Some(release.clone()),
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
        });
        let instance = test_session(state.clone());
        let error = Session::cancel(instance.clone())
            .await
            .expect_err("cancel deadline");
        assert_eq!(error.code(), Some("TIMEOUT"));
        assert!(!state.cancel_completed.load(Ordering::SeqCst));
        release.wait().await;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !state.cancel_completed.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retained cancel completed");
        state.finished.store(true, Ordering::SeqCst);
        let proof = Session::close(instance)
            .await
            .expect("close reconciles completed cancel");
        assert_eq!(proof.tree_exit, "gone");
    }

    #[tokio::test]
    async fn cancel_late_refusal_is_returned_by_close() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: false,
            cancel_error: Some(Refusal::DescendantsAlive),
            release_cancel: Some(release.clone()),
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
        });
        let instance = test_session(state.clone());
        let error = Session::cancel(instance.clone())
            .await
            .expect_err("cancel deadline");
        assert_eq!(error.code(), Some("TIMEOUT"));
        release.wait().await;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !state.cancel_completed.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retained cancel completed");
        let error = Session::close(instance)
            .await
            .expect_err("late cancel refusal");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_close_first_preserves_late_refusal() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let release = Arc::new(tokio::sync::Barrier::new(2));
                let state = Arc::new(CancelState {
                    calls: AtomicUsize::new(0),
                    finished: AtomicBool::new(false),
                    survivors: false,
                    cancel_error: Some(Refusal::DescendantsAlive),
                    release_cancel: Some(release.clone()),
                    release_close: std::sync::Mutex::new(None),
                    close_ready: AtomicBool::new(false),
                    cancel_completed: AtomicBool::new(false),
                });
                let instance = test_session(state.clone());
                let error = Session::cancel(instance.clone())
                    .await
                    .expect_err("cancel deadline");
                assert_eq!(error.code(), Some("TIMEOUT"));
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { Session::close(close_instance).await });
                tokio::task::yield_now().await;
                assert!(
                    close.is_finished(),
                    "close must win before late cancel release"
                );
                release.wait().await;
                close.await.expect("close task").expect("initial close");
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !state.cancel_completed.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    tokio::task::yield_now().await;
                })
                .await
                .expect("late cancel completed");
                let error = Session::close(instance)
                    .await
                    .expect_err("retained late refusal");
                assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_close_simultaneously_ready_preserves_unread_refusal() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let release = Arc::new(tokio::sync::Barrier::new(2));
                let release_close = Arc::new(tokio::sync::Barrier::new(2));
                let state = Arc::new(CancelState {
                    calls: AtomicUsize::new(0),
                    finished: AtomicBool::new(false),
                    survivors: false,
                    cancel_error: Some(Refusal::DescendantsAlive),
                    release_cancel: Some(release.clone()),
                    release_close: std::sync::Mutex::new(Some(release_close.clone())),
                    close_ready: AtomicBool::new(false),
                    cancel_completed: AtomicBool::new(false),
                });
                let instance = test_session(state.clone());
                let error = Session::cancel(instance.clone())
                    .await
                    .expect_err("cancel deadline");
                assert_eq!(error.code(), Some("TIMEOUT"));
                let close_instance = instance.clone();
                let mut close = Box::pin(Session::close(close_instance));
                let waker = std::task::Waker::noop();
                let mut context = std::task::Context::from_waker(waker);
                assert!(
                    close.as_mut().poll(&mut context).is_pending(),
                    "close must wait while both readiness gates are held"
                );
                assert!(state.close_ready.load(Ordering::SeqCst));
                assert!(!state.cancel_completed.load(Ordering::SeqCst));

                // Complete cancellation while the same close future is parked on its
                // proof gate, then make the close proof ready before resuming close.
                release.wait().await;
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !state.cancel_completed.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    tokio::task::yield_now().await;
                    tokio::task::yield_now().await;
                })
                .await
                .expect("cancel completed while close was waiting");
                release_close.wait().await;
                let error = tokio::time::timeout(Duration::from_secs(2), close)
                    .await
                    .expect("first close deadline")
                    .expect_err("unread cancellation refusal");
                assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
                let proof = tokio::time::timeout(Duration::from_secs(2), Session::close(instance))
                    .await
                    .expect("second close deadline")
                    .expect("refusal is consumed once");
                assert_eq!(proof.tree_exit, "gone");
            })
            .await;
    }

    #[cfg(any(
        feature = "codex",
        feature = "claude",
        feature = "dsh",
        feature = "pi-rpc"
    ))]
    fn manifest_transport(id: &str) -> Transport {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        manifest
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.transport.clone())
            .unwrap_or_else(|| panic!("{id} manifest transport"))
    }

    #[cfg(any(feature = "codex", feature = "claude", feature = "dsh"))]
    fn native_sdk_with_args(transport: &Transport, args: Vec<String>) -> Transport {
        let Transport::NativeSdk { sdk, .. } = transport.clone() else {
            panic!("expected native sdk transport, got {transport:?}");
        };
        Transport::NativeSdk { sdk, args }
    }

    #[cfg(feature = "codex")]
    #[test]
    fn codex_manifest_transport_resolves_to_codex_driver() {
        let transport = manifest_transport("codex");
        let backend = backend().expect("backend");
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered codex driver")
                .id(),
            DriverId::Codex
        );
        let variant =
            native_sdk_with_args(&transport, vec!["--model".to_owned(), "gpt-5".to_owned()]);
        assert_eq!(
            backend
                .driver(&variant)
                .expect("codex driver with different args")
                .id(),
            DriverId::Codex
        );
    }

    #[cfg(feature = "claude")]
    #[test]
    fn claude_manifest_transport_resolves_to_claude_driver() {
        let transport = manifest_transport("claude");
        let backend = backend().expect("backend");
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered claude driver")
                .id(),
            DriverId::Claude
        );
        let variant = native_sdk_with_args(&transport, vec!["--different".to_owned()]);
        assert_eq!(
            backend
                .driver(&variant)
                .expect("claude driver with different args")
                .id(),
            DriverId::Claude
        );
    }

    #[cfg(feature = "dsh")]
    #[test]
    fn dsh_manifest_transport_resolves_to_dsh_driver() {
        let transport = manifest_transport("dsh");
        let backend = backend().expect("backend");
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered dsh driver")
                .id(),
            DriverId::Dsh
        );
        let variant =
            native_sdk_with_args(&transport, vec!["--profile".to_owned(), "sdk".to_owned()]);
        assert_eq!(
            backend
                .driver(&variant)
                .expect("dsh driver with different args")
                .id(),
            DriverId::Dsh
        );
    }

    #[cfg(feature = "omp-rpc")]
    #[test]
    fn omp_rpc_feature_registers_omp_rpc_driver() {
        let driver = agents_hub::OmpRpcDriver::new();
        let backend = backend().expect("backend");
        assert_eq!(
            backend
                .driver(&driver.transport())
                .expect("omp rpc driver")
                .id(),
            DriverId::OmpRpc
        );
    }

    #[cfg(feature = "omp-rpc")]
    #[test]
    fn omp_manifest_transport_matches_registered_omp_rpc_driver() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "omp")
            .expect("omp manifest entry");
        let transport = entry.transport.clone().expect("omp transport");
        let driver = agents_hub::OmpRpcDriver::new();
        assert_eq!(transport, driver.transport());
        let backend = backend().expect("backend");
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered omp rpc driver")
                .id(),
            DriverId::OmpRpc
        );
    }

    #[test]
    fn same_transport_matches_variant_and_identity_ignoring_args() {
        use agents_hub::Sdk;
        let acp = Transport::Acp {
            args: vec!["acp".to_owned()],
        };
        let native = Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: vec!["--profile".to_owned(), "sdk".to_owned()],
        };
        let rpc = Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: vec!["--mode".to_owned(), "rpc".to_owned()],
        };

        // 9-pair matrix: matching variants compare identity, cross-variant pairs never match.
        assert!(same_transport(&acp, &acp));
        assert!(!same_transport(&acp, &native));
        assert!(!same_transport(&acp, &rpc));
        assert!(!same_transport(&native, &acp));
        assert!(same_transport(&native, &native));
        assert!(!same_transport(&native, &rpc));
        assert!(!same_transport(&rpc, &acp));
        assert!(!same_transport(&rpc, &native));
        assert!(same_transport(&rpc, &rpc));

        // Launch args are not identity.
        assert!(same_transport(&acp, &Transport::Acp { args: Vec::new() }));
        assert!(same_transport(
            &native,
            &Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            }
        ));
        assert!(same_transport(
            &rpc,
            &Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            }
        ));

        // Identity fields still distinguish drivers within one variant.
        assert!(!same_transport(
            &native,
            &Transport::NativeSdk {
                sdk: Sdk::Claude,
                args: vec!["--profile".to_owned(), "sdk".to_owned()],
            }
        ));
        assert!(!same_transport(
            &rpc,
            &Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: vec!["--mode".to_owned(), "rpc".to_owned()],
            }
        ));
    }

    #[cfg(feature = "acp")]
    #[test]
    fn every_acp_manifest_entry_resolves_to_acp_driver() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let acp_entries: Vec<_> = manifest
            .entries
            .iter()
            .filter(|entry| matches!(entry.transport, Some(Transport::Acp { .. })))
            .collect();
        assert!(!acp_entries.is_empty(), "manifest has no ACP entries");
        let backend = backend().expect("backend");
        let mut resolved = 0;
        for entry in &acp_entries {
            let transport = entry.transport.as_ref().expect("acp transport");
            assert_eq!(
                backend
                    .driver(transport)
                    .unwrap_or_else(|error| panic!("{} is unsupported: {error}", entry.id))
                    .id(),
                DriverId::Acp,
                "entry {}",
                entry.id
            );
            resolved += 1;
        }
        assert_eq!(resolved, acp_entries.len());
    }

    #[cfg(feature = "pi-rpc")]
    #[test]
    fn pi_manifest_transport_resolves_to_pi_rpc_driver() {
        let transport = manifest_transport("pi");
        let backend = backend().expect("backend");
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered pi rpc driver")
                .id(),
            DriverId::PiRpc
        );
        assert_eq!(
            backend
                .driver(&Transport::Rpc {
                    protocol: "pi-rpc".to_owned(),
                    args: Vec::new(),
                })
                .expect("pi rpc driver with different args")
                .id(),
            DriverId::PiRpc
        );
    }

    #[cfg(not(feature = "pi-rpc"))]
    #[test]
    fn pi_manifest_transport_is_unsupported_without_pi_rpc_feature() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "pi")
            .expect("pi manifest entry");
        let transport = entry.transport.clone().expect("pi transport");
        let backend = backend().expect("backend");
        let error = backend
            .driver(&transport)
            .err()
            .expect("pi-rpc must be unsupported with the feature off");
        assert_eq!(error.code, Refusal::Unsupported);
    }

    #[cfg(not(any(
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "pi-rpc"
    )))]
    #[test]
    fn native_drivers_are_absent_without_their_features() {
        let backend = backend().expect("backend");
        for transport in [
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Claude,
                args: Vec::new(),
            },
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Codex,
                args: Vec::new(),
            },
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Dsh,
                args: Vec::new(),
            },
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
        ] {
            assert!(
                backend.driver(&transport).is_err(),
                "unexpected driver: {transport:?}"
            );
        }
    }

    fn classify_backend(manifest: &agents_hub::manifest::Manifest) -> Backend {
        let backend = Backend::new();
        let state = Arc::new(BoundaryState {
            opened: AtomicUsize::new(0),
            policy_denied: AtomicBool::new(false),
            closes: AtomicUsize::new(0),
        });
        let add = |transport: Transport| {
            backend.add_driver(Arc::new(BoundaryDriver {
                transport,
                state: state.clone(),
            }));
        };
        for entry in &manifest.entries {
            if let Some(transport) = &entry.transport
                && backend.driver(transport).is_err()
            {
                add(transport.clone());
            }
        }
        add(Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        });
        backend
    }

    #[test]
    fn classify_precedence_covers_nine_rows() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = |id: &str| {
            manifest
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing manifest entry {id}"))
        };
        let backend = classify_backend(&manifest);
        let verified = || Discovered::Verified(agents_hub::RuntimeHandle::mint());
        let leak = "/tmp/host-home --profile sdk --mode rpc";
        let check = |id: &str,
                     transport: Option<&Transport>,
                     discovered: &Discovered,
                     backend: &Backend,
                     expected: (&str, &str)| {
            let view = classify(id, transport, discovered, backend);
            assert_eq!(
                (
                    view.entry.as_str(),
                    view.status.as_str(),
                    view.reason.as_str()
                ),
                (id, expected.0, expected.1),
                "entry {id}"
            );
        };

        // Row 1: probe failed payload is never forwarded.
        check(
            "opencode",
            entry("opencode").transport.as_ref(),
            &Discovered::ProbeFailed(leak.to_owned()),
            &backend,
            ("probe_failed", "discovery_probe_failed"),
        );
        // Row 2: untrusted file payload is never forwarded.
        check(
            "kimi",
            entry("kimi").transport.as_ref(),
            &Discovered::UntrustedFile(leak.to_owned()),
            &backend,
            ("probe_failed", "untrusted_file"),
        );
        // Row 3: model server entry without a transport.
        check(
            "ollama",
            entry("ollama").transport.as_ref(),
            &Discovered::Detected,
            &backend,
            ("model_server", "model_server"),
        );
        // Row 4: detection-only entries without a transport.
        for id in ["crush", "dsh-tui"] {
            check(
                id,
                entry(id).transport.as_ref(),
                &Discovered::Detected,
                &backend,
                ("detection_only", "no_headless_transport"),
            );
        }
        // Row 5: any other transport-less entry.
        check(
            "vela",
            entry("vela").transport.as_ref(),
            &Discovered::Detected,
            &backend,
            ("unadapted", "no_headless_transport"),
        );
        // Row 6: missing driver wins over every verdict.
        let empty = Backend::new();
        check(
            "pi",
            entry("pi").transport.as_ref(),
            &verified(),
            &empty,
            ("unadapted", "driver_not_registered"),
        );
        check(
            "pi",
            entry("pi").transport.as_ref(),
            &Discovered::NotInstalled,
            &empty,
            ("unadapted", "driver_not_registered"),
        );
        // Row 7: not installed with a registered driver.
        for id in ["opencode", "claude"] {
            check(
                id,
                entry(id).transport.as_ref(),
                &Discovered::NotInstalled,
                &backend,
                ("unadapted", "not_installed"),
            );
        }
        // Row 8: only the scripted fixture transport keeps permission callbacks.
        let fixture = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        #[cfg(feature = "fixture")]
        check(
            "fixture-scripted",
            Some(&fixture),
            &verified(),
            &backend,
            ("ready", "none"),
        );
        #[cfg(not(feature = "fixture"))]
        check(
            "fixture-scripted",
            Some(&fixture),
            &verified(),
            &backend,
            ("partial", "js_permission_callbacks_unsupported"),
        );
        // Row 9: every non-scripted transport is partial through NSHM.
        for id in ["opencode", "kimi", "agy", "dsh", "omp", "pi", "claude"] {
            check(
                id,
                entry(id).transport.as_ref(),
                &verified(),
                &backend,
                ("partial", "js_permission_callbacks_unsupported"),
            );
        }
    }

    #[test]
    fn verified_alias_verdict_outranks_non_verified_verdicts() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let backend = classify_backend(&manifest);
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "claude")
            .expect("claude manifest entry");
        let candidates = |primary: Discovered| -> Vec<(String, Discovered)> {
            manifest
                .probe_commands()
                .into_iter()
                .filter(|(id, _)| id == &entry.id)
                .map(|(_, command)| {
                    let verdict = if Some(command.as_str()) == entry.command.as_deref() {
                        primary.clone()
                    } else {
                        Discovered::Verified(agents_hub::RuntimeHandle::mint())
                    };
                    (command, verdict)
                })
                .collect()
        };
        for primary in [
            Discovered::NotInstalled,
            Discovered::UntrustedFile("/tmp/secret".to_owned()),
            Discovered::ProbeFailed("probe failed".to_owned()),
        ] {
            let candidates = candidates(primary.clone());
            assert!(candidates.len() > 1, "claude must probe at least one alias");
            let verdicts = collapse_verdicts(&manifest, &candidates);
            let discovered = verdicts.get(&entry.id).expect("claude verdict");
            let view = classify(&entry.id, entry.transport.as_ref(), discovered, &backend);
            assert_eq!(
                (view.status.as_str(), view.reason.as_str()),
                ("partial", "js_permission_callbacks_unsupported"),
                "primary {primary:?} masked verified alias"
            );
        }
        let candidates: Vec<(String, Discovered)> = manifest
            .probe_commands()
            .into_iter()
            .filter(|(id, _)| id == &entry.id)
            .map(|(_, command)| {
                let verdict = if Some(command.as_str()) == entry.command.as_deref() {
                    Discovered::Verified(agents_hub::RuntimeHandle::mint())
                } else {
                    Discovered::NotInstalled
                };
                (command, verdict)
            })
            .collect();
        let verdicts = collapse_verdicts(&manifest, &candidates);
        assert!(
            matches!(verdicts.get(&entry.id), Some(Discovered::Verified(_))),
            "verified primary must survive later uninstalled aliases"
        );
    }

    #[test]
    fn adaptations_serialize_without_host_details() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let backend = classify_backend(&manifest);
        let host_dir = tempfile::tempdir().expect("tempdir");
        let host_token = host_dir.path().display().to_string();
        let leak = format!("{host_token}/secret --profile sdk --mode rpc");
        let mut adaptations = Vec::new();
        for entry in &manifest.entries {
            let discovered = match entry.id.as_str() {
                "opencode" => Discovered::ProbeFailed(leak.clone()),
                "kimi" => Discovered::UntrustedFile(leak.clone()),
                _ if entry.transport.is_some() => {
                    Discovered::Verified(agents_hub::RuntimeHandle::mint())
                }
                _ => Discovered::Detected,
            };
            adaptations.push(classify(
                &entry.id,
                entry.transport.as_ref(),
                &discovered,
                &backend,
            ));
        }
        let fixture = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        adaptations.push(classify(
            "fixture-scripted",
            Some(&fixture),
            &Discovered::Verified(agents_hub::RuntimeHandle::mint()),
            &backend,
        ));
        let view = DiscoveryView {
            runtimes: Vec::new(),
            not_installed: Vec::new(),
            probe_failed: Vec::new(),
            untrusted: Vec::new(),
            detected: Vec::new(),
            adaptations,
            spellings: vec![SpellingView {
                spelling: "claude-code".to_owned(),
                entry: "claude".to_owned(),
            }],
        };
        let json = nsh_core::element::to_json(&view).expect("serialize discovery view");
        let encoded = serde_json::to_string(&json).expect("json text");
        let items = json["adaptations"].as_array().expect("adaptations array");
        assert_eq!(items.len(), manifest.entries.len() + 1);
        assert_eq!(
            json["spellings"],
            json!([{ "spelling": "claude-code", "entry": "claude" }])
        );
        for item in items {
            let object = item.as_object().expect("adaptation object");
            assert_eq!(object.len(), 3, "unexpected adaptation fields: {object:?}");
            assert!(object.contains_key("entry"));
            assert!(object.contains_key("status"));
            assert!(object.contains_key("reason"));
        }
        for forbidden in ["/", "--mode", "profile", "--profile", &host_token] {
            assert!(
                !encoded.contains(forbidden),
                "adaptations leak {forbidden:?}: {encoded}"
            );
        }
        assert_eq!(
            items
                .iter()
                .find(|item| item["entry"] == "opencode")
                .expect("opencode adaptation"),
            &json!({
                "entry": "opencode",
                "status": "probe_failed",
                "reason": "discovery_probe_failed",
            })
        );
        assert_eq!(
            items
                .iter()
                .find(|item| item["entry"] == "kimi")
                .expect("kimi adaptation"),
            &json!({
                "entry": "kimi",
                "status": "probe_failed",
                "reason": "untrusted_file",
            })
        );
    }

    #[test]
    fn sink_maps_every_frame_without_dropping_events() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
            #[cfg(feature = "fixture")]
            permissions: None,
        };
        sink.push(TurnFrame::Thought {
            delta: "private".to_owned(),
        })
        .expect("thought");
        sink.push(TurnFrame::ToolCall {
            id: "call-1".to_owned(),
            name: "read".to_owned(),
            input: serde_json::json!({}),
        })
        .expect("tool call");
        sink.push(TurnFrame::ToolCallUpdate {
            id: "call-1".to_owned(),
            output: "result".to_owned(),
        })
        .expect("tool update");
        sink.push(TurnFrame::Status {
            message: "working".to_owned(),
        })
        .expect("status");
        sink.push(TurnFrame::Text {
            delta: "visible".to_owned(),
        })
        .expect("text");
        assert_eq!(
            receiver.try_recv().expect("thought frame"),
            FrameView::Thought {
                seq: 1,
                delta: "private".to_owned()
            }
        );
        assert!(matches!(
            receiver.try_recv().expect("tool call"),
            FrameView::ToolCall { seq: 2, .. }
        ));
        assert!(matches!(
            receiver.try_recv().expect("tool update"),
            FrameView::ToolCallUpdate { seq: 3, .. }
        ));
        assert!(matches!(
            receiver.try_recv().expect("status"),
            FrameView::Status {
                seq: 4,
                message: StatusMessage::Failed
            }
        ));
        assert_eq!(
            receiver.try_recv().expect("text frame"),
            FrameView::Text {
                seq: 5,
                delta: "visible".to_owned()
            }
        );
    }

    #[test]
    fn concurrent_producers_publish_in_sequence_order() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = Arc::new(JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
            #[cfg(feature = "fixture")]
            permissions: None,
        });
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let mut threads = Vec::new();
        for producer in 0..8 {
            let sink = sink.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..16 {
                    sink.push(TurnFrame::Text {
                        delta: format!("producer-{producer}"),
                    })
                    .expect("queued");
                }
            }));
        }
        barrier.wait();
        for thread in threads {
            thread.join().expect("producer");
        }
        let mut sequences = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            sequences.push(frame.seq());
        }
        assert_eq!(sequences, (1..=128).collect::<Vec<_>>());
    }

    #[test]
    fn sink_delivers_burst_and_closure_refusal() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
            #[cfg(feature = "fixture")]
            permissions: None,
        };
        for _ in 0..128 {
            sink.push(TurnFrame::Text {
                delta: "burst".to_owned(),
            })
            .expect("burst frame");
        }
        let mut sequences = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            sequences.push(frame.seq());
        }
        assert_eq!(sequences, (1..=128).collect::<Vec<_>>());
        drop(receiver);
        assert_eq!(
            sink.push(TurnFrame::Text {
                delta: "closed".to_owned()
            })
            .expect_err("closed")
            .code,
            Refusal::Cancelled
        );
    }

    #[test]
    fn sink_refuses_turn_budget_overflow() {
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
            #[cfg(feature = "fixture")]
            permissions: None,
        };
        for _ in 0..crate::events::MAX_FRAMES_PER_TURN {
            sink.push(TurnFrame::Text {
                delta: String::new(),
            })
            .expect("within frame budget");
        }
        assert_eq!(
            sink.push(TurnFrame::Text {
                delta: String::new(),
            })
            .expect_err("frame budget")
            .code,
            Refusal::ProtocolError
        );
    }

    macro_rules! assert_not_send {
        ($ty:ty) => {
            const _: fn() = || {
                trait AmbiguousIfSend<A> {
                    fn some_item() {}
                }
                impl<T: ?Sized> AmbiguousIfSend<()> for T {}
                impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
                let _ = <$ty as AmbiguousIfSend<_>>::some_item;
            };
        };
    }

    #[test]
    fn nsh_core_callback_and_answer_are_not_send_and_policy_contracts_stay_on_engine_thread() {
        assert_not_send!(nsh_core::element::Callback<(), ()>);
        assert_not_send!(nsh_core::element::Answer<()>);
        assert_not_send!(crate::ContractView);
    }

    struct UninvokedCallback {
        invocations: Arc<AtomicUsize>,
    }

    impl nsh_core::element::CallbackHandle for UninvokedCallback {
        fn call_now(&self, _call: nsh_core::element::JsCall) {
            self.invocations.fetch_add(1, Ordering::SeqCst);
        }
        fn post(&self, _call: nsh_core::element::JsCall) {
            self.invocations.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct TestJsHost {
        handle: Rc<dyn nsh_core::element::CallbackHandle>,
    }

    impl nsh_core::element::JsHost for TestJsHost {
        fn kind(&self, _v: nsh_core::element::JsRaw) -> nsh_core::element::JsKind {
            unimplemented!()
        }
        fn bool(&self, _v: nsh_core::element::JsRaw) -> Option<bool> {
            unimplemented!()
        }
        fn number(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
            unimplemented!()
        }
        fn string(&self, _v: nsh_core::element::JsRaw) -> Option<String> {
            unimplemented!()
        }
        fn bytes(&self, _v: nsh_core::element::JsRaw) -> Option<Vec<u8>> {
            unimplemented!()
        }
        fn len(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<Option<usize>, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn index(
            &self,
            _v: nsh_core::element::JsRaw,
            _i: usize,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn field(
            &self,
            _v: nsh_core::element::JsRaw,
            _key: &str,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn keys(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<Vec<String>, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn date(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
            unimplemented!()
        }
        fn to_json(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<nsh_core::JsonValue, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn describe(&self, _v: nsh_core::element::JsRaw) -> String {
            unimplemented!()
        }
        fn style(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<nsh_core::StylePatch, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn node(&self, _v: nsh_core::element::JsRaw) -> Option<nsh_core::NodeId> {
            unimplemented!()
        }
        fn node_value(&self, _id: nsh_core::NodeId) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn instance(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Option<Rc<dyn nsh_core::element::ClassInstance>> {
            unimplemented!()
        }
        fn callback(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Option<Rc<dyn nsh_core::element::CallbackHandle>> {
            Some(self.handle.clone())
        }
        fn free(&self, _v: nsh_core::element::JsRaw) {}
        fn undefined(&self) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn null(&self) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn new_bool(&self, _b: bool) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn new_number(&self, _n: f64) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn new_string(
            &self,
            _s: &str,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_bytes(
            &self,
            _bytes: &[u8],
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_date(
            &self,
            _millis: f64,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_array(
            &self,
            _items: Vec<nsh_core::element::JsRaw>,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_object(&self) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn set_field(
            &self,
            _obj: nsh_core::element::JsRaw,
            _key: &str,
            _value: nsh_core::element::JsRaw,
        ) -> Result<(), nsh_core::element::PropError> {
            unimplemented!()
        }
        fn json(
            &self,
            _v: &nsh_core::JsonValue,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn wrap(
            &self,
            _instance: Rc<dyn nsh_core::element::ClassInstance>,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn arg(&self, _i: usize) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn this(&self) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn construct(
            &self,
            _instance: Rc<dyn nsh_core::element::ClassInstance>,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
    }

    fn uninvoked_policy(
        invocations: Arc<AtomicUsize>,
    ) -> callback::PolicyCallback<PermissionRequestView, PermissionDecisionView> {
        let host = TestJsHost {
            handle: Rc::new(UninvokedCallback { invocations }),
        };
        <callback::PolicyCallback<PermissionRequestView, PermissionDecisionView> as nsh_core::element::JsValue>::from_js(
            nsh_core::element::JsIn::new(&host, nsh_core::element::JsRaw([0; 2])),
        )
        .expect("test policy callback")
    }

    struct BoundaryState {
        opened: AtomicUsize,
        policy_denied: AtomicBool,
        closes: AtomicUsize,
    }

    struct BoundaryDriver {
        transport: Transport,
        state: Arc<BoundaryState>,
    }

    #[async_trait]
    impl Driver for BoundaryDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }
        fn transport(&self) -> Transport {
            self.transport.clone()
        }
        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                permission_policy: true,
                ..Capabilities::default()
            }
        }
        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: DriverId::Acp,
                negotiated: self.declared(),
                handshake: Duration::ZERO,
            })
        }
        async fn open(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            self.state.opened.fetch_add(1, Ordering::SeqCst);
            let decision = (options.policy)(PermissionRequest {
                tool: "fixture".to_owned(),
                summary: "fixture request".to_owned(),
            })
            .wait()
            .await;
            self.state
                .policy_denied
                .store(decision == PermissionDecision::Deny, Ordering::SeqCst);
            Ok(Box::new(BoundarySession {
                state: self.state.clone(),
            }))
        }
    }

    struct BoundarySession {
        state: Arc<BoundaryState>,
    }

    #[async_trait]
    impl DriverSession for BoundarySession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                permission_policy: true,
                ..Capabilities::default()
            }
        }
        async fn attest(&self) -> Result<agents_hub::Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }
        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refusal::Unsupported.into())
        }
        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }
        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.state.closes.fetch_add(1, Ordering::SeqCst);
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Skipped,
            })
        }
    }

    fn register_boundary_driver(
        protocol: &str,
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        let state = Arc::new(BoundaryState {
            opened: AtomicUsize::new(0),
            policy_denied: AtomicBool::new(false),
            closes: AtomicUsize::new(0),
        });
        let backend = backend().expect("backend");
        let transport = Transport::Rpc {
            protocol: protocol.to_owned(),
            args: Vec::new(),
        };
        backend.add_driver(Arc::new(BoundaryDriver {
            transport: transport.clone(),
            state: state.clone(),
        }));
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("boundary-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("script mode");
        }
        let verified = agents_hub::VerifiedRuntime::verify(
            "boundary".to_owned(),
            transport.clone(),
            &script,
            Vec::new(),
        )
        .expect("verified runtime");
        let handle = backend.registry.issue(verified);
        backend.register(handle.as_str().to_owned(), transport);
        (
            RuntimeView {
                handle: handle.as_str().to_owned(),
                entry: "boundary".to_owned(),
            },
            state,
            dir,
        )
    }

    #[tokio::test]
    async fn real_driver_js_policy_refuses_before_open_with_zero_callbacks() {
        let (runtime, state, _dir) = register_boundary_driver("callback-boundary-refusal");
        let invocations = Arc::new(AtomicUsize::new(0));
        let hub = AgentsHub::open(None).await.expect("hub");
        let error = match AgentsHub::open_session(
            Instance::new(hub),
            runtime,
            ContractView {
                profile: "agentic".to_owned(),
                policy: Some(uninvoked_policy(invocations.clone())),
            },
        )
        .await
        {
            Ok(_) => panic!("real-driver JS policy must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert!(
            error.message().contains("nsh-core 0.10")
                && error.message().contains("engine-thread")
                && error.message().contains("non-Send"),
            "unexpected boundary refusal message: {}",
            error.message()
        );
        assert_eq!(state.opened.load(Ordering::SeqCst), 0);
        assert_eq!(invocations.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn no_policy_session_uses_deny_all_and_real_capabilities_are_honest() {
        let (runtime, state, _dir) = register_boundary_driver("callback-boundary-deny-all");
        let hub = AgentsHub::open(None).await.expect("hub");
        let instance = Instance::new(hub);
        let capabilities =
            AgentsHub::capabilities(instance.clone(), runtime.clone()).expect("capabilities");
        assert!(!capabilities.permission_policy);
        let probed = AgentsHub::probe(instance.clone(), runtime.clone())
            .await
            .expect("probe");
        assert!(!probed.negotiated.permission_policy);
        let session = AgentsHub::open_session(
            instance,
            runtime,
            ContractView {
                profile: "agentic".to_owned(),
                policy: None,
            },
        )
        .await
        .expect("no-policy session");
        assert_eq!(state.opened.load(Ordering::SeqCst), 1);
        assert!(state.policy_denied.load(Ordering::SeqCst));
        Session::close(Instance::new(session)).await.expect("close");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn list_models_maps_fixture_catalog_plans_and_refusals() {
        let backend = backend().expect("backend");
        let transport = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("fixture-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("script mode");
        }
        let verified = agents_hub::VerifiedRuntime::verify(
            "fixture-scripted".to_owned(),
            transport.clone(),
            &script,
            Vec::new(),
        )
        .expect("verified runtime");
        let handle = backend.registry.issue(verified);
        backend.register(handle.as_str().to_owned(), transport);
        let runtime = RuntimeView {
            handle: handle.as_str().to_owned(),
            entry: "fixture-scripted".to_owned(),
        };
        let hub = AgentsHub::open(None).await.expect("hub");
        let instance = Instance::new(hub);
        fixture::HubFake.install();
        let expected_model = ModelView {
            model_id: "fixture-model".to_owned(),
            api: Some("fixture".to_owned()),
            base_url: Some("https://fixture.invalid".to_owned()),
        };

        let catalog = AgentsHub::list_models(instance.clone(), runtime.clone())
            .await
            .expect("default catalog");
        assert_eq!(catalog.source, "fixture");
        assert!(!catalog.customizable);
        assert_eq!(
            catalog.readonly_reason.as_deref(),
            Some("fixture_managed_destination")
        );
        assert_eq!(catalog.providers.len(), 1);
        assert_eq!(catalog.providers[0].id, "fixture");
        assert_eq!(
            catalog.providers[0].models.as_slice(),
            std::slice::from_ref(&expected_model)
        );

        fixture::HubFake
            .call("script", &[json!("catalog customizable")])
            .expect("customizable plan");
        let catalog = AgentsHub::list_models(instance.clone(), runtime.clone())
            .await
            .expect("customizable catalog");
        assert_eq!(catalog.source, "fixture");
        assert!(catalog.customizable);
        assert_eq!(catalog.readonly_reason, None);
        assert_eq!(catalog.providers[0].id, "fixture");
        assert_eq!(
            catalog.providers[0].models.as_slice(),
            std::slice::from_ref(&expected_model)
        );

        fixture::HubFake
            .call("script", &[json!("catalog unsupported")])
            .expect("unsupported plan");
        let error = AgentsHub::list_models(instance.clone(), runtime)
            .await
            .expect_err("unsupported catalog");
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert_eq!(error.message(), "capability not supported");
        fixture::HubFake.install();
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn list_models_refuses_unknown_runtime_handle() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let error = AgentsHub::list_models(
            Instance::new(hub),
            RuntimeView {
                handle: "rt_00000000000000000000000000000000".to_owned(),
                entry: "unknown".to_owned(),
            },
        )
        .await
        .expect_err("unknown runtime");
        assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
        assert_eq!(error.message(), "unknown runtime handle");
    }
}

#[cfg(all(test, unix, feature = "omp-rpc"))]
mod omp_nshm_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use agents_hub::VerifiedRuntime;

    const MODEL: &str = r#"{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}"#;
    const OTHER_MODEL: &str = r#"{"provider":"loopback","id":"other-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}"#;

    const OMP_SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"negotiate_protocol"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
      ;;
    *'"type":"set_fast_mode"'*|*'"type":"set_auto_compaction"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"enabled":false}}\n' "$id"
      ;;
    *'"type":"clear_context"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
      ;;
    *'"type":"get_state"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"systemPrompt":__SYSTEM_PROMPT__,"dumpTools":[],"messageCount":0,"model":__STATE_MODEL__}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[__LIST_MODEL__]}}\n' "$id"
      ;;
    *'"type":"prompt"'*)
      printf '%s\n' "$line" >> '__PROMPT_LOG__'
      printf '{"type":"response","id":"%s","success":true,"data":{"agentInvoked":true}}\n' "$id"
      printf '%s\n' '{"type":"message_end","message":{"role":"assistant","provider":"loopback","model":"synthetic-model"}}'
      printf '{"type":"prompt_result","id":"%s","status":"completed","sessionSettled":true}\n' "$id"
      ;;
    *'"type":"get_last_assistant_text"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"text":"assistant-ok"}}\n' "$id"
      ;;
  esac
done
"#;

    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<TurnFrame>>);

    impl FrameSink for RecordingSink {
        fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
            self.0.lock().expect("sink lock").push(frame);
            Ok(())
        }
    }

    async fn open_omp_session(
        root: &Path,
        prompt_log: &Path,
        system_prompt: &str,
        state_model: &str,
        list_model: &str,
    ) -> (Instance<Session>, Arc<dyn DriverSession>) {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        let script = bin.join("omp");
        let rendered = OMP_SCRIPT
            .replace("__SYSTEM_PROMPT__", system_prompt)
            .replace("__STATE_MODEL__", state_model)
            .replace("__LIST_MODEL__", list_model)
            .replace("__PROMPT_LOG__", &prompt_log.to_string_lossy());
        fs::write(&script, rendered).expect("fixture script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("script mode");
        let backend = backend().expect("backend");
        let transport = Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        };
        let verified =
            VerifiedRuntime::verify("omp".to_owned(), transport.clone(), &script, Vec::new())
                .expect("verified fixture");
        let handle = backend.registry.issue(verified);
        backend.register(handle.as_str().to_owned(), transport);
        let caller = root.join("caller");
        fs::create_dir_all(&caller).expect("caller cwd");
        let hub = AgentsHub::open(Some(OpenOptions {
            cwd: Some(caller.to_string_lossy().into_owned()),
        }))
        .await
        .expect("hub");
        let session = AgentsHub::open_session(
            Instance::new(hub),
            RuntimeView {
                handle: handle.as_str().to_owned(),
                entry: "omp".to_owned(),
            },
            ContractView {
                profile: "pure_reasoning".to_owned(),
                policy: None,
            },
        )
        .await
        .expect("open session");
        let session = Instance::new(session);
        let driver_session = session.with(|value| value.session.clone());
        (session, driver_session)
    }

    fn turn_request(consent: Option<DestinationView>) -> TurnRequestView {
        TurnRequestView {
            profile: "pure_reasoning".to_owned(),
            consent,
            prompt: r#"{"hello":"world"}"#.to_owned(),
            output_schema: Some(serde_json::json!({"type": "object"})),
        }
    }

    fn consent() -> DestinationView {
        DestinationView {
            provider: "loopback".to_owned(),
            model_id: "synthetic-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "http://127.0.0.1:43117/v1".to_owned(),
        }
    }

    #[tokio::test]
    async fn consented_omp_first_turn_writes_one_prompt_through_nshm_session() {
        let temp = tempfile::tempdir().expect("tempdir");
        let prompt_log = temp.path().join("prompts.log");
        let (session, driver_session) =
            open_omp_session(temp.path(), &prompt_log, "[]", MODEL, MODEL).await;
        let request = Session::prepare_turn(&driver_session, turn_request(Some(consent())))
            .await
            .expect("prepare consented first turn");
        let sink = RecordingSink::default();
        let outcome = driver_session.turn(request, &sink).await.expect("turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(
            sink.0.lock().expect("sink").as_slice(),
            &[TurnFrame::Text {
                delta: "assistant-ok".to_owned()
            }]
        );
        let prompt_lines = fs::read_to_string(&prompt_log).expect("prompt log");
        assert_eq!(
            prompt_lines
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count(),
            1
        );
        let proof = Session::close(session).await.expect("close");
        assert_eq!(proof.class, "reclaimed");
    }

    #[tokio::test]
    async fn omp_mismatch_seal_and_missing_consent_write_zero_prompts() {
        for (name, system_prompt, state_model, list_model, expected) in [
            ("mismatch", "[]", MODEL, OTHER_MODEL, "PROTOCOL_ERROR"),
            (
                "seal",
                r#"[{"type":"text","text":"ambient"}]"#,
                MODEL,
                MODEL,
                "SEAL_SYSTEM_PROMPT_NOT_EMPTY",
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            let prompt_log = temp.path().join("prompts.log");
            let (session, driver_session) = open_omp_session(
                temp.path(),
                &prompt_log,
                system_prompt,
                state_model,
                list_model,
            )
            .await;
            let request = Session::prepare_turn(&driver_session, turn_request(Some(consent())))
                .await
                .unwrap_or_else(|error| panic!("{name}: prepare failed: {error:?}"));
            let sink = RecordingSink::default();
            let error = driver_session
                .turn(request, &sink)
                .await
                .expect_err("refused prelude");
            assert_eq!(error.code.as_str(), expected, "case {name}");
            let logged = fs::read_to_string(&prompt_log).unwrap_or_default();
            assert_eq!(
                logged
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count(),
                0,
                "case {name} wrote a prompt"
            );
            let proof = Session::close(session).await.expect("close after refusal");
            assert_eq!(proof.class, "reclaimed", "case {name}");
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let prompt_log = temp.path().join("prompts.log");
        let (session, driver_session) =
            open_omp_session(temp.path(), &prompt_log, "[]", MODEL, MODEL).await;
        let error = Session::prepare_turn(&driver_session, turn_request(None))
            .await
            .expect_err("missing consent");
        assert_eq!(error.code(), Some("CONSENT_MISSING"));
        let logged = fs::read_to_string(&prompt_log).unwrap_or_default();
        assert!(logged.trim().is_empty());
        let proof = Session::close(session).await.expect("close without spawn");
        assert_eq!(proof.tree_exit, "gone");
    }
}
