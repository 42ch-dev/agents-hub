#![cfg(unix)]
#![cfg(feature = "acp")]
// Probe tests serialize environment mutations with a process-wide lock held across awaits.
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agents_hub::AcpDriver;
use agents_hub::discovery::{Discovered, Discovery, ProbeEnv};
use agents_hub::manifest::Manifest;
use agents_hub::{
    Cleanup, Driver, PermissionMode, ProfileBinding, Refusal, Refused, RuntimeRegistry,
    SessionOptions, SessionProfile, TreeExit,
};
use tempfile::TempDir;

static FIXTURE_LOCK: Mutex<()> = Mutex::new(());

/// Pinned local ACP recipes for the five harness probes.
const HARNESSES: [(&str, &[&str]); 5] = [
    ("kimi", &["acp"]),
    ("opencode", &["acp"]),
    ("agy", &["acp", "--process-per-session"]),
    ("hermes", &["acp"]),
    ("omp", &["--mode", "acp"]),
];

/// Pinned local ACP recipes for the three herdr entries admitted in `harnesses.json`.
const ADMITTED_HARNESSES: [(&str, &[&str]); 3] = [
    ("mastracode", &["--acp"]),
    ("command-code", &["acp"]),
    ("prime-agent", &["--mode", "acp", "--no-session"]),
];

const DISCOVERY_DEADLINE: Duration = Duration::from_secs(5);
/// Per-command bound around discovery + handshake; the driver adds 10s/5s/5s/30s stage bounds.
const TOOL_BUDGET: Duration = Duration::from_secs(40);

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    HandshakeReclaimed,
    NotInstalled,
    UntrustedFile(String),
    ProbeFailed(String),
    Timeout,
    ReclaimFailed(Refusal),
    HandshakeFailed(Refusal),
}

fn current_uid() -> u32 {
    ProbeEnv::current().uid
}

fn manifest_for(tool: &str, command: &str, args: &[&str]) -> Manifest {
    let args_json = args
        .iter()
        .map(|arg| format!("\"{arg}\""))
        .collect::<Vec<_>>()
        .join(",");
    Manifest::parse(&format!(
        r#"{{"version":2,"entries":[{{"id":"{tool}","command":"{command}","bindings":[{{"id":"agentic","profiles":["agentic"],"transport":{{"acp":{{"args":[{args_json}]}}}}}}]}}]}}"#
    ))
    .expect("probe manifest")
}

