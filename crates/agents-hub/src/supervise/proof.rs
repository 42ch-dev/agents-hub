//! Public facts reported by process-tree reclaim.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Why the tree is being reclaimed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReclaimReason {
    /// The caller cancelled the session.
    Cancelled,
    /// The operation deadline elapsed.
    Timeout,
    /// The session is shutting down.
    Shutdown,
}

/// The abort is an observation the caller hands in; the supervisor never infers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AbortObservation {
    /// No abort was requested.
    NotRequested,
    /// An abort was requested by the caller.
    Requested,
    /// The abort was observed to complete.
    Observed,
}

/// What the caller asks the supervisor to reclaim and what it observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclaimRequest {
    /// Reason recorded on the proof.
    pub reason: ReclaimReason,
    /// Abort observation handed in by the caller.
    pub abort: AbortObservation,
    /// Grace and polling budget for the ladder.
    pub budget: ReclaimBudget,
}

/// Grace and polling budget for the TERM-then-KILL ladder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclaimBudget {
    /// Time to wait for group exit after SIGTERM.
    pub term_grace: Duration,
    /// Time to wait for group exit after SIGKILL.
    pub kill_grace: Duration,
    /// Interval between group state polls.
    pub poll: Duration,
}

impl Default for ReclaimBudget {
    fn default() -> Self {
        Self {
            term_grace: Duration::from_secs(2),
            kill_grace: Duration::from_millis(500),
            poll: Duration::from_millis(1),
        }
    }
}

/// Fact 1: the leader process itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LeaderExit {
    /// The leader could not be observed (or was still alive).
    NotObserved,
    /// The leader exited and was reaped during reclaim.
    Exited,
    /// The leader was already gone before reclaim observed it.
    Gone,
}

/// A live member of the reclaimed process group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Survivor {
    /// Process id of the survivor.
    pub pid: u32,
    /// Parent process id reported by the native process enumeration.
    pub ppid: u32,
    /// Executable name or path reported by the native process enumeration.
    pub comm: String,
}

impl Survivor {
    /// Creates one survivor observation.
    #[must_use]
    pub fn new(pid: u32, ppid: u32, comm: impl Into<String>) -> Self {
        Self {
            pid,
            ppid,
            comm: comm.into(),
        }
    }
}

/// Fact 2: every descendant in the process group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
#[non_exhaustive]
pub enum TreeExit {
    /// No member of the group remains.
    Gone,
    /// Only unreaped zombies remain; counts as gone.
    ZombiesOnly,
    /// Live members remain; evidence is kept.
    Alive {
        /// Live members observed at the end of reclaim.
        survivors: Vec<Survivor>,
    },
    /// The platform cannot prove the tree exit.
    Unverified,
}

/// Fact 4: the cleanup result of the ladder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
#[non_exhaustive]
pub enum Cleanup {
    /// Cleanup finished; `escalated_to_kill` records whether SIGKILL was needed.
    Done {
        /// Whether the ladder had to escalate from SIGTERM to SIGKILL.
        escalated_to_kill: bool,
    },
    /// Cleanup could not be completed or proven.
    Failed {
        /// Deterministic reason cleanup failed.
        detail: String,
    },
    /// Cleanup was skipped.
    Skipped,
}

/// The four separate facts of one reclaim, plus the request identity and group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReclaimProof {
    /// Process group id targeted by the ladder on Unix; `None` on Windows.
    pub pgid: Option<u32>,
    /// Reason handed in by the caller.
    pub reason: ReclaimReason,
    /// Fact 1: leader exit.
    pub leader_exit: LeaderExit,
    /// Fact 2: tree exit.
    pub tree_exit: TreeExit,
    /// Fact 3: handed-in abort observation.
    pub abort: AbortObservation,
    /// Fact 4: cleanup result.
    pub cleanup: Cleanup,
}

/// The refusal-facing classification derived from a proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReclaimClass {
    /// The tree was reclaimed.
    Reclaimed,
    /// Reclaim ran for a cancellation.
    Cancelled,
    /// Reclaim ran for a timeout.
    Timeout,
    /// Descendants survived reclaim.
    DescendantsAlive,
    /// Reclaim could not be proven.
    Unverified,
}

impl ReclaimProof {
    /// Creates a reclaim proof from its four observations.
    #[must_use]
    pub fn new(
        pgid: Option<u32>,
        reason: ReclaimReason,
        leader_exit: LeaderExit,
        tree_exit: TreeExit,
        abort: AbortObservation,
        cleanup: Cleanup,
    ) -> Self {
        Self {
            pgid,
            reason,
            leader_exit,
            tree_exit,
            abort,
            cleanup,
        }
    }

    /// Classification order: reason (`Cancelled`, then `Timeout`), then tree state
    /// (`Alive`, then `Unverified`), otherwise `Reclaimed`. Survivors stay in
    /// `tree_exit` under every class.
    pub fn class(&self) -> ReclaimClass {
        match self.reason {
            ReclaimReason::Cancelled => ReclaimClass::Cancelled,
            ReclaimReason::Timeout => ReclaimClass::Timeout,
            ReclaimReason::Shutdown => match &self.tree_exit {
                TreeExit::Alive { .. } => ReclaimClass::DescendantsAlive,
                TreeExit::Unverified => ReclaimClass::Unverified,
                TreeExit::Gone | TreeExit::ZombiesOnly => ReclaimClass::Reclaimed,
            },
        }
    }
}
