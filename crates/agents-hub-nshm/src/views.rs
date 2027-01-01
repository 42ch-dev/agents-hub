//! Opaque runtime, capability, discovery and refusal views for Native Shell.

use agents_hub::brand::{
    AccentColor as CoreAccentColor, HarnessIcon as CoreHarnessIcon,
    HarnessIconKind as CoreHarnessIconKind, HarnessPresentation, IconFillRule as CoreIconFillRule,
    IconPath as CoreIconPath,
};
use agents_hub::discovery::Discovered as CoreDiscovered;
use agents_hub::{
    AbortObservation as CoreAbortObservation, AcpAgentSpec, Adaptation,
    AdaptationReason as CoreAdaptationReason, AdaptationStatus as CoreAdaptationStatus,
    ApprovalDecision, ApprovalKind, ApprovalOption, ApprovalRequest, Capabilities,
    CapabilitySupportSet, CatalogReason as CoreCatalogReason, CatalogSource as CoreCatalogSource,
    CatalogTier as CoreCatalogTier, Cleanup as CoreCleanup, ClientInfo, ContentBlock,
    DoctorEntry as CoreDoctorEntry, DoctorReport as CoreDoctorReport, DriverId as CoreDriverId,
    FailureStage as CoreFailureStage, LeaderExit as CoreLeaderExit, McpServer, McpTransport,
    ModelCatalog, ModelInfo, ProfileBindingAdaptation, ProviderInfo,
    ProviderKind as CoreProviderKind, PureReasoningSupport, ReclaimClass as CoreReclaimClass,
    ReclaimProof, ReclaimReason as CoreReclaimReason, RecoveryClass as CoreRecoveryClass, Refusal,
    RuntimeStatus as CoreRuntimeStatus, RuntimeSummary as CoreRuntimeSummary,
    SandboxPolicy as CoreSandboxPolicy, SessionProfile, StopReason as CoreStopReason,
    StructuredShotSupport, TreeExit as CoreTreeExit, TrustFailureReason as CoreTrustFailureReason,
    TurnOutcome, Usage,
};
use nsh_core::element::{
    CallbackRet, JsError, JsHost, JsIn, JsObject, JsOwned, JsValue, PropEnum, PropError, TsTypes,
};
use serde_json::Value;

use crate::abort::AbortSignal;

/// Exact session profile selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SessionProfileView {
    /// A resident multi-turn agent session.
    #[prop(rename = "agentic")]
    Agentic,
    /// A sealed zero-tool, zero-context reasoning turn.
    #[prop(rename = "pure_reasoning")]
    PureReasoning,
    /// A bounded stateless structured-execution task.
    #[prop(rename = "structured_shot")]
    StructuredShot,
}

impl OpenOptions {
    /// Creates default factory options.
    #[must_use]
    pub fn new() -> Self {
        Self { cwd: None }
    }

    /// Replaces the isolated working directory.
    #[must_use]
    pub fn with_cwd(mut self, cwd: Option<String>) -> Self {
        self.cwd = cwd;
        self
    }
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl From<SessionProfile> for SessionProfileView {
    fn from(profile: SessionProfile) -> Self {
        match profile {
            SessionProfile::Agentic => Self::Agentic,
            SessionProfile::PureReasoning => Self::PureReasoning,
            SessionProfile::StructuredShot => Self::StructuredShot,
            _ => unreachable!("session profile projection must be updated"),
        }
    }
}

impl From<SessionProfileView> for SessionProfile {
    fn from(profile: SessionProfileView) -> Self {
        match profile {
            SessionProfileView::Agentic => Self::Agentic,
            SessionProfileView::PureReasoning => Self::PureReasoning,
            SessionProfileView::StructuredShot => Self::StructuredShot,
        }
    }
}

/// How far a manifest entry can be adapted on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum AdaptationStatus {
    /// The driver serves the entry.
    #[prop(rename = "ready")]
    Ready,
    /// A driver exists but the runtime is unavailable or unregistered.
    #[prop(rename = "unadapted")]
    Unadapted,
    /// Discovery could not produce a trustworthy runtime verdict.
    #[prop(rename = "probe_failed")]
    ProbeFailed,
}

impl From<CoreAdaptationStatus> for AdaptationStatus {
    fn from(status: CoreAdaptationStatus) -> Self {
        match status {
            CoreAdaptationStatus::Ready => Self::Ready,
            CoreAdaptationStatus::Unadapted => Self::Unadapted,
            CoreAdaptationStatus::ProbeFailed => Self::ProbeFailed,
            _ => unreachable!("adaptation status projection must be updated"),
        }
    }
}

/// Why a manifest entry has its adaptation status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum AdaptationReason {
    /// No restriction applies.
    #[prop(rename = "none")]
    None,
    /// Discovery did not report the entry runtime.
    #[prop(rename = "not_installed")]
    NotInstalled,
    /// No registered driver serves the entry transport or profile.
    #[prop(rename = "driver_not_registered")]
    DriverNotRegistered,
    /// Discovery found a file that failed trust checks.
    #[prop(rename = "untrusted_file")]
    UntrustedFile,
    /// Discovery could not obtain a clean probe batch.
    #[prop(rename = "discovery_probe_failed")]
    DiscoveryProbeFailed,
}

impl From<CoreAdaptationReason> for AdaptationReason {
    fn from(reason: CoreAdaptationReason) -> Self {
        match reason {
            CoreAdaptationReason::None => Self::None,
            CoreAdaptationReason::NotInstalled => Self::NotInstalled,
            CoreAdaptationReason::DriverNotRegistered => Self::DriverNotRegistered,
            CoreAdaptationReason::UntrustedFile => Self::UntrustedFile,
            CoreAdaptationReason::DiscoveryProbeFailed => Self::DiscoveryProbeFailed,
            _ => unreachable!("adaptation reason projection must be updated"),
        }
    }
}

/// Registered driver identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum DriverId {
    /// Agent Client Protocol driver.
    #[prop(rename = "acp")]
    Acp,
    /// Native Claude SDK driver.
    #[prop(rename = "claude")]
    Claude,
    /// Native Codex SDK driver.
    #[prop(rename = "codex")]
    Codex,
    /// Native DeepSeek Harness SDK driver.
    #[prop(rename = "dsh")]
    Dsh,
    /// RPC PureReasoning driver.
    #[prop(rename = "omp_rpc")]
    OmpRpc,
    /// Isolated headless StructuredShot driver.
    #[prop(rename = "omp_structured_shot")]
    OmpStructuredShot,
    /// Pi-compatible JSONL RPC driver.
    #[prop(rename = "pi_rpc")]
    PiRpc,
}

impl From<CoreDriverId> for DriverId {
    fn from(driver: CoreDriverId) -> Self {
        match driver {
            CoreDriverId::Acp => Self::Acp,
            CoreDriverId::Claude => Self::Claude,
            CoreDriverId::Codex => Self::Codex,
            CoreDriverId::Dsh => Self::Dsh,
            CoreDriverId::OmpRpc => Self::OmpRpc,
            CoreDriverId::OmpStructuredShot => Self::OmpStructuredShot,
            CoreDriverId::PiRpc => Self::PiRpc,
            _ => unreachable!("driver identifier projection must be updated"),
        }
    }
}

/// Where a runtime model catalog was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum CatalogSource {
    /// Codex app-server model listing.
    #[prop(rename = "codex_model_list")]
    CodexModelList,
    /// RPC available-model listing.
    #[prop(rename = "omp_rpc_available_models")]
    OmpRpcAvailableModels,
    /// Provider listing.
    #[prop(rename = "kimi_provider_list")]
    KimiProviderList,
    /// Model listing.
    #[prop(rename = "opencode_models")]
    OpencodeModels,
    /// RPC available-model listing.
    #[prop(rename = "pi_rpc_available_models")]
    PiRpcAvailableModels,
    /// Configuration default destination.
    #[prop(rename = "dsh_dump_config")]
    DshDumpConfig,
    /// Manifest-declared CLI recipe.
    #[prop(rename = "cli_recipe")]
    CliRecipe,
}

impl From<CoreCatalogSource> for CatalogSource {
    fn from(source: CoreCatalogSource) -> Self {
        match source {
            CoreCatalogSource::CodexModelList => Self::CodexModelList,
            CoreCatalogSource::OmpRpcAvailableModels => Self::OmpRpcAvailableModels,
            CoreCatalogSource::KimiProviderList => Self::KimiProviderList,
            CoreCatalogSource::OpencodeModels => Self::OpencodeModels,
            CoreCatalogSource::PiRpcAvailableModels => Self::PiRpcAvailableModels,
            CoreCatalogSource::DshDumpConfig => Self::DshDumpConfig,
            CoreCatalogSource::CliRecipe => Self::CliRecipe,
            _ => unreachable!("catalog source projection must be updated"),
        }
    }
}

/// PureReasoning-scoped support levels for seal and destination attestation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct PureReasoningSupportView {
    /// The session reports an empty tool surface before the prompt.
    pub zero_tool_seal: CapabilitySupport,
    /// The session reports provider, model, API and base URL.
    pub destination_attestation: CapabilitySupport,
}

impl From<PureReasoningSupport> for PureReasoningSupportView {
    fn from(support: PureReasoningSupport) -> Self {
        Self {
            zero_tool_seal: capability_support(support.zero_tool_seal),
            destination_attestation: capability_support(support.destination_attestation),
        }
    }
}

/// StructuredShot-scoped support for schema-constrained output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct StructuredShotSupportView {
    /// The session returns a response matching the requested JSON Schema.
    pub output_schema: CapabilitySupport,
}

impl From<StructuredShotSupport> for StructuredShotSupportView {
    fn from(support: StructuredShotSupport) -> Self {
        Self {
            output_schema: capability_support(support.output_schema),
        }
    }
}

/// Adaptation facts for one `(binding, profile)` row; no host details.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ProfileBindingView {
    /// Binding identifier.
    pub binding: String,
    /// Execution profile owned by the binding.
    pub profile: SessionProfileView,
    /// Binding adaptation status literal.
    pub status: AdaptationStatus,
    /// Stable machine-readable reason key.
    pub reason: AdaptationReason,
    /// Registered driver identifier, when one serves the binding transport.
    pub driver: Option<DriverId>,
    /// Declared capabilities projected from the binding driver's support levels.
    pub capabilities: CapabilityView,
    /// Whether the binding driver accepts a per-session model override.
    pub supports_model_selection: bool,
    /// Whether the binding driver accepts a per-session provider override alongside a model.
    pub supports_model_provider: bool,
    /// Whether the binding driver accepts a per-session reasoning effort override.
    pub supports_reasoning_effort: bool,
    /// Whether the binding driver accepts a per-session service tier override.
    pub supports_service_tier: bool,
    /// Whether the binding driver accepts multimodal content blocks; always `Some` when projected.
    pub supports_multimodal: Option<bool>,
    /// Whether the binding driver can steer an active turn mid-flight; always `Some` when projected.
    pub supports_steering: Option<bool>,
    /// Whether the binding driver enforces a non-default sandbox policy; always `Some` when projected.
    pub supports_sandbox_policy: Option<bool>,
    /// Whether the binding driver accepts per-session instructions; always `Some` when projected.
    pub supports_instructions: Option<bool>,
    /// Whether the binding driver honors persistent sessions; always `Some` when projected.
    pub supports_persist_session: Option<bool>,
    /// Whether the binding driver enforces a per-session turn bound; always `Some` when projected.
    pub supports_max_turns: Option<bool>,
    /// Whether the binding driver applies a session environment overlay; always `Some` when projected.
    pub supports_session_env: Option<bool>,
    /// Whether the binding driver can switch models on an open session; always `Some` when projected.
    pub supports_set_model: Option<bool>,
    /// Whether the binding driver routes interactive approval requests; always `Some` when projected.
    pub supports_interactive_approval: Option<bool>,
    /// Per-capability support levels for the binding driver.
    pub support: CapabilitySupportView,
    /// PureReasoning-scoped seal and attestation support levels.
    pub pure_reasoning_support: PureReasoningSupportView,
    /// StructuredShot-scoped structured output support.
    pub structured_shot_support: StructuredShotSupportView,
    /// Host authentication observed for this runtime binding.
    pub host_auth: HostAuthStatus,
}

// Compile-time exhaustiveness guard: an added `ProfileBindingView` field must be
// listed here (no `..`) so parity projection cannot silently drift.
#[allow(dead_code)]
fn assert_profile_binding_view_exhaustive(view: &ProfileBindingView) {
    let ProfileBindingView {
        binding: _,
        profile: _,
        status: _,
        reason: _,
        driver: _,
        capabilities: _,
        supports_model_selection: _,
        supports_model_provider: _,
        supports_reasoning_effort: _,
        supports_service_tier: _,
        supports_multimodal: _,
        supports_steering: _,
        supports_sandbox_policy: _,
        supports_instructions: _,
        supports_persist_session: _,
        supports_max_turns: _,
        supports_session_env: _,
        supports_set_model: _,
        supports_interactive_approval: _,
        support: _,
        pure_reasoning_support: _,
        structured_shot_support: _,
        host_auth: _,
    } = view;
}

impl ProbeView {
    /// Creates one negotiated handshake view.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the locked public record"
    )]
    pub fn new(
        runtime: RuntimeView,
        driver: DriverId,
        profile: SessionProfileView,
        negotiated: CapabilityView,
        support: CapabilitySupportView,
        supported_profiles: Vec<SessionProfileView>,
        pure_reasoning_support: PureReasoningSupportView,
        structured_shot_support: StructuredShotSupportView,
        host_auth: HostAuthStatus,
        handshake_ms: f64,
    ) -> Self {
        Self {
            runtime,
            driver,
            profile,
            negotiated,
            support,
            supported_profiles,
            pure_reasoning_support,
            structured_shot_support,
            host_auth,
            handshake_ms,
        }
    }
}

