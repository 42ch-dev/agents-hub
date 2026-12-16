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
use agents_hub_core::supervise::{AbortObservation, ReclaimRequest, Supervisor};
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

// Diagnosis uses the same discovery trust boundary as the driver.
const ENV_ALLOWLIST: &[&str] = &[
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
    "FIXTURE_PLAN",
    "FIXTURE_PID_FILE",
];

fn child_env() -> Vec<(String, std::ffi::OsString)> {
    std::env::vars_os()
        .filter(|(key, _)| key.to_str().is_some_and(|key| ENV_ALLOWLIST.contains(&key)))
        .map(|(key, value)| (key.to_string_lossy().into_owned(), value))
        .collect()
}

fn bounded_text(bytes: &[u8]) -> String {
    let mut text = String::from_utf8_lossy(bytes)
        .chars()
        .filter(|ch| !ch.is_control() || *ch == ' ')
        .take(256)
        .collect::<String>();
    if let Some((_, value)) = text.split_once('=') {
        text.truncate(text.len() - value.len());
        text.push_str("[redacted]");
    }
    if text.is_empty() {
        "empty".to_owned()
    } else {
        text
    }
}

#[derive(Debug, PartialEq, Eq)]
enum DiagnosisFailure {
    NotInstalled,
    Detected,
    UntrustedFile,
    ProbeFailed,
}

impl DiagnosisFailure {
    fn as_str(&self) -> &'static str {
        match self {
            Self::NotInstalled => "NOT_INSTALLED",
            Self::Detected => "DETECTED",
            Self::UntrustedFile => "UNTRUSTED_FILE",
            Self::ProbeFailed => "PROBE_FAILED",
        }
    }
}

struct DiagnosisTarget {
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
}

async fn discover_diagnosis_target(tool: &str) -> Result<DiagnosisTarget, DiagnosisFailure> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let manifest = Manifest::parse(&format!(
        r#"{{"version":1,"entries":[{{"id":"{tool}","command":"{tool}","transport":{{"acp":{{"args":["acp"]}}}}}}]}}"#
    )).expect("diagnosis manifest");
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    let verdict = report
        .candidates
        .into_iter()
        .find_map(|(candidate, verdict)| (candidate == tool).then_some(verdict));
    match verdict {
        Some(Discovered::Verified(runtime)) => Ok(DiagnosisTarget { registry, runtime }),
        Some(Discovered::NotInstalled) | None => Err(DiagnosisFailure::NotInstalled),
        Some(Discovered::Detected) => Err(DiagnosisFailure::Detected),
        Some(Discovered::UntrustedFile(_)) => Err(DiagnosisFailure::UntrustedFile),
        Some(Discovered::ProbeFailed(_)) => Err(DiagnosisFailure::ProbeFailed),
    }
}

#[derive(Debug)]
struct VersionProbe {
    text: String,
    status: Option<std::process::ExitStatus>,
    proof: Option<agents_hub_core::supervise::ReclaimProof>,
    elapsed: Duration,
}

impl VersionProbe {
    fn reclaimed(&self) -> bool {
        use agents_hub_core::supervise::TreeExit;
        self.proof
            .as_ref()
            .is_some_and(|proof| matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly))
    }
}

