//! `serve` subcommand: NDJSON JSON-RPC 2.0 daemon over stdio.

mod rpc;
mod session;
mod views;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub::{
    AcpAgentSpec, AgentsHub, ClientInfo, DiscoveryOptions, DoctorOptions, FailureStage, ProbeEnv,
    Refusal, Refused, RuntimeHandle, RuntimeStatus, SessionProfile,
};
use serde_json::{Map, Value, json};
use tokio::io::AsyncBufReadExt;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

use crate::error::CliError;
use rpc::{
    ApprovalChannel, Out, RpcError, optional_bool, optional_str, optional_string_vec,
    params_object, refusal_data, required_str,
};
use session::SessionEntry;
use views::{adaptation_view, model_catalog_view, probe_view, profile_binding_view, reclaim_view};

/// Maximum bytes accepted for one NDJSON request line.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of non-turn control RPC requests dispatched concurrently.
const MAX_IN_FLIGHT_RPCS: usize = 8;
/// Maximum number of sessions that may be open at once.
const MAX_ACTIVE_SESSIONS: usize = 16;
/// Maximum number of interned runtime handles retained for lookup.
const MAX_INTERNED_RUNTIMES: usize = 256;

enum IncomingLine {
    Line(Vec<u8>),
    Oversized,
}

struct RuntimeMap {
    by_id: HashMap<String, RuntimeHandle>,
    by_handle: HashMap<RuntimeHandle, String>,
    order: VecDeque<String>,
}

/// Shared daemon state for one `agents-hub serve` process.
pub struct Server {
    pub(crate) hub: AgentsHub,
    runtimes: Mutex<RuntimeMap>,
    pub(crate) sessions: Mutex<HashMap<String, Arc<SessionEntry>>>,
    pub(crate) approvals: Arc<ApprovalChannel>,
    pub(crate) out: Out,
    control_rpc_slots: Arc<Semaphore>,
    turn_slots: Arc<Semaphore>,
    session_slots: Arc<Semaphore>,
    next_runtime: AtomicU64,
    next_session: AtomicU64,
}

