//! Opaque Native Shell (nsh) module boundary for `agents-hub`.
//!
//! The crate exposes only the `AgentsHub` and `Session` classes to Native Shell
//! 0.10 consumers: discovery, capabilities, probe, model catalogs, session
//! streaming, cancel, refusal parsing and reclaim proofs. Host details (commands,
//! paths, environment, process ids and credentials) stay in the kernel.
//!
//! Driver features are forwarded explicitly (`acp`, `claude`, `codex`, `dsh`,
//! `omp-rpc`, `omp-structured-shot`, `pi-rpc`) or all at once via `all-drivers`;
//! `fixture` is a test-only feature that adds scripted fixture drivers.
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

use std::path::PathBuf;
#[cfg(any(feature = "fixture", test))]
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(feature = "fixture")]
use std::sync::atomic::AtomicU64;
#[cfg(any(feature = "fixture", test))]
use std::sync::atomic::Ordering;
use std::time::Duration;
#[cfg(any(feature = "fixture", test))]
use std::time::Instant;

#[cfg(test)]
use agents_hub::SessionProfile;
#[cfg(test)]
use agents_hub::discovery::Discovery;
use agents_hub::discovery::{Discovered, ProbeEnv};
#[cfg(any(feature = "fixture", test))]
use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit,
};
use agents_hub::{Adaptation, Capabilities, DriverId, Refusal, Refused, SessionOptions, Transport};
#[cfg(feature = "fixture")]
use agents_hub::{
    CatalogBinding, CatalogSource, Destination, ModelCatalog, ModelInfo, ProfileBinding,
    ProviderInfo, StopReason, StructuredShotSupport,
};
#[cfg(any(feature = "fixture", test))]
use agents_hub::{
    Driver, FrameSink, ProbeReport, RuntimeRegistry, Session as DriverSession, SessionHandle,
    TurnFrame, TurnOutcome, TurnRequest,
};
#[cfg(any(feature = "fixture", test))]
use async_trait::async_trait;
use nsh_core::element::{Instance, JsError, Registry, class, native_module};
#[cfg(feature = "fixture")]
use nsh_core::fake::Fake;
#[cfg(feature = "fixture")]
use serde_json::Value;
#[cfg(feature = "fixture")]
use serde_json::json;

mod events;
#[cfg(feature = "fixture")]
mod fixture_process;
#[cfg(feature = "fixture")]
mod latency;
mod session;
mod views;
#[cfg(test)]
use events::EventMapper;
pub use events::{FrameView, StatusMessage};
#[cfg(test)]
use session::FrameBudget;
#[cfg(test)]
use session::JsFrameSink;
#[cfg(feature = "fixture")]
pub use session::RpcWriteView;
pub use session::Session;
pub use views::{
    AcpAgentSpecView, AdaptationView, CapabilitySupport, CapabilitySupportView, CapabilityView,
    ClientInfoView, ContractView, DestinationView, DiscoveryView, HostAuthStatus, McpServerView,
    McpTransportView, ModelCatalogView, ModelSelectionView, ModelView, OpenOptions, PermissionMode,
    ProbeView, ProfileBindingView, ProviderView, PureReasoningSupportView, ReclaimProofView,
    RefusalCode, RefusalProbe, RefusalView, RuntimeView, SessionProfileView, SpellingView,
    StopView, StructuredShotSupportView, TurnOutcomeView, TurnRequestView, parse_refusal,
    parse_runtime, refusal_to_js_error,
};

/// The native set imported as `agents-hub`.
#[native_module("agents-hub")]
fn native(registry: &mut Registry) {
    registry.class::<AgentsHub>();
    registry.class::<Session>();
    #[cfg(feature = "fixture")]
    {
        registry.fake("agents-hub", Arc::new(fixture::HubFake));
    }
}

/// The static boundary for opaque kernel values.
#[class]
pub struct AgentsHub {
    hub: agents_hub::AgentsHub,
}

#[class]
impl AgentsHub {
    /// Opens the asynchronous hub boundary.
    pub async fn open(options: Option<OpenOptions>) -> Result<Self, JsError> {
        let cwd = options
            .and_then(|options| options.cwd)
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let hub = agents_hub::AgentsHub::new().with_cwd(cwd);
        #[cfg(feature = "fixture")]
        {
            hub.register_driver(Arc::new(fixture::ScriptedDriver));
            hub.register_driver(Arc::new(fixture_process::LatencyDriver));
        }
        Ok(Self { hub })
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

    /// Discovers verified runtime handles without exposing host details.
    ///
    /// # Errors
    /// Returns a refusal when the built-in manifest cannot be read.
    pub async fn discover(this: Instance<Self>) -> Result<DiscoveryView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let env = probe_env();
        let discover_hub = hub.clone();
        let (manifest, report) = nsh_core::element::background(async move {
            let manifest = discover_hub.manifest()?;
            let report = discover_hub.discover(&env).await?;
            Ok::<_, Refused>((manifest, report))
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
            untrusted: Vec::new(),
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
            view.adaptations
                .push(adaptation_view(entry, adaptation, &hub));
            if runtime_entries.contains(&entry.id) {
                continue;
            }
            match discovered {
                Discovered::UntrustedFile(_) => view.untrusted.push(entry.id.clone()),
                Discovered::ProbeFailed(_) => view.probe_failed.push(entry.id.clone()),
                Discovered::NotInstalled => view.not_installed.push(entry.id.clone()),
                Discovered::Verified(_) => {}
            }
        }
        #[cfg(feature = "fixture")]
        {
            let scripted_bindings = vec![ProfileBinding {
                id: "fixture".to_owned(),
                profiles: vec![
                    agents_hub::SessionProfile::Agentic,
                    agents_hub::SessionProfile::PureReasoning,
                    agents_hub::SessionProfile::StructuredShot,
                ],
                transport: Transport::Rpc {
                    protocol: "agents-hub-fixture".to_owned(),
                    args: Vec::new(),
                },
            }];
            let scripted_catalog = Some(CatalogBinding {
                binding: "fixture".to_owned(),
                source: CatalogSource::Fixture,
            });
            let verify_bindings = scripted_bindings.clone();
            let (verified, latency) = nsh_core::element::blocking(move || {
                let executable =
                    std::env::current_exe().map_err(|_| Refused::from(Refusal::UntrustedFile))?;
                let verified = agents_hub::VerifiedRuntime::verify(
                    "fixture-scripted".to_owned(),
                    verify_bindings,
                    scripted_catalog,
                    &executable,
                )?;
                Ok::<_, Refused>((verified, fixture_process::optional_fixture(&executable)))
            })
            .await
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
            .map_err(refusal_to_js_error)?;
            let handle = hub.registry().issue(verified);
            let token = handle.as_str().to_owned();
            view.runtimes.push(RuntimeView {
                handle: token,
                entry: "fixture-scripted".to_owned(),
            });
            let entry = agents_hub::manifest::Entry {
                id: "fixture-scripted".to_owned(),
                display_name: None,
                command: None,
                aliases: Vec::new(),
                bindings: scripted_bindings,
                catalog: Some(CatalogBinding {
                    binding: "fixture".to_owned(),
                    source: CatalogSource::Fixture,
                }),
                probe: None,
            };
            let adaptation = agents_hub::classify(&entry, &Discovered::Verified(handle), &hub);
            view.adaptations
                .push(adaptation_view(&entry, adaptation, &hub));
            if let Some(verified) = latency {
                let handle = hub.registry().issue(verified);
                let token = handle.as_str().to_owned();
                view.runtimes.push(RuntimeView {
                    handle: token,
                    entry: "fixture-latency-process".to_owned(),
                });
                let entry = agents_hub::manifest::Entry {
                    id: "fixture-latency-process".to_owned(),
                    display_name: None,
                    command: None,
                    aliases: Vec::new(),
                    bindings: vec![ProfileBinding {
                        id: "agentic".to_owned(),
                        profiles: vec![agents_hub::SessionProfile::Agentic],
                        transport: fixture_process::fixture_transport(),
                    }],
                    catalog: None,
                    probe: None,
                };
                let adaptation = agents_hub::classify(&entry, &Discovered::Verified(handle), &hub);
                view.adaptations
                    .push(adaptation_view(&entry, adaptation, &hub));
            }
        }
        Ok(view)
    }

    /// Registers a custom ACP agent and returns its opaque runtime view.
    ///
    /// # Errors
    /// Returns a stable refusal when the specification is invalid, unresolved, or untrusted.
    pub async fn register_acp_agent(
        this: Instance<Self>,
        spec: AcpAgentSpecView,
    ) -> Result<RuntimeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let spec: agents_hub::AcpAgentSpec = spec.into();
        let entry = spec.id.clone();
        let env = probe_env();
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
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let verified = hub
            .registry()
            .resolve(&handle)
            .map_err(refusal_to_js_error)?;
        let entry = agents_hub::manifest::Entry {
            id: verified.entry_id.clone(),
            display_name: None,
            command: None,
            aliases: Vec::new(),
            bindings: verified
                .bindings
                .iter()
                .map(|binding| agents_hub::ProfileBinding {
                    id: binding.id.clone(),
                    profiles: binding.profiles.clone(),
                    transport: binding.transport.clone(),
                })
                .collect(),
            catalog: None,
            probe: None,
        };
        let adaptation = agents_hub::classify(&entry, &Discovered::Verified(handle), &hub);
        adaptation_view(&entry, adaptation, &hub)
            .profile_bindings
            .into_iter()
            .find(|row| row.profile == profile)
            .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::Unsupported)))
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
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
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
                .map_err(refusal_to_js_error)?;
        let verified = registry
            .resolve(&report.runtime)
            .map_err(refusal_to_js_error)?;
        let runtime = RuntimeView {
            handle: report.runtime.as_str().to_owned(),
            entry: verified.entry_id.clone(),
        };
        let driver = driver_name(report.driver).to_owned();
        let profile = report.profile.into();
        let negotiated = report.negotiated.into();
        let support = report.support.into();
        let supported_profiles = report
            .supported_profiles
            .into_iter()
            .map(Into::into)
            .collect();
        let pure_reasoning_support = report.pure_reasoning_support.into();
        let structured_shot_support = report.structured_shot_support.into();
        let host_auth = HostAuthStatus::from(report.host_auth);
        let handshake_ms = report.handshake.as_secs_f64() * 1000.0;
        Ok(ProbeView {
            runtime,
            driver,
            profile,
            negotiated,
            support,
            supported_profiles,
            pure_reasoning_support,
            structured_shot_support,
            host_auth,
            handshake_ms,
        })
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
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let catalog = nsh_core::element::background(async move { hub.list_models(&handle).await })
            .await
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
            .map_err(refusal_to_js_error)?;
        Ok(catalog.into())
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
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let (hub, hub_cwd) = this.with(|value| (value.hub.clone(), value.hub.cwd().to_path_buf()));
        let cwd_input = contract.cwd.clone().map_or_else(|| hub_cwd, PathBuf::from);
        let cwd = nsh_core::element::blocking(move || agents_hub::canonical_cwd(&cwd_input))
            .await
            .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
            .map_err(refusal_to_js_error)?;
        let runtime = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let invalid = || refusal_to_js_error(Refused::from(Refusal::InvalidInput));
        #[cfg(feature = "fixture")]
        let is_latency = contract.profile == "latency";
        #[cfg(not(feature = "fixture"))]
        let is_latency = false;
        let profile = if is_latency {
            // The fixture-only latency profile uses the scripted driver's
            // Agentic admission.
            agents_hub::SessionProfile::Agentic
        } else {
            contract
                .profile
                .parse::<agents_hub::SessionProfile>()
                .map_err(|_| invalid())?
        };
        let timeout = contract.timeout_ms.map(Duration::from_millis);
        let permission_mode = contract
            .permission_mode
            .map_or(agents_hub::PermissionMode::DenyAll, Into::into);
        let resume = contract.resume;
        let mcp_servers: Vec<agents_hub::McpServer> = contract
            .mcp_servers
            .map(|servers| servers.into_iter().map(Into::into).collect())
            .unwrap_or_default();
        if (profile != agents_hub::SessionProfile::Agentic || is_latency)
            && (permission_mode != agents_hub::PermissionMode::DenyAll
                || resume.is_some()
                || !mcp_servers.is_empty())
        {
            return Err(invalid());
        }
        if (profile == agents_hub::SessionProfile::PureReasoning || is_latency)
            && contract.model.is_some()
        {
            return Err(invalid());
        }
        let model = contract.model.map(Into::into);
        let profile_name = contract.profile;
        let session = nsh_core::element::background(async move {
            hub.open_session(
                &runtime,
                SessionOptions {
                    profile,
                    permission_mode,
                    cwd,
                    timeout,
                    model,
                    resume,
                    mcp_servers,
                },
            )
            .await
        })
        .await
        .map_err(|_| refusal_to_js_error(Refused::from(Refusal::Internal)))?
        .map_err(refusal_to_js_error)?;
        Ok(Session::new(session, profile_name))
    }

    /// Releases this hub boundary.
    ///
    /// # Errors
    /// Returns a disposal type error on reuse.
    pub async fn close(this: Instance<Self>) -> Result<(), JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        this.dispose();
        Ok(())
    }
}

