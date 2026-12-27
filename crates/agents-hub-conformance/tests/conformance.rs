use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

use agents_hub::DriverId;
use agents_hub::ReclaimClass;
use agents_hub_conformance::{
    CheckName, CheckStatus, CleanupReport, ConformanceConfig, ConformanceReport, ContractName,
    ContractResult, FixtureKind, TreeExitReport, run,
};
#[cfg(feature = "real-binaries")]
use agents_hub_conformance::{
    ConformanceTier, RealConformanceReport, RealConformanceRequest, RealStatus,
};

static CONFORMANCE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn use_built_binary() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: every test that calls `run` uses the same built binary path, and the
        // write happens before any test calls `run`.
        unsafe {
            std::env::set_var(
                "AGENTS_HUB_CONFORMANCE_BIN",
                env!("CARGO_BIN_EXE_agents-hub-conformance"),
            );
        }
    });
}

fn config(fixture: FixtureKind, driver: DriverId, stream_frames: u32) -> ConformanceConfig {
    ConformanceConfig {
        fixture,
        driver,
        stream_frames,
        deadline: Duration::from_millis(250),
    }
}

fn contract(report: &ConformanceReport, name: ContractName) -> &ContractResult {
    report
        .contracts
        .iter()
        .find(|contract| contract.name == name)
        .unwrap_or_else(|| panic!("missing contract {name:?}"))
}

fn has_line(contract: &ContractResult, expected: &str) -> bool {
    contract.evidence.iter().any(|line| line == expected)
}

