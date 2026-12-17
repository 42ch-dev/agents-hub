//! Real-binary discovery, handshake, cancellation and reclaim checks.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(feature = "tier2")]
use std::ffi::OsString;
#[cfg(feature = "tier2")]
use std::sync::{Arc, Mutex};

use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv, ShellAnswer};
use agents_hub_core::supervise::Supervisor;
use agents_hub_core::{DenyAll, Refusal, SessionOptions, Transport};
#[cfg(feature = "tier2")]
use agents_hub_core::supervise::{
    AbortObservation, ReclaimBudget, ReclaimReason, ReclaimRequest, SpawnSpec, StdioMode,
};
#[cfg(feature = "tier2")]
use agents_hub_core::{
    Destination, FrameSink, PureReasoning, Refused, RuntimeHandle, RuntimeRegistry, Session,
    StopReason, TurnFrame, TurnRequest,
};
#[cfg(feature = "tier2")]
use agents_hub_loopback::{
    FaultAction, FaultRule, LoopbackServer, Operation, Protocol, RequestScope,
};
use tempfile::TempDir;

use crate::driver::ActiveDriver;
use crate::{
    ConformanceTier, RealCheckResult, RealConformanceReport, RealConformanceRequest, RealStatus,
    ReclaimProofReport,
};

#[cfg(not(feature = "tier2"))]
const TIER2_UNAVAILABLE: &str = "loopback API unavailable in this build";

pub(super) async fn run(request: RealConformanceRequest) -> RealConformanceReport {
    run_inner(request, None).await
}

pub(super) async fn run_with_env(
    request: RealConformanceRequest,
    env: ProbeEnv,
    cwd: PathBuf,
) -> RealConformanceReport {
    run_inner(request, Some((env, cwd))).await
}

async fn run_inner(
    request: RealConformanceRequest,
    injected: Option<(ProbeEnv, PathBuf)>,
) -> RealConformanceReport {
    let started = Instant::now();
    let mut checks = Vec::new();
    let mut reclaim = None;
    let mut status;
    let entry = request.entry.trim().to_owned();

    let invalid = entry.is_empty()
        || entry.contains(['/', '\\'])
        || entry.chars().any(char::is_whitespace)
        || request.timeout.is_zero();
    let tier = request.tier;
    if invalid {
        push(
            &mut checks,
            "request",
            RealStatus::Fail,
            Some("INVALID_INPUT"),
            vec!["entry must be a manifest identity".to_owned()],
        );
        status = RealStatus::Fail;
    } else if tier == ConformanceTier::Tier2 {
        #[cfg(feature = "tier2")]
        {
            return run_tier2(request).await;
        }
        #[cfg(not(feature = "tier2"))]
        {
            push(
                &mut checks,
                "real_turn",
                RealStatus::Unsupported,
                Some("UNSUPPORTED"),
                vec![TIER2_UNAVAILABLE.to_owned()],
            );
            status = RealStatus::Unsupported;
        }
    } else {
        let outcome = tokio::time::timeout(request.timeout, async {
            match injected {
                Some((env, cwd)) => {
                    run_tier1_with_env(&entry, &mut checks, &mut reclaim, env, cwd).await
                }
                None => run_tier1(&entry, &mut checks, &mut reclaim).await,
            }
        })
        .await;
        status = match outcome {
            Ok(Ok(status)) => status,
            Ok(Err(code)) if code == Refusal::InvalidInput => {
                push(
                    &mut checks,
                    "request",
                    RealStatus::Fail,
                    Some(code.as_str()),
                    vec!["entry must be a known manifest identity".to_owned()],
                );
                RealStatus::Fail
            }
            Ok(Err(code)) if code == Refusal::Unsupported => {
                push(
                    &mut checks,
                    "runner",
                    RealStatus::Unsupported,
                    Some(code.as_str()),
                    vec!["tier=unsupported".to_owned()],
                );
                RealStatus::Unsupported
            }
            Ok(Err(code)) => {
                push(
                    &mut checks,
                    "runner",
                    RealStatus::Fail,
                    Some(code.as_str()),
                    vec![format!("failure={}", code.as_str())],
                );
                RealStatus::Fail
            }
            Err(_) => {
                push(
                    &mut checks,
                    "deadline",
                    RealStatus::Unverified,
                    Some("TIMEOUT"),
                    vec!["deadline=expired".to_owned()],
                );
                RealStatus::Unverified
            }
        };
        if status == RealStatus::Pass
            || (reclaim.is_some()
                && !matches!(status, RealStatus::SkippedMissingBinary | RealStatus::Unsupported))
        {
            status = downgrade_for_unclean_reclaim(status, reclaim.as_ref());
        }
    }

    let report = RealConformanceReport {
        schema_version: 1,
        entry,
        tier,
        status,
        checks,
        reclaim,
        duration_ms: started.elapsed().as_millis(),
    };
    redact(report)
}

fn install_host_binary(command: &str, home: &Path) {
    let existing = home.join("bin").join(command);
    let local = home.join(".local/bin").join(command);
    if existing.exists() || local.exists() {
        return;
    }
    let Some(path) = std::env::var_os("PATH") else {
        return;
    };
    let Some(host) = std::env::split_paths(&path)
        .map(|dir| dir.join(command))
        .find(|candidate| candidate.is_file())
    else {
        return;
    };
    let bin = home.join(".local/bin");
    if fs::create_dir_all(&bin).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&bin, fs::Permissions::from_mode(0o700));
        let target = fs::canonicalize(&host).unwrap_or(host);
        let _ = std::os::unix::fs::symlink(target, bin.join(command));
    }
    #[cfg(not(unix))]
    {
        let _ = host;
    }
}

async fn run_tier1(
    entry: &str,
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
) -> Result<RealStatus, Refusal> {
    let temp = TempDir::new().map_err(|_| Refusal::Internal)?;
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).map_err(|_| Refusal::Internal)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::Internal)?;
    }
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home,
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    run_tier1_with_env(entry, checks, reclaim, env, temp.path().to_path_buf()).await
}

