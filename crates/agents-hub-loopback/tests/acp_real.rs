//! Real installed ACP peer loopback turn, cancellation, and reclaim coverage.
//!
//! Each peer runs inside a sanitized self-launched child with a private HOME
//! and a loopback-only macOS network sandbox. Unsupported peers are reported,
//! never counted as passing turns.

#![cfg(all(feature = "real-binaries", unix))]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agents_hub_acp::AcpDriver;
use agents_hub_core::supervise::{
    AbortObservation, Cleanup, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest,
    Supervisor, TreeExit,
};
use agents_hub_core::{
    DenyAll, FrameSink, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions,
    StopReason, Transport, TurnFrame, TurnRequest, VerifiedRuntime,
};
use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestScope,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::process::Command;
use tokio::time::{Instant, timeout};

const OPEN_BUDGET: Duration = Duration::from_secs(45);
const TURN_BUDGET: Duration = Duration::from_secs(45);
const PEER_MARKER: &str = "AGENTS_HUB_LOOPBACK_ACP_PEER";
const PEERS: &[(&str, &str)] = &[
    ("opencode", "pass"),
    ("agy", "supported"),
    ("kimi", "supported"),
];
const RECLAIM_BUDGET: ReclaimBudget = ReclaimBudget {
    term_grace: Duration::from_millis(500),
    kill_grace: Duration::from_millis(500),
    poll: Duration::from_millis(10),
};
const SANDBOX_PROFILE: &str = "(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip \"localhost:*\"))";

struct PrivateHome {
    root: PathBuf,
    _holder: Option<TempDir>,
    vars: Vec<(String, OsString)>,
}

