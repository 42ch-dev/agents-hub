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
use agents_hub::manifest::{CatalogBinding, Manifest};
use agents_hub::{
    ApprovalDecision, ApprovalHandler, ApprovalRequest, Capabilities, CapabilitySupport,
    CatalogSource, ContentBlock, Destination, Driver, DriverId, FrameSink, McpServer, McpTransport,
    ModelSelection, PermissionMode, ProbeReport, ProfileBinding, PureReasoning,
    PureReasoningSupport, Refusal, Refused, RuntimeHandle, RuntimeRegistry, SandboxPolicy, Sdk,
    Session, SessionOptions, SessionProfile, StopReason, StructuredShotTask, ToolCallStatus,
    Transport, TurnFrame, TurnOutcome, TurnRequest, Usage, VerifiedRuntime,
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
    ContractName, ContractResult, FixtureKind, ReclaimProofReport, Suite,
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
        if name != CheckName::ForceKillZeroOrphan
            && let Some(proof) = outcome.proof
        {
            last_proof = Some(proof);
        }
        results.push(outcome.result);
    }
    let contracts = run_contracts(&suite).await;
    let reclaim = last_proof
        .as_ref()
        .map(ReclaimProofReport::project)
        .unwrap_or_else(ReclaimProofReport::unverified);
    ConformanceReport {
        results,
        contracts,
        reclaim,
    }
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
    build_runtime_profile(suite, plan, temp, extra, None, None)
}

fn build_runtime_catalog(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
    catalog_source: Option<CatalogSource>,
) -> Result<(RuntimeHandle, RuntimeRegistry), Refusal> {
    build_runtime_profile(suite, plan, temp, extra, catalog_source, None)
}

