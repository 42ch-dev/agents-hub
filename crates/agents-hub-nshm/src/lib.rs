//! Opaque runtime, capability and refusal values for Native Shell.

use agents_hub_core::{Capabilities, Refusal};
use nsh_core::element::{JsError, JsObject, PropEnum, Registry, class, native_module};

/// The native set imported as `agents-hub`.
#[native_module("agents-hub")]
fn native(registry: &mut Registry) {
    registry.class::<AgentsHub>();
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
    /// The executable is not trusted.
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
    /// Permission requests can be routed.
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
pub fn refusal_to_js_error(refused: agents_hub_core::Refused) -> JsError {
    JsError::Error(refused.message).with_code(refused.code.as_str())
}

/// Validates and returns an opaque runtime token without resolving it.
/// Only the lowercase 22-hex shape minted by the kernel is accepted.
#[must_use]
pub fn parse_runtime(token: String) -> Option<RuntimeView> {
    let hex = token.strip_prefix("rt_")?;
    (hex.len() == 22
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
        .then(|| RuntimeView { handle: token })
}

/// The static boundary for opaque kernel values.
#[class]
pub struct AgentsHub;

#[class]
impl AgentsHub {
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
}
