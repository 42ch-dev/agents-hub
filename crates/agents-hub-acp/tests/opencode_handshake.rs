#![cfg(all(unix, feature = "fixture"))]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    InitializeRequest, NewSessionRequest, SessionNotification,
};
use agent_client_protocol::{Agent, ByteStreams, Client, on_receive_notification};
use agents_hub_acp::AcpDriver;
use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub_core::manifest::Manifest;
use agents_hub_core::supervise::Supervisor;
use agents_hub_core::{
    DenyAll, Driver, Refusal, RuntimeHandle, RuntimeRegistry, Session, SessionOptions,
};
use tempfile::TempDir;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::process::ChildStdout;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

fn fixture_lock() -> MutexGuard<'static, ()> {
    FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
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
    _pid_file: PathBuf,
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
        // SAFETY: every test holds FIXTURE_LOCK while the fixture variables are read.
        unsafe {
            std::env::set_var("FIXTURE_PLAN", plan);
            std::env::set_var("FIXTURE_PID_FILE", &pid_file);
        }
        let manifest = Manifest::parse(
            r#"{"version":1,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","transport":{"acp":{"args":[]}}}]}"#,
        )
        .expect("manifest");
        let registry = RuntimeRegistry::new();
        let env = ProbeEnv {
            shell: PathBuf::from("/bin/zsh"),
            home,
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: HashMap::new(),
        };
        let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
        let runtime = report
            .candidates
            .iter()
            .find_map(|(command, verdict)| match (command.as_str(), verdict) {
                ("acp-peer-fixture", Discovered::Verified(handle)) => Some(handle.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("fixture not discovered: {:?}", report.candidates));
        Self {
            _root: root,
            _guard: guard,
            cwd,
            _pid_file: pid_file,
            registry,
            runtime,
            driver: AcpDriver::new(),
        }
    }

    fn options(&self) -> SessionOptions {
        SessionOptions {
            policy: DenyAll::policy(),
            cwd: self.cwd.clone(),
        }
    }
}

#[tokio::test]
async fn no_first_byte_times_out_at_startup_stage() {
    let harness = Harness::new("silent").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry)
        .await
        .expect_err("silent probe must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("startup"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(1900) && elapsed < Duration::from_secs(4),
        "startup timeout elapsed {elapsed:?}"
    );

    let started = Instant::now();
    let refusal = harness
        .driver
        .open_session(&harness.runtime, &harness.registry, harness.options())
        .await
        .err()
        .expect("silent session must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("startup"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(1900) && elapsed < Duration::from_secs(4),
        "startup timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_initialize_past_first_byte_bound_times_out_at_startup_stage() {
    let harness = Harness::new("delay-init 2500").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry)
        .await
        .expect_err("delayed initialize must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("startup"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(1900) && elapsed < Duration::from_secs(4),
        "first-byte timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn partial_initialize_frame_times_out_at_initialize_stage() {
    let harness = Harness::new("stall-init").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry)
        .await
        .expect_err("stalled initialize must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("initialize"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(4900) && elapsed < Duration::from_secs(8),
        "initialize timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_session_new_times_out_at_session_new_stage() {
    let harness = Harness::new("delay-new 5500").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .open_session(&harness.runtime, &harness.registry, harness.options())
        .await
        .err()
        .expect("delayed session/new must time out");
    let elapsed = started.elapsed();
    assert_eq!(refusal.code, Refusal::Timeout);
    assert!(
        refusal.message.contains("session/new"),
        "unexpected message: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(4900) && elapsed < Duration::from_secs(8),
        "session/new timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_initialize_inside_bound_succeeds() {
    let harness = Harness::new("delay-init 500").await;
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry)
        .await
        .expect("delayed initialize within bound succeeds");
    assert!(report.handshake >= Duration::from_millis(450));
    assert!(report.handshake < Duration::from_secs(2));

    let session = harness
        .driver
        .open_session(&harness.runtime, &harness.registry, harness.options())
        .await
        .expect("session within bound succeeds");
    session.close().await.expect("session closes");
}

#[tokio::test]
async fn wrong_protocol_version_is_protocol_error() {
    let harness = Harness::new("version 2").await;
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry)
        .await
        .expect_err("wrong version must fail");
    assert_eq!(refusal.code, Refusal::ProtocolError);

    let refusal = harness
        .driver
        .open_session(&harness.runtime, &harness.registry, harness.options())
        .await
        .err()
        .expect("wrong version must fail session open");
    assert_eq!(refusal.code, Refusal::ProtocolError);
}

