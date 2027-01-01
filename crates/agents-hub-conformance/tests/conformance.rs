use std::process::Command;
#[cfg(feature = "omp-rpc")]
use std::sync::Arc;
use std::sync::Once;
#[cfg(feature = "omp-rpc")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agents_hub::DriverId;
use agents_hub::ReclaimClass;
use agents_hub_conformance::{
    CheckName, CheckStatus, ConformanceConfig, ConformanceReport, ContractName, FixtureKind, run,
};
#[cfg(all(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc",
    feature = "omp-structured-shot"
))]
use agents_hub_conformance::{CleanupReport, ContractResult, TreeExitReport};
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

#[cfg(all(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc",
    feature = "omp-structured-shot"
))]
fn contract(report: &ConformanceReport, name: ContractName) -> &ContractResult {
    report
        .contracts
        .iter()
        .find(|contract| contract.name == name)
        .unwrap_or_else(|| panic!("missing contract {name:?}"))
}

#[cfg(all(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc",
    feature = "omp-structured-shot"
))]
fn has_line(contract: &ContractResult, expected: &str) -> bool {
    contract.evidence.iter().any(|line| line == expected)
}

#[cfg(all(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc",
    feature = "omp-structured-shot"
))]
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

#[cfg(all(
    feature = "acp",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc",
    feature = "omp-structured-shot"
))]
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

#[cfg(feature = "omp-rpc")]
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

#[cfg(any(
    not(feature = "acp"),
    not(feature = "codex"),
    not(feature = "dsh"),
    not(feature = "omp-rpc"),
    not(feature = "claude"),
    not(feature = "pi-rpc"),
    not(feature = "omp-structured-shot")
))]
fn assert_feature_disabled(report: &ConformanceReport, feature: &str) {
    let reason = format!("driver feature disabled: {feature}");
    assert_eq!(report.results.len(), CheckName::ALL.len());
    for result in &report.results {
        assert_eq!(
            result.status,
            CheckStatus::Skip {
                reason: reason.clone()
            },
            "{result:?}"
        );
    }
    assert_eq!(report.contracts.len(), ContractName::ALL.len());
    for contract in &report.contracts {
        assert_eq!(
            contract.status,
            CheckStatus::Skip {
                reason: reason.clone()
            },
            "{contract:?}"
        );
    }
    assert_eq!(report.reclaim.class, ReclaimClass::Unverified);
}

#[tokio::test]
async fn disabled_feature_skips_and_invalid_mismatch_fails() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    use_built_binary();
    #[cfg(not(feature = "claude"))]
    assert_feature_disabled(
        &run(config(FixtureKind::Claude, DriverId::Claude, 4)).await,
        "claude",
    );

    #[cfg(not(feature = "pi-rpc"))]
    assert_feature_disabled(
        &run(config(FixtureKind::PiRpc, DriverId::PiRpc, 4)).await,
        "pi-rpc",
    );

    #[cfg(not(feature = "omp-structured-shot"))]
    assert_feature_disabled(
        &run(config(
            FixtureKind::OmpStructuredShot,
            DriverId::OmpStructuredShot,
            4,
        ))
        .await,
        "omp-structured-shot",
    );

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
async fn real_reports_classify_failures_and_redact_host_data() {
    let _guard = CONFORMANCE_TEST_LOCK.lock().await;
    let unknown = agents_hub_conformance::run_real(RealConformanceRequest {
        entry: "agents-hub-conformance-missing-entry".to_owned(),
        binding: None,
        tier: ConformanceTier::Tier1,
        timeout: Duration::from_secs(5),
    })
    .await;
    assert_eq!(unknown.status, RealStatus::Fail);
    assert!(unknown.status.is_failure());
    assert!(
        unknown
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
    assert_eq!(tier2.checks[0].code.as_deref(), Some("UNSUPPORTED"));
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
    assert!(text.contains("\"tier\":\"tier1\""));
    let decoded: RealConformanceReport = serde_json::from_str(&text).expect("round trip");
    assert_eq!(decoded.schema_version, 1);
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

    for (fixture, driver) in [("acp", "codex"), ("dsh", "omp-rpc")] {
        let failed = Command::new(binary)
            .args(["--fixture", fixture, "--driver", driver])
            .output()
            .expect("run failing binary");
        assert!(!failed.status.success(), "{fixture}/{driver}");
        let stdout = String::from_utf8(failed.stdout).expect("utf8 stdout");
        assert_eq!(stdout.trim().lines().count(), 1, "{fixture}/{driver}");
        let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json report");
        let results = value["results"].as_array().expect("results array");
        assert_eq!(results.len(), 8, "{fixture}/{driver}");
        for result in results {
            assert_eq!(result["status"], "fail", "{fixture}/{driver}");
            assert_eq!(result["code"], "INVALID_INPUT", "{fixture}/{driver}");
        }
    }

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

fn report_with(
    result_status: impl Fn(CheckName) -> CheckStatus,
    contract_status: impl Fn(ContractName) -> CheckStatus,
) -> ConformanceReport {
    use agents_hub::{AbortObservation, LeaderExit, ReclaimReason};
    use agents_hub_conformance::{
        CheckResult, CleanupReport, ContractResult, ReclaimProofReport, TreeExitReport,
    };

    ConformanceReport {
        results: CheckName::ALL
            .iter()
            .copied()
            .map(|name| CheckResult {
                name,
                status: result_status(name),
                evidence: Vec::new(),
            })
            .collect(),
        contracts: ContractName::ALL
            .iter()
            .copied()
            .map(|name| ContractResult {
                name,
                status: contract_status(name),
                evidence: Vec::new(),
            })
            .collect(),
        reclaim: ReclaimProofReport {
            reason: ReclaimReason::Shutdown,
            leader_exit: LeaderExit::Gone,
            tree_exit: TreeExitReport::Gone,
            survivors: 0,
            abort: AbortObservation::NotRequested,
            cleanup: CleanupReport::Done,
            escalated_to_kill: Some(false),
            class: ReclaimClass::Reclaimed,
        },
    }
}

#[test]
fn report_has_failures_when_only_a_contract_fails() {
    let report = report_with(
        |_| CheckStatus::Pass,
        |name| {
            if name == ContractName::Steer {
                CheckStatus::Fail {
                    code: agents_hub::Refusal::ProtocolError,
                }
            } else {
                CheckStatus::Skip {
                    reason: "driver feature disabled".to_owned(),
                }
            }
        },
    );
    assert!(report.has_failures());
}

#[test]
fn report_has_no_failures_when_results_and_contracts_are_clean() {
    let report = report_with(
        |name| {
            if name == CheckName::Cancel {
                CheckStatus::Skip {
                    reason: "driver feature disabled".to_owned(),
                }
            } else {
                CheckStatus::Pass
            }
        },
        |_| CheckStatus::Pass,
    );
    assert!(!report.has_failures());
}

#[test]
fn fixture_binary_name_uses_platform_exe_suffix() {
    assert_eq!(
        agents_hub_conformance::fixture_binary_name(),
        format!("agents-hub-conformance{}", std::env::consts::EXE_SUFFIX)
    );
}
