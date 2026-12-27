#![cfg(unix)]
// Tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{
    ApprovalReply, Recorder, ScriptedApprovalHandler, assert_error_chain_redacted,
    assert_no_group_members, current_uid, lock_env, wait_for_file,
};

use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::ClaudeDriver;
use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalKind, ApprovalRequest, Capabilities,
    CapabilitySupport, CapabilitySupportSet, ContentBlock, Destination, Driver, DriverId,
    HostAuthStatus, McpServer, McpTransport, ModelSelection, PermissionMode, ProfileBinding,
    PureReasoning, PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry,
    SandboxPolicy, Sdk, Session, SessionOptions, SessionProfile, StopReason, ToolCallStatus,
    Transport, TurnFrame, TurnRequest, Usage, VerifiedRuntime,
};
use agents_hub_dev::supervise::{Cleanup, ReclaimProof, TreeExit};
use serde_json::{Value, json};
use tempfile::TempDir;

fn private_mcp_config_dirs() -> Vec<PathBuf> {
    let prefix = format!("claude-mcp-{}-", std::process::id());
    let mut dirs: Vec<PathBuf> = fs::read_dir(std::env::temp_dir())
        .expect("temp dir")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        })
        .collect();
    dirs.sort();
    dirs
}

struct HostEnv {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl HostEnv {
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
        let executable = bin.join("claude");
        if fs::hard_link(env!("CARGO_BIN_EXE_claude-fixture"), &executable).is_err() {
            fs::copy(env!("CARGO_BIN_EXE_claude-fixture"), &executable)
                .expect("copy fixture binary");
        }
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
        let mut env = std::collections::HashMap::new();
        env.insert(
            "PATH".to_owned(),
            format!("{}/bin:/usr/bin:/bin", self.home.display()),
        );
        ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            self.home.clone(),
            current_uid(),
            Duration::from_secs(5),
            env,
        )
    }

    async fn discover(&self, registry: &RuntimeRegistry) -> RuntimeHandle {
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"claude","command":"claude","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"native_sdk":{"sdk":"claude"}}}]}]}"#,
        )
        .expect("fixture manifest");
        let report = Discovery::run(&manifest, &self.env(), registry).await;
        report
            .candidates
            .into_iter()
            .map(|(_, verdict)| match verdict {
                Discovered::Verified(handle) => handle,
                other => panic!("fixture discovery failed: {other:?}"),
            })
            .next()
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
        let dir = self.run_dir(scenario);
        let session = ClaudeDriver
            .open(
                runtime,
                registry,
                SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .expect("open claude session");
        (session, dir)
    }
}

fn fixture_pids(dir: &Path) -> Vec<u32> {
    fs::read_to_string(dir.join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect()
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

async fn wait_for_json_file(path: &Path) -> Value {
    for _ in 0..1000 {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(value) = serde_json::from_str(&text)
        {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never wrote complete JSON to {path:?}");
}

fn assert_clean_proof(proof: &ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree was not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
}

fn destination() -> Destination {
    Destination::new(
        "loopback".to_owned(),
        "fixture-model".to_owned(),
        "openai-completions".to_owned(),
        "http://127.0.0.1:43117/v1".to_owned(),
    )
}

#[tokio::test]
async fn declares_honest_capabilities_and_probe_reclaims_cleanly() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = ClaudeDriver;
    assert_eq!(driver.id(), DriverId::Claude);
    assert_eq!(
        driver.transport(),
        Transport::NativeSdk {
            sdk: Sdk::Claude,
            args: Vec::new(),
        }
    );
    let expected = Capabilities {
        streaming: true,
        cancel: true,
        permission_policy: true,
        mcp_injection: true,
        resume: true,
    };
    assert_eq!(driver.declared(), expected);
    let support = CapabilitySupportSet {
        streaming: CapabilitySupport::Supported,
        cancel: CapabilitySupport::Supported,
        permission_policy: CapabilitySupport::Supported,
        mcp_injection: CapabilitySupport::Supported,
        resume: CapabilitySupport::Supported,
    };
    assert_eq!(driver.support(), support);
    assert_eq!(
        driver.supported_profiles(),
        vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
    );
    assert_eq!(
        driver.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    assert_eq!(
        driver.structured_shot_support(),
        agents_hub::StructuredShotSupport::new(CapabilitySupport::Supported)
    );
    let report = driver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe");
    assert_eq!(report.driver, DriverId::Claude);
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    assert_eq!(
        report.support,
        CapabilitySupportSet {
            permission_policy: CapabilitySupport::Unobserved,
            mcp_injection: CapabilitySupport::Unobserved,
            resume: CapabilitySupport::Unobserved,
            ..support
        }
    );
    assert_eq!(report.negotiated, report.support.to_capabilities());
    assert_eq!(
        report.negotiated,
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: false,
        }
    );
    assert_eq!(report.supported_profiles, driver.supported_profiles());
    assert_eq!(
        report.pure_reasoning_support,
        driver.pure_reasoning_support()
    );
    assert_eq!(
        report.structured_shot_support,
        driver.structured_shot_support()
    );
    assert_eq!(report.runtime, runtime);
}

#[tokio::test]
async fn positive_turn_streams_text_thought_tool_and_clean_argv_env() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let _host_env = HostEnv::set(&[
        ("OPENAI_API_KEY", "sentinel-openai-key"),
        ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
        ("TEST_TOKEN", "sentinel-test-token"),
        ("SOME_SECRET", "sentinel-some-secret"),
        ("GOOGLE_API_KEY", "sentinel-google-key"),
        ("AGENTS_HUB_ENV_INHERIT_CANARY", "arbitrary-caller-value"),
        ("XDG_CONFIG_HOME", "/tmp/agents-hub-xdg"),
        ("HTTP_PROXY", "http://127.0.0.1:9"),
        ("http_proxy", "http://127.0.0.1:9"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("https_proxy", "http://127.0.0.1:9"),
        ("ALL_PROXY", "http://127.0.0.1:9"),
        ("all_proxy", "http://127.0.0.1:9"),
        ("NO_PROXY", "http://127.0.0.1:9"),
        ("no_proxy", "http://127.0.0.1:9"),
        ("SSL_CERT_FILE", "/tmp/agents-hub-cert.pem"),
    ]);
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    assert_eq!(
        session.capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: true,
            mcp_injection: false,
            resume: false,
        }
    );
    assert_eq!(session.resume_token(), None);
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello fixture".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        session.resume_token(),
        Some("00000000-0000-0000-0000-000000000001".to_owned())
    );
    assert_eq!(outcome.usage, Some(Usage::new(5, 7)));
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::Text {
                delta: "hello ".to_owned()
            },
            TurnFrame::Text {
                delta: "world".to_owned()
            },
            TurnFrame::Thought {
                delta: "because".to_owned()
            },
            TurnFrame::ToolCall {
                id: "toolu_1".to_owned(),
                name: "Bash".to_owned(),
                input: json!({"command": "echo hi"}),
            },
            TurnFrame::ToolCallUpdate {
                id: "toolu_1".to_owned(),
                output: "done".to_owned(),
                status: Some(ToolCallStatus::Completed),
                is_error: None,
                exit_code: None,
                diff: None,
            },
        ]
    );
    let args: Value = serde_json::from_str(
        &fs::read_to_string(dir.join("fixture-args.json")).expect("fixture args"),
    )
    .expect("args json");
    let args = args.as_array().expect("args array");
    let text_args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
    for flag in [
        "--print",
        "--verbose",
        "--output-format",
        "stream-json",
        "--input-format",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--session-id",
    ] {
        assert!(text_args.contains(&flag), "missing {flag}: {text_args:?}");
    }
    assert!(
        !text_args.contains(&"--mcp-config"),
        "session without MCP must not pass --mcp-config: {text_args:?}"
    );
    let env_text = fs::read_to_string(dir.join("fixture-env.json")).expect("fixture env");
    let env: Value = serde_json::from_str(&env_text).expect("env json");
    let env = env.as_object().expect("env object");
    assert_eq!(
        env.get("AGENTS_HUB_ENV_INHERIT_CANARY")
            .and_then(Value::as_str),
        Some("arbitrary-caller-value")
    );
    for (key, value) in [
        ("OPENAI_API_KEY", "sentinel-openai-key"),
        ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
        ("TEST_TOKEN", "sentinel-test-token"),
        ("SOME_SECRET", "sentinel-some-secret"),
        ("GOOGLE_API_KEY", "sentinel-google-key"),
    ] {
        assert_eq!(
            env.get(key).and_then(Value::as_str),
            Some(value),
            "caller env {key} was not inherited"
        );
    }
    assert_eq!(
        env.get("XDG_CONFIG_HOME"),
        Some(&json!("/tmp/agents-hub-xdg"))
    );
    for proxy in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        assert_eq!(
            env.get(proxy),
            Some(&json!("http://127.0.0.1:9")),
            "ordinary proxy value was not forwarded: {proxy}"
        );
    }
    assert_eq!(
        env.get("SSL_CERT_FILE"),
        Some(&json!("/tmp/agents-hub-cert.pem"))
    );
    let lines = prompt_lines(&dir);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("hello fixture"));
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    if let Some(pgid) = proof.pgid {
        assert_no_group_members(pgid).await;
    }
}

