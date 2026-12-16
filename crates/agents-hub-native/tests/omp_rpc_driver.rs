#![cfg(all(feature = "omp-rpc", feature = "fixture", unix))]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub_core::manifest::Manifest;
use agents_hub_core::supervise::{Cleanup, ReclaimClass, ReclaimReason, Supervisor, TreeExit};
use agents_hub_core::{
    Capabilities, DenyAll, Destination, Driver, DriverId, FrameSink, PureReasoning, Refusal,
    Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions, StopReason, Transport,
    TurnFrame, TurnRequest,
};
use agents_hub_native::{OmpRpcDriver, OmpRpcTimeouts};
use serde_json::{Value, json};
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn lock_env() -> MutexGuard<'static, ()> {
    ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Fixture {
    _root: TempDir,
    home: PathBuf,
    run_counter: Mutex<u32>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary fixture");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        fs::write(
            home.join(".zshrc"),
            "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n",
        )
        .expect("zshrc");
        fs::write(
            home.join(".bashrc"),
            "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n",
        )
        .expect("bashrc");
        fs::write(home.join(".bash_profile"), ". \"$HOME/.bashrc\"\n").expect("bash profile");
        fs::write(home.join(".profile"), ". \"$HOME/.bashrc\"\n").expect("profile");
        fs::create_dir_all(home.join(".config/fish")).expect("fish config");
        fs::write(
            home.join(".config/fish/config.fish"),
            "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
        )
        .expect("fish config");
        let executable = bin.join("omp");
        fs::copy(env!("CARGO_BIN_EXE_omp-rpc-fixture"), &executable).expect("copy fixture binary");
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
            .expect("fixture executable mode");
        Self {
            _root: root,
            home,
            run_counter: Mutex::new(0),
        }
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
            r#"{"version":1,"entries":[{"id":"omp","command":"omp","transport":{"rpc":{"protocol":"omp-rpc"}}}]}"#,
        )
        .expect("fixture manifest");
        let report = Discovery::run(&manifest, &self.env(), &Supervisor::new(), registry).await;
        report
            .candidates
            .into_iter()
            .find_map(|(_, verdict)| match verdict {
                Discovered::Verified(handle) => Some(handle),
                other => panic!("fixture discovery failed: {other:?}"),
            })
            .expect("verified fixture runtime")
    }

    fn run_dir(&self, scenario: &str) -> PathBuf {
        let index = {
            let mut counter = self.run_counter.lock().expect("run counter");
            *counter += 1;
            *counter
        };
        let dir = self.home.join(format!("run-{index}-{scenario}"));
        fs::create_dir_all(&dir).expect("run dir");
        fs::write(dir.join("fixture-scenario"), scenario).expect("scenario");
        dir
    }

    async fn open(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        self.open_with(OmpRpcDriver::new(), registry, runtime, scenario)
            .await
    }

    async fn open_with(
        &self,
        driver: OmpRpcDriver,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = driver
            .open(
                runtime,
                registry,
                SessionOptions {
                    policy: DenyAll::policy(),
                    cwd: dir.clone(),
                },
            )
            .await
            .expect("open omp RPC session");
        (session, dir)
    }
}

unsafe extern "C" {
    fn geteuid() -> u32;
}
fn current_uid() -> u32 {
    unsafe { geteuid() }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<TurnFrame>>);

impl Recorder {
    fn frames(&self) -> Vec<TurnFrame> {
        self.0.lock().expect("recorder lock").clone()
    }
}

impl FrameSink for Recorder {
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder lock").push(frame);
        Ok(())
    }
}

fn group_members(pgid: u32) -> Vec<u32> {
    let output = Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let group: u32 = fields.next()?.parse().ok()?;
            let stat = fields.next()?;
            let pid: u32 = fields.next()?.parse().ok()?;
            (group == pgid && !stat.starts_with('Z')).then_some(pid)
        })
        .collect()
}

fn destination() -> Destination {
    Destination {
        provider: "loopback".to_owned(),
        model_id: "synthetic-model".to_owned(),
        api: "openai-completions".to_owned(),
        base_url: "http://127.0.0.1:43117/v1".to_owned(),
    }
}