fn build_runtime_profile(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
    catalog_source: Option<CatalogSource>,
    extra_profile: Option<SessionProfile>,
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
    let binding_id = profile.as_str().to_owned();
    let mut binding_profiles = vec![profile];
    if let Some(extra_profile) = extra_profile
        && !binding_profiles.contains(&extra_profile)
    {
        binding_profiles.push(extra_profile);
    }
    let verified = VerifiedRuntime::verify(
        format!("conformance-{}", fixture_protocol(suite.config.fixture)),
        vec![ProfileBinding::new(
            binding_id.clone(),
            binding_profiles,
            transport,
        )],
        catalog_source.map(|source| CatalogBinding::new(binding_id, source)),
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
            "basic" | "resume" => "positive".to_owned(),
            "multimodal" => "multimodal".to_owned(),
            "rich" => "rich".to_owned(),
            "steer" => "steer-active".to_owned(),
            "prompt-error" => "wrong-prompt-shape".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::OmpRpc => match plan {
            "stream" | "basic" => "positive".to_owned(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "timeout-result".to_owned(),
            "rich" => "usage".to_owned(),
            "prompt-error" => "prompt-rejected".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::Claude => match plan {
            "stream" => stream_scenario(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "timeout".to_owned(),
            "basic" => "basic".to_owned(),
            "permission" => "permission".to_owned(),
            "multimodal" => "multimodal".to_owned(),
            "rich" => "rich".to_owned(),
            "prompt-error" => "rate-limit".to_owned(),
            "structured-shot" => "structured-shot".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::PiRpc => match plan {
            "stream" => stream_scenario(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "timeout".to_owned(),
            "basic" => "basic".to_owned(),
            "rich" => "tools-and-usage".to_owned(),
            "steer" => "steer-active".to_owned(),
            "prompt-error" => "wrong-prompt-id".to_owned(),
            _ => return Err(Refusal::InvalidInput),
        },
        FixtureKind::OmpStructuredShot => match plan {
            "stream" | "basic" => "success".to_owned(),
            "cancel" => "cancel".to_owned(),
            "hang" | "timeout" => "hang".to_owned(),
            "prompt-error" => "malformed-yield".to_owned(),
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

fn session_options(suite: &Suite, temp: &TempDir) -> SessionOptions {
    SessionOptions::new(temp.path().to_path_buf())
        .with_profile(fixture_profile(suite.config.fixture))
        .with_permission_mode(PermissionMode::DenyAll)
        .with_timeout(Some(suite.config.deadline))
}

async fn open_fixture_with(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
    customize: impl FnOnce(SessionOptions) -> SessionOptions,
) -> Result<Box<dyn Session>, Refusal> {
    write_fixture_scenario(suite.config.fixture, plan, temp, extra)?;
    let (runtime, registry) = build_runtime(suite, plan, temp, extra)?;
    suite
        .driver
        .open(&runtime, &registry, customize(session_options(suite, temp)))
        .await
        .map_err(|error| error.code)
}

async fn open_driver(
    suite: &Suite,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    temp: &TempDir,
) -> Result<Box<dyn Session>, Refusal> {
    suite
        .driver
        .open(runtime, registry, session_options(suite, temp))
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
            format!("fixture={}", fixture_name(suite.config.fixture)),
            format!("driver={}", driver_name(suite.config.driver)),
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
    let mut evidence = vec![
        format!("fixture={}", fixture_name(suite.config.fixture)),
        format!("driver={}", driver_name(suite.config.driver)),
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
        let session = match open_scenario(suite, scenario, &temp).await {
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
    let session = match open_scenario(suite, "positive", &temp).await {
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
    Ok((evidence, last_proof))
}

async fn check_zero_tool_seal(suite: &Suite) -> CheckOutcome {
    let name = CheckName::ZeroToolSeal;
    if suite.driver.pure_reasoning_support().is_supported() {
        #[cfg(feature = "omp-rpc")]
        {
            return match omp_zero_tool_seal(suite).await {
                Ok((evidence, proof)) => CheckOutcome::pass(name, evidence, proof),
                Err((code, evidence, proof)) => {
                    CheckOutcome::fail_with_proof(name, code, evidence, proof)
                }
            };
        }
        #[cfg(not(feature = "omp-rpc"))]
        {
            return CheckOutcome::skip(name, "driver feature disabled: omp-rpc");
        }
    }
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    match unsupported_zero_tool_seal_evidence(suite, &temp).await {
        Ok(evidence) => CheckOutcome::pass(name, evidence, None),
        Err(code) => CheckOutcome::fail(name, code, vec![format!("failure={}", code.as_str())]),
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

#[cfg(test)]
enum RefusalProbe {
    Returned(Result<TurnOutcome, Refusal>),
    OuterExpired,
}

#[cfg(test)]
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

#[cfg(test)]
fn admission_watchdog_bound(admission: Duration, request: Duration) -> Duration {
    admission
        .saturating_add(request)
        .saturating_add(Duration::from_secs(2))
}

#[cfg(test)]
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

fn mcp_fixture_server() -> McpServer {
    McpServer::new(
        "factory".to_owned(),
        McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: Vec::new(),
            env_keys: Vec::new(),
        },
    )
}

async fn mcp_injection_case(
    suite: &Suite,
) -> Result<(Vec<String>, Option<ReclaimProof>), (Refusal, Vec<String>, Option<ReclaimProof>)> {
    let declared = suite.driver.declared();
    let mut evidence = vec![
        format!("fixture={}", fixture_name(suite.config.fixture)),
        format!("driver={}", driver_name(suite.config.driver)),
        format!("selected_driver_mcp_injection={}", declared.mcp_injection),
    ];
    let mut last_proof: Option<ReclaimProof> = None;
    let temp = tempfile::tempdir().map_err(|_| {
        (
            Refusal::Internal,
            vec!["case=mcp:tempdir_failed".to_owned()],
            None,
        )
    })?;
    if declared.mcp_injection {
        let session = match open_fixture_with(suite, "basic", &temp, &[], |options| {
            options.with_mcp_servers(vec![mcp_fixture_server()])
        })
        .await
        {
            Ok(session) => session,
            Err(code) => {
                return Err((
                    code,
                    vec![format!("case=mcp-admitted:open={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        let request = match turn_request(suite.config.fixture, "mcp") {
            Ok(request) => request,
            Err(code) => {
                let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
                if let Ok(proof) = close {
                    last_proof = Some(proof);
                }
                return Err((
                    code,
                    vec![format!("case=mcp-admitted:request={}", code.as_str())],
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
        let prompts = prompt_count(&temp);
        let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
        if let Ok(proof) = close {
            last_proof = Some(proof);
        }
        match result {
            Ok(Ok(outcome)) if outcome.stop == StopReason::EndTurn && prompts == 1 => {
                evidence.push(format!(
                    "case=mcp-admitted:admitted=true:prompt_writes={prompts}"
                ));
                evidence.push(format!("matching_prompt_writes={prompts}"));
            }
            Ok(Ok(outcome)) => {
                return Err((
                    Refusal::ProtocolError,
                    vec![format!(
                        "case=mcp-admitted:outcome={:?}:prompt_writes={prompts}",
                        outcome.stop
                    )],
                    last_proof,
                ));
            }
            Ok(Err(error)) => {
                return Err((
                    error.code,
                    vec![format!(
                        "case=mcp-admitted:refusal={}:prompt_writes={prompts}",
                        error.code.as_str()
                    )],
                    last_proof,
                ));
            }
            Err(_) => {
                return Err((
                    Refusal::Timeout,
                    vec![format!(
                        "case=mcp-admitted:outer_timeout=true:prompt_writes={prompts}"
                    )],
                    last_proof,
                ));
            }
        }
    } else {
        let (runtime, registry) = match build_runtime(suite, "basic", &temp, &[]) {
            Ok(built) => built,
            Err(code) => {
                return Err((
                    code,
                    vec![format!("case=mcp-refused:runtime={}", code.as_str())],
                    last_proof,
                ));
            }
        };
        let options = SessionOptions::new(temp.path().to_path_buf())
            .with_profile(SessionProfile::Agentic)
            .with_permission_mode(PermissionMode::DenyAll)
            .with_timeout(Some(suite.config.deadline))
            .with_mcp_servers(vec![mcp_fixture_server()]);
        match suite.driver.open(&runtime, &registry, options).await {
            Err(error) if error.code == Refusal::Unsupported => {
                let prompts = prompt_count(&temp);
                if prompts != 0 {
                    return Err((
                        Refusal::ProtocolError,
                        vec![format!(
                            "case=mcp-refused:prompt_writes={prompts}; expected=0"
                        )],
                        last_proof,
                    ));
                }
                evidence.push("case=mcp-refused:refusal=UNSUPPORTED:prompt_writes=0".to_owned());
                evidence.push("matching_prompt_writes=0".to_owned());
            }
            Err(error) => {
                return Err((
                    error.code,
                    vec![format!(
                        "case=mcp-refused:refusal={}; expected=UNSUPPORTED",
                        error.code.as_str()
                    )],
                    last_proof,
                ));
            }
            Ok(session) => {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                return Err((
                    Refusal::ProtocolError,
                    vec!["case=mcp-refused:unexpected_admission=true".to_owned()],
                    last_proof,
                ));
            }
        }
    }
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
    Ok((evidence, last_proof))
}

async fn check_mcp_injection(suite: &Suite) -> CheckOutcome {
    let name = CheckName::McpInjection;
    match mcp_injection_case(suite).await {
        Ok((evidence, proof)) => CheckOutcome::pass(name, evidence, proof),
        Err((code, evidence, proof)) => CheckOutcome::fail_with_proof(name, code, evidence, proof),
    }
}

struct ScriptedApproval {
    decision: Option<Result<ApprovalDecision, Refusal>>,
    requests: Mutex<Vec<ApprovalRequest>>,
}

impl ScriptedApproval {
    fn new(decision: Option<Result<ApprovalDecision, Refusal>>) -> Arc<Self> {
        Arc::new(Self {
            decision,
            requests: Mutex::new(Vec::new()),
        })
    }

    fn requests(&self) -> Vec<ApprovalRequest> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }
}

impl ApprovalHandler for ScriptedApproval {
    fn approve<'life0, 'async_trait>(
        &'life0 self,
        request: ApprovalRequest,
    ) -> Pin<Box<dyn Future<Output = Result<ApprovalDecision, Refused>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            if let Ok(mut requests) = self.requests.lock() {
                requests.push(request);
            }
            match &self.decision {
                Some(Ok(decision)) => Ok(decision.clone()),
                Some(Err(code)) => Err(Refused::from(*code)),
                None => Ok(ApprovalDecision::DenyOnce),
            }
        })
    }
}

fn contract_error(code: Refusal, evidence: impl Into<String>) -> (Refusal, Vec<String>) {
    (code, vec![evidence.into()])
}

type ContractCheckResult = Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)>;
type ContractCheckFuture<'a> = Pin<Box<dyn Future<Output = ContractCheckResult> + Send + 'a>>;
type ApprovalCase = (
    &'static str,
    Option<Result<ApprovalDecision, Refusal>>,
    &'static str,
);

async fn run_contracts(suite: &Suite) -> Vec<ContractResult> {
    let checks: [(ContractName, ContractCheckFuture<'_>); 11] = [
        (
            ContractName::InteractiveHitl,
            Box::pin(contract_interactive_hitl(suite)),
        ),
        (
            ContractName::Multimodal,
            Box::pin(contract_multimodal(suite)),
        ),
        (
            ContractName::SandboxPolicy,
            Box::pin(contract_sandbox_policy(suite)),
        ),
        (
            ContractName::ResumeToken,
            Box::pin(contract_resume_token(suite)),
        ),
        (ContractName::Steer, Box::pin(contract_steer(suite))),
        (ContractName::SetModel, Box::pin(contract_set_model(suite))),
        (
            ContractName::StructuredShot,
            Box::pin(contract_structured_shot(suite)),
        ),
        (
            ContractName::RichUsage,
            Box::pin(contract_rich_usage(suite)),
        ),
        (
            ContractName::StructuredToolCallUpdate,
            Box::pin(contract_structured_tool_update(suite)),
        ),
        (
            ContractName::ModelCatalog,
            Box::pin(contract_model_catalog(suite)),
        ),
        (
            ContractName::RefusalPromptDispatched,
            Box::pin(contract_refusal_prompt_dispatched(suite)),
        ),
    ];
    let mut results = Vec::with_capacity(checks.len());
    for (name, check) in checks {
        match check.await {
            Ok((status, evidence)) => results.push(ContractResult {
                name,
                status,
                evidence,
            }),
            Err((code, evidence)) => results.push(ContractResult {
                name,
                status: CheckStatus::Fail { code },
                evidence,
            }),
        }
    }
    results
}

fn contract_profile(suite: &Suite) -> SessionProfile {
    let profiles = suite.driver.supported_profiles();
    if profiles.contains(&SessionProfile::Agentic) {
        SessionProfile::Agentic
    } else {
        profiles
            .first()
            .copied()
            .unwrap_or_else(|| fixture_profile(suite.config.fixture))
    }
}

async fn open_fixture_profile(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    profile: SessionProfile,
    customize: impl FnOnce(SessionOptions) -> SessionOptions,
) -> Result<Box<dyn Session>, Refusal> {
    write_fixture_scenario(suite.config.fixture, plan, temp, &[])?;
    let (runtime, registry) = build_runtime_profile(suite, plan, temp, &[], None, Some(profile))?;
    let options = SessionOptions::new(temp.path().to_path_buf())
        .with_profile(profile)
        .with_permission_mode(PermissionMode::DenyAll)
        .with_timeout(Some(suite.config.deadline));
    suite
        .driver
        .open(&runtime, &registry, customize(options))
        .await
        .map_err(|error| error.code)
}

fn read_json_file(path: &Path) -> Option<serde_json::Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn read_jsonl(path: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn last_request_params(temp: &TempDir, method: &str) -> Option<serde_json::Value> {
    read_jsonl(&temp.path().join("fixture-requests.jsonl"))
        .into_iter()
        .rev()
        .find(|entry| entry.get("method").and_then(serde_json::Value::as_str) == Some(method))
        .and_then(|entry| entry.get("params").cloned())
}

async fn wait_prompt_count(temp: &TempDir, target: usize, bound: Duration) -> Result<(), Refusal> {
    let started = Instant::now();
    loop {
        if prompt_count(temp) >= target {
            return Ok(());
        }
        if started.elapsed() >= bound {
            return Err(Refusal::Timeout);
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

fn write_probe_png(temp: &TempDir) -> Result<PathBuf, Refusal> {
    let path = temp.path().join("shot.png");
    fs::write(&path, b"\x89PNG\r\n\x1a\nfixture").map_err(|_| Refusal::Internal)?;
    Ok(path)
}

fn multimodal_probe_blocks(temp: &TempDir) -> Result<Vec<ContentBlock>, Refusal> {
    let image = write_probe_png(temp)?;
    Ok(vec![
        ContentBlock::text("look"),
        ContentBlock::image_base64("image/png", "AAAA"),
        ContentBlock::image_path(image.to_string_lossy().into_owned()),
    ])
}

async fn contract_interactive_hitl(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    let profiles = suite.driver.supported_profiles();
    if !suite.driver.supports_interactive_approval() {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let expected = if profiles.contains(&SessionProfile::Agentic) {
            Refusal::Unsupported
        } else {
            Refusal::InvalidInput
        };
        let (runtime, registry) = build_runtime(suite, "basic", &temp, &[])
            .map_err(|code| contract_error(code, "runtime=failed"))?;
        let options = SessionOptions::new(temp.path().to_path_buf())
            .with_profile(contract_profile(suite))
            .with_permission_mode(PermissionMode::Interactive)
            .with_timeout(Some(suite.config.deadline));
        match suite.driver.open(&runtime, &registry, options).await {
            Err(error) if error.code == expected => Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=false".to_owned(),
                    format!("refusal={}", expected.as_str()),
                    "prompt_writes=0".to_owned(),
                ],
            )),
            Err(error) => Err(contract_error(
                error.code,
                format!("unexpected_refusal={}", error.code.as_str()),
            )),
            Ok(session) => {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                Err(contract_error(
                    Refusal::ProtocolError,
                    "interactive_unexpectedly_admitted=true",
                ))
            }
        }
    } else {
        let cases: [ApprovalCase; 5] = [
            ("allow", Some(Ok(ApprovalDecision::AllowOnce)), "allow"),
            ("deny", Some(Ok(ApprovalDecision::DenyOnce)), "deny"),
            ("cancel", Some(Ok(ApprovalDecision::Cancel)), "deny"),
            ("handler-error", Some(Err(Refusal::Internal)), "deny"),
            ("missing-handler", None, "deny"),
        ];
        let mut evidence = vec![format!("fixture={fixture}"), "supported=true".to_owned()];
        for (label, decision, expected_decision) in cases {
            let temp = tempfile::tempdir()
                .map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
            let handler = decision
                .clone()
                .map(|result| ScriptedApproval::new(Some(result)));
            let handler_for_open = handler.clone();
            let session = open_fixture_with(suite, "permission", &temp, &[], move |options| {
                options
                    .with_permission_mode(PermissionMode::Interactive)
                    .with_approval_handler(handler_for_open.map(|h| h as Arc<dyn ApprovalHandler>))
            })
            .await
            .map_err(|code| contract_error(code, format!("case={label}:open={}", code.as_str())))?;
            let request = turn_request(suite.config.fixture, "permission")
                .map_err(|code| contract_error(code, format!("case={label}:request=failed")))?;
            let mut sink = RecordingSink::collector();
            let bound = first_frame_bound(&suite.config);
            let outcome = timeout(bound, session.turn(request, &mut sink)).await;
            let prompts = prompt_count(&temp);
            let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Err(code) = close {
                return Err(contract_error(
                    code,
                    format!("case={label}:close={}", code.as_str()),
                ));
            }
            let outcome = match outcome {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(error)) => {
                    return Err(contract_error(
                        error.code,
                        format!("case={label}:refusal={}", error.code.as_str()),
                    ));
                }
                Err(_) => {
                    return Err(contract_error(
                        Refusal::Timeout,
                        format!("case={label}:outer_timeout=true"),
                    ));
                }
            };
            let requests = handler.as_ref().map_or(0, |h| h.requests().len());
            let expected_requests = if decision.is_some() { 1 } else { 0 };
            if requests != expected_requests || prompts != 1 {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!(
                        "case={label}:requests={requests}; expected={expected_requests}; prompt_writes={prompts}"
                    ),
                ));
            }
            match suite.config.fixture {
                FixtureKind::Acp => {
                    let expected_stop = if label == "allow" {
                        StopReason::EndTurn
                    } else {
                        StopReason::Cancelled
                    };
                    if outcome.stop != expected_stop {
                        return Err(contract_error(
                            Refusal::ProtocolError,
                            format!(
                                "case={label}:stop={:?}; expected={expected_stop:?}",
                                outcome.stop
                            ),
                        ));
                    }
                }
                FixtureKind::Claude => {
                    let log = read_jsonl(&temp.path().join("fixture-permissions.log"));
                    let observed = log
                        .last()
                        .and_then(|line| {
                            let response = line.pointer("/response/response")?;
                            Some((
                                response
                                    .get("behavior")
                                    .and_then(serde_json::Value::as_str)?
                                    .to_owned(),
                                response
                                    .get("interrupt")
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(false),
                            ))
                        })
                        .unwrap_or_default();
                    let expected_interrupt = label == "cancel";
                    if outcome.stop != StopReason::EndTurn
                        || observed.0 != expected_decision
                        || observed.1 != expected_interrupt
                    {
                        return Err(contract_error(
                            Refusal::ProtocolError,
                            format!(
                                "case={label}:behavior={}; interrupt={}; expected={expected_decision}:{expected_interrupt}",
                                observed.0, observed.1
                            ),
                        ));
                    }
                }
                FixtureKind::Codex => {
                    let expected_output = if label == "allow" {
                        "approved"
                    } else {
                        "declined"
                    };
                    let frames = sink.frames();
                    let matched = frames.iter().any(|frame| {
                        matches!(frame, TurnFrame::ToolCallUpdate { output, .. } if output == expected_output)
                    });
                    if outcome.stop != StopReason::EndTurn || !matched {
                        return Err(contract_error(
                            Refusal::ProtocolError,
                            format!(
                                "case={label}:expected_output={expected_output}; frames={frames:?}"
                            ),
                        ));
                    }
                }
                _ => {}
            }
            evidence.push(format!(
                "case={label}:decision={expected_decision}:requests={requests}:prompt_writes={prompts}"
            ));
        }
        Ok((CheckStatus::Pass, evidence))
    }
}

async fn contract_multimodal(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if !suite.driver.supports_multimodal() {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let session =
            open_fixture_profile(suite, "basic", &temp, contract_profile(suite), |options| {
                options
            })
            .await
            .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
        let mut sink = RecordingSink::collector();
        let blocks = multimodal_probe_blocks(&temp)
            .map_err(|code| contract_error(code, "multimodal_blocks=failed"))?;
        let result = session
            .turn(TurnRequest::multimodal(blocks), &mut sink)
            .await;
        let prompts = prompt_count(&temp);
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return match result {
            Err(error)
                if error.code == Refusal::Unsupported
                    && !error.prompt_dispatched
                    && prompts == 0 =>
            {
                Ok((
                    CheckStatus::Pass,
                    vec![
                        format!("fixture={fixture}"),
                        "supported=false".to_owned(),
                        "refusal=UNSUPPORTED".to_owned(),
                        "prompt_dispatched=false".to_owned(),
                        "prompt_writes=0".to_owned(),
                    ],
                ))
            }
            Err(error) => Err(contract_error(
                error.code,
                format!(
                    "unexpected_refusal={}; prompt_writes={prompts}",
                    error.code.as_str()
                ),
            )),
            Ok(_) => Err(contract_error(
                Refusal::ProtocolError,
                "multimodal_unexpectedly_admitted=true",
            )),
        };
    }
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let session = open_fixture(suite, "multimodal", &temp, &[])
        .await
        .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
    let blocks = multimodal_probe_blocks(&temp)
        .map_err(|code| contract_error(code, "multimodal_blocks=failed"))?;
    let mut sink = RecordingSink::collector();
    let outcome = session
        .turn(TurnRequest::multimodal(blocks), &mut sink)
        .await;
    let prompts = prompt_count(&temp);
    let result = match outcome {
        Ok(outcome) if outcome.stop == StopReason::EndTurn && prompts == 1 => {
            match suite.config.fixture {
                FixtureKind::Acp => read_json_file(&temp.path().join("fixture-last-prompt.json"))
                    .map(|value| value.to_string())
                    .filter(|text| {
                        text.contains("\"type\":\"image\"")
                            && text.contains("AAAA")
                            && text.contains("iVBORw0KGgpmaXh0dXJl")
                    }),
                FixtureKind::Claude => read_json_file(&temp.path().join("fixture-user.json"))
                    .map(|value| value.to_string())
                    .filter(|text| {
                        text.contains("\"type\":\"image\"")
                            && text.contains("AAAA")
                            && text.contains("iVBORw0KGgpmaXh0dXJl")
                            && text.contains("image/png")
                    }),
                FixtureKind::Codex => last_request_params(&temp, "turn/start")
                    .map(|params| params.get("input").cloned().unwrap_or_default().to_string())
                    .filter(|text| {
                        text.contains("data:image/png;base64,AAAA") && text.contains("shot.png")
                    }),
                FixtureKind::Dsh => fs::read_to_string(temp.path().join("fixture-prompts.log"))
                    .ok()
                    .and_then(|log| log.lines().last().map(str::to_owned))
                    .filter(|line| {
                        line.contains("\"type\":\"image\"")
                            && line.contains("AAAA")
                            && line.contains("iVBORw0KGgpmaXh0dXJl")
                    }),
                _ => None,
            }
        }
        Ok(_) => None,
        Err(error) => {
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            return Err(contract_error(
                error.code,
                format!("turn={}; prompt_writes={prompts}", error.code.as_str()),
            ));
        }
    };
    if result.is_none() {
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return Err(contract_error(
            Refusal::ProtocolError,
            format!("multimodal_blocks_missing=true; prompt_writes={prompts}"),
        ));
    }
    let mut evidence = vec![format!("fixture={fixture}"), "supported=true".to_owned()];
    if !matches!(suite.config.fixture, FixtureKind::Acp) {
        let mut refused_sink = RecordingSink::collector();
        let refused = session
            .turn(
                TurnRequest::multimodal([ContentBlock::file_ref("notes.txt", None)]),
                &mut refused_sink,
            )
            .await;
        match refused {
            Err(error)
                if error.code == Refusal::Unsupported
                    && !error.prompt_dispatched
                    && prompt_count(&temp) == 1 =>
            {
                evidence.push("file_ref=refused".to_owned());
            }
            Err(error) => {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    error.code,
                    format!("file_ref_refusal={}", error.code.as_str()),
                ));
            }
            Ok(_) => {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    Refusal::ProtocolError,
                    "file_ref_unexpectedly_admitted=true",
                ));
            }
        }
    }
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    evidence.push("blocks=text,image_base64,image_path".to_owned());
    evidence.push("prompt_writes=1".to_owned());
    Ok((CheckStatus::Pass, evidence))
}

async fn contract_sandbox_policy(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if !suite.driver.supports_sandbox_policy() {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let (runtime, registry) = build_runtime(suite, "basic", &temp, &[])
            .map_err(|code| contract_error(code, "runtime=failed"))?;
        let options = SessionOptions::new(temp.path().to_path_buf())
            .with_profile(contract_profile(suite))
            .with_permission_mode(PermissionMode::DenyAll)
            .with_sandbox_policy(SandboxPolicy::ReadOnly)
            .with_timeout(Some(suite.config.deadline));
        match suite.driver.open(&runtime, &registry, options).await {
            Err(error) if error.code == Refusal::Unsupported && prompt_count(&temp) == 0 => Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=false".to_owned(),
                    "refusal=UNSUPPORTED".to_owned(),
                    "prompt_writes=0".to_owned(),
                ],
            )),
            Err(error) => Err(contract_error(
                error.code,
                format!("unexpected_refusal={}", error.code.as_str()),
            )),
            Ok(session) => {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                Err(contract_error(
                    Refusal::ProtocolError,
                    "sandbox_unexpectedly_admitted=true",
                ))
            }
        }
    } else {
        let cases = [
            (
                SandboxPolicy::ReadOnly,
                "read-only",
                "readOnly",
                "read_only",
            ),
            (
                SandboxPolicy::WorkspaceWrite,
                "workspace-write",
                "workspaceWrite",
                "workspace_write",
            ),
            (
                SandboxPolicy::FullAccess,
                "danger-full-access",
                "dangerFullAccess",
                "full_access",
            ),
        ];
        let mut evidence = vec![format!("fixture={fixture}"), "supported=true".to_owned()];
        for (policy, expected_thread, expected_turn, label) in cases {
            let temp = tempfile::tempdir()
                .map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
            let session = open_fixture_with(suite, "sandbox", &temp, &[], move |options| {
                options
                    .with_permission_mode(PermissionMode::Default)
                    .with_sandbox_policy(policy)
            })
            .await
            .map_err(|code| contract_error(code, format!("case={label}:open={}", code.as_str())))?;
            let mut sink = RecordingSink::collector();
            let turn = session
                .turn(
                    turn_request(suite.config.fixture, "sandbox").unwrap(),
                    &mut sink,
                )
                .await;
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Err(error) = turn {
                return Err(contract_error(
                    error.code,
                    format!("case={label}:turn={}", error.code.as_str()),
                ));
            }
            let thread = last_request_params(&temp, "thread/start");
            let turn = last_request_params(&temp, "turn/start");
            let observed_thread = thread
                .as_ref()
                .and_then(|params| params.get("sandbox"))
                .and_then(serde_json::Value::as_str);
            let observed_turn = turn
                .as_ref()
                .and_then(|params| params.pointer("/sandboxPolicy/type"))
                .and_then(serde_json::Value::as_str);
            if observed_thread != Some(expected_thread) || observed_turn != Some(expected_turn) {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!(
                        "case={label}:thread={:?}; turn={:?}",
                        observed_thread, observed_turn
                    ),
                ));
            }
            evidence.push(format!(
                "case={label}:thread={expected_thread}:turn={expected_turn}"
            ));
        }
        Ok((CheckStatus::Pass, evidence))
    }
}

fn args_contain_pair(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

async fn contract_resume_token(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if !suite.driver.declared().resume {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let profiles = suite.driver.supported_profiles();
        let expected = if profiles.contains(&SessionProfile::Agentic) {
            Refusal::Unsupported
        } else {
            Refusal::InvalidInput
        };
        let (runtime, registry) = build_runtime(suite, "basic", &temp, &[])
            .map_err(|code| contract_error(code, "runtime=failed"))?;
        let options = SessionOptions::new(temp.path().to_path_buf())
            .with_profile(contract_profile(suite))
            .with_timeout(Some(suite.config.deadline))
            .with_resume(Some("fixture-resume-token".to_owned()));
        return match suite.driver.open(&runtime, &registry, options).await {
            Err(error) if error.code == expected && prompt_count(&temp) == 0 => Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=false".to_owned(),
                    format!("refusal={}", expected.as_str()),
                    "prompt_writes=0".to_owned(),
                ],
            )),
            Err(error) => Err(contract_error(
                error.code,
                format!("unexpected_refusal={}", error.code.as_str()),
            )),
            Ok(session) => {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                Err(contract_error(
                    Refusal::ProtocolError,
                    "resume_unexpectedly_admitted=true",
                ))
            }
        };
    }
    let plan = if matches!(suite.config.fixture, FixtureKind::Acp) {
        "resume"
    } else {
        "basic"
    };
    let first =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let session = open_fixture_with(suite, plan, &first, &[], |options| {
        if matches!(suite.config.fixture, FixtureKind::PiRpc) {
            options.with_persist_session(true)
        } else {
            options
        }
    })
    .await
    .map_err(|code| contract_error(code, format!("fresh_open={}", code.as_str())))?;
    if matches!(suite.config.fixture, FixtureKind::Claude) {
        let mut sink = RecordingSink::collector();
        let turn = session
            .turn(
                turn_request(suite.config.fixture, "seed").unwrap(),
                &mut sink,
            )
            .await;
        if let Err(error) = turn {
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            return Err(contract_error(
                error.code,
                format!("seed_turn={}", error.code.as_str()),
            ));
        }
    }
    let token = session.resume_token();
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    let Some(token) = token.filter(|token| !token.is_empty()) else {
        return Err(contract_error(
            Refusal::ProtocolError,
            "resume_token_missing=true",
        ));
    };
    let second =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let resume_token = token.clone();
    let resumed = open_fixture_with(suite, plan, &second, &[], move |options| {
        options.with_resume(Some(resume_token.clone()))
    })
    .await
    .map_err(|code| contract_error(code, format!("resume_open={}", code.as_str())))?;
    let mut evidence = vec![format!("fixture={fixture}"), "supported=true".to_owned()];
    match suite.config.fixture {
        FixtureKind::Acp => {
            let load = read_json_file(&second.path().join("fixture-load.json"));
            let loaded = load
                .as_ref()
                .and_then(|value| value.pointer("/params/sessionId"))
                .and_then(serde_json::Value::as_str);
            if resumed.resume_token().as_deref() != Some(token.as_str())
                || loaded != Some(token.as_str())
            {
                let _ = close_session(resumed.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("session_load_token_mismatch={loaded:?}"),
                ));
            }
        }
        FixtureKind::Claude => {
            let mut sink = RecordingSink::collector();
            let turn = resumed
                .turn(
                    turn_request(suite.config.fixture, "resume").unwrap(),
                    &mut sink,
                )
                .await;
            let args: Vec<String> = read_json_file(&second.path().join("fixture-args.json"))
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            if turn.is_err()
                || resumed.resume_token().as_deref() != Some(token.as_str())
                || !args_contain_pair(&args, "--resume", &token)
            {
                let _ = close_session(resumed.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("claude_resume_args={args:?}"),
                ));
            }
        }
        FixtureKind::Codex => {
            let resume = last_request_params(&second, "thread/resume");
            let resumed_token = resume
                .as_ref()
                .and_then(|params| params.get("threadId"))
                .and_then(serde_json::Value::as_str);
            if resumed.resume_token().as_deref() != Some(token.as_str())
                || resumed_token != Some(token.as_str())
            {
                let _ = close_session(resumed.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("codex_thread_resume_mismatch={resumed_token:?}"),
                ));
            }
        }
        FixtureKind::Dsh => {
            let resume = read_json_file(&second.path().join("fixture-resume.json"));
            let resumed_token = resume
                .as_ref()
                .and_then(|params| params.get("sessionId"))
                .and_then(serde_json::Value::as_str);
            let mut sink = RecordingSink::collector();
            let turn = resumed
                .turn(
                    turn_request(suite.config.fixture, "resume").unwrap(),
                    &mut sink,
                )
                .await;
            if turn.is_err()
                || resumed.resume_token().as_deref() != Some(token.as_str())
                || resumed_token != Some(token.as_str())
            {
                let _ = close_session(resumed.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("dsh_resume_token_mismatch={resumed_token:?}"),
                ));
            }
        }
        FixtureKind::PiRpc => {
            let mut sink = RecordingSink::collector();
            let turn = resumed
                .turn(
                    turn_request(suite.config.fixture, "resume").unwrap(),
                    &mut sink,
                )
                .await;
            let args: Vec<String> = read_json_file(&second.path().join("fixture-args.json"))
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            if turn.is_err()
                || resumed.resume_token().as_deref() != Some(token.as_str())
                || !args_contain_pair(&args, "--session", &token)
            {
                let _ = close_session(resumed.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("pi_resume_args={args:?}"),
                ));
            }
        }
        _ => {}
    }
    let _ = close_session(resumed.as_ref(), close_bound(&suite.config)).await;
    evidence.push("closed_loop=true".to_owned());
    evidence.push("token_roundtrip=true".to_owned());
    Ok((CheckStatus::Pass, evidence))
}

