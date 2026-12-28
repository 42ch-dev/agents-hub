//! Environment-name validation for caller-named MCP stdio servers.

#[cfg(any(
    feature = "acp",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
use std::ffi::OsString;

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

/// Validates a per-session environment overlay without echoing keys or values.
pub(crate) fn validate_overlay(env: &[(String, String)]) -> Result<(), crate::Refused> {
    for (key, value) in env {
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            return Err(crate::Refused::new(
                crate::Refusal::InvalidInput,
                "session environment overlay is invalid",
            ));
        }
    }
    Ok(())
}

/// Converts a validated session overlay into spawn-spec environment entries.
#[cfg(any(
    feature = "acp",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
pub(crate) fn spawn_overlay(env: &[(String, String)]) -> Vec<(String, OsString)> {
    env.iter()
        .map(|(key, value)| (key.clone(), OsString::from(value)))
        .collect()
}