#[tokio::test]
async fn authenticated_proxy_values_are_inherited_for_spawn_command() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let _host_env = HostEnv::set(&[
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
            "http://user:sentinel-proxy-pass@proxy.example:8080",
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
    ]);
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("turn");
    let env_text = fs::read_to_string(dir.join("fixture-env.json")).expect("fixture env");
    let env: Value = serde_json::from_str(&env_text).expect("env json");
    let env = env.as_object().expect("env object");
    for key in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        assert_eq!(
            env.get(key).and_then(Value::as_str),
            std::env::var(key).ok().as_deref(),
            "caller proxy {key} was not inherited"
        );
    }
    session.close().await.expect("close");
}

#[tokio::test]
async fn stderr_flood_completes_turn_and_close_cleanly() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "stderr-flood").await;
    let mut recorder = Recorder::default();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        session.turn(
            TurnRequest::Agentic {
                prompt: "flood stderr".to_owned(),
            },
            &mut recorder,
        ),
    )
    .await
    .expect("stderr flood turn stayed bounded")
    .expect("stderr flood turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let written: usize = fs::read_to_string(dir.join("fixture-stderr-bytes"))
        .expect("stderr flood witness")
        .parse()
        .expect("stderr byte count");
    assert!(written >= 128 * 1024, "stderr flood too small: {written}");
    let proof = session.close().await.expect("close after stderr flood");
    assert_clean_proof(&proof);
    if let Some(pgid) = proof.pgid {
        assert_no_group_members(pgid).await;
    }
}

#[tokio::test]
async fn cancel_interrupts_and_reclaims_tree_then_allows_next_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel").await;
    let session = Arc::new(session);
    let mut first = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "first".to_owned(),
                },
                &mut first,
            )
            .await
    });
    wait_for_prompt(&dir).await;
    wait_for_file(&dir.join("fixture-pids")).await;
    let pids = fixture_pids(&dir);
    assert_eq!(pids.len(), 2, "leader and child pid: {pids:?}");
    let pgid = pids[0];
    session.cancel().await.expect("cancel");
    let first_outcome = turn.await.expect("join").expect("cancelled turn");
    assert_eq!(first_outcome.stop, StopReason::Cancelled);
    let interrupts =
        fs::read_to_string(dir.join("fixture-interrupts.log")).expect("fixture interrupt log");
    assert_eq!(interrupts.lines().count(), 1);
    assert!(interrupts.contains("interrupt"));

    let mut second = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "second".to_owned(),
            },
            &mut second,
        )
        .await
        .expect("second turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        second.frames(),
        vec![TurnFrame::Text {
            delta: "after-cancel".to_owned()
        }]
    );
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    assert_no_group_members(pgid).await;
}

#[tokio::test]
async fn error_paths_refuse_and_reclaim_without_orphans() {
    let _lock = lock_env();
    for (scenario, _check_clean) in [("error-result", true), ("malformed", false), ("eof", false)] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let (session, dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            session.turn(
                TurnRequest::Agentic {
                    prompt: "trigger".to_owned(),
                },
                &mut recorder,
            ),
        )
        .await
        .expect("turn stayed bounded");
        let pids = fixture_pids(&dir);
        let pgid = pids[0];
        let error = result.expect_err("failed turn must use the refusal channel");
        assert_eq!(error.code, Refusal::ProtocolError, "scenario {scenario}");
        if _check_clean {
            assert_clean_proof(&session.close().await.expect("close"));
        }
        assert_no_group_members(pgid).await;
    }
}