fn probe_env() -> ProbeEnv {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
    let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
    ProbeEnv {
        shell: PathBuf::from(shell),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: ["VOLTA_HOME", "NVM_DIR"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
            .collect(),
    }
}

fn adaptation_view(
    entry: &agents_hub::manifest::Entry,
    adaptation: Adaptation,
    hub: &agents_hub::AgentsHub,
) -> AdaptationView {
    let mut view = AdaptationView::from(adaptation);
    for row in &mut view.profile_bindings {
        if let Some(binding) = entry
            .bindings
            .iter()
            .find(|binding| binding.id == row.binding)
            && let Ok(driver) = hub.driver(&binding.transport)
        {
            row.supports_model_selection = driver.supports_model_selection();
        }
    }
    view
}

fn driver_name(driver: DriverId) -> &'static str {
    match driver {
        DriverId::Acp => "acp",
        DriverId::Claude => "claude",
        DriverId::Codex => "codex",
        DriverId::Dsh => "dsh",
        DriverId::OmpRpc => "omp_rpc",
        DriverId::OmpStructuredShot => "omp_structured_shot",
        DriverId::PiRpc => "pi_rpc",
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid takes no arguments and has no memory-safety preconditions.
    unsafe {
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        geteuid()
    }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

#[cfg(feature = "fixture")]
mod fixture {
    use super::*;
    use agents_hub::{
        Attestation, CapabilitySupport, PureReasoningSupport, SessionProfile, SessionSeal,
    };
    use tokio::sync::Notify;

    #[derive(Debug, Clone)]
    enum Plan {
        Stream {
            frames: usize,
            bytes: usize,
            interval: Duration,
        },
        Hang,
        Permission,
        StructuredEvents,
        Attest(AttestField),
        FramesThenFail {
            frames: usize,
        },
        Catalog {
            customizable: bool,
        },
        CatalogUnsupported,
    }

    #[derive(Debug, Clone, Copy)]
    enum AttestField {
        Ok,
        State,
        SystemPrompt,
        Tools,
        History,
        Model,
        List,
        Destination,
        Upstream,
    }

    struct State {
        plan: Mutex<Option<Plan>>,
        prompt_count: AtomicU64,
        cancel_count: AtomicU64,
        cancel_latency: Mutex<Vec<f64>>,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                plan: Mutex::new(None),
                prompt_count: AtomicU64::new(0),
                cancel_count: AtomicU64::new(0),
                cancel_latency: Mutex::new(Vec::new()),
            }
        }
    }

    static STATE: std::sync::LazyLock<Arc<State>> =
        std::sync::LazyLock::new(|| Arc::new(State::default()));

    pub(super) struct HubFake;

    impl Fake for HubFake {
        fn install(&self) {
            STATE.plan.lock().expect("fixture plan").take();
            STATE.prompt_count.store(0, Ordering::SeqCst);
            STATE.cancel_count.store(0, Ordering::SeqCst);
            STATE.cancel_latency.lock().expect("cancel samples").clear();
        }

        fn call(&self, method: &str, args: &[Value]) -> Result<Value, String> {
            match method {
                "script" => {
                    let words: Vec<&str> = args
                        .first()
                        .and_then(Value::as_str)
                        .ok_or("script plan required")?
                        .split_whitespace()
                        .collect();
                    let plan = match words.as_slice() {
                        ["stream", frames, bytes, interval] => Plan::Stream {
                            frames: frames.parse().map_err(|_| "invalid frame count")?,
                            bytes: bytes.parse().map_err(|_| "invalid byte count")?,
                            interval: Duration::from_millis(
                                interval.parse().map_err(|_| "invalid interval")?,
                            ),
                        },
                        ["hang"] => Plan::Hang,
                        ["permission"] => Plan::Permission,
                        ["structured-events"] => Plan::StructuredEvents,
                        ["attest", field] => Plan::Attest(match *field {
                            "state" => AttestField::State,
                            "system_prompt" => AttestField::SystemPrompt,
                            "tools" => AttestField::Tools,
                            "history" => AttestField::History,
                            "model" => AttestField::Model,
                            "list" => AttestField::List,
                            "destination" => AttestField::Destination,
                            "upstream" => AttestField::Upstream,
                            _ => AttestField::Ok,
                        }),
                        ["frames-then-fail"] => Plan::FramesThenFail { frames: 4 },
                        ["frames-then-fail", frames] => Plan::FramesThenFail {
                            frames: frames.parse().map_err(|_| "invalid frame count")?,
                        },
                        ["catalog", "customizable"] => Plan::Catalog { customizable: true },
                        ["catalog", "unsupported"] => Plan::CatalogUnsupported,
                        _ => return Err("unknown script".to_owned()),
                    };
                    *STATE.plan.lock().expect("fixture plan") = Some(plan);
                    STATE.prompt_count.store(0, Ordering::SeqCst);
                    STATE.cancel_latency.lock().expect("cancel samples").clear();
                    Ok(Value::Null)
                }
                "prompt_count" => Ok(json!(STATE.prompt_count.load(Ordering::SeqCst))),
                "cancel_count" => Ok(json!(STATE.cancel_count.load(Ordering::SeqCst))),
                "cancel_report" => {
                    let cancel = STATE.cancel_latency.lock().expect("cancel samples");
                    Ok(json!({
                        "done": cancel.len() >= 200,
                        "cancel": summarize(&cancel),
                    }))
                }
                _ => Err(format!("unknown fake method {method}")),
            }
        }
    }

    fn summarize(samples: &[f64]) -> Value {
        let mut sorted = samples.to_vec();
        sorted.sort_by(f64::total_cmp);
        let percentile = |p: f64| {
            sorted
                .get(((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1))
                .copied()
                .unwrap_or(0.0)
        };
        json!({"samples": sorted.len(), "p50": percentile(0.5), "p95": percentile(0.95), "p99": percentile(0.99), "max": sorted.last().copied().unwrap_or(0.0)})
    }

    pub(super) struct ScriptedDriver;

    #[async_trait]
    impl Driver for ScriptedDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }
        fn transport(&self) -> Transport {
            Transport::Rpc {
                protocol: "agents-hub-fixture".to_owned(),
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

        fn supports_catalog(&self, source: CatalogSource) -> bool {
            matches!(source, CatalogSource::Fixture)
        }

        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: DriverId::Acp,
                profile,
                negotiated: self.declared(),
                support: self.support(),
                supported_profiles: self.supported_profiles(),
                pure_reasoning_support: self.pure_reasoning_support(),
                structured_shot_support: self.structured_shot_support(),
                host_auth: agents_hub::CapabilitySupport::Unobserved,
                handshake: Duration::ZERO,
            })
        }
        async fn list_models(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ModelCatalog, Refused> {
            let customizable = match STATE.plan.lock().expect("fixture plan").clone() {
                Some(Plan::CatalogUnsupported) => return Err(Refusal::Unsupported.into()),
                Some(Plan::Catalog { customizable }) => customizable,
                _ => false,
            };
            let providers = vec![ProviderInfo {
                id: "fixture".to_owned(),
                models: vec![ModelInfo {
                    model_id: "fixture-model".to_owned(),
                    api: Some("fixture".to_owned()),
                    base_url: Some("https://fixture.invalid".to_owned()),
                }],
            }];
            if customizable {
                Ok(ModelCatalog::customizable(
                    CatalogSource::Fixture,
                    providers,
                ))
            } else {
                Ok(ModelCatalog::readonly(
                    CatalogSource::Fixture,
                    providers,
                    agents_hub::readonly_reason::FIXTURE_MANAGED_DESTINATION,
                ))
            }
        }
        async fn open_raw(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            Ok(Box::new(ScriptedSession {
                handle: SessionHandle::mint(),
                cancel: Arc::new(Notify::new()),
                cancel_started: Mutex::new(None),
                mode: options.permission_mode,
            }))
        }
    }

    struct ScriptedSession {
        handle: SessionHandle,
        cancel: Arc<Notify>,
        cancel_started: Mutex<Option<Instant>>,
        mode: agents_hub::PermissionMode,
    }

    #[async_trait]
    impl DriverSession for ScriptedSession {
        fn id(&self) -> SessionHandle {
            self.handle.clone()
        }
        fn capabilities(&self) -> Capabilities {
            ScriptedDriver.declared()
        }

        fn pure_reasoning_support(&self) -> PureReasoningSupport {
            ScriptedDriver.pure_reasoning_support()
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            let field = match STATE.plan.lock().expect("fixture plan").clone() {
                Some(Plan::Attest(field)) => field,
                _ => AttestField::Ok,
            };
            let consent = Destination {
                provider: "fixture".to_owned(),
                model_id: "fixture-model".to_owned(),
                api: "fixture".to_owned(),
                base_url: "https://fixture.invalid".to_owned(),
            };
            let mut attestation = Attestation {
                session: Some(SessionSeal {
                    system_prompt_len: Some(0),
                    tools_len: Some(0),
                    message_count: Some(0),
                    model: Some(consent.clone()),
                }),
                models: Some(vec![consent]),
            };
            match field {
                AttestField::State => attestation.session = None,
                AttestField::SystemPrompt => {
                    attestation
                        .session
                        .as_mut()
                        .expect("session")
                        .system_prompt_len = None
                }
                AttestField::Tools => {
                    attestation.session.as_mut().expect("session").tools_len = Some(1)
                }
                AttestField::History => {
                    attestation.session.as_mut().expect("session").message_count = Some(2)
                }
                AttestField::Model => attestation.session.as_mut().expect("session").model = None,
                AttestField::List => attestation.models = Some(Vec::new()),
                AttestField::Destination => {
                    attestation
                        .session
                        .as_mut()
                        .expect("session")
                        .model
                        .as_mut()
                        .expect("model")
                        .model_id = "other".to_owned();
                    attestation.models.as_mut().expect("models")[0].model_id = "other".to_owned();
                }
                AttestField::Upstream => {
                    attestation
                        .session
                        .as_mut()
                        .expect("session")
                        .model
                        .as_mut()
                        .expect("model")
                        .base_url = "https://other.invalid".to_owned();
                    attestation.models.as_mut().expect("models")[0].base_url =
                        "https://other.invalid".to_owned();
                }
                AttestField::Ok => {}
            }
            Ok(attestation)
        }
        async fn turn(
            &self,
            request: TurnRequest,
            sink: &dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            if let TurnRequest::StructuredShot(_) = &request {
                STATE.prompt_count.fetch_add(1, Ordering::SeqCst);
                return Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                });
            }
            let plan = STATE
                .plan
                .lock()
                .expect("fixture plan")
                .clone()
                .ok_or(Refusal::Internal)?;
            if matches!(plan, Plan::StructuredEvents) {
                for frame in [
                    TurnFrame::Thought {
                        delta: "reason".to_owned(),
                    },
                    TurnFrame::Status {
                        message: "running".to_owned(),
                    },
                    TurnFrame::ToolCall {
                        id: "call-1".to_owned(),
                        name: "read".to_owned(),
                        input: json!({"nested": {"password": "canary-password", "api_key": "canary-key", "keep": "yes"}}),
                    },
                    TurnFrame::ToolCallUpdate {
                        id: "call-1".to_owned(),
                        output: "done".to_owned(),
                    },
                    TurnFrame::Text {
                        delta: "answer".to_owned(),
                    },
                    TurnFrame::ToolCallUpdate {
                        id: "unknown".to_owned(),
                        output: "stale".to_owned(),
                    },
                    TurnFrame::Text {
                        delta: "/Users/canary/private".to_owned(),
                    },
                    TurnFrame::Status {
                        message: "arbitrary driver status".to_owned(),
                    },
                ] {
                    sink.push(frame)?;
                }
                return Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                });
            }
            if matches!(plan, Plan::Hang) {
                self.cancel.notified().await;
                if let Some(started) = self.cancel_started.lock().expect("cancel clock").take() {
                    STATE
                        .cancel_latency
                        .lock()
                        .expect("cancel samples")
                        .push(started.elapsed().as_secs_f64() * 1000.0);
                }
                return Ok(TurnOutcome {
                    stop: StopReason::Cancelled,
                    usage: None,
                });
            }
            if let Plan::FramesThenFail { frames } = &plan {
                for index in 0..*frames {
                    sink.push(TurnFrame::Text {
                        delta: format!("frame-{index}"),
                    })?;
                }
                return Err(Refusal::Internal.into());
            }
            let TurnRequest::PureReasoning(pure) = request else {
                return Ok(TurnOutcome {
                    stop: if self.mode == agents_hub::PermissionMode::AllowAll {
                        StopReason::EndTurn
                    } else {
                        StopReason::Cancelled
                    },
                    usage: None,
                });
            };
            self.attest().await?.check_prelude(&pure.destination)?;
            STATE.prompt_count.fetch_add(1, Ordering::SeqCst);
            if matches!(plan, Plan::Attest(_)) {
                sink.push(TurnFrame::Text { delta: pure.prompt })?;
                return Ok(TurnOutcome {
                    stop: StopReason::EndTurn,
                    usage: None,
                });
            }
            let Plan::Stream {
                frames,
                bytes,
                interval,
            } = plan
            else {
                return Err(Refusal::InvalidInput.into());
            };
            for _ in 0..frames {
                tokio::time::sleep(interval).await;
                sink.push(TurnFrame::Text {
                    delta: "x".repeat(bytes),
                })?;
            }
            Ok(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        }
        async fn cancel(&self) -> Result<(), Refused> {
            *self.cancel_started.lock().expect("cancel clock") = Some(Instant::now());
            self.cancel.notify_one();
            STATE.cancel_count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn close(&self) -> Result<ReclaimProof, Refused> {
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Skipped,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agents_hub::Attestation;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    #[cfg(feature = "fixture")]
    static FIXTURE_PLAN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct StubSession {
        state: Arc<CancelState>,
    }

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
            _sink: &dyn FrameSink,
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
                    TreeExit::Alive {
                        survivors: vec![agents_hub::supervise::Survivor {
                            pid: 4242,
                            ppid: 1,
                            comm: "fixture".to_owned(),
                        }],
                    },
                    Cleanup::Failed {
                        detail: "fixture survivor".to_owned(),
                    },
                )
            } else {
                (
                    TreeExit::Gone,
                    Cleanup::Done {
                        escalated_to_kill: false,
                    },
                )
            };
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit,
                abort: AbortObservation::NotRequested,
                cleanup,
            })
        }
    }

    fn test_session(state: Arc<CancelState>) -> Instance<Session> {
        Instance::new(Session::new(
            Box::new(StubSession { state }),
            "agentic".to_owned(),
        ))
    }

    #[tokio::test]
    async fn cancel_maps_nonresponsive_driver_to_timeout_and_keeps_driver_alive() {
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: true,
            cancel_error: None,
            release_cancel: None,
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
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
        assert_eq!(proof.tree_exit, "alive");
        assert_eq!(proof.survivors, 1);
        assert_eq!(proof.cleanup, "failed");
        assert_eq!(proof.class, "descendants_alive");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_observed_before_deadline_wins_over_timeout() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(true),
            survivors: false,
            cancel_error: None,
            release_cancel: Some(release.clone()),
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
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
        assert_eq!(proof.tree_exit, "gone");
    }

    #[tokio::test]
    async fn cancel_released_after_timeout_completes_before_close() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: false,
            cancel_error: None,
            release_cancel: Some(release.clone()),
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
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
        assert_eq!(proof.tree_exit, "gone");
    }

    #[tokio::test]
    async fn cancel_late_refusal_is_returned_by_close() {
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: false,
            cancel_error: Some(Refusal::DescendantsAlive),
            release_cancel: Some(release.clone()),
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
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
        let proof = Session::close(instance)
            .await
            .expect("retry after failed close");
        assert_eq!(proof.tree_exit, "gone");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_close_first_disposes_after_success() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let release = Arc::new(tokio::sync::Barrier::new(2));
                let state = Arc::new(CancelState {
                    calls: AtomicUsize::new(0),
                    finished: AtomicBool::new(false),
                    survivors: false,
                    cancel_error: Some(Refusal::DescendantsAlive),
                    release_cancel: Some(release.clone()),
                    release_close: std::sync::Mutex::new(None),
                    close_ready: AtomicBool::new(false),
                    cancel_completed: AtomicBool::new(false),
                });
                let instance = test_session(state.clone());
                let error = Session::cancel(instance.clone())
                    .await
                    .expect_err("cancel deadline");
                assert_eq!(error.code(), Some("TIMEOUT"));
                let close_instance = instance.clone();
                let close =
                    tokio::task::spawn_local(async move { Session::close(close_instance).await });
                tokio::task::yield_now().await;
                assert!(
                    close.is_finished(),
                    "close must win before late cancel release"
                );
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
                assert_eq!(error.code(), None);
                assert_eq!(error.message(), "Session is disposed");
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
                    calls: AtomicUsize::new(0),
                    finished: AtomicBool::new(false),
                    survivors: false,
                    cancel_error: Some(Refusal::DescendantsAlive),
                    release_cancel: Some(release.clone()),
                    release_close: std::sync::Mutex::new(Some(release_close.clone())),
                    close_ready: AtomicBool::new(false),
                    cancel_completed: AtomicBool::new(false),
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
                assert!(state.close_ready.load(Ordering::SeqCst));
                assert!(!state.cancel_completed.load(Ordering::SeqCst));

                // Complete cancellation while the same close future is parked on its
                // proof gate, then make the close proof ready before resuming close.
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
                let proof =
                    tokio::time::timeout(Duration::from_secs(2), Session::close(instance.clone()))
                        .await
                        .expect("second close deadline")
                        .expect("refusal is consumed once");
                assert_eq!(proof.tree_exit, "gone");
                let error = Session::close(instance)
                    .await
                    .expect_err("successful close disposes the session");
                assert_eq!(error.code(), None);
                assert_eq!(error.message(), "Session is disposed");
            })
            .await;
    }

    #[tokio::test]
    async fn successful_close_then_close_returns_disposed_type_error() {
        let state = Arc::new(CancelState {
            calls: AtomicUsize::new(0),
            finished: AtomicBool::new(false),
            survivors: false,
            cancel_error: None,
            release_cancel: None,
            release_close: std::sync::Mutex::new(None),
            close_ready: AtomicBool::new(false),
            cancel_completed: AtomicBool::new(false),
        });
        let instance = test_session(state);
        Session::close(instance.clone()).await.expect("first close");
        let error = Session::close(instance).await.expect_err("second close");
        assert_eq!(error.code(), None);
        assert_eq!(error.message(), "Session is disposed");
    }

    #[cfg(any(
        feature = "codex",
        feature = "claude",
        feature = "dsh",
        feature = "pi-rpc"
    ))]
    fn manifest_transport(id: &str) -> Transport {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        manifest
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.bindings.first())
            .map(|binding| binding.transport.clone())
            .unwrap_or_else(|| panic!("{id} manifest transport"))
    }

    #[cfg(any(feature = "codex", feature = "claude", feature = "dsh"))]
    fn native_sdk_with_args(transport: &Transport, args: Vec<String>) -> Transport {
        let Transport::NativeSdk { sdk, .. } = transport.clone() else {
            panic!("expected native sdk transport, got {transport:?}");
        };
        Transport::NativeSdk { sdk, args }
    }

    #[cfg(feature = "codex")]
    #[test]
    fn codex_manifest_transport_resolves_to_codex_driver() {
        let transport = manifest_transport("codex");
        let backend = agents_hub::AgentsHub::new();
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered codex driver")
                .id(),
            DriverId::Codex
        );
        let variant =
            native_sdk_with_args(&transport, vec!["--model".to_owned(), "gpt-5".to_owned()]);
        assert_eq!(
            backend
                .driver(&variant)
                .expect("codex driver with different args")
                .id(),
            DriverId::Codex
        );
    }

    #[cfg(feature = "claude")]
    #[test]
    fn claude_manifest_transport_resolves_to_claude_driver() {
        let transport = manifest_transport("claude");
        let backend = agents_hub::AgentsHub::new();
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered claude driver")
                .id(),
            DriverId::Claude
        );
        let variant = native_sdk_with_args(&transport, vec!["--different".to_owned()]);
        assert_eq!(
            backend
                .driver(&variant)
                .expect("claude driver with different args")
                .id(),
            DriverId::Claude
        );
    }

    #[cfg(feature = "dsh")]
    #[test]
    fn dsh_manifest_transport_resolves_to_dsh_driver() {
        let transport = manifest_transport("dsh");
        let backend = agents_hub::AgentsHub::new();
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered dsh driver")
                .id(),
            DriverId::Dsh
        );
        let variant =
            native_sdk_with_args(&transport, vec!["--profile".to_owned(), "sdk".to_owned()]);
        assert_eq!(
            backend
                .driver(&variant)
                .expect("dsh driver with different args")
                .id(),
            DriverId::Dsh
        );
    }

    #[cfg(feature = "omp-rpc")]
    #[test]
    fn omp_rpc_feature_registers_omp_rpc_driver() {
        let driver = agents_hub::OmpRpcDriver::new();
        let backend = agents_hub::AgentsHub::new();
        assert_eq!(
            backend
                .driver(&driver.transport())
                .expect("omp rpc driver")
                .id(),
            DriverId::OmpRpc
        );
    }

    #[cfg(feature = "omp-rpc")]
    #[test]
    fn omp_manifest_transport_matches_registered_omp_rpc_driver() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "omp")
            .expect("omp manifest entry");
        let transport = entry
            .bindings
            .iter()
            .find(|binding| binding.profiles.contains(&SessionProfile::PureReasoning))
            .map(|binding| binding.transport.clone())
            .expect("omp pure reasoning binding");
        let driver = agents_hub::OmpRpcDriver::new();
        assert_eq!(transport, driver.transport());
        let backend = agents_hub::AgentsHub::new();
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered omp rpc driver")
                .id(),
            DriverId::OmpRpc
        );
    }

    #[cfg(feature = "acp")]
    #[test]
    fn every_acp_manifest_entry_resolves_to_acp_driver() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let acp_bindings: Vec<(String, Transport)> = manifest
            .entries
            .iter()
            .flat_map(|entry| {
                entry
                    .bindings
                    .iter()
                    .filter(|binding| matches!(&binding.transport, Transport::Acp { .. }))
                    .map(|binding| (entry.id.clone(), binding.transport.clone()))
            })
            .collect();
        assert!(!acp_bindings.is_empty(), "manifest has no ACP bindings");
        let backend = agents_hub::AgentsHub::new();
        for (id, transport) in &acp_bindings {
            assert_eq!(
                backend
                    .driver(transport)
                    .unwrap_or_else(|error| panic!("{id} is unsupported: {error}"))
                    .id(),
                DriverId::Acp,
                "entry {id}"
            );
        }
    }

    #[cfg(feature = "pi-rpc")]
    #[test]
    fn pi_manifest_transport_resolves_to_pi_rpc_driver() {
        let transport = manifest_transport("pi");
        let backend = agents_hub::AgentsHub::new();
        assert_eq!(
            backend
                .driver(&transport)
                .expect("registered pi rpc driver")
                .id(),
            DriverId::PiRpc
        );
        assert_eq!(
            backend
                .driver(&Transport::Rpc {
                    protocol: "pi-rpc".to_owned(),
                    args: Vec::new(),
                })
                .expect("pi rpc driver with different args")
                .id(),
            DriverId::PiRpc
        );
    }

    fn adaptation_hub(manifest: &agents_hub::manifest::Manifest) -> agents_hub::AgentsHub {
        let state = Arc::new(BoundaryState {
            opened: AtomicUsize::new(0),
            permission_policy: true,
            last_mode: Mutex::new(None),
            closes: AtomicUsize::new(0),
            hang: AtomicBool::new(false),
            cancelled: AtomicUsize::new(0),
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
        let fixture = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        if !seen
            .iter()
            .any(|transport| agents_hub::same_transport(transport, &fixture))
        {
            drivers.push(Arc::new(BoundaryDriver {
                transport: fixture,
                state: state.clone(),
            }));
        }
        agents_hub::AgentsHub::with_drivers(drivers, std::env::temp_dir())
    }

    fn adaptation_view(
        entry: &agents_hub::manifest::Entry,
        discovered: &Discovered,
        hub: &agents_hub::AgentsHub,
    ) -> AdaptationView {
        super::adaptation_view(entry, agents_hub::classify(entry, discovered, hub), hub)
    }

    fn fixture_scripted_entry() -> agents_hub::manifest::Entry {
        agents_hub::manifest::Entry {
            id: "fixture-scripted".to_owned(),
            display_name: None,
            command: None,
            aliases: Vec::new(),
            bindings: vec![agents_hub::ProfileBinding {
                id: "fixture".to_owned(),
                profiles: vec![SessionProfile::Agentic, SessionProfile::PureReasoning],
                transport: Transport::Rpc {
                    protocol: "agents-hub-fixture".to_owned(),
                    args: Vec::new(),
                },
            }],
            catalog: Some(agents_hub::CatalogBinding {
                binding: "fixture".to_owned(),
                source: agents_hub::CatalogSource::Fixture,
            }),
            probe: None,
        }
    }

    #[test]
    fn adaptation_precedence_covers_five_rows() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = |id: &str| {
            manifest
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing manifest entry {id}"))
        };
        let hub = adaptation_hub(&manifest);
        let verified = || Discovered::Verified(agents_hub::RuntimeHandle::mint());
        let leak = "/tmp/host-home --profile sdk --mode rpc";
        let check = |id: &str,
                     entry: &agents_hub::manifest::Entry,
                     discovered: &Discovered,
                     hub: &agents_hub::AgentsHub,
                     expected: (&str, &str)| {
            let view = adaptation_view(entry, discovered, hub);
            assert_eq!(
                (
                    view.entry.as_str(),
                    view.status.as_str(),
                    view.reason.as_str()
                ),
                (id, expected.0, expected.1),
                "entry {id}"
            );
            for removed in [
                "detection_only",
                "model_server",
                "no_headless_transport",
                "partial",
                "js_permission_callbacks_unsupported",
            ] {
                assert_ne!(view.status, removed, "removed status leaked for {id}");
                assert_ne!(view.reason, removed, "removed reason leaked for {id}");
            }
        };

        // Row 1: probe failed payload is never forwarded.
        check(
            "opencode",
            entry("opencode"),
            &Discovered::ProbeFailed(leak.to_owned()),
            &hub,
            ("probe_failed", "discovery_probe_failed"),
        );
        // Row 2: untrusted file payload is never forwarded.
        check(
            "kimi",
            entry("kimi"),
            &Discovered::UntrustedFile(leak.to_owned()),
            &hub,
            ("probe_failed", "untrusted_file"),
        );
        // Row 3: missing driver wins over every verdict.
        let empty = agents_hub::AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        for discovered in [verified(), Discovered::NotInstalled] {
            check(
                "pi",
                entry("pi"),
                &discovered,
                &empty,
                ("unadapted", "driver_not_registered"),
            );
        }
        // Row 4: not installed with a registered driver.
        for id in ["opencode", "claude"] {
            check(
                id,
                entry(id),
                &Discovered::NotInstalled,
                &hub,
                ("unadapted", "not_installed"),
            );
        }
        // Row 5: drivers that route permission requests are ready.
        let fixture = fixture_scripted_entry();
        check(
            "fixture-scripted",
            &fixture,
            &verified(),
            &hub,
            ("ready", "none"),
        );
        for id in ["opencode", "kimi", "agy", "dsh", "omp", "pi", "claude"] {
            check(id, entry(id), &verified(), &hub, ("ready", "none"));
        }
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn partial_driver_multi_binding_host_adaptation_and_catalog() {
        let directory = tempfile::tempdir().expect("tempdir");
        let script = directory.path().join("omp");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("script mode");
        }
        let bindings = vec![
            agents_hub::ProfileBinding {
                id: "acp".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::Acp {
                    args: vec!["--mode".to_owned(), "acp".to_owned()],
                },
            },
            agents_hub::ProfileBinding {
                id: "pure_reasoning".to_owned(),
                profiles: vec![SessionProfile::PureReasoning],
                transport: Transport::Rpc {
                    protocol: "agents-hub-fixture".to_owned(),
                    args: Vec::new(),
                },
            },
        ];
        let catalog = Some(agents_hub::CatalogBinding {
            binding: "pure_reasoning".to_owned(),
            source: agents_hub::CatalogSource::Fixture,
        });
        let hub = agents_hub::AgentsHub::with_drivers(
            vec![Arc::new(fixture::ScriptedDriver)],
            std::env::temp_dir(),
        );
        let verified = agents_hub::VerifiedRuntime::verify(
            "partial-omp".to_owned(),
            bindings.clone(),
            catalog.clone(),
            &script,
        )
        .expect("verified runtime");
        let handle = hub.registry().issue(verified);
        assert_eq!(
            hub.supported_profiles(&handle).expect("supported profiles"),
            vec![SessionProfile::PureReasoning]
        );
        assert_eq!(
            hub.capabilities_for(&handle, SessionProfile::Agentic)
                .expect_err("unregistered acp binding")
                .code,
            Refusal::Unsupported
        );
        assert_eq!(
            hub.pure_reasoning_support_for(&handle, SessionProfile::PureReasoning)
                .expect("pure reasoning support"),
            agents_hub::PureReasoningSupport::all(agents_hub::CapabilitySupport::Supported)
        );
        assert_eq!(
            hub.structured_shot_support_for(&handle, SessionProfile::PureReasoning)
                .expect("structured shot support"),
            agents_hub::StructuredShotSupport::all(agents_hub::CapabilitySupport::Supported)
        );
        let model_catalog = hub.list_models(&handle).await.expect("fixture catalog");
        assert_eq!(model_catalog.source, agents_hub::CatalogSource::Fixture);

        let entry = agents_hub::manifest::Entry {
            id: "partial-omp".to_owned(),
            display_name: None,
            command: None,
            aliases: Vec::new(),
            bindings,
            catalog,
            probe: None,
        };
        let view: AdaptationView =
            agents_hub::classify(&entry, &Discovered::Verified(handle), &hub).into();
        assert_eq!(
            (
                view.entry.as_str(),
                view.status.as_str(),
                view.reason.as_str()
            ),
            ("partial-omp", "ready", "none")
        );
        assert_eq!(
            view.supported_profiles,
            vec![SessionProfileView::PureReasoning]
        );
        assert_eq!(view.profile_bindings.len(), 2);
        let acp = &view.profile_bindings[0];
        assert_eq!(
            (
                acp.binding.as_str(),
                acp.profile,
                acp.status.as_str(),
                acp.reason.as_str(),
                acp.driver.as_deref()
            ),
            (
                "acp",
                SessionProfileView::Agentic,
                "unadapted",
                "driver_not_registered",
                None
            )
        );
        let json = nsh_core::element::to_json(acp).expect("acp row json");
        assert_eq!(
            json,
            json!({
                "binding": "acp",
                "profile": "agentic",
                "status": "unadapted",
                "reason": "driver_not_registered",
                "driver": null,
                "capabilities": {
                    "streaming": false,
                    "cancel": false,
                    "permissionPolicy": false,
                    "mcpInjection": false,
                    "resume": false,
                },
                "supportsModelSelection": false,
                "support": {
                    "streaming": "unobserved",
                    "cancel": "unobserved",
                    "permissionPolicy": "unobserved",
                    "mcpInjection": "unobserved",
                    "resume": "unobserved",
                },
                "pureReasoningSupport": {
                    "zeroToolSeal": "unobserved",
                    "destinationAttestation": "unobserved",
                },
                "structuredShotSupport": {
                    "outputSchema": "unobserved",
                },
                "hostAuth": "unobserved",
            })
        );
        let rpc = &view.profile_bindings[1];
        assert_eq!(
            (
                rpc.binding.as_str(),
                rpc.profile,
                rpc.status.as_str(),
                rpc.reason.as_str(),
                rpc.driver.as_deref()
            ),
            (
                "pure_reasoning",
                SessionProfileView::PureReasoning,
                "ready",
                "none",
                Some("acp")
            )
        );
        assert_eq!(rpc.support.streaming, CapabilitySupport::Supported);
        assert_eq!(
            rpc.pure_reasoning_support.zero_tool_seal,
            CapabilitySupport::Supported
        );
        assert_eq!(
            rpc.structured_shot_support.output_schema,
            CapabilitySupport::Supported
        );
        assert!(view.catalog_available);
        assert_eq!(view.catalog_source.as_deref(), Some("fixture"));
    }

    #[test]
    fn verified_alias_verdict_outranks_non_verified_verdicts() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let hub = adaptation_hub(&manifest);
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "claude")
            .expect("claude manifest entry");
        let candidates = |primary: Discovered| -> Vec<(String, Discovered)> {
            manifest
                .probe_commands()
                .into_iter()
                .filter(|(id, _)| id == &entry.id)
                .map(|(_, command)| {
                    let verdict = if Some(command.as_str()) == entry.command.as_deref() {
                        primary.clone()
                    } else {
                        Discovered::Verified(agents_hub::RuntimeHandle::mint())
                    };
                    (command, verdict)
                })
                .collect()
        };
        for primary in [
            Discovered::NotInstalled,
            Discovered::UntrustedFile("/tmp/secret".to_owned()),
            Discovered::ProbeFailed("probe failed".to_owned()),
        ] {
            let candidates = candidates(primary.clone());
            assert!(candidates.len() > 1, "claude must probe at least one alias");
            let verdicts = agents_hub::collapse_verdicts(&manifest, &candidates);
            let discovered = verdicts.get(&entry.id).expect("claude verdict");
            let view = adaptation_view(entry, discovered, &hub);
            assert_eq!(
                (view.status.as_str(), view.reason.as_str()),
                ("ready", "none"),
                "primary {primary:?} masked verified alias"
            );
        }
        let candidates: Vec<(String, Discovered)> = manifest
            .probe_commands()
            .into_iter()
            .filter(|(id, _)| id == &entry.id)
            .map(|(_, command)| {
                let verdict = if Some(command.as_str()) == entry.command.as_deref() {
                    Discovered::Verified(agents_hub::RuntimeHandle::mint())
                } else {
                    Discovered::NotInstalled
                };
                (command, verdict)
            })
            .collect();
        let verdicts = agents_hub::collapse_verdicts(&manifest, &candidates);
        assert!(
            matches!(verdicts.get(&entry.id), Some(Discovered::Verified(_))),
            "verified primary must survive later uninstalled aliases"
        );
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
        let fixture = fixture_scripted_entry();
        adaptations.push(adaptation_view(
            &fixture,
            &Discovered::Verified(agents_hub::RuntimeHandle::mint()),
            &hub,
        ));
        let view = DiscoveryView {
            runtimes: Vec::new(),
            not_installed: Vec::new(),
            probe_failed: Vec::new(),
            untrusted: Vec::new(),
            adaptations,
            spellings: vec![SpellingView {
                spelling: "claude-code".to_owned(),
                entry: "claude".to_owned(),
            }],
        };
        let json = nsh_core::element::to_json(&view).expect("serialize discovery view");
        let encoded = serde_json::to_string(&json).expect("json text");
        let items = json["adaptations"].as_array().expect("adaptations array");
        assert_eq!(items.len(), manifest.entries.len() + 1);
        assert_eq!(
            json["spellings"],
            json!([{ "spelling": "claude-code", "entry": "claude" }])
        );
        for item in items {
            let object = item.as_object().expect("adaptation object");
            assert_eq!(object.len(), 7, "unexpected adaptation fields: {object:?}");
            for field in [
                "entry",
                "status",
                "reason",
                "supportedProfiles",
                "profileBindings",
                "catalogAvailable",
                "catalogSource",
            ] {
                assert!(
                    object.contains_key(field),
                    "missing adaptation field {field}"
                );
            }
        }
        for forbidden in ["/", "--mode", "--profile", "secret", &host_token] {
            assert!(
                !encoded.contains(forbidden),
                "adaptations leak {forbidden:?}: {encoded}"
            );
        }
        assert_eq!(
            items
                .iter()
                .find(|item| item["entry"] == "opencode")
                .expect("opencode adaptation"),
            &json!({
                "entry": "opencode",
                "status": "probe_failed",
                "reason": "discovery_probe_failed",
                "supportedProfiles": ["agentic"],
                "profileBindings": [{
                    "binding": "agentic",
                    "profile": "agentic",
                    "status": "probe_failed",
                    "reason": "discovery_probe_failed",
                    "driver": "acp",
                    "capabilities": {
                        "streaming": true,
                        "cancel": true,
                        "permissionPolicy": true,
                        "mcpInjection": false,
                        "resume": false,
                    },
                    "supportsModelSelection": false,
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
            })
        );
        assert_eq!(
            items
                .iter()
                .find(|item| item["entry"] == "kimi")
                .expect("kimi adaptation"),
            &json!({
                "entry": "kimi",
                "status": "probe_failed",
                "reason": "untrusted_file",
                "supportedProfiles": ["agentic"],
                "profileBindings": [{
                    "binding": "agentic",
                    "profile": "agentic",
                    "status": "probe_failed",
                    "reason": "untrusted_file",
                    "driver": "acp",
                    "capabilities": {
                        "streaming": true,
                        "cancel": true,
                        "permissionPolicy": true,
                        "mcpInjection": false,
                        "resume": false,
                    },
                    "supportsModelSelection": false,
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
            })
        );
    }

    #[test]
    fn sink_maps_every_frame_without_dropping_events() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
        };
        sink.push(TurnFrame::Thought {
            delta: "private".to_owned(),
        })
        .expect("thought");
        sink.push(TurnFrame::ToolCall {
            id: "call-1".to_owned(),
            name: "read".to_owned(),
            input: serde_json::json!({}),
        })
        .expect("tool call");
        sink.push(TurnFrame::ToolCallUpdate {
            id: "call-1".to_owned(),
            output: "result".to_owned(),
        })
        .expect("tool update");
        sink.push(TurnFrame::Status {
            message: "working".to_owned(),
        })
        .expect("status");
        sink.push(TurnFrame::Text {
            delta: "visible".to_owned(),
        })
        .expect("text");
        assert_eq!(
            receiver.try_recv().expect("thought frame"),
            FrameView::Thought {
                seq: 1,
                delta: "private".to_owned()
            }
        );
        assert!(matches!(
            receiver.try_recv().expect("tool call"),
            FrameView::ToolCall { seq: 2, .. }
        ));
        assert!(matches!(
            receiver.try_recv().expect("tool update"),
            FrameView::ToolCallUpdate { seq: 3, .. }
        ));
        assert!(matches!(
            receiver.try_recv().expect("status"),
            FrameView::Status {
                seq: 4,
                message: StatusMessage::Failed
            }
        ));
        assert_eq!(
            receiver.try_recv().expect("text frame"),
            FrameView::Text {
                seq: 5,
                delta: "visible".to_owned()
            }
        );
    }

    #[test]
    fn concurrent_producers_publish_in_sequence_order() {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = Arc::new(JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
        });
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let mut threads = Vec::new();
        for producer in 0..8 {
            let sink = sink.clone();
            let barrier = barrier.clone();
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..16 {
                    sink.push(TurnFrame::Text {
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
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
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
    fn sink_refuses_turn_budget_overflow() {
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink = JsFrameSink {
            sender,
            mapper: Mutex::new(EventMapper::default()),
            budget: Mutex::new(FrameBudget::default()),
            #[cfg(feature = "fixture")]
            latency: None,
        };
        for _ in 0..crate::events::MAX_FRAMES_PER_TURN {
            sink.push(TurnFrame::Text {
                delta: String::new(),
            })
            .expect("within frame budget");
        }
        assert_eq!(
            sink.push(TurnFrame::Text {
                delta: String::new(),
            })
            .expect_err("frame budget")
            .code,
            Refusal::ProtocolError
        );
    }

    #[cfg(unix)]
    #[test]
    fn current_uid_is_the_effective_uid() {
        // SAFETY: geteuid takes no arguments and has no memory-safety preconditions.
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        assert_eq!(current_uid(), unsafe { geteuid() });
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
            assert_eq!(driver_name(driver), expected);
        }
    }

    #[test]
    fn contract_view_is_send_sync_and_permission_callback_types_are_gone() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<crate::ContractView>();
        assert_send_sync::<crate::PermissionMode>();
        for source in [include_str!("views.rs"), include_str!("session.rs")] {
            for term in [
                "PolicyCallback",
                "PermissionRequestView",
                "PermissionDecisionView",
            ] {
                assert!(
                    !source.contains(term),
                    "permission callback surface {term} remains"
                );
            }
        }
    }

    #[test]
    fn permission_mode_contract_parses_propenum_and_rejects_unknown_values() {
        let absent: ContractView =
            nsh_core::element::from_json(&serde_json::json!({"profile": "agentic"}))
                .expect("absent mode");
        assert_eq!(absent.permission_mode, None);
        let allow: ContractView = nsh_core::element::from_json(&serde_json::json!({
            "profile": "agentic",
            "permissionMode": "allowAll"
        }))
        .expect("allow all");
        assert_eq!(allow.permission_mode, Some(PermissionMode::AllowAll));
        let deny: ContractView = nsh_core::element::from_json(&serde_json::json!({
            "profile": "agentic",
            "permissionMode": "denyAll"
        }))
        .expect("deny all");
        assert_eq!(deny.permission_mode, Some(PermissionMode::DenyAll));
        let error = nsh_core::element::from_json::<ContractView>(&serde_json::json!({
            "profile": "agentic",
            "permissionMode": "bogus"
        }))
        .expect_err("unknown mode must fail");
        assert!(
            error.0.contains("permissionMode"),
            "unexpected error: {}",
            error.0
        );
        assert!(error.0.contains("one of"), "unexpected error: {}", error.0);
        assert_eq!(
            nsh_core::element::to_json(&PermissionMode::AllowAll).expect("allow all json"),
            serde_json::json!("allowAll")
        );
        assert_eq!(
            nsh_core::element::to_json(&PermissionMode::DenyAll).expect("deny all json"),
            serde_json::json!("denyAll")
        );
        assert_eq!(
            agents_hub::PermissionMode::from(PermissionMode::AllowAll),
            agents_hub::PermissionMode::AllowAll
        );
        assert_eq!(
            PermissionMode::from(agents_hub::PermissionMode::DenyAll),
            PermissionMode::DenyAll
        );
    }

    #[test]
    fn thin_wrapper_source_has_no_private_dispatch() {
        let source = include_str!("lib.rs");
        for term in [
            format!("fn {}", "same_transport"),
            format!("fn {}", "classify"),
            format!("struct {}", "Backend"),
            format!("{}{}", "MODEL_SERVER", "_ENTRIES"),
            format!("{}{}", "DETECTION_ONLY", "_ENTRIES"),
        ] {
            assert!(
                !source.contains(&term),
                "thin wrapper source still defines {term}"
            );
        }
    }

    struct BoundaryState {
        opened: AtomicUsize,
        permission_policy: bool,
        last_mode: Mutex<Option<agents_hub::PermissionMode>>,
        closes: AtomicUsize,
        hang: AtomicBool,
        cancelled: AtomicUsize,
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
        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: DriverId::Acp,
                profile,
                negotiated: self.declared(),
                support: self.support(),
                supported_profiles: self.supported_profiles(),
                pure_reasoning_support: self.pure_reasoning_support(),
                structured_shot_support: self.structured_shot_support(),
                host_auth: agents_hub::CapabilitySupport::Unobserved,
                handshake: Duration::ZERO,
            })
        }
        async fn open_raw(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            self.state.opened.fetch_add(1, Ordering::SeqCst);
            *self.state.last_mode.lock().expect("mode lock") = Some(options.permission_mode);
            Ok(Box::new(BoundarySession {
                state: self.state.clone(),
            }))
        }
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
            _sink: &dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            if self.state.hang.load(Ordering::SeqCst) {
                std::future::pending::<Result<TurnOutcome, Refused>>().await
            } else {
                Err(Refusal::Unsupported.into())
            }
        }
        async fn cancel(&self) -> Result<(), Refused> {
            self.state.cancelled.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.state.closes.fetch_add(1, Ordering::SeqCst);
            Ok(ReclaimProof {
                pgid: None,
                reason: ReclaimReason::Shutdown,
                leader_exit: LeaderExit::Gone,
                tree_exit: TreeExit::Gone,
                abort: AbortObservation::NotRequested,
                cleanup: Cleanup::Skipped,
            })
        }
    }

    fn register_boundary_driver(
        hub: &AgentsHub,
        protocol: &str,
        permission_policy: bool,
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        let state = Arc::new(BoundaryState {
            opened: AtomicUsize::new(0),
            permission_policy,
            last_mode: Mutex::new(None),
            closes: AtomicUsize::new(0),
            hang: AtomicBool::new(false),
            cancelled: AtomicUsize::new(0),
        });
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
        let bindings = vec![agents_hub::ProfileBinding {
            id: "agentic".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: transport.clone(),
        }];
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
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime.clone(),
            ContractView {
                profile: "agentic".to_owned(),
                permission_mode: None,
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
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
            ContractView {
                profile: "agentic".to_owned(),
                permission_mode: Some(PermissionMode::AllowAll),
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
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
            ContractView {
                profile: "agentic".to_owned(),
                permission_mode: Some(PermissionMode::AllowAll),
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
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
            ContractView {
                profile: "pure_reasoning".to_owned(),
                permission_mode: Some(PermissionMode::DenyAll),
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        {
            Ok(_) => panic!("boundary driver lacks pure reasoning capabilities"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert_eq!(state.opened.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn pure_reasoning_accepts_explicit_deny_all_when_driver_admits_profile() {
        let _fixture_guard = FIXTURE_PLAN_LOCK.lock().await;
        let hub = AgentsHub::open(None).await.expect("hub");
        fixture::HubFake.install();
        let instance = Instance::new(hub);
        let view = AgentsHub::discover(instance.clone())
            .await
            .expect("discover");
        let runtime = view
            .runtimes
            .into_iter()
            .find(|runtime| runtime.entry == "fixture-scripted")
            .expect("scripted runtime");
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime,
            ContractView {
                profile: "pure_reasoning".to_owned(),
                permission_mode: Some(PermissionMode::DenyAll),
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        .expect("explicit denyAll pure reasoning session");
        Session::close(Instance::new(session)).await.expect("close");
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn fixture_permission_plan_is_decided_by_static_mode() {
        let _fixture_guard = FIXTURE_PLAN_LOCK.lock().await;
        struct NullSink;

        impl FrameSink for NullSink {
            fn push(&self, _frame: TurnFrame) -> Result<(), Refused> {
                Ok(())
            }
        }

        let hub = AgentsHub::open(None).await.expect("hub");
        let instance = Instance::new(hub);
        let view = AgentsHub::discover(instance.clone())
            .await
            .expect("discover");
        let runtime = view
            .runtimes
            .into_iter()
            .find(|runtime| runtime.entry == "fixture-scripted")
            .expect("scripted runtime");
        fixture::HubFake.install();
        fixture::HubFake
            .call("script", &[json!("permission")])
            .expect("permission plan");

        for (mode, expected) in [
            (Some(PermissionMode::AllowAll), StopReason::EndTurn),
            (None, StopReason::Cancelled),
        ] {
            let session = AgentsHub::open_session(
                instance.clone(),
                runtime.clone(),
                ContractView {
                    profile: "agentic".to_owned(),
                    permission_mode: mode,
                    cwd: None,
                    timeout_ms: None,
                    model: None,
                    resume: None,
                    mcp_servers: None,
                },
            )
            .await
            .expect("scripted agentic session");
            let session = Instance::new(session);
            let driver_session = session.with(|value| value.session.clone());
            let outcome = driver_session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "needs permission".to_owned(),
                    },
                    &NullSink,
                )
                .await
                .expect("scripted turn");
            assert_eq!(outcome.stop, expected);
            Session::close(session).await.expect("close");
        }
        fixture::HubFake.install();
        AgentsHub::close(instance).await.expect("close hub");
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn list_models_maps_fixture_catalog_plans_and_refusals() {
        let _fixture_guard = FIXTURE_PLAN_LOCK.lock().await;
        let hub = AgentsHub::open(None).await.expect("hub");
        let transport = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let script = dir.path().join("fixture-runtime");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("script mode");
        }
        let bindings = vec![agents_hub::ProfileBinding {
            id: "fixture".to_owned(),
            profiles: vec![SessionProfile::Agentic, SessionProfile::PureReasoning],
            transport: transport.clone(),
        }];
        let catalog = Some(agents_hub::CatalogBinding {
            binding: "fixture".to_owned(),
            source: agents_hub::CatalogSource::Fixture,
        });
        let verified = agents_hub::VerifiedRuntime::verify(
            "fixture-scripted".to_owned(),
            bindings,
            catalog,
            &script,
        )
        .expect("verified runtime");
        let handle = hub.hub.registry().issue(verified);
        let runtime = RuntimeView {
            handle: handle.as_str().to_owned(),
            entry: "fixture-scripted".to_owned(),
        };
        let instance = Instance::new(hub);
        fixture::HubFake.install();
        let expected_model = ModelView {
            model_id: "fixture-model".to_owned(),
            api: Some("fixture".to_owned()),
            base_url: Some("https://fixture.invalid".to_owned()),
        };

        let catalog = AgentsHub::list_models(instance.clone(), runtime.clone())
            .await
            .expect("default catalog");
        assert_eq!(catalog.source, "fixture");
        assert!(!catalog.customizable);
        assert_eq!(
            catalog.readonly_reason.as_deref(),
            Some("fixture_managed_destination")
        );
        assert_eq!(catalog.providers.len(), 1);
        assert_eq!(catalog.providers[0].id, "fixture");
        assert_eq!(
            catalog.providers[0].models.as_slice(),
            std::slice::from_ref(&expected_model)
        );

        fixture::HubFake
            .call("script", &[json!("catalog customizable")])
            .expect("customizable plan");
        let catalog = AgentsHub::list_models(instance.clone(), runtime.clone())
            .await
            .expect("customizable catalog");
        assert_eq!(catalog.source, "fixture");
        assert!(catalog.customizable);
        assert_eq!(catalog.readonly_reason, None);
        assert_eq!(catalog.providers[0].id, "fixture");
        assert_eq!(
            catalog.providers[0].models.as_slice(),
            std::slice::from_ref(&expected_model)
        );

        fixture::HubFake
            .call("script", &[json!("catalog unsupported")])
            .expect("unsupported plan");
        let error = AgentsHub::list_models(instance.clone(), runtime)
            .await
            .expect_err("unsupported catalog");
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert_eq!(error.message(), "capability not supported");
        fixture::HubFake.install();
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn list_models_refuses_unknown_runtime_handle() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let error = AgentsHub::list_models(
            Instance::new(hub),
            RuntimeView {
                handle: "rt_00000000000000000000000000000000".to_owned(),
                entry: "unknown".to_owned(),
            },
        )
        .await
        .expect_err("unknown runtime");
        assert_eq!(error.code(), Some("UNKNOWN_RUNTIME"));
        assert_eq!(error.message(), "unknown runtime handle");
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
        let session = AgentsHub::open_session(
            instance.clone(),
            runtime,
            ContractView {
                profile: "agentic".to_owned(),
                permission_mode: None,
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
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
            "structured_shot",
            TurnRequestView {
                profile: "structured_shot".to_owned(),
                consent: None,
                prompt: r#"{"task":true}"#.to_owned(),
                output_schema: None,
            },
        )
        .await
        .expect_err("structured-shot requires a schema");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let prepared = Session::prepare_turn(
            &driver,
            "structured_shot",
            TurnRequestView {
                profile: "structured_shot".to_owned(),
                consent: None,
                prompt: r#"{"task":true}"#.to_owned(),
                output_schema: Some(json!({"type": "object"})),
            },
        )
        .await
        .expect("valid structured-shot request");
        assert_eq!(
            prepared,
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask {
                prompt: r#"{"task":true}"#.to_owned(),
                output_schema: json!({"type": "object"}),
            })
        );
    }

    #[tokio::test]
    async fn turn_profile_must_match_session_profile() {
        let (_session, driver, _state, _dir) = open_boundary_agentic("profile-mismatch").await;
        let error = Session::prepare_turn(
            &driver,
            "agentic",
            TurnRequestView {
                profile: "pure_reasoning".to_owned(),
                consent: None,
                prompt: "{}".to_owned(),
                output_schema: None,
            },
        )
        .await
        .expect_err("mismatched profile must be refused");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let error = Session::prepare_turn(
            &driver,
            "pure_reasoning",
            TurnRequestView {
                profile: "agentic".to_owned(),
                consent: None,
                prompt: "hello".to_owned(),
                output_schema: None,
            },
        )
        .await
        .expect_err("mismatched profile must be refused");
        assert_eq!(error.code(), Some("INVALID_INPUT"));
    }

    #[tokio::test]
    async fn permission_mode_on_pure_reasoning_is_invalid_input() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver(&hub, "profile-placement", true);
        let instance = Instance::new(hub);
        let error = match AgentsHub::open_session(
            instance.clone(),
            runtime.clone(),
            ContractView {
                profile: "pure_reasoning".to_owned(),
                permission_mode: Some(PermissionMode::AllowAll),
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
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
            ContractView {
                profile: "pure_reasoning".to_owned(),
                permission_mode: None,
                cwd: None,
                timeout_ms: None,
                model: Some(ModelSelectionView {
                    provider: Some("provider".to_owned()),
                    model_id: "model".to_owned(),
                }),
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        {
            Ok(_) => panic!("model on pure reasoning must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        let error = match AgentsHub::open_session(
            instance,
            runtime,
            ContractView {
                profile: "bogus".to_owned(),
                permission_mode: None,
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        {
            Ok(_) => panic!("unknown profile must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("INVALID_INPUT"));
        assert_eq!(state.opened.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn timeout_bounds_the_turn() {
        struct NullSink;

        impl FrameSink for NullSink {
            fn push(&self, _frame: TurnFrame) -> Result<(), Refused> {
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
            ContractView {
                profile: "agentic".to_owned(),
                permission_mode: None,
                cwd: None,
                timeout_ms: Some(20),
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        .expect("bounded session");
        let driver = session.session.clone();
        let request = Session::prepare_turn(
            &driver,
            "agentic",
            TurnRequestView {
                profile: "agentic".to_owned(),
                consent: None,
                prompt: "hang".to_owned(),
                output_schema: None,
            },
        )
        .await
        .expect("agentic request");
        let started = Instant::now();
        let error = driver
            .turn(request, &NullSink)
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
        let bindings = vec![agents_hub::ProfileBinding {
            id: "agentic".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: transport.clone(),
        }];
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
        let contract = |cwd: std::path::PathBuf| ContractView {
            profile: "agentic".to_owned(),
            permission_mode: None,
            cwd: Some(cwd.display().to_string()),
            timeout_ms: None,
            model: None,
            resume: None,
            mcp_servers: None,
        };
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
        assert!(
            error.message().contains("Cargo feature"),
            "missing-driver refusal must name the Cargo feature: {}",
            error.message()
        );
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
        use agents_hub::supervise::{ProcessTree, SpawnSpec, StdioMode, Supervisor};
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

            async fn open_raw(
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
                _sink: &dyn FrameSink,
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
        .expect("write dispose fixture");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("chmod dispose fixture");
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
            vec![agents_hub::ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::Rpc {
                    protocol: "agents-hub-dispose-test".to_owned(),
                    args: Vec::new(),
                },
            }],
            None,
            &script,
        )
        .expect("verified dispose runtime");
        let handle = hub.registry().issue(verified);
        let instance = Instance::new(AgentsHub { hub });
        let session = Instance::new(
            AgentsHub::open_session(
                instance,
                RuntimeView {
                    handle: handle.as_str().to_owned(),
                    entry: "dispose-test".to_owned(),
                },
                ContractView {
                    profile: "agentic".to_owned(),
                    permission_mode: None,
                    cwd: None,
                    timeout_ms: None,
                    model: None,
                    resume: None,
                    mcp_servers: None,
                },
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

    use agents_hub::VerifiedRuntime;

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
        fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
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
        fs::create_dir_all(&bin).expect("fixture bin");
        let script = bin.join("omp");
        let rendered = OMP_SCRIPT
            .replace("__SYSTEM_PROMPT__", system_prompt)
            .replace("__STATE_MODEL__", state_model)
            .replace("__LIST_MODEL__", list_model)
            .replace("__PROMPT_LOG__", &prompt_log.to_string_lossy());
        fs::write(&script, rendered).expect("fixture script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("script mode");
        let caller = root.join("caller");
        fs::create_dir_all(&caller).expect("caller cwd");
        let hub = AgentsHub::open(Some(OpenOptions {
            cwd: Some(caller.to_string_lossy().into_owned()),
        }))
        .await
        .expect("hub");
        let transport = Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        };
        let bindings = vec![agents_hub::ProfileBinding {
            id: "pure_reasoning".to_owned(),
            profiles: vec![SessionProfile::PureReasoning],
            transport: transport.clone(),
        }];
        let verified = VerifiedRuntime::verify("omp".to_owned(), bindings, None, &script)
            .expect("verified fixture");
        let handle = hub.hub.registry().issue(verified);
        let session = AgentsHub::open_session(
            Instance::new(hub),
            RuntimeView {
                handle: handle.as_str().to_owned(),
                entry: "omp".to_owned(),
            },
            ContractView {
                profile: "pure_reasoning".to_owned(),
                permission_mode: None,
                cwd: None,
                timeout_ms: None,
                model: None,
                resume: None,
                mcp_servers: None,
            },
        )
        .await
        .expect("open session");
        let session = Instance::new(session);
        let driver_session = session.with(|value| value.session.clone());
        (session, driver_session)
    }

    fn turn_request(consent: Option<DestinationView>) -> TurnRequestView {
        TurnRequestView {
            profile: "pure_reasoning".to_owned(),
            consent,
            prompt: r#"{"hello":"world"}"#.to_owned(),
            output_schema: Some(serde_json::json!({"type": "object"})),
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
        let request = Session::prepare_turn(
            &driver_session,
            "pure_reasoning",
            turn_request(Some(consent())),
        )
        .await
        .expect("prepare consented first turn");
        let sink = RecordingSink::default();
        let outcome = driver_session.turn(request, &sink).await.expect("turn");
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
        assert_eq!(proof.class, "reclaimed");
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
            let request = Session::prepare_turn(
                &driver_session,
                "pure_reasoning",
                turn_request(Some(consent())),
            )
            .await
            .unwrap_or_else(|error| panic!("{name}: prepare failed: {error:?}"));
            let sink = RecordingSink::default();
            let error = driver_session
                .turn(request, &sink)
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
            assert_eq!(proof.class, "reclaimed", "case {name}");
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let prompt_log = temp.path().join("prompts.log");
        let (session, driver_session) =
            open_omp_session(temp.path(), &prompt_log, "[]", MODEL, MODEL).await;
        let error = Session::prepare_turn(&driver_session, "pure_reasoning", turn_request(None))
            .await
            .expect_err("missing consent");
        assert_eq!(error.code(), Some("CONSENT_MISSING"));
        let logged = fs::read_to_string(&prompt_log).unwrap_or_default();
        assert!(logged.trim().is_empty());
        let proof = Session::close(session).await.expect("close without spawn");
        assert_eq!(proof.tree_exit, "gone");
    }
}
