//! Real-binary discovery, handshake, cancellation and reclaim checks.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(feature = "tier2")]
use std::ffi::OsString;
#[cfg(feature = "tier2")]
use std::io::{Seek, SeekFrom, Write as _};
#[cfg(feature = "tier2")]
use std::sync::{Arc, Mutex};

use agents_hub::discovery::{Discovered, Discovery, ProbeEnv, ShellAnswer};
use agents_hub::manifest::{Entry, ProfileBinding};
#[cfg(feature = "tier2")]
use agents_hub::{
    Destination, FrameSink, ModelSelection, PureReasoning, Refused, RuntimeHandle, RuntimeRegistry,
    Session, StopReason, StructuredShotTask, TurnFrame, TurnRequest,
};
use agents_hub::{
    HostAuthStatus, PermissionMode, Refusal, SessionOptions, SessionProfile, Transport,
};
use agents_hub_dev::supervise::Supervisor;
#[cfg(feature = "tier2")]
use agents_hub_dev::supervise::{
    AbortObservation, LeaderState, ProcessTree, ReclaimBudget, ReclaimProof, ReclaimReason,
    ReclaimRequest, SpawnSpec, StdioMode,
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

// Only in-crate tests inject a discovery environment; production runs use `run`.
#[cfg(test)]
async fn run_with_env(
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
    let requested_binding = request.binding.clone();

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
        let outer_deadline = Instant::now() + request.timeout;
        let outcome = tokio::time::timeout_at(outer_deadline.into(), async {
            match injected {
                Some((env, cwd)) => {
                    run_tier1_with_env(
                        &entry,
                        requested_binding.as_deref(),
                        &mut checks,
                        &mut reclaim,
                        env,
                        cwd,
                        outer_deadline,
                    )
                    .await
                }
                None => {
                    run_tier1(
                        &entry,
                        requested_binding.as_deref(),
                        &mut checks,
                        &mut reclaim,
                        outer_deadline,
                    )
                    .await
                }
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
                && !matches!(
                    status,
                    RealStatus::SkippedMissingBinary | RealStatus::Unsupported
                ))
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
    binding_request: Option<&str>,
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
    outer_deadline: Instant,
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
    let env = ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        home,
        current_uid(),
        Duration::from_secs(5),
        HashMap::new(),
    );
    run_tier1_with_env(
        entry,
        binding_request,
        checks,
        reclaim,
        env,
        temp.path().to_path_buf(),
        outer_deadline,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_tier1_with_env(
    entry: &str,
    binding_request: Option<&str>,
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
    env: ProbeEnv,
    cwd: PathBuf,
    outer_deadline: Instant,
) -> Result<RealStatus, Refusal> {
    let manifest = Discovery::builtin_manifest().map_err(|_| Refusal::InvalidInput)?;
    let selected = manifest.normalize(entry).ok_or(Refusal::InvalidInput)?;
    install_host_binary(
        selected.command.as_deref().unwrap_or(&selected.id),
        &env.home,
    );
    let (binding, profile) = select_request_binding(selected, binding_request)?;
    let driver = driver_for_transport(&binding.transport)?;

    let registry = agents_hub::RuntimeRegistry::new();
    let discovery = Discovery::run(&manifest, &env, &registry).await;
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
        vec![
            "clean_batch=true".to_owned(),
            format!("entry={}", selected.id),
        ],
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

    let probe_budget = inner_probe_budget(outer_deadline, Instant::now());
    let probe = match tokio::time::timeout(
        probe_budget,
        driver.probe_binding(&runtime, &registry, profile, Some(&binding.id)),
    )
    .await
    {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => {
            let auth_refusal = explicit_no_credential_auth_refusal(&error.message);
            let classified = classify_probe_refusal(error.code, auth_refusal);
            let code = if error.code == Refusal::ConsentMissing {
                "CONSENT_REQUIRED"
            } else {
                error.code.as_str()
            };
            let mut evidence = vec![format!("failure={}", error.code.as_str())];
            if error.code == Refusal::HostAuthUnavailable {
                evidence.push(format!(
                    "host_auth={}",
                    HostAuthStatus::Unavailable.as_str()
                ));
            }
            if error.code == Refusal::ConsentMissing {
                evidence.push("process_launched=false".to_owned());
            } else if matches!(
                error.code,
                Refusal::ProbeFailed | Refusal::CapabilityUnproven
            ) {
                evidence.push("reclaim=clean".to_owned());
                evidence.push(if auth_refusal {
                    "auth_refusal=explicit".to_owned()
                } else {
                    "auth_refusal=absent".to_owned()
                });
            } else if matches!(
                error.code,
                Refusal::DescendantsAlive | Refusal::ReclaimUnverified
            ) {
                evidence.push("reclaim=unverified".to_owned());
            }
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
            format!("binding={}", binding.id),
            format!("handshake_ms={}", probe.handshake.as_millis()),
            format!("host_auth={}", probe.host_auth.as_str()),
        ],
    );

    let session = match driver
        .open(
            &runtime,
            &registry,
            SessionOptions::new(cwd)
                .with_profile(profile)
                .with_binding(Some(binding.id.clone()))
                .with_permission_mode(PermissionMode::DenyAll),
        )
        .await
    {
        Ok(session) => session,
        Err(error) => {
            // open() returns only Refused, not a ReclaimProof projection. Do not
            // infer a clean reclaim from ProtocolError/Unsupported, and mark
            // Timeout/closing reclaim refusals unverified: Timeout can cover both
            // clean and unclean expired cleanup in the driver.
            let mut evidence = vec![format!("failure={}", error.code.as_str())];
            let status = match error.code {
                Refusal::HostAuthUnavailable => {
                    evidence.push(format!(
                        "host_auth={}",
                        HostAuthStatus::Unavailable.as_str()
                    ));
                    RealStatus::VendorAuthLocked
                }
                Refusal::ProtocolError | Refusal::Unsupported => RealStatus::Unsupported,
                Refusal::Timeout => {
                    evidence.push("reclaim=unverified".to_owned());
                    RealStatus::Unverified
                }
                Refusal::DescendantsAlive | Refusal::ReclaimUnverified => {
                    evidence.push("reclaim=unverified".to_owned());
                    RealStatus::Fail
                }
                _ => RealStatus::Fail,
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
        Ok(Ok(proof)) => Some(ReclaimProofReport::project(proof)),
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

// Keep the nested probe timeout strictly below the remaining outer request
// deadline at the probe call site so a slow handshake reports its own
// structured probe TIMEOUT instead of being dropped by the outer timeout.
fn inner_probe_budget(outer_deadline: Instant, now: Instant) -> Duration {
    let remaining = outer_deadline.saturating_duration_since(now);
    let reserve = (remaining / 5).max(Duration::from_millis(1));
    remaining
        .checked_sub(reserve)
        .filter(|budget| !budget.is_zero())
        .unwrap_or_else(|| remaining / 2)
}

fn explicit_no_credential_auth_refusal(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "vendor auth required",
        "vendor authentication required",
        "no credential",
        "no credentials",
        "missing credential",
        "missing credentials",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

// Driver probes reclaim their process tree before returning and rewrite an
// unclean reclaim to a reclaim refusal, so ProbeFailed/CapabilityUnproven
// implies an observed clean reclaim under that upheld driver contract.
// VendorAuthLocked additionally requires explicit no-credential auth evidence;
// ordinary probe failures stay Unverified with their original code preserved.
fn classify_probe_refusal(code: Refusal, auth_refusal: bool) -> RealStatus {
    match code {
        Refusal::HostAuthUnavailable => RealStatus::VendorAuthLocked,
        Refusal::ProbeFailed | Refusal::CapabilityUnproven if auth_refusal => {
            RealStatus::VendorAuthLocked
        }
        Refusal::ProbeFailed | Refusal::CapabilityUnproven => RealStatus::Unverified,
        Refusal::DescendantsAlive | Refusal::ReclaimUnverified => RealStatus::Unverified,
        Refusal::ConsentMissing | Refusal::Unsupported => RealStatus::Unsupported,
        _ => RealStatus::Fail,
    }
}

fn downgrade_for_unclean_reclaim(
    status: RealStatus,
    reclaim: Option<&ReclaimProofReport>,
) -> RealStatus {
    match reclaim {
        Some(proof)
            if matches!(
                proof.tree_exit,
                crate::TreeExitReport::Gone | crate::TreeExitReport::ZombiesOnly
            ) && matches!(
                proof.cleanup,
                crate::CleanupReport::Done | crate::CleanupReport::NotNeeded
            ) && proof.survivors == 0 =>
        {
            status
        }
        _ => RealStatus::Unverified,
    }
}

fn default_profile_for(entry: &str) -> SessionProfile {
    if entry == "omp" {
        SessionProfile::PureReasoning
    } else {
        SessionProfile::Agentic
    }
}

fn binding_matches_request(binding: &ProfileBinding, requested: &str) -> bool {
    if binding.id.eq_ignore_ascii_case(requested) {
        return true;
    }
    let normalized = requested.trim().to_ascii_lowercase().replace('_', "-");
    if binding
        .id
        .replace('_', "-")
        .eq_ignore_ascii_case(&normalized)
    {
        return true;
    }
    match normalized.as_str() {
        "acp" => matches!(binding.transport, Transport::Acp { .. }),
        "native-sdk" => matches!(binding.transport, Transport::NativeSdk { .. }),
        "omp-rpc" => matches!(
            &binding.transport,
            Transport::Rpc { protocol, .. } if protocol == "omp-rpc"
        ),
        "pi-rpc" => matches!(
            &binding.transport,
            Transport::Rpc { protocol, .. } if protocol == "pi-rpc"
        ),
        "omp-structured-shot" | "omp-headless" => matches!(
            &binding.transport,
            Transport::Headless { protocol, .. } if protocol == "omp-headless"
        ),
        _ => false,
    }
}

fn select_request_binding<'a>(
    selected: &'a Entry,
    requested: Option<&str>,
) -> Result<(&'a ProfileBinding, SessionProfile), Refusal> {
    let default_profile = default_profile_for(&selected.id);
    if let Some(requested) = requested {
        let requested = requested.trim();
        if requested.is_empty() {
            return Err(Refusal::InvalidInput);
        }
        let binding = selected
            .bindings
            .iter()
            .find(|binding| binding_matches_request(binding, requested))
            .ok_or(Refusal::InvalidInput)?;
        let profile = if binding.profiles.contains(&default_profile) {
            default_profile
        } else {
            binding
                .profiles
                .first()
                .copied()
                .ok_or(Refusal::Unsupported)?
        };
        return Ok((binding, profile));
    }
    let binding = selected
        .bindings
        .iter()
        .find(|binding| binding.profiles.contains(&default_profile))
        .ok_or(Refusal::Unsupported)?;
    Ok((binding, default_profile))
}

fn driver_for_transport(transport: &Transport) -> Result<ActiveDriver, Refusal> {
    match transport {
        Transport::Acp { .. } => active_acp().ok_or(Refusal::Unsupported),
        Transport::NativeSdk { sdk, .. } => match sdk {
            agents_hub::Sdk::Claude => active_claude().ok_or(Refusal::Unsupported),
            agents_hub::Sdk::Codex => active_codex().ok_or(Refusal::Unsupported),
            agents_hub::Sdk::Dsh => active_dsh().ok_or(Refusal::Unsupported),
            _ => Err(Refusal::Unsupported),
        },
        Transport::Rpc { protocol, .. } if protocol == "omp-rpc" => {
            active_omp().ok_or(Refusal::Unsupported)
        }
        Transport::Rpc { protocol, .. } if protocol == "pi-rpc" => {
            active_pi().ok_or(Refusal::Unsupported)
        }
        Transport::Headless { protocol, .. } if protocol == "omp-headless" => {
            active_omp_structured_shot().ok_or(Refusal::Unsupported)
        }
        Transport::Rpc { .. } | Transport::Headless { .. } => Err(Refusal::Unsupported),
        _ => Err(Refusal::Unsupported),
    }
}

#[cfg(feature = "tier2")]
const TIER2_SUPPORTED: [&str; 3] = ["omp", "codex", "opencode"];
#[cfg(feature = "tier2")]
const CANCEL_LIMIT_US: u128 = 20_000;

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
    fn push(&mut self, frame: TurnFrame) -> Result<(), Refused> {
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
struct PrivateDirs {
    home: PathBuf,
    codex_home: PathBuf,
    xdg_config_home: PathBuf,
}

#[cfg(feature = "tier2")]
struct PrivateConfigFile {
    file: fs::File,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

#[cfg(feature = "tier2")]
#[derive(Default)]
struct PrivateConfigState {
    created: HashMap<PathBuf, PrivateConfigFile>,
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
    let binding_id = match select_request_binding(selected, request.binding.as_deref()) {
        Ok((binding, _)) => binding.id.clone(),
        Err(code) => {
            let (status, check, message) = if code == Refusal::InvalidInput {
                (
                    RealStatus::Fail,
                    "request",
                    "request must name a known manifest binding",
                )
            } else {
                (
                    RealStatus::Unsupported,
                    "real_turn",
                    "entry has no binding for its default profile",
                )
            };
            push(
                &mut checks,
                check,
                status,
                Some(code.as_str()),
                vec![message.to_owned()],
            );
            return finish_report(entry, status, checks, None, started);
        }
    };
    let command = selected
        .command
        .as_deref()
        .unwrap_or(&selected.id)
        .to_owned();
    let Some(found) = resolve_host_command(&command) else {
        push(
            &mut checks,
            "discovery",
            RealStatus::SkippedMissingBinary,
            Some("NOT_INSTALLED"),
            vec!["binary=absent".to_owned()],
        );
        return finish_report(
            entry,
            RealStatus::SkippedMissingBinary,
            checks,
            None,
            started,
        );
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
    let root = match TempDir::with_prefix("agents-hub-tier2-") {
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
    let child_env = env_vars;
    let timeout_ms = request.timeout.as_millis().max(1).to_string();
    let args: Vec<OsString> = vec![
        "--real".into(),
        "--entry".into(),
        entry.clone().into(),
        "--binding".into(),
        binding_id.into(),
        "--tier".into(),
        "tier2".into(),
        "--internal-tier2-child".into(),
        root.path().as_os_str().to_owned(),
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
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Null,
    };
    let spawned = match Supervisor::new().spawn_isolated(spec).await {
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
    let (tree, stdio) = spawned.into_parts();
    drop(stdio);
    let outcome = observe_and_reclaim_tree(tree, request.timeout, ReclaimBudget::default()).await;
    let timed_out = outcome.timed_out;
    let wait_failed = outcome.wait_failed;
    let parent_proof = outcome.proof;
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
    if report.schema_version != 1 || report.entry != entry || report.tier != ConformanceTier::Tier2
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
    let child_success = outcome.exit_success;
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
pub(super) async fn run_tier2_internal(
    request: RealConformanceRequest,
    private_root: PathBuf,
) -> RealConformanceReport {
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
    run_tier2_child(request, started, private_root).await
}

#[cfg(feature = "tier2")]
async fn run_tier2_child(
    request: RealConformanceRequest,
    started: Instant,
    private_root: PathBuf,
) -> RealConformanceReport {
    let entry = request.entry.trim().to_owned();
    let mut checks = Vec::new();
    let mut reclaim = None;
    let dirs = match validate_private_root(&private_root) {
        Ok(dirs) => dirs,
        Err(_) => {
            push(
                &mut checks,
                "launcher",
                RealStatus::Fail,
                Some("PRIVATE_ENV_REJECTED"),
                vec!["private_root=rejected".to_owned()],
            );
            return finish_report(entry, RealStatus::Fail, checks, None, started);
        }
    };
    let mut config_state = PrivateConfigState::default();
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
    let (binding, profile) = match select_request_binding(selected, request.binding.as_deref()) {
        Ok(selection) => selection,
        Err(code) => {
            let (status, check, message) = if code == Refusal::InvalidInput {
                (
                    RealStatus::Fail,
                    "request",
                    "request must name a known manifest binding",
                )
            } else {
                (
                    RealStatus::Unsupported,
                    "real_turn",
                    "entry has no binding for its default profile",
                )
            };
            push(
                &mut checks,
                check,
                status,
                Some(code.as_str()),
                vec![message.to_owned()],
            );
            return finish_report(entry, status, checks, reclaim, started);
        }
    };
    let home = dirs.home.clone();
    let probe_env = ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        home.clone(),
        current_uid(),
        Duration::from_secs(5),
        HashMap::new(),
    );
    let registry = RuntimeRegistry::new();
    let discovery = Discovery::run(&manifest, &probe_env, &registry).await;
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
    let runtime = discovery
        .candidates
        .iter()
        .find_map(|(candidate, verdict)| {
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
            Some(Discovered::ProbeFailed(_)) => (
                RealStatus::Unverified,
                "PROBE_FAILED",
                "discovery=probe_failed",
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
        vec![
            "clean_batch=true".to_owned(),
            format!("entry={}", selected.id),
            format!("binding={}", binding.id),
        ],
    );
    let driver = match driver_for_transport(&binding.transport) {
        Ok(driver) => driver,
        Err(_) => {
            push(
                &mut checks,
                "real_turn",
                RealStatus::Unsupported,
                Some("UNSUPPORTED"),
                vec!["driver_feature=disabled".to_owned()],
            );
            return finish_report(entry, RealStatus::Unsupported, checks, reclaim, started);
        }
    };
    let positive = match run_positive_phase(
        &selected.id,
        &binding.id,
        profile,
        &driver,
        &runtime,
        &registry,
        &home,
        &dirs,
        &mut config_state,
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
    let mut positive_evidence = vec![
        "stop=end_turn".to_owned(),
        format!("frames={}", positive.frames),
        format!("loopback_requests={}", positive.requests),
        "loopback=verified".to_owned(),
        "positive_reclaim=clean".to_owned(),
    ];
    positive_evidence.extend(proof_evidence(&positive.proof));
    push(
        &mut checks,
        "real_turn",
        RealStatus::Pass,
        None,
        positive_evidence,
    );
    reclaim = None;
    let cancel = match run_cancel_phase(
        &selected.id,
        &binding.id,
        profile,
        &driver,
        &runtime,
        &registry,
        &home,
        &dirs,
        &mut config_state,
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
    let status = apply_cancel_result(&mut checks, &mut reclaim, cancel);
    finish_report(entry, status, checks, reclaim, started)
}

#[cfg(feature = "tier2")]
fn apply_cancel_result(
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
    cancel: CancelSuccess,
) -> RealStatus {
    let evidence = vec![
        format!("cancel_us={}", cancel.cancel_us),
        format!("limit_us={CANCEL_LIMIT_US}"),
        format!("stop={}", cancel.stop),
        format!("loopback_requests={}", cancel.requests),
        "cancel_boundary=driver-return".to_owned(),
    ];
    let within_limit = cancel.cancel_us <= CANCEL_LIMIT_US;
    if within_limit {
        push(checks, "cancel", RealStatus::Pass, None, evidence);
    } else {
        push(
            checks,
            "cancel",
            RealStatus::Fail,
            Some("CANCEL_LATENCY"),
            evidence,
        );
    }
    push(
        checks,
        "reclaim",
        RealStatus::Pass,
        None,
        proof_evidence(&cancel.proof),
    );
    *reclaim = Some(cancel.proof);
    if within_limit {
        RealStatus::Pass
    } else {
        RealStatus::Fail
    }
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
    if let Some(proof) = &failure.proof
        && failure.check != "reclaim"
    {
        if clean_proof(proof) {
            push(
                checks,
                "reclaim",
                RealStatus::Pass,
                None,
                proof_evidence(proof),
            );
        } else {
            push(
                checks,
                "reclaim",
                RealStatus::Unverified,
                Some("RECLAIM_UNVERIFIED"),
                proof_evidence(proof),
            );
        }
    }
    *reclaim = failure.proof;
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
    vars.push(("PATH".to_owned(), safe_path_for(&home, &target)));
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
fn ensure_private_dir(path: &Path) -> Result<(), Refusal> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => set_private_dir(path),
        Ok(_) => Err(Refusal::InvalidInput),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|_| Refusal::Internal)?;
            set_private_dir(path)
        }
        Err(_) => Err(Refusal::Internal),
    }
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
    if let Some(node) = resolve_host_command("node")
        && let Some(parent) = node.parent()
    {
        push_unique_dir(&mut dirs, parent.to_path_buf());
    }
    for fixed in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        push_unique_dir(&mut dirs, PathBuf::from(fixed));
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| OsString::from("/usr/bin:/bin"))
}

#[cfg(feature = "tier2")]
fn validate_private_root(root_arg: &Path) -> Result<PrivateDirs, Refusal> {
    let mut paths = Vec::new();
    for key in [
        "HOME",
        "CODEX_HOME",
        "DSH_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "TMPDIR",
    ] {
        let path = PathBuf::from(std::env::var_os(key).ok_or(Refusal::InvalidInput)?);
        paths.push((key, path));
    }
    validate_private_root_paths(root_arg, &paths)
}

#[cfg(feature = "tier2")]
fn validate_private_root_paths(
    root_arg: &Path,
    env_paths: &[(&str, PathBuf)],
) -> Result<PrivateDirs, Refusal> {
    let meta = fs::symlink_metadata(root_arg).map_err(|_| Refusal::InvalidInput)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Refusal::InvalidInput);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o777 != 0o700 || meta.uid() != current_uid() {
            return Err(Refusal::InvalidInput);
        }
    }
    let name = root_arg
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !name.starts_with("agents-hub-tier2-") {
        return Err(Refusal::InvalidInput);
    }
    let root = fs::canonicalize(root_arg).map_err(|_| Refusal::InvalidInput)?;
    let mut validated = Vec::new();
    for (key, expected) in [
        ("HOME", "home"),
        ("CODEX_HOME", "codex"),
        ("DSH_HOME", "dsh"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
        ("TMPDIR", "tmp"),
    ] {
        let raw = env_paths
            .iter()
            .find_map(|(name, path)| (*name == key).then_some(path.clone()))
            .ok_or(Refusal::InvalidInput)?;
        let meta = fs::symlink_metadata(&raw).map_err(|_| Refusal::InvalidInput)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(Refusal::InvalidInput);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.mode() & 0o777 != 0o700 || meta.uid() != current_uid() {
                return Err(Refusal::InvalidInput);
            }
        }
        let canonical = fs::canonicalize(&raw).map_err(|_| Refusal::InvalidInput)?;
        if canonical.parent() != Some(root.as_path())
            || canonical.file_name().and_then(|name| name.to_str()) != Some(expected)
        {
            return Err(Refusal::InvalidInput);
        }
        validated.push(canonical);
    }
    Ok(PrivateDirs {
        home: validated[0].clone(),
        codex_home: validated[1].clone(),
        xdg_config_home: validated[3].clone(),
    })
}

#[cfg(feature = "tier2")]
fn set_private_file_permissions(file: &fs::File) -> Result<(), Refusal> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| Refusal::Internal)?;
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

#[cfg(feature = "tier2")]
fn write_private_file(
    path: &Path,
    contents: &str,
    state: &mut PrivateConfigState,
) -> Result<(), Refusal> {
    if state.created.contains_key(path) {
        let meta = fs::symlink_metadata(path).map_err(|_| Refusal::InvalidInput)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(Refusal::InvalidInput);
        }
        let existing = state.created.get_mut(path).expect("checked created map");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.dev() != existing.dev || meta.ino() != existing.ino {
                return Err(Refusal::InvalidInput);
            }
        }
        existing.file.set_len(0).map_err(|_| Refusal::Internal)?;
        existing
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|_| Refusal::Internal)?;
        existing
            .file
            .write_all(contents.as_bytes())
            .map_err(|_| Refusal::Internal)?;
        set_private_file_permissions(&existing.file)?;
        return Ok(());
    }
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(Refusal::InvalidInput),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Refusal::Internal),
    }
    if let Some(parent) = path.parent() {
        match fs::symlink_metadata(parent) {
            Ok(meta) => {
                if !meta.is_dir() || meta.file_type().is_symlink() {
                    return Err(Refusal::InvalidInput);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(parent).map_err(|_| Refusal::Internal)?;
                set_private_dir(parent)?;
            }
            Err(_) => return Err(Refusal::Internal),
        }
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            Refusal::InvalidInput
        } else {
            Refusal::Internal
        }
    })?;
    file.write_all(contents.as_bytes())
        .map_err(|_| Refusal::Internal)?;
    set_private_file_permissions(&file)?;
    let entry = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata().map_err(|_| Refusal::Internal)?;
            PrivateConfigFile {
                file,
                dev: meta.dev(),
                ino: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            PrivateConfigFile { file }
        }
    };
    state.created.insert(path.to_path_buf(), entry);
    Ok(())
}

#[cfg(feature = "tier2")]
fn configure_loopback(
    entry: &str,
    base_url: &str,
    dirs: &PrivateDirs,
    state: &mut PrivateConfigState,
) -> Result<(), Refusal> {
    match entry {
        "codex" => {
            let config = format!(
                "model_provider = \"loopback\"\nmodel = \"loopback-model\"\napproval_policy = \"never\"\nsandbox_mode = \"danger-full-access\"\n[model_providers.loopback]\nname = \"Loopback\"\nbase_url = {}\nwire_api = \"responses\"\nrequires_openai_auth = false\nsupports_websockets = false\n",
                serde_json::to_string(base_url).map_err(|_| Refusal::Internal)?
            );
            write_private_file(&dirs.codex_home.join("config.toml"), &config, state)
        }
        "opencode" => {
            let dir = dirs.xdg_config_home.join("opencode");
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
            write_private_file(&dir.join("opencode.json"), &config.to_string(), state)
        }
        "omp" => {
            let quoted_base = serde_json::to_string(base_url).map_err(|_| Refusal::Internal)?;
            let models = format!(
                "providers:\n  \"loopback\":\n    baseUrl: {quoted_base}\n    api: \"openai-completions\"\n    auth: none\n    serverSideFallback: false\n    models:\n      - id: \"loopback-model\"\n        name: \"loopback-model\"\n        api: \"openai-completions\"\n        reasoning: false\n        input: [text]\n        contextWindow: 8192\n        maxTokens: 256\n        cost:\n          input: 0\n          output: 0\n          cacheRead: 0\n          cacheWrite: 0\n"
            );
            let config = format!(
                "modelRoles:\n  default: \"loopback/loopback-model\"\nenabledModels:\n  - \"loopback/loopback-model\"\nretry:\n  modelFallback: false\n  fallbackOn: any\nproviders:\n  \"loopback\":\n    serverSideFallback: false\n    api: \"openai-completions\"\n    baseUrl: {quoted_base}\n    model: \"loopback-model\"\nadvisor:\n  enabled: false\nmagicKeywords:\n  enabled: false\nmodels:\n  offline: true\n  noJudge: true\n  noSpotlight: true\nupdate:\n  auto: false\ntelemetry:\n  otlpExportEnabled: false\n"
            );
            let omp_dir = dirs.home.join(".omp");
            let dir = omp_dir.join("agent");
            ensure_private_dir(&omp_dir)?;
            ensure_private_dir(&dir)?;
            write_private_file(&dir.join("models.yml"), &models, state)?;
            write_private_file(&dir.join("config.yml"), &config, state)
        }
        _ => Err(Refusal::Unsupported),
    }
}

#[cfg(feature = "tier2")]
struct LauncherOutcome {
    timed_out: bool,
    wait_failed: bool,
    exit_success: bool,
    proof: ReclaimProof,
}

/// Observes the launcher leader without reaping it, then reclaims the tree and
/// only lets reclaim reap the leader. Reaping the leader first would allow its
/// process-group id to be reused before the group-signal ladder runs.
#[cfg(feature = "tier2")]
async fn observe_and_reclaim_tree(
    mut tree: ProcessTree,
    timeout: Duration,
    budget: ReclaimBudget,
) -> LauncherOutcome {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut observed_status = None;
    let mut timed_out = false;
    let mut wait_failed = false;
    loop {
        match tree.leader() {
            LeaderState::Exited(status) => {
                observed_status = Some(status);
                break;
            }
            LeaderState::AlreadyReaped | LeaderState::ObservationFailed => {
                wait_failed = true;
                break;
            }
            LeaderState::Alive => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    timed_out = true;
                    break;
                }
                let remaining = deadline.saturating_duration_since(now);
                tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
            }
            _ => {
                wait_failed = true;
                break;
            }
        }
    }
    let reason = if timed_out {
        ReclaimReason::Timeout
    } else {
        ReclaimReason::Shutdown
    };
    // No explicit abort is issued before reclaim: the reclaim ladder itself
    // performs TERM/KILL, so the caller has not requested an abort action.
    let abort = AbortObservation::NotRequested;
    let proof = tree
        .reclaim(ReclaimRequest {
            reason,
            abort,
            budget,
        })
        .await;
    let exit_success = observed_status.is_some_and(|status| status.success());
    LauncherOutcome {
        timed_out,
        wait_failed,
        exit_success,
        proof,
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
fn turn_request(profile: SessionProfile, base_url: &str) -> Result<TurnRequest, Refusal> {
    match profile {
        SessionProfile::PureReasoning => {
            let destination = Destination::new(
                "loopback".to_owned(),
                "loopback-model".to_owned(),
                "openai-completions".to_owned(),
                base_url.to_owned(),
            );
            PureReasoning::new(
                destination,
                r#"{"ok":true,"at":"@safe"}"#.to_owned(),
                serde_json::json!({"type": "object"}),
            )
            .map(TurnRequest::PureReasoning)
            .map_err(|error| error.code)
        }
        SessionProfile::StructuredShot => Ok(TurnRequest::StructuredShot(StructuredShotTask::new(
            "Reply with the word loopback".to_owned(),
            serde_json::json!({"type": "object"}),
        ))),
        _ => Ok(TurnRequest::Agentic {
            prompt: "Reply with the word loopback".to_owned(),
        }),
    }
}

#[cfg(feature = "tier2")]
fn session_options(cwd: &Path, profile: SessionProfile, binding_id: &str) -> SessionOptions {
    let options = SessionOptions::new(cwd.to_path_buf())
        .with_profile(profile)
        .with_binding(Some(binding_id.to_owned()));
    if matches!(profile, SessionProfile::StructuredShot) {
        options.with_model(Some(
            ModelSelection::new("loopback-model").with_provider(Some("loopback".to_owned())),
        ))
    } else {
        options
    }
}

#[cfg(feature = "tier2")]
fn clean_proof(proof: &ReclaimProofReport) -> bool {
    matches!(
        proof.tree_exit,
        crate::TreeExitReport::Gone | crate::TreeExitReport::ZombiesOnly
    ) && matches!(
        proof.cleanup,
        crate::CleanupReport::Done | crate::CleanupReport::NotNeeded
    ) && proof.survivors == 0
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
        crate::CleanupReport::NotNeeded => "not_needed",
    };
    vec![
        format!("tree_exit={tree}"),
        format!("cleanup={cleanup}"),
        format!("survivors={}", proof.survivors),
    ]
}

#[cfg(feature = "tier2")]
#[allow(clippy::too_many_arguments)]
async fn run_positive_phase(
    entry: &str,
    binding_id: &str,
    profile: SessionProfile,
    driver: &ActiveDriver,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    dirs: &PrivateDirs,
    config_state: &mut PrivateConfigState,
    budget: Duration,
) -> Result<PositiveSuccess, PhaseFailure> {
    let server = LoopbackServer::bind().await.map_err(|_| {
        PhaseFailure::new(RealStatus::Unverified, "LOOPBACK_BIND", "real_turn", None)
    })?;
    if let Err(code) = configure_loopback(entry, &server.base_url(), dirs, config_state) {
        server.shutdown().await;
        return Err(PhaseFailure::new(
            if code == Refusal::Unsupported {
                RealStatus::Unsupported
            } else {
                RealStatus::Unverified
            },
            if code == Refusal::InvalidInput {
                "PRIVATE_CONFIG_REJECTED"
            } else {
                "PRIVATE_CONFIG"
            },
            "real_turn",
            None,
        ));
    }
    let session = match tokio::time::timeout(
        budget,
        driver.open(
            runtime,
            registry,
            session_options(cwd, profile, binding_id).with_permission_mode(PermissionMode::DenyAll),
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
    let request = match turn_request(profile, &server.base_url()) {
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
    let mut recorder = Tier2Recorder::default();
    let turn = tokio::time::timeout(budget, session.turn(request, &mut recorder)).await;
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
#[allow(clippy::too_many_arguments)]
async fn run_cancel_phase(
    entry: &str,
    binding_id: &str,
    profile: SessionProfile,
    driver: &ActiveDriver,
    runtime: &RuntimeHandle,
    registry: &RuntimeRegistry,
    cwd: &Path,
    dirs: &PrivateDirs,
    config_state: &mut PrivateConfigState,
    budget: Duration,
) -> Result<CancelSuccess, PhaseFailure> {
    let server = LoopbackServer::bind()
        .await
        .map_err(|_| PhaseFailure::new(RealStatus::Unverified, "LOOPBACK_BIND", "cancel", None))?;
    if let Err(code) = configure_loopback(entry, &server.base_url(), dirs, config_state) {
        server.shutdown().await;
        return Err(PhaseFailure::new(
            if code == Refusal::Unsupported {
                RealStatus::Unsupported
            } else {
                RealStatus::Unverified
            },
            if code == Refusal::InvalidInput {
                "PRIVATE_CONFIG_REJECTED"
            } else {
                "PRIVATE_CONFIG"
            },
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
            session_options(cwd, profile, binding_id).with_permission_mode(PermissionMode::DenyAll),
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
    let request = match turn_request(profile, &server.base_url()) {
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
    let mut turn_sink = recorder.clone();
    let mut turn_task =
        tokio::spawn(async move { turn_session.turn(request, &mut turn_sink).await });
    let expected_path = expected_loopback_path(entry);
    let wait_request =
        wait_for_generation_request(&server, expected_path, Duration::from_secs(15)).await;
    let mut cancel_us = 0u128;
    let mut cancel_failure = None;
    if !wait_request {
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
    let requests = server
        .requests()
        .get()
        .iter()
        .filter(|request| request.path == expected_path)
        .count();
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
        Err(error) if error.code == Refusal::Cancelled => (true, "cancelled"),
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

#[cfg(feature = "tier2")]
async fn wait_for_generation_request(
    server: &LoopbackServer,
    expected_path: &str,
    budget: Duration,
) -> bool {
    tokio::time::timeout(budget, async {
        loop {
            let log = server.requests();
            if log
                .get()
                .iter()
                .any(|request| request.path == expected_path)
            {
                return;
            }
            server.wait_for_requests(log.get().len() + 1).await;
        }
    })
    .await
    .is_ok()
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
    Some(ActiveDriver::Acp(agents_hub::AcpDriver::new()))
}

#[cfg(not(feature = "acp"))]
fn active_acp() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "claude")]
fn active_claude() -> Option<ActiveDriver> {
    Some(ActiveDriver::Claude(agents_hub::ClaudeDriver))
}

#[cfg(not(feature = "claude"))]
fn active_claude() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "codex")]
fn active_codex() -> Option<ActiveDriver> {
    Some(ActiveDriver::Codex(agents_hub::CodexDriver))
}

#[cfg(not(feature = "codex"))]
fn active_codex() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "dsh")]
fn active_dsh() -> Option<ActiveDriver> {
    Some(ActiveDriver::Dsh(agents_hub::DshDriver::with_timeouts(
        agents_hub::DshTimeouts::new(Duration::from_secs(10)),
    )))
}

#[cfg(not(feature = "dsh"))]
fn active_dsh() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "omp-rpc")]
fn active_omp() -> Option<ActiveDriver> {
    Some(ActiveDriver::OmpRpc(
        agents_hub::OmpRpcDriver::with_timeouts(agents_hub::OmpRpcTimeouts::new(
            Duration::from_secs(5),
            Duration::from_secs(5),
        )),
    ))
}

#[cfg(not(feature = "omp-rpc"))]
fn active_omp() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "omp-structured-shot")]
fn active_omp_structured_shot() -> Option<ActiveDriver> {
    Some(ActiveDriver::OmpStructuredShot(
        agents_hub::OmpStructuredShotDriver::new(),
    ))
}

#[cfg(not(feature = "omp-structured-shot"))]
fn active_omp_structured_shot() -> Option<ActiveDriver> {
    None
}

#[cfg(feature = "pi-rpc")]
fn active_pi() -> Option<ActiveDriver> {
    Some(ActiveDriver::PiRpc(agents_hub::PiRpcDriver::new()))
}

#[cfg(not(feature = "pi-rpc"))]
fn active_pi() -> Option<ActiveDriver> {
    None
}

fn current_uid() -> u32 {
    agents_hub::discovery::ProbeEnv::current().uid
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConformanceTier, RealConformanceRequest, RealStatus};

    fn request(entry: &str, tier: ConformanceTier) -> RealConformanceRequest {
        RealConformanceRequest {
            entry: entry.to_owned(),
            binding: None,
            tier,
            timeout: Duration::from_secs(30),
        }
    }

    #[cfg(all(unix, feature = "acp"))]
    fn conformance_binary() -> PathBuf {
        if let Some(path) = std::env::var_os("AGENTS_HUB_CONFORMANCE_BIN")
            .or_else(|| std::env::var_os("CARGO_BIN_EXE_agents-hub-conformance"))
            .map(PathBuf::from)
            .filter(|path| path.is_file())
        {
            return path;
        }
        if let Ok(exe) = std::env::current_exe() {
            for ancestor in exe.ancestors().skip(1).take(6) {
                let candidate = ancestor.join("agents-hub-conformance");
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        let workspace_candidate =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/agents-hub-conformance");
        if workspace_candidate.is_file() {
            return workspace_candidate;
        }
        panic!("agents-hub-conformance fixture binary not found");
    }

    #[test]
    fn binding_selection_preserves_defaults_and_selects_omp_and_dsh_bindings() {
        let manifest = Discovery::builtin_manifest().expect("manifest");
        let omp = manifest.normalize("omp").expect("omp entry");
        let (binding, profile) = select_request_binding(omp, None).expect("omp default");
        assert_eq!(binding.id, "pure_reasoning");
        assert_eq!(profile, SessionProfile::PureReasoning);
        for (requested, expected_id, expected_profile) in [
            ("acp", "acp", SessionProfile::Agentic),
            ("omp-rpc", "pure_reasoning", SessionProfile::PureReasoning),
            (
                "pure_reasoning",
                "pure_reasoning",
                SessionProfile::PureReasoning,
            ),
            (
                "omp-structured-shot",
                "structured_shot",
                SessionProfile::StructuredShot,
            ),
            (
                "structured_shot",
                "structured_shot",
                SessionProfile::StructuredShot,
            ),
        ] {
            let (binding, profile) =
                select_request_binding(omp, Some(requested)).expect("omp binding");
            assert_eq!(binding.id, expected_id, "{requested}");
            assert_eq!(profile, expected_profile, "{requested}");
        }
        assert_eq!(
            select_request_binding(omp, Some("missing")).unwrap_err(),
            Refusal::InvalidInput
        );
        assert_eq!(
            select_request_binding(omp, Some("  ")).unwrap_err(),
            Refusal::InvalidInput
        );

        let dsh = manifest.normalize("dsh").expect("dsh entry");
        let (binding, profile) = select_request_binding(dsh, None).expect("dsh default");
        assert_eq!(binding.id, "agentic");
        assert_eq!(profile, SessionProfile::Agentic);
        for (requested, expected_id) in [
            ("native_sdk", "agentic"),
            ("native-sdk", "agentic"),
            ("agentic", "agentic"),
            ("acp", "acp"),
        ] {
            let (binding, profile) =
                select_request_binding(dsh, Some(requested)).expect("dsh binding");
            assert_eq!(binding.id, expected_id, "{requested}");
            assert_eq!(profile, SessionProfile::Agentic, "{requested}");
        }
        assert_eq!(
            select_request_binding(dsh, Some("missing")).unwrap_err(),
            Refusal::InvalidInput
        );
    }

    #[test]
    fn driver_selection_uses_claude_and_omp_headless_drivers_honestly() {
        let claude = Transport::NativeSdk {
            sdk: agents_hub::Sdk::Claude,
            args: Vec::new(),
        };
        #[cfg(feature = "claude")]
        assert!(driver_for_transport(&claude).is_ok());
        #[cfg(not(feature = "claude"))]
        assert_eq!(
            driver_for_transport(&claude).err(),
            Some(Refusal::Unsupported)
        );

        let headless = Transport::Headless {
            protocol: "omp-headless".to_owned(),
            args: Vec::new(),
        };
        #[cfg(feature = "omp-structured-shot")]
        {
            let driver = driver_for_transport(&headless).expect("omp headless driver");
            assert!(
                driver
                    .supported_profiles()
                    .contains(&SessionProfile::StructuredShot)
            );
        }
        #[cfg(not(feature = "omp-structured-shot"))]
        assert_eq!(
            driver_for_transport(&headless).err(),
            Some(Refusal::Unsupported)
        );

        for transport in [
            Transport::Rpc {
                protocol: "unknown-rpc".to_owned(),
                args: Vec::new(),
            },
            Transport::Headless {
                protocol: "unknown-headless".to_owned(),
                args: Vec::new(),
            },
        ] {
            assert_eq!(
                driver_for_transport(&transport).err(),
                Some(Refusal::Unsupported)
            );
        }
    }

    #[cfg(feature = "tier2")]
    #[test]
    fn turn_request_follows_selected_profile() {
        let base_url = "http://127.0.0.1:9/v1";
        assert!(matches!(
            turn_request(SessionProfile::PureReasoning, base_url).expect("pure turn request"),
            TurnRequest::PureReasoning(_)
        ));
        assert!(matches!(
            turn_request(SessionProfile::Agentic, base_url).expect("agentic turn request"),
            TurnRequest::Agentic { .. }
        ));
        assert!(matches!(
            turn_request(SessionProfile::StructuredShot, base_url)
                .expect("structured shot turn request"),
            TurnRequest::StructuredShot(_)
        ));
    }

    #[test]
    fn nested_probe_budget_is_strictly_below_request_budget() {
        let base = Instant::now();
        for outer in [
            Duration::from_secs(30),
            Duration::from_secs(5),
            Duration::from_millis(100),
            Duration::from_millis(1),
            Duration::from_nanos(2),
            Duration::from_nanos(1),
        ] {
            let inner = inner_probe_budget(base + outer, base);
            assert!(inner < outer, "inner={inner:?} outer={outer:?}");
            assert!(
                !inner.is_zero() || outer <= Duration::from_nanos(1),
                "inner={inner:?} outer={outer:?}"
            );
        }
    }

    #[test]
    fn nested_probe_budget_tracks_remaining_outer_deadline_after_pre_probe_work() {
        let base = Instant::now();
        let outer_deadline = base + Duration::from_secs(5);
        // Pre-probe work consumes part of the outer deadline; the inner timeout
        // must still finish strictly before the absolute outer deadline.
        let probe_start = base + Duration::from_millis(1500);
        let remaining = outer_deadline.saturating_duration_since(probe_start);
        let inner = inner_probe_budget(outer_deadline, probe_start);
        assert!(!inner.is_zero());
        assert!(inner < remaining, "inner={inner:?} remaining={remaining:?}");
        assert!(probe_start + inner < outer_deadline);
    }

    #[cfg(all(unix, feature = "acp"))]
    #[tokio::test]
    async fn skipped_missing_binary_reports_not_installed_without_failure() {
        use std::os::unix::fs::MetadataExt;

        let root = tempfile::TempDir::new().expect("temporary root");
        let home = root.path().join("home");
        fs::create_dir_all(&home).expect("private home");
        let uid = fs::metadata(&home).expect("home metadata").uid();
        let env = ProbeEnv::new(
            PathBuf::from("/bin/sh"),
            home,
            uid,
            Duration::from_secs(5),
            HashMap::from([("PATH".to_owned(), String::new())]),
        );
        let report = run_with_env(
            request("hermes", ConformanceTier::Tier1),
            env,
            root.path().to_path_buf(),
        )
        .await;
        assert_eq!(
            report.status,
            RealStatus::SkippedMissingBinary,
            "{report:?}"
        );
        assert!(!report.status.is_failure());
        let probe = report
            .checks
            .iter()
            .find(|check| check.name == "probe")
            .expect("probe check");
        assert_eq!(probe.status, RealStatus::SkippedMissingBinary, "{probe:?}");
        assert_eq!(probe.code.as_deref(), Some("NOT_INSTALLED"));
        assert!(
            probe.evidence.iter().any(|line| line == "binary=absent"),
            "{probe:?}"
        );
    }

    #[cfg(all(unix, feature = "acp"))]
    #[tokio::test]
    async fn hanging_probe_reports_structured_timeout_before_outer_deadline() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::TempDir::new().expect("temporary root");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("private bin");
        let executable = bin.join("hermes");
        fs::write(&executable, "#!/bin/sh\nsleep 30\n").expect("hanging fixture");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("fixture mode");
        let env = ProbeEnv::new(
            PathBuf::from("/bin/sh"),
            home,
            current_uid(),
            Duration::from_secs(5),
            HashMap::from([("PATH".to_owned(), String::new())]),
        );
        let timeout = Duration::from_secs(2);
        let mut req = request("hermes", ConformanceTier::Tier1);
        req.timeout = timeout;
        let started = Instant::now();
        let report = run_with_env(req, env, root.path().to_path_buf()).await;
        let elapsed = started.elapsed();
        assert_eq!(report.status, RealStatus::Unverified, "{report:?}");
        let probe = report
            .checks
            .iter()
            .find(|check| check.name == "probe")
            .expect("probe check");
        assert_eq!(probe.status, RealStatus::Unverified, "{report:?}");
        assert_eq!(probe.code.as_deref(), Some("TIMEOUT"), "{report:?}");
        assert!(
            probe
                .evidence
                .iter()
                .any(|line| line == "handshake=timeout"),
            "{report:?}"
        );
        assert!(
            !report.checks.iter().any(|check| check.name == "deadline"),
            "outer deadline fired before the probe timeout: {report:?}"
        );
        assert!(
            elapsed < timeout,
            "probe timeout did not settle before the outer deadline: elapsed={elapsed:?} timeout={timeout:?}"
        );
    }

    #[cfg(all(unix, feature = "acp"))]
    #[tokio::test]
    async fn local_acp_process_probe_and_reclaim_pass() {
        use std::os::unix::fs::{MetadataExt, symlink};

        let binary = conformance_binary();
        let root = tempfile::TempDir::new().expect("temporary root");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("private bin");
        let target = bin.join("hermes");
        symlink(binary, &target).expect("link ACP fixture");
        let uid = fs::metadata(&home).expect("home metadata").uid();
        let env = ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            home,
            uid,
            Duration::from_secs(5),
            HashMap::new(),
        );
        let report = run_with_env(
            request("hermes", ConformanceTier::Tier1),
            env,
            root.path().to_path_buf(),
        )
        .await;
        assert_eq!(report.status, RealStatus::Pass, "{report:?}");
        assert!(report.reclaim.is_some(), "{report:?}");
        assert!(report.checks.iter().any(|check| check.name == "probe"));
        assert!(
            report
                .checks
                .iter()
                .any(|check| check.name == "cancel_close")
        );
    }

    #[cfg(all(unix, feature = "acp"))]
    #[tokio::test]
    async fn real_open_timeout_reports_unverified_reclaim_evidence_after_probe_success() {
        use std::os::unix::fs::MetadataExt;
        use std::process::Command;

        let root = tempfile::TempDir::new().expect("temporary root");
        let home = root.path().join("home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("private bin");
        let counter = root.path().join("probe-counter");
        let conformance = conformance_binary();
        let source = root.path().join("fake_peer.c");
        let program = bin.join("hermes");
        let c_string =
            |value: &str| format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
        let c_source = format!(
            r#"#include <fcntl.h>
#include <unistd.h>
int main(void) {{
    const char *counter = {counter};
    if (access(counter, F_OK) != 0) {{
        int fd = open(counter, O_CREAT | O_EXCL | O_WRONLY, 0600);
        if (fd >= 0) {{
            (void)write(fd, "1", 1);
            (void)close(fd);
        }}
        execl({conformance}, "agents-hub-conformance", "acp", (char *)0);
        return 127;
    }}
    for (;;) {{
        (void)sleep(30);
    }}
}}
"#,
            counter = c_string(counter.to_str().expect("counter path")),
            conformance = c_string(conformance.to_str().expect("conformance path")),
        );
        fs::write(&source, c_source).expect("write C fixture source");
        let compiler = std::env::var_os("CC")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from("/usr/bin/cc"));
        let compiled = Command::new(&compiler)
            .arg("-O0")
            .arg("-o")
            .arg(&program)
            .arg(&source)
            .output()
            .expect("compile trusted ACP fixture");
        assert!(
            compiled.status.success(),
            "compiler failed: {}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        let uid = fs::metadata(&home).expect("home metadata").uid();
        let env = ProbeEnv::new(
            PathBuf::from("/bin/zsh"),
            home,
            uid,
            Duration::from_secs(5),
            HashMap::new(),
        );
        let report = run_with_env(
            request("hermes", ConformanceTier::Tier1),
            env,
            root.path().to_path_buf(),
        )
        .await;
        assert_eq!(report.status, RealStatus::Unverified, "{report:?}");
        assert!(
            counter.exists(),
            "probe did not launch the fake peer: {report:?}"
        );
        let probe = report
            .checks
            .iter()
            .find(|check| check.name == "probe")
            .expect("probe check");
        assert_eq!(probe.status, RealStatus::Pass, "{report:?}");
        let handshake = report
            .checks
            .iter()
            .find(|check| check.name == "handshake")
            .expect("handshake check");
        assert_eq!(handshake.status, RealStatus::Unverified, "{report:?}");
        assert_eq!(handshake.code.as_deref(), Some("TIMEOUT"), "{report:?}");
        assert!(
            handshake
                .evidence
                .iter()
                .any(|line| line == "reclaim=unverified"),
            "{report:?}"
        );
        assert!(
            !handshake
                .evidence
                .iter()
                .any(|line| line == "reclaim=clean"),
            "{report:?}"
        );
        assert!(report.reclaim.is_none(), "{report:?}");
    }

    #[tokio::test]
    async fn removed_manifest_entry_is_not_a_pass() {
        let report = run(request("vela", ConformanceTier::Tier1)).await;
        assert_eq!(report.status, RealStatus::Fail);
        assert_eq!(report.checks[0].code.as_deref(), Some("INVALID_INPUT"));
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

    #[cfg(all(feature = "real-binaries", feature = "dsh", unix))]
    #[tokio::test]
    async fn auth_refusal_evidence_reports_host_auth_unavailable() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().expect("temporary conformance fixture");
        let home = root.path().join("home");
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).expect("fixture bin");
        let executable = bin.join("dsh");
        fs::write(
            &executable,
            "#!/bin/sh\nprintf '401 Unauthorized\\n' >&2\nexit 1\n",
        )
        .expect("auth launcher");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).expect("launcher mode");
        let env = ProbeEnv::new(
            PathBuf::from("/bin/sh"),
            home,
            current_uid(),
            Duration::from_secs(5),
            HashMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]),
        );

        let report = run_with_env(
            request("dsh", ConformanceTier::Tier1),
            env,
            root.path().to_path_buf(),
        )
        .await;
        assert_eq!(report.status, RealStatus::VendorAuthLocked, "{report:?}");
        let probe = report
            .checks
            .iter()
            .find(|check| check.name == "probe")
            .expect("probe check");
        assert_eq!(probe.status, RealStatus::VendorAuthLocked);
        assert!(
            probe
                .evidence
                .iter()
                .any(|item| item == "host_auth=unavailable"),
            "{probe:?}"
        );
    }

    #[test]
    fn vendor_auth_classification_combines_driver_contract_and_auth_evidence() {
        assert_eq!(
            classify_probe_refusal(Refusal::HostAuthUnavailable, false),
            RealStatus::VendorAuthLocked
        );
        assert_eq!(
            classify_probe_refusal(Refusal::ProbeFailed, false),
            RealStatus::Unverified
        );
        assert_eq!(
            classify_probe_refusal(Refusal::ProbeFailed, true),
            RealStatus::VendorAuthLocked
        );
        assert_eq!(
            classify_probe_refusal(Refusal::CapabilityUnproven, false),
            RealStatus::Unverified
        );
        assert_eq!(
            classify_probe_refusal(Refusal::CapabilityUnproven, true),
            RealStatus::VendorAuthLocked
        );
        assert_eq!(
            classify_probe_refusal(Refusal::ProtocolError, true),
            RealStatus::Fail
        );
        assert_eq!(
            classify_probe_refusal(Refusal::ConsentMissing, false),
            RealStatus::Unsupported
        );
        assert!(!explicit_no_credential_auth_refusal(
            "ACP process exited unsuccessfully"
        ));
        assert!(explicit_no_credential_auth_refusal(
            "vendor auth required: no credential accepted"
        ));
        for code in [Refusal::DescendantsAlive, Refusal::ReclaimUnverified] {
            assert_eq!(classify_probe_refusal(code, true), RealStatus::Unverified);
            assert_ne!(
                classify_probe_refusal(code, true),
                RealStatus::VendorAuthLocked
            );
            assert!(classify_probe_refusal(code, true).is_failure());
        }
    }

    #[test]
    fn generic_auth_wording_does_not_claim_vendor_auth_lock() {
        for message in [
            "authentication required",
            "login required",
            "credentials required",
            "credential required",
        ] {
            assert!(!explicit_no_credential_auth_refusal(message), "{message}");
            let auth_refusal = explicit_no_credential_auth_refusal(message);
            assert_eq!(
                classify_probe_refusal(Refusal::ProbeFailed, auth_refusal),
                RealStatus::Unverified,
                "{message}"
            );
            assert_eq!(
                classify_probe_refusal(Refusal::CapabilityUnproven, auth_refusal),
                RealStatus::Unverified,
                "{message}"
            );
        }
        for message in [
            "vendor auth required",
            "vendor auth required: no credential accepted",
            "missing credentials",
            "no credentials",
        ] {
            assert!(explicit_no_credential_auth_refusal(message), "{message}");
            assert_eq!(
                classify_probe_refusal(
                    Refusal::ProbeFailed,
                    explicit_no_credential_auth_refusal(message)
                ),
                RealStatus::VendorAuthLocked,
                "{message}"
            );
        }
    }

    #[test]
    fn vendor_auth_lock_requires_a_clean_reclaim_projection() {
        let dirty = ReclaimProofReport::unverified();
        assert_eq!(
            downgrade_for_unclean_reclaim(RealStatus::VendorAuthLocked, Some(&dirty)),
            RealStatus::Unverified
        );
        let clean = ReclaimProofReport {
            tree_exit: crate::TreeExitReport::Gone,
            cleanup: crate::CleanupReport::Done,
            survivors: 0,
            ..ReclaimProofReport::unverified()
        };
        assert_eq!(
            downgrade_for_unclean_reclaim(RealStatus::VendorAuthLocked, Some(&clean)),
            RealStatus::VendorAuthLocked
        );
    }

    #[cfg(all(unix, feature = "tier2"))]
    async fn run_launcher_fixture(
        command: &str,
        timeout: Duration,
        budget: ReclaimBudget,
    ) -> LauncherOutcome {
        let dir = tempfile::tempdir().expect("launcher fixture dir");
        let args = [OsString::from("-c"), OsString::from(command)];
        let spec = SpawnSpec {
            program: Path::new("/bin/sh"),
            args: &args,
            cwd: dir.path(),
            env: &[],
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        };
        let spawned = Supervisor::new()
            .spawn_isolated(spec)
            .await
            .expect("spawn fixture");
        let (tree, stdio) = spawned.into_parts();
        drop(stdio);
        observe_and_reclaim_tree(tree, timeout, budget).await
    }

    #[cfg(all(unix, feature = "tier2"))]
    fn launcher_budget() -> ReclaimBudget {
        ReclaimBudget {
            term_grace: Duration::from_millis(100),
            kill_grace: Duration::from_millis(100),
            poll: Duration::from_millis(2),
        }
    }

    #[cfg(all(unix, feature = "tier2"))]
    #[tokio::test]
    async fn launcher_reclaims_after_leader_exit_without_prior_reap() {
        let outcome =
            run_launcher_fixture("exit 0", Duration::from_secs(2), launcher_budget()).await;
        assert!(!outcome.timed_out);
        assert!(!outcome.wait_failed);
        assert!(outcome.exit_success);
        assert_eq!(
            outcome.proof.leader_exit,
            agents_hub_dev::supervise::LeaderExit::Exited
        );
        assert_eq!(outcome.proof.reason, ReclaimReason::Shutdown);
        assert_eq!(outcome.proof.abort, AbortObservation::NotRequested);
        assert!(matches!(
            outcome.proof.cleanup,
            agents_hub_dev::supervise::Cleanup::Done { .. }
        ));
        assert!(matches!(
            outcome.proof.tree_exit,
            agents_hub_dev::supervise::TreeExit::Gone
                | agents_hub_dev::supervise::TreeExit::ZombiesOnly
        ));
    }

    #[cfg(all(unix, feature = "tier2"))]
    #[tokio::test]
    async fn launcher_timeout_reclaims_with_deadline_reason_without_unissued_abort() {
        let outcome = run_launcher_fixture(
            "exec /bin/sleep 30",
            Duration::from_millis(80),
            launcher_budget(),
        )
        .await;
        assert!(outcome.timed_out);
        assert!(!outcome.wait_failed);
        assert!(!outcome.exit_success);
        assert_eq!(outcome.proof.reason, ReclaimReason::Timeout);
        assert_eq!(outcome.proof.abort, AbortObservation::NotRequested);
        assert_eq!(
            outcome.proof.leader_exit,
            agents_hub_dev::supervise::LeaderExit::Exited
        );
        assert!(matches!(
            outcome.proof.cleanup,
            agents_hub_dev::supervise::Cleanup::Done { .. }
        ));
        assert_eq!(
            outcome.proof.tree_exit,
            agents_hub_dev::supervise::TreeExit::Gone
        );
    }

    #[cfg(feature = "tier2")]
    fn clean_proof_report() -> ReclaimProofReport {
        ReclaimProofReport {
            tree_exit: crate::TreeExitReport::Gone,
            cleanup: crate::CleanupReport::Done,
            survivors: 0,
            ..ReclaimProofReport::unverified()
        }
    }

    #[cfg(feature = "tier2")]
    #[test]
    fn tier2_cancel_threshold_enforced_with_reclaim_preserved() {
        for (cancel_us, expected) in [
            (CANCEL_LIMIT_US, RealStatus::Pass),
            (CANCEL_LIMIT_US + 1, RealStatus::Fail),
            (0, RealStatus::Pass),
        ] {
            let mut checks = Vec::new();
            let mut reclaim = None;
            let status = apply_cancel_result(
                &mut checks,
                &mut reclaim,
                CancelSuccess {
                    proof: clean_proof_report(),
                    cancel_us,
                    requests: 2,
                    stop: "cancelled",
                },
            );
            assert_eq!(status, expected, "cancel_us={cancel_us}");
            let cancel = checks.iter().find(|check| check.name == "cancel").unwrap();
            assert_eq!(cancel.status, expected, "cancel_us={cancel_us}");
            assert!(reclaim.is_some(), "cancel_us={cancel_us}");
            if expected == RealStatus::Fail {
                assert_eq!(cancel.code.as_deref(), Some("CANCEL_LATENCY"));
                assert!(
                    checks.iter().any(|check| {
                        check.name == "reclaim" && check.status == RealStatus::Pass
                    })
                );
            }
        }
    }

    #[cfg(feature = "tier2")]
    #[test]
    fn cancel_close_failure_does_not_retain_positive_turn_proof() {
        let mut checks = Vec::new();
        let mut reclaim = Some(clean_proof_report());
        record_failure(
            &mut checks,
            &mut reclaim,
            PhaseFailure::new(RealStatus::Unverified, "TIMEOUT", "reclaim", None),
        );
        assert!(reclaim.is_none());
        let check = checks.iter().find(|check| check.name == "reclaim").unwrap();
        assert_eq!(check.status, RealStatus::Unverified);
        assert_eq!(check.code.as_deref(), Some("TIMEOUT"));
    }

    #[cfg(feature = "tier2")]
    fn private_tier2_dirs() -> (tempfile::TempDir, PrivateDirs) {
        let root = tempfile::Builder::new()
            .prefix("agents-hub-tier2-")
            .tempdir()
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let env_paths = make_private_tree(root.path());
        let dirs = validate_private_root_paths(root.path(), &env_paths).unwrap();
        (root, dirs)
    }

    #[cfg(feature = "tier2")]
    fn make_private_tree(root: &Path) -> Vec<(&'static str, PathBuf)> {
        let mut paths = Vec::new();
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
            fs::create_dir_all(&path).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            paths.push((key, path));
        }
        paths
    }

    #[cfg(feature = "tier2")]
    #[test]
    fn private_root_rejects_external_and_existing_config_without_write() {
        let (root, dirs) = private_tier2_dirs();
        let sentinel = dirs.codex_home.join("config.toml");
        fs::write(&sentinel, "sentinel-config").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sentinel, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let before_mode = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                fs::metadata(&sentinel).unwrap().mode() & 0o777
            }
            #[cfg(not(unix))]
            {
                0o600
            }
        };
        let mut state = PrivateConfigState::default();
        let error =
            configure_loopback("codex", "http://127.0.0.1:9/v1", &dirs, &mut state).unwrap_err();
        assert_eq!(error, Refusal::InvalidInput);
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "sentinel-config");
        assert!(state.created.is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(&sentinel).unwrap().mode() & 0o777, before_mode);
        }
        let opencode_dir = dirs.xdg_config_home.join("opencode");
        fs::create_dir_all(&opencode_dir).unwrap();
        let opencode_sentinel = opencode_dir.join("opencode.json");
        fs::write(&opencode_sentinel, "opencode-sentinel").unwrap();
        let error =
            configure_loopback("opencode", "http://127.0.0.1:9/v1", &dirs, &mut state).unwrap_err();
        assert_eq!(error, Refusal::InvalidInput);
        assert_eq!(
            fs::read_to_string(&opencode_sentinel).unwrap(),
            "opencode-sentinel"
        );
        assert!(state.created.is_empty());

        let external = tempfile::tempdir().unwrap();
        let external_paths = make_private_tree(external.path());
        assert!(validate_private_root_paths(external.path(), &external_paths).is_err());
        assert!(validate_private_root_paths(root.path(), &external_paths).is_err());
    }

    #[cfg(all(unix, feature = "tier2"))]
    #[test]
    fn second_phase_config_rewrite_rejects_replaced_symlink_without_touching_external_target() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let (_root, dirs) = private_tier2_dirs();
        let mut state = PrivateConfigState::default();

        for (entry, config_path) in [
            ("codex", dirs.codex_home.join("config.toml")),
            (
                "opencode",
                dirs.xdg_config_home.join("opencode/opencode.json"),
            ),
            ("omp", dirs.home.join(".omp/agent/models.yml")),
        ] {
            configure_loopback(entry, "http://127.0.0.1:9/v1", &dirs, &mut state).unwrap();
            assert!(
                !fs::symlink_metadata(&config_path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );

            let external = tempfile::tempdir().unwrap();
            let external_target = external.path().join("external-config");
            fs::write(&external_target, "external-sentinel").unwrap();
            fs::set_permissions(&external_target, fs::Permissions::from_mode(0o644)).unwrap();
            let before_mode = fs::metadata(&external_target).unwrap().mode() & 0o777;

            fs::remove_file(&config_path).unwrap();
            std::os::unix::fs::symlink(&external_target, &config_path).unwrap();
            let error =
                configure_loopback(entry, "http://127.0.0.1:10/v1", &dirs, &mut state).unwrap_err();
            assert_eq!(error, Refusal::InvalidInput, "{entry}");
            assert_eq!(
                fs::read_to_string(&external_target).unwrap(),
                "external-sentinel",
                "{entry}"
            );
            assert_eq!(
                fs::metadata(&external_target).unwrap().mode() & 0o777,
                before_mode,
                "{entry}"
            );
            assert!(
                fs::symlink_metadata(&config_path)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "{entry}"
            );
        }
    }

    #[cfg(feature = "tier2")]
    #[test]
    fn omp_loopback_config_writes_private_models_and_default_model() {
        let (_root, dirs) = private_tier2_dirs();
        let mut state = PrivateConfigState::default();
        let models_path = dirs.home.join(".omp/agent/models.yml");
        let config_path = dirs.home.join(".omp/agent/config.yml");
        configure_loopback("omp", "http://127.0.0.1:9/v1", &dirs, &mut state).unwrap();
        assert_eq!(state.created.len(), 2);
        let models = fs::read_to_string(&models_path).unwrap();
        assert!(
            models.contains("baseUrl: \"http://127.0.0.1:9/v1\""),
            "{models}"
        );
        assert!(models.contains("api: \"openai-completions\""), "{models}");
        assert!(models.contains("auth: none"), "{models}");
        assert!(models.contains("id: \"loopback-model\""), "{models}");
        assert!(models.contains("serverSideFallback: false"), "{models}");
        assert!(!models.to_ascii_lowercase().contains("api_key"), "{models}");
        let config = fs::read_to_string(&config_path).unwrap();
        assert!(
            config.contains("default: \"loopback/loopback-model\""),
            "{config}"
        );
        assert!(config.contains("modelFallback: false"), "{config}");
        assert!(config.contains("offline: true"), "{config}");
        assert!(!config.to_ascii_lowercase().contains("api_key"), "{config}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            for path in [&models_path, &config_path] {
                assert_eq!(fs::metadata(path).unwrap().mode() & 0o777, 0o600);
            }
            for dir in [dirs.home.join(".omp"), dirs.home.join(".omp/agent")] {
                assert_eq!(fs::metadata(dir).unwrap().mode() & 0o777, 0o700);
            }
        }
        configure_loopback("omp", "http://127.0.0.1:10/v1", &dirs, &mut state).unwrap();
        let rewritten = fs::read_to_string(&models_path).unwrap();
        assert!(rewritten.contains("baseUrl: \"http://127.0.0.1:10/v1\""));
        assert!(
            fs::read_to_string(&config_path)
                .unwrap()
                .contains("baseUrl: \"http://127.0.0.1:10/v1\"")
        );
        assert_eq!(state.created.len(), 2);
    }

    #[cfg(feature = "tier2")]
    async fn send_loopback_request(
        port: u16,
        method: &'static str,
        path: &'static str,
        body: &'static str,
    ) {
        tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(request.as_bytes()).expect("write request");
            let mut response = [0_u8; 1024];
            let _ = stream.read(&mut response);
        })
        .await
        .expect("loopback request task");
    }

    #[cfg(feature = "tier2")]
    #[tokio::test]
    async fn cancel_wait_tracks_generation_request_not_startup_probes() {
        let server = LoopbackServer::bind().await.expect("loopback server");
        let port = server.port();
        send_loopback_request(port, "GET", "/v1/models", "").await;
        assert!(
            !wait_for_generation_request(
                &server,
                "/v1/chat/completions",
                Duration::from_millis(200)
            )
            .await,
            "startup probe satisfied the generation wait"
        );
        let sender = tokio::spawn(async move {
            send_loopback_request(port, "POST", "/v1/chat/completions", "{}").await;
        });
        assert!(
            wait_for_generation_request(&server, "/v1/chat/completions", Duration::from_secs(2))
                .await
        );
        sender.await.expect("chat sender");
        server.shutdown().await;
    }
}
