#![cfg(unix)]
// Tests serialize fixture processes with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{
    ApprovalReply, HostEnv, ScriptedApprovalHandler, assert_error_chain_redacted, current_uid,
    fixture_lock, install_fixture, set_mode, write_rc,
};

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use agents_hub::AcpDriver;
use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    AcpAgentSpec, AcpSession, AgentsHub, ApprovalDecision, ApprovalKind, Capabilities,
    CapabilitySupport, CatalogSource, ClientInfo, ContentBlock, Driver, DriverId, FrameSink,
    HostAuthStatus, McpServer, McpTransport, ModelSelection, PermissionMode, ProfileBinding,
    PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Sdk, SessionOptions,
    SessionProfile, StopReason, ToolCallStatus, Transport, TurnFrame, TurnRequest, VerifiedRuntime,
    classify,
};
use agents_hub_dev::supervise::{Cleanup, LeaderExit, ReclaimClass, ReclaimReason, TreeExit};
use tempfile::TempDir;

const SECRET_ENV: [(&str, &str); 6] = [
    ("OPENAI_API_KEY", "sentinel-openai-key"),
    ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
    ("TEST_TOKEN", "sentinel-test-token"),
    ("SOME_SECRET", "sentinel-some-secret"),
    ("GOOGLE_API_KEY", "sentinel-google-key"),
    ("AGENTS_HUB_CALLER_SECRET_CANARY", "caller-secret-canary"),
];

struct Harness {
    _root: TempDir,
    _guard: MutexGuard<'static, ()>,
    cwd: PathBuf,
    pid_file: PathBuf,
    requests_file: PathBuf,
    prompts_file: PathBuf,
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
        install_fixture(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target);
        write_rc(&home);
        let pid_file = root.path().join("fixture-pids.txt");
        let requests_file = root.path().join("fixture-requests.jsonl");
        let prompts_file = root.path().join("fixture-prompts.jsonl");
        // SAFETY: every test holds FIXTURE_LOCK while the fixture variables are read.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PID_FILE", &pid_file);
            std::env::set_var("FIXTURE_REQUESTS_FILE", &requests_file);
            std::env::set_var("FIXTURE_PROMPTS_FILE", &prompts_file);
        }
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect("manifest");
        let registry = RuntimeRegistry::new();
        let env = ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            home,
            current_uid(),
            Duration::from_secs(5),
            std::collections::HashMap::new(),
        );
        let report = Discovery::run(&manifest, &env, &registry).await;
        let discovered = report
            .candidates
            .iter()
            .find_map(|(command, verdict)| match (command.as_str(), verdict) {
                ("acp-peer-fixture", Discovered::Verified(handle)) => Some(handle.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("fixture not discovered: {:?}", report.candidates));
        let runtime = discovered;
        Self {
            _root: root,
            _guard: guard,
            cwd,
            pid_file,
            requests_file,
            prompts_file,
            registry,
            runtime,
            driver: AcpDriver::new(),
        }
    }

    fn read_prompts(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(&self.prompts_file)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_str(line).expect("fixture prompt JSON"))
            .collect()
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
        SessionOptions::new(self.cwd.clone()).with_permission_mode(mode)
    }

    fn set_plan(&self, plan: &str) {
        // SAFETY: the lock guard held by this harness serializes env mutation.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // SAFETY: the lock guard field is still held while this drop body runs.
        unsafe {
            std::env::remove_var("FIXTURE_PLAN");
        }
    }
}

const CONFIG_PEER_TEMPLATE: &str = r#"#!/bin/sh
options=$(/bin/cat __CONFIG_PATH__)
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | /usr/bin/sed -n 's/.*"id":"\([^"]*\)".*/"\1"/p; s/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true__RESUME_CAPS__}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"fixture-session","configOptions":%s}}\n' "$id" "$options"
      ;;
    *'"method":"session/load"'*|*'"method":"session/resume"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"configOptions":%s}}\n' "$id" "$options"
      ;;
    *'"method":"session/set_config_option"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"configOptions":[]}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      update=$(/bin/cat __UPDATE_PATH__ 2>/dev/null || printf '[]')
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture-session","update":{"sessionUpdate":"config_option_update","configOptions":%s}}}\n' "$update"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      ;;
  esac
done
"#;

struct ConfigPeer {
    _root: TempDir,
    cwd: PathBuf,
    update_path: PathBuf,
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
    driver: AcpDriver,
}

impl ConfigPeer {
    async fn new(config_options: serde_json::Value, resume_capable: bool) -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let cwd = root.path().join("cwd");
        fs::create_dir_all(&cwd).expect("cwd");
        let config_path = root.path().join("config-options.json");
        fs::write(&config_path, config_options.to_string()).expect("config options");
        let quoted = format!(
            "'{}'",
            config_path.display().to_string().replace('\'', "'\\''")
        );
        let update_path = root.path().join("update-options.json");
        fs::write(&update_path, "[]").expect("update options");
        let quoted_update = format!(
            "'{}'",
            update_path.display().to_string().replace('\'', "'\\''")
        );
        let resume_caps = if resume_capable {
            r#","sessionCapabilities":{"resume":{}}"#
        } else {
            ""
        };
        let script = root.path().join("acp-config-peer");
        fs::write(
            &script,
            CONFIG_PEER_TEMPLATE
                .replace("__CONFIG_PATH__", &quoted)
                .replace("__UPDATE_PATH__", &quoted_update)
                .replace("__RESUME_CAPS__", resume_caps),
        )
        .expect("peer script");
        set_mode(&script, 0o755);
        let bindings = vec![ProfileBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )];
        let verified =
            VerifiedRuntime::verify("acp-config-peer".to_owned(), bindings, None, &script)
                .expect("verify config peer");
        let registry = RuntimeRegistry::new();
        let runtime = registry.issue(verified);
        Self {
            _root: root,
            cwd,
            update_path,
            registry,
            runtime,
            driver: AcpDriver::new(),
        }
    }

    fn set_update_options(&self, config_options: &serde_json::Value) {
        fs::write(&self.update_path, config_options.to_string()).expect("update options");
    }

    async fn open(&self, resume: Option<&str>) -> Box<dyn agents_hub::Session> {
        let mut options =
            SessionOptions::new(self.cwd.clone()).with_permission_mode(PermissionMode::DenyAll);
        if let Some(token) = resume {
            options = options.with_resume(Some(token.to_owned()));
        }
        self.driver
            .open(&self.runtime, &self.registry, options)
            .await
            .expect("open config peer session")
    }

    async fn open_with_model(&self, model: &str) -> Box<dyn agents_hub::Session> {
        self.driver
            .open(
                &self.runtime,
                &self.registry,
                SessionOptions::new(self.cwd.clone())
                    .with_permission_mode(PermissionMode::DenyAll)
                    .with_model(Some(ModelSelection::new(model))),
            )
            .await
            .expect("open config peer session with model selection")
    }
}

#[derive(Default, Clone)]
struct Collector {
    frames: std::sync::Arc<Mutex<Vec<TurnFrame>>>,
}

impl FrameSink for Collector {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.frames.lock().expect("frames lock").push(frame);
        Ok(())
    }
}

impl Collector {
    fn take(&self) -> Vec<TurnFrame> {
        std::mem::take(&mut *self.frames.lock().expect("frames lock"))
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
async fn host_auth_cache_tracks_successful_turn() {
    let harness = Harness::new("echo 1 1").await;
    let hub = AgentsHub::with_drivers(vec![Arc::new(AcpDriver::new())], harness.cwd.clone());
    let executable = harness._root.path().join("home/bin/acp-peer-fixture");
    let verified = VerifiedRuntime::verify(
        "acp-fixture".to_owned(),
        vec![ProfileBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )],
        None,
        &executable,
    )
    .expect("verified fixture runtime");
    let runtime = hub.registry().issue(verified);
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
    )
    .expect("fixture manifest");
    let entry = manifest.entries.into_iter().next().expect("fixture entry");
    let host_auth = || {
        classify(&entry, &Discovered::Verified(runtime.clone()), &hub)
            .profile_bindings
            .into_iter()
            .find(|row| row.profile == SessionProfile::Agentic)
            .expect("Agentic binding")
            .host_auth
    };
    assert_eq!(host_auth(), HostAuthStatus::Unobserved);

