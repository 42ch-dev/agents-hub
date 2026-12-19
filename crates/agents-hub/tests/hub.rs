use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit,
};
use agents_hub::{
    AgentsHub, Attestation, Capabilities, CapabilitySupport, CapabilitySupportSet, Driver,
    DriverId, FrameSink, McpServer, McpTransport, ModelCatalog, ModelSelection, OneShotTask,
    PermissionMode, ProbeReport, PureReasoningSupport, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, Sdk, Session, SessionHandle, SessionOptions, SessionProfile, StopReason,
    Transport, TurnOutcome, TurnRequest, same_transport,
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

fn issued_handle(hub: &AgentsHub, transport: Transport) -> RuntimeHandle {
    let directory = tempfile::tempdir().expect("fixture directory");
    let executable = directory.path().join("fixture");
    std::fs::write(&executable, b"#!/bin/sh\n").expect("write fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("mark fixture executable");
    }
    let runtime = agents_hub::VerifiedRuntime::verify(
        "fixture".to_owned(),
        transport,
        &executable,
        Vec::new(),
    )
    .expect("verify fixture");
    hub.registry().issue(runtime)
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

    // 9-pair matrix: matching variants compare identity, cross-variant pairs never match.
    assert!(same_transport(&acp, &acp));
    assert!(!same_transport(&acp, &native));
    assert!(!same_transport(&acp, &rpc));
    assert!(!same_transport(&native, &acp));
    assert!(same_transport(&native, &native));
    assert!(!same_transport(&native, &rpc));
    assert!(!same_transport(&rpc, &acp));
    assert!(!same_transport(&rpc, &native));
    assert!(same_transport(&rpc, &rpc));

    // Launch args are not identity.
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

    // Identity fields still distinguish drivers within one variant.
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
fn driver_lookup_miss_returns_unsupported() {
    let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let error = hub
        .driver(&Transport::Acp { args: Vec::new() })
        .err()
        .expect("no registered driver");
    assert_eq!(error.code, Refusal::Unsupported);
}

#[test]
fn with_drivers_registers_no_builtin_driver() {
    let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    for transport in [
        Transport::Acp { args: Vec::new() },
        Transport::NativeSdk {
            sdk: Sdk::Claude,
            args: Vec::new(),
        },
        Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: Vec::new(),
        },
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        },
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        },
        Transport::Rpc {
            protocol: "pi-rpc".to_owned(),
            args: Vec::new(),
        },
    ] {
        let error = hub.driver(&transport).err().expect("no built-in driver");
        assert_eq!(error.code, Refusal::Unsupported, "{transport:?}");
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
fn builtin_driver_presence_matches_enabled_features() {
    let hub = AgentsHub::new();
    let cases = [
        (
            Transport::Acp { args: Vec::new() },
            DriverId::Acp,
            cfg!(feature = "acp"),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Claude,
                args: Vec::new(),
            },
            DriverId::Claude,
            cfg!(feature = "claude"),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Codex,
                args: Vec::new(),
            },
            DriverId::Codex,
            cfg!(feature = "codex"),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            },
            DriverId::Dsh,
            cfg!(feature = "dsh"),
        ),
        (
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::OmpRpc,
            cfg!(feature = "omp-rpc"),
        ),
        (
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::PiRpc,
            cfg!(feature = "pi-rpc"),
        ),
    ];
    for (transport, expected, enabled) in cases {
        match hub.driver(&transport) {
            Ok(driver) => {
                assert!(enabled, "unexpected driver for {transport:?}");
                assert_eq!(driver.id(), expected);
            }
            Err(error) => {
                assert!(!enabled, "missing driver for {transport:?}");
                assert_eq!(error.code, Refusal::Unsupported);
            }
        }
    }
}

#[cfg(not(feature = "pi-rpc"))]
#[test]
fn pi_manifest_transport_is_unsupported_without_pi_rpc_feature() {
    let manifest = agents_hub::discovery::Discovery::builtin_manifest().expect("builtin manifest");
    let transport = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "pi")
        .expect("pi manifest entry")
        .transport
        .clone();
    let hub = AgentsHub::new();
    let error = match hub.driver(&transport) {
        Ok(driver) => panic!("unexpected pi-rpc driver: {:?}", driver.id()),
        Err(error) => error,
    };
    assert_eq!(error.code, Refusal::Unsupported);
}

