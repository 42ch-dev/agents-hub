//! Process-tree reclaim checks shared by every driver and catalog path.

use std::borrow::Borrow;
use std::future::Future;
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::Notify;

use super::{Cleanup, ReclaimBudget, ReclaimProof, TreeExit};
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

#[cfg_attr(
    not(any(
        feature = "acp",
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )),
    allow(dead_code)
)]
struct ReclaimState {
    proof: Option<ReclaimProof>,
    claimed: bool,
}

/// Single-flight background reclaim coordinator for one session.
///
/// The first caller to [`claim`](Self::claim) starts the reclaim future in a
/// detached task so cancelling a caller's future does not cancel reclaim;
/// every caller waits on the shared proof cache.
#[cfg_attr(
    not(any(
        feature = "acp",
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )),
    allow(dead_code)
)]
pub(crate) struct ReclaimCoordinator {
    state: StdMutex<ReclaimState>,
    notify: Notify,
    #[cfg_attr(not(feature = "claude"), allow(dead_code))]
    budget: ReclaimBudget,
}

#[cfg_attr(
    not(any(
        feature = "acp",
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )),
    allow(dead_code)
)]
impl ReclaimCoordinator {
    pub(crate) fn new() -> Arc<Self> {
        Self::with_budget(Self::default_budget())
    }

    pub(crate) fn with_budget(budget: ReclaimBudget) -> Arc<Self> {
        Arc::new(Self {
            state: StdMutex::new(ReclaimState {
                proof: None,
                claimed: false,
            }),
            notify: Notify::new(),
            budget,
        })
    }

    pub(crate) fn default_budget() -> ReclaimBudget {
        ReclaimBudget::default()
    }

    #[cfg_attr(not(feature = "claude"), allow(dead_code))]
    pub(crate) fn budget(&self) -> ReclaimBudget {
        self.budget
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ReclaimState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn proof(&self) -> Option<ReclaimProof> {
        self.lock().proof.clone()
    }

    pub(crate) fn claimed(&self) -> bool {
        self.lock().claimed
    }

    /// Atomically claims the single reclaim slot and spawns `reclaim` if it wins.
    pub(crate) fn claim(
        self: &Arc<Self>,
        reclaim: impl Future<Output = ReclaimProof> + Send + 'static,
    ) -> bool {
        {
            let mut state = self.lock();
            if state.claimed || state.proof.is_some() {
                return false;
            }
            state.claimed = true;
        }
        let coordinator = Arc::clone(self);
        tokio::spawn(async move {
            let proof = reclaim.await;
            coordinator.complete(proof);
        });
        true
    }

    fn complete(&self, proof: ReclaimProof) {
        let mut state = self.lock();
        state.proof = Some(proof);
        state.claimed = true;
        drop(state);
        self.notify.notify_waiters();
    }

    /// Waits for the shared proof without losing a fast-completion wakeup.
    pub(crate) async fn wait(&self) -> ReclaimProof {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            let _enabled = notified.as_mut().enable();
            if let Some(proof) = self.proof() {
                return proof;
            }
            notified.await;
        }
    }

