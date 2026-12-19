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

/// What a driver can prove about one capability on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySupport {
    /// The driver implements the behavior over its runtime protocol today.
    Supported,
    /// The runtime protocol offers a surface this driver does not implement yet.
    NotImplemented,
    /// The runtime protocol cannot prove or carry the capability.
    ProtocolUnsupported,
    /// Declared by the driver but not confirmed on this host.
    Unobserved,
}

impl CapabilitySupport {
    /// Every support level in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Supported,
        Self::NotImplemented,
        Self::ProtocolUnsupported,
        Self::Unobserved,
    ];

    /// Returns the stable snake_case literal for this level.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::NotImplemented => "not_implemented",
            Self::ProtocolUnsupported => "protocol_unsupported",
            Self::Unobserved => "unobserved",
        }
    }
}

/// One support level per capability in `Capabilities::NAMES` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySupportSet {
    /// The driver implements text streaming.
    pub streaming: CapabilitySupport,
    /// The driver implements protocol-level cancellation.
    pub cancel: CapabilitySupport,
    /// The driver proves an empty tool surface.
    pub zero_tool_seal: CapabilitySupport,
    /// The driver proves provider, model, API and base URL.
    pub destination_attestation: CapabilitySupport,
    /// The driver routes permission requests and enforces the mode.
    pub permission_policy: CapabilitySupport,
    /// The driver injects MCP servers into the session.
    pub mcp_injection: CapabilitySupport,
    /// The driver resumes a prior session.
    pub resume: CapabilitySupport,
}

const fn level_from_bool(value: bool) -> CapabilitySupport {
    if value {
        CapabilitySupport::Supported
    } else {
        CapabilitySupport::NotImplemented
    }
}

const fn narrowed_level(level: CapabilitySupport, observed: bool) -> CapabilitySupport {
    if !observed && matches!(level, CapabilitySupport::Supported) {
        CapabilitySupport::Unobserved
    } else {
        level
    }
}

impl CapabilitySupportSet {
    /// Returns a set with every capability at `level`.
    #[must_use]
    pub const fn all(level: CapabilitySupport) -> Self {
        Self {
            streaming: level,
            cancel: level,
            zero_tool_seal: level,
            destination_attestation: level,
            permission_policy: level,
            mcp_injection: level,
            resume: level,
        }
    }

    /// Projects the legacy capability booleans (`true` → `Supported`, `false` → `NotImplemented`).
    #[must_use]
    pub fn from_capabilities(capabilities: Capabilities) -> Self {
        Self {
            streaming: level_from_bool(capabilities.streaming),
            cancel: level_from_bool(capabilities.cancel),
            zero_tool_seal: level_from_bool(capabilities.zero_tool_seal),
            destination_attestation: level_from_bool(capabilities.destination_attestation),
            permission_policy: level_from_bool(capabilities.permission_policy),
            mcp_injection: level_from_bool(capabilities.mcp_injection),
            resume: level_from_bool(capabilities.resume),
        }
    }

    /// Projects to conservative booleans: only `Supported` is `true`.
    #[must_use]
    pub const fn to_capabilities(self) -> Capabilities {
        Capabilities {
            streaming: matches!(self.streaming, CapabilitySupport::Supported),
            cancel: matches!(self.cancel, CapabilitySupport::Supported),
            zero_tool_seal: matches!(self.zero_tool_seal, CapabilitySupport::Supported),
            destination_attestation: matches!(
                self.destination_attestation,
                CapabilitySupport::Supported
            ),
            permission_policy: matches!(self.permission_policy, CapabilitySupport::Supported),
            mcp_injection: matches!(self.mcp_injection, CapabilitySupport::Supported),
            resume: matches!(self.resume, CapabilitySupport::Supported),
        }
    }

    /// Returns the support level for a capability name from `Capabilities::NAMES`.
    #[must_use]
    pub fn support_for(&self, name: &str) -> Option<CapabilitySupport> {
        match name {
            "streaming" => Some(self.streaming),
            "cancel" => Some(self.cancel),
            "zero_tool_seal" => Some(self.zero_tool_seal),
            "destination_attestation" => Some(self.destination_attestation),
            "permission_policy" => Some(self.permission_policy),
            "mcp_injection" => Some(self.mcp_injection),
            "resume" => Some(self.resume),
            _ => None,
        }
    }

