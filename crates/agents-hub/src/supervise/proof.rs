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

impl ReclaimReason {
    /// Returns the snake_case wire literal for this reason.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
            Self::Shutdown => "shutdown",
        }
    }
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
}

impl AbortObservation {
    /// Returns the snake_case wire literal for this observation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NotRequested => "not_requested",
            Self::Requested => "requested",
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

impl LeaderExit {
    /// Returns the snake_case wire literal for this leader observation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NotObserved => "not_observed",
            Self::Exited => "exited",
            Self::Gone => "gone",
        }
    }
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

impl TreeExit {
    /// Returns the snake_case wire literal for this tree observation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Gone => "gone",
            Self::ZombiesOnly => "zombies_only",
            Self::Alive { .. } => "alive",
            Self::Unverified => "unverified",
        }
    }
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
    /// Nothing was spawned, so no cleanup was needed.
    NotNeeded,
}

impl Cleanup {
    /// Returns the snake_case wire literal for this cleanup observation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Done { .. } => "done",
            Self::Failed { .. } => "failed",
            Self::NotNeeded => "not_needed",
        }
    }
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

impl ReclaimClass {
    /// Returns the snake_case wire literal for this reclaim class.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Reclaimed => "reclaimed",
            Self::Cancelled => "cancelled",
            Self::Timeout => "timeout",
            Self::DescendantsAlive => "descendants_alive",
            Self::Unverified => "unverified",
        }
    }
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
    /// never-spawned tree (`pgid: None` and `Gone`); failed or inconsistent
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
                    Cleanup::Failed { .. } | Cleanup::NotNeeded => ReclaimClass::Unverified,
                },
            },
        }
    }
}

