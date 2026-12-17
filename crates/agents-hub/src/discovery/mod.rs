//! Layered runtime discovery over declarative manifests and opaque handles.

mod path_enrichment;
mod probe;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub use path_enrichment::PathEnrichment;
pub use probe::{BatchProbe, ProbeEnv, ProbeFailure, ProbeShell, ShellAnswer};

use crate::manifest::{Entry, Manifest};
use crate::supervise::Supervisor;
use crate::{RuntimeHandle, RuntimeRegistry, VerifiedRuntime};

/// The verdict for one manifest command or alias.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discovered {
    /// A verified executable registered in the kernel.
    Verified(RuntimeHandle),
    /// The manifest entry is detection-only and has no verified transport.
    Detected,
    /// The batch was clean but did not report this name.
    NotInstalled,
    /// No clean probe could be obtained.
    ProbeFailed(String),
    /// A reported file failed the executable trust rules.
    UntrustedFile(String),
}

/// Shell attempts and per-command results from one discovery run.
#[derive(Debug, Clone)]
pub struct DiscoveryReport {
    /// One answer per attempted shell, including fallbacks.
    pub answers: Vec<ShellAnswer>,
    /// Verdicts in manifest command/alias order.
    pub candidates: Vec<(String, Discovered)>,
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

    /// Runs a manifest through PATH enrichment, shell batches and file checks.
    ///
    /// Shell startup files and the probe working directory use an isolated temporary
    /// staging area. `env.home` is only read for PATH enrichment and is never modified.
    pub async fn run(
        manifest: &Manifest,
        env: &ProbeEnv,
        supervisor: &Supervisor,
        registry: &RuntimeRegistry,
    ) -> DiscoveryReport {
        let path = PathEnrichment::detect(&env.home, &env.env);
        let startup = path
            .dirs
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":");
        let staging = StagingDir::new();
        write_startup_files(staging.path(), &startup);
        let probe_env = ProbeEnv {
            home: staging.path().to_path_buf(),
            ..env.clone()
        };

        let commands: Vec<String> = manifest
            .probe_commands()
            .into_iter()
            .map(|(_, command)| command)
            .collect();
        let answers = probe::probe(&commands, &probe_env, supervisor).await;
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
            let verdict = if entry.transport.is_none() {
                if clean.is_empty() {
                    Discovered::ProbeFailed("all shell batches failed".to_owned())
                } else if reported
                    .get(&command)
                    .is_some_and(|paths| !paths.is_empty())
                {
                    Discovered::Detected
                } else {
                    Discovered::NotInstalled
                }
            } else if clean.is_empty() {
                Discovered::ProbeFailed("all shell batches failed".to_owned())
            } else if reported.get(&command).is_none_or(BTreeSet::is_empty) {
                Discovered::NotInstalled
            } else if let Some(handle) = runtimes.get(&entry_id) {
                Discovered::Verified(handle.clone())
            } else {
                let paths = &reported[&command];
                let transport = entry.transport.clone().expect("transport checked above");
                let args = transport_arguments(&transport)
                    .into_iter()
                    .flat_map(|(_, values)| values.iter().cloned())
                    .collect::<Vec<_>>();
                let verified = paths.iter().find_map(|path| {
                    let (canonical, _) = probe::trusted_file(path, env.uid).ok()?;
                    VerifiedRuntime::verify(
                        entry_id.clone(),
                        transport.clone(),
                        &canonical,
                        args.clone(),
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
}

fn transport_arguments(transport: &crate::Transport) -> Vec<(&'static str, &[String])> {
    match transport {
        crate::Transport::Acp { args } => vec![("acp", args)],
        crate::Transport::NativeSdk { args, .. } => vec![("native_sdk", args)],
        crate::Transport::Rpc { args, .. } => vec![("rpc", args)],
    }
}

struct StagingDir(std::path::PathBuf);

impl StagingDir {
    fn new() -> Self {
        let nonce = probe::Frame::random().expect("staging nonce").begin;
        let path = std::env::temp_dir().join(format!("agents-hub-discovery-{nonce}"));
        std::fs::create_dir(&path).expect("discovery staging directory");
        Self(path)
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

fn write_startup_files(home: &std::path::Path, path: &str) {
    let posix = format!("export PATH=\"{path}:/usr/bin:/bin\"\n");
    for name in [".zshrc", ".bashrc", ".bash_profile", ".profile"] {
        let file = home.join(name);
        if !file.exists() {
            if let Some(parent) = file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(file, posix.as_str());
        }
    }
    let fish = home.join(".config/fish/config.fish");
    if !fish.exists() {
        if let Some(parent) = fish.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(fish, format!("set -gx PATH {path} /usr/bin /bin\n"));
    }
}
