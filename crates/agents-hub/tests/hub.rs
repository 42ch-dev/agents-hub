use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::discovery::ProbeEnv;
use agents_hub::{
    AbortObservation, AgentsHub, Attestation, Capabilities, CapabilitySupport,
    CapabilitySupportSet, CatalogBinding, CatalogSource, Cleanup, ContentBlock, Driver, DriverId,
    FailureStage, FrameSink, HostAuthStatus, LeaderExit, McpServer, McpTransport, ModelCatalog,
    ModelInfo, ModelSelection, PermissionMode, ProbeReport, ProfileBinding, ProviderInfo,
    PureReasoningSupport, ReclaimProof, ReclaimReason, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, SandboxPolicy, Sdk, Session, SessionHandle, SessionOptions, SessionProfile,
    StopReason, StructuredShotSupport, Transport, TreeExit, TurnOutcome, TurnRequest,
    VerifiedRuntime, same_transport,
};

struct StubDriver {
    id: DriverId,
    transport: Transport,
    declared: Capabilities,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Driver for StubDriver {
    fn id(&self) -> DriverId {
        self.id
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.declared
    }

    async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Refusal::Unsupported.into())
    }

    async fn list_models(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Refusal::Unsupported.into())
    }

    async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(Refusal::Unsupported.into())
    }
}

fn stub(id: DriverId, transport: Transport, declared: Capabilities) -> Arc<dyn Driver> {
    counting_stub(id, transport, declared).0
}

fn counting_stub(
    id: DriverId,
    transport: Transport,
    declared: Capabilities,
) -> (Arc<dyn Driver>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    (
        Arc::new(StubDriver {
            id,
            transport,
            declared,
            calls: Arc::clone(&calls),
        }),
        calls,
    )
}

fn builtin_transports() -> [(Transport, DriverId, &'static str); 7] {
    [
        (Transport::Acp { args: Vec::new() }, DriverId::Acp, "acp"),
        (
            Transport::NativeSdk {
                sdk: Sdk::Claude,
                args: Vec::new(),
            },
            DriverId::Claude,
            "claude",
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Codex,
                args: Vec::new(),
            },
            DriverId::Codex,
            "codex",
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            },
            DriverId::Dsh,
            "dsh",
        ),
        (
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::OmpRpc,
            "omp-rpc",
        ),
        (
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::PiRpc,
            "pi-rpc",
        ),
        (
            Transport::Headless {
                protocol: "omp-headless".to_owned(),
                args: Vec::new(),
            },
            DriverId::OmpStructuredShot,
            "omp-structured-shot",
        ),
    ]
}

fn binding(id: &str, profiles: &[SessionProfile], transport: Transport) -> ProfileBinding {
    ProfileBinding::new(id.to_owned(), profiles.to_vec(), transport)
}

fn issued_runtime(
    hub: &AgentsHub,
    bindings: Vec<ProfileBinding>,
    catalog: Option<CatalogBinding>,
) -> RuntimeHandle {
    let directory = tempfile::tempdir().expect("fixture directory");
    let executable = directory.path().join("fixture");
    std::fs::write(&executable, b"#!/bin/sh\n").expect("write fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("mark fixture executable");
    }
    let runtime = VerifiedRuntime::verify("fixture".to_owned(), bindings, catalog, &executable)
        .expect("verify fixture");
    let _ = directory.keep();
    hub.registry().issue(runtime)
}

fn issued_handle(hub: &AgentsHub, transport: Transport) -> RuntimeHandle {
    issued_runtime(
        hub,
        vec![binding("agentic", &[SessionProfile::Agentic], transport)],
        None,
    )
}

#[test]
fn same_transport_matches_variant_and_identity_ignoring_args() {
    let acp = Transport::Acp {
        args: vec!["acp".to_owned()],
    };
    let native = Transport::NativeSdk {
        sdk: Sdk::Dsh,
        args: vec!["--profile".to_owned(), "sdk".to_owned()],
    };
    let rpc = Transport::Rpc {
        protocol: "omp-rpc".to_owned(),
        args: vec!["--mode".to_owned(), "rpc".to_owned()],
    };

    let transports = [&acp, &native, &rpc];
    for (left_index, left) in transports.iter().enumerate() {
        for (right_index, right) in transports.iter().enumerate() {
            assert_eq!(
                same_transport(left, right),
                left_index == right_index,
                "{left_index}/{right_index}"
            );
        }
    }

    assert!(same_transport(&acp, &Transport::Acp { args: Vec::new() }));
    assert!(same_transport(
        &native,
        &Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        }
    ));
    assert!(same_transport(
        &rpc,
        &Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    ));

    assert!(!same_transport(
        &native,
        &Transport::NativeSdk {
            sdk: Sdk::Claude,
            args: vec!["--profile".to_owned(), "sdk".to_owned()],
        }
    ));
    assert!(!same_transport(
        &rpc,
        &Transport::Rpc {
            protocol: "pi-rpc".to_owned(),
            args: vec!["--mode".to_owned(), "rpc".to_owned()],
        }
    ));
}

#[test]
fn driver_lookup_miss_returns_unsupported_and_names_feature() {
    let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    for (transport, _, feature) in builtin_transports() {
        let error = hub.driver(&transport).err().expect("no registered driver");
        assert_eq!(error.code, Refusal::Unsupported, "{transport:?}");
        assert!(
            error.message.contains(feature),
            "missing-driver refusal for {transport:?} did not name `{feature}`: {}",
            error.message
        );
    }
}

#[test]
fn first_registered_driver_wins() {
    let transport = Transport::Rpc {
        protocol: "fixture".to_owned(),
        args: Vec::new(),
    };
    let first = stub(DriverId::Acp, transport.clone(), Capabilities::default());
    let second = stub(
        DriverId::Claude,
        Transport::Rpc {
            protocol: "fixture".to_owned(),
            args: vec!["--other".to_owned()],
        },
        Capabilities::default(),
    );
    let hub = AgentsHub::with_drivers(vec![first], std::env::temp_dir());
    hub.register_driver(second);
    let driver = hub.driver(&transport).expect("registered driver");
    assert_eq!(driver.id(), DriverId::Acp);
}

#[test]
fn builtin_driver_presence_agrees_with_enabled_features_and_names_missing_feature() {
    let hub = AgentsHub::new();
    let enabled = [
        cfg!(feature = "acp"),
        cfg!(feature = "claude"),
        cfg!(feature = "codex"),
        cfg!(feature = "dsh"),
        cfg!(feature = "omp-rpc"),
        cfg!(feature = "pi-rpc"),
        cfg!(feature = "omp-structured-shot"),
    ];
    for ((transport, expected, feature), enabled) in builtin_transports().into_iter().zip(enabled) {
        match hub.driver(&transport) {
            Ok(driver) => {
                assert!(enabled, "unexpected driver for {transport:?}");
                assert_eq!(driver.id(), expected);
                assert_eq!(
                    driver.declared(),
                    driver.support().to_capabilities(),
                    "built-in driver {expected:?} declared projection"
                );
            }
            Err(error) => {
                assert!(!enabled, "missing driver for {transport:?}");
                assert_eq!(error.code, Refusal::Unsupported, "{transport:?}");
                assert!(
                    error.message.contains(feature),
                    "missing-driver refusal for {transport:?} did not name `{feature}`: {}",
                    error.message
                );
            }
        }
    }
    #[cfg(feature = "acp")]
    {
        let driver = agents_hub::AcpDriver::new();
        let all_true = Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: true,
            resume: true,
        };
        assert!(driver.declared().resume);
        assert_eq!(driver.declared().narrow(all_true), driver.declared());
    }
}

#[test]
fn runtime_handle_round_trips_issued_handle() {
    let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let transport = Transport::Rpc {
        protocol: "fixture".to_owned(),
        args: vec!["--mode".to_owned(), "rpc".to_owned()],
    };
    let handle = issued_handle(&hub, transport);
    let token = handle.as_str().to_owned();

    assert_eq!(hub.runtime_handle(&token).expect("issued handle"), handle);
}

#[test]
fn unknown_runtime_token_is_refused() {
    let hub = AgentsHub::new();
    for token in ["", "rt_unknown", "not-a-handle"] {
        assert_eq!(
            hub.runtime_handle(token)
                .expect_err("unknown runtime handle")
                .code,
            Refusal::UnknownRuntime
        );
    }
}

#[test]
fn cwd_is_configured_by_new_with_drivers_and_with_cwd() {
    let directory = tempfile::tempdir().expect("fixture directory");
    assert_eq!(AgentsHub::new().cwd(), std::env::temp_dir());
    assert_eq!(
        AgentsHub::new().with_cwd(directory.path()).cwd(),
        directory.path()
    );
    let explicit = directory.path().join("explicit");
    let hub = AgentsHub::with_drivers(Vec::new(), &explicit);
    assert_eq!(hub.cwd(), explicit.as_path());
}

#[tokio::test]
async fn registered_runtime_delegates_to_its_driver() {
    let transport = Transport::Rpc {
        protocol: "stub".to_owned(),
        args: Vec::new(),
    };
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let hub = AgentsHub::with_drivers(
        vec![stub(DriverId::OmpRpc, transport.clone(), declared)],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport);

    assert_eq!(
        hub.capabilities_for(&handle, SessionProfile::Agentic)
            .expect("declared capabilities"),
        declared
    );
    assert_eq!(
        hub.capability_support_for(&handle, SessionProfile::Agentic)
            .expect("driver support"),
        CapabilitySupportSet::from_capabilities(declared)
    );
    assert_eq!(
        hub.supported_profiles(&handle).expect("driver profiles"),
        vec![SessionProfile::Agentic]
    );
    assert_eq!(
        hub.pure_reasoning_support_for(&handle, SessionProfile::Agentic)
            .expect("pure support"),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        hub.structured_shot_support_for(&handle, SessionProfile::Agentic)
            .expect("one shot support"),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        hub.probe_for(&handle, SessionProfile::Agentic)
            .await
            .expect_err("stub probe refuses")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        hub.list_models(&handle)
            .await
            .expect_err("default catalog refuses")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        hub.open_session(&handle, SessionOptions::new(hub.cwd()))
            .await
            .err()
            .expect("stub open refuses")
            .code,
        Refusal::Unsupported
    );

    let unregistered = RuntimeHandle::mint();
    for code in [
        hub.capabilities_for(&unregistered, SessionProfile::Agentic)
            .expect_err("unregistered handle")
            .code,
        hub.capability_support_for(&unregistered, SessionProfile::Agentic)
            .expect_err("unregistered handle")
            .code,
        hub.supported_profiles(&unregistered)
            .expect_err("unregistered handle")
            .code,
        hub.pure_reasoning_support_for(&unregistered, SessionProfile::Agentic)
            .expect_err("unregistered handle")
            .code,
        hub.structured_shot_support_for(&unregistered, SessionProfile::Agentic)
            .expect_err("unregistered handle")
            .code,
    ] {
        assert_eq!(code, Refusal::UnknownRuntime);
    }
}

struct SupportProbeDriver {
    transport: Transport,
}

#[async_trait::async_trait]
impl Driver for SupportProbeDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            ..Capabilities::default()
        }
    }

    fn support(&self) -> CapabilitySupportSet {
        CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            permission_policy: CapabilitySupport::Supported,
            mcp_injection: CapabilitySupport::NotImplemented,
            resume: CapabilitySupport::NotImplemented,
        }
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        let support = self
            .support()
            .narrowed(&Capabilities {
                streaming: true,
                ..Capabilities::default()
            })
            .with("cancel", CapabilitySupport::ProtocolUnsupported);
        Ok(ProbeReport::new(
            runtime.clone(),
            self.id(),
            profile,
            support.to_capabilities(),
            support,
            self.supported_profiles(),
            self.pure_reasoning_support(),
            self.structured_shot_support(),
            HostAuthStatus::Unobserved,
            Duration::ZERO,
        ))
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

