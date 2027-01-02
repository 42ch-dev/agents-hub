//! Integration tests for `agents-hub doctor`.
//!
//! Pure discovery covers the report flags; `--probe` is exercised end to end
//! against a deterministic copy of `tests/fixtures/mock-acp`.

use std::process::{Command, Output};

use agents_hub::DoctorReport;
#[cfg(unix)]
use agents_hub::{AgentsHub, DiscoveryOptions, DoctorOptions, RuntimeStatus};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_agents-hub")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run agents-hub")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[cfg(unix)]
fn untrusted_codex_dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("codex");
    std::fs::write(&path, b"#!/bin/sh\n").expect("write fixture");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777)).expect("chmod");
    dir
}

#[cfg(unix)]
#[test]
fn doctor_human_output_lists_entry_status_and_fix_hint() {
    let dir = untrusted_codex_dir();
    let dir_arg = dir.path().to_str().expect("utf-8 tempdir");
    let output = run(&["doctor", "--agent", "codex", "--extra-dir", dir_arg]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("ENTRY"), "{text}");
    assert!(text.contains("codex"), "{text}");
    assert!(text.contains("untrusted"), "{text}");
    assert!(text.contains("world_writable"), "{text}");
    assert!(text.contains("world-write"), "{text}");
    assert!(!text.contains(dir_arg), "human output leaked a host path");
    assert!(stderr(&output).is_empty());
}

#[cfg(unix)]
#[test]
fn doctor_probe_handshakes_with_manifest_kimi_mock_without_prompting() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let fixture =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mock-acp");
    let command = dir.path().join("kimi");
    std::fs::copy(&fixture, &command).expect("copy mock-acp");
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let prompt_sentinel = dir.path().join("prompt.sentinel");
    let dir_arg = dir.path().to_str().expect("utf-8 tempdir");
    let output = Command::new(bin())
        .args([
            "doctor",
            "--probe",
            "--agent",
            "kimi",
            "--extra-dir",
            dir_arg,
            "--json",
        ])
        .env("MOCK_ACP_PROMPT_FILE", &prompt_sentinel)
        .output()
        .expect("run agents-hub");
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(!text.contains(dir_arg), "JSON output leaked a host path");
    assert!(stderr(&output).is_empty());
    let report: DoctorReport = serde_json::from_str(&text).expect("DoctorReport JSON");
    assert_eq!(report.entries.len(), 1);
    let entry = &report.entries[0];
    assert_eq!(entry.entry, "kimi");
    assert_eq!(entry.status, RuntimeStatus::Verified);
    assert!(entry.probe_latency_ms.is_some(), "{entry:?}");
    assert!(entry.probe_failure_stage.is_none(), "{entry:?}");
    assert!(entry.probe_refusal.is_none(), "{entry:?}");
    assert!(
        !prompt_sentinel.exists(),
        "doctor --probe must not send a prompt"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn doctor_json_matches_library_report() {
    let dir = untrusted_codex_dir();
    let dir_path = dir.path().to_path_buf();
    let dir_arg = dir_path.to_string_lossy().into_owned();
    let output = run(&[
        "doctor",
        "--agent",
        "codex",
        "--extra-dir",
        &dir_arg,
        "--json",
    ]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let parsed: DoctorReport = serde_json::from_str(&text).expect("DoctorReport JSON");
    let expected = AgentsHub::new()
        .doctor(
            DoctorOptions::new()
                .with_entry(Some("codex".to_owned()))
                .with_discovery(DiscoveryOptions::new().with_extra_dirs(vec![dir_path.clone()])),
        )
        .await
        .expect("library doctor");
    assert_eq!(parsed, expected);
    assert_eq!(parsed.entries.len(), 1);
    assert_eq!(parsed.entries[0].entry, "codex");
    assert!(!text.contains(&dir_arg), "JSON output leaked a host path");
    assert!(stderr(&output).is_empty());
}

#[test]
fn doctor_agent_filter_selects_one_entry() {
    let output = run(&["doctor", "--agent", "codex", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let report: DoctorReport = serde_json::from_str(&stdout(&output)).expect("DoctorReport JSON");
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].entry, "codex");
}

#[test]
fn unknown_flag_and_missing_value_exit_2() {
    for args in [
        vec!["doctor", "--nope"],
        vec!["doctor", "--agent"],
        vec!["doctor", "--extra-dir"],
        vec!["bogus"],
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2), "args: {args:?}");
        assert!(output.stdout.is_empty(), "args: {args:?}");
        assert!(
            stderr(&output).contains("usage error"),
            "args: {args:?}, stderr: {}",
            stderr(&output)
        );
    }
}

#[test]
fn serve_rejects_options_and_run_requires_a_prompt() {
    let serve = run(&["serve", "--bogus"]);
    assert_eq!(serve.status.code(), Some(2));
    assert!(
        stderr(&serve).contains("usage error"),
        "stderr: {}",
        stderr(&serve)
    );
    let run_missing_prompt = run(&["run"]);
    assert_eq!(run_missing_prompt.status.code(), Some(2));
    assert!(
        stderr(&run_missing_prompt).contains("usage error"),
        "stderr: {}",
        stderr(&run_missing_prompt)
    );
}

#[test]
fn help_lists_subcommands_and_version_prints_package_version() {
    let help = run(&["--help"]);
    assert!(help.status.success());
    let text = stdout(&help);
    for needle in ["doctor", "run", "serve", "--extra-dir"] {
        assert!(text.contains(needle), "{text}");
    }
    let version = run(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        stdout(&version).trim(),
        format!("agents-hub {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn refusal_errors_are_sanitized() {
    let dir = tempfile::tempdir().expect("tempdir");
    let raw = dir.path().to_str().expect("utf-8 tempdir");
    let output = run(&["doctor", "--agent", raw]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let text = stderr(&output);
    assert!(text.contains("INVALID_INPUT"), "{text}");
    assert!(!text.contains(raw), "error output leaked a host path");
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy();
        if !home.is_empty() {
            assert!(!text.contains(&*home), "error output leaked the home path");
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let profile = profile.to_string_lossy();
        if !profile.is_empty() {
            assert!(
                !text.contains(&*profile),
                "error output leaked the user profile path"
            );
        }
    }
}