fn wire(tool: &str, outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::HandshakeReclaimed if tool == "prime-agent" => "HANDSHAKE_RECLAIMED_GROUP_ONLY",
        Outcome::HandshakeReclaimed => "HANDSHAKE_RECLAIMED",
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

fn close_outcome(close: Result<agents_hub::ReclaimProof, Refused>) -> Outcome {
    use agents_hub::{Cleanup, TreeExit};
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

fn private_home(command: &str) -> (TempDir, PathBuf) {
    let root = TempDir::new().expect("private probe root");
    let home = root.path().join("home");
    for dir in [
        "bin",
        ".local/bin",
        ".local/share",
        ".cache",
        ".config",
        "tmp",
    ] {
        fs::create_dir_all(home.join(dir)).expect("private probe dir");
    }
    let posix = "export PATH=\"$HOME/.local/bin:$HOME/bin:/usr/bin:/bin\"\n";
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        fs::write(home.join(name), posix).expect("rc file");
    }
    fs::create_dir_all(home.join(".config/fish")).expect("fish config dir");
    fs::write(
        home.join(".config/fish/config.fish"),
        "set -gx PATH \"$HOME/.local/bin\" \"$HOME/bin\" /usr/bin /bin $PATH\n",
    )
    .expect("fish config");
    let host_path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(host) = std::env::split_paths(&host_path)
        .map(|dir| dir.join(command))
        .find(|candidate| candidate.is_file())
    {
        std::os::unix::fs::symlink(host, home.join(".local/bin").join(command))
            .expect("tool symlink");
    }
    (root, home)
}

struct ProbeEnvGuard {
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl ProbeEnvGuard {
    fn set(home: &Path) -> Self {
        const KEYS: [&str; 9] = [
            "HOME",
            "PATH",
            "TMPDIR",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "LANG",
            "LC_ALL",
            "TERM",
        ];
        let saved = KEYS
            .iter()
            .map(|key| (*key, std::env::var_os(key)))
            .collect();
        let path = format!(
            "{}:{}:/usr/bin:/bin:/opt/homebrew/bin",
            home.join(".local/bin").display(),
            home.join("bin").display()
        );
        // SAFETY: callers hold FIXTURE_LOCK while private probe environment variables are live.
        unsafe {
            std::env::set_var("HOME", home);
            std::env::set_var("PATH", path);
            std::env::set_var("TMPDIR", home.join("tmp"));
            std::env::set_var("XDG_CACHE_HOME", home.join(".cache"));
            std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
            std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
            std::env::set_var("LANG", "en_US.UTF-8");
            std::env::set_var("LC_ALL", "en_US.UTF-8");
            std::env::set_var("TERM", "dumb");
        }
        Self { saved }
    }
}

impl Drop for ProbeEnvGuard {
    fn drop(&mut self) {
        // SAFETY: callers hold FIXTURE_LOCK while private probe environment variables are restored.
        unsafe {
            for (key, value) in self.saved.drain(..) {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

async fn probe_tool_in(tool: &str, command: &str, args: &[&str], home: &Path) -> Outcome {
    let manifest = manifest_for(tool, command, args);
    let registry = RuntimeRegistry::new();
    let env = ProbeEnv {
        shell: PathBuf::from("/bin/zsh"),
        home: home.to_path_buf(),
        uid: current_uid(),
        deadline: DISCOVERY_DEADLINE,
        env: HashMap::new(),
    };
    let cwd = TempDir::new().expect("probe cwd");
    let started = Instant::now();
    let _env = ProbeEnvGuard::set(home);
    let probe = async {
        let discovery_started = Instant::now();
        let report = Discovery::run(&manifest, &env, &registry).await;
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
            Some(Discovered::Verified(runtime)) => {
                let driver = AcpDriver::new();
                let handshake_started = Instant::now();
                let options = SessionOptions {
                    permission_mode: PermissionMode::DenyAll,
                    ..SessionOptions::new(cwd.path().to_path_buf())
                };
                match driver.open(&runtime, &registry, options).await {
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
                        Outcome::HandshakeFailed(refusal.code)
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
            Some(_) => {
                let detail = "discovery reported an unknown verdict".to_owned();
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

#[tokio::test]
async fn absent_binary_is_not_installed_and_recorded() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let started = Instant::now();
    let (_root, home) = private_home("agents-hub-acp-probe-absent-binary-4f3c");
    let outcome = probe_tool_in(
        "missing-probe-target",
        "agents-hub-acp-probe-absent-binary-4f3c",
        &["acp"],
        &home,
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
    let proof = agents_hub::ReclaimProof {
        pgid: Some(42),
        reason: agents_hub::ReclaimReason::Shutdown,
        leader_exit: agents_hub::LeaderExit::NotObserved,
        tree_exit: TreeExit::Alive { survivors: vec![] },
        abort: agents_hub::AbortObservation::NotRequested,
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
    fs::create_dir_all(home.join("tmp")).expect("probe tmp");
    fs::create_dir_all(home.join(".cache")).expect("probe cache");
    fs::create_dir_all(home.join(".config")).expect("probe config");
    fs::create_dir_all(home.join(".local/share")).expect("probe data");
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
    // SAFETY: this file's serial guard covers the fixture environment.
    unsafe {
        std::env::set_var("FIXTURE_PLAN", "version 2");
    }
    let outcome = probe_tool_in("refusal-fixture", command, &[], &home).await;
    unsafe {
        std::env::remove_var("FIXTURE_PLAN");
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
            entry.bindings,
            vec![ProfileBinding {
                id: "agentic".to_owned(),
                profiles: vec![SessionProfile::Agentic],
                transport: agents_hub::Transport::Acp {
                    args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                },
            }],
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
        let (_root, home) = private_home(tool);
        let outcome = probe_tool_in(tool, tool, args, &home).await;
        assert!(
            matches!(
                outcome,
                Outcome::NotInstalled
                    | Outcome::HandshakeReclaimed
                    | Outcome::HandshakeFailed(Refusal::Timeout)
                    | Outcome::HandshakeFailed(Refusal::ProtocolError)
            ),
            "tool={tool} unexpected live probe outcome: {outcome:?}"
        );
    }
}

#[tokio::test]
#[ignore = "live local no-prompt ACP probe for admitted entries; run with --ignored --nocapture"]
async fn live_admitted_harness_acp_handshakes() {
    let _guard = FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    for (tool, args) in ADMITTED_HARNESSES {
        let (_root, home) = private_home(tool);
        let _ = probe_tool_in(tool, tool, args, &home).await;
    }
}