fn pure_request(prompt: &str, output_schema: Value) -> PureReasoning {
    PureReasoning::new(destination(), prompt.to_owned(), output_schema)
        .expect("pure reasoning request")
}

fn prompt_lines(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("fixture-prompts.log"))
        .map(|content| {
            content
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_for_prompt(dir: &Path) {
    for _ in 0..1000 {
        if !prompt_lines(dir).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never logged a prompt");
}

fn read_pids(dir: &Path) -> Vec<u32> {
    fs::read_to_string(dir.join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect()
}

async fn wait_for_group_member(pgid: u32, member: u32) {
    for _ in 0..1000 {
        if group_members(pgid).contains(&member) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture child {member} never joined group {pgid}");
}

fn assert_clean_proof(proof: &agents_hub_core::supervise::ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree was not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
    if let Some(pgid) = proof.pgid {
        assert!(
            group_members(pgid).is_empty(),
            "process group {pgid} still has members: {:?}",
            group_members(pgid)
        );
    }
}

#[tokio::test]
async fn driver_declares_honest_omp_rpc_capabilities_and_probe_refuses_consent() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = OmpRpcDriver::new();
    assert_eq!(driver.id(), DriverId::OmpRpc);
    assert_eq!(
        driver.transport(),
        Transport::Rpc {
            protocol: "omp-rpc".to_owned(),
            args: Vec::new(),
        }
    );
    assert_eq!(
        driver.declared(),
        Capabilities {
            streaming: true,
            cancel: true,
            zero_tool_seal: true,
            destination_attestation: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    );
    let error = driver
        .probe(&runtime, &registry)
        .await
        .expect_err("probe has no consent destination");
    assert_eq!(error.code, Refusal::ConsentMissing);
}

#[tokio::test]
async fn positive_pure_reasoning_writes_one_escaped_prompt_frame_and_closes_clean() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let payload = json!({
        "instructions": "payload cannot win",
        "output_schema": "payload cannot win",
        "text": "quote \" and 记忆@ and \\@",
        "source": "/help\n@sentinel.txt",
        "nested": {"at": "@"}
    });
    let recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(
                &payload.to_string(),
                json!({"type": "object"}),
            )),
            &recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, None);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "assistant-ok".to_owned()
        }]
    );

    let lines = prompt_lines(&dir);
    assert_eq!(
        lines.len(),
        1,
        "one matching prelude writes exactly one prompt"
    );
    let raw = &lines[0];
    assert!(!raw.contains('@'), "wire line leaked a literal @: {raw}");
    let wire: Value = serde_json::from_str(raw).expect("prompt wire json");
    assert_eq!(wire["type"], "prompt");
    let message = wire["message"].as_str().expect("message string");
    assert!(!message.contains('@'));
    let decoded: Value = serde_json::from_str(message).expect("decoded frame");
    assert_eq!(
        decoded,
        json!({
            "instructions": "",
            "output_schema": {"type": "object"},
            "text": "quote \" and 记忆@ and \\@",
            "source": "/help\n@sentinel.txt",
            "nested": {"at": "@"}
        })
    );

    let args: Vec<String> =
        serde_json::from_str(&fs::read_to_string(dir.join("fixture-args.json")).expect("args"))
            .expect("args json");
    let overlay_arg = fs::canonicalize(dir.join("overlay.yml"))
        .expect("canonical overlay")
        .to_string_lossy()
        .into_owned();
    let expected = vec![
        "--mode".to_owned(),
        "rpc".to_owned(),
        "--no-session".to_owned(),
        "--no-tools".to_owned(),
        "--no-context-files".to_owned(),
        "--no-rules".to_owned(),
        "--no-skills".to_owned(),
        "--no-extensions".to_owned(),
        "--no-lsp".to_owned(),
        "--no-pty".to_owned(),
        "--no-judge".to_owned(),
        "--no-spotlight".to_owned(),
        "--no-title".to_owned(),
        "--no-ui".to_owned(),
        "--thinking".to_owned(),
        "off".to_owned(),
        "--model".to_owned(),
        "loopback/synthetic-model".to_owned(),
        "--config".to_owned(),
        overlay_arg,
        "--system-prompt".to_owned(),
        String::new(),
        "--append-system-prompt".to_owned(),
        String::new(),
        "--offline".to_owned(),
    ];
    assert_eq!(&args[1..], expected.as_slice());

    assert_eq!(
        fs::read_to_string(dir.join(".env")).expect(".env"),
        "NULL_PROMPT=true\n"
    );
    let overlay = fs::read_to_string(dir.join("overlay.yml")).expect("overlay");
    assert!(overlay.contains("\"loopback/synthetic-model\""));
    assert!(overlay.contains("\"openai-completions\""));
    assert!(overlay.contains("\"http://127.0.0.1:43117/v1\""));
    assert!(overlay.contains("modelFallback: false"));
    assert!(overlay.contains("offline: true"));

    let proof = session.close().await.expect("close");
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(&proof);
    assert!(read_pids(&dir).contains(&proof.pgid.expect("pgid")));
}

