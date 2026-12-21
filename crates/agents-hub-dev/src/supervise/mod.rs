//! Development-only access to the kernel's process-tree implementation.
//!
//! The unpublished test harnesses share the exact kernel source rather than
//! keeping a second reclaim implementation. Proof values remain kernel types.

pub use agents_hub::{
    AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimProof, ReclaimReason, Survivor,
    TreeExit,
};

#[path = "../../../agents-hub/src/supervise/spawn.rs"]
mod spawn;
#[path = "../../../agents-hub/src/supervise/reclaim.rs"]
mod reclaim;
#[path = "../../../agents-hub/src/supervise/tree.rs"]
mod tree;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclaimBudget {
    pub term_grace: std::time::Duration,
    pub kill_grace: std::time::Duration,
    pub poll: std::time::Duration,
}

impl Default for ReclaimBudget {
    fn default() -> Self {
        Self {
            term_grace: std::time::Duration::from_secs(2),
            kill_grace: std::time::Duration::from_millis(500),
            poll: std::time::Duration::from_millis(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclaimRequest {
    pub reason: agents_hub::ReclaimReason,
    pub abort: agents_hub::AbortObservation,
    pub budget: ReclaimBudget,
}

pub use spawn::{SpawnSpec, StdioMode, detached_command};
pub use tree::{LeaderState, ProcessTree, SpawnedTree, Supervisor, TreeGuard, TreeId, TreeStdio};
