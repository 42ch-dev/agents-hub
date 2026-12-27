#![cfg(unix)]
// Tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

mod common;

use common::{Recorder, assert_error_chain_redacted, current_uid, lock_env, wait_for_file};

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    Capabilities, CapabilitySupport, CapabilitySupportSet, CatalogSource, ContentBlock,
    Destination, Driver, DriverId, HostAuthStatus, McpServer, McpTransport, ModelSelection,
    PermissionMode, ProfileBinding, PureReasoning, PureReasoningSupport, Refusal, Refused,
    RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile, StopReason, Transport,
    TurnFrame, TurnRequest, Usage,
};
use agents_hub::{PiRpcDriver, PiRpcTimeouts};
use agents_hub_dev::supervise::{Cleanup, ReclaimClass, TreeExit};
use serde_json::{Value, json};
use tempfile::TempDir;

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

const SECRET_ENV: [(&str, &str); 5] = [
    ("OPENAI_API_KEY", "sentinel-openai-key"),
    ("ANTHROPIC_API_KEY", "sentinel-anthropic-key"),
    ("TEST_TOKEN", "sentinel-test-token"),
    ("SOME_SECRET", "sentinel-some-secret"),
    ("GOOGLE_API_KEY", "sentinel-google-key"),
];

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
        let executable = bin.join("pi");
        if fs::hard_link(env!("CARGO_BIN_EXE_pi-rpc-fixture"), &executable).is_err() {
            fs::copy(env!("CARGO_BIN_EXE_pi-rpc-fixture"), &executable)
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
        let mut env = HashMap::new();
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
            r#"{"version":2,"entries":[{"id":"pi","command":"pi","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"rpc":{"protocol":"pi-rpc"}}}],"catalog":{"binding":"agentic","source":"pi_rpc_available_models"}}]}"#,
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

    async fn open_in(
        &self,
        driver: PiRpcDriver,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        dir: PathBuf,
    ) -> Result<Box<dyn Session>, Refused> {
        driver
            .open(
                runtime,
                registry,
                SessionOptions::new(dir).with_permission_mode(PermissionMode::DenyAll),
            )
            .await
    }

    async fn open(
        &self,
        registry: &RuntimeRegistry,
        runtime: &RuntimeHandle,
        scenario: &str,
    ) -> (Box<dyn Session>, PathBuf) {
        let dir = self.run_dir(scenario);
        let session = self
            .open_in(PiRpcDriver::new(), registry, runtime, dir.clone())
            .await
            .expect("open pi RPC session");
        (session, dir)
    }
}

fn group_members(pgid: u32) -> Vec<u32> {
    let output = Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid="])
        .output()
        .expect("ps");
    assert!(
        output.status.success(),
        "process enumeration failed: {output:?}"
    );
    let listing = String::from_utf8(output.stdout).expect("ps utf8");
    let mut members = Vec::new();
    for line in listing.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.split_whitespace();
        let group: u32 = fields
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("invalid ps line: {line:?}"));
        let stat = fields
            .next()
            .unwrap_or_else(|| panic!("invalid ps line: {line:?}"));
        let pid: u32 = fields
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("invalid ps line: {line:?}"));
        if group == pgid && !stat.starts_with('Z') {
            members.push(pid);
        }
    }
    members
}

fn read_pids(dir: &Path) -> Vec<u32> {
    fs::read_to_string(dir.join("fixture-pids"))
        .expect("fixture pids")
        .split_whitespace()
        .map(|value| value.parse().expect("pid"))
        .collect()
}

fn child_pids(dir: &Path) -> (u32, u32) {
    let pids = read_pids(dir);
    assert_eq!(
        pids.len(),
        2,
        "fixture must report distinct leader and descendant pids: {pids:?}"
    );
    assert_ne!(pids[0], pids[1], "leader and descendant pids must differ");
    (pids[0], pids[1])
}

fn assert_no_private_home(dir: &Path) {
    let canonical = fs::canonicalize(dir).expect("canonical caller dir");
    assert!(
        fs::read_dir(&canonical)
            .expect("caller dir")
            .flatten()
            .all(|entry| !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pi-rpc-home-")),
        "private HOME survived reclaim in {}",
        canonical.display()
    );
}

fn temp_probe_dirs() -> Vec<PathBuf> {
    let prefix = format!(".pi-rpc-probe-{}-", std::process::id());
    let mut dirs: Vec<PathBuf> = fs::read_dir(std::env::temp_dir())
        .expect("temp dir")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .collect();
    dirs.sort();
    dirs
}

fn read_args(dir: &Path) -> Vec<String> {
    let value: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("fixture-args.json")).expect("args"))
            .expect("args json");
    value
        .as_array()
        .expect("args array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn read_env(dir: &Path) -> HashMap<String, String> {
    let value: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("fixture-env.json")).expect("env"))
            .expect("env json");
    value
        .as_object()
        .expect("env object")
        .iter()
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
        .collect()
}

