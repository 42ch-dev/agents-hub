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
        Self {
            dirs: existing_absolute_dirs(candidate_dirs(home, env)),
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

/// Returns heuristic login-equivalent directories without checking `is_dir()`.
pub(crate) fn candidate_dirs(home: &Path, env: &HashMap<String, String>) -> Vec<PathBuf> {
    // `.local/bin` also hosts uv and pipx shims.
    let mut candidates: Vec<PathBuf> = [
        ".local/bin",
        "bin",
        ".cargo/bin",
        ".npm-global/bin",
        ".bun/bin",
        ".kimi-code/bin",
        ".asdf/shims",
        ".local/share/mise/shims",
        ".pyenv/bin",
        ".pyenv/shims",
        "go/bin",
    ]
    .into_iter()
    .map(|relative| home.join(relative))
    .collect();

    if let Some(dir) = env_dir(env, "CARGO_HOME") {
        candidates.push(dir.join("bin"));
    }
    if let Some(dir) = env_dir(env, "PNPM_HOME") {
        candidates.push(dir);
    }
    if let Some(dir) = env_dir(env, "BUN_INSTALL") {
        candidates.push(dir.join("bin"));
    }
    if let Some(dir) = env_dir(env, "FNM_DIR") {
        candidates.push(dir.join("aliases/default/bin"));
    }
    if let Some(dir) = env_dir(env, "MISE_DATA_DIR") {
        candidates.push(dir.join("shims"));
    }
    if let Some(dir) = env_dir(env, "ASDF_DATA_DIR") {
        candidates.push(dir.join("shims"));
    }

    let volta = env_dir(env, "VOLTA_HOME").unwrap_or_else(|| home.join(".volta"));
    candidates.push(volta.join("bin"));

    candidates.extend([
        home.join("Library/Application Support/fnm/aliases/default/bin"),
        home.join(".local/share/fnm/aliases/default/bin"),
        home.join(".fnm/current/bin"),
    ]);

    let nvm = env_dir(env, "NVM_DIR").unwrap_or_else(|| home.join(".nvm"));
    candidates.push(nvm_node_bin(&nvm));

    candidates.extend([home.join("Library/pnpm"), home.join(".local/share/pnpm")]);
    candidates.push(home.join(".yarn/bin"));
    candidates.extend(nix_profile_dirs(home, env));
    candidates.extend(linuxbrew_dirs(home));

    #[cfg(target_os = "macos")]
    candidates.extend(macos_system_paths());
    #[cfg(target_os = "macos")]
    candidates.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/sbin"),
    ]);
    #[cfg(unix)]
    candidates.extend([
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/local/sbin"),
        PathBuf::from("/usr/local/go/bin"),
    ]);
    #[cfg(windows)]
    candidates.extend(windows_dirs(home, env));

    candidates
}

