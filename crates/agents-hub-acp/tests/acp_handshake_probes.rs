#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use agents_hub_acp::AcpDriver;
use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub_core::manifest::Manifest;
use agents_hub_core::supervise::Supervisor;
use agents_hub_core::{DenyAll, RuntimeRegistry, Session, SessionOptions};
use tempfile::TempDir;

/// Pinned local ACP recipes for the five Task 3 probes (extraction-contracts §5.4).
const HARNESSES: [(&str, &[&str]); 5] = [
    ("kimi", &["acp"]),
    ("opencode", &["acp"]),
    ("agy", &["acp", "--process-per-session"]),
    ("hermes", &["acp"]),
    ("omp", &["acp"]),
];

const DISCOVERY_DEADLINE: Duration = Duration::from_secs(5);
/// Per-command bound around discovery + handshake; the driver adds 2s/5s/5s/10s stage bounds.
const TOOL_BUDGET: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Verified,
    NotInstalled,
    UntrustedFile(String),
    ProbeFailed(String),
    Timeout,
}

unsafe extern "C" {
    fn geteuid() -> u32;
}

fn current_uid() -> u32 {
    unsafe { geteuid() }
}

fn lookup_on_path(name: &str) -> (Option<PathBuf>, Duration) {
    let started = Instant::now();
    let found = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    });
    (found, started.elapsed())
}

fn manifest_for(tool: &str, command: &str, args: &[&str]) -> Manifest {
    let args_json = args
        .iter()
        .map(|arg| format!("\"{arg}\""))
        .collect::<Vec<_>>()
        .join(",");
    Manifest::parse(&format!(
        r#"{{"version":1,"entries":[{{"id":"{tool}","command":"{command}","transport":{{"acp":{{"args":[{args_json}]}}}}}}]}}"#
    ))
    .expect("probe manifest")
}

async fn probe_tool(tool: &str, command: &str, args: &[&str]) -> Outcome {
    let (lookup, lookup_ms) = lookup_on_path(command);
    let lookup_text = lookup.as_ref().map_or_else(
        || "none".to_owned(),
        |path| {
            fs::canonicalize(path)
                .unwrap_or_else(|_| path.clone())
                .display()
                .to_string()
        },
    );
    let manifest = manifest_for(tool, command, args);
    let registry = RuntimeRegistry::new();
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home: PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())),
        uid: current_uid(),
        deadline: DISCOVERY_DEADLINE,
        env: HashMap::new(),
    };
    let cwd = TempDir::new().expect("probe cwd");
    let started = Instant::now();
    let probe = async {
        let discovery_started = Instant::now();
        let report = Discovery::run(&manifest, &env, &Supervisor::new(), &registry).await;
        let discovery_ms = discovery_started.elapsed().as_millis();
        let verdict = report
            .candidates
            .into_iter()
            .find_map(|(candidate, verdict)| (candidate == command).then_some(verdict));
        match verdict {
            Some(Discovered::Verified(runtime)) => {
                let driver = AcpDriver::new();
                let handshake_started = Instant::now();
                let options = SessionOptions {
                    policy: DenyAll::policy(),
                    cwd: cwd.path().to_path_buf(),
                };
                match driver.open_session(&runtime, &registry, options).await {
                    Ok(session) => {
                        let handshake_ms = handshake_started.elapsed().as_millis();
                        let close_started = Instant::now();
                        let close = session.close().await;
                        let shutdown_ms = close_started.elapsed().as_millis();
                        println!(
                            "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} discovery_ms={discovery_ms} handshake_ms={handshake_ms} shutdown_ms={shutdown_ms} result=OK close={:?}",
                            lookup_ms.as_millis(),
                            close.map(|proof| proof.class())
                        );
                    }
                    Err(refusal) => {
                        let handshake_ms = handshake_started.elapsed().as_millis();
                        println!(
                            "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} discovery_ms={discovery_ms} handshake_ms={handshake_ms} result={} detail={}",
                            lookup_ms.as_millis(),
                            refusal.code.as_str(),
                            refusal.message
                        );
                    }
                }
                Outcome::Verified
            }
            Some(Discovered::NotInstalled) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} discovery_ms={discovery_ms} result=NOT_INSTALLED skipped=not_installed",
                    lookup_ms.as_millis()
                );
                Outcome::NotInstalled
            }
            Some(Discovered::UntrustedFile(detail)) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} discovery_ms={discovery_ms} result=UNTRUSTED_FILE detail={detail}",
                    lookup_ms.as_millis()
                );
                Outcome::UntrustedFile(detail)
            }
            Some(Discovered::ProbeFailed(detail)) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} discovery_ms={discovery_ms} result=PROBE_FAILED detail={detail}",
                    lookup_ms.as_millis()
                );
                Outcome::ProbeFailed(detail)
            }
            None => {
                let detail = "discovery reported no candidate record".to_owned();
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} discovery_ms={discovery_ms} result=PROBE_FAILED detail={detail}",
                    lookup_ms.as_millis()
                );
                Outcome::ProbeFailed(detail)
            }
        }
    };
    match tokio::time::timeout(TOOL_BUDGET, probe).await {
        Ok(outcome) => outcome,
        Err(_) => {
            println!(
                "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} lookup_ms={} elapsed_ms={} result=TIMEOUT budget_ms={}",
                lookup_ms.as_millis(),
                started.elapsed().as_millis(),
                TOOL_BUDGET.as_millis()
            );
            Outcome::Timeout
        }
    }
}

#[tokio::test]
async fn absent_binary_is_not_installed_and_recorded() {
    let started = Instant::now();
    let outcome = probe_tool(
        "missing-probe-target",
        "agents-hub-acp-probe-absent-binary-4f3c",
        &["acp"],
    )
    .await;
    assert_eq!(outcome, Outcome::NotInstalled);
    assert!(
        started.elapsed() < TOOL_BUDGET,
        "absent probe exceeded its bound: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
#[ignore = "live local no-prompt ACP handshake probes; run with --ignored --nocapture"]
async fn live_five_harness_acp_handshakes() {
    for (tool, args) in HARNESSES {
        let _ = probe_tool(tool, tool, args).await;
    }
}
