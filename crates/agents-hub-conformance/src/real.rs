//! Real-binary discovery, handshake, cancellation and reclaim checks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv, ShellAnswer};
use agents_hub_core::supervise::Supervisor;
use agents_hub_core::{DenyAll, Refusal, SessionOptions, Transport};
use tempfile::TempDir;

use crate::driver::ActiveDriver;
use crate::{
    ConformanceTier, RealCheckResult, RealConformanceReport, RealConformanceRequest, RealStatus,
    ReclaimProofReport,
};

const TIER2_UNAVAILABLE: &str = "loopback API unavailable in this build";

pub(super) async fn run(request: RealConformanceRequest) -> RealConformanceReport {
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
        push(
            &mut checks,
            "real_turn",
            RealStatus::Unsupported,
            Some("UNSUPPORTED"),
            vec![TIER2_UNAVAILABLE.to_owned()],
        );
        status = RealStatus::Unsupported;
    } else {
        let outcome = tokio::time::timeout(
            request.timeout,
            run_tier1(&entry, &mut checks, &mut reclaim),
        )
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

async fn run_tier1(
    entry: &str,
    checks: &mut Vec<RealCheckResult>,
    reclaim: &mut Option<ReclaimProofReport>,
) -> Result<RealStatus, Refusal> {
    let manifest = Discovery::builtin_manifest().map_err(|_| Refusal::InvalidInput)?;
    let selected = manifest
        .normalize(entry)
        .ok_or(Refusal::InvalidInput)?;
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
        Transport::Rpc { .. } => return Err(Refusal::Unsupported),
    };

    let _ = driver;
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
            let classified = classify_probe_refusal(error.code, false);
            push(
                checks,
                "probe",
                classified,
                Some(error.code.as_str()),
                vec![format!("failure={}", error.code.as_str())],
            );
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
            cwd: temp.path().to_path_buf(),
        },
    )
    .await
    {
        Ok(session) => session,
        Err(error) => {
            push(
                checks,
                "handshake",
                RealStatus::Fail,
                Some(error.code.as_str()),
                vec![format!("failure={}", error.code.as_str())],
            );
            return Ok(RealStatus::Fail);
        }
    };
    push(
        checks,
        "handshake",
        RealStatus::Pass,
        None,
        vec!["session=opened".to_owned()],
    );

    let cancel = tokio::time::timeout(Duration::from_secs(5), session.cancel()).await;
    let proof = tokio::time::timeout(Duration::from_secs(15), session.close()).await;
    *reclaim = match proof {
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
    let status = match cancel {
        Ok(Ok(())) => {
            push(
                checks,
                "cancel_close",
                RealStatus::Pass,
                None,
                vec!["cancel=settled".to_owned(), "close=settled".to_owned()],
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
                vec!["cancel=timeout".to_owned()],
            );
            RealStatus::Unverified
        }
    };
    Ok(status)
}

fn classify_probe_refusal(code: Refusal, clean_reclaim: bool) -> RealStatus {
    match code {
        Refusal::ProbeFailed | Refusal::CapabilityUnproven if clean_reclaim => RealStatus::VendorAuthLocked,
        Refusal::ProbeFailed | Refusal::CapabilityUnproven => RealStatus::Unverified,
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
    if output
        .split(|character: char| !character.is_ascii_digit())
        .any(|part| part.len() >= 4 && part.parse::<u64>().is_ok())
    {
        return "[process-identity]".to_owned();
    }
    output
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

    #[tokio::test]
    async fn local_acp_process_probe_and_reclaim_pass() {
        let Ok(binary) = std::env::var("CARGO_BIN_EXE_acp-peer-fixture") else {
            return;
        };
        let root = TempDir::new().expect("temporary root");
        let home = root.path().join("home");
        std::fs::create_dir_all(home.join("bin")).expect("private bin");
        let target = home.join("bin/hermes");
        std::fs::copy(binary, &target).expect("copy ACP fixture");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))
                .expect("trusted mode");
        }
        let env = ProbeEnv {
            shell: PathBuf::from("/bin/zsh"),
            home,
            uid: current_uid(),
            deadline: Duration::from_secs(5),
            env: HashMap::new(),
        };
        let manifest = Discovery::builtin_manifest().expect("builtin manifest");
        let registry = agents_hub_core::RuntimeRegistry::new();
        let discovery = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
        let runtime = discovery.candidates.iter().find_map(|(command, verdict)| {
            (command == "hermes").then_some(verdict).and_then(|verdict| match verdict {
                Discovered::Verified(handle) => Some(handle.clone()),
                _ => None,
            })
        });
        let Some(_runtime) = runtime else {
            // A host install must not make this local fixture assertion ambiguous.
            return;
        };
        let report = run(request("hermes", ConformanceTier::Tier1)).await;
        assert_eq!(report.status, RealStatus::Pass, "{report:?}");
        assert!(report.reclaim.is_some());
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
    fn vendor_auth_classification_requires_refusal_and_clean_reclaim() {
        assert_eq!(classify_probe_refusal(Refusal::ProbeFailed, false), RealStatus::Unverified);
        assert_eq!(classify_probe_refusal(Refusal::ProbeFailed, true), RealStatus::VendorAuthLocked);
        assert_eq!(classify_probe_refusal(Refusal::ProtocolError, true), RealStatus::Fail);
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