async fn run_tier1_with_env(
    entry: &str,
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
    env: ProbeEnv,
    cwd: PathBuf,
) -> Result<RealStatus, Refusal> {
    let manifest = Discovery::builtin_manifest().map_err(|_| Refusal::InvalidInput)?;
    let selected = manifest
        .normalize(entry)
        .ok_or(Refusal::InvalidInput)?;
    install_host_binary(
        selected.command.as_deref().unwrap_or(&selected.id),
        &env.home,
    );
    let transport = selected.transport.clone().ok_or(Refusal::Unsupported)?;
    let driver = match &transport {
        Transport::Acp { .. } => active_acp().ok_or(Refusal::Unsupported)?,
        Transport::NativeSdk { sdk, .. } => match sdk {
            agents_hub_core::Sdk::Codex => active_codex().ok_or(Refusal::Unsupported)?,
            agents_hub_core::Sdk::Dsh => active_dsh().ok_or(Refusal::Unsupported)?,
            agents_hub_core::Sdk::Claude | agents_hub_core::Sdk::OmpRpc => {
                return Err(Refusal::Unsupported);
            }
        },
        Transport::Rpc { protocol, .. } if protocol == "omp-rpc" => {
            active_omp().ok_or(Refusal::Unsupported)?
        }
        Transport::Rpc { protocol, .. } if protocol == "pi-rpc" => {
            active_pi().ok_or(Refusal::Unsupported)?
        }
        Transport::Rpc { .. } => return Err(Refusal::Unsupported),
    };

    let registry = agents_hub_core::RuntimeRegistry::new();
    let discovery = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
    if !discovery
        .answers
        .iter()
        .any(|answer| matches!(answer, ShellAnswer::Clean(_)))
    {
        push(
            checks,
            "discovery",
            RealStatus::Unverified,
            Some("PROBE_FAILED"),
            vec!["clean_batches=0".to_owned()],
        );
        return Ok(RealStatus::Unverified);
    }
    push(
        checks,
        "discovery",
        RealStatus::Pass,
        None,
        vec!["clean_batch=true".to_owned(), format!("entry={}", selected.id)],
    );
    let Some(runtime) = discovery.candidates.iter().find_map(|(command, verdict)| {
        (command == selected.command.as_deref().unwrap_or(&selected.id))
            .then_some(verdict)
            .and_then(|verdict| match verdict {
                Discovered::Verified(handle) => Some(handle.clone()),
                _ => None,
            })
    }) else {
        let verdict = discovery.candidates.iter().find_map(|(command, verdict)| {
            (command == selected.command.as_deref().unwrap_or(&selected.id)).then_some(verdict)
        });
        return Ok(match verdict {
            Some(Discovered::NotInstalled) => {
                push(
                    checks,
                    "probe",
                    RealStatus::SkippedMissingBinary,
                    Some("NOT_INSTALLED"),
                    vec!["binary=absent".to_owned()],
                );
                RealStatus::SkippedMissingBinary
            }
            Some(Discovered::UntrustedFile(_)) => {
                push(
                    checks,
                    "probe",
                    RealStatus::Fail,
                    Some("UNTRUSTED_FILE"),
                    vec!["binary=untrusted".to_owned()],
                );
                RealStatus::Fail
            }
            Some(Discovered::ProbeFailed(_)) => {
                push(
                    checks,
                    "probe",
                    RealStatus::Unverified,
                    Some("PROBE_FAILED"),
                    vec!["discovery=probe_failed".to_owned()],
                );
                RealStatus::Unverified
            }
            Some(Discovered::Detected) => {
                push(
                    checks,
                    "probe",
                    RealStatus::Unsupported,
                    Some("UNSUPPORTED"),
                    vec!["transport=detection_only".to_owned()],
                );
                RealStatus::Unsupported
            }
            _ => {
                push(
                    checks,
                    "probe",
                    RealStatus::Unverified,
                    Some("PROBE_FAILED"),
                    vec!["entry=not_discovered".to_owned()],
                );
                RealStatus::Unverified
            }
        });
    };

    let probe = match tokio::time::timeout(Duration::from_secs(15), driver.probe(&runtime, &registry)).await {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => {
            let clean_reclaim = probe_reclaim_clean(error.code);
            let classified = classify_probe_refusal(error.code, clean_reclaim);
            let code = if error.code == Refusal::ConsentMissing {
                "CONSENT_REQUIRED"
            } else {
                error.code.as_str()
            };
            let evidence = if error.code == Refusal::ConsentMissing {
                vec![format!("failure={}", error.code.as_str()), "process_launched=false".to_owned()]
            } else if clean_reclaim {
                vec![format!("failure={}", error.code.as_str()), "reclaim=clean".to_owned()]
            } else {
                vec![format!("failure={}", error.code.as_str()), "reclaim=unverified".to_owned()]
            };
            push(checks, "probe", classified, Some(code), evidence);
            return Ok(classified);
        }
        Err(_) => {
            push(
                checks,
                "probe",
                RealStatus::Unverified,
                Some("TIMEOUT"),
                vec!["handshake=timeout".to_owned()],
            );
            return Ok(RealStatus::Unverified);
        }
    };
    push(
        checks,
        "probe",
        RealStatus::Pass,
        None,
        vec![
            format!("driver={:?}", probe.driver),
            format!("handshake_ms={}", probe.handshake.as_millis()),
        ],
    );

    let session = match driver.open(
        &runtime,
        &registry,
        SessionOptions {
            policy: DenyAll::policy(),
            cwd,
        },
    )
    .await
    {
        Ok(session) => session,
        Err(error) => {
            let (status, evidence) = match error.code {
                Refusal::ProtocolError | Refusal::Unsupported => (
                    RealStatus::Unsupported,
                    vec![
                        format!("failure={}", error.code.as_str()),
                        "reclaim=clean".to_owned(),
                    ],
                ),
                Refusal::Timeout => (
                    RealStatus::Unverified,
                    vec![
                        format!("failure={}", error.code.as_str()),
                        "reclaim=clean".to_owned(),
                    ],
                ),
                _ => (
                    RealStatus::Fail,
                    vec![format!("failure={}", error.code.as_str())],
                ),
            };
            push(
                checks,
                "handshake",
                status,
                Some(error.code.as_str()),
                evidence,
            );
            return Ok(status);
        }
    };
    push(
        checks,
        "handshake",
        RealStatus::Pass,
        None,
        vec!["session=opened".to_owned()],
    );

    let proof = tokio::time::timeout(Duration::from_secs(15), session.close()).await;
    *reclaim = match &proof {
        Ok(Ok(proof)) => Some(ReclaimProofReport::project(&proof)),
        Ok(Err(error)) => {
            push(
                checks,
                "reclaim",
                RealStatus::Fail,
                Some(error.code.as_str()),
                vec![format!("failure={}", error.code.as_str())],
            );
            None
        }
        Err(_) => {
            push(
                checks,
                "reclaim",
                RealStatus::Unverified,
                Some("TIMEOUT"),
                vec!["reclaim=timeout".to_owned()],
            );
            None
        }
    };
    let status = match proof {
        Ok(Ok(_)) => {
            push(
                checks,
                "cancel_close",
                RealStatus::Pass,
                None,
                vec!["cancel=not_active".to_owned(), "close=settled".to_owned()],
            );
            RealStatus::Pass
        }
        Ok(Err(error)) => {
            push(
                checks,
                "cancel_close",
                RealStatus::Fail,
                Some(error.code.as_str()),
                vec![format!("failure={}", error.code.as_str())],
            );
            RealStatus::Fail
        }
        Err(_) => {
            push(
                checks,
                "cancel_close",
                RealStatus::Unverified,
                Some("TIMEOUT"),
                vec!["close=timeout".to_owned()],
            );
            RealStatus::Unverified
        }
    };
    Ok(status)
}

fn probe_reclaim_clean(code: Refusal) -> bool {
    // Driver probes reclaim their tree before returning; an unclean reclaim is
    // surfaced as a reclaim refusal, so other refusals carry a clean reclaim.
    !matches!(code, Refusal::DescendantsAlive | Refusal::ReclaimUnverified)
}

fn classify_probe_refusal(code: Refusal, clean_reclaim: bool) -> RealStatus {
    match code {
        Refusal::ProbeFailed | Refusal::CapabilityUnproven if clean_reclaim => RealStatus::VendorAuthLocked,
        Refusal::ProbeFailed | Refusal::CapabilityUnproven => RealStatus::Unverified,
        Refusal::ConsentMissing | Refusal::Unsupported => RealStatus::Unsupported,
        Refusal::ProtocolError | Refusal::Timeout if clean_reclaim => RealStatus::Unsupported,
        _ => RealStatus::Fail,
    }
}

