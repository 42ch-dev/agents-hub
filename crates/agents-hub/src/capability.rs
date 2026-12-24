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
        "permission_policy",
        "mcp_injection",
        "resume",
    ];

    /// Returns whether every capability required by `required` is present.
    #[must_use]
    pub const fn covers(self, required: Self) -> bool {
        (!required.streaming || self.streaming)
            && (!required.cancel || self.cancel)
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
            permission_policy: self.permission_policy && observed.permission_policy,
            mcp_injection: self.mcp_injection && observed.mcp_injection,
            resume: self.resume && observed.resume,
        }
    }
}

/// What a driver can prove about one capability on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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

/// Host authentication readiness observed for a runtime binding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HostAuthStatus {
    /// No host authentication evidence has been observed.
    #[default]
    Unobserved,
    /// The host authentication path is ready.
    Ready,
    /// Host authentication was observed and is unavailable.
    Unavailable,
}

impl HostAuthStatus {
    /// Every host authentication status in declaration order.
    pub const ALL: &'static [Self] = &[Self::Unobserved, Self::Ready, Self::Unavailable];

    /// Returns the stable snake_case literal for this status.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Unobserved => "unobserved",
            Self::Ready => "ready",
            Self::Unavailable => "unavailable",
        }
    }
}

/// PureReasoning-scoped support levels for the demoted seal and attestation capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PureReasoningSupport {
    /// The session reports an empty tool surface before the prompt.
    pub zero_tool_seal: CapabilitySupport,
    /// The session reports provider, model, API and base URL.
    pub destination_attestation: CapabilitySupport,
}

impl PureReasoningSupport {
    /// Creates explicit PureReasoning support levels.
    #[must_use]
    pub const fn new(
        zero_tool_seal: CapabilitySupport,
        destination_attestation: CapabilitySupport,
    ) -> Self {
        Self {
            zero_tool_seal,
            destination_attestation,
        }
    }

    /// Returns a set with both levels set to `level`.
    #[must_use]
    pub const fn all(level: CapabilitySupport) -> Self {
        Self {
            zero_tool_seal: level,
            destination_attestation: level,
        }
    }

    /// Returns true when both PureReasoning support levels are `Supported`.
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        matches!(self.zero_tool_seal, CapabilitySupport::Supported)
            && matches!(self.destination_attestation, CapabilitySupport::Supported)
    }
}

/// StructuredShot-scoped support for schema-constrained output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StructuredShotSupport {
    /// The session returns a response matching the requested JSON Schema.
    pub output_schema: CapabilitySupport,
}

impl StructuredShotSupport {
    /// Creates an explicit structured-output support level.
    #[must_use]
    pub const fn new(output_schema: CapabilitySupport) -> Self {
        Self { output_schema }
    }

    /// Returns a support set with the output schema level set to `level`.
    #[must_use]
    pub const fn all(level: CapabilitySupport) -> Self {
        Self {
            output_schema: level,
        }
    }

    /// Returns true when structured output is `Supported`.
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        matches!(self.output_schema, CapabilitySupport::Supported)
    }
}

