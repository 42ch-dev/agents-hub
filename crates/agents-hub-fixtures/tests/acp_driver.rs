#![cfg(unix)]
// Tests serialize fixture processes with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use agents_hub::AcpDriver;
use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimClass, ReclaimReason,
    ReclaimRequest, Supervisor, TreeExit,
};
use agents_hub::{
    AcpAgentSpec, AgentsHub, Capabilities, CapabilitySupport, CatalogBinding, ClientInfo, Driver,
    DriverId, FrameSink, McpServer, McpTransport, PermissionMode, ProfileBinding,
    PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session,
    SessionOptions, SessionProfile, StopReason, Transport, TurnFrame, TurnRequest, VerifiedRuntime,
};
use tempfile::TempDir;

static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

fn fixture_lock() -> MutexGuard<'static, ()> {
    FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn assert_error_chain_redacted(error: &Refused, forbidden: &[&str]) {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(error);
    for _ in 0..16 {
        let Some(error) = current else {
            return;
        };
        for text in [format!("{error}"), format!("{error:?}")] {
            for token in forbidden {
                assert!(
                    !text.contains(token),
                    "error chain leaked {token:?}: {text}"
                );
            }
        }
        current = error.source();
    }
    panic!("error chain exceeded depth bound");
}

struct HostEnv {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl HostEnv {
    fn remove(vars: &[&'static str]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &name in vars {
            saved.push((name, std::env::var_os(name)));
            unsafe {
                std::env::remove_var(name);
            }
        }
        Self { saved }
    }

    fn set(vars: &[(&'static str, &str)]) -> Self {
        let mut saved = Vec::with_capacity(vars.len());
        for &(name, value) in vars {
            saved.push((name, std::env::var_os(name)));
            unsafe {
                std::env::set_var(name, value);
            }
        }
        Self { saved }
    }
}

impl Drop for HostEnv {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..) {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

const SECRET_ENV: [(&str, &str); 6] = [
    ("OPENAI_API_KEY", "sentinel-openai-key"),
    ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
    ("TEST_TOKEN", "sentinel-test-token"),
    ("SOME_SECRET", "sentinel-some-secret"),
    ("GOOGLE_API_KEY", "sentinel-google-key"),
    ("AGENTS_HUB_ENV_ALLOWLIST_TEST_SECRET", "must-not-leak"),
];

fn fixture_env_keys() -> Vec<String> {
    vec![
        "FIXTURE_PLAN".to_owned(),
        "FIXTURE_PID_FILE".to_owned(),
        "FIXTURE_REQUESTS_FILE".to_owned(),
    ]
}

fn enable_fixture_env(registry: &RuntimeRegistry, handle: &RuntimeHandle) -> RuntimeHandle {
    let verified = registry
        .resolve(handle)
        .expect("discovered fixture runtime");
    let bindings = verified
        .bindings
        .iter()
        .map(|binding| ProfileBinding {
            id: binding.id.clone(),
            profiles: binding.profiles.clone(),
            transport: binding.transport.clone(),
        })
        .collect();
    let catalog = verified.catalog.as_ref().map(|catalog| CatalogBinding {
        binding: catalog.binding.clone(),
        source: catalog.source,
    });
    let verified = VerifiedRuntime::verify(
        verified.entry_id.clone(),
        bindings,
        catalog,
        &verified.canonical,
    )
    .expect("re-verify fixture runtime")
    .with_launch(None, fixture_env_keys());
    registry.issue(verified)
}

unsafe extern "C" {
    fn geteuid() -> u32;
}

fn current_uid() -> u32 {
    unsafe { geteuid() }
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("permissions");
}

fn write_rc(home: &Path) {
    let posix = "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n";
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        fs::write(home.join(name), posix).expect("rc file");
    }
    fs::create_dir_all(home.join(".config/fish")).expect("fish config dir");
    fs::write(
        home.join(".config/fish/config.fish"),
        "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
    )
    .expect("fish config");
}

struct Harness {
    _root: TempDir,
    _guard: MutexGuard<'static, ()>,
    cwd: PathBuf,
    pid_file: PathBuf,
    requests_file: PathBuf,
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
    driver: AcpDriver,
}

impl Harness {
    async fn new(plan: &str) -> Self {
        let guard = fixture_lock();
        let root = tempfile::tempdir().expect("temp root");
        let cwd = root.path().to_path_buf();
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("bin dir");
        let target = bin.join("acp-peer-fixture");
        fs::copy(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target).expect("copy fixture");
        set_mode(&target, 0o755);
        write_rc(&home);
        let pid_file = root.path().join("fixture-pids.txt");
        let requests_file = root.path().join("fixture-requests.jsonl");
        // SAFETY: every test holds FIXTURE_LOCK while the fixture variables are read.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PID_FILE", &pid_file);
            std::env::set_var("FIXTURE_REQUESTS_FILE", &requests_file);
        }
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect("manifest");
        let registry = RuntimeRegistry::new();
        let env = ProbeEnv {
            shell: PathBuf::from("/bin/zsh"),
            home,
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: std::collections::HashMap::new(),
        };
        let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
        let discovered = report
            .candidates
            .iter()
            .find_map(|(command, verdict)| match (command.as_str(), verdict) {
                ("acp-peer-fixture", Discovered::Verified(handle)) => Some(handle.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("fixture not discovered: {:?}", report.candidates));
        let runtime = enable_fixture_env(&registry, &discovered);
        Self {
            _root: root,
            _guard: guard,
            cwd,
            pid_file,
            requests_file,
            registry,
            runtime,
            driver: AcpDriver::new(),
        }
    }

    fn read_requests(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(&self.requests_file)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).expect("fixture request JSON"))
            .collect()
    }

    fn options(&self, mode: PermissionMode) -> SessionOptions {
        SessionOptions {
            permission_mode: mode,
            ..SessionOptions::new(self.cwd.clone())
        }
    }

    fn set_plan(&self, plan: &str) {
        // SAFETY: the lock guard held by this harness serializes env mutation.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
        }
    }
}

#[derive(Default)]
struct Collector {
    frames: Mutex<Vec<TurnFrame>>,
}

impl FrameSink for Collector {
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        self.frames.lock().expect("frames lock").push(frame);
        Ok(())
    }
}

impl Collector {
    fn take(&self) -> Vec<TurnFrame> {
        std::mem::take(&mut *self.frames.lock().expect("frames lock"))
    }
}

fn fast_budget() -> ReclaimBudget {
    ReclaimBudget {
        term_grace: Duration::from_millis(15),
        kill_grace: Duration::from_millis(500),
        poll: Duration::from_millis(2),
    }
}

fn reclaim_request(reason: ReclaimReason, abort: AbortObservation) -> ReclaimRequest {
    ReclaimRequest {
        reason,
        abort,
        budget: fast_budget(),
    }
}

fn declared() -> Capabilities {
    Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        mcp_injection: true,
        resume: true,
    }
}

