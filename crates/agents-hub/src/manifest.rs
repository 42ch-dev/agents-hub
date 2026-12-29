//! Declarative headless harness manifests and per-field overrides.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{CatalogSource, ProviderKind, SessionProfile, Transport};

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
    /// Official project homepage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Short hint for authenticating the harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_hint: Option<String>,
    /// Short hint for installing the harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_hint: Option<String>,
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
    /// Ordered declarative CLI recipes tried in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipes: Vec<CliRecipe>,
}

/// One ordered declarative CLI catalog recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub struct CliRecipe {
    /// Arguments appended to the verified executable.
    pub args: Vec<String>,
    /// Parser for the command output.
    pub parser: CatalogParser,
    /// Provider kind produced by this recipe.
    #[serde(default)]
    pub provider_kind: ProviderKind,
    /// Lowercased stderr markers classifying host authentication failure.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth_error_markers: Vec<String>,
}

/// Output parser for a declarative CLI catalog recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CatalogParser {
    /// JSON object with `providers` and `models` maps.
    JsonProviderModels,
    /// One `provider/model` or `provider/vendor/model` per line.
    LinesSlash,
    /// One model id per non-blank line.
    FlatModelLines,
    /// `<id><TAB><display name>` per line.
    TsvModelDisplay,
    /// `<id> - <display name> [(current, default)]` per line.
    DashModelDisplay,
    /// Column-aligned `pi` list-models table.
    PiListModels,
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

impl CliRecipe {
    /// Creates one declarative CLI recipe with default provider kind and markers.
    #[must_use]
    pub fn new(args: Vec<String>, parser: CatalogParser) -> Self {
        Self {
            args,
            parser,
            provider_kind: ProviderKind::Real,
            auth_error_markers: Vec::new(),
        }
    }

    /// Replaces the provider kind produced by this recipe.
    #[must_use]
    pub fn with_provider_kind(mut self, provider_kind: ProviderKind) -> Self {
        self.provider_kind = provider_kind;
        self
    }

    /// Replaces the stderr markers that classify host authentication failure.
    #[must_use]
    pub fn with_auth_error_markers(mut self, auth_error_markers: Vec<String>) -> Self {
        self.auth_error_markers = auth_error_markers;
        self
    }
}

impl CatalogBinding {
    /// Creates one host-level catalog binding.
    #[must_use]
    pub fn new(binding: String, source: CatalogSource) -> Self {
        Self {
            binding,
            source,
            recipes: Vec::new(),
        }
    }