/// Aggregates per-session reclaim proofs into one shutdown proof.
///
/// An empty set is a clean never-spawned proof; a single proof is preserved
/// verbatim. Multiple proofs report conservative tree state (any survivor or
/// unverified tree dominates), requested abort if any session requested one,
/// and a failed cleanup if any session failed.
pub(crate) fn aggregate_reclaim_proofs(proofs: &[ReclaimProof]) -> ReclaimProof {
    match proofs {
        [] => ReclaimProof::new(
            None,
            ReclaimReason::Shutdown,
            LeaderExit::NotObserved,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::NotNeeded,
        ),
        [single] => single.clone(),
        many => {
            let mut survivors = Vec::new();
            let mut any_alive = false;
            let mut any_unverified = false;
            let mut any_zombies = false;
            let mut failed = Vec::new();
            let mut escalated = false;
            for proof in many {
                match &proof.tree_exit {
                    TreeExit::Gone => {}
                    TreeExit::ZombiesOnly => any_zombies = true,
                    TreeExit::Alive { survivors: live } => {
                        any_alive = true;
                        survivors.extend(live.iter().cloned());
                    }
                    TreeExit::Unverified => any_unverified = true,
                }
                match &proof.cleanup {
                    Cleanup::Done { escalated_to_kill } => escalated |= *escalated_to_kill,
                    Cleanup::NotNeeded => {}
                    Cleanup::Failed { detail } => failed.push(detail.clone()),
                }
            }
            let tree_exit = if any_alive {
                TreeExit::Alive { survivors }
            } else if any_unverified {
                TreeExit::Unverified
            } else if any_zombies {
                TreeExit::ZombiesOnly
            } else {
                TreeExit::Gone
            };
            let leader_exit = if many
                .iter()
                .any(|proof| proof.leader_exit == LeaderExit::NotObserved)
            {
                LeaderExit::NotObserved
            } else if many
                .iter()
                .any(|proof| proof.leader_exit == LeaderExit::Exited)
            {
                LeaderExit::Exited
            } else {
                LeaderExit::Gone
            };
            let abort = if many
                .iter()
                .any(|proof| proof.abort == AbortObservation::Requested)
            {
                AbortObservation::Requested
            } else {
                AbortObservation::NotRequested
            };
            let cleanup = if failed.is_empty() {
                Cleanup::Done {
                    escalated_to_kill: escalated,
                }
            } else {
                Cleanup::Failed {
                    detail: format!(
                        "{} session(s) failed reclaim: {}",
                        failed.len(),
                        failed.join("; ")
                    ),
                }
            };
            ReclaimProof::new(
                None,
                ReclaimReason::Shutdown,
                leader_exit,
                tree_exit,
                abort,
                cleanup,
            )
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
    fn shutdown_cleanup_failed_is_unverified() {
        for tree_exit in [TreeExit::Gone, TreeExit::ZombiesOnly] {
            let failed = shutdown(
                tree_exit,
                Cleanup::Failed {
                    detail: "cleanup failed".to_string(),
                },
            );
            assert_eq!(failed.class(), ReclaimClass::Unverified);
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

    #[test]
    fn aggregate_keeps_clean_single_and_conservative_multi_proofs() {
        let clean = ReclaimProof::new(
            Some(10),
            ReclaimReason::Shutdown,
            LeaderExit::Exited,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::Done {
                escalated_to_kill: false,
            },
        );
        let empty = super::aggregate_reclaim_proofs(&[]);
        assert_eq!(empty.class(), ReclaimClass::Reclaimed);
        assert_eq!(
            super::aggregate_reclaim_proofs(std::slice::from_ref(&clean)),
            clean
        );

        let zombie = ReclaimProof::new(
            Some(11),
            ReclaimReason::Shutdown,
            LeaderExit::Gone,
            TreeExit::ZombiesOnly,
            AbortObservation::Requested,
            Cleanup::Done {
                escalated_to_kill: true,
            },
        );
        let combined = super::aggregate_reclaim_proofs(&[clean, zombie]);
        assert_eq!(combined.pgid, None);
        assert_eq!(combined.tree_exit, TreeExit::ZombiesOnly);
        assert_eq!(combined.abort, AbortObservation::Requested);
        assert_eq!(
            combined.cleanup,
            Cleanup::Done {
                escalated_to_kill: true
            }
        );
        assert_eq!(combined.class(), ReclaimClass::Reclaimed);

        let alive = ReclaimProof::new(
            Some(12),
            ReclaimReason::Shutdown,
            LeaderExit::NotObserved,
            TreeExit::Alive {
                survivors: vec![Survivor::new(99, 12, "sleep")],
            },
            AbortObservation::NotRequested,
            Cleanup::Failed {
                detail: "live members remain".to_string(),
            },
        );
        let combined = super::aggregate_reclaim_proofs(&[alive]);
        assert_eq!(combined.class(), ReclaimClass::DescendantsAlive);
    }

    #[test]
    fn as_str_matches_wire_literals_for_every_variant() {
        for (reason, expected) in [
            (ReclaimReason::Cancelled, "cancelled"),
            (ReclaimReason::Timeout, "timeout"),
            (ReclaimReason::Shutdown, "shutdown"),
        ] {
            assert_eq!(reason.as_str(), expected);
        }
        for (abort, expected) in [
            (AbortObservation::NotRequested, "not_requested"),
            (AbortObservation::Requested, "requested"),
        ] {
            assert_eq!(abort.as_str(), expected);
        }
        for (leader, expected) in [
            (LeaderExit::NotObserved, "not_observed"),
            (LeaderExit::Exited, "exited"),
            (LeaderExit::Gone, "gone"),
        ] {
            assert_eq!(leader.as_str(), expected);
        }
        for (tree, expected) in [
            (TreeExit::Gone, "gone"),
            (TreeExit::ZombiesOnly, "zombies_only"),
            (
                TreeExit::Alive {
                    survivors: vec![Survivor::new(1, 0, "fixture")],
                },
                "alive",
            ),
            (TreeExit::Unverified, "unverified"),
        ] {
            assert_eq!(tree.as_str(), expected);
        }
        for (cleanup, expected) in [
            (
                Cleanup::Done {
                    escalated_to_kill: true,
                },
                "done",
            ),
            (
                Cleanup::Failed {
                    detail: "fixture".to_owned(),
                },
                "failed",
            ),
            (Cleanup::NotNeeded, "not_needed"),
        ] {
            assert_eq!(cleanup.as_str(), expected);
        }
        for (class, expected) in [
            (ReclaimClass::Reclaimed, "reclaimed"),
            (ReclaimClass::Cancelled, "cancelled"),
            (ReclaimClass::Timeout, "timeout"),
            (ReclaimClass::DescendantsAlive, "descendants_alive"),
            (ReclaimClass::Unverified, "unverified"),
        ] {
            assert_eq!(class.as_str(), expected);
        }
    }
}