fn read_pids(path: &Path) -> Vec<(String, u32)> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut pids = Vec::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=')
            && let Ok(pid) = value.trim().parse::<u32>()
        {
            pids.push((key.to_owned(), pid));
        }
    }
    pids
}

fn ps_lines() -> Vec<String> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid=,comm="])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn pid_is_live(pid: u32) -> bool {
    for line in ps_lines() {
        let mut fields = line.split_whitespace();
        let (Some(_pgid), Some(stat), Some(found)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if found.parse::<u32>() == Ok(pid) && !stat.starts_with('Z') {
            return true;
        }
    }
    false
}

fn live_fixture_members(pgids: &HashSet<u32>) -> Vec<String> {
    let mut live = Vec::new();
    for line in ps_lines() {
        let mut fields = line.split_whitespace();
        let (Some(pgid), Some(stat), Some(pid)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(pgid) = pgid.parse::<u32>() else {
            continue;
        };
        if !pgids.contains(&pgid) || stat.starts_with('Z') {
            continue;
        }
        let rest = fields.collect::<Vec<_>>().join(" ");
        if rest.contains("acp-peer-fixture") || rest.contains("sleep") {
            live.push(format!("pgid={pgid} pid={pid} stat={stat} {rest}"));
        }
    }
    live
}

#[tokio::test]
async fn probe_reports_handshake_latency_and_honest_capabilities() {
    let harness = Harness::new("echo 1 4").await;
    assert_eq!(harness.driver.id(), DriverId::Acp);
    assert_eq!(
        harness.driver.transport(),
        Transport::Acp { args: Vec::new() }
    );
    assert_eq!(harness.driver.declared(), declared());
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("probe handshake");
    println!(
        "PROBE driver={:?} runtime={} handshake={:?}",
        report.driver,
        report.runtime.as_str(),
        report.handshake
    );
    assert!(
        read_pids(&harness.pid_file)
            .iter()
            .any(|(key, value)| key == "initialize_version" && *value == 1)
    );
    assert_eq!(report.driver, DriverId::Acp);
    assert_eq!(report.runtime, harness.runtime);
    let expected_support = harness
        .driver
        .support()
        .with("resume", CapabilitySupport::ProtocolUnsupported);
    assert_eq!(report.support, expected_support);
    assert_eq!(report.negotiated, expected_support.to_capabilities());
    assert!(report.negotiated.mcp_injection);
    assert!(!report.negotiated.resume);
    assert_eq!(report.negotiated, report.support.to_capabilities());
    assert!(report.handshake > Duration::ZERO);
    assert!(report.handshake < Duration::from_secs(5));
    assert_eq!(
        harness.driver.supported_profiles(),
        vec![SessionProfile::Agentic]
    );
    assert_eq!(
        harness.driver.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        report.supported_profiles,
        harness.driver.supported_profiles()
    );
    assert_eq!(
        report.pure_reasoning_support,
        harness.driver.pure_reasoning_support()
    );
}

#[tokio::test]
async fn silent_peer_handshakes_time_out_and_are_reclaimed() {
    let harness = Harness::new("silent").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("silent probe must time out");
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "probe was not bounded"
    );

    let refusal = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .err()
        .expect("silent session must time out");
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "session was not bounded"
    );
}