    let session = hub
        .open_session(
            &runtime,
            SessionOptions::new(harness.cwd.clone())
                .with_profile(SessionProfile::Agentic)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open ACP session");
    assert_eq!(host_auth(), HostAuthStatus::Unobserved);
    let mut collector = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect("successful ACP turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(host_auth(), HostAuthStatus::Ready);
    session.close().await.expect("close ACP session");
}

#[tokio::test]
async fn acp_has_no_sealed_flags_and_passes_binding_args_as_data() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let home = root.path().join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let target = bin.join("acp-peer-fixture");
    install_fixture(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target);
    write_rc(&home);
    let record = root.path().join("args.txt");
    let cwd = root.path().join("cwd");
    fs::create_dir_all(&cwd).expect("cwd");
    let wrapper = root.path().join("acp-wrapper");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec '{}' \"$@\"\n",
            record.display(),
            target.display()
        ),
    )
    .expect("wrapper script");
    set_mode(&wrapper, 0o755);
    let registry = RuntimeRegistry::new();
    let verified = VerifiedRuntime::verify(
        "acp-extras".to_owned(),
        vec![ProfileBinding::new(
            "acp".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp {
                args: vec!["--mode".to_owned(), "acp".to_owned(), "--data".to_owned()],
            },
        )],
        None,
        &wrapper,
    )
    .expect("verified acp extras");
    let runtime = registry.issue(verified);
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "echo 1 1");
    }
    let session = AcpDriver::new()
        .open(&runtime, &registry, SessionOptions::new(&cwd))
        .await;
    let result = match session {
        Ok(session) => {
            let _ = session.close().await;
            Ok(())
        }
        Err(error) => Err(error),
    };
    assert!(result.is_ok(), "acp args must remain data: {result:?}");
    assert_eq!(
        fs::read_to_string(&record).expect("recorded args"),
        "--mode\nacp\n--data\n"
    );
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
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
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
        .open(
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
async fn slow_cold_start_initialize_past_legacy_five_second_bound_succeeds() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let script = root.path().join("slow-cold-start-acp-peer");
    // Bounded 6s real delay: any byte clears the 10s first-byte bound, then the
    // old 5s initialize bound would fail before the response line is completed.
    fs::write(
        &script,
        r#"#!/bin/sh
IFS= read -r line
id=$(printf '%s\n' "$line" | /usr/bin/sed -n 's/.*"id":"\([^"]*\)".*/"\1"/p; s/.*"id":\([0-9][0-9]*\).*/\1/p')
printf '{"jsonrpc":"2.0","id":%s,' "$id"
sleep 6
printf '"result":{"protocolVersion":1,"agentCapabilities":{}}}\n'
sleep 1
"#,
    )
    .expect("write slow cold-start peer");
    set_mode(&script, 0o755);
    let bindings = vec![ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    )];
    let verified =
        VerifiedRuntime::verify("slow-cold-start".to_owned(), bindings, None, &script)
            .expect("verify slow peer");
    let hub = AgentsHub::new().with_cwd(root.path());
    let handle = hub.registry().issue(verified);
    let started = Instant::now();
    let report = hub
        .probe_for(&handle, SessionProfile::Agentic)
        .await
        .expect("slow cold initialize must succeed within the new budget");
    assert_eq!(report.driver, DriverId::Acp);
    assert!(
        started.elapsed() >= Duration::from_secs(5),
        "slow initialize path was not exercised: {:?}",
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
            .open(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open ignore-cancel session"),
    );
    let sink = Collector::default();
    let turn_task = tokio::spawn({
        let session = session.clone();
        let mut sink = sink.clone();
        async move {
            let sink_ref: &mut dyn FrameSink = &mut sink;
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
    assert!(refusal.prompt_dispatched);
    assert!(
        elapsed >= Duration::from_millis(4900) && elapsed < Duration::from_secs(8),
        "cancel wait elapsed {elapsed:?}"
    );
    let proof = session.close().await.expect("close after ignored cancel");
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
    let mut sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut sink,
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
    let mut sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "stream".to_owned(),
            },
            &mut sink,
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
    assert_eq!(session.resume_token(), Some("fixture-session".to_owned()));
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
        .open(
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
            &mut Collector::default(),
        )
        .await
        .expect("allowed turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let _ = session.close().await;

    let denying = harness
        .driver
        .open(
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
            &mut Collector::default(),
        )
        .await
        .expect("denied turn");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let proof = denying.close().await.expect("close denying session");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
}

#[tokio::test]
async fn interactive_permission_policy_routes_request_permission_to_handler() {
    for (label, reply, expected_stop) in [
        (
            "allow once",
            ApprovalReply::Decision(ApprovalDecision::AllowOnce),
            StopReason::EndTurn,
        ),
        (
            "deny once",
            ApprovalReply::Decision(ApprovalDecision::DenyOnce),
            StopReason::Cancelled,
        ),
        (
            "cancel",
            ApprovalReply::Decision(ApprovalDecision::Cancel),
            StopReason::Cancelled,
        ),
        ("handler error", ApprovalReply::Error, StopReason::Cancelled),
    ] {
        let harness = Harness::new("permission").await;
        let handler = Arc::new(ScriptedApprovalHandler::new(vec![reply]));
        let session = harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness
                    .options(PermissionMode::Interactive)
                    .with_approval_handler(Some(handler.clone())),
            )
            .await
            .expect("open interactive acp session");
        let mut collector = Collector::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "needs permission".to_owned(),
                },
                &mut collector,
            )
            .await
            .expect("permission turn");
        assert_eq!(outcome.stop, expected_stop, "{label}");
        let requests = handler.requests();
        assert_eq!(requests.len(), 1, "{label}");
        assert_eq!(requests[0].kind, ApprovalKind::ToolCall, "{label}");
        assert_eq!(requests[0].title, "Run the fixture tool", "{label}");
        assert!(requests[0].options.iter().any(|option| {
            option.id == "allow-once" && option.decision == ApprovalDecision::AllowOnce
        }));
        assert!(requests[0].options.iter().any(|option| {
            option.id == "deny-once" && option.decision == ApprovalDecision::DenyOnce
        }));
        let proof = session.close().await.expect("close");
        assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
    }

    let harness = Harness::new("permission").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::Interactive),
        )
        .await
        .expect("open interactive acp session without handler");
    let mut collector = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "needs permission".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect("permission turn");
    assert_eq!(
        outcome.stop,
        StopReason::Cancelled,
        "missing handler must fail closed"
    );
    let proof = session.close().await.expect("close");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
}

#[tokio::test]
async fn instructions_are_sent_when_acp_agent_advertises_system_prompt() {
    let harness = Harness::new("caps system-prompt").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_instructions(Some("acp system rules".to_owned())),
        )
        .await
        .expect("open acp session with instructions");
    let requests = harness.read_requests();
    let new_session = requests
        .iter()
        .find(|entry| entry["method"] == "session/new")
        .expect("session/new request");
    assert_eq!(new_session["params"]["systemPrompt"]["mode"], "append");
    assert_eq!(
        new_session["params"]["systemPrompt"]["content"][0]["text"],
        "acp system rules"
    );
    let proof = session.close().await.expect("close");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
    drop(harness);

    let harness = Harness::new("caps").await;
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_instructions(Some("acp system rules".to_owned())),
        )
        .await
        .err()
        .expect("unadvertised systemPrompt must be refused");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(
        !harness
            .read_requests()
            .iter()
            .any(|entry| entry["method"] == "session/new"),
        "refusal must happen before session/new"
    );
}

#[tokio::test]
async fn session_env_reaches_acp_peer_and_merges_over_inherited_env() {
    let harness = Harness::new("echo 1 8").await;
    let env_file = harness._root.path().join("fixture-env.json");
    let _env = HostEnv::set(&[(
        "FIXTURE_ENV_FILE",
        env_file.to_str().expect("env file path"),
    )]);
    let options = harness.options(PermissionMode::DenyAll).with_env(vec![(
        "FIXTURE_SESSION_KEY".to_owned(),
        "acp-env-value".to_owned(),
    )]);
    assert!(!format!("{options:?}").contains("acp-env-value"));
    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, options)
        .await
        .expect("open acp session with env");
    let mut collector = Collector::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect("turn");
    let env: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&env_file).expect("fixture env"))
            .expect("env json");
    let env = env.as_object().expect("env object");
    assert_eq!(
        env.get("FIXTURE_SESSION_KEY")
            .and_then(|value| value.as_str()),
        Some("acp-env-value")
    );
    assert!(
        env.get("HOME").is_some(),
        "inherited env must remain present"
    );
    let proof = session.close().await.expect("close");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
}

