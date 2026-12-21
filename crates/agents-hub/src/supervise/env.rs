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

/// Returns whether `name` is reserved for MCP stdio validation.
pub(crate) fn reserved_env_key(name: &str) -> bool {
    RESERVED_MCP_ENV_KEYS.contains(&name)
        || name.starts_with("FIXTURE_")
        || name.starts_with("LD_")
        || name.starts_with("DYLD_")
}

