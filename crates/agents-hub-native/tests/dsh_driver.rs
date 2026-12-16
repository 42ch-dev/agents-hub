#![cfg(all(feature = "dsh", feature = "fixture", unix))]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub_core::manifest::Manifest;
use agents_hub_core::supervise::{Cleanup, ReclaimProof, Supervisor, TreeExit};
use agents_hub_core::{
    Capabilities, DenyAll, Driver, DriverId, FrameSink, Refusal, Refused, RuntimeHandle,
    RuntimeRegistry, Sdk, Session, SessionOptions, StopReason, Transport, TurnFrame, TurnRequest,
};
use agents_hub_native::{DshDriver, DshTimeouts};
use serde_json::{Value, json};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn lock_env() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Fixture {
    _root: TempDir,
    home: PathBuf,
    counter: Mutex<u32>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary fixture");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        for name in [".zshrc", ".bashrc", ".profile"] {
            fs::write(home.join(name), "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n").expect("shell rc");
        }
        fs::write(home.join(".bash_profile"), ". \"$HOME/.bashrc\"\n").expect("bash profile");
        fs::create_dir_all(home.join(".config/fish")).expect("fish config");
        fs::write(home.join(".config/fish/config.fish"), "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n").expect("fish config");
        let executable = bin.join("dsh");
        fs::copy(env!("CARGO_BIN_EXE_dsh-fixture"), &executable).expect("copy fixture");
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("mode");
        Self { _root: root, home, counter: Mutex::new(0) }
    }

    fn env(&self) -> ProbeEnv {
        ProbeEnv {
            shell: PathBuf::from("/bin/zsh"),
            home: self.home.clone(),
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: HashMap::new(),
        }
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> RuntimeHandle {
        let manifest = Manifest::parse(
            r#"{"version":1,"entries":[{"id":"dsh","command":"dsh","transport":{"native_sdk":{"sdk":"dsh","args":["--profile","sdk"]}}}]}"#,
        ).expect("manifest");
        let report = Discovery::run(&manifest, &self.env(), &Supervisor::new(), registry).await;
        report.candidates.into_iter().find_map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => Some(handle),
            other => panic!("fixture discovery failed: {other:?}"),
        }).expect("verified runtime")
    }

    fn run_dir(&self, scenario: &str) -> PathBuf {
        let index = {
            let mut counter = self.counter.lock().expect("counter");
            *counter += 1;
            *counter
        };
        let dir = self.home.join(format!("run-{index}-{scenario}"));
        fs::create_dir_all(&dir).expect("run dir");
        fs::write(dir.join("fixture-scenario"), scenario).expect("scenario");
        dir
    }

    async fn open(&self, registry: &RuntimeRegistry, runtime: &RuntimeHandle, scenario: &str) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = DshDriver::default().open(runtime, registry, SessionOptions { policy: DenyAll::policy(), cwd: dir.clone() }).await.expect("open DSH session");
        (session, dir)
    }
}

unsafe extern "C" { fn geteuid() -> u32; }
fn current_uid() -> u32 { unsafe { geteuid() } }

#[derive(Default)]
struct Recorder(Mutex<Vec<TurnFrame>>);
impl Recorder {
    fn frames(&self) -> Vec<TurnFrame> { self.0.lock().expect("recorder").clone() }
}
impl FrameSink for Recorder {
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder").push(frame);
        Ok(())
    }
}

fn fixture_pids(dir: &Path) -> Vec<u32> {
    fs::read_to_string(dir.join("fixture-pids")).expect("pids").split_whitespace().filter_map(|value| value.parse().ok()).collect()
}

fn prompt_lines(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("fixture-prompts.log")).unwrap_or_default().lines().filter(|line| !line.is_empty()).map(str::to_owned).collect()
}

fn group_members(pgid: u32) -> Vec<u32> {
    let output = Command::new("/bin/ps").args(["-axo", "pgid=,stat=,pid="]).output().expect("ps");
    String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let group: u32 = fields.next()?.parse().ok()?;
        let stat = fields.next()?;
        let pid: u32 = fields.next()?.parse().ok()?;
        (group == pgid && !stat.starts_with('Z')).then_some(pid)
    }).collect()
}

async fn assert_no_group_members(pgid: u32) {
    for _ in 0..500 {
        if group_members(pgid).is_empty() { return; }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture process group {pgid} survived");
}

fn assert_clean_proof(proof: &ReclaimProof) {
    assert!(matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly), "tree not reclaimed: {proof:?}");
    assert!(matches!(proof.cleanup, Cleanup::Done { .. }), "cleanup failed: {proof:?}");
}