fn prompt_messages(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("fixture-prompts.log"))
        .map(|content| {
            content
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| {
                    let value: Value = serde_json::from_str(line).expect("prompt record");
                    value
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn assert_clean_proof(proof: &agents_hub_dev::supervise::ReclaimProof) {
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

async fn wait_for_frames(recorder: &Recorder, count: usize) {
    for _ in 0..1000 {
        if recorder.frames().len() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("fixture never emitted {count} frames");
}

#[tokio::test]
async fn driver_declares_honest_pi_rpc_capabilities_and_probe_handshakes() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = PiRpcDriver::new();
    assert_eq!(driver.id(), DriverId::PiRpc);
    assert_eq!(
        driver.transport(),
        Transport::Rpc {
            protocol: "pi-rpc".to_owned(),
            args: Vec::new(),
        }
    );
    assert_eq!(
        driver.declared(),
        Capabilities {
            streaming: true,
            cancel: true,
            permission_policy: false,
            mcp_injection: false,
            resume: true,
        }
    );
    assert!(driver.supports_model_selection());
    assert!(driver.supports_model_provider());
    assert_eq!(driver.supported_profiles(), vec![SessionProfile::Agentic]);
    assert_eq!(
        driver.pure_reasoning_support(),
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported)
    );
    let before = temp_probe_dirs();
    let report = driver
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect("probe handshake");
    assert_eq!(
        driver.support(),
        CapabilitySupportSet {
            streaming: CapabilitySupport::Supported,
            cancel: CapabilitySupport::Supported,
            permission_policy: CapabilitySupport::ProtocolUnsupported,
            mcp_injection: CapabilitySupport::ProtocolUnsupported,
            resume: CapabilitySupport::Supported,
        }
    );
    assert_eq!(report.driver, DriverId::PiRpc);
    assert_eq!(report.runtime, runtime);
    assert_eq!(report.host_auth, HostAuthStatus::Unobserved);
    let expected_support = CapabilitySupportSet {
        resume: CapabilitySupport::Unobserved,
        ..driver.support()
    };
    assert_eq!(report.negotiated, expected_support.to_capabilities());
    assert_eq!(report.support, expected_support);
    assert_eq!(report.supported_profiles, driver.supported_profiles());
    assert_eq!(
        report.pure_reasoning_support,
        driver.pure_reasoning_support()
    );
    assert_eq!(report.negotiated, report.support.to_capabilities());
    assert_eq!(
        temp_probe_dirs(),
        before,
        "probe directory was not cleaned up"
    );

    let wrong = agents_hub::VerifiedRuntime::verify(
        "wrong".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Acp { args: Vec::new() },
        )],
        None,
        &fixture.home.join("bin/pi"),
    )
    .expect("verified fixture");
    let wrong_runtime = registry.issue(wrong);
    let error = driver
        .probe(&wrong_runtime, &registry, SessionProfile::Agentic)
        .await
        .expect_err("wrong transport");
    assert_eq!(error.code, Refusal::Unsupported);

    let stdio = McpServer::new(
        "probe".to_owned(),
        McpTransport::Stdio {
            command: "python3".to_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    );
    let dir = fixture.run_dir("positive");
    let error = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_mcp_servers(vec![stdio.clone()]),
        )
        .await
        .map(|_| ())
        .expect_err("mcp");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(error.message.contains("MCP"));
    assert!(!dir.join("fixture-args.json").exists());
    let error = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_resume(Some("resume-token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("non-agentic resume");
    assert_eq!(error.code, Refusal::InvalidInput);
    let error = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::PureReasoning)
                .with_mcp_servers(vec![stdio.clone()]),
        )
        .await
        .map(|_| ())
        .expect_err("non-agentic mcp");
    assert_eq!(error.code, Refusal::InvalidInput);
    let error = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_profile(SessionProfile::StructuredShot)
                .with_resume(Some("valid-resume-token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("one shot resume");
    assert_eq!(error.code, Refusal::InvalidInput);
    let error = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_resume(Some("bad token".to_owned())),
        )
        .await
        .map(|_| ())
        .expect_err("invalid resume");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!error.message.contains("bad token"));
    assert!(!dir.join("fixture-args.json").exists());
    assert!(!dir.join("fixture-pids").exists());
}

#[tokio::test]
async fn binding_extras_append_after_sealed_args_and_collisions_refuse() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let executable = fixture.home.join("bin/pi");
    let bindings = |args: Vec<String>| {
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args,
            },
        )]
    };
    let verified = agents_hub::VerifiedRuntime::verify(
        "pi".to_owned(),
        bindings(vec!["--extra".to_owned(), "value".to_owned()]),
        None,
        &executable,
    )
    .expect("verified pi with extras");
    let runtime = registry.issue(verified);
    let dir = fixture.run_dir("positive");
    let session = PiRpcDriver::new()
        .open(&runtime, &registry, SessionOptions::new(dir.clone()))
        .await
        .expect("open pi with extras");
    session.close().await.expect("close");
    let args = read_args(&dir);
    assert_eq!(
        &args[1..],
        &["--mode", "rpc", "--no-session", "--extra", "value"]
    );

    let collision = agents_hub::VerifiedRuntime::verify(
        "pi".to_owned(),
        bindings(vec!["--mode=json".to_owned()]),
        None,
        &executable,
    )
    .expect("verified pi with collision");
    let collision_runtime = registry.issue(collision);
    let collision_dir = fixture.run_dir("positive");
    let error = PiRpcDriver::new()
        .open(
            &collision_runtime,
            &registry,
            SessionOptions::new(collision_dir.clone()),
        )
        .await
        .map(|_| ())
        .expect_err("sealed option collision must refuse");
    assert_eq!(error.code, Refusal::InvalidInput);
    assert!(!collision_dir.join("fixture-args.json").exists());
}

#[tokio::test]
async fn positive_turn_streams_text_and_thought_until_agent_settled_without_at_file_args() {
    let _env = lock_env();
    let mut vars = SECRET_ENV.to_vec();
    vars.extend([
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
    let _host_env = HostEnv::set(&vars);
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "Hello @file.txt".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("positive turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(outcome.usage.is_none());
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::Text {
                delta: "Hello ".to_owned()
            },
            TurnFrame::Thought {
                delta: "think".to_owned()
            },
            TurnFrame::Text {
                delta: "world".to_owned()
            },
        ]
    );
    let args = read_args(&dir);
    assert_eq!(
        &args[1..],
        &["--mode", "rpc", "--no-session"][..],
        "prompt must never be passed as an argv argument"
    );
    assert_eq!(prompt_messages(&dir), vec!["Hello @file.txt".to_owned()]);
    let env = read_env(&dir);
    assert_eq!(
        env.get("AGENTS_HUB_ENV_INHERIT_CANARY").map(String::as_str),
        Some("arbitrary-caller-value")
    );
    for (name, value) in SECRET_ENV {
        assert_eq!(
            env.get(name).map(String::as_str),
            Some(value),
            "caller env {name} was not inherited"
        );
    }
    assert_eq!(
        env.get("XDG_CONFIG_HOME").map(String::as_str),
        Some("/tmp/agents-hub-xdg")
    );
    assert_eq!(
        env.get("HTTPS_PROXY").map(String::as_str),
        Some("http://127.0.0.1:9")
    );
    assert_eq!(
        env.get("SSL_CERT_FILE").map(String::as_str),
        Some("/tmp/agents-hub-cert.pem")
    );
    assert_no_private_home(&dir);
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    assert!(
        dir.join("fixture-eof").exists(),
        "stdin EOF was not observed"
    );
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn authenticated_proxy_values_are_inherited_for_pi_spawn() {
    let _env = lock_env();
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
    ];
    let _host_env = HostEnv::set(&unsafe_proxies);
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();
    session
        .turn(
            TurnRequest::Agentic {
                prompt: "Hello @file.txt".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("positive turn");
    let env = read_env(&dir);
    for (name, value) in unsafe_proxies {
        assert_eq!(
            env.get(name).map(String::as_str),
            Some(value),
            "caller proxy {name} was not inherited"
        );
    }
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn abort_cancels_active_turn_and_close_reclaims_child_group() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel").await;
    let session_arc: Arc<dyn Session> = Arc::from(session);
    let recorder = Recorder::default();
    let turn = {
        let session = session_arc.clone();
        let mut recorder = recorder.clone();
        tokio::spawn(async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel".to_owned(),
                    },
                    &mut recorder,
                )
                .await
        })
    };
    wait_for_frames(&recorder, 1).await;
    session_arc.cancel().await.expect("cancel");
    let outcome = turn
        .await
        .expect("turn join")
        .expect("cancelled turn outcome");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert_eq!(
        recorder.frames(),
        vec![TurnFrame::Text {
            delta: "cancel-ready".to_owned()
        }]
    );
    assert_eq!(prompt_messages(&dir), vec!["cancel".to_owned()]);
    let (leader, child) = child_pids(&dir);
    let members = group_members(leader);
    assert!(
        members.contains(&leader) && members.contains(&child),
        "descendant was not observed before reclaim: {members:?}"
    );
    let proof = session_arc.close().await.expect("close");
    assert_clean_proof(&proof);
    assert!(
        group_members(leader).is_empty(),
        "child {child} survived reclaim"
    );
    assert!(
        dir.join("fixture-eof").exists(),
        "stdin EOF was not observed"
    );
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn close_reclaims_child_process_group_and_is_idempotent() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "child").await;
    let (leader, child) = child_pids(&dir);
    let members = group_members(leader);
    assert!(
        members.contains(&leader) && members.contains(&child),
        "descendant was not observed before reclaim: {members:?}"
    );
    let proof = session.close().await.expect("first close");
    assert_clean_proof(&proof);
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
    assert!(
        group_members(leader).is_empty(),
        "child {child} survived reclaim"
    );
    assert!(
        dir.join("fixture-eof").exists(),
        "stdin EOF was not observed"
    );
    assert_no_private_home(&dir);
    assert_eq!(session.close().await.expect("idempotent close"), proof);
}

