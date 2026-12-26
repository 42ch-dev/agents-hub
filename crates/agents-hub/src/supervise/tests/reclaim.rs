#![cfg(unix)]

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, LeaderState, ReclaimBudget, ReclaimClass, ReclaimProof,
    ReclaimReason, ReclaimRequest, SpawnSpec, SpawnedTree, StdioMode, Supervisor, Survivor,
    TreeExit,
};
use agents_hub::{Refusal, Refused};
use tempfile::TempDir;

const LEADER_EXITS_CHILD_IGNORES_TERM: &str =
    "#!/bin/sh\ntrap '' TERM\n/bin/sleep 30 &\n: > ready\nexit 0\n";
const TERM_IGNORING_LEADER: &str = "#!/bin/sh\ntrap '' TERM\n: > ready\nexec /bin/sleep 30\n";
const STDIN_READER: &str = "#!/bin/sh\nread -r line || true\nexec /bin/sleep 30\n";
// The all-features lib run executes many process fixtures in parallel. Fork/exec
// scheduling on CI can exceed the old two-second polling budget without any
// script failure, so keep a firm but realistic readiness deadline.
const READY_BUDGET: Duration = Duration::from_secs(10);

async fn wait_ready(dir: &TempDir) {
    let marker = dir.path().join("ready");
    let deadline = Instant::now() + READY_BUDGET;
    loop {
        if marker.exists() {
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5).min(remaining)).await;
    }
    panic!(
        "staged script never reached its trap within {READY_BUDGET:?}: {}",
        marker.display()
    );
}

fn stage(dir: &TempDir, name: &str, script: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, script).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).unwrap();
    path
}

fn fast_budget() -> ReclaimBudget {
    ReclaimBudget {
        term_grace: Duration::from_millis(15),
        kill_grace: Duration::from_millis(500),
        poll: Duration::from_millis(2),
    }
}

fn request(reason: ReclaimReason, abort: AbortObservation) -> ReclaimRequest {
    ReclaimRequest {
        reason,
        abort,
        budget: fast_budget(),
    }
}

async fn spawn_script(dir: &TempDir, script: &Path) -> SpawnedTree {
    let no_args: [OsString; 0] = [];
    let no_env: [(String, OsString); 0] = [];
    let spec = SpawnSpec {
        program: script,
        args: &no_args,
        cwd: dir.path(),
        env: &no_env,
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Null,
    };
    Supervisor::new()
        .spawn_isolated(spec)
        .await
        .expect("spawn script")
}

#[tokio::test]
async fn four_facts_are_separate_fields_of_one_proof() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "leader.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let proof = tree
        .reclaim(request(
            ReclaimReason::Shutdown,
            AbortObservation::Requested,
        ))
        .await;

    assert_eq!(proof.pgid, Some(id.pgid));
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.abort, AbortObservation::Requested);
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
}

#[test]
fn cancelled_precedence_retains_survivor_evidence() {
    let survivor = Survivor {
        pid: 4242,
        ppid: 4241,
        comm: "/bin/sleep".to_string(),
    };
    let proof = ReclaimProof {
        pgid: Some(4241),
        reason: ReclaimReason::Cancelled,
        leader_exit: LeaderExit::Exited,
        tree_exit: TreeExit::Alive {
            survivors: vec![survivor.clone()],
        },
        abort: AbortObservation::Requested,
        cleanup: Cleanup::Failed {
            detail: "live members remain".to_string(),
        },
    };

    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    match &proof.tree_exit {
        TreeExit::Alive { survivors } => assert_eq!(survivors, &[survivor]),
        other => panic!("survivor evidence was not kept: {other:?}"),
    }

    let timeout = ReclaimProof {
        reason: ReclaimReason::Timeout,
        ..proof.clone()
    };
    assert_eq!(timeout.class(), ReclaimClass::Timeout);
    assert!(matches!(
        &timeout.tree_exit,
        TreeExit::Alive { survivors } if survivors.len() == 1
    ));

    let mut shutdown = proof.clone();
    shutdown.reason = ReclaimReason::Shutdown;
    assert_eq!(shutdown.class(), ReclaimClass::DescendantsAlive);

    let unverified = ReclaimProof {
        reason: ReclaimReason::Shutdown,
        tree_exit: TreeExit::Unverified,
        ..proof.clone()
    };
    assert_eq!(unverified.class(), ReclaimClass::Unverified);

    assert_eq!(
        serde_json::to_value(&proof.tree_exit).unwrap()["state"],
        "alive"
    );
    assert_eq!(
        serde_json::to_value(&proof.cleanup).unwrap()["state"],
        "failed"
    );

    let defaults = ReclaimBudget::default();
    assert_eq!(defaults.term_grace, Duration::from_secs(2));
    assert_eq!(defaults.kill_grace, Duration::from_millis(500));
    assert_eq!(defaults.poll, Duration::from_millis(10));
}

