#![cfg(windows)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use agents_hub::supervise::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimClass, ReclaimReason,
    ReclaimRequest, SpawnSpec, StdioMode, Supervisor, TreeExit,
};

fn powershell() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

fn request(reason: ReclaimReason) -> ReclaimRequest {
    ReclaimRequest {
        reason,
        abort: AbortObservation::Requested,
        budget: ReclaimBudget {
            term_grace: Duration::from_millis(50),
            kill_grace: Duration::from_secs(5),
            poll: Duration::from_millis(10),
        },
    }
}

#[tokio::test]
async fn reclaim_terminates_job_and_reports_gone() {
    let program = powershell();
    let args = [
        OsString::from("-NoProfile"),
        OsString::from("-NonInteractive"),
        OsString::from("-Command"),
        OsString::from("Start-Sleep -Seconds 30"),
    ];
    let cwd = std::env::temp_dir();
    let no_env: [(String, OsString); 0] = [];
    let spec = SpawnSpec {
        program: &program,
        args: &args,
        cwd: &cwd,
        env: &no_env,
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Null,
    };
    let spawned = Supervisor::new()
        .spawn_isolated(spec)
        .await
        .expect("spawn powershell");
    let (tree, _stdio) = spawned.into_parts();

    let proof = tree.reclaim(request(ReclaimReason::Shutdown)).await;

    assert_eq!(proof.pgid, None);
    assert_eq!(proof.reason, ReclaimReason::Shutdown);
    assert_eq!(proof.abort, AbortObservation::Requested);
    assert_eq!(proof.leader_exit, LeaderExit::Exited);
    assert_eq!(proof.tree_exit, TreeExit::Gone);
    assert_eq!(
        proof.cleanup,
        Cleanup::Done {
            escalated_to_kill: true
        }
    );
    assert_eq!(proof.class(), ReclaimClass::Reclaimed);
}
