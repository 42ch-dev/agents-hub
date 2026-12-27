use std::sync::Arc;

use agents_hub::discovery::{Discovered, Discovery};
use agents_hub::manifest::Manifest;
use agents_hub::{
    Adaptation, AdaptationReason, AdaptationStatus, AgentsHub, Capabilities, CapabilitySupport,
    CapabilitySupportSet, CatalogReason, CatalogSource, CatalogTier, Driver, DriverId,
    HostAuthStatus, ProbeReport, ProfileBinding, ProfileBindingAdaptation, PureReasoningSupport,
    Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile,
    StructuredShotSupport, Transport, classify, collapse_verdicts,
};

struct StubDriver {
    transport: Transport,
    supported_profiles: Vec<SessionProfile>,
    pure_reasoning_support: PureReasoningSupport,
    structured_shot_support: StructuredShotSupport,
    catalogs: Vec<CatalogSource>,
    model_selection: bool,
    model_provider: bool,
    reasoning_effort: bool,
    service_tier: bool,
    multimodal: bool,
    steering: bool,
}

#[async_trait::async_trait]
impl Driver for StubDriver {
    fn id(&self) -> DriverId {
        match &self.transport {
            Transport::Rpc { protocol, .. } if protocol == "omp-rpc" => DriverId::OmpRpc,
            _ => DriverId::Acp,
        }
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

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.pure_reasoning_support
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        self.structured_shot_support
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        self.catalogs.contains(&source)
    }

    fn supports_model_selection(&self) -> bool {
        self.model_selection
    }

    fn supports_model_provider(&self) -> bool {
        self.model_provider
    }

    fn supports_reasoning_effort(&self) -> bool {
        self.reasoning_effort
    }

    fn supports_service_tier(&self) -> bool {
        self.service_tier
    }

    fn supports_multimodal(&self) -> bool {
        self.multimodal
    }