fn downgrade_for_unclean_reclaim(
    status: RealStatus,
    reclaim: Option<&ReclaimProofReport>,
) -> RealStatus {
    match reclaim {
        Some(proof)
            if matches!(proof.tree_exit, crate::TreeExitReport::Gone | crate::TreeExitReport::ZombiesOnly)
                && proof.cleanup == crate::CleanupReport::Done
                && proof.survivors == 0 =>
        {
            status
        }
        _ => RealStatus::Unverified,
    }
}

#[cfg(feature = "tier2")]
const TIER2_CHILD_ENV: &str = "AGENTS_HUB_CONFORMANCE_TIER2_CHILD";
#[cfg(feature = "tier2")]
const TIER2_SUPPORTED: [&str; 3] = ["omp", "codex", "opencode"];

#[cfg(feature = "tier2")]
#[derive(Clone, Default)]
struct Tier2Recorder(Arc<Mutex<Vec<TurnFrame>>>);

#[cfg(feature = "tier2")]
impl Tier2Recorder {
    fn frames(&self) -> Vec<TurnFrame> {
        self.0.lock().expect("tier2 recorder").clone()
    }
}

#[cfg(feature = "tier2")]
impl FrameSink for Tier2Recorder {
    fn push(&self, frame: TurnFrame) -> Result<(), Refused> {
        self.0
            .lock()
            .map_err(|_| Refused::from(Refusal::Internal))?
            .push(frame);
        Ok(())
    }
}

#[cfg(feature = "tier2")]
struct PositiveSuccess {
    proof: ReclaimProofReport,
    frames: usize,
    requests: usize,
}

#[cfg(feature = "tier2")]
struct CancelSuccess {
    proof: ReclaimProofReport,
    cancel_us: u128,
    requests: usize,
    stop: &'static str,
}

#[cfg(feature = "tier2")]
struct PhaseFailure {
    status: RealStatus,
    code: String,
    check: &'static str,
    proof: Option<ReclaimProofReport>,
}

#[cfg(feature = "tier2")]
impl PhaseFailure {
    fn new(
        status: RealStatus,
        code: impl Into<String>,
        check: &'static str,
        proof: Option<ReclaimProofReport>,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            check,
            proof,
        }
    }
}

#[cfg(feature = "tier2")]
pub(super) async fn run_tier2(request: RealConformanceRequest) -> RealConformanceReport {
    let started = Instant::now();
    let entry = request.entry.trim().to_owned();
    let mut checks = Vec::new();
    let invalid = entry.is_empty()
        || entry.contains(['/', '\\'])
        || entry.chars().any(char::is_whitespace)
        || request.timeout.is_zero();
    if invalid {
        push(
            &mut checks,
            "request",
            RealStatus::Fail,
            Some("INVALID_INPUT"),
            vec!["entry must be a manifest identity".to_owned()],
        );
        return finish_report(entry, RealStatus::Fail, checks, None, started);
    }
    if std::env::var_os(TIER2_CHILD_ENV).is_some() {
        return run_tier2_child(request, started).await;
    }
    let manifest = match Discovery::builtin_manifest() {
        Ok(manifest) => manifest,
        Err(_) => {
            push(
                &mut checks,
                "request",
                RealStatus::Fail,
                Some("INVALID_INPUT"),
                vec!["manifest unavailable".to_owned()],
            );
            return finish_report(entry, RealStatus::Fail, checks, None, started);
        }
    };
    let Some(selected) = manifest.normalize(&entry) else {
        push(
            &mut checks,
            "request",
            RealStatus::Fail,
            Some("INVALID_INPUT"),
            vec!["entry must be a known manifest identity".to_owned()],
        );
        return finish_report(entry, RealStatus::Fail, checks, None, started);
    };
    if !TIER2_SUPPORTED.contains(&selected.id.as_str()) {
        push(
            &mut checks,
            "real_turn",
            RealStatus::Unsupported,
            Some("UNSUPPORTED"),
            vec!["loopback_tier2=unsupported".to_owned()],
        );
        return finish_report(entry, RealStatus::Unsupported, checks, None, started);
    }
    let command = selected.command.as_deref().unwrap_or(&selected.id).to_owned();
    let Some(found) = resolve_host_command(&command) else {
        push(
            &mut checks,
            "discovery",
            RealStatus::SkippedMissingBinary,
            Some("NOT_INSTALLED"),
            vec!["binary=absent".to_owned()],
        );
        return finish_report(entry, RealStatus::SkippedMissingBinary, checks, None, started);
    };
    let host_program = fs::canonicalize(&found).unwrap_or(found);
    let Some(binary) = tier2_binary_path() else {
        push(
            &mut checks,
            "launcher",
            RealStatus::Unverified,
            Some("BINARY_UNAVAILABLE"),
            vec!["child_binary=unavailable".to_owned()],
        );
        return finish_report(entry, RealStatus::Unverified, checks, None, started);
    };
    let root = match TempDir::new() {
        Ok(root) => root,
        Err(_) => {
            push(
                &mut checks,
                "launcher",
                RealStatus::Unverified,
                Some("PRIVATE_HOME_FAILED"),
                vec!["private_home=unavailable".to_owned()],
            );
            return finish_report(entry, RealStatus::Unverified, checks, None, started);
        }
    };
    let (env_vars, home) = match setup_private_env(root.path(), &command, &host_program) {
        Ok(setup) => setup,
        Err(_) => {
            push(
                &mut checks,
                "launcher",
                RealStatus::Unverified,
                Some("PRIVATE_HOME_FAILED"),
                vec!["private_home=unavailable".to_owned()],
            );
            return finish_report(entry, RealStatus::Unverified, checks, None, started);
        }
    };
    let child_report_path = root.path().join("child-report.json");
    let mut child_env = env_vars;
    child_env.push((TIER2_CHILD_ENV.to_owned(), OsString::from("1")));
    let timeout_ms = request.timeout.as_millis().max(1).to_string();
    let args: Vec<OsString> = vec![
        "--real".into(),
        "--entry".into(),
        entry.clone().into(),
        "--tier".into(),
        "tier2".into(),
        "--timeout-ms".into(),
        timeout_ms.into(),
        "--output".into(),
        child_report_path.as_os_str().to_owned(),
    ];
    let spec = SpawnSpec {
        program: &binary,
        args: &args,
        cwd: &home,
        env: &child_env,
        stdin: StdioMode::Null,
        stdout: StdioMode::Null,
        stderr: StdioMode::Null,
    };
    let spawned = match Supervisor::new().spawn(spec).await {
        Ok(spawned) => spawned,
        Err(_) => {
            push(
                &mut checks,
                "launcher",
                RealStatus::Fail,
                Some("SPAWN_FAILED"),
                vec!["child_spawn=failed".to_owned()],
            );
            return finish_report(entry, RealStatus::Fail, checks, None, started);
        }
    };
    let (mut child, tree) = spawned.hand_over();
    let wait = tokio::time::timeout(request.timeout, child.wait()).await;
    let timed_out = wait.is_err();
    let wait_failed = matches!(&wait, Ok(Err(_)));
    if timed_out {
        let _ = child.start_kill();
    }
    let reason = if timed_out {
        ReclaimReason::Timeout
    } else {
        ReclaimReason::Shutdown
    };
    let abort = if timed_out {
        AbortObservation::Requested
    } else {
        AbortObservation::NotRequested
    };
    let parent_proof = tree
        .reclaim(ReclaimRequest {
            reason,
            abort,
            budget: ReclaimBudget::default(),
        })
        .await;
    if timed_out {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    }
    let parent_report = ReclaimProofReport::project(&parent_proof);
    let parent_clean = clean_proof(&parent_report);
    if timed_out {
        push(
            &mut checks,
            "launcher",
            RealStatus::Unverified,
            Some("TIMEOUT"),
            vec!["deadline=expired".to_owned()],
        );
        let reclaim = parent_clean.then_some(parent_report);
        return finish_report(entry, RealStatus::Unverified, checks, reclaim, started);
    }
    if wait_failed {
        push(
            &mut checks,
            "launcher",
            RealStatus::Unverified,
            Some("WAIT_FAILED"),
            vec!["child_wait=failed".to_owned()],
        );
        let reclaim = parent_clean.then_some(parent_report);
        return finish_report(entry, RealStatus::Unverified, checks, reclaim, started);
    }
    let parsed = fs::read_to_string(&child_report_path)
        .ok()
        .and_then(|text| serde_json::from_str::<RealConformanceReport>(&text).ok());
    let Some(mut report) = parsed else {
        push(
            &mut checks,
            "launcher",
            RealStatus::Fail,
            Some("INVALID_RUNNER_REPORT"),
            vec!["child_report=invalid".to_owned()],
        );
        let reclaim = parent_clean.then_some(parent_report);
        return finish_report(entry, RealStatus::Fail, checks, reclaim, started);
    };
    if report.schema_version != 1
        || report.entry != entry
        || report.tier != ConformanceTier::Tier2
    {
        push(
            &mut checks,
            "launcher",
            RealStatus::Fail,
            Some("INVALID_RUNNER_REPORT"),
            vec!["child_report=invalid".to_owned()],
        );
        let reclaim = parent_clean.then_some(parent_report);
        return finish_report(entry, RealStatus::Fail, checks, reclaim, started);
    }
    let child_success = matches!(wait, Ok(Ok(status)) if status.success());
    if child_success == report.status.is_failure() {
        report.status = RealStatus::Fail;
        report.checks.push(RealCheckResult {
            name: "launcher".to_owned(),
            status: RealStatus::Fail,
            code: Some("INVALID_CHILD_STATUS".to_owned()),
            evidence: vec!["child_exit_status=mismatch".to_owned()],
        });
    } else if parent_clean {
        report.checks.push(RealCheckResult {
            name: "launcher".to_owned(),
            status: RealStatus::Pass,
            code: None,
            evidence: vec![
                "private_env=true".to_owned(),
                "parent_reclaim=clean".to_owned(),
            ],
        });
    } else {
        report.status = RealStatus::Unverified;
        report.reclaim = Some(parent_report);
        report.checks.push(RealCheckResult {
            name: "launcher".to_owned(),
            status: RealStatus::Unverified,
            code: Some("RECLAIM_UNVERIFIED".to_owned()),
            evidence: proof_evidence(report.reclaim.as_ref().unwrap()),
        });
    }
    report.duration_ms = started.elapsed().as_millis();
    redact(report)
}