async fn wait_for_file(path: &Path) {
    for _ in 0..1000 {
        if path.exists() { return; }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never wrote {path:?}");
}

async fn wait_for_pids(dir: &Path) -> Vec<u32> {
    wait_for_file(&dir.join("fixture-pids")).await;
    fixture_pids(dir)
}

fn short_driver(admission: Duration) -> DshDriver {
    DshDriver::with_timeouts(DshTimeouts { admission })
}

#[tokio::test]
async fn declares_honest_capabilities_and_probe_reclaims() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = DshDriver::default();
    assert_eq!(driver.id(), DriverId::Dsh);
    assert_eq!(driver.transport(), Transport::NativeSdk { sdk: Sdk::Dsh, args: vec!["--profile".into(), "sdk".into()] });
    let expected = Capabilities { streaming: true, cancel: true, zero_tool_seal: false, destination_attestation: false, permission_policy: false, mcp_injection: false, resume: false };
    assert_eq!(driver.declared(), expected);
    let report = driver.probe(&runtime, &registry).await.expect("probe");
    assert_eq!(report.negotiated, expected);
}

#[tokio::test]
async fn positive_and_delayed_turns_stream_mapped_frames_with_clean_env() {
    let _lock = lock_env();
    for scenario in ["ready-before-poll", "delayed-ready"] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let recorder = Recorder::default();
        let outcome = session.turn(TurnRequest::Agentic { prompt: "hello".into() }, &recorder).await.unwrap_or_else(|error| panic!("turn failed: {error:?}; dir={dir:?}"));
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(recorder.frames().len(), 5, "mapped text, thought, tool and tool update frames");
        assert_eq!(prompt_lines(&dir).len(), 1);
        let env: Value = serde_json::from_str(&fs::read_to_string(dir.join("fixture-env.json")).expect("env")).expect("json");
        assert_eq!(env.as_object().expect("env object").keys().collect::<Vec<_>>(), vec!["DSH_ATTEMPT_DIR", "DSH_ATTEMPT_ID", "DSH_HOME", "HOME", "PATH", "TMPDIR"]);
        assert!(!env.to_string().contains("DEEPSEEK_API_KEY"));
        let pids = wait_for_pids(&dir).await;
        assert_eq!(pids.len(), 1);
        let proof = session.close().await.expect("close");
        assert_clean_proof(&proof);
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn carrier_refusals_never_write_prompt_and_preserve_reclaim_proof() {
    let _lock = lock_env();
    for (scenario, expected) in [
        ("server-only", Refusal::Timeout),
        ("client-only", Refusal::Timeout),
        ("closed-before-ready", Refusal::CapabilityUnproven),
        ("closed-after-ready", Refusal::CapabilityUnproven),
        ("wrong-attempt", Refusal::CapabilityUnproven),
        ("wrong-server", Refusal::CapabilityUnproven),
        ("wrong-protocol", Refusal::CapabilityUnproven),
        ("wrong-roster", Refusal::CapabilityUnproven),
        ("partial-receipt", Refusal::ProtocolError),
        ("missing-landing", Refusal::ProtocolError),
        ("late-receipt", Refusal::Timeout),
    ] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir(scenario);
        let session = short_driver(Duration::from_millis(250)).open_concrete(&runtime, &registry, SessionOptions { policy: DenyAll::policy(), cwd: dir.clone() }).await.expect("open");
        wait_for_pids(&dir).await;
        let recorder = Recorder::default();
        let error = tokio::time::timeout(Duration::from_secs(3), session.turn(TurnRequest::Agentic { prompt: "must not be sent".into() }, &recorder)).await.expect("bounded").expect_err("carrier refusal");
        assert_eq!(error.code, expected, "scenario {scenario}: {error}");
        assert!(prompt_lines(&dir).is_empty(), "scenario {scenario} wrote a prompt");
        assert!(recorder.frames().is_empty());
        let pids = fixture_pids(&dir);
        assert_clean_proof(&session.close().await.expect("close"));
        assert_clean_proof(&session.reclaim_proof().await.expect("retained proof"));
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn protocol_and_failure_paths_reclaim_without_orphans() {
    let _lock = lock_env();
    for scenario in ["wrong-identity", "wrong-event-shape", "wrong-prompt-shape", "malformed-frame", "eof"] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir(scenario);
        let session = DshDriver::default().open_concrete(&runtime, &registry, SessionOptions { policy: DenyAll::policy(), cwd: dir.clone() }).await.expect("open");
        let recorder = Recorder::default();
        let result = tokio::time::timeout(Duration::from_secs(3), session.turn(TurnRequest::Agentic { prompt: "trigger".into() }, &recorder)).await.unwrap_or_else(|_| panic!("scenario {scenario} exceeded turn deadline"));
        let error = match result {
            Err(error) => error,
            Ok(outcome) => panic!("scenario {scenario} unexpectedly succeeded: {outcome:?}"),
        };
        assert_eq!(error.code, Refusal::ProtocolError, "scenario {scenario}: {error}");
        assert_clean_proof(&session.close().await.expect("close"));
        assert_clean_proof(&session.reclaim_proof().await.expect("proof"));
        let pids = wait_for_pids(&dir).await;
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn cancel_while_waiting_reclaims_tree_and_can_cancel_stream() {
    let _lock = lock_env();
    for scenario in ["cancel-waiting", "cancel-stream"] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir(scenario);
        let session = short_driver(Duration::from_secs(10)).open_concrete(&runtime, &registry, SessionOptions { policy: DenyAll::policy(), cwd: dir.clone() }).await.expect("open");
        let session = Arc::new(session);
        let recorder = Recorder::default();
        let turn_session = session.clone();
        let turn = tokio::spawn(async move { turn_session.turn(TurnRequest::Agentic { prompt: "cancel me".into() }, &recorder).await });
        wait_for_pids(&dir).await;
        if scenario == "cancel-stream" {
            wait_for_file(&dir.join("prompt-received")).await;
        }
        session.cancel().await.expect("cancel");
        let outcome = turn.await.expect("join").expect("cancelled outcome");
        assert_eq!(outcome.stop, StopReason::Cancelled);
        if scenario == "cancel-waiting" { assert!(prompt_lines(&dir).is_empty()); }
        let pids = wait_for_pids(&dir).await;
        assert_eq!(pids.len(), 2, "leader and child: {pids:?}");
        assert_clean_proof(&session.close().await.expect("close"));
        assert_clean_proof(&session.reclaim_proof().await.expect("proof"));
        assert_no_group_members(pids[0]).await;
    }
}

#[tokio::test]
async fn stalled_read_can_be_cancelled_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("stalled-read");
    let session = short_driver(Duration::from_secs(10)).open_concrete(&runtime, &registry, SessionOptions { policy: DenyAll::policy(), cwd: dir.clone() }).await.expect("open");
    wait_for_pids(&dir).await;
    let session = Arc::new(session);
    let recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move { turn_session.turn(TurnRequest::Agentic { prompt: "stall".into() }, &recorder).await });
    wait_for_file(&dir.join("fixture-prompts.log")).await;
    session.cancel().await.expect("cancel");
    let outcome = turn.await.expect("join").expect("cancelled outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert_clean_proof(&session.close().await.expect("close"));
    assert_no_group_members(fixture_pids(&dir)[0]).await;
}

#[tokio::test]
async fn pure_reasoning_and_missing_runtime_refuse_without_disturbing_session() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _) = fixture.open(&registry, &runtime, "positive").await;
    assert_eq!(session.attest().await.expect_err("attestation").code, Refusal::Unsupported);
    let pure = agents_hub_core::PureReasoning::new(
        agents_hub_core::Destination { provider: "p".into(), model_id: "m".into(), api: "openai-completions".into(), base_url: "http://127.0.0.1/v1".into() },
        "{}".into(), json!({"type": "object"}),
    ).expect("pure");
    let recorder = Recorder::default();
    assert_eq!(session.turn(TurnRequest::PureReasoning(pure), &recorder).await.expect_err("pure").code, Refusal::Unsupported);
    assert_eq!(session.turn(TurnRequest::Agentic { prompt: "alive".into() }, &recorder).await.expect("alive").stop, StopReason::EndTurn);
    session.close().await.expect("close");
    let error = match DshDriver::default().open(&RuntimeHandle::mint(), &registry, SessionOptions { policy: DenyAll::policy(), cwd: fixture.home.clone() }).await {
        Ok(_) => panic!("unknown runtime opened"),
        Err(error) => error,
    };
    assert_eq!(error.code, Refusal::UnknownRuntime);
}