#[tokio::test]
async fn oversized_stdout_line_is_refused() {
    let harness = Harness::new("oversized-line").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("oversized stdout line must be refused");
    assert_eq!(refusal.code, Refusal::ProtocolError);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "oversized line refusal was not bounded before the withheld newline: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn padded_stdout_line_below_bound_succeeds() {
    let harness = Harness::new("padded-init 1000000").await;
    let started = Instant::now();
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("in-limit padded response must be accepted");
    assert_eq!(report.driver, DriverId::Acp);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "in-limit response was not parsed promptly: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn cancel_returns_timeout_when_turn_ignores_cancel() {
    let harness = Harness::new("hang-ignore-cancel").await;
    let session = Arc::new(
        harness
            .driver
            .open_session(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open ignore-cancel session"),
    );
    let sink = Arc::new(Collector::default());
    let turn_task = tokio::spawn({
        let session = session.clone();
        let sink = sink.clone();
        async move {
            let sink_ref: &dyn FrameSink = sink.as_ref();
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "ignore cancel".to_owned(),
                    },
                    sink_ref,
                )
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    let started = Instant::now();
    let refusal = session
        .cancel()
        .await
        .expect_err("ignored cancel must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        elapsed >= Duration::from_millis(4900) && elapsed < Duration::from_secs(8),
        "cancel wait elapsed {elapsed:?}"
    );
    let proof = session
        .reclaim(reclaim_request(
            ReclaimReason::Timeout,
            AbortObservation::Requested,
        ))
        .await
        .expect("reclaim proof");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
    let joined = tokio::time::timeout(Duration::from_secs(3), turn_task)
        .await
        .expect("turn task ends after reclaim")
        .expect("turn task join");
    assert!(joined.is_err(), "reclaimed turn returns a refusal");
}

#[tokio::test]
async fn echo_turn_streams_frames_in_order_and_ends() {
    let harness = Harness::new("echo 4 6").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    assert!(session.id().as_str().starts_with("ses_"));
    let sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &sink,
        )
        .await
        .expect("echo turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(outcome.usage.is_none());
    let frames = sink.take();
    let deltas = frames
        .into_iter()
        .map(|frame| match frame {
            TurnFrame::Text { delta } => delta,
            other => panic!("unexpected frame {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(deltas, vec!["f0:xxx", "f1:xxx", "f2:xxx", "f3:xxx"]);
    session.close().await.expect("close");
}

#[tokio::test]
async fn v1_stream_preserves_message_and_thought_notification_order() {
    let harness = Harness::new("stream").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open stream session");
    let sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "stream".to_owned(),
            },
            &sink,
        )
        .await
        .expect("stream turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = sink.take();
    assert!(matches!(
        frames.as_slice(),
        [
            TurnFrame::Text { delta: first },
            TurnFrame::Thought { delta: thought },
            TurnFrame::Text { delta: second },
        ] if first == "first" && thought == "thought" && second == "second"
    ));
    session.close().await.expect("close");
}

#[tokio::test]
async fn attest_refuses_unsupported_and_unknown_runtime_is_deterministic() {
    let harness = Harness::new("echo 1 4").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    assert_eq!(
        session.capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: true,
            ..Capabilities::default()
        }
    );
    let refusal = session.attest().await.expect_err("attest must refuse");
    assert_eq!(refusal.code, Refusal::Unsupported);
    let unknown = harness
        .driver
        .probe(
            &harness.runtime,
            &RuntimeRegistry::new(),
            SessionProfile::Agentic,
        )
        .await
        .expect_err("unknown runtime");
    assert_eq!(unknown.code, Refusal::UnknownRuntime);
    session.close().await.expect("close");
}

#[tokio::test]
async fn permission_mode_decides_turn_by_option_kind() {
    let harness = Harness::new("permission").await;
    let session = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::AllowAll),
        )
        .await
        .expect("open allowing session");
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "needs permission".to_owned(),
            },
            &Collector::default(),
        )
        .await
        .expect("allowed turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let _ = session
        .reclaim(reclaim_request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await;

    let denying = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open denying session");
    let outcome = denying
        .turn(
            TurnRequest::Agentic {
                prompt: "needs permission".to_owned(),
            },
            &Collector::default(),
        )
        .await
        .expect("denied turn");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let proof = denying
        .reclaim(reclaim_request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await
        .expect("reclaim proof");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
}

#[tokio::test]
async fn deadline_then_cancel_settles_cancelled() {
    let harness = Harness::new("hang").await;
    let session = Arc::new(
        harness
            .driver
            .open_session(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open hanging session"),
    );
    let sink = Arc::new(Collector::default());
    let mut turn_task = tokio::spawn({
        let session = session.clone();
        let sink = sink.clone();
        async move {
            let sink_ref: &dyn FrameSink = sink.as_ref();
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hang".to_owned(),
                    },
                    sink_ref,
                )
                .await
        }
    });
    let deadline = tokio::time::timeout(Duration::from_millis(150), &mut turn_task).await;
    assert!(
        deadline.is_err(),
        "hang fixture must not settle before cancel"
    );
    session.cancel().await.expect("cancel settles");
    let joined = tokio::time::timeout(Duration::from_secs(3), turn_task)
        .await
        .expect("turn settles after cancel")
        .expect("turn task join");
    let outcome = joined.expect("turn outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let proof = session
        .reclaim(reclaim_request(
            ReclaimReason::Cancelled,
            AbortObservation::Observed,
        ))
        .await
        .expect("reclaim proof");
    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    assert_eq!(proof.abort, AbortObservation::Observed);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
}

#[tokio::test]
async fn hang_ignore_cancel_is_ended_by_reclaim_ladder() {
    let harness = Harness::new("hang-ignore-cancel").await;
    let session = Arc::new(
        harness
            .driver
            .open_session(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open ignore-cancel session"),
    );
    let sink = Arc::new(Collector::default());
    let turn_task = tokio::spawn({
        let session = session.clone();
        let sink = sink.clone();
        async move {
            let sink_ref: &dyn FrameSink = sink.as_ref();
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "ignore cancel".to_owned(),
                    },
                    sink_ref,
                )
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    let cancel = tokio::time::timeout(Duration::from_millis(80), session.cancel()).await;
    assert!(
        cancel.is_err(),
        "ignore-cancel fixture must not settle protocol cancel"
    );
    let proof = session
        .reclaim(reclaim_request(
            ReclaimReason::Timeout,
            AbortObservation::Requested,
        ))
        .await
        .expect("reclaim proof");
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_eq!(proof.reason, ReclaimReason::Timeout);
    assert_eq!(proof.abort, AbortObservation::Requested);
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    let joined = tokio::time::timeout(Duration::from_secs(3), turn_task)
        .await
        .expect("turn task ends after reclaim")
        .expect("turn task join");
    assert!(joined.is_err(), "reclaimed turn returns a refusal");
}

#[tokio::test]
async fn ignore_term_escalates_to_sigkill() {
    let harness = Harness::new("ignore-term").await;
    let session = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open ignore-term session");
    let proof = session
        .reclaim(reclaim_request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await
        .expect("reclaim proof");
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
}

#[tokio::test]
async fn close_after_handshake_deadline_keeps_independent_budget_and_cached_proof() {
    let harness = Harness::new("ignore-term").await;
    let session = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    tokio::time::sleep(Duration::from_secs(11)).await;
    let first = session
        .close()
        .await
        .expect("ordinary close after handshake deadline");
    assert_eq!(first.class(), ReclaimClass::Reclaimed);
    let second = session
        .close()
        .await
        .expect("repeat close after handshake deadline");
    assert_eq!(second, first, "repeat close must return the cached proof");
}

#[tokio::test]
async fn repeated_close_returns_the_first_reclaim_proof() {
    let harness = Harness::new("ignore-term").await;
    let session = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open ignore-term session");
    let first = session.close().await.expect("first close");
    let second = session.close().await.expect("second close");
    assert_eq!(
        second, first,
        "repeat close fabricated or replaced survivor evidence"
    );
    let reclaimed = session
        .reclaim(reclaim_request(
            ReclaimReason::Timeout,
            AbortObservation::Requested,
        ))
        .await
        .expect("repeated reclaim");
    assert_eq!(reclaimed, first, "repeat reclaim replaced the first proof");
}

#[tokio::test]
async fn child_survivor_is_reclaimed_with_its_tree() {
    let harness = Harness::new("child 30").await;
    let session = harness
        .driver
        .open_session(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open child session");
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "spawn child".to_owned(),
            },
            &Collector::default(),
        )
        .await
        .expect("child turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let pids = read_pids(&harness.pid_file);
    let leader = pids
        .iter()
        .find(|(key, _)| key == "leader")
        .map(|(_, pid)| *pid)
        .expect("leader pid");
    let child = pids
        .iter()
        .find(|(key, _)| key == "child")
        .map(|(_, pid)| *pid)
        .expect("child pid");
    assert_ne!(leader, child);
    assert!(pid_is_live(child), "child must be alive before reclaim");
    let proof = session
        .reclaim(reclaim_request(
            ReclaimReason::Cancelled,
            AbortObservation::Observed,
        ))
        .await
        .expect("reclaim proof");
    assert_eq!(proof.pgid, Some(leader));
    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    assert!(matches!(
        proof.leader_exit,
        LeaderExit::Exited | LeaderExit::Gone
    ));
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert!(
        !pid_is_live(child),
        "child must be reclaimed with the leader"
    );
    let mut pgids = HashSet::new();
    pgids.insert(leader);
    let live = live_fixture_members(&pgids);
    assert!(live.is_empty(), "live members remained: {live:?}");
}

#[tokio::test]
async fn unknown_fixture_plan_maps_to_probe_failed() {
    let harness = Harness::new("no-such-plan").await;
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("bad fixture must fail the handshake");
    assert_eq!(refusal.code, Refusal::ProbeFailed);
}

#[tokio::test]
async fn hundred_cycles_leave_no_live_member_of_any_pgid() {
    let harness = Harness::new("echo 1 4").await;
    let mut pgids = HashSet::new();
    for cycle in 0..100usize {
        match cycle % 5 {
            0 | 1 => {
                harness.set_plan("echo 1 4");
                let session = harness
                    .driver
                    .open_session(
                        &harness.runtime,
                        &harness.registry,
                        harness.options(PermissionMode::DenyAll),
                    )
                    .await
                    .expect("open echo cycle");
                let outcome = session
                    .turn(
                        TurnRequest::Agentic {
                            prompt: "cycle".to_owned(),
                        },
                        &Collector::default(),
                    )
                    .await
                    .expect("echo cycle turn");
                assert_eq!(outcome.stop, StopReason::EndTurn);
                let proof = session
                    .reclaim(reclaim_request(
                        ReclaimReason::Shutdown,
                        AbortObservation::NotRequested,
                    ))
                    .await
                    .expect("reclaim proof");
                assert_eq!(
                    proof.cleanup,
                    Cleanup::Done {
                        escalated_to_kill: false
                    }
                );
                pgids.extend(proof.pgid);
            }
            2 => {
                harness.set_plan("hang");
                let session = Arc::new(
                    harness
                        .driver
                        .open_session(
                            &harness.runtime,
                            &harness.registry,
                            harness.options(PermissionMode::DenyAll),
                        )
                        .await
                        .expect("open cancel cycle"),
                );
                let sink = Arc::new(Collector::default());
                let task = tokio::spawn({
                    let session = session.clone();
                    let sink = sink.clone();
                    async move {
                        let sink_ref: &dyn FrameSink = sink.as_ref();
                        session
                            .turn(
                                TurnRequest::Agentic {
                                    prompt: "cancel".to_owned(),
                                },
                                sink_ref,
                            )
                            .await
                    }
                });
                tokio::time::sleep(Duration::from_millis(30)).await;
                session.cancel().await.expect("cancel settles");
                let outcome = tokio::time::timeout(Duration::from_secs(3), task)
                    .await
                    .expect("cancel cycle settles")
                    .expect("join")
                    .expect("turn");
                assert_eq!(outcome.stop, StopReason::Cancelled);
                let proof = session
                    .reclaim(reclaim_request(
                        ReclaimReason::Cancelled,
                        AbortObservation::Observed,
                    ))
                    .await
                    .expect("reclaim proof");
                assert_eq!(
                    proof.cleanup,
                    Cleanup::Done {
                        escalated_to_kill: false
                    }
                );
                pgids.extend(proof.pgid);
            }
            _ => {
                harness.set_plan("hang-ignore-cancel");
                let session = Arc::new(
                    harness
                        .driver
                        .open_session(
                            &harness.runtime,
                            &harness.registry,
                            harness.options(PermissionMode::DenyAll),
                        )
                        .await
                        .expect("open kill cycle"),
                );
                let sink = Arc::new(Collector::default());
                let task = tokio::spawn({
                    let session = session.clone();
                    let sink = sink.clone();
                    async move {
                        let sink_ref: &dyn FrameSink = sink.as_ref();
                        session
                            .turn(
                                TurnRequest::Agentic {
                                    prompt: "kill".to_owned(),
                                },
                                sink_ref,
                            )
                            .await
                    }
                });
                tokio::time::sleep(Duration::from_millis(20)).await;
                let _ = tokio::time::timeout(Duration::from_millis(20), session.cancel()).await;
                let proof = session
                    .reclaim(reclaim_request(
                        ReclaimReason::Timeout,
                        AbortObservation::Requested,
                    ))
                    .await
                    .expect("reclaim proof");
                assert_eq!(
                    proof.cleanup,
                    Cleanup::Done {
                        escalated_to_kill: false
                    }
                );
                pgids.extend(proof.pgid);
                let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
            }
        }
    }
    let live = live_fixture_members(&pgids);
    assert!(live.is_empty(), "live members remained: {live:?}");
}

#[tokio::test]
async fn slow_turn_45s_succeeds_under_120s_and_shorter_timeout_reclaims() {
    let harness = Harness::new("slow 45").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            SessionOptions {
                permission_mode: PermissionMode::DenyAll,
                timeout: Some(Duration::from_secs(120)),
                ..harness.options(PermissionMode::DenyAll)
            },
        )
        .await
        .expect("open slow ACP session");
    let sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "slow".to_owned(),
            },
            &sink,
        )
        .await
        .expect("45s ACP turn must succeed under 120s timeout");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close slow session");

    harness.set_plan("slow 45");
    let session = Arc::new(
        harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                SessionOptions {
                    permission_mode: PermissionMode::DenyAll,
                    timeout: Some(Duration::from_millis(200)),
                    ..harness.options(PermissionMode::DenyAll)
                },
            )
            .await
            .expect("open short ACP session"),
    );
    let sink = Arc::new(Collector::default());
    let turn_session = Arc::clone(&session);
    let turn_sink = Arc::clone(&sink);
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "slow".to_owned(),
                },
                turn_sink.as_ref(),
            )
            .await
    });
    let error = turn
        .await
        .expect("join turn")
        .expect_err("short ACP timeout must fire");
    assert_eq!(error.code, Refusal::Timeout);
    let proof = session.close().await.expect("close after timeout");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
    assert!(matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly));
}

