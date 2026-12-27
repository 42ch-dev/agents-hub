use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv, ShellAnswer};
use agents_hub::manifest::Manifest;
use agents_hub::{
    Capabilities, CapabilitySupport, Destination, Driver, DriverId, FrameSink, McpServer,
    McpTransport, PermissionMode, ProbeReport, ProfileBinding, PureReasoning, PureReasoningSupport,
    Refusal, Refused, RuntimeHandle, RuntimeRegistry, Sdk, Session, SessionOptions, SessionProfile,
    StopReason, StructuredShotTask, Transport, TurnFrame, TurnOutcome, TurnRequest,
    VerifiedRuntime,
};
use agents_hub_dev::supervise::{
    AbortObservation, Cleanup, LeaderExit, ProcessTree, ReclaimBudget, ReclaimClass, ReclaimProof,
    ReclaimReason, ReclaimRequest, SpawnSpec, StdioMode, Supervisor, TreeExit,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::{
    ActiveDriver, CheckName, CheckResult, CheckStatus, ConformanceConfig, ConformanceReport,
    FixtureKind, ReclaimProofReport, Suite,
};

const CANARY: &str = "conformance_canary_do_not_emit";

pub(crate) async fn run_suite(suite: Suite) -> ConformanceReport {
    let mut results = Vec::with_capacity(CheckName::ALL.len());
    let mut last_proof: Option<ReclaimProof> = None;
    for name in CheckName::ALL {
        let outcome = match name {
            CheckName::Discovery => check_discovery(&suite).await,
            CheckName::Probe => check_probe(&suite).await,
            CheckName::Streaming => check_streaming(&suite).await,
            CheckName::Cancel => check_cancel(&suite).await,
            CheckName::Timeout => check_timeout(&suite).await,
            CheckName::ForceKillZeroOrphan => check_force_kill_zero_orphan(&suite).await,
            CheckName::ZeroToolSeal => check_zero_tool_seal(&suite).await,
            CheckName::McpInjection => check_mcp_injection(&suite).await,
        };
        if let Some(proof) = outcome.proof {
            last_proof = Some(proof);
        }
        results.push(outcome.result);
    }
    let reclaim = last_proof
        .as_ref()
        .map(ReclaimProofReport::project)
        .unwrap_or_else(ReclaimProofReport::unverified);
    ConformanceReport { results, reclaim }
}

struct CheckOutcome {
    result: CheckResult,
    proof: Option<ReclaimProof>,
}

impl CheckOutcome {
    fn pass(name: CheckName, evidence: Vec<String>, proof: Option<ReclaimProof>) -> Self {
        Self {
            result: CheckResult {
                name,
                status: CheckStatus::Pass,
                evidence,
            },
            proof,
        }
    }

    fn fail(name: CheckName, code: Refusal, evidence: Vec<String>) -> Self {
        Self {
            result: CheckResult {
                name,
                status: CheckStatus::Fail { code },
                evidence,
            },
            proof: None,
        }
    }

    fn fail_with_proof(
        name: CheckName,
        code: Refusal,
        evidence: Vec<String>,
        proof: Option<ReclaimProof>,
    ) -> Self {
        Self {
            result: CheckResult {
                name,
                status: CheckStatus::Fail { code },
                evidence,
            },
            proof,
        }
    }

    fn skip(name: CheckName, reason: &str) -> Self {
        Self {
            result: CheckResult {
                name,
                status: CheckStatus::Skip {
                    reason: reason.to_owned(),
                },
                evidence: vec![reason.to_owned()],
            },
            proof: None,
        }
    }
}

fn fixture_protocol(fixture: FixtureKind) -> &'static str {
    match fixture {
        FixtureKind::Acp => "acp",
        FixtureKind::Codex => "codex",
        FixtureKind::Claude => "claude",
        FixtureKind::Dsh => "dsh",
        FixtureKind::OmpRpc => "omp-rpc",
        FixtureKind::PiRpc => "pi-rpc",
        FixtureKind::OmpStructuredShot => "omp-structured-shot",
    }
}

fn driver_name(driver: DriverId) -> &'static str {
    match driver {
        DriverId::Acp => "acp",
        DriverId::Codex => "codex",
        DriverId::Claude => "claude",
        DriverId::Dsh => "dsh",
        DriverId::OmpRpc => "omp_rpc",
        DriverId::OmpStructuredShot => "omp_structured_shot",
        DriverId::PiRpc => "pi_rpc",
        _ => "unknown",
    }
}

fn fixture_name(fixture: FixtureKind) -> &'static str {
    match fixture {
        FixtureKind::Acp => "acp",
        FixtureKind::Codex => "codex",
        FixtureKind::Claude => "claude",
        FixtureKind::Dsh => "dsh",
        FixtureKind::OmpRpc => "omp-rpc",
        FixtureKind::PiRpc => "pi-rpc",
        FixtureKind::OmpStructuredShot => "omp-structured-shot",
    }
}

fn fixture_profile(fixture: FixtureKind) -> SessionProfile {
    match fixture {
        FixtureKind::OmpRpc => SessionProfile::PureReasoning,
        FixtureKind::OmpStructuredShot => SessionProfile::StructuredShot,
        _ => SessionProfile::Agentic,
    }
}

fn sub_suite(
    suite: &Suite,
    fixture: FixtureKind,
    driver: ActiveDriver,
    deadline: Duration,
) -> Suite {
    Suite {
        config: ConformanceConfig {
            fixture,
            driver: match fixture {
                FixtureKind::Acp => DriverId::Acp,
                FixtureKind::Codex => DriverId::Codex,
                FixtureKind::Claude => DriverId::Claude,
                FixtureKind::Dsh => DriverId::Dsh,
                FixtureKind::OmpRpc => DriverId::OmpRpc,
                FixtureKind::PiRpc => DriverId::PiRpc,
                FixtureKind::OmpStructuredShot => DriverId::OmpStructuredShot,
            },
            stream_frames: suite.config.stream_frames,
            deadline,
        },
        driver,
        binary: suite.binary.clone(),
    }
}

fn build_runtime(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
) -> Result<(RuntimeHandle, RuntimeRegistry), Refusal> {
    let prompt_count = temp
        .path()
        .join("prompt-count")
        .to_string_lossy()
        .into_owned();
    let mut args = vec![
        "--internal-fixture".to_owned(),
        fixture_protocol(suite.config.fixture).to_owned(),
        "--plan".to_owned(),
        plan.to_owned(),
        "--prompt-count-file".to_owned(),
        prompt_count.clone(),
    ];
    for (flag, value) in extra {
        args.push((*flag).to_owned());
        args.push((*value).to_owned());
    }
    let profile = fixture_profile(suite.config.fixture);
    let transport = match suite.config.fixture {
        FixtureKind::Acp => Transport::Acp { args: args.clone() },
        FixtureKind::Codex => Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: args.clone(),
        },
        FixtureKind::Claude => Transport::NativeSdk {
            sdk: Sdk::Claude,
            args: Vec::new(),
        },
        FixtureKind::Dsh => Transport::NativeSdk {
            sdk: Sdk::Dsh,
            args: Vec::new(),
        },
        FixtureKind::OmpRpc => {
            let scenario = fs::read_to_string(temp.path().join("fixture-scenario"))
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| match plan {
                    "cancel" => "cancel".to_owned(),
                    "hang" | "timeout" => "timeout-result".to_owned(),
                    _ => "positive".to_owned(),
                });
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: vec![
                    "--plan".to_owned(),
                    scenario,
                    "--prompt-count-file".to_owned(),
                    prompt_count,
                ],
            }
        }
        FixtureKind::PiRpc => Transport::Rpc {
            protocol: "pi-rpc".to_owned(),
            args: Vec::new(),
        },
        FixtureKind::OmpStructuredShot => Transport::Headless {
            protocol: "omp-headless".to_owned(),
            args: Vec::new(),
        },
    };
    let verified = VerifiedRuntime::verify(
        format!("conformance-{}", fixture_protocol(suite.config.fixture)),
        vec![ProfileBinding::new(
            profile.as_str().to_owned(),
            vec![profile],
            transport,
        )],
        None,
        &suite.binary,
    )
    .map_err(|error| error.code)?;
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(verified);
    Ok((handle, registry))
}

