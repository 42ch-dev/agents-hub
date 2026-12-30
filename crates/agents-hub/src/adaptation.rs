//! Honest adaptation classification for manifest entries.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::discovery::Discovered;
use crate::hub::AgentsHub;
use crate::manifest::{Entry, Manifest};
use crate::{
    CapabilitySupport, CapabilitySupportSet, CatalogReason, CatalogSource, CatalogTier, DriverId,
    HostAuthStatus, PureReasoningSupport, SessionProfile, StructuredShotSupport,
};

/// How far a manifest entry can be adapted on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AdaptationStatus {
    /// The driver serves the entry.
    Ready,
    /// A driver exists but the runtime is unavailable or unregistered.
    Unadapted,
    /// Discovery could not produce a trustworthy runtime verdict.
    ProbeFailed,
}

impl AdaptationStatus {
    /// Every adaptation status in declaration order.
    pub const ALL: &'static [Self] = &[Self::Ready, Self::Unadapted, Self::ProbeFailed];

    /// Returns the stable snake_case literal for this status.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Unadapted => "unadapted",
            Self::ProbeFailed => "probe_failed",
        }
    }
}

/// Why a manifest entry has its adaptation status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AdaptationReason {
    /// No restriction applies.
    None,
    /// Discovery did not report the entry's command.
    NotInstalled,
    /// No registered driver serves the entry's transport or profile.
    DriverNotRegistered,
    /// Discovery found a file that failed trust checks.
    UntrustedFile,
    /// Discovery could not obtain a clean probe batch.
    DiscoveryProbeFailed,
}

impl AdaptationReason {
    /// Every adaptation reason in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::NotInstalled,
        Self::DriverNotRegistered,
        Self::UntrustedFile,
        Self::DiscoveryProbeFailed,
    ];

    /// Returns the stable snake_case literal for this reason.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::NotInstalled => "not_installed",
            Self::DriverNotRegistered => "driver_not_registered",
            Self::UntrustedFile => "untrusted_file",
            Self::DiscoveryProbeFailed => "discovery_probe_failed",
        }
    }
}

/// The adaptation verdict for one `(binding, profile)` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProfileBindingAdaptation {
    /// Binding identifier.
    pub binding: String,
    /// Execution profile owned by the binding.
    pub profile: SessionProfile,
    /// Binding adaptation status.
    pub status: AdaptationStatus,
    /// Stable machine-readable reason.
    pub reason: AdaptationReason,
    /// Registered driver identifier, when a driver serves the binding transport.
    pub driver: Option<DriverId>,
    /// Driver support levels, or all `Unobserved` when no driver is registered.
    pub support: CapabilitySupportSet,
    /// Whether the registered driver accepts a per-session model override.
    /// Defaults to `false` when no driver is registered.
    pub supports_model_selection: bool,
    /// Whether the registered driver accepts a per-session provider override alongside a model.
    /// Defaults to `false` when no driver is registered.
    pub supports_model_provider: bool,
    /// Whether the registered driver accepts a per-session reasoning effort override.
    /// Defaults to `false` when no driver is registered.
    pub supports_reasoning_effort: bool,
    /// Whether the registered driver accepts a per-session service tier override.
    /// Defaults to `false` when no driver is registered.
    pub supports_service_tier: bool,
    /// Whether the registered driver accepts multimodal content blocks.
    /// Defaults to `false` when no driver is registered.
    pub supports_multimodal: bool,
    /// Whether the registered driver can steer an active turn mid-flight.
    /// Defaults to `false` when no driver is registered.
    pub supports_steering: bool,
    /// Whether the registered driver enforces a non-default `SandboxPolicy`.
    /// Defaults to `false` when no driver is registered.
    pub supports_sandbox_policy: bool,
    /// Whether the registered driver accepts per-session instructions.
    /// Defaults to `false` when no driver is registered.
    pub supports_instructions: bool,
    /// Whether the registered driver honors persistent sessions.
    /// Defaults to `false` when no driver is registered.
    pub supports_persist_session: bool,
    /// Whether the registered driver enforces a per-session turn bound.
    /// Defaults to `false` when no driver is registered.
    pub supports_max_turns: bool,
    /// Whether the registered driver applies a session environment overlay.
    /// Defaults to `false` when no driver is registered.
    pub supports_session_env: bool,
    /// Whether the registered driver can switch models on an open session.
    /// Defaults to `false` when no driver is registered.
    pub supports_set_model: bool,
    /// Whether the registered driver routes interactive approval requests.
    /// Defaults to `false` when no driver is registered.
    pub supports_interactive_approval: bool,
    /// PureReasoning-scoped support, or all `Unobserved` when no driver is registered.
    pub pure_reasoning_support: PureReasoningSupport,
    /// StructuredShot-scoped support, or all `Unobserved` when no driver is registered.
    pub structured_shot_support: StructuredShotSupport,
    /// Host authentication observed for this runtime binding.
    pub host_auth: HostAuthStatus,
}