    fn supports_steering(&self) -> bool {
        self.steering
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

#[test]
fn adaptation_classify_precedence_covers_five_rows() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let entry = |id: &str| {
        manifest
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("missing manifest entry {id}"))
    };
    let entry = entry("opencode");
    assert_eq!(
        entry.bindings,
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp {
                args: vec!["acp".to_owned()],
            }
        )]
    );
    let registered = AgentsHub::with_drivers(
        vec![Arc::new(StubDriver {
            transport: Transport::Acp {
                args: vec!["--stub".to_owned()],
            },
            supported_profiles: vec![SessionProfile::Agentic],
            pure_reasoning_support: PureReasoningSupport::all(CapabilitySupport::Supported),
            structured_shot_support: StructuredShotSupport::all(CapabilitySupport::Supported),
            catalogs: Vec::new(),
            model_selection: true,
            model_provider: true,
            reasoning_effort: true,
            service_tier: false,
            multimodal: false,
            steering: false,
        })],
        std::env::temp_dir(),
    );
    let empty = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let verified = || Discovered::Verified(RuntimeHandle::mint());
    let leak = "/tmp/host-home --profile sdk --mode rpc";
    let unobserved = CapabilitySupportSet::all(CapabilitySupport::Unobserved);
    let stub_support = CapabilitySupportSet::all(CapabilitySupport::NotImplemented);
    let stub_profiles = vec![SessionProfile::Agentic];
    let stub_pure_reasoning = PureReasoningSupport::all(CapabilitySupport::Supported);
    let stub_structured_shot = StructuredShotSupport::all(CapabilitySupport::Supported);
    let check = |hub: &AgentsHub,
                 discovered: &Discovered,
                 expected: (AdaptationStatus, AdaptationReason),
                 driver: Option<DriverId>,
                 supports_model_selection: bool,
                 supports_model_provider: bool,
                 supports_reasoning_effort: bool,
                 supports_service_tier: bool,
                 support: CapabilitySupportSet,
                 supported_profiles: Vec<SessionProfile>,
                 pure_reasoning_support: PureReasoningSupport,
                 structured_shot_support: StructuredShotSupport| {
        let adaptation = classify(entry, discovered, hub);
        let (catalog_available, catalog_source, catalog_tier, catalog_reason) = match discovered {
            Discovered::Verified(_) => (
                true,
                Some(CatalogSource::OpencodeModels),
                CatalogTier::Catalog,
                None,
            ),
            _ => (
                false,
                None,
                CatalogTier::Unavailable,
                Some(CatalogReason::RuntimeUnverified),
            ),
        };
        assert_eq!(
            adaptation,
            Adaptation::new(
                "opencode".to_owned(),
                expected.0,
                expected.1,
                supported_profiles,
                vec![ProfileBindingAdaptation::new(
                    "agentic".to_owned(),
                    SessionProfile::Agentic,
                    expected.0,
                    expected.1,
                    driver,
                    support,
                    supports_model_selection,
                    supports_model_provider,
                    supports_reasoning_effort,
                    supports_service_tier,
                    false,
                    false,
                    pure_reasoning_support,
                    structured_shot_support,
                    HostAuthStatus::Unobserved
                )],
                catalog_available,
                catalog_source
            )
            .with_catalog_tier(catalog_tier, catalog_reason),
            "verdict {discovered:?}"
        );
    };

    // Row 1: probe failed payload is never forwarded and outranks a missing driver.
    check(
        &empty,
        &Discovered::ProbeFailed(leak.to_owned()),
        (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::DiscoveryProbeFailed,
        ),
        None,
        false,
        false,
        false,
        false,
        unobserved,
        Vec::new(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
        StructuredShotSupport::all(CapabilitySupport::Unobserved),
    );
    // Row 2: untrusted file payload is never forwarded and outranks a missing driver.
    check(
        &empty,
        &Discovered::UntrustedFile(leak.to_owned()),
        (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::UntrustedFile,
        ),
        None,
        false,
        false,
        false,
        false,
        unobserved,
        Vec::new(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
        StructuredShotSupport::all(CapabilitySupport::Unobserved),
    );
    // Row 3: missing driver outranks verified and not-installed verdicts.
    for discovered in [verified(), Discovered::NotInstalled] {
        check(
            &empty,
            &discovered,
            (
                AdaptationStatus::Unadapted,
                AdaptationReason::DriverNotRegistered,
            ),
            None,
            false,
            false,
            false,
            false,
            unobserved,
            Vec::new(),
            PureReasoningSupport::all(CapabilitySupport::Unobserved),
            StructuredShotSupport::all(CapabilitySupport::Unobserved),
        );
    }
    // Row 4: registered driver without an installed runtime.
    check(
        &registered,
        &Discovered::NotInstalled,
        (AdaptationStatus::Unadapted, AdaptationReason::NotInstalled),
        Some(DriverId::Acp),
        true,
        true,
        true,
        false,
        stub_support,
        stub_profiles.clone(),
        stub_pure_reasoning,
        stub_structured_shot,
    );
    // Row 5: a registered driver with an installed runtime is ready.
    check(
        &registered,
        &verified(),
        (AdaptationStatus::Ready, AdaptationReason::None),
        Some(DriverId::Acp),
        true,
        true,
        true,
        false,
        stub_support,
        stub_profiles,
        stub_pure_reasoning,
        stub_structured_shot,
    );
}

#[test]
fn partial_is_not_a_status() {
    let statuses: Vec<&str> = AdaptationStatus::ALL
        .iter()
        .map(AdaptationStatus::as_str)
        .collect();
    assert_eq!(statuses, ["ready", "unadapted", "probe_failed"]);
    for status in AdaptationStatus::ALL {
        let json = serde_json::to_value(status).expect("serialize status");
        assert_eq!(json, serde_json::Value::String(status.as_str().to_owned()));
        assert_eq!(
            serde_json::from_value::<AdaptationStatus>(json).expect("deserialize status"),
            *status
        );
    }

    let reasons: Vec<&str> = AdaptationReason::ALL
        .iter()
        .map(AdaptationReason::as_str)
        .collect();
    assert_eq!(
        reasons,
        [
            "none",
            "not_installed",
            "driver_not_registered",
            "untrusted_file",
            "discovery_probe_failed",
        ]
    );
    for reason in AdaptationReason::ALL {
        let json = serde_json::to_value(reason).expect("serialize reason");
        assert_eq!(json, serde_json::Value::String(reason.as_str().to_owned()));
        assert_eq!(
            serde_json::from_value::<AdaptationReason>(json).expect("deserialize reason"),
            *reason
        );
    }

    for removed in [
        "detection_only",
        "model_server",
        "no_headless_transport",
        "partial",
        "js_permission_callbacks_unsupported",
    ] {
        assert!(!statuses.contains(&removed), "removed status {removed}");
        assert!(!reasons.contains(&removed), "removed reason {removed}");
    }
    assert!(serde_json::from_value::<AdaptationStatus>(serde_json::json!("partial")).is_err());
    assert!(
        serde_json::from_value::<AdaptationReason>(serde_json::json!(
            "js_permission_callbacks_unsupported"
        ))
        .is_err()
    );
}

#[test]
fn collapse_verdicts_verified_outranks_non_verified() {
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[
            {"id":"fixture","command":"fixture","aliases":["fixture-alias"],"bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}
        ]}"#,
    )
    .expect("fixture manifest");
    let candidates = |primary: Discovered| -> Vec<(String, Discovered)> {
        vec![
            ("fixture".to_owned(), primary),
            (
                "fixture-alias".to_owned(),
                Discovered::Verified(RuntimeHandle::mint()),
            ),
        ]
    };
    for primary in [
        Discovered::NotInstalled,
        Discovered::UntrustedFile("/tmp/secret".to_owned()),
        Discovered::ProbeFailed("probe failed".to_owned()),
    ] {
        let verdicts = collapse_verdicts(&manifest, &candidates(primary.clone()));
        assert!(
            matches!(verdicts.get("fixture"), Some(Discovered::Verified(_))),
            "primary {primary:?} masked verified alias"
        );
    }

    let reversed: Vec<(String, Discovered)> = vec![
        (
            "fixture".to_owned(),
            Discovered::Verified(RuntimeHandle::mint()),
        ),
        ("fixture-alias".to_owned(), Discovered::NotInstalled),
    ];
    let verdicts = collapse_verdicts(&manifest, &reversed);
    assert!(
        matches!(verdicts.get("fixture"), Some(Discovered::Verified(_))),
        "verified primary must survive later uninstalled aliases"
    );
}