impl From<ProfileBindingAdaptation> for ProfileBindingView {
    fn from(adaptation: ProfileBindingAdaptation) -> Self {
        Self {
            binding: adaptation.binding,
            profile: adaptation.profile.into(),
            status: adaptation.status.into(),
            reason: adaptation.reason.into(),
            driver: adaptation.driver.map(DriverId::from),
            capabilities: adaptation.support.to_capabilities().into(),
            supports_model_selection: adaptation.supports_model_selection,
            supports_model_provider: adaptation.supports_model_provider,
            supports_reasoning_effort: adaptation.supports_reasoning_effort,
            supports_service_tier: adaptation.supports_service_tier,
            supports_multimodal: Some(adaptation.supports_multimodal),
            supports_steering: Some(adaptation.supports_steering),
            supports_sandbox_policy: Some(adaptation.supports_sandbox_policy),
            supports_instructions: Some(adaptation.supports_instructions),
            supports_persist_session: Some(adaptation.supports_persist_session),
            supports_max_turns: Some(adaptation.supports_max_turns),
            supports_session_env: Some(adaptation.supports_session_env),
            supports_set_model: Some(adaptation.supports_set_model),
            supports_interactive_approval: Some(adaptation.supports_interactive_approval),
            support: adaptation.support.into(),
            pure_reasoning_support: adaptation.pure_reasoning_support.into(),
            structured_shot_support: adaptation.structured_shot_support.into(),
            host_auth: HostAuthStatus::from(adaptation.host_auth),
        }
    }
}

/// Adaptation facts for one manifest entry; no host details.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct AdaptationView {
    /// Manifest entry identifier.
    pub entry: String,
    /// Human-readable harness name.
    pub display_name: Option<String>,
    /// Official project homepage.
    pub homepage: Option<String>,
    /// Short authentication hint.
    pub login_hint: Option<String>,
    /// Short installation hint.
    pub install_hint: Option<String>,
    /// Aggregated host adaptation status literal.
    pub status: AdaptationStatus,
    /// Stable machine-readable reason key.
    pub reason: AdaptationReason,
    /// Deduplicated driver-admitted binding profiles.
    pub supported_profiles: Vec<SessionProfileView>,
    /// Per-binding, per-profile adaptation rows in manifest order.
    pub profile_bindings: Vec<ProfileBindingView>,
    /// Whether the host catalog binding resolves to a registered catalog driver.
    pub catalog_available: bool,
    /// Catalog recipe vocabulary when available; `None` otherwise.
    pub catalog_source: Option<CatalogSource>,
    /// Discovery tier for the catalog binding.
    pub catalog_tier: CatalogTier,
    /// Why the host has its catalog tier; `None` when a catalog is readable.
    pub catalog_reason: Option<CatalogReason>,
}

impl From<Adaptation> for AdaptationView {
    fn from(adaptation: Adaptation) -> Self {
        Self {
            entry: adaptation.entry,
            display_name: None,
            homepage: None,
            login_hint: None,
            install_hint: None,
            status: adaptation.status.into(),
            reason: adaptation.reason.into(),
            supported_profiles: adaptation
                .supported_profiles
                .into_iter()
                .map(Into::into)
                .collect(),
            profile_bindings: adaptation
                .profile_bindings
                .into_iter()
                .map(Into::into)
                .collect(),
            catalog_available: adaptation.catalog_available,
            catalog_source: adaptation.catalog_source.map(Into::into),
            catalog_tier: adaptation.catalog_tier.into(),
            catalog_reason: adaptation.catalog_reason.map(Into::into),
        }
    }
}

/// One discovery spelling and its manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct SpellingView {
    /// Original discovery spelling.
    pub spelling: String,
    /// Manifest entry identifier.
    pub entry: String,
}

/// Options accepted by the asynchronous factory.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct OpenOptions {
    /// Isolated working location for harness sessions.
    pub cwd: Option<String>,
}

/// Options controlling how discovery resolves runtimes.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DiscoveryOptionsView {
    /// Runs the user's login session probe instead of a pure-Rust scan.
    #[prop(default)]
    pub login_shell: bool,
    /// Explicit directories prepended before the caller directories.
    #[prop(default)]
    pub extra_dirs: Vec<String>,
}

impl DiscoveryOptionsView {
    /// Creates default discovery options: pure-Rust scan with no extra directories.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether discovery runs the login session probe.
    #[must_use]
    pub fn with_login_shell(mut self, login_shell: bool) -> Self {
        self.login_shell = login_shell;
        self
    }

    /// Replaces the explicit directories prepended before the caller directories.
    #[must_use]
    pub fn with_extra_dirs(mut self, extra_dirs: Vec<String>) -> Self {
        self.extra_dirs = extra_dirs;
        self
    }
}

impl From<DiscoveryOptionsView> for agents_hub::DiscoveryOptions {
    fn from(options: DiscoveryOptionsView) -> Self {
        Self::new()
            .with_login_shell(options.login_shell)
            .with_extra_dirs(
                options
                    .extra_dirs
                    .into_iter()
                    .map(std::path::PathBuf::from)
                    .collect(),
            )
    }
}

/// Sanitized discovery verdict category for one manifest entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum RuntimeStatus {
    /// A trusted executable was discovered and registered.
    #[prop(rename = "verified")]
    Verified,
    /// No executable matching the entry was found on the search path.
    #[prop(rename = "not_installed")]
    NotInstalled,
    /// Discovery could not obtain a clean probe batch.
    #[prop(rename = "probe_failed")]
    ProbeFailed,
    /// A file was found but failed executable trust checks.
    #[prop(rename = "untrusted")]
    Untrusted,
}

impl From<CoreRuntimeStatus> for RuntimeStatus {
    fn from(status: CoreRuntimeStatus) -> Self {
        match status {
            CoreRuntimeStatus::Verified => Self::Verified,
            CoreRuntimeStatus::NotInstalled => Self::NotInstalled,
            CoreRuntimeStatus::ProbeFailed => Self::ProbeFailed,
            CoreRuntimeStatus::Untrusted => Self::Untrusted,
            _ => Self::NotInstalled,
        }
    }
}

/// Joined entry metadata, discovery verdict and adaptation rows for one manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct RuntimeSummaryView {
    /// Canonical manifest entry identifier.
    pub entry: String,
    /// Human-readable harness name.
    pub display_name: Option<String>,
    /// Official project homepage.
    pub homepage: Option<String>,
    /// Short authentication hint.
    pub login_hint: Option<String>,
    /// Short installation hint.
    pub install_hint: Option<String>,
    /// Sanitized discovery verdict category.
    pub status: RuntimeStatus,
    /// Verified runtime handle when the entry is verified.
    pub runtime: Option<RuntimeView>,
    /// Concrete trust failure reason when the entry is untrusted.
    pub trust_failure_reason: Option<TrustFailureReason>,
    /// Aggregated adaptation verdict for the entry.
    pub adaptation: AdaptationView,
    /// Per-binding, per-profile adaptation rows in manifest order.
    pub profile_bindings: Vec<ProfileBindingView>,
    /// Aggregated host authentication observed across the profile binding rows.
    pub host_auth: HostAuthStatus,
    /// Discovery tier this entry's catalog binding can reach.
    pub catalog_tier: CatalogTier,
}

impl From<CoreRuntimeSummary> for RuntimeSummaryView {
    fn from(summary: CoreRuntimeSummary) -> Self {
        let CoreRuntimeSummary {
            entry,
            display_name,
            homepage,
            login_hint,
            install_hint,
            status,
            runtime,
            trust_failure_reason,
            adaptation,
            profile_bindings,
            host_auth,
            catalog_tier,
            ..
        } = summary;
        let runtime = runtime.map(|handle| RuntimeView {
            handle: handle.as_str().to_owned(),
            entry: entry.clone(),
        });
        let mut adaptation = AdaptationView::from(adaptation);
        adaptation.display_name = display_name.clone();
        adaptation.homepage = homepage.clone();
        adaptation.login_hint = login_hint.clone();
        adaptation.install_hint = install_hint.clone();
        Self {
            entry,
            display_name,
            homepage,
            login_hint,
            install_hint,
            status: status.into(),
            runtime,
            trust_failure_reason: trust_failure_reason
                .and_then(|reason| TrustFailureReason::parse(reason.as_str())),
            adaptation,
            profile_bindings: profile_bindings.into_iter().map(Into::into).collect(),
            host_auth: host_auth.into(),
            catalog_tier: catalog_tier.into(),
        }
    }
}

/// Options controlling a doctor run.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DoctorOptionsView {
    /// Discovery options for the underlying pure-Rust scan or opt-in login probe.
    pub discovery: Option<DiscoveryOptionsView>,
    /// Whether to run a prompt-free driver handshake probe for verified runtimes.
    pub probe: Option<bool>,
    /// Optional entry id or alias filter.
    pub entry: Option<String>,
}

impl DoctorOptionsView {
    /// Creates default doctor options: pure-Rust discovery, no live probe and no entry filter.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the underlying discovery options.
    #[must_use]
    pub fn with_discovery(mut self, discovery: DiscoveryOptionsView) -> Self {
        self.discovery = Some(discovery);
        self
    }

    /// Sets whether verified runtimes receive a prompt-free handshake probe.
    #[must_use]
    pub fn with_probe(mut self, probe: bool) -> Self {
        self.probe = Some(probe);
        self
    }

    /// Sets an optional entry id or alias filter.
    #[must_use]
    pub fn with_entry(mut self, entry: Option<String>) -> Self {
        self.entry = entry;
        self
    }
}

impl From<DoctorOptionsView> for agents_hub::DoctorOptions {
    fn from(options: DoctorOptionsView) -> Self {
        Self::new()
            .with_discovery(
                options
                    .discovery
                    .map_or_else(agents_hub::DiscoveryOptions::new, Into::into),
            )
            .with_probe(options.probe.unwrap_or(false))
            .with_entry(options.entry)
    }
}

/// Sanitized diagnosis for one manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DoctorEntryView {
    /// Canonical manifest entry identifier.
    pub entry: String,
    /// Human-readable harness name.
    pub display_name: Option<String>,
    /// Official project homepage.
    pub homepage: Option<String>,
    /// Short authentication hint.
    pub login_hint: Option<String>,
    /// Short installation hint.
    pub install_hint: Option<String>,
    /// Sanitized discovery verdict category.
    pub status: RuntimeStatus,
    /// Verified runtime handle when the entry is verified.
    pub runtime: Option<RuntimeView>,
    /// Concrete trust failure reason when the entry is untrusted.
    pub trust_failure_reason: Option<TrustFailureReason>,
    /// Human-readable, sanitized fix hint for a non-ready entry.
    pub fix_hint: Option<String>,
    /// Aggregated adaptation verdict for the entry.
    pub adaptation: AdaptationView,
    /// Per-binding, per-profile adaptation rows in manifest order.
    pub profile_bindings: Vec<ProfileBindingView>,
    /// Aggregated host authentication observed across the profile binding rows.
    pub host_auth: HostAuthStatus,
    /// Discovery tier this entry's catalog binding can reach.
    pub catalog_tier: CatalogTier,
    /// Profile used for the optional live handshake probe.
    pub probe_profile: Option<SessionProfileView>,
    /// Measured wall time of the optional live handshake probe in milliseconds.
    pub probe_latency_ms: Option<u64>,
    /// Host authentication reported by the optional live handshake probe.
    pub probe_host_auth: Option<HostAuthStatus>,
    /// Failure stage reported by the optional live handshake probe.
    pub probe_failure_stage: Option<FailureStage>,
    /// Refusal code reported by the optional live handshake probe.
    pub probe_refusal: Option<RefusalCode>,
}

impl From<RuntimeSummaryView> for DoctorEntryView {
    fn from(summary: RuntimeSummaryView) -> Self {
        Self {
            entry: summary.entry,
            display_name: summary.display_name,
            homepage: summary.homepage,
            login_hint: summary.login_hint,
            install_hint: summary.install_hint,
            status: summary.status,
            runtime: summary.runtime,
            trust_failure_reason: summary.trust_failure_reason,
            fix_hint: None,
            adaptation: summary.adaptation,
            profile_bindings: summary.profile_bindings,
            host_auth: summary.host_auth,
            catalog_tier: summary.catalog_tier,
            probe_profile: None,
            probe_latency_ms: None,
            probe_host_auth: None,
            probe_failure_stage: None,
            probe_refusal: None,
        }
    }
}

impl From<CoreDoctorEntry> for DoctorEntryView {
    fn from(entry: CoreDoctorEntry) -> Self {
        let CoreDoctorEntry {
            entry,
            display_name,
            homepage,
            login_hint,
            install_hint,
            status,
            runtime,
            trust_failure_reason,
            fix_hint,
            adaptation,
            profile_bindings,
            host_auth,
            catalog_tier,
            probe_profile,
            probe_latency_ms,
            probe_host_auth,
            probe_failure_stage,
            probe_refusal,
            ..
        } = entry;
        let runtime = runtime.map(|handle| RuntimeView {
            handle: handle.as_str().to_owned(),
            entry: entry.clone(),
        });
        let mut adaptation = AdaptationView::from(adaptation);
        adaptation.display_name = display_name.clone();
        adaptation.homepage = homepage.clone();
        adaptation.login_hint = login_hint.clone();
        adaptation.install_hint = install_hint.clone();
        Self {
            entry,
            display_name,
            homepage,
            login_hint,
            install_hint,
            status: status.into(),
            runtime,
            trust_failure_reason: trust_failure_reason
                .and_then(|reason| TrustFailureReason::parse(reason.as_str())),
            fix_hint,
            adaptation,
            profile_bindings: profile_bindings.into_iter().map(Into::into).collect(),
            host_auth: host_auth.into(),
            catalog_tier: catalog_tier.into(),
            probe_profile: probe_profile.map(Into::into),
            probe_latency_ms,
            probe_host_auth: probe_host_auth.map(Into::into),
            probe_failure_stage: probe_failure_stage.map(Into::into),
            probe_refusal: probe_refusal.and_then(RefusalCode::from_refusal),
        }
    }
}

/// Sanitized diagnosis report covering every selected manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DoctorReportView {
    /// One sanitized diagnosis per selected manifest entry, in manifest order.
    pub entries: Vec<DoctorEntryView>,
}

impl From<CoreDoctorReport> for DoctorReportView {
    fn from(report: CoreDoctorReport) -> Self {
        Self {
            entries: report.entries.into_iter().map(Into::into).collect(),
        }
    }
}

