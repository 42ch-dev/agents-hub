//! Process-tree reclaim checks shared by native drivers.

use crate::supervise::{Cleanup, ReclaimProof, TreeExit};
use crate::{Refusal, Refused};

pub(crate) fn ensure_reclaimed(proof: &ReclaimProof) -> Result<(), Refused> {
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Alive { .. }, _) => Err(Refusal::DescendantsAlive.into()),
        _ => Err(Refusal::ReclaimUnverified.into()),
    }
}

pub(crate) fn classify_reclaim(proof: ReclaimProof, cause: Refused) -> Refused {
    match ensure_reclaimed(&proof) {
        Ok(()) => cause,
        Err(reclaim) => Refused {
            source: Some(Box::new(cause)),
            ..reclaim
        },
    }
}
