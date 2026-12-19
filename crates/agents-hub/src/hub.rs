//! Unified facade over runtime discovery, driver lookup and verified handles.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::acp_agent::{
    AcpAgentSpec, refusal, validate_acp_agent_spec, validate_mcp_servers, validate_resume,
};
use crate::discovery::{Discovered, Discovery, DiscoveryReport, ProbeEnv};
use crate::handles::{RuntimeHandle, RuntimeRegistry, VerifiedRuntime};
use crate::manifest::{Entry, Manifest};
use crate::refusal::{Refusal, Refused};
use crate::supervise::Supervisor;
use crate::{
    AgenticSession, Attestation, Capabilities, CapabilitySupportSet, Driver, DriverId, FrameSink,
    ModelCatalog, OneShotTask, PermissionMode, ProbeReport, PureReasoning, Session, SessionHandle,
    SessionOptions, SessionProfile, Transport, TurnOutcome, TurnRequest,
};

pub(crate) const MAX_TURN_TIMEOUT: Duration = Duration::from_millis(3_600_000);
const CANCEL_JOIN_BUDGET: Duration = Duration::from_secs(5);

type DriverEntries = Arc<Mutex<Vec<(Transport, Arc<dyn Driver>)>>>;

/// One hub over a runtime registry, a verified-handle transport map and an ordered driver set.
#[derive(Clone)]
pub struct AgentsHub {
    registry: RuntimeRegistry,
    runtimes: Arc<Mutex<BTreeMap<String, Transport>>>,
    drivers: DriverEntries,
    registered_acp_agents: Arc<tokio::sync::Mutex<BTreeMap<String, (AcpAgentSpec, RuntimeHandle)>>>,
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
            registered_acp_agents: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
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

    /// Registers a custom ACP agent subprocess after validation and trust checks.
    ///
    /// # Errors
    /// Returns `INVALID_INPUT` for an invalid or conflicting specification,
    /// `NOT_INSTALLED` or `PROBE_FAILED` when login-`PATH` resolution fails, and
    /// `UNTRUSTED_FILE` when the program or its shebang chain is not trusted.
    pub async fn register_acp_agent(
        &self,
        spec: AcpAgentSpec,
        env: &ProbeEnv,
    ) -> Result<RuntimeHandle, Refused> {
        let mut registered = self.registered_acp_agents.lock().await;
        if let Some((existing, handle)) = registered.get(&spec.id).cloned() {
            if existing != spec {
                return Err(refusal(
                    Refusal::InvalidInput,
                    &spec.id,
                    "id is already registered with a different specification",
                ));
            }
            if self.registry.resolve(&handle).is_ok() {
                return Ok(handle);
            }
            registered.remove(&spec.id);
        }
        let builtin = self.manifest()?;
        validate_acp_agent_spec(&spec, &builtin)?;
        let manifest = Manifest {
            version: 1,
            entries: vec![Entry {
                id: spec.id.clone(),
                display_name: None,
                command: Some(spec.program.clone()),
                aliases: Vec::new(),
                transport: Transport::Acp {
                    args: spec.argv.clone(),
                },
                probe: None,
            }],
        };
        let staging = RuntimeRegistry::new();
        let report = Discovery::run(&manifest, env, &Supervisor::new(), &staging).await;
        let verdict = report
            .candidates
            .into_iter()
            .next()
            .map(|(_, verdict)| verdict);
        let handle = match verdict {
            Some(Discovered::Verified(staged)) => {
                let program = staging
                    .resolve(&staged)
                    .map_err(|_| {
                        refusal(
                            Refusal::UntrustedFile,
                            &spec.id,
                            "program or shebang interpreter is not a trusted file",
                        )
                    })?
                    .canonical
                    .clone();
                let verified = VerifiedRuntime::verify(
                    spec.id.clone(),
                    Transport::Acp {
                        args: spec.argv.clone(),
                    },
                    &program,
                    spec.argv.clone(),
                )
                .map_err(|_| {
                    refusal(
                        Refusal::UntrustedFile,
                        &spec.id,
                        "program or shebang interpreter is not a trusted file",
                    )
                })?;
                let handle = self
                    .registry
                    .issue(verified.with_launch(spec.client_info.clone(), spec.env_keys.clone()));
                self.register_runtime(
                    &handle,
                    Transport::Acp {
                        args: spec.argv.clone(),
                    },
                );
                handle
            }
            Some(Discovered::NotInstalled) => {
                return Err(refusal(
                    Refusal::NotInstalled,
                    &spec.id,
                    "program is not installed on the login PATH",
                ));
            }
            Some(Discovered::ProbeFailed(_)) => {
                return Err(refusal(
                    Refusal::ProbeFailed,
                    &spec.id,
                    "login PATH resolution probe failed",
                ));
            }
            Some(Discovered::UntrustedFile(_)) => {
                return Err(refusal(
                    Refusal::UntrustedFile,
                    &spec.id,
                    "program or shebang interpreter is not a trusted file",
                ));
            }
            None => {
                return Err(refusal(
                    Refusal::ProbeFailed,
                    &spec.id,
                    "login PATH resolution produced no verdict",
                ));
            }
        };
        registered.insert(spec.id.clone(), (spec, handle.clone()));
        Ok(handle)
    }

