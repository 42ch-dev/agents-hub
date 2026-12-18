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
    let trimmed = text.trim();
    let rest = if let Some((_, authority)) = trimmed.split_once("://") {
        authority
    } else if let Some(authority) = trimmed.strip_prefix("//") {
        authority
    } else {
        trimmed
    };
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

/// Returns whether a custom ACP environment extension key is in the approved non-secret namespace.
pub(crate) fn acp_extension_env_key_allowed(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("FIXTURE_")
        .or_else(|| name.strip_prefix("AGENTS_HUB_"))
    else {
        return false;
    };
    !rest.is_empty() && !ENV_ALLOWLIST.contains(&name) && !credential_shaped_env_key(name)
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
    use std::ffi::OsStr;

    use super::ENV_ALLOWLIST;

    const PROXY_SPELLINGS: [&str; 8] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ];

    #[test]
    fn allowlist_pins_proxy_spellings_and_never_credentials() {
        assert_eq!(ENV_ALLOWLIST.len(), 30);
        for proxy in PROXY_SPELLINGS {
            assert!(ENV_ALLOWLIST.contains(&proxy), "missing {proxy}");
            assert!(super::proxy_key(proxy), "not treated as proxy: {proxy}");
        }
        for key in ENV_ALLOWLIST {
            assert!(
                !super::credential_shaped_env_key(key),
                "credential-shaped key: {key}"
            );
        }
    }

    #[test]
    fn proxy_values_with_userinfo_are_rejected_in_absolute_and_scheme_relative_forms() {
        for value in [
            "http://user:sentinel@proxy.example:8080",
            "https://user:sentinel@proxy.example:8080",
            "socks5://user:pass@proxy.example:1080",
            "//user:sentinel@proxy.example:8080",
            "  //user@proxy.example  ",
            "http://user@host",
        ] {
            assert!(
                !super::proxy_value_is_eligible(OsStr::new(value)),
                "userinfo value was accepted: {value}"
            );
        }
        for value in [
            "",
            "http://127.0.0.1:9",
            "https://proxy.example:8080",
            "//proxy.example:8080",
            "proxy.example:8080",
        ] {
            assert!(
                super::proxy_value_is_eligible(OsStr::new(value)),
                "ordinary proxy value was rejected: {value}"
            );
        }
    }

    #[test]
    fn acp_extension_policy_admits_only_approved_non_secret_names() {
        for key in [
            "FIXTURE_PLAN",
            "FIXTURE_PID_FILE",
            "AGENTS_HUB_TEST_FORWARD",
        ] {
            assert!(super::acp_extension_env_key_allowed(key), "{key}");
        }
        for key in [
            "GITHUB_PAT",
            "CUSTOM_MODE",
            "PATH",
            "HTTPS_PROXY",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "FIXTURE_",
            "AGENTS_HUB_",
            "FIXTURE_API_KEY",
            "AGENTS_HUB_TOKEN",
            "AGENTS_HUB_ENV_ALLOWLIST_TEST_SECRET",
        ] {
            assert!(!super::acp_extension_env_key_allowed(key), "{key}");
        }
    }
}