async fn version_probe(program: &Path) -> VersionProbe {
    let started = Instant::now();
    let env = child_env();
    let cwd = std::env::temp_dir();
    let args = [std::ffi::OsString::from("--version")];
    let spec = agents_hub_core::supervise::SpawnSpec {
        program,
        args: &args,
        cwd: &cwd,
        env: &env,
        stdin: agents_hub_core::supervise::StdioMode::Piped,
        stdout: agents_hub_core::supervise::StdioMode::Piped,
        stderr: agents_hub_core::supervise::StdioMode::Null,
    };
    let spawned = Supervisor::new().spawn(spec).await;
    let (text, status, proof) = match spawned {
        Ok(spawned) => {
            let (mut tree, mut stdio) = spawned.into_parts();
            let read = async {
                use tokio::io::AsyncReadExt as _;
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 512];
                while bytes.len() < 1024 {
                    match stdio.stdout.read(&mut chunk).await {
                        Ok(0) => break,
                        Ok(count) => bytes.extend_from_slice(&chunk[..count]),
                        Err(_) => break,
                    }
                }
                bounded_text(&bytes)
            };
            let output = tokio::time::timeout(Duration::from_secs(2), read).await;
            let version = match output {
                Ok(text) => text,
                Err(_) => {
                    if let agents_hub_core::supervise::LeaderState::Exited(status) = tree.leader() {
                        if !status.success() {
                            "PROBE_FAILED".to_owned()
                        } else {
                            "TIMEOUT".to_owned()
                        }
                    } else {
                        "TIMEOUT".to_owned()
                    }
                }
            };
            let status = tokio::time::timeout(Duration::from_millis(200), async {
                loop {
                    if let agents_hub_core::supervise::LeaderState::Exited(status) = tree.leader() {
                        return status;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .ok();
            let text = match status {
                Some(status) if !status.success() => "PROBE_FAILED".to_owned(),
                Some(_) => version,
                None => "TIMEOUT".to_owned(),
            };
            let proof = tree
                .reclaim(ReclaimRequest {
                    reason: agents_hub_core::supervise::ReclaimReason::Shutdown,
                    abort: AbortObservation::NotRequested,
                    budget: agents_hub_core::supervise::ReclaimBudget::default(),
                })
                .await;
            (text, status, Some(proof))
        }
        Err(error) => (format!("SPAWN_FAILED:{:?}", error.code), None, None),
    };
    VersionProbe {
        text,
        status,
        proof,
        elapsed: started.elapsed(),
    }
}

struct DirectTrace {
    result: Mutex<DirectResult>,
    started: Instant,
    first_byte_timed_out: Mutex<bool>,
    observed_eof: Mutex<bool>,
}

#[derive(Default)]
struct DirectResult {
    first_byte_ms: Option<u128>,
    initialize_ms: Option<u128>,
    session_new_ms: Option<u128>,
    classification: String,
    stage: &'static str,
}

struct TimedFirstByte {
    inner: ChildStdout,
    trace: Arc<DirectTrace>,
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
                *self
                    .trace
                    .first_byte_timed_out
                    .lock()
                    .expect("timeout flag") = true;
                return Poll::Ready(Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "startup bound",
                )));
            }
        }
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &poll {
            if buf.filled().len() == before {
                *self.trace.observed_eof.lock().expect("EOF flag") = true;
            }
            if buf.filled().len() > before {
                {
                    let mut result = self.trace.result.lock().expect("probe result");
                    if result.first_byte_ms.is_none() {
                        result.first_byte_ms = Some(self.trace.started.elapsed().as_millis());
                    }
                }
                self.startup = None;
            }
        }
        poll
    }
}

async fn direct_probe(
    program: &Path,
    args: &[std::ffi::OsString],
    tool: &str,
    run: &str,
) -> String {
    let (classification, _, _) = direct_probe_observed(program, args, tool, run).await;
    classification
}

