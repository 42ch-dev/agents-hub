//! Non-shell PATH enrichment for login-session discovery.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

/// Existing absolute directories appended after or prepended before a caller's `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PathEnrichment {
    /// Heuristic directories in deterministic login-equivalent order.
    pub dirs: Vec<PathBuf>,
    /// Explicit directories prepended before the caller's `PATH`.
    pub extra_dirs: Vec<PathBuf>,
}

impl PathEnrichment {
    /// Creates a heuristic directory list.
    #[must_use]
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self {
            dirs,
            extra_dirs: Vec::new(),
        }
    }

    /// Replaces the heuristic directory list.
    #[must_use]
    pub fn with_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.dirs = dirs;
        self
    }

    /// Replaces the explicit directories prepended before the caller's `PATH`.
    #[must_use]
    pub fn with_extra_dirs(mut self, extra_dirs: Vec<PathBuf>) -> Self {
        self.extra_dirs = extra_dirs;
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
        candidates.extend(nix_profile_dirs(home, env));

        #[cfg(target_os = "macos")]
        candidates.extend(macos_system_paths());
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
        Self {
            dirs,
            extra_dirs: Vec::new(),
        }
    }

    /// Prepends explicit directories, then appends heuristic directories, preserving caller order.
    ///
    /// # Errors
    /// Returns [`std::env::JoinPathsError`] when a directory contains the platform's
    /// path-list separator or the supplied path cannot be joined losslessly.
    pub fn merge_path(&self, path: &OsStr) -> Result<OsString, std::env::JoinPathsError> {
        let existing: Vec<PathBuf> = std::env::split_paths(path)
            .filter(|entry| entry.as_os_str() != OsStr::new(""))
            .collect();
        let mut entries: Vec<PathBuf> = Vec::new();
        for dir in &self.extra_dirs {
            if !existing.contains(dir) && !entries.contains(dir) {
                entries.push(dir.clone());
            }
        }
        entries.extend(existing.iter().cloned());
        for dir in &self.dirs {
            if !entries.contains(dir) {
                entries.push(dir.clone());
            }
        }
        std::env::join_paths(entries)
    }
}

fn nix_profile_dirs(home: &Path, env: &HashMap<String, String>) -> Vec<PathBuf> {
    let mut dirs = vec![
        home.join(".nix-profile/bin"),
        home.join(".local/state/nix/profile/bin"),
    ];
    if let Some(user) = env.get("USER").filter(|user| {
        !user.is_empty() && *user != "." && !user.contains('/') && !user.contains("..")
    }) {
        dirs.push(PathBuf::from(format!("/etc/profiles/per-user/{user}/bin")));
    }
    dirs.push(PathBuf::from("/nix/var/nix/profiles/default/bin"));
    dirs.push(PathBuf::from("/run/current-system/sw/bin"));
    dirs
}

#[cfg(target_os = "macos")]
fn macos_system_paths() -> Vec<PathBuf> {
    macos_system_paths_from(Path::new("/etc/paths"), Path::new("/etc/paths.d"))
}

#[cfg(any(target_os = "macos", test))]
fn macos_system_paths_from(paths_file: &Path, paths_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    read_path_list(paths_file, &mut dirs);
    if let Ok(entries) = fs::read_dir(paths_dir) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        for file in files {
            read_path_list(&file, &mut dirs);
        }
    }
    dirs
}

#[cfg(any(target_os = "macos", test))]
fn read_path_list(file: &Path, out: &mut Vec<PathBuf>) {
    let Ok(contents) = fs::read_to_string(file) else {
        return;
    };
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        out.push(PathBuf::from(line));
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

    #[test]
    fn merge_path_prepends_extra_dirs_and_appends_heuristic_dirs() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let caller_path = format!("/caller/one{sep}/caller/two");
        let enrichment = PathEnrichment::new(vec![
            PathBuf::from("/heuristic/a"),
            PathBuf::from("/heuristic/b"),
        ])
        .with_extra_dirs(vec![
            PathBuf::from("/extra/a"),
            PathBuf::from("/caller/one"),
        ]);
        let merged = enrichment
            .merge_path(OsStr::new(&caller_path))
            .expect("merged path");
        let entries: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            entries,
            vec![
                PathBuf::from("/extra/a"),
                PathBuf::from("/caller/one"),
                PathBuf::from("/caller/two"),
                PathBuf::from("/heuristic/a"),
                PathBuf::from("/heuristic/b"),
            ]
        );

        let deduplicated = PathEnrichment::new(vec![PathBuf::from("/caller/two")])
            .with_extra_dirs(vec![PathBuf::from("/caller/one")]);
        let merged = deduplicated
            .merge_path(OsStr::new(&caller_path))
            .expect("deduplicated path");
        let entries: Vec<PathBuf> = std::env::split_paths(&merged).collect();
        assert_eq!(
            entries,
            vec![PathBuf::from("/caller/one"), PathBuf::from("/caller/two")]
        );
    }

    #[test]
    fn detect_includes_nix_profile_dirs_and_per_user_candidate() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let home = temp.path().join("home");
        for relative in [".nix-profile/bin", ".local/state/nix/profile/bin"] {
            fs::create_dir_all(home.join(relative)).expect("nix profile dir");
        }
        let env = HashMap::from([("USER".to_owned(), "alice".to_owned())]);
        let detected = PathEnrichment::detect(&home, &env);
        assert!(detected.dirs.contains(&home.join(".nix-profile/bin")));
        assert!(
            detected
                .dirs
                .contains(&home.join(".local/state/nix/profile/bin"))
        );
        let candidates = nix_profile_dirs(&home, &env);
        assert!(candidates.contains(&PathBuf::from("/etc/profiles/per-user/alice/bin")));
        assert!(candidates.contains(&PathBuf::from("/nix/var/nix/profiles/default/bin")));
        assert!(candidates.contains(&PathBuf::from("/run/current-system/sw/bin")));
        for rejected in ["..", "../root", "a/b", "."] {
            let env = HashMap::from([("USER".to_owned(), rejected.to_owned())]);
            let candidates = nix_profile_dirs(&home, &env);
            assert!(
                !candidates
                    .iter()
                    .any(|candidate| candidate.starts_with("/etc/profiles/per-user")),
                "unsafe USER {rejected:?} produced {candidates:?}"
            );
        }
    }

    #[test]
    fn macos_path_lists_ignore_blanks_comments_and_sort_paths_d() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let paths_file = temp.path().join("paths");
        fs::write(&paths_file, "/usr/local/bin\n\n# comment\n/bin\n").expect("paths file");
        let paths_dir = temp.path().join("paths.d");
        fs::create_dir_all(&paths_dir).expect("paths.d");
        fs::write(paths_dir.join("20-second"), "/opt/second\n").expect("second list");
        fs::write(paths_dir.join("10-first"), "/opt/first\n").expect("first list");
        assert_eq!(
            macos_system_paths_from(&paths_file, &paths_dir),
            vec![
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/opt/first"),
                PathBuf::from("/opt/second"),
            ]
        );
    }
}
