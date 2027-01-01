//! Host-owned child-tree spawn and process-group supervision.

pub(crate) mod env;
mod lifecycle;
mod proof;
mod reclaim;
pub use reclaim::enable_child_subreaper;
mod request;
mod spawn;
mod tree;
#[cfg(windows)]
pub(crate) mod win32_job;

pub(crate) use lifecycle::classify_reclaim;
pub(crate) use lifecycle::ensure_reclaimed;
#[allow(unused_imports)]
pub(crate) use lifecycle::ReclaimCoordinator;
pub(crate) use proof::aggregate_reclaim_proofs;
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

#[cfg(all(test, windows))]
#[path = "tests/reclaim_windows.rs"]
mod reclaim_windows_integration_tests;