async fn direct_probe_observed(
    program: &Path,
    args: &[std::ffi::OsString],
    tool: &str,
    run: &str,
) -> (String, Option<u32>, Option<Vec<(u32, String, u32)>>) {
    let started = Instant::now();
    let startup_deadline = started + Duration::from_secs(2);
    let total_deadline = started + Duration::from_secs(10);
    let cwd = std::env::temp_dir();
    let trace = Arc::new(DirectTrace {
        result: Mutex::new(DirectResult::default()),
        started,
        first_byte_timed_out: Mutex::new(false),
        observed_eof: Mutex::new(false),
    });
    let env = child_env();
    let spec = agents_hub_core::supervise::SpawnSpec {
        program,
        args,
        cwd: &cwd,
        env: &env,
        stdin: agents_hub_core::supervise::StdioMode::Piped,
        stdout: agents_hub_core::supervise::StdioMode::Piped,
        stderr: agents_hub_core::supervise::StdioMode::Null,
    };
    let spawned = Supervisor::new().spawn(spec).await;

    let (mut tree, stdio, spawn_ms) = match spawned {
        Ok(spawned) => {
            let (tree, stdio) = spawned.into_parts();
            (tree, stdio, started.elapsed().as_millis())
        }
        Err(error) => {
            let classification = format!("SPAWN_FAILED:{:?}", error.code);
            println!(
                "LIVE tool={tool} mode=direct run={run} total_ms={} result={classification}",
                started.elapsed().as_millis()
            );
            return (classification, None, None);
        }
    };
    let reader = TimedFirstByte {
        inner: stdio.stdout,
        trace: trace.clone(),
        startup: Some(Box::pin(tokio::time::sleep_until(startup_deadline.into()))),
    };
    let transport = ByteStreams::new(stdio.stdin.compat_write(), reader.compat());
    let task_trace = trace.clone();
    let builder = Client
        .v1()
        .name("agents-hub-probe")
        .on_receive_notification(
            async move |_notification: SessionNotification, _cx| Ok(()),
            on_receive_notification!(),
        );

    let mut task = tokio::spawn(async move {
        let outcome = builder
            .connect_with(transport, |connection: ConnectionTo<Agent>| async move {
                task_trace.result.lock().expect("probe result").stage = "initialize";
                let initialize = tokio::time::timeout(
                    Duration::from_secs(5)
                        .min(total_deadline.saturating_duration_since(Instant::now())),
                    connection
                        .send_request(InitializeRequest::new(ProtocolVersion::V1))
                        .block_task(),
                )
                .await;
                let init = match initialize {
                    Ok(Ok(init)) => {
                        let mut result = task_trace.result.lock().expect("probe result");
                        result.initialize_ms = Some(task_trace.started.elapsed().as_millis());
                        if init.protocol_version != ProtocolVersion::V1 {
                            result.classification = format!(
                                "PROTOCOL_ERROR:version={}",
                                init.protocol_version.as_u16()
                            );
                            return Ok(());
                        }
                        drop(result);
                        init
                    }
                    Ok(Err(_)) => {
                        let mut result = task_trace.result.lock().expect("probe result");
                        result.classification = if *task_trace
                            .first_byte_timed_out
                            .lock()
                            .expect("timeout flag")
                        {
                            "TIMEOUT:startup".to_owned()
                        } else {
                            "PROTOCOL_ERROR:initialize".to_owned()
                        };
                        return Ok(());
                    }
                    Err(_) => {
                        let mut result = task_trace.result.lock().expect("probe result");
                        result.classification = if *task_trace
                            .first_byte_timed_out
                            .lock()
                            .expect("timeout flag")
                        {
                            "TIMEOUT:startup".to_owned()
                        } else {
                            "TIMEOUT:initialize".to_owned()
                        };
                        drop(result);
                        return Ok(());
                    }
                };
                let _ = init;
                task_trace.result.lock().expect("probe result").stage = "session/new";
                let new_session = tokio::time::timeout(
                    Duration::from_secs(5)
                        .min(total_deadline.saturating_duration_since(Instant::now())),
                    connection
                        .send_request(NewSessionRequest::new(std::env::temp_dir()))
                        .block_task(),
                )
                .await;
                let mut result = task_trace.result.lock().expect("probe result");
                match new_session {
                    Ok(Ok(_)) => {
                        result.session_new_ms = Some(task_trace.started.elapsed().as_millis());
                        result.classification = "OK".to_owned();
                    }
                    Ok(Err(_)) => result.classification = "PROTOCOL_ERROR:session/new".to_owned(),
                    Err(_) => result.classification = "TIMEOUT:session/new".to_owned(),
                }
                Ok(())
            })
            .await;
        drop(outcome);
    });
    let total_timed_out = tokio::time::timeout_at(total_deadline.into(), &mut task)
        .await
        .is_err();
    if total_timed_out {
        task.abort();
    }
    while !task.is_finished() {
        let _ = tokio::time::timeout(Duration::from_millis(10), &mut task).await;
    }
    let result = trace.result.lock().expect("probe result");
    let stage = result.stage;
    let observed_eof = *trace.observed_eof.lock().expect("EOF flag");
    let startup_timed_out =
        *trace.first_byte_timed_out.lock().expect("timeout flag") && result.first_byte_ms.is_none();
    let mut classification = if total_timed_out {
        format!(
            "TIMEOUT:{}",
            if stage == "session/new" {
                "session/new"
            } else {
                "total"
            }
        )
    } else if startup_timed_out {
        "TIMEOUT:startup".to_owned()
    } else if let agents_hub_core::supervise::LeaderState::Exited(status) = tree.leader() {
        if !status.success() {
            "PROBE_FAILED:nonzero-exit".to_owned()
        } else if observed_eof {
            format!("PROTOCOL_ERROR:clean-eof:{stage}")
        } else {
            result.classification.clone()
        }
    } else if observed_eof
        && (result.classification.is_empty()
            || result.classification == "PROTOCOL_ERROR:initialize")
    {
        format!("PROTOCOL_ERROR:clean-eof:{stage}")
    } else if result.classification.is_empty() {
        format!("PROTOCOL_ERROR:closed-before-result:{stage}")
    } else {
        result.classification.clone()
    };
    drop(result);
    let observed_pgid = Some(tree.id().pgid);
    let observed_group = process_group(observed_pgid.expect("tree id")).ok();
    let shutdown_started = Instant::now();
    let remaining = total_deadline.saturating_duration_since(Instant::now());
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: agents_hub_core::supervise::ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: agents_hub_core::supervise::ReclaimBudget {
                term_grace: remaining.saturating_sub(Duration::from_millis(100)),
                kill_grace: remaining.min(Duration::from_millis(100)),
                poll: Duration::from_millis(20),
            },
        })
        .await;

    use agents_hub_core::supervise::{Cleanup, TreeExit};
    let reclaim_failed = !matches!(proof.cleanup, Cleanup::Done { .. })
        || !matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly);
    let shutdown_overran = Instant::now() >= total_deadline;
    classification = if shutdown_overran {
        format!("TIMEOUT:shutdown; primary={classification}")
    } else if reclaim_failed {
        format!("{classification}; reclaim={:?}", proof.class())
    } else {
        classification
    };
    let total_ms = started.elapsed().as_millis();
    let shutdown_ms = shutdown_started.elapsed().as_millis();
    let report = trace.result.lock().expect("probe result");
    println!(
        "LIVE tool={tool} mode=direct run={run} spawn_ms={spawn_ms} first_byte_ms={:?} initialize_ms={:?} session_new_ms={:?} shutdown_ms={shutdown_ms} total_ms={total_ms} reclaim={:?} result={classification}",
        report.first_byte_ms,
        report.initialize_ms,
        report.session_new_ms,
        proof.class()
    );
    (classification, observed_pgid, observed_group)
}

