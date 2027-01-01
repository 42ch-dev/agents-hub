//! Non-published loopback and fixture development drivers for `agents-hub`.
//!
//! Every driver here reaches the kernel only through its public extension
//! points: [`agents_hub::Driver`], [`agents_hub::VerifiedRuntime::verify`] and
//! the Rust-only NSHM extra-runtime constructor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents_hub::discovery::Discovered;
use agents_hub::manifest::Entry;
use agents_hub::{
    Driver, ProfileBinding, Refusal, Refused, SessionProfile, Transport, VerifiedRuntime,
};
// Shared kernel supervise sources resolve `crate::FailureStage` from this root.
#[allow(unused_imports)]
pub(crate) use agents_hub::FailureStage;
use agents_hub_nshm::{
    AcpAgentSpecView, AdaptationView, AgentsHub, ApprovalAnswer, ApprovalRequestView,
    CapabilityView, CatalogSource, ContractView, DiscoveryOptionsView, DiscoveryView,
    DoctorOptionsView, DoctorReportView, FrameView, HarnessCatalogEntryView, HarnessIconView,
    ModelCatalogView, ModelSelectionView, ModelView, OpenOptions, ProbeView, ProfileBindingView,
    ReclaimProofView, RecoveryClass, RefusalCode, RefusalProbe, RefusalTrustProbe, RefusalView,
    RunOnceResultView, RuntimeSummaryView, RuntimeView, Session, SessionProfileView,
    TrustFailureReason, TurnOutcomeView, TurnRequestView, refusal_to_js_error,
};
use nsh_core::element::{Callback, Instance, JsError, Registry, class, native_module};

mod codex;
mod dsh;
mod fixture;
mod fixture_process;
mod latency;
mod launcher;
mod omp_rpc;
pub mod supervise;

mod refusal {
    pub use agents_hub::{FailureStage, Refusal, Refused};
}

pub use codex::CodexCatalogDriver;
pub use dsh::{DshApi, DshLoopbackDriver, DshModelConfig};
pub use fixture::{HubFake, ScriptedDriver, ScriptedFallbackDriver};
pub use fixture_process::{LatencyDriver, PROTOCOL as LATENCY_PROTOCOL};
pub use latency::{FrameMeasurement, LatencyFrameView, LatencyState, LatencyTurnView};
pub use omp_rpc::{OmpRpcCatalogDriver, OmpRpcLoopbackConfig, OmpRpcLoopbackDriver};

fn handle_closed() -> JsError {
    refusal_to_js_error(Refused::from(Refusal::HandleClosed))
}

fn scripted_entry() -> Entry {
    Entry::new(
        "fixture-scripted".to_owned(),
        None,
        None,
        Vec::new(),
        vec![
            ProfileBinding::new(
                "fixture".to_owned(),
                ScriptedDriver.supported_profiles(),
                ScriptedDriver.transport(),
            ),
            ProfileBinding::new(
                "fixture-fallback".to_owned(),
                ScriptedFallbackDriver.supported_profiles(),
                ScriptedFallbackDriver.transport(),
            ),
        ],
        None,
    )
}

fn latency_entry() -> Entry {
    Entry::new(
        "fixture-latency-process".to_owned(),
        None,
        None,
        Vec::new(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            LatencyDriver::new().transport(),
        )],
        None,
    )
}

fn verify_entry(entry: &Entry, executable: &Path) -> Result<VerifiedRuntime, Refused> {
    VerifiedRuntime::verify(
        entry.id.clone(),
        entry.bindings.clone(),
        entry.catalog.clone(),
        executable,
    )
}

fn latency_adaptation(entry: &Entry) -> agents_hub::Adaptation {
    let driver_hub = agents_hub::AgentsHub::with_drivers(
        vec![Arc::new(LatencyDriver::new())],
        std::env::temp_dir(),
    );
    agents_hub::classify(entry, &Discovered::NotInstalled, &driver_hub)
}

