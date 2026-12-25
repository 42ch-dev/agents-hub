//! Process-tree reclaim checks shared by every driver and catalog path.

use std::borrow::Borrow;

use super::{Cleanup, ReclaimProof, TreeExit};
use crate::{Refusal, Refused};

pub(crate) fn ensure_reclaimed(proof: impl Borrow<ReclaimProof>) -> Result<(), Refused> {
    let proof = proof.borrow();
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Gone, Cleanup::NotNeeded) if proof.pgid.is_none() => Ok(()),
        (TreeExit::Alive { .. }, _) => Err(Refusal::DescendantsAlive.into()),
        _ => Err(Refusal::ReclaimUnverified.into()),
    }
}

pub(crate) fn classify_reclaim(proof: ReclaimProof, cause: Refused) -> Refused {
    match ensure_reclaimed(&proof) {
        Ok(()) => cause,
        Err(reclaim) => {
            let prompt_dispatched = cause.prompt_dispatched;
            Refused {
                source: Some(Box::new(cause)),
                prompt_dispatched,
                ..reclaim
            }
        }
    }
}
