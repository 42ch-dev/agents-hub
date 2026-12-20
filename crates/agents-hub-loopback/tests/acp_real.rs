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

use agents_hub::AcpDriver;
use agents_hub::supervise::{
    AbortObservation, Cleanup, ReclaimBudget, ReclaimProof, ReclaimReason, ReclaimRequest,
    SpawnSpec, StdioMode, Supervisor, TreeExit, TreeStdio,
};
use agents_hub::{
    CapabilitySupport, Driver, FrameSink, PermissionMode, ProfileBinding, PureReasoningSupport,
    Refusal, Refused, RuntimeHandle, RuntimeRegistry, Session, SessionOptions, SessionProfile,
    StopReason, Transport, TurnFrame, TurnOutcome, TurnRequest, VerifiedRuntime,
};
use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestScope,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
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
const ADVERTISE_PEERS: [&str; 2] = ["opencode", "kimi"];
const ADVERTISE_TEST: &str = "real_installed_acp_peers_advertise_resume_and_mcp";
const LOOPBACK_TEST: &str = "real_installed_acp_peers_loopback_turns_cancels_and_reclaim";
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
            && !paths.contains(&parent)
        {
            paths.push(parent);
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
    let manifest: Value = serde_json::from_str(include_str!("../../agents-hub/harnesses.json"))
        .map_err(|_| "invalid audited manifest".to_owned())?;
    let entry = manifest["entries"]
        .as_array()
        .and_then(|entries| entries.iter().find(|entry| entry["id"] == peer))
        .ok_or_else(|| format!("manifest entry missing for {peer}"))?;
    entry["bindings"]
        .as_array()
        .and_then(|bindings| {
            bindings
                .iter()
                .find_map(|binding| binding["transport"]["acp"]["args"].as_array())
        })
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
    let verified = VerifiedRuntime::verify(
        "loopback-acp".to_owned(),
        vec![ProfileBinding {
            id: "agentic".to_owned(),
            profiles: vec![SessionProfile::Agentic],
            transport: Transport::Acp {
                args: args.to_vec(),
            },
        }],
        None,
        program,
    )
    .map_err(|error| format!("runtime verify failed: {:?}", error.code))?;
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(verified);
    Ok((registry, handle))
}

#[derive(Debug)]
enum AcpOpenError {
    Timeout,
    Refused { code: Refusal, message: String },
    Setup(String),
}

impl AcpOpenError {
    fn describe(&self) -> String {
        match self {
            Self::Timeout => "Timeout".to_owned(),
            Self::Refused { code, message } => format!("Refused({code:?}: {message})"),
            Self::Setup(detail) => format!("Setup({detail})"),
        }
    }
}

