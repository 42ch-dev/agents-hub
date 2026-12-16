use std::process::Command;
use std::sync::Once;
use std::time::Duration;

use agents_hub_conformance::{
    CheckName, CheckStatus, CleanupReport, ConformanceConfig, FixtureKind, TreeExitReport, run,
};
use agents_hub_core::DriverId;
use agents_hub_core::supervise::ReclaimClass;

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_and_codex_suites_pass_all_eight_checks_with_redacted_reports() {
    use_built_binary();
    for (fixture, driver, frames) in [
        (FixtureKind::Acp, DriverId::Acp, 5),
        (FixtureKind::Codex, DriverId::Codex, 4),
    ] {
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
        assert!(matches!(
            report.reclaim.tree_exit,
            TreeExitReport::Gone | TreeExitReport::ZombiesOnly
        ));
        assert_eq!(report.reclaim.cleanup, CleanupReport::Done);
        assert_eq!(report.reclaim.survivors, 0);
        assert_eq!(report.reclaim.class, ReclaimClass::Reclaimed);

        let value = serde_json::to_value(&report).expect("serialize report");
        let results = value["results"].as_array().expect("results array");
        assert_eq!(results.len(), 8);
        for result in results {
            assert!(result["status"].is_string(), "flattened status: {result}");
            assert!(result["evidence"].is_array());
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

#[tokio::test]
async fn disabled_feature_skips_and_invalid_mismatch_fails() {
    let skipped = run(config(FixtureKind::Claude, DriverId::Acp, 4)).await;
    assert_eq!(skipped.results.len(), 8);
    for result in &skipped.results {
        match &result.status {
            CheckStatus::Skip { reason } => {
                assert!(reason.contains("feature disabled: claude"), "{reason}");
            }
            other => panic!("expected skip, got {other:?}"),
        }
    }
    assert_eq!(skipped.reclaim.class, ReclaimClass::Unverified);

    let invalid = run(config(FixtureKind::Acp, DriverId::Codex, 4)).await;
    for result in &invalid.results {
        assert_eq!(
            result.status,
            CheckStatus::Fail {
                code: agents_hub_core::Refusal::InvalidInput
            }
        );
    }
}

#[test]
fn binary_prints_one_json_report_and_exits_nonzero_on_failure() {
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

    let skipped = Command::new(binary)
        .args(["--fixture", "claude", "--driver", "acp"])
        .output()
        .expect("run skipped binary");
    assert!(skipped.status.success());
    let stdout = String::from_utf8(skipped.stdout).expect("utf8 stdout");
    assert_eq!(stdout.trim().lines().count(), 1);
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).expect("json report");
    let results = value["results"].as_array().expect("results array");
    assert_eq!(results.len(), 8);
    for result in results {
        assert_eq!(result["status"], "skip");
    }
}