#[tokio::test]
async fn refusal_paths_are_deterministic_for_consent_and_missing_binary() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "positive").await;
    assert_eq!(
        session
            .attest()
            .await
            .expect_err("claude attestation unsupported")
            .code,
        Refusal::Unsupported
    );
    let pure = PureReasoning::new(
        destination(),
        r#"{"text":"sealed"}"#.to_owned(),
        json!({"type": "object"}),
    )
    .expect("pure request");
    let mut recorder = Recorder::default();
    assert_eq!(
        session
            .turn(TurnRequest::PureReasoning(pure), &mut recorder)
            .await
            .expect_err("pure reasoning refused")
            .code,
        Refusal::Unsupported
    );
    // The refusal did not disturb the supervised session.
    let structured_shot = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "still alive".to_owned(),
                json!({"type": "object"}),
            )),
            &mut recorder,
        )
        .await
        .expect_err("one-shot is unsupported on claude");
    assert_eq!(structured_shot.code, Refusal::Unsupported);
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "still alive".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("agentic turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    session.close().await.expect("close");

    let missing_handle = RuntimeHandle::mint();
    assert_eq!(
        ClaudeDriver
            .open(
                &missing_handle,
                &registry,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .err()
            .expect("unknown runtime")
            .code,
        Refusal::UnknownRuntime
    );

    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    fs::remove_file(fixture.home.join("bin/claude")).expect("remove fixture binary");
    assert_eq!(
        ClaudeDriver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(fixture.home.clone())
                    .with_permission_mode(PermissionMode::DenyAll),
            )
            .await
            .err()
            .expect("missing binary")
            .code,
        Refusal::UntrustedFile
    );
}

#[tokio::test]
async fn cancel_waits_for_terminal_result_and_allows_next_turn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel-held").await;
    fs::write(dir.join("hold-result"), "held").expect("hold result");
    let session: Arc<dyn Session> = Arc::from(session);
    let mut first = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "held cancel".to_owned(),
                },
                &mut first,
            )
            .await
    });
    wait_for_prompt(&dir).await;
    let cancel_session = session.clone();
    let mut cancel = tokio::spawn(async move { cancel_session.cancel().await });
    wait_for_file(&dir.join("fixture-interrupts.log")).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut cancel)
            .await
            .is_err(),
        "cancel acknowledged before the terminal result settled"
    );
    fs::write(dir.join("release-result"), "release").expect("release result");
    cancel
        .await
        .expect("join cancel")
        .expect("confirmed cancel");
    let outcome = turn.await.expect("join turn").expect("cancelled outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);

    let mut second = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "second".to_owned(),
            },
            &mut second,
        )
        .await
        .expect("next turn after confirmed cancel");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        second.frames(),
        vec![TurnFrame::Text {
            delta: "after-cancel".to_owned()
        }]
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn unconfirmed_interrupt_times_out_and_retires_stream() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel-silent").await;
    let session: Arc<dyn Session> = Arc::from(session);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "unacknowledged".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_for_prompt(&dir).await;
    wait_for_file(&dir.join("fixture-pids")).await;
    let pids = fixture_pids(&dir);
    let started = Instant::now();
    let error = session
        .cancel()
        .await
        .expect_err("unconfirmed interrupt must time out");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(error.prompt_dispatched);
    assert!(
        started.elapsed() >= Duration::from_millis(900)
            && started.elapsed() < Duration::from_secs(4),
        "unexpected cancel timing: {:?}",
        started.elapsed()
    );
    let error = turn
        .await
        .expect("join turn")
        .expect_err("turn must report interrupt timeout");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(error.prompt_dispatched);
    let mut next = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "reuse".to_owned(),
            },
            &mut next,
        )
        .await
        .expect_err("unconfirmed interrupt retires the stream");
    assert_eq!(error.code, Refusal::HandleClosed);
    assert_clean_proof(&session.close().await.expect("close"));
    assert_no_group_members(pids[0]).await;
}