#[cfg(feature = "tier2")]
async fn run_tier2_child(
    request: RealConformanceRequest,
    started: Instant,
) -> RealConformanceReport {
    let entry = request.entry.trim().to_owned();
    let mut checks = Vec::new();
    let mut reclaim = None;
    let manifest = match Discovery::builtin_manifest() {
        Ok(manifest) => manifest,
        Err(_) => {
            push(
                &mut checks,
                "request",
                RealStatus::Fail,
                Some("INVALID_INPUT"),
                vec!["manifest unavailable".to_owned()],
            );
            return finish_report(entry, RealStatus::Fail, checks, reclaim, started);
        }
    };
    let Some(selected) = manifest.normalize(&entry) else {
        push(
            &mut checks,
            "request",
            RealStatus::Fail,
            Some("INVALID_INPUT"),
            vec!["entry must be a known manifest identity".to_owned()],
        );
        return finish_report(entry, RealStatus::Fail, checks, reclaim, started);
    };
    if !TIER2_SUPPORTED.contains(&selected.id.as_str()) {
        push(
            &mut checks,
            "real_turn",
            RealStatus::Unsupported,
            Some("UNSUPPORTED"),
            vec!["loopback_tier2=unsupported".to_owned()],
        );
        return finish_report(entry, RealStatus::Unsupported, checks, reclaim, started);
    }
    let home = match env_dir("HOME") {
        Ok(home) => home,
        Err(_) => {
            push(
                &mut checks,
                "launcher",
                RealStatus::Unverified,
                Some("PRIVATE_HOME_INVALID"),
                vec!["private_env=missing".to_owned()],
            );
            return finish_report(entry, RealStatus::Unverified, checks, reclaim, started);
        }
    };
    let probe_env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home: home.clone(),
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };
    let registry = RuntimeRegistry::new();
    let discovery = Discovery::run(&manifest, &probe_env, &Supervisor::new(), &registry).await;
    if !discovery
        .answers
        .iter()
        .any(|answer| matches!(answer, ShellAnswer::Clean(_)))
    {
        push(
            &mut checks,
            "discovery",
            RealStatus::Unverified,
            Some("PROBE_FAILED"),
            vec!["clean_batches=0".to_owned()],
        );
        return finish_report(entry, RealStatus::Unverified, checks, reclaim, started);
    }
    let command = selected.command.as_deref().unwrap_or(&selected.id);
    let runtime = discovery.candidates.iter().find_map(|(candidate, verdict)| {
        (candidate == command)
            .then_some(verdict)
            .and_then(|verdict| match verdict {
                Discovered::Verified(handle) => Some(handle.clone()),
                _ => None,
            })
    });
    let Some(runtime) = runtime else {
        let verdict = discovery
            .candidates
            .iter()
            .find_map(|(candidate, verdict)| (candidate == command).then_some(verdict));
        let (status, code, evidence) = match verdict {
            Some(Discovered::NotInstalled) => (
                RealStatus::SkippedMissingBinary,
                "NOT_INSTALLED",
                "binary=absent",
            ),
            Some(Discovered::UntrustedFile(_)) => {
                (RealStatus::Fail, "UNTRUSTED_FILE", "binary=untrusted")
            }
            Some(Discovered::ProbeFailed(_)) => {
                (RealStatus::Unverified, "PROBE_FAILED", "discovery=probe_failed")
            }
            Some(Discovered::Detected) => (
                RealStatus::Unsupported,
                "UNSUPPORTED",
                "transport=detection_only",
            ),
            _ => (
                RealStatus::Unverified,
                "PROBE_FAILED",
                "entry=not_discovered",
            ),
        };
        push(
            &mut checks,
            "discovery",
            status,
            Some(code),
            vec![evidence.to_owned()],
        );
        return finish_report(entry, status, checks, reclaim, started);
    };
    push(
        &mut checks,
        "discovery",
        RealStatus::Pass,
        None,
        vec!["clean_batch=true".to_owned(), format!("entry={}", selected.id)],
    );
    let Some(driver) = tier2_driver_for(&selected.id) else {
        push(
            &mut checks,
            "real_turn",
            RealStatus::Unsupported,
            Some("UNSUPPORTED"),
            vec!["driver_feature=disabled".to_owned()],
        );
        return finish_report(entry, RealStatus::Unsupported, checks, reclaim, started);
    };
    let positive = match run_positive_phase(
        &selected.id,
        &driver,
        &runtime,
        &registry,
        &home,
        request.timeout,
    )
    .await
    {
        Ok(success) => success,
        Err(failure) => {
            let status = if failure
                .proof
                .as_ref()
                .is_some_and(|proof| !clean_proof(proof))
            {
                RealStatus::Unverified
            } else {
                failure.status
            };
            record_failure(&mut checks, &mut reclaim, failure);
            return finish_report(entry, status, checks, reclaim, started);
        }
    };
    push(
        &mut checks,
        "handshake",
        RealStatus::Pass,
        None,
        vec!["session=opened".to_owned()],
    );
    push(
        &mut checks,
        "real_turn",
        RealStatus::Pass,
        None,
        vec![
            "stop=end_turn".to_owned(),
            format!("frames={}", positive.frames),
            format!("loopback_requests={}", positive.requests),
            "loopback=verified".to_owned(),
        ],
    );
    reclaim = Some(positive.proof);
    let cancel = match run_cancel_phase(
        &selected.id,
        &driver,
        &runtime,
        &registry,
        &home,
        request.timeout,
    )
    .await
    {
        Ok(success) => success,
        Err(failure) => {
            let status = if failure
                .proof
                .as_ref()
                .is_some_and(|proof| !clean_proof(proof))
            {
                RealStatus::Unverified
            } else {
                failure.status
            };
            record_failure(&mut checks, &mut reclaim, failure);
            return finish_report(entry, status, checks, reclaim, started);
        }
    };
    reclaim = Some(cancel.proof);
    let status = RealStatus::Pass;
    push(
        &mut checks,
        "cancel",
        RealStatus::Pass,
        None,
        vec![
            format!("cancel_us={}", cancel.cancel_us),
            format!("stop={}", cancel.stop),
            format!("loopback_requests={}", cancel.requests),
            "cancel_boundary=driver-return".to_owned(),
        ],
    );
    if let Some(proof) = &reclaim {
        push(
            &mut checks,
            "reclaim",
            RealStatus::Pass,
            None,
            proof_evidence(proof),
        );
    }
    finish_report(entry, status, checks, reclaim, started)
}

