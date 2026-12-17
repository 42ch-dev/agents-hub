#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agents_hub_acp::AcpDriver;
use agents_hub_core::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub_core::manifest::Manifest;
use agents_hub_core::supervise::Supervisor;
use agents_hub_core::supervise::{Cleanup, TreeExit};
use agents_hub_core::{DenyAll, Refusal, Refused, RuntimeRegistry, Session, SessionOptions};
use tempfile::TempDir;

static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

/// Pinned local ACP recipes for the five Task 3 probes (extraction-contracts §5.4).
const HARNESSES: [(&str, &[&str]); 5] = [
    ("kimi", &["acp"]),
    ("opencode", &["acp"]),
    ("agy", &["acp", "--process-per-session"]),
    ("hermes", &["acp"]),
    ("omp", &["acp"]),
];

/// Pinned local ACP recipes for the three herdr entries admitted in `harnesses.json`.
const ADMITTED_HARNESSES: [(&str, &[&str]); 3] = [
    ("mastracode", &["--acp"]),
    ("command-code", &["acp"]),
    ("prime-agent", &["--mode", "acp", "--no-session"]),
];

const DISCOVERY_DEADLINE: Duration = Duration::from_secs(5);
/// Per-command bound around discovery + handshake; the driver adds 2s/5s/5s/10s stage bounds.
const TOOL_BUDGET: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    HandshakeReclaimed,
    Detected,
    NotInstalled,
    UntrustedFile(String),
    ProbeFailed(String),
    Timeout,
    ReclaimFailed(Refusal),
    HandshakeFailed(Refusal),
}

unsafe extern "C" {
    fn geteuid() -> u32;
}

fn current_uid() -> u32 {
    unsafe { geteuid() }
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

fn wire(tool: &str, outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::HandshakeReclaimed if tool == "prime-agent" => "HANDSHAKE_RECLAIMED_GROUP_ONLY",
        Outcome::HandshakeReclaimed => "HANDSHAKE_RECLAIMED",
        Outcome::Detected => "DETECTED",
        Outcome::NotInstalled => "NOT_INSTALLED",
        Outcome::UntrustedFile(_) => "UNTRUSTED_FILE",
        Outcome::ProbeFailed(_) => "PROBE_FAILED",
        Outcome::Timeout => "TIMEOUT",
        Outcome::ReclaimFailed(_) => "RECLAIM_FAILED",
        Outcome::HandshakeFailed(_) => "HANDSHAKE_FAILED",
    }
}

fn proof_qualifier(tool: &str) -> &'static str {
    if tool == "prime-agent" {
        " tree_scope=launcher-group daemon_worker_tree=UNVERIFIED"
    } else {
        ""
    }
}

fn close_outcome(close: Result<agents_hub_core::supervise::ReclaimProof, Refused>) -> Outcome {
    use agents_hub_core::supervise::{Cleanup, TreeExit};
    match close {
        Ok(proof)
            if matches!(proof.cleanup, Cleanup::Done { .. })
                && matches!(proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly) =>
        {
            Outcome::HandshakeReclaimed
        }
        Ok(_) => Outcome::ReclaimFailed(Refusal::DescendantsAlive),
        Err(refusal) => Outcome::ReclaimFailed(refusal.code),
    }
}

fn process_home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
}

async fn probe_tool(tool: &str, command: &str, args: &[&str]) -> Outcome {
    probe_tool_with_home(tool, command, args, process_home()).await
}