#[tokio::test]
async fn handshake_and_protocol_refusals_map_to_protocol_error() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for scenario in [
        "malformed-handshake",
        "oversized-line",
        "wrong-id",
        "success-false",
        "state-missing",
        "state-streaming-string",
        "state-streaming-true",
        "closed-handshake",
    ] {
        let dir = fixture.run_dir(scenario);
        let error = fixture
            .open_in(PiRpcDriver::new(), &registry, &runtime, dir)
            .await
            .err()
            .unwrap_or_else(|| panic!("{scenario} should refuse"));
        assert_eq!(error.code, Refusal::ProtocolError, "{scenario}");
    }
    let dir = fixture.run_dir("invalid-cwd");
    let error = fixture
        .open_in(PiRpcDriver::new(), &registry, &runtime, dir.join("missing"))
        .await
        .err()
        .expect("missing cwd must refuse");
    assert_eq!(error.code, Refusal::InvalidInput);

    let driver = PiRpcDriver::with_timeouts(PiRpcTimeouts::new(
        Duration::from_millis(100),
        Duration::from_secs(1),
    ));
    let dir = fixture.run_dir("hang-handshake");
    let error = fixture
        .open_in(driver, &registry, &runtime, dir)
        .await
        .err()
        .expect("hung handshake must time out");
    assert_eq!(error.code, Refusal::Timeout);
}

#[tokio::test]
async fn custom_command_timeout_bounds_prompt_write() {
    let _env = lock_env();
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let executable = fixture.home.join("bin/pi");
    fs::remove_file(&executable).expect("remove fixture binary");
    fs::write(
        &executable,
        "#!/bin/sh\nIFS= read -r line\nprintf '%s\\n' '{\"type\":\"response\",\"id\":\"state-1\",\"command\":\"get_state\",\"success\":true,\"data\":{\"isStreaming\":false}}'\nexec /bin/sleep 30\n",
    )
    .expect("launcher script");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("launcher mode");
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("custom-command-timeout");
    let driver = PiRpcDriver::with_timeouts(PiRpcTimeouts::new(
        Duration::from_secs(5),
        Duration::from_millis(200),
    ));
    let session = fixture
        .open_in(driver, &registry, &runtime, dir.clone())
        .await
        .expect("open stalled-pipe session");
    let prompt = "x".repeat(2 * 1024 * 1024);
    let started = std::time::Instant::now();
    let error = tokio::time::timeout(
        Duration::from_secs(3),
        session.turn(TurnRequest::Agentic { prompt }, &mut Recorder::default()),
    )
    .await
    .expect("command write stayed bounded")
    .expect_err("stalled pipe must hit the configured command timeout");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "hardcoded COMMAND_BUDGET was used: {:?}",
        started.elapsed()
    );
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn slow_turn_succeeds_under_session_timeout_and_shorter_timeout_reclaims() {
    let _env = lock_env();
    let fixture = Fixture::new();
    let script = r#"#!/bin/sh
scenario=$(cat fixture-scenario 2>/dev/null)
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
  case "$line" in
    *'"type":"get_state"'*)
      printf '{"type":"response","id":"%s","command":"get_state","success":true,"data":{"isStreaming":false}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      printf '{"type":"response","id":"%s","command":"get_available_models","success":true,"data":{"models":[{"provider":"loopback","id":"synthetic-model","api":"openai-completions","baseUrl":"http://127.0.0.1:43117/v1"}]}}\n' "$id"
      ;;
    *'"type":"prompt"'*)
      printf '{"type":"response","id":"%s","command":"prompt","success":true,"data":{"disposition":"started"}}\n' "$id"
      if [ "$scenario" = "hang-turn" ]; then
        exec /bin/sleep 30
      fi
      /bin/sleep 2
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"slow-turn"}}\n'
      printf '{"type":"agent_end","messages":[],"willRetry":false}\n'
      printf '{"type":"agent_settled","aborted":false}\n'
      ;;
  esac
done
"#;
    install_pi_script(&fixture, script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("slow-turn");
    let session = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_secs(10))),
        )
        .await
        .expect("open bounded pi session");
    let mut recorder = Recorder::default();
    let started = Instant::now();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "slow".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("slow pi turn must succeed under the session timeout");
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_clean_proof(&session.close().await.expect("close"));
    let dir = fixture.run_dir("hang-turn");
    let session = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(Duration::from_millis(200))),
        )
        .await
        .expect("open short pi session");
    let mut recorder = Recorder::default();
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "hang".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect_err("short pi timeout must fire");
    assert_eq!(error.code, Refusal::Timeout);
    let proof = session.close().await.expect("close after timeout");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn turn_refusals_and_capabilities_stay_honest() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    for scenario in [
        "prompt-refused",
        "wrong-prompt-id",
        "missing-settled",
        "malformed-event",
        "duplicate-ack",
        "unsolicited-abort-response",
    ] {
        let (session, _dir) = fixture.open(&registry, &runtime, scenario).await;
        let mut recorder = Recorder::default();
        let error = session
            .turn(
                TurnRequest::Agentic {
                    prompt: "hello".to_owned(),
                },
                &mut recorder,
            )
            .await
            .expect_err(scenario);
        assert_eq!(error.code, Refusal::ProtocolError, "{scenario}");
        assert!(error.prompt_dispatched, "{scenario}");
        let proof = session.close().await.expect("close after failure");
        assert_clean_proof(&proof);
    }
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let error = session.attest().await.expect_err("attestation unsupported");
    assert_eq!(error.code, Refusal::Unsupported);
    let pure = PureReasoning::new(
        Destination::new(
            "loopback".to_owned(),
            "synthetic-model".to_owned(),
            "openai-completions".to_owned(),
            "http://127.0.0.1:43117/v1".to_owned(),
        ),
        "{\"prompt\":\"hello\"}".to_owned(),
        json!({"type": "object"}),
    )
    .expect("pure request");
    let error = session
        .turn(TurnRequest::PureReasoning(pure), &mut Recorder::default())
        .await
        .expect_err("pure reasoning unsupported");
    assert_eq!(error.code, Refusal::Unsupported);
    assert!(!error.prompt_dispatched);
    assert!(prompt_messages(&dir).is_empty());
    let proof = session.close().await.expect("close");
    assert_clean_proof(&proof);
}