async fn supervised_probe(target: &DiagnosisTarget, tool: &str, run: &str) -> String {
    let driver = AcpDriver::new();
    let started = Instant::now();
    let total_deadline = started + Duration::from_secs(10);
    let result = driver
        .open_session(
            &target.runtime,
            &target.registry,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd: std::env::temp_dir(),
            },
        )
        .await;
    let handshake_ms = started.elapsed().as_millis();
    match result {
        Ok(session) => {
            let shutdown_started = Instant::now();
            let remaining = total_deadline.saturating_duration_since(Instant::now());
            let close = session
                .reclaim(ReclaimRequest {
                    reason: agents_hub_core::supervise::ReclaimReason::Shutdown,
                    abort: AbortObservation::NotRequested,
                    budget: agents_hub_core::supervise::ReclaimBudget {
                        term_grace: remaining * 4 / 5,
                        kill_grace: remaining - remaining * 4 / 5,
                        poll: Duration::from_millis(20),
                    },
                })
                .await;
            let shutdown_ms = shutdown_started.elapsed().as_millis();
            if Instant::now() >= total_deadline {
                println!(
                    "LIVE tool={tool} mode=supervised run={run} shutdown_ms={shutdown_ms} proof={close:?} result=TIMEOUT:shutdown"
                );
                return "TIMEOUT:shutdown".to_owned();
            }
            let classification = match close {
                Ok(proof)
                    if matches!(
                        proof.cleanup,
                        agents_hub_core::supervise::Cleanup::Done { .. }
                    ) && matches!(
                        proof.tree_exit,
                        agents_hub_core::supervise::TreeExit::Gone
                            | agents_hub_core::supervise::TreeExit::ZombiesOnly
                    ) =>
                {
                    "OK".to_owned()
                }
                Ok(proof) => format!("RECLAIM:{:?}", proof.class()),
                Err(refusal) => format!("RECLAIM:{}", refusal.code.as_str()),
            };
            println!(
                "LIVE tool={tool} mode=supervised run={run} handshake_ms={handshake_ms} shutdown_ms={shutdown_ms} result={classification}"
            );
            classification
        }
        Err(refusal) => {
            println!(
                "LIVE tool={tool} mode=supervised run={run} handshake_ms={handshake_ms} result={} detail={}",
                refusal.code.as_str(),
                refusal.message
            );
            refusal.code.as_str().to_owned()
        }
    }
}

