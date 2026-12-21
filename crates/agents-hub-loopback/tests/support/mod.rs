use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use agents_hub_dev::supervise::{
    AbortObservation, LeaderState, ProcessTree, ReclaimBudget, ReclaimProof, ReclaimReason,
    ReclaimRequest, SpawnSpec, SpawnedTree, StdioMode, Supervisor, TreeStdio,
};
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

pub async fn spawn_isolated_merged(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &[(String, OsString)],
) -> Result<SpawnedTree, agents_hub::Refused> {
    // Isolated spawn drains stderr, so merge it into stdout in the child. Remove
    // shell-added variables to keep the tests' environment assertions exact.
    let mut wrapped_args = vec![
        OsString::from("-c"),
        OsString::from("exec /usr/bin/env -u SHLVL -u PWD -u _ \"$@\" 2>&1"),
        OsString::from("agents-hub-loopback"),
        program.as_os_str().to_owned(),
    ];
    wrapped_args.extend_from_slice(args);
    Supervisor::new()
        .spawn_isolated(SpawnSpec {
            program: Path::new("/bin/sh"),
            args: &wrapped_args,
            cwd,
            env,
            stdin: StdioMode::Piped,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Null,
        })
        .await
}

pub struct SupervisedOutput {
    pub status: Option<std::process::ExitStatus>,
    pub timed_out: bool,
    pub wait_error: Option<String>,
    pub stdout: Vec<u8>,
}

pub async fn supervise_wait(
    mut tree: ProcessTree,
    stdio: TreeStdio,
    budget: Duration,
    reclaim_budget: ReclaimBudget,
) -> (SupervisedOutput, ReclaimProof) {
    async fn drain(mut reader: tokio::process::ChildStdout) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            match reader.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => bytes.extend_from_slice(&buffer[..read]),
            }
        }
        bytes
    }

    let TreeStdio { stdin, stdout } = stdio;
    drop(stdin);
    let mut stdout_task = tokio::spawn(drain(stdout));
    let wait_outcome = timeout(budget, async {
        loop {
            match tree.leader() {
                LeaderState::Exited(status) => break Ok(status),
                LeaderState::Alive => tokio::time::sleep(Duration::from_millis(5)).await,
                LeaderState::AlreadyReaped => {
                    break Err("leader was already reaped".to_owned());
                }
                LeaderState::ObservationFailed => {
                    break Err("leader observation failed".to_owned());
                }
                _ => break Err("unknown leader state".to_owned()),
            }
        }
    })
    .await;
    let timed_out = wait_outcome.is_err();
    let (status, wait_error) = match wait_outcome {
        Ok(Ok(status)) => (Some(status), None),
        Ok(Err(error)) => (None, Some(error)),
        Err(_) => (None, None),
    };
    let abnormal = timed_out || wait_error.is_some();
    let proof = tree
        .reclaim(ReclaimRequest {
            reason: if abnormal {
                ReclaimReason::Timeout
            } else {
                ReclaimReason::Shutdown
            },
            abort: if abnormal {
                AbortObservation::Requested
            } else {
                AbortObservation::NotRequested
            },
            budget: reclaim_budget,
        })
        .await;
    let stdout = match timeout(Duration::from_secs(5), &mut stdout_task).await {
        Ok(Ok(bytes)) => bytes,
        _ => {
            stdout_task.abort();
            Vec::new()
        }
    };
    (
        SupervisedOutput {
            status,
            timed_out,
            wait_error,
            stdout,
        },
        proof,
    )
}
