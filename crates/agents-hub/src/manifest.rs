//! Declarative headless harness manifests and per-field overrides.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{CatalogSource, SessionProfile, Transport};

/// A versioned collection of declarative harness entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Manifest {
    /// Schema version; currently only version 2 is accepted.
    #[serde(default = "version_two")]
    pub version: u32,
    /// Entries in discovery order.
    #[serde(default)]
    pub entries: Vec<Entry>,
}

/// A declarative harness entry, without terminal or interactive state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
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
    /// Execution-profile bindings in manifest order.
    #[serde(default)]
    pub bindings: Vec<ProfileBinding>,
    /// Optional host-level read-only catalog binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<CatalogBinding>,
    /// Shells used for batch discovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
}

/// One ordered profile binding and its transport recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub struct ProfileBinding {
    /// Binding identifier, unique within one host entry.
    pub id: String,
    /// Execution profiles owned by this binding.
    pub profiles: Vec<SessionProfile>,
    /// Headless transport recipe used for these profiles.
    pub transport: Transport,
}

/// A host-level read-only catalog recipe bound to one host binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub struct CatalogBinding {
    /// Binding identifier whose transport launches the catalog recipe.
    pub binding: String,
    /// Closed catalog recipe vocabulary.
    pub source: CatalogSource,
}

/// Shell selection for discovery; empty means all supported shells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub struct Probe {
    /// Shells to probe, in order.
    #[serde(default)]
    pub shells: Vec<ProbeShell>,
}

impl ProfileBinding {
    /// Creates one ordered profile binding.
    #[must_use]
    pub fn new(id: String, profiles: Vec<SessionProfile>, transport: Transport) -> Self {
        Self {
            id,
            profiles,
            transport,
        }
    }

    /// Replaces the binding identifier.
    #[must_use]
    pub fn with_id(mut self, id: String) -> Self {
        self.id = id;
        self
    }

    /// Replaces the bound execution profiles.
    #[must_use]
    pub fn with_profiles(mut self, profiles: Vec<SessionProfile>) -> Self {
        self.profiles = profiles;
        self
    }

    /// Replaces the transport recipe.
    #[must_use]
    pub fn with_transport(mut self, transport: Transport) -> Self {
        self.transport = transport;
        self
    }
}

impl CatalogBinding {
    /// Creates one host-level catalog binding.
    #[must_use]
    pub fn new(binding: String, source: CatalogSource) -> Self {
        Self { binding, source }
    }

    /// Replaces the launch binding identifier.
    #[must_use]
    pub fn with_binding(mut self, binding: String) -> Self {
        self.binding = binding;
        self
    }

    /// Replaces the catalog recipe.
    #[must_use]
    pub fn with_source(mut self, source: CatalogSource) -> Self {
        self.source = source;
        self
    }
}

impl Probe {
    /// Creates explicit discovery shell options.
    #[must_use]
    pub fn new(shells: Vec<ProbeShell>) -> Self {
        Self { shells }
    }

    /// Replaces the discovery shells.
    #[must_use]
    pub fn with_shells(mut self, shells: Vec<ProbeShell>) -> Self {
        self.shells = shells;
        self
    }
}

/// A shell dialect supported by batch discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
#[non_exhaustive]
pub struct Overrides {
    /// User-level overrides.
    pub user: Option<Manifest>,
    /// Application-level overrides, which take precedence over user entries.
    pub app: Option<Manifest>,
}

impl Overrides {
    /// Creates user and application manifest layers.
    #[must_use]
    pub fn new(user: Option<Manifest>, app: Option<Manifest>) -> Self {
        Self { user, app }
    }

    /// Replaces the user-level overrides.
    #[must_use]
    pub fn with_user(mut self, user: Option<Manifest>) -> Self {
        self.user = user;
        self
    }

    /// Replaces the application-level overrides.
    #[must_use]
    pub fn with_app(mut self, app: Option<Manifest>) -> Self {
        self.app = app;
        self
    }
}