#[tokio::test]
async fn structured_shot_turn_is_unsupported() {
    let harness = Harness::new("echo 1 4").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open echo session");
    let sink = Collector::default();
    let error = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask {
                prompt: "task".to_owned(),
                output_schema: serde_json::json!({"type": "object"}),
            }),
            &sink,
        )
        .await
        .expect_err("one-shot is unsupported on ACP");
    assert_eq!(error.code, Refusal::Unsupported);
    session.close().await.expect("close");
}

#[tokio::test]
async fn probe_advertisement_drives_support_levels() {
    let harness = Harness::new("caps load-session http").await;
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("probe advertised peer");
    assert_eq!(report.support.resume, CapabilitySupport::Supported);
    assert_eq!(report.support.mcp_injection, CapabilitySupport::Supported);
    assert_eq!(report.support, harness.driver.support());
    assert_eq!(report.supported_profiles, vec![SessionProfile::Agentic]);
    assert_eq!(
        report.pure_reasoning_support,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert!(report.negotiated.resume);
    assert!(report.negotiated.mcp_injection);
    assert_eq!(report.negotiated, report.support.to_capabilities());

    harness.set_plan("caps");
    let bare = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("probe bare peer");
    assert_eq!(bare.support.resume, CapabilitySupport::ProtocolUnsupported);
    assert_eq!(bare.support.mcp_injection, CapabilitySupport::Supported);
    assert_eq!(bare.supported_profiles, report.supported_profiles);
    assert_eq!(bare.pure_reasoning_support, report.pure_reasoning_support);
    assert!(!bare.negotiated.resume);
    assert!(bare.negotiated.mcp_injection);

    harness.set_plan("caps load-session http sse");
    let full = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("probe full peer");
    assert_eq!(full.support, harness.driver.support());
    assert_eq!(full.supported_profiles, report.supported_profiles);
    assert_eq!(full.pure_reasoning_support, report.pure_reasoning_support);
    assert!(full.negotiated.resume);
    assert!(full.negotiated.mcp_injection);
}

#[tokio::test]
async fn advertised_load_session_grants_resume_and_mcp_capabilities() {
    let harness = Harness::new("load-session").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open load-session session");
    let capabilities = session.capabilities();
    assert!(capabilities.streaming);
    assert!(capabilities.cancel);
    assert!(capabilities.permission_policy);
    assert!(capabilities.mcp_injection);
    assert!(capabilities.resume);
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/new");
    assert_eq!(requests[0]["params"]["mcpServers"], serde_json::json!([]));
    session.close().await.expect("close");
}

#[tokio::test]
async fn open_session_sends_new_session_with_mcp_servers_and_stdio_env() {
    let harness = Harness::new("caps load-session http sse").await;
    let _env = HostEnv::set(&[("MCP_EXTRA_VALUE", "wire-value")]);
    let _absent = HostEnv::remove(&["MCP_ABSENT_VALUE"]);
    let options = harness
        .options(PermissionMode::DenyAll)
        .with_mcp_servers(vec![
            McpServer {
                name: "local-tools".to_owned(),
                transport: McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: vec!["--stdio".to_owned(), "serve".to_owned()],
                    env_keys: vec!["MCP_EXTRA_VALUE".to_owned(), "MCP_ABSENT_VALUE".to_owned()],
                },
            },
            McpServer {
                name: "remote-http".to_owned(),
                transport: McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                },
            },
            McpServer {
                name: "remote-sse".to_owned(),
                transport: McpTransport::Sse {
                    url: "https://fixture.invalid/sse".to_owned(),
                },
            },
        ]);
    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, options)
        .await
        .expect("open session with MCP servers");
    let capabilities = session.capabilities();
    assert!(capabilities.mcp_injection);
    assert!(capabilities.resume);
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/new");
    let params = &requests[0]["params"];
    assert_eq!(
        params["cwd"],
        harness.cwd.to_str().expect("harness cwd UTF-8")
    );
    let servers = params["mcpServers"]
        .as_array()
        .expect("mcpServers must be an array");
    assert_eq!(servers.len(), 3);
    assert_eq!(servers[0]["name"], "local-tools");
    assert!(servers[0].get("type").is_none());
    assert_eq!(servers[0]["command"], "fixture-mcp");
    assert_eq!(servers[0]["args"], serde_json::json!(["--stdio", "serve"]));
    assert_eq!(
        servers[0]["env"],
        serde_json::json!([{"name": "MCP_EXTRA_VALUE", "value": "wire-value"}])
    );
    assert_eq!(servers[1]["name"], "remote-http");
    assert_eq!(servers[1]["type"], "http");
    assert_eq!(servers[1]["url"], "https://fixture.invalid/mcp");
    assert_eq!(servers[2]["name"], "remote-sse");
    assert_eq!(servers[2]["type"], "sse");
    assert_eq!(servers[2]["url"], "https://fixture.invalid/sse");
    session.close().await.expect("close");
}