fn write_executable(path: &Path, body: &str, mode: u32) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("write executable");
    set_mode(path, mode);
}

async fn fixture_target(
    root: &Path,
    name: &str,
    body: &str,
    mode: u32,
) -> (PathBuf, RuntimeRegistry, RuntimeHandle) {
    let home = root.join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("fixture bin");
    write_rc(&home);
    let program = bin.join(name);
    write_executable(&program, body, mode);
    let manifest = Manifest::parse(&format!(r#"{{"version":1,"entries":[{{"id":"fixture","command":"{name}","transport":{{"acp":{{"args":[]}}}}}}]}}"#)).expect("fixture manifest");
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    let runtime = report
        .candidates
        .iter()
        .find_map(|(_, verdict)| match verdict {
            Discovered::Verified(handle) => Some(handle.clone()),
            _ => None,
        })
        .expect("trusted fixture");
    (program, registry, runtime)
}

fn process_group(pgid: u32) -> std::io::Result<Vec<(u32, String, u32)>> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid="])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other("ps failed"));
    }
    let mut members = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_whitespace();
        let (Some(group), Some(stat), Some(pid)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (Ok(group), Ok(pid)) = (group.parse::<u32>(), pid.parse::<u32>()) else {
            continue;
        };
        if group == pgid {
            members.push((pid, stat.to_owned(), group));
        }
    }
    Ok(members)
}

#[tokio::test]
async fn diagnosis_rejects_untrusted_candidate_and_isolates_version_environment() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("launched");
    let home = root.path().join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("bin");
    write_executable(
        &bin.join("diagnosis-peer"),
        &format!("echo launched > '{}'", marker.display()),
        0o777,
    );
    let manifest = Manifest::parse(r#"{"version":1,"entries":[{"id":"diagnosis-peer","command":"diagnosis-peer","transport":{"acp":{"args":[]}}}]}"#).expect("manifest");
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    assert!(matches!(
        report.candidates[0].1,
        Discovered::UntrustedFile(_)
    ));
    assert!(!marker.exists(), "untrusted PATH file must never execute");

    let sentinel = "TRUSTED_VERSION_SENTINEL";
    let captured = root.path().join("version-env");
    // SAFETY: FIXTURE_LOCK serializes this fixture's environment mutation.
    unsafe {
        std::env::set_var("ACP_DIAGNOSIS_SECRET", "do-not-inherit");
    }
    let _ = fixture_target(
        root.path(),
        "trusted-version",
        &format!("printf '%s\\n' '{sentinel}'"),
        0o755,
    )
    .await;
    let home = root.path().join("home");
    write_executable(
        &home.join("bin/trusted-version"),
        &format!(
            "printf '%s\\n' '{sentinel}'\nif [ -n \"$ACP_DIAGNOSIS_SECRET\" ]; then echo inherited >> '{}'; fi",
            captured.display()
        ),
        0o755,
    );
    let version = version_probe(&home.join("bin/trusted-version")).await;
    assert_eq!(version.text, sentinel);
    assert!(version.reclaimed(), "{version:#?}");
    assert!(
        !captured.exists(),
        "version child must not inherit credentials"
    );
    unsafe {
        std::env::remove_var("ACP_DIAGNOSIS_SECRET");
    }
}