    /// Replaces the ordered declarative CLI recipes.
    #[must_use]
    pub fn with_recipes(mut self, recipes: Vec<CliRecipe>) -> Self {
        self.recipes = recipes;
        self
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
    /// A catalog binding declares an invalid declarative CLI recipe.
    #[error("catalog recipe for entry `{entry}` is invalid: {reason}")]
    InvalidCatalogRecipe { entry: String, reason: String },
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

fn validate_catalog_recipes(
    entry: &str,
    catalog: Option<&CatalogBinding>,
) -> Result<(), ManifestError> {
    let Some(catalog) = catalog else {
        return Ok(());
    };
    let invalid = |reason: String| ManifestError::InvalidCatalogRecipe {
        entry: entry.to_owned(),
        reason,
    };
    if catalog.source == CatalogSource::CliRecipe && catalog.recipes.is_empty() {
        return Err(invalid(
            "cli_recipe requires at least one recipe".to_owned(),
        ));
    }
    if matches!(
        catalog.source,
        CatalogSource::KimiProviderList | CatalogSource::OpencodeModels
    ) && !catalog.recipes.is_empty()
    {
        return Err(invalid(format!(
            "{} does not accept declarative recipes",
            catalog.source.as_str()
        )));
    }
    for (index, recipe) in catalog.recipes.iter().enumerate() {
        if recipe.args.is_empty() {
            return Err(invalid(format!("recipe {index} has no args")));
        }
        for arg in &recipe.args {
            if arg.is_empty() || arg.len() > 128 || arg.chars().any(char::is_control) {
                return Err(invalid(format!("recipe {index} has an invalid arg")));
            }
        }
        for marker in &recipe.auth_error_markers {
            if marker.is_empty() || marker.len() > 64 || marker.chars().any(char::is_control) {
                return Err(invalid(format!(
                    "recipe {index} has an invalid auth error marker"
                )));
            }
        }
        match recipe.parser {
            CatalogParser::FlatModelLines
            | CatalogParser::TsvModelDisplay
            | CatalogParser::DashModelDisplay => {
                if recipe.provider_kind != ProviderKind::HostManaged {
                    return Err(invalid(format!(
                        "recipe {index} parser requires host_managed provider_kind"
                    )));
                }
            }
            CatalogParser::JsonProviderModels
            | CatalogParser::LinesSlash
            | CatalogParser::PiListModels => {
                if recipe.provider_kind != ProviderKind::Real {
                    return Err(invalid(format!(
                        "recipe {index} parser requires real provider_kind"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_routes_with(
    entry_id: &str,
    bindings: &[ProfileBinding],
    catalog: Option<&CatalogBinding>,
    require_complete: bool,
) -> Result<(), ManifestError> {
    validate_catalog_recipes(entry_id, catalog)?;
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
    ) -> Self {
        Self {
            id,
            display_name,
            homepage: None,
            login_hint: None,
            install_hint: None,
            command,
            aliases,
            bindings,
            catalog,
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

    /// Replaces the official project homepage.
    #[must_use]
    pub fn with_homepage(mut self, homepage: Option<String>) -> Self {
        self.homepage = homepage;
        self
    }

    /// Replaces the authentication hint.
    #[must_use]
    pub fn with_login_hint(mut self, login_hint: Option<String>) -> Self {
        self.login_hint = login_hint;
        self
    }

    /// Replaces the installation hint.
    #[must_use]
    pub fn with_install_hint(mut self, install_hint: Option<String>) -> Self {
        self.install_hint = install_hint;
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
            homepage: override_.homepage.clone().or_else(|| self.homepage.clone()),
            login_hint: override_
                .login_hint
                .clone()
                .or_else(|| self.login_hint.clone()),
            install_hint: override_
                .install_hint
                .clone()
                .or_else(|| self.install_hint.clone()),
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
    use crate::CatalogSource;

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

    fn catalog_entry(catalog: &str) -> String {
        format!(
            r#"{{"version":2,"entries":[{{"id":"host","command":"host","bindings":[{{"id":"agentic","profiles":["agentic"],"transport":{{"acp":{{"args":[]}}}}}}],"catalog":{catalog}}}]}}"#
        )
    }

    #[test]
    fn declarative_cli_recipes_parse_and_validate() {
        let manifest = Manifest::parse(&catalog_entry(
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[
                {"args":["models"],"parser":"dash_model_display","provider_kind":"host_managed","auth_error_markers":["not logged in"]},
                {"args":["--json"],"parser":"json_provider_models"}
            ]}"#,
        ))
        .expect("valid cli recipes");
        let catalog = manifest.entries[0].catalog.as_ref().expect("catalog");
        assert_eq!(catalog.source, CatalogSource::CliRecipe);
        assert_eq!(catalog.recipes.len(), 2);
        assert_eq!(catalog.recipes[0].provider_kind, ProviderKind::HostManaged);
        assert_eq!(catalog.recipes[0].auth_error_markers, vec!["not logged in"]);
        assert_eq!(catalog.recipes[1].parser, CatalogParser::JsonProviderModels);
        assert_eq!(catalog.recipes[1].provider_kind, ProviderKind::Real);
        assert!(catalog.recipes[1].auth_error_markers.is_empty());
        let encoded = serde_json::to_string(&manifest).expect("serialize manifest");
        let reparsed = Manifest::parse(&encoded).expect("reparse manifest");
        assert_eq!(
            reparsed.entries[0].catalog.as_ref().expect("catalog"),
            catalog
        );

        let fallback = Manifest::parse(&catalog_entry(
            r#"{"binding":"agentic","source":"dsh_dump_config","recipes":[{"args":["--list-models"],"parser":"pi_list_models"}]}"#,
        ))
        .expect("fallback recipes beside a driver source");
        assert_eq!(
            fallback.entries[0]
                .catalog
                .as_ref()
                .expect("catalog")
                .recipes
                .len(),
            1
        );

        let invalid = [
            r#"{"binding":"agentic","source":"cli_recipe"}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[]}"#,
            r#"{"binding":"agentic","source":"kimi_provider_list","recipes":[{"args":["models"],"parser":"lines_slash"}]}"#,
            r#"{"binding":"agentic","source":"opencode_models","recipes":[{"args":["models"],"parser":"lines_slash"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":[],"parser":"lines_slash"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":[""],"parser":"lines_slash"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["a\nb"],"parser":"lines_slash"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["bad_argument_with_more_than_one_hundred_and_twenty_eight_bytes_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"],"parser":"lines_slash"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"lines_slash","auth_error_markers":[""]}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"lines_slash","auth_error_markers":["a\nb"]}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"lines_slash","auth_error_markers":["xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"]}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["--list-models"],"parser":"flat_model_lines"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"tsv_model_display","provider_kind":"real"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"dash_model_display","provider_kind":"real"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"json_provider_models","provider_kind":"host_managed"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"lines_slash","provider_kind":"host_managed"}]}"#,
            r#"{"binding":"agentic","source":"cli_recipe","recipes":[{"args":["models"],"parser":"pi_list_models","provider_kind":"host_managed"}]}"#,
        ];
        for catalog in invalid {
            let error = Manifest::parse(&catalog_entry(catalog))
                .expect_err("invalid recipe must be rejected");
            assert!(
                matches!(&error, ManifestError::InvalidCatalogRecipe { entry, .. } if entry == "host"),
                "catalog {catalog} produced {error:?}"
            );
        }
    }
}
