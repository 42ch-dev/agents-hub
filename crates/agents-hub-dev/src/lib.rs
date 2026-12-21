//! Non-published loopback and fixture development drivers for `agents-hub`.
//!
//! Every driver here reaches the kernel only through its public extension
//! points: [`agents_hub::Driver`], [`agents_hub::VerifiedRuntime::verify`] and
//! the Rust-only NSHM extra-runtime constructor.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents_hub::manifest::Entry;
use agents_hub::{
    CatalogBinding, CatalogSource, Driver, ProfileBinding, Refusal, Refused, SessionProfile,
    VerifiedRuntime,
};
use agents_hub_nshm::{
    AcpAgentSpecView, AgentsHub, ContractView, DiscoveryView, FrameView, ModelCatalogView,
    OpenOptions, ProbeView, ProfileBindingView, RefusalCode, RefusalProbe, RefusalView,
    RuntimeView, Session, SessionProfileView, TurnOutcomeView, TurnRequestView,
    refusal_to_js_error,
};
use nsh_core::element::{Callback, Instance, JsError, Registry, class, native_module};

mod codex;
mod dsh;
mod fixture;
mod fixture_process;
mod latency;
mod launcher;
mod omp_rpc;

pub use codex::CodexCatalogDriver;
pub use dsh::{DshApi, DshLoopbackDriver, DshModelConfig};
pub use fixture::{HubFake, ScriptedDriver};
pub use fixture_process::{LatencyDriver, PROTOCOL as LATENCY_PROTOCOL};
pub use latency::{FrameMeasurement, LatencyFrameView, LatencyState, LatencyTurnView};
pub use omp_rpc::{OmpRpcCatalogDriver, OmpRpcLoopbackConfig, OmpRpcLoopbackDriver};

fn scripted_entry() -> Entry {
    Entry {
        id: "fixture-scripted".to_owned(),
        display_name: None,
        command: None,
        aliases: Vec::new(),
        bindings: vec![ProfileBinding {
            id: "fixture".to_owned(),
            profiles: ScriptedDriver.supported_profiles(),
            transport: ScriptedDriver.transport(),
        }],
        catalog: Some(CatalogBinding {
            binding: "fixture".to_owned(),
            source: CatalogSource::Fixture,
        }),
        probe: None,
    }
}

fn latency_entry() -> Entry {
    Entry {
        id: "fixture-latency-process".to_owned(),
        display_name: None,
        command: None,
        aliases: Vec::new(),
        bindings: vec![ProfileBinding {
            id: "agentic".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: LatencyDriver::new().transport(),
        }],
        catalog: None,
        probe: None,
    }
}

fn verify_entry(entry: &Entry, executable: &Path) -> Result<VerifiedRuntime, Refused> {
    VerifiedRuntime::verify(
        entry.id.clone(),
        entry.bindings.clone(),
        entry.catalog.clone(),
        executable,
    )
}

fn build_nshm_hub(
    cwd: impl Into<PathBuf>,
    latency_fixture: Option<PathBuf>,
) -> Result<AgentsHub, JsError> {
    let executable = std::env::current_exe()
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::UntrustedFile)))?;
    let scripted_entry = scripted_entry();
    let scripted_runtime =
        verify_entry(&scripted_entry, &executable).map_err(refusal_to_js_error)?;
    let latency_entry = latency_entry();
    let latency_runtime = verify_entry(&latency_entry, &executable).map_err(refusal_to_js_error)?;
    let latency_driver = match latency_fixture {
        Some(fixture) => LatencyDriver::new().with_fixture(fixture),
        None => LatencyDriver::new(),
    };
    Ok(AgentsHub::with_extra_runtimes(
        vec![Arc::new(ScriptedDriver), Arc::new(latency_driver)],
        cwd,
        vec![
            agents_hub_nshm::ExtraRuntime {
                entry: scripted_entry,
                runtime: scripted_runtime,
                catalog_source: Some("fixture".to_owned()),
            },
            agents_hub_nshm::ExtraRuntime {
                entry: latency_entry,
                runtime: latency_runtime,
                catalog_source: None,
            },
        ],
    ))
}