async fn open_session(
    home: &PrivateHome,
    peer: &str,
    base_url: &str,
) -> Result<Box<dyn Session>, AcpOpenError> {
    use AcpOpenError::{Refused as OpenRefused, Setup, Timeout as OpenTimeout};
    let program = find_program(peer).ok_or_else(|| Setup("SKIPPED_NO_RUNTIME".to_owned()))?;
    let args = manifest_args(peer).map_err(Setup)?;
    home.configure(peer, base_url)
        .map_err(|_| Setup("private peer config failed".to_owned()))?;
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
    .map_err(|_| Setup("private ACP wrapper failed".to_owned()))?;
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))
        .map_err(|_| Setup("private ACP wrapper mode failed".to_owned()))?;
    let (registry, handle) = runtime(&wrapper, &args).map_err(Setup)?;
    let driver = AcpDriver::new();
    timeout(
        OPEN_BUDGET,
        driver.open_session(
            &handle,
            &registry,
            SessionOptions {
                permission_mode: PermissionMode::DenyAll,
                ..SessionOptions::new(home.root.clone())
            },
        ),
    )
    .await
    .map_err(|_| OpenTimeout)?
    .map(|session| Box::new(session) as Box<dyn Session>)
    .map_err(|error| OpenRefused {
        code: error.code,
        message: error.message,
    })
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
            let requests = server.requests().get().len();
            server.shutdown().await;
            match error {
                AcpOpenError::Refused {
                    code: Refusal::ProtocolError,
                    message,
                } if requests == 0 => {
                    // ACP open_session returns typed ProtocolError only when its
                    // reclaim proof was clean (unclean cleanup is
                    // Refusal::ReclaimUnverified and falls through to failure);
                    // zero loopback traffic is the positive prerequisite path.
                    let reason = format!("ACP open refused: ProtocolError: {message}");
                    emit(json!({
                        "peer": peer, "version": version, "status": "UNSUPPORTED_RUNTIME",
                        "reason": reason, "requests": requests, "turn": "not_run",
                        "cancel": "not_run", "reclaim": "clean"
                    }));
                    return;
                }
                other => {
                    panic!(
                        "ACP peer {peer} open failed after {requests} loopback requests: {}",
                        other.describe()
                    );
                }
            }
        }
    };
    let recorder = Recorder::default();
    let outcome = timeout(
        TURN_BUDGET,
        session.turn(
            TurnRequest::Agentic {
                prompt: "Reply with the word loopback".into(),
            },
            &recorder,
        ),
    )
    .await;
    let detail = match &outcome {
        Ok(Ok(outcome)) if outcome.stop == StopReason::EndTurn => None,
        Ok(Ok(outcome)) => Some(format!("unexpected stop {:?}", outcome.stop)),
        Ok(Err(error)) => Some(format!("turn refused: {:?}", error.code)),
        Err(_) => Some("turn budget elapsed".to_owned()),
    };
    let close_result = session.close().await;
    let requests = server.requests().get().len();
    if let Some(detail) = detail {
        let proof = match close_result {
            Ok(proof) => {
                assert_clean(&proof);
                proof
            }
            Err(error) => {
                server.shutdown().await;
                panic!("ACP peer {peer} close failed after turn failure: {error:?}");
            }
        };
        server.shutdown().await;
        // Only AcpDriver::open_session refusals (positive pre-turn prerequisite
        // evidence) classify as UNSUPPORTED_RUNTIME; any opened session whose
        // turn stops unexpectedly, refuses, or times out fails after its clean
        // close/reclaim proof is verified above.
        panic!(
            "ACP peer {peer} failed after {requests} loopback requests: {detail}; proof={proof:?}"
        );
    }
    let proof = match close_result {
        Ok(proof) => {
            assert_clean(&proof);
            proof
        }
        Err(error) => {
            server.shutdown().await;
            panic!("clean ACP close after turn failed: {error:?}");
        }
    };
    let has_text = recorder
        .0
        .lock()
        .expect("recorder")
        .iter()
        .any(|frame| matches!(frame, TurnFrame::Text { delta } if delta.contains("loopback")));
    if !has_text {
        server.shutdown().await;
        panic!("ACP peer {peer} produced no loopback text frame; proof={proof:?}");
    }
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
    let session: Arc<dyn Session> = match open_session(&cancel_home, peer, &server.base_url()).await
    {
        Ok(session) => Arc::from(session),
        Err(error) => {
            server.shutdown().await;
            panic!("ACP reopen for cancel failed: {}", error.describe());
        }
    };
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
    let cancel_work: Result<(u128, TurnOutcome), String> = async {
        timeout(
            Duration::from_secs(15),
            server.wait_for_requests(before + 1),
        )
        .await
        .map_err(|_| "loopback request did not arrive before cancel".to_owned())?;
        let started = Instant::now();
        timeout(Duration::from_secs(10), session.cancel())
            .await
            .map_err(|_| "cancel budget elapsed".to_owned())?
            .map_err(|error| format!("cancel refused: {:?}", error.code))?;
        let cancel_ms = started.elapsed().as_millis();
        let outcome = timeout(TURN_BUDGET, turn)
            .await
            .map_err(|_| "turn join budget elapsed".to_owned())?
            .map_err(|_| "turn task failed".to_owned())?
            .map_err(|error| format!("cancelled turn refused: {:?}", error.code))?;
        Ok((cancel_ms, outcome))
    }
    .await;
    let close_result = session.close().await;
    match cancel_work {
        Ok((cancel_ms, outcome)) => {
            let proof = match close_result {
                Ok(proof) => {
                    assert_clean(&proof);
                    proof
                }
                Err(error) => {
                    server.shutdown().await;
                    panic!("clean ACP close after cancel failed: {error:?}");
                }
            };
            server.shutdown().await;
            assert_eq!(
                outcome.stop,
                StopReason::Cancelled,
                "ACP peer {peer} cancellation; proof={proof:?}"
            );
            emit(json!({
                "peer": peer, "version": version, "status": "pass",
                "turn": "pass", "cancel": "pass", "reclaim": "clean", "cancel_ms": cancel_ms
            }));
        }
        Err(detail) => {
            match close_result {
                Ok(proof) => assert_clean(&proof),
                Err(error) => {
                    server.shutdown().await;
                    panic!("ACP peer {peer} cancel cleanup failed: {error:?} after {detail}");
                }
            }
            server.shutdown().await;
            panic!("ACP peer {peer} cancel failed: {detail}");
        }
    }
}

