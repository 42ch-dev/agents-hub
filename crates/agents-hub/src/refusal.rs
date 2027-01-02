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

    /// Returns how a caller should recover from this refusal.
    #[must_use]
    pub const fn recovery_class(&self) -> RecoveryClass {
        match self {
            Self::ProbeFailed
            | Self::PreludeModelUnreadable
            | Self::SpawnFailed
            | Self::ProtocolError
            | Self::Timeout
            | Self::Cancelled
            | Self::DescendantsAlive
            | Self::ReclaimUnverified
            | Self::Internal
            | Self::RateLimited => RecoveryClass::Retry,
            Self::ConsentMissing
            | Self::PreludeStateMissing
            | Self::SealSystemPromptNotEmpty
            | Self::SealToolsNotEmpty
            | Self::SealHistoryNotEmpty
            | Self::PreludeModelListNotPinned
            | Self::DestinationChanged
            | Self::UpstreamChanged
            | Self::InvalidInput
            | Self::ModelNotFound
            | Self::ContextOverflow => RecoveryClass::CallerAction,
            Self::NotInstalled
            | Self::HostAuthUnavailable
            | Self::UntrustedFile
            | Self::QuotaExceeded => RecoveryClass::ExternalAction,
            Self::UnknownRuntime
            | Self::Unsupported
            | Self::CapabilityUnproven
            | Self::HandleClosed => RecoveryClass::Permanent,
        }
    }

    /// Returns whether retrying the same operation can succeed unchanged.
    #[must_use]
    pub const fn is_retryable(&self) -> bool {
        matches!(self.recovery_class(), RecoveryClass::Retry)
    }
}

/// How a caller can recover from a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RecoveryClass {
    /// Retry the same operation, optionally after a short delay.
    Retry,
    /// Correct caller input, consent, or options before retrying.
    CallerAction,
    /// Wait for an external state change such as installation, login, or quota reset.
    ExternalAction,
    /// The refusal is permanent for this runtime or handle.
    Permanent,
}

impl RecoveryClass {
    /// Every recovery class in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Retry,
        Self::CallerAction,
        Self::ExternalAction,
        Self::Permanent,
    ];

    /// Returns the stable snake_case literal for this class.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::CallerAction => "caller_action",
            Self::ExternalAction => "external_action",
            Self::Permanent => "permanent",
        }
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
    .with_stage(FailureStage::AuthCheck)
}

/// Stable lifecycle stage where a refusal occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FailureStage {
    /// Harness discovery.
    Discovery,
    /// Executable trust verification.
    Trust,
    /// Process spawn.
    Spawn,
    /// Runtime startup before the first protocol frame.
    Startup,
    /// Protocol initialize handshake.
    Initialize,
    /// Session creation, load, or resume.
    SessionNew,
    /// Host authentication check.
    AuthCheck,
    /// Prelude and attestation sealing.
    PreludeSeal,
    /// Prompt dispatch.
    PromptDispatch,
    /// Streaming turn frames.
    Stream,
    /// Approval routing.
    Approval,
    /// Cooperative cancellation.
    Cancel,
    /// Process-tree reclaim.
    Reclaim,
    /// Model catalog query.
    Catalog,
}

impl FailureStage {
    /// Every failure stage in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Discovery,
        Self::Trust,
        Self::Spawn,
        Self::Startup,
        Self::Initialize,
        Self::SessionNew,
        Self::AuthCheck,
        Self::PreludeSeal,
        Self::PromptDispatch,
        Self::Stream,
        Self::Approval,
        Self::Cancel,
        Self::Reclaim,
        Self::Catalog,
    ];

    /// Returns the stable snake_case literal for this stage.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Discovery => "discovery",
            Self::Trust => "trust",
            Self::Spawn => "spawn",
            Self::Startup => "startup",
            Self::Initialize => "initialize",
            Self::SessionNew => "session_new",
            Self::AuthCheck => "auth_check",
            Self::PreludeSeal => "prelude_seal",
            Self::PromptDispatch => "prompt_dispatch",
            Self::Stream => "stream",
            Self::Approval => "approval",
            Self::Cancel => "cancel",
            Self::Reclaim => "reclaim",
            Self::Catalog => "catalog",
        }
    }
}

impl fmt::Display for FailureStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Sanitized structured context for a failure: stage, exit code, protocol code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DiagnosticContext {
    /// Lifecycle stage where the failure occurred.
    pub stage: FailureStage,
    /// Optional process exit code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Optional protocol error code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_code: Option<i64>,
}

impl DiagnosticContext {
    /// Creates a diagnostic context for one stage.
    #[must_use]
    pub const fn new(stage: FailureStage) -> Self {
        Self {
            stage,
            exit_code: None,
            protocol_code: None,
        }
    }

    /// Records the process exit code.
    #[must_use]
    pub const fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = Some(exit_code);
        self
    }

    /// Records the protocol error code.
    #[must_use]
    pub const fn with_protocol_code(mut self, protocol_code: i64) -> Self {
        self.protocol_code = Some(protocol_code);
        self
    }
}

impl fmt::Display for DiagnosticContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "stage={}", self.stage.as_str())?;
        if let Some(exit_code) = self.exit_code {
            write!(formatter, ", exit_code={exit_code}")?;
        }
        if let Some(protocol_code) = self.protocol_code {
            write!(formatter, ", protocol_code={protocol_code}")?;
        }
        Ok(())
    }
}

/// Crate-private error wrapper carrying sanitized diagnostics inside `Refused.source`.
struct RefusalDiagnostic {
    /// Present only when a stage is known; codes alone never fabricate a stage.
    context: Option<DiagnosticContext>,
    exit_code: Option<i32>,
    protocol_code: Option<i64>,
    cause: Option<Box<dyn Error + Send + Sync>>,
}