#[tokio::test]
async fn handled_prompt_succeeds_only_as_first_disposition() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "handled").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "handled".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("standalone handled disposition");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert!(recorder.frames().is_empty());
    let (leader, _) = {
        let pids = read_pids(&dir);
        assert_eq!(pids.len(), 1);
        (pids[0], pids[0])
    };
    let proof = session.close().await.expect("close after handled");
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    assert_no_private_home(&dir);

    let (session, dir) = fixture.open(&registry, &runtime, "duplicate-ack").await;
    let error = session
        .turn(
            TurnRequest::Agentic {
                prompt: "duplicate".to_owned(),
            },
            &mut Recorder::default(),
        )
        .await
        .expect_err("second prompt acknowledgement must be refused");
    assert_eq!(error.code, Refusal::ProtocolError);
    let leader = read_pids(&dir)[0];
    let proof = session.close().await.expect("close after duplicate ack");
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn wrong_id_abort_response_is_rejected_and_reclaimed() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open(&registry, &runtime, "cancel-wrong-abort-id")
        .await;
    let session_arc: Arc<dyn Session> = Arc::from(session);
    let recorder = Recorder::default();
    let turn = {
        let session = session_arc.clone();
        let mut recorder = recorder.clone();
        tokio::spawn(async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel-wrong-id".to_owned(),
                    },
                    &mut recorder,
                )
                .await
        })
    };
    wait_for_frames(&recorder, 1).await;
    let cancel_error = session_arc
        .cancel()
        .await
        .expect_err("wrong abort id must fail");
    assert_eq!(cancel_error.code, Refusal::ProtocolError);
    let turn_error = turn
        .await
        .expect("turn join")
        .expect_err("turn must fail on uncorrelated abort response");
    assert_eq!(turn_error.code, Refusal::ProtocolError);
    let leader = read_pids(&dir)[0];
    let proof = session_arc
        .close()
        .await
        .expect("close after wrong abort id");
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn late_abort_reply_survives_consecutive_cancel_turns() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "cancel-late-reply").await;
    let session_arc: Arc<dyn Session> = Arc::from(session);
    for (prompt, expected_delta) in [("turn-a", "cancel-ready-a"), ("turn-b", "cancel-ready-b")] {
        let recorder = Recorder::default();
        let turn = {
            let session = session_arc.clone();
            let mut recorder = recorder.clone();
            let prompt = prompt.to_owned();
            tokio::spawn(async move {
                session
                    .turn(TurnRequest::Agentic { prompt }, &mut recorder)
                    .await
            })
        };
        wait_for_frames(&recorder, 1).await;
        session_arc
            .cancel()
            .await
            .unwrap_or_else(|error| panic!("{prompt} cancel failed: {error:?}"));
        let outcome = turn
            .await
            .expect("turn join")
            .unwrap_or_else(|error| panic!("{prompt} turn failed: {error:?}"));
        assert_eq!(outcome.stop, StopReason::Cancelled, "{prompt}");
        assert_eq!(
            recorder.frames(),
            vec![TurnFrame::Text {
                delta: expected_delta.to_owned()
            }],
            "{prompt}"
        );
    }
    let leader = read_pids(&dir)[0];
    let proof = session_arc
        .close()
        .await
        .expect("close after consecutive cancels");
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn duplicate_abort_reply_is_rejected_and_reclaimed() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture
        .open(&registry, &runtime, "cancel-duplicate-abort-reply")
        .await;
    let session_arc: Arc<dyn Session> = Arc::from(session);
    let recorder = Recorder::default();
    let turn = {
        let session = session_arc.clone();
        let mut recorder = recorder.clone();
        tokio::spawn(async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel-duplicate".to_owned(),
                    },
                    &mut recorder,
                )
                .await
        })
    };
    wait_for_frames(&recorder, 1).await;
    let cancel_error = session_arc
        .cancel()
        .await
        .expect_err("duplicate abort reply must fail");
    assert_eq!(cancel_error.code, Refusal::ProtocolError);
    let turn_error = turn
        .await
        .expect("turn join")
        .expect_err("turn must fail on duplicate abort reply");
    assert_eq!(turn_error.code, Refusal::ProtocolError);
    let leader = read_pids(&dir)[0];
    let proof = session_arc
        .close()
        .await
        .expect("close after duplicate abort reply");
    assert_clean_proof(&proof);
    assert!(group_members(leader).is_empty());
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn interrupted_close_retains_inflight_proof_across_retry() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "stalled-child").await;
    let (leader, child) = child_pids(&dir);
    let members = group_members(leader);
    assert!(
        members.contains(&leader) && members.contains(&child),
        "descendant was not observed before reclaim: {members:?}"
    );
    let interrupted = tokio::time::timeout(Duration::from_millis(50), session.close()).await;
    assert!(
        interrupted.is_err(),
        "close should still be waiting on stdout EOF"
    );
    let proof = session
        .close()
        .await
        .expect("retry close awaits retained proof");
    assert_clean_proof(&proof);
    assert!(
        proof.pgid.is_some(),
        "retry must not synthesize a skipped proof"
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    let retained = session
        .as_any()
        .downcast_ref::<agents_hub::PiRpcSession>()
        .expect("pi rpc session")
        .reclaim_proof()
        .await;
    assert_eq!(retained, Some(proof.clone()));
    assert!(
        group_members(leader).is_empty(),
        "child {child} survived reclaim"
    );
    assert!(
        dir.join("fixture-eof").exists(),
        "stdin EOF was not observed"
    );
    assert_no_private_home(&dir);
}

