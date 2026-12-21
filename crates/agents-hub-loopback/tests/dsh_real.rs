//! Real DSH loopback turn, cancellation, and reclaim coverage.

#![cfg(all(feature = "real-binaries", unix))]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use agents_hub_dev::supervise::{Cleanup, ReclaimClass, ReclaimReason, TreeExit};
use agents_hub_dev::{DshApi, DshLoopbackDriver, DshModelConfig};
use agents_hub::{
    Driver, FrameSink, PermissionMode, ProfileBinding, Refused, RuntimeHandle, RuntimeRegistry, Sdk,
    Session, SessionOptions, SessionProfile, StopReason, Transport, TurnFrame, TurnRequest,
    VerifiedRuntime,
};
use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestScope,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{Instant, timeout};

const REQUEST_BUDGET: Duration = Duration::from_secs(30);

struct PrivateHome(TempDir);

impl PrivateHome {
    fn new(label: &str) -> std::io::Result<Self> {
        let root = TempDir::new()?;
        let home = root.path().join(label);
        fs::create_dir_all(&home)?;
        Ok(Self(root))
    }
}

#[derive(Default, Clone)]
struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<TurnFrame>>>);

impl FrameSink for Recorder {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        self.0.lock().expect("recorder").push(frame);
        Ok(())
    }
}

