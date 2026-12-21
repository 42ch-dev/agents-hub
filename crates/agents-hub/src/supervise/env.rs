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
    "OMP_PROFILE",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "DSH_HOME",
    "PI_CODING_AGENT_DIR",
    "PI_CONFIG_DIR",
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
    !text.contains('@')
        && !text
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

/// Returns whether an environment key is credential-shaped and must not be forwarded.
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

/// Explicitly approved non-secret extension names for custom ACP runtimes.
const ACP_EXTENSION_ENV_ALLOWLIST: &[&str] = &["AGENTS_HUB_TEST_FORWARD"];

/// Fixture-only extension names, compiled out of production builds.
/// Gated on test/debug builds instead of a feature so the published crate ships no fixture feature.
#[cfg(any(test, debug_assertions))]
const ACP_FIXTURE_EXTENSION_ENV_ALLOWLIST: &[&str] = &[
    "FIXTURE_PID_FILE",
    "FIXTURE_PLAN",
    "FIXTURE_PLAN_FILE",
    "FIXTURE_RECLAIM_FILE",
    "FIXTURE_REQUESTS_FILE",
];

/// Returns whether `name` is reserved for the shared allowlist or runtime namespaces.
pub(crate) fn reserved_env_key(name: &str) -> bool {
    ENV_ALLOWLIST.contains(&name)
        || name.starts_with("FIXTURE_")
        || name.starts_with("LD_")
        || name.starts_with("DYLD_")
}

fn approved_acp_extension_env_key(name: &str) -> bool {
    if credential_shaped_env_key(name) {
        return false;
    }
    #[cfg(any(test, debug_assertions))]
    if ACP_FIXTURE_EXTENSION_ENV_ALLOWLIST.contains(&name) {
        return true;
    }
    ACP_EXTENSION_ENV_ALLOWLIST.contains(&name)
}

/// Registration accepts only explicitly approved non-secret extensions outside reserved namespaces.
pub(crate) fn acp_registration_env_key_allowed(name: &str) -> bool {
    !reserved_env_key(name) && approved_acp_extension_env_key(name)
}

/// Final spawn accepts explicitly approved extensions, including fixture names in test or debug builds.
pub(crate) fn acp_spawn_env_key_allowed(name: &str) -> bool {
    approved_acp_extension_env_key(name)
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

/// Maps a validated provider slug to its API key environment variable name.
///
/// Only non-empty ASCII `[a-zA-Z0-9_-]+` slugs up to 64 bytes containing at
/// least one ASCII alphanumeric character are accepted. The explicit
/// `deepseek-official` alias maps to `DEEPSEEK_API_KEY`; other slugs map hyphens
/// to underscores, uppercase ASCII, and append `_API_KEY`.
pub(crate) fn provider_api_key_env_name(provider: &str) -> Option<String> {
    if provider.is_empty()
        || provider.len() > 64
        || !provider.bytes().any(|byte| byte.is_ascii_alphanumeric())
        || !provider
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return None;
    }
    if provider.eq_ignore_ascii_case("deepseek-official") {
        return Some("DEEPSEEK_API_KEY".to_owned());
    }
    let mut name = String::with_capacity(provider.len() + "_API_KEY".len());
    for byte in provider.bytes() {
        let mapped = if byte == b'-' {
            b'_'
        } else {
            byte.to_ascii_uppercase()
        };
        name.push(mapped as char);
    }
    name.push_str("_API_KEY");
    Some(name)
}

/// Appends the matching provider API key from the host environment when present and non-empty.
///
/// Never appends unrelated keys, duplicates existing entries, or modifies `ENV_ALLOWLIST`.
pub(crate) fn append_provider_api_key_env(env: &mut Vec<(String, OsString)>, provider: &str) {
    append_provider_api_key_env_with(env, provider, |key| std::env::var_os(key));
}

pub(crate) fn append_provider_api_key_env_with(
    env: &mut Vec<(String, OsString)>,
    provider: &str,
    mut lookup: impl FnMut(&str) -> Option<OsString>,
) {
    let Some(key) = provider_api_key_env_name(provider) else {
        return;
    };
    if env.iter().any(|(name, _)| name == &key) {
        return;
    }
    if let Some(value) = lookup(&key)
        && !value.is_empty()
    {
        env.push((key, value));
        return;
    }
    if provider.eq_ignore_ascii_case("minimax-code-cn") {
        let fallback = "MINIMAX_API_KEY";
        if env.iter().any(|(name, _)| name == fallback) {
            return;
        }
        if let Some(value) = lookup(fallback)
            && !value.is_empty()
        {
            env.push((fallback.to_owned(), value));
        }
    }
}