#[tokio::test]
async fn probe_narrowing_marks_unobserved_and_host_auth_unavailable() {
    let transport = Transport::Acp { args: Vec::new() };
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(SupportProbeDriver {
            transport: transport.clone(),
        })],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport);
    assert_eq!(
        hub.host_auth_status_for(&handle, SessionProfile::Agentic)
            .expect("initial host auth"),
        HostAuthStatus::Unobserved
    );
    assert_eq!(
        hub.capability_support_for(&handle, SessionProfile::Agentic)
            .expect("declared driver support"),
        CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            permission_policy: CapabilitySupport::Supported,
            mcp_injection: CapabilitySupport::NotImplemented,
            resume: CapabilitySupport::NotImplemented,
        }
    );
    let report = hub
        .probe_for(&handle, SessionProfile::Agentic)
        .await
        .expect("probe succeeds");
    assert_eq!(report.profile, SessionProfile::Agentic);
    assert_eq!(report.support.streaming, CapabilitySupport::Supported);
    assert_eq!(
        report.support.cancel,
        CapabilitySupport::ProtocolUnsupported
    );
    assert_eq!(
        report.support.permission_policy,
        CapabilitySupport::Unobserved
    );
    assert_eq!(
        report.support.mcp_injection,
        CapabilitySupport::NotImplemented
    );
    assert_eq!(report.supported_profiles, vec![SessionProfile::Agentic]);
    assert_eq!(
        report.pure_reasoning_support,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        report.structured_shot_support,
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(report.negotiated, report.support.to_capabilities());
    assert!(report.negotiated.streaming);
    assert!(!report.negotiated.cancel);
    assert!(!report.negotiated.permission_policy);
}

#[derive(Clone, Copy, Default)]
struct DriverFeatures {
    sandbox: bool,
    instructions: bool,
    max_turns: bool,
    session_env: bool,
}

struct UnmanagedDriver {
    transport: Transport,
    declared: Capabilities,
    features: DriverFeatures,
    opened: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Driver for UnmanagedDriver {
    fn id(&self) -> DriverId {
        DriverId::Claude
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        self.declared
    }

    fn supports_sandbox_policy(&self) -> bool {
        self.features.sandbox
    }

    fn supports_instructions(&self) -> bool {
        self.features.instructions
    }

    fn supports_max_turns(&self) -> bool {
        self.features.max_turns
    }

    fn supports_session_env(&self) -> bool {
        self.features.session_env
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
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(UnmanagedSession))
    }
}

struct UnmanagedSession;

#[async_trait::async_trait]
impl Session for UnmanagedSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Ok(ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::Gone,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::Failed {
                detail: "session did not run reclaim".to_owned(),
            },
        ))
    }
}

fn unmanaged_hub() -> (AgentsHub, RuntimeHandle, Arc<AtomicUsize>) {
    feature_hub(
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            ..Capabilities::default()
        },
        DriverFeatures::default(),
    )
}

fn feature_hub(
    declared: Capabilities,
    features: DriverFeatures,
) -> (AgentsHub, RuntimeHandle, Arc<AtomicUsize>) {
    let transport = Transport::NativeSdk {
        sdk: Sdk::Claude,
        args: Vec::new(),
    };
    let opened = Arc::new(AtomicUsize::new(0));
    let driver = Arc::new(UnmanagedDriver {
        transport: transport.clone(),
        declared,
        features,
        opened: Arc::clone(&opened),
    });
    let hub = AgentsHub::with_drivers(vec![driver], std::env::temp_dir());
    let handle = issued_handle(&hub, transport);
    (hub, handle, opened)
}

#[tokio::test]
async fn bounded_session_steer_forwards_default_unsupported() {
    let (hub, handle, opened) = unmanaged_hub();
    let session = hub
        .open_session(&handle, SessionOptions::new(hub.cwd()))
        .await
        .expect("open session");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    let refused = session
        .steer("redirect".to_owned())
        .await
        .expect_err("default session steer is unsupported");
    assert_eq!(refused.code, Refusal::Unsupported);
    session.close().await.expect("close");
}

#[tokio::test]
async fn permission_modes_requiring_policy_refuse_before_spawn() {
    let (hub, handle, opened) = unmanaged_hub();
    for mode in [PermissionMode::AllowAll, PermissionMode::Interactive] {
        let refused = hub
            .open_session(
                &handle,
                SessionOptions::new(hub.cwd()).with_permission_mode(mode),
            )
            .await
            .err()
            .expect("permission mode needs a driver that routes permission requests");
        assert_eq!(refused.code, Refusal::Unsupported, "{mode:?}");
    }
    assert_eq!(opened.load(Ordering::SeqCst), 0);

    let (hub, handle, opened) = feature_hub(
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            ..Capabilities::default()
        },
        DriverFeatures::default(),
    );
    let session = hub
        .open_session(
            &handle,
            SessionOptions::new(hub.cwd()).with_permission_mode(PermissionMode::Interactive),
        )
        .await
        .expect("interactive opens on a permission-policy driver");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");
}