fn assert_contracts(report: &ConformanceReport, fixture: FixtureKind) {
    let names: Vec<ContractName> = report
        .contracts
        .iter()
        .map(|contract| contract.name)
        .collect();
    assert_eq!(names, ContractName::ALL);
    for contract in &report.contracts {
        assert!(!contract.evidence.is_empty(), "{fixture:?} {contract:?}");
        let expected_skip = matches!(
            (contract.name, fixture),
            (
                ContractName::RichUsage,
                FixtureKind::Dsh | FixtureKind::OmpStructuredShot
            ) | (
                ContractName::StructuredToolCallUpdate,
                FixtureKind::OmpRpc | FixtureKind::OmpStructuredShot
            )
        );
        match &contract.status {
            CheckStatus::Skip { reason } if expected_skip => {
                assert!(!reason.is_empty(), "{fixture:?} {contract:?}");
            }
            CheckStatus::Pass if !expected_skip => {}
            other => panic!(
                "{fixture:?} {:?} unexpected status {other:?}",
                contract.name
            ),
        }
    }

    let hitl = contract(report, ContractName::InteractiveHitl);
    if matches!(
        fixture,
        FixtureKind::Acp | FixtureKind::Claude | FixtureKind::Codex
    ) {
        assert!(has_line(hitl, "supported=true"), "{fixture:?} {hitl:?}");
        for case in [
            "case=allow:",
            "case=deny:",
            "case=cancel:",
            "case=handler-error:",
            "case=missing-handler:",
        ] {
            assert!(
                hitl.evidence.iter().any(|line| line.starts_with(case)),
                "{fixture:?} {hitl:?}"
            );
        }
    } else {
        assert!(has_line(hitl, "supported=false"), "{fixture:?} {hitl:?}");
        assert!(
            hitl.evidence
                .iter()
                .any(|line| line == "refusal=UNSUPPORTED" || line == "refusal=INVALID_INPUT"),
            "{fixture:?} {hitl:?}"
        );
    }

    let multimodal = contract(report, ContractName::Multimodal);
    if matches!(
        fixture,
        FixtureKind::Acp | FixtureKind::Claude | FixtureKind::Codex | FixtureKind::Dsh
    ) {
        assert!(
            has_line(multimodal, "supported=true"),
            "{fixture:?} {multimodal:?}"
        );
        assert!(has_line(multimodal, "blocks=text,image_base64,image_path"));
    } else {
        assert!(
            has_line(multimodal, "supported=false"),
            "{fixture:?} {multimodal:?}"
        );
        assert!(has_line(multimodal, "prompt_dispatched=false"));
    }

    let sandbox = contract(report, ContractName::SandboxPolicy);
    if fixture == FixtureKind::Codex {
        assert!(has_line(sandbox, "supported=true"), "{sandbox:?}");
        for case in [
            "case=read_only:thread=read-only:turn=readOnly",
            "case=workspace_write:thread=workspace-write:turn=workspaceWrite",
            "case=full_access:thread=danger-full-access:turn=dangerFullAccess",
        ] {
            assert!(has_line(sandbox, case), "{sandbox:?}");
        }
    } else {
        assert!(
            has_line(sandbox, "supported=false"),
            "{fixture:?} {sandbox:?}"
        );
        assert!(has_line(sandbox, "refusal=UNSUPPORTED"));
    }

    let resume = contract(report, ContractName::ResumeToken);
    if matches!(
        fixture,
        FixtureKind::Acp
            | FixtureKind::Claude
            | FixtureKind::Codex
            | FixtureKind::Dsh
            | FixtureKind::PiRpc
    ) {
        assert!(
            has_line(resume, "closed_loop=true"),
            "{fixture:?} {resume:?}"
        );
        assert!(has_line(resume, "token_roundtrip=true"));
    } else {
        assert!(
            has_line(resume, "supported=false"),
            "{fixture:?} {resume:?}"
        );
    }

    let steer = contract(report, ContractName::Steer);
    if matches!(
        fixture,
        FixtureKind::Codex | FixtureKind::Dsh | FixtureKind::PiRpc
    ) {
        assert!(has_line(steer, "steered=true"), "{fixture:?} {steer:?}");
    } else {
        assert!(has_line(steer, "supported=false"), "{fixture:?} {steer:?}");
        assert!(has_line(steer, "refusal=UNSUPPORTED"));
    }

    let set_model = contract(report, ContractName::SetModel);
    if matches!(
        fixture,
        FixtureKind::Acp | FixtureKind::Codex | FixtureKind::PiRpc
    ) {
        assert!(
            has_line(set_model, "supported=true"),
            "{fixture:?} {set_model:?}"
        );
    } else {
        assert!(
            has_line(set_model, "supported=false"),
            "{fixture:?} {set_model:?}"
        );
        assert!(has_line(set_model, "refusal=UNSUPPORTED"));
    }

    let structured = contract(report, ContractName::StructuredShot);
    if matches!(
        fixture,
        FixtureKind::Claude | FixtureKind::Codex | FixtureKind::OmpStructuredShot
    ) {
        assert!(
            has_line(structured, "structured_output=true"),
            "{fixture:?} {structured:?}"
        );
    } else {
        assert!(
            has_line(structured, "supported=false"),
            "{fixture:?} {structured:?}"
        );
        assert!(has_line(structured, "prompt_dispatched=false"));
    }

    let usage = contract(report, ContractName::RichUsage);
    if matches!(
        fixture,
        FixtureKind::Acp
            | FixtureKind::Claude
            | FixtureKind::Codex
            | FixtureKind::OmpRpc
            | FixtureKind::PiRpc
    ) {
        assert!(
            usage.evidence.iter().any(|line| line.starts_with("usage=")),
            "{fixture:?} {usage:?}"
        );
    } else {
        assert!(has_line(usage, "usage=none"), "{fixture:?} {usage:?}");
    }

    let tool_update = contract(report, ContractName::StructuredToolCallUpdate);
    if matches!(
        fixture,
        FixtureKind::OmpRpc | FixtureKind::OmpStructuredShot
    ) {
        assert!(
            tool_update
                .evidence
                .iter()
                .any(|line| line.contains("driver does not emit tool call updates"))
                || matches!(tool_update.status, CheckStatus::Skip { .. }),
            "{fixture:?} {tool_update:?}"
        );
    } else {
        assert!(
            has_line(tool_update, "structured=true"),
            "{fixture:?} {tool_update:?}"
        );
    }

    let catalog = contract(report, ContractName::ModelCatalog);
    let catalog_source = match fixture {
        FixtureKind::Codex => Some("source=codex_model_list"),
        FixtureKind::Dsh => Some("source=dsh_dump_config"),
        FixtureKind::OmpRpc => Some("source=omp_rpc_available_models"),
        FixtureKind::PiRpc => Some("source=pi_rpc_available_models"),
        _ => None,
    };
    match catalog_source {
        Some(source) => {
            assert!(
                has_line(catalog, "supported=true"),
                "{fixture:?} {catalog:?}"
            );
            assert!(has_line(catalog, source), "{fixture:?} {catalog:?}");
        }
        None => {
            assert!(
                has_line(catalog, "supported=false"),
                "{fixture:?} {catalog:?}"
            );
            assert!(has_line(catalog, "refusal=UNSUPPORTED"));
        }
    }

    let refusal = contract(report, ContractName::RefusalPromptDispatched);
    let expected_code = if matches!(
        fixture,
        FixtureKind::Acp | FixtureKind::Claude | FixtureKind::Codex | FixtureKind::OmpRpc
    ) {
        "post_prompt_code=RATE_LIMITED"
    } else {
        "post_prompt_code=PROTOCOL_ERROR"
    };
    assert!(has_line(refusal, expected_code), "{fixture:?} {refusal:?}");
    assert!(has_line(refusal, "post_prompt_dispatched=true"));
    assert!(has_line(refusal, "pre_prompt_code=UNSUPPORTED"));
    assert!(has_line(refusal, "pre_prompt_dispatched=false"));
    assert!(has_line(refusal, "pre_prompt_writes=0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_fixture_suites_pass_all_eight_checks_with_redacted_reports() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    use_built_binary();
    #[allow(unused_mut)]
    let mut cases = vec![
        (FixtureKind::Acp, DriverId::Acp, 5),
        (FixtureKind::Codex, DriverId::Codex, 4),
        (FixtureKind::Dsh, DriverId::Dsh, 5),
        (FixtureKind::OmpRpc, DriverId::OmpRpc, 4),
        (FixtureKind::PiRpc, DriverId::PiRpc, 4),
        (
            FixtureKind::OmpStructuredShot,
            DriverId::OmpStructuredShot,
            4,
        ),
    ];
    #[cfg(feature = "claude")]
    cases.push((FixtureKind::Claude, DriverId::Claude, 4));
    for (fixture, driver, frames) in cases {
        let report = run(config(fixture, driver, frames)).await;
        let names: Vec<CheckName> = report.results.iter().map(|result| result.name).collect();
        assert_eq!(names, CheckName::ALL);
        for result in &report.results {
            assert!(
                matches!(result.status, CheckStatus::Pass),
                "{fixture:?} check failed: {result:?}"
            );
            assert!(!result.evidence.is_empty());
        }
        let result = |name| {
            report
                .results
                .iter()
                .find(|result| result.name == name)
                .expect("named check")
        };
        let timeout_evidence = &result(CheckName::Timeout).evidence;
        assert!(
            timeout_evidence
                .iter()
                .any(|line| line == "timeout_code=TIMEOUT"),
            "{fixture:?} timeout evidence: {timeout_evidence:?}"
        );
        assert!(
            timeout_evidence
                .iter()
                .any(|line| line == "prompt_writes=1")
        );
        assert!(
            timeout_evidence
                .iter()
                .any(|line| line == "outer_watchdog=not_expired")
        );
        let force_kill_evidence = &result(CheckName::ForceKillZeroOrphan).evidence;
        assert!(
            force_kill_evidence
                .iter()
                .any(|line| line == "escalated_to_kill_cycles=100")
        );
        assert!(
            force_kill_evidence
                .iter()
                .any(|line| line == "live_orphans=0")
        );
        let seal_evidence = &result(CheckName::ZeroToolSeal).evidence;
        if fixture == FixtureKind::OmpRpc {
            assert!(seal_evidence.iter().any(|line| line == "fixture=omp-rpc"));
            assert!(seal_evidence.iter().any(|line| line == "driver=omp_rpc"));
            assert!(
                seal_evidence
                    .iter()
                    .any(|line| line == "prelude_refusals=18")
            );
            let seal_cases: Vec<&String> = seal_evidence
                .iter()
                .filter(|line| line.starts_with("case="))
                .collect();
            assert_eq!(seal_cases.len(), 18);
            assert!(
                seal_cases
                    .iter()
                    .all(|line| line.ends_with("prompt_writes=0"))
            );
            assert!(
                seal_evidence
                    .iter()
                    .any(|line| line.contains("matching_prompt_writes=1"))
            );
        } else {
            assert!(
                seal_evidence
                    .iter()
                    .any(|line| line == "selected_zero_tool_seal=false"),
                "{fixture:?}: {seal_evidence:?}"
            );
            assert!(
                seal_evidence
                    .iter()
                    .any(|line| line == "unsupported_driver_zero_tool_seal=UNSUPPORTED")
            );
            assert!(
                seal_evidence
                    .iter()
                    .any(|line| line == "unsupported_driver_prompt_writes=0")
            );
            assert!(
                !seal_evidence.iter().any(|line| line == "fixture=omp-rpc"),
                "selected driver substituted another fixture: {seal_evidence:?}"
            );
        }
        let mcp_evidence = &result(CheckName::McpInjection).evidence;
        let mcp_supported = matches!(
            fixture,
            FixtureKind::Acp | FixtureKind::Claude | FixtureKind::Codex
        );
        assert!(
            mcp_evidence
                .iter()
                .any(|line| line == &format!("selected_driver_mcp_injection={mcp_supported}")),
            "{fixture:?}: {mcp_evidence:?}"
        );
        if mcp_supported {
            assert!(
                mcp_evidence
                    .iter()
                    .any(|line| line == "case=mcp-admitted:admitted=true:prompt_writes=1"),
                "{fixture:?}: {mcp_evidence:?}"
            );
            assert!(
                mcp_evidence
                    .iter()
                    .any(|line| line == "matching_prompt_writes=1")
            );
        } else {
            assert!(
                mcp_evidence
                    .iter()
                    .any(|line| line == "case=mcp-refused:refusal=UNSUPPORTED:prompt_writes=0"),
                "{fixture:?}: {mcp_evidence:?}"
            );
            assert!(
                mcp_evidence
                    .iter()
                    .any(|line| line == "matching_prompt_writes=0")
            );
        }
        assert!(
            !mcp_evidence.iter().any(|line| line == "fixture=dsh") || fixture == FixtureKind::Dsh,
            "selected driver substituted another fixture: {mcp_evidence:?}"
        );
        assert_contracts(&report, fixture);
        assert!(matches!(
            report.reclaim.tree_exit,
            TreeExitReport::Gone | TreeExitReport::ZombiesOnly
        ));
        assert_eq!(report.reclaim.cleanup, CleanupReport::Done);
        assert_eq!(report.reclaim.survivors, 0);
        let expected_class = if matches!(fixture, FixtureKind::Dsh | FixtureKind::OmpStructuredShot)
        {
            ReclaimClass::Cancelled
        } else {
            ReclaimClass::Reclaimed
        };
        assert_eq!(report.reclaim.class, expected_class);
        assert_ne!(report.reclaim.cleanup, CleanupReport::NotNeeded);

        let value = serde_json::to_value(&report).expect("serialize report");
        let results = value["results"].as_array().expect("results array");
        assert_eq!(results.len(), 8);
        for result in results {
            assert!(result["status"].is_string(), "flattened status: {result}");
            assert!(result["evidence"].is_array());
        }
        let contracts = value["contracts"].as_array().expect("contracts array");
        assert_eq!(contracts.len(), ContractName::ALL.len());
        for contract in contracts {
            assert!(
                contract["status"].is_string(),
                "flattened status: {contract}"
            );
            assert!(contract["evidence"].is_array());
        }
        let reclaim = value["reclaim"].as_object().expect("reclaim object");
        let mut keys: Vec<&str> = reclaim.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "abort",
                "class",
                "cleanup",
                "escalated_to_kill",
                "leader_exit",
                "reason",
                "survivors",
                "tree_exit",
            ]
        );
        let text = serde_json::to_string(&report).expect("serialize report text");
        for forbidden in ["/Users/", "/var/folders/", "/private/", "/tmp/"] {
            assert!(
                !text.contains(forbidden),
                "report leaked host path fragment {forbidden}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omp_fixture_suite_keeps_process_tmpdir_unchanged_during_run() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    use_built_binary();
    let baseline = std::env::var_os("TMPDIR");
    let stop = Arc::new(AtomicBool::new(false));
    let sampler_stop = Arc::clone(&stop);
    let sampler = tokio::spawn(async move {
        let mut samples = 0usize;
        let mut changed = 0usize;
        while !sampler_stop.load(Ordering::Acquire) {
            samples += 1;
            if std::env::var_os("TMPDIR") != baseline {
                changed += 1;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        (samples, changed)
    });
    let mut cfg = config(FixtureKind::OmpRpc, DriverId::OmpRpc, 4);
    cfg.deadline = Duration::from_millis(500);
    let report = run(cfg).await;
    stop.store(true, Ordering::Release);
    let (samples, changed) = sampler.await.expect("tmpdir sampler");
    assert!(
        report
            .results
            .iter()
            .all(|result| matches!(result.status, CheckStatus::Pass)),
        "{report:?}"
    );
    assert!(samples > 0, "sampler did not observe the run");
    assert_eq!(
        changed, 0,
        "TMPDIR changed while an in-process OMP fixture suite ran"
    );
}

#[tokio::test]
async fn disabled_feature_skips_and_invalid_mismatch_fails() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    use_built_binary();
    let claude_results = run(config(FixtureKind::Claude, DriverId::Claude, 4)).await;
    assert_eq!(claude_results.results.len(), 8);
    #[cfg(not(feature = "claude"))]
    {
        for result in &claude_results.results {
            match &result.status {
                CheckStatus::Skip { reason } => {
                    assert_eq!(reason, "driver feature disabled: claude", "{reason}");
                }
                other => panic!("expected skip, got {other:?}"),
            }
        }
        assert_eq!(claude_results.reclaim.class, ReclaimClass::Unverified);
    }
    #[cfg(feature = "claude")]
    {
        for result in &claude_results.results {
            assert_eq!(result.status, CheckStatus::Pass, "{result:?}");
        }
        let timeout = claude_results
            .results
            .iter()
            .find(|result| result.name == CheckName::Timeout)
            .expect("timeout check");
        assert!(
            timeout
                .evidence
                .iter()
                .any(|line| line == "timeout_code=TIMEOUT")
        );
        assert!(
            timeout
                .evidence
                .iter()
                .any(|line| line == "prompt_writes=1")
        );
        assert!(
            timeout
                .evidence
                .iter()
                .any(|line| line == "outer_watchdog=not_expired")
        );
    }

    #[cfg(not(feature = "pi-rpc"))]
    for result in &run(config(FixtureKind::PiRpc, DriverId::PiRpc, 4))
        .await
        .results
    {
        match &result.status {
            CheckStatus::Skip { reason } => {
                assert_eq!(reason, "driver feature disabled: pi-rpc", "{reason}");
            }
            other => panic!("expected skip, got {other:?}"),
        }
    }

    #[cfg(not(feature = "omp-structured-shot"))]
    for result in &run(config(
        FixtureKind::OmpStructuredShot,
        DriverId::OmpStructuredShot,
        4,
    ))
    .await
    .results
    {
        match &result.status {
            CheckStatus::Skip { reason } => {
                assert_eq!(
                    reason, "driver feature disabled: omp-structured-shot",
                    "{reason}"
                );
            }
            other => panic!("expected skip, got {other:?}"),
        }
    }

    for (fixture, driver) in [
        (FixtureKind::Acp, DriverId::Codex),
        (FixtureKind::Claude, DriverId::Acp),
        (FixtureKind::Dsh, DriverId::Acp),
        (FixtureKind::OmpRpc, DriverId::Dsh),
        (FixtureKind::OmpStructuredShot, DriverId::OmpRpc),
    ] {
        let invalid = run(config(fixture, driver, 4)).await;
        for result in &invalid.results {
            assert_eq!(
                result.status,
                CheckStatus::Fail {
                    code: agents_hub::Refusal::InvalidInput
                }
            );
        }
    }
}

#[cfg(feature = "real-binaries")]
#[tokio::test]
async fn real_reports_classify_skips_failures_and_redact_host_data() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    let skipped = agents_hub_conformance::run_real(RealConformanceRequest {
        entry: "agents-hub-conformance-missing-entry".to_owned(),
        binding: None,
        tier: ConformanceTier::Tier1,
        timeout: Duration::from_secs(5),
    })
    .await;
    assert_eq!(skipped.status, RealStatus::Fail);
    assert!(skipped.status.is_failure());
    assert!(
        skipped
            .checks
            .iter()
            .any(|check| check.status == RealStatus::Fail)
    );

    let tier2 = agents_hub_conformance::run_real(RealConformanceRequest {
        entry: "hermes".to_owned(),
        binding: None,
        tier: ConformanceTier::Tier2,
        timeout: Duration::from_secs(5),
    })
    .await;
    assert_eq!(tier2.status, RealStatus::Unsupported);
    assert!(tier2.status.is_failure());
    assert!(tier2.reclaim.is_none());
    let text = serde_json::to_string(&tier2).expect("serialize Tier-2 report");
    assert!(text.contains("\"tier\":\"tier2\""));
    assert!(text.contains("\"status\":\"unsupported\""));

    let invalid = agents_hub_conformance::run_real(RealConformanceRequest {
        entry: "/Users/private/token=secret".to_owned(),
        binding: None,
        tier: ConformanceTier::Tier1,
        timeout: Duration::from_secs(5),
    })
    .await;
    assert_eq!(invalid.status, RealStatus::Fail);
    let text = serde_json::to_string(&invalid).expect("serialize invalid report");
    assert!(!text.contains("/Users/"));
    assert!(!text.contains("token=secret"));
    let decoded: RealConformanceReport = serde_json::from_str(&text).expect("round trip");
    assert_eq!(decoded.schema_version, 1);

    let missing = agents_hub_conformance::run_real(RealConformanceRequest {
        entry: "agents-hub-conformance-absent".to_owned(),
        binding: None,
        tier: ConformanceTier::Tier1,
        timeout: Duration::from_secs(5),
    })
    .await;
    assert!(missing.status.is_failure());
    assert_ne!(missing.status, RealStatus::Pass);
}

#[cfg(all(feature = "real-binaries", feature = "tier2"))]
#[test]
fn internal_tier2_flag_rejects_external_root_without_writing_config() {
    let external = tempfile::tempdir().expect("external root");
    let config_dir = external.path().join("codex");
    std::fs::create_dir_all(&config_dir).expect("external config dir");
    let sentinel = config_dir.join("config.toml");
    std::fs::write(&sentinel, "external-sentinel").expect("sentinel");
    let binary = env!("CARGO_BIN_EXE_agents-hub-conformance");
    let output = Command::new(binary)
        .args([
            "--real",
            "--entry",
            "codex",
            "--tier",
            "tier2",
            "--internal-tier2-child",
            external.path().to_str().expect("utf8 path"),
            "--timeout-ms",
            "5000",
        ])
        .env("AGENTS_HUB_CONFORMANCE_TIER2_CHILD", "1")
        .output()
        .expect("run internal tier2 binary");
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let report: RealConformanceReport = serde_json::from_str(stdout.trim()).expect("real JSON");
    assert!(report.status.is_failure());
    assert!(
        report
            .checks
            .iter()
            .any(|check| check.code.as_deref() == Some("PRIVATE_ENV_REJECTED")),
        "{report:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&sentinel).expect("sentinel read"),
        "external-sentinel"
    );
}

#[cfg(feature = "real-binaries")]
#[test]
fn real_binary_exits_nonzero_for_enabled_tier2_request() {
    let binary = env!("CARGO_BIN_EXE_agents-hub-conformance");
    let output = Command::new(binary)
        .args(["--real", "--entry", "hermes", "--tier", "tier2"])
        .output()
        .expect("run real Tier-2 binary");
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let report: RealConformanceReport = serde_json::from_str(stdout.trim()).expect("real JSON");
    assert_eq!(report.status, RealStatus::Unsupported);
}

#[cfg(all(unix, feature = "real-binaries"))]
#[tokio::test]
async fn local_acp_process_probe_and_reclaim_pass() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    use std::collections::HashMap;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::path::PathBuf;

    let binary = env!("CARGO_BIN_EXE_agents-hub-conformance");
    let root = tempfile::TempDir::new().expect("temporary root");
    let home = root.path().join("home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("private bin");
    let target = bin.join("hermes");
    symlink(binary, &target).expect("link ACP fixture");
    let uid = std::fs::metadata(&home).expect("home metadata").uid();
    let env = agents_hub::discovery::ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        home,
        uid,
        Duration::from_secs(5),
        HashMap::new(),
    );
    let report = agents_hub_conformance::run_real_with_env(
        RealConformanceRequest {
            entry: "hermes".to_owned(),
            binding: None,
            tier: ConformanceTier::Tier1,
            timeout: Duration::from_secs(30),
        },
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

#[cfg(all(unix, feature = "real-binaries"))]
#[tokio::test]
async fn real_open_timeout_reports_unverified_reclaim_evidence_after_probe_success() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;
    use std::process::Command;

    let root = tempfile::TempDir::new().expect("temporary root");
    let home = root.path().join("home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("private bin");
    let counter = root.path().join("probe-counter");
    let conformance = env!("CARGO_BIN_EXE_agents-hub-conformance");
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
        conformance = c_string(conformance),
    );
    std::fs::write(&source, c_source).expect("write C fixture source");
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
    let uid = std::fs::metadata(&home).expect("home metadata").uid();
    let env = agents_hub::discovery::ProbeEnv::new(
        PathBuf::from("/bin/zsh"),
        home,
        uid,
        Duration::from_secs(5),
        HashMap::new(),
    );
    let report = agents_hub_conformance::run_real_with_env(
        RealConformanceRequest {
            entry: "hermes".to_owned(),
            binding: None,
            tier: ConformanceTier::Tier1,
            timeout: Duration::from_secs(30),
        },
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

#[cfg(feature = "real-binaries")]
#[test]
fn real_unknown_binding_fails_invalid_input_without_launching() {
    let binary = env!("CARGO_BIN_EXE_agents-hub-conformance");
    let output = Command::new(binary)
        .args([
            "--real",
            "--entry",
            "omp",
            "--binding",
            "missing",
            "--tier",
            "tier1",
        ])
        .output()
        .expect("run real binary with unknown binding");
    assert!(!output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let report: RealConformanceReport = serde_json::from_str(stdout.trim()).expect("real JSON");
    assert_eq!(report.status, RealStatus::Fail);
    assert_eq!(report.checks[0].code.as_deref(), Some("INVALID_INPUT"));
}

#[cfg(feature = "real-binaries")]
#[test]
fn real_without_entry_exits_with_usage_error() {
    let binary = env!("CARGO_BIN_EXE_agents-hub-conformance");
    let output = Command::new(binary)
        .args(["--real"])
        .output()
        .expect("run real binary without entry");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8(output.stderr).expect("utf8 stderr");
    assert!(stderr.contains("--entry"), "stderr: {stderr}");
    assert!(!stderr.contains("panicked"), "stderr: {stderr}");
}

#[test]
fn binary_prints_one_json_report_and_exits_nonzero_on_failure() {
    let _guard = CONFORMANCE_TEST_LOCK.blocking_lock();
    let binary = env!("CARGO_BIN_EXE_agents-hub-conformance");

    let failed = Command::new(binary)
        .args(["--fixture", "acp", "--driver", "codex"])
        .output()
        .expect("run failing binary");
    assert!(!failed.status.success());
    let stdout = String::from_utf8(failed.stdout).expect("utf8 stdout");
    assert_eq!(stdout.trim().lines().count(), 1);
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json report");
    let results = value["results"].as_array().expect("results array");
    assert_eq!(results.len(), 8);
    for result in results {
        assert_eq!(result["status"], "fail");
        assert_eq!(result["code"], "INVALID_INPUT");
    }

    let mismatch = Command::new(binary)
        .args(["--fixture", "dsh", "--driver", "omp-rpc"])
        .output()
        .expect("run mismatch binary");
    assert!(!mismatch.status.success());
    let stdout = String::from_utf8(mismatch.stdout).expect("utf8 stdout");
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json report");
    let results = value["results"].as_array().expect("results array");
    assert_eq!(results.len(), 8);
    assert_eq!(results[0]["status"], "fail");
    assert_eq!(results[0]["code"], "INVALID_INPUT");

    let claude = Command::new(binary)
        .args(["--fixture", "claude", "--driver", "claude"])
        .output()
        .expect("run claude binary");
    let stdout = String::from_utf8(claude.stdout).expect("utf8 stdout");
    assert_eq!(stdout.trim().lines().count(), 1);
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json report");
    let results = value["results"].as_array().expect("results array");
    assert_eq!(results.len(), 8);
    for result in results {
        #[cfg(not(feature = "claude"))]
        assert_eq!(result["status"], "skip");
        #[cfg(feature = "claude")]
        assert_eq!(result["status"], "pass");
    }
    assert!(claude.status.success());
}