fn write_fixture_scenario(
    fixture: FixtureKind,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
) -> Result<(), Refusal> {
    let stream_scenario = || {
        let frames = extra
            .iter()
            .find_map(|(flag, value)| (*flag == "--frames").then_some(*value))
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(4);
        format!("stream-{frames}")
    };
    let scenario = match fixture {
        FixtureKind::Dsh => match plan {
            "stream" => stream_scenario(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "silent-after-receipt".to_owned(),
            "basic" => "positive".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::OmpRpc => match plan {
            "stream" | "basic" => "positive".to_owned(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "timeout-result".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::Claude | FixtureKind::PiRpc => match plan {
            "stream" => stream_scenario(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "timeout".to_owned(),
            "basic" => "basic".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::OmpStructuredShot => match plan {
            "stream" | "basic" => "success".to_owned(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "hang".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::Acp | FixtureKind::Codex => return Ok(()),
    };
    fs::write(temp.path().join("fixture-scenario"), scenario).map_err(|_| Refusal::Internal)
}

async fn open_fixture(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
) -> Result<Box<dyn Session>, Refusal> {
    write_fixture_scenario(suite.config.fixture, plan, temp, extra)?;
    let (runtime, registry) = build_runtime(suite, plan, temp, extra)?;
    open_driver(suite, &runtime, &registry, temp).await
}

async fn open_scenario(
    suite: &Suite,
    scenario: &str,
    temp: &TempDir,
) -> Result<Box<dyn Session>, Refusal> {
    fs::write(temp.path().join("fixture-scenario"), scenario).map_err(|_| Refusal::Internal)?;
    let (runtime, registry) = build_runtime(suite, "basic", temp, &[])?;
    open_driver(suite, &runtime, &registry, temp).await
}

async fn open_driver(
    suite: &Suite,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    temp: &TempDir,
) -> Result<Box<dyn Session>, Refusal> {
    suite
        .driver
        .open(
            runtime,
            registry,
            SessionOptions::new(temp.path().to_path_buf())
                .with_profile(fixture_profile(suite.config.fixture))
                .with_permission_mode(PermissionMode::DenyAll)
                .with_timeout(Some(suite.config.deadline)),
        )
        .await
        .map_err(|error| error.code)
}

fn turn_request(fixture: FixtureKind, prompt: &str) -> Result<TurnRequest, Refusal> {
    match fixture {
        FixtureKind::OmpRpc => {
            let payload =
                serde_json::to_string(&json!({"prompt": prompt})).map_err(|_| Refusal::Internal)?;
            let pure =
                PureReasoning::new(fixture_destination(), payload, json!({"type": "object"}))
                    .map_err(|error| error.code)?;
            Ok(TurnRequest::PureReasoning(pure))
        }
        FixtureKind::OmpStructuredShot => Ok(TurnRequest::StructuredShot(StructuredShotTask::new(
            prompt.to_owned(),
            json!({"type": "object"}),
        ))),
        _ => Ok(TurnRequest::Agentic {
            prompt: prompt.to_owned(),
        }),
    }
}

fn close_bound(config: &ConformanceConfig) -> Duration {
    config.deadline.max(Duration::from_secs(5))
}

fn first_frame_bound(config: &ConformanceConfig) -> Duration {
    config.deadline.max(Duration::from_secs(2))
}

async fn close_session(session: &dyn Session, bound: Duration) -> Result<ReclaimProof, Refusal> {
    match timeout(bound, session.close()).await {
        Ok(Ok(proof)) => Ok(proof),
        Ok(Err(error)) => Err(error.code),
        Err(_) => Err(Refusal::Timeout),
    }
}

fn prompt_count(temp: &TempDir) -> usize {
    fs::read_to_string(temp.path().join("prompt-count"))
        .map(|text| text.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
}

#[derive(Clone)]
struct RecordingSink {
    frames: Arc<Mutex<Vec<TurnFrame>>>,
    first_tx: Option<mpsc::UnboundedSender<()>>,
}

impl RecordingSink {
    fn collector() -> Self {
        Self {
            frames: Arc::new(Mutex::new(Vec::new())),
            first_tx: None,
        }
    }

    fn with_signal() -> (Self, mpsc::UnboundedReceiver<()>) {
        let (first_tx, first_rx) = mpsc::unbounded_channel();
        (
            Self {
                frames: Arc::new(Mutex::new(Vec::new())),
                first_tx: Some(first_tx),
            },
            first_rx,
        )
    }

    fn frames(&self) -> Vec<TurnFrame> {
        self.frames
            .lock()
            .map(|frames| frames.clone())
            .unwrap_or_default()
    }
}

impl FrameSink for RecordingSink {
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
        let first = match self.frames.lock() {
            Ok(mut frames) => {
                let first = frames.is_empty();
                frames.push(frame);
                first
            }
            Err(_) => return Err(Refusal::Internal.into()),
        };
        if first && let Some(tx) = &self.first_tx {
            let _ = tx.send(());
        }
        Ok(())
    }
}

fn spawn_turn(
    session: Arc<dyn Session>,
    request: TurnRequest,
    mut sink: RecordingSink,
) -> JoinHandle<Result<TurnOutcome, Refused>> {
    tokio::spawn(async move {
        let sink_ref: &mut dyn FrameSink = &mut sink;
        session.turn(request, sink_ref).await
    })
}

fn combine_after_close(
    name: CheckName,
    pipeline: Result<Vec<String>, Refusal>,
    close: Result<ReclaimProof, Refusal>,
) -> CheckOutcome {
    match (pipeline, close) {
        (Ok(mut evidence), Ok(proof)) => {
            evidence.push("close=reclaimed".to_owned());
            CheckOutcome::pass(name, evidence, Some(proof))
        }
        (Ok(mut evidence), Err(code)) => {
            evidence.push(format!("close={}", code.as_str()));
            CheckOutcome::fail(name, code, evidence)
        }
        (Err(code), Ok(proof)) => CheckOutcome::fail_with_proof(
            name,
            code,
            vec![format!("failure={}", code.as_str())],
            Some(proof),
        ),
        (Err(code), Err(_)) => {
            CheckOutcome::fail(name, code, vec![format!("failure={}", code.as_str())])
        }
    }
}

async fn check_discovery(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Discovery;
    let result = discover_fixture_buckets(suite).await;
    match result {
        Ok(evidence) => CheckOutcome::pass(name, evidence, None),
        Err(code) => CheckOutcome::fail(name, code, vec![format!("failure={}", code.as_str())]),
    }
}

async fn discover_fixture_buckets(suite: &Suite) -> Result<Vec<String>, Refusal> {
    let started = Instant::now();
    let temp = tempfile::tempdir().map_err(|_| Refusal::Internal)?;
    let home = temp.path().join("home");
    let bin = home.join("bin");
    fs::create_dir_all(&bin).map_err(|_| Refusal::Internal)?;
    write_rc_files(&home).map_err(|_| Refusal::Internal)?;
    let trusted = bin.join(fixture_command_file("conf-tool"));
    fs::copy(&suite.binary, &trusted).map_err(|_| Refusal::Internal)?;
    set_fixture_permissions(&trusted, 0o755).map_err(|_| Refusal::Internal)?;
    let untrusted = bin.join(fixture_command_file("conf-untrusted"));
    fs::copy(&suite.binary, &untrusted).map_err(|_| Refusal::Internal)?;
    set_fixture_permissions(&untrusted, 0o777).map_err(|_| Refusal::Internal)?;
    let manifest = Manifest::parse(
        r#"{"version":2,"entries":[
            {"id":"alias-target","command":"conf-tool","aliases":["conf-alias"],"bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]},
            {"id":"absent-tool","command":"conf-absent","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]},
            {"id":"untrusted-tool","command":"conf-untrusted","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}
        ]}"#,
    )
    .map_err(|_| Refusal::InvalidInput)?;
    let alias = manifest
        .normalize(" CONF-ALIAS ")
        .ok_or(Refusal::ProtocolError)?;
    let command = manifest
        .normalize("conf-tool")
        .ok_or(Refusal::ProtocolError)?;
    if alias.id != "alias-target" || command.id != alias.id {
        return Err(Refusal::ProtocolError);
    }
    let uid = home_uid(&home);
    let env = ProbeEnv::new(
        probe_shell(),
        home,
        uid,
        Duration::from_secs(5),
        HashMap::new(),
    );
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &env, &registry).await;
    let clean_batches = report
        .answers
        .iter()
        .filter(|answer| matches!(answer, ShellAnswer::Clean(_)))
        .count();
    let mut verified = 0usize;
    let mut absent = 0usize;
    let mut untrusted_count = 0usize;
    let mut probe_failed = 0usize;
    for (command, verdict) in &report.candidates {
        match (command.as_str(), verdict) {
            ("conf-tool", Discovered::Verified(_)) => verified += 1,
            ("conf-absent", Discovered::NotInstalled) => absent += 1,
            ("conf-untrusted", Discovered::UntrustedFile(_)) => untrusted_count += 1,
            (_, Discovered::ProbeFailed(_)) => probe_failed += 1,
            _ => {}
        }
    }
    let evidence = vec![
        "alias=canonical".to_owned(),
        format!("verified={verified}"),
        format!("not_installed={absent}"),
        format!("untrusted={untrusted_count}"),
        format!("probe_failed={probe_failed}"),
        format!("clean_batches={clean_batches}"),
        format!("elapsed_ms={}", started.elapsed().as_millis()),
    ];
    if clean_batches == 0 {
        return Err(Refusal::ProbeFailed);
    }
    if verified != 1 {
        return Err(Refusal::ProbeFailed);
    }
    if absent != 1 {
        return Err(Refusal::NotInstalled);
    }
    if untrusted_count != 1 {
        return Err(Refusal::UntrustedFile);
    }
    Ok(evidence)
}

fn write_rc_files(home: &Path) -> std::io::Result<()> {
    let posix = "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n";
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        fs::write(home.join(name), posix)?;
    }
    let fish = home.join(".config/fish");
    fs::create_dir_all(&fish)?;
    fs::write(
        fish.join("config.fish"),
        "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
    )
}

fn fixture_command_file(command: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(format!("{command}.exe"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(command)
    }
}

fn probe_shell() -> PathBuf {
    #[cfg(unix)]
    {
        PathBuf::from("/bin/zsh")
    }
    #[cfg(not(unix))]
    {
        PathBuf::from("cmd.exe")
    }
}

#[cfg(unix)]
fn home_uid(home: &Path) -> u32 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(home)
        .map(|metadata| metadata.uid())
        .unwrap_or(0)
}

#[cfg(not(unix))]
fn home_uid(_home: &Path) -> u32 {
    0
}

#[cfg(unix)]
fn set_fixture_permissions(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

// Windows trust checks the NTFS DACL: the inherited temp-directory ACL is
// trusted, and granting Everyone write makes the file fail the trust rules.
#[cfg(windows)]
fn set_fixture_permissions(path: &Path, mode: u32) -> std::io::Result<()> {
    if mode & 0o002 == 0 {
        return Ok(());
    }
    let status = Command::new("icacls")
        .arg(path)
        .args(["/grant", "*S-1-1-0:(W)"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("icacls failed: {status}")))
    }
}

#[cfg(not(any(unix, windows)))]
fn set_fixture_permissions(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

fn capabilities_summary(capabilities: &Capabilities) -> String {
    let mut names = Vec::new();
    for (name, value) in [
        ("streaming", capabilities.streaming),
        ("cancel", capabilities.cancel),
        ("permission_policy", capabilities.permission_policy),
        ("mcp_injection", capabilities.mcp_injection),
        ("resume", capabilities.resume),
    ] {
        if value {
            names.push(name);
        }
    }
    names.join(",")
}

async fn check_probe(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Probe;
    let result = probe_fixture(suite).await;
    match result {
        Ok(evidence) => CheckOutcome::pass(name, evidence, None),
        Err(code) => CheckOutcome::fail(name, code, vec![format!("failure={}", code.as_str())]),
    }
}

async fn probe_fixture(suite: &Suite) -> Result<Vec<String>, Refusal> {
    let temp = tempfile::tempdir().map_err(|_| Refusal::Internal)?;
    let (runtime, registry) = build_runtime(suite, "basic", &temp, &[])?;
    let started = Instant::now();
    let declared = suite.driver.declared();
    let profile = fixture_profile(suite.config.fixture);
    let report = suite
        .driver
        .probe_binding(&runtime, &registry, profile, Some(profile.as_str()))
        .await
        .map_err(|error| error.code)?;
    if report.driver != suite.config.driver {
        return Err(Refusal::ProtocolError);
    }
    if report.runtime != runtime {
        return Err(Refusal::ProtocolError);
    }
    if report.profile != profile {
        return Err(Refusal::ProtocolError);
    }
    if report.structured_shot_support != suite.driver.structured_shot_support() {
        return Err(Refusal::ProtocolError);
    }
    if declared.narrow(report.negotiated) != report.negotiated {
        return Err(Refusal::ProtocolError);
    }
    let prompts = prompt_count(&temp);
    if prompts != 0 {
        return Err(Refusal::ProtocolError);
    }
    Ok(vec![
        format!("driver={}", driver_name(report.driver)),
        format!("handshake_ms={}", started.elapsed().as_millis()),
        format!("host_auth={}", report.host_auth.as_str()),
        format!("negotiated={}", capabilities_summary(&report.negotiated)),
        format!("declared={}", capabilities_summary(&declared)),
        format!("prompt_writes={prompts}"),
    ])
}

async fn check_streaming(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Streaming;
    let frames = suite.config.stream_frames;
    if !matches!(
        suite.config.fixture,
        FixtureKind::OmpRpc | FixtureKind::OmpStructuredShot
    ) && !(4..=4096).contains(&frames)
    {
        return CheckOutcome::fail(
            name,
            Refusal::InvalidInput,
            vec!["stream_frames_out_of_range".to_owned()],
        );
    }
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let frames_arg = frames.to_string();
    let session = match open_fixture(suite, "stream", &temp, &[("--frames", &frames_arg)]).await {
        Ok(session) => session,
        Err(code) => {
            return CheckOutcome::fail(name, code, vec![format!("open={}", code.as_str())]);
        }
    };
    let pipeline = stream_pipeline(suite, session.as_ref(), &temp, frames as usize).await;
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    combine_after_close(name, pipeline, close)
}

async fn stream_pipeline(
    suite: &Suite,
    session: &dyn Session,
    temp: &TempDir,
    frames: usize,
) -> Result<Vec<String>, Refusal> {
    let mut sink = RecordingSink::collector();
    let sink_ref: &mut dyn FrameSink = &mut sink;
    let request = turn_request(suite.config.fixture, "stream")?;
    let outcome = session
        .turn(request, sink_ref)
        .await
        .map_err(|error| error.code)?;
    if outcome.stop != StopReason::EndTurn {
        return Err(Refusal::ProtocolError);
    }
    let observed = sink.frames();
    if matches!(
        suite.config.fixture,
        FixtureKind::OmpRpc | FixtureKind::OmpStructuredShot
    ) {
        let expected_frame = match (&suite.config.fixture, observed.as_slice()) {
            (FixtureKind::OmpRpc, [TurnFrame::Text { delta }]) => delta == "assistant-ok",
            (FixtureKind::OmpStructuredShot, [TurnFrame::Text { delta }]) => {
                serde_json::from_str::<serde_json::Value>(delta)
                    .is_ok_and(|value| value == json!({"answer": "structured-ok"}))
            }
            _ => false,
        };
        if !expected_frame {
            return Err(Refusal::ProtocolError);
        }
        let serialized = serde_json::to_string(&observed).map_err(|_| Refusal::Internal)?;
        let path_text = temp.path().to_string_lossy();
        if serialized.contains(CANARY) || serialized.contains(path_text.as_ref()) {
            return Err(Refusal::ProtocolError);
        }
        let prompts = prompt_count(temp);
        if prompts != 1 {
            return Err(Refusal::ProtocolError);
        }
        return Ok(vec![
            format!("fixture={}", fixture_name(suite.config.fixture)),
            "frames=1".to_owned(),
            "ordered=true".to_owned(),
            "contiguous=true".to_owned(),
            "kinds=text".to_owned(),
            "outcome=end_turn".to_owned(),
            "canary_absent=true".to_owned(),
            "paths_absent=true".to_owned(),
            format!("prompt_writes={prompts}"),
        ]);
    }
    if observed.len() != frames {
        return Err(Refusal::ProtocolError);
    }
    let expected_kinds = expected_stream_kinds(suite.config.fixture, frames);
    for (index, (frame, expected)) in observed.iter().zip(expected_kinds.iter()).enumerate() {
        if !frame_matches(suite.config.fixture, index, frame, expected) {
            return Err(Refusal::ProtocolError);
        }
    }
    let serialized = serde_json::to_string(&observed).map_err(|_| Refusal::Internal)?;
    let path_text = temp.path().to_string_lossy();
    if serialized.contains(CANARY) || serialized.contains(path_text.as_ref()) {
        return Err(Refusal::ProtocolError);
    }
    let prompts = prompt_count(temp);
    if prompts != 1 {
        return Err(Refusal::ProtocolError);
    }
    let kinds = expected_kinds.join(",");
    Ok(vec![
        format!("frames={}", observed.len()),
        "ordered=true".to_owned(),
        "contiguous=true".to_owned(),
        format!("kinds={kinds}"),
        "outcome=end_turn".to_owned(),
        "canary_absent=true".to_owned(),
        "paths_absent=true".to_owned(),
        format!("prompt_writes={prompts}"),
    ])
}

fn expected_stream_kinds(fixture: FixtureKind, frames: usize) -> Vec<&'static str> {
    let cycle: &[&str] = match fixture {
        FixtureKind::Acp => &["text", "thought", "tool_call", "plan"],
        FixtureKind::PiRpc => &["text", "thought"],
        FixtureKind::Codex | FixtureKind::Claude | FixtureKind::Dsh | FixtureKind::OmpRpc => {
            &["text", "thought", "tool_call", "tool_call_update"]
        }
        FixtureKind::OmpStructuredShot => &["text"],
    };
    (0..frames)
        .map(|index| cycle[index % cycle.len()])
        .collect()
}

fn frame_matches(fixture: FixtureKind, index: usize, frame: &TurnFrame, expected: &str) -> bool {
    match (expected, frame) {
        ("text", TurnFrame::Text { delta }) => *delta == format!("text-{index}"),
        ("thought", TurnFrame::Thought { delta }) => *delta == format!("thought-{index}"),
        ("tool_call", TurnFrame::ToolCall { id, name, input }) => match fixture {
            FixtureKind::Acp => {
                *id == format!("call-{index}")
                    && name == "fixture.tool"
                    && *input == json!({"key": "value"})
            }
            _ => {
                *id == format!("call-{index}")
                    && name == "commandExecution"
                    && *input == json!({"command": "fixture-command"})
            }
        },
        ("plan", TurnFrame::Plan { text }) => text == "running",
        ("tool_call_update", TurnFrame::ToolCallUpdate { id, output, .. }) => {
            *id == format!("call-{}", index.saturating_sub(1)) && output == "done"
        }
        _ => false,
    }
}

async fn check_cancel(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Cancel;
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let session = match open_fixture(suite, "cancel", &temp, &[]).await {
        Ok(session) => Arc::<dyn Session>::from(session),
        Err(code) => {
            return CheckOutcome::fail(name, code, vec![format!("open={}", code.as_str())]);
        }
    };
    if matches!(
        suite.config.fixture,
        FixtureKind::OmpRpc | FixtureKind::OmpStructuredShot
    ) {
        return cancel_quiet_fixture(suite, name, session, &temp).await;
    }
    let request = match turn_request(suite.config.fixture, "cancel") {
        Ok(request) => request,
        Err(code) => {
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            return CheckOutcome::fail(name, code, vec![format!("request={}", code.as_str())]);
        }
    };
    let (sink, mut first_rx) = RecordingSink::with_signal();
    let mut task = spawn_turn(session.clone(), request, sink.clone());
    let bound = first_frame_bound(&suite.config);
    let pipeline = async {
        let first = timeout(bound, first_rx.recv())
            .await
            .map_err(|_| Refusal::Timeout)?;
        if first.is_none() {
            return Err(Refusal::ProtocolError);
        }
        let cancel_started = Instant::now();
        match timeout(bound, session.cancel()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(error.code),
            Err(_) => return Err(Refusal::Timeout),
        }
        let joined = timeout(bound, &mut task)
            .await
            .map_err(|_| Refusal::Timeout)?
            .map_err(|_| Refusal::Internal)?;
        let outcome = joined.map_err(|error| error.code)?;
        if outcome.stop != StopReason::Cancelled {
            return Err(Refusal::ProtocolError);
        }
        let frames = sink.frames();
        if frames.len() != 1
            || !matches!(&frames[0], TurnFrame::Text { delta } if delta == "cancel-ready")
        {
            return Err(Refusal::ProtocolError);
        }
        let prompts = prompt_count(&temp);
        if prompts != 1 {
            return Err(Refusal::ProtocolError);
        }
        Ok(vec![
            format!("cancel_ms={}", cancel_started.elapsed().as_millis()),
            format!("frames={}", frames.len()),
            "outcome=cancelled".to_owned(),
            "outcomes=1".to_owned(),
            format!("prompt_writes={prompts}"),
        ])
    }
    .await;
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    task.abort();
    combine_after_close(name, pipeline, close)
}

async fn cancel_quiet_fixture(
    suite: &Suite,
    name: CheckName,
    session: Arc<dyn Session>,
    temp: &TempDir,
) -> CheckOutcome {
    let fixture = suite.config.fixture;
    let request = match turn_request(fixture, "cancel") {
        Ok(request) => request,
        Err(code) => {
            let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
            return match close {
                Ok(proof) => CheckOutcome::fail_with_proof(
                    name,
                    code,
                    vec![format!("request={}", code.as_str())],
                    Some(proof),
                ),
                Err(_) => {
                    CheckOutcome::fail(name, code, vec![format!("request={}", code.as_str())])
                }
            };
        }
    };
    let mut task = spawn_turn(session.clone(), request, RecordingSink::collector());
    let bound = first_frame_bound(&suite.config);
    let pipeline = async {
        let wait_started = Instant::now();
        loop {
            if prompt_count(temp) >= 1 {
                break;
            }
            if wait_started.elapsed() >= bound {
                return Err(Refusal::Timeout);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let cancel_started = Instant::now();
        match timeout(bound, session.cancel()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(error.code),
            Err(_) => return Err(Refusal::Timeout),
        }
        let joined = timeout(bound, &mut task)
            .await
            .map_err(|_| Refusal::Timeout)?
            .map_err(|_| Refusal::Internal)?;
        match (fixture, joined) {
            (FixtureKind::OmpRpc, Err(error)) if error.code == Refusal::Cancelled => {}
            (FixtureKind::OmpStructuredShot, Ok(outcome))
                if outcome.stop == StopReason::Cancelled => {}
            _ => return Err(Refusal::ProtocolError),
        }
        let prompts = prompt_count(temp);
        if prompts != 1 {
            return Err(Refusal::ProtocolError);
        }
        Ok(vec![
            format!("cancel_ms={}", cancel_started.elapsed().as_millis()),
            "frames=0".to_owned(),
            "outcome=cancelled".to_owned(),
            "outcomes=1".to_owned(),
            format!("prompt_writes={prompts}"),
        ])
    }
    .await;
    task.abort();
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    combine_after_close(name, pipeline, close)
}

enum TimeoutProbe {
    TimedOut(Duration),
    OuterExpired,
    Refused(Refusal),
    Completed(StopReason),
}

async fn probe_turn_deadline<F>(outer_bound: Duration, turn: F) -> TimeoutProbe
where
    F: Future<Output = Result<TurnOutcome, Refused>>,
{
    let started = Instant::now();
    match timeout(outer_bound, turn).await {
        Err(_) => TimeoutProbe::OuterExpired,
        Ok(Ok(outcome)) => TimeoutProbe::Completed(outcome.stop),
        Ok(Err(error)) if error.code == Refusal::Timeout => {
            TimeoutProbe::TimedOut(started.elapsed())
        }
        Ok(Err(error)) => TimeoutProbe::Refused(error.code),
    }
}

fn judge_timeout(
    deadline: Duration,
    probe: TimeoutProbe,
    prompts: usize,
) -> Result<Vec<String>, (Refusal, Vec<String>)> {
    match probe {
        TimeoutProbe::TimedOut(elapsed) => {
            if elapsed < deadline {
                return Err((
                    Refusal::ProtocolError,
                    vec![format!(
                        "timed_refusal_too_early=true; elapsed_ms={}; deadline_ms={}",
                        elapsed.as_millis(),
                        deadline.as_millis()
                    )],
                ));
            }
            if prompts != 1 {
                return Err((
                    Refusal::ProtocolError,
                    vec![format!("prompt_writes={prompts}; expected=1")],
                ));
            }
            Ok(vec![
                format!("deadline_ms={}", deadline.as_millis()),
                format!("elapsed_ms={}", elapsed.as_millis()),
                "timeout_code=TIMEOUT".to_owned(),
                format!("prompt_writes={prompts}"),
                "prompt_retries=0".to_owned(),
                "outer_watchdog=not_expired".to_owned(),
            ])
        }
        TimeoutProbe::OuterExpired => Err((
            Refusal::ProtocolError,
            vec![
                "outer_watchdog=expired; driver_refusal=none".to_owned(),
                format!("prompt_writes={prompts}"),
            ],
        )),
        TimeoutProbe::Refused(code) => Err((
            code,
            vec![
                format!("unexpected_refusal={}", code.as_str()),
                format!("prompt_writes={prompts}"),
            ],
        )),
        TimeoutProbe::Completed(stop) => Err((
            Refusal::ProtocolError,
            vec![
                format!("unexpected_outcome={stop:?}"),
                format!("prompt_writes={prompts}"),
            ],
        )),
    }
}

fn timeout_target(suite: &Suite) -> Result<Suite, &'static str> {
    let deadline = suite.config.deadline;
    match suite.config.fixture {
        FixtureKind::Acp => {
            #[cfg(feature = "acp")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::Acp,
                    ActiveDriver::Acp(agents_hub::AcpDriver::new()),
                    deadline,
                ))
            }
            #[cfg(not(feature = "acp"))]
            {
                Err("driver feature disabled: acp")
            }
        }
        FixtureKind::Codex => {
            #[cfg(feature = "codex")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::Codex,
                    ActiveDriver::Codex(agents_hub::CodexDriver),
                    deadline,
                ))
            }
            #[cfg(not(feature = "codex"))]
            {
                Err("driver feature disabled: codex")
            }
        }
        FixtureKind::Claude => {
            #[cfg(feature = "claude")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::Claude,
                    ActiveDriver::Claude(agents_hub::ClaudeDriver),
                    deadline,
                ))
            }
            #[cfg(not(feature = "claude"))]
            {
                Err("driver feature disabled: claude")
            }
        }
        FixtureKind::Dsh => {
            #[cfg(feature = "dsh")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::Dsh,
                    ActiveDriver::Dsh(agents_hub::DshDriver::with_timeouts(
                        agents_hub::DshTimeouts::new(deadline),
                    )),
                    deadline,
                ))
            }
            #[cfg(not(feature = "dsh"))]
            {
                Err("driver feature disabled: dsh")
            }
        }
        FixtureKind::OmpRpc => {
            #[cfg(feature = "omp-rpc")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::OmpRpc,
                    ActiveDriver::OmpRpc(agents_hub::OmpRpcDriver::with_timeouts(
                        agents_hub::OmpRpcTimeouts::new(
                            Duration::from_secs(5),
                            Duration::from_secs(5),
                        ),
                    )),
                    deadline,
                ))
            }
            #[cfg(not(feature = "omp-rpc"))]
            {
                Err("driver feature disabled: omp-rpc")
            }
        }
        FixtureKind::PiRpc => {
            #[cfg(feature = "pi-rpc")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::PiRpc,
                    ActiveDriver::PiRpc(agents_hub::PiRpcDriver::new()),
                    deadline,
                ))
            }
            #[cfg(not(feature = "pi-rpc"))]
            {
                Err("driver feature disabled: pi-rpc")
            }
        }
        FixtureKind::OmpStructuredShot => {
            #[cfg(feature = "omp-structured-shot")]
            {
                Ok(sub_suite(
                    suite,
                    FixtureKind::OmpStructuredShot,
                    ActiveDriver::OmpStructuredShot(agents_hub::OmpStructuredShotDriver::new()),
                    deadline,
                ))
            }
            #[cfg(not(feature = "omp-structured-shot"))]
            {
                Err("driver feature disabled: omp-structured-shot")
            }
        }
    }
}