#[tokio::test]
async fn between_turns_cancel_is_invalid_input() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "positive").await;
    assert_eq!(
        session.cancel().await.expect_err("idle cancel").code,
        Refusal::InvalidInput
    );
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(
        session.cancel().await.expect_err("between turns").code,
        Refusal::InvalidInput
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn resume_and_mcp_config_map_to_cli_argv() {
    let _lock = lock_env();
    let _host_env = HostEnv::set(&[
        ("MCP_FIXTURE_VALUE", "sentinel-mcp-value"),
        ("MCP_HEADER_VALUE", "sentinel-header-value"),
    ]);
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_resume(Some("resume-token-1".to_owned()))
                .with_mcp_servers(vec![
                    McpServer::new(
                        "local-probe".to_owned(),
                        McpTransport::Stdio {
                            command: "python3".to_owned(),
                            args: vec!["probe.py".to_owned(), "--flag".to_owned()],
                            env_keys: vec![
                                "MCP_FIXTURE_VALUE".to_owned(),
                                "MCP_ABSENT_FIXTURE_KEY".to_owned(),
                            ],
                        },
                    ),
                    McpServer::new(
                        "remote-http".to_owned(),
                        McpTransport::Http {
                            url: "https://http.example.test/mcp".to_owned(),
                            header_env_keys: vec!["MCP_HEADER_VALUE".to_owned()],
                        },
                    ),
                    McpServer::new(
                        "remote-sse".to_owned(),
                        McpTransport::Sse {
                            url: "https://sse.example.test/mcp".to_owned(),
                            header_env_keys: vec!["MCP_ABSENT_HEADER".to_owned()],
                        },
                    ),
                ]),
        )
        .await
        .expect("open resumed claude session with MCP config");
    let args = wait_for_json_file(&dir.join("fixture-args.json")).await;
    let args_text = args.to_string();
    let args = args.as_array().expect("args array");
    let text_args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
    let resume_at = text_args
        .iter()
        .position(|arg| *arg == "--resume")
        .expect("--resume flag");
    assert_eq!(text_args[resume_at + 1], "resume-token-1");
    let config_at = text_args
        .iter()
        .position(|arg| *arg == "--mcp-config")
        .expect("--mcp-config flag");
    assert!(
        !args_text.contains("sentinel-mcp-value"),
        "resolved MCP env value leaked into argv"
    );
    assert!(
        !args_text.contains("sentinel-header-value"),
        "resolved MCP header value leaked into argv"
    );
    assert!(
        !args_text.contains("MCP_HEADER_VALUE"),
        "MCP header env key leaked into argv"
    );
    assert!(
        !args_text.contains("MCP_FIXTURE_VALUE"),
        "MCP env map leaked into argv"
    );
    assert!(!args_text.contains("\"env\""), "MCP env object in argv");
    let config_path = PathBuf::from(text_args[config_at + 1]);
    let config_dir = config_path
        .parent()
        .expect("mcp config parent")
        .to_path_buf();
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(config_path.is_file(), "MCP config file missing");
        assert_eq!(
            config_path.file_name().and_then(|name| name.to_str()),
            Some("mcp.json")
        );
        assert_eq!(
            fs::metadata(&config_path)
                .expect("config metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&config_dir)
                .expect("config dir metadata")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    let config = wait_for_json_file(&dir.join("fixture-mcp-config.json")).await;
    assert_eq!(
        config,
        json!({
            "mcpServers": {
                "local-probe": {
                    "type": "stdio",
                    "command": "python3",
                    "args": ["probe.py", "--flag"],
                    "env": {"MCP_FIXTURE_VALUE": "sentinel-mcp-value"}
                },
                "remote-http": {
                    "type": "http",
                    "url": "https://http.example.test/mcp",
                    "headers": {"MCP-HEADER-VALUE": "sentinel-header-value"}
                },
                "remote-sse": {
                    "type": "sse",
                    "url": "https://sse.example.test/mcp"
                }
            }
        })
    );
    let env = wait_for_json_file(&dir.join("fixture-env.json")).await;
    let env = env.as_object().expect("fixture env object");
    assert_eq!(
        env.get("MCP_FIXTURE_VALUE").and_then(Value::as_str),
        Some("sentinel-mcp-value"),
        "caller MCP env was not inherited by the driver child"
    );
    let proof = session.close().await.expect("close resumed session");
    assert_clean_proof(&proof);
    assert!(
        !config_path.exists(),
        "claude MCP config file survived close"
    );
    assert!(!config_dir.exists(), "claude MCP config dir survived close");
}

#[tokio::test]
async fn session_env_scopes_mcp_env_keys_and_explicit_headers() {
    let _lock = lock_env();
    let _host_env = HostEnv::set(&[
        ("MCP_EXTRA_VALUE", "host-value"),
        ("MCP_HOST_FALLBACK", "host-fallback"),
        ("MCP_HEADER_A", "host-header-a"),
        ("MCP_HEADER_B", "host-header-b"),
    ]);
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let options = SessionOptions::new(dir.clone())
        .with_env(vec![
            ("MCP_EXTRA_VALUE".to_owned(), "session-value".to_owned()),
            ("MCP_HEADER_A".to_owned(), "header-a".to_owned()),
            ("MCP_HEADER_B".to_owned(), "header-b".to_owned()),
        ])
        .with_mcp_servers(vec![
            McpServer::new(
                "local-probe".to_owned(),
                McpTransport::Stdio {
                    command: "python3".to_owned(),
                    args: vec!["probe.py".to_owned()],
                    env_keys: vec!["MCP_EXTRA_VALUE".to_owned(), "MCP_HOST_FALLBACK".to_owned()],
                },
            ),
            McpServer::new(
                "remote-http".to_owned(),
                McpTransport::Http {
                    url: "https://http.example.test/mcp".to_owned(),
                    header_env_keys: vec![
                        "Authorization=MCP_HEADER_A".to_owned(),
                        "X-Custom=MCP_HEADER_B".to_owned(),
                    ],
                },
            ),
            McpServer::new(
                "remote-sse".to_owned(),
                McpTransport::Sse {
                    url: "https://sse.example.test/mcp".to_owned(),
                    header_env_keys: vec!["Authorization=MCP_HEADER_B".to_owned()],
                },
            ),
        ]);
    let debug = format!("{options:?}");
    for forbidden in ["session-value", "header-a", "header-b", "host-fallback"] {
        assert!(!debug.contains(forbidden), "leaked {forbidden} in {debug}");
    }
    let session = ClaudeDriver
        .open(&runtime, &registry, options)
        .await
        .expect("open claude session with session-scoped MCP env");
    let config = wait_for_json_file(&dir.join("fixture-mcp-config.json")).await;
    assert_eq!(
        config["mcpServers"]["local-probe"]["env"],
        json!({
            "MCP_EXTRA_VALUE": "session-value",
            "MCP_HOST_FALLBACK": "host-fallback"
        })
    );
    assert_eq!(
        config["mcpServers"]["remote-http"]["headers"],
        json!({
            "Authorization": "header-a",
            "X-Custom": "header-b"
        })
    );
    assert_eq!(
        config["mcpServers"]["remote-sse"]["headers"],
        json!({"Authorization": "header-b"})
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn mcp_config_is_removed_on_early_error_and_turn_error() {
    let _lock = lock_env();
    let _host_env = HostEnv::set(&[("MCP_FIXTURE_VALUE", "sentinel-mcp-value")]);
    let mcp = McpServer::new(
        "local-probe".to_owned(),
        McpTransport::Stdio {
            command: "python3".to_owned(),
            args: vec!["probe.py".to_owned()],
            env_keys: vec!["MCP_FIXTURE_VALUE".to_owned()],
        },
    );

    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let before = private_mcp_config_dirs();
    let error = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(fixture.home.join("missing-cwd"))
                .with_mcp_servers(vec![mcp.clone()]),
        )
        .await
        .map(|_| ())
        .expect_err("missing cwd must refuse after preparing MCP config");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert_error_chain_redacted(&error, &["sentinel-mcp-value"]);
    assert_eq!(
        private_mcp_config_dirs(),
        before,
        "MCP config survived early open error"
    );

    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("malformed");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_mcp_servers(vec![mcp]),
        )
        .await
        .expect("open malformed claude session");
    let args = wait_for_json_file(&dir.join("fixture-args.json")).await;
    let args = args.as_array().expect("args array");
    let text_args: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
    let config_at = text_args
        .iter()
        .position(|arg| *arg == "--mcp-config")
        .expect("--mcp-config flag");
    let config_path = PathBuf::from(text_args[config_at + 1]);
    let config_dir = config_path
        .parent()
        .expect("mcp config parent")
        .to_path_buf();
    assert!(config_path.is_file(), "MCP config file missing before turn");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "trigger".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("malformed peer line");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(!config_path.exists(), "MCP config file survived turn error");
    assert!(!config_dir.exists(), "MCP config dir survived turn error");
}

#[tokio::test]
async fn direct_open_validates_resume_and_mcp_before_spawn() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let before_config_dirs = private_mcp_config_dirs();
    let cases = [
        (
            "resume space",
            SessionOptions::new(PathBuf::new()).with_resume(Some("bad token".to_owned())),
        ),
        (
            "resume empty",
            SessionOptions::new(PathBuf::new()).with_resume(Some(String::new())),
        ),
        (
            "mcp name",
            SessionOptions::new(PathBuf::new()).with_mcp_servers(vec![McpServer::new(
                "Bad".to_owned(),
                McpTransport::Http {
                    url: "https://example.test/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "mcp program",
            SessionOptions::new(PathBuf::new()).with_mcp_servers(vec![McpServer::new(
                "probe".to_owned(),
                McpTransport::Stdio {
                    command: "dir/prog".to_owned(),
                    args: Vec::new(),
                    env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "mcp env key",
            SessionOptions::new(PathBuf::new()).with_mcp_servers(vec![McpServer::new(
                "probe".to_owned(),
                McpTransport::Stdio {
                    command: "python3".to_owned(),
                    args: Vec::new(),
                    env_keys: vec!["PATH".to_owned()],
                },
            )]),
        ),
        (
            "mcp url userinfo",
            SessionOptions::new(PathBuf::new()).with_mcp_servers(vec![McpServer::new(
                "remote".to_owned(),
                McpTransport::Http {
                    url: "https://user:secret@example.test/mcp".to_owned(),
                    header_env_keys: Vec::new(),
                },
            )]),
        ),
        (
            "pure reasoning mcp",
            SessionOptions::new(PathBuf::new())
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
            SessionOptions::new(PathBuf::new())
                .with_profile(agents_hub::SessionProfile::StructuredShot)
                .with_resume(Some("valid-resume-token".to_owned())),
        ),
    ];
    for (label, options) in cases {
        let dir = fixture.run_dir("positive");
        let error = ClaudeDriver
            .open(&runtime, &registry, options.with_cwd(dir.clone()))
            .await
            .map(|_| ())
            .expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(!error.message.contains("bad token"), "{label}");
        assert!(!error.message.contains("PATH"), "{label}");
        assert!(!error.message.contains("secret@"), "{label}");
        assert!(
            !dir.join("fixture-args.json").exists(),
            "{label} spawned fixture"
        );
        assert!(
            !dir.join("fixture-pids").exists(),
            "{label} spawned fixture"
        );
    }
    assert_eq!(
        private_mcp_config_dirs(),
        before_config_dirs,
        "refused open left an MCP config file or dir"
    );
}

#[tokio::test]
async fn probe_requires_protocol_evidence_for_silent_executable() {
    use std::os::unix::fs::PermissionsExt;

    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let script = fixture.home.join("bin/silent-claude");
    let pid_file = fixture.home.join("silent-pid");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec /bin/sleep 30\n",
            pid_file.display()
        ),
    )
    .expect("silent script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("script mode");
    let bindings = vec![ProfileBinding::new(
        "agentic".to_owned(),
        vec![SessionProfile::Agentic],
        Transport::NativeSdk {
            sdk: Sdk::Claude,
            args: Vec::new(),
        },
    )];
    let runtime = VerifiedRuntime::verify("claude".to_owned(), bindings, None, &script)
        .expect("verified script runtime");
    let handle = registry.issue(runtime);
    let started = Instant::now();
    let error = ClaudeDriver
        .probe(&handle, &registry, SessionProfile::Agentic)
        .await
        .expect_err("silent executable has no protocol evidence");
    assert_eq!(error.code, Refusal::CapabilityUnproven);
    assert!(started.elapsed() < Duration::from_secs(4));
    wait_for_file(&pid_file).await;
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid");
    assert_no_group_members(pid).await;
}

#[tokio::test]
async fn interrupt_eof_without_terminal_result_refuses_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel-eof").await;
    let session: Arc<dyn Session> = Arc::from(session);
    let mut recorder = Recorder::default();
    let turn_session = session.clone();
    let turn = tokio::spawn(async move {
        turn_session
            .turn(
                TurnRequest::Agentic {
                    prompt: "interrupt eof".to_owned(),
                },
                &mut recorder,
            )
            .await
    });
    wait_for_prompt(&dir).await;
    wait_for_file(&dir.join("fixture-pids")).await;
    let pids = fixture_pids(&dir);
    assert_eq!(pids.len(), 2, "leader and live child");
    let leader = pids[0];
    let cancel_error = session
        .cancel()
        .await
        .expect_err("connection loss before terminal result must refuse");
    assert_eq!(cancel_error.code, Refusal::ProtocolError);
    let proof = session.close().await.expect("close after refusal");
    assert_clean_proof(&proof);
    assert_no_group_members(leader).await;
    let turn_error = turn
        .await
        .expect("join turn")
        .expect_err("turn must fail when interrupt confirmation is lost");
    assert_eq!(turn_error.code, Refusal::ProtocolError);
    let mut next = Recorder::default();
    let reuse = session
        .turn(
            TurnRequest::Agentic {
                prompt: "reuse".to_owned(),
            },
            &mut next,
        )
        .await
        .expect_err("unconfirmed interrupt retires stream");
    assert_eq!(reuse.code, Refusal::HandleClosed);
}

#[tokio::test]
async fn sentinel_malformed_peer_error_exposes_only_safe_message() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture
        .open(&registry, &runtime, "sentinel-malformed")
        .await;
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "trigger".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("malformed peer line");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.message, "claude protocol failed");
    assert_error_chain_redacted(&error, &["sentinel-secret-token", "/private/host"]);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn permission_policy_routes_can_use_tool_by_mode() {
    let _lock = lock_env();
    for (mode, expected_behavior) in [
        (PermissionMode::DenyAll, "deny"),
        (PermissionMode::Default, "deny"),
        (PermissionMode::AllowAll, "allow"),
    ] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir("permission-check");
        let session = ClaudeDriver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone()).with_permission_mode(mode),
            )
            .await
            .expect("open session");
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "run tool".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("permission turn");
        assert_eq!(outcome.stop, StopReason::EndTurn, "{mode:?}");
        let log = fs::read_to_string(dir.join("fixture-permissions.log")).expect("perm log");
        let line: Value = serde_json::from_str(log.trim()).expect("perm response json");
        assert_eq!(
            line["response"]["response"]["behavior"].as_str(),
            Some(expected_behavior),
            "{mode:?}: {line}"
        );
        assert_clean_proof(&session.close().await.expect("close"));
    }
}

#[tokio::test]
async fn interactive_permission_policy_routes_can_use_tool_to_handler() {
    let _lock = lock_env();
    for (label, reply, expected_behavior, expected_interrupt) in [
        (
            "allow once",
            ApprovalReply::Decision(ApprovalDecision::AllowOnce),
            "allow",
            false,
        ),
        (
            "allow always",
            ApprovalReply::Decision(ApprovalDecision::AllowAlways),
            "allow",
            false,
        ),
        (
            "deny once",
            ApprovalReply::Decision(ApprovalDecision::DenyOnce),
            "deny",
            false,
        ),
        (
            "deny always",
            ApprovalReply::Decision(ApprovalDecision::DenyAlways),
            "deny",
            false,
        ),
        (
            "cancel",
            ApprovalReply::Decision(ApprovalDecision::Cancel),
            "deny",
            true,
        ),
        ("handler error", ApprovalReply::Error, "deny", false),
    ] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir("permission-check");
        let handler = Arc::new(ScriptedApprovalHandler::new(vec![reply]));
        let session = ClaudeDriver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone())
                    .with_permission_mode(PermissionMode::Interactive)
                    .with_approval_handler(Some(handler.clone())),
            )
            .await
            .expect("open interactive claude session");
        let mut recorder = Recorder::default();
        let outcome = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "run tool".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect("permission turn");
        assert_eq!(outcome.stop, StopReason::EndTurn, "{label}");
        let log = fs::read_to_string(dir.join("fixture-permissions.log")).expect("perm log");
        let line: Value = serde_json::from_str(log.trim()).expect("perm response json");
        assert_eq!(
            line["response"]["response"]["behavior"].as_str(),
            Some(expected_behavior),
            "{label}: {line}"
        );
        assert_eq!(
            line["response"]["response"]["interrupt"]
                .as_bool()
                .unwrap_or(false),
            expected_interrupt,
            "{label}: {line}"
        );
        let requests = handler.requests();
        assert_eq!(requests.len(), 1, "{label}");
        assert_eq!(requests[0].kind, ApprovalKind::CommandExecution, "{label}");
        assert!(
            requests[0].title.contains("Bash"),
            "{label}: {}",
            requests[0].title
        );
        assert_clean_proof(&session.close().await.expect("close"));
    }

    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("permission-check");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_permission_mode(PermissionMode::Interactive),
        )
        .await
        .expect("open interactive claude session without handler");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "run tool".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("permission turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let log = fs::read_to_string(dir.join("fixture-permissions.log")).expect("perm log");
    let line: Value = serde_json::from_str(log.trim()).expect("perm response json");
    assert_eq!(
        line["response"]["response"]["behavior"].as_str(),
        Some("deny"),
        "missing handler must fail closed: {line}"
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn max_turns_passes_native_flag_and_reports_max_turns_stop() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("max-turns");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_max_turns(Some(2)),
        )
        .await
        .expect("open claude session with max turns");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "limited".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("max turns turn");
    assert_eq!(outcome.stop, StopReason::MaxTurns);
    let args = wait_for_json_file(&dir.join("fixture-args.json")).await;
    let text_args: Vec<&str> = args
        .as_array()
        .expect("args array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let index = text_args
        .iter()
        .position(|arg| *arg == "--max-turns")
        .expect("--max-turns flag");
    assert_eq!(text_args[index + 1], "2");
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn instructions_and_env_reach_claude_child_natively() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let options = SessionOptions::new(dir.clone())
        .with_instructions(Some("follow the session rules".to_owned()))
        .with_env(vec![(
            "FIXTURE_SESSION_KEY".to_owned(),
            "session-env-value".to_owned(),
        )]);
    assert!(!format!("{options:?}").contains("session-env-value"));
    let session = ClaudeDriver
        .open(&runtime, &registry, options)
        .await
        .expect("open claude session with instructions and env");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hello".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let args = wait_for_json_file(&dir.join("fixture-args.json")).await;
    let text_args: Vec<&str> = args
        .as_array()
        .expect("args array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let index = text_args
        .iter()
        .position(|arg| *arg == "--system-prompt")
        .expect("--system-prompt flag");
    assert_eq!(text_args[index + 1], "follow the session rules");
    let env = wait_for_json_file(&dir.join("fixture-env.json")).await;
    let env = env.as_object().expect("env object");
    assert_eq!(
        env.get("FIXTURE_SESSION_KEY").and_then(Value::as_str),
        Some("session-env-value")
    );
    assert!(
        env.get("HOME").is_some(),
        "inherited env must remain present"
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn sandbox_policy_is_refused_before_spawn_on_claude() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    for policy in [
        SandboxPolicy::ReadOnly,
        SandboxPolicy::WorkspaceWrite,
        SandboxPolicy::FullAccess,
    ] {
        let error = ClaudeDriver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone()).with_sandbox_policy(policy),
            )
            .await
            .err()
            .expect("claude cannot enforce sandbox policy");
        assert_eq!(error.code, Refusal::Unsupported, "{policy:?}");
    }
    assert!(
        !dir.join("fixture-args.json").exists(),
        "refusal must happen before spawn"
    );
}

#[tokio::test]
async fn structured_shot_passes_json_schema_and_emits_structured_output() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"claude","command":"claude","bindings":[{"id":"main","profiles":["agentic","structured_shot"],"transport":{"native_sdk":{"sdk":"claude"}}}]}]}"#,
    )
    .expect("manifest");
    let report = Discovery::run(&manifest, &fixture.env(), &registry).await;
    let runtime = report
        .candidates
        .into_iter()
        .map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => handle,
            other => panic!("discovery failed: {other:?}"),
        })
        .next()
        .expect("verified runtime");
    let dir = fixture.run_dir("structured-shot");
    let schema = json!({
        "type": "object",
        "properties": {"answer": {"type": "integer"}},
        "required": ["answer"]
    });
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open structured shot session");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "compute answer".to_owned(),
                schema.clone(),
            )),
            &mut recorder,
        )
        .await
        .expect("structured shot turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, Some(Usage::new(3, 4)));
    let recorded_schema = wait_for_json_file(&dir.join("fixture-json-schema.json")).await;
    assert_eq!(recorded_schema, schema);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: r#"{"answer":42}"#.to_owned()
        }]
    );
    assert_clean_proof(&session.close().await.expect("close"));
    let err = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "after close".to_owned(),
                schema,
            )),
            &mut recorder,
        )
        .await
        .expect_err("turn after close must refuse");
    assert_eq!(err.code, Refusal::HandleClosed);
}