async fn contract_steer(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if !suite.driver.supports_steering() {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let session =
            open_fixture_profile(suite, "basic", &temp, contract_profile(suite), |options| {
                options
            })
            .await
            .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
        let result = session.steer("redirect".to_owned()).await;
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return match result {
            Err(error) if error.code == Refusal::Unsupported => Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=false".to_owned(),
                    "refusal=UNSUPPORTED".to_owned(),
                ],
            )),
            Err(error) => Err(contract_error(
                error.code,
                format!("unexpected_refusal={}", error.code.as_str()),
            )),
            Ok(()) => Err(contract_error(
                Refusal::ProtocolError,
                "steer_unexpectedly_admitted=true",
            )),
        };
    }
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let session = open_fixture(suite, "steer", &temp, &[])
        .await
        .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
    let session = Arc::<dyn Session>::from(session);
    let sink = RecordingSink::collector();
    let request = turn_request(suite.config.fixture, "steer").unwrap();
    let task = spawn_turn(session.clone(), request, sink.clone());
    let bound = first_frame_bound(&suite.config);
    if let Err(code) = wait_prompt_count(&temp, 1, bound).await {
        task.abort();
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return Err(contract_error(code, "steer_prompt_not_observed=true"));
    }
    let steer = timeout(bound, session.steer("redirect".to_owned())).await;
    if !matches!(steer, Ok(Ok(()))) {
        task.abort();
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return Err(contract_error(
            Refusal::ProtocolError,
            "steer_delivery_failed=true",
        ));
    }
    let joined = timeout(bound, task).await;
    let frames = sink.frames();
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    let outcome = match joined {
        Ok(Ok(Ok(outcome))) => outcome,
        Ok(Ok(Err(error))) => {
            return Err(contract_error(
                error.code,
                format!("turn_refusal={}", error.code.as_str()),
            ));
        }
        Ok(Err(_)) => {
            return Err(contract_error(
                Refusal::Internal,
                "steer_turn_join_failed=true",
            ));
        }
        Err(_) => {
            return Err(contract_error(Refusal::Timeout, "steer_turn_timeout=true"));
        }
    };
    if outcome.stop != StopReason::EndTurn
        || !frames
            .iter()
            .any(|frame| matches!(frame, TurnFrame::Text { delta } if delta == "steered"))
    {
        return Err(contract_error(
            Refusal::ProtocolError,
            format!("steered_frame_missing=true; frames={frames:?}"),
        ));
    }
    match suite.config.fixture {
        FixtureKind::Codex => {
            let steer_params = last_request_params(&temp, "turn/steer");
            let text = steer_params
                .as_ref()
                .and_then(|params| params.pointer("/input/0/text"))
                .and_then(serde_json::Value::as_str);
            if text != Some("redirect") {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("turn_steer_text={text:?}"),
                ));
            }
        }
        FixtureKind::Dsh => {
            let prompts =
                fs::read_to_string(temp.path().join("fixture-prompts.log")).unwrap_or_default();
            let lines: Vec<&str> = prompts.lines().filter(|l| !l.trim().is_empty()).collect();
            let text = lines
                .get(1)
                .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .and_then(|value| {
                    value
                        .pointer("/params/contentBlocks/0/text")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                });
            if text.as_deref() != Some("redirect") {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("dsh_steer_text={text:?}"),
                ));
            }
        }
        FixtureKind::PiRpc => {
            let steers =
                fs::read_to_string(temp.path().join("fixture-steers.log")).unwrap_or_default();
            let message = steers
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .next_back()
                .and_then(|value| {
                    value
                        .get("message")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                });
            if message.as_deref() != Some("redirect") {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("pi_steer_message={message:?}"),
                ));
            }
        }
        _ => {}
    }
    Ok((
        CheckStatus::Pass,
        vec![
            format!("fixture={fixture}"),
            "supported=true".to_owned(),
            "steered=true".to_owned(),
            "prompt_writes=1".to_owned(),
        ],
    ))
}