#[cfg(feature = "tier2")]
fn finish_report(
    entry: String,
    status: RealStatus,
    checks: Vec<RealCheckResult>,
    reclaim: Option<ReclaimProofReport>,
    started: Instant,
) -> RealConformanceReport {
    redact(RealConformanceReport {
        schema_version: 1,
        entry,
        tier: ConformanceTier::Tier2,
        status,
        checks,
        reclaim,
        duration_ms: started.elapsed().as_millis(),
    })
}

#[cfg(feature = "tier2")]
fn record_failure(
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
    failure: PhaseFailure,
) {
    let evidence = if failure.check == "reclaim" {
        failure
            .proof
            .as_ref()
            .map(proof_evidence)
            .unwrap_or_else(|| vec!["reclaim=unverified".to_owned()])
    } else {
        vec![format!("failure={}", failure.code)]
    };
    push(
        checks,
        failure.check,
        failure.status,
        Some(&failure.code),
        evidence,
    );
    if let Some(proof) = failure.proof {
        if failure.check != "reclaim" {
            if clean_proof(&proof) {
                push(checks, "reclaim", RealStatus::Pass, None, proof_evidence(&proof));
            } else {
                push(
                    checks,
                    "reclaim",
                    RealStatus::Unverified,
                    Some("RECLAIM_UNVERIFIED"),
                    proof_evidence(&proof),
                );
            }
        }
        *reclaim = Some(proof);
    }
}

#[cfg(feature = "tier2")]
fn resolve_host_command(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(feature = "tier2")]
fn tier2_binary_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("AGENTS_HUB_CONFORMANCE_BIN")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_agents-hub-conformance"))
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    let exe = std::env::current_exe().ok()?;
    if exe.file_name().and_then(|name| name.to_str()) == Some("agents-hub-conformance") {
        return Some(exe);
    }
    for ancestor in exe.ancestors().skip(1).take(3) {
        let candidate = ancestor.join("agents-hub-conformance");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(feature = "tier2")]
fn setup_private_env(
    root: &Path,
    command: &str,
    host_program: &Path,
) -> Result<(Vec<(String, OsString)>, PathBuf), Refusal> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(root, fs::Permissions::from_mode(0o700));
    }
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
        fs::create_dir_all(&path).map_err(|_| Refusal::Internal)?;
        set_private_dir(&path)?;
        vars.push((key.to_owned(), path.into_os_string()));
    }
    let home = root.join("home");
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).map_err(|_| Refusal::Internal)?;
    set_private_dir(&bin)?;
    let target = fs::canonicalize(host_program).unwrap_or_else(|_| host_program.to_path_buf());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, bin.join(command)).map_err(|_| Refusal::Internal)?;
    #[cfg(not(unix))]
    let _ = (&target, command);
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
    vars.push((
        "PATH".to_owned(),
        safe_path_for(&home, &target),
    ));
    Ok((vars, home))
}

#[cfg(feature = "tier2")]
fn set_private_dir(path: &Path) -> Result<(), Refusal> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::Internal)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(feature = "tier2")]
fn push_unique_dir(dirs: &mut Vec<PathBuf>, path: PathBuf) {
    if path.is_dir() && !dirs.contains(&path) {
        dirs.push(path);
    }
}

#[cfg(feature = "tier2")]
fn safe_path_for(home: &Path, host_program: &Path) -> OsString {
    let mut dirs = vec![home.join(".local/bin"), home.join("bin")];
    if let Some(parent) = host_program.parent() {
        push_unique_dir(&mut dirs, parent.to_path_buf());
    }
    if let Some(node) = resolve_host_command("node") {
        if let Some(parent) = node.parent() {
            push_unique_dir(&mut dirs, parent.to_path_buf());
        }
    }
    for fixed in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        push_unique_dir(&mut dirs, PathBuf::from(fixed));
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| OsString::from("/usr/bin:/bin"))
}

#[cfg(feature = "tier2")]
fn env_dir(key: &str) -> Result<PathBuf, Refusal> {
    let path = PathBuf::from(std::env::var_os(key).ok_or(Refusal::InvalidInput)?);
    if !path.is_dir() {
        return Err(Refusal::InvalidInput);
    }
    Ok(path)
}

#[cfg(feature = "tier2")]
fn write_private_file(path: &Path, contents: &str) -> Result<(), Refusal> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| Refusal::Internal)?;
        set_private_dir(parent)?;
    }
    fs::write(path, contents).map_err(|_| Refusal::Internal)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|_| Refusal::Internal)?;
    }
    Ok(())
}

#[cfg(feature = "tier2")]
fn configure_loopback(entry: &str, base_url: &str) -> Result<(), Refusal> {
    match entry {
        "codex" => {
            let dir = env_dir("CODEX_HOME")?;
            let config = format!(
                "model_provider = \"loopback\"\nmodel = \"loopback-model\"\napproval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n[model_providers.loopback]\nname = \"Loopback\"\nbase_url = {}\nwire_api = \"responses\"\nrequires_openai_auth = false\nsupports_websockets = false\n",
                serde_json::to_string(base_url).map_err(|_| Refusal::Internal)?
            );
            write_private_file(&dir.join("config.toml"), &config)
        }
        "opencode" => {
            let dir = env_dir("XDG_CONFIG_HOME")?.join("opencode");
            let config = serde_json::json!({
                "$schema": "https://opencode.ai/config.json",
                "provider": {"loopback": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "Loopback",
                    "options": {"baseURL": base_url, "apiKey": "loopback-placeholder"},
                    "models": {"loopback-model": {"name": "Loopback Model"}}
                }},
                "model": "loopback/loopback-model"
            });
            write_private_file(&dir.join("opencode.json"), &config.to_string())
        }
        "omp" => Ok(()),
        _ => Err(Refusal::Unsupported),
    }
}