/// The adaptation verdict for one manifest entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Adaptation {
    /// Manifest entry identifier.
    pub entry: String,
    /// Aggregated host adaptation status.
    pub status: AdaptationStatus,
    /// Stable machine-readable reason.
    pub reason: AdaptationReason,
    /// Deduplicated driver-admitted binding profiles in `SessionProfile::ALL` order.
    pub supported_profiles: Vec<SessionProfile>,
    /// Per-binding, per-profile adaptation rows in manifest order.
    pub profile_bindings: Vec<ProfileBindingAdaptation>,
    /// Whether the host catalog binding resolves to a registered catalog driver.
    pub catalog_available: bool,
    /// Catalog recipe vocabulary when available; `None` otherwise.
    pub catalog_source: Option<CatalogSource>,
    /// Discovery tier this entry's catalog binding can reach.
    pub catalog_tier: CatalogTier,
    /// Why the entry has its catalog tier; `None` for readable tiers.
    pub catalog_reason: Option<CatalogReason>,
}

impl ProfileBindingAdaptation {
    /// Creates one binding adaptation verdict.
    #[must_use]
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the locked public record"
    )]
    pub fn new(
        binding: String,
        profile: SessionProfile,
        status: AdaptationStatus,
        reason: AdaptationReason,
        driver: Option<DriverId>,
        support: CapabilitySupportSet,
        supports_model_selection: bool,
        supports_model_provider: bool,
        supports_reasoning_effort: bool,
        supports_service_tier: bool,
        supports_multimodal: bool,
        supports_steering: bool,
        pure_reasoning_support: PureReasoningSupport,
        structured_shot_support: StructuredShotSupport,
        host_auth: HostAuthStatus,
    ) -> Self {
        Self {
            binding,
            profile,
            status,
            reason,
            driver,
            support,
            supports_model_selection,
            supports_model_provider,
            supports_reasoning_effort,
            supports_service_tier,
            supports_multimodal,
            supports_steering,
            supports_sandbox_policy: false,
            supports_instructions: false,
            supports_persist_session: false,
            supports_max_turns: false,
            supports_session_env: false,
            supports_set_model: false,
            supports_interactive_approval: false,
            pure_reasoning_support,
            structured_shot_support,
            host_auth,
        }
    }

    /// Sets whether the driver enforces a non-default sandbox policy.
    #[must_use]
    pub const fn with_supports_sandbox_policy(mut self, supported: bool) -> Self {
        self.supports_sandbox_policy = supported;
        self
    }

    /// Sets whether the driver accepts per-session instructions.
    #[must_use]
    pub const fn with_supports_instructions(mut self, supported: bool) -> Self {
        self.supports_instructions = supported;
        self
    }

    /// Sets whether the driver honors persistent sessions.
    #[must_use]
    pub const fn with_supports_persist_session(mut self, supported: bool) -> Self {
        self.supports_persist_session = supported;
        self
    }

    /// Sets whether the driver enforces a per-session turn bound.
    #[must_use]
    pub const fn with_supports_max_turns(mut self, supported: bool) -> Self {
        self.supports_max_turns = supported;
        self
    }

    /// Sets whether the driver applies a session environment overlay.
    #[must_use]
    pub const fn with_supports_session_env(mut self, supported: bool) -> Self {
        self.supports_session_env = supported;
        self
    }

    /// Sets whether the driver can switch models on an open session.
    #[must_use]
    pub const fn with_supports_set_model(mut self, supported: bool) -> Self {
        self.supports_set_model = supported;
        self
    }

    /// Sets whether the driver routes interactive approval requests.
    #[must_use]
    pub const fn with_supports_interactive_approval(mut self, supported: bool) -> Self {
        self.supports_interactive_approval = supported;
        self
    }
}

impl Adaptation {
    /// Creates one manifest-entry adaptation verdict.
    #[must_use]
    pub fn new(
        entry: String,
        status: AdaptationStatus,
        reason: AdaptationReason,
        supported_profiles: Vec<SessionProfile>,
        profile_bindings: Vec<ProfileBindingAdaptation>,
        catalog_available: bool,
        catalog_source: Option<CatalogSource>,
    ) -> Self {
        let catalog_tier = if catalog_available {
            CatalogTier::Catalog
        } else {
            CatalogTier::Unavailable
        };
        let catalog_reason = (!catalog_available).then_some(CatalogReason::NoRecipe);
        Self {
            entry,
            status,
            reason,
            supported_profiles,
            profile_bindings,
            catalog_available,
            catalog_source: catalog_source.filter(|_| catalog_available),
            catalog_tier,
            catalog_reason,
        }
    }