#[tokio::test]
async fn resume_sends_session_load_with_token_cwd_and_mcp_servers() {
    let harness = Harness::new("caps load-session http").await;
    let options = harness
        .options(PermissionMode::DenyAll)
        .with_resume(Some("prior-session-token".to_owned()))
        .with_mcp_servers(vec![
            McpServer {
                name: "local-tools".to_owned(),
                transport: McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: vec!["--stdio".to_owned()],
                    env_keys: Vec::new(),
                },
            },
            McpServer {
                name: "remote-http".to_owned(),
                transport: McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                },
            },
        ]);
    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, options)
        .await
        .expect("resume session");
    let capabilities = session.capabilities();
    assert!(capabilities.resume);
    assert!(capabilities.mcp_injection);
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/load");
    let params = &requests[0]["params"];
    assert_eq!(params["sessionId"], "prior-session-token");
    assert_eq!(
        params["cwd"],
        harness.cwd.to_str().expect("harness cwd UTF-8")
    );
    let servers = params["mcpServers"]
        .as_array()
        .expect("mcpServers must be an array");
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["name"], "local-tools");
    assert_eq!(servers[0]["command"], "fixture-mcp");
    assert_eq!(servers[1]["name"], "remote-http");
    assert_eq!(servers[1]["type"], "http");

    let sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "resume-turn".to_owned(),
            },
            &sink,
        )
        .await
        .expect("resumed turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = sink.take();
    assert_eq!(frames.len(), 1);
    assert!(matches!(&frames[0], TurnFrame::Text { delta } if delta == "f0:xxxxx"));
    session.close().await.expect("close");
}

#[tokio::test]
async fn resume_is_refused_before_session_request_without_load_session_advertisement() {
    let harness = Harness::new("caps").await;
    for plan in ["caps", "caps http sse"] {
        harness.set_plan(plan);
        let error = harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness
                    .options(PermissionMode::DenyAll)
                    .with_resume(Some("prior-session-token".to_owned())),
            )
            .await
            .err()
            .expect("resume requires the load_session advertisement");
        assert_eq!(error.code, Refusal::Unsupported, "{plan}: {error}");
        assert!(
            !error.message.contains("prior-session-token"),
            "{plan} leaked the token: {}",
            error.message
        );
        assert!(harness.read_requests().is_empty(), "{plan}");
    }
}

#[tokio::test]
async fn mcp_transport_is_refused_before_session_request_when_unadvertised() {
    let harness = Harness::new("caps http load-session").await;
    let sse = McpServer {
        name: "remote-sse".to_owned(),
        transport: McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
        },
    };
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_mcp_servers(vec![sse.clone()]),
        )
        .await
        .err()
        .expect("SSE must be refused when unadvertised");
    assert_eq!(error.code, Refusal::Unsupported, "{error}");
    assert!(harness.read_requests().is_empty());

    harness.set_plan("caps load-session");
    for (label, transport) in [
        (
            "http",
            McpTransport::Http {
                url: "https://fixture.invalid/mcp".to_owned(),
            },
        ),
        ("sse", sse.transport.clone()),
    ] {
        let error = harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness
                    .options(PermissionMode::DenyAll)
                    .with_mcp_servers(vec![McpServer {
                        name: "remote".to_owned(),
                        transport,
                    }]),
            )
            .await
            .err()
            .expect("unadvertised remote transport must be refused");
        assert_eq!(error.code, Refusal::Unsupported, "{label}: {error}");
        assert!(harness.read_requests().is_empty(), "{label}");
    }

    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_mcp_servers(vec![McpServer {
                    name: "local-tools".to_owned(),
                    transport: McpTransport::Stdio {
                        command: "fixture-mcp".to_owned(),
                        args: Vec::new(),
                        env_keys: Vec::new(),
                    },
                }]),
        )
        .await
        .expect("stdio MCP transport is always supported");
    assert!(session.capabilities().mcp_injection);
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/new");
    assert_eq!(
        requests[0]["params"]["mcpServers"][0]["name"],
        "local-tools"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn rejected_session_load_maps_to_capability_unproven() {
    let harness = Harness::new("caps load-session reject-load").await;
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_resume(Some("prior-session-token".to_owned())),
        )
        .await
        .err()
        .expect("peer rejection must refuse resume");
    assert_eq!(error.code, Refusal::CapabilityUnproven, "{error}");
    assert_error_chain_redacted(&error, &["prior-session-token"]);
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/load");
    assert_eq!(requests[0]["params"]["sessionId"], "prior-session-token");
}