#[tokio::test]
async fn deadline_then_cancel_settles_cancelled() {
    let harness = Harness::new("hang").await;
    let session = Arc::new(
        harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open hanging session"),
    );
    let sink = Collector::default();
    let mut turn_task = tokio::spawn({
        let session = session.clone();
        let mut sink = sink.clone();
        async move {
            let sink_ref: &mut dyn FrameSink = &mut sink;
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
    let proof = session.close().await.expect("close cancelled session");
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
}

#[tokio::test]
async fn hang_ignore_cancel_is_ended_by_reclaim_ladder() {
    let harness = Harness::new("hang-ignore-cancel").await;
    let session = Arc::new(
        harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open ignore-cancel session"),
    );
    let sink = Collector::default();
    let turn_task = tokio::spawn({
        let session = session.clone();
        let mut sink = sink.clone();
        async move {
            let sink_ref: &mut dyn FrameSink = &mut sink;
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
    let proof = session.close().await.expect("close ignore-cancel session");
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert!(matches!(
        proof.leader_exit,
        LeaderExit::Exited | LeaderExit::Gone
    ));
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }));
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
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open ignore-term session");
    let proof = session.close().await.expect("close ignore-term session");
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
async fn close_keeps_independent_budget_and_cached_proof() {
    let harness = Harness::new("ignore-term").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    let first = session.close().await.expect("ordinary close");
    assert_eq!(first.class(), ReclaimClass::Reclaimed);
    let second = session.close().await.expect("repeat close");
    assert_eq!(second, first, "repeat close must return the cached proof");
}

#[tokio::test]
async fn repeated_close_returns_the_first_reclaim_proof() {
    let harness = Harness::new("ignore-term").await;
    let session = harness
        .driver
        .open(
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
    let reclaimed = session.close().await.expect("repeated close");
    assert_eq!(reclaimed, first, "repeat close replaced the first proof");
}

#[tokio::test]
async fn child_survivor_is_reclaimed_with_its_tree() {
    let harness = Harness::new("child 30").await;
    let session = harness
        .driver
        .open(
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
            &mut Collector::default(),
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
    let proof = session.close().await.expect("close child session");
    assert_eq!(proof.pgid, Some(leader));
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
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
async fn eof_before_exit_classifies_from_observed_exit_status() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let script = root.path().join("eof-before-exit");
    fs::write(&script, "#!/bin/sh\nexec 1>&-\n/bin/sleep 0.05\nexit 2\n")
        .expect("eof-before-exit script");
    set_mode(&script, 0o755);
    let bindings = vec![ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    )];
    let verified = VerifiedRuntime::verify("eof-before-exit".to_owned(), bindings, None, &script)
        .expect("verified eof-before-exit script");
    let registry = RuntimeRegistry::new();
    let runtime = registry.issue(verified);
    let driver = AcpDriver::new();
    let probe = driver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect_err("EOF before child exit must fail probe");
    assert_eq!(probe.code, Refusal::ProbeFailed, "{probe}");
    let open = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(root.path().to_path_buf())
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .map(|_| ())
        .expect_err("EOF before child exit must fail open");
    assert_eq!(open.code, Refusal::ProbeFailed, "{open}");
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
                    .open(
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
                        &mut Collector::default(),
                    )
                    .await
                    .expect("echo cycle turn");
                assert_eq!(outcome.stop, StopReason::EndTurn);
                let proof = session.close().await.expect("close echo cycle");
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
                        .open(
                            &harness.runtime,
                            &harness.registry,
                            harness.options(PermissionMode::DenyAll),
                        )
                        .await
                        .expect("open cancel cycle"),
                );
                let sink = Collector::default();
                let task = tokio::spawn({
                    let session = session.clone();
                    let mut sink = sink.clone();
                    async move {
                        let sink_ref: &mut dyn FrameSink = &mut sink;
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
                let proof = session.close().await.expect("close cancel cycle");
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
                        .open(
                            &harness.runtime,
                            &harness.registry,
                            harness.options(PermissionMode::DenyAll),
                        )
                        .await
                        .expect("open kill cycle"),
                );
                let sink = Collector::default();
                let task = tokio::spawn({
                    let session = session.clone();
                    let mut sink = sink.clone();
                    async move {
                        let sink_ref: &mut dyn FrameSink = &mut sink;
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
                let proof = session.close().await.expect("close kill cycle");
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
async fn slow_turn_succeeds_under_session_timeout_and_shorter_timeout_reclaims() {
    let harness = Harness::new("slow 2").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_secs(10))),
        )
        .await
        .expect("open slow ACP session");
    let mut sink = Collector::default();
    let started = Instant::now();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "slow".to_owned(),
            },
            &mut sink,
        )
        .await
        .expect("slow ACP turn must succeed under the session timeout");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close slow session");

    harness.set_plan("slow 2");
    let session = Arc::new(
        harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness
                    .options(PermissionMode::DenyAll)
                    .with_permission_mode(PermissionMode::DenyAll)
                    .with_timeout(Some(Duration::from_millis(200))),
            )
            .await
            .expect("open short ACP session"),
    );
    let sink = Collector::default();
    let turn_session = Arc::clone(&session);
    let mut turn_sink = sink.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "slow".to_owned(),
                },
                &mut turn_sink,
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
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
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
    let mut sink = Collector::default();
    let error = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "task".to_owned(),
                serde_json::json!({"type": "object"}),
            )),
            &mut sink,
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
    let _env = HostEnv::set(&[
        ("MCP_EXTRA_VALUE", "wire-value"),
        ("MCP_HEADER_VALUE", "header-secret"),
    ]);
    let _absent = HostEnv::remove(&["MCP_ABSENT_VALUE", "MCP_ABSENT_HEADER"]);
    let options = harness
        .options(PermissionMode::DenyAll)
        .with_mcp_servers(vec![
            McpServer::new(
                "local-tools".to_owned(),
                McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: vec!["--stdio".to_owned(), "serve".to_owned()],
                    env_keys: vec!["MCP_EXTRA_VALUE".to_owned(), "MCP_ABSENT_VALUE".to_owned()],
                },
            ),
            McpServer::new(
                "remote-http".to_owned(),
                McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                    header_env_keys: vec![
                        "MCP_HEADER_VALUE".to_owned(),
                        "MCP_ABSENT_HEADER".to_owned(),
                    ],
                },
            ),
            McpServer::new(
                "remote-sse".to_owned(),
                McpTransport::Sse {
                    url: "https://fixture.invalid/sse".to_owned(),
                    header_env_keys: Vec::new(),
                },
            ),
        ]);
    assert!(
        !format!("{options:?}").contains("header-secret"),
        "header env value leaked into SessionOptions debug"
    );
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
    assert_eq!(
        servers[1]["headers"],
        serde_json::json!([{"name": "MCP-HEADER-VALUE", "value": "header-secret"}])
    );
    assert_eq!(servers[2]["name"], "remote-sse");
    assert_eq!(servers[2]["type"], "sse");
    assert_eq!(servers[2]["url"], "https://fixture.invalid/sse");
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_env_scopes_mcp_env_and_explicit_headers_per_server() {
    let harness = Harness::new("caps load-session http sse").await;
    let _env = HostEnv::set(&[
        ("MCP_EXTRA_VALUE", "host-value"),
        ("MCP_HEADER_A", "host-header-a"),
        ("MCP_HEADER_B", "host-header-b"),
    ]);
    let _absent = HostEnv::remove(&["MCP_ABSENT_VALUE"]);
    let options = harness
        .options(PermissionMode::DenyAll)
        .with_env(vec![
            ("MCP_EXTRA_VALUE".to_owned(), "session-value".to_owned()),
            ("MCP_HEADER_A".to_owned(), "auth-a".to_owned()),
            ("MCP_HEADER_B".to_owned(), "auth-b".to_owned()),
        ])
        .with_mcp_servers(vec![
            McpServer::new(
                "local-tools".to_owned(),
                McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: vec!["--stdio".to_owned()],
                    env_keys: vec!["MCP_EXTRA_VALUE".to_owned(), "MCP_ABSENT_VALUE".to_owned()],
                },
            ),
            McpServer::new(
                "remote-http".to_owned(),
                McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                    header_env_keys: vec![
                        "Authorization=MCP_HEADER_A".to_owned(),
                        "X-Custom=MCP_HEADER_B".to_owned(),
                    ],
                },
            ),
            McpServer::new(
                "remote-sse".to_owned(),
                McpTransport::Sse {
                    url: "https://fixture.invalid/sse".to_owned(),
                    header_env_keys: vec!["Authorization=MCP_HEADER_B".to_owned()],
                },
            ),
        ]);
    let debug = format!("{options:?}");
    for forbidden in ["session-value", "auth-a", "auth-b", "host-value"] {
        assert!(!debug.contains(forbidden), "leaked {forbidden} in {debug}");
    }
    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, options)
        .await
        .expect("open session with session-scoped MCP env");
    let requests = harness.read_requests();
    let servers = requests[0]["params"]["mcpServers"]
        .as_array()
        .expect("mcpServers array");
    assert_eq!(
        servers[0]["env"],
        serde_json::json!([{"name": "MCP_EXTRA_VALUE", "value": "session-value"}])
    );
    assert_eq!(
        servers[1]["headers"],
        serde_json::json!([
            {"name": "Authorization", "value": "auth-a"},
            {"name": "X-Custom", "value": "auth-b"}
        ])
    );
    assert_eq!(
        servers[2]["headers"],
        serde_json::json!([{"name": "Authorization", "value": "auth-b"}])
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn invalid_mcp_header_env_value_is_refused_without_echo() {
    let harness = Harness::new("caps load-session http").await;
    let _env = HostEnv::set(&[("MCP_BAD_HEADER", "bad\nsentinel-header-value")]);
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_mcp_servers(vec![McpServer::new(
                    "remote-http".to_owned(),
                    McpTransport::Http {
                        url: "https://fixture.invalid/mcp".to_owned(),
                        header_env_keys: vec!["MCP_BAD_HEADER".to_owned()],
                    },
                )]),
        )
        .await
        .map(|_| ())
        .expect_err("control characters in header env value must refuse");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!error.message.contains("sentinel-header-value"));
    assert!(!error.message.contains("MCP_BAD_HEADER"));
    assert!(harness.read_requests().is_empty());
}