    /// Replaces the catalog tier and reason, keeping availability and source consistent.
    #[must_use]
    pub fn with_catalog_tier(mut self, tier: CatalogTier, reason: Option<CatalogReason>) -> Self {
        self.catalog_tier = tier;
        self.catalog_reason = reason;
        self.catalog_available = tier == CatalogTier::Catalog;
        if !matches!(tier, CatalogTier::Catalog | CatalogTier::DefaultOnly) {
            self.catalog_source = None;
        }
        self
    }
}

fn verdict_rank(discovered: &Discovered) -> u8 {
    match discovered {
        Discovered::Verified(_) => 3,
        Discovered::UntrustedFile(_) => 2,
        Discovered::ProbeFailed(_) => 1,
        Discovered::NotInstalled => 0,
    }
}

/// Collapses per-spelling discovery verdicts into one verdict per manifest entry.
/// Precedence is `Verified > UntrustedFile > ProbeFailed > NotInstalled`; ties keep
/// the first verdict.
#[must_use]
pub fn collapse_verdicts(
    manifest: &Manifest,
    candidates: &[(String, Discovered)],
) -> BTreeMap<String, Discovered> {
    let mut verdicts: BTreeMap<String, Discovered> = BTreeMap::new();
    for (command, discovered) in candidates {
        if let Some(entry) = manifest.normalize(command) {
            verdicts
                .entry(entry.id.clone())
                .and_modify(|current| {
                    if verdict_rank(discovered) > verdict_rank(current) {
                        *current = discovered.clone();
                    }
                })
                .or_insert_with(|| discovered.clone());
        }
    }
    verdicts
}

fn binding_verdict(
    discovered: &Discovered,
    driver_present: bool,
    profile_admitted: bool,
) -> (AdaptationStatus, AdaptationReason) {
    match discovered {
        Discovered::ProbeFailed(_) => (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::DiscoveryProbeFailed,
        ),
        Discovered::UntrustedFile(_) => (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::UntrustedFile,
        ),
        _ if !driver_present || !profile_admitted => (
            AdaptationStatus::Unadapted,
            AdaptationReason::DriverNotRegistered,
        ),
        Discovered::NotInstalled => (AdaptationStatus::Unadapted, AdaptationReason::NotInstalled),
        Discovered::Verified(_) => (AdaptationStatus::Ready, AdaptationReason::None),
    }
}