/// Creates a Native Shell hub with verified development-only runtimes.
pub fn scripted_nshm_hub(cwd: impl Into<PathBuf>) -> Result<AgentsHub, JsError> {
    build_nshm_hub(cwd, None)
}

/// Native Shell factory for the non-published scripted backend.
#[class]
pub struct DevAgentsHub {
    hub: Instance<AgentsHub>,
}

impl DevAgentsHub {
    /// Rust-only test hook for an explicitly built latency helper.
    pub async fn open_with_latency_fixture(
        options: Option<OpenOptions>,
        latency_fixture: Option<PathBuf>,
    ) -> Result<Self, JsError> {
        let cwd = options
            .and_then(|options| options.cwd)
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let hub = build_nshm_hub(cwd, latency_fixture)?;
        Ok(Self {
            hub: Instance::new(hub),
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

    /// Discovers built-in and development-only verified runtimes.
    pub async fn discover(this: Instance<Self>) -> Result<DiscoveryView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::discover(hub).await
    }

    /// Registers a custom ACP agent and returns its opaque runtime view.
    pub async fn register_acp_agent(
        this: Instance<Self>,
        spec: AcpAgentSpecView,
    ) -> Result<RuntimeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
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
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::inspect_profile(hub, runtime, profile)
    }

    /// Performs a handshake for one profile without sending a model prompt.
    pub async fn probe_for(
        this: Instance<Self>,
        runtime: RuntimeView,
        profile: SessionProfileView,
    ) -> Result<ProbeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::probe_for(hub, runtime, profile).await
    }

    /// Lists the models reported by a runtime without sending a prompt.
    pub async fn list_models(
        this: Instance<Self>,
        runtime: RuntimeView,
    ) -> Result<ModelCatalogView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::list_models(hub, runtime).await
    }

    /// Opens a development session with optional latency measurement.
    pub async fn open_session(
        this: Instance<Self>,
        runtime: RuntimeView,
        contract: ContractView,
    ) -> Result<DevSession, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let session = AgentsHub::open_session(hub, runtime, contract).await?;
        Ok(DevSession::new(session))
    }

    /// Releases this development hub boundary.
    pub async fn close(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevAgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        AgentsHub::close(hub).await?;
        this.dispose();
        Ok(())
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
        Self {
            session: Instance::new(session),
            latency: Arc::new(LatencyState::default()),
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
    ) -> Result<TurnOutcomeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevSession is disposed".to_owned()));
        }
        let (session, latency) = this.with(|value| (value.session.clone(), value.latency.clone()));
        let result = Session::turn(session, request, on_frame).await;
        latency.finish();
        latency.post_enqueued();
        result
    }

    /// Requests cancellation and waits for the active turn to settle.
    pub async fn cancel(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevSession is disposed".to_owned()));
        }
        let (session, latency) = this.with(|value| (value.session.clone(), value.latency.clone()));
        latency.cancel_started();
        let result = Session::cancel(session).await;
        latency.cancel_acknowledged();
        result
    }

    /// Starts a development-only monotonic clock for the next turn.
    pub fn begin_latency_turn(this: Instance<Self>) -> Result<u64, JsError> {
        this.with(|value| value.latency.begin())
            .map_err(refusal_to_js_error)
    }

    /// Records a JavaScript acknowledgement on the active development clock.
    pub fn ack_latency_frame(this: Instance<Self>, seq: u64) {
        this.with(|value| value.latency.ack(seq));
    }

    /// Takes the completed development latency report.
    pub fn take_latency_report(this: Instance<Self>) -> Option<LatencyTurnView> {
        this.with(|value| value.latency.take())
    }

    /// Reclaims the session and returns the driver's real proof.
    pub async fn close(this: Instance<Self>) -> Result<agents_hub_nshm::ReclaimProofView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("DevSession is disposed".to_owned()));
        }
        let session = this.with(|value| value.session.clone());
        let proof = Session::close(session).await?;
        this.dispose();
        Ok(proof)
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
}
