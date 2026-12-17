#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use agents_hub_acp::AcpDriver;
use agents_hub_core::{Driver, Refusal, RuntimeRegistry, Transport, VerifiedRuntime};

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
    fs::write(&wrapper, script).expect("wrapper script");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("permissions");

    let registry = RuntimeRegistry::new();
    let verified = VerifiedRuntime::verify(
        "acp-catalog".to_owned(),
        Transport::Acp { args: Vec::new() },
        &wrapper,
        Vec::new(),
    )
    .expect("verify wrapper");
    let runtime = registry.issue(verified);

    let refused = AcpDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("ACP 5.9 stable has no headless model catalog");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(
        !marker.exists(),
        "list_models must not spawn the peer or send initialize/session-new/prompt RPCs"
    );
}
