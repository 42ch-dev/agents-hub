#![cfg(unix)]
// Tests serialize fixture processes with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]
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
use agents_hub::AcpDriver;
use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::supervise::{AbortObservation, ReclaimRequest, Supervisor};
use agents_hub::{
    CatalogBinding, Driver, PermissionMode, ProfileBinding, Refusal, RuntimeHandle,
    RuntimeRegistry, Session, SessionOptions, SessionProfile, VerifiedRuntime,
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
            r#"{"version":2,"entries":[{"id":"acp-fixture","command":"acp-peer-fixture","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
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
        let discovered = report
            .candidates
            .iter()
            .find_map(|(command, verdict)| match (command.as_str(), verdict) {
                ("acp-peer-fixture", Discovered::Verified(handle)) => Some(handle.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("fixture not discovered: {:?}", report.candidates));
        let verified = registry
            .resolve(&discovered)
            .expect("discovered fixture runtime");
        let bindings = verified
            .bindings
            .iter()
            .map(|binding| ProfileBinding {
                id: binding.id.clone(),
                profiles: binding.profiles.clone(),
                transport: binding.transport.clone(),
            })
            .collect();
        let catalog = verified.catalog.as_ref().map(|catalog| CatalogBinding {
            binding: catalog.binding.clone(),
            source: catalog.source,
        });
        let runtime = registry.issue(
            VerifiedRuntime::verify(
                verified.entry_id.clone(),
                bindings,
                catalog,
                &verified.canonical,
            )
            .expect("re-verify fixture runtime")
            .with_launch(
                None,
                vec!["FIXTURE_PLAN".to_owned(), "FIXTURE_PID_FILE".to_owned()],
            ),
        );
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
            permission_mode: PermissionMode::DenyAll,
            ..SessionOptions::new(self.cwd.clone())
        }
    }
}

#[tokio::test]
async fn no_first_byte_times_out_at_startup_stage() {
    let harness = Harness::new("silent").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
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
        elapsed >= Duration::from_millis(9900) && elapsed < Duration::from_secs(12),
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
        elapsed >= Duration::from_millis(9900) && elapsed < Duration::from_secs(12),
        "startup timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_initialize_past_first_byte_bound_times_out_at_startup_stage() {
    let harness = Harness::new("delay-init 10500").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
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
        elapsed >= Duration::from_millis(9900) && elapsed < Duration::from_secs(12),
        "first-byte timeout elapsed {elapsed:?}"
    );
}

#[tokio::test]
async fn delayed_first_byte_near_three_seconds_succeeds_for_probe_and_open() {
    let harness = Harness::new("delay-init 3000").await;
    let started = Instant::now();
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect("delayed first byte near 3s must succeed under startup bound");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2800) && elapsed < Duration::from_secs(9),
        "probe first-byte latency outside expected range: {elapsed:?}"
    );
    assert!(report.handshake >= Duration::from_millis(2800));

    let started = Instant::now();
    let session = harness
        .driver
        .open_session(&harness.runtime, &harness.registry, harness.options())
        .await
        .expect("delayed first byte near 3s must succeed for open");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2800) && elapsed < Duration::from_secs(9),
        "open first-byte latency outside expected range: {elapsed:?}"
    );
    session.close().await.expect("close");
}

#[tokio::test]
async fn partial_initialize_frame_times_out_at_initialize_stage() {
    let harness = Harness::new("stall-init").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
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
        refusal.message.contains("first_byte_ms=")
            && refusal.message.contains("initialize_ms=none"),
        "stage timings missing: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(4900) && elapsed < Duration::from_secs(8),
        "initialize timeout elapsed {elapsed:?}"
    );
    assert!(
        !refusal.message.contains("reclaim") && !refusal.message.contains("TIMEOUT:shutdown"),
        "cleanup proof must succeed: {}",
        refusal.message
    );
}

#[tokio::test]
async fn delayed_session_new_times_out_at_session_new_stage() {
    let harness = Harness::new("delay-new 31000").await;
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
        refusal.message.contains("initialize_ms=")
            && refusal.message.contains("session_new_ms=none"),
        "stage timings missing: {}",
        refusal.message
    );
    assert!(
        elapsed >= Duration::from_millis(29_900) && elapsed < Duration::from_secs(35),
        "session/new timeout elapsed {elapsed:?}"
    );
    assert!(
        !refusal.message.contains("reclaim") && !refusal.message.contains("TIMEOUT:shutdown"),
        "cleanup proof must succeed: {}",
        refusal.message
    );
}