async fn probe_tool_with_home(
    tool: &str,
    command: &str,
    args: &[&str],
    discovery_home: PathBuf,
) -> Outcome {
    let manifest = manifest_for(tool, command, args);
    let registry = RuntimeRegistry::new();
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home: discovery_home,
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
        let lookup_text = if matches!(verdict, Some(Discovered::Verified(_))) {
            "discovery-verified"
        } else {
            "not-observed"
        };
        match verdict {
            Some(Discovered::Detected) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} result=DETECTED skipped=no_transport"
                );
                Outcome::Detected
            }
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
                        let proof = match &close {
                            Ok(proof) => format!(
                                "proof_class={:?} cleanup={:?} tree_exit={:?} leader_exit={:?}",
                                proof.class(),
                                proof.cleanup,
                                proof.tree_exit,
                                proof.leader_exit
                            ),
                            Err(refusal) => format!(
                                "reclaim_error_code={} detail={}",
                                refusal.code.as_str(),
                                refusal.message
                            ),
                        };
                        let outcome = close_outcome(close);
                        println!(
                            "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} handshake_ms={handshake_ms} shutdown_ms={shutdown_ms} result={} {proof}{}",
                            wire(tool, &outcome),
                            proof_qualifier(tool)
                        );
                        outcome
                    }
                    Err(refusal) => {
                        let handshake_ms = handshake_started.elapsed().as_millis();
                        println!(
                            "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} handshake_ms={handshake_ms} result=HANDSHAKE_FAILED code={} detail={}",
                            refusal.code.as_str(),
                            refusal.message
                        );
                        return Outcome::HandshakeFailed(refusal.code);
                    }
                }
            }
            Some(Discovered::NotInstalled) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} result=NOT_INSTALLED skipped=not_installed"
                );
                Outcome::NotInstalled
            }
            Some(Discovered::UntrustedFile(detail)) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} result=UNTRUSTED_FILE detail={detail}"
                );
                Outcome::UntrustedFile(detail)
            }
            Some(Discovered::ProbeFailed(detail)) => {
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} result=PROBE_FAILED detail={detail}"
                );
                Outcome::ProbeFailed(detail)
            }
            None => {
                let detail = "discovery reported no candidate record".to_owned();
                println!(
                    "HANDSHAKE tool={tool} command={command} args={args:?} lookup={lookup_text} discovery_ms={discovery_ms} result=PROBE_FAILED detail={detail}"
                );
                Outcome::ProbeFailed(detail)
            }
        }
    };
    match tokio::time::timeout(TOOL_BUDGET, probe).await {
        Ok(outcome) => outcome,
        Err(_) => {
            println!(
                "HANDSHAKE tool={tool} command={command} args={args:?} lookup=not-observed elapsed_ms={} result=TIMEOUT budget_ms={}",
                started.elapsed().as_millis(),
                TOOL_BUDGET.as_millis()
            );
            Outcome::Timeout
        }
    }
}

/// Private HOME/XDG environment guard for recognized CLI probes.
struct PrivateHomeGuard {
    _root: TempDir,
    old: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl PrivateHomeGuard {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new().expect("private probe home");
        let home = root.path().join("home");
        let config = home.join(".config");
        let data = home.join(".local/share");
        for dir in [&home, &config, &data] {
            fs::create_dir_all(dir).expect("private probe directory");
        }
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700))
            .expect("private probe home mode");
        let old = ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME"]
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect();
        // SAFETY: callers hold FIXTURE_LOCK while the guard is alive.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_CONFIG_HOME", &config);
            std::env::set_var("XDG_DATA_HOME", &data);
        }
        Self { _root: root, old }
    }
}

