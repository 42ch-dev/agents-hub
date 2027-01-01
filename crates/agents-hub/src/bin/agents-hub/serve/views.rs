//! Sanitized JSON views aligned with the Native Shell DTO semantics.

use agents_hub::{
    AbortObservation, Adaptation, Capabilities, CapabilitySupportSet, Cleanup, DriverId,
    LeaderExit, ModelCatalog, ModelInfo, ProbeReport, ProfileBindingAdaptation,
    PureReasoningSupport, ReclaimClass, ReclaimProof, ReclaimReason, StructuredShotSupport,
    TreeExit,
};
use serde_json::{Value, json};

/// Projects runtime capabilities into the DTO boolean shape.
pub fn capability_view(capabilities: Capabilities) -> Value {
    json!({
        "streaming": capabilities.streaming,
        "cancel": capabilities.cancel,
        "permissionPolicy": capabilities.permission_policy,
        "mcpInjection": capabilities.mcp_injection,
        "resume": capabilities.resume,
    })
}

/// Projects per-capability support levels.
pub fn capability_support_view(support: CapabilitySupportSet) -> Value {
    json!({
        "streaming": support.streaming.as_str(),
        "cancel": support.cancel.as_str(),
        "permissionPolicy": support.permission_policy.as_str(),
        "mcpInjection": support.mcp_injection.as_str(),
        "resume": support.resume.as_str(),
    })
}

/// Projects PureReasoning-scoped support levels.
pub fn pure_reasoning_view(support: PureReasoningSupport) -> Value {
    json!({
        "zeroToolSeal": support.zero_tool_seal.as_str(),
        "destinationAttestation": support.destination_attestation.as_str(),
    })
}

/// Projects StructuredShot-scoped support levels.
pub fn structured_shot_view(support: StructuredShotSupport) -> Value {
    json!({"outputSchema": support.output_schema.as_str()})
}

/// Projects one `(binding, profile)` adaptation row without host details.
pub fn profile_binding_view(row: &ProfileBindingAdaptation) -> Value {
    // Every field is destructured explicitly. The trailing `..` is required
    // because the kernel record is `#[non_exhaustive]` across crates; a new
    // field must still be added to this projection.
    let ProfileBindingAdaptation {
        binding,
        profile,
        status,
        reason,
        driver,
        support,
        supports_model_selection,
        supports_model_provider,
        supports_reasoning_effort,
        supports_service_tier,
        supports_multimodal,
        supports_steering,
        supports_sandbox_policy,
        supports_instructions,
        supports_persist_session,
        supports_max_turns,
        supports_session_env,
        supports_set_model,
        supports_interactive_approval,
        pure_reasoning_support,
        structured_shot_support,
        host_auth,
        ..
    } = row;
    json!({
        "binding": binding,
        "profile": profile.as_str(),
        "status": status.as_str(),
        "reason": reason.as_str(),
        "driver": driver.map(driver_literal),
        "capabilities": capability_view(support.to_capabilities()),
        "supportsModelSelection": supports_model_selection,
        "supportsModelProvider": supports_model_provider,
        "supportsReasoningEffort": supports_reasoning_effort,
        "supportsServiceTier": supports_service_tier,
        "supportsMultimodal": supports_multimodal,
        "supportsSteering": supports_steering,
        "supportsSandboxPolicy": supports_sandbox_policy,
        "supportsInstructions": supports_instructions,
        "supportsPersistSession": supports_persist_session,
        "supportsMaxTurns": supports_max_turns,
        "supportsSessionEnv": supports_session_env,
        "supportsSetModel": supports_set_model,
        "supportsInteractiveApproval": supports_interactive_approval,
        "support": capability_support_view(*support),
        "pureReasoningSupport": pure_reasoning_view(*pure_reasoning_support),
        "structuredShotSupport": structured_shot_view(*structured_shot_support),
        "hostAuth": host_auth.as_str(),
    })
}