/// One support level per capability in `Capabilities::NAMES` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySupportSet {
    /// The driver implements text streaming.
    pub streaming: CapabilitySupport,
    /// The driver implements protocol-level cancellation.
    pub cancel: CapabilitySupport,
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
    fn pure_reasoning_support_checks_both_levels_and_serializes_snake_case() {
        let supported = PureReasoningSupport::all(CapabilitySupport::Supported);
        assert!(supported.is_supported());
        assert!(!PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported).is_supported());
        assert!(
            !PureReasoningSupport {
                zero_tool_seal: CapabilitySupport::Supported,
                destination_attestation: CapabilitySupport::ProtocolUnsupported,
            }
            .is_supported()
        );
        let encoded = serde_json::to_value(supported).expect("serialize pure reasoning support");
        assert_eq!(
            encoded,
            serde_json::json!({
                "zero_tool_seal": "supported",
                "destination_attestation": "supported",
            })
        );
        assert_eq!(
            serde_json::from_value::<PureReasoningSupport>(encoded)
                .expect("deserialize pure reasoning support"),
            supported
        );
    }

    #[test]
    fn structured_shot_support_serializes_its_only_field() {
        let supported = StructuredShotSupport::all(CapabilitySupport::Supported);
        assert!(supported.is_supported());
        assert!(!StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported).is_supported());
        let encoded = serde_json::to_value(supported).expect("serialize structured shot support");
        assert_eq!(encoded, serde_json::json!({ "output_schema": "supported" }));
        assert_eq!(
            serde_json::from_value::<StructuredShotSupport>(encoded)
                .expect("deserialize structured shot support"),
            supported
        );
    }

    #[test]
    fn capability_support_set_names_align_with_capabilities() {
        let all = CapabilitySupportSet::all(CapabilitySupport::Supported);
        assert_eq!(Capabilities::NAMES.len(), 5);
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
            permission_policy: true,
            mcp_injection: true,
            resume: true,
        };
        assert_eq!(all.to_capabilities(), every);

        let mixed = CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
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
            AcpDriver, CatalogSource, ClaudeDriver, CodexDriver, Driver, DshDriver, OmpRpcDriver,
            PiRpcDriver, SessionProfile,
        };
        let s = CapabilitySupport::Supported;
        let n = CapabilitySupport::NotImplemented;
        let p = CapabilitySupport::ProtocolUnsupported;
        let no_shot = StructuredShotSupport::all(p);
        let yes_shot = StructuredShotSupport::all(s);
        let row =
            |streaming, cancel, permission_policy, mcp_injection, resume| CapabilitySupportSet {
                streaming,
                cancel,
                permission_policy,
                mcp_injection,
                resume,
            };
        let none = PureReasoningSupport::all(p);
        let pure = PureReasoningSupport::all(s);
        let acp = AcpDriver::new();
        let claude = ClaudeDriver;
        let codex = CodexDriver;
        let dsh = DshDriver::default();
        let omp = OmpRpcDriver::new();
        let pi = PiRpcDriver::default();
        type Case<'a> = (
            &'a str,
            CapabilitySupportSet,
            Vec<SessionProfile>,
            PureReasoningSupport,
            StructuredShotSupport,
            Vec<CatalogSource>,
            &'a dyn Driver,
        );
        let cases: [Case; 6] = [
            (
                "acp",
                row(s, s, s, s, s),
                vec![SessionProfile::Agentic],
                none,
                no_shot,
                vec![
                    CatalogSource::KimiProviderList,
                    CatalogSource::OpencodeModels,
                ],
                &acp,
            ),
            (
                "claude",
                row(s, s, s, s, s),
                vec![SessionProfile::Agentic, SessionProfile::StructuredShot],
                none,
                yes_shot,
                Vec::new(),
                &claude,
            ),
            (
                "codex",
                row(s, s, s, s, s),
                vec![SessionProfile::Agentic, SessionProfile::StructuredShot],
                none,
                yes_shot,
                vec![CatalogSource::CodexModelList],
                &codex,
            ),
            (
                "dsh",
                row(s, s, n, p, s),
                vec![SessionProfile::Agentic],
                none,
                no_shot,
                vec![CatalogSource::DshDumpConfig],
                &dsh,
            ),
            (
                "omp-rpc",
                row(s, s, n, n, n),
                vec![SessionProfile::PureReasoning],
                pure,
                no_shot,
                vec![CatalogSource::OmpRpcAvailableModels],
                &omp,
            ),
            (
                "pi-rpc",
                row(s, s, p, p, s),
                vec![SessionProfile::Agentic],
                none,
                no_shot,
                vec![CatalogSource::PiRpcAvailableModels],
                &pi,
            ),
        ];
        for (name, expected, profiles, pure_reasoning, structured_shot, catalogs, driver) in cases {
            assert_eq!(driver.support(), expected, "{name} support()");
            assert_eq!(
                driver.declared(),
                driver.support().to_capabilities(),
                "{name} declared() projection"
            );
            assert_eq!(
                driver.supported_profiles(),
                profiles,
                "{name} supported_profiles()"
            );
            assert_eq!(
                driver.pure_reasoning_support(),
                pure_reasoning,
                "{name} pure_reasoning_support()"
            );
            assert_eq!(
                driver.structured_shot_support(),
                structured_shot,
                "{name} structured_shot_support()"
            );
            for source in [
                CatalogSource::CodexModelList,
                CatalogSource::OmpRpcAvailableModels,
                CatalogSource::KimiProviderList,
                CatalogSource::OpencodeModels,
                CatalogSource::PiRpcAvailableModels,
                CatalogSource::DshDumpConfig,
            ] {
                assert_eq!(
                    driver.supports_catalog(source),
                    catalogs.contains(&source),
                    "{name} supports_catalog({source:?})"
                );
            }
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