#[cfg(feature = "tier2")]
fn expected_loopback_path(entry: &str) -> &'static str {
    if entry == "codex" {
        "/v1/responses"
    } else {
        "/v1/chat/completions"
    }
}

#[cfg(feature = "tier2")]
fn turn_request(entry: &str, base_url: &str) -> Result<TurnRequest, Refusal> {
    if entry == "omp" {
        let destination = Destination {
            provider: "loopback".to_owned(),
            model_id: "loopback-model".to_owned(),
            api: "openai-completions".to_owned(),
            base_url: base_url.to_owned(),
        };
        PureReasoning::new(
            destination,
            r#"{"ok":true,"at":"@safe"}"#.to_owned(),
            serde_json::json!({"type": "object"}),
        )
        .map(TurnRequest::PureReasoning)
        .map_err(|error| error.code)
    } else {
        Ok(TurnRequest::Agentic {
            prompt: "Reply with the word loopback".to_owned(),
        })
    }
}

#[cfg(feature = "tier2")]
fn tier2_driver_for(entry: &str) -> Option<ActiveDriver> {
    match entry {
        "omp" => {
            #[cfg(feature = "omp-rpc")]
            {
                Some(ActiveDriver::OmpRpc(agents_hub_native::OmpRpcDriver::new()))
            }
            #[cfg(not(feature = "omp-rpc"))]
            {
                None
            }
        }
        "codex" => active_codex(),
        "opencode" => active_acp(),
        _ => None,
    }
}

#[cfg(feature = "tier2")]
fn clean_proof(proof: &ReclaimProofReport) -> bool {
    matches!(
        proof.tree_exit,
        crate::TreeExitReport::Gone | crate::TreeExitReport::ZombiesOnly
    ) && proof.cleanup == crate::CleanupReport::Done
        && proof.survivors == 0
}

#[cfg(feature = "tier2")]
fn proof_evidence(proof: &ReclaimProofReport) -> Vec<String> {
    let tree = match proof.tree_exit {
        crate::TreeExitReport::Gone => "gone",
        crate::TreeExitReport::ZombiesOnly => "zombies_only",
        crate::TreeExitReport::Alive => "alive",
        crate::TreeExitReport::Unverified => "unverified",
    };
    let cleanup = match proof.cleanup {
        crate::CleanupReport::Done => "done",
        crate::CleanupReport::Failed => "failed",
        crate::CleanupReport::Skipped => "skipped",
    };
    vec![
        format!("tree_exit={tree}"),
        format!("cleanup={cleanup}"),
        format!("survivors={}", proof.survivors),
    ]
}

#[cfg(feature = "tier2")]
async fn run_positive_phase(
    entry: &str,
    driver: &ActiveDriver,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    budget: Duration,
) -> Result<PositiveSuccess, PhaseFailure> {
    let server = LoopbackServer::bind().await.map_err(|_| {
        PhaseFailure::new(RealStatus::Unverified, "LOOPBACK_BIND", "real_turn", None)
    })?;
    if let Err(code) = configure_loopback(entry, &server.base_url()) {
        server.shutdown().await;
        return Err(PhaseFailure::new(
            if code == Refusal::Unsupported {
                RealStatus::Unsupported
            } else {
                RealStatus::Unverified
            },
            "PRIVATE_CONFIG",
            "real_turn",
            None,
        ));
    }
    let session = match tokio::time::timeout(
        budget,
        driver.open(
            runtime,
            registry,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd: cwd.to_path_buf(),
            },
        ),
    )
    .await
    {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => {
            server.shutdown().await;
            return Err(PhaseFailure::new(
                open_failure_status(error.code),
                error.code.as_str(),
                "handshake",
                None,
            ));
        }
        Err(_) => {
            server.shutdown().await;
            return Err(PhaseFailure::new(
                RealStatus::Unverified,
                "TIMEOUT",
                "handshake",
                None,
            ));
        }
    };
    let request = match turn_request(entry, &server.base_url()) {
        Ok(request) => request,
        Err(code) => {
            let _ = tokio::time::timeout(Duration::from_secs(15), session.close()).await;
            server.shutdown().await;
            return Err(PhaseFailure::new(
                RealStatus::Fail,
                code.as_str(),
                "real_turn",
                None,
            ));
        }
    };
    let recorder = Tier2Recorder::default();
    let turn = tokio::time::timeout(budget, session.turn(request, &recorder)).await;
    let close = tokio::time::timeout(Duration::from_secs(15), session.close()).await;
    let expected_path = expected_loopback_path(entry);
    let log = server.requests();
    let requests = log.get().len();
    let expected_seen = log.has_path(expected_path);
    server.shutdown().await;
    let proof = match close {
        Ok(Ok(proof)) => ReclaimProofReport::project(&proof),
        Ok(Err(error)) => {
            return Err(PhaseFailure::new(
                RealStatus::Fail,
                error.code.as_str(),
                "reclaim",
                None,
            ));
        }
        Err(_) => {
            return Err(PhaseFailure::new(
                RealStatus::Unverified,
                "TIMEOUT",
                "reclaim",
                None,
            ));
        }
    };
    if !clean_proof(&proof) {
        return Err(PhaseFailure::new(
            RealStatus::Unverified,
            "RECLAIM_UNVERIFIED",
            "reclaim",
            Some(proof),
        ));
    }
    let frames = recorder.frames();
    match turn {
        Ok(Ok(outcome)) if outcome.stop == StopReason::EndTurn => {}
        Ok(Ok(_)) => {
            return Err(PhaseFailure::new(
                RealStatus::Fail,
                "UNEXPECTED_STOP",
                "real_turn",
                Some(proof),
            ));
        }
        Ok(Err(error)) => {
            return Err(PhaseFailure::new(
                RealStatus::Fail,
                error.code.as_str(),
                "real_turn",
                Some(proof),
            ));
        }
        Err(_) => {
            return Err(PhaseFailure::new(
                RealStatus::Unverified,
                "TIMEOUT",
                "real_turn",
                Some(proof),
            ));
        }
    }
    if !expected_seen || requests == 0 {
        let code = if requests == 0 {
            "LOOPBACK_NO_REQUEST"
        } else {
            "LOOPBACK_PATH_MISMATCH"
        };
        return Err(PhaseFailure::new(
            RealStatus::Fail,
            code,
            "real_turn",
            Some(proof),
        ));
    }
    Ok(PositiveSuccess {
        proof,
        frames: frames.len(),
        requests,
    })
}

#[cfg(feature = "tier2")]
fn open_failure_status(code: Refusal) -> RealStatus {
    match code {
        Refusal::Unsupported | Refusal::ConsentMissing => RealStatus::Unsupported,
        Refusal::Timeout => RealStatus::Unverified,
        _ => RealStatus::Fail,
    }
}