#[tokio::test]
async fn session_new_peer_error_chain_redacts_request_values() {
    let harness = Harness::new("caps reject-new").await;
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_mcp_servers(vec![McpServer {
                    name: "probe".to_owned(),
                    transport: McpTransport::Stdio {
                        command: "fixture-mcp".to_owned(),
                        args: vec!["mcp-arg-sentinel".to_owned()],
                        env_keys: Vec::new(),
                    },
                }]),
        )
        .await
        .map(|_| ())
        .expect_err("peer session/new error must refuse");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.message, "ACP peer returned an error");
    assert_error_chain_redacted(&error, &["mcp-arg-sentinel", "fixture rejects session/new"]);
}

#[tokio::test]
async fn hub_admission_and_driver_refuse_invalid_or_unsupported_before_session_request() {
    let harness = Harness::new("caps").await;
    let fixture = harness
        ._root
        .path()
        .join("home")
        .join("bin")
        .join("acp-peer-fixture");
    let bindings = vec![ProfileBinding {
        id: "acp".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: Transport::Acp { args: Vec::new() },
    }];
    let verified = VerifiedRuntime::verify("acp-fixture".to_owned(), bindings, None, &fixture)
        .expect("verify fixture")
        .with_launch(None, fixture_env_keys());
    let hub = AgentsHub::new().with_cwd(&harness.cwd);
    let handle = hub.registry().issue(verified);

    for (label, options) in [
        (
            "invalid resume",
            SessionOptions::new(&harness.cwd).with_resume(Some("bad token".to_owned())),
        ),
        (
            "invalid mcp name",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer {
                name: "Bad".to_owned(),
                transport: McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                },
            }]),
        ),
        (
            "credential mcp env key",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer {
                name: "bad-env-key".to_owned(),
                transport: McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: Vec::new(),
                    env_keys: vec!["AWS_ACCESS_KEY_ID".to_owned()],
                },
            }]),
        ),
    ] {
        let error = hub
            .open_session(&handle, options)
            .await
            .err()
            .expect("invalid options must be refused");
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error}");
        assert!(harness.read_requests().is_empty(), "{label}");
    }

    let resume = hub
        .open_session(
            &handle,
            SessionOptions::new(&harness.cwd).with_resume(Some("prior-session-token".to_owned())),
        )
        .await
        .err()
        .expect("unadvertised load_session must be refused");
    assert_eq!(resume.code, Refusal::Unsupported, "{resume}");
    let http = hub
        .open_session(
            &handle,
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer {
                name: "remote-http".to_owned(),
                transport: McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                },
            }]),
        )
        .await
        .err()
        .expect("unadvertised HTTP transport must be refused");
    assert_eq!(http.code, Refusal::Unsupported, "{http}");
    assert!(harness.read_requests().is_empty());
}

#[tokio::test]
async fn direct_open_validates_resume_and_mcp_before_spawn() {
    let harness = Harness::new("caps").await;
    let cases = [
        (
            "resume space",
            SessionOptions::new(&harness.cwd).with_resume(Some("bad token".to_owned())),
        ),
        (
            "mcp name",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer {
                name: "Bad".to_owned(),
                transport: McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                },
            }]),
        ),
        (
            "credential env key",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer {
                name: "bad-env-key".to_owned(),
                transport: McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: Vec::new(),
                    env_keys: vec!["AWS_ACCESS_KEY_ID".to_owned()],
                },
            }]),
        ),
        (
            "mcp url userinfo",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer {
                name: "remote".to_owned(),
                transport: McpTransport::Http {
                    url: "https://user:secret@fixture.invalid/mcp".to_owned(),
                },
            }]),
        ),
        (
            "pure reasoning mcp",
            SessionOptions::new(&harness.cwd)
                .with_profile(agents_hub::SessionProfile::PureReasoning)
                .with_mcp_servers(vec![McpServer {
                    name: "local".to_owned(),
                    transport: McpTransport::Stdio {
                        command: "fixture-mcp".to_owned(),
                        args: Vec::new(),
                        env_keys: Vec::new(),
                    },
                }]),
        ),
        (
            "one shot resume",
            SessionOptions::new(&harness.cwd)
                .with_profile(agents_hub::SessionProfile::StructuredShot)
                .with_resume(Some("valid-resume-token".to_owned())),
        ),
    ];
    for (label, options) in cases {
        let error = harness
            .driver
            .open_session(&harness.runtime, &harness.registry, options)
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(!error.message.contains("bad token"), "{label}");
        assert!(!error.message.contains("AWS_ACCESS_KEY_ID"), "{label}");
        assert!(!error.message.contains("secret@"), "{label}");
        assert!(harness.read_requests().is_empty(), "{label} spawned");
        assert!(!harness.pid_file.exists(), "{label} spawned");
    }
}

