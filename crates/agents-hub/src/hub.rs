//! Unified facade over runtime discovery, driver lookup and verified handles.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::acp_agent::{AcpAgentSpec, refusal, validate_acp_agent_spec};
use crate::discovery::{
    Discovered, Discovery, DiscoveryClassification, DiscoveryOptions, DiscoveryReport, ProbeEnv,
};
use crate::handles::{
    HostAuthStates, RuntimeHandle, RuntimeRegistry, VerifiedBinding, VerifiedCatalogBinding,
    VerifiedRuntime,
};
use crate::manifest::{CliRecipe, Entry, Manifest, ProfileBinding};
use crate::refusal::{FailureStage, Refusal, Refused};
use crate::{
    Attestation, Capabilities, CapabilitySupportSet, CatalogReason, CatalogSource, CatalogTier,
    Driver, FrameSink, HostAuthStatus, ModelCatalog, ModelInfo, ModelSelection, ProbeReport,
    ProfileBindingAdaptation, PureReasoningSupport, Sdk, Session, SessionHandle, SessionOptions,
    SessionProfile, StopReason, StructuredShotSupport, Transport, TurnOutcome, TurnRequest,
};

const CANCEL_JOIN_BUDGET: Duration = Duration::from_secs(5);

type DriverEntries = Arc<Mutex<Vec<(Transport, Arc<dyn Driver>)>>>;
type SessionTracker = Arc<Mutex<BTreeMap<String, Weak<dyn Session>>>>;

/// One hub over a runtime registry and an ordered driver set.
#[derive(Clone)]
pub struct AgentsHub {
    registry: RuntimeRegistry,
    drivers: DriverEntries,
    host_auth: HostAuthStates,
    registered_acp_agents: Arc<tokio::sync::Mutex<BTreeMap<String, (AcpAgentSpec, RuntimeHandle)>>>,
    sessions: SessionTracker,
    close_lock: Arc<tokio::sync::Mutex<()>>,
    manifest: Option<Manifest>,
    cwd: PathBuf,
}

