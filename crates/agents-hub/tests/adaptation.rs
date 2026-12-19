use std::sync::Arc;

use agents_hub::discovery::{Discovered, Discovery};
use agents_hub::manifest::Manifest;
use agents_hub::{
    Adaptation, AdaptationReason, AdaptationStatus, AgentsHub, Capabilities, CapabilitySupport,
    CapabilitySupportSet, Driver, DriverId, ProbeReport, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile, Transport, classify,
    collapse_verdicts,
};

struct StubDriver {
    transport: Transport,
    supported_profiles: Vec<SessionProfile>,
    pure_reasoning_support: PureReasoningSupport,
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

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.pure_reasoning_support
    }

    async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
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
fn classify_precedence_covers_five_rows() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    let entry = |id: &str| {
        manifest
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("missing manifest entry {id}"))
    };
    let transport = entry("opencode").transport.clone();
    let registered = AgentsHub::with_drivers(
        vec![Arc::new(StubDriver {
            transport: Transport::Acp {
                args: vec!["--stub".to_owned()],
            },
            supported_profiles: vec![SessionProfile::PureReasoning],
            pure_reasoning_support: PureReasoningSupport::all(CapabilitySupport::Supported),
        })],
        std::env::temp_dir(),
    );
    let empty = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let verified = || Discovered::Verified(RuntimeHandle::mint());
    let leak = "/tmp/host-home --profile sdk --mode rpc";
    let unobserved = CapabilitySupportSet::all(CapabilitySupport::Unobserved);
    let stub_support = CapabilitySupportSet::all(CapabilitySupport::NotImplemented);
    let stub_profiles = vec![SessionProfile::PureReasoning];
    let stub_pure_reasoning = PureReasoningSupport::all(CapabilitySupport::Supported);
    let check = |hub: &AgentsHub,
                 discovered: &Discovered,
                 expected: (AdaptationStatus, AdaptationReason),
                 support: CapabilitySupportSet,
                 supported_profiles: Vec<SessionProfile>,
                 pure_reasoning_support: PureReasoningSupport| {
        let adaptation = classify("opencode", &transport, discovered, hub);
        assert_eq!(
            adaptation,
            Adaptation {
                entry: "opencode".to_owned(),
                status: expected.0,
                reason: expected.1,
                support,
                supported_profiles,
                pure_reasoning_support,
            },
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
        unobserved,
        Vec::new(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
    );
    // Row 2: untrusted file payload is never forwarded and outranks a missing driver.
    check(
        &empty,
        &Discovered::UntrustedFile(leak.to_owned()),
        (
            AdaptationStatus::ProbeFailed,
            AdaptationReason::UntrustedFile,
        ),
        unobserved,
        Vec::new(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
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
            unobserved,
            Vec::new(),
            PureReasoningSupport::all(CapabilitySupport::Unobserved),
        );
    }
    // Row 4: registered driver without an installed runtime.
    check(
        &registered,
        &Discovered::NotInstalled,
        (AdaptationStatus::Unadapted, AdaptationReason::NotInstalled),
        stub_support,
        stub_profiles.clone(),
        stub_pure_reasoning,
    );
    // Row 5: a registered driver with an installed runtime is ready.
    check(
        &registered,
        &verified(),
        (AdaptationStatus::Ready, AdaptationReason::None),
        stub_support,
        stub_profiles,
        stub_pure_reasoning,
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
        r#"{"version":1,"entries":[
            {"id":"fixture","command":"fixture","aliases":["fixture-alias"],"transport":{"acp":{"args":[]}}}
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