#[tokio::test]
async fn spawn_env_exposes_safe_allowlist_and_hides_unrelated_keys() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let env_out = root.path().join("child-env.txt");
    let fixture_path = PathBuf::from(env!("CARGO_BIN_EXE_acp-peer-fixture"));
    let wrapper = root.path().join("env-wrapper");
    fs::write(&wrapper, "#!/bin/sh\n/usr/bin/env > \"$1\"\nexec \"$2\"\n").expect("wrapper script");
    set_mode(&wrapper, 0o755);
    let mut vars = SECRET_ENV.to_vec();
    vars.extend([
        ("FIXTURE_PLAN", "echo 1 1"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        (
            "HTTP_PROXY",
            "//proxy.example:8080/?next=https://target.example",
        ),
        ("http_proxy", "http://127.0.0.1:9"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("https_proxy", "http://127.0.0.1:9"),
        ("ALL_PROXY", "http://127.0.0.1:9"),
        ("all_proxy", "http://127.0.0.1:9"),
        ("NO_PROXY", "http://127.0.0.1:9"),
        ("no_proxy", "http://127.0.0.1:9"),
        ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
    ]);
    let _host_env = HostEnv::set(&vars);
    let registry = RuntimeRegistry::new();
    let bindings = vec![ProfileBinding {
        id: "acp".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: Transport::Acp {
            args: vec![
                env_out.to_string_lossy().into_owned(),
                fixture_path.to_string_lossy().into_owned(),
            ],
        },
    }];
    let verified =
        agents_hub::VerifiedRuntime::verify("env-check".to_owned(), bindings, None, &wrapper)
            .expect("verify env wrapper")
            .with_launch(None, vec!["FIXTURE_PLAN".to_owned()]);
    let runtime = registry.issue(verified);
    AcpDriver::new()
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe through env wrapper");
    let env_text = fs::read_to_string(&env_out).expect("child environment");
    let child: std::collections::HashMap<&str, &str> = env_text
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    for key in [
        "PATH",
        "TMPDIR",
        "TMP",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "HOME",
        "USER",
        "SHELL",
        "TERM",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "OMP_AGENT_DIR",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "DSH_HOME",
        "PI_CODING_AGENT_DIR",
    ] {
        if let Ok(expected) = std::env::var(key) {
            assert_eq!(
                child.get(key).copied(),
                Some(expected.as_str()),
                "allowed env {key} was not forwarded"
            );
        }
    }
    assert_eq!(child.get("FIXTURE_PLAN").copied(), Some("echo 1 1"));
    for (name, value) in SECRET_ENV {
        assert!(
            !child.contains_key(name),
            "secret env variable was forwarded: {name}"
        );
        assert!(
            !env_text.contains(value),
            "secret env value leaked to child: {name}"
        );
    }
    assert_eq!(
        child.get("XDG_CONFIG_HOME").copied(),
        Some("/tmp/agents-hub-xdg")
    );
    assert_eq!(
        child.get("HTTP_PROXY").copied(),
        Some("//proxy.example:8080/?next=https://target.example")
    );
    assert_eq!(
        child.get("HTTPS_PROXY").copied(),
        Some("http://127.0.0.1:9")
    );
    assert_eq!(
        child.get("SSL_CERT_FILE").copied(),
        Some("/tmp/agents-hub-cert.pem")
    );
}

#[tokio::test]
async fn credential_shaped_env_key_is_refused_at_spawn_boundary() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let env_out = root.path().join("child-env.txt");
    let fixture_path = PathBuf::from(env!("CARGO_BIN_EXE_acp-peer-fixture"));
    let wrapper = root.path().join("env-wrapper");
    fs::write(&wrapper, "#!/bin/sh\n/usr/bin/env > \"$1\"\nexec \"$2\"\n").expect("wrapper script");
    set_mode(&wrapper, 0o755);
    let _host_env = HostEnv::set(&[
        ("OPENAI_API_KEY", "sentinel-openai-key"),
        ("GITHUB_PAT", "sentinel-github-pat"),
        ("AGENTS_HUB_GITHUB_PAT", "sentinel-agents-hub-github-pat"),
        ("FIXTURE_GITHUB_PAT", "sentinel-fixture-github-pat"),
        (
            "HTTPS_PROXY",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        ("CUSTOM_MODE", "sentinel-custom-mode"),
    ]);
    let registry = RuntimeRegistry::new();
    let transport = Transport::Acp {
        args: vec![
            env_out.to_string_lossy().into_owned(),
            fixture_path.to_string_lossy().into_owned(),
        ],
    };
    for key in [
        "OPENAI_API_KEY",
        "GITHUB_PAT",
        "AGENTS_HUB_GITHUB_PAT",
        "FIXTURE_GITHUB_PAT",
        "HTTPS_PROXY",
        "CUSTOM_MODE",
    ] {
        let bindings = vec![ProfileBinding {
            id: "acp".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: transport.clone(),
        }];
        let verified = agents_hub::VerifiedRuntime::verify(
            "credential-env".to_owned(),
            bindings,
            None,
            &wrapper,
        )
        .expect("verify env wrapper")
        .with_launch(None, vec![key.to_owned()]);
        let runtime = registry.issue(verified);
        let refusal = AcpDriver::new()
            .probe(&runtime, &registry, SessionProfile::Agentic)
            .await
            .expect_err("disallowed env key must be refused");
        assert_eq!(refusal.code, Refusal::InvalidInput, "key {key}");
    }
    assert!(
        !env_out.exists(),
        "refused spawn must not execute the wrapper"
    );
}

#[tokio::test]
async fn authenticated_proxy_values_are_refused_for_acp_spawn() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let env_out = root.path().join("child-env.txt");
    let fixture_path = PathBuf::from(env!("CARGO_BIN_EXE_acp-peer-fixture"));
    let wrapper = root.path().join("env-wrapper");
    fs::write(&wrapper, "#!/bin/sh\n/usr/bin/env > \"$1\"\nexec \"$2\"\n").expect("wrapper script");
    set_mode(&wrapper, 0o755);
    let unsafe_proxies = [
        (
            "HTTP_PROXY",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "http_proxy",
            "//user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "HTTPS_PROXY",
            "//user:sentinel-proxy-pass@proxy.example:8080/?next=https://target.example",
        ),
        (
            "https_proxy",
            "//user:sentinel-proxy-pass@proxy.example:8080",
        ),
        ("ALL_PROXY", "//user:sentinel-proxy-pass@proxy.example:8080"),
        (
            "all_proxy",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        (
            "NO_PROXY",
            "http://user:sentinel-proxy-pass@proxy.example:8080",
        ),
        ("no_proxy", "//user:sentinel-proxy-pass@proxy.example:8080"),
        ("FIXTURE_PLAN", "echo 1 1"),
    ];
    let _host_env = HostEnv::set(&unsafe_proxies);
    let registry = RuntimeRegistry::new();
    let bindings = vec![ProfileBinding {
        id: "acp".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: Transport::Acp {
            args: vec![
                env_out.to_string_lossy().into_owned(),
                fixture_path.to_string_lossy().into_owned(),
            ],
        },
    }];
    let verified =
        agents_hub::VerifiedRuntime::verify("proxy-env".to_owned(), bindings, None, &wrapper)
            .expect("verify env wrapper")
            .with_launch(None, vec!["FIXTURE_PLAN".to_owned()]);
    let runtime = registry.issue(verified);
    AcpDriver::new()
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe through env wrapper");
    let env_text = fs::read_to_string(&env_out).expect("child environment");
    let child: std::collections::HashMap<&str, &str> = env_text
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    for (name, _) in &unsafe_proxies[..8] {
        assert!(
            !child.contains_key(name),
            "authenticated proxy variable leaked: {name}"
        );
    }
    assert!(
        !env_text.contains("sentinel-proxy-pass"),
        "authenticated proxy value leaked"
    );
    assert_eq!(child.get("FIXTURE_PLAN").copied(), Some("echo 1 1"));
}

#[tokio::test]
async fn register_acp_fixture_round_trip_leaves_no_orphans() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let cwd = root.path().join("work");
    fs::create_dir_all(&cwd).expect("work dir");
    let home = root.path().join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let target = bin.join("acp-peer-fixture");
    fs::copy(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target).expect("copy fixture");
    set_mode(&target, 0o755);
    write_rc(&home);
    let probe_env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: std::collections::HashMap::new(),
    };
    let hub = AgentsHub::new().with_cwd(&cwd);
    let spec = AcpAgentSpec {
        id: "custom-acp-fixture".to_owned(),
        program: "acp-peer-fixture".to_owned(),
        argv: Vec::new(),
        client_info: Some(ClientInfo {
            name: "fixture-client".to_owned(),
            version: "1.2.3".to_owned(),
        }),
        env_keys: Vec::new(),
    };
    let handle = hub
        .register_acp_agent(spec.clone(), &probe_env)
        .await
        .expect("register fixture");
    assert!(handle.as_str().starts_with("rt_"));
    assert_eq!(handle.as_str().len(), 35);
    let repeated = hub
        .register_acp_agent(spec, &probe_env)
        .await
        .expect("idempotent registration");
    assert_eq!(repeated, handle);
    let capabilities = hub
        .capabilities_for(&handle, SessionProfile::Agentic)
        .expect("capabilities");
    assert!(capabilities.streaming);
    assert!(capabilities.cancel);
    assert!(capabilities.permission_policy);
    let report = hub
        .probe_for(&handle, SessionProfile::Agentic)
        .await
        .expect("probe fixture");
    assert_eq!(report.runtime, handle);
    assert_eq!(report.driver, DriverId::Acp);
    let session = hub
        .open_session(&handle, SessionOptions::new(&cwd))
        .await
        .expect("open fixture session");
    let sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "round-trip".to_owned(),
            },
            &sink,
        )
        .await
        .expect("round-trip turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = sink.take();
    assert_eq!(frames.len(), 3, "default fixture plan emits three frames");
    assert!(matches!(&frames[0], TurnFrame::Text { delta } if delta == "f0:xxxxx"));
    session.cancel().await.expect("cancel idle session");
    let proof = session.close().await.expect("close and reclaim");
    assert!(matches!(
        proof.class(),
        ReclaimClass::Reclaimed | ReclaimClass::Cancelled
    ));
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
    let mut pgids = HashSet::new();
    if let Some(pgid) = proof.pgid {
        pgids.insert(pgid);
    }
    let live = live_fixture_members(&pgids);
    assert!(live.is_empty(), "live members remained: {live:?}");
}

