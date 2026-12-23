use std::path::PathBuf;

use agents_hub::{
    Capabilities, CapabilitySupportSet, CatalogSource, Driver, DriverId, ModelCatalog, ProbeReport,
    PureReasoningSupport, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions,
    SessionProfile, StructuredShotSupport, Transport,
};
use async_trait::async_trait;

use crate::launcher::refused;

/// Development Codex driver whose catalog read isolates `HOME` to a fixture directory.
#[derive(Debug, Clone)]
pub struct CodexCatalogDriver {
    catalog_home: PathBuf,
}

impl CodexCatalogDriver {
    #[must_use]
    pub fn new(catalog_home: impl Into<PathBuf>) -> Self {
        Self {
            catalog_home: catalog_home.into(),
        }
    }

    #[must_use]
    pub fn with_catalog_home(catalog_home: impl Into<PathBuf>) -> Self {
        Self::new(catalog_home)
    }
}

#[async_trait]
impl Driver for CodexCatalogDriver {
    fn id(&self) -> DriverId {
        agents_hub::CodexDriver.id()
    }

    fn transport(&self) -> Transport {
        agents_hub::CodexDriver.transport()
    }

    fn declared(&self) -> Capabilities {
        agents_hub::CodexDriver.declared()
    }

    fn support(&self) -> CapabilitySupportSet {
        agents_hub::CodexDriver.support()
    }

    fn supported_profiles(&self) -> Vec<SessionProfile> {
        agents_hub::CodexDriver.supported_profiles()
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        agents_hub::CodexDriver.pure_reasoning_support()
    }

    fn structured_shot_support(&self) -> StructuredShotSupport {
        agents_hub::CodexDriver.structured_shot_support()
    }

    fn supports_catalog(&self, source: CatalogSource) -> bool {
        agents_hub::CodexDriver.supports_catalog(source)
    }

    fn supports_model_selection(&self) -> bool {
        agents_hub::CodexDriver.supports_model_selection()
    }

    fn supports_model_provider(&self) -> bool {
        agents_hub::CodexDriver.supports_model_provider()
    }

    async fn probe(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        agents_hub::CodexDriver
            .probe(runtime, registry, profile)
            .await
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        #[cfg(unix)]
        {
            use crate::launcher::{shell_quote, wrapper_registry, write_wrapper};

            let original = registry.resolve(runtime)?;
            let dir =
                tempfile::tempdir().map_err(|_| refused("Codex wrapper directory failed"))?;
            let real = shell_quote(&original.canonical.to_string_lossy());
            let home = shell_quote(&self.catalog_home.to_string_lossy());
            let script = format!(
                "#!/bin/sh\nexec /usr/bin/env -i HOME={home} PATH=\"$PATH\" {real} \"$@\"\n"
            );
            let program = write_wrapper(dir.path(), &script)?;
            let (wrapped, handle) = wrapper_registry(&original, &program)?;
            agents_hub::CodexDriver.list_models(&handle, &wrapped).await
        }
        #[cfg(not(unix))]
        {
            let _ = (runtime, registry);
            Err(refused("Codex catalog isolation requires a Unix shell"))
        }
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        agents_hub::CodexDriver
            .open(runtime, registry, options)
            .await
    }
}