fn sanitized_launcher(home: &PrivateHome, peer: &str, test_name: &str) -> Command {
    let program = std::env::current_exe().expect("test executable");
    let mut command = Command::new(&program);
    command.args(["--exact", test_name, "--nocapture"]);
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
        .spawn_command(sanitized_launcher(&home, peer, LOOPBACK_TEST))
        .await
        .expect("spawn sanitized ACP child");
    let (child, tree) = spawned.hand_over();
    let (output, proof) = supervise_wait(child, tree, Duration::from_secs(120)).await;
    assert_clean(&proof);
    assert!(
        !output.timed_out,
        "ACP child {peer} timed out after clean reclaim: {proof:?}"
    );
    assert!(
        output.wait_error.is_none(),
        "ACP child {peer} wait error after clean reclaim: {:?} {proof:?}",
        output.wait_error
    );
    let status = output.status.expect("ACP child exit status");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        status.success(),
        "ACP child {peer} failed: status={status:?} stderr={}",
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
            assert_eq!(result["turn"], "pass");
            assert_eq!(result["cancel"], "pass");
            assert_eq!(result["reclaim"], "clean");
        } else if status == "UNSUPPORTED_RUNTIME" {
            assert_eq!(
                result["requests"], 0,
                "unsupported ACP peer {peer} had provider traffic: {result}"
            );
            assert_eq!(result["turn"], "not_run");
            assert_eq!(result["cancel"], "not_run");
            assert_eq!(
                result["reclaim"], "clean",
                "unsupported ACP peer {peer} cleanup not proven: {result}"
            );
        } else {
            assert_eq!(result["requests"], 0);
        }
    }
    println!("ACP_LOOPBACK peer={peer} {result}");
}

fn expected_sse(peer: &str) -> bool {
    match peer {
        "opencode" => false,
        "kimi" => true,
        other => panic!("unexpected advertise peer {other}"),
    }
}

fn sandbox_wrapper(home: &PrivateHome, label: &str, program: &Path) -> Result<PathBuf, String> {
    let wrapper = home.root.join("bin").join(label);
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
    Ok(wrapper)
}

async fn initialize_advertisement(
    home: &PrivateHome,
    peer: &str,
    program: &Path,
    args: &[String],
) -> Result<Value, String> {
    let wrapper = sandbox_wrapper(home, &format!("{peer}-initialize"), program)?;
    let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let spawned = Supervisor::new()
        .spawn(SpawnSpec {
            program: &wrapper,
            args: &os_args,
            cwd: &home.root,
            env: &home.vars,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        })
        .await
        .map_err(|error| format!("spawn failed: {:?}", error.code))?;
    let (tree, stdio) = spawned.into_parts();
    let initialize = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1,\"clientCapabilities\":{}}}\n";
    let response: Result<Value, String> = async {
        let TreeStdio { mut stdin, stdout } = stdio;
        stdin
            .write_all(initialize.as_bytes())
            .await
            .map_err(|_| "write initialize failed".to_owned())?;
        stdin
            .flush()
            .await
            .map_err(|_| "flush initialize failed".to_owned())?;
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let read = timeout(Duration::from_secs(20), reader.read_line(&mut line))
            .await
            .map_err(|_| "initialize response timed out".to_owned())?
            .map_err(|_| "initialize read failed".to_owned())?;
        drop(stdin);
        if read == 0 {
            return Err("initialize response closed stdout".to_owned());
        }
        serde_json::from_str(line.trim()).map_err(|_| {
            format!(
                "initialize response not JSON: {}",
                line.trim().chars().take(160).collect::<String>()
            )
        })
    }
    .await;
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: RECLAIM_BUDGET,
        })
        .await;
    assert_clean(&proof);
    let response = response?;
    response
        .get("result")
        .and_then(|result| result.get("agentCapabilities"))
        .cloned()
        .ok_or_else(|| {
            format!(
                "initialize response lacks agentCapabilities: {}",
                response.to_string().chars().take(240).collect::<String>()
            )
        })
}