/// Optional ACP client identity supplied for the handshake.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ClientInfoView {
    /// Client implementation name.
    pub name: String,
    /// Client implementation version.
    pub version: String,
}

/// Custom ACP agent registration input; host details stay in the kernel.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct AcpAgentSpecView {
    /// Stable entry identifier; unique within the hub.
    pub id: String,
    /// Bare program name; the kernel resolves and trusts the file.
    pub program: String,
    /// Argument vector handed to the agent process; absent means empty.
    pub argv: Option<Vec<String>>,
    /// Optional client identity for the handshake.
    pub client_info: Option<ClientInfoView>,
}

impl ClientInfoView {
    /// Creates an ACP client identity view.
    #[must_use]
    pub fn new(name: String, version: String) -> Self {
        Self { name, version }
    }

    /// Replaces the client implementation name.
    #[must_use]
    pub fn with_name(mut self, name: String) -> Self {
        self.name = name;
        self
    }

    /// Replaces the client implementation version.
    #[must_use]
    pub fn with_version(mut self, version: String) -> Self {
        self.version = version;
        self
    }
}

impl AcpAgentSpecView {
    /// Creates a custom ACP agent registration view.
    #[must_use]
    pub fn new(id: String, program: String) -> Self {
        Self {
            id,
            program,
            argv: None,
            client_info: None,
        }
    }

    /// Replaces the stable entry identifier.
    #[must_use]
    pub fn with_id(mut self, id: String) -> Self {
        self.id = id;
        self
    }

    /// Replaces the agent program.
    #[must_use]
    pub fn with_program(mut self, program: String) -> Self {
        self.program = program;
        self
    }

    /// Replaces the argument vector.
    #[must_use]
    pub fn with_argv(mut self, argv: Vec<String>) -> Self {
        self.argv = Some(argv);
        self
    }

    /// Replaces the optional client identity.
    #[must_use]
    pub fn with_client_info(mut self, client_info: Option<ClientInfoView>) -> Self {
        self.client_info = client_info;
        self
    }
}

impl From<ClientInfoView> for ClientInfo {
    fn from(info: ClientInfoView) -> Self {
        Self::new(info.name, info.version)
    }
}

impl From<AcpAgentSpecView> for AcpAgentSpec {
    fn from(spec: AcpAgentSpecView) -> Self {
        Self::new(spec.id, spec.program)
            .with_argv(spec.argv.unwrap_or_default())
            .with_client_info(spec.client_info.map(Into::into))
    }
}

/// Stable sanitized category for a discovery failure reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum DiscoveryFailureReason {
    /// The candidate failed executable trust checks.
    #[prop(rename = "untrusted_executable")]
    UntrustedExecutable,
    /// Every discovery probe batch failed.
    #[prop(rename = "probe_batches_failed")]
    ProbeBatchesFailed,
    /// A discovery probe exceeded its deadline.
    #[prop(rename = "probe_timeout")]
    ProbeTimeout,
    /// A discovery probe exited unsuccessfully.
    #[prop(rename = "probe_exited")]
    ProbeExited,
    /// A discovery probe exceeded its output bound.
    #[prop(rename = "probe_output_limit")]
    ProbeOutputLimit,
    /// A discovery probe could not start.
    #[prop(rename = "probe_spawn_failed")]
    ProbeSpawnFailed,
    /// A discovery probe failed for another reason.
    #[prop(rename = "probe_failed")]
    ProbeFailed,
}

/// One sanitized discovery failure reason category keyed by manifest entry id.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DiscoveryFailureView {
    /// Canonical manifest entry id.
    pub entry: String,
    /// Stable sanitized failure reason category.
    pub reason: DiscoveryFailureReason,
    /// Fine-grained sanitized trust failure reason for untrusted entries; absent for probe failures.
    pub trust_reason: Option<TrustFailureReason>,
}

impl DiscoveryFailureView {
    /// Replaces the optional fine-grained trust failure reason.
    #[must_use]
    pub fn with_trust_reason(mut self, trust_reason: Option<TrustFailureReason>) -> Self {
        self.trust_reason = trust_reason;
        self
    }
}

/// Maps a kernel untrusted-file detail string to a stable category without echoing it.
/// The kernel only reports a generic untrusted detail, so every untrusted file maps to one category.
pub(crate) fn untrusted_failure_reason(_detail: &str) -> DiscoveryFailureReason {
    DiscoveryFailureReason::UntrustedExecutable
}

/// Maps a kernel probe-failure detail string to a stable category without echoing it.
pub(crate) fn probe_failed_reason(detail: &str) -> DiscoveryFailureReason {
    let detail = detail.to_ascii_lowercase();
    if detail.contains("all discovery batches failed") {
        DiscoveryFailureReason::ProbeBatchesFailed
    } else if detail.contains("deadline")
        || detail.contains("timed out")
        || detail.contains("timeout")
    {
        DiscoveryFailureReason::ProbeTimeout
    } else if detail.contains("stdout exceeded") {
        DiscoveryFailureReason::ProbeOutputLimit
    } else if detail.contains("exited with") {
        DiscoveryFailureReason::ProbeExited
    } else if detail.contains("spawn") || detail.contains("path merge") {
        DiscoveryFailureReason::ProbeSpawnFailed
    } else {
        DiscoveryFailureReason::ProbeFailed
    }
}

/// Projects one kernel discovery verdict into a sanitized failure view without echoing details.
#[must_use]
pub(crate) fn discovery_failure_view(
    entry: &str,
    discovered: &CoreDiscovered,
) -> DiscoveryFailureView {
    match discovered {
        CoreDiscovered::UntrustedFile(detail) => DiscoveryFailureView {
            entry: entry.to_owned(),
            reason: untrusted_failure_reason(detail),
            trust_reason: discovered
                .trust_failure_reason()
                .and_then(|reason| TrustFailureReason::parse(reason.as_str())),
        },
        CoreDiscovered::ProbeFailed(detail) => DiscoveryFailureView {
            entry: entry.to_owned(),
            reason: probe_failed_reason(detail),
            trust_reason: None,
        },
        _ => DiscoveryFailureView {
            entry: entry.to_owned(),
            reason: DiscoveryFailureReason::ProbeFailed,
            trust_reason: None,
        },
    }
}

/// Opaque discovery facts; host runtime details stay in the kernel.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DiscoveryView {
    /// Verified runtime handles deduplicated by handle, with canonical manifest entry ids.
    pub runtimes: Vec<RuntimeView>,
    /// Canonical manifest entry ids not installed, at most one per entry, omitting entries in `runtimes`.
    pub not_installed: Vec<String>,
    /// Canonical manifest entry ids whose runtime probe failed, at most one per entry, omitting entries in `runtimes`.
    pub probe_failed: Vec<String>,
    /// Sanitized probe-failure reason categories parallel to `probe_failed`.
    pub probe_failed_reasons: Vec<DiscoveryFailureView>,
    /// Canonical manifest entry ids whose runtime failed trust checks, at most one per entry, omitting entries in `runtimes`.
    pub untrusted: Vec<String>,
    /// Sanitized trust-failure reason categories parallel to `untrusted`.
    pub untrusted_reasons: Vec<DiscoveryFailureView>,
    /// One adaptation verdict per manifest entry, in manifest order.
    pub adaptations: Vec<AdaptationView>,
    /// Every manifest spelling and alias mapped to its canonical entry id, in manifest order.
    pub spellings: Vec<SpellingView>,
}

/// Negotiated handshake facts without host runtime details.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ProbeView {
    /// Runtime that completed the handshake.
    pub runtime: RuntimeView,
    /// Driver identifier.
    pub driver: DriverId,
    /// Session profile probed.
    pub profile: SessionProfileView,
    /// Declared capabilities intersected with observations.
    pub negotiated: CapabilityView,
    /// Capability support levels after handshake narrowing.
    pub support: CapabilitySupportView,
    /// Session profiles the driver declares.
    pub supported_profiles: Vec<SessionProfileView>,
    /// PureReasoning-scoped seal and attestation support levels.
    pub pure_reasoning_support: PureReasoningSupportView,
    /// StructuredShot-scoped structured output support.
    pub structured_shot_support: StructuredShotSupportView,
    /// Host authentication observed by the probe or handshake.
    pub host_auth: HostAuthStatus,
    /// Handshake duration in milliseconds.
    pub handshake_ms: f64,
}

/// Consent-bound destination supplied by the consumer.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct DestinationView {
    /// Provider identifier.
    pub provider: String,
    /// Pinned model identifier.
    pub model_id: String,
    /// API protocol identifier.
    pub api: String,
    /// Upstream base URL.
    pub base_url: String,
}

/// Model and optional provider override for an agentic or structured-shot session.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ModelSelectionView {
    /// Provider identifier; the runtime default applies when absent.
    pub provider: Option<String>,
    /// Exact model identifier.
    pub model_id: String,
    /// Optional exact reasoning effort override; the runtime default applies when absent.
    pub reasoning_effort: Option<String>,
    /// Optional exact service tier override; the runtime default applies when absent.
    pub service_tier: Option<String>,
}

impl DestinationView {
    /// Creates a consent-bound destination view.
    #[must_use]
    pub fn new(provider: String, model_id: String, api: String, base_url: String) -> Self {
        Self {
            provider,
            model_id,
            api,
            base_url,
        }
    }

    /// Replaces the provider identifier.
    #[must_use]
    pub fn with_provider(mut self, provider: String) -> Self {
        self.provider = provider;
        self
    }

    /// Replaces the pinned model identifier.
    #[must_use]
    pub fn with_model_id(mut self, model_id: String) -> Self {
        self.model_id = model_id;
        self
    }

    /// Replaces the API protocol identifier.
    #[must_use]
    pub fn with_api(mut self, api: String) -> Self {
        self.api = api;
        self
    }

    /// Replaces the upstream base URL.
    #[must_use]
    pub fn with_base_url(mut self, base_url: String) -> Self {
        self.base_url = base_url;
        self
    }
}

impl ModelSelectionView {
    /// Creates a model selection using the runtime default provider.
    #[must_use]
    pub fn new(model_id: String) -> Self {
        Self {
            provider: None,
            model_id,
            reasoning_effort: None,
            service_tier: None,
        }
    }

    /// Replaces the optional provider identifier.
    #[must_use]
    pub fn with_provider(mut self, provider: Option<String>) -> Self {
        self.provider = provider;
        self
    }

    /// Replaces the exact model identifier.
    #[must_use]
    pub fn with_model_id(mut self, model_id: String) -> Self {
        self.model_id = model_id;
        self
    }

    /// Replaces the optional reasoning effort override.
    #[must_use]
    pub fn with_reasoning_effort(mut self, reasoning_effort: Option<String>) -> Self {
        self.reasoning_effort = reasoning_effort;
        self
    }

    /// Replaces the optional service tier override.
    #[must_use]
    pub fn with_service_tier(mut self, service_tier: Option<String>) -> Self {
        self.service_tier = service_tier;
        self
    }
}

impl From<ModelSelectionView> for agents_hub::ModelSelection {
    fn from(selection: ModelSelectionView) -> Self {
        Self::new(selection.model_id)
            .with_provider(selection.provider)
            .with_reasoning_effort(selection.reasoning_effort)
            .with_service_tier(selection.service_tier)
    }
}

impl From<agents_hub::ModelSelection> for ModelSelectionView {
    fn from(selection: agents_hub::ModelSelection) -> Self {
        Self {
            provider: selection.provider,
            model_id: selection.model_id,
            reasoning_effort: selection.reasoning_effort,
            service_tier: selection.service_tier,
        }
    }
}

/// One MCP server requested for an agentic session; secret values stay out of the view.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(tag = "transport", exact)]
#[non_exhaustive]
pub enum McpServerView {
    /// Local stdio transport.
    #[prop(rename = "stdio")]
    Stdio {
        /// Caller-visible server name.
        name: String,
        /// Bare stdio program name.
        program: String,
        /// Stdio program arguments.
        args: Vec<String>,
        /// Variable names read from the hub process at launch.
        env_keys: Vec<String>,
    },
    /// Remote HTTP transport.
    #[prop(rename = "http")]
    Http {
        /// Caller-visible server name.
        name: String,
        /// Remote endpoint URL.
        url: String,
        /// Variable names read from the hub process as HTTP headers at launch.
        #[prop(default)]
        header_env_keys: Vec<String>,
    },
    /// Remote SSE transport.
    #[prop(rename = "sse")]
    Sse {
        /// Caller-visible server name.
        name: String,
        /// Remote endpoint URL.
        url: String,
        /// Variable names read from the hub process as HTTP headers at launch.
        #[prop(default)]
        header_env_keys: Vec<String>,
    },
}

impl McpServerView {
    /// Creates one local stdio MCP server view.
    #[must_use]
    pub fn stdio(name: String, program: String, args: Vec<String>, env_keys: Vec<String>) -> Self {
        Self::Stdio {
            name,
            program,
            args,
            env_keys,
        }
    }

    /// Creates one remote HTTP MCP server view.
    #[must_use]
    pub fn http(name: String, url: String) -> Self {
        Self::Http {
            name,
            url,
            header_env_keys: Vec::new(),
        }
    }

    /// Creates one remote SSE MCP server view.
    #[must_use]
    pub fn sse(name: String, url: String) -> Self {
        Self::Sse {
            name,
            url,
            header_env_keys: Vec::new(),
        }
    }
}

impl From<McpServerView> for McpServer {
    fn from(server: McpServerView) -> Self {
        match server {
            McpServerView::Stdio {
                name,
                program,
                args,
                env_keys,
            } => Self::new(
                name,
                McpTransport::Stdio {
                    command: program,
                    args,
                    env_keys,
                },
            ),
            McpServerView::Http {
                name,
                url,
                header_env_keys,
            } => Self::new(
                name,
                McpTransport::Http {
                    url,
                    header_env_keys,
                },
            ),
            McpServerView::Sse {
                name,
                url,
                header_env_keys,
            } => Self::new(
                name,
                McpTransport::Sse {
                    url,
                    header_env_keys,
                },
            ),
        }
    }
}