#[tokio::test]
async fn live_cancel_keeps_class_when_child_ignores_term() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "orpaner.sh", LEADER_EXITS_CHILD_IGNORES_TERM);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let proof = tree
        .reclaim(request(
            ReclaimReason::Cancelled,
            AbortObservation::Requested,
        ))
        .await;

    assert_eq!(proof.pgid, Some(id.pgid));
    assert_eq!(proof.class(), ReclaimClass::Cancelled);
    assert_eq!(proof.abort, AbortObservation::Requested);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
}

#[tokio::test]
async fn deadline_reclaim_is_classified_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "stubborn.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let proof = tree
        .reclaim(request(ReclaimReason::Timeout, AbortObservation::Requested))
        .await;

    assert_eq!(proof.class(), ReclaimClass::Timeout);
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
}

#[tokio::test]
async fn term_ignoring_leader_escalates_to_kill() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "stubborn.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let proof = tree
        .reclaim(request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await;

    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
}

#[tokio::test]
async fn leader_observation_keeps_status_and_leader_waitable_for_reclaim() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(
        &dir,
        "observed.sh",
        "#!/bin/sh\n: > ready\n/bin/sleep 30 &\nexit 0\n",
    );
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let observed = loop {
        match tree.leader() {
            LeaderState::Alive => tokio::time::sleep(Duration::from_millis(5)).await,
            state => break state,
        }
    };
    assert!(matches!(observed, LeaderState::Exited(_)));
    assert_eq!(tree.leader(), observed);
    let group = std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &id.pid.to_string()])
        .output()
        .unwrap();
    assert!(group.status.success());
    let stat = String::from_utf8_lossy(&group.stdout);
    assert!(stat.starts_with('Z'), "observed leader was reaped: {stat}");

    let proof = tree
        .reclaim(request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await;

    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
}

#[tokio::test]
async fn closing_stdin_is_not_reap_proof() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "reader.sh", STDIN_READER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut tree, stdio) = spawned.into_parts();

    drop(stdio);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(tree.leader(), LeaderState::Alive);
    assert_eq!(tree.leader(), LeaderState::Alive);

    let proof = tree
        .reclaim(request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await;

    assert_eq!(proof.pgid, Some(id.pgid));
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_ne!(proof.leader_exit, LeaderExit::Gone);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
}

#[tokio::test]
async fn tree_guard_reclaims_handed_over_tree() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "guard.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut child, guard) = spawned.hand_over();
    assert_eq!(guard.id(), id);
    wait_ready(&dir).await;

    let proof = guard
        .reclaim(request(
            ReclaimReason::Shutdown,
            AbortObservation::NotRequested,
        ))
        .await;

    assert_eq!(proof.pgid, Some(id.pgid));
    assert_eq!(proof.leader_exit, LeaderExit::NotObserved);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true,
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    // The owner still reaps the leader after the guard reclaimed the group.
    let _ = child.wait().await.expect("owned handle still waits leader");
}

#[tokio::test]
async fn fast_path_reaps_exited_leader_without_signaling_or_escalating() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "exit.sh", "#!/bin/sh\n: > ready\nexit 0\n");
    let spawned = spawn_script(&dir, &script).await;
    let (mut tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;
    loop {
        match tree.leader() {
            LeaderState::Exited(_) => break,
            _ => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }

    let started = std::time::Instant::now();
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: ReclaimBudget::default(),
        })
        .await;

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "fast path should not wait out the 2 s TERM grace"
    );
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
}

