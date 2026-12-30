//! Shared model catalog sanitizers, budget and private working directory.

pub(crate) mod cli;

use std::path::{Path, PathBuf};
#[cfg(any(feature = "codex", feature = "omp-rpc"))]
use std::time::Duration;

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
const MAX_CATALOG_TEXT_BYTES: usize = 512;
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
            | "token"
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

fn catalog_credential_word_or_prefix(segment: &str) -> bool {
    catalog_credential_prefixed(segment) || catalog_credential_word(segment)
}

fn catalog_percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes
                .get(index + 1)
                .and_then(|byte| (*byte as char).to_digit(16))?;
            let low = bytes
                .get(index + 2)
                .and_then(|byte| (*byte as char).to_digit(16))?;
            let byte = (high * 16 + low) as u8;
            if matches!(byte, 0 | b'.' | b'/' | b'\\') || byte.is_ascii_control() {
                return None;
            }
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn catalog_segment_credential_like(segment: &str) -> bool {
    catalog_userinfo_like(segment)
        || segment.split([':', '@']).any(catalog_credential_prefixed)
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

pub(crate) fn is_unicode_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

fn catalog_host_path_like(value: &str) -> bool {
    if value.contains('\\') {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    if lower.contains("$home/") || lower.contains("${home}/") {
        return true;
    }
    if value.contains("../") || value.contains("/../") || value.ends_with("/..") {
        return true;
    }
    let chars: Vec<char> = value.chars().collect();
    for (index, &ch) in chars.iter().enumerate() {
        if ch != '/' {
            continue;
        }
        let path_start = match index.checked_sub(1).map(|index| chars[index]) {
            None | Some('~') => true,
            Some(prev) if prev.is_whitespace() => chars
                .get(index + 1)
                .is_some_and(|next| !next.is_whitespace()),
            Some(prev) => !prev.is_alphanumeric() && !matches!(prev, '.' | '_' | '-' | '/' | ':'),
        };
        if path_start {
            return true;
        }
    }
    value.split_whitespace().any(|part| {
        let bytes = part.as_bytes();
        let trimmed = part.trim_start_matches(|ch: char| !ch.is_alphanumeric());
        let trimmed_bytes = trimmed.as_bytes();
        (part.len() > 1 && part.starts_with('/'))
            || part.starts_with("~/")
            || part == ".."
            || part.starts_with("../")
            || part.starts_with("./")
            || part.contains("/../")
            || part.ends_with("/..")
            || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            || (trimmed_bytes.len() >= 3
                && trimmed_bytes[0].is_ascii_alphabetic()
                && trimmed_bytes[1] == b':'
                && trimmed_bytes[2] == b'/')
    })
}

fn catalog_credential_label(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    for (index, &ch) in chars.iter().enumerate() {
        if !matches!(ch, ':' | '=') {
            continue;
        }
        if ch == ':' && chars.get(index + 1) == Some(&'/') {
            continue;
        }
        let mut end = index;
        while end > 0 && chars[end - 1].is_whitespace() {
            end -= 1;
        }
        let mut begin = end;
        while begin > 0
            && (chars[begin - 1].is_ascii_alphanumeric() || matches!(chars[begin - 1], '_' | '-'))
        {
            begin -= 1;
        }
        if begin == end {
            continue;
        }
        let label: String = chars[begin..end].iter().collect();
        if catalog_credential_word(&label) {
            return true;
        }
    }
    false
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
        || catalog_credential_like(value)
    {
        return false;
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+' | b'@' | b':')
    }) {
        return false;
    }
    !value.split([':', '@']).any(catalog_credential_like)
}

/// Returns whether `value` is safe free text such as a display name or description.
#[must_use]
pub(crate) fn safe_catalog_text(value: &str) -> bool {
    if value.is_empty()
        || value.len() > MAX_CATALOG_TEXT_BYTES
        || value.trim().is_empty()
        || value
            .chars()
            .any(|ch| ch.is_control() || is_unicode_format(ch))
        || value.contains("://")
        || catalog_userinfo_like(value)
        || catalog_host_path_like(value)
        || catalog_credential_label(value)
        || catalog_credential_word(value)
    {
        return false;
    }
    value.split_whitespace().all(|part| {
        let part = part
            .trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_' | '.'));
        part.is_empty() || (!catalog_userinfo_like(part) && !catalog_credential_prefixed(part))
    })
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
            || catalog_credential_word_or_prefix(segment)
            || segment
                .split([':', '@'])
                .any(catalog_credential_word_or_prefix)
    }) {
        return false;
    }
    !value.split('/').any(str::is_empty)
}