#[tokio::test]
async fn resume_sends_session_load_with_token_cwd_and_mcp_servers() {
    let harness = Harness::new("caps load-session http").await;
    let options = harness
        .options(PermissionMode::DenyAll)
        .with_resume(Some("prior-session-token".to_owned()))
        .with_mcp_servers(vec![
            McpServer::new(
                "local-tools".to_owned(),
                McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: vec!["--stdio".to_owned()],
                    env_keys: Vec::new(),
                },
            ),
            McpServer::new(
                "remote-http".to_owned(),
                McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            ),
        ]);
    let session = harness
        .driver
        .open(&harness.runtime, &harness.registry, options)
        .await
        .expect("resume session");
    let capabilities = session.capabilities();
    assert!(capabilities.resume);
    assert!(capabilities.mcp_injection);
    assert_eq!(
        session.resume_token(),
        Some("prior-session-token".to_owned())
    );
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

    let mut sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "resume-turn".to_owned(),
            },
            &mut sink,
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
    let sse = McpServer::new(
        "remote-sse".to_owned(),
        McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
            header_env_keys: Vec::new(),
        },
    );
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
                header_env_keys: Vec::new(),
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
                    .with_mcp_servers(vec![McpServer::new("remote".to_owned(), transport)]),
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
                .with_mcp_servers(vec![McpServer::new(
                    "local-tools".to_owned(),
                    McpTransport::Stdio {
                        command: "fixture-mcp".to_owned(),
                        args: Vec::new(),
                        env_keys: Vec::new(),
                    },
                )]),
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
async fn multi_binding_dsh_fallback_and_explicit_acp_binding_launch_acp_args() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let cwd = root.path().join("cwd");
    fs::create_dir_all(&cwd).expect("cwd");
    let target = root.path().join("acp-peer-fixture");
    install_fixture(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target);
    let record = root.path().join("args.txt");
    let wrapper = root.path().join("dsh-wrapper");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec '{}' \"$@\"\n",
            record.display(),
            target.display()
        ),
    )
    .expect("wrapper script");
    set_mode(&wrapper, 0o755);
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "echo 1 1");
    }

    let hub = AgentsHub::with_drivers(vec![Arc::new(AcpDriver::new())], &cwd);
    let verified = VerifiedRuntime::verify(
        "dsh".to_owned(),
        vec![
            ProfileBinding::new(
                "agentic".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::NativeSdk {
                    sdk: Sdk::Dsh,
                    args: Vec::new(),
                },
            ),
            ProfileBinding::new(
                "acp".to_owned(),
                vec![SessionProfile::Agentic],
                Transport::Acp {
                    args: vec!["--profile".to_owned(), "acp".to_owned()],
                },
            ),
        ],
        None,
        &wrapper,
    )
    .expect("verified multi-binding dsh");
    let runtime = hub.registry().issue(verified);

    let probe = AcpDriver::new()
        .probe(&runtime, hub.registry(), SessionProfile::Agentic)
        .await
        .expect("probe matches ACP binding");
    assert_eq!(probe.driver, DriverId::Acp);
    assert_eq!(
        fs::read_to_string(&record).expect("probe recorded args"),
        "--profile\nacp\n"
    );

    for binding in [None, Some("acp".to_owned())] {
        let _ = fs::remove_file(&record);
        let session = hub
            .open_session(
                &runtime,
                SessionOptions::new(&cwd)
                    .with_profile(SessionProfile::Agentic)
                    .with_binding(binding.clone()),
            )
            .await
            .unwrap_or_else(|error| panic!("open binding={binding:?} failed: {error}"));
        assert_eq!(
            fs::read_to_string(&record).expect("open recorded args"),
            "--profile\nacp\n",
            "binding={binding:?}"
        );
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn model_selection_sets_advertised_config_option_and_refuses_when_absent() {
    let harness = Harness::new("caps model-config").await;
    assert!(harness.driver.supports_model_selection());
    assert!(harness.driver.supports_model_provider());

    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_model(Some(ModelSelection::new("fixture-model-b"))),
        )
        .await
        .expect("open with advertised model config option");
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["method"], "session/new");
    assert_eq!(requests[1]["method"], "session/set_config_option");
    assert_eq!(requests[1]["params"]["configId"], "model-sel");
    assert_eq!(requests[1]["params"]["value"], "fixture-model-b");
    let current = session
        .current_model()
        .await
        .expect("current model")
        .expect("selected model advertised");
    assert_eq!(current.model_id, "fixture-model-b");
    assert!(current.is_default);
    session.close().await.expect("close");

    harness.set_plan("caps");
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_model(Some(ModelSelection::new("fixture-model-b"))),
        )
        .await
        .err()
        .expect("unadvertised model config option must refuse");
    assert_eq!(error.code, Refusal::Unsupported);
}

#[tokio::test]
async fn model_selection_reasoning_effort_uses_thought_level_config_option() {
    let harness = Harness::new("caps model-config thought-config").await;
    assert!(harness.driver.supports_reasoning_effort());
    assert!(!harness.driver.supports_service_tier());

    let selection =
        ModelSelection::new("fixture-model-b").with_reasoning_effort(Some("high".to_owned()));
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_model(Some(selection)),
        )
        .await
        .expect("open with thought level config option");
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["method"], "session/new");
    assert_eq!(requests[1]["method"], "session/set_config_option");
    assert_eq!(requests[1]["params"]["configId"], "model-sel");
    assert_eq!(requests[1]["params"]["value"], "fixture-model-b");
    assert_eq!(requests[2]["method"], "session/set_config_option");
    assert_eq!(requests[2]["params"]["configId"], "thought-sel");
    assert_eq!(requests[2]["params"]["value"], "high");
    let current = session
        .current_model()
        .await
        .expect("current model")
        .expect("selected model advertised");
    assert_eq!(current.model_id, "fixture-model-b");
    session.close().await.expect("close");

    harness.set_plan("caps model-config");
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll).with_model(Some(
                ModelSelection::new("fixture-model-b")
                    .with_reasoning_effort(Some("high".to_owned())),
            )),
        )
        .await
        .err()
        .expect("undeclared thought level config option must refuse");
    assert_eq!(error.code, Refusal::Unsupported);

    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll).with_model(Some(
                ModelSelection::new("fixture-model-b")
                    .with_service_tier(Some("priority".to_owned())),
            )),
        )
        .await
        .err()
        .expect("unsupported service tier must refuse");
    assert_eq!(error.code, Refusal::Unsupported);
}