/// Clears the child environment and applies only the non-secret allowlist.
#[cfg(any(feature = "claude", feature = "codex"))]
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
        assert_eq!(ENV_ALLOWLIST.len(), 32);
        assert!(ENV_ALLOWLIST.contains(&"OMP_PROFILE"));
        assert!(ENV_ALLOWLIST.contains(&"PI_CONFIG_DIR"));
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
    fn provider_api_key_env_name_validates_slugs_and_maps_aliases() {
        assert_eq!(
            super::provider_api_key_env_name("stepfun-cn").as_deref(),
            Some("STEPFUN_CN_API_KEY")
        );
        assert_eq!(
            super::provider_api_key_env_name("deepseek-official").as_deref(),
            Some("DEEPSEEK_API_KEY")
        );
        assert_eq!(
            super::provider_api_key_env_name("DeepSeek-Official").as_deref(),
            Some("DEEPSEEK_API_KEY")
        );
        assert_eq!(
            super::provider_api_key_env_name("openai").as_deref(),
            Some("OPENAI_API_KEY")
        );
        assert_eq!(
            super::provider_api_key_env_name("minimax-code-cn").as_deref(),
            Some("MINIMAX_CODE_CN_API_KEY")
        );
        assert_eq!(
            super::provider_api_key_env_name("custom_provider-1").as_deref(),
            Some("CUSTOM_PROVIDER_1_API_KEY")
        );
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
            assert_eq!(
                super::provider_api_key_env_name(invalid),
                None,
                "invalid slug accepted: {invalid:?}"
            );
        }
    }

    #[test]
    fn append_provider_api_key_env_forwards_only_matching_non_empty_key() {
        use std::collections::HashMap;
        use std::ffi::OsString;

        let make_lookup = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, OsString> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
                .collect();
            move |key: &str| map.get(key).cloned()
        };

        let mut env = Vec::new();
        super::append_provider_api_key_env_with(
            &mut env,
            "stepfun-cn",
            make_lookup(&[
                ("OPENAI_API_KEY", "openai-val"),
                ("STEPFUN_CN_API_KEY", "stepfun-val"),
            ]),
        );
        assert_eq!(
            env,
            vec![(
                "STEPFUN_CN_API_KEY".to_owned(),
                OsString::from("stepfun-val")
            )]
        );

        // Duplicate entry is ignored.
        super::append_provider_api_key_env_with(
            &mut env,
            "stepfun-cn",
            make_lookup(&[("STEPFUN_CN_API_KEY", "other-val")]),
        );
        assert_eq!(
            env,
            vec![(
                "STEPFUN_CN_API_KEY".to_owned(),
                OsString::from("stepfun-val")
            )]
        );

        // deepseek-official alias forwards DEEPSEEK_API_KEY only.
        let mut env = Vec::new();
        super::append_provider_api_key_env_with(
            &mut env,
            "deepseek-official",
            make_lookup(&[
                ("DEEPSEEK_API_KEY", "ds-val"),
                ("OPENAI_API_KEY", "openai-val"),
            ]),
        );
        assert_eq!(
            env,
            vec![("DEEPSEEK_API_KEY".to_owned(), OsString::from("ds-val"))]
        );

        // Empty primary value is skipped.
        let mut env = Vec::new();
        super::append_provider_api_key_env_with(
            &mut env,
            "openai",
            make_lookup(&[("OPENAI_API_KEY", "")]),
        );
        assert!(env.is_empty());

        // minimax-code-cn prefers MINIMAX_CODE_CN_API_KEY when non-empty.
        let mut env = Vec::new();
        super::append_provider_api_key_env_with(
            &mut env,
            "minimax-code-cn",
            make_lookup(&[
                ("MINIMAX_CODE_CN_API_KEY", "cn-val"),
                ("MINIMAX_API_KEY", "global-val"),
            ]),
        );
        assert_eq!(
            env,
            vec![(
                "MINIMAX_CODE_CN_API_KEY".to_owned(),
                OsString::from("cn-val")
            )]
        );

        // minimax-code-cn falls back to MINIMAX_API_KEY when primary is unset or empty.
        let mut env = Vec::new();
        super::append_provider_api_key_env_with(
            &mut env,
            "minimax-code-cn",
            make_lookup(&[
                ("MINIMAX_CODE_CN_API_KEY", ""),
                ("MINIMAX_API_KEY", "global-val"),
                ("OPENAI_API_KEY", "openai-val"),
            ]),
        );
        assert_eq!(
            env,
            vec![("MINIMAX_API_KEY".to_owned(), OsString::from("global-val"))]
        );

        // minimax-code-cn does not fall back if primary is already present in env.
        let mut env = vec![(
            "MINIMAX_CODE_CN_API_KEY".to_owned(),
            OsString::from("existing"),
        )];
        super::append_provider_api_key_env_with(
            &mut env,
            "minimax-code-cn",
            make_lookup(&[("MINIMAX_API_KEY", "global-val")]),
        );
        assert_eq!(
            env,
            vec![(
                "MINIMAX_CODE_CN_API_KEY".to_owned(),
                OsString::from("existing")
            )]
        );

        // minimax-code-cn does not duplicate MINIMAX_API_KEY if already present in env.
        let mut env = vec![("MINIMAX_API_KEY".to_owned(), OsString::from("existing"))];
        super::append_provider_api_key_env_with(
            &mut env,
            "minimax-code-cn",
            make_lookup(&[("MINIMAX_API_KEY", "other")]),
        );
        assert_eq!(
            env,
            vec![("MINIMAX_API_KEY".to_owned(), OsString::from("existing"))]
        );

        // Invalid slug forwards nothing.
        let mut env = Vec::new();
        super::append_provider_api_key_env_with(
            &mut env,
            "openai/bad",
            make_lookup(&[("OPENAI_API_KEY", "openai-val")]),
        );
        assert!(env.is_empty());
    }

    #[test]
    fn proxy_values_with_userinfo_are_rejected_in_absolute_and_scheme_relative_forms() {
        for value in [
            "http://user:sentinel@proxy.example:8080",
            "https://user:sentinel@proxy.example:8080",
            "socks5://user:pass@proxy.example:1080",
            "//user:sentinel@proxy.example:8080",
            "//user:sentinel@proxy.example:8080/?next=https://target.example",
            "  //user@proxy.example  ",
            "http://user@host",
            "foo_bar://user:pass@proxy.example:8080",
            "////user:pass@proxy.example:8080",
            "//user:pass@proxy.example:8080/path",
            " https://proxy.example:8080",
            "https://proxy.example:8080\n",
            "http://proxy.example:8080\u{7}",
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
            "//proxy.example:8080/?next=https://target.example",
            "proxy.example:8080",
            "socks5://proxy.example:1080",
            "socks5h://proxy.example:1080",
        ] {
            assert!(
                super::proxy_value_is_eligible(OsStr::new(value)),
                "ordinary proxy value was rejected: {value}"
            );
        }
    }

    #[test]
    fn credential_shaped_env_key_rejects_cloud_access_and_signing_markers() {
        for key in [
            "AWS_ACCESS_KEY_ID",
            "AWS_ACCESS_KEY",
            "AZURE_KEY_ID",
            "SERVICE_PRIVATE_KEY",
            "AWS4_SIGNING_KEY",
            "SIGNING",
        ] {
            assert!(super::credential_shaped_env_key(key), "{key}");
        }
        for key in [
            "CUSTOM_MODE",
            "FIXTURE_PLAN",
            "FIXTURE_REQUESTS_FILE",
            "MY_KEY_VALUE",
        ] {
            assert!(!super::credential_shaped_env_key(key), "{key}");
        }
    }

    #[test]
    fn acp_extension_policy_admits_only_explicitly_approved_non_secret_names() {
        for key in [
            "FIXTURE_PLAN",
            "FIXTURE_PID_FILE",
            "AGENTS_HUB_TEST_FORWARD",
        ] {
            assert!(super::acp_spawn_env_key_allowed(key), "{key}");
        }
        assert!(super::acp_registration_env_key_allowed(
            "AGENTS_HUB_TEST_FORWARD"
        ));
        for key in [
            "GITHUB_PAT",
            "AGENTS_HUB_GITHUB_PAT",
            "FIXTURE_GITHUB_PAT",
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
            assert!(!super::acp_spawn_env_key_allowed(key), "{key}");
            assert!(!super::acp_registration_env_key_allowed(key), "{key}");
        }
        for key in [
            "FIXTURE_PLAN",
            "FIXTURE_PID_FILE",
            "FIXTURE_GITHUB_PAT",
            "PATH",
            "HTTPS_PROXY",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
        ] {
            assert!(super::reserved_env_key(key), "{key}");
            assert!(!super::acp_registration_env_key_allowed(key), "{key}");
        }
    }
}