fn aggregate_host_auth(
    rows: &[agents_hub::ProfileBindingAdaptation],
) -> agents_hub::HostAuthStatus {
    if rows
        .iter()
        .any(|row| row.host_auth == agents_hub::HostAuthStatus::Ready)
    {
        agents_hub::HostAuthStatus::Ready
    } else if rows
        .iter()
        .any(|row| row.host_auth == agents_hub::HostAuthStatus::Unavailable)
    {
        agents_hub::HostAuthStatus::Unavailable
    } else {
        agents_hub::HostAuthStatus::Unobserved
    }
}

fn missing_latency_summary(entry: &Entry) -> agents_hub::RuntimeSummary {
    let adaptation = latency_adaptation(entry);
    let host_auth = aggregate_host_auth(&adaptation.profile_bindings);
    let profile_bindings = adaptation.profile_bindings.clone();
    let catalog_tier = adaptation.catalog_tier;
    // Core records are non_exhaustive outside agents-hub; project through serde.
    serde_json::from_value(serde_json::json!({
        "entry": entry.id,
        "display_name": entry.display_name,
        "homepage": entry.homepage,
        "login_hint": entry.login_hint,
        "install_hint": entry.install_hint,
        "status": agents_hub::RuntimeStatus::NotInstalled,
        "runtime": null,
        "trust_failure_reason": null,
        "adaptation": adaptation,
        "profile_bindings": profile_bindings,
        "host_auth": host_auth,
        "catalog_tier": catalog_tier,
    }))
    .expect("missing latency summary fields match core RuntimeSummary")
}

fn missing_latency_doctor_entry(entry: &Entry) -> agents_hub::DoctorEntry {
    let summary = missing_latency_summary(entry);
    let fix_hint = summary
        .install_hint
        .clone()
        .unwrap_or_else(|| "Install the runtime and ensure its command is on PATH.".to_owned());
    serde_json::from_value(serde_json::json!({
        "entry": summary.entry,
        "display_name": summary.display_name,
        "homepage": summary.homepage,
        "login_hint": summary.login_hint,
        "install_hint": summary.install_hint,
        "status": summary.status,
        "runtime": null,
        "trust_failure_reason": summary.trust_failure_reason,
        "fix_hint": fix_hint,
        "adaptation": summary.adaptation,
        "profile_bindings": summary.profile_bindings,
        "host_auth": summary.host_auth,
        "catalog_tier": summary.catalog_tier,
        "probe_profile": null,
        "probe_latency_ms": null,
        "probe_host_auth": null,
        "probe_failure_stage": null,
        "probe_refusal": null,
    }))
    .expect("missing latency doctor entry fields match core DoctorEntry")
}

fn missing_latency_matches(entry: &Entry, filter: &str) -> bool {
    entry.id.eq_ignore_ascii_case(filter)
        || entry
            .command
            .as_deref()
            .is_some_and(|command| command.trim().eq_ignore_ascii_case(filter))
        || entry
            .aliases
            .iter()
            .any(|alias| alias.trim().eq_ignore_ascii_case(filter))
}

struct DevHub {
    hub: AgentsHub,
    missing_latency: Option<Entry>,
    scripted_handle: String,
}

