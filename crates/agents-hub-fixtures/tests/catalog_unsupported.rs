#![cfg(unix)]

mod common;

use common::write_executable;

use agents_hub::{
    AcpDriver, AgentsHub, CatalogBinding, CatalogSource, Driver, DshDriver, ProfileBinding,
    Refusal, RuntimeRegistry, Sdk, SessionProfile, Transport, VerifiedRuntime,
};

#[tokio::test]
async fn unsupported_and_unbound_catalogs_refuse_without_spawning() {
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("spawned");
    let acp_wrapper = root.path().join("spawn-recorder");
    write_executable(
        &acp_wrapper,
        &format!(
            "#!/bin/sh\nprintf spawned > '{}'\nexec '{}'\n",
            marker.display(),
            env!("CARGO_BIN_EXE_acp-peer-fixture")
        ),
    );
    let dsh_wrapper = root.path().join("dsh-spawn-recorder");
    write_executable(
        &dsh_wrapper,
        &format!(
            "#!/bin/sh\nprintf spawned > '{}'\nexit 0\n",
            marker.display()
        ),
    );

    let acp_transport = Transport::Acp { args: Vec::new() };
    let dsh_transport = Transport::NativeSdk {
        sdk: Sdk::Dsh,
        args: Vec::new(),
    };
    let unsupported_recipe = Some(CatalogBinding::new(
        "agentic".to_owned(),
        CatalogSource::CodexModelList,
    ));

    for (entry_id, transport, catalog, wrapper, via_hub) in [
        ("acp-catalog", &acp_transport, None, &acp_wrapper, false),
        (
            "acp-catalog",
            &acp_transport,
            unsupported_recipe.clone(),
            &acp_wrapper,
            false,
        ),
        (
            "dsh",
            &dsh_transport,
            unsupported_recipe,
            &dsh_wrapper,
            true,
        ),
        ("dsh", &dsh_transport, None, &dsh_wrapper, false),
    ] {
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport.clone(),
        )];
        let verified = VerifiedRuntime::verify(entry_id.to_owned(), bindings, catalog, wrapper)
            .expect("verify wrapper");
        let refused = if via_hub {
            let hub = AgentsHub::with_drivers(
                vec![std::sync::Arc::new(DshDriver::default())],
                root.path(),
            );
            let runtime = hub.registry().issue(verified);
            hub.list_models(&runtime).await
        } else if entry_id == "dsh" {
            let registry = RuntimeRegistry::new();
            let runtime = registry.issue(verified);
            DshDriver::new().list_models(&runtime, &registry).await
        } else {
            let registry = RuntimeRegistry::new();
            let runtime = registry.issue(verified);
            AcpDriver::new().list_models(&runtime, &registry).await
        }
        .expect_err("unsupported or unbound catalog must refuse");
        assert_eq!(refused.code, Refusal::Unsupported);
        assert!(
            !marker.exists(),
            "{entry_id} refused catalog must not spawn"
        );
    }

    assert!(DshDriver::new().supports_catalog(CatalogSource::DshDumpConfig));
    assert!(!DshDriver::new().supports_catalog(CatalogSource::CodexModelList));
}
