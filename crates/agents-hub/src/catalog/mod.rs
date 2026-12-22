//! Shared model catalog sanitizers, budget and private working directory.

#[cfg(feature = "acp")]
pub(crate) mod cli;

#[cfg(any(feature = "acp", feature = "codex", feature = "omp-rpc", test))]
use std::path::{Path, PathBuf};
#[cfg(any(feature = "acp", feature = "codex", feature = "omp-rpc", test))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(any(feature = "codex", feature = "omp-rpc"))]
use std::time::Duration;

#[cfg(any(feature = "acp", feature = "codex", feature = "omp-rpc", test))]
use crate::{Refusal, Refused};

/// Maximum byte length of a catalog provider/name-like value.
pub const MAX_CATALOG_NAME_BYTES: usize = 128;
/// Maximum byte length of a catalog model identifier.
pub const MAX_CATALOG_MODEL_BYTES: usize = 256;
/// Maximum byte length of a catalog base URL.
pub const MAX_CATALOG_URL_BYTES: usize = 2048;
/// Default bound for one headless catalog read.
#[cfg(any(feature = "codex", feature = "omp-rpc"))]
pub const DEFAULT_CATALOG_BUDGET: Duration = Duration::from_secs(60);

const MAX_CATALOG_UNBROKEN_ALNUM: usize = 48;
const MAX_CATALOG_MIXED_ALNUM: usize = 32;
const MAX_CATALOG_STRICT_UNBROKEN_ALNUM: usize = 32;
const MAX_CATALOG_QUERY_VALUE_BYTES: usize = 64;

fn catalog_credential_prefixed(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if lower.starts_with("sk-") {
        return lower.starts_with("sk-proj-")
            || lower.starts_with("sk-ant-")
            || segment.len() >= 20;
    }
    [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "xoxc-",
        "xoxe-",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
        || segment.starts_with("AKIA")
        || segment.starts_with("ASIA")
        || segment.starts_with("AIza")
        || segment.starts_with("ya29.")
        || (segment.starts_with("eyJ") && segment.len() > 16)
}

fn catalog_credential_word(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if matches!(
        compact.as_str(),
        "apikey"
            | "privatekey"
            | "accesskey"
            | "secretkey"
            | "sessionkey"
            | "accesstoken"
            | "authtoken"
            | "authsecret"
            | "authkey"
            | "refreshtoken"
            | "idtoken"
    ) {
        return true;
    }
    let parts: Vec<&str> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.iter().any(|part| {
        matches!(
            *part,
            "secret"
                | "password"
                | "passwd"
                | "credential"
                | "credentials"
                | "bearer"
                | "authorization"
        )
    }) {
        return true;
    }
    parts.windows(2).any(|pair| {
        matches!(
            (pair[0], pair[1]),
            ("api", "key")
                | ("private", "key")
                | ("access", "key")
                | ("secret", "key")
                | ("session", "key")
                | ("access", "token")
                | ("auth", "token")
                | ("auth", "secret")
                | ("auth", "key")
                | ("refresh", "token")
                | ("id", "token")
        )
    })
}

fn catalog_long_unbroken_alnum(segment: &str) -> bool {
    let mut run = 0_usize;
    let mut upper = false;
    let mut lower = false;
    let mut digit = false;
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() {
            run += 1;
            upper |= byte.is_ascii_uppercase();
            lower |= byte.is_ascii_lowercase();
            digit |= byte.is_ascii_digit();
            if run >= MAX_CATALOG_UNBROKEN_ALNUM
                || (run >= MAX_CATALOG_MIXED_ALNUM && upper && lower && digit)
            {
                return true;
            }
        } else {
            run = 0;
            upper = false;
            lower = false;
            digit = false;
        }
    }
    false
}

fn catalog_credential_like(segment: &str) -> bool {
    catalog_credential_prefixed(segment)
        || catalog_credential_word(segment)
        || catalog_long_unbroken_alnum(segment)
}

