use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use agents_hub::{
    Capabilities, CapabilitySupportSet, CatalogSource, Destination, Driver, DriverId, ModelCatalog,
    ProbeReport, ProfileBinding, PureReasoningSupport, Refused, RuntimeHandle, RuntimeRegistry,
    Session, SessionOptions, SessionProfile, StructuredShotSupport, Transport, TurnRequest,
    VerifiedRuntime,
};
use async_trait::async_trait;

use crate::launcher::{
    GuardedSession, refused, shell_quote, wrapper_registry, wrapper_registry_with_bindings,
    write_wrapper,
};

pub(crate) const LOOPBACK_PROTOCOL: &str = "omp-rpc-loopback";

fn production_bindings(original: &VerifiedRuntime) -> Vec<ProfileBinding> {
    original
        .bindings
        .iter()
        .map(|binding| {
            ProfileBinding::new(
                binding.id.clone(),
                binding.profiles.clone(),
                match &binding.transport {
                    Transport::Rpc { protocol, args } if protocol == LOOPBACK_PROTOCOL => {
                        Transport::Rpc {
                            protocol: "omp-rpc".to_owned(),
                            args: args.clone(),
                        }
                    }
                    other => other.clone(),
                },
            )
        })
        .collect()
}

fn loopback_wrapper(
    original: &VerifiedRuntime,
    config: &OmpRpcLoopbackConfig,
) -> Result<(tempfile::TempDir, PathBuf, RuntimeRegistry, RuntimeHandle), Refused> {
    let dir = tempfile::tempdir().map_err(|_| refused("omp RPC wrapper directory failed"))?;
    let sidecar = dir.path().join("sidecar");
    write_sidecar(&sidecar, &config.destination())?;
    let script = loopback_script(&original.canonical, &sidecar);
    let program = write_wrapper(dir.path(), &script)?;
    let (wrapped, handle) =
        wrapper_registry_with_bindings(original, &program, production_bindings(original))?;
    Ok((dir, sidecar, wrapped, handle))
}

/// Explicit provider selection for a loopback-only omp RPC session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpRpcLoopbackConfig {
    pub provider: String,
    pub model_id: String,
    pub api: String,
    pub base_url: String,
}

impl OmpRpcLoopbackConfig {
    /// Validates that the configured destination is a loopback-only endpoint.
    ///
    /// # Errors
    /// Returns [`agents_hub::Refusal::InvalidInput`] for invalid provider fields
    /// or a non-loopback/invalid base URL.
    pub fn validate(&self) -> Result<(), Refused> {
        if self.provider.trim().is_empty()
            || self.model_id.trim().is_empty()
            || self.api.trim().is_empty()
        {
            return Err(invalid_input(
                "omp RPC provider, model and API must be nonempty",
            ));
        }
        if !is_loopback_base_url(&self.base_url) {
            return Err(invalid_input(
                "omp RPC base URL must be an absolute HTTP(S) loopback URL with no userinfo",
            ));
        }
        Ok(())
    }

    fn destination(&self) -> Destination {
        Destination::new(
            self.provider.clone(),
            self.model_id.clone(),
            self.api.clone(),
            self.base_url.clone(),
        )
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
    /// Creates a driver for one validated loopback destination.
    ///
    /// # Errors
    /// Returns [`agents_hub::Refusal::InvalidInput`] for a non-loopback or invalid URL.
    pub fn new(config: OmpRpcLoopbackConfig) -> Result<Self, Refused> {
        config.validate()?;
        Ok(Self {
            config,
            driver: agents_hub::OmpRpcDriver::new(),
        })
    }

    #[must_use]
    pub fn with_catalog_timeout(mut self, catalog: Duration) -> Self {
        self.driver = self.driver.with_catalog_timeout(catalog);
        self
    }
}

fn is_loopback_base_url(url: &str) -> bool {
    if url.is_empty()
        || url.trim() != url
        || url.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let valid_port = |port: &str| {
        !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|port| port > 0)
    };
    if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((host, suffix)) = bracketed.split_once(']') else {
            return false;
        };
        if !suffix.is_empty() && !suffix.strip_prefix(':').is_some_and(valid_port) {
            return false;
        }
        return host.parse::<std::net::Ipv6Addr>().is_ok_and(|addr| {
            addr.is_loopback()
                || addr.is_unspecified()
                || addr
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        });
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty() || host.contains(':') || host.contains('[') || host.contains(']') {
        return false;
    }
    if let Some(port) = port
        && !valid_port(port)
    {
        return false;
    }
    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() {
        return v4.is_loopback() || v4.is_unspecified();
    }
    host.strip_suffix('.')
        .unwrap_or(host)
        .eq_ignore_ascii_case("localhost")
}