async fn contract_set_model(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if !suite.driver.supports_set_model() {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let session =
            open_fixture_profile(suite, "basic", &temp, contract_profile(suite), |options| {
                options
            })
            .await
            .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
        let result = session.set_model(ModelSelection::new("other-model")).await;
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return match result {
            Err(error) if error.code == Refusal::Unsupported => Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=false".to_owned(),
                    "refusal=UNSUPPORTED".to_owned(),
                ],
            )),
            Err(error) => Err(contract_error(
                error.code,
                format!("unexpected_refusal={}", error.code.as_str()),
            )),
            Ok(()) => Err(contract_error(
                Refusal::ProtocolError,
                "set_model_unexpectedly_admitted=true",
            )),
        };
    }
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    match suite.config.fixture {
        FixtureKind::Acp => {
            let session = open_fixture(suite, "model-config", &temp, &[])
                .await
                .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
            let switched = session
                .set_model(ModelSelection::new("fixture-model-b"))
                .await;
            let current = session.current_model().await;
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            match (switched, current) {
                (Ok(()), Ok(Some(model))) if model.model_id == "fixture-model-b" => Ok((
                    CheckStatus::Pass,
                    vec![
                        format!("fixture={fixture}"),
                        "supported=true".to_owned(),
                        "model=fixture-model-b".to_owned(),
                    ],
                )),
                (Err(error), _) => Err(contract_error(
                    error.code,
                    format!("set_model={}", error.code.as_str()),
                )),
                (_, Err(error)) => Err(contract_error(
                    error.code,
                    format!("current_model={}", error.code.as_str()),
                )),
                _ => Err(contract_error(
                    Refusal::ProtocolError,
                    "acp_current_model_mismatch=true",
                )),
            }
        }
        FixtureKind::Codex => {
            let session = open_fixture(suite, "basic", &temp, &[])
                .await
                .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
            let switched = session
                .set_model(
                    ModelSelection::new("fixture-model-b")
                        .with_provider(Some("fixture".to_owned())),
                )
                .await;
            if let Err(error) = switched {
                let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
                return Err(contract_error(
                    error.code,
                    format!("set_model={}", error.code.as_str()),
                ));
            }
            let mut sink = RecordingSink::collector();
            let turn = session
                .turn(
                    turn_request(suite.config.fixture, "model").unwrap(),
                    &mut sink,
                )
                .await;
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Err(error) = turn {
                return Err(contract_error(
                    error.code,
                    format!("turn={}", error.code.as_str()),
                ));
            }
            let params = last_request_params(&temp, "turn/start");
            let model = params
                .as_ref()
                .and_then(|params| params.get("model"))
                .and_then(serde_json::Value::as_str);
            if model != Some("fixture-model-b") {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("codex_model={model:?}"),
                ));
            }
            Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=true".to_owned(),
                    "model=fixture-model-b".to_owned(),
                ],
            ))
        }
        FixtureKind::PiRpc => {
            let session = open_fixture(suite, "basic", &temp, &[])
                .await
                .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
            let switched = session
                .set_model(
                    ModelSelection::new("next-model").with_provider(Some("other".to_owned())),
                )
                .await;
            let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
            if let Err(error) = switched {
                return Err(contract_error(
                    error.code,
                    format!("set_model={}", error.code.as_str()),
                ));
            }
            let commands =
                fs::read_to_string(temp.path().join("fixture-commands.log")).unwrap_or_default();
            let recorded = commands.lines().rev().find(|line| {
                line.contains("\"type\":\"set_model\"")
                    && line.contains("next-model")
                    && line.contains("other")
            });
            if recorded.is_none() {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    "pi_set_model_command_missing=true",
                ));
            }
            Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=true".to_owned(),
                    "model=next-model".to_owned(),
                    "provider=other".to_owned(),
                ],
            ))
        }
        _ => Ok((
            CheckStatus::Skip {
                reason: "driver has no set_model path".to_owned(),
            },
            vec![format!("fixture={fixture}")],
        )),
    }
}