impl Server {
    fn new() -> Arc<Self> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir());
        let out = Out::new();
        let approvals = Arc::new(ApprovalChannel::new(out.clone()));
        Arc::new(Self {
            hub: AgentsHub::new().with_cwd(cwd),
            runtimes: Mutex::new(RuntimeMap {
                by_id: HashMap::new(),
                by_handle: HashMap::new(),
                order: VecDeque::new(),
            }),
            sessions: Mutex::new(HashMap::new()),
            approvals,
            out,
            control_rpc_slots: Arc::new(Semaphore::new(MAX_IN_FLIGHT_RPCS)),
            turn_slots: Arc::new(Semaphore::new(MAX_ACTIVE_SESSIONS)),
            session_slots: Arc::new(Semaphore::new(MAX_ACTIVE_SESSIONS)),
            next_runtime: AtomicU64::new(0),
            next_session: AtomicU64::new(0),
        })
    }

    pub(crate) fn next_session_id(&self) -> String {
        format!(
            "sess-{}",
            self.next_session.fetch_add(1, Ordering::Relaxed) + 1
        )
    }

    fn intern_runtime(&self, handle: RuntimeHandle) -> String {
        let mut runtimes = self
            .runtimes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = runtimes.by_handle.get(&handle) {
            return id.clone();
        }
        let id = format!(
            "rt-{}",
            self.next_runtime.fetch_add(1, Ordering::Relaxed) + 1
        );
        runtimes.by_handle.insert(handle.clone(), id.clone());
        runtimes.by_id.insert(id.clone(), handle);
        runtimes.order.push_back(id.clone());
        // Evict the oldest handle once the lookup table exceeds its bound.
        while runtimes.order.len() > MAX_INTERNED_RUNTIMES {
            let Some(oldest) = runtimes.order.pop_front() else {
                break;
            };
            if let Some(old_handle) = runtimes.by_id.remove(&oldest)
                && runtimes
                    .by_handle
                    .get(&old_handle)
                    .is_some_and(|mapped| mapped == &oldest)
            {
                runtimes.by_handle.remove(&old_handle);
            }
        }
        id
    }

    pub(crate) fn resolve_runtime(&self, id: &str) -> Result<RuntimeHandle, RpcError> {
        self.runtimes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .by_id
            .get(id)
            .cloned()
            .ok_or_else(|| {
                RpcError::Refusal(
                    Refused::new(Refusal::UnknownRuntime, "runtime id is not registered")
                        .with_stage(FailureStage::Discovery),
                )
            })
    }

    fn entry_for(&self, handle: &RuntimeHandle) -> String {
        self.hub
            .registry()
            .resolve(handle)
            .map(|verified| verified.entry_id.clone())
            .unwrap_or_default()
    }

    async fn dispatch(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "hub/discover" => self.hub_discover(&params).await,
            "hub/doctor" => self.hub_doctor(&params).await,
            "hub/findRuntime" => self.hub_find_runtime(&params).await,
            "hub/registerAcpAgent" => self.hub_register_acp_agent(&params).await,
            "hub/listModels" => self.hub_list_models(&params).await,
            "hub/inspectProfile" => self.hub_inspect_profile(&params),
            "hub/probeFor" => self.hub_probe_for(&params).await,
            "session/open" => self.session_open(&params).await,
            "session/turn" => self.session_turn(params).await,
            "session/steer" => self.session_steer(&params).await,
            "session/cancel" => self.session_cancel(&params).await,
            "session/setModel" => self.session_set_model(&params).await,
            "session/advertisedModels" => self.session_advertised_models(&params).await,
            "session/currentModel" => self.session_current_model(&params).await,
            "session/close" => self.session_close(&params).await,
            "hub/closeAll" => self.hub_close_all().await,
            _ => Err(RpcError::MethodNotFound),
        }
    }

    async fn hub_discover(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let summaries = self.hub.discover_summary(discovery_options(obj)?).await?;
        let mut runtimes = Vec::new();
        let mut entries = Vec::new();
        let mut not_installed = Vec::new();
        let mut probe_failed = Vec::new();
        let mut untrusted = Vec::new();
        for summary in summaries {
            let entry_id = summary.entry.clone();
            let runtime_id = summary
                .runtime
                .as_ref()
                .map(|handle| self.intern_runtime(handle.clone()));
            match summary.status {
                RuntimeStatus::NotInstalled => not_installed.push(entry_id.clone()),
                RuntimeStatus::ProbeFailed => probe_failed.push(entry_id.clone()),
                RuntimeStatus::Untrusted => untrusted.push(entry_id.clone()),
                _ => {}
            }
            if let Some(id) = &runtime_id {
                runtimes.push(json!({"handle": id, "entry": entry_id}));
            }
            entries.push(json!({
                "entry": entry_id,
                "displayName": summary.display_name,
                "homepage": summary.homepage,
                "loginHint": summary.login_hint,
                "installHint": summary.install_hint,
                "status": summary.status.as_str(),
                "runtime": runtime_id,
                "trustFailureReason": summary.trust_failure_reason.map(|reason| reason.as_str()),
                "hostAuth": summary.host_auth.as_str(),
                "catalogTier": summary.catalog_tier.as_str(),
                "adaptation": adaptation_view(&summary.adaptation),
                "profileBindings": summary.profile_bindings.iter().map(profile_binding_view).collect::<Vec<_>>(),
            }));
        }
        Ok(json!({
            "runtimes": runtimes,
            "entries": entries,
            "notInstalled": not_installed,
            "probeFailed": probe_failed,
            "untrusted": untrusted,
        }))
    }

    async fn hub_doctor(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let options = DoctorOptions::new()
            .with_probe(optional_bool(obj, "probe")?.unwrap_or(false))
            .with_entry(optional_str(obj, "entry")?.map(str::to_owned))
            .with_discovery(discovery_options(obj)?);
        let report = self.hub.doctor(options).await?;
        let mut entries = Vec::with_capacity(report.entries.len());
        for entry in report.entries {
            let runtime = entry
                .runtime
                .as_ref()
                .map(|handle| Value::String(self.intern_runtime(handle.clone())));
            let mut value = serde_json::to_value(&entry).map_err(|_| RpcError::Internal)?;
            if let Value::Object(map) = &mut value {
                map.insert("runtime".to_owned(), runtime.unwrap_or(Value::Null));
            }
            entries.push(value);
        }
        Ok(json!({"entries": entries}))
    }

    async fn hub_find_runtime(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let entry = required_str(obj, "entry")?;
        let Some(handle) = self
            .hub
            .find_runtime_with_options(entry, discovery_options(obj)?)
            .await?
        else {
            return Ok(Value::Null);
        };
        let canonical = self.entry_for(&handle);
        let runtime_id = self.intern_runtime(handle);
        Ok(json!({"handle": runtime_id, "entry": canonical}))
    }

    async fn hub_register_acp_agent(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let id = required_str(obj, "id")?.to_owned();
        let program = required_str(obj, "program")?.to_owned();
        let argv = optional_string_vec(obj, "argv")?;
        let client_info = match obj.get("clientInfo").filter(|value| !value.is_null()) {
            Some(value) => {
                let info = value
                    .as_object()
                    .ok_or(RpcError::InvalidParams("invalid clientInfo"))?;
                Some(ClientInfo::new(
                    required_str(info, "name")?,
                    required_str(info, "version")?,
                ))
            }
            None => None,
        };
        let spec = AcpAgentSpec::new(id.clone(), program)
            .with_argv(argv)
            .with_client_info(client_info);
        let handle = self
            .hub
            .register_acp_agent(spec, &ProbeEnv::current())
            .await?;
        let runtime_id = self.intern_runtime(handle);
        Ok(json!({"handle": runtime_id, "entry": id}))
    }

    async fn hub_list_models(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let handle = self.resolve_runtime(required_str(obj, "runtime")?)?;
        let catalog = self.hub.list_models(&handle).await?;
        Ok(model_catalog_view(catalog))
    }

    fn hub_inspect_profile(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let handle = self.resolve_runtime(required_str(obj, "runtime")?)?;
        let profile = parse_profile(required_str(obj, "profile")?)?;
        let row = self.hub.inspect_profile(&handle, profile)?;
        Ok(profile_binding_view(&row))
    }

    async fn hub_probe_for(&self, params: &Value) -> Result<Value, RpcError> {
        let obj = params_object(params)?;
        let runtime_id = required_str(obj, "runtime")?;
        let handle = self.resolve_runtime(runtime_id)?;
        let profile = parse_profile(required_str(obj, "profile")?)?;
        let report = self.hub.probe_for(&handle, profile).await?;
        let runtime = json!({"handle": runtime_id, "entry": self.entry_for(&handle)});
        Ok(probe_view(&report, runtime))
    }

    async fn hub_close_all(&self) -> Result<Value, RpcError> {
        self.flush_all_session_frames().await;
        self.approvals.fail_all();
        let proof = self.hub.close_all().await?;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        Ok(json!({"reclaim": reclaim_view(&proof)}))
    }

    async fn reclaim_sessions(&self) -> Result<agents_hub::ReclaimProof, Refused> {
        self.flush_all_session_frames().await;
        self.out.suppress();
        self.approvals.fail_all();
        let result = self.hub.close_all().await;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        result
    }

    async fn emit_closed(
        &self,
        result: Result<agents_hub::ReclaimProof, Refused>,
    ) -> Result<(), CliError> {
        match result {
            Ok(proof) => {
                let class = proof.class();
                let _ = self
                    .out
                    .send_final_notification("hub/closed", json!({"reclaim": reclaim_view(&proof)}))
                    .await;
                match class {
                    agents_hub::ReclaimClass::DescendantsAlive => Err(CliError::Refused(
                        Refused::new(Refusal::DescendantsAlive, "descendants survived reclaim"),
                    )),
                    agents_hub::ReclaimClass::Unverified => Err(CliError::Refused(Refused::new(
                        Refusal::ReclaimUnverified,
                        "reclaim could not be proven",
                    ))),
                    _ => Ok(()),
                }
            }
            Err(error) => {
                let _ = self
                    .out
                    .send_final_notification(
                        "hub/closed",
                        json!({"reclaim": null, "error": refusal_data(&error)}),
                    )
                    .await;
                Err(CliError::Refused(Refused::new(
                    error.code,
                    error.code.to_string(),
                )))
            }
        }
    }
}