impl Default for AgentsHub {
    fn default() -> Self {
        Self::new()
    }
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
        #[cfg(feature = "omp-structured-shot")]
        hub.register_driver(Arc::new(crate::OmpStructuredShotDriver::new()));
        #[cfg(feature = "pi-rpc")]
        hub.register_driver(Arc::new(crate::PiRpcDriver::default()));
        hub
    }

    /// Creates a hub with exactly the given drivers and no built-in driver.
    #[must_use]
    pub fn with_drivers(drivers: Vec<Arc<dyn Driver>>, cwd: impl Into<PathBuf>) -> Self {
        let host_auth: HostAuthStates = Arc::new(Mutex::new(HashMap::new()));
        let registry = RuntimeRegistry::new();
        registry.attach_host_auth(Arc::clone(&host_auth));
        let hub = Self {
            registry,
            drivers: Arc::new(Mutex::new(Vec::new())),
            host_auth,
            registered_acp_agents: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            close_lock: Arc::new(tokio::sync::Mutex::new(())),
            manifest: None,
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

    /// Replaces the hub manifest used by [`Self::manifest`] and discovery.
    #[must_use]
    pub fn with_manifest(mut self, manifest: Manifest) -> Self {
        self.manifest = Some(manifest);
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

    /// Registers a driver ahead of existing entries, overriding any driver
    /// already registered for the same transport identity.
    pub fn register_driver_front(&self, driver: Arc<dyn Driver>) {
        let transport = driver.transport();
        let mut drivers = self.drivers.lock().expect("driver registry poisoned");
        drivers.retain(|(candidate, _)| !same_transport(candidate, &transport));
        drivers.insert(0, (transport, driver));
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
    /// Returns `UNSUPPORTED` when no registered driver serves the transport; the
    /// message names the Cargo feature that supplies one.
    pub fn driver(&self, transport: &Transport) -> Result<Arc<dyn Driver>, Refused> {
        self.drivers
            .lock()
            .expect("driver registry poisoned")
            .iter()
            .find(|(candidate, _)| same_transport(candidate, transport))
            .map(|(_, driver)| driver.clone())
            .ok_or_else(|| missing_driver(transport))
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))
    }

    /// Resolves a token that was issued by this hub's runtime registry.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for a token this registry never issued.
    pub fn runtime_handle(&self, token: &str) -> Result<RuntimeHandle, Refused> {
        self.registry.lookup(token).ok_or_else(|| {
            Refused::from(Refusal::UnknownRuntime).with_stage(FailureStage::Discovery)
        })
    }

    /// Reads the hub manifest: the override from [`Self::with_manifest`] when
    /// set, otherwise the built-in manifest.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the embedded manifest fails validation.
    pub fn manifest(&self) -> Result<Manifest, Refused> {
        if let Some(manifest) = &self.manifest {
            return Ok(manifest.clone());
        }
        Discovery::builtin_manifest().map_err(|error| {
            Refused {
                code: Refusal::Internal,
                message: error.to_string(),
                source: None,
                prompt_dispatched: false,
            }
            .with_stage(FailureStage::Discovery)
        })
    }

    /// Runs discovery and registers each verified host runtime directly in the registry.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn discover(&self, env: &ProbeEnv) -> Result<DiscoveryReport, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = match self.manifest() {
            Ok(manifest) => Ok(Discovery::run(&manifest, env, &self.registry).await),
            Err(error) => Err(error),
        };
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "discover",
            None,
            None,
            None,
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    /// Runs discovery with the current process `ProbeEnv::current()`.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn discover_default(&self) -> Result<DiscoveryReport, Refused> {
        self.discover(&ProbeEnv::current()).await
    }

    /// Runs discovery with explicit options using the current process environment.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn discover_with_options(
        &self,
        options: DiscoveryOptions,
    ) -> Result<DiscoveryReport, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = match self.manifest() {
            Ok(manifest) => {
                let env = ProbeEnv::current();
                Ok(Discovery::run_with_options(&manifest, &env, &self.registry, &options).await)
            }
            Err(error) => Err(error),
        };
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "discover",
            None,
            None,
            None,
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    /// Runs discovery and returns merged, deduplicated classification buckets.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn discover_classified(
        &self,
        env: &ProbeEnv,
    ) -> Result<DiscoveryClassification, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = match self.manifest() {
            Ok(manifest) => {
                let report = Discovery::run(&manifest, env, &self.registry).await;
                Ok(report.classify(&manifest))
            }
            Err(error) => Err(error),
        };
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "discover",
            None,
            None,
            None,
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    /// Resolves a canonical entry id or alias to a verified runtime handle using default options.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn find_runtime(&self, entry_id: &str) -> Result<Option<RuntimeHandle>, Refused> {
        self.find_runtime_with_options(entry_id, DiscoveryOptions::default())
            .await
    }

    /// Resolves a canonical entry id or alias to a verified runtime handle with explicit options.
    ///
    /// # Errors
    /// Returns `INTERNAL` when the built-in manifest is invalid.
    pub async fn find_runtime_with_options(
        &self,
        entry_id: &str,
        options: DiscoveryOptions,
    ) -> Result<Option<RuntimeHandle>, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let manifest = self.manifest();
        #[cfg(feature = "tracing")]
        let trace_entry = manifest
            .as_ref()
            .ok()
            .and_then(|manifest| canonical_entry_id(manifest, entry_id));
        let result = match manifest {
            Ok(manifest) => {
                let env = ProbeEnv::current();
                let scan =
                    single_entry_manifest(&manifest, canonical_entry_id(&manifest, entry_id));
                let report =
                    Discovery::run_with_options(&scan, &env, &self.registry, &options).await;
                Ok(report.verified(&scan, entry_id))
            }
            Err(error) => Err(error),
        };
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "discover",
            trace_entry.as_deref(),
            None,
            None,
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    #[cfg(feature = "tracing")]
    fn entry_id_for(&self, runtime: &RuntimeHandle) -> Option<String> {
        self.registry
            .resolve(runtime)
            .ok()
            .map(|verified| verified.entry_id.clone())
    }

    #[cfg(feature = "tracing")]
    fn canonical_binding_for(&self, runtime: &RuntimeHandle, binding_id: &str) -> Option<String> {
        let verified = self.registry.resolve(runtime).ok()?;
        verified
            .bindings
            .iter()
            .find(|binding| binding.id == binding_id)
            .map(|binding| binding.id.clone())
    }

    /// Registers a custom ACP agent subprocess after validation and trust checks.
    ///
    /// # Errors
    /// Returns `INVALID_INPUT` for an invalid or conflicting specification,
    /// `NOT_INSTALLED` or `PROBE_FAILED` when pure-Rust `PATH` discovery fails, and
    /// `UNTRUSTED_FILE` when the program or its shebang chain is not trusted.
    pub async fn register_acp_agent(
        &self,
        spec: AcpAgentSpec,
        env: &ProbeEnv,
    ) -> Result<RuntimeHandle, Refused> {
        {
            let mut registered = self.registered_acp_agents.lock().await;
            if let Some((existing, handle)) = registered.get(&spec.id).cloned() {
                if existing != spec {
                    return Err(refusal(
                        Refusal::InvalidInput,
                        &spec.id,
                        "id is already registered with a different specification",
                    )
                    .with_stage(FailureStage::Discovery));
                }
                if self.registry.resolve(&handle).is_ok() {
                    return Ok(handle);
                }
                registered.remove(&spec.id);
            }
        }
        let builtin = self.manifest()?;
        validate_acp_agent_spec(&spec, &builtin)
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        let bindings = vec![ProfileBinding {
            id: "acp".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: Transport::Acp {
                args: spec.argv.clone(),
            },
        }];
        let verified = if std::path::Path::new(&spec.program).is_absolute() {
            let entry_id = spec.id.clone();
            let program = PathBuf::from(&spec.program);
            let verify_bindings = bindings.clone();
            tokio::task::spawn_blocking(move || {
                VerifiedRuntime::verify(entry_id, verify_bindings, None, &program)
            })
            .await
            .map_err(|error| {
                Refused::new(Refusal::Internal, format!("verify task failed: {error}"))
                    .with_stage(FailureStage::Trust)
            })?
            .map_err(|error| preserve_trust_error(&spec.id, error))?
        } else {
            let manifest = Manifest {
                version: 2,
                entries: vec![Entry {
                    id: spec.id.clone(),
                    display_name: None,
                    homepage: None,
                    login_hint: None,
                    install_hint: None,
                    command: Some(spec.program.clone()),
                    aliases: Vec::new(),
                    bindings: bindings.clone(),
                    catalog: None,
                }],
            };
            let staging = RuntimeRegistry::new();
            let report = Discovery::run(&manifest, env, &staging).await;
            let verdict = report
                .candidates
                .into_iter()
                .next()
                .map(|(_, verdict)| verdict);
            match verdict {
                Some(Discovered::Verified(staged)) => {
                    let program = staging
                        .resolve(&staged)
                        .map_err(|_| {
                            refusal(
                                Refusal::UntrustedFile,
                                &spec.id,
                                "program or shebang interpreter is not a trusted file",
                            )
                            .with_stage(FailureStage::Trust)
                        })?
                        .canonical
                        .clone();
                    let entry_id = spec.id.clone();
                    tokio::task::spawn_blocking(move || {
                        VerifiedRuntime::verify(entry_id, bindings, None, &program)
                    })
                    .await
                    .map_err(|error| {
                        Refused::new(Refusal::Internal, format!("verify task failed: {error}"))
                            .with_stage(FailureStage::Trust)
                    })?
                    .map_err(|error| preserve_trust_error(&spec.id, error))?
                }
                Some(Discovered::NotInstalled) => {
                    return Err(refusal(
                        Refusal::NotInstalled,
                        &spec.id,
                        "program is not installed on the PATH",
                    )
                    .with_stage(FailureStage::Discovery));
                }
                Some(Discovered::ProbeFailed(_)) => {
                    return Err(refusal(
                        Refusal::ProbeFailed,
                        &spec.id,
                        "PATH discovery probe failed",
                    )
                    .with_stage(FailureStage::Discovery));
                }
                Some(Discovered::UntrustedFile(detail)) => {
                    return Err(preserve_untrusted_detail(&spec.id, &detail));
                }
                None => {
                    return Err(refusal(
                        Refusal::ProbeFailed,
                        &spec.id,
                        "PATH discovery produced no verdict",
                    )
                    .with_stage(FailureStage::Discovery));
                }
            }
        };
        let mut registered = self.registered_acp_agents.lock().await;
        if let Some((existing, handle)) = registered.get(&spec.id).cloned() {
            if existing != spec {
                return Err(refusal(
                    Refusal::InvalidInput,
                    &spec.id,
                    "id is already registered with a different specification",
                )
                .with_stage(FailureStage::Discovery));
            }
            if self.registry.resolve(&handle).is_ok() {
                return Ok(handle);
            }
            registered.remove(&spec.id);
        }
        let handle = self
            .registry
            .issue(verified.with_launch(spec.client_info.clone()));
        registered.insert(spec.id.clone(), (spec, handle.clone()));
        Ok(handle)
    }

    fn resolve_profile_binding(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
        binding_id: Option<&str>,
    ) -> Result<(VerifiedBinding, Arc<dyn Driver>), Refused> {
        let verified = self.registry.resolve(runtime)?;
        if let Some(id) = binding_id {
            if id.trim().is_empty() {
                return Err(Refused::from(Refusal::InvalidInput));
            }
            let binding = verified
                .bindings
                .iter()
                .find(|binding| binding.id == id && binding.profiles.contains(&profile))
                .ok_or_else(|| Refused::from(Refusal::InvalidInput))?;
            let driver = self.driver(&binding.transport)?;
            if !driver.supported_profiles().contains(&profile) {
                return Err(Refused::from(Refusal::Unsupported));
            }
            return Ok((binding.clone(), driver));
        }
        let mut first_error = None;
        for binding in verified.bindings_for_profile(profile) {
            match self.driver(&binding.transport) {
                Ok(driver) if driver.supported_profiles().contains(&profile) => {
                    return Ok((binding.clone(), driver));
                }
                Ok(_) => {
                    first_error.get_or_insert_with(|| Refused::from(Refusal::Unsupported));
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        Err(first_error.unwrap_or_else(|| Refused::from(Refusal::Unsupported)))
    }

    fn profile_driver(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<Arc<dyn Driver>, Refused> {
        self.resolve_profile_binding(runtime, profile, None)
            .map(|(_, driver)| driver)
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))
    }

    /// Returns the declared capabilities of the driver bound to `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without
    /// a binding owning the profile or a driver admitting it.
    pub fn capabilities_for(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<Capabilities, Refused> {
        Ok(self.profile_driver(runtime, profile)?.declared())
    }

    /// Returns the honest support levels of the driver bound to `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without
    /// a binding owning the profile or a driver admitting it.
    pub fn capability_support_for(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<CapabilitySupportSet, Refused> {
        Ok(self.profile_driver(runtime, profile)?.support())
    }

    /// Returns every verified binding profile admitted by a registered driver
    /// in `SessionProfile::ALL` order.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token.
    pub fn supported_profiles(
        &self,
        runtime: &RuntimeHandle,
    ) -> Result<Vec<SessionProfile>, Refused> {
        let verified = self
            .registry
            .resolve(runtime)
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        Ok(SessionProfile::ALL
            .iter()
            .copied()
            .filter(|profile| {
                verified.bindings.iter().any(|binding| {
                    binding.profiles.contains(profile)
                        && self
                            .driver(&binding.transport)
                            .is_ok_and(|driver| driver.supported_profiles().contains(profile))
                })
            })
            .collect())
    }

    /// Returns the PureReasoning-scoped support levels of the driver bound to `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without
    /// a binding owning the profile or a driver admitting it.
    pub fn pure_reasoning_support_for(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<PureReasoningSupport, Refused> {
        Ok(self
            .profile_driver(runtime, profile)?
            .pure_reasoning_support())
    }

    /// Returns the StructuredShot-scoped support of the driver bound to `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without
    /// a binding owning the profile or a driver admitting it.
    pub fn structured_shot_support_for(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<StructuredShotSupport, Refused> {
        Ok(self
            .profile_driver(runtime, profile)?
            .structured_shot_support())
    }

    /// Performs the driver handshake for the binding owning `profile`.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal, `UNKNOWN_RUNTIME` or `UNSUPPORTED`.
    pub async fn probe_for(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        let (binding, driver) = self
            .resolve_profile_binding(runtime, profile, None)
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = driver
            .probe(runtime, &self.registry, profile)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Startup));
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "probe",
            self.entry_id_for(runtime).as_deref(),
            Some(&binding.id),
            Some(profile),
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        match &result {
            Ok(report) => self.record_host_auth(runtime, &binding.id, report.host_auth),
            Err(error) if error.code == Refusal::HostAuthUnavailable => {
                self.record_host_auth(runtime, &binding.id, HostAuthStatus::Unavailable);
            }
            Err(_) => {}
        }
        result
    }

    /// Performs the driver handshake for the named binding owning `profile`.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal, `UNKNOWN_RUNTIME`,
    /// `INVALID_INPUT` for a blank or unknown binding id, or `UNSUPPORTED`.
    pub async fn probe_for_binding(
        &self,
        runtime: &RuntimeHandle,
        binding_id: &str,
        profile: SessionProfile,
    ) -> Result<ProbeReport, Refused> {
        let (binding, driver) = self
            .resolve_profile_binding(runtime, profile, Some(binding_id))
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = driver
            .probe_binding(runtime, &self.registry, profile, Some(&binding.id))
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Startup));
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "probe",
            self.entry_id_for(runtime).as_deref(),
            Some(&binding.id),
            Some(profile),
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        match &result {
            Ok(report) => self.record_host_auth(runtime, &binding.id, report.host_auth),
            Err(error) if error.code == Refusal::HostAuthUnavailable => {
                self.record_host_auth(runtime, &binding.id, HostAuthStatus::Unavailable);
            }
            Err(_) => {}
        }
        result
    }

    /// Returns the host authentication observed for the first runnable binding owning `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without
    /// a binding owning the profile or a driver admitting it.
    pub fn host_auth_status_for(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<HostAuthStatus, Refused> {
        let (binding, _) = self
            .resolve_profile_binding(runtime, profile, None)
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        Ok(self
            .host_auth
            .lock()
            .expect("host auth registry poisoned")
            .get(&(runtime.clone(), binding.id))
            .copied()
            .unwrap_or(HostAuthStatus::Unobserved))
    }

    /// Returns the host authentication observed for the named binding owning `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token, `INVALID_INPUT` for a
    /// blank, unknown or wrong-profile binding id, or `UNSUPPORTED` without a driver
    /// admitting the profile.
    pub fn host_auth_status_for_binding(
        &self,
        runtime: &RuntimeHandle,
        binding_id: &str,
        profile: SessionProfile,
    ) -> Result<HostAuthStatus, Refused> {
        let (binding, _) = self
            .resolve_profile_binding(runtime, profile, Some(binding_id))
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        Ok(self
            .host_auth
            .lock()
            .expect("host auth registry poisoned")
            .get(&(runtime.clone(), binding.id))
            .copied()
            .unwrap_or(HostAuthStatus::Unobserved))
    }

    fn record_host_auth(&self, runtime: &RuntimeHandle, binding: &str, status: HostAuthStatus) {
        if status == HostAuthStatus::Unobserved {
            return;
        }
        self.host_auth
            .lock()
            .expect("host auth registry poisoned")
            .insert((runtime.clone(), binding.to_owned()), status);
    }

    fn record_open_auth_failure(&self, runtime: &RuntimeHandle, binding_id: &str, error: &Refused) {
        if error.code != Refusal::HostAuthUnavailable {
            return;
        }
        self.record_host_auth(runtime, binding_id, HostAuthStatus::Unavailable);
    }

    /// Reads the model catalog through the verified host catalog binding only.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered handle, `UNSUPPORTED` with
    /// a tier/reason-only message when no readable catalog exists, or the
    /// driver's deterministic catalog refusal.
    pub async fn list_models(&self, runtime: &RuntimeHandle) -> Result<ModelCatalog, Refused> {
        let registry = self.registry.clone();
        let runtime_to_check = runtime.clone();
        tokio::task::spawn_blocking(move || registry.revalidate(&runtime_to_check))
            .await
            .map_err(|error| {
                Refused::new(
                    Refusal::Internal,
                    format!("revalidation task failed: {error}"),
                )
                .with_stage(FailureStage::Catalog)
            })?
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        let verified = self
            .registry
            .resolve(runtime)
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        let Some(catalog) = verified.catalog_binding() else {
            let (tier, reason) = self.unbound_catalog_tier(&verified);
            return Err(catalog_refusal(tier, reason));
        };
        let mut models = async {
            if catalog.source.is_cli() {
                self.list_cli_catalog(&verified, catalog.source, &catalog.recipes)
                    .await
            } else {
                self.list_driver_catalog(runtime, &verified, catalog).await
            }
        }
        .await
        .map_err(|error: Refused| error.with_default_stage(FailureStage::Catalog))?;
        models.harness_id = verified.entry_id.clone();
        Ok(models.sanitized())
    }

    fn unbound_catalog_tier(&self, verified: &VerifiedRuntime) -> (CatalogTier, CatalogReason) {
        let mut advertises = false;
        let mut no_listing = false;
        for binding in &verified.bindings {
            if let Ok(driver) = self.driver(&binding.transport) {
                advertises |= driver.advertises_session_models();
                no_listing |= driver.protocol_has_no_listing();
            }
        }
        if advertises {
            (CatalogTier::SessionAdvertised, CatalogReason::NoRecipe)
        } else if no_listing {
            (
                CatalogTier::Unavailable,
                CatalogReason::ProtocolHasNoListing,
            )
        } else {
            (CatalogTier::Unavailable, CatalogReason::NoRecipe)
        }
    }

    async fn list_cli_catalog(
        &self,
        verified: &VerifiedRuntime,
        source: CatalogSource,
        recipes: &[CliRecipe],
    ) -> Result<ModelCatalog, Refused> {
        if recipes.is_empty() {
            match source {
                CatalogSource::KimiProviderList => {
                    return crate::catalog::cli::list_kimi(verified).await;
                }
                CatalogSource::OpencodeModels => {
                    return crate::catalog::cli::list_opencode(verified).await;
                }
                _ => {}
            }
        }
        if !recipes.is_empty() {
            let mut models = self.list_cli_recipes(verified, recipes).await?;
            models.source = CatalogSource::CliRecipe;
            return Ok(models);
        }
        Err(catalog_refusal(
            CatalogTier::Unavailable,
            CatalogReason::NoRecipe,
        ))
    }

    async fn list_driver_catalog(
        &self,
        runtime: &RuntimeHandle,
        verified: &VerifiedRuntime,
        catalog: &VerifiedCatalogBinding,
    ) -> Result<ModelCatalog, Refused> {
        let driver = self.driver(&catalog.transport).ok();
        let driver_registered = driver.is_some();
        if let Some(driver) = driver
            && driver.supports_catalog(catalog.source)
        {
            match driver.list_models(runtime, &self.registry).await {
                Ok(mut models) => {
                    models.source = catalog.source;
                    return Ok(models);
                }
                Err(error) if error.code != Refusal::Unsupported => return Err(error),
                Err(_) => {}
            }
        }
        if !catalog.recipes.is_empty() {
            let mut models = self.list_cli_recipes(verified, &catalog.recipes).await?;
            models.source = CatalogSource::CliRecipe;
            return Ok(models);
        }
        let reason = if driver_registered {
            CatalogReason::SourceUnsupported
        } else {
            CatalogReason::DriverNotRegistered
        };
        Err(catalog_refusal(CatalogTier::Unavailable, reason))
    }

    async fn list_cli_recipes(
        &self,
        verified: &VerifiedRuntime,
        recipes: &[CliRecipe],
    ) -> Result<ModelCatalog, Refused> {
        crate::catalog::cli::list_cli_recipes(verified, recipes).await
    }

    fn inspect_entry_row(
        &self,
        runtime: &RuntimeHandle,
        binding_id: Option<&str>,
        profile: SessionProfile,
    ) -> Result<ProfileBindingAdaptation, Refused> {
        let verified = self
            .registry
            .resolve(runtime)
            .map_err(|error| error.with_default_stage(FailureStage::Discovery))?;
        let selected_binding = match binding_id {
            Some(id) => {
                if id.trim().is_empty() {
                    return Err(
                        Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Discovery)
                    );
                }
                verified
                    .bindings
                    .iter()
                    .find(|binding| binding.id == id && binding.profiles.contains(&profile))
                    .ok_or_else(|| {
                        Refused::from(Refusal::InvalidInput).with_stage(FailureStage::Discovery)
                    })?
            }
            None => {
                let mut candidates = verified.bindings_for_profile(profile).into_iter();
                let first = candidates.next().ok_or_else(|| {
                    Refused::from(Refusal::Unsupported).with_stage(FailureStage::Discovery)
                })?;
                if self
                    .driver(&first.transport)
                    .is_ok_and(|driver| driver.supported_profiles().contains(&profile))
                {
                    first
                } else {
                    candidates
                        .find(|binding| {
                            self.driver(&binding.transport)
                                .is_ok_and(|driver| driver.supported_profiles().contains(&profile))
                        })
                        .unwrap_or(first)
                }
            }
        };
        let entry = Entry::new(
            verified.entry_id.clone(),
            None,
            None,
            Vec::new(),
            vec![ProfileBinding::new(
                selected_binding.id.clone(),
                selected_binding.profiles.clone(),
                selected_binding.transport.clone(),
            )],
            None,
        );
        let adaptation = crate::classify(&entry, &Discovered::Verified(runtime.clone()), self);
        adaptation
            .profile_bindings
            .into_iter()
            .find(|row| row.binding == selected_binding.id && row.profile == profile)
            .ok_or_else(|| Refused::from(Refusal::Unsupported).with_stage(FailureStage::Discovery))
    }

    /// Returns one unified adaptation row for the first runnable binding owning `profile`,
    /// falling back to the first declared binding when no driver is registered.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` when no
    /// verified binding owns `profile`.
    pub fn inspect_profile(
        &self,
        runtime: &RuntimeHandle,
        profile: SessionProfile,
    ) -> Result<ProfileBindingAdaptation, Refused> {
        self.inspect_entry_row(runtime, None, profile)
    }

    /// Returns one unified adaptation row for the named binding owning `profile`.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `INVALID_INPUT` for a
    /// blank, unknown, or wrong-profile binding id.
    pub fn inspect_profile_binding(
        &self,
        runtime: &RuntimeHandle,
        binding_id: &str,
        profile: SessionProfile,
    ) -> Result<ProfileBindingAdaptation, Refused> {
        self.inspect_entry_row(runtime, Some(binding_id), profile)
    }

    /// Opens a driver session for a registered runtime.
    ///
    /// An empty `options.cwd` inherits [`Self::cwd`].
    ///
    /// # Errors
    /// Returns `INVALID_INPUT` for misplaced options or a bad working directory,
    /// `UNSUPPORTED` for an unsupported profile, mode or override,
    /// `UNKNOWN_RUNTIME` for an unregistered token, or the driver's deterministic refusal.
    pub async fn open_session(
        &self,
        runtime: &RuntimeHandle,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let mut options = options;
        let profile = options.profile;
        let requested_binding = options.binding.clone();
        if options.cwd.as_os_str().is_empty() {
            options.cwd = self.cwd.clone();
        }
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        #[cfg(feature = "tracing")]
        let entry_id = self.entry_id_for(runtime);
        #[cfg(feature = "tracing")]
        let trace_binding = requested_binding
            .as_deref()
            .and_then(|binding| self.canonical_binding_for(runtime, binding));
        let raw_cwd = options.cwd.clone();
        let cwd = match tokio::task::spawn_blocking(move || canonical_cwd(&raw_cwd)).await {
            Ok(Ok(cwd)) => cwd,
            Ok(Err(error)) => {
                let error = error.with_default_stage(FailureStage::SessionNew);
                #[cfg(feature = "tracing")]
                crate::trace_events::emit(
                    "open",
                    entry_id.as_deref(),
                    trace_binding.as_deref(),
                    Some(profile),
                    error.stage(),
                    started.elapsed(),
                    Some(&error.code),
                    None,
                );
                return Err(error);
            }
            Err(error) => {
                let error = Refused::new(
                    Refusal::Internal,
                    format!("cwd canonicalization task failed: {error}"),
                )
                .with_stage(FailureStage::SessionNew);
                #[cfg(feature = "tracing")]
                crate::trace_events::emit(
                    "open",
                    entry_id.as_deref(),
                    trace_binding.as_deref(),
                    Some(profile),
                    error.stage(),
                    started.elapsed(),
                    Some(&error.code),
                    None,
                );
                return Err(error);
            }
        };
        let (binding, driver) =
            match self.resolve_profile_binding(runtime, profile, requested_binding.as_deref()) {
                Ok(resolved) => resolved,
                Err(error) => {
                    let error = error.with_stage(FailureStage::SessionNew);
                    #[cfg(feature = "tracing")]
                    crate::trace_events::emit(
                        "open",
                        entry_id.as_deref(),
                        trace_binding.as_deref(),
                        Some(profile),
                        error.stage(),
                        started.elapsed(),
                        Some(&error.code),
                        None,
                    );
                    return Err(error);
                }
            };
        options.cwd = cwd;
        let binding_id = binding.id;
        let timeout = match crate::contracts::admit(&*driver, &options) {
            Ok(timeout) => timeout,
            Err(error) => {
                #[cfg(feature = "tracing")]
                crate::trace_events::emit(
                    "open",
                    entry_id.as_deref(),
                    Some(&binding_id),
                    Some(profile),
                    error.stage(),
                    started.elapsed(),
                    Some(&error.code),
                    None,
                );
                return Err(error);
            }
        };
        let session = match crate::contracts::hub_open(async {
            driver
                .open_unbounded(runtime, &self.registry, options)
                .await
        })
        .await
        {
            Ok(session) => session,
            Err(error) => {
                let error = error.with_default_stage(FailureStage::SessionNew);
                self.record_open_auth_failure(runtime, &binding_id, &error);
                #[cfg(feature = "tracing")]
                crate::trace_events::emit(
                    "open",
                    entry_id.as_deref(),
                    Some(&binding_id),
                    Some(profile),
                    error.stage(),
                    started.elapsed(),
                    Some(&error.code),
                    None,
                );
                return Err(error);
            }
        };
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "open",
            entry_id.as_deref(),
            Some(&binding_id),
            Some(profile),
            None,
            started.elapsed(),
            None,
            None,
        );
        let inner: Arc<dyn Session> = Arc::from(session);
        let session_id = inner.id().as_str().to_owned();
        let weak = Arc::downgrade(&inner);
        let bounded = BoundedSession::new_shared(inner, timeout)
            .with_auth(
                Arc::clone(&self.host_auth),
                runtime.clone(),
                binding_id.clone(),
            )
            .with_tracker(Arc::clone(&self.sessions), session_id.clone());
        #[cfg(feature = "tracing")]
        let bounded = bounded.with_trace(crate::trace_events::SessionTrace {
            entry_id,
            binding: binding_id,
            profile,
        });
        #[cfg(not(feature = "tracing"))]
        let _ = &binding_id;
        let mut sessions = self.sessions.lock().expect("session tracker poisoned");
        sessions.retain(|_, weak| weak.strong_count() > 0);
        sessions.insert(session_id, weak);
        drop(sessions);
        Ok(Box::new(bounded))
    }

    /// Closes every active session opened through this hub and returns their
    /// aggregated reclaim proof.
    ///
    /// Sessions already closed or dropped are skipped. When any close fails,
    /// every session is still attempted and the first refusal is returned; the
    /// failed sessions remain tracked for a later retry.
    ///
    /// # Errors
    /// Returns the first deterministic close refusal from any active session.
    pub async fn close_all(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let _close_guard = self.close_lock.lock().await;
        let tracked = {
            let mut sessions = self.sessions.lock().expect("session tracker poisoned");
            let snapshot: Vec<(String, Weak<dyn Session>)> = sessions
                .iter()
                .map(|(id, weak)| (id.clone(), weak.clone()))
                .collect();
            let mut live = Vec::new();
            for (id, weak) in snapshot {
                match weak.upgrade() {
                    Some(session) => live.push((id, weak, session)),
                    None => {
                        if sessions
                            .get(&id)
                            .is_some_and(|current| current.ptr_eq(&weak))
                        {
                            sessions.remove(&id);
                        }
                    }
                }
            }
            live
        };
        let mut proofs: Vec<Option<crate::supervise::ReclaimProof>> =
            (0..tracked.len()).map(|_| None).collect();
        let mut first_error: Option<Refused> = None;
        let mut join_set = tokio::task::JoinSet::new();
        let mut pending = HashMap::new();
        for (index, (id, weak, session)) in tracked.into_iter().enumerate() {
            let abort = join_set.spawn(async move { session.close().await });
            pending.insert(abort.id(), (index, id, weak));
        }
        while let Some(joined) = join_set.join_next_with_id().await {
            match joined {
                Ok((task_id, result)) => {
                    let Some((index, id, weak)) = pending.remove(&task_id) else {
                        continue;
                    };
                    match result {
                        Ok(proof) => {
                            let mut sessions =
                                self.sessions.lock().expect("session tracker poisoned");
                            if sessions
                                .get(&id)
                                .is_some_and(|current| current.ptr_eq(&weak))
                            {
                                sessions.remove(&id);
                            }
                            proofs[index] = Some(proof);
                        }
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                }
                Err(error) => {
                    if pending.remove(&error.id()).is_some() && first_error.is_none() {
                        first_error =
                            Some(Refused::new(Refusal::Internal, "session close task failed"));
                    }
                }
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        let proofs: Vec<crate::supervise::ReclaimProof> = proofs.into_iter().flatten().collect();
        let proof = crate::supervise::aggregate_reclaim_proofs(&proofs);
        #[cfg(feature = "tracing")]
        crate::trace_events::emit(
            "close",
            None,
            None,
            None,
            None,
            started.elapsed(),
            None,
            Some(proof.class()),
        );
        Ok(proof)
    }

    /// Opens a session, runs one turn, and always closes the session.
    ///
    /// Returns the turn error if the turn fails and closing succeeds, the close
    /// error if the turn succeeds and closing fails, or `(outcome, proof)`. A
    /// close error after a successful turn is marked as prompt-dispatched. If
    /// both the turn and close fail, the close error is returned with the turn
    /// error retained as message context and source.
    ///
    /// # Errors
    /// Returns any refusal from opening the session, running the turn, or closing it.
    pub async fn run_once(
        &self,
        runtime: &RuntimeHandle,
        options: SessionOptions,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<(TurnOutcome, crate::supervise::ReclaimProof), Refused> {
        let session: Arc<dyn crate::Session> =
            Arc::from(self.open_session(runtime, options).await?);
        let close_guard = crate::ergonomics::CloseGuard::new(session);
        let turn_result = close_guard.session().turn(request, sink).await;
        let close_result = match close_guard.session().close().await {
            Ok(proof) => match crate::supervise::ensure_reclaimed(&proof) {
                Ok(()) => Ok(proof),
                Err(error) => Err(error),
            },
            Err(error) => Err(error.with_default_stage(FailureStage::Reclaim)),
        };
        drop(close_guard.disarm());
        crate::ergonomics::combine_turn_close(turn_result, close_result)
    }
}

struct AuthRecorder {
    host_auth: HostAuthStates,
    runtime: RuntimeHandle,
    binding: String,
}

impl AuthRecorder {
    fn record_failure(&self, error: &Refused) {
        if error.code == Refusal::HostAuthUnavailable {
            self.host_auth
                .lock()
                .expect("host auth registry poisoned")
                .insert(
                    (self.runtime.clone(), self.binding.clone()),
                    HostAuthStatus::Unavailable,
                );
        }
    }

    fn record_success(&self) {
        self.host_auth
            .lock()
            .expect("host auth registry poisoned")
            .insert(
                (self.runtime.clone(), self.binding.clone()),
                HostAuthStatus::Ready,
            );
    }
}

pub(crate) struct BoundedSession {
    inner: Arc<dyn Session>,
    timeout: Option<Duration>,
    admission: tokio::sync::Mutex<()>,
    auth: Option<AuthRecorder>,
    tracker: Option<(SessionTracker, String)>,
    #[cfg(feature = "tracing")]
    trace: Option<crate::trace_events::SessionTrace>,
}

impl BoundedSession {
    pub(crate) fn new(inner: Box<dyn Session>, timeout: Option<Duration>) -> Self {
        Self::new_shared(Arc::from(inner), timeout)
    }

    pub(crate) fn new_shared(inner: Arc<dyn Session>, timeout: Option<Duration>) -> Self {
        Self {
            inner,
            timeout,
            admission: tokio::sync::Mutex::new(()),
            auth: None,
            tracker: None,
            #[cfg(feature = "tracing")]
            trace: None,
        }
    }

    #[cfg(feature = "tracing")]
    pub(crate) fn with_trace(mut self, trace: crate::trace_events::SessionTrace) -> Self {
        self.trace = Some(trace);
        self
    }

    #[cfg(feature = "tracing")]
    fn emit_trace(
        &self,
        operation: &'static str,
        stage: Option<FailureStage>,
        duration: Duration,
        refusal: Option<&Refusal>,
        reclaim: Option<crate::supervise::ReclaimClass>,
    ) {
        if let Some(trace) = &self.trace {
            crate::trace_events::emit(
                operation,
                trace.entry_id.as_deref(),
                Some(&trace.binding),
                Some(trace.profile),
                stage,
                duration,
                refusal,
                reclaim,
            );
        }
    }

    pub(crate) fn with_tracker(mut self, tracker: SessionTracker, id: String) -> Self {
        self.tracker = Some((tracker, id));
        self
    }

    pub(crate) fn with_auth(
        mut self,
        host_auth: HostAuthStates,
        runtime: RuntimeHandle,
        binding: String,
    ) -> Self {
        self.auth = Some(AuthRecorder {
            host_auth,
            runtime,
            binding,
        });
        self
    }

    fn record_auth_failure(&self, error: &Refused) {
        if let Some(auth) = &self.auth {
            auth.record_failure(error);
        }
    }

    fn record_auth_success(&self) {
        if let Some(auth) = &self.auth {
            auth.record_success();
        }
    }

    fn record_auth_outcome(&self, result: &Result<TurnOutcome, Refused>) {
        match result {
            Ok(outcome) if matches!(outcome.stop, StopReason::EndTurn | StopReason::MaxTurns) => {
                self.record_auth_success();
            }
            Ok(_) => {}
            Err(error) => self.record_auth_failure(error),
        }
    }
}

#[async_trait::async_trait]
impl Session for BoundedSession {
    fn as_any(&self) -> &dyn std::any::Any {
        self.inner.as_any()
    }

    fn id(&self) -> SessionHandle {
        self.inner.id()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn resume_token(&self) -> Option<String> {
        self.inner.resume_token()
    }

    fn prompt_dispatched(&self) -> bool {
        self.inner.prompt_dispatched()
    }

    async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
        let models = self
            .inner
            .advertised_models()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        Ok(models
            .into_iter()
            .filter_map(crate::catalog::sanitize_model)
            .collect())
    }

    async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
        let model = self
            .inner
            .current_model()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        Ok(model.and_then(crate::catalog::sanitize_model))
    }

    async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
        crate::contracts::validate_model_switch(&selection)
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))?;
        self.inner
            .set_model(selection)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Catalog))
    }

    async fn steer(&self, prompt: String) -> Result<(), Refused> {
        self.inner
            .steer(prompt)
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PromptDispatch))
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        self.inner.pure_reasoning_support()
    }

    async fn attest(&self) -> Result<Attestation, Refused> {
        let result = self
            .inner
            .attest()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::PreludeSeal));
        match &result {
            Ok(_) => self.record_auth_success(),
            Err(error) => self.record_auth_failure(error),
        }
        result
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = self.turn_inner(request, sink).await.map_err(|error| {
            let stage = if error.prompt_dispatched {
                FailureStage::Stream
            } else if error.code == Refusal::HostAuthUnavailable {
                FailureStage::AuthCheck
            } else {
                FailureStage::PromptDispatch
            };
            error.with_default_stage(stage)
        });
        #[cfg(feature = "tracing")]
        self.emit_trace(
            "turn",
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    async fn cancel(&self) -> Result<(), Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = self
            .inner
            .cancel()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Cancel));
        #[cfg(feature = "tracing")]
        self.emit_trace(
            "cancel",
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            None,
        );
        result
    }

    async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
        #[cfg(feature = "tracing")]
        let started = crate::trace_events::timer();
        let result = self
            .inner
            .close()
            .await
            .map_err(|error| error.with_default_stage(FailureStage::Reclaim));
        if result.is_ok()
            && let Some((tracker, id)) = &self.tracker
        {
            tracker.lock().expect("session tracker poisoned").remove(id);
        }
        #[cfg(feature = "tracing")]
        self.emit_trace(
            "close",
            result.as_ref().err().and_then(Refused::stage),
            started.elapsed(),
            result.as_ref().err().map(|error| &error.code),
            result
                .as_ref()
                .ok()
                .map(crate::supervise::ReclaimProof::class),
        );
        result
    }
}