fn invalid_input(message: &str) -> Refused {
    Refused {
        code: agents_hub::Refusal::InvalidInput,
        message: message.to_owned(),
        source: None,
        prompt_dispatched: false,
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
        "#!/bin/sh\ncwd=\"$(pwd)\"\nsession=0\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"--model\" ]; then session=1; fi\ndone\nif [ \"$session\" = 1 ]; then\n{commands}  exec /usr/bin/env HOME=\"$cwd\" {real} \"$@\"\nelse\n  exec /usr/bin/env HOME={home} {real} \"$@\"\nfi\n"
    )
}

fn loopback_script(real: &Path, sidecar: &Path) -> String {
    let real = shell_quote(&real.to_string_lossy());
    let commands = session_commands(sidecar);
    format!("#!/bin/sh\ncwd=\"$(pwd)\"\n{commands}exec /usr/bin/env HOME=\"$cwd\" {real} \"$@\"\n")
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
        Ok(Box::new(GuardedSession::new(inner, dir).with_turn_hook(
            move |request| rewrite_sidecar_for_turn(sidecar_for_turn.clone(), request),
        )))
    }
}

#[async_trait]
impl Driver for OmpRpcLoopbackDriver {
    fn id(&self) -> DriverId {
        self.driver.id()
    }

    fn transport(&self) -> Transport {
        Transport::Rpc {
            protocol: LOOPBACK_PROTOCOL.to_owned(),
            args: Vec::new(),
        }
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
        let original = registry.resolve(runtime)?;
        let (_dir, _sidecar, production, handle) = loopback_wrapper(&original, &self.config)?;
        let mut report = self.driver.probe(&handle, &production, profile).await?;
        report.runtime = runtime.clone();
        Ok(report)
    }

    async fn list_models(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
    ) -> Result<ModelCatalog, Refused> {
        let original = registry.resolve(runtime)?;
        let (_dir, _sidecar, production, handle) = loopback_wrapper(&original, &self.config)?;
        self.driver.list_models(&handle, &production).await
    }

    async fn open(
        &self,
        runtime: &RuntimeHandle,
        registry: &RuntimeRegistry,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let original = registry.resolve(runtime)?;
        let (dir, sidecar, wrapped, handle) = loopback_wrapper(&original, &self.config)?;
        let inner = self.driver.open(&handle, &wrapped, options).await?;
        let sidecar_for_turn = sidecar.clone();
        Ok(Box::new(GuardedSession::new(inner, dir).with_turn_hook(
            move |request| rewrite_sidecar_for_turn(sidecar_for_turn.clone(), request),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::OmpRpcLoopbackConfig;

    fn config(url: &str) -> OmpRpcLoopbackConfig {
        OmpRpcLoopbackConfig {
            provider: "loopback".to_owned(),
            model_id: "loopback-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: url.to_owned(),
        }
    }

    #[test]
    fn loopback_validation_checks_strict_host_and_port() {
        for url in [
            "http://127.0.0.1/v1",
            "http://127.0.0.1:43117/v1",
            "http://localhost:8080/v1",
            "http://[::1]:8080/v1",
            "https://[::1]:443/v1#frag",
        ] {
            config(url)
                .validate()
                .unwrap_or_else(|_| panic!("expected loopback {url:?}"));
        }
        for url in [
            "",
            "example.com",
            "ftp://127.0.0.1/v1",
            "http://127.0.0.1.evil.example/v1",
            "http://user@127.0.0.1/v1",
            "http://127.0.0.1:99999/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:abc/v1",
            "http://[::2]/v1",
            " https://127.0.0.1/v1",
            "https://127.0.0.1/v1\n",
        ] {
            assert_eq!(
                config(url).validate().err().map(|error| error.code),
                Some(agents_hub::Refusal::InvalidInput),
                "{url:?}"
            );
        }
        let mut blank = config("http://127.0.0.1/v1");
        blank.provider = " ".to_owned();
        assert_eq!(
            blank.validate().err().map(|error| error.code),
            Some(agents_hub::Refusal::InvalidInput)
        );
    }
}