#[cfg(not(any(
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
)))]
#[test]
fn native_drivers_are_absent_without_their_features() {
    let hub = AgentsHub::new();
    for transport in [
        Transport::NativeSdk {
            sdk: Sdk::Claude,
            args: Vec::new(),
        },
        Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: Vec::new(),
        },
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        },
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        },
        Transport::Rpc {
            protocol: "pi-rpc".to_owned(),
            args: Vec::new(),
        },
    ] {
        assert_eq!(
            hub.driver(&transport).err().map(|error| error.code),
            Some(Refusal::Unsupported),
            "unexpected driver: {transport:?}"
        );
    }
}

#[test]
fn register_runtime_round_trips_handle_and_transport() {
    let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let transport = Transport::Rpc {
        protocol: "fixture".to_owned(),
        args: vec!["--mode".to_owned(), "rpc".to_owned()],
    };
    let handle = issued_handle(&hub, transport.clone());
    let token = handle.as_str().to_owned();

    assert_eq!(hub.runtime_handle(&token).expect("issued handle"), handle);
    assert_eq!(
        hub.runtime_transport(&token)
            .expect_err("unregistered transport")
            .code,
        Refusal::UnknownRuntime
    );

    hub.register_runtime(&handle, transport.clone());
    assert_eq!(hub.runtime_handle(&token).expect("issued handle"), handle);
    assert_eq!(
        hub.runtime_transport(&token).expect("registered transport"),
        transport
    );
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
        assert_eq!(
            hub.runtime_transport(token)
                .expect_err("unknown runtime transport")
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

#[test]
fn manifest_lists_builtin_entries() {
    let hub = AgentsHub::new();
    let manifest = hub.manifest().expect("builtin manifest");
    assert_eq!(manifest.entries.len(), 26);
}

#[tokio::test]
async fn registered_runtime_delegates_to_its_driver() {
    let transport = Transport::Rpc {
        protocol: "stub".to_owned(),
        args: Vec::new(),
    };
    let declared = Capabilities {
        streaming: true,
        ..Capabilities::default()
    };
    let hub = AgentsHub::with_drivers(
        vec![stub(DriverId::OmpRpc, transport.clone(), declared)],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport.clone());
    hub.register_runtime(&handle, transport);

    assert_eq!(
        hub.capabilities(&handle).expect("declared capabilities"),
        declared
    );
    assert_eq!(
        hub.capability_support(&handle).expect("driver support"),
        CapabilitySupportSet::from_capabilities(declared)
    );
    assert_eq!(
        hub.supported_profiles(&handle).expect("driver profiles"),
        Vec::new()
    );
    assert_eq!(
        hub.pure_reasoning_support(&handle).expect("pure support"),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        hub.probe(&handle)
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
    assert_eq!(
        hub.capabilities(&unregistered)
            .expect_err("unregistered handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.capability_support(&unregistered)
            .expect_err("unregistered handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.supported_profiles(&unregistered)
            .expect_err("unregistered handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.pure_reasoning_support(&unregistered)
            .expect_err("unregistered handle")
            .code,
        Refusal::UnknownRuntime
    );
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
    ) -> Result<ProbeReport, Refused> {
        let support = self
            .support()
            .narrowed(&Capabilities {
                streaming: true,
                ..Capabilities::default()
            })
            .with("cancel", CapabilitySupport::ProtocolUnsupported);
        Ok(ProbeReport {
            runtime: runtime.clone(),
            driver: self.id(),
            negotiated: support.to_capabilities(),
            support,
            supported_profiles: self.supported_profiles(),
            pure_reasoning_support: self.pure_reasoning_support(),
            handshake: Duration::ZERO,
        })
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
async fn probe_narrowing_marks_unobserved_and_protocol_unsupported_unavailable() {
    let transport = Transport::Acp { args: Vec::new() };
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(SupportProbeDriver {
            transport: transport.clone(),
        })],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport.clone());
    hub.register_runtime(&handle, transport);
    assert_eq!(
        hub.capability_support(&handle)
            .expect("declared driver support"),
        CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            permission_policy: CapabilitySupport::Supported,
            mcp_injection: CapabilitySupport::NotImplemented,
            resume: CapabilitySupport::NotImplemented,
        }
    );
    let report = hub.probe(&handle).await.expect("probe succeeds");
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
    assert_eq!(report.negotiated, report.support.to_capabilities());
    assert!(report.negotiated.streaming);
    assert!(!report.negotiated.cancel);
    assert!(!report.negotiated.permission_policy);
}

struct UnmanagedDriver {
    transport: Transport,
    declared: Capabilities,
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
        _sink: &dyn FrameSink,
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
        Ok(ReclaimProof {
            pgid: None,
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::Gone,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Skipped,
        })
    }
}

fn unmanaged_hub() -> (AgentsHub, RuntimeHandle, Arc<AtomicUsize>) {
    let transport = Transport::NativeSdk {
        sdk: Sdk::Claude,
        args: Vec::new(),
    };
    let opened = Arc::new(AtomicUsize::new(0));
    let driver = Arc::new(UnmanagedDriver {
        transport: transport.clone(),
        declared: Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            ..Capabilities::default()
        },
        opened: Arc::clone(&opened),
    });
    let hub = AgentsHub::with_drivers(vec![driver], std::env::temp_dir());
    let handle = issued_handle(&hub, transport.clone());
    hub.register_runtime(&handle, transport);
    (hub, handle, opened)
}

#[tokio::test]
async fn allow_all_requires_permission_policy() {
    let (hub, handle, opened) = unmanaged_hub();
    let refused = hub
        .open_session(
            &handle,
            SessionOptions {
                permission_mode: PermissionMode::AllowAll,
                ..SessionOptions::new(hub.cwd())
            },
        )
        .await
        .err()
        .expect("allow all needs a driver that routes permission requests");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert_eq!(opened.load(Ordering::SeqCst), 0);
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
        ..Capabilities::default()
    };
    let (driver, calls) = counting_stub(DriverId::OmpRpc, transport.clone(), declared);
    let hub = AgentsHub::with_drivers(vec![driver], std::env::temp_dir());
    let handle = issued_handle(&hub, transport.clone());
    hub.register_runtime(&handle, transport.clone());

    assert_eq!(
        hub.capabilities(&handle).expect("issued registration"),
        declared
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    hub.registry().invalidate(&handle);
    let before = calls.load(Ordering::SeqCst);
    let options = SessionOptions::new(hub.cwd());
    assert_eq!(
        hub.capabilities(&handle).expect_err("invalidated").code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.probe(&handle).await.expect_err("invalidated").code,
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
    hub.register_runtime(&minted, transport.clone());
    assert_eq!(
        hub.runtime_transport(minted.as_str())
            .expect_err("minted handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.capabilities(&minted).expect_err("minted").code,
        Refusal::UnknownRuntime
    );

    let foreign_hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
    let foreign = issued_handle(&foreign_hub, transport.clone());
    hub.register_runtime(&foreign, transport.clone());
    assert_eq!(
        hub.runtime_handle(foreign.as_str())
            .expect_err("foreign handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.runtime_transport(foreign.as_str())
            .expect_err("foreign handle")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        hub.capabilities(&foreign).expect_err("foreign handle").code,
        Refusal::UnknownRuntime
    );

    let mismatched = issued_handle(&hub, transport);
    hub.register_runtime(
        &mismatched,
        Transport::Rpc {
            protocol: "other".to_owned(),
            args: Vec::new(),
        },
    );
    assert!(hub.runtime_handle(mismatched.as_str()).is_ok());
    assert_eq!(
        hub.runtime_transport(mismatched.as_str())
            .expect_err("mismatched transport")
            .code,
        Refusal::UnknownRuntime
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        before,
        "driver must not be called for unissued, foreign, or mismatched handles"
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
    gated: bool,
    cancel_hangs: bool,
    cancel_entered: Arc<tokio::sync::Notify>,
    opened: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    started: Arc<AtomicUsize>,
    release: Arc<tokio::sync::Notify>,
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
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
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
            gated: self.gated,
            cancel_hangs: self.cancel_hangs,
            cancel_entered: Arc::clone(&self.cancel_entered),
            cancelled: Arc::clone(&self.cancelled),
            started: Arc::clone(&self.started),
            release: Arc::clone(&self.release),
        }))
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
        _sink: &dyn FrameSink,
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
        Ok(ReclaimProof {
            pgid: None,
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::Gone,
            tree_exit: TreeExit::Gone,
            abort: AbortObservation::NotRequested,
            cleanup: Cleanup::Skipped,
        })
    }
}

struct NoopSink;

impl FrameSink for NoopSink {
    fn push(&self, _frame: agents_hub::TurnFrame) -> Result<(), Refused> {
        Ok(())
    }
}

struct MatrixFixture {
    hub: AgentsHub,
    handle: RuntimeHandle,
    opened: Arc<AtomicUsize>,
    cancelled: Arc<AtomicUsize>,
    cancel_entered: Arc<tokio::sync::Notify>,
    started: Arc<AtomicUsize>,
    release: Arc<tokio::sync::Notify>,
    last: Arc<Mutex<Option<OpenedOptions>>>,
}

fn matrix_fixture(
    id: DriverId,
    declared: Capabilities,
    one_shot: bool,
    model_selection: bool,
    hang: bool,
) -> MatrixFixture {
    let profiles = if one_shot {
        vec![SessionProfile::Agentic, SessionProfile::OneShot]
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
    one_shot: bool,
    model_selection: bool,
    hang: bool,
    gated: bool,
    cancel_hangs: bool,
) -> MatrixFixture {
    let profiles = if one_shot {
        vec![SessionProfile::Agentic, SessionProfile::OneShot]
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
    let hub = AgentsHub::with_drivers(
        vec![Arc::new(MatrixDriver {
            id,
            transport: transport.clone(),
            declared,
            profiles,
            pure_reasoning_support,
            model_selection,
            hang,
            gated,
            cancel_hangs,
            cancel_entered: Arc::clone(&cancel_entered),
            opened: Arc::clone(&opened),
            cancelled: Arc::clone(&cancelled),
            started: Arc::clone(&started),
            release: Arc::clone(&release),
            last: Arc::clone(&last),
        })],
        std::env::temp_dir(),
    );
    let handle = issued_handle(&hub, transport.clone());
    hub.register_runtime(&handle, transport);
    MatrixFixture {
        hub,
        handle,
        opened,
        cancelled,
        cancel_entered,
        started,
        release,
        last,
    }
}

#[tokio::test]
async fn one_shot_refuses_before_spawn_without_support() {
    let refused = matrix_fixture(DriverId::Acp, streaming_and_cancel(), false, false, false);
    let error = refused
        .hub
        .open_session(
            &refused.handle,
            SessionOptions::new(refused.hub.cwd()).with_profile(SessionProfile::OneShot),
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
            SessionOptions::new(supported.hub.cwd()).with_profile(SessionProfile::OneShot),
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
        SessionProfile::OneShot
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
    let selection = ModelSelection {
        provider: Some("provider".to_owned()),
        model_id: "model".to_owned(),
    };
    let refused = matrix_fixture(DriverId::Acp, streaming_and_cancel(), true, false, false);
    let error = refused
        .hub
        .open_session(
            &refused.handle,
            SessionOptions {
                model: Some(selection.clone()),
                ..SessionOptions::new(refused.hub.cwd())
            },
        )
        .await
        .err()
        .expect("model override needs driver support");
    assert_eq!(error.code, Refusal::Unsupported);
    assert_eq!(refused.opened.load(Ordering::SeqCst), 0);

    let session_dir = tempfile::tempdir().expect("session cwd");
    let supported = matrix_fixture(DriverId::Codex, streaming_and_cancel(), true, true, false);
    let session = supported
        .hub
        .open_session(
            &supported.handle,
            SessionOptions {
                cwd: session_dir.path().to_path_buf(),
                timeout: Some(Duration::from_millis(250)),
                model: Some(selection.clone()),
                ..SessionOptions::new(supported.hub.cwd())
            },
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
        assert_eq!(opened.model, Some(selection));
    }
    session.close().await.expect("close");
}

fn mcp_http(name: &str) -> McpServer {
    McpServer {
        name: name.to_owned(),
        transport: McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
        },
    }
}

fn mcp_stdio(name: &str) -> McpServer {
    McpServer {
        name: name.to_owned(),
        transport: McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: vec!["--stdio".to_owned()],
            env_keys: vec!["CUSTOM_MODE".to_owned()],
        },
    }
}

fn mcp_sse(name: &str) -> McpServer {
    McpServer {
        name: name.to_owned(),
        transport: McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
        },
    }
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
    let bad_url = McpServer {
        name: "bad-url".to_owned(),
        transport: McpTransport::Http {
            url: "ftp://fixture.invalid/mcp".to_owned(),
        },
    };
    let bad_env_key = McpServer {
        name: "bad-env-key".to_owned(),
        transport: McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: Vec::new(),
            env_keys: vec!["AWS_ACCESS_KEY_ID".to_owned()],
        },
    };
    for (label, servers) in [
        ("too many", too_many),
        ("duplicate", duplicate),
        ("bad url", vec![bad_url]),
        ("credential env key", vec![bad_env_key]),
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
            !error.message.contains("AWS_ACCESS_KEY_ID"),
            "{label} leaked the env key: {}",
            error.message
        );
        assert_eq!(fixture.opened.load(Ordering::SeqCst), 0, "{label}");
    }
}