#[tokio::test]
async fn delayed_initialize_inside_bound_succeeds() {
    let harness = Harness::new("delay-init 500").await;
    let report = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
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
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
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
            .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
            .await
            .expect_err("malformed frame must fail");
        assert_eq!(refusal.code, Refusal::ProtocolError);
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    let harness = Harness::new("eof").await;
    let started = Instant::now();
    let refusal = harness
        .driver
        .probe(&harness.runtime, &harness.registry, SessionProfile::Agentic)
        .await
        .expect_err("immediate EOF must fail");
    assert_eq!(refusal.code, Refusal::ProtocolError);
    assert!(started.elapsed() < Duration::from_secs(2));
}

fn fixture_env() -> Vec<(String, std::ffi::OsString)> {
    ["FIXTURE_PLAN", "FIXTURE_PID_FILE"]
        .into_iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (key.to_owned(), value)))
        .collect()
}

fn private_probe_env(home: &Path) -> Vec<(String, std::ffi::OsString)> {
    let mut env = fixture_env();
    env.push(("HOME".to_owned(), home.as_os_str().to_owned()));
    env.push((
        "PATH".to_owned(),
        format!(
            "{}:{}:/usr/bin:/bin:/opt/homebrew/bin",
            home.join(".local/bin").display(),
            home.join("bin").display()
        )
        .into(),
    ));
    env.push(("TMPDIR".to_owned(), home.join("tmp").into_os_string()));
    env.push((
        "XDG_CACHE_HOME".to_owned(),
        home.join(".cache").into_os_string(),
    ));
    env.push((
        "XDG_CONFIG_HOME".to_owned(),
        home.join(".config").into_os_string(),
    ));
    env.push((
        "XDG_DATA_HOME".to_owned(),
        home.join(".local/share").into_os_string(),
    ));
    env.push(("LANG".to_owned(), "en_US.UTF-8".into()));
    env.push(("LC_ALL".to_owned(), "en_US.UTF-8".into()));
    env.push(("TERM".to_owned(), "dumb".into()));
    env
}

fn private_home_root() -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("private home root");
    let home = root.path().join("home");
    for dir in [
        "bin",
        ".local/bin",
        ".local/share",
        ".cache",
        ".config",
        "tmp",
    ] {
        fs::create_dir_all(home.join(dir)).expect("private home dir");
    }
    write_rc(&home);
    (root, home)
}

fn host_command(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(command))
        .find(|candidate| candidate.is_file())
}

fn prepare_private_home(command: &str) -> (TempDir, PathBuf) {
    let (root, home) = private_home_root();
    if let Some(host) = host_command(command) {
        let link = home.join(".local/bin").join(command);
        std::os::unix::fs::symlink(host, link).expect("tool symlink");
    }
    (root, home)
}

struct PrivateEnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl PrivateEnvGuard {
    fn set(home: &Path) -> Self {
        const KEYS: [&str; 9] = [
            "HOME",
            "PATH",
            "TMPDIR",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "LANG",
            "LC_ALL",
            "TERM",
        ];
        let saved = KEYS
            .iter()
            .map(|key| (*key, std::env::var_os(key)))
            .collect();
        let path = format!(
            "{}:{}:/usr/bin:/bin:/opt/homebrew/bin",
            home.join(".local/bin").display(),
            home.join("bin").display()
        );
        // SAFETY: callers hold FIXTURE_LOCK while private environment variables are live.
        unsafe {
            std::env::set_var("HOME", home);
            std::env::set_var("PATH", path);
            std::env::set_var("TMPDIR", home.join("tmp"));
            std::env::set_var("XDG_CACHE_HOME", home.join(".cache"));
            std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
            std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
            std::env::set_var("LANG", "en_US.UTF-8");
            std::env::set_var("LC_ALL", "en_US.UTF-8");
            std::env::set_var("TERM", "dumb");
        }
        Self { saved }
    }
}