#[tokio::test]
async fn session_set_model_switches_config_option_and_rejects_invalid_paths() {
    let harness = Harness::new("caps model-config thought-config").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open config session");

    session
        .set_model(ModelSelection::new("fixture-model-b"))
        .await
        .expect("set model");
    let requests = harness.read_requests();
    assert_eq!(
        requests.last().expect("set model request")["params"]["configId"],
        "model-sel"
    );
    assert_eq!(
        requests.last().expect("set model request")["params"]["value"],
        "fixture-model-b"
    );
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("updated current model")
            .model_id,
        "fixture-model-b"
    );

    session
        .set_model(
            ModelSelection::new("fixture-model-a").with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect("set model and effort");
    let requests = harness.read_requests();
    assert_eq!(
        requests[requests.len() - 2]["params"]["configId"],
        "model-sel"
    );
    assert_eq!(
        requests[requests.len() - 2]["params"]["value"],
        "fixture-model-a"
    );
    assert_eq!(
        requests[requests.len() - 1]["params"]["configId"],
        "thought-sel"
    );
    assert_eq!(requests[requests.len() - 1]["params"]["value"], "high");
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("updated current model")
            .model_id,
        "fixture-model-a"
    );

    session
        .set_model(ModelSelection::new("fixture-model-b").with_provider(Some("openai".to_owned())))
        .await
        .expect("catalog provider metadata is accepted");
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("updated current model")
            .model_id,
        "fixture-model-b"
    );
    assert_eq!(
        session
            .set_model(
                ModelSelection::new("fixture-model-b")
                    .with_service_tier(Some("priority".to_owned()))
            )
            .await
            .expect_err("service tier override must refuse")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        session
            .set_model(ModelSelection::new("bad model"))
            .await
            .expect_err("unsafe model id must refuse")
            .code,
        Refusal::InvalidInput
    );
    session.close().await.expect("close");

    harness.set_plan("hang");
    let hanging = Arc::new(
        harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll),
            )
            .await
            .expect("open hanging session"),
    );
    let sink = Collector::default();
    let mut turn_task = tokio::spawn({
        let hanging = hanging.clone();
        let mut sink = sink.clone();
        async move {
            let sink_ref: &mut dyn FrameSink = &mut sink;
            hanging
                .turn(
                    TurnRequest::Agentic {
                        prompt: "hang".to_owned(),
                    },
                    sink_ref,
                )
                .await
        }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut turn_task)
            .await
            .is_err(),
        "hang fixture must stay active before set_model"
    );
    assert_eq!(
        hanging
            .set_model(ModelSelection::new("fixture-model-b"))
            .await
            .expect_err("active turn must refuse model switch")
            .code,
        Refusal::InvalidInput
    );
    hanging.cancel().await.expect("cancel settles");
    let joined = tokio::time::timeout(Duration::from_secs(3), turn_task)
        .await
        .expect("turn settles after cancel")
        .expect("turn task join");
    assert_eq!(joined.expect("turn outcome").stop, StopReason::Cancelled);
    hanging.close().await.expect("close hanging session");
}