/// Runs the NDJSON JSON-RPC 2.0 daemon until stdin EOF or a shutdown signal.
pub async fn run() -> Result<(), CliError> {
    let server = Server::new();
    let (lines_tx, mut lines_rx) = mpsc::channel::<IncomingLine>(64);
    tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(tokio::io::stdin());
        let mut buf = Vec::new();
        let mut oversized = false;
        loop {
            let available = match reader.fill_buf().await {
                Ok([]) => {
                    if oversized {
                        let _ = lines_tx.send(IncomingLine::Oversized).await;
                    } else if !buf.is_empty() {
                        let _ = lines_tx
                            .send(IncomingLine::Line(std::mem::take(&mut buf)))
                            .await;
                    }
                    break;
                }
                Err(_) => break,
                Ok(available) => available,
            };
            // The bound counts line content; the terminating LF is framing.
            let (consumed, content, ended) = match available.iter().position(|&b| b == b'\n') {
                Some(pos) => (pos + 1, pos, true),
                None => (available.len(), available.len(), false),
            };
            if !oversized {
                if buf.len() + content > MAX_LINE_BYTES {
                    oversized = true;
                    buf.clear();
                } else {
                    buf.extend_from_slice(&available[..content]);
                }
            }
            reader.consume(consumed);
            if ended {
                let line = if oversized {
                    IncomingLine::Oversized
                } else {
                    IncomingLine::Line(std::mem::take(&mut buf))
                };
                oversized = false;
                buf.clear();
                if lines_tx.send(line).await.is_err() {
                    break;
                }
            }
        }
    });
    let mut tasks = JoinSet::new();
    let mut turn_tasks = JoinSet::new();
    let mut reap = tokio::time::interval(Duration::from_millis(250));
    reap.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let shutdown = wait_for_shutdown();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            () = &mut shutdown => break,
            incoming = lines_rx.recv() => {
                let Some(incoming) = incoming else { break };
                match incoming {
                    IncomingLine::Oversized => {
                        // Reply inline so an oversized final line at EOF is not aborted by shutdown.
                        let _ = server
                            .out
                            .send_response(Value::Null, Err(RpcError::InvalidRequest))
                            .await;
                    }
                    IncomingLine::Line(line) => match std::str::from_utf8(&line) {
                        Ok(line) => {
                            let line = line.trim();
                            if !line.is_empty() {
                                handle_line(&server, line, &mut tasks, &mut turn_tasks);
                            }
                        }
                        Err(_) => {
                            respond(&mut tasks, &server, Value::Null, Err(RpcError::Parse));
                        }
                    },
                }
            }
            _ = reap.tick() => {}
        }
        // Reap completed RPC tasks so a long-lived daemon stays bounded by concurrency.
        while tasks.try_join_next().is_some() {}
        while turn_tasks.try_join_next().is_some() {}
    }
    // (a) Cancel non-turn RPCs (including session/open) so no new session can
    // open while shutdown reclaims the fixed session set.
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    // (b) Reclaim sessions while turn tasks are still live: active turns observe
    // cancellation instead of racing with an aborted stream producer.
    let reclaimed = server.reclaim_sessions().await;
    // (c) Cancel and drain turn RPCs before the final notification.
    turn_tasks.abort_all();
    while turn_tasks.join_next().await.is_some() {}
    // (d) hub/closed must be the last message with no interleaved output.
    server.emit_closed(reclaimed).await
}

