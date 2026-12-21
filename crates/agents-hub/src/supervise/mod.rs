//! Host-owned child-tree spawn and process-group supervision.

pub(crate) mod env;
mod lifecycle;
mod proof;
mod reclaim;
mod request;
mod spawn;
mod tree;

pub use proof::{
    AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimProof, ReclaimReason, Survivor,
    TreeExit,
};
pub(crate) use lifecycle::{classify_reclaim, ensure_reclaimed};
pub(crate) use request::{ReclaimBudget, ReclaimRequest};
pub(crate) use spawn::{SpawnSpec, StdioMode};
pub(crate) use tree::{LeaderState, ProcessTree, SpawnedTree, Supervisor, TreeGuard, TreeId, TreeStdio};

#[cfg(all(test, unix))]
#[path = "tests/reclaim.rs"]
mod reclaim_integration_tests;