    /// Keeps non-`Supported` levels and marks unconfirmed `Supported` levels `Unobserved`.
    #[must_use]
    pub fn narrowed(self, observed: &Capabilities) -> Self {
        Self {
            streaming: narrowed_level(self.streaming, observed.streaming),
            cancel: narrowed_level(self.cancel, observed.cancel),
            zero_tool_seal: narrowed_level(self.zero_tool_seal, observed.zero_tool_seal),
            destination_attestation: narrowed_level(
                self.destination_attestation,
                observed.destination_attestation,
            ),
            permission_policy: narrowed_level(self.permission_policy, observed.permission_policy),
            mcp_injection: narrowed_level(self.mcp_injection, observed.mcp_injection),
            resume: narrowed_level(self.resume, observed.resume),
        }
    }

    /// Returns a copy with one named capability set to `level`; unknown names leave it unchanged.
    #[must_use]
    pub fn with(&self, name: &str, level: CapabilitySupport) -> Self {
        let mut next = *self;
        match name {
            "streaming" => next.streaming = level,
            "cancel" => next.cancel = level,
            "zero_tool_seal" => next.zero_tool_seal = level,
            "destination_attestation" => next.destination_attestation = level,
            "permission_policy" => next.permission_policy = level,
            "mcp_injection" => next.mcp_injection = level,
            "resume" => next.resume = level,
            _ => {}
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_support_levels_round_trip() {
        let literals: Vec<&str> = CapabilitySupport::ALL
            .iter()
            .map(CapabilitySupport::as_str)
            .collect();
        assert_eq!(
            literals,
            [
                "supported",
                "not_implemented",
                "protocol_unsupported",
                "unobserved",
            ]
        );
        for level in CapabilitySupport::ALL {
            let json = serde_json::to_value(level).expect("serialize level");
            assert_eq!(json, serde_json::Value::String(level.as_str().to_owned()));
            assert_eq!(
                serde_json::from_value::<CapabilitySupport>(json).expect("deserialize level"),
                *level
            );
        }
    }

    #[test]
    fn capability_support_set_names_align_with_capabilities() {
        let all = CapabilitySupportSet::all(CapabilitySupport::Supported);
        assert_eq!(Capabilities::NAMES.len(), 7);
        for name in Capabilities::NAMES {
            assert_eq!(
                all.support_for(name),
                Some(CapabilitySupport::Supported),
                "{name}"
            );
        }
        assert_eq!(all.support_for("unknown"), None);
        let every = Capabilities {
            streaming: true,
            cancel: true,
            zero_tool_seal: true,
            destination_attestation: true,
            permission_policy: true,
            mcp_injection: true,
            resume: true,
        };
        assert_eq!(all.to_capabilities(), every);

        let mixed = CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            zero_tool_seal: CapabilitySupport::ProtocolUnsupported,
            destination_attestation: CapabilitySupport::ProtocolUnsupported,
            permission_policy: CapabilitySupport::Supported,
            mcp_injection: CapabilitySupport::NotImplemented,
            resume: CapabilitySupport::Unobserved,
        };
        let projected = Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            ..Capabilities::default()
        };
        assert_eq!(mixed.to_capabilities(), projected);
        let round_trip = CapabilitySupportSet::from_capabilities(mixed.to_capabilities());
        for name in Capabilities::NAMES {
            let expected = if mixed.support_for(name) == Some(CapabilitySupport::Supported) {
                CapabilitySupport::Supported
            } else {
                CapabilitySupport::NotImplemented
            };
            assert_eq!(round_trip.support_for(name), Some(expected), "{name}");
        }
    }