#[tokio::test]
async fn resume_model_provider_catalog_switch_and_tools_usage_work() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("tools-and-usage");
    let session = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_resume(Some("resume-token".to_owned()))
                .with_model(Some(
                    ModelSelection::new("custom-model").with_provider(Some("custom".to_owned())),
                )),
        )
        .await
        .expect("open pi session with resume and model");
    assert_eq!(session.resume_token(), Some("resume-token".to_owned()));
    assert!(session.capabilities().resume);
    let args = read_args(&dir);
    assert_eq!(
        &args[1..],
        &[
            "--mode",
            "rpc",
            "--session",
            "resume-token",
            "--model",
            "custom-model",
            "--provider",
            "custom",
        ]
    );

    let pi = session
        .as_any()
        .downcast_ref::<agents_hub::PiRpcSession>()
        .expect("pi rpc session");
    let providers = pi.available_models().await.expect("available models");
    assert_eq!(providers.len(), 2);
    assert_eq!(providers[0].id, "fixture");
    assert_eq!(providers[0].models.len(), 2);
    assert_eq!(providers[0].models[0].model_id, "fixture-model");
    assert_eq!(providers[0].models[1].model_id, "bad-url");
    assert_eq!(providers[0].models[1].base_url, None);
    assert_eq!(providers[1].id, "other");

    pi.set_model(&ModelSelection::new("next-model").with_provider(Some("other".to_owned())))
        .await
        .expect("set_model");
    assert_eq!(
        pi.set_model(&ModelSelection::new("next-model"))
            .await
            .expect_err("missing provider")
            .code,
        Refusal::InvalidInput
    );
    pi.switch_session("next-session")
        .await
        .expect("switch_session");
    assert_eq!(
        pi.switch_session("cancel-switch")
            .await
            .expect_err("cancelled switch_session")
            .code,
        Refusal::Cancelled
    );

    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "use tool".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("tools and usage turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(outcome.usage, Some(Usage::new(10, 20)));
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::ToolCall {
                id: "call-1".to_owned(),
                name: "read".to_owned(),
                input: json!({"path": "README.md"}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-1".to_owned(),
                output: "part".to_owned(),
                status: Some(agents_hub::ToolCallStatus::Running),
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCallUpdate {
                id: "call-1".to_owned(),
                output: "done".to_owned(),
                status: Some(agents_hub::ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: None,
            },
        ]
    );
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn tool_updates_dedup_cumulative_output_and_surface_errors() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "tools-dedup").await;
    let mut recorder = Recorder::default();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "use tools".to_owned(),
            },
            &mut recorder,
        )
        .await
        .expect("dedup tools turn");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(
        recorder.frames(),
        vec![
            TurnFrame::ToolCall {
                id: "call-2".to_owned(),
                name: "read".to_owned(),
                input: json!({"path": "README.md"}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-2".to_owned(),
                output: "part".to_owned(),
                status: Some(agents_hub::ToolCallStatus::Running),
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCallUpdate {
                id: "call-2".to_owned(),
                output: "ial".to_owned(),
                status: Some(agents_hub::ToolCallStatus::Running),
                is_error: None,
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCallUpdate {
                id: "call-2".to_owned(),
                output: String::new(),
                status: Some(agents_hub::ToolCallStatus::Completed),
                is_error: Some(false),
                exit_code: None,
                diff: None,
            },
            TurnFrame::ToolCall {
                id: "call-3".to_owned(),
                name: "write".to_owned(),
                input: json!({"path": "out.txt"}),
            },
            TurnFrame::ToolCallUpdate {
                id: "call-3".to_owned(),
                output: "boom".to_owned(),
                status: Some(agents_hub::ToolCallStatus::Failed),
                is_error: Some(true),
                exit_code: None,
                diff: None,
            },
        ]
    );
    assert_clean_proof(&session.close().await.expect("close"));
    let _ = dir;
}

#[tokio::test]
async fn session_set_model_and_model_snapshot_stay_in_sync() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("session-set-model");
    let driver = PiRpcDriver::new();
    assert!(driver.supports_reasoning_effort());
    assert!(!driver.supports_service_tier());
    let session = driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir.clone()).with_model(Some(
                ModelSelection::new("custom-model").with_provider(Some("custom".to_owned())),
            )),
        )
        .await
        .expect("open pi session");

    let advertised = session
        .advertised_models()
        .await
        .expect("advertised models");
    assert_eq!(
        advertised
            .iter()
            .map(|model| model.model_id.as_str())
            .collect::<Vec<_>>(),
        ["fixture-model", "bad-url", "other-model"]
    );
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("initial current model")
            .model_id,
        "custom-model"
    );

    session
        .set_model(ModelSelection::new("next-model").with_provider(Some("other".to_owned())))
        .await
        .expect("session set_model");
    assert_eq!(
        session
            .current_model()
            .await
            .expect("current model")
            .expect("updated current model")
            .model_id,
        "next-model"
    );
    let advertised = session
        .advertised_models()
        .await
        .expect("advertised models");
    assert_eq!(advertised.len(), 3);

    assert_eq!(
        session
            .set_model(ModelSelection::new("next-model"))
            .await
            .expect_err("missing provider")
            .code,
        Refusal::InvalidInput
    );
    session
        .set_model(
            ModelSelection::new("next-model")
                .with_provider(Some("other".to_owned()))
                .with_reasoning_effort(Some("high".to_owned())),
        )
        .await
        .expect("reasoning effort accepted");
    let commands = fs::read_to_string(dir.join("fixture-commands.log")).expect("commands log");
    assert!(commands.contains("\"type\":\"set_thinking_level\""));
    assert!(commands.contains("\"level\":\"high\""));
    assert_eq!(
        session
            .set_model(
                ModelSelection::new("next-model")
                    .with_provider(Some("other".to_owned()))
                    .with_service_tier(Some("priority".to_owned()))
            )
            .await
            .expect_err("unsupported service tier")
            .code,
        Refusal::Unsupported
    );
    assert_eq!(
        session
            .set_model(ModelSelection::new("bad model").with_provider(Some("other".to_owned())))
            .await
            .expect_err("unsafe model id")
            .code,
        Refusal::InvalidInput
    );
    session.close().await.expect("close");
}

fn install_pi_script(fixture: &Fixture, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let program = fixture.home.join("bin/pi");
    let _ = fs::remove_file(&program);
    fs::write(&program, script).expect("write pi script");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("pi script mode");
}