async fn contract_structured_shot(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    let schema = json!({
        "type": "object",
        "properties": {"answer": {"type": "integer"}},
        "required": ["answer"]
    });
    if !suite.driver.structured_shot_support().is_supported() {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let session =
            open_fixture_profile(suite, "basic", &temp, contract_profile(suite), |options| {
                options
            })
            .await
            .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
        let mut sink = RecordingSink::collector();
        let task = StructuredShotTask::new("compute".to_owned(), schema);
        let result = session
            .turn(TurnRequest::StructuredShot(task), &mut sink)
            .await;
        let prompts = prompt_count(&temp);
        let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
        return match result {
            Err(error)
                if error.code == Refusal::Unsupported
                    && !error.prompt_dispatched
                    && prompts == 0 =>
            {
                Ok((
                    CheckStatus::Pass,
                    vec![
                        format!("fixture={fixture}"),
                        "supported=false".to_owned(),
                        "refusal=UNSUPPORTED".to_owned(),
                        "prompt_dispatched=false".to_owned(),
                    ],
                ))
            }
            Err(error) => Err(contract_error(
                error.code,
                format!(
                    "unexpected_refusal={}; prompt_writes={prompts}",
                    error.code.as_str()
                ),
            )),
            Ok(_) => Err(contract_error(
                Refusal::ProtocolError,
                "structured_shot_unexpectedly_admitted=true",
            )),
        };
    }
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let plan = if matches!(suite.config.fixture, FixtureKind::OmpStructuredShot) {
        "basic"
    } else {
        "structured-shot"
    };
    let session = open_fixture_profile(
        suite,
        plan,
        &temp,
        SessionProfile::StructuredShot,
        |options| options,
    )
    .await
    .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
    let mut sink = RecordingSink::collector();
    let outcome = session
        .turn(
            TurnRequest::StructuredShot(StructuredShotTask::new(
                "compute".to_owned(),
                schema.clone(),
            )),
            &mut sink,
        )
        .await;
    let frames = sink.frames();
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    match outcome {
        Err(error) => Err(contract_error(
            error.code,
            format!("turn={}", error.code.as_str()),
        )),
        Ok(outcome) if outcome.stop != StopReason::EndTurn => Err(contract_error(
            Refusal::ProtocolError,
            format!("stop={:?}", outcome.stop),
        )),
        Ok(_) => {
            match suite.config.fixture {
                FixtureKind::Claude => {
                    let expected = json!({"answer": 42});
                    let text = frames.iter().find_map(|frame| match frame {
                        TurnFrame::Text { delta } => Some(delta.clone()),
                        _ => None,
                    });
                    let valid = text
                        .as_deref()
                        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                        .is_some_and(|value| value == expected);
                    let args: Vec<String> = read_json_file(&temp.path().join("fixture-args.json"))
                        .and_then(|value| serde_json::from_value(value).ok())
                        .unwrap_or_default();
                    let schema_flag = args
                        .iter()
                        .position(|arg| arg == "--json-schema")
                        .and_then(|index| args.get(index + 1))
                        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
                        .is_some_and(|value| value == schema);
                    if !valid || !schema_flag {
                        return Err(contract_error(
                            Refusal::ProtocolError,
                            format!(
                                "claude_structured_output_valid={valid}; schema_flag={schema_flag}"
                            ),
                        ));
                    }
                }
                FixtureKind::Codex => {
                    let thread = last_request_params(&temp, "thread/start");
                    let turn = last_request_params(&temp, "turn/start");
                    let ephemeral = thread
                        .as_ref()
                        .and_then(|params| params.get("ephemeral"))
                        .and_then(serde_json::Value::as_bool);
                    let output_schema = turn.as_ref().and_then(|params| params.get("outputSchema"));
                    if ephemeral != Some(true) || output_schema != Some(&schema) {
                        return Err(contract_error(
                            Refusal::ProtocolError,
                            format!(
                                "codex_ephemeral={ephemeral:?}; output_schema_present={}",
                                output_schema.is_some()
                            ),
                        ));
                    }
                }
                FixtureKind::OmpStructuredShot => {
                    let text = frames.iter().find_map(|frame| match frame {
                        TurnFrame::Text { delta } => Some(delta.clone()),
                        _ => None,
                    });
                    let valid = text
                        .as_deref()
                        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                        .is_some_and(|value| value == json!({"answer": "structured-ok"}));
                    if !valid {
                        return Err(contract_error(
                            Refusal::ProtocolError,
                            format!("omp_structured_output_invalid=true; frames={frames:?}"),
                        ));
                    }
                }
                _ => {}
            }
            Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=true".to_owned(),
                    "structured_output=true".to_owned(),
                ],
            ))
        }
    }
}