#[tokio::test]
async fn session_set_model_partial_effort_failure_keeps_confirmed_model() {
    let harness = Harness::new("caps model-config thought-config reject-thought-config").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open config session");
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("initial model")
            .model_id,
        "fixture-model-a"
    );
    let error = session
        .set_model(
            ModelSelection::new("fixture-model-b").with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect_err("rejected thought level must fail the switch");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("confirmed model")
            .model_id,
        "fixture-model-b"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_new_load_resume_advertise_model_config_options() {
    for (plan, resume, method) in [
        ("caps model-config", None, "session/new"),
        (
            "caps load-session model-config",
            Some("prior-session-token"),
            "session/load",
        ),
        (
            "caps resume-cap model-config",
            Some("resume-token-1"),
            "session/resume",
        ),
    ] {
        let harness = Harness::new(plan).await;
        assert!(harness.driver.advertises_session_models());
        assert!(
            !harness
                .driver
                .supports_catalog(CatalogSource::KimiProviderList)
        );
        assert!(
            !harness
                .driver
                .supports_catalog(CatalogSource::OpencodeModels)
        );
        assert!(
            !harness
                .driver
                .supports_catalog(CatalogSource::DshDumpConfig)
        );
        assert!(!harness.driver.supports_catalog(CatalogSource::CliRecipe));
        let options = match resume {
            Some(token) => harness
                .options(PermissionMode::DenyAll)
                .with_resume(Some(token.to_owned())),
            None => harness.options(PermissionMode::DenyAll),
        };
        let session = harness
            .driver
            .open(&harness.runtime, &harness.registry, options)
            .await
            .unwrap_or_else(|error| panic!("{method}: open failed: {error:?}"));
        let requests = harness.read_requests();
        assert_eq!(requests[0]["method"], method);
        let models = session
            .advertised_models()
            .await
            .expect("advertised models");
        assert_eq!(models.len(), 2, "{method}");
        assert_eq!(models[0].model_id, "fixture-model-a");
        assert_eq!(models[0].display_name.as_deref(), Some("Model A"));
        assert!(models[0].is_default);
        assert_eq!(models[1].model_id, "fixture-model-b");
        assert_eq!(models[1].display_name.as_deref(), Some("Model B"));
        assert!(!models[1].is_default);
        let current = session
            .current_model()
            .await
            .expect("current model")
            .expect("fixture current model");
        assert_eq!(current.model_id, "fixture-model-a");
        assert!(current.is_default);
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn session_new_load_resume_without_config_options_are_empty() {
    for (plan, resume, method) in [
        ("caps", None, "session/new"),
        (
            "caps load-session",
            Some("prior-session-token"),
            "session/load",
        ),
        ("caps resume-cap", Some("resume-token-1"), "session/resume"),
    ] {
        let harness = Harness::new(plan).await;
        let options = match resume {
            Some(token) => harness
                .options(PermissionMode::DenyAll)
                .with_resume(Some(token.to_owned())),
            None => harness.options(PermissionMode::DenyAll),
        };
        let session = harness
            .driver
            .open(&harness.runtime, &harness.registry, options)
            .await
            .unwrap_or_else(|error| panic!("{method}: open failed: {error:?}"));
        assert_eq!(harness.read_requests()[0]["method"], method);
        assert!(
            session
                .advertised_models()
                .await
                .expect("advertised models")
                .is_empty(),
            "{method} must not advertise models without config options"
        );
        assert!(
            session
                .current_model()
                .await
                .expect("current model")
                .is_none(),
            "{method} must not report a current model without config options"
        );
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn session_config_options_grouped_models_and_current_value() {
    let config = serde_json::json!([
        {
            "id": "mode",
            "name": "Mode",
            "type": "select",
            "currentValue": "code",
            "options": [{"value": "code", "name": "Code"}]
        },
        {
            "id": "model",
            "name": "Model",
            "type": "select",
            "currentValue": "model-d",
            "options": [
                {"group": "fast", "name": "Fast", "options": [
                    {"value": "model-a", "name": "Model A"},
                    {"value": "model-b", "name": "Model B", "description": "Balanced"}
                ]},
                {"group": "deep", "name": "Deep", "options": [
                    {"value": "model-c", "name": "Model C"},
                    {"value": "model-d", "name": "Model D", "description": "Deepest"}
                ]}
            ]
        }
    ]);
    for (resume, resume_capable) in [
        (None, true),
        (Some("prior-session-token"), false),
        (Some("resume-token-1"), true),
    ] {
        let peer = ConfigPeer::new(config.clone(), resume_capable).await;
        let session = peer.open(resume).await;
        let models = session
            .advertised_models()
            .await
            .expect("grouped advertised models");
        assert_eq!(
            models
                .iter()
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            ["model-a", "model-b", "model-c", "model-d"]
        );
        assert_eq!(models[1].description.as_deref(), Some("Balanced"));
        assert_eq!(models[3].description.as_deref(), Some("Deepest"));
        assert_eq!(
            models
                .iter()
                .filter(|model| model.is_default)
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            ["model-d"]
        );
        let current = session
            .current_model()
            .await
            .expect("current grouped model")
            .expect("grouped current model advertised");
        assert_eq!(current.model_id, "model-d");
        assert!(current.is_default);
        session.close().await.expect("close");
    }
}

#[tokio::test]
async fn session_config_options_sanitize_unsafe_values() {
    let unsafe_id = "sk-proj-sentinelacpkey1234567890abcd";
    let config = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "safe-model",
        "options": [
            {"value": unsafe_id, "name": "Unsafe Model"},
            {"value": "safe-model", "name": "Safe Model", "description": "contains secret material"}
        ]
    }]);
    let peer = ConfigPeer::new(config, true).await;
    let session = peer.open(None).await;
    let models = session.advertised_models().await.expect("sanitized models");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model_id, "safe-model");
    assert_eq!(models[0].display_name.as_deref(), Some("Safe Model"));
    assert_eq!(models[0].description, None);
    let debug = format!("{models:?}");
    assert!(!debug.contains(unsafe_id));
    assert!(!debug.contains("secret"));
    let current = session
        .current_model()
        .await
        .expect("current model")
        .expect("safe current model");
    assert_eq!(current.model_id, "safe-model");
    let acp = session
        .as_any()
        .downcast_ref::<AcpSession>()
        .expect("bounded session exposes the ACP session");
    let direct_models = acp
        .advertised_models()
        .await
        .expect("direct sanitized models");
    assert_eq!(direct_models.len(), 1);
    assert_eq!(direct_models[0].model_id, "safe-model");
    assert_eq!(direct_models[0].display_name.as_deref(), Some("Safe Model"));
    assert_eq!(direct_models[0].description, None);
    let direct_debug = format!("{direct_models:?}");
    assert!(!direct_debug.contains(unsafe_id));
    assert!(!direct_debug.contains("secret"));
    let direct_current = acp
        .current_model()
        .await
        .expect("direct current model")
        .expect("safe direct current model");
    assert_eq!(direct_current.model_id, "safe-model");
    session.close().await.expect("close");

    let unsafe_current = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": unsafe_id,
        "options": [
            {"value": unsafe_id, "name": "Unsafe Model"},
            {"value": "safe-model", "name": "Safe Model"}
        ]
    }]);
    let peer = ConfigPeer::new(unsafe_current, true).await;
    let session = peer.open(None).await;
    let models = session.advertised_models().await.expect("sanitized models");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].model_id, "safe-model");
    assert!(
        session
            .current_model()
            .await
            .expect("current model")
            .is_none()
    );
    let acp = session
        .as_any()
        .downcast_ref::<AcpSession>()
        .expect("bounded session exposes the ACP session");
    let direct_models = acp
        .advertised_models()
        .await
        .expect("direct sanitized models");
    assert_eq!(direct_models.len(), 1);
    assert_eq!(direct_models[0].model_id, "safe-model");
    assert!(
        acp.current_model()
            .await
            .expect("direct current model")
            .is_none()
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_set_config_option_empty_response_retains_advertised_models() {
    let config = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "model-a",
        "options": [
            {"value": "model-a", "name": "Model A"},
            {"value": "model-b", "name": "Model B"}
        ]
    }]);
    let peer = ConfigPeer::new(config, true).await;
    let session = peer.open_with_model("model-b").await;
    let models = session
        .advertised_models()
        .await
        .expect("advertised models retained");
    assert_eq!(
        models
            .iter()
            .map(|model| model.model_id.as_str())
            .collect::<Vec<_>>(),
        ["model-a", "model-b"]
    );
    assert!(!models[0].is_default);
    assert!(models[1].is_default);
    let current = session
        .current_model()
        .await
        .expect("current model retained")
        .expect("selected current model retained");
    assert_eq!(current.model_id, "model-b");
    assert!(current.is_default);
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_model_snapshot_refuses_after_close() {
    let config = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "model-a",
        "options": [
            {"value": "model-a", "name": "Model A"},
            {"value": "model-b", "name": "Model B"}
        ]
    }]);
    let peer = ConfigPeer::new(config, true).await;
    let session = peer.open(None).await;
    assert!(session.advertised_models().await.is_ok());
    assert!(session.current_model().await.is_ok());
    session.close().await.expect("close");
    let error = session
        .advertised_models()
        .await
        .expect_err("advertised models after close must refuse");
    assert_eq!(error.code, Refusal::HandleClosed);
    let error = session
        .current_model()
        .await
        .expect_err("current model after close must refuse");
    assert_eq!(error.code, Refusal::HandleClosed);
    let acp = session
        .as_any()
        .downcast_ref::<AcpSession>()
        .expect("bounded session exposes the ACP session");
    let error = acp
        .advertised_models()
        .await
        .expect_err("direct advertised models after close must refuse");
    assert_eq!(error.code, Refusal::HandleClosed);
    let error = acp
        .current_model()
        .await
        .expect_err("direct current model after close must refuse");
    assert_eq!(error.code, Refusal::HandleClosed);
}

#[tokio::test]
async fn session_config_options_preserve_unlisted_valid_current_value() {
    let config = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "model-unlisted",
        "options": [
            {"value": "model-a", "name": "Model A"},
            {"value": "model-b", "name": "Model B"}
        ]
    }]);
    let peer = ConfigPeer::new(config, true).await;
    let session = peer.open(None).await;
    let models = session
        .advertised_models()
        .await
        .expect("advertised models");
    assert_eq!(
        models
            .iter()
            .map(|model| model.model_id.as_str())
            .collect::<Vec<_>>(),
        ["model-a", "model-b"]
    );
    assert!(models.iter().all(|model| !model.is_default));
    let current = session
        .current_model()
        .await
        .expect("current model")
        .expect("unlisted valid current model preserved");
    assert_eq!(current.model_id, "model-unlisted");
    assert!(current.is_default);
    assert_eq!(current.display_name, None);
    session.close().await.expect("close");

    let unsafe_current = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "sk-proj-unlisted-sentinel1234567890abcd",
        "options": [{"value": "model-a", "name": "Model A"}]
    }]);
    let peer = ConfigPeer::new(unsafe_current, true).await;
    let session = peer.open(None).await;
    assert!(
        session
            .current_model()
            .await
            .expect("current model")
            .is_none(),
        "invalid unlisted current value must be rejected"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_config_option_update_refreshes_model_snapshot() {
    let initial = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "model-a",
        "options": [
            {"value": "model-a", "name": "Model A"},
            {"value": "model-b", "name": "Model B"}
        ]
    }]);
    let peer = ConfigPeer::new(initial, true).await;
    let session = peer.open(None).await;
    let mut collector = Collector::default();
    let update = serde_json::json!([{
        "id": "model",
        "name": "Model",
        "type": "select",
        "currentValue": "model-c",
        "options": [
            {"value": "model-b", "name": "Model B"},
            {"value": "model-c", "name": "Model C", "description": "Updated"}
        ]
    }]);
    peer.set_update_options(&update);
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "update".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect("config update turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let models = session
        .advertised_models()
        .await
        .expect("updated advertised models");
    assert_eq!(
        models
            .iter()
            .map(|model| model.model_id.as_str())
            .collect::<Vec<_>>(),
        ["model-b", "model-c"]
    );
    assert!(!models[0].is_default);
    assert!(models[1].is_default);
    assert_eq!(models[1].description.as_deref(), Some("Updated"));
    let current = session
        .current_model()
        .await
        .expect("updated current model")
        .expect("updated current model advertised");
    assert_eq!(current.model_id, "model-c");
    assert!(current.is_default);

    peer.set_update_options(&serde_json::json!([]));
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "clear".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect("config clear turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(
        session
            .advertised_models()
            .await
            .expect("cleared advertised models")
            .is_empty(),
        "empty config option update must clear advertised models"
    );
    assert!(
        session
            .current_model()
            .await
            .expect("cleared current model")
            .is_none(),
        "empty config option update must clear current model"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn session_resume_uses_advertised_resume_and_sanitizes_rejection() {
    let harness = Harness::new("caps resume-cap load-session http").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_resume(Some("resume-tok-1".to_owned()))
                .with_mcp_servers(vec![McpServer::new(
                    "remote-http".to_owned(),
                    McpTransport::Http {
                        url: "https://fixture.invalid/mcp".to_owned(),
                        header_env_keys: Vec::new(),
                    },
                )]),
        )
        .await
        .expect("resume session via session/resume");
    assert!(session.capabilities().resume);
    assert_eq!(session.resume_token(), Some("resume-tok-1".to_owned()));
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "session/resume");
    assert_eq!(requests[0]["params"]["sessionId"], "resume-tok-1");
    assert_eq!(
        requests[0]["params"]["cwd"],
        harness.cwd.to_str().expect("harness cwd UTF-8")
    );
    assert_eq!(
        requests[0]["params"]["mcpServers"][0]["name"],
        "remote-http"
    );
    let mut sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "resumed".to_owned(),
            },
            &mut sink,
        )
        .await
        .expect("turn on resumed session");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(outcome.usage.is_none());
    session.close().await.expect("close");

    harness.set_plan("caps resume-cap reject-resume");
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_resume(Some("secret-resume-tok".to_owned())),
        )
        .await
        .err()
        .expect("rejected session/resume must refuse");
    assert_eq!(error.code, Refusal::CapabilityUnproven);
    assert_error_chain_redacted(&error, &["secret-resume-tok"]);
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
                .with_mcp_servers(vec![McpServer::new(
                    "probe".to_owned(),
                    McpTransport::Stdio {
                        command: "fixture-mcp".to_owned(),
                        args: vec!["mcp-arg-sentinel".to_owned()],
                        env_keys: Vec::new(),
                    },
                )]),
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
    let bindings = vec![ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    )];
    let verified = VerifiedRuntime::verify("acp-fixture".to_owned(), bindings, None, &fixture)
        .expect("verify fixture");
    let hub = AgentsHub::new().with_cwd(&harness.cwd);
    let handle = hub.registry().issue(verified);

    for (label, options) in [
        (
            "invalid resume",
            SessionOptions::new(&harness.cwd).with_resume(Some("bad token".to_owned())),
        ),
        (
            "invalid mcp name",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer::new(
                "Bad".to_owned(),
                McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "credential mcp env key",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer::new(
                "bad-env-key".to_owned(),
                McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: Vec::new(),
                    env_keys: vec!["PATH".to_owned()],
                },
            )]),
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
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer::new(
                "remote-http".to_owned(),
                McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        )
        .await
        .err()
        .expect("unadvertised HTTP transport must be refused");
    assert_eq!(http.code, Refusal::Unsupported, "{http}");
    assert!(harness.read_requests().is_empty());
}