fn catalog_strict_long_unbroken_alnum(segment: &str) -> bool {
    let mut run = 0_usize;
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() {
            run += 1;
            if run >= MAX_CATALOG_STRICT_UNBROKEN_ALNUM {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn catalog_strict_credential_word(segment: &str) -> bool {
    if catalog_credential_word(segment) {
        return true;
    }
    let lower = segment.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if matches!(
        compact.as_str(),
        "token"
            | "auth"
            | "key"
            | "secret"
            | "password"
            | "passwd"
            | "credential"
            | "credentials"
            | "bearer"
            | "authorization"
    ) {
        return true;
    }
    lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .any(|part| matches!(part, "token" | "auth" | "key"))
}

fn catalog_strict_credential_like(segment: &str) -> bool {
    catalog_credential_prefixed(segment)
        || catalog_strict_credential_word(segment)
        || catalog_strict_long_unbroken_alnum(segment)
}

fn catalog_userinfo_like(value: &str) -> bool {
    value
        .split_once('@')
        .is_some_and(|(before, _)| before.contains(':'))
}

/// Returns whether `value` is a safe catalog provider name or API label.
#[must_use]
pub(crate) fn safe_catalog_name(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_NAME_BYTES
        || value.trim() != value
        || value.starts_with('.')
        || value.ends_with('.')
        || value.starts_with('/')
        || value.contains("..")
        || value.contains("://")
        || catalog_userinfo_like(value)
        || catalog_strict_credential_like(value)
    {
        return false;
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+' | b'@' | b':')
    }) {
        return false;
    }
    !value.split([':', '@']).any(catalog_strict_credential_like)
}

/// Returns whether `value` is a safe catalog model identifier.
#[must_use]
pub(crate) fn safe_catalog_model_id(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_MODEL_BYTES
        || value.trim() != value
        || value.starts_with('/')
        || value.starts_with('.')
        || value.contains("..")
        || value.contains("://")
        || value.contains(":/")
    {
        return false;
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'+' | b':' | b'/' | b'@')
    }) {
        return false;
    }
    if value.split('/').any(|segment| {
        catalog_userinfo_like(segment)
            || catalog_credential_like(segment)
            || segment.split([':', '@']).any(catalog_credential_like)
    }) {
        return false;
    }
    !value.split('/').any(str::is_empty)
}

/// Returns whether `authority` is a safe host with optional port.
#[must_use]
pub(crate) fn safe_catalog_authority(authority: &str) -> bool {
    if authority.is_empty() || catalog_strict_long_unbroken_alnum(authority) {
        return false;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, suffix)) = rest.split_once(']') else {
            return false;
        };
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        return suffix.is_empty()
            || suffix
                .strip_prefix(':')
                .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.len() > 253
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        || catalog_strict_credential_like(host)
    {
        return false;
    }
    match port {
        Some(port) => port.parse::<u16>().is_ok_and(|port| port > 0),
        None => true,
    }
}

/// Returns whether `value` is a safe `http`/`https` catalog base URL.
#[must_use]
pub(crate) fn safe_catalog_base_url(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_URL_BYTES
        || value.trim() != value
        || value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '#' | '\\' | '%'))
    {
        return false;
    }
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let boundary = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(boundary);
    if authority.contains('@') || !safe_catalog_authority(authority) {
        return false;
    }
    if tail.is_empty() {
        return true;
    }
    let (path, query) = match tail.split_once('?') {
        Some((path, query)) => {
            if query.is_empty() || query.contains('?') {
                return false;
            }
            (path, Some(query))
        }
        None => (tail, None),
    };
    if !path.is_empty() {
        let Some(path) = path.strip_prefix('/') else {
            return false;
        };
        if !path.is_empty() {
            if path.starts_with('/') {
                return false;
            }
            let mut segments = path.split('/').peekable();
            while let Some(segment) = segments.next() {
                if segment == "." || segment == ".." {
                    return false;
                }
                if segment.is_empty() && segments.peek().is_some() {
                    return false;
                }
                if !segment.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(
                            byte,
                            b'-' | b'_'
                                | b'.'
                                | b'~'
                                | b':'
                                | b'@'
                                | b'!'
                                | b'$'
                                | b'&'
                                | b'\''
                                | b'('
                                | b')'
                                | b'*'
                                | b'+'
                                | b','
                                | b';'
                                | b'='
                        )
                }) {
                    return false;
                }
                if segment.split([':', '@']).any(|part| {
                    catalog_credential_prefixed(part) || catalog_strict_credential_word(part)
                }) || catalog_long_unbroken_alnum(segment)
                {
                    return false;
                }
            }
        }
    }
    if let Some(query) = query {
        for pair in query.split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                return false;
            };
            if key.is_empty()
                || value.is_empty()
                || value.len() > MAX_CATALOG_QUERY_VALUE_BYTES
                || !key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
                || catalog_sensitive_query_key(key)
                || !value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(byte, b'.' | b'_' | b'-' | b'~' | b':' | b',')
                })
            {
                return false;
            }
            if catalog_strict_credential_like(value) {
                return false;
            }
        }
    }
    true
}