#[tokio::test]
async fn alive_survivor_after_leader_exit_still_signals_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "orpaner.sh", LEADER_EXITS_CHILD_IGNORES_TERM);
    let spawned = spawn_script(&dir, &script).await;
    let (mut tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;
    loop {
        match tree.leader() {
            LeaderState::Exited(_) => break,
            _ => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }

    let proof = tree
        .reclaim(request(
            ReclaimReason::Cancelled,
            AbortObservation::Requested,
        ))
        .await;

    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
}

#[tokio::test]
async fn already_exited_group_reclaims_cleanly_without_owned_handle() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "exit.sh", "#!/bin/sh\n: > ready\nexit 0\n");
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut child, guard) = spawned.hand_over();
    wait_ready(&dir).await;
    let status = child.wait().await.unwrap();
    assert!(status.success());

    let started = std::time::Instant::now();
    let proof = guard
        .reclaim(ReclaimRequest {
            reason: ReclaimReason::Shutdown,
            abort: AbortObservation::NotRequested,
            budget: ReclaimBudget::default(),
        })
        .await;

    assert!(
        started.elapsed() < Duration::from_secs(1),
        "already-exited group should not wait out the 2 s TERM grace"
    );
    assert_eq!(proof.pgid, Some(id.pgid));
    assert_eq!(proof.leader_exit, LeaderExit::NotObserved);
    assert!(matches!(
        proof.tree_exit,
        TreeExit::Gone | TreeExit::ZombiesOnly
    ));
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: false
        }
    );
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_probe_child() {
    if std::env::var_os("AGENTS_HUB_SANDBOX_PROBE_CHILD").is_none() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        // A direct binary avoids /bin/sh, which traps when process-info is denied.
        let args = [OsString::from("30")];
        let no_env: [(String, OsString); 0] = [];
        let spawned = Supervisor::new()
            .spawn_isolated(SpawnSpec {
                program: Path::new("/bin/sleep"),
                args: &args,
                cwd: dir.path(),
                env: &no_env,
                stdin: StdioMode::Piped,
                stdout: StdioMode::Piped,
                stderr: StdioMode::Null,
            })
            .await
            .expect("spawn sleep");
        let (tree, _stdio) = spawned.into_parts();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let proof = tree
            .reclaim(request(
                ReclaimReason::Shutdown,
                AbortObservation::NotRequested,
            ))
            .await;
        assert_eq!(proof.tree_exit, TreeExit::Unverified);
        assert_eq!(proof.class(), ReclaimClass::Unverified);
        assert!(matches!(proof.cleanup, Cleanup::Failed { .. }));
    });
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_denied_observation_is_unverified() {
    if std::env::var_os("AGENTS_HUB_SANDBOX_PROBE_CHILD").is_some() {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let output = std::process::Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg("(version 1)(allow default)(deny process-info*)")
        .arg(&exe)
        .args(["--exact", "sandbox_probe_child", "--nocapture"])
        .env("AGENTS_HUB_SANDBOX_PROBE_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "sandboxed reclaim probe failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn live_group_members(pgid: u32) -> Vec<String> {
    process_table()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let group = fields.next()?.parse::<u32>().ok()?;
            let state = fields.next()?;
            (group == pgid && !state.starts_with('Z')).then(|| line.to_owned())
        })
        .collect()
}

async fn wait_for_group_gone(pgid: u32) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let survivors = live_group_members(pgid);
        if survivors.is_empty() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "process group {pgid} still has live members: {survivors:?}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn process_table() -> String {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pgid=,stat=,pid=,ppid=,comm="])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test]
async fn process_tree_drop_kills_unreclaimed_group() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "drop-tree.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    drop(tree);

    wait_for_group_gone(id.pgid).await;
}