impl BoundedSession {
    async fn turn_inner(
        &self,
        request: TurnRequest,
        sink: &mut dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        crate::contracts::validate_turn_request(&request)?;
        let deadline = match self.timeout {
            Some(timeout) => {
                let Some(deadline) = tokio::time::Instant::now().checked_add(timeout) else {
                    return Err(Refused::new(
                        Refusal::InvalidInput,
                        "turn timeout overflows monotonic clock",
                    )
                    .with_stage(FailureStage::PromptDispatch));
                };
                Some(deadline)
            }
            None => None,
        };
        let _admission = match deadline {
            Some(deadline) => {
                tokio::select! {
                    biased;
                    guard = self.admission.lock() => guard,
                    () = tokio::time::sleep_until(deadline) => {
                        return Err(
                            Refused::from(Refusal::Timeout)
                                .with_stage(FailureStage::PromptDispatch),
                        );
                    }
                }
            }
            None => self.admission.lock().await,
        };
        let Some(deadline) = deadline else {
            let result = self.inner.turn(request, sink).await;
            self.record_auth_outcome(&result);
            return result;
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(Refused::from(Refusal::Timeout).with_stage(FailureStage::PromptDispatch));
        }
        let turn = self.inner.turn(request, sink);
        tokio::pin!(turn);
        tokio::select! {
            biased;
            result = &mut turn => {
                self.record_auth_outcome(&result);
                result
            }
            () = tokio::time::sleep_until(deadline) => {
                let cancel = self.inner.cancel();
                tokio::pin!(cancel);
                let joined = tokio::time::timeout(CANCEL_JOIN_BUDGET, async {
                    let mut turn_done = false;
                    let mut cancel_done = false;
                    let mut cancel_result = Ok(());
                    let mut turn_result = None;
                    let mut join_turn = false;
                    while !cancel_done || (join_turn && !turn_done) {
                        tokio::select! {
                            result = &mut turn, if !turn_done => {
                                turn_done = true;
                                turn_result = Some(result);
                            }
                            result = &mut cancel, if !cancel_done => {
                                cancel_done = true;
                                match result {
                                    Err(error)
                                        if matches!(
                                            error.code,
                                            Refusal::HandleClosed | Refusal::InvalidInput
                                        ) =>
                                    {
                                        join_turn = true;
                                    }
                                    other => cancel_result = other,
                                }
                            }
                        }
                    }
                    (cancel_result, turn_result)
                })
                .await;
                match joined {
                    Ok((cancel_result, turn_result)) => {
                        let prompt_dispatched = match &turn_result {
                            Some(Err(error)) => error.prompt_dispatched,
                            _ => self.inner.prompt_dispatched(),
                        };
                        if let Some(Err(error)) = turn_result
                            && error.code == Refusal::HostAuthUnavailable
                        {
                            self.record_auth_failure(&error);
                            return Err(error.with_default_stage(FailureStage::AuthCheck));
                        }
                        match cancel_result {
                            Err(error) if error.code != Refusal::Timeout => {
                                let dispatched = error.prompt_dispatched || prompt_dispatched;
                                Err(error
                                    .with_prompt_dispatched(dispatched)
                                    .with_default_stage(FailureStage::Cancel))
                            }
                            _ => Err(Refused::from(Refusal::Timeout)
                                .with_stage(FailureStage::Cancel)
                                .with_prompt_dispatched(prompt_dispatched)),
                        }
                    }
                    Err(_) => Err(Refused::from(Refusal::Timeout)
                        .with_stage(FailureStage::Cancel)
                        .with_prompt_dispatched(self.inner.prompt_dispatched())),
                }
            }
        }
    }
}

