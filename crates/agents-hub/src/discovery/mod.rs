//! Layered runtime discovery over declarative manifests and opaque handles.

mod path_enrichment;
mod probe;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub use path_enrichment::PathEnrichment;
pub use probe::{BatchProbe, ProbeEnv, ProbeFailure, ProbeShell, ShellAnswer};

use crate::manifest::{Entry, Manifest};
use crate::supervise::Supervisor;
use crate::{RuntimeHandle, RuntimeRegistry, VerifiedRuntime};

/// The verdict for one manifest command or alias.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Discovered {
    /// A verified executable registered in the kernel.
    Verified(RuntimeHandle),
    /// The batch was clean but did not report this name.
    NotInstalled,
    /// No clean probe could be obtained.
    ProbeFailed(String),
    /// A reported file failed the executable trust rules.
    UntrustedFile(String),
}

/// Discovery batches and per-command results from one discovery run.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DiscoveryReport {
    /// One answer per discovery source, including opt-in shell fallbacks.
    pub answers: Vec<ShellAnswer>,
    /// Verdicts in manifest command/alias order.
    pub candidates: Vec<(String, Discovered)>,
}

impl DiscoveryReport {
    /// Creates one discovery report.
    #[must_use]
    pub fn new(answers: Vec<ShellAnswer>, candidates: Vec<(String, Discovered)>) -> Self {
        Self {
            answers,
            candidates,
        }
    }
}

/// The three-layer discovery runtime.
#[derive(Debug, Default)]
pub struct Discovery;

impl Discovery {
    /// Parses the built-in Step 0 candidate inventory as Layer 0 data.
    ///
    /// # Errors
    /// Returns a manifest error if the embedded data violates the foundation schema.
    pub fn builtin_manifest() -> Result<Manifest, crate::manifest::ManifestError> {
        Manifest::parse(include_str!("../../harnesses.json"))
    }

    /// Scans the merged caller `PATH` and cross-platform enrichment without spawning a shell.
    pub async fn run(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
    ) -> DiscoveryReport {
        let started = Instant::now();
        let commands: Vec<String> = manifest
            .probe_commands()
            .into_iter()
            .map(|(_, command)| command)
            .collect();
        let found = match scan_path(&commands, env) {
            Ok(found) => found,
            Err(failure) => return failed_report(manifest, failure),
        };
        let answers = vec![ShellAnswer::Clean(BatchProbe {
            // Pure-Rust discovery reports Sh for DiscoveryReport batch compatibility.
            shell: ProbeShell::Sh,
            fallback: false,
            elapsed: started.elapsed(),
            found,
        })];
        report_from_answers(manifest, env, registry, answers)
    }

    /// Runs the explicit opt-in login-shell probe with an isolated temporary `HOME`.
    pub async fn run_with_login_shell(
        manifest: &Manifest,
        env: &ProbeEnv,
        registry: &RuntimeRegistry,
    ) -> DiscoveryReport {
        let path = match merged_path(env) {
            Ok(path) => path,
            Err(failure) => return failed_report(manifest, failure),
        };
        let staging = match StagingDir::new() {
            Ok(staging) => staging,
            Err(failure) => return failed_report(manifest, failure),
        };
        write_startup_files(staging.path(), &path);
        let probe_env = ProbeEnv {
            home: staging.path().to_path_buf(),
            ..env.clone()
        };
        let commands: Vec<String> = manifest
            .probe_commands()
            .into_iter()
            .map(|(_, command)| command)
            .collect();
        let answers = probe::probe(&commands, &probe_env, &Supervisor::new()).await;
        report_from_answers(manifest, env, registry, answers)
    }
}

fn merged_path(env: &ProbeEnv) -> Result<OsString, ProbeFailure> {
    let caller = env
        .env
        .get("PATH")
        .map(OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    PathEnrichment::detect(&env.home, &env.env)
        .merge_path(&caller)
        .map_err(|error| ProbeFailure {
            shell: ProbeShell::Sh,
            detail: format!("PATH merge failed: {error}"),
        })
}

fn scan_path(commands: &[String], env: &ProbeEnv) -> Result<Vec<(String, PathBuf)>, ProbeFailure> {
    if let Some(command) = commands.iter().find(|command| !valid_command(command)) {
        return Err(ProbeFailure {
            shell: ProbeShell::Sh,
            detail: format!("invalid manifest command {command:?}"),
        });
    }
    let merged = merged_path(env)?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&merged)
        .filter(|dir| dir.is_absolute())
        .collect();
    let mut found = Vec::new();
    for command in commands {
        let candidate = if Path::new(command).is_absolute() {
            let path = PathBuf::from(command);
            executable_candidate(&path).then_some(path)
        } else {
            dirs.iter()
                .map(|dir| dir.join(command))
                .find(|candidate| executable_candidate(candidate))
        };
        if let Some(candidate) = candidate {
            found.push((command.clone(), candidate));
        }
    }
    Ok(found)
}

fn valid_command(command: &str) -> bool {
    if command.is_empty() || command.contains('\0') {
        return false;
    }
    if Path::new(command).is_absolute() {
        return true;
    }
    Path::new(command)
        .file_name()
        .is_some_and(|name| name == OsStr::new(command))
}