fn env_dir(env: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    env.get(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn existing_absolute_dirs(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for candidate in candidates {
        if candidate.is_absolute() && candidate.is_dir() && !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    }
    dirs
}

#[cfg(any(windows, test))]
fn env_dir_ci(env: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    env_dir(env, key).or_else(|| {
        env.iter()
            .find(|(candidate, value)| candidate.eq_ignore_ascii_case(key) && !value.is_empty())
            .map(|(_, value)| PathBuf::from(value))
    })
}

/// Standard Windows tool directories, using `USERPROFILE`/`home` fallbacks for missing variables.
#[cfg(any(windows, test))]
fn windows_dirs(home: &Path, env: &HashMap<String, String>) -> Vec<PathBuf> {
    let user_profile = env_dir_ci(env, "USERPROFILE").unwrap_or_else(|| home.to_path_buf());
    let app_data =
        env_dir_ci(env, "APPDATA").unwrap_or_else(|| user_profile.join("AppData/Roaming"));
    let local_app_data =
        env_dir_ci(env, "LOCALAPPDATA").unwrap_or_else(|| user_profile.join("AppData/Local"));
    let mut dirs = vec![
        app_data.join("npm"),
        local_app_data.join("Programs"),
        local_app_data.join("pnpm"),
        local_app_data.join("Yarn/bin"),
        local_app_data.join("Microsoft/WinGet/Links"),
        local_app_data.join("Microsoft/WindowsApps"),
        user_profile.join("scoop/shims"),
        user_profile.join(".cargo/bin"),
        user_profile.join(".bun/bin"),
    ];
    if let Some(dir) = env_dir_ci(env, "PNPM_HOME") {
        dirs.push(dir);
    }
    dirs
}

fn nix_profile_dirs(home: &Path, env: &HashMap<String, String>) -> Vec<PathBuf> {
    let state_home = env_dir(env, "XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
    let mut dirs = vec![
        home.join(".nix-profile/bin"),
        state_home.join("nix/profile/bin"),
    ];
    if let Some(profiles) = env.get("NIX_PROFILES") {
        for profile in profiles.split_whitespace() {
            dirs.push(PathBuf::from(profile).join("bin"));
        }
    }
    if let Some(user) = env.get("USER").filter(|user| {
        !user.is_empty() && *user != "." && !user.contains('/') && !user.contains("..")
    }) {
        dirs.push(PathBuf::from(format!("/etc/profiles/per-user/{user}/bin")));
    }
    dirs.push(PathBuf::from("/nix/var/nix/profiles/default/bin"));
    dirs.push(PathBuf::from("/run/current-system/sw/bin"));
    dirs
}

fn linuxbrew_dirs(home: &Path) -> Vec<PathBuf> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut dirs = vec![home.join(".linuxbrew/bin"), home.join(".linuxbrew/sbin")];
    // `/home` is an autofs mount on macOS, so probing `/home/linuxbrew` stalls on automountd.
    #[cfg(target_os = "linux")]
    dirs.extend([
        PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
        PathBuf::from("/home/linuxbrew/.linuxbrew/sbin"),
    ]);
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

const MAX_NVM_ALIAS_HOPS: usize = 8;

/// Lexically resolves `target` relative to `base` while keeping the result inside `root`.
fn resolve_within_nvm(root: &Path, base: &Path, target: &str) -> Option<PathBuf> {
    use std::path::Component;

    if target.is_empty() || target.contains('\0') {
        return None;
    }
    let rel = Path::new(target);
    if rel.is_absolute() {
        return None;
    }
    let base_rel = base.strip_prefix(root).ok()?;
    let mut normalized = PathBuf::new();
    let mut depth: usize = 0;
    for component in base_rel.components().chain(rel.components()) {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                normalized.push(part);
                depth += 1;
            }
            Component::ParentDir => {
                if depth == 0 {
                    return None;
                }
                normalized.pop();
                depth -= 1;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(root.join(normalized))
}

fn nvm_version_bin(versions: &Path, target: &str) -> Option<PathBuf> {
    let direct = resolve_within_nvm(versions, versions, target)?.join("bin");
    if direct.is_dir() {
        return Some(direct);
    }
    if !target.starts_with('v') {
        let prefixed = format!("v{target}");
        let candidate = resolve_within_nvm(versions, versions, &prefixed)?.join("bin");
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

fn nvm_node_bin(nvm: &Path) -> PathBuf {
    let alias_root = nvm.join("alias");
    let versions = nvm.join("versions/node");
    let mut current = alias_root.join("default");
    let mut visited = std::collections::BTreeSet::new();
    for _ in 0..MAX_NVM_ALIAS_HOPS {
        if !visited.insert(current.clone()) {
            break;
        }
        let Ok(target) = fs::read_to_string(&current) else {
            break;
        };
        let target = target.trim();
        if target.is_empty() {
            break;
        }
        if let Some(bin) = nvm_version_bin(&versions, target) {
            return bin;
        }
        let alias_candidate = resolve_within_nvm(nvm, &alias_root, target);
        if let Some(next) = &alias_candidate {
            let bin = next.join("bin");
            if bin.is_dir() {
                return bin;
            }
            if next.is_file() {
                current = next.clone();
                continue;
            }
        }
        if let Some(parent) = current.parent()
            && parent != alias_root
            && let Some(next) = resolve_within_nvm(nvm, parent, target)
        {
            let bin = next.join("bin");
            if bin.is_dir() {
                return bin;
            }
            if next.is_file() {
                current = next;
                continue;
            }
        }
        // Also support targets written relative to `$NVM_DIR` (e.g. `versions/node/v18.19.0`).
        if let Some(next) = resolve_within_nvm(nvm, nvm, target) {
            let bin = next.join("bin");
            if bin.is_dir() {
                return bin;
            }
            if next.is_file() {
                current = next;
                continue;
            }
        }
        break;
    }

    let mut highest: Option<(String, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(&versions) {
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
        for version in ["v1008.0.0", "v1009.0.0", "v10010.0.0"] {
            fs::create_dir_all(nvm.join("versions/node").join(version).join("bin"))
                .expect("node bin directory");
        }
        assert_eq!(nvm_node_bin(&nvm), nvm.join("versions/node/v10010.0.0/bin"));

        // Alias chain resolves to a lower version so fallback cannot mask broken hops.
        let lower = nvm.join("versions/node/v1009.0.0");
        fs::create_dir_all(nvm.join("alias")).expect("alias directory");
        fs::write(nvm.join("alias/default"), "default-hop\n").expect("first alias");
        fs::write(
            nvm.join("alias/default-hop"),
            "../versions/node/v1009.0.0\n",
        )
        .expect("second alias");
        assert_eq!(nvm_node_bin(&nvm), lower.join("bin"));

        // Nested aliases such as `lts/default` -> `lts/iron` -> version.
        let nested = nvm.join("versions/node/v1008.0.0");
        fs::create_dir_all(nvm.join("alias/lts")).expect("lts alias directory");
        fs::write(nvm.join("alias/default"), "lts/default\n").expect("default lts alias");
        fs::write(nvm.join("alias/lts/default"), "lts/iron\n").expect("nested lts alias");
        fs::write(nvm.join("alias/lts/iron"), "1008.0.0\n").expect("lts iron alias");
        assert_eq!(nvm_node_bin(&nvm), nested.join("bin"));

        // Wildcard alias names like `lts/*` contain `*`, which is illegal in Windows paths.
        #[cfg(unix)]
        {
            fs::write(nvm.join("alias/default"), "lts/*\n").expect("default lts wildcard alias");
            fs::write(nvm.join("alias/lts/*"), "lts/iron\n").expect("lts wildcard alias");
            assert_eq!(nvm_node_bin(&nvm), nested.join("bin"));
        }

        // `$NVM_DIR`-relative directory alias (e.g. `versions/node/v1008.0.0`).
        fs::write(nvm.join("alias/default"), "versions/node/v1008.0.0\n")
            .expect("nvm-dir-relative alias");
        assert_eq!(nvm_node_bin(&nvm), nested.join("bin"));

        // Escaping `$NVM_DIR` falls back to the highest installed version.
        let outside = temp.path().join("outside/bin");
        fs::create_dir_all(&outside).expect("outside bin");
        fs::write(nvm.join("alias/default"), "../../outside\n").expect("escape alias");
        assert_eq!(nvm_node_bin(&nvm), nvm.join("versions/node/v10010.0.0/bin"));

        // Alias cycles terminate and fall back cleanly.
        fs::write(nvm.join("alias/default"), "cycle-a\n").expect("cycle default");
        fs::write(nvm.join("alias/cycle-a"), "cycle-b\n").expect("cycle a");
        fs::write(nvm.join("alias/cycle-b"), "cycle-a\n").expect("cycle b");
        assert_eq!(nvm_node_bin(&nvm), nvm.join("versions/node/v10010.0.0/bin"));
    }

    #[test]
    fn detect_honors_discovery_env_overrides_and_tool_paths() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let home = temp.path().join("home");
        let cargo = temp.path().join("cargo");
        let pnpm = temp.path().join("pnpm");
        let bun = temp.path().join("bun");
        let fnm = temp.path().join("fnm");
        let mise = temp.path().join("mise");
        let asdf = temp.path().join("asdf");
        let state = temp.path().join("state");
        let profile_a = temp.path().join("profile-a");
        let profile_b = temp.path().join("profile-b");
        let expected = [
            cargo.join("bin"),
            pnpm.clone(),
            bun.join("bin"),
            fnm.join("aliases/default/bin"),
            mise.join("shims"),
            asdf.join("shims"),
            state.join("nix/profile/bin"),
            profile_a.join("bin"),
            profile_b.join("bin"),
            home.join(".pyenv/bin"),
            home.join(".pyenv/shims"),
            home.join("go/bin"),
            home.join(".linuxbrew/bin"),
            home.join(".local/bin"),
        ];
        for dir in &expected {
            fs::create_dir_all(dir).expect("candidate directory");
        }
        let env = HashMap::from([
            (
                "CARGO_HOME".to_owned(),
                cargo.to_string_lossy().into_owned(),
            ),
            ("PNPM_HOME".to_owned(), pnpm.to_string_lossy().into_owned()),
            ("BUN_INSTALL".to_owned(), bun.to_string_lossy().into_owned()),
            ("FNM_DIR".to_owned(), fnm.to_string_lossy().into_owned()),
            (
                "MISE_DATA_DIR".to_owned(),
                mise.to_string_lossy().into_owned(),
            ),
            (
                "ASDF_DATA_DIR".to_owned(),
                asdf.to_string_lossy().into_owned(),
            ),
            (
                "XDG_STATE_HOME".to_owned(),
                state.to_string_lossy().into_owned(),
            ),
            (
                "NIX_PROFILES".to_owned(),
                format!(
                    "{} {}",
                    profile_a.to_string_lossy(),
                    profile_b.to_string_lossy()
                ),
            ),
        ]);
        let detected = PathEnrichment::detect(&home, &env);
        for dir in &expected {
            assert!(detected.dirs.contains(dir), "missing {dir:?}");
        }
        let brew = linuxbrew_dirs(&home);
        assert!(brew.contains(&home.join(".linuxbrew/bin")));
        #[cfg(target_os = "linux")]
        {
            assert!(brew.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/bin")));
            assert!(brew.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/sbin")));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(!brew.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/bin")));
            assert!(!brew.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/sbin")));
        }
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
    fn windows_dirs_cover_standard_locations_and_honor_case_insensitive_env() {
        let temp = tempfile::tempdir().expect("temporary directory");
        let home = temp.path().join("home");
        let profile = temp.path().join("profile");
        let app_data = temp.path().join("roaming");
        let local_app_data = temp.path().join("local");
        let pnpm_home = temp.path().join("pnpm-home");
        let env = HashMap::from([
            (
                "UserProfile".to_owned(),
                profile.to_string_lossy().into_owned(),
            ),
            (
                "appdata".to_owned(),
                app_data.to_string_lossy().into_owned(),
            ),
            (
                "LocalAppData".to_owned(),
                local_app_data.to_string_lossy().into_owned(),
            ),
            (
                "PNPM_HOME".to_owned(),
                pnpm_home.to_string_lossy().into_owned(),
            ),
        ]);
        let dirs = windows_dirs(&home, &env);
        for expected in [
            app_data.join("npm"),
            local_app_data.join("Programs"),
            local_app_data.join("pnpm"),
            local_app_data.join("Yarn/bin"),
            local_app_data.join("Microsoft/WinGet/Links"),
            local_app_data.join("Microsoft/WindowsApps"),
            profile.join("scoop/shims"),
            profile.join(".cargo/bin"),
            profile.join(".bun/bin"),
            pnpm_home.clone(),
        ] {
            assert!(dirs.contains(&expected), "missing {expected:?}");
        }
        let fallback = windows_dirs(&home, &HashMap::new());
        for expected in [
            home.join("AppData/Roaming/npm"),
            home.join("AppData/Local/Microsoft/WinGet/Links"),
            home.join("scoop/shims"),
        ] {
            assert!(fallback.contains(&expected), "missing {expected:?}");
        }
        for dir in [&app_data.join("npm"), &profile.join("scoop/shims")] {
            fs::create_dir_all(dir).expect("candidate directory");
        }
        let existing = existing_absolute_dirs(dirs);
        assert_eq!(
            existing,
            vec![app_data.join("npm"), profile.join("scoop/shims")]
        );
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