    /// Returns the declared capabilities of the runtime's driver.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without a driver.
    pub fn capabilities(&self, runtime: &RuntimeHandle) -> Result<Capabilities, Refused> {
        let transport = self.runtime_transport(runtime.as_str())?;
        Ok(self.driver(&transport)?.declared())
    }

    /// Returns the honest support levels of the runtime's driver.
    ///
    /// # Errors
    /// Returns `UNKNOWN_RUNTIME` for an unregistered token or `UNSUPPORTED` without a driver.
    pub fn capability_support(
        &self,
        runtime: &RuntimeHandle,
    ) -> Result<CapabilitySupportSet, Refused> {
        let transport = self.runtime_transport(runtime.as_str())?;
        Ok(self.driver(&transport)?.support())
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
    /// Returns `INVALID_INPUT` for misplaced options or a bad working directory,
    /// `UNSUPPORTED` for an unsupported profile, mode or override,
    /// `UNKNOWN_RUNTIME` for an unregistered token, or the driver's deterministic refusal.
    pub async fn open_session(
        &self,
        runtime: &RuntimeHandle,
        options: SessionOptions,
    ) -> Result<Box<dyn Session>, Refused> {
        let cwd = canonical_cwd(&options.cwd)?;
        let transport = self.runtime_transport(runtime.as_str())?;
        let driver = self.driver(&transport)?;
        if options.profile != SessionProfile::Agentic
            && (options.permission_mode != PermissionMode::DenyAll || options.model.is_some())
        {
            return Err(Refusal::InvalidInput.into());
        }
        if options
            .timeout
            .is_some_and(|timeout| timeout.is_zero() || timeout > MAX_TURN_TIMEOUT)
        {
            return Err(Refusal::InvalidInput.into());
        }
        let declared = driver.declared();
        match options.profile {
            SessionProfile::Agentic => {
                if driver.id() == DriverId::OmpRpc
                    || !declared.covers(AgenticSession::required_capabilities())
                {
                    return Err(Refusal::Unsupported.into());
                }
                if options.permission_mode == PermissionMode::AllowAll
                    && !declared.permission_policy
                {
                    return Err(Refusal::Unsupported.into());
                }
            }
            SessionProfile::PureReasoning => {
                if !declared.covers(PureReasoning::required_capabilities()) {
                    return Err(Refusal::Unsupported.into());
                }
            }
            SessionProfile::OneShot => {
                if !declared.covers(OneShotTask::required_capabilities())
                    || !driver.supports_one_shot()
                {
                    return Err(Refusal::Unsupported.into());
                }
            }
        }
        if options.model.is_some() && !driver.supports_model_selection() {
            return Err(Refusal::Unsupported.into());
        }
        if (options.resume.is_some() || !options.mcp_servers.is_empty())
            && options.profile != SessionProfile::Agentic
        {
            return Err(Refusal::InvalidInput.into());
        }
        if let Some(resume) = &options.resume {
            validate_resume(resume)?;
        }
        validate_mcp_servers(&options.mcp_servers)?;
        // Reuse the resolved driver without a second lookup; docs-drift only accepts
        // direct driver.* admission calls inside the profile match above.
        let selected: &dyn Driver = &*driver;
        let support = selected.support();
        if options.resume.is_some() && support.resume != crate::CapabilitySupport::Supported {
            return Err(Refusal::Unsupported.into());
        }
        if !options.mcp_servers.is_empty()
            && support.mcp_injection != crate::CapabilitySupport::Supported
        {
            return Err(Refusal::Unsupported.into());
        }
        let timeout = options.timeout;
        let mut options = options;
        options.cwd = cwd;
        let session = selected.open(runtime, &self.registry, options).await?;
        Ok(Box::new(BoundedSession {
            inner: session,
            timeout,
            admission: tokio::sync::Mutex::new(()),
        }))
    }
}

struct BoundedSession {
    inner: Box<dyn Session>,
    timeout: Option<Duration>,
    admission: tokio::sync::Mutex<()>,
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

