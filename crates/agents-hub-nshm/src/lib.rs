//! Opaque runtime, capability and refusal values for Native Shell.

use std::collections::BTreeMap;
use std::path::PathBuf;
#[cfg(any(feature = "fixture", test))]
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(feature = "fixture")]
use std::sync::atomic::AtomicU64;
#[cfg(any(feature = "fixture", test))]
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[cfg(test)]
use agents_hub::discovery::Discovery;
use agents_hub::discovery::{Discovered, ProbeEnv};
#[cfg(any(feature = "fixture", test))]
use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, TreeExit,
};
use agents_hub::{Capabilities, PureReasoning, Refusal, Refused, SessionOptions, Transport};
#[cfg(feature = "fixture")]
use agents_hub::{CatalogSource, Destination, ModelCatalog, ModelInfo, ProviderInfo, StopReason};
#[cfg(any(feature = "fixture", test))]
use agents_hub::{
    Driver, DriverId, FrameSink, PermissionDecision, PermissionRequest, ProbeReport,
    RuntimeRegistry, Session as DriverSession, SessionHandle, TurnFrame, TurnOutcome, TurnRequest,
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

pub mod callback;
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
#[cfg(any(feature = "fixture", test))]
use session::JsFrameSink;
#[cfg(feature = "fixture")]
pub use session::RpcWriteView;
pub use session::Session;
pub use views::{
    AdaptationView, CapabilityView, ContractView, DestinationView, DiscoveryView, ModelCatalogView,
    ModelView, OpenOptions, PermissionDecisionView, PermissionRequestView, ProbeView, ProviderView,
    ReclaimProofView, RefusalCode, RefusalProbe, RefusalView, RuntimeView, SpellingView, StopView,
    TurnOutcomeView, TurnRequestView, parse_refusal, parse_runtime, refusal_to_js_error,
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

fn scripted_transport(transport: &Transport) -> bool {
    #[cfg(feature = "fixture")]
    {
        matches!(transport, Transport::Rpc { protocol, .. } if protocol == "agents-hub-fixture")
    }
    #[cfg(not(feature = "fixture"))]
    {
        let _ = transport;
        false
    }
}

/// Keeps the NSHM capability claim honest for real-driver callback routing.
fn nshm_capabilities(mut capabilities: Capabilities, scripted: bool) -> Capabilities {
    if !scripted {
        capabilities.permission_policy = false;
    }
    capabilities
}

/// The static boundary for opaque kernel values.
#[class]
pub struct AgentsHub {
    hub: agents_hub::AgentsHub,
    acked: Mutex<BTreeMap<u64, Instant>>,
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
        Ok(Self {
            hub,
            acked: Mutex::new(BTreeMap::new()),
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

    /// Returns an opaque runtime view for a well-formed token.
    #[must_use]
    pub fn parse_runtime(token: String) -> Option<RuntimeView> {
        crate::parse_runtime(token)
    }

    /// Returns a refusal view when the error carries a stable code.
    #[must_use]
    #[overload(fn(error: serde_json::Value) -> Option<RefusalView>)]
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
        let manifest = hub.manifest().map_err(refusal_to_js_error)?;
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
        let probe_env = ProbeEnv {
            shell: PathBuf::from(shell),
            home,
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: ["VOLTA_HOME", "NVM_DIR"]
                .into_iter()
                .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
                .collect(),
        };
        let report = hub
            .discover(&probe_env)
            .await
            .map_err(refusal_to_js_error)?;
        let spellings: Vec<SpellingView> = report
            .candidates
            .iter()
            .filter_map(|(spelling, _)| {
                manifest.normalize(spelling).map(|entry| SpellingView {
                    spelling: spelling.clone(),
                    entry: entry.id.clone(),
                })
            })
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
        for (command, discovered) in report.candidates {
            match discovered {
                Discovered::Verified(handle) => {
                    let entry = manifest
                        .normalize(&command)
                        .ok_or_else(|| refusal_to_js_error(Refused::from(Refusal::Unsupported)))?;
                    let token = handle.as_str().to_owned();
                    if handles.insert(token.clone()) {
                        view.runtimes.push(RuntimeView {
                            handle: token,
                            entry: entry.id.clone(),
                        });
                    }
                }
                Discovered::NotInstalled => view.not_installed.push(command),
                Discovered::ProbeFailed(_) => view.probe_failed.push(command),
                Discovered::UntrustedFile(_) => view.untrusted.push(command),
            }
        }
        for entry in &manifest.entries {
            let discovered = verdicts
                .get(&entry.id)
                .cloned()
                .unwrap_or(Discovered::NotInstalled);
            let scripted = scripted_transport(&entry.transport);
            let adaptation = agents_hub::classify(
                &entry.id,
                &entry.transport,
                &discovered,
                &hub,
                &|capabilities| nshm_capabilities(capabilities, scripted),
            );
            view.adaptations.push(adaptation.into());
        }
        #[cfg(feature = "fixture")]
        {
            let executable = std::env::current_exe()
                .map_err(|_| Refused::from(Refusal::UntrustedFile))
                .map_err(refusal_to_js_error)?;
            let transport = Transport::Rpc {
                protocol: "agents-hub-fixture".to_owned(),
                args: Vec::new(),
            };
            let verified = agents_hub::VerifiedRuntime::verify(
                "fixture-scripted".to_owned(),
                transport.clone(),
                &executable,
                Vec::new(),
            )
            .map_err(refusal_to_js_error)?;
            let handle = hub.registry().issue(verified);
            let token = handle.as_str().to_owned();
            hub.register_runtime(&handle, transport.clone());
            view.runtimes.push(RuntimeView {
                handle: token,
                entry: "fixture-scripted".to_owned(),
            });
            let scripted = scripted_transport(&transport);
            let adaptation = agents_hub::classify(
                "fixture-scripted",
                &transport,
                &Discovered::Verified(handle),
                &hub,
                &|capabilities| nshm_capabilities(capabilities, scripted),
            );
            view.adaptations.push(adaptation.into());
            if let Some(verified) = fixture_process::optional_fixture(&executable) {
                let handle = hub.registry().issue(verified);
                let token = handle.as_str().to_owned();
                let transport = fixture_process::fixture_transport();
                hub.register_runtime(&handle, transport.clone());
                view.runtimes.push(RuntimeView {
                    handle: token,
                    entry: "fixture-latency-process".to_owned(),
                });
                let scripted = scripted_transport(&transport);
                let adaptation = agents_hub::classify(
                    "fixture-latency-process",
                    &transport,
                    &Discovered::Verified(handle),
                    &hub,
                    &|capabilities| nshm_capabilities(capabilities, scripted),
                );
                view.adaptations.push(adaptation.into());
            }
        }
        Ok(view)
    }

    /// Returns a runtime driver's declared capabilities.
    ///
    /// # Errors
    /// Returns a refusal for an unknown runtime or unavailable driver.
    pub fn capabilities(
        this: Instance<Self>,
        runtime: RuntimeView,
    ) -> Result<CapabilityView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let transport = hub
            .runtime_transport(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let scripted = scripted_transport(&transport);
        let declared = hub
            .driver(&transport)
            .map_err(refusal_to_js_error)?
            .declared();
        Ok(nshm_capabilities(declared, scripted).into())
    }

    /// Performs a handshake without sending a model prompt.
    ///
    /// # Errors
    /// Returns the driver's deterministic probe refusal.
    pub async fn probe(this: Instance<Self>, runtime: RuntimeView) -> Result<ProbeView, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let hub = this.with(|value| value.hub.clone());
        let transport = hub
            .runtime_transport(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let driver = hub.driver(&transport).map_err(refusal_to_js_error)?;
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let report = driver
            .probe(&handle, hub.registry())
            .await
            .map_err(refusal_to_js_error)?;
        let verified = hub
            .registry()
            .resolve(&report.runtime)
            .map_err(refusal_to_js_error)?;
        let negotiated = nshm_capabilities(report.negotiated, scripted_transport(&transport));
        Ok(ProbeView {
            runtime: RuntimeView {
                handle: report.runtime.as_str().to_owned(),
                entry: verified.entry_id.clone(),
            },
            driver: format!("{:?}", report.driver).to_ascii_lowercase(),
            negotiated: negotiated.into(),
            handshake_ms: report.handshake.as_secs_f64() * 1000.0,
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
        let transport = hub
            .runtime_transport(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let driver = hub.driver(&transport).map_err(refusal_to_js_error)?;
        let handle = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let catalog = driver
            .list_models(&handle, hub.registry())
            .await
            .map_err(refusal_to_js_error)?;
        Ok(catalog.into())
    }

    /// Opens an opaque session after checking the exact contract.
    ///
    /// # Errors
    /// Returns `UNSUPPORTED` for real-driver JS policies or uncovered contracts.
    pub async fn open_session(
        this: Instance<Self>,
        runtime: RuntimeView,
        contract: ContractView,
    ) -> Result<Session, JsError> {
        if this.is_disposed() {
            return Err(JsError::Type("AgentsHub is disposed".to_owned()));
        }
        let (hub, cwd) = this.with(|value| (value.hub.clone(), value.hub.cwd().to_path_buf()));
        let runtime = hub
            .runtime_handle(&runtime.handle)
            .map_err(refusal_to_js_error)?;
        let transport = hub
            .runtime_transport(runtime.as_str())
            .map_err(refusal_to_js_error)?;
        let driver = hub.driver(&transport).map_err(refusal_to_js_error)?;
        let required = match contract.profile.as_str() {
            "pure_reasoning" if contract.policy.is_none() => PureReasoning::required_capabilities(),
            "agentic" => agents_hub::AgenticSession::required_capabilities(),
            #[cfg(feature = "fixture")]
            "latency" if contract.policy.is_none() => Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            },
            _ => return Err(refusal_to_js_error(Refused::from(Refusal::InvalidInput))),
        };
        let scripted = scripted_transport(&transport);
        if contract.policy.is_some() && !scripted {
            return Err(refusal_to_js_error(Refused {
                code: Refusal::Unsupported,
                message:
                    "nsh-core 0.10 lacks a public engine-thread scheduler for non-Send callbacks"
                        .to_owned(),
                source: None,
            }));
        }
        let declared = driver.declared();
        if !declared.covers(required) {
            return Err(refusal_to_js_error(Refused::from(Refusal::Unsupported)));
        }
        let session = driver
            .open(
                &runtime,
                hub.registry(),
                SessionOptions {
                    policy: agents_hub::DenyAll::policy(),
                    cwd,
                },
            )
            .await
            .map_err(refusal_to_js_error)?;
        #[cfg(feature = "fixture")]
        if scripted {
            return Ok(Session::scripted(
                session,
                contract.policy.map(|policy| policy.into_callback()),
            ));
        }
        Ok(Session::new(session))
    }

    /// Synchronously records the JavaScript acknowledgement clock reading.
    pub fn ack(this: Instance<Self>, seq: u64) {
        if this.is_disposed() {
            return;
        }
        this.with(|value| {
            value
                .acked
                .lock()
                .expect("ack clock poisoned")
                .insert(seq, Instant::now());
        });
        #[cfg(feature = "fixture")]
        fixture::acknowledge(seq);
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

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: getuid takes no arguments and has no memory-safety preconditions.
    unsafe {
        unsafe extern "C" {
            fn getuid() -> u32;
        }
        getuid()
    }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

#[cfg(feature = "fixture")]
mod fixture {
    use super::*;
    use agents_hub::{Attestation, SessionSeal};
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
        stream_samples: Mutex<Vec<(Instant, u64)>>,
        acked: Mutex<BTreeMap<u64, Instant>>,
        cancel_latency: Mutex<Vec<f64>>,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                plan: Mutex::new(None),
                prompt_count: AtomicU64::new(0),
                cancel_count: AtomicU64::new(0),
                stream_samples: Mutex::new(Vec::new()),
                acked: Mutex::new(BTreeMap::new()),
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
            STATE.stream_samples.lock().expect("samples").clear();
            STATE.acked.lock().expect("acks").clear();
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
                    STATE.stream_samples.lock().expect("samples").clear();
                    STATE.acked.lock().expect("acks").clear();
                    STATE.cancel_latency.lock().expect("cancel samples").clear();
                    Ok(Value::Null)
                }
                "prompt_count" => Ok(json!(STATE.prompt_count.load(Ordering::SeqCst))),
                "cancel_count" => Ok(json!(STATE.cancel_count.load(Ordering::SeqCst))),
                "ack" => {
                    let seq = args
                        .first()
                        .and_then(Value::as_u64)
                        .ok_or("ack requires seq")?;
                    STATE
                        .acked
                        .lock()
                        .expect("acks")
                        .insert(seq, Instant::now());
                    Ok(Value::Null)
                }
                "round" => {
                    let samples = STATE.stream_samples.lock().expect("samples").clone();
                    let acks = STATE.acked.lock().expect("acks");
                    let latencies: Vec<f64> = samples
                        .iter()
                        .skip(100)
                        .filter_map(|(emitted, seq)| {
                            acks.get(seq)
                                .map(|acked| acked.duration_since(*emitted).as_secs_f64() * 1000.0)
                        })
                        .collect();
                    Ok(json!({"done": latencies.len() >= 900, "stream": summarize(&latencies)}))
                }
                "cancel_report" => {
                    let cancel = STATE.cancel_latency.lock().expect("cancel samples");
                    Ok(json!({
                        "done": cancel.len() >= 200,
                        "cancel": summarize(&cancel),
                    }))
                }
                "latency_report" => {
                    let samples = STATE.stream_samples.lock().expect("samples");
                    let acks = STATE.acked.lock().expect("acks");
                    let latencies: Vec<f64> = samples
                        .iter()
                        .skip(100)
                        .filter_map(|(emitted, seq)| {
                            acks.get(seq)
                                .map(|acked| acked.duration_since(*emitted).as_secs_f64() * 1000.0)
                        })
                        .collect();
                    let cancel = STATE.cancel_latency.lock().expect("cancel samples");
                    Ok(json!({
                        "done": latencies.len() >= 900 && cancel.len() >= 200,
                        "stream": summarize(&latencies),
                        "cancel": summarize(&cancel),
                    }))
                }
                _ => Err(format!("unknown fake method {method}")),
            }
        }
    }

    pub(super) fn acknowledge(seq: u64) {
        STATE
            .acked
            .lock()
            .expect("acks")
            .insert(seq, Instant::now());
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

    pub(super) fn permission_sender(
        sink: &dyn FrameSink,
    ) -> Option<
        &tokio::sync::mpsc::UnboundedSender<(
            PermissionRequest,
            tokio::sync::oneshot::Sender<PermissionDecision>,
        )>,
    > {
        sink.as_any()
            .downcast_ref::<JsFrameSink>()
            .and_then(JsFrameSink::permission_sender)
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
                zero_tool_seal: true,
                destination_attestation: true,
                permission_policy: true,
                ..Capabilities::default()
            }
        }
        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: DriverId::Acp,
                negotiated: self.declared(),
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
        async fn open(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            Ok(Box::new(ScriptedSession {
                handle: SessionHandle::mint(),
                cancel: Arc::new(Notify::new()),
                cancel_started: Mutex::new(None),
            }))
        }
    }

    struct ScriptedSession {
        handle: SessionHandle,
        cancel: Arc<Notify>,
        cancel_started: Mutex<Option<Instant>>,
    }

    #[async_trait]
    impl DriverSession for ScriptedSession {
        fn id(&self) -> SessionHandle {
            self.handle.clone()
        }
        fn capabilities(&self) -> Capabilities {
            ScriptedDriver.declared()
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
                let permissions = fixture::permission_sender(sink).ok_or(Refusal::Unsupported)?;
                let (answer, receiver) = tokio::sync::oneshot::channel();
                let request = PermissionRequest {
                    tool: "fixture".to_owned(),
                    summary: "fixture permission".to_owned(),
                };
                permissions
                    .send((request, answer))
                    .map_err(|_| Refusal::Cancelled)?;
                let decision = receiver.await.unwrap_or(PermissionDecision::Deny);
                return Ok(TurnOutcome {
                    stop: if decision == PermissionDecision::AllowOnce {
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
            for seq in 0..frames {
                tokio::time::sleep(interval).await;
                let emitted = Instant::now();
                sink.push(TurnFrame::Text {
                    delta: "x".repeat(bytes),
                })?;
                STATE
                    .stream_samples
                    .lock()
                    .expect("samples")
                    .push((emitted, seq as u64));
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
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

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
        Instance::new(Session::new(Box::new(StubSession { state })))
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
        let error = Session::close(instance)
            .await
            .expect_err("late cancel refusal");
        assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancel_close_first_preserves_late_refusal() {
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
                    .expect_err("retained late refusal");
                assert_eq!(error.code(), Some("DESCENDANTS_ALIVE"));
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
                let proof = tokio::time::timeout(Duration::from_secs(2), Session::close(instance))
                    .await
                    .expect("second close deadline")
                    .expect("refusal is consumed once");
                assert_eq!(proof.tree_exit, "gone");
            })
            .await;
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
            .map(|entry| entry.transport.clone())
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
        let transport = entry.transport.clone();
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
        let acp_entries: Vec<_> = manifest
            .entries
            .iter()
            .filter(|entry| matches!(&entry.transport, Transport::Acp { .. }))
            .collect();
        assert!(!acp_entries.is_empty(), "manifest has no ACP entries");
        let backend = agents_hub::AgentsHub::new();
        let mut resolved = 0;
        for entry in &acp_entries {
            let transport = &entry.transport;
            assert_eq!(
                backend
                    .driver(transport)
                    .unwrap_or_else(|error| panic!("{} is unsupported: {error}", entry.id))
                    .id(),
                DriverId::Acp,
                "entry {}",
                entry.id
            );
            resolved += 1;
        }
        assert_eq!(resolved, acp_entries.len());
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

    #[cfg(not(feature = "pi-rpc"))]
    #[test]
    fn pi_manifest_transport_is_unsupported_without_pi_rpc_feature() {
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == "pi")
            .expect("pi manifest entry");
        let transport = entry.transport.clone();
        // Empty hub: workspace feature unification may enable agents-hub drivers in `new()`.
        let backend = agents_hub::AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        let error = backend
            .driver(&transport)
            .err()
            .expect("pi-rpc must be unsupported with the feature off");
        assert_eq!(error.code, Refusal::Unsupported);
    }

    #[cfg(not(any(
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "pi-rpc"
    )))]
    #[test]
    fn native_drivers_are_absent_without_their_features() {
        // Empty hub: workspace feature unification may enable agents-hub drivers in `new()`.
        let backend = agents_hub::AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        for transport in [
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Claude,
                args: Vec::new(),
            },
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Codex,
                args: Vec::new(),
            },
            Transport::NativeSdk {
                sdk: agents_hub::Sdk::Dsh,
                args: Vec::new(),
            },
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            },
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            },
        ] {
            assert!(
                backend.driver(&transport).is_err(),
                "unexpected driver: {transport:?}"
            );
        }
    }

    fn adaptation_hub(manifest: &agents_hub::manifest::Manifest) -> agents_hub::AgentsHub {
        let state = Arc::new(BoundaryState {
            opened: AtomicUsize::new(0),
            policy_denied: AtomicBool::new(false),
            closes: AtomicUsize::new(0),
        });
        let mut drivers: Vec<Arc<dyn Driver>> = Vec::new();
        let mut seen: Vec<Transport> = Vec::new();
        for entry in &manifest.entries {
            if !seen
                .iter()
                .any(|transport| agents_hub::same_transport(transport, &entry.transport))
            {
                seen.push(entry.transport.clone());
                drivers.push(Arc::new(BoundaryDriver {
                    transport: entry.transport.clone(),
                    state: state.clone(),
                }));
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
        entry_id: &str,
        transport: &Transport,
        discovered: &Discovered,
        hub: &agents_hub::AgentsHub,
    ) -> AdaptationView {
        let scripted = scripted_transport(transport);
        agents_hub::classify(entry_id, transport, discovered, hub, &|capabilities| {
            nshm_capabilities(capabilities, scripted)
        })
        .into()
    }

    #[test]
    fn adaptation_precedence_covers_six_rows() {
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
                     transport: &Transport,
                     discovered: &Discovered,
                     hub: &agents_hub::AgentsHub,
                     expected: (&str, &str)| {
            let view = adaptation_view(id, transport, discovered, hub);
            assert_eq!(
                (
                    view.entry.as_str(),
                    view.status.as_str(),
                    view.reason.as_str()
                ),
                (id, expected.0, expected.1),
                "entry {id}"
            );
            for removed in ["detection_only", "model_server", "no_headless_transport"] {
                assert_ne!(view.status, removed, "removed status leaked for {id}");
                assert_ne!(view.reason, removed, "removed reason leaked for {id}");
            }
        };

        // Row 1: probe failed payload is never forwarded.
        check(
            "opencode",
            &entry("opencode").transport,
            &Discovered::ProbeFailed(leak.to_owned()),
            &hub,
            ("probe_failed", "discovery_probe_failed"),
        );
        // Row 2: untrusted file payload is never forwarded.
        check(
            "kimi",
            &entry("kimi").transport,
            &Discovered::UntrustedFile(leak.to_owned()),
            &hub,
            ("probe_failed", "untrusted_file"),
        );
        // Row 3: missing driver wins over every verdict.
        let empty = agents_hub::AgentsHub::with_drivers(Vec::new(), std::env::temp_dir());
        for discovered in [verified(), Discovered::NotInstalled] {
            check(
                "pi",
                &entry("pi").transport,
                &discovered,
                &empty,
                ("unadapted", "driver_not_registered"),
            );
        }
        // Row 4: not installed with a registered driver.
        for id in ["opencode", "claude"] {
            check(
                id,
                &entry(id).transport,
                &Discovered::NotInstalled,
                &hub,
                ("unadapted", "not_installed"),
            );
        }
        // Row 5: only the scripted fixture transport keeps permission callbacks.
        let fixture = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        #[cfg(feature = "fixture")]
        check(
            "fixture-scripted",
            &fixture,
            &verified(),
            &hub,
            ("ready", "none"),
        );
        // Row 6: every non-scripted transport is partial through NSHM.
        #[cfg(not(feature = "fixture"))]
        check(
            "fixture-scripted",
            &fixture,
            &verified(),
            &hub,
            ("partial", "js_permission_callbacks_unsupported"),
        );
        for id in ["opencode", "kimi", "agy", "dsh", "omp", "pi", "claude"] {
            check(
                id,
                &entry(id).transport,
                &verified(),
                &hub,
                ("partial", "js_permission_callbacks_unsupported"),
            );
        }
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
            let view = adaptation_view(&entry.id, &entry.transport, discovered, &hub);
            assert_eq!(
                (view.status.as_str(), view.reason.as_str()),
                ("partial", "js_permission_callbacks_unsupported"),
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
            adaptations.push(adaptation_view(
                &entry.id,
                &entry.transport,
                &discovered,
                &hub,
            ));
        }
        let fixture = Transport::Rpc {
            protocol: "agents-hub-fixture".to_owned(),
            args: Vec::new(),
        };
        adaptations.push(adaptation_view(
            "fixture-scripted",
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
            assert_eq!(object.len(), 3, "unexpected adaptation fields: {object:?}");
            assert!(object.contains_key("entry"));
            assert!(object.contains_key("status"));
            assert!(object.contains_key("reason"));
        }
        for forbidden in ["/", "--mode", "profile", "--profile", &host_token] {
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
            #[cfg(feature = "fixture")]
            permissions: None,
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
            #[cfg(feature = "fixture")]
            permissions: None,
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
            #[cfg(feature = "fixture")]
            permissions: None,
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
            #[cfg(feature = "fixture")]
            permissions: None,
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

    macro_rules! assert_not_send {
        ($ty:ty) => {
            const _: fn() = || {
                trait AmbiguousIfSend<A> {
                    fn some_item() {}
                }
                impl<T: ?Sized> AmbiguousIfSend<()> for T {}
                impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
                let _ = <$ty as AmbiguousIfSend<_>>::some_item;
            };
        };
    }

    #[test]
    fn nsh_core_callback_and_answer_are_not_send_and_policy_contracts_stay_on_engine_thread() {
        assert_not_send!(nsh_core::element::Callback<(), ()>);
        assert_not_send!(nsh_core::element::Answer<()>);
        assert_not_send!(crate::ContractView);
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

    struct UninvokedCallback {
        invocations: Arc<AtomicUsize>,
    }

    impl nsh_core::element::CallbackHandle for UninvokedCallback {
        fn call_now(&self, _call: nsh_core::element::JsCall) {
            self.invocations.fetch_add(1, Ordering::SeqCst);
        }
        fn post(&self, _call: nsh_core::element::JsCall) {
            self.invocations.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct TestJsHost {
        handle: Rc<dyn nsh_core::element::CallbackHandle>,
    }

    impl nsh_core::element::JsHost for TestJsHost {
        fn kind(&self, _v: nsh_core::element::JsRaw) -> nsh_core::element::JsKind {
            unimplemented!()
        }
        fn bool(&self, _v: nsh_core::element::JsRaw) -> Option<bool> {
            unimplemented!()
        }
        fn number(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
            unimplemented!()
        }
        fn string(&self, _v: nsh_core::element::JsRaw) -> Option<String> {
            unimplemented!()
        }
        fn bytes(&self, _v: nsh_core::element::JsRaw) -> Option<Vec<u8>> {
            unimplemented!()
        }
        fn len(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<Option<usize>, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn index(
            &self,
            _v: nsh_core::element::JsRaw,
            _i: usize,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn field(
            &self,
            _v: nsh_core::element::JsRaw,
            _key: &str,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn keys(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<Vec<String>, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn date(&self, _v: nsh_core::element::JsRaw) -> Option<f64> {
            unimplemented!()
        }
        fn to_json(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<nsh_core::JsonValue, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn describe(&self, _v: nsh_core::element::JsRaw) -> String {
            unimplemented!()
        }
        fn style(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Result<nsh_core::StylePatch, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn node(&self, _v: nsh_core::element::JsRaw) -> Option<nsh_core::NodeId> {
            unimplemented!()
        }
        fn node_value(&self, _id: nsh_core::NodeId) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn instance(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Option<Rc<dyn nsh_core::element::ClassInstance>> {
            unimplemented!()
        }
        fn callback(
            &self,
            _v: nsh_core::element::JsRaw,
        ) -> Option<Rc<dyn nsh_core::element::CallbackHandle>> {
            Some(self.handle.clone())
        }
        fn free(&self, _v: nsh_core::element::JsRaw) {}
        fn undefined(&self) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn null(&self) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn new_bool(&self, _b: bool) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn new_number(&self, _n: f64) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn new_string(
            &self,
            _s: &str,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_bytes(
            &self,
            _bytes: &[u8],
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_date(
            &self,
            _millis: f64,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_array(
            &self,
            _items: Vec<nsh_core::element::JsRaw>,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn new_object(&self) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn set_field(
            &self,
            _obj: nsh_core::element::JsRaw,
            _key: &str,
            _value: nsh_core::element::JsRaw,
        ) -> Result<(), nsh_core::element::PropError> {
            unimplemented!()
        }
        fn json(
            &self,
            _v: &nsh_core::JsonValue,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn wrap(
            &self,
            _instance: Rc<dyn nsh_core::element::ClassInstance>,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
        fn arg(&self, _i: usize) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn this(&self) -> nsh_core::element::JsRaw {
            unimplemented!()
        }
        fn construct(
            &self,
            _instance: Rc<dyn nsh_core::element::ClassInstance>,
        ) -> Result<nsh_core::element::JsRaw, nsh_core::element::PropError> {
            unimplemented!()
        }
    }

    fn uninvoked_policy(
        invocations: Arc<AtomicUsize>,
    ) -> callback::PolicyCallback<PermissionRequestView, PermissionDecisionView> {
        let host = TestJsHost {
            handle: Rc::new(UninvokedCallback { invocations }),
        };
        <callback::PolicyCallback<PermissionRequestView, PermissionDecisionView> as nsh_core::element::JsValue>::from_js(
            nsh_core::element::JsIn::new(&host, nsh_core::element::JsRaw([0; 2])),
        )
        .expect("test policy callback")
    }

    struct BoundaryState {
        opened: AtomicUsize,
        policy_denied: AtomicBool,
        closes: AtomicUsize,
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
                permission_policy: true,
                ..Capabilities::default()
            }
        }
        async fn probe(
            &self,
            runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
        ) -> Result<ProbeReport, Refused> {
            Ok(ProbeReport {
                runtime: runtime.clone(),
                driver: DriverId::Acp,
                negotiated: self.declared(),
                handshake: Duration::ZERO,
            })
        }
        async fn open(
            &self,
            _runtime: &agents_hub::RuntimeHandle,
            _registry: &RuntimeRegistry,
            options: SessionOptions,
        ) -> Result<Box<dyn DriverSession>, Refused> {
            self.state.opened.fetch_add(1, Ordering::SeqCst);
            let decision = (options.policy)(PermissionRequest {
                tool: "fixture".to_owned(),
                summary: "fixture request".to_owned(),
            })
            .wait()
            .await;
            self.state
                .policy_denied
                .store(decision == PermissionDecision::Deny, Ordering::SeqCst);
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
                permission_policy: true,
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
            Err(Refusal::Unsupported.into())
        }
        async fn cancel(&self) -> Result<(), Refused> {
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
    ) -> (RuntimeView, Arc<BoundaryState>, tempfile::TempDir) {
        let state = Arc::new(BoundaryState {
            opened: AtomicUsize::new(0),
            policy_denied: AtomicBool::new(false),
            closes: AtomicUsize::new(0),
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
        let verified = agents_hub::VerifiedRuntime::verify(
            "boundary".to_owned(),
            transport.clone(),
            &script,
            Vec::new(),
        )
        .expect("verified runtime");
        let handle = hub.hub.registry().issue(verified);
        hub.hub.register_runtime(&handle, transport);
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
    async fn real_driver_js_policy_refuses_before_open_with_zero_callbacks() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver(&hub, "callback-boundary-refusal");
        let invocations = Arc::new(AtomicUsize::new(0));
        let error = match AgentsHub::open_session(
            Instance::new(hub),
            runtime,
            ContractView {
                profile: "agentic".to_owned(),
                policy: Some(uninvoked_policy(invocations.clone())),
            },
        )
        .await
        {
            Ok(_) => panic!("real-driver JS policy must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.code(), Some("UNSUPPORTED"));
        assert!(
            error.message().contains("nsh-core 0.10")
                && error.message().contains("engine-thread")
                && error.message().contains("non-Send"),
            "unexpected boundary refusal message: {}",
            error.message()
        );
        assert_eq!(state.opened.load(Ordering::SeqCst), 0);
        assert_eq!(invocations.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn no_policy_session_uses_deny_all_and_real_capabilities_are_honest() {
        let hub = AgentsHub::open(None).await.expect("hub");
        let (runtime, state, _dir) = register_boundary_driver(&hub, "callback-boundary-deny-all");
        let instance = Instance::new(hub);
        let capabilities =
            AgentsHub::capabilities(instance.clone(), runtime.clone()).expect("capabilities");
        assert!(!capabilities.permission_policy);
        let probed = AgentsHub::probe(instance.clone(), runtime.clone())
            .await
            .expect("probe");
        assert!(!probed.negotiated.permission_policy);
        let session = AgentsHub::open_session(
            instance,
            runtime,
            ContractView {
                profile: "agentic".to_owned(),
                policy: None,
            },
        )
        .await
        .expect("no-policy session");
        assert_eq!(state.opened.load(Ordering::SeqCst), 1);
        assert!(state.policy_denied.load(Ordering::SeqCst));
        Session::close(Instance::new(session)).await.expect("close");
        assert_eq!(state.closes.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "fixture")]
    #[tokio::test]
    async fn list_models_maps_fixture_catalog_plans_and_refusals() {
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
        let verified = agents_hub::VerifiedRuntime::verify(
            "fixture-scripted".to_owned(),
            transport.clone(),
            &script,
            Vec::new(),
        )
        .expect("verified runtime");
        let handle = hub.hub.registry().issue(verified);
        hub.hub.register_runtime(&handle, transport);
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
        let verified =
            VerifiedRuntime::verify("omp".to_owned(), transport.clone(), &script, Vec::new())
                .expect("verified fixture");
        let handle = hub.hub.registry().issue(verified);
        hub.hub.register_runtime(&handle, transport);
        let session = AgentsHub::open_session(
            Instance::new(hub),
            RuntimeView {
                handle: handle.as_str().to_owned(),
                entry: "omp".to_owned(),
            },
            ContractView {
                profile: "pure_reasoning".to_owned(),
                policy: None,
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
        let request = Session::prepare_turn(&driver_session, turn_request(Some(consent())))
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
            let request = Session::prepare_turn(&driver_session, turn_request(Some(consent())))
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
        let error = Session::prepare_turn(&driver_session, turn_request(None))
            .await
            .expect_err("missing consent");
        assert_eq!(error.code(), Some("CONSENT_MISSING"));
        let logged = fs::read_to_string(&prompt_log).unwrap_or_default();
        assert!(logged.trim().is_empty());
        let proof = Session::close(session).await.expect("close without spawn");
        assert_eq!(proof.tree_exit, "gone");
    }
}