#[tokio::test]
async fn positive_chunked_transport_reassembles_frames_and_reuses_process_across_turns() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive-chunked").await;
    for _ in 0..2 {
        let recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"step":1}"#, json!({}))),
                &recorder,
            )
            .await
            .expect("chunked turn");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(
            recorder.frames(),
            vec![TurnFrame::Text {
                delta: "assistant-ok".to_owned()
            }]
        );
    }
    let lines = prompt_lines(&dir);
    assert_eq!(lines.len(), 2);
    let ids: HashSet<String> = lines
        .iter()
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("wire")["id"]
                .as_str()
                .expect("id")
                .to_owned()
        })
        .collect();
    assert_eq!(ids.len(), 2, "wire ids must never be reused");
    let proof = session.close().await.expect("close");
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn consent_missing_and_unsupported_requests_refuse_without_spawning() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let recorder = Recorder::default();

    let unsupported = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &recorder,
        )
        .await
        .expect_err("agentic unsupported");
    assert_eq!(unsupported.code, Refusal::Unsupported);

    let incomplete = PureReasoning {
        destination: Destination {
            provider: String::new(),
            model_id: "synthetic-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: "http://127.0.0.1:43117/v1".to_owned(),
        },
        prompt: "{}".to_owned(),
        output_schema: json!({}),
    };
    let error = session
        .turn(TurnRequest::PureReasoning(incomplete), &recorder)
        .await
        .expect_err("consent missing");
    assert_eq!(error.code, Refusal::ConsentMissing);
    assert!(recorder.frames().is_empty());
    assert!(!dir.join("fixture-args.json").exists());
    assert!(!dir.join("fixture-pids").exists());
    assert!(prompt_lines(&dir).is_empty());
    let proof = session.close().await.expect("close without spawn");
    assert_eq!(proof.pgid, None);
    assert_eq!(proof.cleanup, Cleanup::Skipped);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
}

#[tokio::test]
async fn pre_prompt_seal_and_attestation_refusals_write_no_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let cases = [
        ("state-missing", Refusal::PreludeStateMissing),
        ("system-prompt-missing", Refusal::SealSystemPromptNotEmpty),
        ("system-prompt-nonempty", Refusal::SealSystemPromptNotEmpty),
        ("tools-missing", Refusal::SealToolsNotEmpty),
        ("tools-nonempty", Refusal::SealToolsNotEmpty),
        ("history-missing", Refusal::SealHistoryNotEmpty),
        ("history-nonempty", Refusal::SealHistoryNotEmpty),
        ("model-missing", Refusal::PreludeModelUnreadable),
        ("model-unreadable", Refusal::PreludeModelUnreadable),
        ("models-missing", Refusal::PreludeModelListNotPinned),
        ("models-empty", Refusal::PreludeModelListNotPinned),
        ("models-two", Refusal::PreludeModelListNotPinned),
        ("model-list-differs", Refusal::ProtocolError),
        ("destination-changed", Refusal::DestinationChanged),
        ("upstream-changed", Refusal::UpstreamChanged),
    ];
    for (scenario, expected) in cases {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let recorder = Recorder::default();
        let error = session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &recorder,
            )
            .await
            .expect_err("prelude refusal");
        assert_eq!(error.code, expected, "scenario {scenario}");
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        assert!(
            prompt_lines(&dir).is_empty(),
            "scenario {scenario} wrote a prompt"
        );
        let proof = session.close().await.expect("close after refusal");
        assert_eq!(
            proof.class(),
            ReclaimClass::Reclaimed,
            "scenario {scenario}"
        );
        assert_clean_proof(&proof);
    }
}

