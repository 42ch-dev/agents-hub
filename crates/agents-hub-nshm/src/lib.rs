//! Opaque Native Shell (nsh) module boundary for `agents-hub`.
//!
//! The crate exposes only the `AgentsHub` and `Session` classes to Native Shell
//! 0.12 consumers: discovery, capabilities, probe, model catalogs, session
//! streaming, cancel, refusal parsing and reclaim proofs. Host details (commands,
//! paths, environment, process ids and credentials) stay in the kernel.
//!
//! Driver features are forwarded explicitly (`acp`, `claude`, `codex`, `dsh`,
//! `omp-rpc`, `omp-structured-shot`, `pi-rpc`) or all at once via `all-drivers`.
//! Rust consumers may inject additional drivers and verified runtimes through
//! [`AgentsHub::with_extra_runtimes`].
//!
//! # Example
//!
//! ```
//! use agents_hub_nshm::{AgentsHub, PermissionMode};
//!
//! let mode = PermissionMode::DenyAll;
//! assert_ne!(mode, PermissionMode::AllowAll);
//! assert!(AgentsHub::parse_runtime("not-a-token".to_owned()).is_none());
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]

use std::path::PathBuf;
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

#[cfg(test)]
use agents_hub::SessionProfile;
#[cfg(test)]
use agents_hub::discovery::Discovery;
use agents_hub::discovery::{Discovered, ProbeEnv};
use agents_hub::{Adaptation, Capabilities, Driver, Refusal, Refused, SessionOptions};
#[cfg(test)]
use agents_hub::{
    FrameSink, ProbeReport, RuntimeRegistry, Session as DriverSession, SessionHandle, Transport,
    TurnFrame, TurnOutcome, TurnRequest,
};
#[cfg(test)]
use async_trait::async_trait;
use nsh_core::element::{Callback, Instance, JsError, Registry, class, native_module};
use tokio::sync::RwLock;

mod abort;
mod events;
mod session;
mod views;
pub use abort::AbortSignal;
#[cfg(test)]
use events::EventMapper;
pub use events::{FrameView, StatusMessage, ToolCallStatusView};
pub use session::Session;
use session::{
    ApprovalBridge, DEFAULT_APPROVAL_TIMEOUT, SessionTracker, close_session, new_session_tracker,
    stream_turn,
};
#[cfg(test)]
use session::{FrameBudget, JsFrameSink};
use views::handle_closed;
pub use views::{
    AbortObservation, AccentColorView, AcpAgentSpecView, AdaptationReason, AdaptationStatus,
    AdaptationView, ApprovalAnswer, ApprovalDecisionView, ApprovalKindView, ApprovalOptionView,
    ApprovalRequestView, CapabilitySupport, CapabilitySupportView, CapabilityView, CatalogReason,
    CatalogSource, CatalogTier, Cleanup, ClientInfoView, ContentBlockView, ContractView,
    DestinationView, DiscoveryFailureReason, DiscoveryFailureView, DiscoveryOptionsView,
    DiscoveryView, DoctorEntryView, DoctorOptionsView, DoctorReportView, DriverId, EnvVarView,
    FailureStage, HarnessCatalogEntryView, HarnessIconKind, HarnessIconView, HostAuthStatus,
    IconFillRule, IconPathView, LeaderExit, McpServerView, ModelCatalogView, ModelSelectionView,
    ModelView, OpenOptions, PermissionMode, ProbeView, ProfileBindingView, ProviderKind,
    ProviderView, PureReasoningSupportView, ReclaimClass, ReclaimProofView, ReclaimReason,
    RecoveryClass, RefusalCode, RefusalDiagnosticProbe, RefusalProbe, RefusalTrustProbe,
    RefusalView, RunOnceResultView, RuntimeStatus, RuntimeSummaryView, RuntimeView,
    SandboxPolicyView, SessionProfileView, SpellingView, StopReason, StopView,
    StructuredShotSupportView, TreeExit, TrustFailureReason, TurnOutcomeView, TurnRequestView,
    UsageView, parse_refusal, parse_runtime, refusal_to_js_error,
};

/// The native set imported as `agents-hub`.
#[native_module("agents-hub")]
fn native(registry: &mut Registry) {
    registry.class::<AgentsHub>();
    registry.class::<Session>();
}

/// A verified runtime and its opaque discovery metadata supplied by a Rust host.
#[non_exhaustive]
pub struct ExtraRuntime {
    /// Manifest entry used to classify the runtime.
    pub entry: agents_hub::manifest::Entry,
    /// Verified runtime issued into this hub's registry.
    pub runtime: agents_hub::VerifiedRuntime,
    /// Optional catalog-source label projected to Native Shell consumers.
    pub catalog_source: Option<CatalogSource>,
}

impl ExtraRuntime {
    /// Creates one additional verified runtime.
    #[must_use]
    pub fn new(entry: agents_hub::manifest::Entry, runtime: agents_hub::VerifiedRuntime) -> Self {
        Self {
            entry,
            runtime,
            catalog_source: None,
        }
    }

    /// Replaces the manifest entry.
    #[must_use]
    pub fn with_entry(mut self, entry: agents_hub::manifest::Entry) -> Self {
        self.entry = entry;
        self
    }

    /// Replaces the verified runtime.
    #[must_use]
    pub fn with_runtime(mut self, runtime: agents_hub::VerifiedRuntime) -> Self {
        self.runtime = runtime;
        self
    }

    /// Replaces the optional catalog-source label.
    #[must_use]
    pub fn with_catalog_source(mut self, catalog_source: Option<CatalogSource>) -> Self {
        self.catalog_source = catalog_source;
        self
    }
}

#[derive(Clone)]
struct RegisteredExtraRuntime {
    entry: agents_hub::manifest::Entry,
    handle: agents_hub::RuntimeHandle,
    catalog_source: Option<CatalogSource>,
}

/// The static boundary for opaque kernel values.
#[class]
pub struct AgentsHub {
    hub: agents_hub::AgentsHub,
    extra_runtimes: Vec<RegisteredExtraRuntime>,
    lifecycle: Arc<RwLock<()>>,
    sessions: SessionTracker,
}

impl AgentsHub {
    /// Creates a Native Shell hub with built-in drivers plus additional Rust drivers.
    #[must_use]
    pub fn with_extra_drivers(drivers: Vec<Arc<dyn Driver>>, cwd: impl Into<PathBuf>) -> Self {
        Self::with_extra_runtimes(drivers, cwd, Vec::new())
    }

    /// Creates a Native Shell hub with additional drivers and verified runtimes.
    ///
    /// The supplied runtimes are issued into the hub registry and returned by
    /// [`AgentsHub::discover`] without exposing their host metadata to JavaScript.
    #[must_use]
    pub fn with_extra_runtimes(
        drivers: Vec<Arc<dyn Driver>>,
        cwd: impl Into<PathBuf>,
        runtimes: Vec<ExtraRuntime>,
    ) -> Self {
        let hub = agents_hub::AgentsHub::new().with_cwd(cwd);
        for driver in drivers {
            hub.register_driver(driver);
        }
        let extra_runtimes = runtimes
            .into_iter()
            .map(|extra| {
                let handle = hub.registry().issue(extra.runtime);
                RegisteredExtraRuntime {
                    entry: extra.entry,
                    handle,
                    catalog_source: extra.catalog_source,
                }
            })
            .collect();
        Self {
            hub,
            extra_runtimes,
            lifecycle: Arc::new(RwLock::new(())),
            sessions: new_session_tracker(),
        }
    }
}

#[class]
impl AgentsHub {
    /// Opens the asynchronous hub boundary.
    pub async fn open(options: Option<OpenOptions>) -> Result<Self, JsError> {
        let cwd = options
            .and_then(|options| options.cwd)
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let hub = agents_hub::AgentsHub::new().with_cwd(cwd);
        Ok(Self {
            hub,
            extra_runtimes: Vec::new(),
            lifecycle: Arc::new(RwLock::new(())),
            sessions: new_session_tracker(),
        })
    }

    /// Returns every stable refusal code in wire order.
    #[must_use]
    pub fn refusal_codes() -> Vec<RefusalCode> {
        Refusal::ALL
            .iter()
            .copied()
            .filter_map(RefusalCode::from_refusal)
            .collect()
    }

    /// Returns the stable capability names in declaration order.
    #[must_use]
    pub fn capability_names() -> Vec<String> {
        Capabilities::NAMES
            .iter()
            .map(|name| (*name).to_owned())
            .collect()
    }