#[tokio::test]
async fn register_acp_fixture_delivers_client_info_to_the_handshake() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let fixture = root.path().join("acp-peer-fixture");
    fs::copy(env!("CARGO_BIN_EXE_acp-peer-fixture"), &fixture).expect("copy fixture");
    set_mode(&fixture, 0o755);
    let pid_file = root.path().join("fixture-pids.txt");
    // SAFETY: every test holds FIXTURE_LOCK while the fixture variables are read.
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "echo 1 4");
        std::env::set_var("FIXTURE_PID_FILE", &pid_file);
    }
    let bindings = vec![ProfileBinding {
        id: "acp".to_owned(),
        profiles: vec![SessionProfile::Agentic],
        transport: Transport::Acp { args: Vec::new() },
    }];
    let verified = VerifiedRuntime::verify("acp-client-info".to_owned(), bindings, None, &fixture)
        .expect("verify fixture")
        .with_launch(
            Some(ClientInfo {
                name: "fixture-client".to_owned(),
                version: "2.5.1".to_owned(),
            }),
            fixture_env_keys(),
        );
    let hub = AgentsHub::new().with_cwd(root.path());
    let handle = hub.registry().issue(verified);
    let result = hub.probe_for(&handle, SessionProfile::Agentic).await;
    // SAFETY: the fixture lock serializes env mutation across this test binary.
    unsafe {
        std::env::remove_var("FIXTURE_PLAN");
        std::env::remove_var("FIXTURE_PID_FILE");
    }
    result.expect("probe with client info");
    let pids = fs::read_to_string(&pid_file).expect("pid file");
    assert!(
        pids.lines()
            .any(|line| line == "client_info=fixture-client@2.5.1"),
        "client_info missing from pid file:\n{pids}"
    );
}

#[tokio::test]
async fn register_acp_agent_refusal_matrix_and_idempotency() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let cwd = root.path().join("work");
    fs::create_dir_all(&cwd).expect("work dir");
    let home = root.path().join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let target = bin.join("acp-peer-fixture");
    fs::copy(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target).expect("copy fixture");
    set_mode(&target, 0o755);
    write_rc(&home);
    let marker = root.path().join("untrusted-launched");
    let wrapper = bin.join("untrusted-acp-peer");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\necho launched > '{}'\nexec '{}'\n",
            marker.display(),
            target.display()
        ),
    )
    .expect("write wrapper");
    set_mode(&wrapper, 0o775);
    let probe_env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: std::collections::HashMap::new(),
    };
    let hub = AgentsHub::new().with_cwd(&cwd);
    let base = AcpAgentSpec {
        id: "custom-acp-matrix".to_owned(),
        program: "acp-peer-fixture".to_owned(),
        argv: Vec::new(),
        client_info: None,
        env_keys: Vec::new(),
    };
    let mut cases = Vec::new();
    let mut push = |label: &'static str, mutate: fn(&mut AcpAgentSpec)| {
        let mut spec = base.clone();
        mutate(&mut spec);
        cases.push((label, spec));
    };
    push("built-in id", |spec| spec.id = "claude".to_owned());
    push("alias spelling", |spec| spec.id = "claude-code".to_owned());
    push("path-shaped program", |spec| {
        spec.program = "bin/acp-peer-fixture".to_owned();
    });
    push("bad env key", |spec| {
        spec.env_keys = vec!["GITHUB_PAT".to_owned()];
    });
    push("prefixed personal token env key", |spec| {
        spec.env_keys = vec!["AGENTS_HUB_GITHUB_PAT".to_owned()];
    });
    push("fixture prefixed personal token env key", |spec| {
        spec.env_keys = vec!["FIXTURE_GITHUB_PAT".to_owned()];
    });
    push("reserved fixture env key", |spec| {
        spec.env_keys = vec!["FIXTURE_PLAN".to_owned()];
    });
    for (label, spec) in cases {
        let error = hub
            .register_acp_agent(spec, &probe_env)
            .await
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}: {error:?}");
    }
    let error = hub
        .register_acp_agent(
            AcpAgentSpec {
                id: "custom-acp-untrusted".to_owned(),
                program: "untrusted-acp-peer".to_owned(),
                ..base.clone()
            },
            &probe_env,
        )
        .await
        .expect_err("group-writable wrapper");
    assert_eq!(error.code, Refusal::UntrustedFile);
    assert!(!marker.exists(), "untrusted candidate must not execute");
    let error = hub
        .register_acp_agent(
            AcpAgentSpec {
                id: "custom-acp-missing".to_owned(),
                program: "missing-acp-peer".to_owned(),
                ..base.clone()
            },
            &probe_env,
        )
        .await
        .expect_err("missing program");
    assert_eq!(error.code, Refusal::NotInstalled);
    assert!(
        hub.registry().list().is_empty(),
        "refusals must not issue handles"
    );
    let handle = hub
        .register_acp_agent(base.clone(), &probe_env)
        .await
        .expect("valid registration");
    let repeated = hub
        .register_acp_agent(base.clone(), &probe_env)
        .await
        .expect("identical registration");
    assert_eq!(repeated, handle);
    let conflict = AcpAgentSpec {
        argv: vec!["--different".to_owned()],
        ..base
    };
    let error = hub
        .register_acp_agent(conflict, &probe_env)
        .await
        .expect_err("conflicting spec");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert_eq!(hub.registry().list().len(), 1);
}