fn build_nshm_hub(
    cwd: impl Into<PathBuf>,
    executable: &Path,
    latency_fixture: Option<PathBuf>,
) -> Result<DevHub, JsError> {
    let scripted_entry = scripted_entry();
    let scripted_runtime =
        verify_entry(&scripted_entry, executable).map_err(refusal_to_js_error)?;
    let scripted_handle = scripted_runtime.handle.as_str().to_owned();
    let latency_entry = latency_entry();
    let explicit_fixture = latency_fixture.is_some();
    let helper = latency_fixture.or_else(|| fixture_process::fixture_path(executable));
    let mut drivers: Vec<Arc<dyn Driver>> =
        vec![Arc::new(ScriptedDriver), Arc::new(ScriptedFallbackDriver)];
    let mut runtimes = vec![
        agents_hub_nshm::ExtraRuntime::new(scripted_entry, scripted_runtime)
            .with_catalog_source(Some(CatalogSource::KimiProviderList)),
    ];
    let mut missing_latency = None;
    if let Some(helper) = helper {
        match verify_entry(&latency_entry, &helper) {
            Ok(runtime) => {
                drivers.push(Arc::new(LatencyDriver::new().with_fixture(helper)));
                runtimes.push(agents_hub_nshm::ExtraRuntime::new(latency_entry, runtime));
            }
            Err(error) if explicit_fixture => return Err(refusal_to_js_error(error)),
            Err(_) => missing_latency = Some(latency_entry),
        }
    } else {
        missing_latency = Some(latency_entry);
    }
    if let (Some(base_url), Some(model_id), Some(program)) = (
        std::env::var_os("AGENTS_HUB_LOOPBACK_BASE_URL"),
        std::env::var_os("AGENTS_HUB_LOOPBACK_MODEL"),
        std::env::var_os("AGENTS_HUB_LOOPBACK_PROGRAM"),
    ) {
        let driver = OmpRpcLoopbackDriver::new(OmpRpcLoopbackConfig {
            provider: "loopback".to_owned(),
            model_id: model_id.to_string_lossy().into_owned(),
            api: "openai-completions".to_owned(),
            base_url: base_url.to_string_lossy().into_owned(),
        })
        .map_err(refusal_to_js_error)?;
        let entry = Entry::new(
            "omp-loopback".to_owned(),
            None,
            None,
            Vec::new(),
            vec![ProfileBinding::new(
                "pure_reasoning".to_owned(),
                vec![SessionProfile::PureReasoning],
                Transport::Rpc {
                    protocol: omp_rpc::LOOPBACK_PROTOCOL.to_owned(),
                    args: Vec::new(),
                },
            )],
            None,
        );
        let runtime = verify_entry(&entry, Path::new(&program)).map_err(refusal_to_js_error)?;
        drivers.push(Arc::new(driver));
        runtimes.push(agents_hub_nshm::ExtraRuntime::new(entry, runtime));
    }
    let hub = AgentsHub::with_extra_runtimes(drivers, cwd, runtimes);
    Ok(DevHub {
        hub,
        missing_latency,
        scripted_handle,
    })
}

/// Native Shell factory for the non-published scripted backend.
#[class]
pub struct DevAgentsHub {
    hub: Instance<AgentsHub>,
    missing_latency: Option<Entry>,
    scripted_handle: String,
}

impl DevAgentsHub {
    /// Rust-only test hook that wraps an explicitly built NSHM hub.
    #[must_use]
    pub fn with_nshm_hub(hub: AgentsHub) -> Self {
        Self {
            hub: Instance::new(hub),
            missing_latency: None,
            scripted_handle: String::new(),
        }
    }

    /// Returns the sanitized failure stage attached to a refusal-shaped error.
    #[must_use]
    pub fn refusal_stage(
        error: agents_hub_nshm::RefusalDiagnosticProbe,
    ) -> Option<agents_hub_nshm::FailureStage> {
        AgentsHub::refusal_stage(error)
    }

    /// Returns the process exit code attached to a refusal-shaped error.
    #[must_use]
    pub fn refusal_exit_code(error: agents_hub_nshm::RefusalDiagnosticProbe) -> Option<i32> {
        AgentsHub::refusal_exit_code(error)
    }

    /// Returns the protocol error code attached to a refusal-shaped error.
    #[must_use]
    pub fn refusal_protocol_code(error: agents_hub_nshm::RefusalDiagnosticProbe) -> Option<i64> {
        AgentsHub::refusal_protocol_code(error)
    }

