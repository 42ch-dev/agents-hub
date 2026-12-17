//! Honest adaptation classification for manifest entries.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::discovery::Discovered;
use crate::hub::AgentsHub;
use crate::manifest::Manifest;
use crate::{Capabilities, Transport};

/// How far a manifest entry can be adapted on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdaptationStatus {
    /// The driver serves the entry and routes permission decisions.
    Ready,
    /// The driver runs the entry without routing JS permission callbacks.
    Partial,
    /// A driver exists but the runtime is unavailable or unregistered.
    Unadapted,
    /// Discovery could not produce a trustworthy runtime verdict.
    ProbeFailed,
}

impl AdaptationStatus {
    /// Every adaptation status in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Ready,
        Self::Partial,
        Self::Unadapted,
        Self::ProbeFailed,
    ];

    /// Returns the stable snake_case literal for this status.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Partial => "partial",
            Self::Unadapted => "unadapted",
            Self::ProbeFailed => "probe_failed",
        }
    }
}

/// Why a manifest entry has its adaptation status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdaptationReason {
    /// No restriction applies.
    None,
    /// Discovery did not report the entry's command.
    NotInstalled,
    /// No registered driver serves the entry's transport.
    DriverNotRegistered,
    /// Discovery found a file that failed trust checks.
    UntrustedFile,
    /// Discovery could not obtain a clean probe batch.
    DiscoveryProbeFailed,
    /// The driver does not route JS permission callbacks.
    JsPermissionCallbacksUnsupported,
}

impl AdaptationReason {
    /// Every adaptation reason in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::NotInstalled,
        Self::DriverNotRegistered,
        Self::UntrustedFile,
        Self::DiscoveryProbeFailed,
        Self::JsPermissionCallbacksUnsupported,
    ];

    /// Returns the stable snake_case literal for this reason.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::NotInstalled => "not_installed",
            Self::DriverNotRegistered => "driver_not_registered",
            Self::UntrustedFile => "untrusted_file",
            Self::DiscoveryProbeFailed => "discovery_probe_failed",
            Self::JsPermissionCallbacksUnsupported => "js_permission_callbacks_unsupported",
        }
    }
}

/// The adaptation verdict for one manifest entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adaptation {
    /// Manifest entry identifier.
    pub entry: String,
    /// Adaptation status.
    pub status: AdaptationStatus,
    /// Stable machine-readable reason.
    pub reason: AdaptationReason,
}

/// Collapses per-spelling discovery verdicts into one verdict per manifest entry.
/// A verified alias outranks any non-verified verdict for the same entry.
#[must_use]
pub fn collapse_verdicts(
    manifest: &Manifest,
    candidates: &[(String, Discovered)],
) -> BTreeMap<String, Discovered> {
    let mut verdicts: BTreeMap<String, Discovered> = BTreeMap::new();
    for (command, discovered) in candidates {
        if let Some(entry) = manifest.normalize(command) {
            verdicts
                .entry(entry.id.clone())
                .and_modify(|current| {
                    if matches!(discovered, Discovered::Verified(_)) {
                        *current = discovered.clone();
                    }
                })
                .or_insert_with(|| discovered.clone());
        }
    }
    verdicts
}

/// Classifies one manifest entry with first-match-wins precedence:
/// probe failure, untrusted file, missing driver, not installed, permission policy ready, else partial.
#[must_use]
pub fn classify(
    entry_id: &str,
    transport: &Transport,
    discovered: &Discovered,
    hub: &AgentsHub,
    correction: &dyn Fn(Capabilities) -> Capabilities,
) -> Adaptation {
    let verdict = |status, reason| Adaptation {
        entry: entry_id.to_owned(),
        status,
        reason,
    };
    if matches!(discovered, Discovered::ProbeFailed(_)) {
        return verdict(
            AdaptationStatus::ProbeFailed,
            AdaptationReason::DiscoveryProbeFailed,
        );
    }
    if matches!(discovered, Discovered::UntrustedFile(_)) {
        return verdict(
            AdaptationStatus::ProbeFailed,
            AdaptationReason::UntrustedFile,
        );
    }
    let Ok(driver) = hub.driver(transport) else {
        return verdict(
            AdaptationStatus::Unadapted,
            AdaptationReason::DriverNotRegistered,
        );
    };
    if matches!(discovered, Discovered::NotInstalled) {
        return verdict(AdaptationStatus::Unadapted, AdaptationReason::NotInstalled);
    }
    if correction(driver.declared()).permission_policy {
        verdict(AdaptationStatus::Ready, AdaptationReason::None)
    } else {
        verdict(
            AdaptationStatus::Partial,
            AdaptationReason::JsPermissionCallbacksUnsupported,
        )
    }
}