impl PrivateHome {
    fn new(label: &str) -> io::Result<Self> {
        let holder = TempDir::new()?;
        let root = holder.path().to_path_buf();
        let mut vars = Vec::new();
        for (key, name) in [
            ("HOME", "home"),
            ("CODEX_HOME", "codex"),
            ("DSH_HOME", "dsh"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("TMPDIR", "tmp"),
        ] {
            let path = root.join(label).join(name);
            fs::create_dir_all(&path)?;
            set_mode(&path, true)?;
            vars.push((key.to_owned(), path.into_os_string()));
        }
        for (key, value) in [
            ("USER", "loopback"),
            ("LANG", "C"),
            ("LC_ALL", "C"),
            ("LC_CTYPE", "C"),
            ("TERM", "dumb"),
            ("SHELL", "/bin/sh"),
        ] {
            vars.push((key.to_owned(), OsString::from(value)));
        }
        vars.push(("PATH".to_owned(), safe_path()));
        Ok(Self {
            root,
            _holder: Some(holder),
            vars,
        })
    }

    fn from_environment() -> Self {
        let mut vars = Vec::new();
        for (key, _) in [
            ("HOME", "home"),
            ("CODEX_HOME", "codex"),
            ("DSH_HOME", "dsh"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("TMPDIR", "tmp"),
            ("USER", "user"),
            ("LANG", "lang"),
            ("LC_ALL", "lc-all"),
            ("LC_CTYPE", "lc-ctype"),
            ("TERM", "term"),
            ("SHELL", "shell"),
            ("PATH", "path"),
        ] {
            if let Some(value) = std::env::var_os(key) {
                vars.push((key.to_owned(), value));
            }
        }
        let home = PathBuf::from(
            vars.iter()
                .find(|(key, _)| key == "HOME")
                .expect("HOME")
                .1
                .clone(),
        );
        let root = home.parent().expect("launcher home parent").to_path_buf();
        Self {
            root,
            _holder: None,
            vars,
        }
    }

    fn path(&self, key: &str) -> PathBuf {
        PathBuf::from(
            self.vars
                .iter()
                .find(|(name, _)| name == key)
                .expect(key)
                .1
                .clone(),
        )
    }

    fn configure(&self, peer: &str, base_url: &str) -> io::Result<()> {
        if peer == "opencode" {
            write_private(
                &self.path("XDG_CONFIG_HOME").join("opencode/opencode.json"),
                &json!({
                    "$schema": "https://opencode.ai/config.json",
                    "provider": {"loopback": {
                        "npm": "@ai-sdk/openai-compatible",
                        "name": "Loopback",
                        "options": {"baseURL": base_url, "apiKey": "loopback-placeholder"},
                        "models": {"loopback-model": {"name": "Loopback Model"}}
                    }},
                    "model": "loopback/loopback-model"
                })
                .to_string(),
            )?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<TurnFrame>>);

impl FrameSink for Recorder {
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder").push(frame);
        Ok(())
    }
}

fn find_program(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn safe_path() -> OsString {
    let mut paths = Vec::new();
    for name in ["node", "opencode", "agy", "kimi"] {
        if let Some(parent) =
            find_program(name).and_then(|path| path.parent().map(Path::to_path_buf))
        {
            if !paths.contains(&parent) {
                paths.push(parent);
            }
        }
    }
    for fixed in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let path = PathBuf::from(fixed);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    std::env::join_paths(paths).expect("safe PATH")
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn set_mode(path: &Path, directory: bool) -> io::Result<()> {
    fs::set_permissions(
        path,
        fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
    )
}

fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)?;
    set_mode(path, false)
}

fn assert_clean(proof: &ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
}

fn assert_private(home: &PrivateHome, peer: &str) {
    for key in [
        "HOME",
        "CODEX_HOME",
        "DSH_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "TMPDIR",
    ] {
        let path = home.path(key);
        assert!(path.starts_with(&home.root), "{key} escaped private root");
        assert_eq!(
            fs::metadata(&path).expect(key).mode() & 0o777,
            0o700,
            "{key} mode"
        );
    }
    if peer == "opencode" {
        let config =
            fs::read_to_string(home.path("XDG_CONFIG_HOME").join("opencode/opencode.json"))
                .expect("opencode config");
        let parsed: Value = serde_json::from_str(&config).expect("valid opencode json");
        let base = parsed["provider"]["loopback"]["options"]["baseURL"]
            .as_str()
            .expect("loopback URL");
        assert!(
            base.starts_with("http://127.0.0.1:"),
            "non-loopback opencode URL"
        );
        assert_eq!(
            parsed["provider"]["loopback"]["options"]["apiKey"],
            "loopback-placeholder"
        );
    }
}

fn allowed_environment_keys() -> &'static [&'static str] {
    &[
        "PATH",
        "HOME",
        "USER",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TERM",
        "TMPDIR",
        "SHELL",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "CODEX_HOME",
        "DSH_HOME",
        PEER_MARKER,
    ]
}

fn assert_child_environment() {
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        // macOS injects platform-owned CF text encoding variables even after env_clear.
        if key.starts_with("__CF_") {
            continue;
        }
        assert!(
            allowed_environment_keys().contains(&key.as_ref()),
            "inherited environment variable {key}"
        );
    }
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let config = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").expect("XDG_CONFIG_HOME"));
    assert_eq!(
        home.parent(),
        config.parent(),
        "private HOME and XDG_CONFIG_HOME not siblings"
    );
}

fn manifest_args(peer: &str) -> Result<Vec<String>, String> {
    let manifest: Value =
        serde_json::from_str(include_str!("../../agents-hub-core/harnesses.json"))
            .map_err(|_| "invalid audited manifest".to_owned())?;
    let entry = manifest["entries"]
        .as_array()
        .and_then(|entries| entries.iter().find(|entry| entry["id"] == peer))
        .ok_or_else(|| format!("manifest entry missing for {peer}"))?;
    entry["transport"]["acp"]["args"]
        .as_array()
        .ok_or_else(|| format!("manifest ACP args missing for {peer}"))?
        .iter()
        .map(|arg| {
            arg.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "non-string manifest arg".to_owned())
        })
        .collect()
}

fn runtime(program: &Path, args: &[String]) -> Result<(RuntimeRegistry, RuntimeHandle), String> {
    let transport = Transport::Acp {
        args: args.to_vec(),
    };
    let verified =
        VerifiedRuntime::verify("loopback-acp".to_owned(), transport, program, args.to_vec())
            .map_err(|error| format!("runtime verify failed: {:?}", error.code))?;
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(verified);
    Ok((registry, handle))
}