#[cfg(feature = "tier2")]
async fn run_cancel_phase(
    entry: &str,
    driver: &ActiveDriver,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    budget: Duration,
) -> Result<CancelSuccess, PhaseFailure> {
    let server = LoopbackServer::bind().await.map_err(|_| {
        PhaseFailure::new(RealStatus::Unverified, "LOOPBACK_BIND", "cancel", None)
    })?;
    if let Err(code) = configure_loopback(entry, &server.base_url()) {
        server.shutdown().await;
        return Err(PhaseFailure::new(
            if code == Refusal::Unsupported {
                RealStatus::Unsupported
            } else {
                RealStatus::Unverified
            },
            "PRIVATE_CONFIG",
            "cancel",
            None,
        ));
    }
    let (protocol, operation) = if entry == "codex" {
        (Protocol::OpenAi, Operation::Responses)
    } else {
        (Protocol::OpenAi, Operation::ChatCompletions)
    };
    server.fault().push(FaultRule {
        scope: RequestScope::new(protocol, operation),
        action: FaultAction::NeverRespond,
    });
    let session: Arc<dyn Session> = match tokio::time::timeout(
        budget,
        driver.open(
            runtime,
            registry,
            SessionOptions {
                policy: DenyAll::policy(),
                cwd: cwd.to_path_buf(),
            },
        ),
    )
    .await
    {
        Ok(Ok(session)) => Arc::from(session),
        Ok(Err(error)) => {
            server.shutdown().await;
            return Err(PhaseFailure::new(
                open_failure_status(error.code),
                error.code.as_str(),
                "handshake",
                None,
            ));
        }
        Err(_) => {
            server.shutdown().await;
            return Err(PhaseFailure::new(
                RealStatus::Unverified,
                "TIMEOUT",
                "handshake",
                None,
            ));
        }
    };
    let request = match turn_request(entry, &server.base_url()) {
        Ok(request) => request,
        Err(code) => {
            let _ = tokio::time::timeout(Duration::from_secs(15), session.close()).await;
            server.shutdown().await;
            return Err(PhaseFailure::new(
                RealStatus::Fail,
                code.as_str(),
                "cancel",
                None,
            ));
        }
    };
    let recorder = Tier2Recorder::default();
    let turn_session = Arc::clone(&session);
    let turn_sink = recorder.clone();
    let mut turn_task = tokio::spawn(async move { turn_session.turn(request, &turn_sink).await });
    let wait_request = tokio::time::timeout(Duration::from_secs(15), server.wait_for_requests(1)).await;
    let mut cancel_us = 0u128;
    let mut cancel_failure = None;
    if wait_request.is_err() {
        cancel_failure = Some(PhaseFailure::new(
            RealStatus::Unverified,
            "TIMEOUT",
            "cancel",
            None,
        ));
    } else {
        let cancel_started = Instant::now();
        match tokio::time::timeout(Duration::from_secs(10), session.cancel()).await {
            Ok(Ok(())) => cancel_us = cancel_started.elapsed().as_micros(),
            Ok(Err(error)) => {
                cancel_failure = Some(PhaseFailure::new(
                    RealStatus::Fail,
                    error.code.as_str(),
                    "cancel",
                    None,
                ));
            }
            Err(_) => {
                cancel_failure = Some(PhaseFailure::new(
                    RealStatus::Unverified,
                    "TIMEOUT",
                    "cancel",
                    None,
                ));
            }
        }
    }
    let turn_result = if cancel_failure.is_none() {
        match tokio::time::timeout(budget, &mut turn_task).await {
            Ok(Ok(result)) => Some(result),
            Ok(Err(_)) => {
                cancel_failure = Some(PhaseFailure::new(
                    RealStatus::Fail,
                    "TURN_TASK_FAILED",
                    "cancel",
                    None,
                ));
                None
            }
            Err(_) => {
                turn_task.abort();
                cancel_failure = Some(PhaseFailure::new(
                    RealStatus::Unverified,
                    "TIMEOUT",
                    "cancel",
                    None,
                ));
                None
            }
        }
    } else {
        turn_task.abort();
        None
    };
    let close = tokio::time::timeout(Duration::from_secs(15), session.close()).await;
    let requests = server.requests().get().len();
    server.shutdown().await;
    let proof = match close {
        Ok(Ok(proof)) => ReclaimProofReport::project(&proof),
        Ok(Err(error)) => {
            return Err(PhaseFailure::new(
                RealStatus::Fail,
                error.code.as_str(),
                "reclaim",
                None,
            ));
        }
        Err(_) => {
            return Err(PhaseFailure::new(
                RealStatus::Unverified,
                "TIMEOUT",
                "reclaim",
                None,
            ));
        }
    };
    if !clean_proof(&proof) {
        return Err(PhaseFailure::new(
            RealStatus::Unverified,
            "RECLAIM_UNVERIFIED",
            "reclaim",
            Some(proof),
        ));
    }
    if let Some(mut failure) = cancel_failure {
        failure.proof = Some(proof);
        return Err(failure);
    }
    let Some(turn_result) = turn_result else {
        return Err(PhaseFailure::new(
            RealStatus::Unverified,
            "TIMEOUT",
            "cancel",
            Some(proof),
        ));
    };
    let (cancelled, stop) = match turn_result {
        Ok(outcome) if outcome.stop == StopReason::Cancelled => (true, "cancelled"),
        Ok(_) => (false, "unexpected_stop"),
        Err(error) if entry == "omp" && error.code == Refusal::Cancelled => (true, "cancelled"),
        Err(_) => (false, "refused"),
    };
    if !cancelled || requests == 0 {
        return Err(PhaseFailure::new(
            RealStatus::Fail,
            if !cancelled {
                "UNEXPECTED_STOP"
            } else {
                "LOOPBACK_TURN_UNVERIFIED"
            },
            "cancel",
            Some(proof),
        ));
    }
    Ok(CancelSuccess {
        proof,
        cancel_us,
        requests,
        stop,
    })
}

fn push(
    checks: &mut Vec<RealCheckResult>,
    name: &str,
    status: RealStatus,
    code: Option<&str>,
    evidence: Vec<String>,
) {
    checks.push(RealCheckResult {
        name: name.to_owned(),
        status,
        code: code.map(str::to_owned),
        evidence,
    });
}

fn redact(mut report: RealConformanceReport) -> RealConformanceReport {
    report.entry = redact_text(&report.entry);
    for check in &mut report.checks {
        check.name = redact_text(&check.name);
        check.code = check.code.take().map(|code| redact_text(&code));
        for item in &mut check.evidence {
            *item = redact_text(item);
        }
    }
    report
}

fn redact_text(value: &str) -> String {
    let mut output = value.to_owned();
    for fragment in ["/Users/", "/home/", "/var/folders/", "/private/", "/tmp/"] {
        output = output.replace(fragment, "[path]");
    }
    if output.contains("://") {
        output = "[endpoint]".to_owned();
    }
    if output.contains("token=") || output.contains("api_key=") || output.contains("password=") {
        output = "[credential]".to_owned();
    }
    output
        .split_whitespace()
        .map(redact_token)
        .collect::<Vec<_>>()
        .join(" ")
}