#[tokio::test]
async fn non_agentic_profile_refuses_resume_and_mcp_as_invalid_input() {
    let pure = pure_reasoning_fixture(DriverId::OmpRpc, streaming_and_cancel());
    let one_shot = matrix_fixture(DriverId::Acp, streaming_and_cancel(), true, false, false);
    for (label, fixture, profile) in [
        ("pure_reasoning", &pure, SessionProfile::PureReasoning),
        ("one_shot", &one_shot, SessionProfile::OneShot),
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
    let handle = issued_handle(&hub, transport.clone());
    hub.register_runtime(&handle, transport);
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
    let fixture = matrix_fixture(DriverId::Acp, streaming_and_cancel(), true, true, false);
    let selection = ModelSelection {
        provider: None,
        model_id: "model".to_owned(),
    };
    for options in [
        SessionOptions {
            profile: SessionProfile::PureReasoning,
            permission_mode: PermissionMode::AllowAll,
            ..SessionOptions::new(fixture.hub.cwd())
        },
        SessionOptions {
            profile: SessionProfile::OneShot,
            model: Some(selection.clone()),
            ..SessionOptions::new(fixture.hub.cwd())
        },
        SessionOptions {
            timeout: Some(Duration::ZERO),
            ..SessionOptions::new(fixture.hub.cwd())
        },
        SessionOptions {
            timeout: Some(Duration::from_millis(3_600_001)),
            ..SessionOptions::new(fixture.hub.cwd())
        },
    ] {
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
            SessionOptions {
                timeout: Some(Duration::from_millis(20)),
                ..SessionOptions::new(fixture.hub.cwd())
            },
        )
        .await
        .expect("open bounded session");
    let started = std::time::Instant::now();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            &NoopSink,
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
            SessionOptions {
                timeout: Some(Duration::from_millis(20)),
                ..SessionOptions::new(fixture.hub.cwd())
            },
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
            &NoopSink,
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
async fn queued_turn_deadline_does_not_cancel_owner_turn() {
    let fixture = matrix_fixture_with_gate(
        DriverId::Codex,
        streaming_and_cancel(),
        true,
        true,
        false,
        true,
        false,
    );
    let session = Arc::new(
        fixture
            .hub
            .open_session(&fixture.handle, SessionOptions::new(fixture.hub.cwd()))
            .await
            .expect("open session"),
    );
    let first_session = Arc::clone(&session);
    let first = tokio::spawn(async move {
        first_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "first".to_owned(),
                },
                &NoopSink,
            )
            .await
    });
    for _ in 0..1000 {
        if fixture.started.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(fixture.started.load(Ordering::SeqCst), 1);
    let started = std::time::Instant::now();
    let error = session
        .turn(
            TurnRequest::OneShot(OneShotTask {
                prompt: "second".to_owned(),
                output_schema: serde_json::json!({"type": "object"}),
                deadline: Duration::from_millis(30),
            }),
            &NoopSink,
        )
        .await
        .expect_err("queued turn deadline must time out");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(fixture.cancelled.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.started.load(Ordering::SeqCst), 1);
    fixture.release.notify_one();
    let outcome = first.await.expect("join").expect("first turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close");
}

#[tokio::test]
async fn waiter_resumed_after_deadline_and_admission_returns_timeout_without_start() {
    let fixture = matrix_fixture_with_gate(
        DriverId::Codex,
        streaming_and_cancel(),
        true,
        true,
        false,
        true,
        false,
    );
    let session = Arc::new(
        fixture
            .hub
            .open_session(&fixture.handle, SessionOptions::new(fixture.hub.cwd()))
            .await
            .expect("open session"),
    );
    let first_session = Arc::clone(&session);
    let first = tokio::spawn(async move {
        first_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "first".to_owned(),
                },
                &NoopSink,
            )
            .await
    });
    for _ in 0..1000 {
        if fixture.started.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(fixture.started.load(Ordering::SeqCst), 1);
    let mut second = std::pin::pin!(session.turn(
        TurnRequest::OneShot(OneShotTask {
            prompt: "second".to_owned(),
            output_schema: serde_json::json!({"type": "object"}),
            deadline: Duration::from_millis(30),
        }),
        &NoopSink,
    ));
    std::future::poll_fn(|cx| {
        let _ = Future::poll(second.as_mut(), cx);
        std::task::Poll::Ready(())
    })
    .await;
    fixture.release.notify_one();
    let first_outcome = first.await.expect("join").expect("first turn");
    assert_eq!(first_outcome.stop, StopReason::EndTurn);
    tokio::time::sleep(Duration::from_millis(60)).await;
    let error = second
        .await
        .expect_err("expired waiter must not start the driver");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(fixture.started.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.cancelled.load(Ordering::SeqCst), 0);
    session.close().await.expect("close");
}