fn executable_candidate(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn report_from_answers(
    manifest: &Manifest,
    env: &ProbeEnv,
    registry: &RuntimeRegistry,
    answers: Vec<ShellAnswer>,
) -> DiscoveryReport {
    let clean: Vec<&BatchProbe> = answers
        .iter()
        .filter_map(|answer| match answer {
            ShellAnswer::Clean(batch) => Some(batch),
            ShellAnswer::Failed(_) => None,
        })
        .collect();
    let mut reported: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
    for batch in &clean {
        for (command, path) in &batch.found {
            reported
                .entry(command.clone())
                .or_default()
                .insert(path.clone());
        }
    }

    let entries: BTreeMap<&str, &Entry> = manifest
        .entries
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let mut runtimes: BTreeMap<String, RuntimeHandle> = BTreeMap::new();
    let mut candidates = Vec::new();
    for (entry_id, command) in manifest.probe_commands() {
        let entry = entries[entry_id.as_str()];
        let verdict = if clean.is_empty() {
            Discovered::ProbeFailed("all discovery batches failed".to_owned())
        } else if reported.get(&command).is_none_or(BTreeSet::is_empty) {
            Discovered::NotInstalled
        } else if let Some(handle) = runtimes.get(&entry_id) {
            Discovered::Verified(handle.clone())
        } else {
            let paths = &reported[&command];
            let verified = paths.iter().find_map(|path| {
                let (canonical, _) = probe::trusted_file(path, env.uid).ok()?;
                VerifiedRuntime::verify(
                    entry_id.clone(),
                    entry.bindings.clone(),
                    entry.catalog.clone(),
                    &canonical,
                )
                .ok()
            });
            match verified {
                None => Discovered::UntrustedFile(format!(
                    "{} is not a trusted executable",
                    paths
                        .first()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "file".to_owned())
                )),
                Some(runtime) => {
                    let handle = registry.issue(runtime);
                    runtimes.insert(entry_id, handle.clone());
                    Discovered::Verified(handle)
                }
            }
        };
        candidates.push((command, verdict));
    }
    DiscoveryReport {
        answers,
        candidates,
    }
}

fn failed_report(manifest: &Manifest, failure: ProbeFailure) -> DiscoveryReport {
    let detail = failure.detail.clone();
    let candidates = manifest
        .probe_commands()
        .into_iter()
        .map(|(_, command)| (command, Discovered::ProbeFailed(detail.clone())))
        .collect();
    DiscoveryReport {
        answers: vec![ShellAnswer::Failed(failure)],
        candidates,
    }
}

struct StagingDir(std::path::PathBuf);

impl StagingDir {
    fn new() -> Result<Self, ProbeFailure> {
        Self::create_in(&std::env::temp_dir())
    }

    fn create_in(parent: &std::path::Path) -> Result<Self, ProbeFailure> {
        let nonce = probe::Frame::random()?.begin;
        let path = parent.join(format!("agents-hub-discovery-{nonce}"));
        std::fs::create_dir(&path).map_err(|error| ProbeFailure {
            shell: ProbeShell::Sh,
            detail: format!("discovery staging directory failed: {error}"),
        })?;
        Ok(Self(path))
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_startup_files(home: &Path, path: &OsStr) {
    let posix_path = format!("{}:/usr/bin:/bin", path.to_string_lossy());
    let posix = format!("export PATH={}\n", probe::quote(&posix_path));
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        let file = home.join(name);
        if !file.exists() {
            if let Some(parent) = file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(file, posix.as_str());
        }
    }
    let fish_path = std::env::split_paths(path)
        .map(|dir| probe::quote(&dir.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ");
    let fish = home.join(".config/fish/config.fish");
    if !fish.exists() {
        if let Some(parent) = fish.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(
            fish,
            format!("set -gx PATH {fish_path} /usr/bin /bin $PATH\n"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_failure_returns_failed_answers_and_probe_failed_candidates() {
        let parent = tempfile::tempdir().expect("temporary parent");
        let missing = parent.path().join("missing");
        let failure = match StagingDir::create_in(&missing) {
            Err(failure) => failure,
            Ok(_) => panic!("staging under a missing directory must fail"),
        };
        assert_eq!(failure.shell, ProbeShell::Sh);
        assert!(
            failure
                .detail
                .contains("discovery staging directory failed"),
            "{failure:?}"
        );
        let manifest = Manifest::parse(
            r#"{"version":2,"entries":[{"id":"ke-missing","command":"ke-missing","bindings":[{"id":"agentic","profiles":["agentic"],"transport":{"acp":{"args":[]}}}]}]}"#,
        )
        .expect("manifest");
        let report = failed_report(&manifest, failure);
        assert_eq!(report.answers.len(), 1);
        assert!(matches!(
            &report.answers[0],
            ShellAnswer::Failed(failure) if failure.detail.contains("discovery staging directory failed")
        ));
        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].0, "ke-missing");
        assert!(matches!(report.candidates[0].1, Discovered::ProbeFailed(_)));
    }

    #[test]
    fn login_startup_files_quote_paths_and_preserve_fish_path_list() {
        let home = tempfile::tempdir().expect("temporary home");
        let path = std::ffi::OsString::from("/caller/bin with space");
        write_startup_files(home.path(), &path);
        let fish = std::fs::read_to_string(home.path().join(".config/fish/config.fish"))
            .expect("fish config");
        assert!(fish.starts_with("set -gx PATH "), "{fish}");
        assert!(fish.contains("'/caller/bin with space'"), "{fish}");
        assert!(fish.ends_with(" /usr/bin /bin $PATH\n"), "{fish}");
        let profile = std::fs::read_to_string(home.path().join(".profile")).expect("profile");
        assert_eq!(
            profile,
            "export PATH='/caller/bin with space:/usr/bin:/bin'\n"
        );
    }
}
