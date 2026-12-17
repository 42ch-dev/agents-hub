//! Unified facade over runtime discovery, driver lookup and verified handles.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::discovery::{Discovered, Discovery, DiscoveryReport, ProbeEnv};
use crate::handles::{RuntimeHandle, RuntimeRegistry};
use crate::manifest::Manifest;
use crate::refusal::{Refusal, Refused};
use crate::supervise::Supervisor;
use crate::{
    Capabilities, Driver, ModelCatalog, PermissionMode, ProbeReport, Session, SessionOptions,
    Transport,
};

/// One hub over a runtime registry, a verified-handle transport map and an ordered driver set.
#[derive(Clone)]
pub struct AgentsHub {
    registry: RuntimeRegistry,
    runtimes: Arc<Mutex<BTreeMap<String, Transport>>>,
    drivers: Arc<Mutex<Vec<(Transport, Arc<dyn Driver>)>>>,
    cwd: PathBuf,
}

impl AgentsHub {
    /// Creates a hub with the feature-gated built-in drivers and the temporary-directory cwd.
    #[must_use]
    pub fn new() -> Self {
        let hub = Self::with_drivers(Vec::new(), std::env::temp_dir());
        #[cfg(feature = "acp")]
        hub.register_driver(Arc::new(crate::AcpDriver::new()));
        #[cfg(feature = "codex")]
        hub.register_driver(Arc::new(crate::CodexDriver));
        #[cfg(feature = "claude")]
        hub.register_driver(Arc::new(crate::ClaudeDriver));
        #[cfg(feature = "dsh")]
        hub.register_driver(Arc::new(crate::DshDriver::default()));
        #[cfg(feature = "omp-rpc")]
        hub.register_driver(Arc::new(crate::OmpRpcDriver::new()));
        #[cfg(feature = "pi-rpc")]
        hub.register_driver(Arc::new(crate::PiRpcDriver::default()));
        hub
    }

    /// Creates a hub with exactly the given drivers and no built-in driver.
    #[must_use]
    pub fn with_drivers(drivers: Vec<Arc<dyn Driver>>, cwd: impl Into<PathBuf>) -> Self {
        let hub = Self {
            registry: RuntimeRegistry::new(),
            runtimes: Arc::new(Mutex::new(BTreeMap::new())),
            drivers: Arc::new(Mutex::new(Vec::new())),
            cwd: cwd.into(),
        };
        for driver in drivers {
            hub.register_driver(driver);
        }
        hub
    }