#[tokio::test]
async fn sandbox_policy_maps_only_on_supporting_drivers() {
    let policies = [
        SandboxPolicy::ReadOnly,
        SandboxPolicy::WorkspaceWrite,
        SandboxPolicy::FullAccess,
    ];
    let (hub, handle, opened) = unmanaged_hub();
    for policy in policies {
        let refused = hub
            .open_session(
                &handle,
                SessionOptions::new(hub.cwd()).with_sandbox_policy(policy),
            )
            .await
            .err()
            .expect("sandbox policy needs driver support");
        assert_eq!(refused.code, Refusal::Unsupported, "{policy:?}");
    }
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    let session = hub
        .open_session(&handle, SessionOptions::new(hub.cwd()))
        .await
        .expect("host default opens");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");

    let (hub, handle, opened) = feature_hub(
        streaming_and_cancel(),
        DriverFeatures {
            sandbox: true,
            ..DriverFeatures::default()
        },
    );
    for policy in policies {
        let session = hub
            .open_session(
                &handle,
                SessionOptions::new(hub.cwd()).with_sandbox_policy(policy),
            )
            .await
            .expect("supporting driver accepts sandbox policy");
        session.close().await.expect("close");
    }
    assert_eq!(opened.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn instructions_and_max_turns_require_driver_support_before_spawn() {
    let (hub, handle, opened) = unmanaged_hub();
    let refused = hub
        .open_session(
            &handle,
            SessionOptions::new(hub.cwd()).with_instructions(Some("follow rules".to_owned())),
        )
        .await
        .err()
        .expect("instructions need driver support");
    assert_eq!(refused.code, Refusal::Unsupported);
    let refused = hub
        .open_session(
            &handle,
            SessionOptions::new(hub.cwd()).with_max_turns(Some(2)),
        )
        .await
        .err()
        .expect("max_turns needs driver support");
    assert_eq!(refused.code, Refusal::Unsupported);
    let invalid = hub
        .open_session(
            &handle,
            SessionOptions::new(hub.cwd()).with_max_turns(Some(0)),
        )
        .await
        .err()
        .expect("zero max_turns is invalid");
    assert_eq!(invalid.code, Refusal::InvalidInput);
    assert_eq!(opened.load(Ordering::SeqCst), 0);

    let (hub, handle, opened) = feature_hub(
        streaming_and_cancel(),
        DriverFeatures {
            instructions: true,
            max_turns: true,
            ..DriverFeatures::default()
        },
    );
    let session = hub
        .open_session(
            &handle,
            SessionOptions::new(hub.cwd())
                .with_instructions(Some("follow rules".to_owned()))
                .with_max_turns(Some(2)),
        )
        .await
        .expect("supporting driver accepts instructions and max_turns");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_env_overlay_is_validated_merged_and_never_leaked() {
    const SECRET: &str = "sentinel-session-env-value";
    let (hub, handle, opened) = unmanaged_hub();
    for (label, env) in [
        (
            "invalid key",
            vec![("BAD=KEY".to_owned(), SECRET.to_owned())],
        ),
        (
            "invalid value",
            vec![("FIXTURE_SESSION".to_owned(), format!("bad\0{SECRET}"))],
        ),
    ] {
        let options = SessionOptions::new(hub.cwd()).with_env(env);
        let debug = format!("{options:?}");
        assert!(!debug.contains(SECRET), "{label}: Debug leaked env value");
        let refused = hub
            .open_session(&handle, options)
            .await
            .err()
            .expect("invalid env overlay must be refused");
        assert_eq!(refused.code, Refusal::InvalidInput, "{label}");
        let text = format!("{refused} {refused:?}");
        assert!(!text.contains(SECRET), "{label}: refusal leaked env value");
        assert!(!text.contains("BAD=KEY"), "{label}: refusal leaked env key");
    }
    let options = SessionOptions::new(hub.cwd())
        .with_env(vec![("FIXTURE_SESSION".to_owned(), SECRET.to_owned())]);
    let refused = hub
        .open_session(&handle, options)
        .await
        .err()
        .expect("env overlay needs driver support");
    assert_eq!(refused.code, Refusal::Unsupported);
    let text = format!("{refused} {refused:?}");
    assert!(!text.contains(SECRET), "refusal leaked env value");
    assert_eq!(opened.load(Ordering::SeqCst), 0);

    let (hub, handle, opened) = feature_hub(
        streaming_and_cancel(),
        DriverFeatures {
            session_env: true,
            ..DriverFeatures::default()
        },
    );
    let session = hub
        .open_session(
            &handle,
            SessionOptions::new(hub.cwd())
                .with_env(vec![("FIXTURE_SESSION".to_owned(), SECRET.to_owned())]),
        )
        .await
        .expect("supporting driver accepts env overlay");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");
}

#[tokio::test]
async fn deny_all_opens_agentic_on_unmanaged_drivers() {
    let (hub, handle, opened) = unmanaged_hub();
    let session = hub
        .open_session(&handle, SessionOptions::new(hub.cwd()))
        .await
        .expect("deny all opens on unmanaged drivers");
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");
}

#[tokio::test]
async fn invalidated_and_unissued_handles_refuse_before_driver_call() {
    let transport = Transport::Rpc {
        protocol: "stub".to_owned(),
        args: Vec::new(),
    };
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let (driver, calls) = counting_stub(DriverId::OmpRpc, transport.clone(), declared);
    let hub = AgentsHub::with_drivers(vec![driver], std::env::temp_dir());
    let handle = issued_handle(&hub, transport.clone());

    assert_eq!(
        hub.capabilities_for(&handle, SessionProfile::Agentic)
            .expect("issued registration"),
        declared
    );
    let before = calls.load(Ordering::SeqCst);
    assert!(before > 0, "driver declared must be consulted");

    hub.registry().invalidate(&handle);
    let options = SessionOptions::new(hub.cwd());
    assert_eq!(
        hub.capabilities_for(&handle, SessionProfile::Agentic)
            .expect_err("invalidated")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.probe_for(&handle, SessionProfile::Agentic)
            .await
            .expect_err("invalidated")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.list_models(&handle)
            .await
            .expect_err("invalidated")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.open_session(&handle, options)
            .await
            .err()
            .expect("invalidated")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        before,
        "driver must not be called for an invalidated handle"
    );

    let minted = RuntimeHandle::mint();
    assert_eq!(
        hub.runtime_handle(minted.as_str())
            .expect_err("minted handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.capabilities_for(&minted, SessionProfile::Agentic)
            .expect_err("minted")
            .code,
        Refusal::UnknownRuntime
    );

    let foreign_hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let foreign = issued_handle(&foreign_hub, transport.clone());
    assert_eq!(
        hub.runtime_handle(foreign.as_str())
            .expect_err("foreign handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.capabilities_for(&foreign, SessionProfile::Agentic)
            .expect_err("foreign handle")
            .code,
        Refusal::UnknownRuntime
    );

    let no_driver = issued_handle(
        &hub,
        Transport::Rpc {
            protocol: "other".to_owned(),
            args: Vec::new(),
        },
    );
    assert_eq!(
        hub.capabilities_for(&no_driver, SessionProfile::Agentic)
            .expect_err("missing driver")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        before,
        "driver must not be called for unissued, foreign, or driverless handles"
    );
}

fn streaming_and_cancel() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenedOptions {
    profile: SessionProfile,
    permission_mode: PermissionMode,
    cwd: PathBuf,
    timeout: Option<Duration>,
    model: Option<ModelSelection>,
    resume: Option<String>,
    mcp_servers: Vec<McpServer>,
}

struct MatrixDriver {
    id: DriverId,
    transport: Transport,
    declared: Capabilities,
    profiles: Vec<SessionProfile>,
    pure_reasoning_support: PureReasoningSupport,
    model_selection: bool,
    hang: bool,
    _gated: bool,
    cancel_hangs: bool,
    cancel_entered: Arc<tokio::sync::Notify>,
    opened: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    started: Arc<AtomicUsize>,
    _release: Arc<tokio::sync::Notify>,
    last: Arc<Mutex<Option<OpenedOptions>>>,
}

#[async_trait::async_trait]
impl Driver for MatrixDriver {
    fn id(&self) -> DriverId {
        self.id
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        self.declared
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        self.profiles.clone()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.pure_reasoning_support
    }

    fn supports_model_selection(&self) -> bool {
        self.model_selection
    }

    fn supports_model_provider(&self) -> bool {
        self.model_selection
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
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        agents_hub::open_bounded(self, options, |options| async move {
            self.opened.fetch_add(1, Ordering::SeqCst);
            *self.last.lock().expect("options lock") = Some(OpenedOptions {
                profile: options.profile,
                permission_mode: options.permission_mode,
                cwd: options.cwd,
                timeout: options.timeout,
                model: options.model,
                resume: options.resume,
                mcp_servers: options.mcp_servers,
            });
            Ok(Box::new(MatrixSession {
                declared: self.declared,
                hang: self.hang,
                gated: self._gated,
                cancel_hangs: self.cancel_hangs,
                cancel_entered: Arc::clone(&self.cancel_entered),
                cancelled: Arc::clone(&self.cancelled),
                started: Arc::clone(&self.started),
                release: Arc::clone(&self._release),
            }) as Box<dyn Session>)
        })
        .await
    }
}

struct MatrixSession {
    declared: Capabilities,
    hang: bool,
    gated: bool,
    cancel_hangs: bool,
    cancel_entered: Arc<tokio::sync::Notify>,
    cancelled: Arc<AtomicUsize>,
    started: Arc<AtomicUsize>,
    release: Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl Session for MatrixSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        self.declared
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.gated {
            self.started.fetch_add(1, Ordering::SeqCst);
            self.release.notified().await;
        }
        if self.hang {
            std::future::pending::<Result<TurnOutcome, Refused>>().await
        } else {
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        self.cancelled.fetch_add(1, Ordering::SeqCst);
        self.cancel_entered.notify_one();
        if self.cancel_hangs {
            std::future::pending::<()>().await;
        }
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Ok(ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::Gone,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::Failed {
                detail: "session did not run reclaim".to_owned(),
            },
        ))
    }
}

struct NoopSink;

impl FrameSink for NoopSink {
    fn push(&mut self, _frame: agents_hub::TurnFrame) -> Result<(), Refused> {
        Ok(())
    }
}

struct MatrixFixture {
    hub: AgentsHub,
    handle: RuntimeHandle,
    opened: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    cancel_entered: Arc<tokio::sync::Notify>,
    _started: Arc<AtomicUsize>,
    _release: Arc<tokio::sync::Notify>,
    last: Arc<Mutex<Option<OpenedOptions>>>,
}

fn matrix_fixture(
    id: DriverId,
    declared: Capabilities,
    structured_shot: bool,
    model_selection: bool,
    hang: bool,
) -> MatrixFixture {
    let profiles = if structured_shot {
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
    } else {
        vec![SessionProfile::Agentic]
    };
    build_matrix_fixture(
        id,
        declared,
        model_selection,
        hang,
        false,
        false,
        profiles,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
    )
}

fn matrix_fixture_with_gate(
    id: DriverId,
    declared: Capabilities,
    structured_shot: bool,
    model_selection: bool,
    hang: bool,
    gated: bool,
    cancel_hangs: bool,
) -> MatrixFixture {
    let profiles = if structured_shot {
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
    } else {
        vec![SessionProfile::Agentic]
    };
    build_matrix_fixture(
        id,
        declared,
        model_selection,
        hang,
        gated,
        cancel_hangs,
        profiles,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
    )
}

fn pure_reasoning_fixture(id: DriverId, declared: Capabilities) -> MatrixFixture {
    build_matrix_fixture(
        id,
        declared,
        false,
        false,
        false,
        false,
        vec![SessionProfile::PureReasoning],
        PureReasoningSupport::all(CapabilitySupport::Supported),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_matrix_fixture(
    id: DriverId,
    declared: Capabilities,
    model_selection: bool,
    hang: bool,
    gated: bool,
    cancel_hangs: bool,
    profiles: Vec<SessionProfile>,
    pure_reasoning_support: PureReasoningSupport,
) -> MatrixFixture {
    let transport = Transport::Rpc {
        protocol: "matrix".to_owned(),
        args: Vec::new(),
    };
    let opened = Arc::new(AtomicUsize::new(0));
    let cancelled = Arc::new(AtomicUsize::new(0));
    let cancel_entered = Arc::new(tokio::sync::Notify::new());
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let last = Arc::new(Mutex::new(None));
    let binding_profiles = if profiles.is_empty() {
        vec![SessionProfile::Agentic]
    } else {
        profiles.clone()
    };
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(MatrixDriver {
            id,
            transport: transport.clone(),
            declared,
            profiles,
            pure_reasoning_support,
            model_selection,
            hang,
            _gated: gated,
            cancel_hangs,
            cancel_entered: Arc::clone(&cancel_entered),
            opened: Arc::clone(&opened),
            cancelled: Arc::clone(&cancelled),
            started: Arc::clone(&started),
            _release: Arc::clone(&release),
            last: Arc::clone(&last),
        })],
        std::env::temp_dir(),
    );
    let handle = issued_runtime(
        &hub,
        vec![binding("matrix", &binding_profiles, transport)],
        None,
    );
    MatrixFixture {
        hub,
        handle,
        opened,
        cancelled,
        cancel_entered,
        _started: started,
        _release: release,
        last,
    }
}

#[tokio::test]
async fn open_session_defaults_to_hub_cwd_and_admits_permission_mode_default() {
    let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, false);
    let directory = tempfile::tempdir().expect("session cwd");
    let hub = fixture.hub.clone().with_cwd(directory.path());
    let session = hub
        .open_session(
            &fixture.handle,
            SessionOptions::default().with_permission_mode(PermissionMode::Default),
        )
        .await
        .expect("default cwd and host-default permission mode open");
    let opened = fixture
        .last
        .lock()
        .expect("options lock")
        .clone()
        .expect("opened options");
    assert_eq!(
        opened.cwd,
        std::fs::canonicalize(directory.path()).expect("canonical cwd")
    );
    assert_eq!(opened.permission_mode, PermissionMode::Default);
    session.close().await.expect("close");
}

#[tokio::test]
async fn discover_default_uses_the_current_process_probe_env() {
    let directory = tempfile::tempdir().expect("cwd");
    let hub = AgentsHub::with_drivers(Vec::new(), directory.path());
    let report = hub.discover_default().await.expect("discover default");
    assert!(!report.candidates.is_empty());
    assert!(matches!(
        report.answers.first(),
        Some(agents_hub::discovery::ShellAnswer::Clean(_))
    ));
    let env = ProbeEnv::current();
    assert!(env.deadline > Duration::ZERO);
    assert!(!env.shell.as_os_str().is_empty());
}

#[tokio::test]
async fn find_runtime_resolves_installed_alias_and_ignores_unknown() {
    let fixture = tempfile::tempdir().expect("fixture dir");
    let bin = fixture.path().join("bin");
    std::fs::create_dir_all(&bin).expect("bin dir");
    #[cfg(windows)]
    let executable = bin.join("codex.exe");
    #[cfg(not(windows))]
    let executable = bin.join("codex");
    #[cfg(windows)]
    std::fs::write(&executable, b"stub").expect("codex fixture");
    #[cfg(not(windows))]
    std::fs::write(&executable, "#!/bin/sh\nexit 0\n").expect("codex fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("codex permissions");
    }
    let cwd = tempfile::tempdir().expect("cwd");
    let manifest = agents_hub::manifest::Manifest::parse(
        r#"{"version":2,"entries":[{"id":"codex","command":"codex","aliases":["codex-alias"],"bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
    )
    .expect("manifest");
    let hub = AgentsHub::with_drivers(Vec::new(), cwd.path()).with_manifest(manifest);
    let extra = vec![bin];
    let found = hub
        .find_runtime_with_options(
            "CODEX",
            agents_hub::discovery::DiscoveryOptions::new().with_extra_dirs(extra.clone()),
        )
        .await
        .expect("find runtime")
        .expect("verified codex");
    assert!(hub.registry().resolve(&found).is_ok());
    let via_alias = hub
        .find_runtime_with_options(
            " codex-alias ",
            agents_hub::discovery::DiscoveryOptions::new().with_extra_dirs(extra),
        )
        .await
        .expect("find runtime");
    let via_alias = via_alias.expect("alias resolves");
    assert_eq!(
        hub.registry()
            .resolve(&via_alias)
            .expect("alias runtime")
            .entry_id,
        "codex"
    );
    assert_eq!(
        hub.registry()
            .resolve(&found)
            .expect("canonical runtime")
            .entry_id,
        "codex"
    );
    let unknown = hub
        .find_runtime("ke-never-a-manifest-entry")
        .await
        .expect("find runtime");
    assert!(unknown.is_none());
}

#[tokio::test]
async fn structured_shot_refuses_before_spawn_without_support() {
    let refused = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, false);
    let error = refused
        .hub
        .open_session(
            &refused.handle,
            SessionOptions::new(refused.hub.cwd()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .err()
        .expect("one-shot needs a supporting driver");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(refused.opened.load(Ordering::SeqCst), 0);

    let supported = matrix_fixture(DriverId::Codex, streaming_and_cancel(), true, false, false);
    let session = supported
        .hub
        .open_session(
            &supported.handle,
            SessionOptions::new(supported.hub.cwd()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .expect("supported one-shot opens");
    assert_eq!(supported.opened.load(Ordering::SeqCst), 1);
    assert_eq!(
        supported
            .last
            .lock()
            .expect("options lock")
            .as_ref()
            .expect("opened options")
            .profile,
        SessionProfile::StructuredShot
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn pure_reasoning_admission_uses_declared_profile_metadata() {
    for id in [DriverId::OmpRpc, DriverId::Acp] {
        let refused = pure_reasoning_fixture(id, streaming_and_cancel());
        let error = refused
            .hub
            .open_session(&refused.handle, SessionOptions::new(refused.hub.cwd()))
            .await
            .err()
            .expect("pure reasoning-only driver refuses agentic");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(refused.opened.load(Ordering::SeqCst), 0);

        let supported = pure_reasoning_fixture(id, streaming_and_cancel());
        let session = supported
            .hub
            .open_session(
                &supported.handle,
                SessionOptions::new(supported.hub.cwd())
                    .with_profile(SessionProfile::PureReasoning),
            )
            .await
            .expect("declared pure reasoning profile opens");
        assert_eq!(supported.opened.load(Ordering::SeqCst), 1);
        assert_eq!(
            supported
                .last
                .lock()
                .expect("options lock")
                .as_ref()
                .expect("opened options")
                .profile,
            SessionProfile::PureReasoning
        );
        session.close().await.expect("close");
    }

    for id in [DriverId::OmpRpc, DriverId::Acp] {
        let refused = matrix_fixture(id, streaming_and_cancel(), false, false, false);
        let error = refused
            .hub
            .open_session(
                &refused.handle,
                SessionOptions::new(refused.hub.cwd()).with_profile(SessionProfile::PureReasoning),
            )
            .await
            .err()
            .expect("driver without pure reasoning profile refuses it");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(refused.opened.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn agentic_admission_uses_declared_profile_metadata() {
    for profiles in [Vec::new(), vec![SessionProfile::PureReasoning]] {
        let fixture = build_matrix_fixture(
            DriverId::Acp,
            streaming_and_cancel(),
            false,
            false,
            false,
            false,
            profiles,
            PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        );
        let error = fixture
            .hub
            .open_session(&fixture.handle, SessionOptions::new(fixture.hub.cwd()))
            .await
            .err()
            .expect("agentic admission needs the agentic profile");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn model_refuses_before_spawn_without_support() {
    let selection =
        ModelSelection::new("model".to_owned()).with_provider(Some("provider".to_owned()));
    let refused = matrix_fixture(DriverId::Acp, streaming_and_cancel(), true, false, false);
    let error = refused
        .hub
        .open_session(
            &refused.handle,
            SessionOptions::new(refused.hub.cwd()).with_model(Some(selection.clone())),
        )
        .await
        .err()
        .expect("model override needs driver support");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(refused.opened.load(Ordering::SeqCst), 0);

    let structured_refused = refused
        .hub
        .open_session(
            &refused.handle,
            SessionOptions::new(refused.hub.cwd())
                .with_profile(SessionProfile::StructuredShot)
                .with_model(Some(selection.clone())),
        )
        .await
        .err()
        .expect("structured-shot model override needs driver support");
    assert_eq!(structured_refused.code, Refusal::Unsupported);
    assert_eq!(refused.opened.load(Ordering::SeqCst), 0);

    let session_dir = tempfile::tempdir().expect("session cwd");
    let supported = matrix_fixture(DriverId::Codex, streaming_and_cancel(), true, true, false);
    let session = supported
        .hub
        .open_session(
            &supported.handle,
            SessionOptions::new(supported.hub.cwd())
                .with_cwd(session_dir.path().to_path_buf())
                .with_timeout(Some(Duration::from_millis(250)))
                .with_model(Some(selection.clone())),
        )
        .await
        .expect("supported model override opens");
    assert_eq!(supported.opened.load(Ordering::SeqCst), 1);
    {
        let last = supported.last.lock().expect("options lock");
        let opened = last.as_ref().expect("opened options");
        assert_eq!(opened.profile, SessionProfile::Agentic);
        assert_eq!(opened.permission_mode, PermissionMode::DenyAll);
        assert_eq!(
            opened.cwd,
            std::fs::canonicalize(session_dir.path()).expect("canonical session cwd")
        );
        assert_eq!(opened.timeout, Some(Duration::from_millis(250)));
        assert_eq!(opened.model, Some(selection.clone()));
    }
    session.close().await.expect("close");

    let structured_session = supported
        .hub
        .open_session(
            &supported.handle,
            SessionOptions::new(supported.hub.cwd())
                .with_profile(SessionProfile::StructuredShot)
                .with_model(Some(selection.clone())),
        )
        .await
        .expect("supported structured-shot model override opens");
    assert_eq!(supported.opened.load(Ordering::SeqCst), 2);
    {
        let last = supported.last.lock().expect("options lock");
        let opened = last.as_ref().expect("opened options");
        assert_eq!(opened.profile, SessionProfile::StructuredShot);
        assert_eq!(opened.permission_mode, PermissionMode::DenyAll);
        assert_eq!(opened.model, Some(selection));
    }
    structured_session.close().await.expect("close");
}

fn mcp_http(name: &str) -> McpServer {
    McpServer::new(
        name.to_owned(),
        McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
            header_env_keys: Vec::new(),
        },
    )
}

fn mcp_stdio(name: &str) -> McpServer {
    McpServer::new(
        name.to_owned(),
        McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: vec!["--stdio".to_owned()],
            env_keys: vec!["CUSTOM_MODE".to_owned()],
        },
    )
}

fn mcp_sse(name: &str) -> McpServer {
    McpServer::new(
        name.to_owned(),
        McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
            header_env_keys: Vec::new(),
        },
    )
}

#[tokio::test]
async fn resume_and_mcp_validation_rejects_invalid_input_before_spawn() {
    let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, false);
    for (label, resume) in [
        ("empty", String::new()),
        ("long", "a".repeat(513)),
        ("space", "bad token".to_owned()),
        ("newline", "bad\ntoken".to_owned()),
        ("delete", "bad\u{7f}token".to_owned()),
        ("non-ascii", "résumé".to_owned()),
    ] {
        let error = fixture
            .hub
            .open_session(
                &fixture.handle,
                SessionOptions::new(fixture.hub.cwd()).with_resume(Some(resume.clone())),
            )
            .await
            .err()
            .expect("invalid resume token must be refused");
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
        if !resume.is_empty() {
            assert!(
                !error.message.contains(&resume),
                "{label} leaked the token: {}",
                error.message
            );
        }
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0, "{label}");
    }
    let too_many: Vec<McpServer> = (0..17)
        .map(|index| mcp_http(&format!("server-{index}")))
        .collect();
    let duplicate = vec![mcp_http("dup"), mcp_http("dup")];
    let bad_url = McpServer::new(
        "bad-url".to_owned(),
        McpTransport::Http {
            url: "ftp://fixture.invalid/mcp".to_owned(),
            header_env_keys: Vec::new(),
        },
    );
    let bad_env_key = McpServer::new(
        "bad-env-key".to_owned(),
        McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: Vec::new(),
            env_keys: vec!["PATH".to_owned()],
        },
    );
    for (label, servers) in [
        ("too many", too_many),
        ("duplicate", duplicate),
        ("bad url", vec![bad_url]),
        ("reserved env key", vec![bad_env_key]),
    ] {
        let error = fixture
            .hub
            .open_session(
                &fixture.handle,
                SessionOptions::new(fixture.hub.cwd()).with_mcp_servers(servers),
            )
            .await
            .err()
            .expect("invalid MCP servers must be refused");
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
        assert!(
            !error.message.contains("ftp://"),
            "{label} leaked the url: {}",
            error.message
        );
        assert!(
            !error.message.contains("PATH"),
            "{label} leaked the env key: {}",
            error.message
        );
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0, "{label}");
    }
}

#[tokio::test]
async fn non_agentic_profile_refuses_resume_and_mcp_as_invalid_input() {
    let pure = pure_reasoning_fixture(DriverId::OmpRpc, streaming_and_cancel());
    let structured_shot = matrix_fixture(DriverId::Acp, streaming_and_cancel(), true, false, false);
    for (label, fixture, profile) in [
        ("pure_reasoning", &pure, SessionProfile::PureReasoning),
        (
            "structured_shot",
            &structured_shot,
            SessionProfile::StructuredShot,
        ),
    ] {
        for options in [
            SessionOptions::new(fixture.hub.cwd())
                .with_profile(profile)
                .with_resume(Some("resume-token".to_owned())),
            SessionOptions::new(fixture.hub.cwd())
                .with_profile(profile)
                .with_mcp_servers(vec![mcp_stdio("fixture-mcp")]),
        ] {
            let error = fixture
                .hub
                .open_session(&fixture.handle, options)
                .await
                .err()
                .expect("non-agentic resume or MCP must be refused");
            assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
        }
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0, "{label}");
    }
}

#[tokio::test]
async fn pure_reasoning_resume_and_mcp_are_invalid_before_capability_gates() {
    let fixture = pure_reasoning_fixture(DriverId::OmpRpc, streaming_and_cancel());
    for (label, options) in [
        (
            "resume",
            SessionOptions::new(fixture.hub.cwd())
                .with_profile(SessionProfile::PureReasoning)
                .with_resume(Some("resume-token".to_owned())),
        ),
        (
            "mcp",
            SessionOptions::new(fixture.hub.cwd())
                .with_profile(SessionProfile::PureReasoning)
                .with_mcp_servers(vec![mcp_stdio("fixture-mcp")]),
        ),
    ] {
        let error = fixture
            .hub
            .open_session(&fixture.handle, options)
            .await
            .err()
            .expect("non-agentic resume or MCP must be refused");
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
    }
    assert_eq!(fixture.opened.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unsupported_driver_refuses_resume_and_mcp_before_spawn() {
    let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, false);
    for (label, options) in [
        (
            "resume",
            SessionOptions::new(fixture.hub.cwd()).with_resume(Some("resume-token".to_owned())),
        ),
        (
            "stdio",
            SessionOptions::new(fixture.hub.cwd()).with_mcp_servers(vec![mcp_stdio("stdio")]),
        ),
        (
            "http",
            SessionOptions::new(fixture.hub.cwd()).with_mcp_servers(vec![mcp_http("http")]),
        ),
        (
            "sse",
            SessionOptions::new(fixture.hub.cwd()).with_mcp_servers(vec![mcp_sse("sse")]),
        ),
    ] {
        let error = fixture
            .hub
            .open_session(&fixture.handle, options)
            .await
            .err()
            .expect("unsupported driver must refuse");
        assert_eq!(error.code, Refusal::Unsupported, "{label}: {error}");
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0, "{label}");
    }
}

#[tokio::test]
async fn supported_driver_accepts_resume_and_mcp_and_forwards_options() {
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        mcp_injection: true,
        resume: true,
        ..Capabilities::default()
    };
    let fixture = matrix_fixture(DriverId::Codex, declared, false, false, false);
    let servers = vec![mcp_stdio("stdio"), mcp_http("http"), mcp_sse("sse")];
    let session = fixture
        .hub
        .open_session(
            &fixture.handle,
            SessionOptions::new(fixture.hub.cwd())
                .with_resume(Some("resume-token".to_owned()))
                .with_mcp_servers(servers.clone()),
        )
        .await
        .expect("supported resume and MCP open");
    assert_eq!(fixture.opened.load(Ordering::SeqCst), 1);
    let (resume, mcp_servers) = {
        let last = fixture.last.lock().expect("options lock");
        let opened = last.as_ref().expect("opened options");
        (opened.resume.clone(), opened.mcp_servers.clone())
    };
    assert_eq!(resume.as_deref(), Some("resume-token"));
    assert_eq!(mcp_servers, servers);
    session.close().await.expect("close");
}

#[tokio::test]
async fn missing_driver_open_session_refusal_carries_session_new_stage() {
    let directory = tempfile::tempdir().expect("tempdir");
    let hub = AgentsHub::with_drivers(Vec::new(), directory.path());
    let transport = Transport::Rpc {
        protocol: "missing-driver".to_owned(),
        args: Vec::new(),
    };
    let handle = issued_handle(&hub, transport);
    let error = hub
        .open_session(&handle, SessionOptions::new(directory.path()))
        .await
        .err()
        .expect("missing driver must be refused");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(error.stage(), Some(FailureStage::SessionNew));
}

#[tokio::test]
async fn invalid_cwd_precedes_unknown_runtime_and_missing_driver() {
    let directory = tempfile::tempdir().expect("tempdir");
    let missing = directory.path().join("missing");
    let hub = AgentsHub::with_drivers(Vec::new(), directory.path());
    let error = hub
        .open_session(&RuntimeHandle::mint(), SessionOptions::new(&missing))
        .await
        .err()
        .expect("bad cwd must win over unknown runtime");
    assert_eq!(error.code, Refusal::InvalidInput);
    let transport = Transport::Rpc {
        protocol: "missing-driver".to_owned(),
        args: Vec::new(),
    };
    let handle = issued_handle(&hub, transport);
    let error = hub
        .open_session(&handle, SessionOptions::new(&missing))
        .await
        .err()
        .expect("bad cwd must win over missing driver");
    assert_eq!(error.code, Refusal::InvalidInput);
}

#[tokio::test]
async fn bad_cwd_is_invalid_input() {
    let directory = tempfile::tempdir().expect("tempdir");
    let missing = directory.path().join("missing");
    let file = directory.path().join("file");
    std::fs::write(&file, b"not a directory").expect("file");
    for cwd in [missing, file] {
        let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, false);
        let error = fixture
            .hub
            .open_session(&fixture.handle, SessionOptions::new(cwd))
            .await
            .err()
            .expect("bad cwd must be refused");
        assert_eq!(error.code, Refusal::InvalidInput);
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn misplaced_mode_model_and_duration_are_invalid_input() {
    let selection = ModelSelection::new("model".to_owned()).with_provider(None);
    let pure = pure_reasoning_fixture(DriverId::OmpRpc, streaming_and_cancel());
    for options in [
        SessionOptions::new(pure.hub.cwd())
            .with_profile(SessionProfile::PureReasoning)
            .with_permission_mode(PermissionMode::AllowAll),
        SessionOptions::new(pure.hub.cwd())
            .with_profile(SessionProfile::PureReasoning)
            .with_model(Some(selection)),
    ] {
        let error = pure
            .hub
            .open_session(&pure.handle, options)
            .await
            .err()
            .expect("misplaced pure-reasoning options must be refused");
        assert_eq!(error.code, Refusal::InvalidInput);
    }
    assert_eq!(pure.opened.load(Ordering::SeqCst), 0);

    let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), true, true, false);
    for options in [SessionOptions::new(fixture.hub.cwd()).with_timeout(Some(Duration::ZERO))] {
        let error = fixture
            .hub
            .open_session(&fixture.handle, options)
            .await
            .err()
            .expect("invalid options must be refused");
        assert_eq!(error.code, Refusal::InvalidInput);
    }
    assert_eq!(fixture.opened.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn bounded_session_returns_timeout_and_cancels() {
    let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, true);
    let session = fixture
        .hub
        .open_session(
            &fixture.handle,
            SessionOptions::new(fixture.hub.cwd()).with_timeout(Some(Duration::from_millis(20))),
        )
        .await
        .expect("open bounded session");
    let started = std::time::Instant::now();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            &mut NoopSink,
        )
        .await
        .expect_err("bounded turn must time out");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(fixture.cancelled.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");
}

#[tokio::test]
async fn bounded_session_times_out_cancel_join_when_cancel_never_settles() {
    let fixture = matrix_fixture_with_gate(
        DriverId::Acp,
        streaming_and_cancel(),
        false,
        false,
        true,
        false,
        true,
    );
    let session = fixture
        .hub
        .open_session(
            &fixture.handle,
            SessionOptions::new(fixture.hub.cwd()).with_timeout(Some(Duration::from_millis(20))),
        )
        .await
        .expect("open bounded session");
    let cancel_entered = Arc::clone(&fixture.cancel_entered);
    let watch = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(1), cancel_entered.notified())
            .await
            .expect("cancel must be entered after the turn timeout");
    });
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        session.turn(
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            &mut NoopSink,
        ),
    )
    .await;
    let elapsed = started.elapsed();
    let error = match result {
        Ok(Err(error)) => error,
        Ok(Ok(outcome)) => panic!("hanging cancel unexpectedly succeeded: {outcome:?}"),
        Err(_) => panic!(
            "independent 10s watchdog expired before turn returned; inner Timeout was not observed after {elapsed:?}"
        ),
    };
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(fixture.cancelled.load(Ordering::SeqCst), 1);
    assert!(
        elapsed >= Duration::from_millis(4900),
        "cancel join must wait the 5s budget: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(8),
        "cancel join was not bounded: {elapsed:?}"
    );
    watch.await.expect("cancel watch");
    session.close().await.expect("close");
}