fn preserve_trust_error(spec_id: &str, error: Refused) -> Refused {
    let mut wrapped = refusal(error.code, spec_id, &error.message);
    wrapped.source = error.source;
    wrapped.with_default_stage(FailureStage::Trust)
}

fn preserve_untrusted_detail(spec_id: &str, detail: &str) -> Refused {
    if let Some(reason) = crate::handles::TrustFailureReason::from_literal(detail) {
        let mut error = refusal(
            Refusal::UntrustedFile,
            spec_id,
            &format!("file is not trusted: {reason}"),
        );
        error.source = Some(Box::new(reason));
        error.with_stage(FailureStage::Trust)
    } else {
        refusal(
            Refusal::UntrustedFile,
            spec_id,
            "program or shebang interpreter is not a trusted file",
        )
        .with_stage(FailureStage::Trust)
    }
}

fn canonical_entry_id(manifest: &Manifest, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let wanted = trimmed.to_lowercase();
    manifest
        .entries
        .iter()
        .find(|entry| entry.id.trim().to_lowercase() == wanted)
        .or_else(|| manifest.normalize(trimmed))
        .map(|entry| entry.id.clone())
}

fn single_entry_manifest(manifest: &Manifest, entry_id: Option<String>) -> Manifest {
    let entries = manifest
        .entries
        .iter()
        .filter(|entry| entry_id.as_deref().is_some_and(|id| entry.id == id))
        .cloned()
        .collect();
    Manifest::new(manifest.version, entries)
}

/// Maps a transport with no registered driver to an actionable `UNSUPPORTED` refusal.
fn catalog_refusal(tier: CatalogTier, reason: CatalogReason) -> Refused {
    Refused {
        code: Refusal::Unsupported,
        message: format!("model catalog is {} ({})", tier.as_str(), reason.as_str()),
        source: None,
        prompt_dispatched: false,
    }
    .with_stage(FailureStage::Catalog)
}