/// Closed permission mode for an agentic session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum PermissionMode {
    /// Reject every permission request the driver routes.
    DenyAll,
    /// Accept every permission request the driver routes.
    AllowAll,
    /// Use the driver family's default permission behavior.
    ///
    /// ACP fails closed by selecting a reject option, or cancelling when no
    /// reject option is offered. Codex sets `approval_policy: OnRequest` and
    /// declines/denies requests under both `DenyAll` and `Default`; only
    /// `AllowAll` accepts. Drivers without permission routing preserve their
    /// host/SDK default behavior.
    #[prop(rename = "default")]
    Default,
    /// Route every permission request to the per-turn approval callback.
    ///
    /// A missing callback, a callback error, a rejected promise or a timeout
    /// fails closed and never allows the requested action.
    #[prop(rename = "interactive")]
    Interactive,
}

impl From<PermissionMode> for agents_hub::PermissionMode {
    fn from(mode: PermissionMode) -> Self {
        match mode {
            PermissionMode::DenyAll => Self::DenyAll,
            PermissionMode::AllowAll => Self::AllowAll,
            PermissionMode::Default => Self::Default,
            PermissionMode::Interactive => Self::Interactive,
        }
    }
}

impl From<agents_hub::PermissionMode> for PermissionMode {
    fn from(mode: agents_hub::PermissionMode) -> Self {
        match mode {
            agents_hub::PermissionMode::DenyAll => Self::DenyAll,
            agents_hub::PermissionMode::AllowAll => Self::AllowAll,
            agents_hub::PermissionMode::Default => Self::Default,
            agents_hub::PermissionMode::Interactive => Self::Interactive,
            _ => unreachable!("permission mode projection must be updated"),
        }
    }
}

/// Semantic kind of an interactive approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum ApprovalKindView {
    /// A tool invocation request.
    #[prop(rename = "tool_call")]
    ToolCall,
    /// An external execution request.
    #[prop(rename = "command_execution")]
    CommandExecution,
    /// A file change or patch application request.
    #[prop(rename = "file_change")]
    FileChange,
    /// A permissions-profile grant request.
    #[prop(rename = "permissions")]
    Permissions,
    /// A request for free-form user input.
    #[prop(rename = "user_input")]
    UserInput,
    /// A protocol-specific approval request not covered above.
    #[prop(rename = "other")]
    Other,
}

impl From<ApprovalKind> for ApprovalKindView {
    fn from(kind: ApprovalKind) -> Self {
        match kind {
            ApprovalKind::ToolCall => Self::ToolCall,
            ApprovalKind::CommandExecution => Self::CommandExecution,
            ApprovalKind::FileChange => Self::FileChange,
            ApprovalKind::Permissions => Self::Permissions,
            ApprovalKind::UserInput => Self::UserInput,
            _ => Self::Other,
        }
    }
}

/// Decision returned by an approval callback.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(tag = "kind", exact)]
#[non_exhaustive]
pub enum ApprovalDecisionView {
    /// Allow this single request.
    #[prop(rename = "allow_once")]
    AllowOnce,
    /// Allow this and matching future requests.
    #[prop(rename = "allow_always")]
    AllowAlways,
    /// Deny this single request.
    #[prop(rename = "deny_once")]
    DenyOnce,
    /// Deny this and matching future requests.
    #[prop(rename = "deny_always")]
    DenyAlways,
    /// Cancel the request or the active turn.
    #[prop(rename = "cancel")]
    Cancel,
    /// Supply human-entered input for a user-input request.
    #[prop(rename = "user_input")]
    UserInput {
        /// Text entered by the operator.
        text: String,
    },
}

impl From<ApprovalDecisionView> for ApprovalDecision {
    fn from(decision: ApprovalDecisionView) -> Self {
        match decision {
            ApprovalDecisionView::AllowOnce => Self::AllowOnce,
            ApprovalDecisionView::AllowAlways => Self::AllowAlways,
            ApprovalDecisionView::DenyOnce => Self::DenyOnce,
            ApprovalDecisionView::DenyAlways => Self::DenyAlways,
            ApprovalDecisionView::Cancel => Self::Cancel,
            ApprovalDecisionView::UserInput { text } => Self::UserInput { text },
        }
    }
}

impl From<ApprovalDecision> for ApprovalDecisionView {
    fn from(decision: ApprovalDecision) -> Self {
        match decision {
            ApprovalDecision::AllowOnce => Self::AllowOnce,
            ApprovalDecision::AllowAlways => Self::AllowAlways,
            ApprovalDecision::DenyOnce => Self::DenyOnce,
            ApprovalDecision::DenyAlways => Self::DenyAlways,
            ApprovalDecision::Cancel => Self::Cancel,
            ApprovalDecision::UserInput { text } => Self::UserInput { text },
            _ => Self::DenyOnce,
        }
    }
}

/// One selectable option offered for an approval request.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ApprovalOptionView {
    /// Protocol option identifier echoed back to the harness when selected.
    pub id: String,
    /// Human-readable label presented to the operator.
    pub label: String,
    /// Decision semantics of this option.
    pub decision: ApprovalDecisionView,
}

impl From<ApprovalOption> for ApprovalOptionView {
    fn from(option: ApprovalOption) -> Self {
        Self {
            id: option.id,
            label: option.label,
            decision: option.decision.into(),
        }
    }
}

/// One interactive approval request routed to the approval callback.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ApprovalRequestView {
    /// Protocol or harness identifier for this request.
    pub id: String,
    /// Semantic kind of action being approved.
    pub kind: ApprovalKindView,
    /// Human-readable summary of the requested action.
    pub title: String,
    /// Optional structured detail describing the requested action.
    pub detail: Option<Value>,
    /// Selectable options offered by the harness; empty when none are offered.
    pub options: Vec<ApprovalOptionView>,
}

impl From<ApprovalRequest> for ApprovalRequestView {
    fn from(request: ApprovalRequest) -> Self {
        Self {
            id: request.id,
            kind: request.kind.into(),
            title: request.title,
            detail: request.detail,
            options: request
                .options
                .into_iter()
                .map(ApprovalOptionView::from)
                .collect(),
        }
    }
}

/// Result of an approval callback: a decision or a promise settling to one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApprovalAnswer(pub ApprovalDecisionView);

impl CallbackRet for ApprovalAnswer {
    fn ts_type(types: &mut TsTypes) -> String {
        let decision = <ApprovalDecisionView as JsValue>::ts_type(types);
        format!("{decision} | Promise<{decision}>")
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        <ApprovalDecisionView as JsValue>::from_js(value).map(Self)
    }
}

/// Sandbox policy requested for an agentic session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum SandboxPolicyView {
    /// Use the host's configured sandbox behavior.
    #[prop(rename = "host_default")]
    HostDefault,
    /// Restrict writes to the host's read-only surface.
    #[prop(rename = "read_only")]
    ReadOnly,
    /// Allow writes confined to the session workspace.
    #[prop(rename = "workspace_write")]
    WorkspaceWrite,
    /// Allow unrestricted filesystem and network access.
    #[prop(rename = "full_access")]
    FullAccess,
}

impl From<CoreSandboxPolicy> for SandboxPolicyView {
    fn from(policy: CoreSandboxPolicy) -> Self {
        match policy {
            CoreSandboxPolicy::HostDefault => Self::HostDefault,
            CoreSandboxPolicy::ReadOnly => Self::ReadOnly,
            CoreSandboxPolicy::WorkspaceWrite => Self::WorkspaceWrite,
            CoreSandboxPolicy::FullAccess => Self::FullAccess,
            _ => unreachable!("sandbox policy projection must be updated"),
        }
    }
}

impl From<SandboxPolicyView> for CoreSandboxPolicy {
    fn from(policy: SandboxPolicyView) -> Self {
        match policy {
            SandboxPolicyView::HostDefault => Self::HostDefault,
            SandboxPolicyView::ReadOnly => Self::ReadOnly,
            SandboxPolicyView::WorkspaceWrite => Self::WorkspaceWrite,
            SandboxPolicyView::FullAccess => Self::FullAccess,
        }
    }
}

/// One environment variable overlaid on an agentic session; the value stays redacted in Debug output.
#[derive(Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct EnvVarView {
    /// Environment variable name.
    pub key: String,
    /// Environment variable value; never printed in Debug output.
    pub value: String,
}

impl EnvVarView {
    /// Creates one environment overlay entry.
    #[must_use]
    pub fn new(key: String, value: String) -> Self {
        Self { key, value }
    }
}

impl std::fmt::Debug for EnvVarView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EnvVarView")
            .field("key", &self.key)
            .field("value", &"[redacted]")
            .finish()
    }
}

impl From<EnvVarView> for (String, String) {
    fn from(var: EnvVarView) -> Self {
        (var.key, var.value)
    }
}

/// Exact session contract selector.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ContractView {
    /// Requested profile.
    pub profile: SessionProfileView,
    /// Optional manifest binding id selecting one binding for `profile`.
    pub binding: Option<String>,
    /// Optional permission mode for an agentic session; absent means deny all.
    pub permission_mode: Option<PermissionMode>,
    /// Working directory override for this session.
    pub cwd: Option<String>,
    /// One-turn wall-clock bound in milliseconds; interactive approval waits pause the bound while live, and non-`Timeout` cancel refusals during timeout enforcement are reported instead of `TIMEOUT`.
    pub timeout_ms: Option<u64>,
    /// Optional wall-clock bound in milliseconds for one interactive approval callback; independent of `timeout_ms` and absent means 300 seconds.
    pub approval_timeout_ms: Option<u64>,
    /// Optional model override for an agentic or structured-shot session.
    pub model: Option<ModelSelectionView>,
    /// Optional reasoning effort override without a model selection; mutually exclusive with `model.reasoning_effort`.
    pub reasoning_effort: Option<String>,
    /// Optional token identifying a prior session to resume.
    pub resume: Option<String>,
    /// Opts into a persistent driver session so `resumeToken()` can be reused; agentic sessions only.
    pub persist_session: Option<bool>,
    /// MCP servers requested for an agentic session.
    pub mcp_servers: Option<Vec<McpServerView>>,
    /// Sandbox policy requested for an agentic session; absent means host default.
    pub sandbox_policy: Option<SandboxPolicyView>,
    /// Optional system or developer instructions for an agentic session.
    pub instructions: Option<String>,
    /// Optional maximum number of turns for an agentic session.
    pub max_turns: Option<u32>,
    /// Additional environment variables overlaid on an agentic session; values stay redacted in Debug output.
    pub env: Option<Vec<EnvVarView>>,
}

impl ContractView {
    /// Creates an exact session contract.
    #[must_use]
    pub fn new(profile: SessionProfileView) -> Self {
        Self {
            profile,
            binding: None,
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            approval_timeout_ms: None,
            model: None,
            reasoning_effort: None,
            resume: None,
            persist_session: None,
            mcp_servers: None,
            sandbox_policy: None,
            instructions: None,
            max_turns: None,
            env: None,
        }
    }

    /// Replaces the requested profile.
    #[must_use]
    pub fn with_profile(mut self, profile: SessionProfileView) -> Self {
        self.profile = profile;
        self
    }

    /// Replaces the optional manifest binding id.
    #[must_use]
    pub fn with_binding(mut self, binding: Option<String>) -> Self {
        self.binding = binding;
        self
    }

    /// Replaces the optional permission mode.
    #[must_use]
    pub fn with_permission_mode(mut self, permission_mode: Option<PermissionMode>) -> Self {
        self.permission_mode = permission_mode;
        self
    }

    /// Replaces the working directory override.
    #[must_use]
    pub fn with_cwd(mut self, cwd: Option<String>) -> Self {
        self.cwd = cwd;
        self
    }

    /// Replaces the one-turn timeout in milliseconds.
    #[must_use]
    pub fn with_timeout_ms(mut self, timeout_ms: Option<u64>) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    /// Replaces the optional approval callback timeout in milliseconds.
    #[must_use]
    pub fn with_approval_timeout_ms(mut self, approval_timeout_ms: Option<u64>) -> Self {
        self.approval_timeout_ms = approval_timeout_ms;
        self
    }

    /// Replaces the optional model selection.
    #[must_use]
    pub fn with_model(mut self, model: Option<ModelSelectionView>) -> Self {
        self.model = model;
        self
    }

    /// Replaces the optional model-free reasoning effort override.
    #[must_use]
    pub fn with_reasoning_effort(mut self, reasoning_effort: Option<String>) -> Self {
        self.reasoning_effort = reasoning_effort;
        self
    }

    /// Replaces the optional resume token.
    #[must_use]
    pub fn with_resume(mut self, resume: Option<String>) -> Self {
        self.resume = resume;
        self
    }

    /// Opts into a persistent driver session.
    #[must_use]
    pub fn with_persist_session(mut self, persist_session: Option<bool>) -> Self {
        self.persist_session = persist_session;
        self
    }

    /// Replaces the optional MCP server list.
    #[must_use]
    pub fn with_mcp_servers(mut self, mcp_servers: Option<Vec<McpServerView>>) -> Self {
        self.mcp_servers = mcp_servers;
        self
    }

    /// Replaces the requested sandbox policy.
    #[must_use]
    pub fn with_sandbox_policy(mut self, sandbox_policy: Option<SandboxPolicyView>) -> Self {
        self.sandbox_policy = sandbox_policy;
        self
    }

    /// Replaces the optional session instructions.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Replaces the optional maximum number of turns.
    #[must_use]
    pub fn with_max_turns(mut self, max_turns: Option<u32>) -> Self {
        self.max_turns = max_turns;
        self
    }

    /// Replaces the optional environment overlay.
    #[must_use]
    pub fn with_env(mut self, env: Option<Vec<EnvVarView>>) -> Self {
        self.env = env;
        self
    }
}

/// One input block attached to an agentic turn.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(tag = "type", exact)]
#[non_exhaustive]
pub enum ContentBlockView {
    /// Plain UTF-8 text.
    #[prop(rename = "text")]
    Text {
        /// Text content.
        text: String,
    },
    /// Base64-encoded image bytes.
    #[prop(rename = "image_base64")]
    ImageBase64 {
        /// MIME media type, for example `image/png`.
        media_type: String,
        /// Base64-encoded image bytes.
        data: String,
    },
    /// An image referenced by a local file path.
    #[prop(rename = "image_path")]
    ImagePath {
        /// Path to the image file.
        path: String,
    },
    /// A file reference attached to the request.
    #[prop(rename = "file_ref")]
    FileRef {
        /// Path to the referenced file.
        path: String,
        /// Optional MIME type of the referenced file.
        mime_type: Option<String>,
    },
}