fn catalog_sensitive_query_key(key: &str) -> bool {
    let compact: String = key
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    matches!(
        compact.as_str(),
        "sig"
            | "signature"
            | "key"
            | "apikey"
            | "token"
            | "accesstoken"
            | "authtoken"
            | "secret"
            | "auth"
            | "authorization"
            | "password"
            | "passwd"
            | "credential"
            | "credentials"
    ) || catalog_credential_word(key)
}

/// Filters a catalog through the kernel's credential and host-detail boundary.
pub(crate) fn sanitize_catalog(mut catalog: crate::ModelCatalog) -> crate::ModelCatalog {
    catalog.providers.retain_mut(|provider| {
        if !safe_catalog_name(&provider.id) {
            return false;
        }
        provider.models.retain(|model| {
            safe_catalog_model_id(&model.model_id)
                && model.api.as_deref().is_none_or(safe_catalog_name)
                && model.base_url.as_deref().is_none_or(safe_catalog_base_url)
        });
        !provider.models.is_empty()
    });
    catalog
}

/// A fresh private working directory for one headless catalog call.
#[cfg(any(feature = "acp", feature = "codex", feature = "omp-rpc", test))]
pub(crate) struct CatalogCwd(PathBuf);

#[cfg(any(feature = "acp", feature = "codex", feature = "omp-rpc", test))]
impl CatalogCwd {
    pub(crate) fn new() -> Result<Self, Refused> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir();
        for _ in 0..100 {
            let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("agents-hub-catalog-{}-{nonce}", std::process::id()));
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        Err(Refused {
            code: Refusal::SpawnFailed,
            message: "catalog working directory cannot be created".to_owned(),
            source: None,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(any(feature = "acp", feature = "codex", feature = "omp-rpc", test))]
impl Drop for CatalogCwd {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_sanitizer_accepts_benign_catalog_values() {
        for value in [
            "openai",
            "provider:scoped",
            "auth0-model",
            "sk-chat",
            "gpt-5.4",
        ] {
            assert!(safe_catalog_name(value), "name should accept: {value}");
        }
        let lowercase40 = "a".repeat(40);
        for value in [
            "openai/gpt-5.4",
            "alibaba-cn/antdigital/Ling-3.1-flash",
            "sk-chat",
            "gpt-token",
            "auth0-model",
            "provider:scoped",
            "provider:scoped/model@latest",
            "anthropic/claude@latest",
            lowercase40.as_str(),
        ] {
            assert!(
                safe_catalog_model_id(value),
                "model id should accept: {value}"
            );
        }
        for value in [
            "alpha.example",
            "127.0.0.1:43117",
            "host:8080",
            "[::1]:8080",
        ] {
            assert!(
                safe_catalog_authority(value),
                "authority should accept: {value}"
            );
        }
        for value in [
            "http://127.0.0.1:43117/v1",
            "http://[::1]:8080/v1",
            "https://example.test/openai?api-version=2024-06-01",
            "https://host/?api-version=2024-06-01",
            "https://gateway.example/v1/accounts/023e105f4ecef8ad9ca31a8372d0c353/openai?region=us-east-1&api-version=2024-06-01",
            "https://gateway.example/v1/models/gemini-2.0-flash:generateContent",
        ] {
            assert!(
                safe_catalog_base_url(value),
                "base url should accept: {value}"
            );
        }
    }

    #[test]
    fn catalog_sanitizer_rejects_credentials_and_unsafe_values() {
        let lowercase40 = "a".repeat(40);
        let lowercase48 = "a".repeat(48);
        let mixed = format!("aB3{}", "a".repeat(29));
        let lowercase_path = format!("https://host/{lowercase48}");
        for value in [
            "sk-proj-abcdef",
            "sk-aaaaaaaaaaaaaaaaa",
            "ghp_x",
            "AKIA",
            "AIza",
            "eyJaaaaaaaaaaaaaa",
            "api_key",
            "secret",
            "password",
            "passwd",
            "credentials",
            "bearer",
            "authorization",
            "gpt-token",
            "token",
            "auth",
            "key",
            lowercase40.as_str(),
            lowercase48.as_str(),
            mixed.as_str(),
            "user:pass@gateway.example",
            "/absolute",
            ".leading",
            "..",
            "https://host",
        ] {
            assert!(!safe_catalog_name(value), "name should reject: {value}");
        }
        for value in [
            "sk-proj-abcdef",
            "sk-aaaaaaaaaaaaaaaaa",
            "ghp_x",
            "AKIA",
            "AIza",
            "eyJaaaaaaaaaaaaaa",
            "api_key",
            "access_token",
            "auth_secret",
            "openai/access:token",
            "openai/auth@key",
            "user:pass@host/v1",
            lowercase48.as_str(),
            mixed.as_str(),
            "user:pass@gateway.example",
            "/absolute",
            "../escape",
            "https://host/v1",
            "org/secret-token",
        ] {
            assert!(
                !safe_catalog_model_id(value),
                "model id should reject: {value}"
            );
        }
        for value in [
            "https://user@host/",
            "https://user:pass@host/",
            "https://host/?token=x",
            "https://host/#frag",
            "https://host/?api-version=x&sig=y",
            "https://host/?api-version=",
            "https://host/?api-version=a?b",
            "https://example.test/v1?api-version=sk-proj-abcdef",
            "https://example.test/v1@ghp_x",
            "https://example.test/v1?api-version=ghp_x",
            "https://example.test/v1?api-version=access_token",
            "https://example.test/v1?api-version=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "https://host/token",
            "https://host/auth/v1",
            "https://host/key",
            lowercase_path.as_str(),
            "https://host/?api-version=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "https://host/%2e",
            "https://host\\path",
            "https://host/secret/v1",
            "file://localhost/x",
            "https://host/\n",
            "https://host:0/v1",
            "https://host/se-cret",
            "https://host/pass.word",
            "https://host/be-arer",
            "https://host/to-ken",
            "https://host/?api-version=se-cret",
            "https://host/?api-version=pass.word",
            "https://host/?api-version=be-arer",
            "https://host/?api-version=to-ken",
        ] {
            assert!(
                !safe_catalog_base_url(value),
                "base url should reject: {value}"
            );
        }
        let long_zero_port = format!("{}1", "0".repeat(31));
        for value in [
            "se-cret".to_owned(),
            "pass.word".to_owned(),
            "be-arer".to_owned(),
            "to-ken".to_owned(),
        ] {
            assert!(!safe_catalog_name(&value), "name should reject: {value}");
        }
        for value in [
            format!("host:{long_zero_port}"),
            format!("[::1]:{long_zero_port}"),
            "a".repeat(32),
        ] {
            assert!(
                !safe_catalog_authority(&value),
                "authority should reject: {value}"
            );
        }
        assert!(!safe_catalog_base_url(&format!(
            "https://host:{long_zero_port}/v1"
        )));
    }

    #[test]
    fn catalog_cwd_is_private_and_removed_on_drop() {
        let cwd = CatalogCwd::new().expect("catalog cwd");
        let path = cwd.path().to_path_buf();
        assert!(path.starts_with(std::env::temp_dir()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path)
                    .expect("cwd metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        drop(cwd);
        assert!(!path.exists());
    }
}