impl RefusalDiagnostic {
    fn codes(&self) -> (Option<i32>, Option<i64>) {
        match &self.context {
            Some(context) => (context.exit_code, context.protocol_code),
            None => (self.exit_code, self.protocol_code),
        }
    }
}

impl fmt::Debug for RefusalDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("RefusalDiagnostic");
        if let Some(context) = &self.context {
            debug.field("context", context);
        } else {
            debug
                .field("exit_code", &self.exit_code)
                .field("protocol_code", &self.protocol_code);
        }
        debug.finish()
    }
}

impl fmt::Display for RefusalDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(context) = &self.context {
            return write!(formatter, "diagnostic: {context}");
        }
        write!(formatter, "diagnostic:")?;
        if let Some(exit_code) = self.exit_code {
            write!(formatter, " exit_code={exit_code}")?;
        }
        if let Some(protocol_code) = self.protocol_code {
            write!(formatter, " protocol_code={protocol_code}")?;
        }
        Ok(())
    }
}

impl Error for RefusalDiagnostic {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

fn existing_diagnostic<'a>(
    source: Option<&'a (dyn Error + Send + Sync + 'static)>,
) -> Option<&'a DiagnosticContext> {
    let source = source?;
    if let Some(wrapper) = source.downcast_ref::<RefusalDiagnostic>() {
        if let Some(context) = &wrapper.context {
            return Some(context);
        }
        return existing_diagnostic(
            wrapper
                .cause
                .as_deref()
                .map(|source| source as &(dyn Error + Send + Sync + 'static)),
        );
    }
    if let Some(refused) = source.downcast_ref::<Refused>() {
        return existing_diagnostic(
            refused
                .source
                .as_deref()
                .map(|source| source as &(dyn Error + Send + Sync + 'static)),
        );
    }
    None
}

fn existing_codes(
    source: Option<&(dyn Error + Send + Sync + 'static)>,
) -> (Option<i32>, Option<i64>) {
    let Some(source) = source else {
        return (None, None);
    };
    if let Some(wrapper) = source.downcast_ref::<RefusalDiagnostic>() {
        let (exit_code, protocol_code) = wrapper.codes();
        let (cause_exit, cause_protocol) = existing_codes(
            wrapper
                .cause
                .as_deref()
                .map(|source| source as &(dyn Error + Send + Sync + 'static)),
        );
        return (exit_code.or(cause_exit), protocol_code.or(cause_protocol));
    }
    if let Some(refused) = source.downcast_ref::<Refused>() {
        return existing_codes(
            refused
                .source
                .as_deref()
                .map(|source| source as &(dyn Error + Send + Sync + 'static)),
        );
    }
    (None, None)
}

fn take_existing_cause(
    source: Option<Box<dyn Error + Send + Sync>>,
) -> Option<Box<dyn Error + Send + Sync>> {
    match source {
        Some(boxed) => match boxed.downcast::<RefusalDiagnostic>() {
            Ok(wrapper) => wrapper.cause,
            Err(boxed) => Some(boxed),
        },
        None => None,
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

    /// Attaches a sanitized diagnostic context, preserving and chaining any existing source.
    #[must_use]
    pub fn with_diagnostic(mut self, context: DiagnosticContext) -> Self {
        let (existing_exit, existing_protocol) = self.codes();
        let merged = DiagnosticContext {
            stage: context.stage,
            exit_code: context.exit_code.or(existing_exit),
            protocol_code: context.protocol_code.or(existing_protocol),
        };
        let existing_cause = take_existing_cause(self.source.take());
        self.source = Some(Box::new(RefusalDiagnostic {
            context: Some(merged),
            exit_code: None,
            protocol_code: None,
            cause: existing_cause,
        }));
        self
    }

    /// Attaches a failure stage while preserving any existing exit or protocol code.
    #[must_use]
    pub fn with_stage(self, stage: FailureStage) -> Self {
        let (exit_code, protocol_code) = self.codes();
        self.with_diagnostic(DiagnosticContext {
            stage,
            exit_code,
            protocol_code,
        })
    }

    /// Records a process exit code without fabricating a stage when none is attached.
    #[must_use]
    pub fn with_exit_code(self, exit_code: i32) -> Self {
        if let Some(context) = self.diagnostic().copied() {
            return self.with_diagnostic(context.with_exit_code(exit_code));
        }
        let (existing_exit, protocol_code) = self.codes();
        self.set_codes(Some(exit_code).or(existing_exit), protocol_code)
    }

    /// Records a protocol error code without fabricating a stage when none is attached.
    #[must_use]
    pub fn with_protocol_code(self, protocol_code: i64) -> Self {
        if let Some(context) = self.diagnostic().copied() {
            return self.with_diagnostic(context.with_protocol_code(protocol_code));
        }
        let (exit_code, existing_protocol) = self.codes();
        self.set_codes(exit_code, Some(protocol_code).or(existing_protocol))
    }

    /// Reattaches observed exit and protocol codes without changing the refusal code or message.
    #[cfg(any(
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc",
        test
    ))]
    #[must_use]
    pub(crate) fn with_observed_codes(self, observed: &Self) -> Self {
        let (exit_code, protocol_code) = observed.codes();
        let mut refusal = self;
        if let Some(protocol_code) = protocol_code {
            refusal = refusal.with_protocol_code(protocol_code);
        }
        if let Some(exit_code) = exit_code {
            refusal = refusal.with_exit_code(exit_code);
        }
        refusal
    }

    fn codes(&self) -> (Option<i32>, Option<i64>) {
        existing_codes(
            self.source
                .as_deref()
                .map(|source| source as &(dyn Error + Send + Sync + 'static)),
        )
    }

    fn set_codes(mut self, exit_code: Option<i32>, protocol_code: Option<i64>) -> Self {
        let existing_cause = take_existing_cause(self.source.take());
        self.source = Some(Box::new(RefusalDiagnostic {
            context: None,
            exit_code,
            protocol_code,
            cause: existing_cause,
        }));
        self
    }

    /// Returns the attached sanitized diagnostic context, when present.
    #[must_use]
    pub fn diagnostic(&self) -> Option<&DiagnosticContext> {
        existing_diagnostic(
            self.source
                .as_deref()
                .map(|source| source as &(dyn Error + Send + Sync + 'static)),
        )
    }

    /// Returns the attached failure stage, when present.
    #[must_use]
    pub fn stage(&self) -> Option<FailureStage> {
        self.diagnostic().map(|context| context.stage)
    }

    pub(crate) fn with_default_stage(self, stage: FailureStage) -> Self {
        if self.stage().is_some() {
            self
        } else {
            self.with_stage(stage)
        }
    }

    pub(crate) fn has_cause(&self) -> bool {
        match self.source.as_deref() {
            Some(source) => match source.downcast_ref::<RefusalDiagnostic>() {
                Some(wrapper) => wrapper.cause.is_some(),
                None => true,
            },
            None => false,
        }
    }

    pub(crate) fn with_cause(mut self, cause: Refused) -> Self {
        let cause: Box<dyn Error + Send + Sync> = Box::new(cause);
        match self.source.take() {
            Some(existing) => match existing.downcast::<RefusalDiagnostic>() {
                Ok(mut wrapper) => {
                    wrapper.cause = Some(cause);
                    self.source = Some(wrapper);
                }
                Err(existing) => {
                    self.source = Some(Box::new(RefusalDiagnostic {
                        context: Some(DiagnosticContext::new(FailureStage::Reclaim)),
                        exit_code: None,
                        protocol_code: None,
                        cause: Some(append_source(cause, existing)),
                    }));
                }
            },
            None => self.source = Some(cause),
        }
        self
    }

    /// Returns the attached process exit code, when present.
    #[must_use]
    pub fn exit_code(&self) -> Option<i32> {
        self.codes().0
    }

    /// Returns the attached protocol error code, when present.
    #[must_use]
    pub fn protocol_code(&self) -> Option<i64> {
        self.codes().1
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

fn append_source(
    source: Box<dyn Error + Send + Sync>,
    extra: Box<dyn Error + Send + Sync>,
) -> Box<dyn Error + Send + Sync> {
    match source.downcast::<Refused>() {
        Ok(mut refused) => {
            refused.source = Some(match refused.source.take() {
                Some(tail) => append_source(tail, extra),
                None => extra,
            });
            Box::new(*refused)
        }
        Err(source) => match source.downcast::<RefusalDiagnostic>() {
            Ok(mut wrapper) => {
                wrapper.cause = Some(match wrapper.cause.take() {
                    Some(tail) => append_source(tail, extra),
                    None => extra,
                });
                Box::new(*wrapper)
            }
            Err(_) => extra,
        },
    }
}

pub(crate) fn clone_refused(error: &Refused) -> Refused {
    Refused {
        code: error.code,
        message: error.message.clone(),
        source: error.source.as_deref().and_then(|source| {
            clone_refused_source(source as &(dyn Error + Send + Sync + 'static))
        }),
        prompt_dispatched: error.prompt_dispatched,
    }
}

fn clone_refused_source(
    source: &(dyn Error + Send + Sync + 'static),
) -> Option<Box<dyn Error + Send + Sync>> {
    if let Some(wrapper) = source.downcast_ref::<RefusalDiagnostic>() {
        return Some(Box::new(RefusalDiagnostic {
            context: wrapper.context,
            exit_code: wrapper.exit_code,
            protocol_code: wrapper.protocol_code,
            cause: wrapper.cause.as_deref().and_then(|cause| {
                clone_refused_source(cause as &(dyn Error + Send + Sync + 'static))
            }),
        }));
    }
    if let Some(refused) = source.downcast_ref::<Refused>() {
        return Some(Box::new(clone_refused(refused)));
    }
    None
}

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

/// Maximum characters kept from an upstream error summary.
const MAX_UPSTREAM_DETAIL_CHARS: usize = 160;
/// Maximum characters inspected before tokenizing an upstream error summary.
const MAX_UPSTREAM_RAW_CHARS: usize = 1024;

/// Classifies a bounded upstream error summary into an actionable refusal code.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
pub(crate) fn classify_upstream_refusal(raw: &str) -> Option<Refusal> {
    let bounded: String = raw.chars().take(MAX_UPSTREAM_RAW_CHARS).collect();
    let lower = bounded.to_ascii_lowercase();
    let contains_any = |markers: &[&str]| markers.iter().any(|marker| lower.contains(marker));
    if contains_any(&[
        "context_length_exceeded",
        "context window",
        "context length",
        "context_window_exceeded",
        "context overflow",
        "maximum context",
        "too many tokens",
        "prompt is too long",
        "input is too long",
        "input length exceeds",
    ]) {
        return Some(Refusal::ContextOverflow);
    }
    if contains_any(&[
        "insufficient_quota",
        "quota exceeded",
        "quota exhausted",
        "exceeded your current quota",
        "usage limit",
        "spend limit",
        "billing hard limit",
        "credit balance",
        "budget exceeded",
        "session budget",
    ]) {
        return Some(Refusal::QuotaExceeded);
    }
    let status_429 = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|token| token == "429");
    if contains_any(&["rate limit", "rate_limit", "ratelimit", "too many requests"]) || status_429 {
        return Some(Refusal::RateLimited);
    }
    if contains_any(&[
        "model_not_found",
        "model not found",
        "model does not exist",
        "unknown model",
        "no such model",
        "invalid model",
        "model is not available",
        "model unavailable",
    ]) {
        return Some(Refusal::ModelNotFound);
    }
    None
}

fn is_format_char(ch: char) -> bool {
    crate::catalog::is_unicode_format(ch)
}

fn upstream_key_is_sensitive(key: &str) -> bool {
    let compact: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    matches!(
        compact.as_str(),
        "token"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "secret"
            | "clientsecret"
            | "key"
            | "apikey"
            | "xapikey"
            | "password"
            | "passwd"
            | "auth"
            | "authorization"
            | "credential"
            | "credentials"
            | "cookie"
            | "session"
            | "bearer"
            | "privatekey"
            | "user"
            | "username"
            | "email"
            | "account"
            | "accountid"
            | "path"
            | "file"
            | "home"
    ) || compact.ends_with("token")
        || compact.ends_with("secret")
        || compact.ends_with("password")
        || compact.ends_with("apikey")
}

fn is_boundary_trim_char(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\''
            | '`'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '<'
            | '>'
            | ','
            | ';'
            | ':'
            | '.'
            | '!'
            | '?'
            | '*'
            | '_'
            | '~'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201c}'
            | '\u{201d}'
    )
}

fn trim_token_boundary_punctuation(token: &str) -> &str {
    token.trim_matches(is_boundary_trim_char)
}

fn upstream_key_has_trailing_separator(token: &str) -> bool {
    let trimmed =
        token.trim_matches(|ch: char| is_boundary_trim_char(ch) && !matches!(ch, ':' | '='));
    let Some(key) = trimmed
        .strip_suffix(':')
        .or_else(|| trimmed.strip_suffix('='))
    else {
        return false;
    };
    let key = key.trim_matches(is_boundary_trim_char);
    !key.is_empty() && upstream_key_is_sensitive(key)
}

fn upstream_token_is_bare_sensitive_key(token: &str) -> bool {
    let key = trim_token_boundary_punctuation(token);
    !key.is_empty() && upstream_key_is_sensitive(key)
}

fn auth_scheme_label(token: &str) -> Option<&'static str> {
    let trimmed = trim_token_boundary_punctuation(token);
    if trimmed.eq_ignore_ascii_case("bearer") {
        Some("Bearer")
    } else if trimmed.eq_ignore_ascii_case("basic") {
        Some("Basic")
    } else {
        None
    }
}

fn is_auth_scheme(token: &str) -> bool {
    auth_scheme_label(token).is_some()
}

fn token_ends_with_auth_scheme(token: &str) -> bool {
    let trimmed = trim_token_boundary_punctuation(token).to_ascii_lowercase();
    const SUFFIXES: [&str; 20] = [
        "=bearer",
        ":bearer",
        "=basic",
        ":basic",
        "=\"bearer",
        ":\"bearer",
        "='bearer",
        ":'bearer",
        "=`bearer",
        ":`bearer",
        "=\u{201c}bearer",
        ":\u{201c}bearer",
        "=\u{2018}bearer",
        ":\u{2018}bearer",
        "=\"basic",
        ":\"basic",
        "='basic",
        ":'basic",
        "=`basic",
        ":`basic",
    ];
    SUFFIXES.iter().any(|suffix| trimmed.ends_with(*suffix))
        || [
            "=\u{201c}basic",
            ":\u{201c}basic",
            "=\u{2018}basic",
            ":\u{2018}basic",
        ]
        .iter()
        .any(|suffix| trimmed.ends_with(*suffix))
}

fn closing_quote(quote: char) -> char {
    match quote {
        '\u{201c}' => '\u{201d}',
        '\u{2018}' => '\u{2019}',
        other => other,
    }
}

fn unclosed_auth_scheme_quote(token: &str) -> Option<char> {
    if let Some(quote) = opens_unclosed_quote(token) {
        return Some(quote);
    }
    if !token_ends_with_auth_scheme(token) {
        return None;
    }
    let trimmed = trim_token_boundary_punctuation(token);
    let lower = trimmed.to_ascii_lowercase();
    let scheme_len = if lower.ends_with("bearer") {
        "bearer".len()
    } else if lower.ends_with("basic") {
        "basic".len()
    } else {
        return None;
    };
    let quote = trimmed[..trimmed.len() - scheme_len].chars().next_back()?;
    matches!(quote, '"' | '\'' | '`' | '\u{201c}' | '\u{2018}').then(|| closing_quote(quote))
}

fn opens_unclosed_quote(token: &str) -> Option<char> {
    let mut chars = token.chars();
    let first = chars.next()?;
    if matches!(first, '"' | '\'' | '`' | '\u{201c}' | '\u{2018}') {
        let close = closing_quote(first);
        if !chars.as_str().contains(close) {
            return Some(close);
        }
    }
    None
}

fn is_windows_drive_path(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn upstream_token_is_sensitive(token: &str) -> bool {
    let token = trim_token_boundary_punctuation(token);
    let lower = token.to_ascii_lowercase();
    if let Some((_scheme, rest)) = token.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return true;
        }
        if let Some((_, query)) = rest.split_once('?') {
            for pair in query.split('&') {
                if let Some((key, value)) = pair.split_once('=')
                    && !value.is_empty()
                    && upstream_key_is_sensitive(key)
                {
                    return true;
                }
            }
        }
        return false;
    }
    if token.starts_with('/')
        && [
            "/users/",
            "/home/",
            "/root/",
            "/private/",
            "/var/",
            "/etc/",
            "/tmp/",
            "/opt/",
            "/library/",
            "/applications/",
            "/volumes/",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    if token.starts_with("~/")
        || token.starts_with("~\\")
        || is_windows_drive_path(token)
        || token.starts_with("\\\\")
        || lower.contains("/users/")
        || lower.contains("/home/")
        || lower.contains("/private/")
        || lower.contains("\\users\\")
    {
        return true;
    }
    if let Some((local, domain)) = token.split_once('@')
        && !local.is_empty()
        && domain.contains('.')
        && !token.contains('/')
    {
        return true;
    }
    for separator in ['=', ':'] {
        if let Some((key, value)) = token.split_once(separator)
            && !value.is_empty()
            && upstream_key_is_sensitive(key)
        {
            return true;
        }
    }
    if [
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "akia",
        "asia",
        "aiza",
        "xoxb-",
        "xoxp-",
        "eyj",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    if lower.contains("sk-") || lower.contains("ghp_") || lower.contains("github_pat_") {
        return true;
    }
    let len = token.len();
    if len >= 32
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=' | '_' | '-'))
    {
        let hexish = token.chars().all(|ch| ch.is_ascii_hexdigit());
        let has_base64_punctuation =
            token.contains('=') || token.contains('+') || token.contains('/');
        let has_digit = token.chars().any(|ch| ch.is_ascii_digit());
        let has_alpha = token.chars().any(|ch| ch.is_ascii_alphabetic());
        if hexish
            || has_base64_punctuation
            || (has_digit && has_alpha && len >= 40 && !token.contains('-'))
        {
            return true;
        }
    }
    false
}

fn is_compact_delimiter(ch: char) -> bool {
    matches!(ch, ',' | '{' | '}' | '[' | ']' | ';' | '&')
}

fn compact_token_is_sensitive(token: &str) -> bool {
    if !token.contains(is_compact_delimiter) {
        return false;
    }
    token
        .split(is_compact_delimiter)
        .filter(|sub| !sub.is_empty())
        .any(|sub| {
            upstream_token_is_sensitive(sub)
                || upstream_token_is_bare_sensitive_key(sub)
                || token_ends_with_auth_scheme(sub)
                || auth_scheme_label(sub).is_some()
        })
}

enum SchemeRedaction {
    NextToken,
    Quote(char),
}

fn scheme_redaction(token: &str) -> Option<SchemeRedaction> {
    if token_ends_with_auth_scheme(token) {
        return Some(match unclosed_auth_scheme_quote(token) {
            Some(quote) => SchemeRedaction::Quote(quote),
            None => SchemeRedaction::NextToken,
        });
    }
    if auth_scheme_label(token).is_some() {
        return Some(match opens_unclosed_quote(token) {
            Some(quote) => SchemeRedaction::Quote(quote),
            None => SchemeRedaction::NextToken,
        });
    }
    if token.contains(is_compact_delimiter) {
        let last = token
            .split(is_compact_delimiter)
            .rfind(|sub| !sub.is_empty())?;
        if token_ends_with_auth_scheme(last) {
            return Some(match unclosed_auth_scheme_quote(last) {
                Some(quote) => SchemeRedaction::Quote(quote),
                None => SchemeRedaction::NextToken,
            });
        }
        if auth_scheme_label(last).is_some() {
            return Some(match opens_unclosed_quote(last) {
                Some(quote) => SchemeRedaction::Quote(quote),
                None => SchemeRedaction::NextToken,
            });
        }
    }
    None
}

fn apply_scheme_redaction(
    tail: Option<SchemeRedaction>,
    redact_next: &mut bool,
    redact_quote: &mut Option<char>,
) {
    match tail {
        Some(SchemeRedaction::NextToken) => *redact_next = true,
        Some(SchemeRedaction::Quote(quote)) => *redact_quote = Some(quote),
        None => {}
    }
}

/// Returns a bounded, secret-free upstream error summary, or `None` when no
/// safe detail remains.
#[doc(hidden)]
pub fn sanitize_untrusted_detail(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_UPSTREAM_RAW_CHARS));
    for ch in raw.chars().take(MAX_UPSTREAM_RAW_CHARS) {
        if ch.is_control() || is_format_char(ch) {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let mut parts = Vec::new();
    let mut tokens = cleaned.split_whitespace().peekable();
    let mut redact_next = false;
    let mut redact_quote = None;
    let mut redacted_only = true;
    while let Some(token) = tokens.next() {
        if let Some(quote) = redact_quote {
            parts.push("[redacted]".to_owned());
            if token.contains(quote) {
                redact_quote = None;
            }
            continue;
        }
        if redact_next {
            if let Some(label) = auth_scheme_label(token) {
                parts.push(label.to_owned());
                if let Some(quote) = unclosed_auth_scheme_quote(token) {
                    redact_next = false;
                    redact_quote = Some(quote);
                }
                continue;
            }
            parts.push("[redacted]".to_owned());
            redact_next = false;
            redact_quote = opens_unclosed_quote(token);
            continue;
        }
        if let Some(label) = auth_scheme_label(token) {
            parts.push(label.to_owned());
            if let Some(quote) = unclosed_auth_scheme_quote(token) {
                redact_quote = Some(quote);
            } else {
                redact_next = true;
            }
            continue;
        }
        let trailing_separator = upstream_key_has_trailing_separator(token);
        let standalone_separator = !trailing_separator
            && upstream_token_is_bare_sensitive_key(token)
            && matches!(tokens.peek().copied(), Some(":") | Some("="));
        if trailing_separator || standalone_separator {
            parts.push("[redacted]".to_owned());
            if standalone_separator && let Some(separator) = tokens.next() {
                parts.push(separator.to_owned());
            }
            if matches!(tokens.peek().copied(), Some(next) if is_auth_scheme(next))
                && let Some(next) = tokens.next()
                && let Some(label) = auth_scheme_label(next)
            {
                parts.push(label.to_owned());
                if let Some(quote) = unclosed_auth_scheme_quote(next) {
                    redact_quote = Some(quote);
                    continue;
                }
            }
            redact_next = true;
            continue;
        }
        if upstream_token_is_sensitive(token) || compact_token_is_sensitive(token) {
            parts.push("[redacted]".to_owned());
            apply_scheme_redaction(scheme_redaction(token), &mut redact_next, &mut redact_quote);
        } else {
            if upstream_token_is_bare_sensitive_key(token) {
                redact_next = true;
            }
            apply_scheme_redaction(scheme_redaction(token), &mut redact_next, &mut redact_quote);
            redacted_only = false;
            parts.push(token.to_owned());
        }
    }
    if redacted_only {
        return None;
    }
    let joined = parts.join(" ");
    let bounded: String = joined.chars().take(MAX_UPSTREAM_DETAIL_CHARS).collect();
    let trimmed = bounded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Returns a bounded, secret-free upstream error summary, or `None` when no
/// safe detail remains.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
pub(crate) fn sanitize_upstream_detail(raw: &str) -> Option<String> {
    sanitize_untrusted_detail(raw)
}

/// Builds a refusal for an actionable upstream failure with a bounded,
/// secret-free summary; unclassified failures keep only the static prefix.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
pub(crate) fn upstream_refusal(fallback: Refusal, prefix: &str, raw: &str) -> Refused {
    let code = classify_upstream_refusal(raw).unwrap_or(fallback);
    upstream_refusal_for(code, fallback, prefix, raw)
}

/// Builds a refusal for an explicitly classified upstream failure.
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc",
    test
))]
pub(crate) fn upstream_refusal_for(
    code: Refusal,
    fallback: Refusal,
    prefix: &str,
    raw: &str,
) -> Refused {
    let code = if code == fallback {
        classify_upstream_refusal(raw).unwrap_or(fallback)
    } else {
        code
    };
    if code == fallback {
        return Refused::new(fallback, prefix);
    }
    let message = match sanitize_upstream_detail(raw) {
        Some(detail) => format!("{prefix}: {detail}"),
        None => prefix.to_owned(),
    };
    Refused::new(code, message)
}

impl Error for Refused {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_builders_keep_codes_across_default_stage() {
        let coded = Refused::from(Refusal::ProtocolError)
            .with_protocol_code(-32000)
            .with_exit_code(9);
        assert_eq!(coded.stage(), None);
        let staged = coded.with_default_stage(FailureStage::Initialize);
        assert_eq!(staged.stage(), Some(FailureStage::Initialize));
        assert_eq!(staged.protocol_code(), Some(-32000));
        assert_eq!(staged.exit_code(), Some(9));
        let replacement = Refused::from(Refusal::HostAuthUnavailable)
            .with_stage(FailureStage::AuthCheck)
            .with_observed_codes(&staged);
        assert_eq!(replacement.code, Refusal::HostAuthUnavailable);
        assert_eq!(replacement.stage(), Some(FailureStage::AuthCheck));
        assert_eq!(replacement.protocol_code(), Some(-32000));
        assert_eq!(replacement.exit_code(), Some(9));
    }

    #[test]
    fn upstream_classification_maps_actionable_failures() {
        assert_eq!(
            classify_upstream_refusal("429 Too Many Requests: rate limit exceeded"),
            Some(Refusal::RateLimited)
        );
        assert_eq!(
            classify_upstream_refusal("insufficient_quota: billing limit reached"),
            Some(Refusal::QuotaExceeded)
        );
        assert_eq!(
            classify_upstream_refusal("model_not_found for gpt-9"),
            Some(Refusal::ModelNotFound)
        );
        assert_eq!(
            classify_upstream_refusal("maximum context length exceeded"),
            Some(Refusal::ContextOverflow)
        );
        assert_eq!(classify_upstream_refusal("peer returned an error"), None);
    }

    #[test]
    fn upstream_classification_matches_429_only_at_token_boundaries() {
        for raw in [
            "429 Too Many Requests",
            "HTTP 429",
            "status=429",
            "429: slow down",
        ] {
            assert_eq!(
                classify_upstream_refusal(raw),
                Some(Refusal::RateLimited),
                "{raw}"
            );
        }
        for raw in ["request 4290 failed", "read 1429 bytes", "error code 4291"] {
            assert_eq!(classify_upstream_refusal(raw), None, "{raw}");
        }
    }

    #[test]
    fn upstream_summary_sanitizes_secrets_tokens_and_host_paths() {
        let refusal = upstream_refusal(
            Refusal::ProtocolError,
            "upstream failed",
            concat!(
                "429 Too Many Requests for API_KEY=sk-live-secret-token user=alice",
                "@",
                "example.invalid path=/Users/alice/private/key.json Bearer abc123"
            ),
        );
        assert_eq!(refusal.code, Refusal::RateLimited);
        assert_eq!(
            refusal.message,
            "upstream failed: 429 Too Many Requests for [redacted] [redacted] [redacted] Bearer [redacted]"
        );
        assert!(!refusal.prompt_dispatched);
    }

    #[test]
    fn upstream_summary_redacts_arbitrary_windows_drive_paths() {
        for path in [r"D:\a\agents-hub\secret.txt", "E:/Users/alice/config"] {
            assert!(upstream_token_is_sensitive(path), "{path}");
            let sanitized = sanitize_upstream_detail(&format!("failed reading {path}"));
            assert_eq!(
                sanitized.as_deref(),
                Some("failed reading [redacted]"),
                "{path}"
            );
        }
        // `key:value` is sensitive from the existing `key` heuristic, not drive-path detection.
        assert!(upstream_token_is_sensitive("key:value"));
        for not_drive in ["key:value", "https://example.com"] {
            assert!(!is_windows_drive_path(not_drive), "{not_drive}");
        }
        assert!(!upstream_token_is_sensitive("https://example.com"));
    }

    #[test]
    fn upstream_summary_redacts_quoted_and_bracketed_secrets() {
        let raw = concat!(
            "429 Too Many Requests: \"xoxb",
            "-demo-token\" (AKIADEMOEXAMPLEKEY) [ghp_demo-token], ",
            "\"eyJhbGciOiJIUzI1NiJ9.demo.sig\" ",
            "\"sk-demo-token\" (retry later)"
        );
        let refusal = upstream_refusal(Refusal::ProtocolError, "upstream failed", raw);
        assert_eq!(refusal.code, Refusal::RateLimited);
        assert_eq!(
            refusal.message,
            "upstream failed: 429 Too Many Requests: [redacted] [redacted] [redacted] [redacted] [redacted] (retry later)"
        );
    }

    #[test]
    fn upstream_summary_redacts_cross_whitespace_key_values() {
        assert_eq!(
            sanitize_upstream_detail("failed token: hunter2 \"api_key\": hunter3"),
            Some("failed [redacted] [redacted] [redacted] [redacted]".to_owned())
        );
        let raw = concat!(
            "429 Too Many Requests: token: hunter2 \"api_key\": hunter3 ",
            "secret = hunter4 authorization: Bearer hunter5 (retry later)"
        );
        let refusal = upstream_refusal(Refusal::ProtocolError, "upstream failed", raw);
        assert_eq!(refusal.code, Refusal::RateLimited);
        assert_eq!(
            refusal.message,
            concat!(
                "upstream failed: 429 Too Many Requests: ",
                "[redacted] [redacted] [redacted] [redacted] [redacted] = ",
                "[redacted] [redacted] Bearer [redacted] (retry later)"
            )
        );
    }

    #[test]
    fn upstream_summary_redacts_whitespace_separated_sensitive_key_values() {
        assert_eq!(
            sanitize_upstream_detail("failed x-api-key abc123"),
            Some("failed x-api-key [redacted]".to_owned())
        );
        assert_eq!(
            sanitize_upstream_detail("failed token hunter2"),
            Some("failed token [redacted]".to_owned())
        );
        assert_eq!(
            sanitize_upstream_detail("missing api key abc123"),
            Some("missing api key [redacted]".to_owned())
        );
        let refusal = upstream_refusal(
            Refusal::ProtocolError,
            "upstream failed",
            "429 Too Many Requests: x-api-key abc123 token hunter2 missing api key abc123",
        );
        assert_eq!(refusal.code, Refusal::RateLimited);
        assert_eq!(
            refusal.message,
            concat!(
                "upstream failed: 429 Too Many Requests: ",
                "x-api-key [redacted] token [redacted] missing api key [redacted]"
            )
        );
        assert_eq!(
            sanitize_upstream_detail("the token expired"),
            Some("the token [redacted]".to_owned())
        );
    }

    #[test]
    fn upstream_summary_redacts_quoted_auth_schemes() {
        let cases = [
            (
                "429 Too Many Requests: header \"Bearer opaqueTok123456\"",
                "429 Too Many Requests: header Bearer [redacted]",
            ),
            (
                "429 Too Many Requests: Authorization: \"Bearer opaqueTok123456\"",
                "429 Too Many Requests: [redacted] Bearer [redacted]",
            ),
            (
                "429 Too Many Requests: header 'Basic opaqueTok123456'",
                "429 Too Many Requests: header Basic [redacted]",
            ),
            (
                "429 Too Many Requests: Authorization:\"Bearer opaqueTok123456\"",
                "429 Too Many Requests: [redacted] [redacted]",
            ),
            (
                "429 Too Many Requests: api_key=\"Bearer opaqueTok123456\"",
                "429 Too Many Requests: [redacted] [redacted]",
            ),
        ];
        for (raw, expected) in cases {
            let refusal = upstream_refusal(Refusal::ProtocolError, "upstream failed", raw);
            assert_eq!(refusal.code, Refusal::RateLimited);
            assert_eq!(refusal.message, format!("upstream failed: {expected}"));
        }
    }

    #[test]
    fn upstream_summary_redacts_multi_word_quoted_values() {
        let refusal = upstream_refusal(
            Refusal::ProtocolError,
            "upstream failed",
            "429 Too Many Requests: password: \"alpha bravo\" (retry later)",
        );
        assert_eq!(refusal.code, Refusal::RateLimited);
        assert_eq!(
            refusal.message,
            concat!(
                "upstream failed: 429 Too Many Requests: ",
                "[redacted] [redacted] [redacted] (retry later)"
            )
        );
        assert_eq!(
            sanitize_upstream_detail("failed password: \"alpha bravo\""),
            Some("failed [redacted] [redacted] [redacted]".to_owned())
        );
        assert_eq!(
            sanitize_upstream_detail("failed password: 'alpha bravo' done"),
            Some("failed [redacted] [redacted] [redacted] done".to_owned())
        );
    }

    #[test]
    fn upstream_summary_redacts_mixed_quote_auth_scheme_tail() {
        let cases = [
            (
                "429 Too Many Requests: password: \"Bearer alpha bravo\"",
                "429 Too Many Requests: [redacted] Bearer [redacted] [redacted]",
            ),
            (
                "429 Too Many Requests: header \"Bearer alpha bravo\" (retry later)",
                "429 Too Many Requests: header Bearer [redacted] [redacted] (retry later)",
            ),
            (
                "429 Too Many Requests: Authorization:\"Bearer alpha bravo\" done",
                "429 Too Many Requests: [redacted] [redacted] [redacted] done",
            ),
        ];
        for (raw, expected) in cases {
            let refusal = upstream_refusal(Refusal::ProtocolError, "upstream failed", raw);
            assert_eq!(refusal.code, Refusal::RateLimited);
            assert_eq!(refusal.message, format!("upstream failed: {expected}"));
        }
    }

    #[test]
    fn upstream_summary_redacts_markdown_wrapped_secrets() {
        assert_eq!(
            sanitize_upstream_detail(concat!("failed *AKIADEMOEXAMPLEKEY* *xoxb", "-demo-token*")),
            Some("failed [redacted] [redacted]".to_owned())
        );
        let raw = concat!(
            "429 Too Many Requests: *AKIADEMOEXAMPLEKEY* *xoxb",
            "-demo-token* **sk-demo-token** `ghp_demo-token` (retry later)"
        );
        let refusal = upstream_refusal(Refusal::ProtocolError, "upstream failed", raw);
        assert_eq!(refusal.code, Refusal::RateLimited);
        assert_eq!(
            refusal.message,
            concat!(
                "upstream failed: 429 Too Many Requests: ",
                "[redacted] [redacted] [redacted] [redacted] (retry later)"
            )
        );
    }

    #[test]
    fn upstream_summary_bounds_length_and_keeps_generic_errors_static() {
        let raw = format!("model not found: {}", "detail ".repeat(80));
        let refusal = upstream_refusal(Refusal::ProtocolError, "upstream failed", &raw);
        assert_eq!(refusal.code, Refusal::ModelNotFound);
        assert!(refusal.message.len() <= "upstream failed: ".len() + MAX_UPSTREAM_DETAIL_CHARS);
        let generic = upstream_refusal(
            Refusal::ProtocolError,
            "upstream failed",
            "opaque peer text",
        );
        assert_eq!(generic.code, Refusal::ProtocolError);
        assert_eq!(generic.message, "upstream failed");
    }

    #[test]
    fn upstream_summary_redacts_compact_json_and_query_secrets() {
        let raw = r#"{"code":429,"api_key":"secret-value","authorization":"Bearer abc123"}"#;
        let sanitized = sanitize_upstream_detail(raw);
        assert!(
            sanitized
                .as_deref()
                .is_none_or(|detail| !detail.contains("secret-value") && !detail.contains("abc123")),
            "compact JSON secret leaked: {sanitized:?}"
        );
        let prefixed = format!("failed {raw}");
        let sanitized = sanitize_upstream_detail(&prefixed).expect("non-sensitive prefix remains");
        assert!(!sanitized.contains("secret-value"));
        assert!(!sanitized.contains("abc123"));
        assert!(sanitized.contains("[redacted]"));
        let query =
            "https://fixture.invalid/v1?code=429;api_key=secret-value&authorization=Bearer abc123";
        assert_eq!(sanitize_upstream_detail(query), None);
    }

    #[test]
    fn upstream_summary_redacts_quoted_basic_auth_schemes() {
        for raw in [
            "Authorization:\"Basic dXNlcjpwYXNz\"",
            "Authorization:\u{201c}Basic dXNlcjpwYXNz\u{201d}",
            "api_key=\"Basic dXNlcjpwYXNz\"",
            "api_key=`Basic dXNlcjpwYXNz`",
            "proxy:\"Basic dXNlcjpwYXNz\"",
            "X-Note:'Basic dXNlcjpwYXNz'",
        ] {
            let sanitized = sanitize_upstream_detail(raw);
            assert!(
                sanitized
                    .as_deref()
                    .is_none_or(|detail| !detail.contains("dXNlcjpwYXNz")),
                "quoted Basic secret leaked for {raw}: {sanitized:?}"
            );
        }
    }

    #[test]
    fn sanitize_untrusted_detail_closes_curly_quotes_and_preserves_trailing_text() {
        let double = sanitize_untrusted_detail(
            "Authorization:\u{201c}Basic secret-token\u{201d} status 401",
        )
        .expect("trailing status must remain");
        assert!(!double.contains("secret-token"), "{double:?}");
        assert!(double.contains("status 401"), "{double:?}");

        let single = sanitize_untrusted_detail(
            "Authorization:\u{2018}Bearer secret-token\u{2019} status 403",
        )
        .expect("trailing status must remain");
        assert!(!single.contains("secret-token"), "{single:?}");
        assert!(single.contains("status 403"), "{single:?}");

        let open_double =
            sanitize_untrusted_detail("token \u{201c}secret value\u{201d} retry later")
                .expect("trailing text must remain");
        assert!(!open_double.contains("secret"), "{open_double:?}");
        assert!(!open_double.contains("value"), "{open_double:?}");
        assert!(open_double.contains("retry later"), "{open_double:?}");

        let open_single =
            sanitize_untrusted_detail("token \u{2018}secret value\u{2019} retry soon")
                .expect("trailing text must remain");
        assert!(!open_single.contains("secret"), "{open_single:?}");
        assert!(!open_single.contains("value"), "{open_single:?}");
        assert!(open_single.contains("retry soon"), "{open_single:?}");
    }

    #[test]
    fn upstream_summary_redacts_bidi_and_format_characters() {
        let raw = "failed \u{2066}opaque\u{2069} \u{061C}tail\u{00AD} \u{E0001}tag";
        let sanitized = sanitize_upstream_detail(raw).expect("detail remains");
        for ch in [
            '\u{2066}',
            '\u{2069}',
            '\u{061C}',
            '\u{00AD}',
            '\u{E0001}',
            '\u{2067}',
        ] {
            assert!(
                !sanitized.contains(ch),
                "format char {ch:?} leaked: {sanitized:?}"
            );
        }
    }

    #[test]
    fn with_cause_preserves_incoming_cause_on_non_diagnostic_source() {
        let existing =
            Refused::new(Refusal::RateLimited, "existing source").with_stage(FailureStage::Stream);
        let wrapped = Refused {
            code: Refusal::ReclaimUnverified,
            message: "close failed".to_owned(),
            source: Some(Box::new(existing)),
            prompt_dispatched: false,
        };
        let cause = Refused::new(Refusal::ProtocolError, "turn failed");
        let combined = wrapped.with_cause(cause);
        assert!(combined.has_cause());
        let mut saw_protocol = false;
        let mut saw_rate_limited = false;
        let mut cursor: Option<&(dyn std::error::Error + 'static)> = combined.source();
        while let Some(source) = cursor {
            if let Some(refused) = source.downcast_ref::<Refused>() {
                if refused.code == Refusal::ProtocolError {
                    saw_protocol = true;
                }
                if refused.code == Refusal::RateLimited {
                    saw_rate_limited = true;
                }
            }
            cursor = source.source();
        }
        assert!(saw_protocol, "incoming cause must be preserved");
        assert!(saw_rate_limited, "existing source must be preserved");
    }
}