async fn check_timeout(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Timeout;
    let deadline = suite.config.deadline;
    if deadline.is_zero() {
        return CheckOutcome::fail(
            name,
            Refusal::InvalidInput,
            vec!["deadline_zero".to_owned()],
        );
    }
    let target = match timeout_target(suite) {
        Ok(target) => target,
        Err(reason) => return CheckOutcome::skip(name, reason),
    };
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let session = match open_fixture(&target, "timeout", &temp, &[]).await {
        Ok(session) => session,
        Err(code) => {
            return CheckOutcome::fail(name, code, vec![format!("open={}", code.as_str())]);
        }
    };
    let request = match turn_request(target.config.fixture, "timeout") {
        Ok(request) => request,
        Err(code) => {
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            return CheckOutcome::fail(name, code, vec![format!("request={}", code.as_str())]);
        }
    };
    let mut sink = RecordingSink::collector();
    let outer_bound = deadline.saturating_add(Duration::from_secs(2));
    let probe = probe_turn_deadline(outer_bound, session.turn(request, &mut sink)).await;
    let prompts = prompt_count(&temp);
    let verdict = judge_timeout(deadline, probe, prompts);
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    let mut evidence = vec![
        format!("fixture={}", fixture_name(target.config.fixture)),
        format!("driver={}", driver_name(target.config.driver)),
    ];
    match (verdict, close) {
        (Ok(mut lines), Ok(proof)) => {
            evidence.append(&mut lines);
            evidence.push("close=reclaimed".to_owned());
            CheckOutcome::pass(name, evidence, Some(proof))
        }
        (Ok(mut lines), Err(code)) => {
            evidence.append(&mut lines);
            evidence.push(format!("close={}", code.as_str()));
            CheckOutcome::fail(name, code, evidence)
        }
        (Err((code, mut lines)), Ok(proof)) => {
            evidence.append(&mut lines);
            CheckOutcome::fail_with_proof(name, code, evidence, Some(proof))
        }
        (Err((code, mut lines)), Err(_)) => {
            evidence.append(&mut lines);
            CheckOutcome::fail(name, code, evidence)
        }
    }
}

