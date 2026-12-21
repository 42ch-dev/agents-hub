use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents_hub::{
    Capabilities, CapabilitySupportSet, CatalogSource, Destination, Driver, DriverId, ModelCatalog,
    ProbeReport, PureReasoningSupport, Refused, RuntimeHandle, RuntimeRegistry, Session,
    SessionOptions, SessionProfile, StructuredShotSupport, Transport, TurnRequest,
};
use async_trait::async_trait;

use crate::launcher::{GuardedSession, refused, shell_quote, wrapper_registry, write_wrapper};

/// Explicit provider selection for a loopback-only omp RPC session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpRpcLoopbackConfig {
    pub provider: String,
    pub model_id: String,
    pub api: String,
    pub base_url: String,
}

impl OmpRpcLoopbackConfig {
    fn destination(&self) -> Destination {
        Destination {
            provider: self.provider.clone(),
            model_id: self.model_id.clone(),
            api: self.api.clone(),
            base_url: self.base_url.clone(),
        }
    }
}

/// Development driver whose catalog read isolates `HOME` to a fixture directory.
#[derive(Debug, Clone)]
pub struct OmpRpcCatalogDriver {
    catalog_home: PathBuf,
    driver: agents_hub::OmpRpcDriver,
}

impl OmpRpcCatalogDriver {
    #[must_use]
    pub fn new(catalog_home: impl Into<PathBuf>) -> Self {
        Self {
            catalog_home: catalog_home.into(),
            driver: agents_hub::OmpRpcDriver::new(),
        }
    }

    #[must_use]
    pub fn with_catalog_timeout(mut self, catalog: Duration) -> Self {
        self.driver = self.driver.with_catalog_timeout(catalog);
        self
    }
}

/// Development driver that isolates a loopback session and writes its profile.
#[derive(Debug, Clone)]
pub struct OmpRpcLoopbackDriver {
    config: OmpRpcLoopbackConfig,
    driver: agents_hub::OmpRpcDriver,
}

impl OmpRpcLoopbackDriver {
    #[must_use]
    pub fn new(config: OmpRpcLoopbackConfig) -> Self {
        Self {
            config,
            driver: agents_hub::OmpRpcDriver::new(),
        }
    }

    #[must_use]
    pub fn with_catalog_timeout(mut self, catalog: Duration) -> Self {
        self.driver = self.driver.with_catalog_timeout(catalog);
        self
    }
}

fn render_models(consent: &Destination) -> String {
    let quoted = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
    [
        "providers:".to_owned(),
        format!("  {}:", quoted(&consent.provider)),
        format!("    baseUrl: {}", quoted(&consent.base_url)),
        format!("    api: {}", quoted(&consent.api)),
        "    auth: none".to_owned(),
        "    serverSideFallback: false".to_owned(),
        "    models:".to_owned(),
        format!("      - id: {}", quoted(&consent.model_id)),
        format!("        name: {}", quoted(&consent.model_id)),
        format!("        api: {}", quoted(&consent.api)),
        "        reasoning: false".to_owned(),
        "        input: [text]".to_owned(),
        "        contextWindow: 8192".to_owned(),
        "        maxTokens: 256".to_owned(),
        "        cost:".to_owned(),
        "          input: 0".to_owned(),
        "          output: 0".to_owned(),
        "          cacheRead: 0".to_owned(),
        "          cacheWrite: 0".to_owned(),
        String::new(),
    ]
    .join("\n")
}

fn render_loopback_overlay(consent: &Destination) -> String {
    let quoted = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
    let pinned = format!("{}/{}", consent.provider, consent.model_id);
    [
        "enabledModels:".to_owned(),
        format!("  - {}", quoted(&pinned)),
        "retry:".to_owned(),
        "  modelFallback: false".to_owned(),
        "  fallbackOn: any".to_owned(),
        "providers:".to_owned(),
        format!("  {}:", quoted(&consent.provider)),
        "    serverSideFallback: false".to_owned(),
        format!("    api: {}", quoted(&consent.api)),
        format!("    baseUrl: {}", quoted(&consent.base_url)),
        format!("    model: {}", quoted(&consent.model_id)),
        "advisor:".to_owned(),
        "  enabled: false".to_owned(),
        "magicKeywords:".to_owned(),
        "  enabled: false".to_owned(),
        "models:".to_owned(),
        "  offline: true".to_owned(),
        "  noJudge: true".to_owned(),
        "  noSpotlight: true".to_owned(),
        "update:".to_owned(),
        "  auto: false".to_owned(),
        "telemetry:".to_owned(),
        "  otlpExportEnabled: false".to_owned(),
        String::new(),
    ]
    .join("\n")
}

fn write_sidecar(dir: &Path, consent: &Destination) -> Result<(), Refused> {
    fs::create_dir_all(dir).map_err(|_| refused("omp RPC sidecar directory cannot be created"))?;
    fs::write(dir.join("models.yml"), render_models(consent))
        .map_err(|_| refused("omp RPC models sidecar cannot be written"))?;
    fs::write(dir.join("overlay.yml"), render_loopback_overlay(consent))
        .map_err(|_| refused("omp RPC overlay sidecar cannot be written"))?;
    Ok(())
}