#[tokio::test]
async fn malformed_json_and_immediate_eof_are_protocol_errors() {
    {
        let harness = Harness::new("malformed").await;
        let started = Instant::now();
        let refusal = harness
            .driver
            .probe(&harness.runtime, &harness.registry)
            .await
            .expect_err("malformed frame must fail");
        assert_eq!(refusal.code, Refusal::ProtocolError);
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    let harness = Harness::new("eof").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry)
        .await
        .expect_err("immediate EOF must fail");
    assert_eq!(refusal.code, Refusal::ProtocolError);
    assert!(started.elapsed() < Duration::from_secs(2));
}

// Live diagnosis probe (no prompt, no credentials). Run explicitly:
// cargo test -p agents-hub-acp --features fixture --test opencode_handshake \
//   live_opencode_and_kimi_diagnosis -- --ignored --nocapture
#[derive(Default)]
struct ProbeResult {
    first_byte_ms: Option<u128>,
    initialize_ms: Option<u128>,
    session_new_ms: Option<u128>,
    classification: String,
}

struct TimedFirstByte {
    inner: ChildStdout,
    started: Instant,
    result: Arc<Mutex<ProbeResult>>,
    startup: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl AsyncRead for TimedFirstByte {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if let Some(startup) = self.startup.as_mut() {
            if startup.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "first byte exceeded startup bound",
                )));
            }
        }
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &poll {
            if buf.filled().len() > before {
                {
                    let mut result = self.result.lock().expect("probe result lock");
                    if result.first_byte_ms.is_none() {
                        result.first_byte_ms = Some(self.started.elapsed().as_millis());
                    }
                }
                self.startup = None;
            }
        }
        poll
    }
}

fn lookup_on_path(name: &str) -> (Option<PathBuf>, Duration) {
    let started = Instant::now();
    let found = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    });
    (found, started.elapsed())
}

async fn version_probe(program: &Path) -> (String, Duration) {
    let started = Instant::now();
    let output = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::process::Command::new(program)
            .arg("--version")
            .output(),
    )
    .await;
    let elapsed = started.elapsed();
    let version = match output {
        Ok(Ok(output)) => {
            let mut text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if text.is_empty() {
                text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            }
            text.lines().next().unwrap_or("").to_owned()
        }
        Ok(Err(error)) => format!("ERROR:{error}"),
        Err(_) => "TIMEOUT".to_owned(),
    };
    (version, elapsed)
}