#[tokio::test]
async fn tree_guard_drop_kills_unreclaimed_group() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "drop-guard.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut child, guard) = spawned.hand_over();
    wait_ready(&dir).await;

    drop(guard);
    let waited = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
    if waited.is_err() {
        child.kill().await.expect("clean up unsignaled leader");
        let _ = child.wait().await.expect("reap cleaned-up leader");
        panic!("Unix TreeGuard drop did not kill the unreclaimed leader");
    }
    let _ = waited.unwrap().expect("owned handle still waits leader");

    wait_for_group_gone(id.pgid).await;
}

#[tokio::test]
async fn tree_guard_drop_skips_group_signal_when_leader_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(
        &dir,
        "drop-reaped-guard.sh",
        LEADER_EXITS_CHILD_IGNORES_TERM,
    );
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut child, guard) = spawned.hand_over();
    wait_ready(&dir).await;

    let status = child.wait().await.expect("reap SDK-owned leader");
    assert!(status.success(), "leader failed: {status}");
    let before = live_group_members(id.pgid);
    assert_eq!(
        before.len(),
        1,
        "descendant missing before drop: {before:?}"
    );

    drop(guard);
    let after = live_group_members(id.pgid);
    if let Some(survivor) = after.first() {
        let pid = survivor
            .split_whitespace()
            .nth(2)
            .and_then(|field| field.parse::<u32>().ok())
            .expect("survivor pid");
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid as i32).expect("valid survivor pid"),
            rustix::process::Signal::KILL,
        );
    }
    assert_eq!(
        after.len(),
        1,
        "reaped leader must suppress the group signal: {after:?}"
    );
}

#[tokio::test]
async fn tree_guard_drop_kills_group_with_unreaped_zombie_leader() {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

    let dir = tempfile::tempdir().unwrap();
    let script = stage(
        &dir,
        "drop-zombie-guard.sh",
        LEADER_EXITS_CHILD_IGNORES_TERM,
    );
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (mut child, guard) = spawned.hand_over();
    wait_ready(&dir).await;

    let pid = Pid::from_raw(id.pid as i32).expect("valid leader pid");
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match waitid(
            WaitId::Pid(pid),
            WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT | WaitIdOptions::EXITED,
        ) {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(error) => panic!("leader observation failed: {error}"),
        }
        assert!(Instant::now() < deadline, "leader did not become a zombie");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    drop(guard);
    let status = child.wait().await.expect("reap zombie leader");
    assert!(status.success(), "leader failed: {status}");
    wait_for_group_gone(id.pgid).await;
}

#[tokio::test]
async fn question_mark_early_return_kills_unreclaimed_group() {
    async fn spawn_failing_tree(
        dir: &TempDir,
        script: &Path,
        observed_pgid: std::sync::Arc<std::sync::Mutex<Option<u32>>>,
    ) -> Result<(), Refused> {
        let spawned = spawn_script(dir, script).await;
        let id = spawned.id();
        *observed_pgid.lock().expect("observed pgid") = Some(id.pgid);
        let (_tree, _stdio) = spawned.into_parts();
        wait_ready(dir).await;
        let failed: Result<(), Refused> = Err(Refusal::Unsupported.into());
        failed?;
        Ok(())
    }

    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "early-return.sh", TERM_IGNORING_LEADER);
    let observed_pgid = std::sync::Arc::new(std::sync::Mutex::new(None));
    assert!(
        spawn_failing_tree(&dir, &script, observed_pgid.clone())
            .await
            .is_err()
    );
    let pgid = observed_pgid
        .lock()
        .expect("observed pgid")
        .expect("spawned pgid");
    wait_for_group_gone(pgid).await;
}

#[tokio::test]
async fn cancelled_reclaim_drop_kills_unreclaimed_group() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "cancel-drop.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let result = tokio::time::timeout(
        Duration::from_millis(20),
        tree.reclaim(ReclaimRequest {
            budget: ReclaimBudget {
                term_grace: Duration::from_secs(5),
                kill_grace: Duration::from_secs(1),
                poll: Duration::from_millis(2),
            },
            ..request(ReclaimReason::Shutdown, AbortObservation::NotRequested)
        }),
    )
    .await;
    assert!(result.is_err(), "reclaim future should still be pending");

    wait_for_group_gone(id.pgid).await;
}