async fn open_session(
    home: &PrivateHome,
    peer: &str,
    base_url: &str,
) -> Result<Box<dyn Session>, String> {
    let program = find_program(peer).ok_or_else(|| "SKIPPED_NO_RUNTIME".to_owned())?;
    let args = manifest_args(peer)?;
    home.configure(peer, base_url)
        .map_err(|_| "private peer config failed".to_owned())?;
    assert_private(home, peer);
    let wrapper = home.root.join("bin").join(format!("{peer}-loopback"));
    write_private(
        &wrapper,
        &format!(
            "#!/bin/sh\nexec /usr/bin/sandbox-exec -p {} {} \"$@\"\n",
            shell_quote(SANDBOX_PROFILE),
            shell_quote(&program.to_string_lossy())
        ),
    )
    .map_err(|_| "private ACP wrapper failed".to_owned())?;
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))
        .map_err(|_| "private ACP wrapper mode failed".to_owned())?;
    let (registry, handle) = runtime(&wrapper, &args)?;
    let driver = AcpDriver::new();
    timeout(
        OPEN_BUDGET,
        driver.open_session(
            &handle,
            &registry,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd: home.root.clone(),
            },
        ),
    )
    .await
    .map_err(|_| "ACP open budget elapsed".to_owned())?
    .map(|session| Box::new(session) as Box<dyn Session>)
    .map_err(|error| format!("ACP open refused: {:?}", error.code))
}

fn emit(payload: Value) {
    println!("LOOPBACK_ACP_RESULT {payload}");
}

async fn run_peer_child(peer: &str) {
    assert_child_environment();
    let program = match find_program(peer) {
        Some(program) => program,
        None => {
            emit(json!({"peer": peer, "status": "SKIPPED_NO_RUNTIME", "requests": 0}));
            return;
        }
    };
    let output = Command::new(&program)
        .arg("--version")
        .env_clear()
        .envs(PrivateHome::new("version").expect("version home").vars)
        .stdin(Stdio::null())
        .output()
        .await;
    let version = output
        .ok()
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or("unknown")
                .trim()
                .to_owned()
        })
        .unwrap_or_else(|| "unknown".to_owned());

    let server = LoopbackServer::bind().await.expect("bind ACP loopback");
    let home = PrivateHome::from_environment();
    let session = match open_session(&home, peer, &server.base_url()).await {
        Ok(session) => session,
        Err(error) => {
            emit(json!({
                "peer": peer, "version": version, "status": "UNSUPPORTED_RUNTIME",
                "reason": error, "requests": server.requests().get().len(), "turn": "not_run",
                "cancel": "not_run", "reclaim": "not_claimed"
            }));
            server.shutdown().await;
            return;
        }
    };
    let recorder = Recorder::default();
    let outcome = match timeout(
        TURN_BUDGET,
        session.turn(
            TurnRequest::Agentic {
                prompt: "Reply with the word loopback".into(),
            },
            &recorder,
        ),
    )
    .await
    {
        Ok(Ok(outcome)) if outcome.stop == StopReason::EndTurn => outcome,
        other => {
            let detail = match other {
                Ok(Ok(outcome)) => format!("unexpected stop {:?}", outcome.stop),
                Ok(Err(error)) => format!("turn refused: {:?}", error.code),
                Err(_) => "turn budget elapsed".to_owned(),
            };
            let proof = session.close().await.ok();
            let requests = server.requests().get().len();
            server.shutdown().await;
            if requests == 0 || detail.contains("turn budget") {
                emit(json!({
                    "peer": peer, "version": version, "status": "UNSUPPORTED_RUNTIME",
                    "reason": detail, "requests": requests, "turn": "not_run",
                    "cancel": "not_run", "reclaim": if proof.is_some_and(|proof| matches!(proof.cleanup, Cleanup::Done { .. })) { "clean" } else { "failed" }
                }));
                return;
            }
            panic!("ACP peer {peer} failed after loopback requests: {detail}");
        }
    };
    let _ = outcome;
    assert!(
        recorder
            .0
            .lock()
            .expect("recorder")
            .iter()
            .any(|frame| matches!(frame, TurnFrame::Text { delta } if delta.contains("loopback"))),
        "ACP peer {peer} produced no loopback text frame"
    );
    let proof = session.close().await.expect("clean ACP close after turn");
    assert_clean(&proof);
    server.shutdown().await;

    let server = LoopbackServer::bind()
        .await
        .expect("bind ACP cancel loopback");
    let before = server.requests().get().len();
    server.fault().push(FaultRule {
        scope: RequestScope::new(Protocol::OpenAi, Operation::ChatCompletions),
        action: FaultAction::NeverRespond,
    });
    let cancel_home = PrivateHome::from_environment();
    let session: Arc<dyn Session> = Arc::from(
        open_session(&cancel_home, peer, &server.base_url())
            .await
            .expect("ACP reopen for cancel"),
    );
    let recorder = Arc::new(Recorder::default());
    let sink: Arc<dyn FrameSink> = recorder.clone();
    let turn = {
        let session = session.clone();
        tokio::spawn(async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel-loopback".into(),
                    },
                    sink.as_ref(),
                )
                .await
        })
    };
    server.wait_for_requests(before + 1).await;
    let started = Instant::now();
    timeout(Duration::from_secs(10), session.cancel())
        .await
        .expect("cancel budget")
        .expect("real ACP cancel");
    let cancel_ms = started.elapsed().as_millis();
    let outcome = timeout(TURN_BUDGET, turn)
        .await
        .expect("turn join")
        .expect("turn task")
        .expect("cancelled ACP turn");
    assert_eq!(
        outcome.stop,
        StopReason::Cancelled,
        "ACP peer {peer} cancellation"
    );
    let proof = session.close().await.expect("clean ACP close after cancel");
    assert_clean(&proof);
    server.shutdown().await;
    emit(json!({
        "peer": peer, "version": version, "status": "pass",
        "turn": "pass", "cancel": "pass", "reclaim": "clean", "cancel_ms": cancel_ms
    }));
}