    /// Validates a JSON Schema against the portable strict-object subset.
    ///
    /// # Errors
    /// Returns `INVALID_INPUT` naming the JSON pointer when the schema leaves the subset.
    pub fn validate_output_schema(schema: serde_json::Value) -> Result<(), JsError> {
        AgentsHub::validate_output_schema(schema)
    }

    /// Rust-only test hook for an explicitly built latency helper.
    pub async fn open_with_latency_fixture(
        options: Option<OpenOptions>,
        latency_fixture: Option<PathBuf>,
    ) -> Result<Self, JsError> {
        let executable = std::env::current_exe()
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::UntrustedFile)))?;
        Self::open_with_host_executable(options, executable, latency_fixture).await
    }

    /// Rust-only test hook that controls helper discovery beside a host executable.
    pub async fn open_with_host_executable(
        options: Option<OpenOptions>,
        executable: PathBuf,
        latency_fixture: Option<PathBuf>,
    ) -> Result<Self, JsError> {
        let cwd = options
            .and_then(|options| options.cwd)
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let dev = build_nshm_hub(cwd, &executable, latency_fixture)?;
        Ok(Self {
            hub: Instance::new(dev.hub),
            missing_latency: dev.missing_latency,
            scripted_handle: dev.scripted_handle,
        })
    }
}

#[class]
impl DevAgentsHub {
    /// Opens a Native Shell hub with the development-only drivers and runtimes.
    pub async fn open(options: Option<OpenOptions>) -> Result<Self, JsError> {
        Self::open_with_latency_fixture(options, None).await
    }

    /// Returns every stable refusal code in wire order.
    #[must_use]
    pub fn refusal_codes() -> Vec<RefusalCode> {
        AgentsHub::refusal_codes()
    }

    /// Returns the stable capability names in declaration order.
    #[must_use]
    pub fn capability_names() -> Vec<String> {
        AgentsHub::capability_names()
    }

    /// Returns static harness presentation metadata in manifest order.
    #[must_use]
    pub fn harness_catalog() -> Vec<HarnessCatalogEntryView> {
        AgentsHub::harness_catalog()
    }

    /// Resolves one harness presentation by canonical id or alias.
    #[must_use]
    pub fn harness_meta(id_or_alias: String) -> Option<HarnessCatalogEntryView> {
        AgentsHub::harness_meta(id_or_alias)
    }

    /// Returns the built-in icon for a harness, or `None` for an unknown key.
    #[must_use]
    pub fn harness_icon(id_or_alias: String) -> Option<HarnessIconView> {
        AgentsHub::harness_icon(id_or_alias)
    }

    /// Returns a built-in icon when known, otherwise a deterministic monogram fallback.
    #[must_use]
    pub fn harness_icon_or_fallback(
        id_or_alias: String,
        display_name: Option<String>,
    ) -> HarnessIconView {
        AgentsHub::harness_icon_or_fallback(id_or_alias, display_name)
    }

    /// Returns an opaque runtime view for a well-formed token.
    #[must_use]
    pub fn parse_runtime(token: String) -> Option<RuntimeView> {
        AgentsHub::parse_runtime(token)
    }

    /// Returns a refusal view when the error carries a stable code.
    #[must_use]
    pub fn parse_refusal(error: RefusalProbe) -> Option<RefusalView> {
        AgentsHub::parse_refusal(error)
    }

    /// Reports whether a refusal-shaped value can be retried unchanged.
    #[must_use]
    pub fn refusal_retryable(error: RefusalProbe) -> bool {
        AgentsHub::refusal_retryable(error)
    }

    /// Returns how a caller can recover from a refusal; non-refusals are permanent.
    #[must_use]
    pub fn refusal_recovery_class(error: RefusalProbe) -> RecoveryClass {
        AgentsHub::refusal_recovery_class(error)
    }