#[test]
fn adaptation_classify_partial_driver_multi_binding_host_stays_consistent() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let omp = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "omp")
        .expect("omp manifest entry")
        .clone();
    assert_eq!(omp.bindings.len(), 3);
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(StubDriver {
            transport: Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            supported_profiles: vec![SessionProfile::PureReasoning],
            pure_reasoning_support: PureReasoningSupport::all(CapabilitySupport::Supported),
            structured_shot_support: StructuredShotSupport::all(
                CapabilitySupport::ProtocolUnsupported,
            ),
            catalogs: vec![CatalogSource::OmpRpcAvailableModels],
            model_selection: false,
            model_provider: false,
            reasoning_effort: false,
            service_tier: false,
            multimodal: false,
            steering: false,
        })],
        std::env::temp_dir(),
    );
    let adaptation = classify(&omp, &Discovered::Verified(RuntimeHandle::mint()), &hub);
    assert_eq!(adaptation.status, AdaptationStatus::Ready);
    assert_eq!(adaptation.reason, AdaptationReason::None);
    assert_eq!(
        adaptation.supported_profiles,
        vec![SessionProfile::PureReasoning]
    );
    assert_eq!(adaptation.profile_bindings.len(), 3);
    let unobserved = CapabilitySupportSet::all(CapabilitySupport::Unobserved);
    assert_eq!(
        adaptation.profile_bindings[0],
        ProfileBindingAdaptation::new(
            "acp".to_owned(),
            SessionProfile::Agentic,
            AdaptationStatus::Unadapted,
            AdaptationReason::DriverNotRegistered,
            None,
            unobserved,
            false,
            false,
            false,
            false,
            false,
            false,
            PureReasoningSupport::all(CapabilitySupport::Unobserved),
            StructuredShotSupport::all(CapabilitySupport::Unobserved),
            HostAuthStatus::Unobserved
        )
    );
    assert_eq!(
        adaptation.profile_bindings[1],
        ProfileBindingAdaptation::new(
            "pure_reasoning".to_owned(),
            SessionProfile::PureReasoning,
            AdaptationStatus::Ready,
            AdaptationReason::None,
            Some(DriverId::OmpRpc),
            CapabilitySupportSet::all(CapabilitySupport::NotImplemented),
            false,
            false,
            false,
            false,
            false,
            false,
            PureReasoningSupport::all(CapabilitySupport::Supported),
            StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
            HostAuthStatus::Unobserved
        )
    );
    assert_eq!(
        adaptation.profile_bindings[2],
        ProfileBindingAdaptation::new(
            "structured_shot".to_owned(),
            SessionProfile::StructuredShot,
            AdaptationStatus::Unadapted,
            AdaptationReason::DriverNotRegistered,
            None,
            unobserved,
            false,
            false,
            false,
            false,
            false,
            false,
            PureReasoningSupport::all(CapabilitySupport::Unobserved),
            StructuredShotSupport::all(CapabilitySupport::Unobserved),
            HostAuthStatus::Unobserved
        )
    );
    assert!(adaptation.catalog_available);
    assert_eq!(
        adaptation.catalog_source,
        Some(CatalogSource::OmpRpcAvailableModels)
    );
}

