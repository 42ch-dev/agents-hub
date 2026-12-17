//! Real DSH loopback turn, cancellation, and reclaim coverage.

#![cfg(all(feature = "real-binaries", unix))]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use agents_hub::supervise::{Cleanup, ReclaimClass, ReclaimReason, TreeExit};
use agents_hub::{DshApi, DshDriver, DshModelConfig};
use agents_hub::{
    FrameSink, PermissionMode, Refused, RuntimeHandle, RuntimeRegistry, Sdk, Session,
    SessionOptions, StopReason, Transport, TurnFrame, TurnRequest, VerifiedRuntime,
};
use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestScope,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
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

#[derive(Default)]
struct Recorder(std::sync::Mutex<Vec<TurnFrame>>);

impl FrameSink for Recorder {
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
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
            Transport::NativeSdk {
                sdk: Sdk::Dsh,
                args: vec!["--profile".into(), "sdk".into()],
            },
            &program,
            vec!["--profile".into(), "sdk".into()],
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

fn attempt_directory(dir: &Path) -> PathBuf {
    fs::read_dir(dir)
        .expect("run directory")
        .map(|entry| entry.expect("attempt entry").path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".dsh-attempt-"))
        })
        .expect("private attempt directory")
}

fn assert_clean_proof(proof: &agents_hub::supervise::ReclaimProof) {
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
) -> io::Result<(Box<agents_hub::DshSession>, PathBuf, PrivateHome)> {
    let home = PrivateHome::new(label)?;
    let dir = home.0.path().join("run");
    fs::create_dir_all(&dir)?;
    let driver = DshDriver::with_model_config(DshModelConfig {
        provider: "loopback".to_owned(),
        model: "loopback-model".to_owned(),
        api: DshApi::OpenAiCompletions,
        base_url: server.base_url(),
    })
    .expect("validated loopback config");
    let session = driver
        .open_concrete(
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

async fn private_home_assertions(dir: &Path) {
    let attempts: Vec<_> = fs::read_dir(dir)
        .expect("run directory")
        .map(|entry| entry.expect("attempt entry").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".dsh-attempt-"))
        })
        .collect();
    assert_eq!(attempts.len(), 1);
    let profile = attempts[0].join("profiles/sdk/cordis.patch.yml");
    let value: Value =
        serde_json::from_str(&fs::read_to_string(&profile).expect("profile")).expect("profile");
    assert_eq!(
        value[0]["config"]["providers"]
            .as_object()
            .expect("providers")
            .len(),
        1
    );
    let text = fs::read_to_string(&profile)
        .expect("profile text")
        .to_ascii_lowercase();
    for forbidden in ["apikey", "credential", "fallback", "deepseek-official"] {
        assert!(!text.contains(forbidden), "profile contains {forbidden}");
    }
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
    let recorder = Recorder::default();
    let outcome = match timeout(
        REQUEST_BUDGET,
        session.turn(
            TurnRequest::Agentic {
                prompt: "loopback".into(),
            },
            &recorder,
        ),
    )
    .await
    {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            if server.requests().get().len() == before
                && confirms_missing_provider_adapter(&runtime, &attempt_directory(&dir)).await
            {
                private_home_assertions(&dir).await;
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
    private_home_assertions(&dir).await;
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
    let recorder = Arc::new(Recorder::default());
    let sink: Arc<dyn FrameSink> = recorder.clone();
    let turn_session = Arc::new(session);
    let turn = {
        let session = turn_session.clone();
        let sink = sink.clone();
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
    let proof_after_close = turn_session
        .reclaim_proof()
        .await
        .expect("cached reclaim proof");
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