#[tokio::test]
async fn direct_open_validates_and_enforces_session_timeout() {
    let fixture = matrix_fixture(DriverId::Codex, streaming_and_cancel(), true, true, true);
    let driver = fixture
        .hub
        .driver(&Transport::Rpc {
            protocol: "matrix".to_owned(),
            args: Vec::new(),
        })
        .expect("matrix driver");
    let error = driver
        .open(
            &fixture.handle,
            fixture.hub.registry(),
            SessionOptions::new(fixture.hub.cwd()).with_timeout(Some(Duration::ZERO)),
        )
        .await
        .err()
        .expect("zero timeout must be refused");
    assert_eq!(error.code, Refusal::InvalidInput);
    let session = driver
        .open(
            &fixture.handle,
            fixture.hub.registry(),
            SessionOptions::new(fixture.hub.cwd()).with_timeout(Some(Duration::from_secs(86_400))),
        )
        .await
        .expect("positive timeout above former cap must be accepted");
    session.close().await.expect("close");
    let bounded = driver
        .open(
            &fixture.handle,
            fixture.hub.registry(),
            SessionOptions::new(fixture.hub.cwd()).with_timeout(Some(Duration::from_millis(20))),
        )
        .await
        .expect("short timeout opens");
    let error = bounded
        .turn(
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            &mut NoopSink,
        )
        .await
        .expect_err("direct open must enforce the timeout");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(fixture.cancelled.load(Ordering::SeqCst), 1);
    bounded.close().await.expect("close");
}