async fn contract_rich_usage(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if matches!(
        suite.config.fixture,
        FixtureKind::Dsh | FixtureKind::OmpStructuredShot
    ) {
        return Ok((
            CheckStatus::Skip {
                reason: "driver does not report usage".to_owned(),
            },
            vec![format!("fixture={fixture}"), "usage=none".to_owned()],
        ));
    }
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let session = open_fixture(suite, "rich", &temp, &[])
        .await
        .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
    let mut sink = RecordingSink::collector();
    let outcome = session
        .turn(
            turn_request(suite.config.fixture, "usage").unwrap(),
            &mut sink,
        )
        .await;
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    let outcome = match outcome {
        Ok(outcome) if outcome.stop == StopReason::EndTurn => outcome,
        Ok(outcome) => {
            return Err(contract_error(
                Refusal::ProtocolError,
                format!("stop={:?}", outcome.stop),
            ));
        }
        Err(error) => {
            return Err(contract_error(
                error.code,
                format!("turn={}", error.code.as_str()),
            ));
        }
    };
    let Some(usage) = outcome.usage else {
        return Err(contract_error(Refusal::ProtocolError, "usage_missing=true"));
    };
    let matches = match suite.config.fixture {
        FixtureKind::Acp => {
            usage.input_tokens == 0
                && usage.output_tokens == 0
                && usage.context_window_used == Some(1200)
                && usage.context_window_size == Some(8192)
                && usage.cost_usd == Some(0.25)
        }
        FixtureKind::Claude => {
            usage
                == Usage {
                    input_tokens: 100,
                    output_tokens: 20,
                    cache_read_tokens: Some(40),
                    cache_write_tokens: Some(10),
                    reasoning_tokens: Some(5),
                    cost_usd: Some(0.25),
                    context_window_used: Some(100),
                    context_window_size: Some(200_000),
                }
        }
        FixtureKind::Codex => {
            usage.input_tokens == 100
                && usage.output_tokens == 20
                && usage.cache_read_tokens == Some(40)
                && usage.cache_write_tokens == Some(10)
                && usage.reasoning_tokens == Some(5)
                && usage.context_window_used == Some(120)
                && usage.context_window_size == Some(200_000)
        }
        FixtureKind::OmpRpc => usage.input_tokens == 7 && usage.output_tokens == 13,
        FixtureKind::PiRpc => usage.input_tokens == 10 && usage.output_tokens == 20,
        _ => false,
    };
    if !matches {
        return Err(contract_error(
            Refusal::ProtocolError,
            format!("usage_mismatch={usage:?}"),
        ));
    }
    Ok((
        CheckStatus::Pass,
        vec![
            format!("fixture={fixture}"),
            "supported=true".to_owned(),
            format!(
                "usage=input:{},output:{},cache_read:{:?},cache_write:{:?},reasoning:{:?},cost:{:?},context:{:?}/{:?}",
                usage.input_tokens,
                usage.output_tokens,
                usage.cache_read_tokens,
                usage.cache_write_tokens,
                usage.reasoning_tokens,
                usage.cost_usd,
                usage.context_window_used,
                usage.context_window_size
            ),
        ],
    ))
}

