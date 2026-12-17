use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agents_hub::{
    AgentsHub, Capabilities, DenyAll, Driver, DriverId, ModelCatalog, ProbeReport, Refusal,
    Refused, RuntimeHandle, RuntimeRegistry, Sdk, Session, SessionOptions, Transport,
    same_transport,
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
        hub.open_session(
            &handle,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd: hub.cwd().to_path_buf(),
            },
        )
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
    let options = SessionOptions {
        policy: DenyAll::policy(),
        cwd: hub.cwd().to_path_buf(),
    };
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
