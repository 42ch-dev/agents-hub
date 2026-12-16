use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv, ShellAnswer};
use agents_hub_core::manifest::Manifest;
use agents_hub_core::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimClass, ReclaimProof,
    ReclaimReason, ReclaimRequest, SpawnSpec, StdioMode, Supervisor, TreeExit,
};
use agents_hub_core::{
    AgenticSession, Attestation, Capabilities, DenyAll, Destination, DriverId, FrameSink,
    McpServer, McpTransport, PureReasoning, Refusal, Refused, RuntimeHandle, RuntimeRegistry, Sdk,
    Session, SessionOptions, SessionSeal, StopReason, Transport, TurnFrame, TurnOutcome,
    TurnRequest, VerifiedRuntime,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::{
    CheckName, CheckResult, CheckStatus, ConformanceConfig, ConformanceReport, FixtureKind,
    ReclaimProofReport, Suite,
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
}

fn fixture_protocol(fixture: FixtureKind) -> &'static str {
    match fixture {
        FixtureKind::Acp => "acp",
        FixtureKind::Codex => "codex",
        FixtureKind::Claude => "claude",
        FixtureKind::Dsh => "dsh",
        FixtureKind::OmpRpc => "omp-rpc",
    }
}

fn driver_name(driver: DriverId) -> &'static str {
    match driver {
        DriverId::Acp => "acp",
        DriverId::Codex => "codex",
    }
}

fn build_runtime(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
) -> Result<(RuntimeHandle, RuntimeRegistry), Refusal> {
    let mut args = vec![
        "--internal-fixture".to_owned(),
        fixture_protocol(suite.config.fixture).to_owned(),
        "--plan".to_owned(),
        plan.to_owned(),
        "--prompt-count-file".to_owned(),
        temp.path()
            .join("prompt-count")
            .to_string_lossy()
            .into_owned(),
    ];
    for (flag, value) in extra {
        args.push((*flag).to_owned());
        args.push((*value).to_owned());
    }
    let transport = match suite.config.fixture {
        FixtureKind::Acp => Transport::Acp { args: args.clone() },
        FixtureKind::Codex => Transport::NativeSdk {
            sdk: Sdk::Codex,
            args: args.clone(),
        },
        FixtureKind::Claude | FixtureKind::Dsh | FixtureKind::OmpRpc => {
            return Err(Refusal::Unsupported);
        }
    };
    let verified = VerifiedRuntime::verify(
        format!("conformance-{}", fixture_protocol(suite.config.fixture)),
        transport,
        &suite.binary,
        args,
    )
    .map_err(|error| error.code)?;
    let registry = RuntimeRegistry::new();
    let handle = registry.issue(verified);
    Ok((handle, registry))
}

async fn open_fixture(
    suite: &Suite,
    plan: &str,
    temp: &TempDir,
    extra: &[(&str, &str)],
) -> Result<Box<dyn Session>, Refusal> {
    let (runtime, registry) = build_runtime(suite, plan, temp, extra)?;
    suite
        .driver
        .open(
            &runtime,
            &registry,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd: temp.path().to_path_buf(),
            },
        )
        .await
        .map_err(|error| error.code)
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

struct RecordingSink {
    frames: Mutex<Vec<TurnFrame>>,
    first_tx: Option<mpsc::UnboundedSender<()>>,
}

impl RecordingSink {
    fn collector() -> Arc<Self> {
        Arc::new(Self {
            frames: Mutex::new(Vec::new()),
            first_tx: None,
        })
    }

    fn with_signal() -> (Arc<Self>, mpsc::UnboundedReceiver<()>) {
        let (first_tx, first_rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                frames: Mutex::new(Vec::new()),
                first_tx: Some(first_tx),
            }),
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
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        let first = match self.frames.lock() {
            Ok(mut frames) => {
                let first = frames.is_empty();
                frames.push(frame);
                first
            }
            Err(_) => return Err(Refusal::Internal.into()),
        };
        if first {
            if let Some(tx) = &self.first_tx {
                let _ = tx.send(());
            }
        }
        Ok(())
    }
}

