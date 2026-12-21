#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use agents_hub::{
    AcpDriver, CatalogBinding, CatalogSource, Driver, DshDriver, ProfileBinding, Refusal,
    RuntimeRegistry, Sdk, SessionProfile, Transport, VerifiedRuntime,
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
        vec![ProfileBinding {
            id: "agentic".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: Transport::Acp { args: Vec::new() },
        }]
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
        Some(CatalogBinding {
            binding: "agentic".to_owned(),
            source: CatalogSource::CodexModelList,
        }),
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
async fn dsh_catalog_refuses_without_spawning() {
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("spawned");
    let wrapper = root.path().join("dsh-spawn-recorder");
    let script = format!(
        "#!/bin/sh\nprintf spawned > '{}'\nexit 0\n",
        marker.display()
    );
    write_executable(&wrapper, &script);

    let registry = RuntimeRegistry::new();
    let bindings = vec![ProfileBinding {
        id: "agentic".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: vec!["--profile".to_owned(), "sdk".to_owned()],
        },
    }];
    let catalog = Some(CatalogBinding {
        binding: "agentic".to_owned(),
        source: CatalogSource::DshDriverProfile,
    });
    let verified = VerifiedRuntime::verify("dsh".to_owned(), bindings, catalog, &wrapper)
        .expect("verify wrapper");
    let runtime = registry.issue(verified);

    let refused = DshDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("official dsh profile has no headless catalog");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !marker.exists(),
        "dsh official list_models must not spawn dsh --dump-config"
    );
    assert!(!DshDriver::new().supports_catalog(CatalogSource::DshDriverProfile));
}