#[tokio::test]
async fn panic_unwind_drop_kills_unreclaimed_group() {
    let dir = tempfile::tempdir().unwrap();
    let script = stage(&dir, "panic-drop.sh", TERM_IGNORING_LEADER);
    let spawned = spawn_script(&dir, &script).await;
    let id = spawned.id();
    let (tree, _stdio) = spawned.into_parts();
    wait_ready(&dir).await;

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _tree = tree;
        panic!("force unwind with an unreclaimed tree");
    }));
    assert!(result.is_err());

    wait_for_group_gone(id.pgid).await;
}

#[tokio::test]
async fn hundred_cycles_leave_no_orphans() {
    let dir = tempfile::tempdir().unwrap();
    let cancel_script = stage(&dir, "cancel.sh", LEADER_EXITS_CHILD_IGNORES_TERM);
    let timeout_script = stage(&dir, "timeout.sh", TERM_IGNORING_LEADER);
    let kill_script = stage(&dir, "kill.sh", TERM_IGNORING_LEADER);

    let before_processes = process_table().lines().count();
    let ready = dir.path().join("ready");
    let mut pgids = HashSet::new();
    let mut reasons = BTreeMap::new();
    let mut classes = BTreeMap::new();
    let mut tree_exits = BTreeMap::new();
    let mut escalated_to_kill = 0u32;
    for cycle in 0..100u32 {
        let (script, reason) = if cycle < 34 {
            (&cancel_script, ReclaimReason::Cancelled)
        } else if cycle < 67 {
            (&timeout_script, ReclaimReason::Timeout)
        } else {
            (&kill_script, ReclaimReason::Shutdown)
        };
        let _ = fs::remove_file(&ready);
        let spawned = spawn_script(&dir, script).await;
        let id = spawned.id();
        pgids.insert(id.pgid);
        let (tree, _stdio) = spawned.into_parts();
        wait_ready(&dir).await;
        let proof = tree
            .reclaim(ReclaimRequest {
                reason,
                abort: AbortObservation::NotRequested,
                budget: fast_budget(),
            })
            .await;
        assert!(
            matches!(&proof.cleanup, Cleanup::Done { .. }),
            "cycle {cycle}: {:?}",
            proof.cleanup
        );
        assert!(
            matches!(&proof.tree_exit, TreeExit::Gone | TreeExit::ZombiesOnly),
            "cycle {cycle}: {:?}",
            proof.tree_exit
        );
        *reasons.entry(format!("{reason:?}")).or_insert(0u32) += 1;
        *classes
            .entry(format!("{:?}", proof.class()))
            .or_insert(0u32) += 1;
        let tree_label = match &proof.tree_exit {
            TreeExit::Gone => "Gone",
            TreeExit::ZombiesOnly => "ZombiesOnly",
            _ => unreachable!("asserted above"),
        };
        *tree_exits.entry(tree_label).or_insert(0u32) += 1;
        if let Cleanup::Done {
            escalated_to_kill: true,
        } = &proof.cleanup
        {
            escalated_to_kill += 1;
        }
    }

    let after_table = process_table();
    let after_processes = after_table.lines().count();
    let mut zombie_members = 0u32;
    let mut survivors = Vec::new();
    for line in after_table.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pgid), Some(stat)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Ok(pgid) = pgid.parse::<u32>() else {
            continue;
        };
        if pgids.contains(&pgid) {
            if stat.starts_with('Z') {
                zombie_members += 1;
            } else {
                survivors.push(line.to_string());
            }
        }
    }
    assert!(
        survivors.is_empty(),
        "live members of reclaimed pgids remain: {survivors:?}"
    );
    eprintln!(
        "RECLAIM_100_CYCLES cycles=100 reasons={reasons:?} classes={classes:?} tree_exits={tree_exits:?} escalated_to_kill={escalated_to_kill} before_processes={before_processes} after_processes={after_processes} reclaimed_pgids={} live_members=0 zombie_members={zombie_members}",
        pgids.len()
    );
}
