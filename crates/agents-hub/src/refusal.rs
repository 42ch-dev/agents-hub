//! Deterministic refusal codes shared by the kernel, drivers and native module.

use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A stable refusal code carried unchanged across every boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Error)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[non_exhaustive]
pub enum Refusal {
    /// The runtime executable is not installed.
    #[error("runtime not installed")]
    NotInstalled,
    /// The runtime probe did not complete successfully.
    #[error("probe failed")]
    ProbeFailed,
    /// The host cannot authenticate with its own stored configuration.
    #[error("host authentication is unavailable")]
    HostAuthUnavailable,
    /// The runtime file is not a trusted file.
    #[error("file is not trusted")]
    UntrustedFile,
    /// The runtime handle was never issued or is no longer valid.
    #[error("unknown runtime handle")]
    UnknownRuntime,
    /// The requested capability or contract is unsupported.
    #[error("capability not supported")]
    Unsupported,
    /// A required capability has not been proven.
    #[error("capability is not proven")]
    CapabilityUnproven,
    /// The caller's consent destination is incomplete.
    #[error("consent is missing")]
    ConsentMissing,
    /// The session state required by the prelude is missing.
    #[error("session state is missing")]
    PreludeStateMissing,
    /// The system prompt is not empty.
    #[error("system prompt is not empty")]
    SealSystemPromptNotEmpty,
    /// The tool surface is not empty.
    #[error("tool surface is not empty")]
    SealToolsNotEmpty,
    /// The session history is not empty.
    #[error("session history is not empty")]
    SealHistoryNotEmpty,
    /// The session model cannot be read.
    #[error("session model is unreadable")]
    PreludeModelUnreadable,
    /// The available model list is not pinned to one model.
    #[error("model list is not pinned")]
    PreludeModelListNotPinned,
    /// The destination differs from the caller's consent.
    #[error("destination differs from consent")]
    DestinationChanged,
    /// The upstream endpoint differs from the caller's consent.
    #[error("upstream differs from consent")]
    UpstreamChanged,
    /// The runtime failed to start.
    #[error("runtime failed to start")]
    SpawnFailed,
    /// The harness broke its protocol or ended unexpectedly.
    #[error("harness broke its protocol or ended unexpectedly")]
    ProtocolError,
    /// The operation's deadline elapsed.
    #[error("deadline elapsed")]
    Timeout,
    /// The operation was cancelled.
    #[error("cancelled")]
    Cancelled,
    /// Descendant processes survived reclamation.
    #[error("descendants survived reclaim")]
    DescendantsAlive,
    /// Process reclamation could not be proven.
    #[error("reclaim could not be proven")]
    ReclaimUnverified,
    /// The caller supplied invalid input.
    #[error("invalid input")]
    InvalidInput,
    /// The handle is closed.
    #[error("handle is closed")]
    HandleClosed,
    /// An internal kernel error occurred.
    #[error("internal error")]
    Internal,
    /// The upstream provider rate-limited the request.
    ///
    /// `prompt_dispatched` is `false` when returned before prompt bytes are
    /// written or sent, and `true` once they have been.
    #[error("rate limited")]
    RateLimited,
    /// The upstream provider quota is exhausted.
    ///
    /// `prompt_dispatched` is `false` when returned before prompt bytes are
    /// written or sent, and `true` once they have been.
    #[error("quota exceeded")]
    QuotaExceeded,
    /// The requested model is unavailable at the destination.
    ///
    /// `prompt_dispatched` is `false` when returned before prompt bytes are
    /// written or sent, and `true` once they have been.
    #[error("model not found")]
    ModelNotFound,
    /// The request exceeded the model context window.
    ///
    /// `prompt_dispatched` is `false` when returned before prompt bytes are
    /// written or sent, and `true` once they have been.
    #[error("context overflow")]
    ContextOverflow,
}

impl Refusal {
    /// Every stable refusal code in wire order.
    pub const ALL: &'static [Self] = &[
        Self::NotInstalled,
        Self::ProbeFailed,
        Self::HostAuthUnavailable,
        Self::UntrustedFile,
        Self::UnknownRuntime,
        Self::Unsupported,
        Self::CapabilityUnproven,
        Self::ConsentMissing,
        Self::PreludeStateMissing,
        Self::SealSystemPromptNotEmpty,
        Self::SealToolsNotEmpty,
        Self::SealHistoryNotEmpty,
        Self::PreludeModelUnreadable,
        Self::PreludeModelListNotPinned,
        Self::DestinationChanged,
        Self::UpstreamChanged,
        Self::SpawnFailed,
        Self::ProtocolError,
        Self::Timeout,
        Self::Cancelled,
        Self::DescendantsAlive,
        Self::ReclaimUnverified,
        Self::InvalidInput,
        Self::HandleClosed,
        Self::Internal,
        Self::RateLimited,
        Self::QuotaExceeded,
        Self::ModelNotFound,
        Self::ContextOverflow,
    ];

    /// Returns the stable wire literal for this code.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NotInstalled => "NOT_INSTALLED",
            Self::ProbeFailed => "PROBE_FAILED",
            Self::HostAuthUnavailable => "HOST_AUTH_UNAVAILABLE",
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
            Self::RateLimited => "RATE_LIMITED",
            Self::QuotaExceeded => "QUOTA_EXCEEDED",
            Self::ModelNotFound => "MODEL_NOT_FOUND",
            Self::ContextOverflow => "CONTEXT_OVERFLOW",
        }
    }

    /// Parses one stable wire literal.
    #[must_use]
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.as_str() == code)
    }
}

#[cfg(any(
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
pub(crate) fn host_auth_unavailable(host: super::DriverId) -> Refused {
    let message = match host {
        super::DriverId::Dsh => {
            "DSH host authentication is unavailable; log in with DSH or configure credentials in DSH's own host configuration or the caller environment"
        }
        super::DriverId::OmpRpc => {
            "omp RPC host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
        }
        super::DriverId::OmpStructuredShot => {
            "omp StructuredShot host authentication is unavailable; run omp /login or configure credentials in omp's own host configuration or the caller environment"
        }
        super::DriverId::PiRpc => {
            "Pi host authentication is unavailable; run pi /login or configure credentials in Pi's own host configuration or the caller environment"
        }
        _ => {
            "host authentication is unavailable; log in with the host or configure its own credentials or the caller environment"
        }
    };
    Refused {
        code: Refusal::HostAuthUnavailable,
        message: message.to_owned(),
        source: None,
        prompt_dispatched: false,
    }
}

/// A refusal code with caller-facing detail and an optional underlying cause.
#[derive(Debug)]
pub struct Refused {
    /// The stable code that determines programmatic handling.
    pub code: Refusal,
    /// Human-readable detail that never replaces the stable code.
    pub message: String,
    /// An optional cause retained for diagnostics.
    pub source: Option<Box<dyn Error + Send + Sync>>,
    /// Whether the turn had already written or sent prompt bytes to the runtime.
    pub prompt_dispatched: bool,
}

impl Refused {
    /// Creates a refusal with caller-facing detail and no underlying cause.
    #[must_use]
    pub fn new(code: Refusal, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            source: None,
            prompt_dispatched: false,
        }
    }

    /// Records whether the turn had already dispatched its prompt bytes.
    #[must_use]
    pub fn with_prompt_dispatched(mut self, prompt_dispatched: bool) -> Self {
        self.prompt_dispatched = prompt_dispatched;
        self
    }
}

impl From<Refusal> for Refused {
    fn from(code: Refusal) -> Self {
        Self {
            message: code.to_string(),
            code,
            source: None,
            prompt_dispatched: false,
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl Error for Refused {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}