struct RoutingCounters {
    probe_profiles: Arc<Mutex<Vec<SessionProfile>>>,
    opened_profiles: Arc<Mutex<Vec<SessionProfile>>>,
    catalog_calls: Arc<AtomicUsize>,
}

struct RoutingDriver {
    id: DriverId,
    transport: Transport,
    profiles: Vec<SessionProfile>,
    declared: Capabilities,
    pure_reasoning_support: PureReasoningSupport,
    structured_shot_support: StructuredShotSupport,
    catalogs: Vec<CatalogSource>,
    open_code: Refusal,
    counters: RoutingCounters,
}

#[async_trait::async_trait]
impl Driver for RoutingDriver {
    fn id(&self) -> DriverId {
        self.id
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        self.declared
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        self.profiles.clone()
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

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.counters
            .probe_profiles
            .lock()
            .expect("probe profiles lock")
            .push(profile);
        Ok(ProbeReport::new(
            runtime.clone(),
            self.id,
            profile,
            self.declared,
            self.support(),
            self.profiles.clone(),
            self.pure_reasoning_support,
            self.structured_shot_support,
            HostAuthStatus::Unobserved,
            Duration::ZERO,
        ))
    }

    async fn list_models(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        self.counters.catalog_calls.fetch_add(1, Ordering::SeqCst);
        let source = self
            .catalogs
            .first()
            .copied()
            .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
        Ok(ModelCatalog::readonly(
            source,
            Vec::new(),
            "routing-fixture",
        ))
    }