fn pi_response_script(available_models_response: &str) -> String {
    format!(
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{{"type":"response","id":"%s","command":"get_state","success":true,"data":{{"isStreaming":false}}}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '%s\n' '{response}' | sed "s/__ID__/$id/"
      ;;
  esac
done
"#,
        response = available_models_response
    )
}

#[tokio::test]
async fn list_models_lists_providers_without_prompt() {
    let fixture = Fixture::new();
    let args_file = fixture.home.join("list-models-args");
    let lines_file = fixture.home.join("list-models-lines");
    let script = format!(
        r#"#!/bin/sh
printf '%s\n' "$@" > '{}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> '{}'
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{{"type":"response","id":"%s","command":"get_state","success":true,"data":{{"isStreaming":false,"model":{{"provider":"alpha","id":"a1"}}}}}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{{"type":"response","id":"%s","command":"get_available_models","success":true,"data":{{"models":[{{"provider":"alpha","id":"a1","api":"openai-completions","baseUrl":"https://alpha.example/v1","name":"Alpha One","contextWindow":200000,"maxTokens":32000,"reasoning":true,"input":["text","image"]}},{{"provider":"alpha","id":"a1","name":"Duplicate Alpha"}},{{"provider":"alpha","id":"unsafe-url","api":"responses","baseUrl":"https://user:pass@alpha.example/v1"}},{{"provider":"beta","id":"b1","name":"https://leak.example/v1","contextWindow":"bad","reasoning":"yes","input":"image"}}]}}}}\n' "$id"
      ;;
  esac
done
"#,
        args_file.display(),
        lines_file.display()
    );
    install_pi_script(&fixture, &script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let catalog = PiRpcDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect("pi catalog");
    assert_eq!(catalog.source, CatalogSource::PiRpcAvailableModels);
    assert!(catalog.customizable);
    assert_eq!(catalog.readonly_reason, None);
    assert_eq!(
        catalog
            .providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "beta"]
    );
    assert!(catalog.providers.iter().all(|provider| provider.can_edit));
    assert_eq!(catalog.default_provider.as_deref(), Some("alpha"));
    assert_eq!(catalog.default_model.as_deref(), Some("a1"));
    assert!(catalog.providers[0].is_default);
    assert!(!catalog.providers[1].is_default);
    assert_eq!(
        catalog.providers[0]
            .models
            .iter()
            .map(|model| model.model_id.as_str())
            .collect::<Vec<_>>(),
        vec!["a1", "unsafe-url"]
    );
    let a1 = &catalog.providers[0].models[0];
    assert!(a1.is_default);
    assert_eq!(a1.api.as_deref(), Some("openai-completions"));
    assert_eq!(a1.base_url.as_deref(), Some("https://alpha.example/v1"));
    assert_eq!(a1.display_name.as_deref(), Some("Alpha One"));
    assert_eq!(a1.context_window, Some(200_000));
    assert_eq!(a1.max_output_tokens, Some(32_000));
    assert_eq!(a1.capabilities, vec!["reasoning"]);
    assert_eq!(a1.input_modalities, vec!["text", "image"]);
    let unsafe_url = &catalog.providers[0].models[1];
    assert!(!unsafe_url.is_default);
    assert_eq!(unsafe_url.api.as_deref(), Some("responses"));
    assert_eq!(unsafe_url.base_url, None);
    assert_eq!(unsafe_url.display_name, None);
    assert_eq!(unsafe_url.context_window, None);
    assert!(unsafe_url.capabilities.is_empty());
    let b1 = &catalog.providers[1].models[0];
    assert_eq!(b1.model_id, "b1");
    assert!(!b1.is_default);
    assert_eq!(b1.display_name, None);
    assert_eq!(b1.context_window, None);
    assert_eq!(b1.max_output_tokens, None);
    assert!(b1.capabilities.is_empty());
    assert!(b1.input_modalities.is_empty());
    assert_eq!(
        fs::read_to_string(&args_file).expect("catalog args"),
        "--mode\nrpc\n--no-session\n"
    );
    let observed = fs::read_to_string(&lines_file).expect("catalog lines");
    assert!(observed.contains("\"type\":\"get_state\""));
    assert!(observed.contains("\"type\":\"get_available_models\""));
    assert!(!observed.contains("\"type\":\"prompt\""));
}

#[tokio::test]
async fn hub_lists_models_through_builtin_pi_catalog_declaration() {
    let fixture = Fixture::new();
    install_pi_script(
        &fixture,
        &pi_response_script(
            r#"{"type":"response","id":"__ID__","command":"get_available_models","success":true,"data":{"models":[{"provider":"deepseek","id":"deepseek-flash","api":"openai-completions","baseUrl":"https://deepseek.example/v1"}]}}"#,
        ),
    );
    let manifest = Discovery::builtin_manifest().expect("built-in manifest");
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "pi")
        .expect("built-in pi entry");
    let verified = agents_hub::VerifiedRuntime::verify(
        entry.id.clone(),
        entry.bindings.clone(),
        entry.catalog.clone(),
        &fixture.home.join("bin/pi"),
    )
    .expect("verified built-in pi runtime");
    let hub = agents_hub::AgentsHub::new().with_cwd(&fixture.home);
    let runtime = hub.registry().issue(verified);
    let catalog = hub.list_models(&runtime).await.expect("hub pi catalog");
    assert_eq!(catalog.source, CatalogSource::PiRpcAvailableModels);
    assert_eq!(catalog.harness_id, "pi");
    assert_eq!(catalog.providers[0].id, "deepseek");
    assert_eq!(catalog.providers[0].models[0].model_id, "deepseek-flash");
}

#[tokio::test]
async fn list_models_maps_failures_to_sanitized_refusals() {
    let auth = pi_response_script(
        r#"{"type":"response","id":"__ID__","command":"get_available_models","success":false,"error":"No API key found for the selected model; run /login"}"#,
    );
    let fixture = Fixture::new();
    install_pi_script(&fixture, &auth);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let error = PiRpcDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("auth refusal");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert!(!error.message.contains("No API key"));
    assert_eq!(
        error.message,
        "Pi host authentication is unavailable; run pi /login or configure credentials in Pi's own host configuration or the caller environment"
    );

    let generic = pi_response_script(
        r#"{"type":"response","id":"__ID__","command":"get_available_models","success":false,"error":"sentinel-host-detail"}"#,
    );
    let fixture = Fixture::new();
    install_pi_script(&fixture, &generic);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let error = PiRpcDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("protocol refusal");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(error.message, "pi RPC command was not successful");
    assert!(!error.message.contains("sentinel-host-detail"));

    let missing = pi_response_script(
        r#"{"type":"response","id":"__ID__","command":"get_available_models","success":true,"data":{}}"#,
    );
    let fixture = Fixture::new();
    install_pi_script(&fixture, &missing);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let error = PiRpcDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("missing models");
    assert_eq!(error.code, Refusal::ProtocolError);
    assert_eq!(
        error.message,
        "RPC get_available_models response is missing models"
    );
}

#[tokio::test]
async fn list_models_timeout_reclaims_process_tree() {
    let fixture = Fixture::new();
    let pid_file = fixture.home.join("list-models-pids");
    let script = format!(
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      id=$(printf '%s' "$line" | sed -E 's/.*"id":"([^"]+)".*/\1/')
      printf '{{"type":"response","id":"%s","command":"get_state","success":true,"data":{{"isStreaming":false}}}}\n' "$id"
      ;;
    *'"type":"get_available_models"'*)
      /bin/sleep 30 &
      child=$!
      printf '%s %s\n' "$$" "$child" > '{}'
      wait
      ;;
  esac
done
"#,
        pid_file.display()
    );
    install_pi_script(&fixture, &script);
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let started = Instant::now();
    let error = PiRpcDriver::with_timeouts(PiRpcTimeouts::new(
        Duration::from_secs(5),
        Duration::from_millis(150),
    ))
    .list_models(&runtime, &registry)
    .await
    .expect_err("catalog timeout");
    assert_eq!(error.code, Refusal::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
    let pids: Vec<u32> = fs::read_to_string(&pid_file)
        .expect("catalog pids")
        .split_whitespace()
        .filter_map(|value| value.parse().ok())
        .collect();
    assert_eq!(pids.len(), 2);
    for pid in pids {
        for _ in 0..200 {
            if group_members(pid).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            group_members(pid).is_empty(),
            "catalog process {pid} survived reclaim"
        );
    }
}

const LIVE_PROBE_BUDGET: Duration = Duration::from_secs(20);

async fn live_probe_tool(tool: &str) -> String {
    let host_home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    let env = ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        host_home,
        current_uid(),
        Duration::from_secs(5),
        HashMap::new(),
    );
    let manifest = Manifest::parse(&format!(
        r#"{{"version":2,"entries":[{{"id":"{tool}","command":"{tool}","bindings":[{{"id":"agentic","profiles":["agentic"],"transport":{{"rpc":{{"protocol":"pi-rpc"}}}}}}]}}]}}"#
    ))
    .expect("live pi rpc manifest");
    let registry = RuntimeRegistry::new();
    let discovery_started = std::time::Instant::now();
    let report = Discovery::run(&manifest, &env, &registry).await;
    let discovery_ms = discovery_started.elapsed().as_millis();
    let verdict = report
        .candidates
        .into_iter()
        .find_map(|(candidate, verdict)| (candidate == tool).then_some(verdict));
    match verdict {
        Some(Discovered::NotInstalled) | None => {
            format!("discovery_ms={discovery_ms} NOT_INSTALLED skipped=not_installed")
        }
        Some(Discovered::UntrustedFile(detail)) => {
            format!("discovery_ms={discovery_ms} UNTRUSTED_FILE detail={detail}")
        }
        Some(Discovered::ProbeFailed(detail)) => {
            format!("discovery_ms={discovery_ms} PROBE_FAILED detail={detail}")
        }
        Some(Discovered::Verified(runtime)) => {
            let cwd = TempDir::new().expect("live probe cwd");
            let driver = PiRpcDriver::new();
            let open_started = std::time::Instant::now();
            match driver
                .open(
                    &runtime,
                    &registry,
                    SessionOptions::new(cwd.path().to_path_buf())
                        .with_permission_mode(PermissionMode::DenyAll),
                )
                .await
            {
                Ok(session) => {
                    let handshake_ms = open_started.elapsed().as_millis();
                    let close_started = std::time::Instant::now();
                    let close = session.close().await;
                    let shutdown_ms = close_started.elapsed().as_millis();
                    match close {
                        Ok(proof) => format!(
                            "discovery_ms={discovery_ms} HANDSHAKE_RECLAIMED handshake_ms={handshake_ms} shutdown_ms={shutdown_ms} proof_class={:?} cleanup={:?} tree_exit={:?} leader_exit={:?}",
                            proof.class(),
                            proof.cleanup,
                            proof.tree_exit,
                            proof.leader_exit
                        ),
                        Err(refusal) => format!(
                            "discovery_ms={discovery_ms} RECLAIM_FAILED handshake_ms={handshake_ms} shutdown_ms={shutdown_ms} code={} detail={}",
                            refusal.code.as_str(),
                            refusal.message
                        ),
                    }
                }
                Err(refusal) => format!(
                    "discovery_ms={discovery_ms} HANDSHAKE_FAILED handshake_ms={} code={} detail={}",
                    open_started.elapsed().as_millis(),
                    refusal.code.as_str(),
                    refusal.message
                ),
            }
        }
        Some(_) => format!("discovery_ms={discovery_ms} PROBE_FAILED detail=unknown verdict"),
    }
}