    /// Returns static harness presentation metadata in manifest order.
    #[must_use]
    pub fn harness_catalog() -> Vec<HarnessCatalogEntryView> {
        agents_hub::brand::catalog()
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// Resolves one harness presentation by canonical id or alias.
    #[must_use]
    pub fn harness_meta(id_or_alias: String) -> Option<HarnessCatalogEntryView> {
        agents_hub::brand::get(&id_or_alias).map(Into::into)
    }

    /// Returns the built-in icon for a harness, or `None` for an unknown key.
    #[must_use]
    pub fn harness_icon(id_or_alias: String) -> Option<HarnessIconView> {
        agents_hub::brand::icon(&id_or_alias).map(Into::into)
    }

    /// Returns a built-in icon when known, otherwise a deterministic monogram fallback.
    #[must_use]
    pub fn harness_icon_or_fallback(
        id_or_alias: String,
        display_name: Option<String>,
    ) -> HarnessIconView {
        agents_hub::brand::icon_or_fallback(&id_or_alias, display_name.as_deref()).into()
    }

    /// Returns an opaque runtime view for a well-formed token.
    #[must_use]
    pub fn parse_runtime(token: String) -> Option<RuntimeView> {
        crate::parse_runtime(token)
    }

    /// Returns a refusal view when the error carries a stable code.
    #[must_use]
    pub fn parse_refusal(error: RefusalProbe) -> Option<RefusalView> {
        crate::parse_refusal(error)
    }

    /// Reports whether a refusal-shaped value can be retried unchanged.
    #[must_use]
    pub fn refusal_retryable(error: RefusalProbe) -> bool {
        views::refusal_retryable(error)
    }

    /// Returns how a caller can recover from a refusal; non-refusals are permanent.
    #[must_use]
    pub fn refusal_recovery_class(error: RefusalProbe) -> RecoveryClass {
        views::refusal_recovery_class(error)
    }

    /// Returns the sanitized trust failure reason for an untrusted-file refusal.
    #[must_use]
    pub fn refusal_trust_reason(error: RefusalTrustProbe) -> Option<TrustFailureReason> {
        views::refusal_trust_reason(error)
    }

    /// Returns the sanitized failure stage attached to a refusal-shaped error.
    #[must_use]
    pub fn refusal_stage(error: RefusalDiagnosticProbe) -> Option<FailureStage> {
        views::refusal_stage(error)
    }

    /// Returns the process exit code attached to a refusal-shaped error.
    #[must_use]
    pub fn refusal_exit_code(error: RefusalDiagnosticProbe) -> Option<i32> {
        views::refusal_exit_code(error)
    }

    /// Returns the protocol error code attached to a refusal-shaped error.
    #[must_use]
    pub fn refusal_protocol_code(error: RefusalDiagnosticProbe) -> Option<i64> {
        views::refusal_protocol_code(error)
    }

    /// Validates a JSON Schema against the portable strict-object subset.
    ///
    /// # Errors
    /// Returns `INVALID_INPUT` naming the JSON pointer when the schema leaves the subset.
    pub fn validate_output_schema(schema: serde_json::Value) -> Result<(), JsError> {
        agents_hub::validate_portable_output_schema(&schema).map_err(refusal_to_js_error)
    }

    /// Discovers verified runtime handles without exposing host details.
    ///
    /// # Errors
    /// Returns a refusal when the built-in manifest cannot be read.
    pub async fn discover(
        this: Instance<Self>,
        options: Option<DiscoveryOptionsView>,
    ) -> Result<DiscoveryView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, extra_runtimes) =
            this.with(|value| (value.hub.clone(), value.extra_runtimes.clone()));
        let options: agents_hub::DiscoveryOptions =
            options.map_or_else(agents_hub::DiscoveryOptions::new, Into::into);
        let discover_hub = hub.clone();
        let (manifest, report) = nsh_core::element::background(async move {
            match (options.login_shell, options.extra_dirs.is_empty()) {
                (false, true) => {
                    let manifest = discover_hub.manifest()?;
                    let env = agents_hub::ProbeEnv::current();
                    let report =
                        agents_hub::Discovery::run(&manifest, &env, discover_hub.registry()).await;
                    Ok::<_, Refused>((manifest, report))
                }
                (true, true) => {
                    let manifest = discover_hub.manifest()?;
                    let env = agents_hub::ProbeEnv::current();
                    let report = agents_hub::Discovery::run_with_login_shell(
                        &manifest,
                        &env,
                        discover_hub.registry(),
                    )
                    .await;
                    Ok::<_, Refused>((manifest, report))
                }
                _ => {
                    let report = discover_hub.discover_with_options(options).await?;
                    let manifest = discover_hub.manifest()?;
                    Ok::<_, Refused>((manifest, report))
                }
            }
        })
        .await
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
        .map_err(refusal_to_js_error)?;
        let spellings: Vec<SpellingView> = manifest
            .probe_commands()
            .into_iter()
            .map(|(entry, spelling)| SpellingView { spelling, entry })
            .collect();
        let mut view = DiscoveryView {
            runtimes: Vec::new(),
            not_installed: Vec::new(),
            probe_failed: Vec::new(),
            probe_failed_reasons: Vec::new(),
            untrusted: Vec::new(),
            untrusted_reasons: Vec::new(),
            adaptations: Vec::new(),
            spellings,
        };
        let verdicts = agents_hub::collapse_verdicts(&manifest, &report.candidates);
        let mut handles = std::collections::BTreeSet::new();
        let mut runtime_entries = std::collections::BTreeSet::new();
        for (command, discovered) in report.candidates {
            if let Discovered::Verified(handle) = discovered {
                let entry = manifest
                    .normalize(&command)
                    .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::Unsupported)))?;
                runtime_entries.insert(entry.id.clone());
                let token = handle.as_str().to_owned();
                if handles.insert(token.clone()) {
                    view.runtimes.push(RuntimeView {
                        handle: token,
                        entry: entry.id.clone(),
                    });
                }
            }
        }
        for entry in &manifest.entries {
            let discovered = verdicts
                .get(&entry.id)
                .cloned()
                .unwrap_or(Discovered::NotInstalled);
            let adaptation = agents_hub::classify(entry, &discovered, &hub);
            view.adaptations.push(adaptation_view(entry, adaptation));
            if runtime_entries.contains(&entry.id) {
                continue;
            }
            match &discovered {
                Discovered::UntrustedFile(_) => {
                    view.untrusted.push(entry.id.clone());
                    view.untrusted_reasons
                        .push(crate::views::discovery_failure_view(&entry.id, &discovered));
                }
                Discovered::ProbeFailed(_) => {
                    view.probe_failed.push(entry.id.clone());
                    view.probe_failed_reasons
                        .push(crate::views::discovery_failure_view(&entry.id, &discovered));
                }
                Discovered::NotInstalled => view.not_installed.push(entry.id.clone()),
                Discovered::Verified(_) => {}
                _ => {
                    view.probe_failed.push(entry.id.clone());
                    view.probe_failed_reasons
                        .push(crate::views::discovery_failure_view(&entry.id, &discovered));
                }
            }
        }
        for extra in extra_runtimes {
            view.runtimes.push(RuntimeView {
                handle: extra.handle.as_str().to_owned(),
                entry: extra.entry.id.clone(),
            });
            let adaptation =
                agents_hub::classify(&extra.entry, &Discovered::Verified(extra.handle), &hub);
            let mut adaptation = adaptation_view(&extra.entry, adaptation);
            if let Some(source) = extra.catalog_source {
                adaptation.catalog_available = true;
                adaptation.catalog_source = Some(source);
                adaptation.catalog_tier = CatalogTier::Catalog;
                adaptation.catalog_reason = None;
            }
            view.adaptations.push(adaptation);
        }
        Ok(view)
    }

    /// Runs discovery and returns joined metadata, verdict and adaptation rows per manifest entry.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` when the hub is disposed or a refusal when discovery fails.
    pub async fn discover_summary(
        this: Instance<Self>,
        options: Option<DiscoveryOptionsView>,
    ) -> Result<Vec<RuntimeSummaryView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, extra_runtimes) =
            this.with(|value| (value.hub.clone(), value.extra_runtimes.clone()));
        let options: agents_hub::DiscoveryOptions =
            options.map_or_else(agents_hub::DiscoveryOptions::new, Into::into);
        let summary_hub = hub.clone();
        let summaries =
            nsh_core::element::background(
                async move { summary_hub.discover_summary(options).await },
            )
            .await
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
            .map_err(refusal_to_js_error)?;
        let mut views: Vec<RuntimeSummaryView> = summaries
            .into_iter()
            .map(RuntimeSummaryView::from)
            .collect();
        for extra in &extra_runtimes {
            views.push(extra_runtime_summary(&hub, extra));
        }
        Ok(views)
    }

    /// Diagnoses selected manifest entries without sending prompts or reading credentials.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` when the hub is disposed or a refusal when diagnosis fails.
    pub async fn doctor(
        this: Instance<Self>,
        options: Option<DoctorOptionsView>,
    ) -> Result<DoctorReportView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, extra_runtimes) =
            this.with(|value| (value.hub.clone(), value.extra_runtimes.clone()));
        let options = options.map_or_else(agents_hub::DoctorOptions::new, Into::into);
        let filter = options
            .entry
            .as_deref()
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned);
        let doctor_hub = hub.clone();
        let result = nsh_core::element::background(async move { doctor_hub.doctor(options).await })
            .await
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?;
        match result {
            Ok(report) => {
                let mut view: DoctorReportView = report.into();
                if filter.is_none() {
                    view.entries.extend(extra_runtimes.iter().map(|extra| {
                        views::doctor_entry_view_from_summary(extra_runtime_summary(&hub, extra))
                    }));
                }
                Ok(view)
            }
            Err(error) if error.code == Refusal::InvalidInput => {
                if let Some(extra) = filter.as_deref().and_then(|filter| {
                    extra_runtimes
                        .iter()
                        .find(|extra| extra_runtime_matches(extra, filter))
                }) {
                    return Ok(DoctorReportView {
                        entries: vec![views::doctor_entry_view_from_summary(
                            extra_runtime_summary(&hub, extra),
                        )],
                    });
                }
                Err(refusal_to_js_error(error))
            }
            Err(error) => Err(refusal_to_js_error(error)),
        }
    }

    /// Resolves a canonical entry id or alias to a verified runtime without exposing host details.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` when the hub is disposed or a refusal when the manifest is invalid.
    pub async fn find_runtime(
        this: Instance<Self>,
        entry: String,
        options: Option<DiscoveryOptionsView>,
    ) -> Result<Option<RuntimeView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, extra_runtimes) =
            this.with(|value| (value.hub.clone(), value.extra_runtimes.clone()));
        let options: agents_hub::DiscoveryOptions =
            options.map_or_else(agents_hub::DiscoveryOptions::new, Into::into);
        let requested = entry.trim().to_owned();
        if let Some(extra) = extra_runtimes
            .iter()
            .find(|extra| extra_runtime_matches(extra, &requested))
        {
            let manifest = hub.manifest().map_err(refusal_to_js_error)?;
            let builtin = manifest
                .entries
                .iter()
                .any(|candidate| candidate.id.trim().eq_ignore_ascii_case(&requested))
                || manifest.normalize(&requested).is_some();
            if !builtin {
                if hub.registry().revalidate(&extra.handle).is_err() {
                    return Ok(None);
                }
                return Ok(Some(RuntimeView {
                    handle: extra.handle.as_str().to_owned(),
                    entry: extra.entry.id.clone(),
                }));
            }
        }
        let lookup_hub = hub.clone();
        let lookup_entry = requested.clone();
        let handle = nsh_core::element::background(async move {
            lookup_hub
                .find_runtime_with_options(&lookup_entry, options)
                .await
        })
        .await
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
        .map_err(refusal_to_js_error)?;
        if let Some(handle) = handle {
            let entry = hub
                .registry()
                .resolve(&handle)
                .map_err(refusal_to_js_error)?
                .entry_id
                .clone();
            return Ok(Some(RuntimeView {
                handle: handle.as_str().to_owned(),
                entry,
            }));
        }
        Ok(None)
    }

    /// Registers a custom ACP agent and returns its opaque runtime view.
    ///
    /// A bare `program` is resolved by pure-Rust `PATH` discovery before trust checks.
    ///
    /// # Errors
    /// Returns a stable refusal when the specification is invalid, unresolved, or untrusted.
    pub async fn register_acp_agent(
        this: Instance<Self>,
        spec: AcpAgentSpecView,
    ) -> Result<RuntimeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let spec: agents_hub::AcpAgentSpec = spec.into();
        let entry = spec.id.clone();
        let env = ProbeEnv::current();
        let handle =
            nsh_core::element::background(async move { hub.register_acp_agent(spec, &env).await })
                .await
                .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
                .map_err(refusal_to_js_error)?;
        Ok(RuntimeView {
            handle: handle.as_str().to_owned(),
            entry,
        })
    }

    /// Returns one unified inspection row for the binding owning `profile`.
    ///
    /// # Errors
    /// Returns a refusal for an unknown runtime or a profile with no verified binding.
    pub fn inspect_profile(
        this: Instance<Self>,
        runtime: RuntimeView,
        profile: SessionProfileView,
    ) -> Result<ProfileBindingView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        hub.inspect_profile(&handle, profile.into())
            .map(ProfileBindingView::from)
            .map_err(refusal_to_js_error)
    }

    /// Returns one unified inspection row for the named binding owning `profile`.
    ///
    /// # Errors
    /// Returns a refusal for an unknown runtime, a blank or unknown binding, or a wrong profile.
    pub fn inspect_profile_binding(
        this: Instance<Self>,
        runtime: RuntimeView,
        binding: String,
        profile: SessionProfileView,
    ) -> Result<ProfileBindingView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        hub.inspect_profile_binding(&handle, &binding, profile.into())
            .map(ProfileBindingView::from)
            .map_err(refusal_to_js_error)
    }

    /// Performs a handshake for one profile without sending a model prompt.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal.
    pub async fn probe_for(
        this: Instance<Self>,
        runtime: RuntimeView,
        profile: SessionProfileView,
    ) -> Result<ProbeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let registry = hub.registry().clone();
        let profile: agents_hub::SessionProfile = profile.into();
        let report =
            nsh_core::element::background(async move { hub.probe_for(&handle, profile).await })
                .await
                .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
                .map_err(refusal_with_driver_hint)?;
        probe_view(report, &registry)
    }

    /// Performs a handshake for the named binding owning `profile` without sending a prompt.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal, an unknown runtime or binding error,
    /// or `UNSUPPORTED`.
    pub async fn probe_for_binding(
        this: Instance<Self>,
        runtime: RuntimeView,
        binding: String,
        profile: SessionProfileView,
    ) -> Result<ProbeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let registry = hub.registry().clone();
        let profile: agents_hub::SessionProfile = profile.into();
        let report = nsh_core::element::background(async move {
            hub.probe_for_binding(&handle, &binding, profile).await
        })
        .await
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
        .map_err(refusal_with_driver_hint)?;
        probe_view(report, &registry)
    }

    /// Lists the models reported by a runtime without sending a prompt.
    ///
    /// # Errors
    /// Returns a stable refusal when the runtime is unknown or its driver cannot read a catalog.
    pub async fn list_models(
        this: Instance<Self>,
        runtime: RuntimeView,
    ) -> Result<ModelCatalogView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, catalog_source) = this.with(|value| {
            (
                value.hub.clone(),
                value
                    .extra_runtimes
                    .iter()
                    .find(|extra| extra.handle.as_str() == runtime.handle)
                    .and_then(|extra| extra.catalog_source),
            )
        });
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let catalog = nsh_core::element::background(async move { hub.list_models(&handle).await })
            .await
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
            .map_err(refusal_with_driver_hint)?;
        let mut catalog: ModelCatalogView = catalog.into();
        if let Some(source) = catalog_source {
            catalog.source = source;
        }
        Ok(catalog)
    }

    /// Opens an opaque session after checking the exact contract.
    ///
    /// # Errors
    /// Returns `UNSUPPORTED` for uncovered capabilities or unmanaged allow-all modes,
    /// and `INVALID_INPUT` for unsupported profiles or misplaced options.
    pub async fn open_session(
        this: Instance<Self>,
        runtime: RuntimeView,
        contract: ContractView,
    ) -> Result<Session, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let profile_name = contract.profile;
        let lifecycle = this.with(|value| value.lifecycle.clone());
        let _guard = lifecycle.read().await;
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let opened = open_core_session(&this, runtime, contract).await?;
        let sessions = this.with(|value| value.sessions.clone());
        Ok(Session::tracked(
            Arc::from(opened.session),
            profile_name,
            opened.approval,
            opened.turn_timeout,
            sessions,
        ))
    }

    /// Opens a session, runs one turn streaming sanitized frames, and always closes the session.
    ///
    /// Returns the turn error when the turn fails and the session closes, the close
    /// error when closing fails (retaining a failed turn error as context), or
    /// `{ outcome, proof }`. A close error after a successful turn is marked as
    /// prompt-dispatched.
    ///
    /// # Errors
    /// Returns any deterministic refusal from opening, running the turn, or closing.
    pub async fn run_once(
        this: Instance<Self>,
        runtime: RuntimeView,
        contract: ContractView,
        request: TurnRequestView,
        #[args(on_frame)] on_frame: Option<Callback<FrameView, ()>>,
        #[args(request)] on_approval: Option<Callback<ApprovalRequestView, ApprovalAnswer>>,
    ) -> Result<RunOnceResultView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let profile_name = contract.profile;
        let lifecycle = this.with(|value| value.lifecycle.clone());
        let opened = {
            let _guard = lifecycle.read().await;
            if this.is_disposed() {
                return Err(handle_closed());
            }
            open_core_session(&this, runtime, contract).await?
        };
        let approval = opened.approval;
        let turn_timeout = opened.turn_timeout;
        let session: Arc<dyn agents_hub::Session> = Arc::from(opened.session);
        let (request, signal) = match Session::prepare_turn(&session, profile_name, request).await {
            Ok(prepared) => prepared,
            Err(error) => {
                return match close_session(session).await {
                    Ok(_) => Err(error),
                    Err(close_error) => {
                        Err(merge_close_error(close_error, &error, "prepare error"))
                    }
                };
            }
        };
        let turn_result = stream_turn(
            Arc::clone(&session),
            request,
            on_frame.as_ref(),
            on_approval.as_ref(),
            approval.as_deref(),
            turn_timeout,
            signal,
        )
        .await;
        let close_result = close_session(session).await;
        match (turn_result, close_result) {
            (Ok(outcome), Ok(proof)) => Ok(RunOnceResultView {
                outcome,
                proof: ReclaimProofView::from(proof),
            }),
            (Err(turn_error), Ok(_)) => Err(turn_error),
            (Ok(_), Err(close_error)) => Err(refusal_to_js_error(
                close_error.with_prompt_dispatched(true),
            )),
            (Err(turn_error), Err(close_error)) => {
                Err(merge_close_error(close_error, &turn_error, "turn error"))
            }
        }
    }

    /// Reclaims every tracked live session before releasing this hub boundary.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` when the hub is already closed, or the reclaim
    /// refusal without disposing the hub so the caller can retry.
    pub async fn close(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let lifecycle = this.with(|value| value.lifecycle.clone());
        let _guard = lifecycle.write().await;
        if this.is_disposed() {
            return Err(handle_closed());
        }
        reclaim_all(&this).await?;
        this.dispose();
        Ok(())
    }

    /// Reclaims every tracked live session without releasing this hub.
    ///
    /// # Errors
    /// Returns `HANDLE_CLOSED` when the hub is already closed, or the first
    /// deterministic reclaim refusal from an active session.
    pub async fn close_all(this: Instance<Self>) -> Result<ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let lifecycle = this.with(|value| value.lifecycle.clone());
        let _guard = lifecycle.write().await;
        if this.is_disposed() {
            return Err(handle_closed());
        }
        reclaim_all(&this).await.map(ReclaimProofView::from)
    }
}