    async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        self.counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock")
            .push(options.profile);
        Err(Refused {
            code: self.open_code,
            message: "routing fixture".to_owned(),
            source: None,
            prompt_dispatched: false,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn routing_driver(
    id: DriverId,
    transport: Transport,
    profiles: Vec<SessionProfile>,
    declared: Capabilities,
    pure_reasoning_support: PureReasoningSupport,
    structured_shot_support: StructuredShotSupport,
    catalogs: Vec<CatalogSource>,
    open_code: Refusal,
) -> (Arc<dyn Driver>, RoutingCounters) {
    let counters = RoutingCounters {
        probe_profiles: Arc::new(Mutex::new(Vec::new())),
        opened_profiles: Arc::new(Mutex::new(Vec::new())),
        catalog_calls: Arc::new(AtomicUsize::new(0)),
    };
    let driver: Arc<dyn Driver> = Arc::new(RoutingDriver {
        id,
        transport,
        profiles,
        declared,
        pure_reasoning_support,
        structured_shot_support,
        catalogs,
        open_code,
        counters: RoutingCounters {
            probe_profiles: Arc::clone(&counters.probe_profiles),
            opened_profiles: Arc::clone(&counters.opened_profiles),
            catalog_calls: Arc::clone(&counters.catalog_calls),
        },
    });
    (driver, counters)
}

fn acp_transport() -> Transport {
    Transport::Acp {
        args: vec!["--mode".to_owned(), "acp".to_owned()],
    }
}

fn omp_rpc_transport() -> Transport {
    Transport::Rpc {
        protocol: "omp-rpc".to_owned(),
        args: Vec::new(),
    }
}

fn codex_transport() -> Transport {
    Transport::NativeSdk {
        sdk: Sdk::Codex,
        args: Vec::new(),
    }
}

#[tokio::test]
async fn hub_routes_profile_queries_probe_and_structured_shot_metadata() {
    let acp_declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let rpc_declared = Capabilities {
        streaming: true,
        ..Capabilities::default()
    };
    let codex_declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let (acp, acp_counters) = routing_driver(
        DriverId::Acp,
        acp_transport(),
        vec![SessionProfile::Agentic],
        acp_declared,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        Vec::new(),
        Refusal::Internal,
    );
    let (rpc, rpc_counters) = routing_driver(
        DriverId::OmpRpc,
        omp_rpc_transport(),
        vec![SessionProfile::PureReasoning],
        rpc_declared,
        PureReasoningSupport::all(CapabilitySupport::Supported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        vec![CatalogSource::OmpRpcAvailableModels],
        Refusal::SpawnFailed,
    );
    let (codex, codex_counters) = routing_driver(
        DriverId::Codex,
        codex_transport(),
        vec![SessionProfile::StructuredShot],
        codex_declared,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        StructuredShotSupport::all(CapabilitySupport::Supported),
        vec![CatalogSource::CodexModelList],
        Refusal::ProtocolError,
    );
    let hub = AgentsHub::with_drivers(vec![acp, rpc, codex], std::env::temp_dir());
    let runtime = issued_runtime(
        &hub,
        vec![
            binding(
                "structured_shot",
                &[SessionProfile::StructuredShot],
                codex_transport(),
            ),
            binding(
                "pure_reasoning",
                &[SessionProfile::PureReasoning],
                omp_rpc_transport(),
            ),
            binding("acp", &[SessionProfile::Agentic], acp_transport()),
        ],
        None,
    );

    assert_eq!(
        hub.capabilities_for(&runtime, SessionProfile::Agentic)
            .expect("agentic capabilities"),
        acp_declared
    );
    assert_eq!(
        hub.capabilities_for(&runtime, SessionProfile::PureReasoning)
            .expect("pure reasoning capabilities"),
        rpc_declared
    );
    assert_eq!(
        hub.capabilities_for(&runtime, SessionProfile::StructuredShot)
            .expect("one shot capabilities"),
        codex_declared
    );
    assert_eq!(
        hub.capability_support_for(&runtime, SessionProfile::PureReasoning)
            .expect("pure reasoning support"),
        CapabilitySupportSet::from_capabilities(rpc_declared)
    );
    assert_eq!(
        hub.pure_reasoning_support_for(&runtime, SessionProfile::PureReasoning)
            .expect("pure reasoning scoped support"),
        PureReasoningSupport::all(CapabilitySupport::Supported)
    );
    assert_eq!(
        hub.pure_reasoning_support_for(&runtime, SessionProfile::Agentic)
            .expect("agentic pure reasoning scoped support"),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        hub.structured_shot_support_for(&runtime, SessionProfile::StructuredShot)
            .expect("one shot scoped support"),
        StructuredShotSupport::all(CapabilitySupport::Supported)
    );
    assert_eq!(
        hub.structured_shot_support_for(&runtime, SessionProfile::Agentic)
            .expect("agentic one shot scoped support"),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        hub.supported_profiles(&runtime)
            .expect("supported profiles"),
        vec![
            SessionProfile::Agentic,
            SessionProfile::PureReasoning,
            SessionProfile::StructuredShot,
        ]
    );

    let agentic = hub
        .probe_for(&runtime, SessionProfile::Agentic)
        .await
        .expect("agentic probe");
    assert_eq!(agentic.profile, SessionProfile::Agentic);
    assert_eq!(agentic.driver, DriverId::Acp);
    assert_eq!(
        agentic.structured_shot_support,
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    let pure = hub
        .probe_for(&runtime, SessionProfile::PureReasoning)
        .await
        .expect("pure reasoning probe");
    assert_eq!(pure.profile, SessionProfile::PureReasoning);
    assert_eq!(pure.driver, DriverId::OmpRpc);
    assert_eq!(
        pure.pure_reasoning_support,
        PureReasoningSupport::all(CapabilitySupport::Supported)
    );
    let structured_shot = hub
        .probe_for(&runtime, SessionProfile::StructuredShot)
        .await
        .expect("one shot probe");
    assert_eq!(structured_shot.profile, SessionProfile::StructuredShot);
    assert_eq!(structured_shot.driver, DriverId::Codex);
    assert_eq!(
        structured_shot.structured_shot_support,
        StructuredShotSupport::all(CapabilitySupport::Supported)
    );
    assert_eq!(
        *acp_counters
            .probe_profiles
            .lock()
            .expect("probe profiles lock"),
        vec![SessionProfile::Agentic]
    );
    assert_eq!(
        *rpc_counters
            .probe_profiles
            .lock()
            .expect("probe profiles lock"),
        vec![SessionProfile::PureReasoning]
    );
    assert_eq!(
        *codex_counters
            .probe_profiles
            .lock()
            .expect("probe profiles lock"),
        vec![SessionProfile::StructuredShot]
    );

    let limited = issued_runtime(
        &hub,
        vec![binding("acp", &[SessionProfile::Agentic], acp_transport())],
        None,
    );
    assert_eq!(
        hub.capabilities_for(&limited, SessionProfile::StructuredShot)
            .expect_err("missing binding")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        hub.probe_for(&limited, SessionProfile::StructuredShot)
            .await
            .expect_err("missing binding")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        *acp_counters
            .probe_profiles
            .lock()
            .expect("probe profiles lock"),
        vec![SessionProfile::Agentic]
    );
}

#[tokio::test]
async fn open_session_routes_by_profile_and_refuses_missing_binding_or_driver() {
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let (acp, acp_counters) = routing_driver(
        DriverId::Acp,
        acp_transport(),
        vec![SessionProfile::Agentic],
        declared,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        Vec::new(),
        Refusal::Internal,
    );
    let (rpc, rpc_counters) = routing_driver(
        DriverId::OmpRpc,
        omp_rpc_transport(),
        vec![SessionProfile::PureReasoning],
        declared,
        PureReasoningSupport::all(CapabilitySupport::Supported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        Vec::new(),
        Refusal::SpawnFailed,
    );
    let (codex, codex_counters) = routing_driver(
        DriverId::Codex,
        codex_transport(),
        vec![SessionProfile::StructuredShot],
        declared,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        StructuredShotSupport::all(CapabilitySupport::Supported),
        Vec::new(),
        Refusal::ProtocolError,
    );
    let hub = AgentsHub::with_drivers(vec![acp, rpc, codex], std::env::temp_dir());
    let cwd = tempfile::tempdir().expect("session cwd");
    let runtime = issued_runtime(
        &hub,
        vec![
            binding("acp", &[SessionProfile::Agentic], acp_transport()),
            binding(
                "pure_reasoning",
                &[SessionProfile::PureReasoning],
                omp_rpc_transport(),
            ),
            binding(
                "codex",
                &[SessionProfile::StructuredShot],
                codex_transport(),
            ),
        ],
        None,
    );

    for (profile, expected) in [
        (SessionProfile::Agentic, Refusal::Internal),
        (SessionProfile::PureReasoning, Refusal::SpawnFailed),
        (SessionProfile::StructuredShot, Refusal::ProtocolError),
    ] {
        let error = hub
            .open_session(
                &runtime,
                SessionOptions::new(cwd.path()).with_profile(profile),
            )
            .await
            .err()
            .unwrap_or_else(|| panic!("routing stub must refuse {profile}"));
        assert_eq!(error.code, expected, "{profile}");
    }
    assert_eq!(
        *acp_counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock"),
        vec![SessionProfile::Agentic]
    );
    assert_eq!(
        *rpc_counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock"),
        vec![SessionProfile::PureReasoning]
    );
    assert_eq!(
        *codex_counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock"),
        vec![SessionProfile::StructuredShot]
    );

    let limited = issued_runtime(
        &hub,
        vec![binding("acp", &[SessionProfile::Agentic], acp_transport())],
        None,
    );
    for profile in [
        SessionProfile::PureReasoning,
        SessionProfile::StructuredShot,
    ] {
        let error = hub
            .open_session(
                &limited,
                SessionOptions::new(cwd.path()).with_profile(profile),
            )
            .await
            .err()
            .expect("missing binding refuses");
        assert_eq!(error.code, Refusal::Unsupported, "{profile}");
    }

    let driverless = issued_runtime(
        &hub,
        vec![binding(
            "missing",
            &[SessionProfile::PureReasoning],
            Transport::Rpc {
                protocol: "absent-rpc".to_owned(),
                args: Vec::new(),
            },
        )],
        None,
    );
    let error = hub
        .open_session(
            &driverless,
            SessionOptions::new(cwd.path()).with_profile(SessionProfile::PureReasoning),
        )
        .await
        .err()
        .expect("missing driver refuses");
    assert_eq!(error.code, Refusal::Unsupported);

    let unadmitted = issued_runtime(
        &hub,
        vec![binding(
            "acp_structured_shot",
            &[SessionProfile::StructuredShot],
            acp_transport(),
        )],
        None,
    );
    let error = hub
        .open_session(
            &unadmitted,
            SessionOptions::new(cwd.path()).with_profile(SessionProfile::StructuredShot),
        )
        .await
        .err()
        .expect("driver profile refusal");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(
        hub.capabilities_for(&unadmitted, SessionProfile::StructuredShot)
            .expect_err("driver profile refusal")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        hub.probe_for(&unadmitted, SessionProfile::StructuredShot)
            .await
            .expect_err("driver profile refusal")
            .code,
        Refusal::Unsupported
    );

    assert_eq!(
        *acp_counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock"),
        vec![SessionProfile::Agentic]
    );
    assert_eq!(
        *rpc_counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock"),
        vec![SessionProfile::PureReasoning]
    );
    assert_eq!(
        *codex_counters
            .opened_profiles
            .lock()
            .expect("opened profiles lock"),
        vec![SessionProfile::StructuredShot]
    );
}

#[tokio::test]
async fn hub_list_models_resolves_only_the_host_catalog_binding() {
    let declared = Capabilities {
        streaming: true,
        cancel: true,
        ..Capabilities::default()
    };
    let (acp, acp_counters) = routing_driver(
        DriverId::Acp,
        acp_transport(),
        vec![SessionProfile::Agentic],
        declared,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        Vec::new(),
        Refusal::Internal,
    );
    let (rpc, rpc_counters) = routing_driver(
        DriverId::OmpRpc,
        omp_rpc_transport(),
        vec![SessionProfile::PureReasoning],
        declared,
        PureReasoningSupport::all(CapabilitySupport::Supported),
        StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
        vec![CatalogSource::OmpRpcAvailableModels],
        Refusal::SpawnFailed,
    );
    let hub = AgentsHub::with_drivers(vec![acp, rpc], std::env::temp_dir());
    let bindings = || {
        vec![
            binding("acp", &[SessionProfile::Agentic], acp_transport()),
            binding(
                "pure_reasoning",
                &[SessionProfile::PureReasoning],
                omp_rpc_transport(),
            ),
        ]
    };

    let runtime = issued_runtime(
        &hub,
        bindings(),
        Some(CatalogBinding::new(
            "pure_reasoning".to_owned(),
            CatalogSource::OmpRpcAvailableModels,
        )),
    );
    let models = hub.list_models(&runtime).await.expect("host catalog");
    assert_eq!(models.source, CatalogSource::OmpRpcAvailableModels);
    assert_eq!(models.harness_id, "fixture");
    assert!(
        hub.capabilities_for(&runtime, SessionProfile::Agentic)
            .expect("agentic routing remains intact")
            .streaming
    );
    assert_eq!(rpc_counters.catalog_calls.load(Ordering::SeqCst), 1);
    assert_eq!(acp_counters.catalog_calls.load(Ordering::SeqCst), 0);

    let no_catalog = issued_runtime(&hub, bindings(), None);
    assert_eq!(
        hub.list_models(&no_catalog)
            .await
            .expect_err("no catalog binding")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(rpc_counters.catalog_calls.load(Ordering::SeqCst), 1);
    assert_eq!(acp_counters.catalog_calls.load(Ordering::SeqCst), 0);

    let acp_catalog = issued_runtime(
        &hub,
        bindings(),
        Some(CatalogBinding::new(
            "acp".to_owned(),
            CatalogSource::OmpRpcAvailableModels,
        )),
    );
    assert_eq!(
        hub.list_models(&acp_catalog)
            .await
            .expect_err("catalog driver refuses recipe")
            .code,
        Refusal::Unsupported
    );
    let rpc_unsupported_recipe = issued_runtime(
        &hub,
        bindings(),
        Some(CatalogBinding::new(
            "pure_reasoning".to_owned(),
            CatalogSource::CodexModelList,
        )),
    );
    let unsupported_error = hub
        .list_models(&rpc_unsupported_recipe)
        .await
        .expect_err("unsupported recipe");
    assert_eq!(unsupported_error.code, Refusal::Unsupported);
    assert_eq!(
        unsupported_error.message,
        "model catalog is unavailable (source_unsupported)"
    );
    let driverless_catalog = issued_runtime(
        &hub,
        vec![binding(
            "catalog_only",
            &[SessionProfile::PureReasoning],
            Transport::Rpc {
                protocol: "absent-rpc".to_owned(),
                args: Vec::new(),
            },
        )],
        Some(CatalogBinding::new(
            "catalog_only".to_owned(),
            CatalogSource::OmpRpcAvailableModels,
        )),
    );
    assert_eq!(
        hub.list_models(&driverless_catalog)
            .await
            .expect_err("catalog binding driver missing")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(rpc_counters.catalog_calls.load(Ordering::SeqCst), 1);
    assert_eq!(acp_counters.catalog_calls.load(Ordering::SeqCst), 0);
}

struct UnsanitizedCatalogDriver;

#[async_trait::async_trait]
impl Driver for UnsanitizedCatalogDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        acp_transport()
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic]
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        source == CatalogSource::CodexModelList
    }

    async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn list_models(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        Ok(ModelCatalog::readonly(
            CatalogSource::CodexModelList,
            vec![ProviderInfo::new(
                "gateway".to_owned(),
                vec![
                    ModelInfo::new(
                        "safe-model".to_owned(),
                        Some("bad api value".to_owned()),
                        Some("https://user:pass@gateway.example/v1".to_owned()),
                    )
                    .with_display_name(Some("/Users/alice/.config/app".to_owned()))
                    .with_capabilities(vec!["chat".to_owned(), "api_key".to_owned()]),
                ],
            )],
            "fixture",
        ))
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

#[tokio::test]
async fn hub_list_models_sanitizes_custom_driver_catalog_at_boundary() {
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(UnsanitizedCatalogDriver)],
        std::env::temp_dir(),
    );
    let runtime = issued_runtime(
        &hub,
        vec![binding(
            "agentic",
            &[SessionProfile::Agentic],
            acp_transport(),
        )],
        Some(CatalogBinding::new(
            "agentic".to_owned(),
            CatalogSource::CodexModelList,
        )),
    );
    let models = hub.list_models(&runtime).await.expect("sanitized catalog");
    assert_eq!(models.harness_id, "fixture");
    assert_eq!(models.providers.len(), 1);
    let model = &models.providers[0].models[0];
    assert_eq!(model.model_id, "safe-model");
    assert!(model.api.is_none());
    assert!(model.base_url.is_none());
    assert!(model.display_name.is_none());
    assert_eq!(model.capabilities, vec!["chat"]);
    let encoded = serde_json::to_string(&models).expect("serialize sanitized catalog");
    assert!(!encoded.contains("bad api value"));
    assert!(!encoded.contains("user:pass"));
    assert!(!encoded.contains("/Users/alice"));
    assert!(!encoded.contains("api_key"));
}

#[tokio::test]
async fn multi_binding_selection_fallback_and_auth_isolation() {
    let primary_transport = Transport::NativeSdk {
        sdk: Sdk::Dsh,
        args: Vec::new(),
    };
    let secondary_transport = Transport::Acp {
        args: vec!["--profile".to_owned(), "acp".to_owned()],
    };
    let multi_bindings = || {
        vec![
            binding(
                "agentic",
                &[SessionProfile::Agentic],
                primary_transport.clone(),
            ),
            binding(
                "acp",
                &[SessionProfile::Agentic],
                secondary_transport.clone(),
            ),
        ]
    };

    let (primary_driver, primary_counters) = routing_driver(
        DriverId::Dsh,
        primary_transport.clone(),
        vec![SessionProfile::Agentic],
        Capabilities::default(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
        StructuredShotSupport::all(CapabilitySupport::Unobserved),
        Vec::new(),
        Refusal::HostAuthUnavailable,
    );
    let (secondary_driver, secondary_counters) = routing_driver(
        DriverId::Acp,
        secondary_transport.clone(),
        vec![SessionProfile::Agentic],
        Capabilities::default(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
        StructuredShotSupport::all(CapabilitySupport::Unobserved),
        Vec::new(),
        Refusal::ProtocolError,
    );
    let hub = AgentsHub::with_drivers(vec![primary_driver, secondary_driver], std::env::temp_dir());
    let runtime = issued_runtime(&hub, multi_bindings(), None);

    let err = hub
        .open_session(&runtime, SessionOptions::new(std::env::temp_dir()))
        .await
        .err()
        .expect("primary driver auth refusal");
    assert_eq!(err.code, Refusal::HostAuthUnavailable);
    assert_eq!(
        primary_counters.opened_profiles.lock().unwrap().len(),
        1,
        "default must pick first runnable binding"
    );
    assert_eq!(secondary_counters.opened_profiles.lock().unwrap().len(), 0);
    assert_eq!(
        hub.host_auth_status_for_binding(&runtime, "agentic", SessionProfile::Agentic)
            .expect("primary binding auth"),
        HostAuthStatus::Unavailable
    );
    assert_eq!(
        hub.host_auth_status_for_binding(&runtime, "acp", SessionProfile::Agentic)
            .expect("secondary binding auth"),
        HostAuthStatus::Unobserved,
        "host_auth must not bleed from primary to secondary binding"
    );

    let err = hub
        .open_session(
            &runtime,
            SessionOptions::new(std::env::temp_dir()).with_binding(Some("acp".to_owned())),
        )
        .await
        .err()
        .expect("secondary driver sentinel error");
    assert_eq!(err.code, Refusal::ProtocolError);
    assert_eq!(secondary_counters.opened_profiles.lock().unwrap().len(), 1);

    for bad in [" ", "missing"] {
        let err = hub
            .open_session(
                &runtime,
                SessionOptions::new(std::env::temp_dir()).with_binding(Some(bad.to_owned())),
            )
            .await
            .err()
            .expect("bad binding must fail");
        assert_eq!(err.code, Refusal::InvalidInput, "binding `{bad}`");
    }
    let err = hub
        .open_session(
            &runtime,
            SessionOptions::new(std::env::temp_dir())
                .with_profile(SessionProfile::StructuredShot)
                .with_binding(Some("acp".to_owned())),
        )
        .await
        .err()
        .expect("wrong-profile binding must fail");
    assert_eq!(err.code, Refusal::InvalidInput);

    let (fallback_driver, fallback_counters) = routing_driver(
        DriverId::Acp,
        secondary_transport.clone(),
        vec![SessionProfile::Agentic],
        Capabilities::default(),
        PureReasoningSupport::all(CapabilitySupport::Unobserved),
        StructuredShotSupport::all(CapabilitySupport::Unobserved),
        Vec::new(),
        Refusal::ProtocolError,
    );
    let fallback_hub = AgentsHub::with_drivers(vec![fallback_driver], std::env::temp_dir());
    let fallback_runtime = issued_runtime(&fallback_hub, multi_bindings(), None);
    let err = fallback_hub
        .open_session(&fallback_runtime, SessionOptions::new(std::env::temp_dir()))
        .await
        .err()
        .expect("fallback driver sentinel error");
    assert_eq!(err.code, Refusal::ProtocolError);
    assert_eq!(fallback_counters.opened_profiles.lock().unwrap().len(), 1);
    let explicit_err = fallback_hub
        .open_session(
            &fallback_runtime,
            SessionOptions::new(std::env::temp_dir()).with_binding(Some("agentic".to_owned())),
        )
        .await
        .err()
        .expect("explicit missing primary driver");
    assert_eq!(explicit_err.code, Refusal::Unsupported);
    assert!(explicit_err.message.contains("dsh"));
}

struct RunOnceTestDriver {
    transport: Transport,
    supports_provider: bool,
    supports_persist_session: bool,
    turn_error: Option<Refusal>,
    close_error: Option<Refusal>,
    turn_pending: bool,
    reclaim_proof: Option<ReclaimProof>,
    closed: Arc<AtomicUsize>,
    seen_cwd: Arc<Mutex<Option<std::path::PathBuf>>>,
}

#[async_trait::async_trait]
impl Driver for RunOnceTestDriver {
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
        vec![SessionProfile::Agentic]
    }

    fn supports_model_provider(&self) -> bool {
        self.supports_provider
    }

    fn supports_persist_session(&self) -> bool {
        self.supports_persist_session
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
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        *self.seen_cwd.lock().expect("cwd lock") = Some(options.cwd);
        Ok(Box::new(RunOnceTestSession {
            turn_error: self.turn_error,
            close_error: self.close_error,
            turn_pending: self.turn_pending,
            reclaim_proof: self.reclaim_proof.clone(),
            closed: Arc::clone(&self.closed),
        }))
    }
}

struct RunOnceTestSession {
    turn_error: Option<Refusal>,
    close_error: Option<Refusal>,
    turn_pending: bool,
    reclaim_proof: Option<ReclaimProof>,
    closed: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Session for RunOnceTestSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if self.turn_pending {
            std::future::pending::<()>().await;
        }
        if let Some(error) = self.turn_error {
            return Err(error.into());
        }
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: Some(agents_hub::Usage::new(12, 34)),
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        self.closed.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.close_error {
            return Err(error.into());
        }
        Ok(self.reclaim_proof.clone().unwrap_or_else(|| {
            ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            )
        }))
    }
}

#[tokio::test]
async fn open_session_persist_session_requires_driver_support() {
    let transport = Transport::Rpc {
        protocol: "persist-admission".to_owned(),
        args: Vec::new(),
    };
    let bindings = vec![binding(
        "agentic",
        &[SessionProfile::Agentic],
        transport.clone(),
    )];
    let dir = tempfile::tempdir().expect("tempdir");
    let unsupported_hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport: transport.clone(),
            supports_provider: false,
            supports_persist_session: false,
            turn_error: None,
            close_error: None,
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::new(AtomicUsize::new(0)),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        dir.path(),
    );
    let unsupported_runtime = issued_runtime(&unsupported_hub, bindings.clone(), None);
    let error = unsupported_hub
        .open_session(
            &unsupported_runtime,
            SessionOptions::new(dir.path()).with_persist_session(true),
        )
        .await
        .err()
        .expect("unsupported driver refuses persist_session");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(!error.message.contains("persist-admission"));

    let supported_hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport,
            supports_provider: false,
            supports_persist_session: true,
            turn_error: None,
            close_error: None,
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::new(AtomicUsize::new(0)),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        dir.path(),
    );
    let supported_runtime = issued_runtime(&supported_hub, bindings, None);
    let session = supported_hub
        .open_session(
            &supported_runtime,
            SessionOptions::new(dir.path()).with_persist_session(true),
        )
        .await
        .expect("supported driver admits persist_session");
    session.close().await.expect("close session");

    let row = supported_hub
        .inspect_profile(&supported_runtime, SessionProfile::Agentic)
        .expect("adaptation row");
    assert!(row.supports_persist_session);
    let row = unsupported_hub
        .inspect_profile(&unsupported_runtime, SessionProfile::Agentic)
        .expect("adaptation row");
    assert!(!row.supports_persist_session);
}

#[test]
fn inspect_profile_and_binding_reflect_fallback_and_provider_support() {
    let primary_transport = Transport::Rpc {
        protocol: "primary-inspect".to_owned(),
        args: Vec::new(),
    };
    let secondary_transport = Transport::Rpc {
        protocol: "secondary-inspect".to_owned(),
        args: Vec::new(),
    };
    let bindings = vec![
        ProfileBinding::new(
            "primary".to_owned(),
            vec![SessionProfile::Agentic],
            primary_transport.clone(),
        ),
        ProfileBinding::new(
            "secondary".to_owned(),
            vec![SessionProfile::Agentic],
            secondary_transport.clone(),
        ),
    ];

    let hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport: secondary_transport,
            supports_provider: true,
            supports_persist_session: false,
            turn_error: None,
            close_error: None,
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::new(AtomicUsize::new(0)),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        std::env::temp_dir(),
    );
    let runtime = issued_runtime(&hub, bindings.clone(), None);

    let inspected = hub
        .inspect_profile(&runtime, SessionProfile::Agentic)
        .expect("inspect runnable fallback");
    assert_eq!(inspected.binding, "secondary");
    assert_eq!(inspected.status, agents_hub::AdaptationStatus::Ready);
    assert!(inspected.supports_model_provider);

    let primary = hub
        .inspect_profile_binding(&runtime, "primary", SessionProfile::Agentic)
        .expect("inspect unregistered primary");
    assert_eq!(primary.binding, "primary");
    assert_eq!(
        primary.reason,
        agents_hub::AdaptationReason::DriverNotRegistered
    );
    assert!(!primary.supports_model_provider);

    let err = hub
        .inspect_profile_binding(&runtime, " ", SessionProfile::Agentic)
        .expect_err("blank binding id rejected");
    assert_eq!(err.code, Refusal::InvalidInput);
    let err = hub
        .inspect_profile_binding(&runtime, "missing", SessionProfile::Agentic)
        .expect_err("unknown binding id rejected");
    assert_eq!(err.code, Refusal::InvalidInput);
    let err = hub
        .inspect_profile(&runtime, SessionProfile::PureReasoning)
        .expect_err("undeclared profile rejected");
    assert_eq!(err.code, Refusal::Unsupported);

    let empty_hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let empty_runtime = issued_runtime(&empty_hub, bindings, None);
    let row = empty_hub
        .inspect_profile(&empty_runtime, SessionProfile::Agentic)
        .expect("unregistered row");
    assert_eq!(row.binding, "primary");
    assert_eq!(
        row.reason,
        agents_hub::AdaptationReason::DriverNotRegistered
    );
    assert!(!row.supports_model_provider);
}

#[tokio::test]
async fn run_once_always_closes_and_inherits_hub_cwd() {
    let dir = tempfile::tempdir().expect("tempdir");
    let expected_cwd = std::fs::canonicalize(dir.path()).expect("canonical cwd");
    let transport = Transport::Rpc {
        protocol: "run-once-test".to_owned(),
        args: Vec::new(),
    };
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        transport.clone(),
    )];

    let closed = Arc::new(AtomicUsize::new(0));
    let seen_cwd = Arc::new(Mutex::new(None));
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport: transport.clone(),
            supports_provider: false,
            supports_persist_session: false,
            turn_error: None,
            close_error: None,
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::clone(&closed),
            seen_cwd: Arc::clone(&seen_cwd),
        })],
        dir.path(),
    );
    let runtime = issued_runtime(&hub, bindings.clone(), None);
    let (outcome, proof) = hub
        .run_once(
            &runtime,
            SessionOptions::default(),
            TurnRequest::Agentic {
                prompt: "hi".to_owned(),
            },
            &mut NoopSink,
        )
        .await
        .expect("run_once success");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage.expect("usage").input_tokens, 12);
    assert_eq!(outcome.usage.expect("usage").output_tokens, 34);
    assert_eq!(proof.tree_exit, TreeExit::Gone);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    assert_eq!(*seen_cwd.lock().expect("cwd lock"), Some(expected_cwd));

    let closed = Arc::new(AtomicUsize::new(0));
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport: transport.clone(),
            supports_provider: false,
            supports_persist_session: false,
            turn_error: Some(Refusal::ProtocolError),
            close_error: Some(Refusal::DescendantsAlive),
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::clone(&closed),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        dir.path(),
    );
    let runtime = issued_runtime(&hub, bindings.clone(), None);
    let err = hub
        .run_once(
            &runtime,
            SessionOptions::default(),
            TurnRequest::Agentic {
                prompt: "fail".to_owned(),
            },
            &mut NoopSink,
        )
        .await
        .expect_err("double failure");
    assert_eq!(err.code, Refusal::DescendantsAlive);
    assert!(
        err.message.contains("PROTOCOL_ERROR"),
        "turn error context missing: {}",
        err.message
    );
    assert!(err.source.is_some(), "turn error retained as source");
    assert_eq!(closed.load(Ordering::SeqCst), 1);

    let closed = Arc::new(AtomicUsize::new(0));
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport,
            supports_provider: false,
            supports_persist_session: false,
            turn_error: None,
            close_error: Some(Refusal::DescendantsAlive),
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::clone(&closed),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        dir.path(),
    );
    let runtime = issued_runtime(&hub, bindings, None);
    let err = hub
        .run_once(
            &runtime,
            SessionOptions::default(),
            TurnRequest::Agentic {
                prompt: "close-fail".to_owned(),
            },
            &mut NoopSink,
        )
        .await
        .expect_err("close failure");
    assert_eq!(err.code, Refusal::DescendantsAlive);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
}