/// A manifest validation or override failure.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ManifestError {
    /// A normalized command or alias belongs to multiple entries.
    #[error("alias `{0}` belongs to more than one entry")]
    AmbiguousAlias(String),
    /// Two entries have the same id.
    #[error("duplicate entry id `{0}`")]
    DuplicateId(String),
    /// An entry declares no profile bindings.
    #[error("entry `{0}` has no bindings")]
    EmptyBindings(String),
    /// Two bindings of one host share the same id.
    #[error("duplicate binding id `{0}`")]
    DuplicateBindingId(String),
    /// One binding declares no profiles.
    #[error("binding `{0}` has no profiles")]
    EmptyBindingProfiles(String),
    /// One profile is bound more than once on a host.
    #[error("profile `{0}` is bound more than once")]
    DuplicateProfile(String),
    /// A catalog binding names a binding not declared by the same host.
    #[error("catalog binding `{0}` is not declared by the entry")]
    UnknownCatalogBinding(String),
    /// An override names a different entry id.
    #[error("override entry id `{actual}` does not match `{expected}`")]
    IdMismatch { expected: String, actual: String },
    /// The manifest is malformed or uses an unsupported schema version.
    #[error("{0}")]
    Parse(#[from] serde_json::Error),
}

fn version_two() -> u32 {
    2
}

fn normalize_name(name: &str) -> String {
    name.trim().to_lowercase()
}

pub(crate) fn validate_routes(
    entry_id: &str,
    bindings: &[ProfileBinding],
    catalog: Option<&CatalogBinding>,
) -> Result<(), ManifestError> {
    validate_routes_with(entry_id, bindings, catalog, true)
}

fn validate_routes_with(
    entry_id: &str,
    bindings: &[ProfileBinding],
    catalog: Option<&CatalogBinding>,
    require_complete: bool,
) -> Result<(), ManifestError> {
    if require_complete && bindings.is_empty() {
        return Err(ManifestError::EmptyBindings(entry_id.to_owned()));
    }
    let mut binding_ids = BTreeMap::new();
    for binding in bindings {
        if binding.id.trim().is_empty() {
            return Err(ManifestError::Parse(serde_json::Error::custom(format!(
                "entry `{entry_id}` has a binding with an empty id"
            ))));
        }
        if binding_ids.insert(binding.id.as_str(), ()).is_some() {
            return Err(ManifestError::DuplicateBindingId(binding.id.clone()));
        }
        if binding.profiles.is_empty() {
            return Err(ManifestError::EmptyBindingProfiles(binding.id.clone()));
        }
        let mut profiles: Vec<SessionProfile> = Vec::new();
        for profile in &binding.profiles {
            if profiles.contains(profile) {
                return Err(ManifestError::DuplicateProfile(profile.to_string()));
            }
            profiles.push(*profile);
        }
    }
    if require_complete
        && let Some(catalog) = catalog
        && !binding_ids.contains_key(catalog.binding.as_str())
    {
        return Err(ManifestError::UnknownCatalogBinding(
            catalog.binding.clone(),
        ));
    }
    Ok(())
}

impl Manifest {
    /// Creates a versioned manifest.
    #[must_use]
    pub fn new(version: u32, entries: Vec<Entry>) -> Self {
        Self { version, entries }
    }

    /// Replaces the schema version.
    #[must_use]
    pub fn with_version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// Replaces the manifest entries.
    #[must_use]
    pub fn with_entries(mut self, entries: Vec<Entry>) -> Self {
        self.entries = entries;
        self
    }

