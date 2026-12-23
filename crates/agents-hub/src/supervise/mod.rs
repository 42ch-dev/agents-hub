//! Host-owned child-tree spawn and process-group supervision.

pub(crate) mod env;
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
mod lifecycle;
mod proof;
mod reclaim;
mod request;
mod spawn;
mod tree;
// Wired into Windows tree ownership once the spawn/reclaim integration lands.
#[cfg(windows)]
#[allow(dead_code)]
pub(crate) mod win32_job;

#[cfg(any(feature = "acp", feature = "codex"))]
pub(crate) use lifecycle::classify_reclaim;
#[cfg(any(
    feature = "acp",
    feature = "claude",
    feature = "codex",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
pub(crate) use lifecycle::ensure_reclaimed;
pub use proof::{
    AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimProof, ReclaimReason, Survivor,
    TreeExit,
};
pub(crate) use request::{ReclaimBudget, ReclaimRequest};
pub(crate) use spawn::{SpawnSpec, StdioMode};
#[cfg(any(
    feature = "acp",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
pub(crate) use tree::ProcessTree;
#[cfg(any(feature = "omp-structured-shot", test))]
pub(crate) use tree::SpawnedTree;
#[cfg(any(feature = "claude", feature = "codex"))]
pub(crate) use tree::TreeGuard;
#[cfg(any(feature = "acp", feature = "omp-structured-shot"))]
pub(crate) use tree::TreeStdio;
pub(crate) use tree::{LeaderState, Supervisor, TreeId};

#[cfg(all(test, unix))]
#[path = "tests/reclaim.rs"]
mod reclaim_integration_tests;
