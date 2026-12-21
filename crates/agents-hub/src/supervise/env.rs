//! Environment-name validation for caller-named MCP stdio servers.

/// Base host names reserved by the existing MCP stdio contract.
const RESERVED_MCP_ENV_KEYS: &[&str] = &[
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
    "OMP_PROFILE",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "DSH_HOME",
    "PI_CODING_AGENT_DIR",
    "PI_CONFIG_DIR",
];

/// Returns whether an environment key is credential-shaped for MCP validation.
pub(crate) fn credential_shaped_env_key(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "API_KEY",
        "ACCESS_KEY",
        "KEY_ID",
        "PRIVATE_KEY",
        "SIGNING",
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

/// Returns whether `name` is reserved for MCP stdio validation.
pub(crate) fn reserved_env_key(name: &str) -> bool {
    RESERVED_MCP_ENV_KEYS.contains(&name)
        || name.starts_with("FIXTURE_")
        || name.starts_with("LD_")
        || name.starts_with("DYLD_")
}

/// Returns whether `provider` is a syntactically valid provider slug.
///
/// Only non-empty ASCII `[a-zA-Z0-9_-]+` slugs up to 64 bytes containing at
/// least one ASCII alphanumeric character are accepted.
#[cfg(any(feature = "omp-structured-shot", test))]
pub(crate) fn valid_provider_slug(provider: &str) -> bool {
    !provider.is_empty()
        && provider.len() <= 64
        && provider.bytes().any(|byte| byte.is_ascii_alphanumeric())
        && provider
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::valid_provider_slug;

    #[test]
    fn valid_provider_slug_accepts_syntax_and_rejects_invalid() {
        for valid in [
            "stepfun-cn",
            "openai",
            "custom_provider-1",
            "Provider123",
        ] {
            assert!(
                valid_provider_slug(valid),
                "valid slug rejected: {valid:?}"
            );
        }
        let overlong = "a".repeat(65);
        for invalid in [
            "",
            "-",
            "_",
            "---",
            overlong.as_str(),
            "a/b",
            "a b",
            "foo=bar",
            "a.b",
            "bad\nkey",
            "bad\0key",
            "../openai",
        ] {
            assert!(
                !valid_provider_slug(invalid),
                "invalid slug accepted: {invalid:?}"
            );
        }
    }
}