impl ContentBlockView {
    /// Returns whether the block carries every required payload value.
    #[must_use]
    pub(crate) fn is_valid(&self) -> bool {
        match self {
            Self::Text { .. } => true,
            Self::ImageBase64 { media_type, data } => !media_type.is_empty() && !data.is_empty(),
            Self::ImagePath { path } => !path.is_empty(),
            Self::FileRef { path, .. } => !path.is_empty(),
        }
    }
}

impl From<ContentBlockView> for ContentBlock {
    fn from(block: ContentBlockView) -> Self {
        match block {
            ContentBlockView::Text { text } => Self::Text { text },
            ContentBlockView::ImageBase64 { media_type, data } => {
                Self::ImageBase64 { media_type, data }
            }
            ContentBlockView::ImagePath { path } => Self::ImagePath { path },
            ContentBlockView::FileRef { path, mime_type } => Self::FileRef { path, mime_type },
        }
    }
}

/// Exact turn request union.
#[derive(Debug, Clone, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct TurnRequestView {
    /// Requested profile; omitted means the session's bound profile.
    pub profile: Option<SessionProfileView>,
    /// Consent destination for a sealed turn.
    pub consent: Option<DestinationView>,
    /// Prompt sent to the harness.
    pub prompt: String,
    /// Consumer output schema for a sealed or structured-shot turn.
    pub output_schema: Option<Value>,
    /// Optional caller-supplied instructions for a pure-reasoning or structured-shot turn.
    pub instructions: Option<String>,
    /// Ordered multimodal content blocks attached to an agentic turn.
    #[prop(default)]
    pub attachments: Vec<ContentBlockView>,
    /// Optional Web `AbortSignal` that cooperatively cancels the turn.
    #[prop(default)]
    pub signal: Option<AbortSignal>,
}

impl TurnRequestView {
    /// Creates one turn request.
    #[must_use]
    pub fn new(prompt: String) -> Self {
        Self {
            profile: None,
            consent: None,
            prompt,
            output_schema: None,
            instructions: None,
            attachments: Vec::new(),
            signal: None,
        }
    }

    /// Replaces the requested profile.
    #[must_use]
    pub fn with_profile(mut self, profile: Option<SessionProfileView>) -> Self {
        self.profile = profile;
        self
    }

    /// Replaces the consent destination.
    #[must_use]
    pub fn with_consent(mut self, consent: Option<DestinationView>) -> Self {
        self.consent = consent;
        self
    }

    /// Replaces the prompt.
    #[must_use]
    pub fn with_prompt(mut self, prompt: String) -> Self {
        self.prompt = prompt;
        self
    }

    /// Replaces the consumer output schema.
    #[must_use]
    pub fn with_output_schema(mut self, output_schema: Option<Value>) -> Self {
        self.output_schema = output_schema;
        self
    }

    /// Replaces the caller-supplied instructions.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Replaces the ordered multimodal attachments.
    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<ContentBlockView>) -> Self {
        self.attachments = attachments;
        self
    }

    /// Replaces the optional cancellation signal.
    #[must_use]
    pub fn with_signal(mut self, signal: Option<AbortSignal>) -> Self {
        self.signal = signal;
        self
    }
}

/// The reason a turn stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum StopReason {
    /// The model finished its turn normally.
    #[prop(rename = "end_turn")]
    EndTurn,
    /// The session reached its turn bound.
    #[prop(rename = "max_turns")]
    MaxTurns,
    /// Cancellation settled the turn.
    #[prop(rename = "cancelled")]
    Cancelled,
}

impl From<CoreStopReason> for StopReason {
    fn from(reason: CoreStopReason) -> Self {
        match reason {
            CoreStopReason::EndTurn => Self::EndTurn,
            CoreStopReason::MaxTurns => Self::MaxTurns,
            CoreStopReason::Cancelled => Self::Cancelled,
            _ => unreachable!("stop reason projection must be updated"),
        }
    }
}

/// Stable final stop information.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct StopView {
    /// Stop reason variant name.
    pub reason: StopReason,
}

/// Reported token usage for a completed turn or a live mid-turn snapshot.
#[derive(Debug, Clone, Copy, PartialEq, JsObject)]
#[prop(exact)]
pub struct UsageView {
    /// Input tokens consumed.
    pub input_tokens: u64,
    /// Output tokens produced.
    pub output_tokens: u64,
    /// Prompt cache read tokens reported by the harness.
    pub cache_read_tokens: Option<u64>,
    /// Prompt cache write tokens reported by the harness.
    pub cache_write_tokens: Option<u64>,
    /// Reasoning tokens reported by the harness.
    pub reasoning_tokens: Option<u64>,
    /// Reported cost in USD.
    pub cost_usd: Option<f64>,
    /// Tokens currently occupying the context window.
    pub context_window_used: Option<u64>,
    /// Total context window size in tokens.
    pub context_window_size: Option<u64>,
}

/// Exactly one final turn outcome.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
pub struct TurnOutcomeView {
    /// Stable stop information.
    pub stop: StopView,
    /// Token usage when the transport reported it.
    pub usage: Option<UsageView>,
}

/// Outcome and reclaim proof returned by `runOnce`.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct RunOnceResultView {
    /// Final turn outcome.
    pub outcome: TurnOutcomeView,
    /// Reclaim proof from closing the session after the turn.
    pub proof: ReclaimProofView,
}

impl From<TurnOutcome> for TurnOutcomeView {
    fn from(outcome: TurnOutcome) -> Self {
        Self {
            stop: StopView {
                reason: outcome.stop.into(),
            },
            usage: outcome.usage.map(UsageView::from),
        }
    }
}

impl From<Usage> for UsageView {
    fn from(usage: Usage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            cost_usd: usage.cost_usd,
            context_window_used: usage.context_window_used,
            context_window_size: usage.context_window_size,
        }
    }
}

/// Why the tree is being reclaimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum ReclaimReason {
    /// The caller cancelled the session.
    #[prop(rename = "cancelled")]
    Cancelled,
    /// The operation deadline elapsed.
    #[prop(rename = "timeout")]
    Timeout,
    /// The session is shutting down.
    #[prop(rename = "shutdown")]
    Shutdown,
}

impl From<CoreReclaimReason> for ReclaimReason {
    fn from(reason: CoreReclaimReason) -> Self {
        match reason {
            CoreReclaimReason::Cancelled => Self::Cancelled,
            CoreReclaimReason::Timeout => Self::Timeout,
            CoreReclaimReason::Shutdown => Self::Shutdown,
            _ => unreachable!("reclaim reason projection must be updated"),
        }
    }
}

/// Fact 1: the leader itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum LeaderExit {
    /// The leader could not be observed (or was still alive).
    #[prop(rename = "not_observed")]
    NotObserved,
    /// The leader exited and was reaped during reclaim.
    #[prop(rename = "exited")]
    Exited,
    /// The leader was already gone before reclaim observed it.
    #[prop(rename = "gone")]
    Gone,
}

impl From<CoreLeaderExit> for LeaderExit {
    fn from(exit: CoreLeaderExit) -> Self {
        match exit {
            CoreLeaderExit::NotObserved => Self::NotObserved,
            CoreLeaderExit::Exited => Self::Exited,
            CoreLeaderExit::Gone => Self::Gone,
            _ => unreachable!("leader exit projection must be updated"),
        }
    }
}

/// Fact 2: every descendant in the group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum TreeExit {
    /// No member of the group remains.
    #[prop(rename = "gone")]
    Gone,
    /// Only unreaped zombies remain; counts as gone.
    #[prop(rename = "zombies_only")]
    ZombiesOnly,
    /// Live members remain; evidence is kept.
    #[prop(rename = "alive")]
    Alive,
    /// The platform cannot prove the tree exit.
    #[prop(rename = "unverified")]
    Unverified,
}

impl From<&CoreTreeExit> for TreeExit {
    fn from(exit: &CoreTreeExit) -> Self {
        match exit {
            CoreTreeExit::Gone => Self::Gone,
            CoreTreeExit::ZombiesOnly => Self::ZombiesOnly,
            CoreTreeExit::Alive { .. } => Self::Alive,
            CoreTreeExit::Unverified => Self::Unverified,
            _ => unreachable!("tree exit projection must be updated"),
        }
    }
}

/// Fact 3: the handed-in abort observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum AbortObservation {
    /// No abort was requested.
    #[prop(rename = "not_requested")]
    NotRequested,
    /// An abort was requested by the caller.
    #[prop(rename = "requested")]
    Requested,
    /// Deprecated: legacy literal retained for 0.5.0 NSHM union compatibility;
    /// the kernel never emits this state.
    #[prop(rename = "observed")]
    Observed,
}

impl From<CoreAbortObservation> for AbortObservation {
    fn from(observation: CoreAbortObservation) -> Self {
        match observation {
            CoreAbortObservation::NotRequested => Self::NotRequested,
            CoreAbortObservation::Requested => Self::Requested,
            _ => unreachable!("abort observation projection must be updated"),
        }
    }
}

/// Fact 4: the cleanup result of the ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum Cleanup {
    /// Cleanup finished.
    #[prop(rename = "done")]
    Done,
    /// Cleanup could not be completed or proven.
    #[prop(rename = "failed")]
    Failed,
    /// Deprecated: legacy literal retained for 0.5.0 NSHM union compatibility;
    /// the kernel never emits this state.
    #[prop(rename = "skipped")]
    Skipped,
    /// Nothing was started, so no cleanup was needed.
    #[prop(rename = "not_needed")]
    NotNeeded,
}

impl From<&CoreCleanup> for Cleanup {
    fn from(cleanup: &CoreCleanup) -> Self {
        match cleanup {
            CoreCleanup::Done { .. } => Self::Done,
            CoreCleanup::Failed { .. } => Self::Failed,
            CoreCleanup::NotNeeded => Self::NotNeeded,
            _ => unreachable!("cleanup projection must be updated"),
        }
    }
}

/// The refusal-facing classification derived from a proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum ReclaimClass {
    /// The tree was reclaimed.
    #[prop(rename = "reclaimed")]
    Reclaimed,
    /// Reclaim ran for a cancellation.
    #[prop(rename = "cancelled")]
    Cancelled,
    /// Reclaim ran for a timeout.
    #[prop(rename = "timeout")]
    Timeout,
    /// Descendants survived reclaim.
    #[prop(rename = "descendants_alive")]
    DescendantsAlive,
    /// Reclaim could not be proven.
    #[prop(rename = "unverified")]
    Unverified,
}

impl From<CoreReclaimClass> for ReclaimClass {
    fn from(class: CoreReclaimClass) -> Self {
        match class {
            CoreReclaimClass::Reclaimed => Self::Reclaimed,
            CoreReclaimClass::Cancelled => Self::Cancelled,
            CoreReclaimClass::Timeout => Self::Timeout,
            CoreReclaimClass::DescendantsAlive => Self::DescendantsAlive,
            CoreReclaimClass::Unverified => Self::Unverified,
            _ => unreachable!("reclaim class projection must be updated"),
        }
    }
}

/// Reclaim facts without process names or identities.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ReclaimProofView {
    /// Why reclaim was requested.
    pub reason: ReclaimReason,
    /// Separate leader-exit observation.
    pub leader_exit: LeaderExit,
    /// Separate tree-exit observation.
    pub tree_exit: TreeExit,
    /// Number of surviving descendants.
    pub survivors: usize,
    /// Abort observation.
    pub abort: AbortObservation,
    /// Cleanup observation.
    pub cleanup: Cleanup,
    /// Whether reclaim escalated to SIGKILL.
    pub escalated_to_kill: bool,
    /// Evidence class.
    pub class: ReclaimClass,
}

impl From<ReclaimProof> for ReclaimProofView {
    fn from(proof: ReclaimProof) -> Self {
        let survivors = match &proof.tree_exit {
            CoreTreeExit::Alive { survivors } => survivors.len(),
            _ => 0,
        };
        let escalated_to_kill = match proof.cleanup {
            CoreCleanup::Done { escalated_to_kill } => escalated_to_kill,
            _ => false,
        };
        Self {
            reason: proof.reason.into(),
            leader_exit: proof.leader_exit.into(),
            tree_exit: TreeExit::from(&proof.tree_exit),
            survivors,
            abort: proof.abort.into(),
            cleanup: Cleanup::from(&proof.cleanup),
            escalated_to_kill,
            class: proof.class().into(),
        }
    }
}