#[tokio::test]
#[ignore = "live local no-prompt Pi/PiG RPC probe; run with --ignored --nocapture"]
async fn live_admitted_pi_rpc_handshake() {
    for tool in ["pi"] {
        let started = std::time::Instant::now();
        let outcome = tokio::time::timeout(LIVE_PROBE_BUDGET, live_probe_tool(tool)).await;
        match outcome {
            Ok(detail) => println!(
                "PI_RPC tool={tool} elapsed_ms={} result={detail}",
                started.elapsed().as_millis()
            ),
            Err(_) => println!(
                "PI_RPC tool={tool} elapsed_ms={} result=TIMEOUT budget_ms={}",
                started.elapsed().as_millis(),
                LIVE_PROBE_BUDGET.as_millis()
            ),
        }
        assert!(
            started.elapsed() < LIVE_PROBE_BUDGET + Duration::from_secs(1),
            "{tool} exceeded its probe bound: {:?}",
            started.elapsed()
        );
    }
}

#[tokio::test]
async fn persistent_session_opt_in_returns_resume_token_and_default_keeps_no_session() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;

    let default_dir = fixture.run_dir("positive");
    let session = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(default_dir.clone()).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open default pi session");
    assert_eq!(session.resume_token(), None);
    assert!(!session.capabilities().resume);
    assert_eq!(
        session.capabilities(),
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    );
    assert!(read_args(&default_dir).contains(&"--no-session".to_owned()));
    session.close().await.expect("close default session");

    let persistent_dir = fixture.run_dir("positive");
    let session = PiRpcDriver::new()
        .with_persistent_sessions(true)
        .open(
            &runtime,
            &registry,
            SessionOptions::new(persistent_dir.clone())
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .expect("open persistent pi session");
    assert_eq!(session.resume_token(), Some("fixture".to_owned()));
    assert!(session.capabilities().resume);
    let args = read_args(&persistent_dir);
    assert_eq!(&args[1..], &["--mode", "rpc"]);
    session.close().await.expect("close persistent session");

    let manifest = Discovery::builtin_manifest().expect("built-in manifest");
    let entry = manifest
        .entries
        .iter()
        .find(|entry| entry.id == "pi")
        .expect("built-in pi entry");
    let verified = agents_hub::VerifiedRuntime::verify(
        entry.id.clone(),
        entry.bindings.clone(),
        entry.catalog.clone(),
        &fixture.home.join("bin/pi"),
    )
    .expect("verified built-in pi runtime");
    let hub = agents_hub::AgentsHub::new().with_cwd(&fixture.home);
    let runtime = hub.registry().issue(verified);
    let hub_dir = fixture.run_dir("positive");
    let session = hub
        .open_session(
            &runtime,
            SessionOptions::new(hub_dir.clone())
                .with_permission_mode(PermissionMode::DenyAll)
                .with_persist_session(true),
        )
        .await
        .expect("open persistent pi session through hub");
    assert_eq!(session.resume_token(), Some("fixture".to_owned()));
    assert!(session.capabilities().resume);
    let args = read_args(&hub_dir);
    assert_eq!(&args[1..], &["--mode", "rpc"]);
    session.close().await.expect("close hub persistent session");
}