/// Projects one manifest entry adaptation verdict.
pub fn adaptation_view(adaptation: &Adaptation) -> Value {
    json!({
        "entry": adaptation.entry,
        "status": adaptation.status.as_str(),
        "reason": adaptation.reason.as_str(),
        "supportedProfiles": adaptation.supported_profiles.iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
        "profileBindings": adaptation.profile_bindings.iter().map(profile_binding_view).collect::<Vec<_>>(),
        "catalogAvailable": adaptation.catalog_available,
        "catalogSource": adaptation.catalog_source.map(|source| source.as_str()),
        "catalogTier": adaptation.catalog_tier.as_str(),
        "catalogReason": adaptation.catalog_reason.map(|reason| reason.as_str()),
    })
}

/// Projects one negotiated handshake report with an opaque runtime view.
pub fn probe_view(report: &ProbeReport, runtime: Value) -> Value {
    json!({
        "runtime": runtime,
        "driver": driver_literal(report.driver),
        "profile": report.profile.as_str(),
        "negotiated": capability_view(report.negotiated),
        "support": capability_support_view(report.support),
        "supportedProfiles": report.supported_profiles.iter().map(|profile| profile.as_str()).collect::<Vec<_>>(),
        "pureReasoningSupport": pure_reasoning_view(report.pure_reasoning_support),
        "structuredShotSupport": structured_shot_view(report.structured_shot_support),
        "hostAuth": report.host_auth.as_str(),
        "handshakeMs": report.handshake.as_secs_f64() * 1000.0,
    })
}

/// Projects one model entry.
pub fn model_view(model: &ModelInfo) -> Value {
    json!({
        "modelId": model.model_id,
        "provider": model.provider,
        "api": model.api,
        "baseUrl": model.base_url,
        "displayName": model.display_name,
        "description": model.description,
        "isDefault": model.is_default,
        "contextWindow": model.context_window,
        "maxOutputTokens": model.max_output_tokens,
        "capabilities": model.capabilities,
        "inputModalities": model.input_modalities,
        "reasoningEfforts": model.reasoning_efforts,
        "defaultReasoningEffort": model.default_reasoning_effort,
        "serviceTiers": model.service_tiers,
        "upgrade": model.upgrade,
    })
}

/// Projects a sanitized runtime model catalog.
pub fn model_catalog_view(catalog: ModelCatalog) -> Value {
    let catalog = catalog.sanitized();
    json!({
        "providers": catalog.providers.iter().map(|provider| json!({
            "id": provider.id,
            "models": provider.models.iter().map(model_view).collect::<Vec<_>>(),
            "kind": provider.kind.as_str(),
            "displayName": provider.display_name,
            "providerType": provider.provider_type,
            "baseUrl": provider.base_url,
            "isDefault": provider.is_default,
            "canEdit": provider.can_edit,
        })).collect::<Vec<_>>(),
        "source": catalog.source.as_str(),
        "customizable": catalog.customizable,
        "readonlyReason": catalog.readonly_reason,
        "harnessId": catalog.harness_id,
        "defaultProvider": catalog.default_provider,
        "defaultModel": catalog.default_model,
        "droppedCount": catalog.dropped_count,
    })
}

/// Projects reclaim facts without process names, ids or group identities.
pub fn reclaim_view(proof: &ReclaimProof) -> Value {
    let survivors = match &proof.tree_exit {
        TreeExit::Alive { survivors } => survivors.len(),
        _ => 0,
    };
    let (cleanup, escalated_to_kill) = match &proof.cleanup {
        Cleanup::Done { escalated_to_kill } => ("done", *escalated_to_kill),
        Cleanup::Failed { .. } => ("failed", false),
        Cleanup::NotNeeded => ("not_needed", false),
        _ => ("failed", false),
    };
    json!({
        "reason": reclaim_reason_literal(proof.reason),
        "leaderExit": leader_exit_literal(proof.leader_exit),
        "treeExit": tree_exit_literal(&proof.tree_exit),
        "survivors": survivors,
        "abort": abort_literal(proof.abort),
        "cleanup": cleanup,
        "escalatedToKill": escalated_to_kill,
        "class": reclaim_class_literal(proof.class()),
    })
}