#[tokio::test]
async fn direct_open_rejects_zero_and_misplaced_options_and_enforces_timeout() {
    let harness = Harness::new("caps").await;
    for options in [
        harness
            .options(PermissionMode::DenyAll)
            .with_timeout(Some(Duration::ZERO)),
        harness
            .options(PermissionMode::DenyAll)
            .with_profile(SessionProfile::PureReasoning)
            .with_permission_mode(PermissionMode::AllowAll),
    ] {
        let error = harness
            .driver
            .open(&harness.runtime, &harness.registry, options)
            .await
            .map(|_| ())
            .expect_err("invalid direct ACP option");
        assert_eq!(error.code, Refusal::InvalidInput);
    }
    harness.set_plan("slow 2");
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_millis(200))),
        )
        .await
        .expect("bounded ACP session");
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "slow".to_owned(),
            },
            &mut Collector::default(),
        )
        .await
        .expect_err("short ACP timeout");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(matches!(
        session.close().await.expect("close").cleanup,
        Cleanup::Done { .. }
    ));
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
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer::new(
                "Bad".to_owned(),
                McpTransport::Http {
                    url: "https://fixture.invalid/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "credential env key",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer::new(
                "bad-env-key".to_owned(),
                McpTransport::Stdio {
                    command: "fixture-mcp".to_owned(),
                    args: Vec::new(),
                    env_keys: vec!["PATH".to_owned()],
                },
            )]),
        ),
        (
            "mcp url userinfo",
            SessionOptions::new(&harness.cwd).with_mcp_servers(vec![McpServer::new(
                "remote".to_owned(),
                McpTransport::Http {
                    url: "https://user:secret@fixture.invalid/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "pure reasoning mcp",
            SessionOptions::new(&harness.cwd)
                .with_profile(agents_hub::SessionProfile::PureReasoning)
                .with_mcp_servers(vec![McpServer::new(
                    "local".to_owned(),
                    McpTransport::Stdio {
                        command: "fixture-mcp".to_owned(),
                        args: Vec::new(),
                        env_keys: Vec::new(),
                    },
                )]),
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
            .open(&harness.runtime, &harness.registry, options)
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(!error.message.contains("bad token"), "{label}");
        assert!(!error.message.contains("PATH"), "{label}");
        assert!(!error.message.contains("secret@"), "{label}");
        assert!(harness.read_requests().is_empty(), "{label} spawned");
        assert!(!harness.pid_file.exists(), "{label} spawned");
    }
}

#[tokio::test]
async fn spawn_env_inherits_caller_environment_unchanged() {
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
    let bindings = vec![ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp {
            args: vec![
                env_out.to_string_lossy().into_owned(),
                fixture_path.to_string_lossy().into_owned(),
            ],
        },
    )];
    let verified =
        agents_hub::VerifiedRuntime::verify("env-check".to_owned(), bindings, None, &wrapper)
            .expect("verify env wrapper");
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
        assert_eq!(
            child.get(name).copied(),
            Some(value),
            "caller env {name} was not inherited"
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
async fn authenticated_proxy_values_are_inherited_for_acp_spawn() {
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
    let bindings = vec![ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp {
            args: vec![
                env_out.to_string_lossy().into_owned(),
                fixture_path.to_string_lossy().into_owned(),
            ],
        },
    )];
    let verified =
        agents_hub::VerifiedRuntime::verify("proxy-env".to_owned(), bindings, None, &wrapper)
            .expect("verify env wrapper");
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
    for (name, value) in &unsafe_proxies[..8] {
        assert_eq!(
            child.get(name).copied(),
            Some(*value),
            "caller proxy {name} was not inherited"
        );
    }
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
    install_fixture(env!("CARGO_BIN_EXE_acp-peer-fixture"), &target);
    write_rc(&home);
    let probe_env = ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        home,
        current_uid(),
        Duration::from_secs(5),
        std::collections::HashMap::new(),
    );
    let hub = AgentsHub::new().with_cwd(&cwd);
    let spec = AcpAgentSpec::new(
        "custom-acp-fixture".to_owned(),
        "acp-peer-fixture".to_owned(),
    )
    .with_argv(Vec::new())
    .with_client_info(Some(ClientInfo::new(
        "fixture-client".to_owned(),
        "0.0.0-fixture".to_owned(),
    )));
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
    let mut sink = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "round-trip".to_owned(),
            },
            &mut sink,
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
    install_fixture(env!("CARGO_BIN_EXE_acp-peer-fixture"), &fixture);
    let pid_file = root.path().join("fixture-pids.txt");
    // SAFETY: every test holds FIXTURE_LOCK while the fixture variables are read.
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "echo 1 4");
        std::env::set_var("FIXTURE_PID_FILE", &pid_file);
    }
    let bindings = vec![ProfileBinding::new(
        "acp".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::Acp { args: Vec::new() },
    )];
    let verified = VerifiedRuntime::verify("acp-client-info".to_owned(), bindings, None, &fixture)
        .expect("verify fixture")
        .with_launch(Some(ClientInfo::new(
            "fixture-client".to_owned(),
            "0.0.0-fixture".to_owned(),
        )));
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
            .any(|line| line == "client_info=fixture-client@0.0.0-fixture"),
        "client_info missing from pid file:\n{pids}"
    );
}

struct FailingSink;

impl FrameSink for FailingSink {
    fn push(&mut self, _frame: TurnFrame) -> Result<(), Refused> {
        Err(Refusal::Internal.into())
    }
}

#[tokio::test]
async fn prompt_dispatched_tracks_prompt_send_boundary() {
    let harness = Harness::new("echo 2 4").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    let mut collector = Collector::default();
    let preflight = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "unsupported".to_owned(),
                serde_json::json!({"type": "object"}),
            )),
            &mut collector,
        )
        .await
        .expect_err("structured shot is unsupported");
    assert_eq!(preflight.code, Refusal::Unsupported);
    assert!(!preflight.prompt_dispatched);
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut FailingSink,
        )
        .await
        .expect_err("sink failure after prompt dispatch");
    assert_eq!(error.code, Refusal::Internal);
    assert!(error.prompt_dispatched);
    session.close().await.expect("close");
}

