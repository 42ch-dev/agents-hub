//! Process-tree reclaim checks shared by native drivers.

use agents_hub_core::supervise::{Cleanup, ReclaimProof, TreeExit};
use agents_hub_core::{Refusal, Refused};

pub(crate) fn ensure_reclaimed(proof: &ReclaimProof) -> Result<(), Refused> {
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Alive { .. }, _) => Err(Refusal::DescendantsAlive.into()),
        _ => Err(Refusal::ReclaimUnverified.into()),
    }
}
