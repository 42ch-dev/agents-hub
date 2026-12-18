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

/// Returns whether `name` is a proxy variable whose value can embed URL userinfo.
fn proxy_key(name: &str) -> bool {
    matches!(
        name.to_ascii_uppercase().as_str(),
        "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "NO_PROXY"
    )
}

/// Rejects proxy values that carry URL userinfo credentials, fail-closed.
fn proxy_value_is_eligible(value: &std::ffi::OsStr) -> bool {
    let Some(text) = value.to_str() else {
        return false;
    };
    let rest = text
        .trim()
        .split_once("://")
        .map_or(text.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.contains('@')
}

/// Returns whether an environment key is credential-shaped and must not be forwarded.
pub(crate) fn credential_shaped_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "API_KEY",
        "TOKEN",
        "SECRET",
        "CREDENTIAL",
        "PASSWORD",
        "PASSWD",
        "AUTH",
    ]
    .iter()
    .any(|marker| upper.contains(marker))
}

/// Collects the present allowlisted non-credential pairs in declaration order.
pub(crate) fn non_secret_env() -> Vec<(String, OsString)> {
    ENV_ALLOWLIST
        .iter()
        .filter_map(|name| {
            let value = std::env::var_os(name)?;
            if proxy_key(name) && !proxy_value_is_eligible(&value) {
                return None;
            }
            Some(((*name).to_owned(), value))
        })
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
            assert!(
                !super::credential_shaped_env_key(key),
                "credential-shaped key: {key}"
            );
        }
    }
}