async fn contract_structured_tool_update(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    if matches!(
        suite.config.fixture,
        FixtureKind::OmpRpc | FixtureKind::OmpStructuredShot
    ) {
        return Ok((
            CheckStatus::Skip {
                reason: "driver does not emit tool call updates".to_owned(),
            },
            vec![format!("fixture={fixture}")],
        ));
    }
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let session = open_fixture(suite, "rich", &temp, &[])
        .await
        .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
    let mut sink = RecordingSink::collector();
    let outcome = session
        .turn(
            turn_request(suite.config.fixture, "tools").unwrap(),
            &mut sink,
        )
        .await;
    let frames = sink.frames();
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    if let Err(error) = outcome {
        return Err(contract_error(
            error.code,
            format!("turn={}", error.code.as_str()),
        ));
    }
    let updates: Vec<&TurnFrame> = frames
        .iter()
        .filter(|frame| matches!(frame, TurnFrame::ToolCallUpdate { .. }))
        .collect();
    let structured = match suite.config.fixture {
        FixtureKind::Acp => {
            frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Completed),
                        is_error: Some(false),
                        exit_code: Some(0),
                        diff: Some(diff),
                    } if id == "call-1"
                        && output == r#"{"exitCode":0}"#
                        && diff.contains("-old line")
                        && diff.contains("+new line")
                )
            }) && frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Failed),
                        is_error: Some(true),
                        exit_code: None,
                        ..
                    } if id == "call-2" && output == "term-1"
                )
            })
        }
        FixtureKind::Claude => {
            frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Completed),
                        is_error: Some(false),
                        ..
                    } if id == "mcp-1" && output == "mcp-ok"
                )
            }) && frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Failed),
                        is_error: Some(true),
                        ..
                    } if id == "toolu_1" && output == "failed"
                )
            })
        }
        FixtureKind::Codex => {
            frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Completed),
                        is_error: Some(false),
                        exit_code: Some(0),
                        ..
                    } if id == "cmd-1" && output == "done"
                )
            }) && frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Failed),
                        is_error: Some(true),
                        exit_code: Some(2),
                        ..
                    } if id == "cmd-2" && output == "boom"
                )
            })
        }
        FixtureKind::Dsh => {
            frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Completed),
                        is_error: Some(false),
                        ..
                    } if id == "tool-ok" && output == "done"
                )
            }) && frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Failed),
                        is_error: Some(true),
                        ..
                    } if id == "tool-bad" && output == "boom"
                )
            })
        }
        FixtureKind::PiRpc => {
            frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Completed),
                        is_error: Some(false),
                        ..
                    } if id == "call-1" && output == "done"
                )
            }) && frames.iter().any(|frame| {
                matches!(
                    frame,
                    TurnFrame::ToolCallUpdate {
                        id,
                        output,
                        status: Some(ToolCallStatus::Failed),
                        is_error: Some(true),
                        ..
                    } if id == "call-2" && output == "boom"
                )
            })
        }
        _ => false,
    };
    if !structured {
        return Err(contract_error(
            Refusal::ProtocolError,
            format!("structured_tool_updates=false; frames={frames:?}"),
        ));
    }
    Ok((
        CheckStatus::Pass,
        vec![
            format!("fixture={fixture}"),
            "supported=true".to_owned(),
            format!("tool_call_updates={}", updates.len()),
            "structured=true".to_owned(),
        ],
    ))
}