fn missing_driver(transport: &Transport) -> Refused {
    let feature = match transport {
        Transport::Acp { .. } => Some("acp"),
        Transport::NativeSdk {
            sdk: Sdk::Claude, ..
        } => Some("claude"),
        Transport::NativeSdk {
            sdk: Sdk::Codex, ..
        } => Some("codex"),
        Transport::NativeSdk { sdk: Sdk::Dsh, .. } => Some("dsh"),
        Transport::Rpc { protocol, .. } if protocol == "omp-rpc" => Some("omp-rpc"),
        Transport::Rpc { protocol, .. } if protocol == "pi-rpc" => Some("pi-rpc"),
        Transport::Headless { protocol, .. } if protocol == "omp-headless" => {
            Some("omp-structured-shot")
        }
        Transport::Rpc { .. } | Transport::Headless { .. } => None,
    };
    let message = feature.map_or_else(
        || {
            "no driver registered for transport; enable the Cargo feature for this transport or register_driver".to_owned()
        },
        |feature| {
            format!(
                "no driver registered for transport; enable the Cargo feature `{feature}` or register_driver"
            )
        },
    );
    Refused {
        code: Refusal::Unsupported,
        message,
        source: None,
        prompt_dispatched: false,
    }
}

/// Canonicalizes an effective session working directory; missing or non-directory paths are `INVALID_INPUT`.
///
/// # Errors
/// Returns `INVALID_INPUT` when the path cannot be canonicalized or is not a directory.
pub fn canonical_cwd(cwd: &Path) -> Result<PathBuf, Refused> {
    let cwd = std::fs::canonicalize(cwd)
        .map_err(|_| Refused::from(Refusal::InvalidInput).with_stage(FailureStage::SessionNew))?;
    if !cwd.is_dir() {
        return Err(Refused::from(Refusal::InvalidInput).with_stage(FailureStage::SessionNew));
    }
    Ok(cwd)
}