fn sanitized_launcher(home: &PrivateHome, peer: &str) -> Command {
    let program = std::env::current_exe().expect("test executable");
    let mut command = Command::new(&program);
    command.args([
        "--exact",
        "real_installed_acp_peers_loopback_turns_cancels_and_reclaim",
        "--nocapture",
    ]);
    command.env_clear();
    for (key, value) in &home.vars {
        command.env(key, value);
    }
    command.env(PEER_MARKER, peer);
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command
}

async fn run_peer_parent(peer: &str, expectation: &str) {
    if find_program(peer).is_none() {
        eprintln!("ACP_LOOPBACK peer={peer} status=SKIPPED_NO_RUNTIME reason=binary-absent");
        return;
    }
    let home = PrivateHome::new(&format!("acp-launch-{peer}")).expect("launcher private home");
    let spawned = Supervisor::new()
        .spawn_command(sanitized_launcher(&home, peer))
        .await
        .expect("spawn sanitized ACP child");
    let (child, tree) = spawned.hand_over();
    let output = timeout(Duration::from_secs(120), child.wait_with_output())
        .await
        .expect("ACP child budget")
        .expect("wait ACP child");
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: RECLAIM_BUDGET,
        })
        .await;
    assert_clean(&proof);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "ACP child {peer} failed: status={:?} stderr={}",
        output.status,
        stderr.chars().take(500).collect::<String>()
    );
    let marker = stdout
        .lines()
        .find_map(|line| line.strip_prefix("LOOPBACK_ACP_RESULT "))
        .unwrap_or_else(|| panic!("missing ACP result marker for {peer}: {stdout}"));
    let result: Value = serde_json::from_str(marker).expect("ACP result JSON");
    assert_eq!(result["peer"], peer);
    let status = result["status"].as_str().expect("status");
    if expectation == "pass" {
        assert_eq!(
            status, "pass",
            "installed ACP peer {peer} did not complete loopback turn: {result}"
        );
        assert_eq!(result["turn"], "pass");
        assert_eq!(result["cancel"], "pass");
        assert_eq!(result["reclaim"], "clean");
    } else {
        assert!(
            matches!(
                status,
                "pass" | "UNSUPPORTED_RUNTIME" | "SKIPPED_NO_RUNTIME"
            ),
            "unexpected ACP status {status}"
        );
        if status == "pass" {
            assert_eq!(result["reclaim"], "clean");
        }
    }
    println!("ACP_LOOPBACK peer={peer} {result}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_installed_acp_peers_loopback_turns_cancels_and_reclaim() {
    if let Some(peer) = std::env::var_os(PEER_MARKER) {
        run_peer_child(peer.to_str().expect("peer UTF-8")).await;
        return;
    }
    if !cfg!(target_os = "macos") {
        eprintln!(
            "UNVERIFIED_ISOLATION: ACP loopback turns require macOS sandbox-exec network confinement"
        );
        return;
    }
    for (peer, expectation) in PEERS {
        run_peer_parent(peer, expectation).await;
    }
}
