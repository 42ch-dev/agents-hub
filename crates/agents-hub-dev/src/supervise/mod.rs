//! Development-only access to the kernel's process-tree implementation.
//!
//! The unpublished test harnesses share the exact kernel source rather than
//! keeping a second reclaim implementation. Proof values remain kernel types.

// The shared kernel sources use the kernel crate's feature cfgs, which are not
// declared on this unpublished development crate.
#![allow(unexpected_cfgs)]

pub use agents_hub::{
    AbortObservation, Cleanup, LeaderExit, ReclaimClass, ReclaimProof, ReclaimReason, Survivor,
    TreeExit,
};

#[path = "../../../agents-hub/src/supervise/reclaim.rs"]
mod reclaim;
#[path = "../../../agents-hub/src/supervise/request.rs"]
mod request;
#[path = "../../../agents-hub/src/supervise/spawn.rs"]
mod spawn;
#[path = "../../../agents-hub/src/supervise/tree.rs"]
mod tree;
#[cfg(windows)]
#[path = "../../../agents-hub/src/supervise/win32_job.rs"]
mod win32_job;

pub use reclaim::enable_child_subreaper;
pub use request::{ReclaimBudget, ReclaimRequest};
pub use spawn::{SpawnSpec, StdioMode, detached_command};
pub use tree::{LeaderState, ProcessTree, SpawnedTree, Supervisor, TreeGuard, TreeId, TreeStdio};
