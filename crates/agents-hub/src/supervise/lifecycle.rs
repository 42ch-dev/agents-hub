//! Process-tree reclaim checks shared by every driver and catalog path.

use std::borrow::Borrow;

use super::{Cleanup, ReclaimProof, TreeExit};
use crate::refusal::FailureStage;
use crate::{Refusal, Refused};

pub(crate) fn ensure_reclaimed(proof: impl Borrow<ReclaimProof>) -> Result<(), Refused> {
    let proof = proof.borrow();
    match (&proof.tree_exit, &proof.cleanup) {
        (TreeExit::Gone | TreeExit::ZombiesOnly, Cleanup::Done { .. }) => Ok(()),
        (TreeExit::Gone, Cleanup::NotNeeded) if proof.pgid.is_none() => Ok(()),
        (TreeExit::Alive { .. }, _) => {
            Err(Refused::from(Refusal::DescendantsAlive).with_stage(FailureStage::Reclaim))
        }
        _ => Err(Refused::from(Refusal::ReclaimUnverified).with_stage(FailureStage::Reclaim)),
    }
}

pub(crate) fn classify_reclaim(proof: ReclaimProof, cause: Refused) -> Refused {
    match ensure_reclaimed(&proof) {
        Ok(()) => cause,
        Err(reclaim) => {
            let prompt_dispatched = cause.prompt_dispatched;
            reclaim
                .with_cause(cause)
                .with_prompt_dispatched(prompt_dispatched)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervise::{
        AbortObservation, Cleanup, LeaderExit, ReclaimProof, ReclaimReason, Survivor, TreeExit,
    };

    fn proof(tree_exit: TreeExit, cleanup: Cleanup) -> ReclaimProof {
        ReclaimProof::new(
            Some(4241),
            ReclaimReason::Shutdown,
            LeaderExit::Exited,
            tree_exit,
            AbortObservation::NotRequested,
            cleanup,
        )
    }

    fn done() -> Cleanup {
        Cleanup::Done {
            escalated_to_kill: false,
        }
    }

    fn failed() -> Cleanup {
        Cleanup::Failed {
            detail: "fixture".to_owned(),
        }
    }

    fn primary(code: Refusal) -> Refused {
        Refused {
            code,
            message: "primary".to_owned(),
            source: None,
            prompt_dispatched: true,
        }
    }

    #[test]
    fn ensure_reclaimed_classifies_every_proof_shape() {
        let cases = [
            ("clean gone", proof(TreeExit::Gone, done()), Ok(())),
            (
                "clean zombies",
                proof(TreeExit::ZombiesOnly, done()),
                Ok(()),
            ),
            (
                "never spawned",
                ReclaimProof::new(
                    None,
                    ReclaimReason::Shutdown,
                    LeaderExit::NotObserved,
                    TreeExit::Gone,
                    AbortObservation::NotRequested,
                    Cleanup::NotNeeded,
                ),
                Ok(()),
            ),
            (
                "inconsistent not-needed",
                ReclaimProof::new(
                    Some(4241),
                    ReclaimReason::Shutdown,
                    LeaderExit::NotObserved,
                    TreeExit::Gone,
                    AbortObservation::NotRequested,
                    Cleanup::NotNeeded,
                ),
                Err(Refusal::ReclaimUnverified),
            ),
            (
                "alive tree",
                proof(
                    TreeExit::Alive {
                        survivors: vec![Survivor::new(4242, 4241, "/bin/sleep")],
                    },
                    failed(),
                ),
                Err(Refusal::DescendantsAlive),
            ),
            (
                "unverified tree",
                proof(TreeExit::Unverified, failed()),
                Err(Refusal::ReclaimUnverified),
            ),
        ];
        for (case, proof, expected) in cases {
            match expected {
                Ok(()) => assert!(ensure_reclaimed(&proof).is_ok(), "{case}"),
                Err(code) => assert_eq!(
                    ensure_reclaimed(&proof).expect_err(case).code,
                    code,
                    "{case}"
                ),
            }
        }
    }

    #[test]
    fn classify_reclaim_keeps_clean_cause_and_retains_failed_primary() {
        let clean = classify_reclaim(
            proof(TreeExit::Gone, done()),
            primary(Refusal::ProtocolError),
        );
        assert_eq!(clean.code, Refusal::ProtocolError);
        assert_eq!(clean.message, "primary");
        assert!(clean.source.is_none());
        assert!(clean.prompt_dispatched);

        for (case, proof, expected) in [
            (
                "alive",
                proof(
                    TreeExit::Alive {
                        survivors: vec![Survivor::new(4242, 4241, "/bin/sleep")],
                    },
                    failed(),
                ),
                Refusal::DescendantsAlive,
            ),
            (
                "unverified",
                proof(TreeExit::Unverified, failed()),
                Refusal::ReclaimUnverified,
            ),
        ] {
            for cause in [
                Refusal::SpawnFailed,
                Refusal::ProtocolError,
                Refusal::Timeout,
            ] {
                let error = classify_reclaim(
                    proof.clone(),
                    primary(cause).with_stage(FailureStage::Initialize),
                );
                assert_eq!(error.code, expected, "{case}/{cause:?}");
                assert_eq!(
                    error.stage(),
                    Some(FailureStage::Reclaim),
                    "{case}/{cause:?}"
                );
                let chained = std::error::Error::source(&error)
                    .and_then(std::error::Error::source)
                    .and_then(|source| source.downcast_ref::<Refused>())
                    .expect("original cause chained under reclaim diagnostic");
                assert_eq!(chained.code, cause, "{case}/{cause:?}");
                assert_eq!(
                    chained.stage(),
                    Some(FailureStage::Initialize),
                    "{case}/{cause:?}"
                );
                assert!(error.prompt_dispatched, "{case}/{cause:?}");
            }
        }
    }
}
