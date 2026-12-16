//! Declarative headless harness manifests and per-field overrides.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde::de::Error as _;
use thiserror::Error;

use crate::Transport;

/// A versioned collection of declarative harness entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Schema version; currently only version 1 is accepted.
    #[serde(default = "version_one")]
    pub version: u32,
    /// Entries in discovery order.
    #[serde(default)]
    pub entries: Vec<Entry>,
}

/// A declarative harness entry, without terminal or interactive state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Entry {
    /// Stable candidate id.
    pub id: String,
    /// Human-readable name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Executable name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Alternative names accepted by discovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Headless transport recipe; absent means detection-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    /// Shells used for batch discovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
}

/// Shell selection for discovery; empty means all supported shells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct Probe {
    /// Shells to probe, in order.
    #[serde(default)]
    pub shells: Vec<ProbeShell>,
}

/// A shell dialect supported by batch discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeShell {
    /// POSIX shell syntax.
    Posix,
    /// Fish shell syntax.
    Fish,
    /// The system `/bin/sh` fallback.
    Sh,
}

/// User and application manifests layered over built-in entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    /// User-level overrides.
    pub user: Option<Manifest>,
    /// Application-level overrides, which take precedence over user entries.
    pub app: Option<Manifest>,
}

/// A manifest validation or override failure.
#[derive(Debug, Error)]
pub enum ManifestError {
    /// A normalized command or alias belongs to multiple entries.
    #[error("alias `{0}` belongs to more than one entry")]
    AmbiguousAlias(String),
    /// Two entries have the same id.
    #[error("duplicate entry id `{0}`")]
    DuplicateId(String),
    /// An override names a different entry id.
    #[error("override entry id `{actual}` does not match `{expected}`")]
    IdMismatch { expected: String, actual: String },
    /// The manifest is malformed or uses an unsupported schema version.
    #[error("{0}")]
    Parse(#[from] serde_json::Error),
}

fn version_one() -> u32 {
    1
}

fn normalize_name(name: &str) -> String {
    name.trim().to_lowercase()
}

impl Manifest {
    /// Parses JSON and rejects duplicate ids and ambiguous command/alias names.
    ///
    /// # Errors
    /// Returns [`ManifestError::Parse`] for malformed JSON or a version other than 1,
    /// and a validation error for duplicate ids or ambiguous names.
    pub fn parse(json: &str) -> Result<Manifest, ManifestError> {
        let manifest: Self = serde_json::from_str(json).map_err(|error| {
            if error.to_string().contains("duplicate entry id") {
                return ManifestError::DuplicateId(
                    error.to_string().trim_matches('"').to_string(),
                );
            }
            if error.to_string().contains("belongs to more than one entry") {
                return ManifestError::AmbiguousAlias(
                    error.to_string().trim_matches('"').to_string(),
                );
            }
            ManifestError::Parse(error)
        })?;
        if manifest.version != 1 {
            return Err(serde_json::Error::custom(format!(
                "unsupported manifest version {}; expected 1",
                manifest.version
            ))
            .into());
        }
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), ManifestError> {
        let mut ids = BTreeMap::new();
        let mut names = BTreeMap::new();
        for entry in &self.entries {
            if ids.insert(&entry.id, ()).is_some() {
                return Err(ManifestError::DuplicateId(entry.id.clone()));
            }
            for name in entry.command.iter().chain(&entry.aliases) {
                let name = normalize_name(name);
                if let Some(previous) = names.insert(name.clone(), &entry.id) {
                    if previous != &entry.id {
                        return Err(ManifestError::AmbiguousAlias(name));
                    }
                }
            }
        }
        Ok(())
    }

    /// Looks up a trimmed, case-insensitive command first, then aliases.
    pub fn normalize(&self, name: &str) -> Option<&Entry> {
        let name = normalize_name(name);
        self.entries
            .iter()
            .find(|entry| {
                entry.command.as_deref().is_some_and(|command| normalize_name(command) == name)
            })
            .or_else(|| {
                self.entries.iter().find(|entry| {
                    entry.aliases.iter().any(|alias| normalize_name(alias) == name)
                })
            })
    }

    /// Returns every executable command and alias paired with its entry id.
    pub fn probe_commands(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .flat_map(|entry| {
                entry
                    .command
                    .iter()
                    .chain(&entry.aliases)
                    .map(move |command| (entry.id.clone(), command.clone()))
            })
            .collect()
    }
}

impl Entry {
    /// Layers set fields from `override_` over this entry.
    ///
    /// `None` options and empty vectors inherit the existing value. The ids must match.
    ///
    /// # Errors
    /// Returns [`ManifestError::IdMismatch`] when the override names another entry.
    ///
    /// Pattern source: `herdr-app/src/programs.rs` (Apache-2.0), re-implemented.
    pub fn over(&self, override_: &Entry) -> Result<Entry, ManifestError> {
        if self.id != override_.id {
            return Err(ManifestError::IdMismatch {
                expected: self.id.clone(),
                actual: override_.id.clone(),
            });
        }
        Ok(Entry {
            id: self.id.clone(),
            display_name: override_
                .display_name
                .clone()
                .or_else(|| self.display_name.clone()),
            command: override_
                .command
                .clone()
                .or_else(|| self.command.clone()),
            aliases: if override_.aliases.is_empty() {
                self.aliases.clone()
            } else {
                override_.aliases.clone()
            },
            transport: override_
                .transport
                .clone()
                .or_else(|| self.transport.clone()),
            probe: override_.probe.clone().or_else(|| self.probe.clone()),
        })
    }
}

/// Merges user then application entries over built-in entries, field by field.
/// New ids are appended in user then application order.
///
/// # Errors
/// Returns a validation error when the merged manifest has duplicate ids or ambiguous names.
pub fn resolve(builtin: &Manifest, overrides: &Overrides) -> Result<Manifest, ManifestError> {
    let mut resolved = builtin.clone();
    for layer in [&overrides.user, &overrides.app].into_iter().flatten() {
        for override_ in &layer.entries {
            if let Some(entry) = resolved
                .entries
                .iter_mut()
                .find(|entry| entry.id == override_.id)
            {
                *entry = entry.over(override_)?;
            } else {
                resolved.entries.push(override_.clone());
            }
        }
    }
    resolved.validate()?;
    Ok(resolved)
}