#[tokio::test]
async fn diagnosis_classifies_failed_and_absent_discovery_without_launch() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let marker = root.path().join("launched");
    let home = root.path().join("home");
    fs::create_dir_all(home.join("bin")).expect("bin");
    write_executable(
        &home.join("bin/failing-discovery"),
        &format!("echo launched > '{}'", marker.display()),
        0o755,
    );
    let manifest = Manifest::parse(r#"{"version":1,"entries":[{"id":"failing-discovery","command":"failing-discovery","transport":{"acp":{"args":[]}}}]}"#).expect("manifest");
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::ZERO,
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    assert!(
        matches!(report.candidates[0].1, Discovered::ProbeFailed(_)),
        "{report:#?}"
    );
    assert!(!marker.exists());
}

async fn diagnosis_probe_outcome(program: &Path, run: &str) -> String {
    let classification = direct_probe(program, &[], "fixture", run).await;
    println!("CLASSIFICATION run={run} value={classification}");
    classification
}

#[tokio::test]
async fn diagnosis_distinguishes_nonzero_exit_clean_eof_and_startup_timer() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let nonzero = root.path().join("nonzero");
    write_executable(&nonzero, "exit 7", 0o755);
    let classification = diagnosis_probe_outcome(&nonzero, "nonzero").await;
    assert!(
        classification.starts_with("PROBE_FAILED:nonzero-exit"),
        "unexpected classification: {classification}"
    );

    let clean = root.path().join("clean");
    write_executable(&clean, "exit 0", 0o755);
    let classification = diagnosis_probe_outcome(&clean, "clean").await;
    assert!(
        classification.contains("PROTOCOL_ERROR:clean-eof:initialize"),
        "unexpected classification: {classification}"
    );

    let silent = root.path().join("silent");
    write_executable(&silent, "exec /bin/sleep 30", 0o755);
    let classification = diagnosis_probe_outcome(&silent, "silent").await;
    assert!(
        classification.starts_with("TIMEOUT:startup"),
        "unexpected classification: {classification}"
    );
}

#[tokio::test]
async fn diagnosis_reclaims_delayed_descendant_and_proves_group_quiescence() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let pid_file = root.path().join("pids");
    let descendant_file = root.path().join("descendant-pid");
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "echo 1 4");
        std::env::set_var("FIXTURE_PID_FILE", &pid_file);
    }
    let wrapper = root.path().join("descendant");
    let fixture = env!("CARGO_BIN_EXE_acp-peer-fixture");
    write_executable(
        &wrapper,
        &format!(
            "/bin/sh -c 'trap \"\" TERM; exec /bin/sleep 30' &\necho child=$! > '{}'\necho leader=$$ >> '{}'\nexec '{}'",
            descendant_file.display(),
            pid_file.display(),
            fixture
        ),
        0o755,
    );
    let (result, observed_pgid, before) =
        direct_probe_observed(&wrapper, &[], "fixture", "descendant").await;
    unsafe {
        std::env::remove_var("FIXTURE_PLAN");
        std::env::remove_var("FIXTURE_PID_FILE");
    }
    assert!(
        result.starts_with("OK") || result.starts_with("TIMEOUT:shutdown; primary=OK"),
        "diagnostic must retain handshake outcome: {result}"
    );
    let text = fs::read_to_string(&descendant_file).expect("descendant pid file");
    let child = text
        .trim()
        .strip_prefix("child=")
        .expect("child pid key")
        .parse::<u32>()
        .expect("child pid");
    let pgid = observed_pgid.expect("supervisor group");
    let before = before.expect("successful ps group observation before reclaim");
    assert!(
        before
            .iter()
            .any(|(pid, stat, _)| *pid == child && !stat.starts_with('Z')),
        "child {child} must belong to supervisor group {pgid}: {before:?}"
    );
    let after = process_group(pgid).expect("ps group observation");
    assert!(
        after.iter().all(|(_, stat, _)| stat.starts_with('Z')),
        "supervisor group must be quiescent: {after:?}"
    );
}

