//! Capability-typed local harness kernel.
//!
//! `agents-hub` discovers headless agent harnesses from a declarative manifest,
//! verifies runtime executables, issues opaque runtime handles, runs bounded
//! sessions with ordered streaming frames, and proves process-tree reclaim on close.
//! Drivers are feature-gated and enabled by default through `all-drivers`: `acp`,
//! `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`. Use
//! `default-features = false` for the slim kernel-only build. The built-in manifest
//! declares 26 harness entries; opening a session requires both the matching
//! driver feature and an installed, trusted executable.
//!
//! # Example
//!
//! ```
//! use agents_hub::{AgentsHub, Discovery, PermissionMode, SessionOptions};
//!
//! let manifest = Discovery::builtin_manifest().expect("built-in manifest parses");
//! assert!(!manifest.entries.is_empty());
//!
//! let hub = AgentsHub::new().with_cwd(std::env::temp_dir());
//! let options = SessionOptions::new(hub.cwd());
//! assert_eq!(options.permission_mode, PermissionMode::DenyAll);
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate self as agents_hub;

mod acp_agent;
mod adaptation;
#[cfg(feature = "brand-assets")]
#[cfg_attr(docsrs, doc(cfg(feature = "brand-assets")))]
pub mod brand;
mod capability;
pub(crate) mod catalog;
mod contracts;
#[path = "discovery/mod.rs"]
mod discovery_impl;
mod driver_io;
mod ergonomics;
mod handles;
mod hub;
pub mod manifest;
mod refusal;
pub(crate) mod supervise;
#[cfg(feature = "tracing")]
mod trace_events;

pub use acp_agent::{AcpAgentSpec, ClientInfo, validate_mcp_server};
pub use adaptation::{
    Adaptation, AdaptationReason, AdaptationStatus, ProfileBindingAdaptation, classify,
    collapse_verdicts,
};
pub use capability::{
    Capabilities, CapabilitySupport, CapabilitySupportSet, HostAuthStatus, PureReasoningSupport,
    StructuredShotSupport,
};
pub use contracts::{
    ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalOption, ApprovalRequest, Attestation,
    CatalogReason, CatalogSource, CatalogTier, ContentBlock, Destination, Driver, DriverId,
    FrameSink, McpServer, McpTransport, ModelCatalog, ModelInfo, ModelSelection, PermissionMode,
    ProbeReport, ProviderInfo, ProviderKind, PureReasoning, SandboxPolicy, Sdk, Session,
    SessionOptions, SessionProfile, SessionSeal, StopReason, StructuredShotTask,
    TURN_STREAM_CAPACITY, ToolCallStatus, Transport, TurnFrame, TurnOutcome, TurnRequest,
    TurnStream, Usage, UsageFrame, open_bounded, readonly_reason,
};
/// Documented discovery contract; implementation details stay crate-private.
pub mod discovery {
    pub use crate::discovery_impl::{
        BatchProbe, Discovered, Discovery, DiscoveryClassification, DiscoveryOptions,
        DiscoveryReport, PathEnrichment, ProbeEnv, ProbeFailure, ProbeShell, ShellAnswer,
    };
}

pub use discovery::{
    BatchProbe, Discovered, Discovery, DiscoveryClassification, DiscoveryOptions, DiscoveryReport,
    PathEnrichment, ProbeEnv, ProbeFailure, ProbeShell, ShellAnswer,
};
pub use ergonomics::{
    DoctorEntry, DoctorOptions, DoctorReport, RuntimeStatus, RuntimeSummary,
    validate_portable_output_schema,
};
pub use handles::{
    FileId, RuntimeHandle, RuntimeRegistry, SessionHandle, TrustFailureReason, VerifiedBinding,
    VerifiedCatalogBinding, VerifiedRuntime,
};
pub use hub::{AgentsHub, canonical_cwd, same_transport};
pub use manifest::{CatalogBinding, CatalogParser, CliRecipe, ProfileBinding};
#[doc(hidden)]
pub use refusal::sanitize_untrusted_detail;
pub use refusal::{DiagnosticContext, FailureStage, RecoveryClass, Refusal, Refused};
pub use supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimProof, ReclaimReason, Survivor,
    TreeExit, enable_child_subreaper,
};

#[cfg(feature = "acp")]
mod acp;
#[cfg(any(
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
mod native;

#[cfg(feature = "acp")]
#[cfg_attr(docsrs, doc(cfg(feature = "acp")))]
pub use acp::{AcpDriver, AcpSession, AcpTimeouts};
#[cfg(feature = "claude")]
#[cfg_attr(docsrs, doc(cfg(feature = "claude")))]
pub use native::{ClaudeDriver, ClaudeSession};
#[cfg(feature = "codex")]
#[cfg_attr(docsrs, doc(cfg(feature = "codex")))]
pub use native::{CodexDriver, CodexSession};
#[cfg(feature = "dsh")]
#[cfg_attr(docsrs, doc(cfg(feature = "dsh")))]
pub use native::{DshDriver, DshSession, DshTimeouts};
#[cfg(feature = "omp-rpc")]
#[cfg_attr(docsrs, doc(cfg(feature = "omp-rpc")))]
pub use native::{OmpRpcDriver, OmpRpcSession, OmpRpcTimeouts};
#[cfg(feature = "omp-structured-shot")]
#[cfg_attr(docsrs, doc(cfg(feature = "omp-structured-shot")))]
pub use native::{OmpStructuredShotDriver, OmpStructuredShotSession};
#[cfg(feature = "pi-rpc")]
#[cfg_attr(docsrs, doc(cfg(feature = "pi-rpc")))]
pub use native::{PiRpcDriver, PiRpcSession, PiRpcTimeouts};