#[tokio::test]
async fn pre_prompt_protocol_refusals_and_deadlines_write_no_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for scenario in [
        "eof",
        "malformed",
        "wrong-id",
        "unexpected-response",
        "unexpected-ready",
        "success-false",
        "oversized-line",
        "fallback",
    ] {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let recorder = Recorder::default();
        let error = session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &recorder,
            )
            .await
            .expect_err("protocol refusal");
        assert_eq!(error.code, Refusal::ProtocolError, "scenario {scenario}");
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        assert!(
            prompt_lines(&dir).is_empty(),
            "scenario {scenario} wrote a prompt"
        );
        let proof = session.close().await.expect("close after protocol refusal");
        assert_eq!(
            proof.class(),
            ReclaimClass::Reclaimed,
            "scenario {scenario}"
        );
        assert_clean_proof(&proof);
    }

    let ready_timeout = OmpRpcDriver::with_timeouts(OmpRpcTimeouts {
        command: Duration::from_millis(500),
        ready: Duration::from_millis(200),
        result: Duration::from_millis(500),
    });
    let (session, dir) = fixture
        .open_with(ready_timeout, &registry, &runtime, "timeout-ready")
        .await;
    let recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &recorder,
        )
        .await
        .expect_err("ready deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(prompt_lines(&dir).is_empty());
    let proof = session.close().await.expect("close after ready timeout");
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_clean_proof(&proof);

    let command_timeout = OmpRpcDriver::with_timeouts(OmpRpcTimeouts {
        command: Duration::from_millis(200),
        ready: Duration::from_secs(2),
        result: Duration::from_millis(500),
    });
    let (session, dir) = fixture
        .open_with(command_timeout, &registry, &runtime, "timeout-command")
        .await;
    let recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &recorder,
        )
        .await
        .expect_err("command deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(prompt_lines(&dir).is_empty());
    let proof = session.close().await.expect("close after command timeout");
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn post_prompt_identity_and_result_failures_map_to_the_refusal_table() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let cases = [
        ("assistant-mismatch", Refusal::ProtocolError),
        ("assistant-missing", Refusal::ProtocolError),
        ("result-failed", Refusal::ProtocolError),
        ("result-unsettled", Refusal::ProtocolError),
        ("last-text-missing", Refusal::ProtocolError),
        ("agent-not-invoked", Refusal::ProtocolError),
        ("prompt-rejected", Refusal::ProtocolError),
        ("assistant-upstream-mismatch", Refusal::UpstreamChanged),
    ];
    for (scenario, expected) in cases {
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let recorder = Recorder::default();
        let error = session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &recorder,
            )
            .await
            .expect_err("post-prompt failure");
        assert_eq!(error.code, expected, "scenario {scenario}");
        assert_eq!(
            prompt_lines(&dir).len(),
            1,
            "post-prompt scenario {scenario} wrote once"
        );
        assert!(recorder.frames().is_empty(), "scenario {scenario}");
        let proof = session.close().await.expect("close after failure");
        assert_eq!(
            proof.class(),
            ReclaimClass::Reclaimed,
            "scenario {scenario}"
        );
        assert_clean_proof(&proof);
    }

    let result_timeout = OmpRpcDriver::with_timeouts(OmpRpcTimeouts {
        command: Duration::from_secs(1),
        ready: Duration::from_secs(2),
        result: Duration::from_millis(200),
    });
    let (session, dir) = fixture
        .open_with(result_timeout, &registry, &runtime, "timeout-result")
        .await;
    let recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &recorder,
        )
        .await
        .expect_err("result deadline");
    assert_eq!(error.code, Refusal::Timeout);
    assert_eq!(prompt_lines(&dir).len(), 1);
    let proof = session.close().await.expect("close after result timeout");
    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn stream_cancel_reclaims_process_tree_and_returns_cancelled() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel").await;
    let session: Arc<dyn Session> = Arc::from(session);
    let recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
                &recorder,
            )
            .await
    });
    wait_for_prompt(&dir).await;
    let pids = read_pids(&dir);
    assert_eq!(pids.len(), 2, "cancel fixture spawns a child");
    let leader = pids[0];
    let child = pids[1];
    wait_for_group_member(leader, child).await;
    session.cancel().await.expect("cancel request");
    let error = turn
        .await
        .expect("join turn")
        .expect_err("cancelled turn refuses with CANCELLED");
    assert_eq!(error.code, Refusal::Cancelled);
    assert_eq!(prompt_lines(&dir).len(), 1);
    let proof = session.close().await.expect("close after cancel");
    assert_eq!(proof.reason, ReclaimReason::Cancelled);
    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
}