    /// Returns the sanitized trust failure reason for an untrusted-file refusal.
    #[must_use]
    pub fn refusal_trust_reason(error: RefusalTrustProbe) -> Option<TrustFailureReason> {
        AgentsHub::refusal_trust_reason(error)
    }

    /// Discovers built-in and development-only verified runtimes.
    pub async fn discover(
        this: Instance<Self>,
        options: Option<DiscoveryOptionsView>,
    ) -> Result<DiscoveryView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, missing_latency) =
            this.with(|value| (value.hub.clone(), value.missing_latency.clone()));
        let mut view = AgentsHub::discover(hub, options).await?;
        if let Some(entry) = missing_latency {
            view.not_installed.push(entry.id.clone());
            let adaptation: AdaptationView = latency_adaptation(&entry).into();
            view.adaptations.push(adaptation);
        }
        Ok(view)
    }

    /// Runs discovery and returns joined metadata, verdict and adaptation rows per manifest entry.
    pub async fn discover_summary(
        this: Instance<Self>,
        options: Option<DiscoveryOptionsView>,
    ) -> Result<Vec<RuntimeSummaryView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, missing_latency) =
            this.with(|value| (value.hub.clone(), value.missing_latency.clone()));
        let mut views = AgentsHub::discover_summary(hub, options).await?;
        if let Some(entry) = missing_latency {
            views.push(missing_latency_summary(&entry).into());
        }
        Ok(views)
    }

    /// Diagnoses selected manifest entries without sending prompts or reading credentials.
    pub async fn doctor(
        this: Instance<Self>,
        options: Option<DoctorOptionsView>,
    ) -> Result<DoctorReportView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, missing_latency) =
            this.with(|value| (value.hub.clone(), value.missing_latency.clone()));
        let Some(entry) = missing_latency else {
            return AgentsHub::doctor(hub, options).await;
        };
        let filter = options
            .as_ref()
            .and_then(|options| options.entry.as_deref())
            .map(|filter| filter.trim().to_owned());
        if let Some(filter) = filter.as_deref()
            && missing_latency_matches(&entry, filter)
        {
            let report: agents_hub::DoctorReport = serde_json::from_value(serde_json::json!({
                "entries": [missing_latency_doctor_entry(&entry)],
            }))
            .expect("missing latency doctor report fields match core DoctorReport");
            return Ok(report.into());
        }
        let mut report = AgentsHub::doctor(hub, options).await?;
        if filter.is_none() {
            report
                .entries
                .push(missing_latency_doctor_entry(&entry).into());
        }
        Ok(report)
    }

    /// Resolves a built-in or development-only runtime by canonical id or alias.
    ///
    /// A missing latency helper is never returned as a runtime.
    pub async fn find_runtime(
        this: Instance<Self>,
        entry: String,
        options: Option<DiscoveryOptionsView>,
    ) -> Result<Option<RuntimeView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, missing_latency) =
            this.with(|value| (value.hub.clone(), value.missing_latency.clone()));
        let entry = entry.trim();
        if let Some(missing) = missing_latency
            && (missing.id.eq_ignore_ascii_case(entry)
                || missing
                    .command
                    .as_deref()
                    .is_some_and(|command| command.trim().eq_ignore_ascii_case(entry))
                || missing
                    .aliases
                    .iter()
                    .any(|alias| alias.trim().eq_ignore_ascii_case(entry)))
        {
            return Ok(None);
        }
        AgentsHub::find_runtime(hub, entry.to_owned(), options).await
    }

    /// Registers a custom ACP agent and returns its opaque runtime view.
    pub async fn register_acp_agent(
        this: Instance<Self>,
        spec: AcpAgentSpecView,
    ) -> Result<RuntimeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::register_acp_agent(hub, spec).await
    }

    /// Returns one unified inspection row for the binding owning `profile`.
    pub fn inspect_profile(
        this: Instance<Self>,
        runtime: RuntimeView,
        profile: SessionProfileView,
    ) -> Result<ProfileBindingView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::inspect_profile(hub, runtime, profile)
    }

    /// Returns one unified inspection row for the named binding owning `profile`.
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
        AgentsHub::inspect_profile_binding(hub, runtime, binding, profile)
    }

    /// Performs a handshake for one profile without sending a model prompt.
    pub async fn probe_for(
        this: Instance<Self>,
        runtime: RuntimeView,
        profile: SessionProfileView,
    ) -> Result<ProbeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::probe_for(hub, runtime, profile).await
    }

    /// Performs a handshake for the named binding owning `profile` without sending a prompt.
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
        AgentsHub::probe_for_binding(hub, runtime, binding, profile).await
    }

    /// Lists the models reported by a runtime without sending a prompt.
    pub async fn list_models(
        this: Instance<Self>,
        runtime: RuntimeView,
    ) -> Result<ModelCatalogView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (hub, scripted_handle) =
            this.with(|value| (value.hub.clone(), value.scripted_handle.clone()));
        if runtime.handle == scripted_handle && runtime.entry == "fixture-scripted" {
            return ScriptedDriver::catalog_view().map_err(refusal_to_js_error);
        }
        AgentsHub::list_models(hub, runtime).await
    }

    /// Opens a development session with optional latency measurement.
    pub async fn open_session(
        this: Instance<Self>,
        runtime: RuntimeView,
        contract: ContractView,
    ) -> Result<DevSession, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let session = AgentsHub::open_session(hub, runtime, contract).await?;
        Ok(DevSession::new(session))
    }

    /// Opens a development session, runs one turn, and always closes the session.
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
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::run_once(hub, runtime, contract, request, on_frame, on_approval).await
    }

    /// Reclaims every tracked live session without disposing the hub.
    pub async fn close_all(this: Instance<Self>) -> Result<ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::close_all(hub).await
    }

    /// Releases this development hub boundary, disposing the handle even when reclaim refuses.
    pub async fn close(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let hub = this.with(|value| value.hub.clone());
        let result = AgentsHub::close(hub).await;
        this.dispose();
        result
    }
}