async fn reclaim_all(this: &Instance<AgentsHub>) -> Result<agents_hub::ReclaimProof, JsError> {
    let (hub, sessions) = this.with(|value| (value.hub.clone(), value.sessions.clone()));
    let result = nsh_core::element::background(async move { hub.close_all().await })
        .await
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
        .map_err(refusal_to_js_error);
    // Failed reclaims stay tracked so `closeAll()` retries close them again.
    if result.is_ok() {
        sessions.lock().expect("session tracker poisoned").clear();
    }
    result
}

fn probe_view(
    report: agents_hub::ProbeReport,
    registry: &agents_hub::RuntimeRegistry,
) -> Result<ProbeView, JsError> {
    let verified = registry
        .resolve(&report.runtime)
        .map_err(refusal_to_js_error)?;
    Ok(ProbeView {
        runtime: RuntimeView {
            handle: report.runtime.as_str().to_owned(),
            entry: verified.entry_id.clone(),
        },
        driver: report.driver.into(),
        profile: report.profile.into(),
        negotiated: report.negotiated.into(),
        support: report.support.into(),
        supported_profiles: report
            .supported_profiles
            .into_iter()
            .map(Into::into)
            .collect(),
        pure_reasoning_support: report.pure_reasoning_support.into(),
        structured_shot_support: report.structured_shot_support.into(),
        host_auth: HostAuthStatus::from(report.host_auth),
        handshake_ms: report.handshake.as_secs_f64() * 1000.0,
    })
}

struct OpenedSession {
    session: Box<dyn agents_hub::Session>,
    approval: Option<Arc<ApprovalBridge>>,
    turn_timeout: Option<Duration>,
}

async fn open_core_session(
    this: &Instance<AgentsHub>,
    runtime: RuntimeView,
    contract: ContractView,
) -> Result<OpenedSession, JsError> {
    let (hub, hub_cwd) = this.with(|value| (value.hub.clone(), value.hub.cwd().to_path_buf()));
    let cwd_input = contract
        .cwd
        .clone()
        .filter(|cwd| !cwd.is_empty())
        .map_or(hub_cwd, PathBuf::from);
    let cwd = nsh_core::element::blocking(move || agents_hub::canonical_cwd(&cwd_input))
        .await
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
        .map_err(refusal_to_js_error)?;
    let runtime = hub
        .runtime_handle(&runtime.handle)
        .map_err(refusal_to_js_error)?;
    let profile: agents_hub::SessionProfile = contract.profile.into();
    let timeout = contract.timeout_ms.map(Duration::from_millis);
    let approval_timeout = match contract.approval_timeout_ms {
        Some(milliseconds) => {
            let duration = Duration::from_millis(milliseconds);
            if duration.is_zero() || std::time::Instant::now().checked_add(duration).is_none() {
                return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
            }
            duration
        }
        None => DEFAULT_APPROVAL_TIMEOUT,
    };
    let permission_mode = contract
        .permission_mode
        .map_or(agents_hub::PermissionMode::DenyAll, Into::into);
    let interactive = contract.permission_mode == Some(PermissionMode::Interactive);
    if interactive
        && let Some(timeout) = timeout
        && (timeout.is_zero() || std::time::Instant::now().checked_add(timeout).is_none())
    {
        return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput)));
    }
    let approval = interactive.then(|| Arc::new(ApprovalBridge::new(approval_timeout)));
    let approval_handler: Option<Arc<dyn agents_hub::ApprovalHandler>> = approval
        .as_ref()
        .map(|bridge| Arc::clone(bridge) as Arc<dyn agents_hub::ApprovalHandler>);
    // Interactive turns pause the wall-clock bound while an approval is pending,
    // so the kernel turn bound applies only to non-interactive sessions.
    let turn_timeout = if interactive { timeout } else { None };
    let kernel_timeout = if interactive { None } else { timeout };
    let resume = contract.resume;
    let persist_session = contract.persist_session.unwrap_or(false);
    let mcp_servers: Vec<agents_hub::McpServer> = contract
        .mcp_servers
        .map(|servers| servers.into_iter().map(Into::into).collect())
        .unwrap_or_default();
    let model = contract.model.map(Into::into);
    let reasoning_effort = contract.reasoning_effort;
    let binding = contract.binding;
    let sandbox_policy = contract
        .sandbox_policy
        .map_or(agents_hub::SandboxPolicy::HostDefault, Into::into);
    let instructions = contract.instructions;
    let max_turns = contract.max_turns;
    let env: Vec<(String, String)> = contract
        .env
        .map(|env| env.into_iter().map(Into::into).collect())
        .unwrap_or_default();
    let session = nsh_core::element::background(async move {
        hub.open_session(
            &runtime,
            SessionOptions::new(cwd)
                .with_profile(profile)
                .with_binding(binding)
                .with_permission_mode(permission_mode)
                .with_sandbox_policy(sandbox_policy)
                .with_instructions(instructions)
                .with_max_turns(max_turns)
                .with_env(env)
                .with_timeout(kernel_timeout)
                .with_model(model)
                .with_reasoning_effort(reasoning_effort)
                .with_resume(resume)
                .with_persist_session(persist_session)
                .with_mcp_servers(mcp_servers)
                .with_approval_handler(approval_handler),
        )
        .await
    })
    .await
    .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
    .map_err(refusal_with_driver_hint)?;
    Ok(OpenedSession {
        session,
        approval,
        turn_timeout,
    })
}

fn refusal_with_driver_hint(refused: agents_hub::Refused) -> JsError {
    let mut refused = refused;
    if refused.code == Refusal::Unsupported
        && refused
            .message
            .starts_with("no driver registered for transport")
    {
        refused.message.push_str(
            "; or enable the driver feature (or \"all-drivers\") under agents-hub-nshm.features in nsh.json",
        );
    }
    refusal_to_js_error(refused)
}