#[cfg(unix)]
const UNCOOPERATIVE_TREE_SCRIPT: &str = r#"trap '' TERM
echo leader=$$ >> "$1"
/bin/sh -c 'trap "" TERM; echo child=$$ >> "$1"; /bin/sleep 30 & echo grandchild=$! >> "$1"; : > "$2"; wait' sh "$1" "$2" &
wait"#;

#[cfg(not(unix))]
const UNCOOPERATIVE_TREE_SCRIPT: &str = "";

#[cfg(all(test, unix))]
const COOPERATIVE_TREE_SCRIPT: &str = r#"echo leader=$$ >> "$1"
/bin/sh -c 'echo child=$$ >> "$1"; /bin/sleep 30 & echo grandchild=$! >> "$1"; : > "$2"; wait' sh "$1" "$2" &
wait"#;

#[derive(Debug)]
struct ForceKillSummary {
    cycles: usize,
    reclaimed: usize,
    escalated_cycles: usize,
    last_proof: Option<ReclaimProof>,
}

struct ForceKillFailure {
    code: Refusal,
    evidence: Vec<String>,
    proof: Option<ReclaimProof>,
}

async fn force_kill_cycles(
    temp: &TempDir,
    cycles: usize,
    script: &str,
    budget: ReclaimBudget,
    bound: Duration,
) -> Result<ForceKillSummary, ForceKillFailure> {
    let mut reclaimed = 0usize;
    let mut escalated_cycles = 0usize;
    let mut last_proof = None;
    for cycle in 0..cycles {
        let (tree, pids) = match spawn_uncooperative_tree(temp, cycle, script, budget, bound).await
        {
            Ok(spawned) => spawned,
            Err(mut failure) => {
                if failure.proof.is_none() {
                    failure.proof = last_proof;
                }
                return Err(failure);
            }
        };
        let proof = tree
            .reclaim(ReclaimRequest {
                reason: ReclaimReason::Cancelled,
                abort: AbortObservation::Requested,
                budget,
            })
            .await;
        if matches!(proof.tree_exit, TreeExit::Alive { .. }) {
            return Err(ForceKillFailure {
                code: Refusal::DescendantsAlive,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("proof={}", proof_summary(&proof)),
                ],
                proof: Some(proof),
            });
        }
        if matches!(proof.tree_exit, TreeExit::Unverified)
            || !matches!(proof.cleanup, Cleanup::Done { .. })
            || !matches!(proof.leader_exit, LeaderExit::Exited | LeaderExit::Gone)
        {
            return Err(ForceKillFailure {
                code: Refusal::ReclaimUnverified,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("proof={}", proof_summary(&proof)),
                ],
                proof: Some(proof),
            });
        }
        let escalated = matches!(
            proof.cleanup,
            Cleanup::Done {
                escalated_to_kill: true
            }
        );
        if !escalated {
            return Err(ForceKillFailure {
                code: Refusal::ReclaimUnverified,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    "escalation_missing=true".to_owned(),
                    format!("proof={}", proof_summary(&proof)),
                ],
                proof: Some(proof),
            });
        }
        let live = live_processes(&pids);
        if live != 0 {
            return Err(ForceKillFailure {
                code: Refusal::DescendantsAlive,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("live_orphans={live}"),
                    format!("proof={}", proof_summary(&proof)),
                ],
                proof: Some(proof),
            });
        }
        escalated_cycles += 1;
        reclaimed += 1;
        last_proof = Some(proof);
    }
    Ok(ForceKillSummary {
        cycles,
        reclaimed,
        escalated_cycles,
        last_proof,
    })
}