fn handle_line(
    server: &Arc<Server>,
    line: &str,
    tasks: &mut JoinSet<()>,
    turn_tasks: &mut JoinSet<()>,
) {
    let value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            respond(tasks, server, Value::Null, Err(RpcError::Parse));
            return;
        }
    };
    let Some(object) = value.as_object() else {
        respond(tasks, server, Value::Null, Err(RpcError::InvalidRequest));
        return;
    };
    let id = object.get("id").cloned();
    let Some(method_value) = object.get("method") else {
        if let Some(Value::String(request_id)) = object.get("id") {
            server.approvals.route_response(request_id, &value);
        } else {
            respond(tasks, server, Value::Null, Err(RpcError::InvalidRequest));
        }
        return;
    };
    let Some(method) = method_value.as_str() else {
        respond(
            tasks,
            server,
            id.unwrap_or(Value::Null),
            Err(RpcError::InvalidRequest),
        );
        return;
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        if let Some(id) = id {
            respond(tasks, server, id, Err(RpcError::InvalidRequest));
        }
        return;
    }
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    let Some(id) = id else {
        return;
    };
    if !matches!(id, Value::String(_) | Value::Number(_) | Value::Null) {
        respond(tasks, server, Value::Null, Err(RpcError::InvalidRequest));
        return;
    }
    let is_turn = method == "session/turn";
    // Long-lived turns use their own semaphore so they never starve cancel/steer/close/discover.
    let slots = if is_turn {
        &server.turn_slots
    } else {
        &server.control_rpc_slots
    };
    let permit = match slots.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            respond(
                tasks,
                server,
                id,
                Err(RpcError::InvalidParams("too many concurrent requests")),
            );
            return;
        }
    };
    let method = method.to_owned();
    let server = Arc::clone(server);
    let selected = if is_turn { turn_tasks } else { tasks };
    selected.spawn(async move {
        let _permit = permit;
        let result = server.dispatch(&method, params).await;
        let _ = server.out.send_response(id, result).await;
    });
}

fn respond(
    tasks: &mut JoinSet<()>,
    server: &Arc<Server>,
    id: Value,
    error: Result<Value, RpcError>,
) {
    let server = Arc::clone(server);
    tasks.spawn(async move {
        let _ = server.out.send_response(id, error).await;
    });
}

async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut sigterm) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn discovery_options(obj: &Map<String, Value>) -> Result<DiscoveryOptions, RpcError> {
    let extra_dirs = optional_string_vec(obj, "extraDirs")?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    Ok(DiscoveryOptions::new()
        .with_login_shell(optional_bool(obj, "loginShell")?.unwrap_or(false))
        .with_extra_dirs(extra_dirs))
}

pub(crate) fn parse_profile(value: &str) -> Result<SessionProfile, RpcError> {
    SessionProfile::parse(value).map_err(|_| RpcError::InvalidParams("invalid profile"))
}