/// Compares driver identity: the variant plus `sdk` / `protocol`; launch `args` are not identity.
#[must_use]
pub fn same_transport(a: &Transport, b: &Transport) -> bool {
    match (a, b) {
        (Transport::Acp { .. }, Transport::Acp { .. }) => true,
        (Transport::NativeSdk { sdk: x, .. }, Transport::NativeSdk { sdk: y, .. }) => x == y,
        (Transport::Rpc { protocol: x, .. }, Transport::Rpc { protocol: y, .. }) => x == y,
        (Transport::Headless { protocol: x, .. }, Transport::Headless { protocol: y, .. }) => {
            x == y
        }
        _ => false,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::classify;
    use crate::manifest::{CatalogBinding, ProfileBinding};
    use crate::refusal::Refused;
    use crate::{
        CapabilitySupport, CatalogSource, DriverId, HostAuthStatus, ModelCatalog,
        PureReasoningSupport, Refusal, Session, SessionOptions, StructuredShotSupport,
    };

    fn acp_transport() -> Transport {
        Transport::Acp {
            args: vec!["--mode".to_owned(), "acp".to_owned()],
        }
    }

    fn rpc_transport() -> Transport {
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    }

    fn bindings() -> Vec<ProfileBinding> {
        vec![
            ProfileBinding {
                id: "acp".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: acp_transport(),
            },
            ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: rpc_transport(),
            },
        ]
    }

    fn issue(
        registry: &RuntimeRegistry,
        bindings: Vec<ProfileBinding>,
        catalog: Option<CatalogBinding>,
    ) -> RuntimeHandle {
        issue_for(registry, "host", bindings, catalog)
    }

    fn issue_for(
        registry: &RuntimeRegistry,
        entry_id: &str,
        bindings: Vec<ProfileBinding>,
        catalog: Option<CatalogBinding>,
    ) -> RuntimeHandle {
        let verified =
            VerifiedRuntime::verify(entry_id.to_owned(), bindings, catalog, Path::new("/bin/sh"))
                .expect("verify fixture host");
        registry.issue(verified)
    }

    struct StubDriver {
        transport: Transport,
        profiles: Vec<SessionProfile>,
        declared: Capabilities,
        pure_reasoning: PureReasoningSupport,
        structured_shot: StructuredShotSupport,
        catalogs: Vec<CatalogSource>,
        advertises_session_models: bool,
        protocol_has_no_listing: bool,
        open_code: Option<Refusal>,
        probe_auth: HostAuthStatus,
        probe_error: Option<Refusal>,
    }

    impl Default for StubDriver {
        fn default() -> Self {
            Self {
                transport: acp_transport(),
                profiles: vec![SessionProfile::Agentic],
                declared: Capabilities {
                    streaming: true,
                    cancel: true,
                    ..Capabilities::default()
                },
                pure_reasoning: PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
                structured_shot: StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported),
                catalogs: Vec::new(),
                advertises_session_models: false,
                protocol_has_no_listing: false,
                open_code: None,
                probe_auth: HostAuthStatus::Unobserved,
                probe_error: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl Driver for StubDriver {
        fn id(&self) -> DriverId {
            match self.transport {
                Transport::Acp { .. } => DriverId::Acp,
                Transport::Rpc { .. } => DriverId::OmpRpc,
                Transport::Headless { .. } => DriverId::OmpStructuredShot,
                Transport::NativeSdk { .. } => DriverId::Codex,
            }
        }

        fn transport(&self) -> Transport {
            self.transport.clone()
        }

        fn declared(&self) -> Capabilities {
            self.declared
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            self.profiles.clone()
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            self.pure_reasoning
        }

        fn structured_shot_support(&self) -> StructuredShotSupport {
            self.structured_shot
        }

        fn supports_catalog(&self, source: CatalogSource) -> bool {
            self.catalogs.contains(&source)
        }

        fn advertises_session_models(&self) -> bool {
            self.advertises_session_models
        }

        fn protocol_has_no_listing(&self) -> bool {
            self.protocol_has_no_listing
        }

        async fn probe(
            &self,
            runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            if let Some(code) = self.probe_error {
                return Err(Refused {
                    code,
                    message: "stub probe".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                });
            }
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: self.id(),
                profile,
                negotiated: self.declared,
                support: self.support(),
                supported_profiles: self.profiles.clone(),
                pure_reasoning_support: self.pure_reasoning,
                structured_shot_support: self.structured_shot,
                host_auth: self.probe_auth,
                handshake: Duration::ZERO,
            })
        }

        async fn list_models(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ModelCatalog, Refused> {
            let source = self
                .catalogs
                .first()
                .copied()
                .ok_or_else(|| Refused::from(Refusal::Unsupported))?;
            Ok(ModelCatalog::readonly(source, Vec::new(), "stub"))
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            match self.open_code {
                Some(code) => Err(Refused {
                    code,
                    message: "stub open".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }),
                None => Err(Refusal::Unsupported.into()),
            }
        }
    }

    struct ProbeSequenceDriver {
        statuses: std::sync::Mutex<std::collections::VecDeque<HostAuthStatus>>,
    }

    #[async_trait::async_trait]
    impl Driver for ProbeSequenceDriver {
        fn id(&self) -> DriverId {
            DriverId::OmpRpc
        }

        fn transport(&self) -> Transport {
            rpc_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::PureReasoning]
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            PureReasoningSupport::all(CapabilitySupport::Supported)
        }

        async fn probe(
            &self,
            runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            let host_auth = self
                .statuses
                .lock()
                .expect("probe statuses")
                .pop_front()
                .unwrap_or(HostAuthStatus::Unobserved);
            let support = self.support();
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: self.id(),
                profile,
                negotiated: support.to_capabilities(),
                support,
                supported_profiles: self.supported_profiles(),
                pure_reasoning_support: self.pure_reasoning_support(),
                structured_shot_support: self.structured_shot_support(),
                host_auth,
                handshake: Duration::ZERO,
            })
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    struct BindingProbeDriver {
        seen: std::sync::Mutex<Vec<Option<String>>>,
    }

    #[async_trait::async_trait]
    impl Driver for BindingProbeDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            acp_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn probe_binding(
            &self,
            runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
            binding_id: Option<&str>,
        ) -> Result<ProbeReport, Refused> {
            self.seen
                .lock()
                .expect("seen bindings")
                .push(binding_id.map(str::to_owned));
            let support = self.support();
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: self.id(),
                profile,
                negotiated: support.to_capabilities(),
                support,
                supported_profiles: self.supported_profiles(),
                pure_reasoning_support: self.pure_reasoning_support(),
                structured_shot_support: self.structured_shot_support(),
                host_auth: if binding_id == Some("second") {
                    HostAuthStatus::Ready
                } else {
                    HostAuthStatus::Unobserved
                },
                handshake: Duration::ZERO,
            })
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    struct ReadyDriver {
        id: DriverId,
        transport: Transport,
    }

    #[async_trait::async_trait]
    impl Driver for ReadyDriver {
        fn id(&self) -> DriverId {
            self.id
        }

        fn transport(&self) -> Transport {
            self.transport.clone()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![
                SessionProfile::Agentic,
                SessionProfile::PureReasoning,
                SessionProfile::StructuredShot,
            ]
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            PureReasoningSupport::all(CapabilitySupport::Supported)
        }

        fn structured_shot_support(&self) -> StructuredShotSupport {
            StructuredShotSupport::all(CapabilitySupport::Supported)
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Ok(Box::new(ReadySession))
        }
    }

    struct ReadySession;

    #[async_trait::async_trait]
    impl Session for ReadySession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    struct AttestationDriver {
        attestation_error: Option<Refusal>,
    }

    #[async_trait::async_trait]
    impl Driver for AttestationDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            acp_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Ok(Box::new(AttestationSession {
                attestation_error: self.attestation_error,
            }))
        }
    }

    struct AttestationSession {
        attestation_error: Option<Refusal>,
    }

    #[async_trait::async_trait]
    impl Session for AttestationSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            match self.attestation_error {
                Some(code) => Err(Refused {
                    code,
                    message: "stub attestation".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }),
                None => Ok(Attestation {
                    session: None,
                    models: None,
                }),
            }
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

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    fn acp_driver(open_code: Option<Refusal>) -> StubDriver {
        StubDriver {
            open_code,
            ..StubDriver::default()
        }
    }

    fn rpc_driver(open_code: Option<Refusal>) -> StubDriver {
        StubDriver {
            transport: rpc_transport(),
            profiles: vec![SessionProfile::PureReasoning],
            pure_reasoning: PureReasoningSupport::all(CapabilitySupport::Supported),
            catalogs: vec![CatalogSource::OmpRpcAvailableModels],
            open_code,
            ..StubDriver::default()
        }
    }

    #[tokio::test]
    async fn public_operations_carry_real_stages() {
        let hub = AgentsHub::new();
        let error = hub
            .runtime_handle("missing-runtime")
            .expect_err("unissued token must refuse");
        assert_eq!(error.code, Refusal::UnknownRuntime);
        assert_eq!(error.stage(), Some(FailureStage::Discovery));

        let dir = tempfile::tempdir().expect("temp dir");
        let verified = VerifiedRuntime::verify(
            "host".to_owned(),
            vec![ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp { args: Vec::new() },
            )],
            None,
            Path::new("/bin/sh"),
        )
        .expect("verify fixture host");
        let runtime = hub.registry().issue(verified);
        let error = hub
            .open_session(
                &runtime,
                SessionOptions::new(dir.path()).with_profile(SessionProfile::PureReasoning),
            )
            .await
            .err()
            .expect("unsupported profile must refuse");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.stage(), Some(FailureStage::SessionNew));
    }

    #[tokio::test]
    async fn probe_binding_forwards_binding_id_and_records_per_binding_host_auth() {
        let driver = Arc::new(BindingProbeDriver {
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let hub = AgentsHub::with_drivers(vec![driver.clone()], std::env::temp_dir());
        let bindings = vec![
            ProfileBinding::new(
                "first".to_owned(),
                vec![SessionProfile::Agentic],
                acp_transport(),
            ),
            ProfileBinding::new(
                "second".to_owned(),
                vec![SessionProfile::Agentic],
                acp_transport(),
            ),
        ];
        let runtime = issue(&hub.registry, bindings, None);
        let report = hub
            .probe_for_binding(&runtime, "second", SessionProfile::Agentic)
            .await
            .expect("probe named binding");
        assert_eq!(report.host_auth, HostAuthStatus::Ready);
        assert_eq!(
            *driver.seen.lock().expect("seen bindings"),
            vec![Some("second".to_owned())]
        );
        assert_eq!(
            hub.host_auth_status_for_binding(&runtime, "second", SessionProfile::Agentic)
                .expect("second binding auth"),
            HostAuthStatus::Ready
        );
        assert_eq!(
            hub.host_auth_status_for_binding(&runtime, "first", SessionProfile::Agentic)
                .expect("first binding auth"),
            HostAuthStatus::Unobserved
        );
        for binding_id in ["missing", "  "] {
            assert_eq!(
                hub.probe_for_binding(&runtime, binding_id, SessionProfile::Agentic)
                    .await
                    .expect_err("invalid binding id refuses")
                    .code,
                Refusal::InvalidInput
            );
        }
    }

    #[tokio::test]
    async fn probe_binding_default_forwards_to_probe() {
        let mut driver = rpc_driver(None);
        driver.probe_auth = HostAuthStatus::Ready;
        let registry = RuntimeRegistry::new();
        let runtime = issue(&registry, bindings(), None);
        let report = driver
            .probe_binding(
                &runtime,
                &registry,
                SessionProfile::PureReasoning,
                Some("pure_reasoning"),
            )
            .await
            .expect("default probe_binding forwarding");
        assert_eq!(report.driver, DriverId::OmpRpc);
        assert_eq!(report.host_auth, HostAuthStatus::Ready);
    }

    #[tokio::test]
    async fn auth_dependent_turn_success_records_host_auth_across_drivers() {
        for (id, transport, profile, binding) in [
            (
                DriverId::Acp,
                Transport::Acp { args: Vec::new() },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::Claude,
                Transport::NativeSdk {
                    sdk: Sdk::Claude,
                    args: Vec::new(),
                },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::Codex,
                Transport::NativeSdk {
                    sdk: Sdk::Codex,
                    args: Vec::new(),
                },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::Dsh,
                Transport::NativeSdk {
                    sdk: Sdk::Dsh,
                    args: Vec::new(),
                },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::OmpRpc,
                Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::OmpStructuredShot,
                Transport::Headless {
                    protocol: "omp-headless".to_owned(),
                    args: Vec::new(),
                },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::PiRpc,
                Transport::Rpc {
                    protocol: "pi-rpc".to_owned(),
                    args: Vec::new(),
                },
                SessionProfile::Agentic,
                "agentic",
            ),
            (
                DriverId::OmpRpc,
                Transport::Rpc {
                    protocol: "omp-rpc".to_owned(),
                    args: Vec::new(),
                },
                SessionProfile::PureReasoning,
                "pure_reasoning",
            ),
            (
                DriverId::OmpStructuredShot,
                Transport::Headless {
                    protocol: "omp-headless".to_owned(),
                    args: Vec::new(),
                },
                SessionProfile::StructuredShot,
                "structured_shot",
            ),
        ] {
            let hub = AgentsHub::with_drivers(
                vec![Arc::new(ReadyDriver {
                    id,
                    transport: transport.clone(),
                })],
                std::env::temp_dir(),
            );
            let verified = VerifiedRuntime::verify(
                "host".to_owned(),
                vec![ProfileBinding::new(
                    binding.to_owned(),
                    vec![profile],
                    transport,
                )],
                None,
                Path::new("/bin/sh"),
            )
            .expect("verify fixture host");
            let runtime = hub.registry().issue(verified);
            let session = hub
                .open_session(
                    &runtime,
                    SessionOptions::new(std::env::temp_dir()).with_profile(profile),
                )
                .await
                .expect("open ready session");
            assert_eq!(
                hub.host_auth_status_for(&runtime, profile)
                    .expect("initial auth state"),
                HostAuthStatus::Unobserved,
                "{id:?} {profile:?}"
            );
            let mut sink = Vec::new();
            let request = match profile {
                SessionProfile::Agentic => TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                SessionProfile::PureReasoning => TurnRequest::PureReasoning(
                    crate::PureReasoning::new(
                        crate::Destination::new(
                            "fixture".to_owned(),
                            "fixture-model".to_owned(),
                            "fixture-api".to_owned(),
                            "https://fixture.invalid".to_owned(),
                        ),
                        "hello".to_owned(),
                        serde_json::json!({"type": "object"}),
                    )
                    .expect("pure reasoning request"),
                ),
                SessionProfile::StructuredShot => TurnRequest::StructuredShot(
                    crate::StructuredShotTask::new("hello", serde_json::json!({"type": "object"})),
                ),
            };
            let outcome = session
                .turn(request, &mut sink)
                .await
                .expect("successful ready turn");
            assert_eq!(outcome.stop, StopReason::EndTurn, "{id:?} {profile:?}");
            assert_eq!(
                hub.host_auth_status_for(&runtime, profile)
                    .expect("ready auth state"),
                HostAuthStatus::Ready,
                "{id:?} {profile:?}"
            );
        }
    }

    #[tokio::test]
    async fn public_probe_preserves_observed_host_auth_on_later_unobserved() {
        for observed in [HostAuthStatus::Ready, HostAuthStatus::Unavailable] {
            let hub = AgentsHub::with_drivers(
                vec![Arc::new(ProbeSequenceDriver {
                    statuses: std::sync::Mutex::new(std::collections::VecDeque::from([
                        observed,
                        HostAuthStatus::Unobserved,
                    ])),
                })],
                std::env::temp_dir(),
            );
            let runtime = issue(&hub.registry, bindings(), None);
            assert_eq!(
                hub.host_auth_status_for(&runtime, SessionProfile::PureReasoning)
                    .expect("initial auth state"),
                HostAuthStatus::Unobserved
            );

            let first = hub
                .probe_for(&runtime, SessionProfile::PureReasoning)
                .await
                .expect("observed probe");
            assert_eq!(first.host_auth, observed);
            assert_eq!(
                hub.host_auth_status_for(&runtime, SessionProfile::PureReasoning)
                    .expect("observed auth state"),
                observed
            );

            let second = hub
                .probe_for(&runtime, SessionProfile::PureReasoning)
                .await
                .expect("unobserved probe");
            assert_eq!(second.host_auth, HostAuthStatus::Unobserved);
            assert_eq!(
                hub.host_auth_status_for(&runtime, SessionProfile::PureReasoning)
                    .expect("preserved auth state"),
                observed
            );
        }
    }

    #[tokio::test]
    async fn attestation_records_public_host_auth_status() {
        for (attestation_error, expected) in [
            (None, HostAuthStatus::Ready),
            (
                Some(Refusal::HostAuthUnavailable),
                HostAuthStatus::Unavailable,
            ),
        ] {
            let hub = AgentsHub::with_drivers(
                vec![Arc::new(AttestationDriver { attestation_error })],
                std::env::temp_dir(),
            );
            let runtime = issue(&hub.registry, bindings(), None);
            let session = hub
                .open_session(
                    &runtime,
                    SessionOptions::new(std::env::temp_dir()).with_profile(SessionProfile::Agentic),
                )
                .await
                .expect("open attestation session");
            assert_eq!(
                hub.host_auth_status_for(&runtime, SessionProfile::Agentic)
                    .expect("initial auth state"),
                HostAuthStatus::Unobserved
            );

            let result = session.attest().await;
            match attestation_error {
                None => assert!(result.is_ok()),
                Some(code) => assert_eq!(result.expect_err("auth attestation refuses").code, code),
            }
            assert_eq!(
                hub.host_auth_status_for(&runtime, SessionProfile::Agentic)
                    .expect("attestation auth state"),
                expected
            );
        }
    }

    #[tokio::test]
    async fn host_auth_cache_defaults_unobserved_and_tracks_probe_evidence_per_runtime() {
        let mut driver = rpc_driver(None);
        driver.probe_auth = HostAuthStatus::Ready;
        let hub = AgentsHub::with_drivers(vec![Arc::new(driver)], std::env::temp_dir());
        let runtime = issue(&hub.registry, bindings(), None);
        let other_runtime = issue_for(&hub.registry, "other-host", bindings(), None);
        let entry = Entry {
            id: "omp".to_owned(),
            display_name: None,
            homepage: None,
            login_hint: None,
            install_hint: None,
            command: Some("omp".to_owned()),
            aliases: Vec::new(),
            bindings: vec![ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: rpc_transport(),
            }],
            catalog: None,
        };
        let before = classify(&entry, &Discovered::Verified(runtime.clone()), &hub);
        assert_eq!(
            before.profile_bindings[0].host_auth,
            HostAuthStatus::Unobserved
        );
        assert_eq!(
            hub.supported_profiles(&runtime).expect("profiles"),
            vec![SessionProfile::PureReasoning]
        );
        assert_eq!(
            hub.structured_shot_support_for(&runtime, SessionProfile::PureReasoning)
                .expect("structured support"),
            StructuredShotSupport::all(CapabilitySupport::ProtocolUnsupported)
        );

        let report = hub
            .probe_for(&runtime, SessionProfile::PureReasoning)
            .await
            .expect("authenticated probe");
        assert_eq!(report.host_auth, HostAuthStatus::Ready);
        assert_eq!(
            hub.host_auth_status_for(&runtime, SessionProfile::PureReasoning)
                .expect("cached auth"),
            HostAuthStatus::Ready
        );
        assert_eq!(
            hub.host_auth_status_for(&other_runtime, SessionProfile::PureReasoning)
                .expect("other runtime auth"),
            HostAuthStatus::Unobserved
        );
        let after = classify(&entry, &Discovered::Verified(runtime.clone()), &hub);
        assert_eq!(after.profile_bindings[0].host_auth, HostAuthStatus::Ready);
    }

    #[tokio::test]
    async fn host_auth_cache_records_only_explicit_auth_failures() {
        let mut auth_driver = rpc_driver(None);
        auth_driver.probe_error = Some(Refusal::HostAuthUnavailable);
        let auth_hub = AgentsHub::with_drivers(vec![Arc::new(auth_driver)], std::env::temp_dir());
        let auth_runtime = issue(&auth_hub.registry, bindings(), None);
        assert_eq!(
            auth_hub
                .probe_for(&auth_runtime, SessionProfile::PureReasoning)
                .await
                .expect_err("auth probe refuses")
                .code,
            Refusal::HostAuthUnavailable
        );
        assert_eq!(
            auth_hub
                .host_auth_status_for(&auth_runtime, SessionProfile::PureReasoning)
                .expect("auth state"),
            HostAuthStatus::Unavailable
        );

        let mut generic_driver = rpc_driver(None);
        generic_driver.probe_error = Some(Refusal::ProtocolError);
        let generic_hub =
            AgentsHub::with_drivers(vec![Arc::new(generic_driver)], std::env::temp_dir());
        let generic_runtime = issue(&generic_hub.registry, bindings(), None);
        assert_eq!(
            generic_hub
                .probe_for(&generic_runtime, SessionProfile::PureReasoning)
                .await
                .expect_err("generic probe refuses")
                .code,
            Refusal::ProtocolError
        );
        assert_eq!(
            generic_hub
                .host_auth_status_for(&generic_runtime, SessionProfile::PureReasoning)
                .expect("generic auth state"),
            HostAuthStatus::Unobserved
        );

        let open_hub = AgentsHub::with_drivers(
            vec![Arc::new(rpc_driver(Some(Refusal::HostAuthUnavailable)))],
            std::env::temp_dir(),
        );
        let open_runtime = issue(&open_hub.registry, bindings(), None);
        let cwd = tempfile::tempdir().expect("cwd");
        assert_eq!(
            open_hub
                .open_session(
                    &open_runtime,
                    SessionOptions::new(cwd.path()).with_profile(SessionProfile::PureReasoning),
                )
                .await
                .err()
                .expect("auth open refuses")
                .code,
            Refusal::HostAuthUnavailable
        );
        assert_eq!(
            open_hub
                .host_auth_status_for(&open_runtime, SessionProfile::PureReasoning)
                .expect("open auth state"),
            HostAuthStatus::Unavailable
        );
    }

    #[tokio::test]
    async fn hub_list_models_refusals_name_only_tier_and_reason() {
        let plain_hub = AgentsHub::with_drivers(
            vec![Arc::new(acp_driver(None)), Arc::new(rpc_driver(None))],
            std::env::temp_dir(),
        );
        let plain = issue(&plain_hub.registry, bindings(), None);
        let error = plain_hub.list_models(&plain).await.expect_err("no catalog");
        assert_eq!(error.code, Refusal::Unsupported);
        assert_eq!(error.message, "model catalog is unavailable (no_recipe)");

        let mut advertised = rpc_driver(None);
        advertised.advertises_session_models = true;
        let advertised_hub =
            AgentsHub::with_drivers(vec![Arc::new(advertised)], std::env::temp_dir());
        let advertised_runtime = issue(&advertised_hub.registry, bindings(), None);
        let error = advertised_hub
            .list_models(&advertised_runtime)
            .await
            .expect_err("session advertised");
        assert_eq!(
            error.message,
            "model catalog is session_advertised (no_recipe)"
        );

        let mut no_listing = rpc_driver(None);
        no_listing.protocol_has_no_listing = true;
        let no_listing_hub =
            AgentsHub::with_drivers(vec![Arc::new(no_listing)], std::env::temp_dir());
        let no_listing_runtime = issue(&no_listing_hub.registry, bindings(), None);
        let error = no_listing_hub
            .list_models(&no_listing_runtime)
            .await
            .expect_err("protocol has no listing");
        assert_eq!(
            error.message,
            "model catalog is unavailable (protocol_has_no_listing)"
        );

        let acp_only =
            AgentsHub::with_drivers(vec![Arc::new(acp_driver(None))], std::env::temp_dir());
        let missing_driver = issue(
            &acp_only.registry,
            bindings(),
            Some(CatalogBinding::new(
                "pure_reasoning".to_owned(),
                CatalogSource::CodexModelList,
            )),
        );
        let error = acp_only
            .list_models(&missing_driver)
            .await
            .expect_err("driver missing");
        assert_eq!(
            error.message,
            "model catalog is unavailable (driver_not_registered)"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hub_list_models_revalidates_binary_before_cli_binding() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let executable = dir.path().join("catalog-host");
        std::fs::write(
            &executable,
            "#!/bin/sh\nprintf 'ran\\n' > \"${0%/*}/executed\"\nprintf 'model-a\\n'\n",
        )
        .expect("write fixture");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        let catalog = Some(
            CatalogBinding::new("pure_reasoning".to_owned(), CatalogSource::CliRecipe)
                .with_recipes(vec![
                    CliRecipe::new(
                        vec!["models".to_owned()],
                        crate::manifest::CatalogParser::FlatModelLines,
                    )
                    .with_provider_kind(crate::ProviderKind::HostManaged),
                ]),
        );
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(acp_driver(None)), Arc::new(rpc_driver(None))],
            std::env::temp_dir(),
        );
        let runtime = hub.registry.issue(
            VerifiedRuntime::verify("host".to_owned(), bindings(), catalog, &executable)
                .expect("verify fixture host"),
        );
        let models = hub.list_models(&runtime).await.expect("trusted catalog");
        assert_eq!(models.source, CatalogSource::CliRecipe);
        assert_eq!(models.providers[0].models[0].model_id, "model-a");
        let marker = dir.path().join("executed");
        assert!(marker.exists(), "trusted fixture ran");
        std::fs::remove_file(&marker).expect("reset marker");

        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o777))
            .expect("relax fixture permissions");
        let error = hub
            .list_models(&runtime)
            .await
            .expect_err("permission-relaxed binary must be refused");
        assert_eq!(error.code, Refusal::UntrustedFile);
        assert!(!marker.exists(), "untrusted binary must not execute");

        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("restore fixture permissions");
        std::fs::write(&executable, "#!/bin/sh\nprintf 'tampered\\n'\n").expect("tamper fixture");
        let error = hub
            .list_models(&runtime)
            .await
            .expect_err("tampered binary must be refused");
        assert_eq!(error.code, Refusal::UntrustedFile);
    }

    struct CancelRaceSession {
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
        signal: std::sync::Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl Session for CancelRaceSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            if !self.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                self.signal.notified().await;
            }
            Err(Refusal::HostAuthUnavailable.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.signal.notify_one();
            Err(Refusal::HandleClosed.into())
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[tokio::test]
    async fn bounded_session_cancel_race_preserves_host_auth_unavailable() {
        let host_auth: HostAuthStates = Arc::new(Mutex::new(HashMap::new()));
        let runtime = RuntimeHandle::mint();
        let session = BoundedSession::new(
            Box::new(CancelRaceSession {
                cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                signal: Arc::new(tokio::sync::Notify::new()),
            }),
            Some(Duration::from_millis(20)),
        )
        .with_auth(
            Arc::clone(&host_auth),
            runtime.clone(),
            "agentic".to_owned(),
        );
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "race".to_owned(),
                },
                &mut (),
            )
            .await
            .expect_err("cancel race must preserve the turn error");
        assert_eq!(error.code, Refusal::HostAuthUnavailable);
        assert_eq!(
            host_auth
                .lock()
                .expect("host auth")
                .get(&(runtime, "agentic".to_owned())),
            Some(&HostAuthStatus::Unavailable)
        );
    }

    struct AdvertisedModelsSession {
        advertised: Vec<ModelInfo>,
        current: Option<ModelInfo>,
    }

    #[async_trait::async_trait]
    impl Session for AdvertisedModelsSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn advertised_models(&self) -> Result<Vec<ModelInfo>, Refused> {
            Ok(self.advertised.clone())
        }

        async fn current_model(&self) -> Result<Option<ModelInfo>, Refused> {
            Ok(self.current.clone())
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

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[tokio::test]
    async fn bounded_session_sanitizes_advertised_and_current_models() {
        let unsafe_model = ModelInfo::new(
            "safe-model".to_owned(),
            Some("bad api value".to_owned()),
            Some("https://user:pass@gateway.example/v1".to_owned()),
        )
        .with_provider(Some(crate::ProviderInfo::HOST_MANAGED_ID.to_owned()))
        .with_display_name(Some("/Users/alice/.config/app".to_owned()))
        .with_description(Some("../..".to_owned()))
        .with_capabilities(vec!["chat".to_owned(), "api_key".to_owned()])
        .with_default_reasoning_effort(Some("secret".to_owned()));
        let session = BoundedSession::new(
            Box::new(AdvertisedModelsSession {
                advertised: vec![
                    ModelInfo::new("bad model".to_owned(), None, None),
                    unsafe_model.clone(),
                ],
                current: Some(unsafe_model),
            }),
            None,
        );
        let advertised = session
            .advertised_models()
            .await
            .expect("advertised models");
        assert_eq!(advertised.len(), 1);
        assert_eq!(advertised[0].model_id, "safe-model");
        assert!(advertised[0].provider.is_none());
        assert!(advertised[0].api.is_none());
        assert!(advertised[0].base_url.is_none());
        assert!(advertised[0].display_name.is_none());
        assert!(advertised[0].description.is_none());
        assert_eq!(advertised[0].capabilities, vec!["chat"]);
        assert!(advertised[0].default_reasoning_effort.is_none());

        let current = session
            .current_model()
            .await
            .expect("current model")
            .expect("sanitized current model");
        assert_eq!(current.model_id, "safe-model");
        assert!(current.provider.is_none());
        assert!(current.api.is_none());
        assert!(current.base_url.is_none());
        assert!(current.display_name.is_none());
        assert!(current.description.is_none());

        let invalid_current = BoundedSession::new(
            Box::new(AdvertisedModelsSession {
                advertised: Vec::new(),
                current: Some(ModelInfo::new("https://host/v1".to_owned(), None, None)),
            }),
            None,
        );
        assert!(
            invalid_current
                .current_model()
                .await
                .expect("invalid current model drops")
                .is_none()
        );
    }

    #[tokio::test]
    async fn bounded_session_validates_and_forwards_set_model() {
        let session = BoundedSession::new(
            Box::new(AdvertisedModelsSession {
                advertised: Vec::new(),
                current: None,
            }),
            None,
        );
        assert_eq!(
            session
                .set_model(ModelSelection::new("safe-model"))
                .await
                .expect_err("default set_model is unsupported")
                .code,
            Refusal::Unsupported
        );
        assert_eq!(
            session
                .set_model(ModelSelection::new("bad model"))
                .await
                .expect_err("unsafe model id")
                .code,
            Refusal::InvalidInput
        );
        assert_eq!(
            session
                .set_model(
                    ModelSelection::new("safe-model")
                        .with_service_tier(Some("bad tier".to_owned()))
                )
                .await
                .expect_err("unsafe service tier")
                .code,
            Refusal::InvalidInput
        );
    }

    struct CapturingModelSwitchSession {
        captured: Arc<std::sync::Mutex<Option<ModelSelection>>>,
    }

    #[async_trait::async_trait]
    impl Session for CapturingModelSwitchSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn set_model(&self, selection: ModelSelection) -> Result<(), Refused> {
            *self.captured.lock().expect("captured selection") = Some(selection);
            Ok(())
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

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[tokio::test]
    async fn bounded_session_forwards_slash_model_id() {
        let captured = Arc::new(std::sync::Mutex::new(None));
        let session = BoundedSession::new(
            Box::new(CapturingModelSwitchSession {
                captured: Arc::clone(&captured),
            }),
            None,
        );
        let selection = ModelSelection::new("alibaba/deepseek-v4-flash-0731");
        session
            .set_model(selection.clone())
            .await
            .expect("slash model id forwarded");
        assert_eq!(
            captured.lock().expect("captured selection").as_ref(),
            Some(&selection)
        );
    }

    #[test]
    fn invalidate_clears_matching_host_auth_entries() {
        let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        let runtime = issue(&hub.registry, bindings(), None);
        let other = issue_for(&hub.registry, "other-host", bindings(), None);
        hub.record_host_auth(&runtime, "acp", HostAuthStatus::Unavailable);
        hub.record_host_auth(&runtime, "pure_reasoning", HostAuthStatus::Ready);
        hub.record_host_auth(&other, "acp", HostAuthStatus::Ready);
        let poison = Arc::clone(&hub.host_auth);
        let _ = std::thread::spawn(move || {
            let _guard = poison.lock().expect("host auth");
            panic!("poison host auth");
        })
        .join();
        hub.registry().invalidate(&runtime);
        let map = hub
            .host_auth
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(!map.keys().any(|(handle, _)| handle == &runtime));
        assert_eq!(map.len(), 1);
        assert!(map.contains_key(&(other, "acp".to_owned())));
    }

    struct CloseFailureSession {
        turn_fails: bool,
    }

    #[async_trait::async_trait]
    impl Session for CloseFailureSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            if self.turn_fails {
                Err(Refused::from(Refusal::Timeout).with_prompt_dispatched(true))
            } else {
                Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                })
            }
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::ReclaimUnverified.into())
        }
    }

    struct CloseFailureDriver {
        transport: Transport,
        turn_fails: bool,
    }

    #[async_trait::async_trait]
    impl Driver for CloseFailureDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            self.transport.clone()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Ok(Box::new(CloseFailureSession {
                turn_fails: self.turn_fails,
            }))
        }
    }

    #[tokio::test]
    async fn run_once_preserves_prompt_dispatched_when_close_fails() {
        for (turn_fails, label) in [
            (true, "both turn and close fail"),
            (false, "close fails after successful turn"),
        ] {
            let hub = AgentsHub::with_drivers(
                vec![Arc::new(CloseFailureDriver {
                    transport: acp_transport(),
                    turn_fails,
                })],
                std::env::temp_dir(),
            );
            let runtime = issue(hub.registry(), bindings(), None);
            let error = hub
                .run_once(
                    &runtime,
                    SessionOptions::new(std::env::temp_dir()),
                    TurnRequest::Agentic {
                        prompt: "prompt".to_owned(),
                    },
                    &mut (),
                )
                .await
                .expect_err(label);
            assert_eq!(error.code, Refusal::ReclaimUnverified, "{label}");
            assert!(error.prompt_dispatched, "{label}");
        }
    }

    struct TruthSession {
        dispatched: bool,
        settle_with: Option<bool>,
        signal: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl Session for TruthSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        fn prompt_dispatched(&self) -> bool {
            self.dispatched
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            self.signal.notified().await;
            match self.settle_with {
                Some(prompt_dispatched) => {
                    Err(Refused::from(Refusal::Timeout).with_prompt_dispatched(prompt_dispatched))
                }
                None => std::future::pending().await,
            }
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.signal.notify_one();
            if self.settle_with.is_some() {
                Err(Refusal::HandleClosed.into())
            } else {
                Ok(())
            }
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    struct PlainTurnFailureSession {
        prompt_dispatched: bool,
    }

    #[async_trait::async_trait]
    impl Session for PlainTurnFailureSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            Err(Refused::from(Refusal::Unsupported).with_prompt_dispatched(self.prompt_dispatched))
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Ok(crate::supervise::ReclaimProof::new(
                None,
                crate::supervise::ReclaimReason::Shutdown,
                crate::supervise::LeaderExit::Exited,
                crate::supervise::TreeExit::Gone,
                crate::supervise::AbortObservation::NotRequested,
                crate::supervise::Cleanup::NotNeeded,
            ))
        }
    }

    struct PlainTurnFailureDriver {
        prompt_dispatched: bool,
    }

    #[async_trait::async_trait]
    impl Driver for PlainTurnFailureDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            acp_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Ok(Box::new(PlainTurnFailureSession {
                prompt_dispatched: self.prompt_dispatched,
            }))
        }
    }

    #[tokio::test]
    async fn bounded_session_turn_stages_plain_refusals() {
        for (prompt_dispatched, expected) in [
            (false, FailureStage::PromptDispatch),
            (true, FailureStage::Stream),
        ] {
            for timeout in [None, Some(Duration::from_secs(5))] {
                let session = BoundedSession::new(
                    Box::new(PlainTurnFailureSession { prompt_dispatched }),
                    timeout,
                );
                let error = session
                    .turn(
                        TurnRequest::Agentic {
                            prompt: "plain".to_owned(),
                        },
                        &mut (),
                    )
                    .await
                    .expect_err("plain turn refusal");
                assert_eq!(error.code, Refusal::Unsupported);
                assert_eq!(error.stage(), Some(expected));
            }
        }
    }

    #[tokio::test]
    async fn run_once_stages_custom_session_turn_refusals() {
        for (prompt_dispatched, expected) in [
            (false, FailureStage::PromptDispatch),
            (true, FailureStage::Stream),
        ] {
            let hub = AgentsHub::with_drivers(
                vec![Arc::new(PlainTurnFailureDriver { prompt_dispatched })],
                std::env::temp_dir(),
            );
            let runtime = issue(hub.registry(), bindings(), None);
            let error = hub
                .run_once(
                    &runtime,
                    SessionOptions::new(std::env::temp_dir()),
                    TurnRequest::Agentic {
                        prompt: "plain".to_owned(),
                    },
                    &mut (),
                )
                .await
                .expect_err("turn refusal");
            assert_eq!(error.code, Refusal::Unsupported);
            assert_eq!(error.stage(), Some(expected));
        }
    }

    struct PlainCancelFailureSession;

    #[async_trait::async_trait]
    impl Session for PlainCancelFailureSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            std::future::pending().await
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Err(Refusal::SpawnFailed.into())
        }

        async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    #[tokio::test]
    async fn bounded_session_timeout_stages_plain_cancel_refusals() {
        let session = BoundedSession::new(
            Box::new(PlainCancelFailureSession),
            Some(Duration::from_millis(20)),
        );
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "cancel".to_owned(),
                },
                &mut (),
            )
            .await
            .expect_err("cancel refusal");
        assert_eq!(error.code, Refusal::SpawnFailed);
        assert_eq!(error.stage(), Some(FailureStage::Cancel));
    }

    #[tokio::test]
    async fn bounded_timeout_prompt_dispatched_follows_turn_error_and_inner_state() {
        for (dispatched, settle_with, expected) in [
            (false, Some(false), false),
            (true, Some(true), true),
            (false, None, false),
            (true, None, true),
        ] {
            let session = BoundedSession::new(
                Box::new(TruthSession {
                    dispatched,
                    settle_with,
                    signal: Arc::new(tokio::sync::Notify::new()),
                }),
                Some(Duration::from_millis(20)),
            );
            let error = session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "truth".to_owned(),
                    },
                    &mut (),
                )
                .await
                .expect_err("bounded turn must time out");
            assert_eq!(error.code, Refusal::Timeout);
            assert_eq!(
                error.prompt_dispatched, expected,
                "dispatched={dispatched} settle={settle_with:?}"
            );
        }
    }

    #[tokio::test]
    async fn close_all_prunes_dead_weak_session_entries() {
        let hub = AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        let weak = {
            let session: Arc<dyn Session> = Arc::new(PlainCancelFailureSession);
            let id = session.id().as_str().to_owned();
            let weak = Arc::downgrade(&session);
            hub.sessions
                .lock()
                .expect("session tracker poisoned")
                .insert(id, weak.clone());
            weak
        };
        assert_eq!(weak.strong_count(), 0);
        assert_eq!(
            hub.sessions.lock().expect("session tracker poisoned").len(),
            1
        );
        let proof = hub.close_all().await.expect("empty close_all");
        assert!(
            hub.sessions
                .lock()
                .expect("session tracker poisoned")
                .is_empty(),
            "close_all must prune dead weak entries"
        );
        assert_eq!(proof.pgid, None);
        assert_eq!(proof.tree_exit, crate::supervise::TreeExit::Gone);
        assert_eq!(proof.cleanup, crate::supervise::Cleanup::NotNeeded);
        assert_eq!(proof.class(), crate::supervise::ReclaimClass::Reclaimed);
    }

    #[test]
    fn bounded_session_max_turns_marks_host_auth_ready() {
        let host_auth: HostAuthStates = Arc::new(Mutex::new(HashMap::new()));
        let runtime = RuntimeHandle::mint();
        let binding = "agentic".to_owned();
        let session = BoundedSession::new(Box::new(PlainCancelFailureSession), None).with_auth(
            Arc::clone(&host_auth),
            runtime.clone(),
            binding.clone(),
        );
        session.record_auth_outcome(&Ok(TurnOutcome {
            stop: StopReason::MaxTurns,
            usage: None,
        }));
        assert_eq!(
            host_auth
                .lock()
                .expect("host auth lock")
                .get(&(runtime, binding))
                .copied(),
            Some(HostAuthStatus::Ready)
        );
    }

    #[tokio::test]
    async fn bounded_session_overflowing_timeout_fails_closed() {
        let session = BoundedSession::new(Box::new(PlainCancelFailureSession), Some(Duration::MAX));
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "overflow".to_owned(),
                },
                &mut (),
            )
            .await
            .expect_err("overflowing timeout must fail closed");
        assert_eq!(error.code, Refusal::InvalidInput, "{error}");
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch), "{error}");
    }

    #[tokio::test]
    async fn open_session_prunes_dead_weak_session_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(PlainTurnFailureDriver {
                prompt_dispatched: false,
            })],
            dir.path(),
        );
        let dead_weak = {
            let session: Arc<dyn Session> = Arc::new(PlainCancelFailureSession);
            let id = session.id().as_str().to_owned();
            let weak = Arc::downgrade(&session);
            hub.sessions
                .lock()
                .expect("session tracker poisoned")
                .insert(id.clone(), weak.clone());
            (id, weak)
        };
        assert_eq!(dead_weak.1.strong_count(), 0);
        let handle = hub.registry().issue(
            VerifiedRuntime::verify(
                "prune-fixture".to_owned(),
                bindings(),
                None,
                Path::new("/bin/sh"),
            )
            .expect("verify /bin/sh"),
        );
        let live = hub
            .open_session(&handle, SessionOptions::new(dir.path()))
            .await
            .expect("open session");
        let sessions = hub.sessions.lock().expect("session tracker poisoned");
        assert!(
            !sessions.contains_key(&dead_weak.0),
            "dead weak session must be pruned on insert"
        );
        assert_eq!(sessions.len(), 1);
        drop(sessions);
        drop(live);
    }

    #[tokio::test]
    async fn register_acp_agent_preserves_concrete_trust_failure_reason() {
        use std::error::Error as _;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::create_dir_all(&bin).expect("bin");
        let world_writable = bin.join("untrusted-acp");
        std::fs::write(&world_writable, "#!/bin/sh\nexit 0\n").expect("write");
        std::fs::set_permissions(&world_writable, std::fs::Permissions::from_mode(0o777))
            .expect("chmod 777");

        let hub = AgentsHub::with_drivers(Vec::new(), dir.path());
        let env = ProbeEnv::new(
            "/bin/sh",
            &home,
            ProbeEnv::current().uid,
            Duration::from_secs(5),
            HashMap::from([("PATH".to_owned(), bin.to_string_lossy().into_owned())]),
        );

        // `preserve_trust_error` retains both FailureStage::Trust and TrustFailureReason.
        let verify_err =
            VerifiedRuntime::verify("custom-abs".to_owned(), bindings(), None, &world_writable)
                .expect_err("world-writable file must fail verify");
        let preserved = preserve_trust_error("custom-abs", verify_err);
        assert_eq!(preserved.code, Refusal::UntrustedFile);
        assert_eq!(preserved.stage(), Some(FailureStage::Trust));
        assert_eq!(
            preserved
                .source()
                .and_then(|s| s.source())
                .and_then(|s| s.downcast_ref::<crate::TrustFailureReason>())
                .copied(),
            Some(crate::TrustFailureReason::WorldWritable),
            "{preserved:?}"
        );
        assert!(
            preserved.message.contains("world writable"),
            "expected concrete reason: {}",
            preserved.message
        );

        // PATH discovery failure preserves FailureStage::Trust and TrustFailureReason::WorldWritable.
        let path_spec = AcpAgentSpec::new("custom-path", "untrusted-acp");
        let path_err = hub
            .register_acp_agent(path_spec, &env)
            .await
            .expect_err("world-writable PATH entry must fail");
        assert_eq!(path_err.code, Refusal::UntrustedFile);
        assert_eq!(path_err.stage(), Some(FailureStage::Trust));
        assert_eq!(
            path_err
                .source()
                .and_then(|s| s.source())
                .and_then(|s| s.downcast_ref::<crate::TrustFailureReason>())
                .copied(),
            Some(crate::TrustFailureReason::WorldWritable),
            "{path_err:?}"
        );
        assert!(
            path_err.message.contains("world writable"),
            "expected concrete reason: {}",
            path_err.message
        );
    }
}