async fn contract_model_catalog(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    let source = match suite.config.fixture {
        FixtureKind::Codex => Some(CatalogSource::CodexModelList),
        FixtureKind::Dsh => Some(CatalogSource::DshDumpConfig),
        FixtureKind::OmpRpc => Some(CatalogSource::OmpRpcAvailableModels),
        FixtureKind::PiRpc => Some(CatalogSource::PiRpcAvailableModels),
        _ => None,
    };
    let Some(source) = source else {
        let temp =
            tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
        let (runtime, registry) = build_runtime(suite, "basic", &temp, &[])
            .map_err(|code| contract_error(code, "runtime=failed"))?;
        return match suite.driver.list_models(&runtime, &registry).await {
            Err(error) if error.code == Refusal::Unsupported => Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=false".to_owned(),
                    "refusal=UNSUPPORTED".to_owned(),
                ],
            )),
            Err(error) => Err(contract_error(
                error.code,
                format!("unexpected_refusal={}", error.code.as_str()),
            )),
            Ok(catalog) => Err(contract_error(
                Refusal::ProtocolError,
                format!(
                    "catalog_unexpectedly_listed={} providers",
                    catalog.providers.len()
                ),
            )),
        };
    };
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let plan = if matches!(suite.config.fixture, FixtureKind::Codex) {
        "catalog"
    } else {
        "basic"
    };
    let (runtime, registry) = build_runtime_catalog(suite, plan, &temp, &[], Some(source))
        .map_err(|code| contract_error(code, format!("runtime={}", code.as_str())))?;
    match suite.driver.list_models(&runtime, &registry).await {
        Ok(catalog) if catalog.source == source => {
            let provider_count = catalog.providers.len();
            let model_count: usize = catalog
                .providers
                .iter()
                .map(|provider| provider.models.len())
                .sum();
            if provider_count == 0 || model_count == 0 {
                return Err(contract_error(
                    Refusal::ProtocolError,
                    format!("catalog_empty=true; providers={provider_count}; models={model_count}"),
                ));
            }
            Ok((
                CheckStatus::Pass,
                vec![
                    format!("fixture={fixture}"),
                    "supported=true".to_owned(),
                    format!("source={}", source.as_str()),
                    format!("providers={provider_count}"),
                    format!("models={model_count}"),
                ],
            ))
        }
        Ok(catalog) => Err(contract_error(
            Refusal::ProtocolError,
            format!("catalog_source_mismatch={}", catalog.source.as_str()),
        )),
        Err(error) => Err(contract_error(
            error.code,
            format!("catalog_error={}", error.code.as_str()),
        )),
    }
}

async fn contract_refusal_prompt_dispatched(
    suite: &Suite,
) -> Result<(CheckStatus, Vec<String>), (Refusal, Vec<String>)> {
    let fixture = fixture_name(suite.config.fixture);
    let expected_post = match suite.config.fixture {
        FixtureKind::Acp | FixtureKind::Claude | FixtureKind::Codex | FixtureKind::OmpRpc => {
            Refusal::RateLimited
        }
        _ => Refusal::ProtocolError,
    };
    let temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let session = open_fixture(suite, "prompt-error", &temp, &[])
        .await
        .map_err(|code| contract_error(code, format!("open={}", code.as_str())))?;
    let mut sink = RecordingSink::collector();
    let request = turn_request(suite.config.fixture, "limited").unwrap();
    let post = timeout(
        first_frame_bound(&suite.config),
        session.turn(request, &mut sink),
    )
    .await;
    let _ = close_session(session.as_ref(), close_bound(&suite.config)).await;
    let post = match post {
        Ok(Err(error)) => error,
        Ok(Ok(_)) => {
            return Err(contract_error(
                Refusal::ProtocolError,
                "post_prompt_unexpectedly_completed=true",
            ));
        }
        Err(_) => {
            return Err(contract_error(
                Refusal::Timeout,
                "post_prompt_outer_timeout=true",
            ));
        }
    };
    if post.code != expected_post || !post.prompt_dispatched {
        return Err(contract_error(
            Refusal::ProtocolError,
            format!(
                "post_prompt_code={}; expected={}; dispatched={}",
                post.code.as_str(),
                expected_post.as_str(),
                post.prompt_dispatched
            ),
        ));
    }
    let pre_temp =
        tempfile::tempdir().map_err(|_| contract_error(Refusal::Internal, "tempdir=failed"))?;
    let pre_session = open_fixture_profile(
        suite,
        "basic",
        &pre_temp,
        contract_profile(suite),
        |options| options,
    )
    .await
    .map_err(|code| contract_error(code, format!("pre_open={}", code.as_str())))?;
    let pre_request = match suite.config.fixture {
        FixtureKind::Claude | FixtureKind::Codex => {
            TurnRequest::multimodal([ContentBlock::file_ref("notes.txt", None)])
        }
        FixtureKind::OmpStructuredShot => TurnRequest::agentic("unsupported"),
        _ => TurnRequest::StructuredShot(StructuredShotTask::new(
            "unsupported".to_owned(),
            json!({"type": "object"}),
        )),
    };
    let mut pre_sink = RecordingSink::collector();
    let pre = pre_session.turn(pre_request, &mut pre_sink).await;
    let pre_prompts = prompt_count(&pre_temp);
    let _ = close_session(pre_session.as_ref(), close_bound(&suite.config)).await;
    let pre = match pre {
        Err(error) if error.code == Refusal::Unsupported => error,
        Err(error) => {
            return Err(contract_error(
                error.code,
                format!("pre_prompt_refusal={}", error.code.as_str()),
            ));
        }
        Ok(_) => {
            return Err(contract_error(
                Refusal::ProtocolError,
                "pre_prompt_unexpectedly_admitted=true",
            ));
        }
    };
    if pre.prompt_dispatched || pre_prompts != 0 {
        return Err(contract_error(
            Refusal::ProtocolError,
            format!(
                "pre_prompt_dispatched={}; prompt_writes={pre_prompts}",
                pre.prompt_dispatched
            ),
        ));
    }
    Ok((
        CheckStatus::Pass,
        vec![
            format!("fixture={fixture}"),
            format!("post_prompt_code={}", post.code.as_str()),
            format!(
                "post_prompt_recovery={}",
                post.code.recovery_class().as_str()
            ),
            "post_prompt_dispatched=true".to_owned(),
            format!("pre_prompt_code={}", pre.code.as_str()),
            "pre_prompt_dispatched=false".to_owned(),
            "pre_prompt_writes=0".to_owned(),
        ],
    ))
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