/// A stable refusal code exposed as a string literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum RefusalCode {
    /// The runtime is not installed.
    #[prop(rename = "NOT_INSTALLED")]
    NotInstalled,
    /// Runtime probing failed.
    #[prop(rename = "PROBE_FAILED")]
    ProbeFailed,
    /// The host cannot authenticate with its own stored configuration.
    #[prop(rename = "HOST_AUTH_UNAVAILABLE")]
    HostAuthUnavailable,
    /// The runtime file is not trusted.
    #[prop(rename = "UNTRUSTED_FILE")]
    UntrustedFile,
    /// The runtime handle is unknown.
    #[prop(rename = "UNKNOWN_RUNTIME")]
    UnknownRuntime,
    /// The capability is unsupported.
    #[prop(rename = "UNSUPPORTED")]
    Unsupported,
    /// The capability is unproven.
    #[prop(rename = "CAPABILITY_UNPROVEN")]
    CapabilityUnproven,
    /// Consent is missing.
    #[prop(rename = "CONSENT_MISSING")]
    ConsentMissing,
    /// Prelude state is missing.
    #[prop(rename = "PRELUDE_STATE_MISSING")]
    PreludeStateMissing,
    /// The sealed system prompt is not empty.
    #[prop(rename = "SEAL_SYSTEM_PROMPT_NOT_EMPTY")]
    SealSystemPromptNotEmpty,
    /// The sealed tool surface is not empty.
    #[prop(rename = "SEAL_TOOLS_NOT_EMPTY")]
    SealToolsNotEmpty,
    /// The sealed history is not empty.
    #[prop(rename = "SEAL_HISTORY_NOT_EMPTY")]
    SealHistoryNotEmpty,
    /// The session model is unreadable.
    #[prop(rename = "PRELUDE_MODEL_UNREADABLE")]
    PreludeModelUnreadable,
    /// The model list is not pinned.
    #[prop(rename = "PRELUDE_MODEL_LIST_NOT_PINNED")]
    PreludeModelListNotPinned,
    /// The destination differs from consent.
    #[prop(rename = "DESTINATION_CHANGED")]
    DestinationChanged,
    /// The upstream differs from consent.
    #[prop(rename = "UPSTREAM_CHANGED")]
    UpstreamChanged,
    /// The runtime failed to start.
    #[prop(rename = "SPAWN_FAILED")]
    SpawnFailed,
    /// The runtime protocol failed.
    #[prop(rename = "PROTOCOL_ERROR")]
    ProtocolError,
    /// The deadline elapsed.
    #[prop(rename = "TIMEOUT")]
    Timeout,
    /// Work was cancelled.
    #[prop(rename = "CANCELLED")]
    Cancelled,
    /// Descendants survived reclaim.
    #[prop(rename = "DESCENDANTS_ALIVE")]
    DescendantsAlive,
    /// Reclaim is unverified.
    #[prop(rename = "RECLAIM_UNVERIFIED")]
    ReclaimUnverified,
    /// Input is invalid.
    #[prop(rename = "INVALID_INPUT")]
    InvalidInput,
    /// The handle is closed.
    #[prop(rename = "HANDLE_CLOSED")]
    HandleClosed,
    /// An internal error occurred.
    #[prop(rename = "INTERNAL")]
    Internal,
    /// The upstream provider rate-limited the request.
    #[prop(rename = "RATE_LIMITED")]
    RateLimited,
    /// The upstream provider quota is exhausted.
    #[prop(rename = "QUOTA_EXCEEDED")]
    QuotaExceeded,
    /// The requested model is unavailable at the destination.
    #[prop(rename = "MODEL_NOT_FOUND")]
    ModelNotFound,
    /// The request exceeded the model context window.
    #[prop(rename = "CONTEXT_OVERFLOW")]
    ContextOverflow,
}

impl RefusalCode {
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

    pub(crate) fn from_refusal(refusal: Refusal) -> Option<Self> {
        Some(match refusal {
            Refusal::NotInstalled => Self::NotInstalled,
            Refusal::ProbeFailed => Self::ProbeFailed,
            Refusal::HostAuthUnavailable => Self::HostAuthUnavailable,
            Refusal::UntrustedFile => Self::UntrustedFile,
            Refusal::UnknownRuntime => Self::UnknownRuntime,
            Refusal::Unsupported => Self::Unsupported,
            Refusal::CapabilityUnproven => Self::CapabilityUnproven,
            Refusal::ConsentMissing => Self::ConsentMissing,
            Refusal::PreludeStateMissing => Self::PreludeStateMissing,
            Refusal::SealSystemPromptNotEmpty => Self::SealSystemPromptNotEmpty,
            Refusal::SealToolsNotEmpty => Self::SealToolsNotEmpty,
            Refusal::SealHistoryNotEmpty => Self::SealHistoryNotEmpty,
            Refusal::PreludeModelUnreadable => Self::PreludeModelUnreadable,
            Refusal::PreludeModelListNotPinned => Self::PreludeModelListNotPinned,
            Refusal::DestinationChanged => Self::DestinationChanged,
            Refusal::UpstreamChanged => Self::UpstreamChanged,
            Refusal::SpawnFailed => Self::SpawnFailed,
            Refusal::ProtocolError => Self::ProtocolError,
            Refusal::Timeout => Self::Timeout,
            Refusal::Cancelled => Self::Cancelled,
            Refusal::DescendantsAlive => Self::DescendantsAlive,
            Refusal::ReclaimUnverified => Self::ReclaimUnverified,
            Refusal::InvalidInput => Self::InvalidInput,
            Refusal::HandleClosed => Self::HandleClosed,
            Refusal::Internal => Self::Internal,
            Refusal::RateLimited => Self::RateLimited,
            Refusal::QuotaExceeded => Self::QuotaExceeded,
            Refusal::ModelNotFound => Self::ModelNotFound,
            Refusal::ContextOverflow => Self::ContextOverflow,
            _ => return None,
        })
    }
}

/// Capabilities a driver can prove at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
pub struct CapabilityView {
    /// Text deltas can be streamed.
    pub streaming: bool,
    /// Cancellation can be requested.
    pub cancel: bool,
    /// The driver enforces the static permission mode; `AllowAll` requires it.
    pub permission_policy: bool,
    /// MCP servers can be injected.
    pub mcp_injection: bool,
    /// A prior session can be resumed.
    pub resume: bool,
}

impl From<Capabilities> for CapabilityView {
    fn from(capabilities: Capabilities) -> Self {
        Self {
            streaming: capabilities.streaming,
            cancel: capabilities.cancel,
            permission_policy: capabilities.permission_policy,
            mcp_injection: capabilities.mcp_injection,
            resume: capabilities.resume,
        }
    }
}

/// What a driver can prove about one capability on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum CapabilitySupport {
    /// The driver implements the behavior over its runtime protocol today.
    #[prop(rename = "supported")]
    Supported,
    /// The runtime protocol offers a surface this driver does not implement yet.
    #[prop(rename = "not_implemented")]
    NotImplemented,
    /// The runtime protocol cannot prove or carry the capability.
    #[prop(rename = "protocol_unsupported")]
    ProtocolUnsupported,
    /// Declared by the driver but not confirmed on this host.
    #[prop(rename = "unobserved")]
    Unobserved,
}

/// Host authentication readiness observed for a runtime binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum HostAuthStatus {
    /// No host authentication evidence has been observed.
    #[prop(rename = "unobserved")]
    Unobserved,
    /// The host authentication path is ready.
    #[prop(rename = "ready")]
    Ready,
    /// Host authentication was observed and is unavailable.
    #[prop(rename = "unavailable")]
    Unavailable,
}

impl From<agents_hub::HostAuthStatus> for HostAuthStatus {
    fn from(status: agents_hub::HostAuthStatus) -> Self {
        match status {
            agents_hub::HostAuthStatus::Unobserved => Self::Unobserved,
            agents_hub::HostAuthStatus::Ready => Self::Ready,
            agents_hub::HostAuthStatus::Unavailable => Self::Unavailable,
            _ => Self::Unobserved,
        }
    }
}

/// Per-capability support levels for one driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, JsObject)]
#[prop(exact)]
pub struct CapabilitySupportView {
    /// Text deltas can be streamed.
    pub streaming: CapabilitySupport,
    /// Cancellation can be requested.
    pub cancel: CapabilitySupport,
    /// The driver enforces the static permission mode; `AllowAll` requires `Supported`.
    pub permission_policy: CapabilitySupport,
    /// MCP servers can be injected.
    pub mcp_injection: CapabilitySupport,
    /// A prior session can be resumed.
    pub resume: CapabilitySupport,
}

pub(crate) fn capability_support(level: agents_hub::CapabilitySupport) -> CapabilitySupport {
    match level {
        agents_hub::CapabilitySupport::Supported => CapabilitySupport::Supported,
        agents_hub::CapabilitySupport::NotImplemented => CapabilitySupport::NotImplemented,
        agents_hub::CapabilitySupport::ProtocolUnsupported => {
            CapabilitySupport::ProtocolUnsupported
        }
        agents_hub::CapabilitySupport::Unobserved => CapabilitySupport::Unobserved,
        _ => CapabilitySupport::Unobserved,
    }
}

impl From<CapabilitySupportSet> for CapabilitySupportView {
    fn from(support: CapabilitySupportSet) -> Self {
        Self {
            streaming: capability_support(support.streaming),
            cancel: capability_support(support.cancel),
            permission_policy: capability_support(support.permission_policy),
            mcp_injection: capability_support(support.mcp_injection),
            resume: capability_support(support.resume),
        }
    }
}

/// An opaque runtime token without host details.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct RuntimeView {
    /// The opaque runtime token.
    pub handle: String,
    /// Opaque manifest entry identifier.
    pub entry: String,
}

/// Whether a provider is reported by the runtime or managed by the host account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum ProviderKind {
    /// A real provider reported by the runtime.
    #[prop(rename = "real")]
    Real,
    /// The host's single account-managed destination.
    #[prop(rename = "host_managed")]
    HostManaged,
}

impl From<CoreProviderKind> for ProviderKind {
    fn from(kind: CoreProviderKind) -> Self {
        match kind {
            CoreProviderKind::Real => Self::Real,
            CoreProviderKind::HostManaged => Self::HostManaged,
            _ => Self::Real,
        }
    }
}

/// What a host can list for a model catalog binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum CatalogTier {
    /// A readable catalog is available.
    #[prop(rename = "catalog")]
    Catalog,
    /// Only the runtime's default destination is known.
    #[prop(rename = "default_only")]
    DefaultOnly,
    /// Models are advertised only inside an open session.
    #[prop(rename = "session_advertised")]
    SessionAdvertised,
    /// No catalog listing is available.
    #[prop(rename = "unavailable")]
    Unavailable,
}

impl From<CoreCatalogTier> for CatalogTier {
    fn from(tier: CoreCatalogTier) -> Self {
        match tier {
            CoreCatalogTier::Catalog => Self::Catalog,
            CoreCatalogTier::DefaultOnly => Self::DefaultOnly,
            CoreCatalogTier::SessionAdvertised => Self::SessionAdvertised,
            CoreCatalogTier::Unavailable => Self::Unavailable,
            _ => Self::Unavailable,
        }
    }
}

/// Why a host has its catalog tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum CatalogReason {
    /// No catalog recipe is declared or supplied.
    #[prop(rename = "no_recipe")]
    NoRecipe,
    /// No registered driver serves the catalog binding.
    #[prop(rename = "driver_not_registered")]
    DriverNotRegistered,
    /// The driver does not accept the declared catalog source.
    #[prop(rename = "source_unsupported")]
    SourceUnsupported,
    /// Discovery did not produce a verified runtime.
    #[prop(rename = "runtime_unverified")]
    RuntimeUnverified,
    /// The protocol has no listing, headless or in-session.
    #[prop(rename = "protocol_has_no_listing")]
    ProtocolHasNoListing,
}

impl From<CoreCatalogReason> for CatalogReason {
    fn from(reason: CoreCatalogReason) -> Self {
        match reason {
            CoreCatalogReason::NoRecipe => Self::NoRecipe,
            CoreCatalogReason::DriverNotRegistered => Self::DriverNotRegistered,
            CoreCatalogReason::SourceUnsupported => Self::SourceUnsupported,
            CoreCatalogReason::RuntimeUnverified => Self::RuntimeUnverified,
            CoreCatalogReason::ProtocolHasNoListing => Self::ProtocolHasNoListing,
            _ => Self::NoRecipe,
        }
    }
}

/// One provider and its models in a runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ProviderView {
    /// Provider identifier.
    pub id: String,
    /// Models served by the provider.
    pub models: Vec<ModelView>,
    /// Whether this is a real runtime provider or a host-managed destination.
    pub kind: ProviderKind,
    /// Human-readable provider name.
    pub display_name: Option<String>,
    /// Provider type as reported by the runtime.
    pub provider_type: Option<String>,
    /// Upstream base URL reported for this provider.
    pub base_url: Option<String>,
    /// Whether the runtime marks this provider as default.
    pub is_default: bool,
    /// Whether the consumer may override this provider's destination fields.
    pub can_edit: bool,
}

/// One model entry in a runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ModelView {
    /// Exact model identifier.
    pub model_id: String,
    /// Provider that advertises this model when the runtime reports one.
    pub provider: Option<String>,
    /// API protocol identifier when the runtime reports one.
    pub api: Option<String>,
    /// Upstream base URL when the runtime reports one.
    pub base_url: Option<String>,
    /// Human-readable model name.
    pub display_name: Option<String>,
    /// Model description.
    pub description: Option<String>,
    /// Whether the runtime marks this model as default.
    pub is_default: bool,
    /// Context window size in tokens.
    pub context_window: Option<u64>,
    /// Maximum output tokens.
    pub max_output_tokens: Option<u64>,
    /// Model capability labels.
    pub capabilities: Vec<String>,
    /// Accepted input modalities.
    pub input_modalities: Vec<String>,
    /// Supported reasoning efforts.
    pub reasoning_efforts: Vec<String>,
    /// Default reasoning effort.
    pub default_reasoning_effort: Option<String>,
    /// Service tiers reported for the model.
    pub service_tiers: Vec<String>,
    /// Upgrade target reported for the model.
    pub upgrade: Option<String>,
}

/// Opaque provider and model catalog for one runtime.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct ModelCatalogView {
    /// Providers in runtime order.
    pub providers: Vec<ProviderView>,
    /// Where the catalog was read from.
    pub source: CatalogSource,
    /// Whether the consumer may supply provider, API or base URL overrides.
    pub customizable: bool,
    /// Why the catalog is read-only; absent when customizable.
    pub readonly_reason: Option<String>,
    /// Harness entry identifier this catalog belongs to.
    pub harness_id: String,
    /// Runtime default provider identifier.
    pub default_provider: Option<String>,
    /// Runtime default model identifier.
    pub default_model: Option<String>,
    /// Count of providers and models removed by sanitization.
    pub dropped_count: usize,
}

impl ProviderView {
    /// Creates one provider view.
    #[must_use]
    pub fn new(id: String, models: Vec<ModelView>) -> Self {
        Self {
            id,
            models,
            kind: ProviderKind::Real,
            display_name: None,
            provider_type: None,
            base_url: None,
            is_default: false,
            can_edit: false,
        }
    }
}

impl ModelView {
    /// Creates one model view.
    #[must_use]
    pub fn new(model_id: String, api: Option<String>, base_url: Option<String>) -> Self {
        Self {
            model_id,
            provider: None,
            api,
            base_url,
            display_name: None,
            description: None,
            is_default: false,
            context_window: None,
            max_output_tokens: None,
            capabilities: Vec::new(),
            input_modalities: Vec::new(),
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            service_tiers: Vec::new(),
            upgrade: None,
        }
    }
}