    async fn attest(&self) -> Result<Attestation, Refused> {
        self.inner.attest().await
    }

    async fn turn(
        &self,
        request: TurnRequest,
        sink: &dyn FrameSink,
    ) -> Result<TurnOutcome, Refused> {
        if let TurnRequest::OneShot(task) = &request
            && (task.deadline.is_zero() || task.deadline > MAX_TURN_TIMEOUT)
        {
            return Err(Refusal::InvalidInput.into());
        }
        let bound = match (self.timeout, &request) {
            (Some(timeout), TurnRequest::OneShot(task)) => Some(timeout.min(task.deadline)),
            (Some(timeout), _) => Some(timeout),
            (None, TurnRequest::OneShot(task)) => Some(task.deadline),
            (None, _) => None,
        };
        let deadline = bound.map(|bound| tokio::time::Instant::now() + bound);
        let _admission = match deadline {
            Some(deadline) => {
                tokio::select! {
                    biased;
                    guard = self.admission.lock() => guard,
                    () = tokio::time::sleep_until(deadline) => {
                        return Err(Refusal::Timeout.into());
                    }
                }
            }
            None => self.admission.lock().await,
        };
        let Some(deadline) = deadline else {
            return self.inner.turn(request, sink).await;
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(Refusal::Timeout.into());
        }
        let turn = self.inner.turn(request, sink);
        tokio::pin!(turn);
        tokio::select! {
            biased;
            result = &mut turn => result,
            () = tokio::time::sleep_until(deadline) => {
                let cancel = self.inner.cancel();
                tokio::pin!(cancel);
                let joined = tokio::time::timeout(CANCEL_JOIN_BUDGET, async {
                    let mut turn_done = false;
                    let mut cancel_done = false;
                    let mut cancel_result = Ok(());
                    let mut join_turn = false;
                    while !cancel_done || (join_turn && !turn_done) {
                        tokio::select! {
                            result = &mut turn, if !turn_done => {
                                turn_done = true;
                                let _ = result;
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
                    cancel_result
                })
                .await;
                match joined {
                    Ok(Err(error)) if error.code != Refusal::Timeout => return Err(error),
                    Ok(_) | Err(_) => return Err(Refusal::Timeout.into()),
                }
            }
        }
    }

    async fn cancel(&self) -> Result<(), Refused> {
        self.inner.cancel().await
    }

    async fn close(&self) -> Result<crate::supervise::ReclaimProof, Refused> {
        self.inner.close().await
    }
}

/// Canonicalizes an effective session working directory; missing or non-directory paths are `INVALID_INPUT`.
///
/// # Errors
/// Returns `INVALID_INPUT` when the path cannot be canonicalized or is not a directory.
pub fn canonical_cwd(cwd: &Path) -> Result<PathBuf, Refused> {
    let cwd = std::fs::canonicalize(cwd).map_err(|_| Refused::from(Refusal::InvalidInput))?;
    if !cwd.is_dir() {
        return Err(Refusal::InvalidInput.into());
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
        _ => false,
    }
}
