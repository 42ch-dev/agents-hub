//! Reclaim request and budget types shared with non-published test harnesses.

use std::time::Duration;

use super::{AbortObservation, ReclaimReason};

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
            poll: Duration::from_millis(10),
        }
    }
}
