//! Kernel contracts for verified runtimes, capabilities and headless sessions.

mod capability;
mod contracts;
pub mod discovery;
mod handles;
pub mod manifest;
mod refusal;
pub mod supervise;

pub use capability::Capabilities;
pub use contracts::{
    AgenticSession, Attestation, DenyAll, Destination, Driver, DriverId, FrameSink, McpServer,
    McpTransport, OneShotTask, PermissionDecision, PermissionPolicy, PermissionPolicyCall, PermissionRequest,
    ProbeReport, PureReasoning, Sdk, Session, SessionBounds, SessionOptions, SessionSeal,
    StopReason, Transport, TurnFrame, TurnOutcome, TurnRequest, Usage,
};
pub use handles::{
    FileId, RuntimeHandle, RuntimeRegistry, SessionHandle, TurnHandle, VerifiedRuntime,
};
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
#[cfg(feature = "claude")]
pub use native::{ClaudeDriver, ClaudeSession};
#[cfg(feature = "codex")]
pub use native::{CodexDriver, CodexSession};
#[cfg(feature = "dsh")]
pub use native::{DshApi, DshDriver, DshModelConfig, DshSession, DshTimeouts};
#[cfg(feature = "dsh")]
#[doc(hidden)]
pub use native::dsh_monotonic_ns;
#[cfg(feature = "omp-rpc")]
pub use native::{OmpRpcDriver, OmpRpcSession, OmpRpcTimeouts};
#[cfg(feature = "pi-rpc")]
pub use native::{PiRpcDriver, PiRpcSession, PiRpcTimeouts};
