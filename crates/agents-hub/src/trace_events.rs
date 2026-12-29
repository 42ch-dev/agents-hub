//! Feature-gated sanitized lifecycle spans and events.
//!
//! Every emitted field is drawn from closed sets: manifest entry ids, binding
//! ids, profile/stage/refusal/reclaim literals, and numeric durations. Prompts,
//! env values, paths, tokens and raw stderr never enter this module.

use std::time::{Duration, Instant};

use crate::{FailureStage, ReclaimClass, Refusal, SessionProfile};

/// Session trace context attached to a hub-bounded session.
#[derive(Clone)]
pub(crate) struct SessionTrace {
    pub(crate) entry_id: Option<String>,
    pub(crate) binding: String,
    pub(crate) profile: SessionProfile,
}

/// Literal recorded in a sanitized field when the step had no value.
const NONE: &str = "none";

/// Starts a lifecycle timer; `duration_ms` is the only time value emitted.
pub(crate) fn timer() -> Instant {
    Instant::now()
}

/// Emits the outcome event for one lifecycle step with the fixed field set.
#[allow(
    clippy::too_many_arguments,
    reason = "closed sanitized lifecycle field set"
)]
pub(crate) fn emit(
    operation: &'static str,
    entry_id: Option<&str>,
    binding: Option<&str>,
    profile: Option<SessionProfile>,
    stage: Option<FailureStage>,
    duration: Duration,
    refusal: Option<&Refusal>,
    reclaim: Option<ReclaimClass>,
) {
    let duration_ms = duration.as_millis().min(u64::MAX as u128) as u64;
    let profile = profile.as_ref().map(SessionProfile::as_str).unwrap_or(NONE);
    let stage = stage.as_ref().map(FailureStage::as_str).unwrap_or(NONE);
    let refusal_code = refusal.map(Refusal::as_str).unwrap_or(NONE);
    let reclaim_class = reclaim.map(reclaim_class).unwrap_or(NONE);
    tracing::info!(
        target: "agents_hub",
        operation = operation,
        entry_id = entry_id.unwrap_or(NONE),
        binding = binding.unwrap_or(NONE),
        profile = profile,
        stage = stage,
        duration_ms = duration_ms,
        refusal_code = refusal_code,
        reclaim_class = reclaim_class,
    );
}

/// Returns the stable snake_case literal for a reclaim class.
fn reclaim_class(class: ReclaimClass) -> &'static str {
    match class {
        ReclaimClass::Reclaimed => "reclaimed",
        ReclaimClass::Cancelled => "cancelled",
        ReclaimClass::Timeout => "timeout",
        ReclaimClass::DescendantsAlive => "descendants_alive",
        ReclaimClass::Unverified => "unverified",
    }
}