async fn run_advertise_child(peer: &str) {
    assert_child_environment();
    let expected_sse = expected_sse(peer);
    let Some(program) = find_program(peer) else {
        emit(json!({"peer": peer, "mode": "advertise", "status": "SKIPPED_NO_RUNTIME"}));
        return;
    };
    let args = manifest_args(peer).unwrap_or_else(|detail| panic!("{detail}"));
    let home = PrivateHome::from_environment();
    let capabilities = initialize_advertisement(&home, peer, &program, &args)
        .await
        .unwrap_or_else(|detail| panic!("ACP advertise initialize failed for {peer}: {detail}"));
    let load_session = capabilities["loadSession"].as_bool().unwrap_or(false);
    let http = capabilities["mcpCapabilities"]["http"]
        .as_bool()
        .unwrap_or(false);
    let sse = capabilities["mcpCapabilities"]["sse"]
        .as_bool()
        .unwrap_or(false);
    assert!(
        load_session,
        "ACP peer {peer} must advertise loadSession: {capabilities}"
    );
    assert!(
        http,
        "ACP peer {peer} must advertise mcpCapabilities.http: {capabilities}"
    );
    assert_eq!(
        sse, expected_sse,
        "ACP peer {peer} mcpCapabilities.sse: {capabilities}"
    );

    let wrapper =
        sandbox_wrapper(&home, &format!("{peer}-probe"), &program).expect("private probe wrapper");
    let (registry, handle) = runtime(&wrapper, &args).unwrap_or_else(|detail| panic!("{detail}"));
    let report = timeout(
        OPEN_BUDGET,
        AcpDriver::new().probe(&handle, &registry, SessionProfile::Agentic),
    )
        .await
        .unwrap_or_else(|_| panic!("ACP advertise probe timed out for {peer}"))
        .unwrap_or_else(|error| {
            panic!(
                "ACP advertise probe refused for {peer}: {:?} {}",
                error.code, error.message
            )
        });
    assert_eq!(
        report.support.resume,
        CapabilitySupport::Supported,
        "{peer}"
    );
    assert_eq!(
        report.support.mcp_injection,
        CapabilitySupport::Supported,
        "{peer}"
    );
    assert_eq!(
        report.support.streaming,
        CapabilitySupport::Supported,
        "{peer}"
    );
    assert_eq!(
        report.support.cancel,
        CapabilitySupport::Supported,
        "{peer}"
    );
    assert_eq!(
        report.support.permission_policy,
        CapabilitySupport::Supported,
        "{peer}"
    );
    assert_eq!(
        report.pure_reasoning_support,
        PureReasoningSupport::all(CapabilitySupport::ProtocolUnsupported),
        "{peer}"
    );
    assert_eq!(
        report.negotiated,
        report.support.to_capabilities(),
        "{peer}"
    );
    emit(json!({
        "peer": peer,
        "mode": "advertise",
        "status": "pass",
        "loadSession": load_session,
        "http": http,
        "sse": sse,
        "resume": report.support.resume.as_str(),
        "mcp_injection": report.support.mcp_injection.as_str(),
        "negotiated_resume": report.negotiated.resume,
        "negotiated_mcp_injection": report.negotiated.mcp_injection,
    }));
}

