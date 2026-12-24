use std::sync::Arc;

use agents_hub::manifest::Entry;
use agents_hub::{
    Adaptation, AdaptationReason, AdaptationStatus, Attestation, Capabilities,
    CatalogReason as CoreCatalogReason, CatalogSource, CatalogTier as CoreCatalogTier, Driver,
    DriverId, FrameSink, ModelCatalog, ModelInfo, ProfileBinding, ProviderInfo,
    ProviderKind as CoreProviderKind, ReclaimProof, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, Session as DriverSession, SessionHandle, SessionOptions, SessionProfile,
    Transport, TurnOutcome, TurnRequest, VerifiedRuntime,
};
use agents_hub_nshm::{
    AdaptationView, AgentsHub, CatalogReason, CatalogTier, ContractView, ExtraRuntime,
    ModelCatalogView, ModelView, ProviderKind, ProviderView, Session, SessionProfileView,
};
use async_trait::async_trait;
use nsh_core::element::Instance;
use nsh_core::element::description::SetDescription;

fn declarations() -> SetDescription {
    SetDescription::of(&agents_hub_nshm::registry()).expect("agents-hub registry")
}

fn interface_fields<'a>(dts: &'a str, interface: &str) -> &'a str {
    let header = format!("export interface {interface} {{");
    let (_, body) = dts
        .split_once(&header)
        .unwrap_or_else(|| panic!("missing interface {interface}:\n{dts}"));
    let (fields, _) = body
        .split_once("\n}")
        .unwrap_or_else(|| panic!("unterminated interface {interface}:\n{dts}"));
    fields
}

fn assert_fields(dts: &str, interface: &str, expected: &[&str]) {
    let block = interface_fields(dts, interface);
    for field in expected {
        assert!(
            block.contains(field),
            "missing {interface} field {field}:\n{block}"
        );
    }
}

#[test]
fn nshm_declarations_export_discovery_surface() {
    let set = declarations();
    assert!(
        set.undocumented.is_empty(),
        "undocumented: {:?}",
        set.undocumented
    );
    let dts = set.declarations;
    for declaration in [
        "export type ProviderKind = \"real\" | \"host_managed\";",
        "export type CatalogTier = \"catalog\" | \"default_only\" | \"session_advertised\" | \"unavailable\";",
        "export type CatalogReason = \"no_recipe\" | \"driver_not_registered\" | \"source_unsupported\" | \"runtime_unverified\" | \"protocol_has_no_listing\";",
    ] {
        assert!(
            dts.contains(declaration),
            "missing declaration {declaration}:\n{dts}"
        );
    }
    assert_fields(
        &dts,
        "ProviderView",
        &[
            "kind: ProviderKind;",
            "displayName?: string | null;",
            "providerType?: string | null;",
            "baseUrl?: string | null;",
            "isDefault: boolean;",
            "canEdit: boolean;",
        ],
    );
    assert_fields(
        &dts,
        "ModelView",
        &[
            "displayName?: string | null;",
            "description?: string | null;",
            "isDefault: boolean;",
            "contextWindow?: number | null;",
            "maxOutputTokens?: number | null;",
            "capabilities: (string)[];",
            "inputModalities: (string)[];",
            "reasoningEfforts: (string)[];",
            "defaultReasoningEffort?: string | null;",
            "serviceTiers: (string)[];",
            "upgrade?: string | null;",
        ],
    );
    assert_fields(
        &dts,
        "ModelCatalogView",
        &[
            "harnessId: string;",
            "defaultProvider?: string | null;",
            "defaultModel?: string | null;",
            "droppedCount: number;",
        ],
    );
    assert_fields(
        &dts,
        "AdaptationView",
        &[
            "catalogTier: CatalogTier;",
            "catalogReason?: CatalogReason | null;",
        ],
    );
    for signature in [
        "advertisedModels(): Promise<(ModelView)[]>",
        "currentModel(): Promise<ModelView | null>",
    ] {
        assert!(
            dts.contains(signature),
            "missing Session signature {signature}:\n{dts}"
        );
    }
}

fn rich_model(id: &str) -> ModelInfo {
    ModelInfo::new(
        id.to_owned(),
        Some("openai-completions".to_owned()),
        Some("https://api.example/v1".to_owned()),
    )
    .with_display_name(Some("Acme Chat".to_owned()))
    .with_description(Some("General chat model".to_owned()))
    .with_is_default(true)
    .with_context_window(Some(128_000))
    .with_max_output_tokens(Some(16_384))
    .with_capabilities(vec!["chat".to_owned(), "reasoning".to_owned()])
    .with_input_modalities(vec!["text".to_owned(), "image".to_owned()])
    .with_reasoning_efforts(vec!["low".to_owned(), "high".to_owned()])
    .with_default_reasoning_effort(Some("medium".to_owned()))
    .with_service_tiers(vec!["priority".to_owned()])
    .with_upgrade(Some("acme-chat-next".to_owned()))
}