#[tokio::test]
async fn structured_shot_applies_session_env() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"claude","command":"claude","bindings":[{"id":"main","profiles":["agentic","structured_shot"],"transport":{"native_sdk":{"sdk":"claude"}}}]}]}"#,
    )
    .expect("manifest");
    let report = Discovery::run(&manifest, &fixture.env(), &registry).await;
    let runtime = report
        .candidates
        .into_iter()
        .map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => handle,
            other => panic!("discovery failed: {other:?}"),
        })
        .next()
        .expect("verified runtime");
    let dir = fixture.run_dir("structured-shot");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_env(vec![(
                    "FIXTURE_SHOT_KEY".to_owned(),
                    "shot-env-value".to_owned(),
                )]),
        )
        .await
        .expect("open structured shot session");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "compute answer".to_owned(),
                json!({"type": "object"}),
            )),
            &mut recorder,
        )
        .await
        .expect("structured shot turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let env = wait_for_json_file(&dir.join("fixture-env.json")).await;
    assert_eq!(
        env.get("FIXTURE_SHOT_KEY").and_then(Value::as_str),
        Some("shot-env-value")
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

struct BlockingApproval {
    entered: Arc<tokio::sync::Notify>,
}

impl ApprovalHandler for BlockingApproval {
    fn approve<'life0, 'async_trait>(
        &'life0 self,
        _request: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalDecision, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.entered.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn interactive_permission_approval_cancel_and_close_are_prompt() {
    let _lock = lock_env();
    for close_instead_of_cancel in [false, true] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let dir = fixture.run_dir("permission-cancel");
        let entered = Arc::new(tokio::sync::Notify::new());
        let handler = Arc::new(BlockingApproval {
            entered: Arc::clone(&entered),
        });
        let session = ClaudeDriver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone())
                    .with_permission_mode(PermissionMode::Interactive)
                    .with_approval_handler(Some(handler)),
            )
            .await
            .expect("open interactive claude session");
        let mut recorder = Recorder::default();
        let turn = session.turn(
            TurnRequest::Agentic {
                prompt: "run tool".to_owned(),
            },
            &mut recorder,
        );
        tokio::pin!(turn);
        tokio::select! {
            result = &mut turn => panic!("turn finished before approval: {result:?}"),
            () = entered.notified() => {}
        }
        if close_instead_of_cancel {
            let (close, outcome) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(session.close(), &mut turn)
            })
            .await
            .expect("close must not wait for the approval handler");
            assert_clean_proof(&close.expect("close"));
            assert_eq!(outcome.expect("turn").stop, StopReason::Cancelled);
        } else {
            let (cancel, outcome) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(session.cancel(), &mut turn)
            })
            .await
            .expect("cancel must not wait for the approval handler");
            cancel.expect("cancel");
            assert_eq!(outcome.expect("turn").stop, StopReason::Cancelled);
            assert_clean_proof(&session.close().await.expect("close"));
        }
    }
}