#[tokio::test]
async fn one_shot_deadline_bounds_turn_without_session_timeout() {
    let fixture = matrix_fixture(DriverId::Codex, streaming_and_cancel(), true, true, true);
    let session = fixture
        .hub
        .open_session(
            &fixture.handle,
            SessionOptions::new(fixture.hub.cwd()).with_profile(SessionProfile::OneShot),
        )
        .await
        .expect("open one-shot session");
    let error = session
        .turn(
            TurnRequest::OneShot(OneShotTask {
                prompt: "hang".to_owned(),
                output_schema: serde_json::json!({"type": "object"}),
                deadline: Duration::from_millis(20),
            }),
            &NoopSink,
        )
        .await
        .expect_err("one-shot deadline must bound the turn");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(fixture.cancelled.load(Ordering::SeqCst), 1);
    session.close().await.expect("close");
}

#[test]
fn every_builtin_driver_declared_projects_support() {
    let hub = AgentsHub::new();
    let cases = [
        (
            Transport::Acp { args: Vec::new() },
            DriverId::Acp,
            cfg!(feature = "acp"),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Claude,
                args: Vec::new(),
            },
            DriverId::Claude,
            cfg!(feature = "claude"),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Codex,
                args: Vec::new(),
            },
            DriverId::Codex,
            cfg!(feature = "codex"),
        ),
        (
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: Vec::new(),
            },
            DriverId::Dsh,
            cfg!(feature = "dsh"),
        ),
        (
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::OmpRpc,
            cfg!(feature = "omp-rpc"),
        ),
        (
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
            DriverId::PiRpc,
            cfg!(feature = "pi-rpc"),
        ),
    ];
    for (transport, expected, enabled) in cases {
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
                assert_eq!(error.code, Refusal::Unsupported);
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