async fn direct_probe(program: &Path, tool: &str, run: &str) {
    let result = Arc::new(Mutex::new(ProbeResult::default()));
    let spawn_started = Instant::now();
    let mut command = tokio::process::Command::new(program);
    command
        .arg("acp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .env_clear();
    for key in ["PATH", "HOME", "USER", "LANG", "LC_ALL", "TERM", "TMPDIR"] {
        if let Ok(value) = std::env::var(key) {
            command.env(key, value);
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            println!(
                "LIVE tool={tool} mode=direct run={run} result=SPAWN_FAILED detail={}",
                error.kind()
            );
            return;
        }
    };
    let spawn_ms = spawn_started.elapsed().as_millis();
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let reader = TimedFirstByte {
        inner: stdout,
        started: Instant::now(),
        result: result.clone(),
        startup: Some(Box::pin(tokio::time::sleep(Duration::from_secs(2)))),
    };
    let transport = ByteStreams::new(stdin.compat_write(), reader.compat());
    let task_result = result.clone();
    let builder = Client
        .v1()
        .name("agents-hub-probe")
        .on_receive_notification(
            async move |_notification: SessionNotification, _cx| Ok(()),
            on_receive_notification!(),
        );
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let total_started = Instant::now();
    let task = tokio::spawn(async move {
        let outcome = builder
            .connect_with(transport, |connection: ConnectionTo<Agent>| async move {
                let started = Instant::now();
                let init = tokio::time::timeout(
                    Duration::from_secs(5),
                    connection
                        .send_request(InitializeRequest::new(ProtocolVersion::V1))
                        .block_task(),
                )
                .await;
                let init = match init {
                    Ok(Ok(init)) => {
                        let mut result = task_result.lock().expect("probe result lock");
                        result.initialize_ms = Some(started.elapsed().as_millis());
                        if init.protocol_version != ProtocolVersion::V1 {
                            result.classification = format!(
                                "PROTOCOL_ERROR:version={}",
                                init.protocol_version.as_u16()
                            );
                            let _ = done_tx.send(());
                            return Ok(());
                        }
                        init
                    }
                    Ok(Err(error)) => {
                        let mut result = task_result.lock().expect("probe result lock");
                        result.classification = if result.first_byte_ms.is_none() {
                            "TIMEOUT:startup".to_owned()
                        } else {
                            format!("PROTOCOL_ERROR:{}", error.message)
                        };
                        let _ = done_tx.send(());
                        return Ok(());
                    }
                    Err(_) => {
                        let mut result = task_result.lock().expect("probe result lock");
                        result.classification = if result.first_byte_ms.is_none() {
                            "TIMEOUT:startup".to_owned()
                        } else {
                            "TIMEOUT:initialize".to_owned()
                        };
                        let _ = done_tx.send(());
                        return Ok(());
                    }
                };
                let _ = init;
                let started = Instant::now();
                let new_session = tokio::time::timeout(
                    Duration::from_secs(5),
                    connection
                        .send_request(NewSessionRequest::new(std::env::temp_dir()))
                        .block_task(),
                )
                .await;
                let mut result = task_result.lock().expect("probe result lock");
                match new_session {
                    Ok(Ok(_)) => {
                        result.session_new_ms = Some(started.elapsed().as_millis());
                        result.classification = "OK".to_owned();
                    }
                    Ok(Err(error)) => {
                        result.classification = format!("PROTOCOL_ERROR:{}", error.message);
                    }
                    Err(_) => result.classification = "TIMEOUT:session/new".to_owned(),
                }
                let _ = done_tx.send(());
                Ok(())
            })
            .await;
        let _ = outcome;
    });
    let bounded = tokio::time::timeout(Duration::from_secs(10), done_rx).await;
    let timed_out = bounded.is_err();
    let total_ms = total_started.elapsed().as_millis();
    task.abort();
    let shutdown_started = Instant::now();
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let shutdown_ms = shutdown_started.elapsed().as_millis();
    let result = result.lock().expect("probe result lock");
    let classification = if timed_out {
        "TIMEOUT:total".to_owned()
    } else if result.classification.is_empty() {
        "PROTOCOL_ERROR:no-result".to_owned()
    } else {
        result.classification.clone()
    };
    println!(
        "LIVE tool={tool} mode=direct run={run} spawn_ms={spawn_ms} first_byte_ms={:?} initialize_ms={:?} session_new_ms={:?} shutdown_ms={shutdown_ms} total_ms={total_ms} result={classification}",
        result.first_byte_ms, result.initialize_ms, result.session_new_ms
    );
}

async fn supervised_probe(tool: &str, run: &str) {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    let manifest = Manifest::parse(&format!(
        r#"{{"version":1,"entries":[{{"id":"{tool}","command":"{tool}","transport":{{"acp":{{"args":["acp"]}}}}}}]}}"#
    ))
    .expect("manifest");
    let registry = RuntimeRegistry::new();
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let discovery_started = Instant::now();
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    let discovery_ms = discovery_started.elapsed().as_millis();
    let runtime = report
        .candidates
        .iter()
        .find_map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => Some(handle.clone()),
            _ => None,
        });
    let Some(runtime) = runtime else {
        println!(
            "LIVE tool={tool} mode=supervised run={run} discovery_ms={discovery_ms} result=NOT_INSTALLED candidates={:?}",
            report.candidates
        );
        return;
    };
    let driver = AcpDriver::new();
    let cwd = std::env::temp_dir();
    let started = Instant::now();
    match driver
        .open_session(
            &runtime,
            &registry,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd,
            },
        )
        .await
    {
        Ok(session) => {
            let handshake_ms = started.elapsed().as_millis();
            let shutdown_started = Instant::now();
            let close = session.close().await;
            let shutdown_ms = shutdown_started.elapsed().as_millis();
            println!(
                "LIVE tool={tool} mode=supervised run={run} discovery_ms={discovery_ms} handshake_ms={handshake_ms} shutdown_ms={shutdown_ms} result=OK close={:?}",
                close.map(|proof| proof.class())
            );
        }
        Err(refusal) => {
            let handshake_ms = started.elapsed().as_millis();
            println!(
                "LIVE tool={tool} mode=supervised run={run} discovery_ms={discovery_ms} handshake_ms={handshake_ms} result={} detail={}",
                refusal.code.as_str(),
                refusal.message
            );
        }
    }
}

#[tokio::test]
#[ignore = "live local no-prompt handshake probe; run with --ignored --nocapture"]
async fn live_opencode_and_kimi_diagnosis() {
    for tool in ["opencode", "kimi"] {
        let (program, lookup) = lookup_on_path(tool);
        let Some(program) = program else {
            println!(
                "LIVE tool={tool} lookup_ms={} result=NOT_INSTALLED",
                lookup.as_millis()
            );
            continue;
        };
        let canonical = fs::canonicalize(&program).unwrap_or(program);
        let (version, version_ms) = version_probe(&canonical).await;
        println!(
            "LIVE tool={tool} resolved={} lookup_ms={} version={:?} version_ms={}",
            canonical.display(),
            lookup.as_millis(),
            version,
            version_ms.as_millis()
        );
        for run in ["cold", "warm", "warm"] {
            direct_probe(&canonical, tool, run).await;
            supervised_probe(tool, run).await;
        }
    }
}