#[cfg(unix)]
async fn spawn_uncooperative_tree(
    temp: &TempDir,
    cycle: usize,
    script: &str,
    budget: ReclaimBudget,
    bound: Duration,
) -> Result<(ProcessTree, Vec<u32>), ForceKillFailure> {
    let pid_path = temp.path().join(format!("pids-{cycle}"));
    let ready_path = temp.path().join(format!("ready-{cycle}"));
    let pid_arg = pid_path.to_string_lossy().into_owned();
    let ready_arg = ready_path.to_string_lossy().into_owned();
    let args = [
        std::ffi::OsString::from("-c"),
        std::ffi::OsString::from(script),
        std::ffi::OsString::from("sh"),
        std::ffi::OsString::from(pid_arg),
        std::ffi::OsString::from(ready_arg),
    ];
    let spawned = match Supervisor::new()
        .spawn_isolated(SpawnSpec {
            program: Path::new("/bin/sh"),
            args: &args,
            cwd: temp.path(),
            env: &[],
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        })
        .await
    {
        Ok(spawned) => spawned,
        Err(error) => {
            return Err(ForceKillFailure {
                code: error.code,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("spawn={}", error.code.as_str()),
                ],
                proof: None,
            });
        }
    };
    let (tree, pipes) = spawned.into_parts();
    drop(pipes);
    match wait_for_ready_pids(&pid_path, &ready_path, bound).await {
        Ok(pids) => Ok((tree, pids)),
        Err(code) => {
            let proof = tree
                .reclaim(ReclaimRequest {
                    reason: ReclaimReason::Cancelled,
                    abort: AbortObservation::Requested,
                    budget,
                })
                .await;
            Err(ForceKillFailure {
                code,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("readiness={}", code.as_str()),
                    format!("proof={}", proof_summary(&proof)),
                ],
                proof: Some(proof),
            })
        }
    }
}

#[cfg(windows)]
fn windows_system32_path(file: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(file)
}

#[cfg(windows)]
fn windows_tree_env() -> Vec<(String, std::ffi::OsString)> {
    [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "COMSPEC",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
    ]
    .into_iter()
    .filter_map(|key| std::env::var_os(key).map(|value| (key.to_owned(), value)))
    .collect()
}

// The Windows tree is cmd -> cmd -> ping; the Job Object terminates every
// descendant and the kernel's job PID observation supplies the liveness proof.
#[cfg(windows)]
async fn spawn_uncooperative_tree(
    temp: &TempDir,
    cycle: usize,
    _script: &str,
    budget: ReclaimBudget,
    bound: Duration,
) -> Result<(ProcessTree, Vec<u32>), ForceKillFailure> {
    let ready_path = temp.path().join(format!("ready-{cycle}"));
    let child_name = format!("child-{cycle}.cmd");
    let leader_name = format!("leader-{cycle}.cmd");
    let cmd = windows_system32_path("cmd.exe");
    let ping = windows_system32_path("ping.exe");
    let child_body = format!(
        "@echo off\r\nstart \"\" /b \"{}\" -n 31 127.0.0.1 >nul\r\necho started>\"{}\"\r\n\"{}\" -n 31 127.0.0.1 >nul\r\n",
        ping.display(),
        ready_path.display(),
        ping.display(),
    );
    let leader_body = format!(
        "@echo off\r\nstart \"\" /b \"{}\" /d /c {child_name}\r\n\"{}\" -n 31 127.0.0.1 >nul\r\n",
        cmd.display(),
        ping.display(),
    );
    for (name, body) in [
        (child_name.as_str(), child_body),
        (leader_name.as_str(), leader_body),
    ] {
        if fs::write(temp.path().join(name), body).is_err() {
            return Err(ForceKillFailure {
                code: Refusal::Internal,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    "script=write_failed".to_owned(),
                ],
                proof: None,
            });
        }
    }
    let args = [
        std::ffi::OsString::from("/d"),
        std::ffi::OsString::from("/c"),
        std::ffi::OsString::from(leader_name),
    ];
    let env = windows_tree_env();
    let spawned = match Supervisor::new()
        .spawn_isolated(SpawnSpec {
            program: &cmd,
            args: &args,
            cwd: temp.path(),
            env: &env,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        })
        .await
    {
        Ok(spawned) => spawned,
        Err(error) => {
            return Err(ForceKillFailure {
                code: error.code,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("spawn={}", error.code.as_str()),
                ],
                proof: None,
            });
        }
    };
    let (tree, pipes) = spawned.into_parts();
    drop(pipes);
    let started = Instant::now();
    while !ready_path.exists() {
        if started.elapsed() >= bound {
            let proof = tree
                .reclaim(ReclaimRequest {
                    reason: ReclaimReason::Cancelled,
                    abort: AbortObservation::Requested,
                    budget,
                })
                .await;
            return Err(ForceKillFailure {
                code: Refusal::Timeout,
                evidence: vec![
                    format!("cycles_completed={cycle}"),
                    format!("readiness={}", Refusal::Timeout.as_str()),
                    format!("proof={}", proof_summary(&proof)),
                ],
                proof: Some(proof),
            });
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    Ok((tree, Vec::new()))
}

#[cfg(not(any(unix, windows)))]
async fn spawn_uncooperative_tree(
    _temp: &TempDir,
    cycle: usize,
    _script: &str,
    _budget: ReclaimBudget,
    _bound: Duration,
) -> Result<(ProcessTree, Vec<u32>), ForceKillFailure> {
    Err(ForceKillFailure {
        code: Refusal::Unsupported,
        evidence: vec![format!("cycles_completed={cycle}")],
        proof: None,
    })
}

async fn check_force_kill_zero_orphan(suite: &Suite) -> CheckOutcome {
    let name = CheckName::ForceKillZeroOrphan;
    let started = Instant::now();
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let budget = ReclaimBudget {
        term_grace: Duration::from_millis(20),
        kill_grace: Duration::from_millis(2000),
        poll: Duration::from_millis(2),
    };
    match force_kill_cycles(
        &temp,
        100,
        UNCOOPERATIVE_TREE_SCRIPT,
        budget,
        first_frame_bound(&suite.config),
    )
    .await
    {
        Ok(summary) => {
            let final_class = summary
                .last_proof
                .as_ref()
                .map(ReclaimProof::class)
                .unwrap_or(ReclaimClass::Unverified);
            CheckOutcome::pass(
                name,
                vec![
                    format!("cycles={}", summary.cycles),
                    format!("reclaimed={}", summary.reclaimed),
                    "survivors=0".to_owned(),
                    "leaders_exited=true".to_owned(),
                    "cleanup_done=true".to_owned(),
                    format!("escalated_to_kill_cycles={}", summary.escalated_cycles),
                    format!("class={}", reclaim_class_name(final_class)),
                    "reason=cancelled".to_owned(),
                    "abort=requested".to_owned(),
                    "live_orphans=0".to_owned(),
                    format!("elapsed_ms={}", started.elapsed().as_millis()),
                ],
                summary.last_proof,
            )
        }
        Err(failure) => {
            CheckOutcome::fail_with_proof(name, failure.code, failure.evidence, failure.proof)
        }
    }
}

fn proof_summary(proof: &ReclaimProof) -> String {
    let tree = match &proof.tree_exit {
        TreeExit::Gone => "gone".to_owned(),
        TreeExit::ZombiesOnly => "zombies_only".to_owned(),
        TreeExit::Alive { survivors } => format!("alive_survivors={}", survivors.len()),
        TreeExit::Unverified => "unverified".to_owned(),
        _ => "unknown".to_owned(),
    };
    let leader = match proof.leader_exit {
        LeaderExit::NotObserved => "not_observed",
        LeaderExit::Exited => "exited",
        LeaderExit::Gone => "gone",
        _ => "unknown",
    };
    let cleanup = match &proof.cleanup {
        Cleanup::Done { escalated_to_kill } => {
            if *escalated_to_kill {
                "done_escalated"
            } else {
                "done"
            }
        }
        Cleanup::Failed { .. } => "failed",
        Cleanup::NotNeeded => "not_needed",
        _ => "unknown",
    };
    format!(
        "leader_exit={leader},tree_exit={tree},cleanup={cleanup},class={}",
        reclaim_class_name(proof.class())
    )
}

fn reclaim_class_name(class: ReclaimClass) -> &'static str {
    match class {
        ReclaimClass::Reclaimed => "reclaimed",
        ReclaimClass::Cancelled => "cancelled",
        ReclaimClass::Timeout => "timeout",
        ReclaimClass::DescendantsAlive => "descendants_alive",
        ReclaimClass::Unverified => "unverified",
        _ => "unknown",
    }
}

