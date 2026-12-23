//! Non-shell PATH enrichment for login-session discovery.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

/// Existing absolute directories prepended to a caller's `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PathEnrichment {
    /// Directories in deterministic login-equivalent order.
    pub dirs: Vec<PathBuf>,
}

impl PathEnrichment {
    /// Creates an explicit directory list.
    #[must_use]
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self { dirs }
    }

    /// Replaces the directory list.
    #[must_use]
    pub fn with_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.dirs = dirs;
        self
    }

    /// Detects existing login-equivalent directories without executing a shell.
    #[must_use]
    pub fn detect(home: &Path, env: &HashMap<String, String>) -> Self {
        let mut candidates: Vec<PathBuf> = [
            ".local/bin",
            "bin",
            ".cargo/bin",
            ".npm-global/bin",
            ".bun/bin",
            ".kimi-code/bin",
            ".asdf/shims",
            ".local/share/mise/shims",
        ]
        .into_iter()
        .map(|relative| home.join(relative))
        .collect();

        let volta = env
            .get("VOLTA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".volta"));
        candidates.push(volta.join("bin"));

        candidates.extend([
            home.join("Library/Application Support/fnm/aliases/default/bin"),
            home.join(".local/share/fnm/aliases/default/bin"),
            home.join(".fnm/current/bin"),
        ]);

        let nvm = env
            .get("NVM_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".nvm"));
        candidates.push(nvm_node_bin(&nvm));

        candidates.extend([home.join("Library/pnpm"), home.join(".local/share/pnpm")]);
        candidates.push(home.join(".yarn/bin"));

        #[cfg(target_os = "macos")]
        candidates.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/opt/homebrew/sbin"),
        ]);
        candidates.extend([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/local/sbin"),
        ]);

        let mut dirs = Vec::new();
        for candidate in candidates {
            if candidate.is_absolute() && candidate.is_dir() && !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
        Self { dirs }
    }

    /// Prepends missing directories while preserving the caller's entry order.
    ///
    /// # Errors
    /// Returns [`std::env::JoinPathsError`] when a directory contains the platform's
    /// path-list separator or the supplied path cannot be joined losslessly.
    pub fn merge_path(&self, path: &OsStr) -> Result<OsString, std::env::JoinPathsError> {
        let existing: Vec<_> = std::env::split_paths(path)
            .filter(|entry| entry.as_os_str() != OsStr::new(""))
            .collect();
        let mut entries: Vec<OsString> = self
            .dirs
            .iter()
            .filter(|dir| !existing.contains(dir))
            .map(|dir| dir.clone().into_os_string())
            .collect();
        entries.extend(existing.into_iter().map(|entry| entry.into_os_string()));
        std::env::join_paths(entries)
    }
}

fn nvm_node_bin(nvm: &Path) -> PathBuf {
    let alias = nvm.join("alias/default");
    let mut current = alias.clone();
    for _ in 0..2 {
        let Ok(target) = fs::read_to_string(&current) else {
            break;
        };
        let target = target.trim();
        if target.is_empty() {
            break;
        }
        let next = nvm.join(target);
        let resolved = if next.is_dir() {
            next.join("bin")
        } else {
            nvm.join("versions/node").join(target).join("bin")
        };
        if resolved.is_dir() {
            return resolved;
        }
        if fs::symlink_metadata(&next).is_ok() {
            current = next;
        } else {
            break;
        }
    }

    let versions = nvm.join("versions/node");
    let mut highest: Option<(String, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(versions) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let candidate = entry.path().join("bin");
            if candidate.is_dir()
                && highest
                    .as_ref()
                    .is_none_or(|(previous, _)| version_key(&name) > version_key(previous))
            {
                highest = Some((name, candidate));
            }
        }
    }
    highest.map_or_else(|| nvm.join("versions/node/current/bin"), |(_, bin)| bin)
}

fn version_key(version: &str) -> Vec<(u64, Option<u64>)> {
    version
        .split(['.', '-'])
        .map(|part| {
            (
                part.parse().unwrap_or(0),
                part.strip_prefix('v').and_then(|value| value.parse().ok()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvm_compares_numeric_versions_and_resolves_alias_hops() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let nvm = temp.path().join("nvm");
        for version in ["v1009.0.0", "v10010.0.0"] {
            fs::create_dir_all(nvm.join("versions/node").join(version).join("bin"))
                .expect("node bin directory");
        }
        assert_eq!(nvm_node_bin(&nvm), nvm.join("versions/node/v10010.0.0/bin"));

        let target = nvm.join("versions/node/v10010.0.0");
        fs::create_dir_all(nvm.join("alias")).expect("alias directory");
        fs::write(nvm.join("alias/default"), "default-hop\n").expect("first alias");
        fs::write(
            nvm.join("alias/default-hop"),
            "../versions/node/v10010.0.0\n",
        )
        .expect("second alias");
        assert_eq!(nvm_node_bin(&nvm), target.join("bin"));
    }

    #[test]
    fn detect_honors_volta_and_nvm_env_overrides() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let volta = temp.path().join("volta");
        fs::create_dir_all(volta.join("bin")).expect("volta bin");
        let nvm = temp.path().join("nvm");
        let node_bin = nvm.join("versions/node/v20.0.0/bin");
        fs::create_dir_all(&node_bin).expect("nvm node bin");
        let env = HashMap::from([
            (
                "VOLTA_HOME".to_owned(),
                volta.to_string_lossy().into_owned(),
            ),
            ("NVM_DIR".to_owned(), nvm.to_string_lossy().into_owned()),
        ]);
        let detected = PathEnrichment::detect(&temp.path().join("home"), &env);
        assert!(detected.dirs.contains(&volta.join("bin")));
        assert!(detected.dirs.contains(&node_bin));
    }

    #[cfg(unix)]
    #[test]
    fn detect_includes_usr_local_binaries_on_every_unix_platform() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let detected = PathEnrichment::detect(temp.path(), &HashMap::new());
        for directory in ["/usr/local/bin", "/usr/local/sbin"] {
            let directory = PathBuf::from(directory);
            if directory.is_dir() {
                assert!(detected.dirs.contains(&directory), "{directory:?}");
            }
        }
    }
}