fn merge_close_error(close_error: Refused, context: &JsError, label: &str) -> JsError {
    let context_message = match context.code() {
        Some(code) => format!("{code}: {}", context.message()),
        None => context.message().to_owned(),
    };
    let context_dispatched = match context {
        JsError::Fields(fields) => fields
            .field("promptDispatched")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        _ => false,
    };
    let message = format!("{}; {label}: {context_message}", close_error.message);
    let dispatched = close_error.prompt_dispatched || context_dispatched;
    let mut error = refusal_to_js_error(close_error).with("promptDispatched", dispatched);
    if let JsError::Fields(fields) = &mut error {
        fields.message = message;
    }
    error
}

fn adaptation_view(entry: &agents_hub::manifest::Entry, adaptation: Adaptation) -> AdaptationView {
    let mut view = AdaptationView::from(adaptation);
    view.display_name = entry.display_name.clone();
    view.homepage = entry.homepage.clone();
    view.login_hint = entry.login_hint.clone();
    view.install_hint = entry.install_hint.clone();
    view
}

fn aggregate_host_auth(rows: &[ProfileBindingView]) -> HostAuthStatus {
    if rows
        .iter()
        .any(|row| row.host_auth == HostAuthStatus::Ready)
    {
        HostAuthStatus::Ready
    } else if rows
        .iter()
        .any(|row| row.host_auth == HostAuthStatus::Unavailable)
    {
        HostAuthStatus::Unavailable
    } else {
        HostAuthStatus::Unobserved
    }
}

fn extra_runtime_matches(extra: &RegisteredExtraRuntime, requested: &str) -> bool {
    extra.entry.id.trim().eq_ignore_ascii_case(requested)
        || extra
            .entry
            .command
            .as_deref()
            .is_some_and(|command| command.trim().eq_ignore_ascii_case(requested))
        || extra
            .entry
            .aliases
            .iter()
            .any(|alias| alias.trim().eq_ignore_ascii_case(requested))
}