/// Returns whether `authority` is a safe host with optional port.
#[must_use]
pub(crate) fn safe_catalog_authority(authority: &str) -> bool {
    if authority.is_empty() || catalog_credential_like(authority) {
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
            || suffix.strip_prefix(':').is_some_and(|port| {
                port.len() <= 5 && port.parse::<u16>().is_ok_and(|port| port > 0)
            });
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
        || catalog_credential_like(host)
    {
        return false;
    }
    match port {
        Some(port) => port.len() <= 5 && port.parse::<u16>().is_ok_and(|port| port > 0),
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
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '#' | '\\'))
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
            let Some(decoded_path) = catalog_percent_decode(path) else {
                return false;
            };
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
                                | b'%'
                        )
                }) {
                    return false;
                }
                if catalog_segment_credential_like(segment) {
                    return false;
                }
            }
            for segment in decoded_path.split('/') {
                if segment == "." || segment == ".." || catalog_segment_credential_like(segment) {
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

/// Filters one model through the catalog's model-level credential and host-detail rules.
/// Returns `None` when the model identifier itself is unsafe.
pub(crate) fn sanitize_model(mut model: crate::ModelInfo) -> Option<crate::ModelInfo> {
    if !safe_catalog_model_id(&model.model_id) {
        return None;
    }
    if model.provider.as_deref().is_some_and(|value| {
        !safe_catalog_name(value) || value == crate::ProviderInfo::HOST_MANAGED_ID
    }) {
        model.provider = None;
    }
    if model
        .api
        .as_deref()
        .is_some_and(|value| !safe_catalog_name(value))
    {
        model.api = None;
    }
    if model
        .base_url
        .as_deref()
        .is_some_and(|value| !safe_catalog_base_url(value))
    {
        model.base_url = None;
    }
    if model
        .display_name
        .as_deref()
        .is_some_and(|value| !safe_catalog_text(value))
    {
        model.display_name = None;
    }
    if model
        .description
        .as_deref()
        .is_some_and(|value| !safe_catalog_text(value))
    {
        model.description = None;
    }
    model.capabilities.retain(|value| safe_catalog_name(value));
    model
        .input_modalities
        .retain(|value| safe_catalog_name(value));
    model
        .reasoning_efforts
        .retain(|value| safe_catalog_name(value));
    model.service_tiers.retain(|value| safe_catalog_name(value));
    if model
        .default_reasoning_effort
        .as_deref()
        .is_some_and(|value| !safe_catalog_name(value))
    {
        model.default_reasoning_effort = None;
    }
    if model
        .upgrade
        .as_deref()
        .is_some_and(|value| !safe_catalog_model_id(value))
    {
        model.upgrade = None;
    }
    Some(model)
}

/// Filters a catalog through the kernel's credential and host-detail boundary.
pub(crate) fn sanitize_catalog(mut catalog: crate::ModelCatalog) -> crate::ModelCatalog {
    use crate::{ProviderInfo, ProviderKind};

    let mut dropped = catalog.dropped_count;
    let mut providers = Vec::with_capacity(catalog.providers.len());
    for mut provider in catalog.providers {
        let id_safe = safe_catalog_name(&provider.id);
        let kind_matches = match provider.kind {
            ProviderKind::Real => provider.id != ProviderInfo::HOST_MANAGED_ID,
            ProviderKind::HostManaged => provider.id == ProviderInfo::HOST_MANAGED_ID,
        };
        if !id_safe || !kind_matches {
            dropped += 1 + provider.models.len();
            continue;
        }
        if provider
            .display_name
            .as_deref()
            .is_some_and(|value| !safe_catalog_text(value))
        {
            provider.display_name = None;
        }
        if provider
            .provider_type
            .as_deref()
            .is_some_and(|value| !safe_catalog_name(value))
        {
            provider.provider_type = None;
        }
        if provider
            .base_url
            .as_deref()
            .is_some_and(|value| !safe_catalog_base_url(value))
        {
            provider.base_url = None;
        }
        provider.models = std::mem::take(&mut provider.models)
            .into_iter()
            .filter_map(|model| match sanitize_model(model) {
                Some(model) => Some(model),
                None => {
                    dropped += 1;
                    None
                }
            })
            .collect();
        if provider.kind == ProviderKind::HostManaged {
            provider.is_default = false;
            provider.can_edit = false;
        }
        if provider.models.is_empty() {
            dropped += 1;
            continue;
        }
        providers.push(provider);
    }
    catalog.providers = providers;

    let provider_exists = catalog.default_provider.as_deref().is_some_and(|id| {
        catalog
            .providers
            .iter()
            .any(|provider| provider.kind == ProviderKind::Real && provider.id == id)
    });
    if !provider_exists {
        catalog.default_provider = None;
    }
    if catalog.default_provider.is_none() {
        catalog.default_provider = catalog
            .providers
            .iter()
            .find(|provider| provider.kind == ProviderKind::Real && provider.is_default)
            .map(|provider| provider.id.clone());
    }
    let model_in_provider = |provider_id: &str, model_id: &str| {
        catalog.providers.iter().any(|provider| {
            provider.id == provider_id
                && provider
                    .models
                    .iter()
                    .any(|model| model.model_id == model_id)
        })
    };
    let model_exists = match (
        catalog.default_provider.as_deref(),
        catalog.default_model.as_deref(),
    ) {
        (Some(provider_id), Some(model_id)) => model_in_provider(provider_id, model_id),
        (None, Some(model_id)) => catalog.providers.iter().any(|provider| {
            provider
                .models
                .iter()
                .any(|model| model.model_id == model_id)
        }),
        (_, None) => false,
    };
    if !model_exists {
        catalog.default_model = None;
    }
    if catalog.default_model.is_none() {
        let default_model = match catalog.default_provider.as_deref() {
            Some(provider_id) => catalog
                .providers
                .iter()
                .find(|provider| provider.id == provider_id)
                .and_then(|provider| provider.models.iter().find(|model| model.is_default))
                .map(|model| model.model_id.clone()),
            None => catalog
                .providers
                .iter()
                .flat_map(|provider| provider.models.iter())
                .find(|model| model.is_default)
                .map(|model| model.model_id.clone()),
        };
        catalog.default_model = default_model;
    }
    catalog.dropped_count = dropped;
    catalog
}

/// Creates one owner-private directory (mode 0700 on Unix).
#[cfg_attr(not(unix), allow(unused_mut))]
pub(crate) fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// A fresh private working directory for one headless catalog call.
pub(crate) struct CatalogCwd(PathBuf);

impl CatalogCwd {
    pub(crate) fn new() -> Result<Self, Refused> {
        crate::driver_io::create_private_temp_dir("agents-hub-catalog")
            .map(Self)
            .map_err(|_| {
                Refused {
                    code: Refusal::SpawnFailed,
                    message: "catalog working directory cannot be created".to_owned(),
                    source: None,
                    prompt_dispatched: false,
                }
                .with_stage(crate::refusal::FailureStage::Catalog)
            })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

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
        let lowercase40 = "a".repeat(40);
        let lowercase48 = "a".repeat(48);
        let mixed32 = format!("aB3{}", "a".repeat(29));
        for value in [
            "openai",
            "provider:scoped",
            "auth0-model",
            "sk-chat",
            "gpt-5.4",
            "gpt-token",
            "keygen",
            "my-auth-gateway",
            lowercase40.as_str(),
        ] {
            assert!(safe_catalog_name(value), "name should accept: {value}");
        }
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
            lowercase48.as_str(),
            mixed32.as_str(),
            "us.anthropic.claude-3-5-sonnet-20241022-v2:0",
            "projects/my-proj/locations/us-central1/publishers/google/models/gemini-2.5-pro-preview-05-06",
            "ft:gpt-4o-mini-2024-07-18:my-org:custom-model:9abc1234",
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
            "my-auth-gateway.example",
            lowercase40.as_str(),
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
            "https://gateway.example/auth/v1",
            "https://gateway.example/token",
            "https://gateway.example/key",
            "https://gateway.example/v1/my-auth",
            "https://gateway.example/v1/public-key",
            "https://gateway.example/v1/projects/p/locations/global/models/gemini%3Astream",
            "https://host/v1",
        ] {
            assert!(
                safe_catalog_base_url(value),
                "base url should accept: {value}"
            );
        }
    }

    #[test]
    fn catalog_sanitizer_rejects_credentials_and_unsafe_values() {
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
            "token",
            "auth",
            "key",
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
            "openai/token",
            "openai/auth",
            "openai/to-ken",
            "user:pass@host/v1",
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
            lowercase_path.as_str(),
            "https://host/?api-version=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "https://host/%2e",
            "https://host/%2f",
            "https://host/%5c",
            "https://host/%00",
            "https://host/%zz",
            "https://host\\path",
            "file://localhost/x",
            "https://host/\n",
            "https://host:0/v1",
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
        for value in ["https://host/v1", "http://gateway.example:8080/v1"] {
            assert!(
                safe_catalog_base_url(value),
                "base url should accept: {value}"
            );
        }
        for value in [
            "token",
            "auth",
            "key",
            "sk-proj-abcdef",
            mixed.as_str(),
            lowercase48.as_str(),
        ] {
            assert!(
                !safe_catalog_authority(value),
                "authority should reject: {value}"
            );
            assert!(
                !safe_catalog_base_url(&format!("https://{value}/v1")),
                "base url should reject credential authority: {value}"
            );
        }
        assert!(safe_catalog_name("gpt-token"));
        for value in [
            format!("host:{long_zero_port}"),
            format!("[::1]:{long_zero_port}"),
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
    fn catalog_base_url_rejects_percent_encoded_credentials_and_accepts_legal_urls() {
        let encoded_long = format!("https://gateway.example/{}", "%61".repeat(48));
        for value in [
            "https://gateway.example/%73k-proj-abcdef",
            "https://gateway.example/%73k-ant-abcdef",
            "https://gateway.example/%67hp_abcdef",
            "https://gateway.example/v1/%41%4b%49%41QWERTYUIOP",
            "https://gateway.example/v1/%65yJabcdefghijklmnop",
            encoded_long.as_str(),
            "https://gateway.example/%75ser%3Ap%61ss@host/v1",
            "https://gateway.example/%2E%2E/v1",
            "https://gateway.example/v1%2",
            "https://gateway.example/v1/%",
        ] {
            assert!(
                !safe_catalog_base_url(value),
                "base url should reject percent-encoded credential: {value}"
            );
        }
        for value in [
            "https://gateway.example/v1/%66iles",
            "https://gateway.example/v1/projects/p/models/gemini%3Astream",
        ] {
            assert!(
                safe_catalog_base_url(value),
                "base url should accept legal percent-encoded path: {value}"
            );
        }

        let rejected = sanitize_model(crate::ModelInfo::new(
            "model".to_owned(),
            None,
            Some("https://gateway.example/%73k-proj-abcdef".to_owned()),
        ))
        .expect("safe model id survives");
        assert!(rejected.base_url.is_none());
        let accepted = sanitize_model(crate::ModelInfo::new(
            "model".to_owned(),
            None,
            Some("https://gateway.example/v1/%66iles".to_owned()),
        ))
        .expect("safe model id survives");
        assert_eq!(
            accepted.base_url.as_deref(),
            Some("https://gateway.example/v1/%66iles")
        );
    }
    #[test]
    fn catalog_sanitizer_keeps_models_with_invalid_optional_fields() {
        use crate::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo};

        let catalog = ModelCatalog::customizable(
            CatalogSource::CliRecipe,
            vec![ProviderInfo::new(
                "gateway".to_owned(),
                vec![
                    ModelInfo::new(
                        "valid-model".to_owned(),
                        Some("bad api value".to_owned()),
                        Some("not-a-url".to_owned()),
                    )
                    .with_display_name(Some("Valid Model".to_owned()))
                    .with_description(Some("A safe description".to_owned()))
                    .with_capabilities(vec![
                        "chat".to_owned(),
                        "api_key".to_owned(),
                        "reasoning".to_owned(),
                    ])
                    .with_reasoning_efforts(vec![
                        "off".to_owned(),
                        "none".to_owned(),
                        "low".to_owned(),
                        "sk-proj-abcdef".to_owned(),
                    ])
                    .with_default_reasoning_effort(Some("secret".to_owned()))
                    .with_upgrade(Some("next".to_owned())),
                ],
            )],
        )
        .sanitized();
        assert_eq!(catalog.dropped_count, 0);
        assert_eq!(catalog.providers.len(), 1);
        let model = &catalog.providers[0].models[0];
        assert_eq!(model.model_id, "valid-model");
        assert!(model.api.is_none());
        assert!(model.base_url.is_none());
        assert_eq!(model.display_name.as_deref(), Some("Valid Model"));
        assert_eq!(model.description.as_deref(), Some("A safe description"));
        assert_eq!(model.capabilities, vec!["chat", "reasoning"]);
        assert_eq!(model.reasoning_efforts, vec!["off", "none", "low"]);
        assert!(model.default_reasoning_effort.is_none());
        assert_eq!(model.upgrade.as_deref(), Some("next"));

        let scrubbed = sanitize_model(
            ModelInfo::new(
                "scrubbed".to_owned(),
                Some("bad api value".to_owned()),
                Some("https://user:pass@gateway.example/v1".to_owned()),
            )
            .with_display_name(Some("/Users/alice/.config/app".to_owned()))
            .with_description(Some("../..".to_owned()))
            .with_capabilities(vec!["chat".to_owned(), "api_key".to_owned()]),
        )
        .expect("safe model id survives");
        assert_eq!(scrubbed.model_id, "scrubbed");
        assert!(scrubbed.api.is_none());
        assert!(scrubbed.base_url.is_none());
        assert!(scrubbed.display_name.is_none());
        assert!(scrubbed.description.is_none());
        assert_eq!(scrubbed.capabilities, vec!["chat"]);
        assert!(sanitize_model(ModelInfo::new("bad model".to_owned(), None, None)).is_none());
    }

    #[test]
    fn catalog_sanitizer_counts_removed_providers_and_models_without_names() {
        use crate::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo, ProviderKind};

        let catalog = ModelCatalog::customizable(
            CatalogSource::CliRecipe,
            vec![
                ProviderInfo::new(
                    "sk-proj-abcdef".to_owned(),
                    vec![
                        ModelInfo::new("m1".to_owned(), None, None),
                        ModelInfo::new("m2".to_owned(), None, None),
                    ],
                ),
                ProviderInfo::new(
                    "gateway".to_owned(),
                    vec![
                        ModelInfo::new("good".to_owned(), None, None),
                        ModelInfo::new("bad model".to_owned(), None, None),
                    ],
                ),
                ProviderInfo::new(
                    ProviderInfo::HOST_MANAGED_ID.to_owned(),
                    vec![ModelInfo::new("real-using-reserved".to_owned(), None, None)],
                ),
                ProviderInfo::new(
                    "fake-host-managed".to_owned(),
                    vec![ModelInfo::new("hm".to_owned(), None, None)],
                )
                .with_kind(ProviderKind::HostManaged),
                ProviderInfo::new("empty".to_owned(), Vec::new()),
            ],
        );
        let sanitized = catalog.sanitized().sanitized();
        assert_eq!(sanitized.providers.len(), 1);
        assert_eq!(sanitized.providers[0].id, "gateway");
        assert_eq!(sanitized.providers[0].models.len(), 1);
        assert_eq!(sanitized.providers[0].models[0].model_id, "good");
        // Removed: invalid provider (1 + 2 models), bad model (1),
        // reserved id on Real provider (1 + 1), HostManaged mismatch (1 + 1),
        // empty provider (1) = 9.
        assert_eq!(sanitized.dropped_count, 9);
        let encoded = serde_json::to_string(&sanitized).expect("encode sanitized catalog");
        assert!(!encoded.contains("sk-proj-abcdef"));
    }

    #[test]
    fn catalog_sanitizer_repairs_defaults_and_host_managed_rules() {
        use crate::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo};

        let real = ProviderInfo::new(
            "real".to_owned(),
            vec![
                ModelInfo::new("first".to_owned(), None, None),
                ModelInfo::new("default-model".to_owned(), None, None).with_is_default(true),
            ],
        )
        .with_is_default(true);
        let catalog = ModelCatalog::customizable(
            CatalogSource::CliRecipe,
            vec![
                real.clone(),
                ProviderInfo::host_managed(vec![
                    ModelInfo::new("hm-default".to_owned(), None, None).with_is_default(true),
                ]),
            ],
        )
        .with_default_provider(Some("removed-provider".to_owned()))
        .with_default_model(Some("removed-model".to_owned()));
        let sanitized = catalog.sanitized();
        assert_eq!(sanitized.default_provider.as_deref(), Some("real"));
        assert_eq!(sanitized.default_model.as_deref(), Some("default-model"));
        assert_eq!(sanitized.dropped_count, 0);

        let host_only = ModelCatalog::readonly(
            CatalogSource::CliRecipe,
            vec![ProviderInfo::host_managed(vec![
                ModelInfo::new("hm-model".to_owned(), None, None).with_is_default(true),
            ])],
            crate::readonly_reason::HOST_MANAGED_DESTINATION,
        )
        .with_default_provider(Some(ProviderInfo::HOST_MANAGED_ID.to_owned()));
        let sanitized = host_only.sanitized();
        assert!(sanitized.default_provider.is_none());
        assert_eq!(sanitized.default_model.as_deref(), Some("hm-model"));
        assert!(!sanitized.providers[0].is_default);
        assert!(!sanitized.providers[0].can_edit);
    }

    #[test]
    fn catalog_sanitizer_drops_unsafe_free_text_and_keeps_harmless_names() {
        use crate::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo};

        assert!(safe_catalog_text("Kimi K2"));
        assert!(safe_catalog_text("gpt-token gateway"));
        assert!(safe_catalog_text("A model with punctuation, too."));
        assert!(safe_catalog_text("Claude 3.5 Sonnet (latest)"));
        assert!(safe_catalog_text("Model & Co"));
        assert!(safe_catalog_text("Kimi · K2"));
        assert!(safe_catalog_text("Acme — Fast"));
        assert!(safe_catalog_text("1M token context"));
        assert!(safe_catalog_text("Fast coding/reasoning model"));
        assert!(safe_catalog_text("..."));
        assert!(safe_catalog_text("GPT-4o/mini"));
        assert!(safe_catalog_text("Claude 3.5 / Sonnet"));
        assert!(safe_catalog_text("中文/英文"));
        assert!(safe_catalog_text("openai/gpt-5"));
        let too_long = "a".repeat(513);
        for value in [
            "",
            "   ",
            "api_key",
            "api key",
            "sk-proj-abcdefghijklmnopqrstuvwxyz",
            "ghp_secret",
            "/Users/alice/.config/app",
            "Default (/Users/alice/.config)",
            "path=/Users/alice/.config",
            "Home is $HOME/.config/app",
            "~/.config/app",
            "../..",
            "C:\\Users\\alice",
            "See /Users/alice/.agy/README",
            "token: abc",
            "key: abc",
            "auth: abc",
            "token = abc",
            "secret",
            "password",
            "token",
            "to-ken",
            "pass.word",
            "be-arer",
            too_long.as_str(),
            "https://gateway.example/v1",
            "user:pass@gateway",
            "line\nbreak",
            "zero\u{200b}width",
            "bidi\u{202e}override",
        ] {
            assert!(!safe_catalog_text(value), "text should reject: {value:?}");
        }
        let long_description = "a".repeat(48);
        assert!(safe_catalog_text(&long_description));
        assert!(safe_catalog_text(
            "Supports 1M token context and auth workflows"
        ));
        assert!(safe_catalog_text(
            "Fine-tuned model us.anthropic.claude-3-5-sonnet-20241022-v2:0"
        ));
        for value in [
            "sk-proj-abcdefghijklmnopqrstuvwxyz",
            "ghp_secret",
            "user:pass@gateway",
        ] {
            assert!(!safe_catalog_text(value), "text should reject: {value:?}");
        }

        let catalog = ModelCatalog::customizable(
            CatalogSource::CliRecipe,
            vec![ProviderInfo::new(
                "my-auth-gateway".to_owned(),
                vec![
                    ModelInfo::new("m1".to_owned(), None, None)
                        .with_display_name(Some("gpt-token".to_owned()))
                        .with_description(Some("sk-proj-secret".to_owned())),
                ],
            )],
        )
        .sanitized();
        assert_eq!(catalog.dropped_count, 0);
        assert_eq!(catalog.providers[0].id, "my-auth-gateway");
        let model = &catalog.providers[0].models[0];
        assert_eq!(model.display_name.as_deref(), Some("gpt-token"));
        assert!(model.description.is_none());
    }

    #[test]
    fn catalog_sanitizer_preserves_tier1_destination_tuple_and_provider_kind() {
        use crate::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo, ProviderKind};

        let real_model = ModelInfo::new(
            "us.anthropic.claude-3-5-sonnet-20241022-v2:0".to_owned(),
            Some("anthropic-messages".to_owned()),
            Some("https://gateway.example/auth/v1/projects/p/locations/global/models/gemini%3Astream".to_owned()),
        )
        .with_provider(Some("corp-gateway".to_owned()));
        let host_model = ModelInfo::new(
            "managed-model".to_owned(),
            Some("responses".to_owned()),
            Some(
                "https://gateway.example/v1/accounts/023e105f4ecef8ad9ca31a8372d0c353/openai"
                    .to_owned(),
            ),
        );
        let catalog = ModelCatalog::customizable(
            CatalogSource::CliRecipe,
            vec![
                ProviderInfo::new("corp-gateway".to_owned(), vec![real_model]),
                ProviderInfo::host_managed(vec![host_model]),
            ],
        )
        .sanitized();
        assert_eq!(catalog.dropped_count, 0);
        assert_eq!(catalog.providers.len(), 2);
        let real = &catalog.providers[0];
        assert_eq!(real.id, "corp-gateway");
        assert_eq!(real.kind, ProviderKind::Real);
        let model = &real.models[0];
        assert_eq!(
            model.model_id,
            "us.anthropic.claude-3-5-sonnet-20241022-v2:0"
        );
        assert_eq!(model.provider.as_deref(), Some("corp-gateway"));
        assert_eq!(model.api.as_deref(), Some("anthropic-messages"));
        assert_eq!(
            model.base_url.as_deref(),
            Some(
                "https://gateway.example/auth/v1/projects/p/locations/global/models/gemini%3Astream"
            )
        );
        let host = &catalog.providers[1];
        assert_eq!(host.id, ProviderInfo::HOST_MANAGED_ID);
        assert_eq!(host.kind, ProviderKind::HostManaged);
        assert_eq!(host.models[0].model_id, "managed-model");
        assert_eq!(host.models[0].api.as_deref(), Some("responses"));
        assert_eq!(
            host.models[0].base_url.as_deref(),
            Some("https://gateway.example/v1/accounts/023e105f4ecef8ad9ca31a8372d0c353/openai")
        );
    }

    #[test]
    fn catalog_sanitizer_validates_model_provider() {
        use crate::ModelInfo;

        let kept = sanitize_model(
            ModelInfo::new("base-model".to_owned(), None, None)
                .with_provider(Some("acme".to_owned())),
        )
        .expect("safe base model");
        assert_eq!(kept.provider.as_deref(), Some("acme"));

        for unsafe_provider in [
            crate::ProviderInfo::HOST_MANAGED_ID,
            "bad provider",
            "../escape",
            "https://host/v1",
            "sk-proj-abcdefghijklmnopqrstuvwxyz",
        ] {
            let scrubbed = sanitize_model(
                ModelInfo::new("base-model".to_owned(), None, None)
                    .with_provider(Some(unsafe_provider.to_owned())),
            )
            .expect("safe base model");
            assert!(scrubbed.provider.is_none(), "{unsafe_provider}");
        }
    }

    #[test]
    fn catalog_sanitizer_validates_upgrade_as_a_model_id() {
        use crate::ModelInfo;

        let kept = sanitize_model(
            ModelInfo::new("base-model".to_owned(), None, None)
                .with_upgrade(Some("provider/next-model@latest".to_owned())),
        )
        .expect("safe base model");
        assert_eq!(kept.upgrade.as_deref(), Some("provider/next-model@latest"));

        for unsafe_upgrade in [
            "sk-proj-abcdefghijklmnopqrstuvwxyz",
            "../escape",
            "https://host/v1",
        ] {
            let scrubbed = sanitize_model(
                ModelInfo::new("base-model".to_owned(), None, None)
                    .with_upgrade(Some(unsafe_upgrade.to_owned())),
            )
            .expect("safe base model");
            assert!(scrubbed.upgrade.is_none(), "{unsafe_upgrade}");
        }
    }

    #[test]
    fn catalog_sanitizer_prefers_default_model_within_default_provider() {
        use crate::{CatalogSource, ModelCatalog, ModelInfo, ProviderInfo};

        let alpha = ProviderInfo::new(
            "alpha".to_owned(),
            vec![
                ModelInfo::new("alpha-shared".to_owned(), None, None),
                ModelInfo::new("alpha-default".to_owned(), None, None).with_is_default(true),
            ],
        )
        .with_is_default(true);
        let beta = ProviderInfo::new(
            "beta".to_owned(),
            vec![
                ModelInfo::new("beta-default".to_owned(), None, None).with_is_default(true),
                ModelInfo::new("alpha-shared".to_owned(), None, None),
            ],
        );
        let mismatched =
            ModelCatalog::customizable(CatalogSource::CliRecipe, vec![alpha.clone(), beta.clone()])
                .with_default_provider(Some("alpha".to_owned()))
                .with_default_model(Some("beta-default".to_owned()));
        let sanitized = mismatched.sanitized();
        assert_eq!(sanitized.default_provider.as_deref(), Some("alpha"));
        assert_eq!(sanitized.default_model.as_deref(), Some("alpha-default"));
        assert_eq!(sanitized.dropped_count, 0);

        let shared = ModelCatalog::customizable(CatalogSource::CliRecipe, vec![alpha, beta])
            .with_default_provider(Some("alpha".to_owned()))
            .with_default_model(Some("alpha-shared".to_owned()));
        assert_eq!(
            shared.sanitized().default_model.as_deref(),
            Some("alpha-shared")
        );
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