/// Development session wrapper that owns the optional latency clock.
#[class]
pub struct DevSession {
    session: Instance<Session>,
    latency: Arc<LatencyState>,
}

impl DevSession {
    fn new(session: Session) -> Self {
        let session = Instance::new(session);
        let session_id = Session::id(session.clone()).unwrap_or_default();
        Self {
            session,
            latency: Arc::new(LatencyState::new(session_id)),
        }
    }
}

#[class]
impl DevSession {
    /// Streams one turn and completes the active latency measurement.
    pub async fn turn(
        this: Instance<Self>,
        request: TurnRequestView,
        #[args(on_frame)] on_frame: Option<Callback<FrameView, ()>>,
        #[args(request)] on_approval: Option<Callback<ApprovalRequestView, ApprovalAnswer>>,
    ) -> Result<TurnOutcomeView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (session, latency) = this.with(|value| (value.session.clone(), value.latency.clone()));
        let result = Session::turn(session, request, on_frame, on_approval).await;
        latency.finish();
        result
    }

    /// Returns the opaque session identifier without host details.
    pub fn id(this: Instance<Self>) -> Result<String, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::id(session)
    }

    /// Returns the native resume token when the driver exposes one.
    pub fn resume_token(this: Instance<Self>) -> Result<Option<String>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::resume_token(session)
    }

    /// Delivers a mid-turn steering prompt to the active turn.
    pub async fn steer(this: Instance<Self>, prompt: String) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::steer(session, prompt).await
    }

    /// Returns the measured narrowed capabilities of the open session.
    pub fn capabilities(this: Instance<Self>) -> Result<CapabilityView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::capabilities(session)
    }

    /// Returns models advertised by the open session.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn advertised_models(this: Instance<Self>) -> Result<Vec<ModelView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::advertised_models(session).await
    }

    /// Returns the model currently selected by the open session, when reported.
    ///
    /// # Errors
    /// Returns the driver's deterministic refusal or `HANDLE_CLOSED` after disposal.
    pub async fn current_model(this: Instance<Self>) -> Result<Option<ModelView>, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::current_model(session).await
    }

    /// Switches the model of the open session in place.
    pub async fn set_model(
        this: Instance<Self>,
        selection: ModelSelectionView,
    ) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        Session::set_model(session, selection).await
    }

    /// Requests cancellation and waits for the active turn to settle.
    pub async fn cancel(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let (session, latency) = this.with(|value| (value.session.clone(), value.latency.clone()));
        latency.cancel_started();
        let result = Session::cancel(session).await;
        latency.cancel_acknowledged();
        result
    }

    /// Starts a development-only monotonic clock for the next turn.
    pub fn begin_latency_turn(this: Instance<Self>) -> Result<u64, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        this.with(|value| value.latency.begin())
            .map_err(refusal_to_js_error)
    }

    /// Records a JavaScript acknowledgement on the active development clock.
    pub fn ack_latency_frame(this: Instance<Self>, seq: u64) {
        if this.is_disposed() {
            return;
        }
        this.with(|value| value.latency.ack(seq));
    }

    /// Takes the completed development latency report.
    pub fn take_latency_report(this: Instance<Self>) -> Option<LatencyTurnView> {
        if this.is_disposed() {
            return None;
        }
        this.with(|value| value.latency.take())
    }

    /// Reclaims the session and returns the driver's real proof.
    pub async fn close(this: Instance<Self>) -> Result<agents_hub_nshm::ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(handle_closed());
        }
        let session = this.with(|value| value.session.clone());
        let result = Session::close(session).await;
        this.dispose();
        result
    }
}