fn driver_literal(driver: DriverId) -> &'static str {
    match driver {
        DriverId::Acp => "acp",
        DriverId::Claude => "claude",
        DriverId::Codex => "codex",
        DriverId::Dsh => "dsh",
        DriverId::OmpRpc => "omp_rpc",
        DriverId::OmpStructuredShot => "omp_structured_shot",
        DriverId::PiRpc => "pi_rpc",
        _ => "unknown",
    }
}

fn reclaim_reason_literal(reason: ReclaimReason) -> &'static str {
    match reason {
        ReclaimReason::Cancelled => "cancelled",
        ReclaimReason::Timeout => "timeout",
        ReclaimReason::Shutdown => "shutdown",
        _ => "shutdown",
    }
}

fn leader_exit_literal(exit: LeaderExit) -> &'static str {
    match exit {
        LeaderExit::NotObserved => "not_observed",
        LeaderExit::Exited => "exited",
        LeaderExit::Gone => "gone",
        _ => "not_observed",
    }
}

fn tree_exit_literal(exit: &TreeExit) -> &'static str {
    match exit {
        TreeExit::Gone => "gone",
        TreeExit::ZombiesOnly => "zombies_only",
        TreeExit::Alive { .. } => "alive",
        TreeExit::Unverified => "unverified",
        _ => "unverified",
    }
}

fn abort_literal(abort: AbortObservation) -> &'static str {
    match abort {
        AbortObservation::NotRequested => "not_requested",
        AbortObservation::Requested => "requested",
        _ => "not_requested",
    }
}

fn reclaim_class_literal(class: ReclaimClass) -> &'static str {
    match class {
        ReclaimClass::Reclaimed => "reclaimed",
        ReclaimClass::Cancelled => "cancelled",
        ReclaimClass::Timeout => "timeout",
        ReclaimClass::DescendantsAlive => "descendants_alive",
        ReclaimClass::Unverified => "unverified",
        _ => "unverified",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agents_hub::{
        AdaptationReason, AdaptationStatus, CapabilitySupport, HostAuthStatus, SessionProfile,
    };

    fn row(driver: Option<DriverId>, persist_session: bool) -> ProfileBindingAdaptation {
        let (status, reason) = if driver.is_some() {
            (AdaptationStatus::Ready, AdaptationReason::None)
        } else {
            (
                AdaptationStatus::Unadapted,
                AdaptationReason::DriverNotRegistered,
            )
        };
        ProfileBindingAdaptation::new(
            "agentic".to_owned(),
            SessionProfile::Agentic,
            status,
            reason,
            driver,
            CapabilitySupportSet::all(CapabilitySupport::Unobserved),
            false,
            false,
            false,
            false,
            false,
            false,
            PureReasoningSupport::all(CapabilitySupport::Unobserved),
            StructuredShotSupport::all(CapabilitySupport::Unobserved),
            HostAuthStatus::Unobserved,
        )
        .with_supports_persist_session(persist_session)
    }

    #[test]
    fn profile_binding_view_projects_persist_session_and_unregistered_driver() {
        let enabled = profile_binding_view(&row(Some(DriverId::Acp), true));
        assert_eq!(enabled["driver"], json!("acp"));
        assert_eq!(enabled["supportsPersistSession"], json!(true));

        let disabled = profile_binding_view(&row(Some(DriverId::Acp), false));
        assert_eq!(disabled["driver"], json!("acp"));
        assert_eq!(disabled["supportsPersistSession"], json!(false));

        let unregistered = profile_binding_view(&row(None, false));
        assert_eq!(unregistered["driver"], Value::Null);
        assert_eq!(unregistered["status"], json!("unadapted"));
        assert_eq!(unregistered["reason"], json!("driver_not_registered"));
        assert_eq!(unregistered["supportsPersistSession"], json!(false));
    }
}