#[test]
fn with_manifest_replaces_the_builtin_manifest() {
    let custom = agents_hub::manifest::Manifest::new(
        2,
        vec![agents_hub::manifest::Entry::new(
            "custom".to_owned(),
            None,
            Some("custom-bin".to_owned()),
            Vec::new(),
            Vec::new(),
            None,
        )],
    );
    let hub = AgentsHub::new().with_manifest(custom.clone());
    assert_eq!(hub.manifest().expect("custom manifest"), custom);
    assert_ne!(AgentsHub::new().manifest().expect("builtin"), custom);
}

#[cfg(feature = "all-drivers")]
#[test]
fn register_driver_front_overrides_the_builtin_driver() {
    let transport = Transport::Acp { args: Vec::new() };
    let hub = AgentsHub::new();
    assert!(
        hub.driver(&transport)
            .expect("builtin acp")
            .supports_multimodal()
    );
    hub.register_driver_front(stub(
        DriverId::Acp,
        transport.clone(),
        Capabilities::default(),
    ));
    assert!(
        !hub.driver(&transport)
            .expect("overridden acp")
            .supports_multimodal(),
        "front registration must override the built-in driver for the same transport"
    );
}

struct ClosingSession {
    id: SessionHandle,
    closed: Arc<AtomicUsize>,
    close_started: Arc<AtomicUsize>,
    close_delay: Duration,
    fail_closes: Arc<AtomicUsize>,
    proof: ReclaimProof,
}

