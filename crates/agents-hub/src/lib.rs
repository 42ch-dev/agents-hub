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
//! use agents_hub::discovery::Discovery;
//! use agents_hub::{AgentsHub, PermissionMode, SessionOptions};
//!
//! let manifest = Discovery::builtin_manifest().expect("built-in manifest parses");
//! assert!(!manifest.entries.is_empty());
//!
//! let hub = AgentsHub::new().with_cwd(std::env::temp_dir());
//! let options = SessionOptions::new(hub.cwd());
//! assert_eq!(options.permission_mode, PermissionMode::DenyAll);
//! ```

mod acp_agent;
mod adaptation;
mod capability;
pub mod catalog;
mod contracts;
pub mod discovery;
mod handles;
mod hub;
pub mod manifest;
mod refusal;
pub mod supervise;

pub use acp_agent::{AcpAgentSpec, ClientInfo, validate_mcp_server};
pub use adaptation::{
    Adaptation, AdaptationReason, AdaptationStatus, ProfileBindingAdaptation, classify,
    collapse_verdicts,
};
pub use capability::{
    Capabilities, CapabilitySupport, CapabilitySupportSet, PureReasoningSupport,
    StructuredShotSupport,
};
pub use contracts::{
    AgenticSession, Attestation, CatalogSource, Destination, Driver, DriverId, FrameSink,
    open_bounded,
    McpServer, McpTransport, ModelCatalog, ModelInfo, ModelSelection, PermissionMode, ProbeReport,
    ProviderInfo, PureReasoning, Sdk, Session, SessionBounds, SessionOptions, SessionProfile,
    SessionSeal, StopReason, StructuredShotTask, Transport, TurnFrame, TurnOutcome, TurnRequest,
    Usage, readonly_reason,
};
pub use handles::{
    FileId, RuntimeHandle, RuntimeRegistry, SessionHandle, TurnHandle, VerifiedBinding,
    VerifiedCatalogBinding, VerifiedRuntime,
};
pub use hub::{AgentsHub, canonical_cwd, same_transport};
pub use manifest::{CatalogBinding, ProfileBinding};
pub use refusal::{Refusal, Refused};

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
pub use acp::{AcpDriver, AcpSession};
#[cfg(feature = "omp-rpc")]
pub use native::drivers::omp_rpc::RpcWriteObservation;
#[cfg(feature = "dsh")]
#[doc(hidden)]
pub use native::dsh_monotonic_ns;
#[cfg(feature = "claude")]
pub use native::{ClaudeDriver, ClaudeSession};
#[cfg(feature = "codex")]
pub use native::{CodexCatalogDriver, CodexDriver, CodexSession};
#[cfg(feature = "dsh")]
pub use native::{DshApi, DshDriver, DshModelConfig, DshSession, DshTimeouts};
#[cfg(feature = "omp-rpc")]
pub use native::{OmpRpcCatalogDriver, OmpRpcDriver, OmpRpcSession, OmpRpcTimeouts};
#[cfg(feature = "omp-structured-shot")]
pub use native::{OmpStructuredShotDriver, OmpStructuredShotSession};
#[cfg(feature = "pi-rpc")]
pub use native::{PiRpcDriver, PiRpcSession, PiRpcTimeouts};
