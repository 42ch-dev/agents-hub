//! Honest, driver-proven capability descriptors.

use serde::{Deserialize, Serialize};

/// What a driver can prove at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Capabilities {
    /// Text deltas can be streamed to the caller.
    pub streaming: bool,
    /// A protocol-level cancel can be requested.
    pub cancel: bool,
    /// The session reports an empty tool surface before the prompt.
    pub zero_tool_seal: bool,
    /// The session reports provider, model, API and base URL.
    pub destination_attestation: bool,
    /// The driver routes harness permission requests and enforces the permission mode.
    pub permission_policy: bool,
    /// MCP servers can be injected into the session.
    pub mcp_injection: bool,
    /// A prior session can be resumed.
    pub resume: bool,
}

impl Capabilities {
    /// The stable capability names in declaration order.
    pub const NAMES: &'static [&'static str] = &[
        "streaming",
        "cancel",
        "zero_tool_seal",
        "destination_attestation",
        "permission_policy",
        "mcp_injection",
        "resume",
    ];

    /// Returns whether every capability required by `required` is present.
    #[must_use]
    pub const fn covers(self, required: Self) -> bool {
        (!required.streaming || self.streaming)
            && (!required.cancel || self.cancel)
            && (!required.zero_tool_seal || self.zero_tool_seal)
            && (!required.destination_attestation || self.destination_attestation)
            && (!required.permission_policy || self.permission_policy)
            && (!required.mcp_injection || self.mcp_injection)
            && (!required.resume || self.resume)
    }

    /// Returns the intersection of declared and observed capabilities.
    #[must_use]
    pub const fn narrow(self, observed: Self) -> Self {
        Self {
            streaming: self.streaming && observed.streaming,
            cancel: self.cancel && observed.cancel,
            zero_tool_seal: self.zero_tool_seal && observed.zero_tool_seal,
            destination_attestation: self.destination_attestation
                && observed.destination_attestation,
            permission_policy: self.permission_policy && observed.permission_policy,
            mcp_injection: self.mcp_injection && observed.mcp_injection,
            resume: self.resume && observed.resume,
        }
    }
}
