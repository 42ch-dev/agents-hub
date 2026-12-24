#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use agents_hub::{
    AcpDriver, AgentsHub, CatalogBinding, CatalogSource, Driver, DshDriver, ProfileBinding,
    Refusal, RuntimeRegistry, Sdk, SessionProfile, Transport, VerifiedRuntime,
};

fn write_executable(path: &std::path::Path, script: &str) {
    fs::write(path, script).expect("wrapper script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("permissions");
}

#[tokio::test]
async fn list_models_refuses_unsupported_without_spawning_or_sending_rpcs() {
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("spawned");
    let wrapper = root.path().join("spawn-recorder");
    let script = format!(
        "#!/bin/sh\nprintf spawned > '{}'\nexec '{}'\n",
        marker.display(),
        env!("CARGO_BIN_EXE_acp-peer-fixture")
    );
    write_executable(&wrapper, &script);

    let bindings = || {
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )]
    };
    let registry = RuntimeRegistry::new();
    let verified = VerifiedRuntime::verify("acp-catalog".to_owned(), bindings(), None, &wrapper)
        .expect("verify wrapper");
    let runtime = registry.issue(verified);

    let refused = AcpDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("runtime without a catalog binding has no headless model catalog");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !marker.exists(),
        "list_models must not spawn the peer or send initialize/session-new/prompt RPCs"
    );

    let registry = RuntimeRegistry::new();
    let verified = VerifiedRuntime::verify(
        "acp-catalog".to_owned(),
        bindings(),
        Some(CatalogBinding::new(
            "agentic".to_owned(),
            CatalogSource::CodexModelList,
        )),
        &wrapper,
    )
    .expect("verify wrapper with unsupported catalog recipe");
    let runtime = registry.issue(verified);
    let refused = AcpDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("ACP does not dispatch undeclared catalog recipes");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !marker.exists(),
        "unsupported catalog recipe must not spawn the peer"
    );
}

#[tokio::test]
async fn dsh_unsupported_catalog_refuses_without_spawning() {
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("spawned");
    let wrapper = root.path().join("dsh-spawn-recorder");
    let script = format!(
        "#!/bin/sh\nprintf spawned > '{}'\nexit 0\n",
        marker.display()
    );
    write_executable(&wrapper, &script);

    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        },
    )];
    let catalog = Some(CatalogBinding::new(
        "agentic".to_owned(),
        CatalogSource::CodexModelList,
    ));
    let verified = VerifiedRuntime::verify("dsh".to_owned(), bindings, catalog, &wrapper)
        .expect("verify wrapper");
    let hub = AgentsHub::with_drivers(vec![std::sync::Arc::new(DshDriver::default())], root.path());
    let runtime = hub.registry().issue(verified);

    let refused = hub
        .list_models(&runtime)
        .await
        .expect_err("dsh does not dispatch unsupported catalog recipes");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !marker.exists(),
        "unsupported dsh catalog recipe must not spawn dsh --dump-config"
    );
    assert!(DshDriver::new().supports_catalog(CatalogSource::DshDumpConfig));
    assert!(!DshDriver::new().supports_catalog(CatalogSource::CodexModelList));
}

#[tokio::test]
async fn dsh_unbound_catalog_refuses_without_spawning() {
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("spawned");
    let wrapper = root.path().join("dsh-spawn-recorder");
    let script = format!(
        "#!/bin/sh\nprintf spawned > '{}'\nexit 0\n",
        marker.display()
    );
    write_executable(&wrapper, &script);

    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        },
    )];
    let verified = VerifiedRuntime::verify("dsh".to_owned(), bindings, None, &wrapper)
        .expect("verify wrapper");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(verified);

    let refused = DshDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("unbound dsh runtime has no catalog binding");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !marker.exists(),
        "unbound dsh list_models must not spawn dsh --dump-config"
    );
}
