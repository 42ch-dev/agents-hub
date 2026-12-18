//! Shared non-secret environment allowlist for supervised driver children.

use std::ffi::OsString;

/// Variables a driver child may inherit from the host environment.
pub(crate) const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "TMPDIR",
    "TMP",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "HOME",
    "USER",
    "SHELL",
    "TERM",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "OMP_AGENT_DIR",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "DSH_HOME",
    "PI_CODING_AGENT_DIR",
];

/// Collects the present allowlisted pairs in declaration order.
pub(crate) fn non_secret_env() -> Vec<(String, OsString)> {
    ENV_ALLOWLIST
        .iter()
        .filter_map(|name| std::env::var_os(name).map(|value| ((*name).to_owned(), value)))
        .collect()
}

/// Clears the child environment and applies only the non-secret allowlist.
pub(crate) fn apply_non_secret_env(command: &mut tokio::process::Command) {
    command.env_clear();
    for (key, value) in non_secret_env() {
        command.env(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::ENV_ALLOWLIST;

    #[test]
    fn allowlist_pins_proxy_spellings_and_never_credentials() {
        assert_eq!(ENV_ALLOWLIST.len(), 30);
        for proxy in [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            assert!(ENV_ALLOWLIST.contains(&proxy), "missing {proxy}");
        }
        for key in ENV_ALLOWLIST {
            let upper = key.to_ascii_uppercase();
            for marker in ["API_KEY", "TOKEN", "SECRET", "CREDENTIAL", "AUTH"] {
                assert!(!upper.contains(marker), "credential-shaped key: {key}");
            }
        }
    }
}