#[async_trait::async_trait]
impl Session for ClosingSession {
    fn id(&self) -> SessionHandle {
        self.id.clone()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Ok(TurnOutcome {
            stop: StopReason::EndTurn,
            usage: None,
        })
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        self.close_started.fetch_add(1, Ordering::SeqCst);
        if !self.close_delay.is_zero() {
            tokio::time::sleep(self.close_delay).await;
        }
        let remaining = self.fail_closes.load(Ordering::SeqCst);
        if remaining > 0
            && self
                .fail_closes
                .compare_exchange(remaining, remaining - 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            return Err(Refusal::ReclaimUnverified.into());
        }
        self.closed.fetch_add(1, Ordering::SeqCst);
        Ok(self.proof.clone())
    }
}

struct ClosingDriver {
    transport: Transport,
    closed: Arc<AtomicUsize>,
    close_started: Arc<AtomicUsize>,
    close_delay: Duration,
    fail_closes: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Driver for ClosingDriver {
    fn id(&self) -> DriverId {
        DriverId::Claude
    }

    fn transport(&self) -> Transport {
        self.transport.clone()
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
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
        Ok(Box::new(ClosingSession {
            id: SessionHandle::mint(),
            closed: Arc::clone(&self.closed),
            close_started: Arc::clone(&self.close_started),
            close_delay: self.close_delay,
            fail_closes: Arc::clone(&self.fail_closes),
            proof: ReclaimProof::new(
                Some(4242),
                ReclaimReason::Shutdown,
                LeaderExit::Exited,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ),
        }))
    }
}

#[tokio::test]
async fn close_all_closes_tracked_sessions_and_aggregates_reclaim_proofs() {
    let transport = Transport::NativeSdk {
        sdk: Sdk::Claude,
        args: Vec::new(),
    };
    let closed = Arc::new(AtomicUsize::new(0));
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(ClosingDriver {
            transport: transport.clone(),
            closed: Arc::clone(&closed),
            close_started: Arc::new(AtomicUsize::new(0)),
            close_delay: Duration::ZERO,
            fail_closes: Arc::new(AtomicUsize::new(0)),
        })],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport);
    let first = hub
        .open_session(&handle, SessionOptions::new(hub.cwd()))
        .await
        .expect("open first");
    let second = hub
        .open_session(&handle, SessionOptions::new(hub.cwd()))
        .await
        .expect("open second");

    let proof = hub.close_all().await.expect("close all");
    assert_eq!(closed.load(Ordering::SeqCst), 2);
    assert_eq!(proof.pgid, None);
    assert_eq!(proof.tree_exit, TreeExit::Gone);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    assert_eq!(proof.class(), agents_hub::ReclaimClass::Reclaimed);
    drop((first, second));

    let empty = hub.close_all().await.expect("close all again");
    assert_eq!(closed.load(Ordering::SeqCst), 2);
    assert_eq!(empty.pgid, None);
    assert_eq!(empty.cleanup, Cleanup::NotNeeded);

    let third = hub
        .open_session(&handle, SessionOptions::new(hub.cwd()))
        .await
        .expect("open third");
    third.close().await.expect("explicit close");
    assert_eq!(closed.load(Ordering::SeqCst), 3);
    let after_explicit = hub.close_all().await.expect("close after explicit close");
    assert_eq!(
        closed.load(Ordering::SeqCst),
        3,
        "explicitly closed sessions must not be closed twice"
    );
    assert_eq!(after_explicit.cleanup, Cleanup::NotNeeded);
}

fn closing_hub(
    close_delay: Duration,
    fail_closes: usize,
) -> (AgentsHub, RuntimeHandle, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let transport = Transport::NativeSdk {
        sdk: Sdk::Claude,
        args: Vec::new(),
    };
    let closed = Arc::new(AtomicUsize::new(0));
    let close_started = Arc::new(AtomicUsize::new(0));
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(ClosingDriver {
            transport: transport.clone(),
            closed: Arc::clone(&closed),
            close_started: Arc::clone(&close_started),
            close_delay,
            fail_closes: Arc::new(AtomicUsize::new(fail_closes)),
        })],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport);
    (hub, handle, closed, close_started)
}

async fn open_tracked_sessions(
    hub: &AgentsHub,
    handle: &RuntimeHandle,
    count: usize,
) -> Vec<Box<dyn Session>> {
    let mut sessions = Vec::with_capacity(count);
    for _ in 0..count {
        sessions.push(
            hub.open_session(handle, SessionOptions::new(hub.cwd()))
                .await
                .expect("open tracked session"),
        );
    }
    sessions
}

#[tokio::test]
async fn close_all_closes_sessions_in_parallel() {
    let (hub, handle, closed, _) = closing_hub(Duration::from_millis(300), 0);
    let sessions = open_tracked_sessions(&hub, &handle, 3).await;
    let proof = tokio::time::timeout(Duration::from_millis(600), hub.close_all())
        .await
        .expect("close_all must close sessions in parallel")
        .expect("close all");
    assert_eq!(closed.load(Ordering::SeqCst), 3);
    assert_eq!(proof.class(), agents_hub::ReclaimClass::Reclaimed);
    drop(sessions);
}

#[tokio::test]
async fn close_all_cancellation_keeps_sessions_tracked_for_retry() {
    let (hub, handle, closed, _) = closing_hub(Duration::from_millis(250), 0);
    let sessions = open_tracked_sessions(&hub, &handle, 2).await;
    let timed_out = tokio::time::timeout(Duration::from_millis(50), hub.close_all()).await;
    assert!(timed_out.is_err(), "close must still be pending");
    let proof = hub.close_all().await.expect("retry close all");
    assert_eq!(closed.load(Ordering::SeqCst), 2);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    drop(sessions);
}

#[tokio::test]
async fn close_all_concurrent_calls_wait_for_sessions_to_close() {
    let (hub, handle, closed, started) = closing_hub(Duration::from_millis(250), 0);
    let sessions = open_tracked_sessions(&hub, &handle, 2).await;
    let first_hub = hub.clone();
    let first = tokio::spawn(async move { first_hub.close_all().await });
    tokio::time::timeout(Duration::from_secs(2), async {
        while started.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("close started");
    hub.close_all().await.expect("second close all");
    assert_eq!(
        closed.load(Ordering::SeqCst),
        2,
        "a concurrent close_all must not report before sessions close"
    );
    let proof = first.await.expect("first task").expect("first close_all");
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    drop(sessions);
}

#[tokio::test]
async fn close_all_keeps_failed_session_tracked_for_retry() {
    let (hub, handle, closed, _) = closing_hub(Duration::ZERO, 1);
    let sessions = open_tracked_sessions(&hub, &handle, 2).await;
    let error = hub.close_all().await.expect_err("one session fails close");
    assert_eq!(error.code, Refusal::ReclaimUnverified);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    let proof = hub
        .close_all()
        .await
        .expect("retry closes remaining session");
    assert_eq!(closed.load(Ordering::SeqCst), 2);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    drop(sessions);
}

#[tokio::test]
async fn run_once_cancellation_still_closes_session() {
    let dir = tempfile::tempdir().expect("tempdir");
    let transport = Transport::Rpc {
        protocol: "run-once-cancel".to_owned(),
        args: Vec::new(),
    };
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        transport.clone(),
    )];
    let closed = Arc::new(AtomicUsize::new(0));
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport,
            supports_provider: false,
            supports_persist_session: false,
            turn_error: None,
            close_error: None,
            turn_pending: true,
            reclaim_proof: None,
            closed: Arc::clone(&closed),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        dir.path(),
    );
    let runtime = issued_runtime(&hub, bindings, None);
    let timed_out = tokio::time::timeout(
        Duration::from_millis(50),
        hub.run_once(
            &runtime,
            SessionOptions::default(),
            TurnRequest::Agentic {
                prompt: "pending".to_owned(),
            },
            &mut NoopSink,
        ),
    )
    .await;
    assert!(timed_out.is_err(), "turn must remain pending");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while closed.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(
        closed.load(Ordering::SeqCst),
        1,
        "cancelled run_once must still close the session"
    );
}

#[tokio::test]
async fn run_once_rejects_alive_and_unverified_reclaim_proofs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let transport = Transport::Rpc {
        protocol: "run-once-proof".to_owned(),
        args: Vec::new(),
    };
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        transport.clone(),
    )];
    let cases = [
        (
            ReclaimProof::new(
                Some(99),
                ReclaimReason::Shutdown,
                LeaderExit::Exited,
                TreeExit::Alive { survivors: vec![] },
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ),
            Refusal::DescendantsAlive,
        ),
        (
            ReclaimProof::new(
                Some(99),
                ReclaimReason::Shutdown,
                LeaderExit::Gone,
                TreeExit::Unverified,
                AbortObservation::NotRequested,
                Cleanup::Done {
                    escalated_to_kill: false,
                },
            ),
            Refusal::ReclaimUnverified,
        ),
    ];
    for (proof, expected) in cases {
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(RunOnceTestDriver {
                transport: transport.clone(),
                supports_provider: false,
                supports_persist_session: false,
                turn_error: None,
                close_error: None,
                turn_pending: false,
                reclaim_proof: Some(proof),
                closed: Arc::new(AtomicUsize::new(0)),
                seen_cwd: Arc::new(Mutex::new(None)),
            })],
            dir.path(),
        );
        let runtime = issued_runtime(&hub, bindings.clone(), None);
        let error = hub
            .run_once(
                &runtime,
                SessionOptions::default(),
                TurnRequest::Agentic {
                    prompt: "proof".to_owned(),
                },
                &mut NoopSink,
            )
            .await
            .expect_err("unreclaimed proof must be refused");
        assert_eq!(error.code, expected);
        assert_eq!(error.stage(), Some(FailureStage::Reclaim));
    }
}

#[tokio::test]
async fn run_once_rejects_oversized_multimodal_attachment_count() {
    let dir = tempfile::tempdir().expect("tempdir");
    let transport = Transport::Rpc {
        protocol: "run-once-attachments".to_owned(),
        args: Vec::new(),
    };
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        transport.clone(),
    )];
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(RunOnceTestDriver {
            transport,
            supports_provider: false,
            supports_persist_session: false,
            turn_error: None,
            close_error: None,
            turn_pending: false,
            reclaim_proof: None,
            closed: Arc::new(AtomicUsize::new(0)),
            seen_cwd: Arc::new(Mutex::new(None)),
        })],
        dir.path(),
    );
    let runtime = issued_runtime(&hub, bindings, None);
    let content = (0..33)
        .map(|_| ContentBlock::image_path("shot.png"))
        .collect();
    let error = hub
        .run_once(
            &runtime,
            SessionOptions::default(),
            TurnRequest::Multimodal { content },
            &mut NoopSink,
        )
        .await
        .expect_err("oversized attachment count must be refused");
    assert_eq!(error.code, Refusal::InvalidInput);
}
