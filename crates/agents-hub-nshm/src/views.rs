//! Opaque runtime, capability, discovery and refusal views for Native Shell.

use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit,
};
use agents_hub::{
    AcpAgentSpec, Adaptation, Capabilities, CatalogSource, ClientInfo, ModelCatalog, ModelInfo,
    ProviderInfo, Refusal, StopReason, TurnOutcome,
};
use nsh_core::element::{JsError, JsObject, PropEnum};
use serde_json::Value;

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

impl From<Adaptation> for AdaptationView {
    fn from(adaptation: Adaptation) -> Self {
        Self {
            entry: adaptation.entry,
            status: adaptation.status.as_str().to_owned(),
            reason: adaptation.reason.as_str().to_owned(),
        }
    }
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

/// Options accepted by the asynchronous factory.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct OpenOptions {
    /// Isolated working location for harness sessions.
    pub cwd: Option<String>,
}

/// Optional ACP client identity supplied for the handshake.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct ClientInfoView {
    /// Client implementation name.
    pub name: String,
    /// Client implementation version.
    pub version: String,
}

/// Custom ACP agent registration input; host details stay in the kernel.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct AcpAgentSpecView {
    /// Stable entry identifier; unique within the hub.
    pub id: String,
    /// Bare program name; the kernel resolves and trusts the file.
    pub program: String,
    /// Argument vector handed to the agent process.
    pub argv: Vec<String>,
    /// Optional client identity for the handshake.
    pub client_info: Option<ClientInfoView>,
    /// Environment variable names forwarded from the host; values stay in the kernel.
    pub env_keys: Vec<String>,
}

impl From<ClientInfoView> for ClientInfo {
    fn from(info: ClientInfoView) -> Self {
        Self {
            name: info.name,
            version: info.version,
        }
    }
}

impl From<AcpAgentSpecView> for AcpAgentSpec {
    fn from(spec: AcpAgentSpecView) -> Self {
        Self {
            id: spec.id,
            program: spec.program,
            argv: spec.argv,
            client_info: spec.client_info.map(Into::into),
            env_keys: spec.env_keys,
        }
    }
}

/// Opaque discovery facts; host runtime details stay in the kernel.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct DiscoveryView {
    /// Verified runtime handles deduplicated by handle, with canonical manifest entry ids.
    pub runtimes: Vec<RuntimeView>,
    /// Canonical manifest entry ids not installed, at most one per entry, omitting entries in `runtimes`.
    pub not_installed: Vec<String>,
    /// Canonical manifest entry ids whose runtime probe failed, at most one per entry, omitting entries in `runtimes`.
    pub probe_failed: Vec<String>,
    /// Canonical manifest entry ids whose runtime failed trust checks, at most one per entry, omitting entries in `runtimes`.
    pub untrusted: Vec<String>,
    /// One adaptation verdict per manifest entry, in manifest order.
    pub adaptations: Vec<AdaptationView>,
    /// Every manifest spelling and alias mapped to its canonical entry id, in manifest order.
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

/// Model and optional provider override for an agentic session.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct ModelSelectionView {
    /// Provider identifier; the runtime default applies when absent.
    pub provider: Option<String>,
    /// Exact model identifier.
    pub model_id: String,
}

impl From<ModelSelectionView> for agents_hub::ModelSelection {
    fn from(selection: ModelSelectionView) -> Self {
        Self {
            provider: selection.provider,
            model_id: selection.model_id,
        }
    }
}

impl From<agents_hub::ModelSelection> for ModelSelectionView {
    fn from(selection: agents_hub::ModelSelection) -> Self {
        Self {
            provider: selection.provider,
            model_id: selection.model_id,
        }
    }
}

/// Closed permission mode for an agentic session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum PermissionMode {
    /// Reject every permission request the driver routes.
    DenyAll,
    /// Accept every permission request the driver routes.
    AllowAll,
}

impl From<PermissionMode> for agents_hub::PermissionMode {
    fn from(mode: PermissionMode) -> Self {
        match mode {
            PermissionMode::DenyAll => Self::DenyAll,
            PermissionMode::AllowAll => Self::AllowAll,
        }
    }
}

impl From<agents_hub::PermissionMode> for PermissionMode {
    fn from(mode: agents_hub::PermissionMode) -> Self {
        match mode {
            agents_hub::PermissionMode::DenyAll => Self::DenyAll,
            agents_hub::PermissionMode::AllowAll => Self::AllowAll,
        }
    }
}

/// Exact session contract selector.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
pub struct ContractView {
    /// Requested profile.
    pub profile: String,
    /// Optional permission mode for an agentic session; absent means deny all.
    pub permission_mode: Option<PermissionMode>,
    /// Working directory override for this session.
    pub cwd: Option<String>,
    /// One-turn wall-clock bound in milliseconds.
    pub timeout_ms: Option<u64>,
    /// Optional model override for an agentic session.
    pub model: Option<ModelSelectionView>,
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
    /// Consumer output schema for a sealed or one-shot turn.
    pub output_schema: Option<Value>,
    /// One-shot deadline in milliseconds.
    pub deadline_ms: Option<u64>,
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

    pub(crate) fn from_refusal(refusal: Refusal) -> Option<Self> {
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
        let models: Vec<ModelView> = provider
            .models
            .into_iter()
            .filter_map(ModelView::safe_from)
            .collect();
        if models.is_empty() {
            return None;
        }
        Some(Self {
            id: provider.id,
            models,
        })
    }
}

impl From<ModelCatalog> for ModelCatalogView {
    fn from(catalog: ModelCatalog) -> Self {
        let source = match catalog.source {
            CatalogSource::CodexModelList => "codex_model_list",
            CatalogSource::OmpRpcAvailableModels => "omp_rpc_available_models",
            CatalogSource::KimiProviderList => "kimi_provider_list",
            CatalogSource::OpencodeModels => "opencode_models",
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
