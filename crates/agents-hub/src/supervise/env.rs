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

const BLOCKED_OVERLAY_PREFIXES: &[&str] = &["LD_", "DYLD_", "PYTHON"];
const BLOCKED_OVERLAY_KEYS: &[&str] = &[
    "PATH",
    "PATHEXT",
    "COMSPEC",
    "IFS",
    "BASH_ENV",
    "ENV",
    "NODE_OPTIONS",
    "PERL5OPT",
    "RUBYOPT",
    "GCONV_PATH",
    "SHELL",
    "HOME",
    "USERPROFILE",
    "OMP_AGENT_DIR",
    "OMP_PROFILE",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "DSH_HOME",
    "PI_CODING_AGENT_DIR",
    "PI_CONFIG_DIR",
];

fn blocked_overlay_key(key: &str) -> bool {
    BLOCKED_OVERLAY_PREFIXES.iter().any(|prefix| {
        key.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    }) || BLOCKED_OVERLAY_KEYS
        .iter()
        .any(|blocked| key.eq_ignore_ascii_case(blocked))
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
        if blocked_overlay_key(key) {
            return Err(crate::Refused::new(
                crate::Refusal::InvalidInput,
                "session overlay key is not allowed",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Refusal;

    fn overlay(key: &str, value: &str) -> Vec<(String, String)> {
        vec![(key.to_owned(), value.to_owned())]
    }

    #[test]
    fn validate_overlay_rejects_every_od_002_key_family_case_insensitively() {
        let blocked = [
            "ld_preload",
            "LD_LIBRARY_PATH",
            "DyLd_Insert_Libraries",
            "dyld_Foo",
            "pythonpath",
            "PYTHONSTARTUP",
            "PythonHome",
            "path",
            "PaThExT",
            "comspec",
            "IFS",
            "bash_env",
            "env",
            "node_options",
            "Perl5Opt",
            "rubyopt",
            "gconv_path",
            "shell",
            "home",
            "userprofile",
            "omp_agent_dir",
            "Omp_Profile",
            "codex_home",
            "claude_config_dir",
            "dsh_home",
            "pi_coding_agent_dir",
            "pi_config_dir",
        ];
        for key in blocked {
            let value = "secret-overlay-value";
            let error = validate_overlay(&overlay(key, value)).expect_err(key);
            assert_eq!(error.code, Refusal::InvalidInput, "{key}");
            let lowered_message = error.message.to_ascii_lowercase();
            let lowered_key = key.to_ascii_lowercase();
            assert!(
                !lowered_message.contains(&lowered_key),
                "{key}: refusal echoed key: {}",
                error.message
            );
            assert!(
                !error.message.contains(value),
                "{key}: refusal echoed value: {}",
                error.message
            );
        }
    }

    #[test]
    fn validate_overlay_allows_fixture_and_business_keys() {
        for key in [
            "FIXTURE_SESSION",
            "FIXTURE_",
            "fixture_path",
            "MY_APP_TOKEN",
            "HTTP_PROXY",
            "NO_PROXY",
            "API_TOKEN",
        ] {
            let env = overlay(key, "fixture-value");
            assert!(validate_overlay(&env).is_ok(), "{key}");
        }
    }

    #[test]
    fn validate_overlay_still_rejects_malformed_keys_and_values_without_echo() {
        for (key, value) in [
            ("", "fixture-value"),
            ("BAD=KEY", "fixture-value"),
            ("GOOD_KEY", "bad\0value"),
        ] {
            let error = validate_overlay(&overlay(key, value)).expect_err(key);
            assert_eq!(error.code, Refusal::InvalidInput, "{key:?}");
            assert!(!error.message.contains(value), "{key:?}");
            if !key.is_empty() {
                assert!(!error.message.contains(key), "{key:?}");
            }
        }
    }
}