#[native_module("agents-hub-dev")]
fn native(registry: &mut Registry) {
    registry.class::<DevAgentsHub>();
    registry.class::<DevSession>();
    registry.fake("agents-hub", Arc::new(HubFake));
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::description::{ExportKind, SetDescription};

    #[test]
    fn native_module_exposes_the_dev_factory_and_fake() {
        let registry = registry();
        assert!(
            registry
                .fakes()
                .iter()
                .any(|(name, _)| *name == "agents-hub")
        );
        let set = SetDescription::of(&registry).expect("agents-hub-dev registry");
        let classes: Vec<_> = set.exports_of(ExportKind::Class).collect();
        assert!(classes.contains(&"DevAgentsHub"));
        assert!(classes.contains(&"DevSession"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn find_runtime_normalizes_padded_id_command_and_alias() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temp root");
        let script = root.path().join("padded-extra");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("write script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod script");
        let bindings = vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            LatencyDriver::new().transport(),
        )];
        let entry = Entry::new(
            "blocked-latency".to_owned(),
            None,
            Some("blocked-command".to_owned()),
            vec!["blocked-alias".to_owned()],
            bindings.clone(),
            None,
        );
        let runtime =
            VerifiedRuntime::verify("blocked-latency".to_owned(), bindings, None, &script)
                .expect("verify extra runtime");
        let hub = AgentsHub::with_extra_runtimes(
            vec![Arc::new(LatencyDriver::new())],
            root.path(),
            vec![agents_hub_nshm::ExtraRuntime::new(entry.clone(), runtime)],
        );
        let dev = Instance::new(DevAgentsHub {
            hub: Instance::new(hub),
            missing_latency: Some(entry),
            scripted_handle: String::new(),
        });
        for query in [
            "  blocked-latency  ",
            "  BLOCKED-COMMAND  ",
            "  blocked-alias  ",
        ] {
            let found = DevAgentsHub::find_runtime(dev.clone(), query.to_owned(), None)
                .await
                .expect("find runtime");
            assert!(
                found.is_none(),
                "padded missing latency helper must never resolve for {query:?}"
            );
        }
    }
}