impl ModelCatalogView {
    /// Creates one opaque catalog view.
    #[must_use]
    pub fn new(
        providers: Vec<ProviderView>,
        source: CatalogSource,
        customizable: bool,
        readonly_reason: Option<String>,
    ) -> Self {
        Self {
            providers,
            source,
            customizable,
            readonly_reason,
            harness_id: String::new(),
            default_provider: None,
            default_model: None,
            dropped_count: 0,
        }
    }
}

impl From<ModelInfo> for ModelView {
    fn from(model: ModelInfo) -> Self {
        Self {
            model_id: model.model_id,
            provider: model.provider,
            api: model.api,
            base_url: model.base_url,
            display_name: model.display_name,
            description: model.description,
            is_default: model.is_default,
            context_window: model.context_window,
            max_output_tokens: model.max_output_tokens,
            capabilities: model.capabilities,
            input_modalities: model.input_modalities,
            reasoning_efforts: model.reasoning_efforts,
            default_reasoning_effort: model.default_reasoning_effort,
            service_tiers: model.service_tiers,
            upgrade: model.upgrade,
        }
    }
}

impl From<ProviderInfo> for ProviderView {
    fn from(provider: ProviderInfo) -> Self {
        Self {
            id: provider.id,
            models: provider.models.into_iter().map(Into::into).collect(),
            kind: provider.kind.into(),
            display_name: provider.display_name,
            provider_type: provider.provider_type,
            base_url: provider.base_url,
            is_default: provider.is_default,
            can_edit: provider.can_edit,
        }
    }
}

impl From<ModelCatalog> for ModelCatalogView {
    fn from(catalog: ModelCatalog) -> Self {
        let catalog = catalog.sanitized();
        Self {
            providers: catalog.providers.into_iter().map(Into::into).collect(),
            source: catalog.source.into(),
            customizable: catalog.customizable,
            readonly_reason: catalog.readonly_reason,
            harness_id: catalog.harness_id,
            default_provider: catalog.default_provider,
            default_model: catalog.default_model,
            dropped_count: catalog.dropped_count,
        }
    }
}

/// Whether a harness icon comes from a bundled asset or a monogram fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum HarnessIconKind {
    /// Bundled official SVG asset.
    #[prop(rename = "official")]
    Official,
    /// Deterministic initials fallback.
    #[prop(rename = "fallback")]
    Fallback,
}

impl From<CoreHarnessIconKind> for HarnessIconKind {
    fn from(kind: CoreHarnessIconKind) -> Self {
        match kind {
            CoreHarnessIconKind::Official => Self::Official,
            CoreHarnessIconKind::Fallback => Self::Fallback,
            _ => Self::Fallback,
        }
    }
}

/// SVG fill rule for one icon path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum IconFillRule {
    /// Non-zero winding fill rule (`nonzero`).
    #[prop(rename = "nonzero")]
    NonZero,
    /// Even-odd fill rule (`evenodd`).
    #[prop(rename = "evenodd")]
    EvenOdd,
}

impl From<CoreIconFillRule> for IconFillRule {
    fn from(rule: CoreIconFillRule) -> Self {
        match rule {
            CoreIconFillRule::NonZero => Self::NonZero,
            CoreIconFillRule::EvenOdd => Self::EvenOdd,
            _ => Self::NonZero,
        }
    }
}

/// Light and dark accent colors for a harness brand.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct AccentColorView {
    /// Accent color for light backgrounds.
    pub light: String,
    /// Accent color for dark backgrounds.
    pub dark: String,
}

impl From<CoreAccentColor> for AccentColorView {
    fn from(color: CoreAccentColor) -> Self {
        Self {
            light: color.light,
            dark: color.dark,
        }
    }
}

/// One SVG path element extracted from a harness icon asset.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct IconPathView {
    /// Path geometry `d` attribute.
    pub d: String,
    /// Effective fill rule after inheriting from the root `<svg>` element.
    pub fill_rule: IconFillRule,
    /// Whether a stroke is requested on the path.
    pub stroke: bool,
    /// Effective stroke width in viewBox units, if declared.
    pub stroke_width: Option<f32>,
}

impl From<CoreIconPath> for IconPathView {
    fn from(path: CoreIconPath) -> Self {
        Self {
            d: path.d,
            fill_rule: path.fill_rule.into(),
            stroke: path.stroke,
            stroke_width: path.stroke_width,
        }
    }
}

/// Parsed icon for a harness, either an official SVG asset or a fallback.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct HarnessIconView {
    /// Asset or fallback origin.
    pub kind: HarnessIconKind,
    /// SVG viewBox coordinate space, e.g. `0 0 24 24`.
    pub view_box: String,
    /// Parsed path elements; empty for monogram fallbacks.
    pub paths: Vec<IconPathView>,
    /// Exact SVG asset text for official icons; empty for fallbacks.
    pub svg: String,
    /// One- or two-character monogram for fallback icons.
    pub initials: Option<String>,
}

impl From<CoreHarnessIcon> for HarnessIconView {
    fn from(icon: CoreHarnessIcon) -> Self {
        Self {
            kind: icon.kind.into(),
            view_box: icon.view_box,
            paths: icon.paths.into_iter().map(Into::into).collect(),
            svg: icon.svg,
            initials: icon.initials,
        }
    }
}

/// Static presentation metadata for one harness entry.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct HarnessCatalogEntryView {
    /// Canonical manifest id.
    pub id: String,
    /// Human display name.
    pub display_name: String,
    /// Short brand name.
    pub short_name: String,
    /// Vendor or maintainer label.
    pub vendor: String,
    /// Manifest aliases.
    pub aliases: Vec<String>,
    /// Documentation homepage.
    pub homepage: String,
    /// Optional sign-in hint.
    pub login_hint: Option<String>,
    /// Optional installation hint.
    pub install_hint: Option<String>,
    /// Transport kinds declared across bindings, in manifest order.
    pub transports: Vec<String>,
    /// Profiles declared across bindings, in manifest order.
    pub profiles: Vec<String>,
    /// Light and dark accent colors.
    pub accent_color: AccentColorView,
    /// Official or fallback icon kind.
    pub icon_kind: HarnessIconKind,
    /// Whether a bundled official icon asset exists.
    pub has_official_icon: bool,
}

impl From<HarnessPresentation> for HarnessCatalogEntryView {
    fn from(presentation: HarnessPresentation) -> Self {
        Self {
            id: presentation.id,
            display_name: presentation.display_name,
            short_name: presentation.short_name,
            vendor: presentation.vendor,
            aliases: presentation.aliases,
            homepage: presentation.homepage,
            login_hint: presentation.login_hint,
            install_hint: presentation.install_hint,
            transports: presentation.transports,
            profiles: presentation.profiles,
            accent_color: presentation.accent_color.into(),
            icon_kind: presentation.icon_kind.into(),
            has_official_icon: presentation.has_official_icon,
        }
    }
}

/// Concrete sanitized reason an executable failed trust validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum TrustFailureReason {
    /// File metadata could not be read.
    #[prop(rename = "unreadable")]
    Unreadable,
    /// The path is not a regular file.
    #[prop(rename = "not_regular_file")]
    NotRegularFile,
    /// The file has no executable permission bit.
    #[prop(rename = "not_executable")]
    NotExecutable,
    /// The file is world writable.
    #[prop(rename = "world_writable")]
    WorldWritable,
    /// The file is owned by neither root nor the caller.
    #[prop(rename = "foreign_owner")]
    ForeignOwner,
    /// File identity could not be observed after canonicalization.
    #[prop(rename = "identity_unobservable")]
    IdentityUnobservable,
    /// File identity no longer matches verification.
    #[prop(rename = "identity_changed")]
    IdentityChanged,
    /// A shebang interpreter chain exceeds four files.
    #[prop(rename = "shebang_chain_too_deep")]
    ShebangChainTooDeep,
    /// A shebang line exceeds 4096 bytes.
    #[prop(rename = "shebang_line_too_long")]
    ShebangLineTooLong,
    /// A shebang line is not valid UTF-8.
    #[prop(rename = "shebang_not_utf8")]
    ShebangNotUtf8,
    /// A shebang line has no interpreter.
    #[prop(rename = "empty_shebang")]
    EmptyShebang,
    /// A shebang interpreter path is not absolute.
    #[prop(rename = "shebang_not_absolute")]
    ShebangNotAbsolute,
    /// The Windows security descriptor or DACL could not be read.
    #[prop(rename = "dacl_unreadable")]
    DaclUnreadable,
    /// The Windows DACL grants write access to an untrusted trustee.
    #[prop(rename = "untrusted_dacl")]
    UntrustedDacl,
    /// The Windows file owner is not a trusted owner.
    #[prop(rename = "untrusted_owner")]
    UntrustedOwner,
    /// This platform cannot evaluate executable trust.
    #[prop(rename = "unsupported_platform")]
    UnsupportedPlatform,
}

impl TrustFailureReason {
    /// Returns the stable snake_case literal for this reason.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::NotRegularFile => "not_regular_file",
            Self::NotExecutable => "not_executable",
            Self::WorldWritable => "world_writable",
            Self::ForeignOwner => "foreign_owner",
            Self::IdentityUnobservable => "identity_unobservable",
            Self::IdentityChanged => "identity_changed",
            Self::ShebangChainTooDeep => "shebang_chain_too_deep",
            Self::ShebangLineTooLong => "shebang_line_too_long",
            Self::ShebangNotUtf8 => "shebang_not_utf8",
            Self::EmptyShebang => "empty_shebang",
            Self::ShebangNotAbsolute => "shebang_not_absolute",
            Self::DaclUnreadable => "dacl_unreadable",
            Self::UntrustedDacl => "untrusted_dacl",
            Self::UntrustedOwner => "untrusted_owner",
            Self::UnsupportedPlatform => "unsupported_platform",
        }
    }

    /// Parses one stable snake_case literal, rejecting unknown input.
    #[must_use]
    pub fn parse(literal: &str) -> Option<Self> {
        Some(match literal {
            "unreadable" => Self::Unreadable,
            "not_regular_file" => Self::NotRegularFile,
            "not_executable" => Self::NotExecutable,
            "world_writable" => Self::WorldWritable,
            "foreign_owner" => Self::ForeignOwner,
            "identity_unobservable" => Self::IdentityUnobservable,
            "identity_changed" => Self::IdentityChanged,
            "shebang_chain_too_deep" => Self::ShebangChainTooDeep,
            "shebang_line_too_long" => Self::ShebangLineTooLong,
            "shebang_not_utf8" => Self::ShebangNotUtf8,
            "empty_shebang" => Self::EmptyShebang,
            "shebang_not_absolute" => Self::ShebangNotAbsolute,
            "dacl_unreadable" => Self::DaclUnreadable,
            "untrusted_dacl" => Self::UntrustedDacl,
            "untrusted_owner" => Self::UntrustedOwner,
            "unsupported_platform" => Self::UnsupportedPlatform,
            _ => return None,
        })
    }
}

/// How a caller can recover from a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum RecoveryClass {
    /// Retry the same operation, optionally after a short delay.
    #[prop(rename = "retry")]
    Retry,
    /// Correct caller input, consent, or options before retrying.
    #[prop(rename = "caller_action")]
    CallerAction,
    /// Wait for an external state change such as installation, login, or quota reset.
    #[prop(rename = "external_action")]
    ExternalAction,
    /// The refusal is permanent for this runtime or handle.
    #[prop(rename = "permanent")]
    Permanent,
}

impl From<CoreRecoveryClass> for RecoveryClass {
    fn from(class: CoreRecoveryClass) -> Self {
        match class {
            CoreRecoveryClass::Retry => Self::Retry,
            CoreRecoveryClass::CallerAction => Self::CallerAction,
            CoreRecoveryClass::ExternalAction => Self::ExternalAction,
            CoreRecoveryClass::Permanent => Self::Permanent,
            // Unknown future classes stay non-retryable until projected.
            _ => Self::Permanent,
        }
    }
}

/// Stable lifecycle stage where a refusal occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum FailureStage {
    /// Harness discovery.
    #[prop(rename = "discovery")]
    Discovery,
    /// Executable trust verification.
    #[prop(rename = "trust")]
    Trust,
    /// Process spawn.
    #[prop(rename = "spawn")]
    Spawn,
    /// Runtime startup before the first protocol frame.
    #[prop(rename = "startup")]
    Startup,
    /// Protocol initialize handshake.
    #[prop(rename = "initialize")]
    Initialize,
    /// Session creation, load, or resume.
    #[prop(rename = "session_new")]
    SessionNew,
    /// Host authentication check.
    #[prop(rename = "auth_check")]
    AuthCheck,
    /// Prelude and attestation sealing.
    #[prop(rename = "prelude_seal")]
    PreludeSeal,
    /// Prompt dispatch.
    #[prop(rename = "prompt_dispatch")]
    PromptDispatch,
    /// Streaming turn frames.
    #[prop(rename = "stream")]
    Stream,
    /// Approval routing.
    #[prop(rename = "approval")]
    Approval,
    /// Cooperative cancellation.
    #[prop(rename = "cancel")]
    Cancel,
    /// Process-tree reclaim.
    #[prop(rename = "reclaim")]
    Reclaim,
    /// Model catalog query.
    #[prop(rename = "catalog")]
    Catalog,
}

impl From<CoreFailureStage> for FailureStage {
    fn from(stage: CoreFailureStage) -> Self {
        match stage {
            CoreFailureStage::Discovery => Self::Discovery,
            CoreFailureStage::Trust => Self::Trust,
            CoreFailureStage::Spawn => Self::Spawn,
            CoreFailureStage::Startup => Self::Startup,
            CoreFailureStage::Initialize => Self::Initialize,
            CoreFailureStage::SessionNew => Self::SessionNew,
            CoreFailureStage::AuthCheck => Self::AuthCheck,
            CoreFailureStage::PreludeSeal => Self::PreludeSeal,
            CoreFailureStage::PromptDispatch => Self::PromptDispatch,
            CoreFailureStage::Stream => Self::Stream,
            CoreFailureStage::Approval => Self::Approval,
            CoreFailureStage::Cancel => Self::Cancel,
            CoreFailureStage::Reclaim => Self::Reclaim,
            CoreFailureStage::Catalog => Self::Catalog,
            _ => unreachable!("failure stage projection must be updated"),
        }
    }
}