    /// Clears proof and claim state so a later round can reclaim again.
    #[cfg_attr(
        not(any(feature = "claude", feature = "omp-structured-shot")),
        allow(dead_code)
    )]
    pub(crate) fn reset(&self) {
        let mut state = self.lock();
        state.proof = None;
        state.claimed = false;
    }

    /// Classifies the cached proof with the shared reclaim rules.
    #[cfg_attr(not(feature = "pi-rpc"), allow(dead_code))]
    pub(crate) fn ensure_reclaimed(&self) -> Result<(), Refused> {
        match self.proof() {
            Some(proof) => ensure_reclaimed(&proof),
            None => {
                Err(Refused::from(Refusal::ReclaimUnverified).with_stage(FailureStage::Reclaim))
            }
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
    fn coordinator_default_budget_reuses_reclaim_budget_default() {
        use crate::supervise::ReclaimBudget;

        assert_eq!(
            ReclaimCoordinator::default_budget(),
            ReclaimBudget::default()
        );
        let custom = ReclaimBudget {
            term_grace: std::time::Duration::from_millis(5),
            kill_grace: std::time::Duration::from_millis(7),
            poll: std::time::Duration::from_millis(1),
        };
        let coordinator = ReclaimCoordinator::with_budget(custom);
        assert_eq!(coordinator.budget(), custom);
    }

    #[tokio::test]
    async fn coordinator_concurrent_close_callers_get_the_same_proof_and_run_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use tokio::sync::{Barrier, Notify};

        let coordinator = ReclaimCoordinator::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Notify::new());
        let barrier = Arc::new(Barrier::new(8));
        let expected = proof(TreeExit::Gone, done());
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let coordinator = Arc::clone(&coordinator);
            let runs = Arc::clone(&runs);
            let gate = Arc::clone(&gate);
            let barrier = Arc::clone(&barrier);
            let expected = expected.clone();
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                let runs_for_reclaim = Arc::clone(&runs);
                let won = coordinator.claim(async move {
                    runs_for_reclaim.fetch_add(1, Ordering::SeqCst);
                    gate.notified().await;
                    expected
                });
                (won, coordinator.wait().await)
            }));
        }
        while !coordinator.claimed() {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        gate.notify_waiters();
        let mut winners = 0;
        for task in tasks {
            let (won, proof) = task.await.expect("close caller");
            if won {
                winners += 1;
            }
            assert_eq!(proof, expected);
        }
        assert_eq!(winners, 1, "exactly one caller wins the reclaim claim");
        assert_eq!(runs.load(Ordering::SeqCst), 1, "reclaim must run once");
        assert!(!coordinator.claim(async { panic!("cached proof must not reclaim again") }));
    }

    #[tokio::test]
    async fn coordinator_cancel_after_claim_then_retry_returns_cached_proof() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use tokio::sync::Notify;

        let coordinator = ReclaimCoordinator::new();
        let gate = Arc::new(Notify::new());
        let runs = Arc::new(AtomicUsize::new(0));
        let expected = proof(TreeExit::Gone, done());
        let gate_for_reclaim = Arc::clone(&gate);
        let runs_for_reclaim = Arc::clone(&runs);
        let expected_for_reclaim = expected.clone();
        assert!(coordinator.claim(async move {
            runs_for_reclaim.fetch_add(1, Ordering::SeqCst);
            gate_for_reclaim.notified().await;
            expected_for_reclaim
        }));

        // Simulate a caller whose close() future is cancelled after claiming.
        let cancelled =
            tokio::time::timeout(std::time::Duration::from_millis(1), coordinator.wait()).await;
        assert!(cancelled.is_err(), "first waiter should be cancelled");
        gate.notify_waiters();
        let proof = tokio::time::timeout(std::time::Duration::from_secs(1), coordinator.wait())
            .await
            .expect("retry must not hang");
        assert_eq!(proof, expected);
        assert_eq!(
            runs.load(Ordering::SeqCst),
            1,
            "cancelled caller still ran once"
        );
        assert!(!coordinator.claim(async { panic!("retry must use the cached proof") }));
    }

    #[tokio::test]
    async fn coordinator_fast_completion_before_wait_does_not_lose_the_wakeup() {
        let coordinator = ReclaimCoordinator::new();
        let expected = proof(TreeExit::ZombiesOnly, done());
        let expected_for_reclaim = expected.clone();
        assert!(coordinator.claim(async move { expected_for_reclaim }));
        while coordinator.proof().is_none() {
            tokio::task::yield_now().await;
        }
        let proof = tokio::time::timeout(std::time::Duration::from_secs(1), coordinator.wait())
            .await
            .expect("cached proof wait must not hang");
        assert_eq!(proof, expected);
        assert!(coordinator.ensure_reclaimed().is_ok());
    }

    #[tokio::test]
    async fn coordinator_failed_proof_retry_returns_cached_error_without_rerunning() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let coordinator = ReclaimCoordinator::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let alive = proof(
            TreeExit::Alive {
                survivors: vec![Survivor::new(4242, 4241, "/bin/sleep")],
            },
            failed(),
        );
        let runs_for_reclaim = Arc::clone(&runs);
        let alive_for_reclaim = alive.clone();
        assert!(coordinator.claim(async move {
            runs_for_reclaim.fetch_add(1, Ordering::SeqCst);
            alive_for_reclaim
        }));
        let first = coordinator.wait().await;
        assert_eq!(first, alive);
        assert_eq!(
            coordinator
                .ensure_reclaimed()
                .expect_err("alive proof must stay a refusal")
                .code,
            Refusal::DescendantsAlive
        );
        assert!(!coordinator.claim(async { panic!("failed proof must not rerun") }));
        assert_eq!(coordinator.wait().await, alive);
        assert_eq!(
            coordinator
                .ensure_reclaimed()
                .expect_err("cached failed proof still refuses")
                .code,
            Refusal::DescendantsAlive
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn coordinator_reset_allows_a_second_reclaim_round() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let coordinator = ReclaimCoordinator::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let first = proof(TreeExit::Gone, done());
        let second = proof(TreeExit::ZombiesOnly, done());
        let runs_for_first = Arc::clone(&runs);
        let first_for_reclaim = first.clone();
        assert!(coordinator.claim(async move {
            runs_for_first.fetch_add(1, Ordering::SeqCst);
            first_for_reclaim
        }));
        assert_eq!(coordinator.wait().await, first);
        coordinator.reset();
        assert!(coordinator.proof().is_none());
        assert!(!coordinator.claimed());
        let runs_for_second = Arc::clone(&runs);
        let second_for_reclaim = second.clone();
        assert!(coordinator.claim(async move {
            runs_for_second.fetch_add(1, Ordering::SeqCst);
            second_for_reclaim
        }));
        assert_eq!(coordinator.wait().await, second);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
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
