#![cfg(unix)]

use agents_hub::discovery::Discovery;
use agents_hub::manifest::Entry;
use agents_hub::{
    AgentsHub, CatalogReason, CatalogSource, CatalogTier, Discovered, Refusal, RuntimeHandle,
    VerifiedRuntime, classify,
};

fn builtin_entries() -> agents_hub::manifest::Manifest {
    Discovery::builtin_manifest().expect("built-in manifest")
}

fn entry<'a>(manifest: &'a agents_hub::manifest::Manifest, id: &str) -> &'a Entry {
    manifest
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .unwrap_or_else(|| panic!("missing host {id}"))
}

#[test]
fn builtin_pi_and_dsh_catalogs_classify_by_declared_source_tier() {
    let manifest = builtin_entries();
    let verified = Discovered::Verified(RuntimeHandle::mint());
    let hub = AgentsHub::new();

    let dsh = classify(entry(&manifest, "dsh"), &verified, &hub);
    assert_eq!(dsh.catalog_tier, CatalogTier::DefaultOnly);
    assert_eq!(dsh.catalog_reason, None);
    assert!(!dsh.catalog_available);
    assert_eq!(dsh.catalog_source, Some(CatalogSource::DshDumpConfig));

    let pi = classify(entry(&manifest, "pi"), &verified, &hub);
    assert_eq!(pi.catalog_tier, CatalogTier::Catalog);
    assert_eq!(pi.catalog_reason, None);
    assert!(pi.catalog_available);
    assert_eq!(pi.catalog_source, Some(CatalogSource::PiRpcAvailableModels));

    let driverless = classify(
        entry(&manifest, "pi"),
        &verified,
        &AgentsHub::with_drivers(Vec::new(), std::env::temp_dir()),
    );
    assert_eq!(driverless.catalog_tier, CatalogTier::Catalog);
    assert_eq!(
        driverless.catalog_source,
        Some(CatalogSource::PiRpcAvailableModels)
    );
}

#[tokio::test]
async fn builtin_acp_host_without_catalog_reports_session_advertised_refusal() {
    let manifest = builtin_entries();
    let hermes = entry(&manifest, "hermes");
    let hub = AgentsHub::new();
    let verified = Discovered::Verified(RuntimeHandle::mint());
    let adaptation = classify(hermes, &verified, &hub);
    assert_eq!(adaptation.catalog_tier, CatalogTier::SessionAdvertised);
    assert_eq!(adaptation.catalog_reason, Some(CatalogReason::NoRecipe));
    assert!(!adaptation.catalog_available);

    let verified = VerifiedRuntime::verify(
        hermes.id.clone(),
        hermes.bindings.clone(),
        hermes.catalog.clone(),
        &std::env::current_exe().expect("current test executable"),
    )
    .expect("verified hermes runtime");
    let runtime = hub.registry().issue(verified);
    let refused = hub
        .list_models(&runtime)
        .await
        .expect_err("host without a catalog binding refuses");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert_eq!(
        refused.message,
        "model catalog is session_advertised (no_recipe)"
    );
}