#[tokio::test]
async fn diagnosis_session_new_after_startup_deadline_succeeds() {
    let _guard = fixture_lock();
    let _root = tempfile::tempdir().expect("temp root");
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "delay-new 3000");
    }
    let result = direct_probe(
        Path::new(env!("CARGO_BIN_EXE_acp-peer-fixture")),
        &[],
        "fixture",
        "delayed-new",
    )
    .await;
    unsafe {
        std::env::remove_var("FIXTURE_PLAN");
    }
    assert!(
        result.starts_with("OK"),
        "session/new must retain its stage deadline: {result}"
    );
}

#[tokio::test]
async fn version_probe_passes_only_version_and_preserves_exit() {
    let _guard = fixture_lock();
    let root = tempfile::tempdir().expect("temp root");
    let args = root.path().join("args");
    let program = root.path().join("version");
    write_executable(
        &program,
        &format!(
            "printf '%s' \"$#\" > '{}'\nprintf '%s\\n' \"$1\"\nexit 9",
            args.display()
        ),
        0o755,
    );
    let version = version_probe(&program).await;
    assert_eq!(fs::read_to_string(args).expect("argument count"), "1");
    assert_eq!(version.text, "PROBE_FAILED");
    assert_eq!(version.status.expect("exit status").code(), Some(9));
    assert!(version.reclaimed(), "{version:#?}");
}

#[tokio::test]
async fn diagnosis_total_bound_includes_slow_shutdown() {
    let _guard = fixture_lock();
    let _root = tempfile::tempdir().expect("temp root");
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "delay-new 12000 ignore-term");
    };
    let started = Instant::now();
    let result = direct_probe(
        Path::new(env!("CARGO_BIN_EXE_acp-peer-fixture")),
        &[],
        "fixture",
        "slow-shutdown",
    )
    .await;
    let elapsed = started.elapsed();
    unsafe {
        std::env::remove_var("FIXTURE_PLAN");
    }
    assert!(
        result.contains("TIMEOUT:session/new"),
        "unexpected result: {result}"
    );
    assert!(
        elapsed >= Duration::from_millis(8500),
        "shutdown budget not exercised: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(12),
        "cleanup exceeded its remaining budget: {elapsed:?}"
    );
}

#[tokio::test]
#[ignore = "live local no-prompt handshake probe; run with --ignored --nocapture"]
async fn live_opencode_and_kimi_diagnosis() {
    for tool in ["opencode", "kimi"] {
        let target = match discover_diagnosis_target(tool).await {
            Ok(target) => target,
            Err(failure) => {
                println!("LIVE tool={tool} result={}", failure.as_str());
                continue;
            }
        };
        target
            .registry
            .revalidate(&target.runtime)
            .expect("runtime trust revalidation");
        let verified = target
            .registry
            .resolve(&target.runtime)
            .expect("verified runtime");
        let args: Vec<std::ffi::OsString> =
            verified.args.iter().map(std::ffi::OsString::from).collect();
        let version = version_probe(&verified.canonical).await;
        println!(
            "LIVE tool={tool} version={:?} version_status={:?} version_ms={} reclaim={:?}",
            version.text,
            version.status,
            version.elapsed.as_millis(),
            version.proof
        );
        for run in ["cold", "warm", "warm"] {
            target
                .registry
                .revalidate(&target.runtime)
                .expect("runtime trust revalidation");
            let direct = direct_probe(&verified.canonical, &args, tool, run).await;
            let supervised = supervised_probe(&target, tool, run).await;
            println!(
                "LIVE tool={tool} mode=comparison run={run} direct={direct} supervised={supervised}"
            );
        }
    }
}
