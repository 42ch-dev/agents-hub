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