impl FailureStage {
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

    /// Parses one stable snake_case literal, rejecting unknown input.
    #[must_use]
    pub fn parse(literal: &str) -> Option<Self> {
        Some(match literal {
            "discovery" => Self::Discovery,
            "trust" => Self::Trust,
            "spawn" => Self::Spawn,
            "startup" => Self::Startup,
            "initialize" => Self::Initialize,
            "session_new" => Self::SessionNew,
            "auth_check" => Self::AuthCheck,
            "prelude_seal" => Self::PreludeSeal,
            "prompt_dispatch" => Self::PromptDispatch,
            "stream" => Self::Stream,
            "approval" => Self::Approval,
            "cancel" => Self::Cancel,
            "reclaim" => Self::Reclaim,
            "catalog" => Self::Catalog,
            _ => return None,
        })
    }
}

/// A stable refusal code with caller-facing detail.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct RefusalView {
    /// The stable programmatic code.
    pub code: RefusalCode,
    /// Human-readable detail.
    pub message: String,
    /// Whether the turn had already sent prompt bytes before refusing.
    pub prompt_dispatched: bool,
}

/// A non-throwing probe of a thrown refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalProbe {
    /// The stable refusal code, when the input is a refusal-shaped object.
    pub code: Option<String>,
    /// The human-readable detail, when the input is a refusal-shaped object.
    pub message: Option<String>,
    /// Whether the turn had already sent prompt bytes; defaults to `false`.
    pub prompt_dispatched: bool,
}

impl JsValue for RefusalProbe {
    fn ts_type(_types: &mut TsTypes) -> String {
        "unknown".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        fn string_field(value: JsIn<'_>, key: &str) -> Option<String> {
            value.field(key).ok()?.get().as_string()
        }
        let prompt_dispatched = value
            .field("promptDispatched")
            .ok()
            .and_then(|field| field.get().as_bool())
            .unwrap_or(false);

        Ok(Self {
            code: string_field(value, "code"),
            message: string_field(value, "message"),
            prompt_dispatched,
        })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let owned = JsOwned::new(host, host.new_object()?);
        let object = owned.get().raw();
        for (key, value) in [
            ("code", self.code.as_deref()),
            ("message", self.message.as_deref()),
        ] {
            if let Some(value) = value {
                let raw = host.new_string(value)?;
                host.set_field(object, key, raw)?;
            }
        }
        let dispatched = host.new_bool(self.prompt_dispatched);
        host.set_field(object, "promptDispatched", dispatched)?;
        Ok(owned)
    }
}

/// A non-throwing probe of a thrown refusal's diagnostic context.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalDiagnosticProbe {
    /// The stable refusal code, when the input is a refusal-shaped object.
    pub code: Option<String>,
    /// The sanitized failure stage literal, when present and recognized.
    pub stage: Option<FailureStage>,
    /// The process exit code, when present and well-formed.
    pub exit_code: Option<i32>,
    /// The protocol error code, when present and well-formed.
    pub protocol_code: Option<i64>,
}

impl JsValue for RefusalDiagnosticProbe {
    fn ts_type(_types: &mut TsTypes) -> String {
        "unknown".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        fn string_field(value: JsIn<'_>, key: &str) -> Option<String> {
            value.field(key).ok()?.get().as_string()
        }
        Ok(Self {
            code: string_field(value, "code"),
            stage: string_field(value, "stage")
                .as_deref()
                .and_then(FailureStage::parse),
            exit_code: value
                .field("exitCode")
                .ok()
                .and_then(|field| <i32 as JsValue>::from_js(field.get()).ok()),
            protocol_code: value
                .field("protocolCode")
                .ok()
                .and_then(|field| <i64 as JsValue>::from_js(field.get()).ok()),
        })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let owned = JsOwned::new(host, host.new_object()?);
        let object = owned.get().raw();
        if let Some(code) = &self.code {
            host.set_field(object, "code", host.new_string(code)?)?;
        }
        if let Some(stage) = self.stage {
            host.set_field(object, "stage", stage.to_js(host)?.into_raw())?;
        }
        if let Some(exit_code) = self.exit_code {
            host.set_field(object, "exitCode", exit_code.to_js(host)?.into_raw())?;
        }
        if let Some(protocol_code) = self.protocol_code {
            host.set_field(
                object,
                "protocolCode",
                protocol_code.to_js(host)?.into_raw(),
            )?;
        }
        Ok(owned)
    }
}

/// A non-throwing probe of a thrown refusal's trust failure reason.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalTrustProbe {
    /// The stable refusal code, when the input is a refusal-shaped object.
    pub code: Option<String>,
    /// The sanitized trust failure reason literal, when present and recognized.
    pub trust_reason: Option<TrustFailureReason>,
}

impl RefusalTrustProbe {
    #[must_use]
    pub fn new(code: Option<String>, trust_reason: Option<TrustFailureReason>) -> Self {
        Self { code, trust_reason }
    }
}

impl JsValue for RefusalTrustProbe {
    fn ts_type(_types: &mut TsTypes) -> String {
        "unknown".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        fn string_field(value: JsIn<'_>, key: &str) -> Option<String> {
            value.field(key).ok()?.get().as_string()
        }
        Ok(Self {
            code: string_field(value, "code"),
            trust_reason: string_field(value, "trustReason")
                .as_deref()
                .and_then(TrustFailureReason::parse),
        })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let owned = JsOwned::new(host, host.new_object()?);
        let object = owned.get().raw();
        for (key, value) in [
            ("code", self.code.as_deref()),
            (
                "trustReason",
                self.trust_reason.as_ref().map(TrustFailureReason::as_str),
            ),
        ] {
            if let Some(value) = value {
                let raw = host.new_string(value)?;
                host.set_field(object, key, raw)?;
            }
        }
        Ok(owned)
    }
}

fn refusal_from_probe(error: &RefusalProbe) -> Option<Refusal> {
    Refusal::parse(error.code.as_deref()?)
}

/// Reports whether a refusal-shaped value can be retried unchanged; non-refusals are not retryable.
#[must_use]
pub(crate) fn refusal_retryable(error: RefusalProbe) -> bool {
    refusal_from_probe(&error).is_some_and(|refusal| refusal.is_retryable())
}

/// Returns how a caller can recover from a refusal; non-refusals are permanent.
#[must_use]
pub(crate) fn refusal_recovery_class(error: RefusalProbe) -> RecoveryClass {
    refusal_from_probe(&error).map_or(RecoveryClass::Permanent, |refusal| {
        refusal.recovery_class().into()
    })
}

/// Returns the sanitized trust failure reason for an untrusted-file refusal only.
#[must_use]
pub(crate) fn refusal_trust_reason(error: RefusalTrustProbe) -> Option<TrustFailureReason> {
    if Refusal::parse(error.code.as_deref()?)? == Refusal::UntrustedFile {
        error.trust_reason
    } else {
        None
    }
}

fn refusal_diagnostic_code(error: &RefusalDiagnosticProbe) -> Option<Refusal> {
    Refusal::parse(error.code.as_deref()?)
}

/// Returns the sanitized failure stage attached to a refusal-shaped error.
#[must_use]
pub(crate) fn refusal_stage(error: RefusalDiagnosticProbe) -> Option<FailureStage> {
    refusal_diagnostic_code(&error)?;
    error.stage
}

/// Returns the process exit code attached to a refusal-shaped error.
#[must_use]
pub(crate) fn refusal_exit_code(error: RefusalDiagnosticProbe) -> Option<i32> {
    refusal_diagnostic_code(&error)?;
    error.exit_code
}

/// Returns the protocol error code attached to a refusal-shaped error.
#[must_use]
pub(crate) fn refusal_protocol_code(error: RefusalDiagnosticProbe) -> Option<i64> {
    refusal_diagnostic_code(&error)?;
    error.protocol_code
}

/// Reads a refusal code, message and dispatch state from a thrown error.
#[must_use]
pub fn parse_refusal(error: RefusalProbe) -> Option<RefusalView> {
    let refusal = Refusal::parse(error.code.as_deref()?)?;
    let code = RefusalCode::from_refusal(refusal)?;
    Some(RefusalView {
        code,
        message: error.message?,
        prompt_dispatched: error.prompt_dispatched,
    })
}

/// Converts a kernel refusal into a JavaScript error with its stable code.
#[must_use]
pub fn refusal_to_js_error(refused: agents_hub::Refused) -> JsError {
    let stage = refused.stage();
    let exit_code = refused.exit_code();
    let protocol_code = refused.protocol_code();
    let mut trust_reason = None;
    let mut source = refused
        .source
        .as_deref()
        .map(|source| source as &(dyn std::error::Error + 'static));
    while let Some(current) = source {
        if let Some(reason) = current.downcast_ref::<CoreTrustFailureReason>() {
            trust_reason = Some(reason.as_str());
            break;
        }
        source = current.source();
    }
    let mut error = JsError::Error(refused.message)
        .with_code(refused.code.as_str())
        .with("promptDispatched", refused.prompt_dispatched);
    if let Some(stage) = stage {
        error = error.with("stage", stage.as_str());
    }
    if let Some(exit_code) = exit_code {
        error = error.with("exitCode", exit_code);
    }
    if let Some(protocol_code) = protocol_code {
        error = error.with("protocolCode", protocol_code);
    }
    if let Some(reason) = trust_reason {
        error = error.with("trustReason", reason);
    }
    error
}

/// Builds the disposed-handle refusal error.
pub(crate) fn handle_closed() -> JsError {
    refusal_to_js_error(agents_hub::Refused::from(Refusal::HandleClosed))
}

/// Validates and returns an opaque runtime token without resolving it.
/// Only the lowercase 32-hex shape minted by the kernel is accepted.
#[must_use]
pub fn parse_runtime(token: String) -> Option<RuntimeView> {
    let hex = token.strip_prefix("rt_")?;
    (hex.len() == 32
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then(|| RuntimeView {
        handle: token,
        entry: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_failure_reasons_map_details_to_stable_categories() {
        for detail in [
            "/private/bin/tool is not a trusted executable",
            "world writable",
            "empty shebang",
        ] {
            assert_eq!(
                untrusted_failure_reason(detail),
                DiscoveryFailureReason::UntrustedExecutable,
                "{detail}"
            );
        }
        for (detail, expected) in [
            (
                "all discovery batches failed",
                DiscoveryFailureReason::ProbeBatchesFailed,
            ),
            (
                "probe exceeded deadline 30s",
                DiscoveryFailureReason::ProbeTimeout,
            ),
            (
                "probe timed out waiting for leader",
                DiscoveryFailureReason::ProbeTimeout,
            ),
            (
                "probe stdout exceeded 1048576 bytes",
                DiscoveryFailureReason::ProbeOutputLimit,
            ),
            (
                "probe exited with status: 1",
                DiscoveryFailureReason::ProbeExited,
            ),
            ("spawn failed", DiscoveryFailureReason::ProbeSpawnFailed),
            (
                "PATH merge failed: /private/home",
                DiscoveryFailureReason::ProbeSpawnFailed,
            ),
            (
                "probe output failed: missing frame",
                DiscoveryFailureReason::ProbeFailed,
            ),
        ] {
            assert_eq!(probe_failed_reason(detail), expected, "{detail}");
        }
    }

    #[test]
    fn discovery_failure_view_maps_all_sixteen_trust_reasons_path_free() {
        for literal in [
            "unreadable",
            "not_regular_file",
            "not_executable",
            "world_writable",
            "foreign_owner",
            "identity_unobservable",
            "identity_changed",
            "shebang_chain_too_deep",
            "shebang_line_too_long",
            "shebang_not_utf8",
            "empty_shebang",
            "shebang_not_absolute",
            "dacl_unreadable",
            "untrusted_dacl",
            "untrusted_owner",
            "unsupported_platform",
        ] {
            let expected = TrustFailureReason::parse(literal).expect("known trust reason");
            let view =
                discovery_failure_view("tool", &CoreDiscovered::UntrustedFile(literal.to_owned()));
            assert_eq!(view.reason, DiscoveryFailureReason::UntrustedExecutable);
            assert_eq!(view.trust_reason, Some(expected), "{literal}");
            let wire = nsh_core::element::to_json(&view)
                .expect("serialize failure")
                .to_string();
            assert!(
                wire.contains(&format!("\"trustReason\":\"{literal}\"")),
                "missing trust reason literal {literal}: {wire}"
            );
            assert!(!wire.contains('/'), "reason leaked a path: {wire}");
        }
        let probe = discovery_failure_view(
            "tool",
            &CoreDiscovered::ProbeFailed("/private/bin/tool timed out".to_owned()),
        );
        assert_eq!(probe.reason, DiscoveryFailureReason::ProbeTimeout);
        assert_eq!(probe.trust_reason, None);
        let leaked_detail = discovery_failure_view(
            "tool",
            &CoreDiscovered::UntrustedFile("/private/bin/tool".to_owned()),
        );
        assert_eq!(
            leaked_detail.reason,
            DiscoveryFailureReason::UntrustedExecutable
        );
        assert_eq!(leaked_detail.trust_reason, None);
        let fallback = discovery_failure_view("tool", &CoreDiscovered::NotInstalled);
        assert_eq!(fallback.reason, DiscoveryFailureReason::ProbeFailed);
        assert_eq!(fallback.trust_reason, None);
    }

    #[test]
    fn env_var_debug_redacts_values() {
        let var = EnvVarView::new("API_TOKEN".to_owned(), "super-secret-value".to_owned());
        let debug = format!("{var:?}");
        assert!(debug.contains("API_TOKEN"), "{debug}");
        assert!(debug.contains("[redacted]"), "{debug}");
        assert!(!debug.contains("super-secret-value"), "{debug}");
        let contract = ContractView::new(SessionProfileView::Agentic).with_env(Some(vec![var]));
        let debug = format!("{contract:?}");
        assert!(!debug.contains("super-secret-value"), "{debug}");
    }
}