#[tokio::test]
async fn stderr_auth_failure_classifies_without_echoing_raw_stderr() {
    let _lock = lock_env();
    let fixture = Fixture::new();
    install_pi_script(
        &fixture,
        "#!/bin/sh\nprintf 'Unauthorized: API_KEY=sentinel-pi-key /private/pi/auth.json\\n' >&2\nexit 1\n",
    );
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let dir = fixture.run_dir("positive");
    let error = PiRpcDriver::new()
        .open(
            &runtime,
            &registry,
            SessionOptions::new(dir).with_permission_mode(PermissionMode::DenyAll),
        )
        .await
        .err()
        .expect("auth stderr refuses open");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_eq!(
        error.message,
        "Pi host authentication is unavailable; run pi /login or configure credentials in Pi's own host configuration or the caller environment"
    );
    assert_error_chain_redacted(
        &error,
        &["sentinel-pi-key", "API_KEY", "/private/pi", "Unauthorized"],
    );

    let error = PiRpcDriver::new()
        .probe(&runtime, &registry, SessionProfile::Agentic)
        .await
        .expect_err("auth stderr refuses probe");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_error_chain_redacted(&error, &["sentinel-pi-key", "API_KEY", "/private/pi"]);

    let error = PiRpcDriver::new()
        .list_models(&runtime, &registry)
        .await
        .expect_err("auth stderr refuses catalog");
    assert_eq!(error.code, Refusal::HostAuthUnavailable);
    assert_error_chain_redacted(&error, &["sentinel-pi-key", "API_KEY", "/private/pi"]);
}

#[tokio::test]
async fn multimodal_request_is_refused_pre_send_on_pi_rpc() {
    let _env = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "positive").await;
    let mut recorder = Recorder::default();
    let refused = session
        .turn(
            TurnRequest::multimodal([
                ContentBlock::text("look"),
                ContentBlock::image_base64("image/png", "AAAA"),
            ]),
            &mut recorder,
        )
        .await
        .expect_err("pi RPC refuses multimodal blocks");
    assert_eq!(refused.code, Refusal::Unsupported);
    assert!(!refused.prompt_dispatched);
    assert!(prompt_messages(&dir).is_empty());

    let outcome = session
        .turn(
            TurnRequest::multimodal([ContentBlock::text("plain")]),
            &mut recorder,
        )
        .await
        .expect("text-only blocks still send");
    assert_eq!(outcome.stop, StopReason::EndTurn);
    assert_eq!(prompt_messages(&dir), vec!["plain".to_owned()]);
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn steer_delivers_mid_turn_and_refuses_without_active_turn_on_pi_rpc() {
    let _env = lock_env();
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "steer-active").await;
    let refused = session
        .steer("too early".to_owned())
        .await
        .expect_err("steer without an active turn is invalid");
    assert_eq!(refused.code, Refusal::InvalidInput);
    let session = Arc::new(session);
    let turn_session = Arc::clone(&session);
    let turn = tokio::spawn(async move {
        let mut recorder = Recorder::default();
        let outcome = turn_session
            .turn(TurnRequest::agentic("first"), &mut recorder)
            .await;
        (outcome, recorder.frames())
    });
    wait_for_file(&dir.join("fixture-prompt-received")).await;
    session
        .steer("redirect".to_owned())
        .await
        .expect("steer delivered");
    let (outcome, frames) = turn.await.expect("join turn");
    assert_eq!(
        outcome.expect("steered turn completes").stop,
        StopReason::EndTurn
    );
    assert!(frames.contains(&TurnFrame::Text {
        delta: "steered".to_owned()
    }));
    let steers = fs::read_to_string(dir.join("fixture-steers.log")).expect("steers log");
    let record: Value =
        serde_json::from_str(steers.lines().next().expect("steer line")).expect("steer json");
    assert_eq!(record["message"], "redirect");
    assert_clean_proof(&session.close().await.expect("close"));
}

#[tokio::test]
async fn reasoning_effort_accepts_off_none_low_at_open_and_set_model() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let driver = PiRpcDriver::new();
    for effort in ["off", "none", "low"] {
        let dir = fixture.run_dir(&format!("effort-{effort}"));
        let session = driver
            .open(
                &runtime,
                &registry,
                SessionOptions::new(dir.clone())
                    .with_permission_mode(PermissionMode::DenyAll)
                    .with_model(Some(
                        ModelSelection::new("fixture-model")
                            .with_provider(Some("fixture".to_owned()))
                            .with_reasoning_effort(Some(effort.to_owned())),
                    )),
            )
            .await
            .unwrap_or_else(|error| panic!("open with effort {effort}: {error:?}"));
        let commands = fs::read_to_string(dir.join("fixture-commands.log")).expect("commands log");
        assert!(
            commands.contains("\"type\":\"set_thinking_level\""),
            "missing thinking level at open: {commands}"
        );
        assert!(
            commands.contains(&format!("\"level\":\"{effort}\"")),
            "missing effort {effort} at open: {commands}"
        );
        session
            .set_model(
                ModelSelection::new("other-model")
                    .with_provider(Some("other".to_owned()))
                    .with_reasoning_effort(Some(effort.to_owned())),
            )
            .await
            .unwrap_or_else(|error| panic!("set_model effort {effort}: {error:?}"));
        let commands = fs::read_to_string(dir.join("fixture-commands.log")).expect("commands log");
        let last_level = commands
            .lines()
            .rfind(|line| line.contains("\"set_thinking_level\""))
            .expect("set_thinking_level command");
        assert!(
            last_level.contains(&format!("\"level\":\"{effort}\"")),
            "missing effort {effort} after set_model: {last_level}"
        );
        session.close().await.expect("close effort session");
    }
}

#[tokio::test]
async fn dropped_turn_after_prompt_dispatch_closes_handle_and_reclaims_tree() {
    let fixture = Fixture::new();
    let registry = RuntimeRegistry::new();
    let runtime = fixture.discover(&registry).await;
    let (session, dir) = fixture.open(&registry, &runtime, "hang-turn").await;
    let mut recorder = Recorder::default();
    let prompt_log = dir.join("fixture-prompts.log");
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
            () = wait_for_file(&prompt_log) => {}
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