    /// Replaces the hub working directory.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = cwd.into();
        self
    }

    /// Appends a driver; the first matching transport wins.
    pub fn register_driver(&self, driver: Arc<dyn Driver>) {
        let transport = driver.transport();
        self.drivers
            .lock()
            .expect("driver registry poisoned")
            .push((transport, driver));
    }

    /// Returns the configured working directory for opened sessions.
    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// Returns the runtime handle registry.
    #[must_use]
    pub fn registry(&self) -> &RuntimeRegistry {
        &self.registry
    }

    /// Resolves the first driver matching the transport identity; a miss is `UNSUPPORTED`.
    ///
    /// # Errors
    /// Returns `UNSUPPORTED` when no registered driver serves the transport.
    pub fn driver(&self, transport: &Transport) -> Result<Arc<dyn Driver>, Refused> {
        self.drivers
            .lock()
            .expect("driver registry poisoned")
            .iter()
            .find(|(candidate, _)| same_transport(candidate, transport))
            .map(|(_, driver)| driver.clone())
            .ok_or_else(|| Refusal::Unsupported.into())
    }

    /// Binds an issued runtime handle token to its manifest transport.
    ///
    /// Handles not issued by this hub's registry and transports that disagree
    /// with the verified record are ignored.
    pub fn register_runtime(&self, handle: &RuntimeHandle, transport: Transport) {
        let Ok(verified) = self.registry.resolve(handle) else {
            return;
        };
        if !same_transport(&verified.transport, &transport) {
            return;
        }
        self.runtimes
            .lock()
            .expect("runtime registry poisoned")
            .insert(handle.as_str().to_owned(), transport);
    }

    /// Resolves a token that was issued by this hub's runtime registry.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for a token this registry never issued.
    pub fn runtime_handle(&self, token: &str) -> Result<RuntimeHandle, Refused> {
        self.registry
            .list()
            .into_iter()
            .find(|handle| handle.as_str() == token)
            .ok_or_else(|| Refusal::UnknownRuntime.into())
    }

    /// Returns the transport registered for an issued runtime token.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` when the token was not issued by this hub's registry,
    /// was invalidated, or has no registered transport.
    pub fn runtime_transport(&self, token: &str) -> Result<Transport, Refused> {
        self.runtime_handle(token)?;
        self.runtimes
            .lock()
            .expect("runtime registry poisoned")
            .get(token)
            .cloned()
            .ok_or_else(|| Refusal::UnknownRuntime.into())
    }

    /// Reads the built-in manifest.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the embedded manifest fails validation.
    pub fn manifest(&self) -> Result<Manifest, Refused> {
        Discovery::builtin_manifest().map_err(|error| Refused {
            code: Refusal::Internal,
            message: error.to_string(),
            source: None,
        })
    }

    /// Runs discovery and binds every verified handle token to its entry transport.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid, or `UNSUPPORTED`
    /// when a verified command has no manifest entry.
    pub async fn discover(&self, env: &ProbeEnv) -> Result<DiscoveryReport, Refused> {
        let manifest = self.manifest()?;
        let report = Discovery::run(&manifest, env, &Supervisor::new(), &self.registry).await;
        for (command, discovered) in &report.candidates {
            if let Discovered::Verified(handle) = discovered {
                let entry = manifest
                    .normalize(command)
                    .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
                self.register_runtime(handle, entry.transport.clone());
            }
        }
        Ok(report)
    }

    /// Returns the declared capabilities of the runtime's driver.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without a driver.
    pub fn capabilities(&self, runtime: &RuntimeHandle) -> Result<Capabilities, Refused> {
        let transport = self.runtime_transport(runtime.as_str())?;
        Ok(self.driver(&transport)?.declared())
    }

    /// Performs the driver handshake for a registered runtime.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal or `UNKNOWN_RUNTIME`.
    pub async fn probe(&self, runtime: &RuntimeHandle) -> Result<ProbeReport, Refused> {
        let transport = self.runtime_transport(runtime.as_str())?;
        let driver = self.driver(&transport)?;
        driver.probe(runtime, &self.registry).await
    }

    /// Lists the models reported by a registered runtime's driver.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `UNKNOWN_RUNTIME`.
    pub async fn list_models(&self, runtime: &RuntimeHandle) -> Result<ModelCatalog, Refused> {
        let transport = self.runtime_transport(runtime.as_str())?;
        let driver = self.driver(&transport)?;
        driver.list_models(runtime, &self.registry).await
    }

    /// Opens a driver session for a registered runtime.
    ///
    /// # Errors
    /// Returns `UNSUPPORTED` when `AllowAll` needs a driver that routes permission requests,
    /// `UNKNOWN_RUNTIME` for an unregistered token, or the driver's deterministic refusal.
    pub async fn open_session(
        &self,
        runtime: &RuntimeHandle,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let transport = self.runtime_transport(runtime.as_str())?;
        let driver = self.driver(&transport)?;
        if options.permission_mode == PermissionMode::AllowAll && !driver.declared().permission_policy
        {
            return Err(Refusal::Unsupported.into());
        }
        driver.open(runtime, &self.registry, options).await
    }
}

/// Compares driver identity: the variant plus `sdk` / `protocol`; launch `args` are not identity.
#[must_use]
pub fn same_transport(a: &Transport, b: &Transport) -> bool {
    match (a, b) {
        (Transport::Acp { .. }, Transport::Acp { .. }) => true,
        (Transport::NativeSdk { sdk: x, .. }, Transport::NativeSdk { sdk: y, .. }) => x == y,
        (Transport::Rpc { protocol: x, .. }, Transport::Rpc { protocol: y, .. }) => x == y,
        _ => false,
    }
}
