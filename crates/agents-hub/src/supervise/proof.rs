//! Public facts reported by process-tree reclaim.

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
#[non_exhaustive]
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
    /// Nothing was spawned, so no cleanup was needed.
    NotNeeded,
}

/// The four separate facts of one reclaim, plus the request identity and group.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
    /// (`Alive`, then `Unverified`). A `Shutdown` proof with `Gone` or `ZombiesOnly`
    /// is `Reclaimed` when cleanup is `Done`, or when cleanup is `NotNeeded` for a
    /// never-spawned tree (`pgid: None` and `Gone`); failed, skipped or inconsistent
    /// cleanup is `Unverified`. Survivors stay in `tree_exit` under every class.
    pub fn class(&self) -> ReclaimClass {
        match self.reason {
            ReclaimReason::Cancelled => ReclaimClass::Cancelled,
            ReclaimReason::Timeout => ReclaimClass::Timeout,
            ReclaimReason::Shutdown => match &self.tree_exit {
                TreeExit::Alive { .. } => ReclaimClass::DescendantsAlive,
                TreeExit::Unverified => ReclaimClass::Unverified,
                TreeExit::Gone | TreeExit::ZombiesOnly => match self.cleanup {
                    Cleanup::Done { .. } => ReclaimClass::Reclaimed,
                    Cleanup::NotNeeded
                        if self.pgid.is_none() && matches!(self.tree_exit, TreeExit::Gone) =>
                    {
                        ReclaimClass::Reclaimed
                    }
                    Cleanup::Failed { .. } | Cleanup::Skipped | Cleanup::NotNeeded => {
                        ReclaimClass::Unverified
                    }
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shutdown(tree_exit: TreeExit, cleanup: Cleanup) -> ReclaimProof {
        ReclaimProof::new(
            Some(4241),
            ReclaimReason::Shutdown,
            LeaderExit::Exited,
            tree_exit,
            AbortObservation::NotRequested,
            cleanup,
        )
    }

    #[test]
    fn shutdown_cleanup_failed_or_skipped_is_unverified() {
        for tree_exit in [TreeExit::Gone, TreeExit::ZombiesOnly] {
            let failed = shutdown(
                tree_exit.clone(),
                Cleanup::Failed {
                    detail: "cleanup failed".to_string(),
                },
            );
            assert_eq!(failed.class(), ReclaimClass::Unverified);

            let skipped = shutdown(tree_exit, Cleanup::Skipped);
            assert_eq!(skipped.class(), ReclaimClass::Unverified);
        }
    }

    #[test]
    fn shutdown_cleanup_done_remains_reclaimed() {
        let done = shutdown(
            TreeExit::Gone,
            Cleanup::Done {
                escalated_to_kill: false,
            },
        );
        assert_eq!(done.class(), ReclaimClass::Reclaimed);
    }

    #[test]
    fn shutdown_not_needed_is_reclaimed_only_for_never_spawned_gone_tree() {
        let never_spawned = ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::NotObserved,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::NotNeeded,
        );
        assert_eq!(never_spawned.class(), ReclaimClass::Reclaimed);

        for inconsistent in [
            ReclaimProof::new(
                Some(4241),
                ReclaimReason::Shutdown,
                LeaderExit::NotObserved,
                TreeExit::Gone,
                AbortObservation::NotRequested,
                Cleanup::NotNeeded,
            ),
            ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::NotObserved,
                TreeExit::ZombiesOnly,
                AbortObservation::NotRequested,
                Cleanup::NotNeeded,
            ),
            ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                LeaderExit::NotObserved,
                TreeExit::Unverified,
                AbortObservation::NotRequested,
                Cleanup::NotNeeded,
            ),
        ] {
            assert_eq!(inconsistent.class(), ReclaimClass::Unverified);
        }
    }

    #[test]
    fn shutdown_live_tree_remains_descendants_alive() {
        let alive = shutdown(
            TreeExit::Alive {
                survivors: vec![Survivor::new(4242, 4241, "/bin/sleep")],
            },
            Cleanup::Failed {
                detail: "live members remain".to_string(),
            },
        );
        assert_eq!(alive.class(), ReclaimClass::DescendantsAlive);
    }
}