#[tokio::test]
async fn structured_shot_instructions_and_prompt_dispatched_boundary() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"claude","command":"claude","bindings":[{"id":"main","profiles":["agentic","structured_shot"],"transport":{"native_sdk":{"sdk":"claude"}}}]}]}"#,
    )
    .expect("manifest");
    let report = Discovery::run(&manifest, &fixture.env(), &registry).await;
    let runtime = report
        .candidates
        .into_iter()
        .map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => handle,
            other => panic!("discovery failed: {other:?}"),
        })
        .next()
        .expect("verified runtime");
    let schema = json!({"type": "object"});
    let dir = fixture.run_dir("structured-shot");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open structured shot session");
    let mut recorder = Recorder::default();
    let preflight = session
        .turn(
            TurnRequest::Agentic {
                prompt: "wrong profile".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("agentic request is unsupported on structured shot session");
    assert_eq!(preflight.code, Refusal::Unsupported);
    assert!(!preflight.prompt_dispatched);
    let task = agents_hub::StructuredShotTask::new("compute".to_owned(), schema.clone())
        .with_instructions(Some("be strict".to_owned()));
    let outcome = session
        .turn(TurnRequest::StructuredShot(task), &mut recorder)
        .await
        .expect("instructed structured shot turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let args = wait_for_json_file(&dir.join("fixture-args.json")).await;
    let args: Vec<&str> = args
        .as_array()
        .expect("args array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let position = args
        .iter()
        .position(|arg| *arg == "--system-prompt")
        .expect("system prompt flag");
    assert_eq!(args.get(position + 1), Some(&"be strict"));
    assert_clean_proof(&session.close().await.expect("close"));

    let dir = fixture.run_dir("error-result");
    let session = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir)
                .with_profile(SessionProfile::StructuredShot)
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open structured shot error session");
    let error = session
        .turn(
            TurnRequest::StructuredShot(agents_hub::StructuredShotTask::new(
                "compute".to_owned(),
                schema,
            )),
            &mut recorder,
        )
        .await
        .expect_err("error result refuses");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert!(error.prompt_dispatched);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn auth_errors_refuse_sanitized_host_auth_unavailable() {
    let _lock = lock_env();
    for scenario in [
        "auth-api-error",
        "auth-assistant-error",
        "auth-status-error",
    ] {
        let fixture = Fixture::new();
        let registry = RuntimeRegistry::new();
        let runtime = fixture.discover(&registry).await;
        let (session, _dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "trigger auth".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect_err(scenario);
        assert_eq!(error.code, Refusal::HostAuthUnavailable, "{scenario}");
        assert_error_chain_redacted(
            &error,
            &["sentinel-auth-secret", "/private/key", "/private/token"],
        );
        assert_clean_proof(&session.close().await.expect("close"));
    }
}

#[tokio::test]
async fn stream_event_deltas_emit_without_duplicating_assistant_blocks() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "stream-events").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "stream".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("stream turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, Some(Usage::new(4, 6)));
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::Thought {
                delta: "step ".to_owned()
            },
            TurnFrame::Thought {
                delta: "one".to_owned()
            },
            TurnFrame::Text {
                delta: "hel".to_owned()
            },
            TurnFrame::Text {
                delta: "lo".to_owned()
            },
            TurnFrame::ToolCall {
                id: "toolu_s1".to_owned(),
                name: "Read".to_owned(),
                input: json!({"path": "README.md"}),
            },
        ]
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn multimodal_turn_wires_claude_image_blocks_and_refuses_file_refs() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let png = dir.join("shot.png");
    fs::write(&png, b"\x89PNG\r\n\x1a\nfixture").expect("write png");
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::multimodal([
                ContentBlock::text("look"),
                ContentBlock::image_base64("image/png", "AAAA"),
                ContentBlock::image_path(png.to_string_lossy().into_owned()),
            ]),
            &mut recorder,
        )
        .await
        .expect("multimodal turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    let lines = prompt_lines(&dir);
    assert_eq!(lines.len(), 1);
    let value: Value = serde_json::from_str(&lines[0]).expect("prompt json");
    let content = value
        .pointer("/message/content")
        .and_then(Value::as_array)
        .expect("content array");
    assert_eq!(content.len(), 3);
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[0]["text"], "look");
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["type"], "base64");
    assert_eq!(content[1]["source"]["media_type"], "image/png");
    assert_eq!(content[1]["source"]["data"], "AAAA");
    assert_eq!(content[2]["type"], "image");
    assert_eq!(content[2]["source"]["media_type"], "image/png");
    assert_eq!(content[2]["source"]["data"], "iVBORw0KGgpmaXh0dXJl");

    let refused = session
        .turn(
            TurnRequest::multimodal([ContentBlock::file_ref("notes.txt", None)]),
            &mut recorder,
        )
        .await
        .expect_err("file references are refused before send");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(!refused.prompt_dispatched);
    assert_eq!(prompt_lines(&dir).len(), 1);

    let refused = session
        .steer("redirect".to_owned())
        .await
        .expect_err("claude steering is unsupported");
    assert_eq!(refused.code, Refusal::Unsupported);

    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn mcp_tool_frames_and_rich_usage_map_from_claude_metadata() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "mcp-tools-usage").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "use mcp".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("mcp tools turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::ToolCall {
                id: "mcp-1".to_owned(),
                name: "read".to_owned(),
                input: json!({"path": "README.md"}),
            },
            TurnFrame::ToolCallUpdate {
                id: "mcp-1".to_owned(),
                output: "mcp-ok".to_owned(),
                status: Some(ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCallUpdate {
                id: "toolu_1".to_owned(),
                output: "failed".to_owned(),
                status: Some(ToolCallStatus::Failed),
                is_error: Some(true),
                exit_code: None,
                diff: None,
            },
        ]
    );
    assert_eq!(
        outcome.usage,
        Some(Usage {
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: Some(40),
            cache_write_tokens: Some(10),
            reasoning_tokens: Some(5),
            cost_usd: Some(0.25),
            context_window_used: Some(100),
            context_window_size: Some(200_000),
        })
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn rate_limit_result_maps_to_sanitized_refusal_with_exact_dispatch_state() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, _dir) = fixture.open(&registry, &runtime, "rate-limit-result").await;
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "limited".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("rate limit result must refuse");
    assert_eq!(error.code, Refusal::RateLimited);
    assert!(error.prompt_dispatched);
    assert!(error.message.contains("rate limit exceeded"));
    assert!(error.source.is_none());
    for forbidden in ["sk-live-secret", "/Users/private", "API_KEY"] {
        assert!(!error.message.contains(forbidden), "leaked {forbidden}");
    }
    assert_clean_proof(&session.close().await.expect("close"));

    let bad_dir = fixture.run_dir("bad-effort");
    let error = ClaudeDriver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(bad_dir).with_model(Some(
                ModelSelection::new("claude-sonnet-4-20250514")
                    .with_reasoning_effort(Some("bad effort".to_owned())),
            )),
        )
        .await
        .err()
        .expect("invalid effort must refuse before dispatch");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!error.prompt_dispatched);
}

#[tokio::test]
async fn dropped_turn_after_prompt_dispatch_closes_handle_and_reclaims_tree() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel-silent").await;
    let mut recorder = Recorder::default();
    {
        let turn = session.turn(
            TurnRequest::Agentic {
                prompt: "drop".to_owned(),
            },
            &mut recorder,
        );
        tokio::pin!(turn);
        tokio::select! {
            result = &mut turn => panic!("turn must stay pending until dropped: {result:?}"),
            () = wait_for_prompt(&dir) => {}
        }
    }
    assert!(session.prompt_dispatched());
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "again".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("closed handle must refuse another turn");
    assert_eq!(error.code, Refusal::HandleClosed);
    let error = session
        .cancel()
        .await
        .expect_err("closed handle must refuse cancel");
    assert_eq!(error.code, Refusal::HandleClosed);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}