#[test]
fn classify_catalog_availability_requires_verified_discovery_and_catalog_support() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let opencode = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "opencode")
        .expect("opencode manifest entry")
        .clone();
    let with_catalog = AgentsHub::with_drivers(
        vec![Arc::new(StubDriver {
            transport: Transport::Acp {
                args: vec!["acp".to_owned()],
            },
            supported_profiles: vec![SessionProfile::Agentic],
            pure_reasoning_support: PureReasoningSupport::all(
                CapabilitySupport::ProtocolUnsupported,
            ),
            structured_shot_support: StructuredShotSupport::all(
                CapabilitySupport::ProtocolUnsupported,
            ),
            catalogs: vec![CatalogSource::OpencodeModels],
            model_selection: false,
            model_provider: false,
            reasoning_effort: false,
            service_tier: false,
            multimodal: false,
            steering: false,
        })],
        std::env::temp_dir(),
    );
    let without_catalog = AgentsHub::with_drivers(
        vec![Arc::new(StubDriver {
            transport: Transport::Acp {
                args: vec!["acp".to_owned()],
            },
            supported_profiles: vec![SessionProfile::Agentic],
            pure_reasoning_support: PureReasoningSupport::all(
                CapabilitySupport::ProtocolUnsupported,
            ),
            structured_shot_support: StructuredShotSupport::all(
                CapabilitySupport::ProtocolUnsupported,
            ),
            catalogs: Vec::new(),
            model_selection: false,
            model_provider: false,
            reasoning_effort: false,
            service_tier: false,
            multimodal: false,
            steering: false,
        })],
        std::env::temp_dir(),
    );
    let verified = Discovered::Verified(RuntimeHandle::mint());

    let available = classify(&opencode, &verified, &with_catalog);
    assert!(available.catalog_available);
    assert_eq!(
        available.catalog_source,
        Some(CatalogSource::OpencodeModels)
    );
    let not_installed = classify(&opencode, &Discovered::NotInstalled, &with_catalog);
    assert!(!not_installed.catalog_available);
    assert_eq!(not_installed.catalog_source, None);
    let unsupported = classify(&opencode, &verified, &without_catalog);
    assert!(unsupported.catalog_available);
    assert_eq!(unsupported.catalog_tier, CatalogTier::Catalog);
    assert_eq!(unsupported.catalog_reason, None);
    assert_eq!(
        unsupported.catalog_source,
        Some(CatalogSource::OpencodeModels)
    );
}

