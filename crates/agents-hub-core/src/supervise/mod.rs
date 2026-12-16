//! Host-owned child-tree spawn and process-group supervision.

mod reclaim;
mod spawn;

pub use reclaim::{
    AbortObservation, Cleanup, LeaderExit, ReclaimBudget, ReclaimClass, ReclaimProof,
    ReclaimReason, ReclaimRequest, Survivor, TreeExit,
};
pub use spawn::{CREATE_NO_WINDOW, SpawnSpec, StdioMode, detached_command};

use std::process::ExitStatus;

use tokio::process::{Child, ChildStdin, ChildStdout};

use crate::refusal::{Refusal, Refused};

/// Identity of a spawned process tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeId {
    /// Leader process id.
    pub pid: u32,
    /// Process group id used on Unix (equal to `pid` after `setsid()`).
    /// Windows has no process group id; this repeats `pid` only as tree identity.
    pub pgid: u32,
}

/// A freshly spawned tree whose leader is still owned by the supervisor.
pub struct SpawnedTree {
    leader: Child,
    id: TreeId,
}

/// Pipes handed to a driver that owns the protocol streams.
pub struct TreeStdio {
    /// Child standard input.
    pub stdin: ChildStdin,
    /// Child standard output.
    pub stdout: ChildStdout,
}

/// The supervisor keeps the leader while a driver takes the pipes (ACP).
pub struct ProcessTree {
    leader: Child,
    id: TreeId,
    leader_reaped: bool,
}

/// The SDK keeps the leader while the supervisor keeps the identity.
///
/// On Unix the driver must keep the leader unreaped until `reclaim` returns, so its
/// process-group id cannot be recycled while the ladder sends group signals.
pub struct TreeGuard {
    /// Identity of the handed-over tree.
    pub id: TreeId,
}

/// Observation of the leader process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaderState {
    /// The leader is still running.
    Alive,
    /// The leader exited and was reaped by this observation.
    Exited(ExitStatus),
    /// The leader was already reaped, so no status is available.
    AlreadyReaped,
}

/// Spawns detached process trees.
#[derive(Default, Clone, Copy, Debug)]
pub struct Supervisor();

impl Supervisor {
    /// Creates a supervisor.
    pub fn new() -> Self {
        Self()
    }

    /// Spawns a detached tree. `SPAWN_FAILED` when the program cannot be started.
    /// stderr is drained and discarded: it may carry credential material.
    pub async fn spawn(&self, spec: SpawnSpec<'_>) -> Result<SpawnedTree, Refused> {
        #[cfg(not(any(unix, windows)))]
        {
            let _ = spec;
            return Err(Refusal::Unsupported.into());
        }
        #[cfg(any(unix, windows))]
        {
            use tokio::io::AsyncReadExt;

            fn stdio(mode: StdioMode) -> std::process::Stdio {
                match mode {
                    StdioMode::Piped => std::process::Stdio::piped(),
                    StdioMode::Null => std::process::Stdio::null(),
                }
            }

            let mut command = spawn::detached_command(spec.program);
            command.args(spec.args);
            command.current_dir(spec.cwd);
            command.env_clear();
            for (key, value) in spec.env {
                command.env(key, value);
            }
            command
                .stdin(stdio(spec.stdin))
                .stdout(stdio(spec.stdout))
                .stderr(stdio(spec.stderr));

            let mut child = tokio::process::Command::from(command)
                .spawn()
                .map_err(|error| Refused {
                    code: Refusal::SpawnFailed,
                    message: format!("failed to spawn process: {error}"),
                    source: Some(Box::new(error)),
                })?;
            let pid = child.id().ok_or(Refusal::SpawnFailed)?;
            if let Some(mut stderr) = child.stderr.take() {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    loop {
                        match stderr.read(&mut buffer).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                });
            }
            Ok(SpawnedTree {
                leader: child,
                id: TreeId { pid, pgid: pid },
            })
        }
    }

    /// Spawns an SDK-configured command without replacing its stdio wiring.
    ///
    /// The caller keeps the pipes through `hand_over`; no stderr drain is installed.
    pub async fn spawn_command(
        &self,
        command: tokio::process::Command,
    ) -> Result<SpawnedTree, Refused> {
        let mut command = command;
        spawn::apply_detached_hygiene(command.as_std_mut());
        let child = command.spawn().map_err(|error| Refused {
            code: Refusal::SpawnFailed,
            message: format!("failed to spawn process: {error}"),
            source: Some(Box::new(error)),
        })?;
        let pid = child.id().ok_or(Refusal::SpawnFailed)?;

        Ok(SpawnedTree {
            leader: child,
            id: TreeId { pid, pgid: pid },
        })
    }
}

impl SpawnedTree {
    /// Returns the identity of the spawned tree.
    pub fn id(&self) -> TreeId {
        self.id
    }

    /// Splits the tree into the supervisor-owned leader and the driver-owned pipes.
    ///
    /// Panics when stdin or stdout was not spawned as `StdioMode::Piped`.
    pub fn into_parts(mut self) -> (ProcessTree, TreeStdio) {
        let stdin = self.leader.stdin.take().expect("stdin was not piped");
        let stdout = self.leader.stdout.take().expect("stdout was not piped");
        (
            ProcessTree {
                leader: self.leader,
                id: self.id,
                leader_reaped: false,
            },
            TreeStdio { stdin, stdout },
        )
    }

    /// Hands the leader to an SDK while the supervisor keeps the tree identity.
    pub fn hand_over(self) -> (Child, TreeGuard) {
        (self.leader, TreeGuard { id: self.id })
    }
}

impl ProcessTree {
    /// Returns the identity of the tree.
    pub fn id(&self) -> TreeId {
        self.id
    }

    /// Observation only: reaps the leader when it has exited. Closing stdin is never
    /// an input to this answer.
    ///
    /// On Unix a driver must keep the leader unreaped until `reclaim` returns; once
    /// reaped, its process-group id could be recycled before the ladder signals it.
    pub fn leader(&mut self) -> LeaderState {
        if self.leader_reaped {
            return LeaderState::AlreadyReaped;
        }
        match self.leader.try_wait() {
            Ok(Some(status)) => {
                self.leader_reaped = true;
                LeaderState::Exited(status)
            }
            Ok(None) => LeaderState::Alive,
            Err(_) => {
                self.leader_reaped = true;
                LeaderState::AlreadyReaped
            }
        }
    }

    /// Reclaims the whole process group and returns the separate proof facts.
    pub async fn reclaim(mut self, request: ReclaimRequest) -> ReclaimProof {
        let leader_reaped = self.leader_reaped;
        reclaim::run(self.id, Some(&mut self.leader), leader_reaped, request).await
    }
}

impl TreeGuard {
    /// Reclaims the whole process group while the SDK owns the leader handle.
    pub async fn reclaim(self, request: ReclaimRequest) -> ReclaimProof {
        reclaim::run(self.id, None, false, request).await
    }
}