fn spawn_agentic_turn(
    session: Arc<dyn Session>,
    prompt: &str,
    sink: Arc<RecordingSink>,
) -> JoinHandle<Result<TurnOutcome, Refused>> {
    let prompt = prompt.to_owned();
    tokio::spawn(async move {
        let sink_ref: &dyn FrameSink = sink.as_ref();
        session
            .turn(TurnRequest::Agentic { prompt }, sink_ref)
            .await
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
    let trusted = bin.join("conf-tool");
    fs::copy(&suite.binary, &trusted).map_err(|_| Refusal::Internal)?;
    fs::set_permissions(&trusted, fs::Permissions::from_mode(0o755))
        .map_err(|_| Refusal::Internal)?;
    let untrusted = bin.join("conf-untrusted");
    fs::copy(&suite.binary, &untrusted).map_err(|_| Refusal::Internal)?;
    fs::set_permissions(&untrusted, fs::Permissions::from_mode(0o777))
        .map_err(|_| Refusal::Internal)?;

    let manifest = Manifest::parse(
        r#"{"version":1,"entries":[
            {"id":"alias-target","command":"conf-tool","aliases":["conf-alias"],"transport":{"acp":{"args":[]}}},
            {"id":"absent-tool","command":"conf-absent","transport":{"acp":{"args":[]}}},
            {"id":"untrusted-tool","command":"conf-untrusted","transport":{"acp":{"args":[]}}},
            {"id":"detect-only","command":"conf-detect","transport":null}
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
    let uid = fs::metadata(&home)
        .map(|metadata| metadata.uid())
        .unwrap_or(0);
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid,
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    let clean_batches = report
        .answers
        .iter()
        .filter(|answer| matches!(answer, ShellAnswer::Clean(_)))
        .count();
    let detected_entry = manifest
        .normalize("conf-detect")
        .filter(|entry| entry.transport.is_none())
        .is_some();
    let mut verified = 0usize;
    let mut absent = 0usize;
    let mut untrusted_count = 0usize;
    let mut probe_failed = 0usize;
    let mut detected_candidates = 0usize;
    for (command, verdict) in &report.candidates {
        match (command.as_str(), verdict) {
            ("conf-tool", Discovered::Verified(_)) => verified += 1,
            ("conf-absent", Discovered::NotInstalled) => absent += 1,
            ("conf-untrusted", Discovered::UntrustedFile(_)) => untrusted_count += 1,
            ("conf-detect", _) => detected_candidates += 1,
            (_, Discovered::ProbeFailed(_)) => probe_failed += 1,
            _ => {}
        }
    }
    let evidence = vec![
        "alias=canonical".to_owned(),
        format!("verified={verified}"),
        format!("not_installed={absent}"),
        format!("untrusted={untrusted_count}"),
        format!("detection_only={}", usize::from(detected_entry)),
        format!("detection_candidates={detected_candidates}"),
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
    if !detected_entry || detected_candidates != 0 {
        return Err(Refusal::ProtocolError);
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

fn capabilities_summary(capabilities: &Capabilities) -> String {
    let mut names = Vec::new();
    for (name, value) in [
        ("streaming", capabilities.streaming),
        ("cancel", capabilities.cancel),
        ("zero_tool_seal", capabilities.zero_tool_seal),
        (
            "destination_attestation",
            capabilities.destination_attestation,
        ),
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
    let report = suite
        .driver
        .probe(&runtime, &registry)
        .await
        .map_err(|error| error.code)?;
    let declared = suite.driver.declared();
    if report.driver != suite.config.driver {
        return Err(Refusal::ProtocolError);
    }
    if report.runtime != runtime {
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
        format!("negotiated={}", capabilities_summary(&report.negotiated)),
        format!("declared={}", capabilities_summary(&declared)),
        format!("prompt_writes={prompts}"),
    ])
}

async fn check_streaming(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Streaming;
    let frames = suite.config.stream_frames;
    if !(4..=4096).contains(&frames) {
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
    let sink = RecordingSink::collector();
    let sink_ref: &dyn FrameSink = sink.as_ref();
    let outcome = session
        .turn(
            TurnRequest::Agentic {
                prompt: "stream".to_owned(),
            },
            sink_ref,
        )
        .await
        .map_err(|error| error.code)?;
    if outcome.stop != StopReason::EndTurn {
        return Err(Refusal::ProtocolError);
    }
    let observed = sink.frames();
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
    let kinds = expected_kinds.join(",");
    Ok(vec![
        format!("frames={}", observed.len()),
        "ordered=true".to_owned(),
        "contiguous=true".to_owned(),
        format!("kinds={kinds}"),
        "outcome=end_turn".to_owned(),
        "canary_absent=true".to_owned(),
        "paths_absent=true".to_owned(),
        format!("prompt_writes={}", prompt_count(temp)),
    ])
}

fn expected_stream_kinds(fixture: FixtureKind, frames: usize) -> Vec<&'static str> {
    let cycle: &[&str] = match fixture {
        FixtureKind::Acp => &["text", "thought", "tool_call", "status"],
        FixtureKind::Codex | FixtureKind::Claude | FixtureKind::Dsh | FixtureKind::OmpRpc => {
            &["text", "thought", "tool_call", "tool_call_update"]
        }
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
        ("status", TurnFrame::Status { message }) => message == "running",
        ("tool_call_update", TurnFrame::ToolCallUpdate { id, output }) => {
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
    let (sink, mut first_rx) = RecordingSink::with_signal();
    let mut task = spawn_agentic_turn(session.clone(), "cancel", sink.clone());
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

async fn check_timeout(suite: &Suite) -> CheckOutcome {
    let name = CheckName::Timeout;
    if suite.config.deadline.is_zero() {
        return CheckOutcome::fail(
            name,
            Refusal::InvalidInput,
            vec!["deadline_zero".to_owned()],
        );
    }
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let session = match open_fixture(suite, "hang", &temp, &[]).await {
        Ok(session) => Arc::<dyn Session>::from(session),
        Err(code) => {
            return CheckOutcome::fail(name, code, vec![format!("open={}", code.as_str())]);
        }
    };
    let (sink, mut first_rx) = RecordingSink::with_signal();
    let started = Instant::now();
    let mut task = spawn_agentic_turn(session.clone(), "timeout", sink);
    let first_bound = first_frame_bound(&suite.config);
    let pipeline = async {
        let first = timeout(first_bound, first_rx.recv())
            .await
            .map_err(|_| Refusal::Timeout)?;
        if first.is_none() {
            return Err(Refusal::ProtocolError);
        }
        let remaining = suite.config.deadline.saturating_sub(started.elapsed());
        let timed_out = match timeout(remaining, &mut task).await {
            Err(_) => true,
            Ok(Ok(Ok(outcome))) => {
                if outcome.stop == StopReason::Cancelled {
                    return Err(Refusal::ProtocolError);
                }
                false
            }
            Ok(Ok(Err(error))) => error.code == Refusal::Timeout,
            Ok(Err(_)) => return Err(Refusal::Internal),
        };
        if !timed_out {
            return Err(Refusal::ProtocolError);
        }
        let prompts = prompt_count(&temp);
        if prompts != 1 {
            return Err(Refusal::ProtocolError);
        }
        Ok(vec![
            format!("deadline_ms={}", suite.config.deadline.as_millis()),
            format!("elapsed_ms={}", started.elapsed().as_millis()),
            "timeout_code=TIMEOUT".to_owned(),
            format!("prompt_writes={prompts}"),
            "prompt_retries=0".to_owned(),
        ])
    }
    .await;
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    task.abort();
    let _ = timeout(Duration::from_millis(100), &mut task).await;
    combine_after_close(name, pipeline, close)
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
    let cycles = 100usize;
    let mut reclaimed = 0usize;
    let mut escalated_cycles = 0usize;
    let mut last_proof = None;
    let mut last_pids = Vec::new();
    let budget = ReclaimBudget {
        term_grace: Duration::from_millis(500),
        kill_grace: Duration::from_millis(500),
        poll: Duration::from_millis(2),
    };
    for cycle in 0..cycles {
        let pid_path = temp.path().join(format!("pids-{cycle}"));
        let pid_arg = pid_path.to_string_lossy().into_owned();
        let script = "echo leader=$$ > \"$1\"; /bin/sh -c 'echo child=$$ >> \"$1\"; /bin/sleep 30 & echo grandchild=$! >> \"$1\"; wait' sh \"$1\" & wait";
        let args = [
            std::ffi::OsString::from("-c"),
            std::ffi::OsString::from(script),
            std::ffi::OsString::from("sh"),
            std::ffi::OsString::from(pid_arg),
        ];
        let spawned = match Supervisor::new()
            .spawn(SpawnSpec {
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
                return CheckOutcome::fail_with_proof(
                    name,
                    error.code,
                    vec![
                        format!("cycles_completed={cycle}"),
                        format!("spawn={}", error.code.as_str()),
                    ],
                    last_proof,
                );
            }
        };
        let (tree, pipes) = spawned.into_parts();
        drop(pipes);
        let pids = match wait_for_named_pids(&pid_path, first_frame_bound(&suite.config)).await {
            Ok(pids) => pids,
            Err(code) => {
                let proof = tree
                    .reclaim(ReclaimRequest {
                        reason: ReclaimReason::Cancelled,
                        abort: AbortObservation::Requested,
                        budget,
                    })
                    .await;
                return CheckOutcome::fail_with_proof(
                    name,
                    code,
                    vec![
                        format!("cycles_completed={cycle}"),
                        format!("pid_evidence={}", code.as_str()),
                    ],
                    Some(proof),
                );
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
            return CheckOutcome::fail_with_proof(
                name,
                Refusal::DescendantsAlive,
                vec![
                    format!("cycles_completed={cycle}"),
                    format!("proof={}", proof_summary(&proof)),
                ],
                Some(proof),
            );
        }
        if matches!(proof.tree_exit, TreeExit::Unverified)
            || !matches!(proof.cleanup, Cleanup::Done { .. })
            || !matches!(proof.leader_exit, LeaderExit::Exited | LeaderExit::Gone)
        {
            return CheckOutcome::fail_with_proof(
                name,
                Refusal::ReclaimUnverified,
                vec![
                    format!("cycles_completed={cycle}"),
                    format!("proof={}", proof_summary(&proof)),
                ],
                Some(proof),
            );
        }
        if let Cleanup::Done {
            escalated_to_kill: true,
        } = proof.cleanup
        {
            escalated_cycles += 1;
        }
        last_pids = pids;
        reclaimed += 1;
        last_proof = Some(proof);
    }
    let live_orphans = live_processes(&last_pids);
    if live_orphans != 0 {
        return CheckOutcome::fail_with_proof(
            name,
            Refusal::DescendantsAlive,
            vec![format!("live_orphans={live_orphans}")],
            last_proof,
        );
    }
    let final_proof = last_proof;
    let final_class = final_proof
        .as_ref()
        .map(|proof| proof.class())
        .unwrap_or(ReclaimClass::Unverified);
    CheckOutcome::pass(
        name,
        vec![
            format!("cycles={cycles}"),
            format!("reclaimed={reclaimed}"),
            format!(
                "survivors={}",
                final_proof
                    .as_ref()
                    .map(|proof| match &proof.tree_exit {
                        TreeExit::Alive { survivors } => survivors.len(),
                        _ => 0,
                    })
                    .unwrap_or(0)
            ),
            "leaders_exited=true".to_owned(),
            "cleanup_done=true".to_owned(),
            format!("escalated_to_kill_cycles={escalated_cycles}"),
            format!("class={}", reclaim_class_name(final_class)),
            "reason=cancelled".to_owned(),
            "abort=requested".to_owned(),
            format!("live_orphans={live_orphans}"),
            format!("elapsed_ms={}", started.elapsed().as_millis()),
        ],
        final_proof,
    )
}

fn proof_summary(proof: &ReclaimProof) -> String {
    let tree = match &proof.tree_exit {
        TreeExit::Gone => "gone".to_owned(),
        TreeExit::ZombiesOnly => "zombies_only".to_owned(),
        TreeExit::Alive { survivors } => format!("alive_survivors={}", survivors.len()),
        TreeExit::Unverified => "unverified".to_owned(),
    };
    let leader = match proof.leader_exit {
        LeaderExit::NotObserved => "not_observed",
        LeaderExit::Exited => "exited",
        LeaderExit::Gone => "gone",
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
        Cleanup::Skipped => "skipped",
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
    }
}

fn read_named_pids(path: &Path) -> Result<Vec<u32>, Refusal> {
    let text = fs::read_to_string(path).map_err(|_| Refusal::ProtocolError)?;
    let mut pids = Vec::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            if matches!(key, "leader" | "child" | "grandchild") {
                if let Ok(pid) = value.trim().parse::<u32>() {
                    pids.push(pid);
                }
            }
        }
    }
    if pids.len() != 3 {
        return Err(Refusal::ProtocolError);
    }
    Ok(pids)
}

async fn wait_for_named_pids(path: &Path, bound: Duration) -> Result<Vec<u32>, Refusal> {
    let started = Instant::now();
    loop {
        if let Ok(pids) = read_named_pids(path) {
            return Ok(pids);
        }
        if started.elapsed() >= bound {
            return Err(Refusal::Timeout);
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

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
        if pids.contains(&pid) && !stat.starts_with('Z') {
            live += 1;
        }
    }
    live
}

async fn check_zero_tool_seal(suite: &Suite) -> CheckOutcome {
    let name = CheckName::ZeroToolSeal;
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let session = match open_fixture(suite, "basic", &temp, &[]).await {
        Ok(session) => session,
        Err(code) => {
            return CheckOutcome::fail(name, code, vec![format!("open={}", code.as_str())]);
        }
    };
    let pipeline = zero_tool_seal_pipeline(suite, session.as_ref(), &temp).await;
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    combine_after_close(name, pipeline, close)
}

async fn zero_tool_seal_pipeline(
    suite: &Suite,
    session: &dyn Session,
    temp: &TempDir,
) -> Result<Vec<String>, Refusal> {
    let destination = fixture_destination();
    let prelude_refusals = prelude_refusal_matrix()?;
    let declared = suite.driver.declared();
    let capabilities = session.capabilities();
    if capabilities.zero_tool_seal && !declared.zero_tool_seal {
        return Err(Refusal::ProtocolError);
    }
    let mut evidence = vec![
        format!("prelude_refusals={prelude_refusals}"),
        "prelude_valid=accepted".to_owned(),
    ];
    if capabilities.zero_tool_seal || declared.zero_tool_seal {
        let attestation = session.attest().await.map_err(|error| error.code)?;
        let seal = attestation
            .session
            .as_ref()
            .ok_or(Refusal::PreludeStateMissing)?;
        if seal.system_prompt_len != Some(0) {
            return Err(Refusal::SealSystemPromptNotEmpty);
        }
        if seal.tools_len != Some(0) {
            return Err(Refusal::SealToolsNotEmpty);
        }
        if seal.message_count != Some(0) {
            return Err(Refusal::SealHistoryNotEmpty);
        }
        let model = seal
            .model
            .as_ref()
            .filter(|model| model.is_readable())
            .ok_or(Refusal::PreludeModelUnreadable)?;
        let models = attestation
            .models
            .as_ref()
            .ok_or(Refusal::PreludeModelListNotPinned)?;
        if models.len() != 1 || models[0] != *model {
            return Err(Refusal::PreludeModelListNotPinned);
        }
        attestation
            .check_prelude(model)
            .map_err(|error| error.code)?;
        evidence.push("zero_tool_seal=true".to_owned());
        evidence.push("attest=sealed".to_owned());
    } else {
        match session.attest().await {
            Err(error) if error.code == Refusal::Unsupported => {}
            _ => return Err(Refusal::ProtocolError),
        }
        let pure = PureReasoning::new(
            destination,
            r#"{"prompt":"seal-check"}"#.to_owned(),
            json!({"type": "object"}),
        )
        .map_err(|error| error.code)?;
        let sink = RecordingSink::collector();
        let sink_ref: &dyn FrameSink = sink.as_ref();
        match session
            .turn(TurnRequest::PureReasoning(pure), sink_ref)
            .await
        {
            Err(error) if error.code == Refusal::Unsupported => {}
            _ => return Err(Refusal::ProtocolError),
        }
        let prompts = prompt_count(temp);
        if prompts != 0 {
            return Err(Refusal::ProtocolError);
        }
        evidence.push("zero_tool_seal=false".to_owned());
        evidence.push("attest=UNSUPPORTED".to_owned());
        evidence.push("pure_turn=UNSUPPORTED".to_owned());
        evidence.push(format!("prompt_writes={prompts}"));
    }
    Ok(evidence)
}

fn fixture_destination() -> Destination {
    Destination {
        provider: "fixture-provider".to_owned(),
        model_id: "fixture-model".to_owned(),
        api: "fixture-api".to_owned(),
        base_url: "https://fixture.invalid/v1".to_owned(),
    }
}

fn prelude_refusal_matrix() -> Result<usize, Refusal> {
    let destination = fixture_destination();
    let valid_seal = SessionSeal {
        system_prompt_len: Some(0),
        tools_len: Some(0),
        message_count: Some(0),
        model: Some(destination.clone()),
    };
    let valid = Attestation {
        session: Some(valid_seal),
        models: Some(vec![destination.clone()]),
    };
    valid
        .check_prelude(&destination)
        .map_err(|error| error.code)?;

    let mut cases: Vec<(Attestation, Destination, Refusal)> = Vec::new();
    let mut blank = destination.clone();
    blank.provider.clear();
    cases.push((valid.clone(), blank, Refusal::ConsentMissing));
    cases.push((
        Attestation {
            session: None,
            models: Some(vec![destination.clone()]),
        },
        destination.clone(),
        Refusal::PreludeStateMissing,
    ));
    for value in [Some(1), None] {
        let mut bad = valid.clone();
        bad.session.as_mut().expect("valid seal").system_prompt_len = value;
        cases.push((bad, destination.clone(), Refusal::SealSystemPromptNotEmpty));
    }
    for value in [Some(2), None] {
        let mut bad = valid.clone();
        bad.session.as_mut().expect("valid seal").tools_len = value;
        cases.push((bad, destination.clone(), Refusal::SealToolsNotEmpty));
    }
    for value in [Some(1), None] {
        let mut bad = valid.clone();
        bad.session.as_mut().expect("valid seal").message_count = value;
        cases.push((bad, destination.clone(), Refusal::SealHistoryNotEmpty));
    }
    let mut bad = valid.clone();
    bad.session.as_mut().expect("valid seal").model = None;
    cases.push((bad, destination.clone(), Refusal::PreludeModelUnreadable));
    let mut unreadable = destination.clone();
    unreadable.base_url.clear();
    let mut bad = valid.clone();
    bad.session.as_mut().expect("valid seal").model = Some(unreadable.clone());
    bad.models = Some(vec![unreadable]);
    cases.push((bad, destination.clone(), Refusal::PreludeModelUnreadable));
    let mut bad = valid.clone();
    bad.models = None;
    cases.push((bad, destination.clone(), Refusal::PreludeModelListNotPinned));
    let mut bad = valid.clone();
    bad.models = Some(Vec::new());
    cases.push((bad, destination.clone(), Refusal::PreludeModelListNotPinned));
    let mut other = destination.clone();
    other.provider = "other-provider".to_owned();
    let mut bad = valid.clone();
    bad.session.as_mut().expect("valid seal").model = Some(other.clone());
    bad.models = Some(vec![other]);
    cases.push((bad, destination.clone(), Refusal::DestinationChanged));
    let mut other = destination.clone();
    other.api = "other-api".to_owned();
    let mut bad = valid.clone();
    bad.session.as_mut().expect("valid seal").model = Some(other.clone());
    bad.models = Some(vec![other]);
    cases.push((bad, destination.clone(), Refusal::UpstreamChanged));

    for (attestation, consent, expected) in &cases {
        match attestation.check_prelude(consent) {
            Err(error) if error.code == *expected => {}
            _ => return Err(Refusal::ProtocolError),
        }
    }
    Ok(cases.len())
}

async fn check_mcp_injection(suite: &Suite) -> CheckOutcome {
    let name = CheckName::McpInjection;
    let temp = match tempfile::tempdir() {
        Ok(temp) => temp,
        Err(_) => {
            return CheckOutcome::fail(name, Refusal::Internal, vec!["tempdir=failed".to_owned()]);
        }
    };
    let session = match open_fixture(suite, "basic", &temp, &[]).await {
        Ok(session) => session,
        Err(code) => {
            return CheckOutcome::fail(name, code, vec![format!("open={}", code.as_str())]);
        }
    };
    let pipeline = mcp_injection_pipeline(suite, session.as_ref(), &temp).await;
    let close = close_session(session.as_ref(), close_bound(&suite.config)).await;
    combine_after_close(name, pipeline, close)
}

async fn mcp_injection_pipeline(
    suite: &Suite,
    session: &dyn Session,
    temp: &TempDir,
) -> Result<Vec<String>, Refusal> {
    let declared = suite.driver.declared();
    let capabilities = session.capabilities();
    if capabilities.mcp_injection && !declared.mcp_injection {
        return Err(Refusal::ProtocolError);
    }
    if declared.mcp_injection || capabilities.mcp_injection {
        return Err(Refusal::Unsupported);
    }
    let empty = AgenticSession::new(DenyAll::policy(), Vec::new()).map_err(|error| error.code)?;
    if !empty.mcp_servers().is_empty() {
        return Err(Refusal::ProtocolError);
    }
    let stdio = McpServer {
        name: "factory".to_owned(),
        transport: McpTransport::Stdio {
            command: "fixture-mcp".to_owned(),
            args: Vec::new(),
        },
    };
    match AgenticSession::new(DenyAll::policy(), vec![stdio]) {
        Err(error) if error.code == Refusal::Unsupported => {}
        _ => return Err(Refusal::ProtocolError),
    }
    let http = McpServer {
        name: "factory-http".to_owned(),
        transport: McpTransport::Http {
            url: "https://fixture.invalid/mcp".to_owned(),
        },
    };
    match AgenticSession::new(DenyAll::policy(), vec![http]) {
        Err(error) if error.code == Refusal::Unsupported => {}
        _ => return Err(Refusal::ProtocolError),
    }
    let prompts = prompt_count(temp);
    if prompts != 0 {
        return Err(Refusal::ProtocolError);
    }
    Ok(vec![
        "mcp_injection=false".to_owned(),
        "empty_session=pass".to_owned(),
        "stdio=UNSUPPORTED".to_owned(),
        "http=UNSUPPORTED".to_owned(),
        format!("prompt_writes={prompts}"),
    ])
}