    /// Parses JSON and rejects duplicate ids, ambiguous names and invalid routes.
    ///
    /// # Errors
    /// Returns [`ManifestError::Parse`] for malformed JSON or a version other than 2,
    /// and a validation error for duplicate ids, ambiguous names or invalid bindings.
    pub fn parse(json: &str) -> Result<Manifest, ManifestError> {
        let manifest = Self::parse_version_two(json)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parses a user or application override layer for version 2.
    ///
    /// Empty bindings and catalog references are accepted here and enforced by the final
    /// full-host validation inside [`resolve`], while present binding ids and profiles are
    /// validated immediately.
    ///
    /// # Errors
    /// Returns [`ManifestError::Parse`] for malformed JSON or a version other than 2,
    /// and a validation error for duplicate ids, ambiguous names or invalid present bindings.
    pub fn parse_overrides(json: &str) -> Result<Manifest, ManifestError> {
        let manifest = Self::parse_version_two(json)?;
        manifest.validate_overrides()?;
        Ok(manifest)
    }

    fn parse_version_two(json: &str) -> Result<Manifest, ManifestError> {
        let manifest: Self = serde_json::from_str(json)?;
        if manifest.version != 2 {
            return Err(serde_json::Error::custom(format!(
                "unsupported manifest version {}; expected 2",
                manifest.version
            ))
            .into());
        }
        Ok(manifest)
    }

    fn validate(&self) -> Result<(), ManifestError> {
        self.validate_entries(true)
    }

    fn validate_overrides(&self) -> Result<(), ManifestError> {
        self.validate_entries(false)
    }

    fn validate_entries(&self, require_complete_routes: bool) -> Result<(), ManifestError> {
        let mut ids = BTreeMap::new();
        let mut names = BTreeMap::new();
        for entry in &self.entries {
            if ids.insert(&entry.id, ()).is_some() {
                return Err(ManifestError::DuplicateId(entry.id.clone()));
            }
            if let Some(previous) = names.insert(normalize_name(&entry.id), &entry.id)
                && previous != &entry.id
            {
                return Err(ManifestError::AmbiguousAlias(normalize_name(&entry.id)));
            }
            for name in entry.command.iter().chain(&entry.aliases) {
                let name = normalize_name(name);
                if let Some(previous) = names.insert(name.clone(), &entry.id)
                    && previous != &entry.id
                {
                    return Err(ManifestError::AmbiguousAlias(name));
                }
            }
            validate_routes_with(
                &entry.id,
                &entry.bindings,
                entry.catalog.as_ref(),
                require_complete_routes,
            )?;
        }
        Ok(())
    }

    /// Looks up a trimmed, case-insensitive command first, then aliases.
    pub fn normalize(&self, name: &str) -> Option<&Entry> {
        let name = normalize_name(name);
        self.entries
            .iter()
            .find(|entry| {
                entry
                    .command
                    .as_deref()
                    .is_some_and(|command| normalize_name(command) == name)
            })
            .or_else(|| {
                self.entries.iter().find(|entry| {
                    entry
                        .aliases
                        .iter()
                        .any(|alias| normalize_name(alias) == name)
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
    /// Creates one declarative harness entry.
    #[must_use]
    pub fn new(
        id: String,
        display_name: Option<String>,
        command: Option<String>,
        aliases: Vec<String>,
        bindings: Vec<ProfileBinding>,
        catalog: Option<CatalogBinding>,
        probe: Option<Probe>,
    ) -> Self {
        Self {
            id,
            display_name,
            command,
            aliases,
            bindings,
            catalog,
            probe,
        }
    }

    /// Replaces the stable candidate id.
    #[must_use]
    pub fn with_id(mut self, id: String) -> Self {
        self.id = id;
        self
    }

    /// Replaces the human-readable name.
    #[must_use]
    pub fn with_display_name(mut self, display_name: Option<String>) -> Self {
        self.display_name = display_name;
        self
    }

    /// Replaces the executable name.
    #[must_use]
    pub fn with_command(mut self, command: Option<String>) -> Self {
        self.command = command;
        self
    }

    /// Replaces the alternative discovery names.
    #[must_use]
    pub fn with_aliases(mut self, aliases: Vec<String>) -> Self {
        self.aliases = aliases;
        self
    }

    /// Replaces the execution-profile bindings.
    #[must_use]
    pub fn with_bindings(mut self, bindings: Vec<ProfileBinding>) -> Self {
        self.bindings = bindings;
        self
    }

    /// Replaces the host-level catalog binding.
    #[must_use]
    pub fn with_catalog(mut self, catalog: Option<CatalogBinding>) -> Self {
        self.catalog = catalog;
        self
    }

    /// Replaces the discovery probe options.
    #[must_use]
    pub fn with_probe(mut self, probe: Option<Probe>) -> Self {
        self.probe = probe;
        self
    }

    /// Layers set fields from `override_` over this entry.
    ///
    /// `None` options and empty vectors inherit the existing value; the override bindings replace
    /// the existing bindings when non-empty. The ids must match.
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
            command: override_.command.clone().or_else(|| self.command.clone()),
            aliases: if override_.aliases.is_empty() {
                self.aliases.clone()
            } else {
                override_.aliases.clone()
            },
            bindings: if override_.bindings.is_empty() {
                self.bindings.clone()
            } else {
                override_.bindings.clone()
            },
            catalog: override_.catalog.clone().or_else(|| self.catalog.clone()),
            probe: override_.probe.clone().or_else(|| self.probe.clone()),
        })
    }
}

/// Merges user then application entries over built-in entries, field by field.
/// New ids are appended in user then application order.
///
/// # Errors
/// Returns a validation error when the merged manifest has duplicate ids, ambiguous names
/// or invalid bindings.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CatalogSource, SessionProfile, Transport};

    fn acp_binding(id: &str, profiles: &[SessionProfile]) -> ProfileBinding {
        ProfileBinding {
            id: id.to_owned(),
            profiles: profiles.to_vec(),
            transport: Transport::Acp {
                args: vec!["acp".to_owned()],
            },
        }
    }

    fn entry_json(bindings: &str) -> String {
        format!(
            r#"{{"version":2,"entries":[{{"id":"host","command":"host","bindings":{bindings}}}]}}"#
        )
    }

    #[test]
    fn manifest_v2_round_trips_and_validates_routes() {
        let json = r#"{
            "version": 2,
            "entries": [{
                "id": "omp",
                "command": "omp",
                "bindings": [
                    {"id": "acp", "profiles": ["agentic"], "transport": {"acp": {"args": ["--mode", "acp"]}}},
                    {"id": "pure_reasoning", "profiles": ["pure_reasoning"], "transport": {"rpc": {"protocol": "omp-rpc"}}}
                ],
                "catalog": {"binding": "pure_reasoning", "source": "omp_rpc_available_models"}
            }]
        }"#;
        let manifest = Manifest::parse(json).expect("parse v2 manifest");
        assert_eq!(manifest.version, 2);
        let entry = &manifest.entries[0];
        assert_eq!(entry.bindings.len(), 2);
        assert_eq!(entry.bindings[0].profiles, vec![SessionProfile::Agentic]);
        assert_eq!(
            entry.catalog,
            Some(CatalogBinding {
                binding: "pure_reasoning".to_owned(),
                source: CatalogSource::OmpRpcAvailableModels,
            })
        );
        let encoded = serde_json::to_string(&manifest).expect("serialize manifest");
        assert_eq!(Manifest::parse(&encoded).expect("reparse"), manifest);
    }

    #[test]
    fn builtin_harnesses_json_is_v2_with_26_hosts_and_pinned_routes() {
        let manifest = crate::discovery::Discovery::builtin_manifest()
            .expect("built-in manifest parses as v2");
        assert_eq!(manifest.version, 2);
        assert_eq!(manifest.entries.len(), 26);
        let entry = |id: &str| {
            manifest
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap_or_else(|| panic!("missing host {id}"))
        };
        let omp = entry("omp");
        assert_eq!(omp.bindings.len(), 3);
        assert_eq!(omp.bindings[0].id, "acp");
        assert_eq!(omp.bindings[0].profiles, vec![SessionProfile::Agentic]);
        assert_eq!(
            omp.bindings[0].transport,
            Transport::Acp {
                args: vec!["--mode".to_owned(), "acp".to_owned()],
            }
        );
        assert_eq!(omp.bindings[1].id, "pure_reasoning");
        assert_eq!(
            omp.bindings[1].profiles,
            vec![SessionProfile::PureReasoning]
        );
        assert_eq!(
            omp.bindings[1].transport,
            Transport::Rpc {
                protocol: "omp-rpc".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(omp.bindings[2].id, "structured_shot");
        assert_eq!(
            omp.bindings[2].profiles,
            vec![SessionProfile::StructuredShot]
        );
        assert_eq!(
            omp.bindings[2].transport,
            Transport::Headless {
                protocol: "omp-headless".to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            omp.catalog,
            Some(CatalogBinding {
                binding: "pure_reasoning".to_owned(),
                source: CatalogSource::OmpRpcAvailableModels,
            })
        );
        let codex = entry("codex");
        assert_eq!(
            codex.bindings[0].profiles,
            vec![SessionProfile::Agentic, SessionProfile::StructuredShot]
        );
        assert_eq!(
            codex.catalog,
            Some(CatalogBinding {
                binding: "agentic".to_owned(),
                source: CatalogSource::CodexModelList,
            })
        );
        assert!(entry("dsh").catalog.is_none());
        assert_eq!(
            entry("kimi").catalog.as_ref().map(|catalog| catalog.source),
            Some(CatalogSource::KimiProviderList)
        );
        assert_eq!(
            entry("opencode")
                .catalog
                .as_ref()
                .map(|catalog| catalog.source),
            Some(CatalogSource::OpencodeModels)
        );
        assert_eq!(
            entry("pi").bindings[0].transport,
            Transport::Rpc {
                protocol: "pi-rpc".to_owned(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn manifest_rejects_version_one() {
        let error = Manifest::parse(r#"{"version":1,"entries":[]}"#).expect_err("v1 refused");
        assert!(matches!(error, ManifestError::Parse(_)));
    }

    #[test]
    fn manifest_rejects_invalid_binding_routes() {
        for bindings in [
            "[]",
            r#"[{"id":"agentic","profiles":[],"transport":{"acp":{"args":[]}}}]"#,
            r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"a","profiles":["structured_shot"],"transport":{"acp":{"args":[]}}}]"#,
            r#"[{"id":"a","profiles":["agentic","agentic"],"transport":{"acp":{"args":[]}}}]"#,
            r#"[{"id":" ","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]"#,
        ] {
            assert!(
                Manifest::parse(&entry_json(bindings)).is_err(),
                "bindings {bindings} must fail"
            );
        }
        Manifest::parse(&entry_json(
            r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]"#,
        ))
        .expect("valid bindings");
        let multi = Manifest::parse(&entry_json(
            r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"b","profiles":["agentic"],"transport":{"acp":{"args":["--profile","acp"]}}}]"#,
        ))
        .expect("cross-binding duplicate profile parses in order");
        let ids: Vec<&str> = multi.entries[0]
            .bindings
            .iter()
            .map(|binding| binding.id.as_str())
            .collect();
        assert_eq!(ids, vec!["a", "b"]);
        let empty = Manifest::parse(&entry_json("[]")).expect_err("empty bindings");
        assert!(matches!(empty, ManifestError::EmptyBindings(id) if id == "host"));
        let duplicate = Manifest::parse(&entry_json(
            r#"[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},{"id":"a","profiles":["structured_shot"],"transport":{"acp":{"args":[]}}}]"#,
        ))
        .expect_err("duplicate binding id");
        assert!(matches!(duplicate, ManifestError::DuplicateBindingId(id) if id == "a"));
        let empty_profiles = Manifest::parse(&entry_json(
            r#"[{"id":"a","profiles":[],"transport":{"acp":{"args":[]}}}]"#,
        ))
        .expect_err("empty profiles");
        assert!(matches!(empty_profiles, ManifestError::EmptyBindingProfiles(id) if id == "a"));
        let duplicate_profile = Manifest::parse(&entry_json(
            r#"[{"id":"a","profiles":["agentic","agentic"],"transport":{"acp":{"args":[]}}}]"#,
        ))
        .expect_err("intra-binding duplicate profile ownership");
        assert!(
            matches!(duplicate_profile, ManifestError::DuplicateProfile(profile) if profile == "agentic")
        );
        let unknown_catalog = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"host","bindings":[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}}],"catalog":{"binding":"missing","source":"codex_model_list"}}]}"#,
        )
        .expect_err("unknown catalog binding");
        assert!(
            matches!(unknown_catalog, ManifestError::UnknownCatalogBinding(id) if id == "missing")
        );
    }

    #[test]
    fn entry_over_layers_v2_fields() {
        let base = Entry {
            id: "host".to_owned(),
            display_name: Some("Host".to_owned()),
            command: Some("host".to_owned()),
            aliases: vec!["host-alias".to_owned()],
            bindings: vec![acp_binding("agentic", &[SessionProfile::Agentic])],
            catalog: Some(CatalogBinding {
                binding: "agentic".to_owned(),
                source: CatalogSource::KimiProviderList,
            }),
            probe: Some(Probe {
                shells: vec![ProbeShell::Posix],
            }),
        };
        let override_ = Entry {
            id: "host".to_owned(),
            display_name: None,
            command: None,
            aliases: Vec::new(),
            bindings: Vec::new(),
            catalog: None,
            probe: None,
        };
        assert_eq!(base.over(&override_).expect("inherit"), base);

        let replacement_binding = acp_binding("other", &[SessionProfile::StructuredShot]);
        let layered = base
            .over(&Entry {
                id: "host".to_owned(),
                display_name: Some("Override".to_owned()),
                command: Some("host-override".to_owned()),
                aliases: vec!["alias".to_owned()],
                bindings: vec![replacement_binding.clone()],
                catalog: Some(CatalogBinding {
                    binding: "other".to_owned(),
                    source: CatalogSource::CodexModelList,
                }),
                probe: Some(Probe {
                    shells: vec![ProbeShell::Sh],
                }),
            })
            .expect("layer");
        assert_eq!(layered.display_name.as_deref(), Some("Override"));
        assert_eq!(layered.command.as_deref(), Some("host-override"));
        assert_eq!(layered.aliases, vec!["alias"]);
        assert_eq!(layered.bindings, vec![replacement_binding]);
        assert_eq!(
            layered.catalog.as_ref().map(|catalog| catalog.source),
            Some(CatalogSource::CodexModelList)
        );
        assert_eq!(layered.probe.expect("probe").shells, vec![ProbeShell::Sh]);

        let error = base
            .over(&Entry {
                id: "other".to_owned(),
                ..override_
            })
            .expect_err("mismatched ids");
        assert!(matches!(error, ManifestError::IdMismatch { .. }));
    }

    fn base_override_manifest() -> Manifest {
        Manifest::parse(
            r#"{"version":2,"entries":[{
                "id":"host",
                "display_name":"Host",
                "command":"host",
                "bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}],
                "catalog":{"binding":"agentic","source":"codex_model_list"}
            }]}"#,
        )
        .expect("parse base manifest")
    }

    #[test]
    fn parse_overrides_allows_inherited_bindings_and_resolve_enforces_routes() {
        let builtin = base_override_manifest();

        let field_only = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"host","display_name":"Renamed","command":"host-bin"}]}"#,
        )
        .expect("parse field-only override");
        assert!(field_only.entries[0].bindings.is_empty());
        let resolved = resolve(
            &builtin,
            &Overrides {
                user: Some(field_only),
                app: None,
            },
        )
        .expect("resolve field-only override");
        assert_eq!(resolved.entries[0].display_name.as_deref(), Some("Renamed"));
        assert_eq!(resolved.entries[0].command.as_deref(), Some("host-bin"));
        assert_eq!(resolved.entries[0].bindings, builtin.entries[0].bindings);
        assert_eq!(resolved.entries[0].catalog, builtin.entries[0].catalog);

        let catalog_only = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"host","catalog":{"binding":"agentic","source":"codex_model_list"}}]}"#,
        )
        .expect("parse catalog-only override");
        assert!(catalog_only.entries[0].bindings.is_empty());
        let resolved = resolve(
            &builtin,
            &Overrides {
                user: None,
                app: Some(catalog_only),
            },
        )
        .expect("resolve catalog-only override");
        assert_eq!(resolved.entries[0].bindings, builtin.entries[0].bindings);
        assert_eq!(
            resolved.entries[0].catalog,
            Some(CatalogBinding {
                binding: "agentic".to_owned(),
                source: CatalogSource::CodexModelList,
            })
        );

        let explicit_empty = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"host","bindings":[],"display_name":"Inherited"}]}"#,
        )
        .expect("parse explicit empty bindings override");
        let resolved = resolve(
            &builtin,
            &Overrides {
                user: Some(explicit_empty),
                app: None,
            },
        )
        .expect("resolve explicit empty bindings override");
        assert_eq!(
            resolved.entries[0].display_name.as_deref(),
            Some("Inherited")
        );
        assert_eq!(resolved.entries[0].bindings, builtin.entries[0].bindings);

        for json in [
            r#"{"version":2,"entries":[{"id":"standalone"}]}"#,
            r#"{"version":2,"entries":[{"id":"standalone","bindings":[]}]}"#,
        ] {
            let layer = Manifest::parse_overrides(json).expect("parse standalone override");
            let error = resolve(
                &builtin,
                &Overrides {
                    user: Some(layer),
                    app: None,
                },
            )
            .expect_err("standalone host without bindings must fail resolve");
            assert!(matches!(error, ManifestError::EmptyBindings(id) if id == "standalone"));
        }

        let unknown_catalog = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"standalone","bindings":[{"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}}],"catalog":{"binding":"missing","source":"codex_model_list"}}]}"#,
        )
        .expect("catalog binding check deferred");
        let error = resolve(
            &builtin,
            &Overrides {
                user: Some(unknown_catalog),
                app: None,
            },
        )
        .expect_err("unknown catalog binding must fail resolve");
        assert!(matches!(error, ManifestError::UnknownCatalogBinding(id) if id == "missing"));
    }

    #[test]
    fn parse_overrides_validates_version_names_and_present_bindings() {
        let version = Manifest::parse_overrides(r#"{"version":1,"entries":[]}"#)
            .expect_err("version one refused");
        assert!(matches!(version, ManifestError::Parse(_)));

        let duplicate_id =
            Manifest::parse_overrides(r#"{"version":2,"entries":[{"id":"same"},{"id":"same"}]}"#)
                .expect_err("duplicate id refused");
        assert!(matches!(duplicate_id, ManifestError::DuplicateId(id) if id == "same"));

        let ambiguous = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"one","aliases":["shared"]},{"id":"two","command":"SHARED"}]}"#,
        )
        .expect_err("ambiguous alias refused");
        assert!(matches!(ambiguous, ManifestError::AmbiguousAlias(name) if name == "shared"));

        let duplicate_binding = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"host","bindings":[
                {"id":"a","profiles":["agentic"],"transport":{"acp":{"args":[]}}},
                {"id":"a","profiles":["structured_shot"],"transport":{"acp":{"args":[]}}}
            ]}]}"#,
        )
        .expect_err("duplicate binding id refused");
        assert!(matches!(duplicate_binding, ManifestError::DuplicateBindingId(id) if id == "a"));

        let empty_profiles = Manifest::parse_overrides(
            r#"{"version":2,"entries":[{"id":"host","bindings":[{"id":"a","profiles":[],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect_err("empty binding profiles refused");
        assert!(matches!(empty_profiles, ManifestError::EmptyBindingProfiles(id) if id == "a"));
    }
}