async fn run_advertise_parent(peer: &str) {
    let expected_sse = expected_sse(peer);
    if find_program(peer).is_none() {
        eprintln!(
            "ACP_LOOPBACK_ADVERTISE peer={peer} status=SKIPPED_NO_RUNTIME reason=binary-absent"
        );
        return;
    }
    let home = PrivateHome::new(&format!("acp-advertise-{peer}")).expect("advertise private home");
    let spawned = Supervisor::new()
        .spawn_command(sanitized_launcher(&home, peer, ADVERTISE_TEST))
        .await
        .expect("spawn sanitized ACP advertise child");
    let (child, tree) = spawned.hand_over();
    let (output, proof) = supervise_wait(child, tree, Duration::from_secs(120)).await;
    assert_clean(&proof);
    assert!(
        !output.timed_out,
        "ACP advertise child {peer} timed out after clean reclaim: {proof:?}"
    );
    assert!(
        output.wait_error.is_none(),
        "ACP advertise child {peer} wait error: {:?} {proof:?}",
        output.wait_error
    );
    let status = output.status.expect("ACP advertise child exit status");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        status.success(),
        "ACP advertise child {peer} failed: status={status:?} stderr={}",
        stderr.chars().take(500).collect::<String>()
    );
    let marker = stdout
        .lines()
        .find_map(|line| line.strip_prefix("LOOPBACK_ACP_RESULT "))
        .unwrap_or_else(|| panic!("missing ACP advertise result marker for {peer}: {stdout}"));
    let result: Value = serde_json::from_str(marker).expect("ACP advertise result JSON");
    assert_eq!(result["peer"], peer);
    assert_eq!(result["mode"], "advertise");
    assert_eq!(
        result["status"], "pass",
        "installed ACP peer {peer} advertisement check failed: {result}"
    );
    assert_eq!(result["loadSession"], true, "{result}");
    assert_eq!(result["http"], true, "{result}");
    assert_eq!(result["sse"], expected_sse, "{result}");
    assert_eq!(result["resume"], "supported", "{result}");
    assert_eq!(result["mcp_injection"], "supported", "{result}");
    assert_eq!(result["negotiated_resume"], true, "{result}");
    assert_eq!(result["negotiated_mcp_injection"], true, "{result}");
    println!("ACP_LOOPBACK_ADVERTISE peer={peer} {result}");
}

struct SupervisedOutput {
    status: Option<std::process::ExitStatus>,
    timed_out: bool,
    wait_error: Option<String>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn supervise_wait(
    mut child: tokio::process::Child,
    tree: agents_hub::supervise::TreeGuard,
    budget: Duration,
) -> (SupervisedOutput, ReclaimProof) {
    use tokio::io::{AsyncRead, AsyncReadExt};
    async fn drain<R: AsyncRead + Unpin>(mut reader: Option<R>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        let Some(reader) = reader.as_mut() else {
            return bytes;
        };
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => bytes.extend_from_slice(&buffer[..read]),
            }
        }
        bytes
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let mut stdout_task = tokio::spawn(drain(stdout_pipe));
    let mut stderr_task = tokio::spawn(drain(stderr_pipe));
    let wait_outcome = timeout(budget, child.wait()).await;
    let timed_out = wait_outcome.is_err();
    let (status, wait_error) = match wait_outcome {
        Ok(Ok(status)) => (Some(status), None),
        Ok(Err(error)) => (None, Some(error.to_string())),
        Err(_) => (None, None),
    };
    let abnormal = timed_out || wait_error.is_some();
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: if abnormal {
                ReclaimReason::Timeout
            } else {
                ReclaimReason::Shutdown
            },
            abort: if abnormal {
                AbortObservation::Requested
            } else {
                AbortObservation::NotRequested
            },
            budget: RECLAIM_BUDGET,
        })
        .await;
    if abnormal {
        let _ = child.start_kill();
        let _ = timeout(Duration::from_secs(5), child.wait()).await;
    }
    let stdout = match timeout(Duration::from_secs(5), &mut stdout_task).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            stdout_task.abort();
            Vec::new()
        }
    };
    let stderr = match timeout(Duration::from_secs(5), &mut stderr_task).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            stderr_task.abort();
            Vec::new()
        }
    };
    (
        SupervisedOutput {
            status,
            timed_out,
            wait_error,
            stdout,
            stderr,
        },
        proof,
    )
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_installed_acp_peers_advertise_resume_and_mcp() {
    if let Some(peer) = std::env::var_os(PEER_MARKER) {
        run_advertise_child(peer.to_str().expect("peer UTF-8")).await;
        return;
    }
    if !cfg!(target_os = "macos") {
        eprintln!(
            "UNVERIFIED_ISOLATION: ACP initialize advertisement requires macOS sandbox-exec network confinement"
        );
        return;
    }
    for peer in ADVERTISE_PEERS {
        run_advertise_parent(peer).await;
    }
}