#[test]
fn catalog_views_mirror_rich_fields_and_provider_kinds() {
    let catalog = ModelCatalog::customizable(
        CatalogSource::OmpRpcAvailableModels,
        vec![
            ProviderInfo::new("acme".to_owned(), vec![rich_model("acme-chat")])
                .with_display_name(Some("Acme Gateway".to_owned()))
                .with_provider_type(Some("openai".to_owned()))
                .with_base_url(Some("https://api.example/v1".to_owned()))
                .with_is_default(true)
                .with_can_edit(true),
        ],
    )
    .with_harness_id("acme-harness")
    .with_default_provider(Some("acme".to_owned()))
    .with_default_model(Some("acme-chat".to_owned()));

    let view: ModelCatalogView = catalog.into();
    assert_eq!(view.harness_id, "acme-harness");
    assert_eq!(view.default_provider.as_deref(), Some("acme"));
    assert_eq!(view.default_model.as_deref(), Some("acme-chat"));
    assert_eq!(view.dropped_count, 0);
    assert_eq!(view.providers.len(), 1);
    let provider = &view.providers[0];
    assert_eq!(provider.id, "acme");
    assert_eq!(provider.kind, ProviderKind::Real);
    assert_eq!(provider.display_name.as_deref(), Some("Acme Gateway"));
    assert_eq!(provider.provider_type.as_deref(), Some("openai"));
    assert_eq!(provider.base_url.as_deref(), Some("https://api.example/v1"));
    assert!(provider.is_default);
    assert!(provider.can_edit);
    let model = &provider.models[0];
    assert_eq!(model.model_id, "acme-chat");
    assert_eq!(model.api.as_deref(), Some("openai-completions"));
    assert_eq!(model.base_url.as_deref(), Some("https://api.example/v1"));
    assert_eq!(model.display_name.as_deref(), Some("Acme Chat"));
    assert_eq!(model.description.as_deref(), Some("General chat model"));
    assert!(model.is_default);
    assert_eq!(model.context_window, Some(128_000));
    assert_eq!(model.max_output_tokens, Some(16_384));
    assert_eq!(model.capabilities, ["chat", "reasoning"]);
    assert_eq!(model.input_modalities, ["text", "image"]);
    assert_eq!(model.reasoning_efforts, ["low", "high"]);
    assert_eq!(model.default_reasoning_effort.as_deref(), Some("medium"));
    assert_eq!(model.service_tiers, ["priority"]);
    assert_eq!(model.upgrade.as_deref(), Some("acme-chat-next"));

    let host_view = ProviderView::from(ProviderInfo::host_managed(vec![ModelInfo::new(
        "flat-model".to_owned(),
        None,
        None,
    )]));
    assert_eq!(host_view.kind, ProviderKind::HostManaged);
    assert!(!host_view.is_default);
    assert!(!host_view.can_edit);
    assert_eq!(
        host_view.models[0],
        ModelView::new("flat-model".to_owned(), None, None)
    );
}

#[test]
fn catalog_view_reports_dropped_models_and_preserves_cleared_optional_fields() {
    let catalog = ModelCatalog::customizable(
        CatalogSource::OmpRpcAvailableModels,
        vec![ProviderInfo::new(
            "acme".to_owned(),
            vec![
                ModelInfo::new(
                    "valid-model".to_owned(),
                    Some("bad api label".to_owned()),
                    Some("not-a-url".to_owned()),
                ),
                ModelInfo::new("/Users/alice/private-model".to_owned(), None, None),
            ],
        )],
    );
    let view: ModelCatalogView = catalog.into();
    assert_eq!(view.providers.len(), 1);
    assert_eq!(view.providers[0].models.len(), 1);
    assert_eq!(view.providers[0].models[0].model_id, "valid-model");
    assert_eq!(view.providers[0].models[0].api, None);
    assert_eq!(view.providers[0].models[0].base_url, None);
    assert_eq!(view.dropped_count, 1);
}

#[test]
fn adaptation_view_mirrors_tier_and_reason() {
    for (tier, reason) in [
        (CoreCatalogTier::Catalog, None),
        (CoreCatalogTier::DefaultOnly, None),
        (
            CoreCatalogTier::SessionAdvertised,
            Some(CoreCatalogReason::NoRecipe),
        ),
        (
            CoreCatalogTier::Unavailable,
            Some(CoreCatalogReason::RuntimeUnverified),
        ),
    ] {
        let adaptation = Adaptation::new(
            "acme".to_owned(),
            AdaptationStatus::Ready,
            AdaptationReason::None,
            vec![SessionProfile::Agentic],
            Vec::new(),
            false,
            None,
        )
        .with_catalog_tier(tier, reason);
        let view = AdaptationView::from(adaptation);
        assert_eq!(view.catalog_tier, CatalogTier::from(tier));
        assert_eq!(view.catalog_reason, reason.map(CatalogReason::from));
    }
    for kind in CoreProviderKind::ALL {
        let view = ProviderView::from(
            ProviderInfo::new(
                "acme".to_owned(),
                vec![ModelInfo::new("model".to_owned(), None, None)],
            )
            .with_kind(*kind),
        );
        assert_eq!(view.kind, ProviderKind::from(*kind));
    }
}