#[cfg(unix)]
fn read_named_pids(path: &Path) -> Result<Vec<u32>, Refusal> {
    let text = fs::read_to_string(path).map_err(|_| Refusal::ProtocolError)?;
    let mut pids = Vec::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=')
            && matches!(key, "leader" | "child" | "grandchild")
            && let Ok(pid) = value.trim().parse::<u32>()
        {
            pids.push(pid);
        }
    }
    if pids.len() != 3 {
        return Err(Refusal::ProtocolError);
    }
    Ok(pids)
}

#[cfg(unix)]
async fn wait_for_ready_pids(
    path: &Path,
    ready: &Path,
    bound: Duration,
) -> Result<Vec<u32>, Refusal> {
    let started = Instant::now();
    loop {
        if ready.exists()
            && let Ok(pids) = read_named_pids(path)
        {
            return Ok(pids);
        }
        if started.elapsed() >= bound {
            return Err(Refusal::Timeout);
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[cfg(unix)]
fn live_processes(pids: &[u32]) -> usize {
    let output = match Command::new("/bin/ps")
        .args(["-axo", "pid=,stat="])
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return pids.len(),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut live = 0usize;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(stat)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        // macOS ps reports a process in kernel exit teardown as `?E`
        // ("trying to exit"); like a zombie it can no longer run user code.
        let exiting = stat.starts_with('Z') || stat.contains('E');
        if pids.contains(&pid) && !exiting {
            live += 1;
        }
    }
    live
}

// Windows observes tree termination through the Job Object PID list that the
// reclaim proof already validated, so there are no user-space PIDs to re-check.
#[cfg(not(unix))]
fn live_processes(_pids: &[u32]) -> usize {
    0
}

#[cfg(feature = "omp-rpc")]
const OMP_PRELUDE_REFUSALS: &[(&str, Refusal)] = &[
    ("state-missing", Refusal::PreludeStateMissing),
    ("system-prompt-missing", Refusal::SealSystemPromptNotEmpty),
    ("system-prompt-nonempty", Refusal::SealSystemPromptNotEmpty),
    ("tools-missing", Refusal::SealToolsNotEmpty),
    ("tools-nonempty", Refusal::SealToolsNotEmpty),
    ("history-missing", Refusal::SealHistoryNotEmpty),
    ("history-nonempty", Refusal::SealHistoryNotEmpty),
    ("model-missing", Refusal::PreludeModelUnreadable),
    ("model-unreadable", Refusal::PreludeModelUnreadable),
    ("model-invalid-url", Refusal::PreludeModelUnreadable),
    ("models-missing", Refusal::PreludeModelListNotPinned),
    ("models-empty", Refusal::PreludeModelListNotPinned),
    ("models-two", Refusal::PreludeModelListNotPinned),
    ("models-unreadable", Refusal::PreludeModelUnreadable),
    ("models-invalid-url", Refusal::PreludeModelUnreadable),
    ("model-list-differs", Refusal::ProtocolError),
    ("destination-changed", Refusal::DestinationChanged),
    ("upstream-changed", Refusal::UpstreamChanged),
];

async fn unsupported_zero_tool_seal_evidence(
    suite: &Suite,
    temp: &TempDir,
) -> Result<Vec<String>, Refusal> {
    if suite.driver.pure_reasoning_support().is_supported() {
        return Ok(vec!["selected_zero_tool_seal=true".to_owned()]);
    }
    let session = open_fixture(suite, "basic", temp, &[]).await?;
    let mut outcome = Ok(());
    match session.attest().await {
        Err(error) if error.code == Refusal::Unsupported => {}
        _ => outcome = Err(Refusal::ProtocolError),
    }
    if outcome.is_ok() {
        let pure = match PureReasoning::new(
            fixture_destination(),
            r#"{"prompt":"seal-check"}"#.to_owned(),
            json!({"type": "object"}),
        ) {
            Ok(pure) => Some(pure),
            Err(error) => {
                outcome = Err(error.code);
                None
            }
        };
        if let Some(pure) = pure {
            let mut sink = RecordingSink::collector();
            match session
                .turn(TurnRequest::PureReasoning(pure), &mut sink)
                .await
            {
                Err(error) if error.code == Refusal::Unsupported => {}
                _ => outcome = Err(Refusal::ProtocolError),
            }
        }
    }
    let prompts = prompt_count(temp);
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    match (outcome, close) {
        (Ok(()), Ok(_)) if prompts == 0 => Ok(vec![
            "selected_zero_tool_seal=false".to_owned(),
            "unsupported_driver_zero_tool_seal=UNSUPPORTED".to_owned(),
            format!("unsupported_driver_prompt_writes={prompts}"),
        ]),
        (Err(code), _) => Err(code),
        (Ok(()), Err(code)) => Err(code),
        _ => Err(Refusal::ProtocolError),
    }
}

#[cfg(feature = "omp-rpc")]
async fn omp_zero_tool_seal(
    suite: &Suite,
) -> Result<(Vec<String>, Option<ReclaimProof>), (Refusal, Vec<String>, Option<ReclaimProof>)> {
    let omp_suite = sub_suite(
        suite,
        FixtureKind::OmpRpc,
        ActiveDriver::OmpRpc(agents_hub::OmpRpcDriver::new()),
        suite.config.deadline,
    );
    let mut evidence = vec![
        "fixture=omp-rpc".to_owned(),
        format!("driver={}", driver_name(DriverId::OmpRpc)),
    ];
    let mut last_proof: Option<ReclaimProof> = None;
    for (scenario, expected) in OMP_PRELUDE_REFUSALS {
        let temp = tempfile::tempdir().map_err(|_| {
            (
                Refusal::Internal,
                vec![format!("case={scenario}:tempdir=failed")],
                last_proof.clone(),
            )
        })?;
        let session = match open_scenario(&omp_suite, scenario, &temp).await {
            Ok(session) => session,
            Err(code) => {
                return Err((
                    code,
                    vec![format!("case={scenario}:open={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        let request = match turn_request(FixtureKind::OmpRpc, "seal") {
            Ok(request) => request,
            Err(code) => {
                let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
                if let Ok(proof) = close {
                    last_proof = Some(proof);
                }
                return Err((
                    code,
                    vec![format!("case={scenario}:request={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        let mut sink = RecordingSink::collector();
        let result = timeout(
            first_frame_bound(&suite.config),
            session.turn(request, &mut sink),
        )
        .await;
        let error = match result {
            Err(_) => {
                let prompts = prompt_count(&temp);
                let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
                if let Ok(proof) = close {
                    last_proof = Some(proof);
                }
                return Err((
                    Refusal::Timeout,
                    vec![format!(
                        "case={scenario}:outer_timeout=true; prompt_writes={prompts}"
                    )],
                    last_proof,
                ));
            }
            Ok(Ok(_)) => {
                let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
                if let Ok(proof) = close {
                    last_proof = Some(proof);
                }
                return Err((
                    Refusal::ProtocolError,
                    vec![format!("case={scenario}:unexpected_success=true")],
                    last_proof,
                ));
            }
            Ok(Err(error)) => error,
        };
        let prompts = prompt_count(&temp);
        let frames = sink.frames();
        if error.code != *expected || prompts != 0 || !frames.is_empty() {
            let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Ok(proof) = close {
                last_proof = Some(proof);
            }
            return Err((
                Refusal::ProtocolError,
                vec![format!(
                    "case={scenario}:expected={}:refusal={}:prompt_writes={prompts}",
                    expected.as_str(),
                    error.code.as_str()
                )],
                last_proof,
            ));
        }
        let close = match close_session(session.as_ref(), close_bound(&suite.config)).await {
            Ok(proof) => proof,
            Err(code) => {
                return Err((
                    code,
                    vec![format!("case={scenario}:close={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        last_proof = Some(close);
        evidence.push(format!(
            "case={scenario}:refusal={}:prompt_writes={prompts}",
            error.code.as_str()
        ));
    }
    let temp = tempfile::tempdir().map_err(|_| {
        (
            Refusal::Internal,
            vec!["matching=tempdir_failed".to_owned()],
            last_proof.clone(),
        )
    })?;
    let session = match open_scenario(&omp_suite, "positive", &temp).await {
        Ok(session) => session,
        Err(code) => {
            return Err((
                code,
                vec![format!("matching=open={}", code.as_str())],
                last_proof,
            ));
        }
    };
    let request = match turn_request(FixtureKind::OmpRpc, "seal") {
        Ok(request) => request,
        Err(code) => {
            let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Ok(proof) = close {
                last_proof = Some(proof);
            }
            return Err((
                code,
                vec![format!("matching=request={}", code.as_str())],
                last_proof,
            ));
        }
    };
    let mut sink = RecordingSink::collector();
    let result = timeout(
        first_frame_bound(&suite.config),
        session.turn(request, &mut sink),
    )
    .await;
    let outcome = match result {
        Err(_) => {
            let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Ok(proof) = close {
                last_proof = Some(proof);
            }
            return Err((
                Refusal::Timeout,
                vec!["matching=outer_timeout=true".to_owned()],
                last_proof,
            ));
        }
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Ok(proof) = close {
                last_proof = Some(proof);
            }
            return Err((
                error.code,
                vec![format!("matching_refusal={}", error.code.as_str())],
                last_proof,
            ));
        }
    };
    let frames = sink.frames();
    let prompts = prompt_count(&temp);
    if outcome.stop != StopReason::EndTurn
        || prompts != 1
        || frames.len() != 1
        || !matches!(&frames[0], TurnFrame::Text { delta } if delta == "assistant-ok")
    {
        let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
        if let Ok(proof) = close {
            last_proof = Some(proof);
        }
        return Err((
            Refusal::ProtocolError,
            vec![format!(
                "matching=invalid; prompt_writes={prompts}; frames={}",
                frames.len()
            )],
            last_proof,
        ));
    }
    match close_session(session.as_ref(), close_bound(&suite.config)).await {
        Ok(proof) => last_proof = Some(proof),
        Err(code) => {
            return Err((
                code,
                vec![format!("matching=close={}", code.as_str())],
                last_proof,
            ));
        }
    }
    evidence.push(format!(
        "matching=accepted; matching_refusal=none; matching_prompt_writes={prompts}"
    ));
    evidence.push(format!("prelude_refusals={}", OMP_PRELUDE_REFUSALS.len()));
    evidence.push("refused_prompt_writes=0".to_owned());
    let unsupported_temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return Err((
                Refusal::Internal,
                vec!["unsupported_driver_check=tempdir_failed".to_owned()],
                last_proof,
            ));
        }
    };
    match unsupported_zero_tool_seal_evidence(suite, &unsupported_temp).await {
        Ok(lines) => evidence.extend(lines),
        Err(code) => {
            return Err((
                code,
                vec![format!("unsupported_driver_check={}", code.as_str())],
                last_proof,
            ));
        }
    }
    Ok((evidence, last_proof))
}

async fn check_zero_tool_seal(suite: &Suite) -> CheckOutcome {
    let name = CheckName::ZeroToolSeal;
    #[cfg(not(feature = "omp-rpc"))]
    {
        let _ = suite;
        CheckOutcome::skip(name, "driver feature disabled: omp-rpc")
    }
    #[cfg(feature = "omp-rpc")]
    match omp_zero_tool_seal(suite).await {
        Ok((evidence, proof)) => CheckOutcome::pass(name, evidence, proof),
        Err((code, evidence, proof)) => CheckOutcome::fail_with_proof(name, code, evidence, proof),
    }
}

fn fixture_destination() -> Destination {
    Destination::new(
        "fixture-provider".to_owned(),
        "fixture-model".to_owned(),
        "openai-completions".to_owned(),
        "http://127.0.0.1:43117/v1".to_owned(),
    )
}

#[derive(Default)]
struct AdmissionStub {
    opens: AtomicUsize,
}

impl Driver for AdmissionStub {
    fn id(&self) -> DriverId {
        DriverId::Acp
    }

    fn transport(&self) -> Transport {
        Transport::Acp { args: Vec::new() }
    }

    fn declared(&self) -> Capabilities {
        Capabilities {
            streaming: true,
            cancel: true,
            ..Capabilities::default()
        }
    }

    fn pure_reasoning_support(&self) -> PureReasoningSupport {
        PureReasoningSupport::new(CapabilitySupport::Supported, CapabilitySupport::Supported)
    }

    fn probe<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        _runtime: &'life1 RuntimeHandle,
        _registry: &'life2 RuntimeRegistry,
        _profile: SessionProfile,
    ) -> Pin<Box<dyn Future<Output = Result<ProbeReport, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Err(Refusal::Unsupported.into()) })
    }

    fn open<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        _runtime: &'life1 RuntimeHandle,
        _registry: &'life2 RuntimeRegistry,
        _options: SessionOptions,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn Session>, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(Refusal::ProtocolError.into()) })
    }
}

async fn mcp_admission_evidence(suite: &Suite) -> Result<Vec<String>, Refusal> {
    let stdio = McpServer::new(
        "factory".to_owned(),
        McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    );
    let http = McpServer::new(
        "factory-http".to_owned(),
        McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
            header_env_keys: Vec::new(),
        },
    );
    let temp = tempfile::tempdir().map_err(|_| Refusal::Internal)?;
    let verified = VerifiedRuntime::verify(
        "conformance-admission".to_owned(),
        vec![ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic, SessionProfile::PureReasoning],
            Transport::Acp { args: Vec::new() },
        )],
        None,
        &suite.binary,
    )
    .map_err(|error| error.code)?;
    let stub = Arc::new(AdmissionStub::default());
    let hub = agents_hub::AgentsHub::with_drivers(vec![stub.clone()], temp.path());
    let handle = hub.registry().issue(verified);

    let mut evidence = vec![
        format!(
            "selected_driver_mcp_injection={}",
            suite.driver.declared().mcp_injection
        ),
        "mcp_admission=session_options".to_owned(),
    ];
    for (label, server) in [("stdio", stdio.clone()), ("http", http.clone())] {
        let options = SessionOptions::new(temp.path()).with_mcp_servers(vec![server]);
        match hub.open_session(&handle, options).await {
            Err(error) if error.code == Refusal::Unsupported => {
                evidence.push(format!("admission_{label}=UNSUPPORTED"));
            }
            _ => return Err(Refusal::ProtocolError),
        }
    }
    let options = SessionOptions::new(temp.path()).with_resume(Some("session-token".to_owned()));
    match hub.open_session(&handle, options).await {
        Err(error) if error.code == Refusal::Unsupported => {
            evidence.push("admission_resume=UNSUPPORTED".to_owned());
        }
        _ => return Err(Refusal::ProtocolError),
    }
    let options = SessionOptions::new(temp.path())
        .with_profile(SessionProfile::PureReasoning)
        .with_mcp_servers(vec![stdio]);
    match hub.open_session(&handle, options).await {
        Err(error) if error.code == Refusal::InvalidInput => {
            evidence.push("admission_non_agentic=INVALID_INPUT".to_owned());
        }
        _ => return Err(Refusal::ProtocolError),
    }
    let bad = McpServer::new(
        "bad name".to_owned(),
        McpTransport::Sse {
            url: "https://fixture.invalid/sse".to_owned(),
            header_env_keys: Vec::new(),
        },
    );
    let options = SessionOptions::new(temp.path()).with_mcp_servers(vec![bad]);
    match hub.open_session(&handle, options).await {
        Err(error) if error.code == Refusal::InvalidInput => {
            evidence.push("admission_invalid_input=INVALID_INPUT".to_owned());
        }
        _ => return Err(Refusal::ProtocolError),
    }
    if stub.opens.load(Ordering::SeqCst) != 0 {
        return Err(Refusal::ProtocolError);
    }
    evidence.push("admission_driver_opens=0".to_owned());
    Ok(evidence)
}

#[cfg(feature = "dsh")]
enum RefusalProbe {
    Returned(Result<TurnOutcome, Refusal>),
    OuterExpired,
}

#[cfg(feature = "dsh")]
async fn probe_refusal_turn<F>(outer_bound: Duration, turn: F) -> RefusalProbe
where
    F: Future<Output = Result<TurnOutcome, Refused>>,
{
    match timeout(outer_bound, turn).await {
        Ok(Ok(outcome)) => RefusalProbe::Returned(Ok(outcome)),
        Ok(Err(error)) => RefusalProbe::Returned(Err(error.code)),
        Err(_) => RefusalProbe::OuterExpired,
    }
}

#[cfg(feature = "dsh")]
fn admission_watchdog_bound(admission: Duration, request: Duration) -> Duration {
    admission
        .saturating_add(request)
        .saturating_add(Duration::from_secs(2))
}

#[cfg(feature = "dsh")]
fn judge_mcp_case(
    scenario: &str,
    expected_refusal: Option<Refusal>,
    probe: &RefusalProbe,
    prompts: usize,
    frames_empty: bool,
    close: Result<(), Refusal>,
) -> Result<String, (Refusal, Vec<String>)> {
    let close_label = match &close {
        Ok(()) => "reclaimed".to_owned(),
        Err(code) => code.as_str().to_owned(),
    };
    if matches!(probe, RefusalProbe::OuterExpired) {
        return Err((
            Refusal::ProtocolError,
            vec![format!(
                "case={scenario}:driver_refusal=none:outer_watchdog=expired:prompt_writes={prompts}:frames_empty={frames_empty}:close={close_label}"
            )],
        ));
    }
    let returned = match probe {
        RefusalProbe::Returned(result) => result,
        RefusalProbe::OuterExpired => unreachable!(),
    };
    match (expected_refusal, returned) {
        (None, Ok(outcome))
            if outcome.stop == StopReason::EndTurn && prompts == 1 && close.is_ok() =>
        {
            Ok(format!(
                "case={scenario}:admitted=true:prompt_writes={prompts}"
            ))
        }
        (Some(expected), Err(code))
            if *code == expected && prompts == 0 && frames_empty && close.is_ok() =>
        {
            Ok(format!(
                "case={scenario}:refusal={}:prompt_writes={prompts}",
                expected.as_str()
            ))
        }
        _ => {
            let observed = match returned {
                Ok(outcome) => format!("outcome={:?}", outcome.stop),
                Err(code) => format!("refusal={}", code.as_str()),
            };
            Err((
                Refusal::ProtocolError,
                vec![format!(
                    "case={scenario}:{observed}:prompt_writes={prompts}:frames_empty={frames_empty}:close={close_label}"
                )],
            ))
        }
    }
}

#[cfg(feature = "dsh")]
async fn dsh_mcp_injection(
    suite: &Suite,
) -> Result<(Vec<String>, Option<ReclaimProof>), (Refusal, Vec<String>, Option<ReclaimProof>)> {
    let deadline = suite.config.deadline;
    let admission = deadline.max(Duration::from_secs(1));
    let request = Duration::from_secs(10);
    let watchdog = admission_watchdog_bound(admission, request);
    let dsh_suite = sub_suite(
        suite,
        FixtureKind::Dsh,
        ActiveDriver::Dsh(agents_hub::DshDriver::with_timeouts(
            agents_hub::DshTimeouts::new(request),
        )),
        deadline,
    );
    let mut evidence = vec![
        "fixture=dsh".to_owned(),
        format!("driver={}", driver_name(DriverId::Dsh)),
    ];
    let mut last_proof: Option<ReclaimProof> = None;
    let mut matching_proof: Option<ReclaimProof> = None;
    let cases: [(&str, Option<Refusal>); 1] = [("missing-receipts", None)];
    for (scenario, expected_refusal) in cases {
        let temp = tempfile::tempdir().map_err(|_| {
            (
                Refusal::Internal,
                vec![format!("case={scenario}:tempdir=failed")],
                last_proof.clone(),
            )
        })?;
        let session = match open_scenario(&dsh_suite, scenario, &temp).await {
            Ok(session) => session,
            Err(code) => {
                return Err((
                    code,
                    vec![format!("case={scenario}:open={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        let request = match turn_request(FixtureKind::Dsh, "carrier") {
            Ok(request) => request,
            Err(code) => {
                let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
                if let Ok(proof) = close {
                    last_proof = Some(proof);
                }
                return Err((
                    code,
                    vec![format!("case={scenario}:request={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        let mut sink = RecordingSink::collector();
        let probe = probe_refusal_turn(watchdog, session.turn(request, &mut sink)).await;
        let prompts = prompt_count(&temp);
        let frames_empty = sink.frames().is_empty();
        let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
        let case_line = judge_mcp_case(
            scenario,
            expected_refusal,
            &probe,
            prompts,
            frames_empty,
            close.as_ref().map(|_| ()).map_err(|code| *code),
        );
        if let Ok(proof) = close {
            if expected_refusal.is_none() {
                matching_proof = Some(proof.clone());
            }
            last_proof = Some(proof);
        }
        let case_line = match case_line {
            Ok(line) => line,
            Err((code, evidence)) => return Err((code, evidence, last_proof)),
        };
        evidence.push(case_line);
    }
    evidence.push("matching_prompt_writes=1".to_owned());
    match mcp_admission_evidence(suite).await {
        Ok(lines) => evidence.extend(lines),
        Err(code) => {
            return Err((
                code,
                vec![format!("unsupported_driver_check={}", code.as_str())],
                last_proof,
            ));
        }
    }
    Ok((evidence, matching_proof.or(last_proof)))
}

async fn check_mcp_injection(suite: &Suite) -> CheckOutcome {
    let name = CheckName::McpInjection;
    #[cfg(not(feature = "dsh"))]
    {
        let _ = suite;
        CheckOutcome::skip(name, "driver feature disabled: dsh")
    }
    #[cfg(feature = "dsh")]
    match dsh_mcp_injection(suite).await {
        Ok((evidence, proof)) => CheckOutcome::pass(name, evidence, proof),
        Err((code, evidence, proof)) => CheckOutcome::fail_with_proof(name, code, evidence, proof),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;

    #[tokio::test]
    async fn timeout_check_requires_timed_refusal_and_fails_outer_watchdog_expiry() {
        let deadline = Duration::from_millis(30);
        let returned = probe_turn_deadline(Duration::from_millis(500), async {
            tokio::time::sleep(Duration::from_millis(40)).await;
            Err::<TurnOutcome, Refused>(Refused::from(Refusal::Timeout))
        })
        .await;
        let evidence = judge_timeout(deadline, returned, 1)
            .expect("driver returned TIMEOUT after its configured deadline");
        assert!(
            evidence
                .iter()
                .any(|line| line == "outer_watchdog=not_expired")
        );

        let hung = probe_turn_deadline(
            Duration::from_millis(80),
            pending::<Result<TurnOutcome, Refused>>(),
        )
        .await;
        assert!(matches!(hung, TimeoutProbe::OuterExpired));
        let failure =
            judge_timeout(deadline, hung, 1).expect_err("outer watchdog expiry must fail");
        assert_eq!(failure.0, Refusal::ProtocolError);
        assert!(
            failure
                .1
                .iter()
                .any(|line| line.starts_with("outer_watchdog=expired"))
        );

        let premature = judge_timeout(
            deadline,
            TimeoutProbe::TimedOut(Duration::from_millis(1)),
            1,
        )
        .expect_err("premature timeout refusal must fail");
        assert_eq!(premature.0, Refusal::ProtocolError);
    }

    #[cfg(feature = "dsh")]
    #[test]
    fn admission_watchdog_stays_outside_admission_deadline() {
        for admission in [
            Duration::from_secs(1),
            Duration::from_secs(5),
            Duration::from_secs(30),
        ] {
            assert!(
                admission_watchdog_bound(admission, Duration::from_secs(10)) > admission,
                "watchdog must remain outside the admission deadline for {admission:?}"
            );
        }
    }

    #[cfg(feature = "dsh")]
    #[tokio::test]
    async fn dsh_mcp_plain_turn_requires_completion_and_one_prompt() {
        let returned = probe_refusal_turn(Duration::from_millis(500), async {
            Ok::<TurnOutcome, Refused>(TurnOutcome {
                stop: StopReason::EndTurn,
                usage: None,
            })
        })
        .await;
        let line = judge_mcp_case("missing-receipts", None, &returned, 1, false, Ok(()))
            .expect("plain turn with one prompt and clean close must pass");
        assert_eq!(line, "case=missing-receipts:admitted=true:prompt_writes=1");

        let zero_prompt = judge_mcp_case("missing-receipts", None, &returned, 0, false, Ok(()))
            .expect_err("plain turn must write exactly one prompt");
        assert_eq!(zero_prompt.0, Refusal::ProtocolError);

        let pending_probe = probe_refusal_turn(
            Duration::from_millis(30),
            pending::<Result<TurnOutcome, Refused>>(),
        )
        .await;
        let failure = judge_mcp_case("missing-receipts", None, &pending_probe, 1, false, Ok(()))
            .expect_err("pending turn must fail the outer watchdog");
        assert_eq!(failure.0, Refusal::ProtocolError);
        assert!(
            failure
                .1
                .iter()
                .any(|line| line.contains("driver_refusal=none"))
        );
        assert!(
            failure
                .1
                .iter()
                .any(|line| line.contains("outer_watchdog=expired"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn force_kill_requires_escalation_and_retains_offending_proof() {
        let temp = tempfile::tempdir().expect("tempdir");
        let budget = ReclaimBudget {
            term_grace: Duration::from_millis(500),
            kill_grace: Duration::from_millis(200),
            poll: Duration::from_millis(2),
        };
        let failure = force_kill_cycles(
            &temp,
            1,
            COOPERATIVE_TREE_SCRIPT,
            budget,
            Duration::from_secs(2),
        )
        .await
        .expect_err("cooperative tree must not satisfy escalation proof");
        assert_eq!(failure.code, Refusal::ReclaimUnverified);
        assert!(failure.proof.is_some(), "offending proof must be retained");
        assert!(
            failure
                .evidence
                .iter()
                .any(|line| line == "escalation_missing=true")
        );
    }
}