fn session_commands(sidecar: &Path) -> String {
    let models = shell_quote(&sidecar.join("models.yml").to_string_lossy());
    let overlay = shell_quote(&sidecar.join("overlay.yml").to_string_lossy());
    format!(
        "  mkdir -p \"$cwd/.omp/agent\"\n  cp {models} \"$cwd/.omp/agent/models.yml\"\n  cp {overlay} \"$cwd/overlay.yml\"\n"
    )
}

fn catalog_script(real: &Path, catalog_home: &Path, sidecar: &Path) -> String {
    let real = shell_quote(&real.to_string_lossy());
    let home = shell_quote(&catalog_home.to_string_lossy());
    let commands = session_commands(sidecar);
    format!(
        "#!/bin/sh\npath=\"$PATH\"\ncwd=\"$(pwd)\"\nsession=0\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"--model\" ]; then session=1; fi\ndone\nif [ \"$session\" = 1 ]; then\n{commands}  exec /usr/bin/env -i HOME=\"$cwd\" PATH=\"$path\" {real} \"$@\"\nelse\n  exec /usr/bin/env -i HOME={home} PATH=\"$path\" {real} \"$@\"\nfi\n"
    )
}

fn loopback_script(real: &Path, sidecar: &Path) -> String {
    let real = shell_quote(&real.to_string_lossy());
    let commands = session_commands(sidecar);
    format!(
        "#!/bin/sh\npath=\"$PATH\"\ncwd=\"$(pwd)\"\n{commands}exec /usr/bin/env -i HOME=\"$cwd\" PATH=\"$path\" {real} \"$@\"\n"
    )
}

fn rewrite_sidecar_for_turn(sidecar: PathBuf, request: &TurnRequest) -> Result<(), Refused> {
    if let TurnRequest::PureReasoning(pure) = request {
        write_sidecar(&sidecar, &pure.destination)?;
    }
    Ok(())
}

#[async_trait]
impl Driver for OmpRpcCatalogDriver {
    fn id(&self) -> DriverId {
        self.driver.id()
    }

    fn transport(&self) -> Transport {
        self.driver.transport()
    }

    fn declared(&self) -> Capabilities {
        self.driver.declared()
    }

    fn support(&self) -> CapabilitySupportSet {
        self.driver.support()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        self.driver.supported_profiles()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.driver.pure_reasoning_support()
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        self.driver.structured_shot_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        self.driver.supports_catalog(source)
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.driver.probe(runtime, registry, profile).await
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        let original = registry.resolve(runtime)?;
        let dir = tempfile::tempdir().map_err(|_| refused("omp RPC wrapper directory failed"))?;
        let sidecar = dir.path().join("sidecar");
        let script = catalog_script(&original.canonical, &self.catalog_home, &sidecar);
        let program = write_wrapper(dir.path(), &script)?;
        let (wrapped, handle) = wrapper_registry(&original, &program)?;
        self.driver.list_models(&handle, &wrapped).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let original = registry.resolve(runtime)?;
        let dir = tempfile::tempdir().map_err(|_| refused("omp RPC wrapper directory failed"))?;
        let sidecar = dir.path().join("sidecar");
        let script = catalog_script(&original.canonical, &self.catalog_home, &sidecar);
        let program = write_wrapper(dir.path(), &script)?;
        let (wrapped, handle) = wrapper_registry(&original, &program)?;
        let inner = self.driver.open(&handle, &wrapped, options).await?;
        let sidecar_for_turn = sidecar.clone();
        Ok(Box::new(
            GuardedSession::new(inner, dir).with_turn_hook(move |request| {
                rewrite_sidecar_for_turn(sidecar_for_turn.clone(), request)
            }),
        ))
    }
}

#[async_trait]
impl Driver for OmpRpcLoopbackDriver {
    fn id(&self) -> DriverId {
        self.driver.id()
    }

    fn transport(&self) -> Transport {
        self.driver.transport()
    }

    fn declared(&self) -> Capabilities {
        self.driver.declared()
    }

    fn support(&self) -> CapabilitySupportSet {
        self.driver.support()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        self.driver.supported_profiles()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.driver.pure_reasoning_support()
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        self.driver.structured_shot_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        self.driver.supports_catalog(source)
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        self.driver.probe(runtime, registry, profile).await
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        self.driver.list_models(runtime, registry).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let original = registry.resolve(runtime)?;
        let dir = tempfile::tempdir().map_err(|_| refused("omp RPC wrapper directory failed"))?;
        let sidecar = dir.path().join("sidecar");
        write_sidecar(&sidecar, &self.config.destination())?;
        let script = loopback_script(&original.canonical, &sidecar);
        let program = write_wrapper(dir.path(), &script)?;
        let (wrapped, handle) = wrapper_registry(&original, &program)?;
        let inner = self.driver.open(&handle, &wrapped, options).await?;
        let sidecar_for_turn = sidecar.clone();
        Ok(Box::new(
            GuardedSession::new(inner, dir).with_turn_hook(move |request| {
                rewrite_sidecar_for_turn(sidecar_for_turn.clone(), request)
            }),
        ))
    }
}