struct ModelSession;

#[async_trait]
impl DriverSession for ModelSession {
    fn id(&self) -> SessionHandle {
        SessionHandle::mint()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        Ok(vec![rich_model("advertised-model")])
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        Ok(Some(ModelInfo::new(
            "current-model".to_owned(),
            Some("openai-completions".to_owned()),
            Some("https://api.example/v1".to_owned()),
        )))
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn turn(
        &self,
        _request: TurnRequest,
        _sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn cancel(&self) -> Result<(), Refused> {
        Ok(())
    }

    async fn close(&self) -> Result<ReclaimProof, Refused> {
        Err(Refusal::Unsupported.into())
    }
}

struct ModelDriver;

#[async_trait]
impl Driver for ModelDriver {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Rpc {
            protocol: "agents-hub-discovery-contract".to_owned(),
            args: Vec::new(),
        }
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            ..Capabilities::default()
        }
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        vec![SessionProfile::Agentic]
    }

    fn advertises_session_models(&self) -> bool {
        true
    }

    async fn probe(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Result<agents_hub::ProbeReport, Refused> {
        Err(Refusal::Unsupported.into())
    }

    async fn open(
        &self,
        _runtime: &RuntimeHandle,
        _registry: &RuntimeRegistry,
        _options: SessionOptions,
    ) -> Result<Box<dyn DriverSession>, Refused> {
        Ok(Box::new(ModelSession))
    }
}

#[cfg(unix)]
fn fixture_runtime(dir: &std::path::Path) -> (Entry, VerifiedRuntime) {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join("runtime.sh");
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("write fixture script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fixture script");
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        ModelDriver.transport(),
    )];
    let entry = Entry::new(
        "fixture-discovery".to_owned(),
        None,
        None,
        Vec::new(),
        bindings.clone(),
        None,
        None,
    );
    let runtime = VerifiedRuntime::verify("fixture-discovery".to_owned(), bindings, None, &script)
        .expect("verify fixture runtime");
    (entry, runtime)
}

#[cfg(unix)]
#[tokio::test]
async fn session_exposes_advertised_and_current_models() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (entry, runtime) = fixture_runtime(dir.path());
    let hub = AgentsHub::with_extra_runtimes(
        vec![Arc::new(ModelDriver) as Arc<dyn Driver>],
        dir.path(),
        vec![
            ExtraRuntime::new(entry, runtime)
                .with_catalog_source(Some("fixture_catalog".to_owned())),
        ],
    );
    let instance = Instance::new(hub);
    let discovery = AgentsHub::discover(instance.clone())
        .await
        .expect("discover fixture runtime");
    let runtime = discovery
        .runtimes
        .iter()
        .find(|runtime| runtime.entry == "fixture-discovery")
        .cloned()
        .expect("fixture runtime view");
    let adaptation = discovery
        .adaptations
        .iter()
        .find(|adaptation| adaptation.entry == "fixture-discovery")
        .expect("fixture adaptation");
    assert!(adaptation.catalog_available);
    assert_eq!(
        adaptation.catalog_source.as_deref(),
        Some("fixture_catalog")
    );
    assert_eq!(adaptation.catalog_tier, CatalogTier::Catalog);
    assert_eq!(adaptation.catalog_reason, None);

    let session = Instance::new(
        AgentsHub::open_session(
            instance,
            runtime,
            ContractView::new(SessionProfileView::Agentic),
        )
        .await
        .expect("open fixture session"),
    );
    let advertised = Session::advertised_models(session.clone())
        .await
        .expect("advertised models");
    assert_eq!(advertised.len(), 1);
    assert_eq!(advertised[0].model_id, "advertised-model");
    assert_eq!(advertised[0].display_name.as_deref(), Some("Acme Chat"));
    assert_eq!(advertised[0].context_window, Some(128_000));
    assert_eq!(advertised[0].capabilities, ["chat", "reasoning"]);
    let current = Session::current_model(session.clone())
        .await
        .expect("current model")
        .expect("current model present");
    assert_eq!(current.model_id, "current-model");
    assert_eq!(current.api.as_deref(), Some("openai-completions"));
    session.dispose();
    assert!(Session::advertised_models(session.clone()).await.is_err());
    assert!(Session::current_model(session).await.is_err());
}