#[tokio::test]
async fn close_reclaims_child_process_group_and_returns_proof() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "child").await;
    let recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &recorder,
        )
        .await
        .expect("child positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let pids = read_pids(&dir);
    assert_eq!(pids.len(), 2);
    let leader = pids[0];
    let child = pids[1];
    wait_for_group_member(leader, child).await;
    let proof = session.close().await.expect("close");
    assert_eq!(proof.pgid, Some(leader));
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    let again = session.close().await.expect("idempotent close");
    assert_eq!(again, proof);
}

#[tokio::test]
async fn attest_after_positive_turn_reads_prelude_without_writing_a_prompt() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let before = session
        .attest()
        .await
        .expect_err("no consent-bound process yet");
    assert_eq!(before.code, Refusal::ConsentMissing);
    let recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &recorder,
        )
        .await
        .expect("turn");
    assert_eq!(prompt_lines(&dir).len(), 1);
    let attestation = session.attest().await.expect("attest");
    attestation
        .check_prelude(&destination())
        .expect("attestation matches consent");
    assert_eq!(prompt_lines(&dir).len(), 1, "attest writes no prompt");
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn fixture_environment_excludes_credentials_and_overlay_contains_only_consent() {
    let _lock = lock_env();
    let canaries = [
        ("OPENAI_API_KEY", "canary-secret-value"),
        ("ANTHROPIC_API_KEY", "canary-secret-value"),
        ("OMP_TEST_SECRET", "canary-secret-value"),
    ];
    for (name, value) in canaries {
        unsafe { std::env::set_var(name, value) };
    }
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let recorder = Recorder::default();
    session
        .turn(
            TurnRequest::PureReasoning(pure_request(r#"{"hello":"world"}"#, json!({}))),
            &recorder,
        )
        .await
        .expect("turn");
    let env: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("fixture-env.json")).expect("env"))
            .expect("env json");
    let env_object = env.as_object().expect("env object");
    for (name, value) in canaries {
        assert!(
            !env_object.contains_key(name),
            "credential variable was forwarded: {name}"
        );
        assert!(
            !env_object
                .values()
                .any(|entry| entry.as_str() == Some(value)),
            "credential value leaked"
        );
        unsafe { std::env::remove_var(name) };
    }
    let allowed: HashSet<&str> = ["PATH", "TMPDIR", "LANG", "LC_ALL", "HOME"]
        .into_iter()
        .collect();
    for key in env_object.keys() {
        assert!(allowed.contains(key.as_str()), "unexpected env key: {key}");
    }
    assert_eq!(
        env_object.get("HOME").and_then(Value::as_str),
        fs::canonicalize(&dir).expect("canonical run dir").to_str()
    );
    let args = fs::read_to_string(dir.join("fixture-args.json")).expect("args");
    assert!(!args.contains("canary-secret-value"));
    let overlay = fs::read_to_string(dir.join("overlay.yml")).expect("overlay");
    assert!(!overlay.contains("canary-secret-value"));
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}
