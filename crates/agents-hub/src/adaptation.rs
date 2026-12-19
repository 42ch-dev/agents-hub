//! Honest adaptation classification for manifest entries.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::discovery::Discovered;
use crate::hub::AgentsHub;
use crate::manifest::Manifest;
use crate::{
    CapabilitySupport, CapabilitySupportSet, PureReasoningSupport, SessionProfile, Transport,
};

/// How far a manifest entry can be adapted on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdaptationStatus {
    /// The driver serves the entry.
    Ready,
    /// A driver exists but the runtime is unavailable or unregistered.
    Unadapted,
    /// Discovery could not produce a trustworthy runtime verdict.
    ProbeFailed,
}

impl AdaptationStatus {
    /// Every adaptation status in declaration order.
    pub const ALL: &'static [Self] = &[Self::Ready, Self::Unadapted, Self::ProbeFailed];

    /// Returns the stable snake_case literal for this status.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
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
}

impl AdaptationReason {
    /// Every adaptation reason in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::NotInstalled,
        Self::DriverNotRegistered,
        Self::UntrustedFile,
        Self::DiscoveryProbeFailed,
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
    /// Driver support levels, or all `Unobserved` when no driver is registered.
    pub support: CapabilitySupportSet,
    /// Declared session profiles, or empty when no driver is registered.
    pub supported_profiles: Vec<SessionProfile>,
    /// PureReasoning-scoped support, or all `Unobserved` when no driver is registered.
    pub pure_reasoning_support: PureReasoningSupport,
}

fn verdict_rank(discovered: &Discovered) -> u8 {
    match discovered {
        Discovered::Verified(_) => 3,
        Discovered::UntrustedFile(_) => 2,
        Discovered::ProbeFailed(_) => 1,
        Discovered::NotInstalled => 0,
    }
}

/// Collapses per-spelling discovery verdicts into one verdict per manifest entry.
/// Precedence is `Verified > UntrustedFile > ProbeFailed > NotInstalled`; ties keep
/// the first verdict.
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
                    if verdict_rank(discovered) > verdict_rank(current) {
                        *current = discovered.clone();
                    }
                })
                .or_insert_with(|| discovered.clone());
        }
    }
    verdicts
}

/// Classifies one manifest entry with first-match-wins precedence:
/// probe failure, untrusted file, missing driver, not installed, else ready.
#[must_use]
pub fn classify(
    entry_id: &str,
    transport: &Transport,
    discovered: &Discovered,
    hub: &AgentsHub,
) -> Adaptation {
    let driver = hub.driver(transport).ok();
    let support = driver.as_ref().map_or_else(
        || CapabilitySupportSet::all(CapabilitySupport::Unobserved),
        |driver| driver.support(),
    );
    let supported_profiles = driver
        .as_ref()
        .map_or_else(Vec::new, |driver| driver.supported_profiles());
    let pure_reasoning_support = driver.as_ref().map_or_else(
        || PureReasoningSupport::all(CapabilitySupport::Unobserved),
        |driver| driver.pure_reasoning_support(),
    );
    let verdict = |status, reason| Adaptation {
        entry: entry_id.to_owned(),
        status,
        reason,
        support,
        supported_profiles: supported_profiles.clone(),
        pure_reasoning_support,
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
    if driver.is_none() {
        return verdict(
            AdaptationStatus::Unadapted,
            AdaptationReason::DriverNotRegistered,
        );
    }
    if matches!(discovered, Discovered::NotInstalled) {
        return verdict(AdaptationStatus::Unadapted, AdaptationReason::NotInstalled);
    }
    verdict(AdaptationStatus::Ready, AdaptationReason::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuntimeHandle;
    use crate::manifest::Entry;

    fn test_manifest() -> Manifest {
        Manifest {
            version: 1,
            entries: vec![Entry {
                id: "tool".to_owned(),
                display_name: None,
                command: Some("tool".to_owned()),
                aliases: vec!["tool-alias".to_owned()],
                transport: Transport::Acp { args: Vec::new() },
                probe: None,
            }],
        }
    }

    fn verdict(rank: u8) -> Discovered {
        match rank {
            3 => Discovered::Verified(RuntimeHandle::mint()),
            2 => Discovered::UntrustedFile("untrusted".to_owned()),
            1 => Discovered::ProbeFailed("failed".to_owned()),
            _ => Discovered::NotInstalled,
        }
    }

    #[test]
    fn collapse_prefers_higher_rank_for_every_pair_in_both_orders() {
        let manifest = test_manifest();
        for first_rank in 0..=3 {
            for second_rank in 0..=3 {
                for spellings in [["tool", "tool-alias"], ["tool-alias", "tool"]] {
                    let first = verdict(first_rank);
                    let second = verdict(second_rank);
                    let expected = if first_rank >= second_rank {
                        first.clone()
                    } else {
                        second.clone()
                    };
                    let candidates = vec![
                        (spellings[0].to_owned(), first),
                        (spellings[1].to_owned(), second),
                    ];
                    assert_eq!(
                        collapse_verdicts(&manifest, &candidates).get("tool"),
                        Some(&expected),
                        "pair {first_rank}/{second_rank} in order {}",
                        spellings[0]
                    );
                }
            }
        }
    }

    #[test]
    fn collapse_keeps_first_verdict_on_a_tie() {
        let manifest = test_manifest();
        let candidates = vec![
            (
                "tool".to_owned(),
                Discovered::UntrustedFile("first".to_owned()),
            ),
            (
                "tool-alias".to_owned(),
                Discovered::UntrustedFile("second".to_owned()),
            ),
        ];
        assert_eq!(
            collapse_verdicts(&manifest, &candidates).get("tool"),
            Some(&Discovered::UntrustedFile("first".to_owned()))
        );
    }
}