impl Drop for PrivateEnvGuard {
    fn drop(&mut self) {
        // SAFETY: callers hold FIXTURE_LOCK while private environment variables are restored.
        unsafe {
            for (key, value) in self.saved.drain(..) {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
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
    UntrustedFile,
    ProbeFailed,
}

impl DiagnosisFailure {
    fn as_str(&self) -> &'static str {
        match self {
            Self::NotInstalled => "NOT_INSTALLED",
            Self::UntrustedFile => "UNTRUSTED_FILE",
            Self::ProbeFailed => "PROBE_FAILED",
        }
    }
}

struct DiagnosisTarget {
    registry: RuntimeRegistry,
    runtime: RuntimeHandle,
}

async fn discover_diagnosis_target(
    tool: &str,
    args: &[&str],
    home: &Path,
) -> Result<DiagnosisTarget, DiagnosisFailure> {
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home: home.to_path_buf(),
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let args_json = args
        .iter()
        .map(|arg| format!("\"{arg}\""))
        .collect::<Vec<_>>()
        .join(",");
    let manifest = Manifest::parse(&format!(
        r#"{{"version":2,"entries":[{{"id":"{tool}","command":"{tool}","bindings":[{{"id":"acp","profiles":["agentic"],"transport":{{"acp":{{"args":[{args_json}]}}}}}}]}}]}}"#
    )).expect("diagnosis manifest");
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    let verdict = report
        .candidates
        .into_iter()
        .find_map(|(candidate, verdict)| (candidate == tool).then_some(verdict));
    match verdict {
        Some(Discovered::Verified(runtime)) => Ok(DiagnosisTarget { registry, runtime }),
        Some(Discovered::NotInstalled) | None => Err(DiagnosisFailure::NotInstalled),
        Some(Discovered::UntrustedFile(_)) => Err(DiagnosisFailure::UntrustedFile),
        Some(Discovered::ProbeFailed(_)) => Err(DiagnosisFailure::ProbeFailed),
    }
}

#[derive(Debug)]
struct VersionProbe {
    text: String,
    status: Option<std::process::ExitStatus>,
    proof: Option<agents_hub::supervise::ReclaimProof>,
    elapsed: Duration,
}

impl VersionProbe {
    fn reclaimed(&self) -> bool {
        use agents_hub::supervise::TreeExit;
        self.proof
            .as_ref()
            .is_some_and(|proof| matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly))
    }
}

async fn version_probe(program: &Path) -> VersionProbe {
    let (_root, home) = private_home_root();
    version_probe_in(program, &home).await
}

async fn version_probe_in(program: &Path, home: &Path) -> VersionProbe {
    let started = Instant::now();
    let env = private_probe_env(home);
    let cwd = std::env::temp_dir();
    let args = [std::ffi::OsString::from("--version")];
    let spec = agents_hub::supervise::SpawnSpec {
        program,
        args: &args,
        cwd: &cwd,
        env: &env,
        stdin: agents_hub::supervise::StdioMode::Piped,
        stdout: agents_hub::supervise::StdioMode::Piped,
        stderr: agents_hub::supervise::StdioMode::Null,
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
                    if let agents_hub::supervise::LeaderState::Exited(status) = tree.leader() {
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
                    if let agents_hub::supervise::LeaderState::Exited(status) = tree.leader() {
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
                    reason: agents_hub::supervise::ReclaimReason::Shutdown,
                    abort: AbortObservation::NotRequested,
                    budget: agents_hub::supervise::ReclaimBudget::default(),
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
        if let Some(startup) = self.startup.as_mut()
            && startup.as_mut().poll(cx).is_ready()
        {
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
    let (_root, home) = private_home_root();
    direct_probe_observed_in(program, args, tool, run, &home).await
}

async fn direct_probe_observed_in(
    program: &Path,
    args: &[std::ffi::OsString],
    tool: &str,
    run: &str,
    home: &Path,
) -> (String, Option<u32>, Option<Vec<(u32, String, u32)>>) {
    let started = Instant::now();
    let startup_deadline = started + Duration::from_secs(2);
    let total_deadline = started + Duration::from_secs(10);
    let cwd = home.to_path_buf();
    let trace = Arc::new(DirectTrace {
        result: Mutex::new(DirectResult::default()),
        started,
        first_byte_timed_out: Mutex::new(false),
        observed_eof: Mutex::new(false),
    });
    let env = private_probe_env(home);
    let spec = agents_hub::supervise::SpawnSpec {
        program,
        args,
        cwd: &cwd,
        env: &env,
        stdin: agents_hub::supervise::StdioMode::Piped,
        stdout: agents_hub::supervise::StdioMode::Piped,
        stderr: agents_hub::supervise::StdioMode::Null,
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
                        .send_request(NewSessionRequest::new(cwd.clone()))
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
    } else if let agents_hub::supervise::LeaderState::Exited(status) = tree.leader() {
        if !status.success() {
            "PROBE_FAILED:nonzero-exit".to_owned()
        } else if observed_eof || result.classification.is_empty() {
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
    let observed_group = process_group(tree.id().pgid).ok();
    let shutdown_started = Instant::now();
    let remaining = total_deadline.saturating_duration_since(Instant::now());
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: agents_hub::supervise::ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: agents_hub::supervise::ReclaimBudget {
                term_grace: remaining.saturating_sub(Duration::from_millis(100)),
                kill_grace: remaining.min(Duration::from_millis(100)),
                poll: Duration::from_millis(20),
            },
        })
        .await;

    use agents_hub::supervise::{Cleanup, TreeExit};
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
                permission_mode: PermissionMode::DenyAll,
                ..SessionOptions::new(std::env::temp_dir())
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
                    reason: agents_hub::supervise::ReclaimReason::Shutdown,
                    abort: AbortObservation::NotRequested,
                    budget: agents_hub::supervise::ReclaimBudget {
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
                    if matches!(proof.cleanup, agents_hub::supervise::Cleanup::Done { .. })
                        && matches!(
                            proof.tree_exit,
                            agents_hub::supervise::TreeExit::Gone
                                | agents_hub::supervise::TreeExit::ZombiesOnly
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
async fn diagnosis_rejects_untrusted_candidate() {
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
    let manifest = Manifest::parse(r#"{"version":2,"entries":[{"id":"diagnosis-peer","command":"diagnosis-peer","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#).expect("manifest");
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
    // An embedded NUL survives manifest parsing but makes every shell script
    // argument unspawnable, so all batches fail deterministically instead of
    // racing a zero deadline against a shell that exits cleanly.
    let failing = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"failing-discovery","command":"failing-discovery\u0000","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
    )
    .expect("manifest");
    assert!(
        failing.entries[0]
            .command
            .as_deref()
            .is_some_and(|command| command.ends_with('\0')),
        "embedded NUL survives manifest parsing"
    );
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home: home.clone(),
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&failing, &env, &Supervisor::new(), &registry).await;
    assert_eq!(report.candidates.len(), 1, "{report:#?}");
    assert_eq!(report.candidates[0].0, "failing-discovery\0");
    assert!(
        matches!(report.candidates[0].1, Discovered::ProbeFailed(_)),
        "{report:#?}"
    );
    assert!(
        !marker.exists(),
        "failed discovery must not launch the candidate"
    );

    let absent = Manifest::parse(
        r#"{"version":2,"entries":[{"id":"absent-discovery","command":"absent-discovery","bindings":[{"id":"acp","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
    )
    .expect("manifest");
    let report = Discovery::run(&absent, &env, &Supervisor::new(), &registry).await;
    assert_eq!(report.candidates.len(), 1, "{report:#?}");
    assert_eq!(report.candidates[0].0, "absent-discovery");
    assert!(
        matches!(report.candidates[0].1, Discovered::NotInstalled),
        "{report:#?}"
    );
    assert!(
        !marker.exists(),
        "absent discovery must not launch anything"
    );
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
            "printf '%s' \"$#:$1\" > '{}'\nprintf '%s\\n' \"$1\"\nexit 9",
            args.display()
        ),
        0o755,
    );
    let version = version_probe(&program).await;
    assert_eq!(fs::read_to_string(args).expect("arguments"), "1:--version");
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

fn assert_bounded_handshake_outcome(tool: &str, mode: &str, run: &str, outcome: &str) {
    let bounded_timeout = [
        "TIMEOUT:startup",
        "TIMEOUT:initialize",
        "TIMEOUT:session/new",
    ]
    .iter()
    .any(|stage| outcome.contains(stage));
    // Private HOME has no agy credentials, so session/new honestly reports auth-required.
    let agy_without_credentials =
        tool == "agy" && (outcome == "PROTOCOL_ERROR" || outcome == "PROTOCOL_ERROR:session/new");
    assert!(
        outcome == "OK" || outcome == "timeout" || bounded_timeout || agy_without_credentials,
        "tool={tool} mode={mode} run={run} unexpected bounded outcome: {outcome}"
    );
    assert!(
        !outcome.contains("reclaim=") && !outcome.contains("shutdown"),
        "tool={tool} mode={mode} run={run} reclaim overran: {outcome}"
    );
}

async fn live_probe_tool(tool: &str, args: &[&str]) {
    let (_version_root, version_home) = prepare_private_home(tool);
    let verified = {
        let _env = PrivateEnvGuard::set(&version_home);
        let target = match discover_diagnosis_target(tool, args, &version_home).await {
            Ok(target) => target,
            Err(DiagnosisFailure::NotInstalled) => {
                println!("LIVE tool={tool} result=NOT_INSTALLED");
                return;
            }
            Err(failure) => {
                println!("LIVE tool={tool} result={}", failure.as_str());
                panic!(
                    "tool={tool} discovery failed with {}; only initial NOT_INSTALLED may skip",
                    failure.as_str()
                );
            }
        };
        target
            .registry
            .revalidate(&target.runtime)
            .expect("runtime trust revalidation");
        target
            .registry
            .resolve(&target.runtime)
            .expect("verified runtime")
    };
    let version = version_probe_in(&verified.canonical, &version_home).await;
    println!(
        "LIVE tool={tool} version={:?} version_status={:?} version_ms={} reclaim={:?}",
        version.text,
        version.status,
        version.elapsed.as_millis(),
        version.proof
    );
    for cold in 1..=3 {
        let run = format!("cold{cold}");
        let (_direct_root, direct_home) = prepare_private_home(tool);
        let direct = {
            let _env = PrivateEnvGuard::set(&direct_home);
            match discover_diagnosis_target(tool, args, &direct_home).await {
                Ok(target) => {
                    target
                        .registry
                        .revalidate(&target.runtime)
                        .expect("runtime trust revalidation");
                    let verified = target
                        .registry
                        .resolve(&target.runtime)
                        .expect("verified runtime");
                    let os_args: Vec<std::ffi::OsString> = verified
                        .binding_for_profile(SessionProfile::Agentic)
                        .map(|binding| binding.transport.args())
                        .unwrap_or(&[])
                        .iter()
                        .map(std::ffi::OsString::from)
                        .collect();
                    direct_probe_observed_in(
                        &verified.canonical,
                        &os_args,
                        tool,
                        &run,
                        &direct_home,
                    )
                    .await
                    .0
                }
                Err(failure) => {
                    println!(
                        "LIVE tool={tool} mode=direct run={run} result={}",
                        failure.as_str()
                    );
                    panic!(
                        "tool={tool} verified but direct discovery failed with {}",
                        failure.as_str()
                    );
                }
            }
        };
        let (_supervised_root, supervised_home) = prepare_private_home(tool);
        let supervised = {
            let _env = PrivateEnvGuard::set(&supervised_home);
            match discover_diagnosis_target(tool, args, &supervised_home).await {
                Ok(target) => {
                    target
                        .registry
                        .revalidate(&target.runtime)
                        .expect("runtime trust revalidation");
                    supervised_probe(&target, tool, &run).await
                }
                Err(failure) => {
                    println!(
                        "LIVE tool={tool} mode=supervised run={run} result={}",
                        failure.as_str()
                    );
                    assert_bounded_handshake_outcome(tool, "direct", &run, &direct);
                    panic!(
                        "tool={tool} verified but supervised discovery failed with {}",
                        failure.as_str()
                    );
                }
            }
        };
        assert_bounded_handshake_outcome(tool, "direct", &run, &direct);
        assert_bounded_handshake_outcome(tool, "supervised", &run, &supervised);
        println!(
            "LIVE tool={tool} mode=comparison run={run} direct={direct} supervised={supervised}"
        );
    }
}

#[tokio::test]
#[ignore = "live local no-prompt handshake probe; run with --ignored --nocapture"]
async fn live_opencode_and_agy_cold_handshake_diagnosis() {
    let _guard = fixture_lock();
    live_probe_tool("opencode", &["acp"]).await;
    live_probe_tool("agy", &["acp", "--process-per-session"]).await;
}