    #[test]
    fn capability_support_narrows_unconfirmed_and_records_refusal() {
        let base = CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            zero_tool_seal: CapabilitySupport::ProtocolUnsupported,
            destination_attestation: CapabilitySupport::ProtocolUnsupported,
            permission_policy: CapabilitySupport::Supported,
            mcp_injection: CapabilitySupport::NotImplemented,
            resume: CapabilitySupport::Unobserved,
        };
        let observed = Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        };
        let narrowed = base.narrowed(&observed);
        assert_eq!(narrowed.streaming, CapabilitySupport::Supported);
        assert_eq!(narrowed.cancel, CapabilitySupport::Supported);
        assert_eq!(narrowed.permission_policy, CapabilitySupport::Unobserved);
        assert_eq!(
            narrowed.zero_tool_seal,
            CapabilitySupport::ProtocolUnsupported
        );
        assert_eq!(narrowed.mcp_injection, CapabilitySupport::NotImplemented);
        assert_eq!(narrowed.resume, CapabilitySupport::Unobserved);
        let projected = narrowed.to_capabilities();
        assert!(projected.streaming && projected.cancel);
        assert!(!projected.permission_policy);

        let refused = base.with("cancel", CapabilitySupport::ProtocolUnsupported);
        assert_eq!(refused.cancel, CapabilitySupport::ProtocolUnsupported);
        assert_eq!(refused.streaming, CapabilitySupport::Supported);
        assert!(!refused.to_capabilities().cancel);
    }

    #[cfg(feature = "all-drivers")]
    #[test]
    fn capability_support_matrix_matches_builtin_drivers() {
        use crate::{
            AcpDriver, ClaudeDriver, CodexDriver, Driver, DshDriver, OmpRpcDriver, PiRpcDriver,
        };
        let s = CapabilitySupport::Supported;
        let n = CapabilitySupport::NotImplemented;
        let p = CapabilitySupport::ProtocolUnsupported;
        let row = |streaming,
                   cancel,
                   zero_tool_seal,
                   destination_attestation,
                   permission_policy,
                   mcp_injection,
                   resume| CapabilitySupportSet {
            streaming,
            cancel,
            zero_tool_seal,
            destination_attestation,
            permission_policy,
            mcp_injection,
            resume,
        };
        let acp = AcpDriver::new();
        let claude = ClaudeDriver;
        let codex = CodexDriver;
        let dsh = DshDriver::default();
        let omp = OmpRpcDriver::new();
        let pi = PiRpcDriver::default();
        let acp_declared = Capabilities {
            streaming: true,
            cancel: true,
            zero_tool_seal: false,
            destination_attestation: false,
            permission_policy: true,
            mcp_injection: false,
            resume: false,
        };
        let codex_declared = Capabilities {
            streaming: true,
            cancel: true,
            zero_tool_seal: false,
            destination_attestation: false,
            permission_policy: true,
            mcp_injection: false,
            resume: false,
        };
        let claude_declared = Capabilities {
            streaming: true,
            cancel: true,
            zero_tool_seal: false,
            destination_attestation: false,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        };
        let dsh_declared = claude_declared;
        let cases: [(&str, CapabilitySupportSet, Capabilities, &dyn Driver); 6] = [
            ("acp", row(s, s, p, p, s, s, s), acp_declared, &acp),
            ("claude", row(s, s, p, p, n, s, s), claude_declared, &claude),
            ("codex", row(s, s, p, p, s, s, s), codex_declared, &codex),
            ("dsh", row(s, s, p, p, n, p, s), dsh_declared, &dsh),
            (
                "omp-rpc",
                row(s, s, s, s, n, n, n),
                row(s, s, s, s, n, n, n).to_capabilities(),
                &omp,
            ),
            (
                "pi-rpc",
                row(s, s, p, p, p, p, p),
                row(s, s, p, p, p, p, p).to_capabilities(),
                &pi,
            ),
        ];
        for (name, expected, declared, driver) in cases {
            assert_eq!(driver.support(), expected, "{name} support()");
            assert_eq!(driver.declared(), declared, "{name} declared()");
            for capability in Capabilities::NAMES {
                assert_eq!(
                    driver.support().support_for(capability),
                    Some(expected.support_for(capability).expect("known name")),
                    "{name}.{capability}"
                );
            }
        }
    }
}