/// Classifies one manifest entry with first-match-wins precedence per row:
/// probe failure, untrusted file, missing driver/profile, not installed, else ready.
#[must_use]
pub fn classify(entry: &Entry, discovered: &Discovered, hub: &AgentsHub) -> Adaptation {
    let mut rows = Vec::new();
    for binding in &entry.bindings {
        let driver = hub.driver(&binding.transport).ok();
        let driver_id = driver.as_ref().map(|driver| driver.id());
        let support = driver.as_ref().map_or_else(
            || CapabilitySupportSet::all(CapabilitySupport::Unobserved),
            |driver| driver.support(),
        );
        let supports_model_selection = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_model_selection());
        let supports_model_provider = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_model_provider());
        let supports_reasoning_effort = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_reasoning_effort());
        let supports_service_tier = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_service_tier());
        let supports_multimodal = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_multimodal());
        let supports_steering = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_steering());
        let supports_sandbox_policy = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_sandbox_policy());
        let supports_instructions = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_instructions());
        let supports_persist_session = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_persist_session());
        let supports_max_turns = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_max_turns());
        let supports_session_env = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_session_env());
        let supports_set_model = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_set_model());
        let supports_interactive_approval = driver
            .as_ref()
            .is_some_and(|driver| driver.supports_interactive_approval());
        let pure_reasoning_support = driver.as_ref().map_or_else(
            || PureReasoningSupport::all(CapabilitySupport::Unobserved),
            |driver| driver.pure_reasoning_support(),
        );
        let structured_shot_support = driver.as_ref().map_or_else(
            || StructuredShotSupport::all(CapabilitySupport::Unobserved),
            |driver| driver.structured_shot_support(),
        );
        let admitted_profiles = driver
            .as_ref()
            .map(|driver| driver.supported_profiles())
            .unwrap_or_default();
        for profile in &binding.profiles {
            let host_auth = match discovered {
                Discovered::Verified(runtime) => hub
                    .host_auth_status_for_binding(runtime, &binding.id, *profile)
                    .unwrap_or(HostAuthStatus::Unobserved),
                _ => HostAuthStatus::Unobserved,
            };
            let (status, reason) = binding_verdict(
                discovered,
                driver.as_ref().is_some(),
                admitted_profiles.contains(profile),
            );
            rows.push(ProfileBindingAdaptation {
                binding: binding.id.clone(),
                profile: *profile,
                status,
                reason,
                driver: driver_id,
                support,
                supports_model_selection,
                supports_model_provider,
                supports_reasoning_effort,
                supports_service_tier,
                supports_multimodal,
                supports_steering,
                supports_sandbox_policy,
                supports_instructions,
                supports_persist_session,
                supports_max_turns,
                supports_session_env,
                supports_set_model,
                supports_interactive_approval,
                pure_reasoning_support,
                structured_shot_support,
                host_auth,
            });
        }
    }

    let supported_profiles = SessionProfile::ALL
        .iter()
        .copied()
        .filter(|profile| {
            entry.bindings.iter().any(|binding| {
                binding.profiles.contains(profile)
                    && hub
                        .driver(&binding.transport)
                        .is_ok_and(|driver| driver.supported_profiles().contains(profile))
            })
        })
        .collect();

    let (catalog_tier, catalog_reason, catalog_source) = match (discovered, &entry.catalog) {
        (Discovered::Verified(_), Some(catalog)) => {
            if catalog.source.is_cli() {
                (CatalogTier::Catalog, None, Some(catalog.source))
            } else {
                let driver = entry
                    .bindings
                    .iter()
                    .find(|binding| binding.id == catalog.binding)
                    .and_then(|binding| hub.driver(&binding.transport).ok());
                let accepted = driver
                    .as_ref()
                    .is_some_and(|driver| driver.supports_catalog(catalog.source));
                if accepted || !catalog.recipes.is_empty() {
                    (catalog.source.tier(), None, Some(catalog.source))
                } else if driver.is_some() {
                    (
                        CatalogTier::Unavailable,
                        Some(CatalogReason::SourceUnsupported),
                        None,
                    )
                } else {
                    (
                        CatalogTier::Unavailable,
                        Some(CatalogReason::DriverNotRegistered),
                        None,
                    )
                }
            }
        }
        (Discovered::Verified(_), None) => {
            let drivers: Vec<_> = entry
                .bindings
                .iter()
                .filter_map(|binding| hub.driver(&binding.transport).ok())
                .collect();
            if drivers
                .iter()
                .any(|driver| driver.advertises_session_models())
            {
                (
                    CatalogTier::SessionAdvertised,
                    Some(CatalogReason::NoRecipe),
                    None,
                )
            } else if drivers
                .iter()
                .any(|driver| driver.protocol_has_no_listing())
            {
                (
                    CatalogTier::Unavailable,
                    Some(CatalogReason::ProtocolHasNoListing),
                    None,
                )
            } else {
                (
                    CatalogTier::Unavailable,
                    Some(CatalogReason::NoRecipe),
                    None,
                )
            }
        }
        _ => (
            CatalogTier::Unavailable,
            Some(CatalogReason::RuntimeUnverified),
            None,
        ),
    };
    let catalog_available = catalog_tier == CatalogTier::Catalog;

    let (status, reason) = match discovered {
        Discovered::ProbeFailed(_) => (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::DiscoveryProbeFailed,
        ),
        Discovered::UntrustedFile(_) => (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::UntrustedFile,
        ),
        _ if rows.iter().any(|row| row.status == AdaptationStatus::Ready) => {
            (AdaptationStatus::Ready, AdaptationReason::None)
        }
        _ if rows
            .iter()
            .any(|row| row.reason == AdaptationReason::DriverNotRegistered) =>
        {
            (
                AdaptationStatus::Unadapted,
                AdaptationReason::DriverNotRegistered,
            )
        }
        _ if rows
            .iter()
            .any(|row| row.reason == AdaptationReason::NotInstalled) =>
        {
            (AdaptationStatus::Unadapted, AdaptationReason::NotInstalled)
        }
        _ => (
            AdaptationStatus::Unadapted,
            AdaptationReason::DriverNotRegistered,
        ),
    };

    Adaptation {
        entry: entry.id.clone(),
        status,
        reason,
        supported_profiles,
        profile_bindings: rows,
        catalog_available,
        catalog_source,
        catalog_tier,
        catalog_reason,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::manifest::{CatalogBinding, ProfileBinding};
    use crate::{
        Capabilities, Driver, DriverId, ProbeReport, Refusal, Refused, RuntimeHandle,
        RuntimeRegistry, Session, SessionOptions, Transport,
    };

    fn test_manifest() -> Manifest {
        Manifest {
            version: 2,
            entries: vec![Entry {
                id: "tool".to_owned(),
                display_name: None,
                homepage: None,
                login_hint: None,
                install_hint: None,
                command: Some("tool".to_owned()),
                aliases: vec!["tool-alias".to_owned()],
                bindings: vec![ProfileBinding {
                    id: "agentic".to_owned(),
                    profiles: vec![SessionProfile::Agentic],
                    transport: Transport::Acp { args: Vec::new() },
                }],
                catalog: None,
            }],
        }
    }

    fn verdict(rank: u8) -> Discovered {
        match rank {
            3 => Discovered::Verified(RuntimeHandle::mint()),
            2 => Discovered::UntrustedFile("untrusted".to_owned()),
            1 => Discovered::ProbeFailed("failed".to_owned()),
            _ => Discovered::NotInstalled,
        }
    }

    struct StubDriver {
        transport: Transport,
        supported_profiles: Vec<SessionProfile>,
        supports_model_provider: bool,
        supports_reasoning_effort: bool,
        supports_service_tier: bool,
        catalogs: Vec<CatalogSource>,
        advertises_session_models: bool,
        protocol_has_no_listing: bool,
    }

    impl Default for StubDriver {
        fn default() -> Self {
            Self {
                transport: Transport::Acp { args: Vec::new() },
                supported_profiles: vec![SessionProfile::Agentic],
                supports_model_provider: false,
                supports_reasoning_effort: false,
                supports_service_tier: false,
                catalogs: Vec::new(),
                advertises_session_models: false,
                protocol_has_no_listing: false,
            }
        }
    }

    #[async_trait::async_trait]
    impl Driver for StubDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            self.transport.clone()
        }

        fn declared(&self) -> Capabilities {
            Capabilities::default()
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            self.supported_profiles.clone()
        }

        fn supports_model_provider(&self) -> bool {
            self.supports_model_provider
        }

        fn supports_reasoning_effort(&self) -> bool {
            self.supports_reasoning_effort
        }

        fn supports_service_tier(&self) -> bool {
            self.supports_service_tier
        }

        fn supports_catalog(&self, source: CatalogSource) -> bool {
            self.catalogs.contains(&source)
        }

        fn advertises_session_models(&self) -> bool {
            self.advertises_session_models
        }

        fn protocol_has_no_listing(&self) -> bool {
            self.protocol_has_no_listing
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    fn multi_profile_entry() -> Entry {
        Entry {
            id: "omp".to_owned(),
            display_name: None,
            homepage: None,
            login_hint: None,
            install_hint: None,
            command: Some("omp".to_owned()),
            aliases: Vec::new(),
            bindings: vec![
                ProfileBinding {
                    id: "acp".to_owned(),
                    profiles: vec![SessionProfile::Agentic],
                    transport: Transport::Acp { args: Vec::new() },
                },
                ProfileBinding {
                    id: "pure_reasoning".to_owned(),
                    profiles: vec![SessionProfile::PureReasoning],
                    transport: Transport::Rpc {
                        protocol: "omp-rpc".to_owned(),
                        args: Vec::new(),
                    },
                },
            ],
            catalog: Some(CatalogBinding::new(
                "pure_reasoning".to_owned(),
                CatalogSource::OmpRpcAvailableModels,
            )),
        }
    }

    #[test]
    fn collapse_prefers_higher_rank_for_every_pair_in_both_orders() {
        let manifest = test_manifest();
        for first_rank in 0..=3 {
            for second_rank in 0..=3 {
                for spellings in [["tool", "tool-alias"], ["tool-alias", "tool"]] {
                    let first = verdict(first_rank);
                    let second = verdict(second_rank);
                    let expected = if first_rank >= second_rank {
                        first.clone()
                    } else {
                        second.clone()
                    };
                    let candidates = vec![
                        (spellings[0].to_owned(), first),
                        (spellings[1].to_owned(), second),
                    ];
                    assert_eq!(
                        collapse_verdicts(&manifest, &candidates).get("tool"),
                        Some(&expected),
                        "pair {first_rank}/{second_rank} in order {}",
                        spellings[0]
                    );
                }
            }
        }
    }

    #[test]
    fn collapse_keeps_first_verdict_on_a_tie() {
        let manifest = test_manifest();
        let candidates = vec![
            (
                "tool".to_owned(),
                Discovered::UntrustedFile("first".to_owned()),
            ),
            (
                "tool-alias".to_owned(),
                Discovered::UntrustedFile("second".to_owned()),
            ),
        ];
        assert_eq!(
            collapse_verdicts(&manifest, &candidates).get("tool"),
            Some(&Discovered::UntrustedFile("first".to_owned()))
        );
    }

    #[test]
    fn classify_partial_driver_keeps_registered_binding_ready() {
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(StubDriver {
                supports_model_provider: true,
                supports_reasoning_effort: true,
                catalogs: vec![CatalogSource::OmpRpcAvailableModels],
                ..StubDriver::default()
            })],
            std::env::temp_dir(),
        );
        let adaptation = classify(
            &multi_profile_entry(),
            &Discovered::Verified(RuntimeHandle::mint()),
            &hub,
        );
        assert_eq!(adaptation.status, AdaptationStatus::Ready);
        assert_eq!(adaptation.reason, AdaptationReason::None);
        assert_eq!(adaptation.supported_profiles, vec![SessionProfile::Agentic]);
        assert_eq!(adaptation.profile_bindings.len(), 2);
        let ready = &adaptation.profile_bindings[0];
        assert_eq!(ready.binding, "acp");
        assert_eq!(ready.profile, SessionProfile::Agentic);
        assert_eq!(ready.status, AdaptationStatus::Ready);
        assert_eq!(ready.reason, AdaptationReason::None);
        assert_eq!(ready.driver, Some(DriverId::Acp));
        assert!(ready.supports_model_provider);
        assert!(ready.supports_reasoning_effort);
        assert!(!ready.supports_service_tier);
        assert_eq!(
            ready.support,
            CapabilitySupportSet::all(CapabilitySupport::NotImplemented)
        );
        let unregistered = &adaptation.profile_bindings[1];
        assert_eq!(unregistered.binding, "pure_reasoning");
        assert_eq!(unregistered.profile, SessionProfile::PureReasoning);
        assert_eq!(unregistered.status, AdaptationStatus::Unadapted);
        assert_eq!(unregistered.reason, AdaptationReason::DriverNotRegistered);
        assert_eq!(unregistered.driver, None);
        assert!(!unregistered.supports_model_provider);
        assert!(!unregistered.supports_reasoning_effort);
        assert!(!unregistered.supports_service_tier);
        assert_eq!(
            unregistered.support,
            CapabilitySupportSet::all(CapabilitySupport::Unobserved)
        );
        assert_eq!(
            unregistered.pure_reasoning_support,
            PureReasoningSupport::all(CapabilitySupport::Unobserved)
        );
        assert_eq!(
            unregistered.structured_shot_support,
            StructuredShotSupport::all(CapabilitySupport::Unobserved)
        );
        assert!(!adaptation.catalog_available);
        assert_eq!(adaptation.catalog_source, None);
        assert_eq!(adaptation.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(
            adaptation.catalog_reason,
            Some(CatalogReason::DriverNotRegistered)
        );
    }

    #[test]
    fn classify_catalog_and_precedence_follow_discovery_and_driver_metadata() {
        let hub = AgentsHub::with_drivers(
            vec![
                Arc::new(StubDriver {
                    catalogs: vec![CatalogSource::OmpRpcAvailableModels],
                    ..StubDriver::default()
                }),
                Arc::new(StubDriver {
                    transport: Transport::Rpc {
                        protocol: "omp-rpc".to_owned(),
                        args: Vec::new(),
                    },
                    supported_profiles: vec![SessionProfile::PureReasoning],
                    catalogs: vec![CatalogSource::OmpRpcAvailableModels],
                    ..StubDriver::default()
                }),
            ],
            std::env::temp_dir(),
        );
        let entry = multi_profile_entry();
        let ready = classify(&entry, &Discovered::Verified(RuntimeHandle::mint()), &hub);
        assert_eq!(ready.status, AdaptationStatus::Ready);
        assert_eq!(ready.reason, AdaptationReason::None);
        assert_eq!(
            ready.supported_profiles,
            vec![SessionProfile::Agentic, SessionProfile::PureReasoning]
        );
        assert!(
            ready
                .profile_bindings
                .iter()
                .all(|row| row.status == AdaptationStatus::Ready)
        );
        assert!(ready.catalog_available);
        assert_eq!(ready.catalog_tier, CatalogTier::Catalog);
        assert_eq!(ready.catalog_reason, None);
        assert_eq!(
            ready.catalog_source,
            Some(CatalogSource::OmpRpcAvailableModels)
        );

        let not_installed = classify(&entry, &Discovered::NotInstalled, &hub);
        assert_eq!(not_installed.status, AdaptationStatus::Unadapted);
        assert_eq!(not_installed.reason, AdaptationReason::NotInstalled);
        assert!(
            not_installed
                .profile_bindings
                .iter()
                .all(|row| row.status == AdaptationStatus::Unadapted
                    && row.reason == AdaptationReason::NotInstalled)
        );
        assert!(!not_installed.catalog_available);
        assert_eq!(not_installed.catalog_source, None);
        assert_eq!(not_installed.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(
            not_installed.catalog_reason,
            Some(CatalogReason::RuntimeUnverified)
        );

        let probe_failed = classify(
            &entry,
            &Discovered::ProbeFailed("/secret/path".to_owned()),
            &hub,
        );
        assert_eq!(probe_failed.status, AdaptationStatus::ProbeFailed);
        assert_eq!(probe_failed.reason, AdaptationReason::DiscoveryProbeFailed);
        assert!(!probe_failed.catalog_available);
        let untrusted = classify(
            &entry,
            &Discovered::UntrustedFile("/secret/path".to_owned()),
            &hub,
        );
        assert_eq!(untrusted.status, AdaptationStatus::ProbeFailed);
        assert_eq!(untrusted.reason, AdaptationReason::UntrustedFile);
    }

    fn single_binding_entry(catalog: Option<CatalogBinding>) -> Entry {
        Entry {
            id: "host".to_owned(),
            display_name: None,
            homepage: None,
            login_hint: None,
            install_hint: None,
            command: Some("host".to_owned()),
            aliases: Vec::new(),
            bindings: vec![ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::Acp { args: Vec::new() },
            }],
            catalog,
        }
    }

    fn driver(catalogs: Vec<CatalogSource>, ads: bool, no_listing: bool) -> StubDriver {
        StubDriver {
            catalogs,
            advertises_session_models: ads,
            protocol_has_no_listing: no_listing,
            ..StubDriver::default()
        }
    }

    #[test]
    fn classify_catalog_tiers_follow_declared_bindings_and_driver_facts() {
        use crate::ProviderKind;
        use crate::manifest::{CatalogParser, CliRecipe};

        let hub = AgentsHub::with_drivers(
            vec![Arc::new(driver(
                vec![CatalogSource::DshDumpConfig],
                false,
                false,
            ))],
            std::env::temp_dir(),
        );
        let verified = Discovered::Verified(RuntimeHandle::mint());

        let default_only = classify(
            &single_binding_entry(Some(CatalogBinding::new(
                "agentic".to_owned(),
                CatalogSource::DshDumpConfig,
            ))),
            &verified,
            &hub,
        );
        assert_eq!(default_only.catalog_tier, CatalogTier::DefaultOnly);
        assert_eq!(default_only.catalog_reason, None);
        assert!(!default_only.catalog_available);
        assert_eq!(
            default_only.catalog_source,
            Some(CatalogSource::DshDumpConfig)
        );

        let cli_recipe = classify(
            &single_binding_entry(Some(
                CatalogBinding::new("agentic".to_owned(), CatalogSource::CliRecipe).with_recipes(
                    vec![
                        CliRecipe::new(vec!["models".to_owned()], CatalogParser::DashModelDisplay)
                            .with_provider_kind(ProviderKind::HostManaged),
                    ],
                ),
            )),
            &verified,
            &hub,
        );
        assert_eq!(cli_recipe.catalog_tier, CatalogTier::Catalog);
        assert_eq!(cli_recipe.catalog_reason, None);
        assert!(cli_recipe.catalog_available);
        assert_eq!(cli_recipe.catalog_source, Some(CatalogSource::CliRecipe));

        let fallback = classify(
            &single_binding_entry(Some(
                CatalogBinding::new("agentic".to_owned(), CatalogSource::CodexModelList)
                    .with_recipes(vec![CliRecipe::new(
                        vec!["--list-models".to_owned()],
                        CatalogParser::PiListModels,
                    )]),
            )),
            &verified,
            &hub,
        );
        assert_eq!(fallback.catalog_tier, CatalogTier::Catalog);
        assert_eq!(fallback.catalog_reason, None);
        assert_eq!(fallback.catalog_source, Some(CatalogSource::CodexModelList));

        let source_unsupported = classify(
            &single_binding_entry(Some(CatalogBinding::new(
                "agentic".to_owned(),
                CatalogSource::PiRpcAvailableModels,
            ))),
            &verified,
            &hub,
        );
        assert_eq!(source_unsupported.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(
            source_unsupported.catalog_reason,
            Some(CatalogReason::SourceUnsupported)
        );
        assert_eq!(source_unsupported.catalog_source, None);

        let empty_hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        let driver_not_registered = classify(
            &single_binding_entry(Some(CatalogBinding::new(
                "agentic".to_owned(),
                CatalogSource::CodexModelList,
            ))),
            &verified,
            &empty_hub,
        );
        assert_eq!(driver_not_registered.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(
            driver_not_registered.catalog_reason,
            Some(CatalogReason::DriverNotRegistered)
        );
    }

    #[test]
    fn classify_unbound_catalog_tiers_follow_registered_driver_facts() {
        let entry = single_binding_entry(None);
        let verified = Discovered::Verified(RuntimeHandle::mint());

        let advertised = classify(
            &entry,
            &verified,
            &AgentsHub::with_drivers(
                vec![Arc::new(driver(Vec::new(), true, false))],
                std::env::temp_dir(),
            ),
        );
        assert_eq!(advertised.catalog_tier, CatalogTier::SessionAdvertised);
        assert_eq!(advertised.catalog_reason, Some(CatalogReason::NoRecipe));
        assert!(!advertised.catalog_available);
        assert_eq!(advertised.catalog_source, None);

        let no_listing = classify(
            &entry,
            &verified,
            &AgentsHub::with_drivers(
                vec![Arc::new(driver(Vec::new(), false, true))],
                std::env::temp_dir(),
            ),
        );
        assert_eq!(no_listing.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(
            no_listing.catalog_reason,
            Some(CatalogReason::ProtocolHasNoListing)
        );

        let plain = classify(
            &entry,
            &verified,
            &AgentsHub::with_drivers(
                vec![Arc::new(driver(Vec::new(), false, false))],
                std::env::temp_dir(),
            ),
        );
        assert_eq!(plain.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(plain.catalog_reason, Some(CatalogReason::NoRecipe));

        let driverless = classify(
            &entry,
            &verified,
            &AgentsHub::with_drivers(Vec::new(), std::env::temp_dir()),
        );
        assert_eq!(driverless.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(driverless.catalog_reason, Some(CatalogReason::NoRecipe));
    }

    #[test]
    fn adaptation_constructor_and_builder_keep_catalog_invariants() {
        let unavailable = Adaptation::new(
            "host".to_owned(),
            AdaptationStatus::Ready,
            AdaptationReason::None,
            Vec::new(),
            Vec::new(),
            false,
            Some(CatalogSource::DshDumpConfig),
        );
        assert_eq!(unavailable.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(unavailable.catalog_reason, Some(CatalogReason::NoRecipe));
        assert!(!unavailable.catalog_available);
        assert_eq!(unavailable.catalog_source, None);

        let available = Adaptation::new(
            "host".to_owned(),
            AdaptationStatus::Ready,
            AdaptationReason::None,
            Vec::new(),
            Vec::new(),
            true,
            Some(CatalogSource::CodexModelList),
        );
        assert_eq!(available.catalog_tier, CatalogTier::Catalog);
        assert_eq!(available.catalog_reason, None);
        assert!(available.catalog_available);

        let default_only = Adaptation::new(
            "host".to_owned(),
            AdaptationStatus::Ready,
            AdaptationReason::None,
            Vec::new(),
            Vec::new(),
            true,
            Some(CatalogSource::DshDumpConfig),
        )
        .with_catalog_tier(CatalogTier::DefaultOnly, None);
        assert!(!default_only.catalog_available);
        assert_eq!(default_only.catalog_reason, None);
        assert_eq!(
            default_only.catalog_source,
            Some(CatalogSource::DshDumpConfig)
        );

        let advertised = available.with_catalog_tier(
            CatalogTier::SessionAdvertised,
            Some(CatalogReason::NoRecipe),
        );
        assert!(!advertised.catalog_available);
        assert_eq!(advertised.catalog_source, None);
        assert_eq!(advertised.catalog_tier, CatalogTier::SessionAdvertised);
    }

    #[test]
    fn classify_marks_undeclared_profile_as_driver_not_registered() {
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(StubDriver {
                supported_profiles: Vec::new(),
                catalogs: vec![CatalogSource::OmpRpcAvailableModels],
                ..StubDriver::default()
            })],
            std::env::temp_dir(),
        );
        let adaptation = classify(
            &multi_profile_entry(),
            &Discovered::Verified(RuntimeHandle::mint()),
            &hub,
        );
        assert_eq!(adaptation.status, AdaptationStatus::Unadapted);
        assert_eq!(adaptation.reason, AdaptationReason::DriverNotRegistered);
        assert!(adaptation.supported_profiles.is_empty());
        assert!(
            adaptation
                .profile_bindings
                .iter()
                .all(|row| row.reason == AdaptationReason::DriverNotRegistered)
        );
    }
}