#[test]
fn classify_surfaces_driver_multimodal_and_steering_support() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let opencode = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "opencode")
        .expect("opencode manifest entry")
        .clone();
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(StubDriver {
            transport: Transport::Acp {
                args: vec!["--stub".to_owned()],
            },
            supported_profiles: vec![SessionProfile::Agentic],
            pure_reasoning_support: PureReasoningSupport::all(CapabilitySupport::Supported),
            structured_shot_support: StructuredShotSupport::all(CapabilitySupport::Supported),
            catalogs: Vec::new(),
            model_selection: false,
            model_provider: false,
            reasoning_effort: false,
            service_tier: false,
            multimodal: true,
            steering: true,
        })],
        std::env::temp_dir(),
    );
    let adaptation = classify(
        &opencode,
        &Discovered::Verified(RuntimeHandle::mint()),
        &hub,
    );
    assert_eq!(adaptation.profile_bindings.len(), 1);
    assert!(adaptation.profile_bindings[0].supports_multimodal);
    assert!(adaptation.profile_bindings[0].supports_steering);
}

struct ProjectionDriver {
    transport: Transport,
    permission_policy: bool,
}

#[async_trait::async_trait]
impl Driver for ProjectionDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            permission_policy: self.permission_policy,
            ..Capabilities::default()
        }
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic]
    }

    fn supports_sandbox_policy(&self) -> bool {
        true
    }

    fn supports_instructions(&self) -> bool {
        true
    }

    fn supports_max_turns(&self) -> bool {
        true
    }

    fn supports_session_env(&self) -> bool {
        true
    }

    fn supports_set_model(&self) -> bool {
        true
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

#[test]
fn classify_projects_full_capability_matrix_and_new_defaults_to_false() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let opencode = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "opencode")
        .expect("opencode manifest entry")
        .clone();
    let transport = Transport::Acp {
        args: vec!["--projection".to_owned()],
    };
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(ProjectionDriver {
            transport: transport.clone(),
            permission_policy: true,
        })],
        std::env::temp_dir(),
    );
    let adaptation = classify(
        &opencode,
        &Discovered::Verified(RuntimeHandle::mint()),
        &hub,
    );
    let row = &adaptation.profile_bindings[0];
    assert!(row.supports_sandbox_policy);
    assert!(row.supports_instructions);
    assert!(row.supports_max_turns);
    assert!(row.supports_session_env);
    assert!(row.supports_set_model);
    assert!(row.supports_interactive_approval);

    let denied_hub = AgentsHub::with_drivers(
        vec![Arc::new(ProjectionDriver {
            transport,
            permission_policy: false,
        })],
        std::env::temp_dir(),
    );
    let denied = classify(
        &opencode,
        &Discovered::Verified(RuntimeHandle::mint()),
        &denied_hub,
    );
    assert!(!denied.profile_bindings[0].supports_interactive_approval);

    let legacy = ProfileBindingAdaptation::new(
        "agentic".to_owned(),
        SessionProfile::Agentic,
        AdaptationStatus::Ready,
        AdaptationReason::None,
        Some(DriverId::Acp),
        CapabilitySupportSet::all(CapabilitySupport::Supported),
        false,
        false,
        false,
        false,
        false,
        false,
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
        StructuredShotSupport::all(CapabilitySupport::Unobserved),
        HostAuthStatus::Unobserved,
    );
    assert!(!legacy.supports_sandbox_policy);
    assert!(!legacy.supports_instructions);
    assert!(!legacy.supports_max_turns);
    assert!(!legacy.supports_session_env);
    assert!(!legacy.supports_set_model);
    assert!(!legacy.supports_interactive_approval);
    let built = legacy
        .with_supports_sandbox_policy(true)
        .with_supports_instructions(true)
        .with_supports_max_turns(true)
        .with_supports_session_env(true)
        .with_supports_set_model(true)
        .with_supports_interactive_approval(true);
    assert!(built.supports_sandbox_policy);
    assert!(built.supports_instructions);
    assert!(built.supports_max_turns);
    assert!(built.supports_session_env);
    assert!(built.supports_set_model);
    assert!(built.supports_interactive_approval);
}