fn program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn safe_path() -> OsString {
    let mut paths = Vec::new();
    for name in ["node", "dsh"] {
        if let Some(path) = program(name)
            && let Some(parent) = path.parent()
            && !paths.contains(&parent.to_path_buf())
        {
            paths.push(parent.to_path_buf());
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

fn private_home_env(home: &PrivateHome, label: &str) -> Vec<(String, OsString)> {
    let root = home.0.path().join(label);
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
        let path = root.join(name);
        fs::create_dir_all(&path).expect("private home directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .expect("private home mode");
        }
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
    vars
}

fn find_program(name: &str) -> Option<PathBuf> {
    for directory in std::env::split_paths(&std::env::var_os("PATH")?) {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

struct DshRuntime {
    registry: RuntimeRegistry,
    handle: RuntimeHandle,
    program: PathBuf,
    version: String,
}

impl DshRuntime {
    async fn discover() -> Option<Self> {
        let program = find_program("dsh")?;
        let home = PrivateHome::new("dsh-discovery").ok()?;
        let output = Command::new(&program)
            .arg("--version")
            .env_clear()
            .envs(private_home_env(&home, "version"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await;
        let version = match output {
            Ok(output) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                stdout
                    .lines()
                    .chain(stderr.lines())
                    .next()
                    .unwrap_or("unknown")
                    .trim()
                    .to_owned()
            }
            _ => return None,
        };
        let registry = RuntimeRegistry::new();
        let runtime = VerifiedRuntime::verify(
            "dsh".to_owned(),
            vec![ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: Transport::NativeSdk {
                    sdk: Sdk::Dsh,
                    args: Vec::new(),
                },
            }],
            None,
            &program,
        )
        .ok()?;
        let handle = registry.issue(runtime);
        Some(Self {
            registry,
            handle,
            program,
            version,
        })
    }
}

async fn confirms_missing_provider_adapter(runtime: &DshRuntime, attempt_dir: &Path) -> bool {
    let mut child = Command::new(&runtime.program)
        .args(["--profile", "sdk"])
        .env_clear()
        .env("HOME", attempt_dir)
        .env("DSH_HOME", attempt_dir)
        .env("PATH", safe_path())
        .env("TMPDIR", attempt_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("probe DSH provider adapter");
    let mut stdin = child.stdin.take().expect("probe stdin");
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"cwd": "/tmp", "provider": "loopback", "model": "loopback-model"}
    });
    if stdin
        .write_all(format!("{request}\n").as_bytes())
        .await
        .is_err()
    {
        return false;
    }
    drop(stdin);
    let Ok(Ok(output)) = timeout(Duration::from_secs(5), child.wait_with_output()).await else {
        return false;
    };
    let Ok(response) = serde_json::from_slice::<Value>(&output.stdout) else {
        return false;
    };
    response["error"]["code"] == -32603
        && response["error"]["message"] == "no adapter registered for provider \"loopback\""
}

struct SdkProcess {
    child: Child,
    stdin: ChildStdin,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
}

async fn spawn_sdk_profile(
    program: &Path,
    env: &[(String, OsString)],
    cwd: &Path,
) -> io::Result<SdkProcess> {
    let mut child = Command::new(program)
        .args(["--profile", "sdk"])
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key.as_str(), value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stdin = child.stdin.take().expect("sdk stdin");
    let stdout = child.stdout.take().expect("sdk stdout");
    Ok(SdkProcess {
        child,
        stdin,
        lines: BufReader::new(stdout).lines(),
    })
}

async fn write_frame(stdin: &mut ChildStdin, value: &Value) {
    stdin
        .write_all(format!("{value}\n").as_bytes())
        .await
        .expect("write frame");
    stdin.flush().await.expect("flush frame");
}

async fn read_frame(process: &mut SdkProcess) -> Value {
    let line = timeout(Duration::from_secs(15), process.lines.next_line())
        .await
        .expect("DSH frame budget")
        .expect("DSH stdout read")
        .expect("DSH stdout closed");
    serde_json::from_str(&line).expect("DSH JSON-RPC frame")
}

async fn await_response_id(process: &mut SdkProcess, id: u64) -> Value {
    loop {
        let frame = read_frame(process).await;
        if frame.get("id").and_then(Value::as_u64) == Some(id) {
            return frame;
        }
    }
}

async fn finish_sdk_process(process: SdkProcess) {
    let SdkProcess {
        mut child,
        stdin,
        lines: _,
    } = process;
    drop(stdin);
    let status = timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("DSH exit budget")
        .expect("DSH wait");
    assert!(status.success(), "DSH exited unsuccessfully: {status}");
}

fn attempt_directory(_dir: &Path) -> PathBuf {
    let prefix = format!("dsh-attempt-{}-", std::process::id());
    let attempts: Vec<PathBuf> = fs::read_dir(std::env::temp_dir())
        .expect("temp directory")
        .map(|entry| entry.expect("attempt entry").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .collect();
    assert_eq!(
        attempts.len(),
        1,
        "expected one private attempt directory, got {attempts:?}"
    );
    attempts.into_iter().next().expect("attempt directory")
}

fn assert_clean_proof(proof: &agents_hub_dev::supervise::ReclaimProof) {
    assert!(
        matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
        "tree not reclaimed: {proof:?}"
    );
    assert!(
        matches!(proof.cleanup, Cleanup::Done { .. }),
        "cleanup failed: {proof:?}"
    );
}

async fn runtime_open(
    runtime: &DshRuntime,
    server: &LoopbackServer,
    label: &str,
) -> io::Result<(Box<dyn Session>, PathBuf, PrivateHome)> {
    let home = PrivateHome::new(label)?;
    let dir = home.0.path().join("run");
    fs::create_dir_all(&dir)?;
    let driver = DshLoopbackDriver::with_model_config(DshModelConfig {
        provider: "loopback".to_owned(),
        model: "loopback-model".to_owned(),
        api: DshApi::OpenAiCompletions,
        base_url: server.base_url(),
    })
    .expect("validated loopback config");
    let session = driver
        .open(
            &runtime.handle,
            &runtime.registry,
            SessionOptions {
                permission_mode: PermissionMode::DenyAll,
                ..SessionOptions::new(dir.clone())
            },
        )
        .await
        .expect("real DSH open");
    Ok((session, dir, home))
}

async fn private_home_assertions(attempt: &Path) {
    let profile = attempt.join("profiles/sdk/cordis.patch.yml");
    let mut last_error = String::new();
    let read = timeout(Duration::from_secs(5), async {
        loop {
            match fs::read_to_string(&profile) {
                Ok(text) => {
                    let complete = serde_json::from_str::<Value>(&text).is_ok_and(|value| {
                        value[0]["config"]["providers"]
                            .as_object()
                            .is_some_and(|providers| providers.len() == 1)
                    });
                    if complete {
                        return Ok(text);
                    }
                    last_error = "profile is incomplete".to_owned();
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    last_error = format!("profile is missing: {error}");
                }
                Err(error) => return Err(format!("profile read failed: {error}")),
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let fail = |detail: String| -> ! {
        let entries = fs::read_dir(attempt)
            .map(|entries| {
                entries
                    .map(|entry| entry.map(|entry| entry.path()).unwrap_or_default())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|_| Vec::new());
        panic!(
            "read profile {}: {detail}; attempt={} entries={entries:?}",
            profile.display(),
            attempt.display()
        );
    };
    let text = match read {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => fail(error),
        Err(_) => fail(format!("profile timeout; last={last_error}")),
    };
    let value: Value = serde_json::from_str(&text).expect("profile");
    assert_eq!(
        value[0]["config"]["providers"]
            .as_object()
            .expect("providers")
            .len(),
        1
    );
    let text = text.to_ascii_lowercase();
    for forbidden in ["apikey", "credential", "fallback", "deepseek-official"] {
        assert!(!text.contains(forbidden), "profile contains {forbidden}");
    }
}

/// Raw SDK runtime falsifier: uses a shared persisted store directly, not the
/// shipped driver, whose attempt-scoped storage cannot recall a prior session
/// and reports resume as `NotImplemented`. Asserts only the runtime protocol.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_dsh_session_resume_uses_persisted_home() {
    const RESUME_SESSION_ID: &str = "11111111-2222-3333-4444-555555555555";
    let Some(runtime) = DshRuntime::discover().await else {
        eprintln!(
            "SKIPPED_NO_RUNTIME: dsh is absent or its version could not be observed; DSH session/resume seam was not exercised"
        );
        return;
    };
    let home = PrivateHome::new("dsh-resume").expect("private resume home");
    let shared = home.0.path().join("resume-shared");
    let env = private_home_env(&home, "resume-shared");
    let work = shared.join("work");
    fs::create_dir_all(&work).expect("resume work dir");
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "cwd": work.to_string_lossy(),
            "provider": "deepseek-official",
            "model": "deepseek-v4-flash"
        }
    });

    // Create a persisted session without any model call or credential:
    // session/working-directory/set lazily creates the session and its log.
    let mut first = spawn_sdk_profile(&runtime.program, &env, &work)
        .await
        .expect("spawn first DSH SDK process");
    write_frame(&mut first.stdin, &initialize).await;
    let init = await_response_id(&mut first, 1).await;
    assert!(init.get("error").is_none(), "DSH initialize failed: {init}");
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        "deepseek-harness-sdk-runtime"
    );
    write_frame(
        &mut first.stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/working-directory/set",
            "params": {"sessionId": RESUME_SESSION_ID, "path": work.to_string_lossy()}
        }),
    )
    .await;
    let created = await_response_id(&mut first, 2).await;
    assert!(
        created.get("error").is_none(),
        "DSH session creation failed: {created}"
    );
    assert!(
        created["result"]["cwd"].is_string(),
        "DSH working directory result missing: {created}"
    );
    finish_sdk_process(first).await;

    let mut second = spawn_sdk_profile(&runtime.program, &env, &work)
        .await
        .expect("spawn second DSH SDK process");
    write_frame(&mut second.stdin, &initialize).await;
    let init = await_response_id(&mut second, 1).await;
    assert!(
        init.get("error").is_none(),
        "second initialize failed: {init}"
    );
    write_frame(
        &mut second.stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/resume",
            "params": {"sessionId": RESUME_SESSION_ID}
        }),
    )
    .await;
    let resumed = await_response_id(&mut second, 2).await;
    assert!(
        resumed.get("error").is_none(),
        "DSH session/resume rejected persisted session: {resumed}"
    );
    assert!(
        resumed["result"].is_object(),
        "DSH session/resume result is not an object: {resumed}"
    );
    finish_sdk_process(second).await;
    println!(
        "REAL_DSH_RESUME version={} resume=pass storage=private-home zero_credentials=yes model_call=none",
        runtime.version
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_dsh_loopback_turn_cancel_and_reclaim() {
    let Some(runtime) = DshRuntime::discover().await else {
        eprintln!(
            "SKIPPED_NO_RUNTIME: dsh is absent or its version could not be observed; DSH loopback seam was not exercised"
        );
        return;
    };
    let server = LoopbackServer::bind().await.expect("bind loopback");
    let before = server.requests().get().len();
    let (session, dir, home) = runtime_open(&runtime, &server, "turn")
        .await
        .expect("private turn home");
    let attempt = attempt_directory(&dir);
    private_home_assertions(&attempt).await;
    let mut recorder = Recorder::default();
    let outcome = match timeout(
        REQUEST_BUDGET,
        session.turn(
            TurnRequest::Agentic {
                prompt: "loopback".into(),
            },
            &mut recorder,
        ),
    )
    .await
    {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            let probe = tempfile::tempdir().expect("private probe home");
            if server.requests().get().len() == before
                && confirms_missing_provider_adapter(&runtime, probe.path()).await
            {
                let proof = session
                    .close()
                    .await
                    .expect("clean close after unsupported runtime");
                assert_clean_proof(&proof);
                server.shutdown().await;
                drop(home);
                eprintln!(
                    "UNSUPPORTED_RUNTIME: dsh {} rejected initialize with -32603 no adapter registered for provider \"loopback\"; generated profile verified, zero provider requests, no turn accepted",
                    runtime.version
                );
                return;
            }
            panic!("real DSH turn failed: {error:?}");
        }
        Err(_) => panic!("DSH turn budget elapsed"),
    };
    assert_eq!(outcome.stop, StopReason::EndTurn);
    {
        let frames = recorder.0.lock().expect("recorder");
        assert!(
            frames.iter().any(
                |frame| matches!(frame, TurnFrame::Text { delta } if delta.contains("loopback"))
            ),
            "mapped text frames: {frames:?}"
        );
    }
    server.wait_for_requests(before + 1).await;
    let requests = server.requests();
    assert!(
        requests.get()[before..]
            .iter()
            .any(|request| request.path == "/v1/chat/completions")
    );
    let proof = session.close().await.expect("clean close");
    assert_clean_proof(&proof);
    server.shutdown().await;
    drop(home);
    println!(
        "REAL_DSH_LOOPBACK version={} turn=pass close=clean",
        runtime.version
    );

    let server = LoopbackServer::bind().await.expect("bind cancel loopback");
    let before = server.requests().get().len();
    server.fault().push(FaultRule {
        scope: RequestScope::new(Protocol::OpenAi, Operation::ChatCompletions),
        action: FaultAction::NeverRespond,
    });
    let (session, _dir, home) = runtime_open(&runtime, &server, "cancel")
        .await
        .expect("private cancel home");
    let recorder = Recorder::default();
    let sink = recorder.clone();
    let turn_session = Arc::new(session);
    let turn = {
        let session = turn_session.clone();
        let mut sink = sink.clone();
        tokio::spawn(async move {
            session
                .turn(
                    TurnRequest::Agentic {
                        prompt: "cancel-loopback".into(),
                    },
                    &mut sink,
                )
                .await
        })
    };
    if timeout(
        Duration::from_secs(10),
        server.wait_for_requests(before + 1),
    )
    .await
    .is_err()
    {
        let observed = server.requests().get().len().saturating_sub(before);
        let _ = timeout(Duration::from_secs(5), turn_session.cancel()).await;
        let close_result = timeout(Duration::from_secs(10), turn_session.close()).await;
        turn.abort();
        server.shutdown().await;
        drop(home);
        panic!(
            "DSH cancel request did not reach loopback within 10s (observed {observed} requests); close={close_result:?}"
        );
    }
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(10), turn_session.cancel())
        .await
        .expect("cancel budget")
        .expect("real DSH cancel");
    let cancel_ms = started.elapsed().as_millis();
    let outcome = timeout(REQUEST_BUDGET, turn)
        .await
        .expect("turn join budget")
        .expect("turn task")
        .expect("cancelled turn");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    let proof = turn_session
        .close()
        .await
        .expect("clean close after cancel");
    assert_clean_proof(&proof);
    assert_eq!(
        proof.reason,
        ReclaimReason::Cancelled,
        "cancelled turn must reclaim with Cancelled reason: {proof:?}"
    );
    assert_eq!(
        proof.class(),
        ReclaimClass::Cancelled,
        "cancelled turn proof classification: {proof:?}"
    );
    let proof_after_close = turn_session.close().await.expect("cached reclaim proof");
    assert_clean_proof(&proof_after_close);
    assert_eq!(
        proof_after_close, proof,
        "cached reclaim proof must match the close proof"
    );
    server.shutdown().await;
    drop(home);
    println!(
        "REAL_DSH_LOOPBACK version={} cancel=pass reclaim=clean cancel_ms={cancel_ms}",
        runtime.version
    );
}