#[tokio::test]
async fn multimodal_prompt_wires_acp_native_blocks_when_image_is_advertised() {
    let harness = Harness::new("caps image").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    let image = harness.cwd.join("shot.png");
    fs::write(&image, b"\x89PNG\r\n\x1a\nfixture").expect("write png");
    let notes = harness.cwd.join("notes.txt");
    let mut collector = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::multimodal([
                ContentBlock::text("look"),
                ContentBlock::image_base64("image/png", "AAAA"),
                ContentBlock::image_path(image.to_string_lossy().into_owned()),
                ContentBlock::file_ref(
                    notes.to_string_lossy().into_owned(),
                    Some("text/plain".to_owned()),
                ),
            ]),
            &mut collector,
        )
        .await
        .expect("multimodal ACP turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let prompts = harness.read_prompts();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["method"], "session/prompt");
    let blocks = prompts[0]["params"]["prompt"]
        .as_array()
        .expect("prompt blocks");
    assert_eq!(blocks.len(), 4);
    assert_eq!(
        blocks[0],
        serde_json::json!({"type": "text", "text": "look"})
    );
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["data"], "AAAA");
    assert_eq!(blocks[1]["mimeType"], "image/png");
    assert_eq!(blocks[2]["type"], "image");
    assert_eq!(blocks[2]["data"], "iVBORw0KGgpmaXh0dXJl");
    assert_eq!(blocks[2]["mimeType"], "image/png");
    assert_eq!(blocks[3]["type"], "resource_link");
    assert_eq!(blocks[3]["name"], "notes.txt");
    assert_eq!(blocks[3]["mimeType"], "text/plain");
    assert_eq!(blocks[3]["uri"], format!("file://{}", notes.display()));
    let refused = session
        .steer("redirect".to_owned())
        .await
        .expect_err("ACP steering is unsupported");
    assert_eq!(refused.code, Refusal::Unsupported);
    session.close().await.expect("close");
}

#[tokio::test]
async fn multimodal_image_is_refused_pre_send_without_acp_image_capability() {
    let harness = Harness::new("echo 1 1").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open session");
    let mut collector = Collector::default();
    let refused = session
        .turn(
            TurnRequest::multimodal([
                ContentBlock::text("look"),
                ContentBlock::image_base64("image/png", "AAAA"),
            ]),
            &mut collector,
        )
        .await
        .expect_err("unadvertised image must refuse");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(!refused.prompt_dispatched);
    assert!(harness.read_prompts().is_empty());
    session.close().await.expect("close");
}

#[tokio::test]
async fn rich_frames_and_usage_map_from_acp_updates() {
    let harness = Harness::new("rich").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open rich session");
    let mut collector = Collector::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "go".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect("rich turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let frames = collector.take();
    assert!(frames.iter().any(|frame| matches!(
        frame,
        TurnFrame::Plan { text } if text == "inspect\nfix"
    )));
    assert!(frames.iter().any(|frame| matches!(
        frame,
        TurnFrame::ToolCallUpdate {
            id,
            status: Some(ToolCallStatus::Running),
            ..
        } if id == "call-1"
    )));
    let completed = frames
        .iter()
        .find(|frame| {
            matches!(
                frame,
                TurnFrame::ToolCallUpdate {
                    id,
                    status: Some(ToolCallStatus::Completed),
                    ..
                } if id == "call-1"
            )
        })
        .expect("completed tool update");
    match completed {
        TurnFrame::ToolCallUpdate {
            output,
            is_error,
            exit_code,
            diff,
            ..
        } => {
            assert_eq!(output, r#"{"exitCode":0}"#);
            assert_eq!(*is_error, Some(false));
            assert_eq!(*exit_code, Some(0));
            let diff = diff.as_deref().expect("diff content");
            assert!(diff.contains("/tmp/fixture.rs"));
            assert!(diff.contains("-old line"));
            assert!(diff.contains("+new line"));
        }
        _ => unreachable!("matched completed tool update"),
    }
    let failed = frames
        .iter()
        .find(|frame| {
            matches!(
                frame,
                TurnFrame::ToolCallUpdate {
                    id,
                    status: Some(ToolCallStatus::Failed),
                    ..
                } if id == "call-2"
            )
        })
        .expect("failed tool update");
    match failed {
        TurnFrame::ToolCallUpdate {
            output,
            is_error,
            exit_code,
            diff,
            ..
        } => {
            assert_eq!(output, "term-1");
            assert_eq!(*is_error, Some(true));
            assert_eq!(*exit_code, None);
            assert_eq!(*diff, None);
        }
        _ => unreachable!("matched failed tool update"),
    }
    let usage = outcome.usage.expect("usage update recorded");
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(usage.output_tokens, 0);
    assert_eq!(usage.context_window_used, Some(1200));
    assert_eq!(usage.context_window_size, Some(8192));
    assert_eq!(usage.cost_usd, Some(0.25));
    session.close().await.expect("close rich session");
}

#[tokio::test]
async fn prompt_error_classifies_rate_limit_redacts_detail_and_keeps_exact_dispatch_state() {
    let harness = Harness::new("prompt-error").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .expect("open prompt-error session");
    let mut collector = Collector::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "limited".to_owned(),
            },
            &mut collector,
        )
        .await
        .expect_err("prompt error must refuse");
    assert_eq!(error.code, Refusal::RateLimited);
    assert!(error.prompt_dispatched);
    assert!(error.message.contains("rate limit exceeded"));
    assert!(error.source.is_none());
    for forbidden in ["sk-live-secret", "/Users/private", "API_KEY"] {
        assert!(!error.message.contains(forbidden), "leaked {forbidden}");
    }
    session.close().await.expect("close prompt-error session");
    drop(harness);

    let harness = Harness::new("caps reject-new").await;
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness.options(PermissionMode::DenyAll),
        )
        .await
        .map(|_| ())
        .expect_err("rejected session/new must refuse before dispatch");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(!error.prompt_dispatched);
}

#[tokio::test]
async fn reasoning_effort_without_model_uses_thought_level_config_option() {
    let harness = Harness::new("caps model-config thought-config").await;
    let session = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect("open with model-free reasoning effort");
    let requests = harness.read_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["method"], "session/new");
    assert_eq!(requests[1]["method"], "session/set_config_option");
    assert_eq!(requests[1]["params"]["configId"], "thought-sel");
    assert_eq!(requests[1]["params"]["value"], "high");
    session.close().await.expect("close");

    harness.set_plan("caps");
    let error = harness
        .driver
        .open(
            &harness.runtime,
            &harness.registry,
            harness
                .options(PermissionMode::DenyAll)
                .with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .err()
        .expect("undeclared thought level config option must refuse");
    assert_eq!(error.code, Refusal::Unsupported);
}

#[tokio::test]
async fn reasoning_effort_accepts_off_none_low_at_open_and_set_model() {
    let harness = Harness::new("caps model-config thought-config").await;
    for effort in ["off", "none", "low"] {
        let session = harness
            .driver
            .open(
                &harness.runtime,
                &harness.registry,
                harness.options(PermissionMode::DenyAll).with_model(Some(
                    ModelSelection::new("fixture-model-a")
                        .with_reasoning_effort(Some(effort.to_owned())),
                )),
            )
            .await
            .unwrap_or_else(|error| panic!("open with effort {effort}: {error:?}"));
        let requests = harness.read_requests();
        let last = requests.last().expect("thought level request");
        assert_eq!(last["method"], "session/set_config_option");
        assert_eq!(last["params"]["configId"], "thought-sel");
        assert_eq!(last["params"]["value"], effort);
        session
            .set_model(
                ModelSelection::new("fixture-model-b")
                    .with_reasoning_effort(Some(effort.to_owned())),
            )
            .await
            .unwrap_or_else(|error| panic!("set_model effort {effort}: {error:?}"));
        let requests = harness.read_requests();
        let last = requests.last().expect("set_model thought request");
        assert_eq!(last["params"]["configId"], "thought-sel");
        assert_eq!(last["params"]["value"], effort);
        session.close().await.expect("close effort session");
    }
}