fn redact_token(token: &str) -> String {
    if let Some(index) = token.find(['=', ':']) {
        let key = token[..index]
            .trim_matches(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "pid"
                | "pgid"
                | "ppid"
                | "sid"
                | "process_id"
                | "process_identity"
                | "leader_pid"
                | "child_pid"
        ) {
            return format!("{}[process-identity]", &token[..=index]);
        }
    }
    if token.len() >= 4 && token.bytes().all(|byte| byte.is_ascii_digit()) {
        return "[process-identity]".to_owned();
    }
    token.to_owned()
}

#[cfg(feature = "acp")]
fn active_acp() -> Option<ActiveDriver> {
    Some(ActiveDriver::Acp(agents_hub_acp::AcpDriver::new()))
}

#[cfg(not(feature = "acp"))]
fn active_acp() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "codex")]
fn active_codex() -> Option<ActiveDriver> {
    Some(ActiveDriver::Codex(agents_hub_native::CodexDriver))
}

#[cfg(not(feature = "codex"))]
fn active_codex() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "dsh")]
fn active_dsh() -> Option<ActiveDriver> {
    Some(ActiveDriver::Dsh(agents_hub_native::DshDriver::with_timeouts(
        agents_hub_native::DshTimeouts {
            admission: Duration::from_secs(5),
            request: Duration::from_secs(10),
        },
    )))
}

#[cfg(not(feature = "dsh"))]
fn active_dsh() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "omp-rpc")]
fn active_omp() -> Option<ActiveDriver> {
    Some(ActiveDriver::OmpRpc(
        agents_hub_native::OmpRpcDriver::with_timeouts(
            agents_hub_native::OmpRpcTimeouts {
                command: Duration::from_secs(5),
                ready: Duration::from_secs(5),
                result: Duration::from_secs(10),
            },
        ),
    ))
}

#[cfg(not(feature = "omp-rpc"))]
fn active_omp() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "pi-rpc")]
fn active_pi() -> Option<ActiveDriver> {
    Some(ActiveDriver::PiRpc(agents_hub_native::PiRpcDriver::new()))
}

#[cfg(not(feature = "pi-rpc"))]
fn active_pi() -> Option<ActiveDriver> {
    None
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid has no arguments or mutable memory and always succeeds.
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: the declaration above matches the platform C signature.
    unsafe { geteuid() }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConformanceTier, RealConformanceRequest, RealStatus};

    fn request(entry: &str, tier: ConformanceTier) -> RealConformanceRequest {
        RealConformanceRequest {
            entry: entry.to_owned(),
            tier,
            timeout: Duration::from_secs(30),
        }
    }

    #[tokio::test]
    async fn missing_binary_and_disabled_tier_are_distinct_from_failure() {
        let missing = run(request("agents-hub-conformance-missing-entry", ConformanceTier::Tier1)).await;
        assert!(missing.status.is_failure());
        let tier2 = run(request("hermes", ConformanceTier::Tier2)).await;
        assert_eq!(tier2.status, RealStatus::Unsupported);
        assert_eq!(tier2.checks[0].code.as_deref(), Some("UNSUPPORTED"));
        assert!(tier2.status.is_failure());
    }

    #[tokio::test]
    async fn missing_manifest_binary_is_not_a_pass() {
        let report = run(request("vela", ConformanceTier::Tier1)).await;
        assert!(matches!(report.status, RealStatus::Unsupported | RealStatus::SkippedMissingBinary));
    }

    #[tokio::test]
    async fn enabled_failure_cannot_be_skipped_away() {
        let report = run(request("agents-hub-conformance-missing-entry", ConformanceTier::Tier1)).await;
        assert_eq!(report.status, RealStatus::Fail);
        assert!(report.status.is_failure());
        assert!(report.checks.iter().any(|check| check.status == RealStatus::Fail));
    }

    #[tokio::test]
    async fn invalid_identity_fails_closed_and_redacts_host_paths() {
        let report = run(request("/Users/private/token=secret", ConformanceTier::Tier1)).await;
        assert_eq!(report.status, RealStatus::Fail);
        assert!(report.status.is_failure());
        let json = serde_json::to_string(&report).expect("real report JSON");
        assert!(!json.contains("/Users/"));
        assert!(!json.contains("token=secret"));
        assert!(json.contains("\"schema_version\":1"));
        assert!(json.contains("\"tier\":\"tier1\""));
    }

    #[cfg(feature = "tier2")]
    #[tokio::test]
    async fn tier2_api_is_explicitly_unavailable() {
        let report = crate::run_real_tier2(request("hermes", ConformanceTier::Tier2)).await;
        assert_eq!(report.status, RealStatus::Unsupported);
        assert!(report.status.is_failure());
        assert!(report.reclaim.is_none());
    }

    #[test]
    fn redaction_covers_paths_endpoints_and_credentials() {
        let text = redact_text("/Users/alice token=secret https://user:pass@example.test 12345");
        assert!(!text.contains("/Users/"));
        assert!(!text.contains("secret"));
        assert!(!text.contains("12345"));
    }

    #[test]
    fn redaction_preserves_metrics_and_redacts_process_identities() {
        let text = redact_text(
            "handshake_ms=1234 duration_ms=9876 pid=4321 pgid:5678 leader_pid=2468 9001",
        );
        assert!(text.contains("handshake_ms=1234"), "{text}");
        assert!(text.contains("duration_ms=9876"), "{text}");
        assert!(text.contains("pid=[process-identity]"), "{text}");
        assert!(text.contains("pgid:[process-identity]"), "{text}");
        assert!(text.contains("leader_pid=[process-identity]"), "{text}");
        assert!(!text.contains("4321"), "{text}");
        assert!(!text.contains("5678"), "{text}");
        assert!(!text.contains("2468"), "{text}");
        assert!(!text.contains("9001"), "{text}");
    }

    #[test]
    fn vendor_auth_classification_requires_refusal_and_clean_reclaim() {
        assert_eq!(classify_probe_refusal(Refusal::ProbeFailed, false), RealStatus::Unverified);
        assert_eq!(classify_probe_refusal(Refusal::ProbeFailed, true), RealStatus::VendorAuthLocked);
        assert_eq!(classify_probe_refusal(Refusal::ProtocolError, true), RealStatus::Unsupported);
        assert_eq!(classify_probe_refusal(Refusal::ConsentMissing, true), RealStatus::Unsupported);
        assert!(probe_reclaim_clean(Refusal::ProbeFailed));
        assert_eq!(
            classify_probe_refusal(
                Refusal::ProbeFailed,
                probe_reclaim_clean(Refusal::ProbeFailed)
            ),
            RealStatus::VendorAuthLocked
        );
        for code in [Refusal::DescendantsAlive, Refusal::ReclaimUnverified] {
            assert!(!probe_reclaim_clean(code));
            assert_eq!(
                classify_probe_refusal(code, probe_reclaim_clean(code)),
                RealStatus::Fail
            );
        }
    }

    #[test]
    fn vendor_auth_lock_requires_a_clean_reclaim_projection() {
        let dirty = ReclaimProofReport::unverified();
        assert_eq!(downgrade_for_unclean_reclaim(RealStatus::VendorAuthLocked, Some(&dirty)), RealStatus::Unverified);
        let clean = ReclaimProofReport {
            tree_exit: crate::TreeExitReport::Gone,
            cleanup: crate::CleanupReport::Done,
            survivors: 0,
            ..ReclaimProofReport::unverified()
        };
        assert_eq!(downgrade_for_unclean_reclaim(RealStatus::VendorAuthLocked, Some(&clean)), RealStatus::VendorAuthLocked);
    }
}