fn extra_runtime_summary(
    hub: &agents_hub::AgentsHub,
    extra: &RegisteredExtraRuntime,
) -> RuntimeSummaryView {
    let adaptation = agents_hub::classify(
        &extra.entry,
        &Discovered::Verified(extra.handle.clone()),
        hub,
    );
    let profile_bindings: Vec<ProfileBindingView> = adaptation
        .profile_bindings
        .iter()
        .cloned()
        .map(Into::into)
        .collect();
    let host_auth = aggregate_host_auth(&profile_bindings);
    let mut adaptation = adaptation_view(&extra.entry, adaptation);
    let mut catalog_tier = adaptation.catalog_tier;
    if let Some(source) = extra.catalog_source {
        adaptation.catalog_available = true;
        adaptation.catalog_source = Some(source);
        adaptation.catalog_tier = CatalogTier::Catalog;
        adaptation.catalog_reason = None;
        catalog_tier = CatalogTier::Catalog;
    }
    RuntimeSummaryView {
        entry: extra.entry.id.clone(),
        display_name: extra.entry.display_name.clone(),
        homepage: extra.entry.homepage.clone(),
        login_hint: extra.entry.login_hint.clone(),
        install_hint: extra.entry.install_hint.clone(),
        status: RuntimeStatus::Verified,
        runtime: Some(RuntimeView {
            handle: extra.handle.as_str().to_owned(),
            entry: extra.entry.id.clone(),
        }),
        trust_failure_reason: None,
        adaptation,
        profile_bindings,
        host_auth,
        catalog_tier,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agents_hub::{
        AbortObservation as CoreAbortObservation, Attestation, Cleanup as CoreCleanup, DriverId,
        LeaderExit as CoreLeaderExit, ReclaimProof, ReclaimReason as CoreReclaimReason,
        TreeExit as CoreTreeExit,
    };
    use nsh_core::element::PropEnum;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    struct StubSession {
        state: Arc<CancelState>,
    }

    #[derive(Default)]
    struct CancelState {
        calls: AtomicUsize,
        finished: AtomicBool,
        survivors: bool,
        cancel_error: Option<Refusal>,
        release_cancel: Option<Arc<tokio::sync::Barrier>>,
        release_close: std::sync::Mutex<Option<Arc<tokio::sync::Barrier>>>,
        close_ready: AtomicBool,
        cancel_completed: AtomicBool,
    }

    #[async_trait]
    impl DriverSession for StubSession {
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
            Err(Refusal::Unsupported.into())
        }

        async fn cancel(&self) -> Result<(), Refused> {
            self.state.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(release) = &self.state.release_cancel {
                release.wait().await;
            }
            self.state.cancel_completed.store(true, Ordering::SeqCst);
            if let Some(code) = self.state.cancel_error {
                return Err(code.into());
            }
            if self.state.release_cancel.is_none() {
                return std::future::pending().await;
            }
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.state.finished.store(true, Ordering::SeqCst);
            self.state.close_ready.store(true, Ordering::SeqCst);
            let release_close = self.state.release_close.lock().expect("close gate").take();
            if let Some(release) = release_close {
                release.wait().await;
            }
            let (tree_exit, cleanup) = if self.state.survivors {
                (
                    CoreTreeExit::Alive {
                        survivors: vec![agents_hub::Survivor::new(4242, 1, "stub".to_owned())],
                    },
                    CoreCleanup::Failed {
                        detail: "stub survivor".to_owned(),
                    },
                )
            } else {
                (
                    CoreTreeExit::Gone,
                    CoreCleanup::Done {
                        escalated_to_kill: false,
                    },
                )
            };
            Ok(ReclaimProof::new(
                None,
                CoreReclaimReason::Shutdown,
                CoreLeaderExit::Gone,
                tree_exit,
                CoreAbortObservation::NotRequested,
                cleanup,
            ))
        }
    }

    fn test_session(state: Arc<CancelState>) -> Instance<Session> {
        Instance::new(Session::new(
            Box::new(StubSession { state }),
            SessionProfileView::Agentic,
            None,
            None,
        ))
    }

    #[tokio::test]
    async fn cancel_maps_nonresponsive_driver_to_timeout_and_keeps_driver_alive() {
        let state = Arc::new(CancelState {
            survivors: true,
            ..CancelState::default()
        });
        let instance = test_session(state.clone());
        let started = Instant::now();
        let error = Session::cancel(instance.clone())
            .await
            .expect_err("cancel deadline");
        assert_eq!(error.code(), Some("TIMEOUT"));
        assert!(
            started.elapsed() >= Duration::from_secs(5)
                && started.elapsed() < Duration::from_secs(7)
        );
        assert_eq!(state.calls.load(Ordering::SeqCst), 1);
        assert!(!state.finished.load(Ordering::SeqCst));

        let proof = Session::close(instance)
            .await
            .expect("driver remains closable");
        assert!(state.finished.load(Ordering::SeqCst));
        assert_eq!(proof.tree_exit, TreeExit::Alive);
        assert_eq!(proof.survivors, 1);
        assert_eq!(proof.cleanup, Cleanup::Failed);
        assert_eq!(proof.class, ReclaimClass::DescendantsAlive);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_observed_before_deadline_wins_over_timeout() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            finished: AtomicBool::new(true),
            release_cancel: Some(release.clone()),
            ..CancelState::default()
        });
        let instance = test_session(state.clone());
        let cancel_instance = instance.clone();
        tokio::task::LocalSet::new()
            .run_until(async {
                let cancel =
                    tokio::task::spawn_local(async move { Session::cancel(cancel_instance).await });
                tokio::task::yield_now().await;
                release.wait().await;
                cancel
                    .await
                    .expect("cancel task")
                    .expect("observed cancellation");
            })
            .await;
        assert_eq!(state.calls.load(Ordering::SeqCst), 1);
        assert!(state.finished.load(Ordering::SeqCst));
        let proof = Session::close(instance)
            .await
            .expect("close after consumed cancel");
        assert_eq!(proof.tree_exit, TreeExit::Gone);
    }

    #[tokio::test]
    async fn cancel_released_after_timeout_completes_before_close() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            release_cancel: Some(release.clone()),
            ..CancelState::default()
        });
        let instance = test_session(state.clone());
        let error = Session::cancel(instance.clone())
            .await
            .expect_err("cancel deadline");
        assert_eq!(error.code(), Some("TIMEOUT"));
        assert!(!state.cancel_completed.load(Ordering::SeqCst));
        release.wait().await;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !state.cancel_completed.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retained cancel completed");
        state.finished.store(true, Ordering::SeqCst);
        let proof = Session::close(instance)
            .await
            .expect("close reconciles completed cancel");
        assert_eq!(proof.tree_exit, TreeExit::Gone);
    }

    #[tokio::test]
    async fn cancel_late_refusal_is_returned_by_close() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            cancel_error: Some(Refusal::DescendantsAlive),
            release_cancel: Some(release.clone()),
            ..CancelState::default()
        });
        let instance = test_session(state.clone());
        let error = Session::cancel(instance.clone())
            .await
            .expect_err("cancel deadline");
        assert_eq!(error.code(), Some("TIMEOUT"));
        release.wait().await;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !state.cancel_completed.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retained cancel completed");
        let error = Session::close(instance.clone())
            .await
            .expect_err("late cancel refusal");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        assert!(
            instance.is_disposed(),
            "reclaimed close disposes even when a late cancel refusal is reported"
        );
        let error = Session::close(instance)
            .await
            .expect_err("reclaimed close disposes the session");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
        assert_eq!(error.message(), "handle is closed");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_close_first_disposes_after_success() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let release = Arc::new(tokio::sync::Barrier::new(2));
                let state = Arc::new(CancelState {
                    cancel_error: Some(Refusal::DescendantsAlive),
                    release_cancel: Some(release.clone()),
                    ..CancelState::default()
                });
                let instance = test_session(state.clone());
                let error = Session::cancel(instance.clone())
                    .await
                    .expect_err("cancel deadline");
                assert_eq!(error.code(), Some("TIMEOUT"));
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { Session::close(close_instance).await });
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !close.is_finished() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("close must win before late cancel release");
                release.wait().await;
                close.await.expect("close task").expect("initial close");
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !state.cancel_completed.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    tokio::task::yield_now().await;
                })
                .await
                .expect("late cancel completed");
                let error = Session::close(instance)
                    .await
                    .expect_err("closed session is disposed");
                assert_eq!(error.code(), Some("HANDLE_CLOSED"));
                assert_eq!(error.message(), "handle is closed");
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_close_simultaneously_ready_preserves_unread_refusal() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let release = Arc::new(tokio::sync::Barrier::new(2));
                let release_close = Arc::new(tokio::sync::Barrier::new(2));
                let state = Arc::new(CancelState {
                    cancel_error: Some(Refusal::DescendantsAlive),
                    release_cancel: Some(release.clone()),
                    release_close: std::sync::Mutex::new(Some(release_close.clone())),
                    ..CancelState::default()
                });
                let instance = test_session(state.clone());
                let error = Session::cancel(instance.clone())
                    .await
                    .expect_err("cancel deadline");
                assert_eq!(error.code(), Some("TIMEOUT"));
                let close_instance = instance.clone();
                let mut close = Box::pin(Session::close(close_instance));
                let waker = std::task::Waker::noop();
                let mut context = std::task::Context::from_waker(waker);
                assert!(
                    close.as_mut().poll(&mut context).is_pending(),
                    "close must wait while both readiness gates are held"
                );
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !state.close_ready.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("close background started");
                assert!(
                    close.as_mut().poll(&mut context).is_pending(),
                    "close must wait while both readiness gates are held"
                );
                assert!(!state.cancel_completed.load(Ordering::SeqCst));

                release.wait().await;
                tokio::time::timeout(Duration::from_secs(1), async {
                    while !state.cancel_completed.load(Ordering::SeqCst) {
                        tokio::task::yield_now().await;
                    }
                    tokio::task::yield_now().await;
                    tokio::task::yield_now().await;
                })
                .await
                .expect("cancel completed while close was waiting");
                release_close.wait().await;
                let error = tokio::time::timeout(Duration::from_secs(2), close)
                    .await
                    .expect("first close deadline")
                    .expect_err("unread cancellation refusal");
                assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
                assert!(
                    instance.is_disposed(),
                    "reclaimed close disposes even when the late cancel refusal is reported"
                );
                let error = tokio::time::timeout(Duration::from_secs(2), Session::close(instance))
                    .await
                    .expect("second close deadline")
                    .expect_err("successful close disposes the session");
                assert_eq!(error.code(), Some("HANDLE_CLOSED"));
                assert_eq!(error.message(), "handle is closed");
            })
            .await;
    }

    #[tokio::test]
    async fn successful_close_then_close_returns_handle_closed() {
        let state = Arc::new(CancelState::default());
        let instance = test_session(state);
        Session::close(instance.clone()).await.expect("first close");
        assert!(instance.is_disposed());
        let error = Session::close(instance).await.expect_err("second close");
        assert_eq!(error.code(), Some("HANDLE_CLOSED"));
        assert_eq!(error.message(), "handle is closed");
    }

    fn adaptation_hub(manifest: &agents_hub::manifest::Manifest) -> agents_hub::AgentsHub {
        let state = Arc::new(BoundaryState {
            permission_policy: true,
            ..BoundaryState::default()
        });
        let mut drivers: Vec<Arc<dyn Driver>> = Vec::new();
        let mut seen: Vec<Transport> = Vec::new();
        for entry in &manifest.entries {
            for binding in &entry.bindings {
                if !seen
                    .iter()
                    .any(|transport| agents_hub::same_transport(transport, &binding.transport))
                {
                    seen.push(binding.transport.clone());
                    drivers.push(Arc::new(BoundaryDriver {
                        transport: binding.transport.clone(),
                        state: state.clone(),
                    }));
                }
            }
        }
        agents_hub::AgentsHub::with_drivers(drivers, std::env::temp_dir())
    }

    fn adaptation_view(
        entry: &agents_hub::manifest::Entry,
        discovered: &Discovered,
        hub: &agents_hub::AgentsHub,
    ) -> AdaptationView {
        super::adaptation_view(entry, agents_hub::classify(entry, discovered, hub))
    }

    #[test]
    fn adaptations_serialize_without_host_details() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let hub = adaptation_hub(&manifest);
        let host_dir = tempfile::tempdir().expect("tempdir");
        let host_token = host_dir.path().display().to_string();
        let leak = format!("{host_token}/secret --profile sdk --mode rpc");
        let mut adaptations = Vec::new();
        for entry in &manifest.entries {
            let discovered = match entry.id.as_str() {
                "opencode" => Discovered::ProbeFailed(leak.clone()),
                "kimi" => Discovered::UntrustedFile(leak.clone()),
                _ => Discovered::Verified(agents_hub::RuntimeHandle::mint()),
            };
            adaptations.push(adaptation_view(entry, &discovered, &hub));
        }

        let view = DiscoveryView {
            runtimes: Vec::new(),
            not_installed: Vec::new(),
            probe_failed: Vec::new(),
            probe_failed_reasons: Vec::new(),
            untrusted: Vec::new(),
            untrusted_reasons: Vec::new(),
            adaptations,
            spellings: vec![SpellingView {
                spelling: "claude-code".to_owned(),
                entry: "claude".to_owned(),
            }],
        };
        let json = nsh_core::element::to_json(&view).expect("serialize discovery view");
        let encoded = serde_json::to_string(&json).expect("json text");
        let items = json["adaptations"].as_array().expect("adaptations array");
        assert_eq!(items.len(), manifest.entries.len());
        assert_eq!(
            json["spellings"],
            json!([{ "spelling": "claude-code", "entry": "claude" }])
        );
        for item in items {
            let object = item.as_object().expect("adaptation object");
            assert_eq!(object.len(), 13, "unexpected adaptation fields: {object:?}");
            for field in [
                "entry",
                "displayName",
                "homepage",
                "loginHint",
                "installHint",
                "status",
                "reason",
                "supportedProfiles",
                "profileBindings",
                "catalogAvailable",
                "catalogSource",
                "catalogTier",
                "catalogReason",
            ] {
                assert!(
                    object.contains_key(field),
                    "missing adaptation field {field}"
                );
            }
        }
        for forbidden in ["--mode", "--profile", "secret", &host_token] {
            assert!(
                !encoded.contains(forbidden),
                "adaptations leak {forbidden:?}: {encoded}"
            );
        }
        let expected_adaptation = |entry: &str, reason: &str| {
            let manifest_entry = manifest
                .entries
                .iter()
                .find(|candidate| candidate.id == entry)
                .expect("manifest entry");
            json!({
                "entry": entry,
                "displayName": manifest_entry.display_name.clone(),
                "homepage": manifest_entry.homepage.clone(),
                "loginHint": manifest_entry.login_hint.clone(),
                "installHint": manifest_entry.install_hint.clone(),
                "status": "probe_failed",
                "reason": reason,
                "supportedProfiles": ["agentic"],
                "profileBindings": [{
                    "binding": "agentic",
                    "profile": "agentic",
                    "status": "probe_failed",
                    "reason": reason,
                    "driver": "acp",
                    "capabilities": {
                        "streaming": true,
                        "cancel": true,
                        "permissionPolicy": true,
                        "mcpInjection": false,
                        "resume": false,
                    },
                    "supportsModelSelection": false,
                    "supportsModelProvider": false,
                    "supportsReasoningEffort": false,
                    "supportsServiceTier": false,
                    "supportsMultimodal": false,
                    "supportsSteering": false,
                    "supportsSandboxPolicy": false,
                    "supportsInstructions": false,
                    "supportsPersistSession": false,
                    "supportsMaxTurns": false,
                    "supportsSessionEnv": false,
                    "supportsSetModel": false,
                    "supportsInteractiveApproval": true,
                    "support": {
                        "streaming": "supported",
                        "cancel": "supported",
                        "permissionPolicy": "supported",
                        "mcpInjection": "not_implemented",
                        "resume": "not_implemented",
                    },
                    "pureReasoningSupport": {
                        "zeroToolSeal": "protocol_unsupported",
                        "destinationAttestation": "protocol_unsupported",
                    },
                    "structuredShotSupport": {
                        "outputSchema": "protocol_unsupported",
                    },
                    "hostAuth": "unobserved",
                }],
                "catalogAvailable": false,
                "catalogSource": null,
                "catalogTier": "unavailable",
                "catalogReason": "runtime_unverified",
            })
        };
        for (entry, reason) in [
            ("opencode", "discovery_probe_failed"),
            ("kimi", "untrusted_file"),
        ] {
            assert_eq!(
                items
                    .iter()
                    .find(|item| item["entry"] == entry)
                    .unwrap_or_else(|| panic!("{entry} adaptation")),
                &expected_adaptation(entry, reason)
            );
        }
    }

    #[test]
    fn concurrent_producers_publish_in_sequence_order() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = Arc::new(std::sync::Mutex::new(JsFrameSink {
            sender,
            mapper: EventMapper::default(),
            budget: FrameBudget::default(),
        }));
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let mut threads = Vec::new();
        for producer in 0..8 {
            let sink = sink.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..16 {
                    sink.lock()
                        .expect("sink lock")
                        .push(TurnFrame::Text {
                            delta: format!("producer-{producer}"),
                        })
                        .expect("queued");
                }
            }));
        }
        barrier.wait();
        for thread in threads {
            thread.join().expect("producer");
        }
        let mut sequences = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            sequences.push(frame.seq());
        }
        assert_eq!(sequences, (1..=128).collect::<Vec<_>>());
    }

    #[test]
    fn sink_delivers_burst_and_closure_refusal() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let mut sink = JsFrameSink {
            sender,
            mapper: EventMapper::default(),
            budget: FrameBudget::default(),
        };
        for _ in 0..128 {
            sink.push(TurnFrame::Text {
                delta: "burst".to_owned(),
            })
            .expect("burst frame");
        }
        let mut sequences = Vec::new();
        while let Ok(frame) = receiver.try_recv() {
            sequences.push(frame.seq());
        }
        assert_eq!(sequences, (1..=128).collect::<Vec<_>>());
        drop(receiver);
        assert_eq!(
            sink.push(TurnFrame::Text {
                delta: "closed".to_owned()
            })
            .expect_err("closed")
            .code,
            Refusal::Cancelled
        );
    }

    #[test]
    fn sink_refuses_turn_byte_budget_overflow_with_clear_error() {
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let mut sink = JsFrameSink {
            sender,
            mapper: EventMapper::default(),
            budget: FrameBudget::default(),
        };
        let chunk = "x".repeat(1024 * 1024);
        let mut error = None;
        for _ in 0..=crate::events::MAX_BYTES_PER_TURN / chunk.len() {
            if let Err(refused) = sink.push(TurnFrame::Text {
                delta: chunk.clone(),
            }) {
                error = Some(refused);
                break;
            }
        }
        let error = error.expect("byte budget overflow");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(error.message.contains("turn frame budget"));
    }

    #[test]
    fn probe_driver_names_are_snake_case() {
        for (driver, expected) in [
            (DriverId::Acp, "acp"),
            (DriverId::Claude, "claude"),
            (DriverId::Codex, "codex"),
            (DriverId::Dsh, "dsh"),
            (DriverId::OmpRpc, "omp_rpc"),
            (DriverId::OmpStructuredShot, "omp_structured_shot"),
            (DriverId::PiRpc, "pi_rpc"),
        ] {
            assert_eq!(crate::DriverId::from(driver).js_name(), expected);
        }
    }

    #[derive(Default)]
    struct BoundaryState {
        opened: AtomicUsize,
        permission_policy: bool,
        last_mode: Mutex<Option<agents_hub::PermissionMode>>,
        closes: AtomicUsize,
        hang: AtomicBool,
        cancelled: AtomicUsize,
        turn_error: Option<Refusal>,
        close_error: Option<Refusal>,
        close_diagnostics: bool,
        pure_reasoning: bool,
        turn_dispatched: AtomicBool,
    }

    struct BoundaryDriver {
        transport: Transport,
        state: Arc<BoundaryState>,
    }

    #[async_trait]
    impl Driver for BoundaryDriver {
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
                permission_policy: self.state.permission_policy,
                ..Capabilities::default()
            }
        }
        fn pure_reasoning_support(&self) -> agents_hub::PureReasoningSupport {
            agents_hub::PureReasoningSupport::all(if self.state.pure_reasoning {
                agents_hub::CapabilitySupport::Supported
            } else {
                agents_hub::CapabilitySupport::ProtocolUnsupported
            })
        }
        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport::new(
                runtime.clone(),
                DriverId::Acp,
                profile,
                self.declared(),
                self.support(),
                self.supported_profiles(),
                self.pure_reasoning_support(),
                self.structured_shot_support(),
                agents_hub::HostAuthStatus::Unobserved,
                Duration::ZERO,
            ))
        }
        async fn open(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            agents_hub::open_bounded(self, options, |options| async move {
                self.state.opened.fetch_add(1, Ordering::SeqCst);
                *self.state.last_mode.lock().expect("mode lock") = Some(options.permission_mode);
                Ok(Box::new(BoundarySession {
                    state: self.state.clone(),
                }) as Box<dyn DriverSession>)
            })
            .await
        }
    }

    #[tokio::test]
    async fn rust_constructor_injects_drivers_and_open_stays_builtin_only() {
        let directory = tempfile::tempdir().expect("tempdir");
        let transport = Transport::Rpc {
            protocol: "agents-hub-constructor-test".to_owned(),
            args: Vec::new(),
        };
        let state = Arc::new(BoundaryState {
            permission_policy: true,
            ..BoundaryState::default()
        });
        let hub = AgentsHub::with_extra_drivers(
            vec![Arc::new(BoundaryDriver {
                transport: transport.clone(),
                state,
            })],
            directory.path().to_path_buf(),
        );
        assert_eq!(hub.hub.cwd(), directory.path());
        assert!(hub.hub.driver(&transport).is_ok());

        let opened = AgentsHub::open(None).await.expect("open hub");
        assert!(opened.hub.driver(&transport).is_err());
    }

    struct BoundarySession {
        state: Arc<BoundaryState>,
    }

    #[async_trait]
    impl DriverSession for BoundarySession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                permission_policy: self.state.permission_policy,
                ..Capabilities::default()
            }
        }
        async fn attest(&self) -> Result<agents_hub::Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }
        async fn turn(
            &self,
            _request: TurnRequest,
            _sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            if self.state.hang.load(Ordering::SeqCst) {
                std::future::pending::<Result<TurnOutcome, Refused>>().await
            } else if let Some(error) = self.state.turn_error {
                let refused: Refused = error.into();
                Err(refused
                    .with_prompt_dispatched(self.state.turn_dispatched.load(Ordering::SeqCst)))
            } else {
                Ok(TurnOutcome {
                    stop: agents_hub::StopReason::EndTurn,
                    usage: None,
                })
            }
        }
        async fn cancel(&self) -> Result<(), Refused> {
            self.state.cancelled.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.state.closes.fetch_add(1, Ordering::SeqCst);
            if let Some(error) = self.state.close_error {
                let mut refused: Refused = error.into();
                if self.state.close_diagnostics {
                    refused = refused
                        .with_stage(agents_hub::FailureStage::Reclaim)
                        .with_exit_code(23)
                        .with_protocol_code(-32001);
                }
                return Err(refused);
            }
            Ok(ReclaimProof::new(
                None,
                CoreReclaimReason::Shutdown,
                CoreLeaderExit::Gone,
                CoreTreeExit::Gone,
                CoreAbortObservation::NotRequested,
                CoreCleanup::Failed {
                    detail: "session did not run reclaim".to_owned(),
                },
            ))
        }
    }

    fn register_boundary_driver(
        hub: &AgentsHub,
        protocol: &str,
        permission_policy: bool,
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        register_boundary_driver_with(hub, protocol, permission_policy, None, None)
    }

    fn register_boundary_driver_with(
        hub: &AgentsHub,
        protocol: &str,
        permission_policy: bool,
        turn_error: Option<Refusal>,
        close_error: Option<Refusal>,
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        register_boundary_driver_profiles(
            hub,
            protocol,
            permission_policy,
            turn_error,
            close_error,
            vec![SessionProfile::Agentic],
            false,
        )
    }

    fn register_boundary_driver_profiles(
        hub: &AgentsHub,
        protocol: &str,
        permission_policy: bool,
        turn_error: Option<Refusal>,
        close_error: Option<Refusal>,
        profiles: Vec<SessionProfile>,
        pure_reasoning: bool,
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        let state = Arc::new(BoundaryState {
            permission_policy,
            turn_error,
            close_error,
            pure_reasoning,
            ..BoundaryState::default()
        });
        register_boundary_driver_state(hub, protocol, state, profiles)
    }

    fn register_boundary_driver_state(
        hub: &AgentsHub,
        protocol: &str,
        state: Arc<BoundaryState>,
        profiles: Vec<SessionProfile>,
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        let transport = Transport::Rpc {
            protocol: protocol.to_owned(),
            args: Vec::new(),
        };
        hub.hub.register_driver(Arc::new(BoundaryDriver {
            transport: transport.clone(),
            state: state.clone(),
        }));
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("boundary-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("script mode");
        }
        let bindings = vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            profiles,
            transport.clone(),
        )];
        let verified =
            agents_hub::VerifiedRuntime::verify("boundary".to_owned(), bindings, None, &script)
                .expect("verified runtime");
        let handle = hub.hub.registry().issue(verified);
        (
            RuntimeView {
                handle: handle.as_str().to_owned(),
                entry: "boundary".to_owned(),
            },
            state,
            dir,
        )
    }

    fn refusal_diagnostic_fields(error: &JsError) -> Option<(&str, Option<i32>, Option<i64>)> {
        let JsError::Fields(fields) = error else {
            return None;
        };
        let stage = fields.field("stage").and_then(serde_json::Value::as_str)?;
        let exit_code = fields
            .field("exitCode")
            .and_then(serde_json::Value::as_i64)
            .and_then(|value| i32::try_from(value).ok());
        let protocol_code = fields
            .field("protocolCode")
            .and_then(serde_json::Value::as_i64);
        Some((stage, exit_code, protocol_code))
    }

    fn agentic_contract() -> ContractView {
        ContractView {
            profile: SessionProfileView::Agentic,
            binding: None,
            permission_mode: None,
            cwd: None,
            timeout_ms: None,
            model: None,
            reasoning_effort: None,
            resume: None,
            mcp_servers: None,
            sandbox_policy: None,
            instructions: None,
            max_turns: None,
            env: None,
            approval_timeout_ms: None,
            persist_session: None,
        }
    }

    #[tokio::test]
    async fn run_once_preserves_close_error_when_turn_and_close_fail() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, _state, _dir) = register_boundary_driver_with(
            &hub,
            "run-once-double-failure",
            true,
            Some(Refusal::ProtocolError),
            Some(Refusal::DescendantsAlive),
        );
        let error = AgentsHub::run_once(
            Instance::new(hub),
            runtime,
            agentic_contract(),
            TurnRequestView {
                profile: None,
                consent: None,
                prompt: "hello".to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
            None,
            None,
        )
        .await
        .expect_err("double failure must refuse");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        assert!(
            error.message().contains("turn error"),
            "missing turn context: {}",
            error.message()
        );
        assert!(
            error.message().contains("PROTOCOL_ERROR"),
            "missing turn code: {}",
            error.message()
        );
    }

    #[tokio::test]
    async fn run_once_preserves_close_error_when_prepare_fails() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, _state, _dir) = register_boundary_driver_with(
            &hub,
            "run-once-prepare-failure",
            true,
            None,
            Some(Refusal::DescendantsAlive),
        );
        let error = AgentsHub::run_once(
            Instance::new(hub),
            runtime,
            agentic_contract(),
            TurnRequestView {
                profile: Some(SessionProfileView::PureReasoning),
                consent: None,
                prompt: "hello".to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
            None,
            None,
        )
        .await
        .expect_err("prepare and close failure must refuse");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        assert!(
            error.message().contains("prepare error"),
            "missing prepare context: {}",
            error.message()
        );
        assert!(
            error.message().contains("INVALID_INPUT"),
            "missing prepare code: {}",
            error.message()
        );
    }

    fn assert_parsed_refusal(error: &JsError, code: RefusalCode, dispatched: bool) {
        let JsError::Fields(fields) = error else {
            panic!("refusal must attach fields");
        };
        let probe = nsh_core::element::from_json::<RefusalProbe>(&json!({
            "code": fields.field("code").cloned().unwrap_or(serde_json::Value::Null),
            "message": fields.message,
            "promptDispatched": fields.field("promptDispatched").cloned().unwrap_or(serde_json::Value::Null),
        }))
        .expect("refusal probe");
        let parsed = AgentsHub::parse_refusal(probe).expect("parsed refusal");
        assert_eq!(parsed.code, code);
        assert_eq!(parsed.prompt_dispatched, dispatched);
    }

    #[tokio::test]
    async fn run_once_marks_prompt_dispatched_when_turn_succeeds_and_close_fails() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, _state, _dir) = register_boundary_driver_with(
            &hub,
            "run-once-close-failure",
            true,
            None,
            Some(Refusal::DescendantsAlive),
        );
        let error = AgentsHub::run_once(
            Instance::new(hub),
            runtime,
            agentic_contract(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect_err("close failure after a successful turn must refuse");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_parsed_refusal(&error, RefusalCode::DescendantsAlive, true);
    }

    fn prompt_dispatched(error: &JsError) -> Option<bool> {
        let JsError::Fields(fields) = error else {
            return None;
        };
        fields
            .field("promptDispatched")
            .and_then(serde_json::Value::as_bool)
    }

    #[tokio::test]
    async fn prompt_dispatched_is_false_preflight_and_true_after_send() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver_with(
            &hub,
            "prompt-dispatch",
            true,
            Some(Refusal::ProtocolError),
            None,
        );
        let instance = Instance::new(hub);
        let preflight = AgentsHub::run_once(
            instance.clone(),
            runtime.clone(),
            agentic_contract(),
            TurnRequestView {
                profile: Some(SessionProfileView::PureReasoning),
                consent: None,
                prompt: "hello".to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
            None,
            None,
        )
        .await
        .expect_err("preflight refusal");
        assert_eq!(preflight.code(), Some("INVALID_INPUT"));
        assert_eq!(prompt_dispatched(&preflight), Some(false));

        state.turn_dispatched.store(true, Ordering::SeqCst);
        let post = AgentsHub::run_once(
            instance.clone(),
            runtime.clone(),
            agentic_contract(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect_err("post-send refusal");
        assert_eq!(post.code(), Some("PROTOCOL_ERROR"));
        assert_eq!(prompt_dispatched(&post), Some(true));
        assert_parsed_refusal(&post, RefusalCode::ProtocolError, true);

        let session = AgentsHub::open_session(instance, runtime, agentic_contract())
            .await
            .expect("open session");
        let error = Session::turn(
            Instance::new(session),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect_err("session turn post-send refusal");
        assert_eq!(error.code(), Some("PROTOCOL_ERROR"));
        assert_eq!(prompt_dispatched(&error), Some(true));
    }

    #[tokio::test]
    async fn prompt_dispatched_merges_onto_close_error() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver_with(
            &hub,
            "prompt-dispatch-merge",
            true,
            Some(Refusal::ProtocolError),
            Some(Refusal::DescendantsAlive),
        );
        state.turn_dispatched.store(true, Ordering::SeqCst);
        let error = AgentsHub::run_once(
            Instance::new(hub),
            runtime,
            agentic_contract(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect_err("double failure");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        assert_eq!(prompt_dispatched(&error), Some(true));
    }

    #[tokio::test]
    async fn run_once_double_failure_preserves_close_diagnostics() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let state = Arc::new(BoundaryState {
            permission_policy: true,
            turn_error: Some(Refusal::ProtocolError),
            close_error: Some(Refusal::DescendantsAlive),
            close_diagnostics: true,
            turn_dispatched: AtomicBool::new(true),
            ..BoundaryState::default()
        });
        let (runtime, _state, _dir) = register_boundary_driver_state(
            &hub,
            "run-once-diagnostic-failure",
            state,
            vec![SessionProfile::Agentic],
        );
        let error = AgentsHub::run_once(
            Instance::new(hub),
            runtime,
            agentic_contract(),
            TurnRequestView::new("hello".to_owned()),
            None,
            None,
        )
        .await
        .expect_err("double failure must refuse");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert_eq!(
            refusal_diagnostic_fields(&error),
            Some(("reclaim", Some(23), Some(-32001)))
        );
        assert!(
            error.message().contains("turn error"),
            "missing turn context: {}",
            error.message()
        );
        let JsError::Fields(fields) = &error else {
            panic!("double failure must attach fields");
        };
        let probe: RefusalDiagnosticProbe = nsh_core::element::from_json(&json!({
            "code": fields.field("code").cloned().unwrap_or(serde_json::Value::Null),
            "stage": fields.field("stage").cloned().unwrap_or(serde_json::Value::Null),
            "exitCode": fields.field("exitCode").cloned().unwrap_or(serde_json::Value::Null),
            "protocolCode": fields.field("protocolCode").cloned().unwrap_or(serde_json::Value::Null),
        }))
        .expect("diagnostic probe");
        assert_eq!(
            AgentsHub::refusal_stage(probe.clone()),
            Some(FailureStage::Reclaim)
        );
        assert_eq!(AgentsHub::refusal_exit_code(probe.clone()), Some(23));
        assert_eq!(AgentsHub::refusal_protocol_code(probe), Some(-32001));
    }

    #[cfg(unix)]
    #[test]
    fn merge_close_error_preserves_untrusted_trust_reason_and_stage() {
        let directory = tempfile::tempdir().expect("tempdir");
        let file = directory.path().join("not-executable");
        std::fs::write(&file, "#!/bin/sh\n").expect("fixture");
        let bindings = vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Rpc {
                protocol: "merge-trust-fixture".to_owned(),
                args: Vec::new(),
            },
        )];
        let close_error =
            agents_hub::VerifiedRuntime::verify("untrusted".to_owned(), bindings, None, &file)
                .expect_err("untrusted runtime");
        let context =
            refusal_to_js_error(Refused::from(Refusal::ProtocolError).with_prompt_dispatched(true));
        let error = merge_close_error(close_error, &context, "turn error");
        assert_eq!(error.code(), Some("UNTRUSTED_FILE"));
        assert_eq!(prompt_dispatched(&error), Some(true));
        assert!(error.message().contains("turn error"));
        let JsError::Fields(fields) = &error else {
            panic!("double failure must attach fields");
        };
        assert_eq!(fields.field("stage"), Some(&json!("trust")));
        assert_eq!(fields.field("trustReason"), Some(&json!("not_executable")));
    }

    #[tokio::test]
    async fn static_mode_session_opens_for_unmanaged_drivers() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver(&hub, "static-mode-unmanaged", false);
        let instance = Instance::new(hub);
        let capabilities = AgentsHub::inspect_profile(
            instance.clone(),
            runtime.clone(),
            SessionProfileView::Agentic,
        )
        .expect("profile inspection")
        .capabilities;
        assert!(!capabilities.permission_policy);
        let probed = AgentsHub::probe_for(
            instance.clone(),
            runtime.clone(),
            SessionProfileView::Agentic,
        )
        .await
        .expect("probe");
        assert!(!probed.negotiated.permission_policy);
        let session =
            AgentsHub::open_session(instance.clone(), runtime.clone(), agentic_contract())
                .await
                .expect("deny-all session opens on unmanaged driver");
        assert_eq!(state.opened.load(Ordering::SeqCst), 1);
        assert_eq!(
            *state.last_mode.lock().expect("mode lock"),
            Some(agents_hub::PermissionMode::DenyAll)
        );
        Session::close(Instance::new(session)).await.expect("close");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);

        let error = match AgentsHub::open_session(
            instance,
            runtime,
            agentic_contract().with_permission_mode(Some(PermissionMode::AllowAll)),
        )
        .await
        {
            Ok(_) => panic!("unmanaged driver must refuse allow-all"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert_eq!(
            state.opened.load(Ordering::SeqCst),
            1,
            "allow-all must refuse before open"
        );
    }

    #[tokio::test]
    async fn permission_mode_round_trips_into_driver_options_and_refuses_misplaced_modes() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver(&hub, "static-mode-managed", true);
        let instance = Instance::new(hub);
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime.clone(),
            agentic_contract().with_permission_mode(Some(PermissionMode::AllowAll)),
        )
        .await
        .expect("managed allow-all session");
        assert_eq!(
            *state.last_mode.lock().expect("mode lock"),
            Some(agents_hub::PermissionMode::AllowAll)
        );
        Session::close(Instance::new(session)).await.expect("close");

        let error = match AgentsHub::open_session(
            instance,
            runtime,
            ContractView::new(SessionProfileView::PureReasoning)
                .with_permission_mode(Some(PermissionMode::DenyAll)),
        )
        .await
        {
            Ok(_) => panic!("boundary driver lacks pure reasoning capabilities"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert_eq!(state.opened.load(Ordering::SeqCst), 1);
    }

    async fn open_boundary_agentic(
        protocol: &str,
    ) -> (
        Instance<Session>,
        Arc<dyn DriverSession>,
        Arc<BoundaryState>,
        tempfile::TempDir,
    ) {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, dir) = register_boundary_driver(&hub, protocol, true);
        let instance = Instance::new(hub);
        let session = AgentsHub::open_session(instance.clone(), runtime, agentic_contract())
            .await
            .expect("open agentic session");
        let driver = session.session.clone();
        (Instance::new(session), driver, state, dir)
    }

    #[tokio::test]
    async fn structured_shot_requires_schema() {
        let (_session, driver, _state, _dir) =
            open_boundary_agentic("prepare-structured-shot").await;
        let error = Session::prepare_turn(
            &driver,
            SessionProfileView::StructuredShot,
            TurnRequestView {
                profile: Some(SessionProfileView::StructuredShot),
                consent: None,
                prompt: r#"{"task":true}"#.to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
        )
        .await
        .expect_err("structured-shot requires a schema");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let prepared = Session::prepare_turn(
            &driver,
            SessionProfileView::StructuredShot,
            TurnRequestView {
                profile: Some(SessionProfileView::StructuredShot),
                consent: None,
                prompt: r#"{"task":true}"#.to_owned(),
                output_schema: Some(json!({"type": "object"})),
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
        )
        .await
        .expect("valid structured-shot request");
        assert_eq!(
            prepared.0,
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                r#"{"task":true}"#.to_owned(),
                json!({"type": "object"}),
            ))
        );
    }

    #[tokio::test]
    async fn turn_profile_must_match_session_profile() {
        let (_session, driver, _state, _dir) = open_boundary_agentic("profile-mismatch").await;
        let error = Session::prepare_turn(
            &driver,
            SessionProfileView::Agentic,
            TurnRequestView {
                profile: Some(SessionProfileView::PureReasoning),
                consent: None,
                prompt: "{}".to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
        )
        .await
        .expect_err("mismatched profile must be refused");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let error = Session::prepare_turn(
            &driver,
            SessionProfileView::PureReasoning,
            TurnRequestView {
                profile: Some(SessionProfileView::Agentic),
                consent: None,
                prompt: "hello".to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
        )
        .await
        .expect_err("mismatched profile must be refused");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
    }

    #[tokio::test]
    async fn permission_mode_on_pure_reasoning_is_invalid_input() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver_profiles(
            &hub,
            "profile-placement",
            true,
            None,
            None,
            vec![SessionProfile::Agentic, SessionProfile::PureReasoning],
            true,
        );
        let instance = Instance::new(hub);
        let error = match AgentsHub::open_session(
            instance.clone(),
            runtime.clone(),
            ContractView::new(SessionProfileView::PureReasoning)
                .with_permission_mode(Some(PermissionMode::AllowAll)),
        )
        .await
        {
            Ok(_) => panic!("mode on pure reasoning must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let error = match AgentsHub::open_session(
            instance.clone(),
            runtime.clone(),
            ContractView::new(SessionProfileView::PureReasoning).with_model(Some(
                ModelSelectionView::new("model".to_owned())
                    .with_provider(Some("provider".to_owned())),
            )),
        )
        .await
        {
            Ok(_) => panic!("model on pure reasoning must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let error =
            nsh_core::element::from_json::<ContractView>(&serde_json::json!({"profile": "bogus"}))
                .expect_err("unknown profile must be refused");
        assert!(error.0.contains("profile"), "unexpected: {}", error.0);
        assert_eq!(state.opened.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn timeout_bounds_the_turn() {
        struct NullSink;

        impl FrameSink for NullSink {
            fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver(&hub, "timeout-bound", true);
        state.hang.store(true, Ordering::SeqCst);
        let instance = Instance::new(hub);
        let session = AgentsHub::open_session(
            instance,
            runtime,
            agentic_contract().with_timeout_ms(Some(20)),
        )
        .await
        .expect("bounded session");
        let driver = session.session.clone();
        let request = Session::prepare_turn(
            &driver,
            SessionProfileView::Agentic,
            TurnRequestView {
                profile: Some(SessionProfileView::Agentic),
                consent: None,
                prompt: "hang".to_owned(),
                output_schema: None,
                instructions: None,
                attachments: Vec::new(),
                signal: None,
            },
        )
        .await
        .expect("agentic request");
        let started = Instant::now();
        let error = driver
            .turn(request.0, &mut NullSink)
            .await
            .expect_err("bounded turn must time out");
        assert_eq!(error.code, Refusal::Timeout);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(state.cancelled.load(Ordering::SeqCst), 1);
        Session::close(Instance::new(session)).await.expect("close");
    }

    #[tokio::test]
    async fn invalid_cwd_precedes_unknown_runtime_and_missing_driver() {
        let root = tempfile::tempdir().expect("tempdir");
        let missing = root.path().join("missing");
        let hub = AgentsHub::open(None).await.expect("hub");
        let transport = Transport::Rpc {
            protocol: "missing-driver".to_owned(),
            args: Vec::new(),
        };
        let script = root.path().join("runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("script mode");
        }
        let bindings = vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            transport.clone(),
        )];
        let verified =
            agents_hub::VerifiedRuntime::verify("boundary".to_owned(), bindings, None, &script)
                .expect("verified runtime");
        let handle = hub.hub.registry().issue(verified);
        let no_driver = RuntimeView {
            handle: handle.as_str().to_owned(),
            entry: "missing-driver".to_owned(),
        };
        let unknown = RuntimeView {
            handle: "rt_00000000000000000000000000000000".to_owned(),
            entry: "unknown".to_owned(),
        };
        let instance = Instance::new(hub);
        let contract =
            |cwd: std::path::PathBuf| agentic_contract().with_cwd(Some(cwd.display().to_string()));
        let error = match AgentsHub::open_session(
            instance.clone(),
            unknown.clone(),
            contract(root.path().to_path_buf()),
        )
        .await
        {
            Ok(_) => panic!("unknown runtime must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
        let error = match AgentsHub::open_session(
            instance.clone(),
            no_driver.clone(),
            contract(root.path().to_path_buf()),
        )
        .await
        {
            Ok(_) => panic!("missing driver must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        for expected in [
            "Cargo feature",
            "nsh.json",
            "agents-hub-nshm.features",
            "all-drivers",
        ] {
            assert!(
                error.message().contains(expected),
                "missing-driver refusal must name {expected:?}: {}",
                error.message()
            );
        }
        for runtime in [unknown, no_driver] {
            let error =
                match AgentsHub::open_session(instance.clone(), runtime, contract(missing.clone()))
                    .await
                {
                    Ok(_) => panic!("invalid cwd must be refused"),
                    Err(error) => error,
                };
            assert_eq!(error.code(), Some("INVALID_INPUT"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn session_dispose_kills_driver_owned_process_tree() {
        use agents_hub_dev::supervise::{ProcessTree, SpawnSpec, StdioMode, Supervisor};
        use std::os::unix::fs::PermissionsExt;

        struct DisposeDriver {
            cwd: PathBuf,
            pgid: Arc<Mutex<Option<u32>>>,
        }

        #[async_trait]
        impl Driver for DisposeDriver {
            fn id(&self) -> DriverId {
                DriverId::Acp
            }

            fn transport(&self) -> Transport {
                Transport::Rpc {
                    protocol: "agents-hub-dispose-test".to_owned(),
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

            async fn probe(
                &self,
                _runtime: &agents_hub::RuntimeHandle,
                _registry: &RuntimeRegistry,
                _profile: SessionProfile,
            ) -> Result<ProbeReport, Refused> {
                Err(Refusal::Unsupported.into())
            }

            async fn open(
                &self,
                _runtime: &agents_hub::RuntimeHandle,
                _registry: &RuntimeRegistry,
                _options: SessionOptions,
            ) -> Result<Box<dyn DriverSession>, Refused> {
                let spawned = Supervisor::new()
                    .spawn_isolated(SpawnSpec {
                        program: &self.cwd.join("runtime.sh"),
                        args: &[],
                        cwd: &self.cwd,
                        env: &[],
                        stdin: StdioMode::Piped,
                        stdout: StdioMode::Piped,
                        stderr: StdioMode::Null,
                    })
                    .await?;
                let id = spawned.id();
                *self.pgid.lock().expect("dispose pgid") = Some(id.pgid);
                let (tree, _stdio) = spawned.into_parts();
                Ok(Box::new(DisposeSession {
                    id: SessionHandle::mint(),
                    tree: Mutex::new(Some(tree)),
                }))
            }
        }

        struct DisposeSession {
            id: SessionHandle,
            tree: Mutex<Option<ProcessTree>>,
        }

        #[async_trait]
        impl DriverSession for DisposeSession {
            fn id(&self) -> SessionHandle {
                self.id.clone()
            }

            fn capabilities(&self) -> Capabilities {
                Capabilities {
                    streaming: true,
                    cancel: true,
                    permission_policy: true,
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
                Err(Refusal::Unsupported.into())
            }

            async fn cancel(&self) -> Result<(), Refused> {
                Ok(())
            }

            async fn close(&self) -> Result<ReclaimProof, Refused> {
                drop(self.tree.lock().expect("dispose tree").take());
                Err(Refusal::Unsupported.into())
            }
        }

        let dir = tempfile::tempdir().expect("temporary directory");
        let script = dir.path().join("runtime.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\ntrap '' TERM\n/bin/sleep 30 &\n: > ready\nexec /bin/sleep 30\n",
        )
        .expect("write dispose test program");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod dispose test program");
        let pgid = Arc::new(Mutex::new(None));
        let hub = agents_hub::AgentsHub::with_drivers(
            vec![Arc::new(DisposeDriver {
                cwd: dir.path().to_path_buf(),
                pgid: pgid.clone(),
            })],
            dir.path().to_path_buf(),
        );
        let verified = agents_hub::VerifiedRuntime::verify(
            "dispose-test".to_owned(),
            vec![agents_hub::ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Rpc {
                    protocol: "agents-hub-dispose-test".to_owned(),
                    args: Vec::new(),
                },
            )],
            None,
            &script,
        )
        .expect("verified dispose runtime");
        let handle = hub.registry().issue(verified);
        let instance = Instance::new(AgentsHub {
            hub,
            extra_runtimes: Vec::new(),
            lifecycle: Arc::new(RwLock::new(())),
            sessions: new_session_tracker(),
        });
        let session = Instance::new(
            AgentsHub::open_session(
                instance,
                RuntimeView {
                    handle: handle.as_str().to_owned(),
                    entry: "dispose-test".to_owned(),
                },
                agentic_contract(),
            )
            .await
            .expect("open dispose session"),
        );
        for _ in 0..400 {
            if dir.path().join("ready").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(dir.path().join("ready").exists());
        let pgid = pgid.lock().expect("dispose pgid").expect("spawned pgid");

        session.dispose();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let output = std::process::Command::new("/bin/ps")
                .args(["-axo", "pgid=,stat="])
                .output()
                .expect("process table");
            let survivors = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| {
                    let mut fields = line.split_whitespace();
                    fields.next().and_then(|value| value.parse::<u32>().ok()) == Some(pgid)
                        && fields.next().is_some_and(|state| !state.starts_with('Z'))
                })
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if survivors.is_empty() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "disposed session left live process-group members: {survivors:?}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[cfg(all(test, unix, feature = "omp-rpc"))]
mod omp_nshm_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use agents_hub::{StopReason, VerifiedRuntime};

    const MODEL: &str = r#"{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}"#;
    const OTHER_MODEL: &str = r#"{"provider":"loopback","id":"other-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}"#;

    const OMP_SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' '{"type":"ready","supportedProtocolVersions":[2]}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"type":"negotiate_protocol"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
      ;;
    *'"type":"set_fast_mode"'*|*'"type":"set_auto_compaction"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"enabled":false}}\n' "$id"
      ;;
    *'"type":"clear_context"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
      ;;
    *'"type":"get_state"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"systemPrompt":__SYSTEM_PROMPT__,"dumpTools":[],"messageCount":0,"model":__STATE_MODEL__}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"models":[__LIST_MODEL__]}}\n' "$id"
      ;;
    *'"type":"prompt"'*)
      printf '%s\n' "$line" >> '__PROMPT_LOG__'
      printf '{"type":"response","id":"%s","success":true,"data":{"agentInvoked":true}}\n' "$id"
      printf '%s\n' '{"type":"message_end","message":{"role":"assistant","provider":"loopback","model":"synthetic-model"}}'
      printf '{"type":"prompt_result","id":"%s","status":"completed","sessionSettled":true}\n' "$id"
      ;;
    *'"type":"get_last_assistant_text"'*)
      printf '{"type":"response","id":"%s","success":true,"data":{"text":"assistant-ok"}}\n' "$id"
      ;;
  esac
done
"#;

    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<TurnFrame>>);

    impl FrameSink for RecordingSink {
        fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
            self.0.lock().expect("sink lock").push(frame);
            Ok(())
        }
    }

    async fn open_omp_session(
        root: &Path,
        prompt_log: &Path,
        system_prompt: &str,
        state_model: &str,
        list_model: &str,
    ) -> (Instance<Session>, Arc<dyn DriverSession>) {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).expect("test bin");
        let script = bin.join("omp");
        let rendered = OMP_SCRIPT
            .replace("__SYSTEM_PROMPT__", system_prompt)
            .replace("__STATE_MODEL__", state_model)
            .replace("__LIST_MODEL__", list_model)
            .replace("__PROMPT_LOG__", &prompt_log.to_string_lossy());
        fs::write(&script, rendered).expect("test script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("script mode");
        let caller = root.join("caller");
        fs::create_dir_all(&caller).expect("caller cwd");
        let hub = AgentsHub::open(Some(
            OpenOptions::new().with_cwd(Some(caller.to_string_lossy().into_owned())),
        ))
        .await
        .expect("hub");
        let transport = Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![agents_hub::ProfileBinding::new(
            "pure_reasoning".to_owned(),
            vec![SessionProfile::PureReasoning],
            transport.clone(),
        )];
        let verified = VerifiedRuntime::verify("omp".to_owned(), bindings, None, &script)
            .expect("verified test runtime");
        let handle = hub.hub.registry().issue(verified);
        let session = AgentsHub::open_session(
            Instance::new(hub),
            RuntimeView {
                handle: handle.as_str().to_owned(),
                entry: "omp".to_owned(),
            },
            ContractView::new(SessionProfileView::PureReasoning),
        )
        .await
        .expect("open session");
        let session = Instance::new(session);
        let driver_session = session.with(|value| value.session.clone());
        (session, driver_session)
    }

    fn turn_request(consent: Option<DestinationView>) -> TurnRequestView {
        TurnRequestView {
            profile: Some(SessionProfileView::PureReasoning),
            consent,
            prompt: r#"{"hello":"world"}"#.to_owned(),
            output_schema: Some(serde_json::json!({"type": "object"})),
            instructions: None,
            attachments: Vec::new(),
            signal: None,
        }
    }

    fn consent() -> DestinationView {
        DestinationView {
            provider: "loopback".to_owned(),
            model_id: "synthetic-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "http://127.0.0.1:43117/v1".to_owned(),
        }
    }

    #[tokio::test]
    async fn consented_omp_first_turn_writes_one_prompt_through_nshm_session() {
        let temp = tempfile::tempdir().expect("tempdir");
        let prompt_log = temp.path().join("prompts.log");
        let (session, driver_session) =
            open_omp_session(temp.path(), &prompt_log, "[]", MODEL, MODEL).await;
        let (request, _signal) = Session::prepare_turn(
            &driver_session,
            SessionProfileView::PureReasoning,
            turn_request(Some(consent())),
        )
        .await
        .expect("prepare consented first turn");
        let mut sink = RecordingSink::default();
        let outcome = driver_session.turn(request, &mut sink).await.expect("turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(
            sink.0.lock().expect("sink").as_slice(),
            &[TurnFrame::Text {
                delta: "assistant-ok".to_owned()
            }]
        );
        let prompt_lines = fs::read_to_string(&prompt_log).expect("prompt log");
        assert_eq!(
            prompt_lines
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count(),
            1
        );
        let proof = Session::close(session).await.expect("close");
        assert_eq!(proof.class, ReclaimClass::Reclaimed);
    }

    #[tokio::test]
    async fn omp_mismatch_seal_and_missing_consent_write_zero_prompts() {
        for (name, system_prompt, state_model, list_model, expected) in [
            ("mismatch", "[]", MODEL, OTHER_MODEL, "PROTOCOL_ERROR"),
            (
                "seal",
                r#"[{"type":"text","text":"ambient"}]"#,
                MODEL,
                MODEL,
                "SEAL_SYSTEM_PROMPT_NOT_EMPTY",
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            let prompt_log = temp.path().join("prompts.log");
            let (session, driver_session) = open_omp_session(
                temp.path(),
                &prompt_log,
                system_prompt,
                state_model,
                list_model,
            )
            .await;
            let (request, _signal) = Session::prepare_turn(
                &driver_session,
                SessionProfileView::PureReasoning,
                turn_request(Some(consent())),
            )
            .await
            .unwrap_or_else(|error| panic!("{name}: prepare failed: {error:?}"));
            let mut sink = RecordingSink::default();
            let error = driver_session
                .turn(request, &mut sink)
                .await
                .expect_err("refused prelude");
            assert_eq!(error.code.as_str(), expected, "case {name}");
            let logged = fs::read_to_string(&prompt_log).unwrap_or_default();
            assert_eq!(
                logged
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count(),
                0,
                "case {name} wrote a prompt"
            );
            let proof = Session::close(session).await.expect("close after refusal");
            assert_eq!(proof.class, ReclaimClass::Reclaimed, "case {name}");
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let prompt_log = temp.path().join("prompts.log");
        let (session, driver_session) =
            open_omp_session(temp.path(), &prompt_log, "[]", MODEL, MODEL).await;
        let error = Session::prepare_turn(
            &driver_session,
            SessionProfileView::PureReasoning,
            turn_request(None),
        )
        .await
        .expect_err("missing consent");
        assert_eq!(error.code(), Some("CONSENT_MISSING"));
        let logged = fs::read_to_string(&prompt_log).unwrap_or_default();
        assert!(logged.trim().is_empty());
        let proof = Session::close(session).await.expect("close without spawn");
        assert_eq!(proof.tree_exit, TreeExit::Gone);
    }
}