impl Drop for PrivateHomeGuard {
    fn drop(&mut self) {
        // SAFETY: restored under the same serial guard as `new`.
        unsafe {
            for (name, value) in &self.old {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }
}

async fn probe_admitted_tool(tool: &str, args: &[&str]) -> Outcome {
    let discovery_home = process_home();
    let _private = PrivateHomeGuard::new();
    probe_tool_with_home(tool, tool, args, discovery_home).await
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

#[test]
fn non_reclaimed_proof_returns_failure() {
    let proof = agents_hub_core::supervise::ReclaimProof {
        pgid: Some(42),
        reason: agents_hub_core::supervise::ReclaimReason::Shutdown,
        leader_exit: agents_hub_core::supervise::LeaderExit::NotObserved,
        tree_exit: TreeExit::Alive { survivors: vec![] },
        abort: agents_hub_core::supervise::AbortObservation::NotRequested,
        cleanup: Cleanup::Done {
            escalated_to_kill: true,
        },
    };
    let outcome = close_outcome(Ok(proof));
    assert_eq!(outcome, Outcome::ReclaimFailed(Refusal::DescendantsAlive));
    assert_eq!(wire("mastracode", &outcome), "RECLAIM_FAILED");
}

#[test]
fn prime_probe_qualifies_daemon_tree_as_unverified() {
    assert_eq!(
        wire("prime-agent", &Outcome::HandshakeReclaimed),
        "HANDSHAKE_RECLAIMED_GROUP_ONLY"
    );
    assert_eq!(
        proof_qualifier("prime-agent"),
        " tree_scope=launcher-group daemon_worker_tree=UNVERIFIED"
    );
    assert_eq!(
        wire("mastracode", &Outcome::HandshakeReclaimed),
        "HANDSHAKE_RECLAIMED"
    );
    assert_eq!(proof_qualifier("mastracode"), "");
}

#[tokio::test]
async fn refused_handshake_returns_failure_classification() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let root = TempDir::new().expect("probe root");
    let command = "agents-hub-acp-refusal-fixture-4f3c";
    let home = root.path().join("home");
    fs::create_dir_all(home.join("bin")).expect("probe bin");
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        fs::write(home.join(name), "export PATH=\"$HOME/bin:/usr/bin:/bin\"\n").expect("rc file");
    }
    fs::create_dir_all(home.join(".config/fish")).expect("fish config dir");
    fs::write(
        home.join(".config/fish/config.fish"),
        "set -gx PATH \"$HOME/bin\" /usr/bin /bin $PATH\n",
    )
    .expect("fish config");
    let program = home.join("bin").join(command);
    fs::write(&program, "#!/bin/sh\nread -r line\nexit 0\n").expect("refusal wrapper");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    let old_home = std::env::var_os("HOME");
    let old_path = std::env::var_os("PATH");
    let probe_path = std::env::join_paths([
        home.join("bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ])
    .expect("fixture PATH");
    // SAFETY: this file's serial guard covers the fixture environment.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("PATH", probe_path);
        std::env::set_var("FIXTURE_PLAN", "version 2");
    }
    let outcome = probe_tool("refusal-fixture", command, &[]).await;
    unsafe {
        std::env::remove_var("FIXTURE_PLAN");
        if let Some(value) = old_home {
            std::env::set_var("HOME", value);
        }
        if let Some(value) = old_path {
            std::env::set_var("PATH", value);
        }
    }
    assert!(
        matches!(
            outcome,
            Outcome::HandshakeFailed(Refusal::ProtocolError)
                | Outcome::HandshakeFailed(Refusal::Timeout)
                | Outcome::HandshakeFailed(Refusal::ProbeFailed)
        ),
        "unexpected outcome: {outcome:?}"
    );
}

#[test]
fn admitted_probe_recipes_match_manifest() {
    let manifest = Discovery::builtin_manifest().expect("builtin manifest");
    for (tool, args) in ADMITTED_HARNESSES {
        let entry = manifest
            .entries
            .iter()
            .find(|entry| entry.id == tool)
            .unwrap_or_else(|| panic!("{tool} manifest entry missing"));
        assert_eq!(
            entry.transport,
            Some(agents_hub_core::Transport::Acp {
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            }),
            "{tool} manifest transport drifted from probe recipe"
        );
    }
}

#[tokio::test]
#[ignore = "live local no-prompt ACP handshake probes; run with --ignored --nocapture"]
async fn live_five_harness_acp_handshakes() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    for (tool, args) in HARNESSES {
        let _ = probe_tool(tool, tool, args).await;
    }
}

#[tokio::test]
#[ignore = "live local no-prompt ACP probe for admitted entries; run with --ignored --nocapture"]
async fn live_admitted_harness_acp_handshakes() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    for (tool, args) in ADMITTED_HARNESSES {
        let _ = probe_admitted_tool(tool, args).await;
    }
}
