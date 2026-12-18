//! Kernel contracts for verified runtimes, capabilities and headless sessions.

mod acp_agent;
mod adaptation;
mod capability;
mod contracts;
pub mod discovery;
mod handles;
mod hub;
pub mod manifest;
mod refusal;
pub mod supervise;

pub use acp_agent::{AcpAgentSpec, ClientInfo};
pub use adaptation::{Adaptation, AdaptationReason, AdaptationStatus, classify, collapse_verdicts};
pub use capability::Capabilities;
pub use contracts::{
    AgenticSession, Attestation, CatalogSource, Destination, Driver, DriverId, FrameSink,
    McpServer, McpTransport, ModelCatalog, ModelInfo, ModelSelection, OneShotTask, PermissionMode,
    ProbeReport, ProviderInfo, PureReasoning, Sdk, Session, SessionBounds, SessionOptions,
    SessionProfile, SessionSeal, StopReason, Transport, TurnFrame, TurnOutcome, TurnRequest, Usage,
    readonly_reason,
};
pub use handles::{
    FileId, RuntimeHandle, RuntimeRegistry, SessionHandle, TurnHandle, VerifiedRuntime,
};
pub use hub::{AgentsHub, canonical_cwd, same_transport};
pub use refusal::{Refusal, Refused};

#[cfg(feature = "acp")]
mod acp;
#[cfg(any(
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
))]
mod native;

#[cfg(feature = "acp")]
pub use acp::{AcpDriver, AcpSession};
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
#[cfg(feature = "pi-rpc")]
pub use native::{PiRpcDriver, PiRpcSession, PiRpcTimeouts};
