//! Shared supervised implementations for the native SDK and RPC drivers.

#[cfg(feature = "claude")]
pub(crate) mod claude;
#[cfg(feature = "dsh")]
pub(crate) mod dsh;
#[cfg(feature = "omp-rpc")]
pub(crate) mod omp_rpc;
#[cfg(feature = "omp-structured-shot")]
pub(crate) mod omp_structured_shot;
#[cfg(feature = "pi-rpc")]
pub(crate) mod pi_rpc;

/// Returns whether bounded driver text reports a host authentication failure.
#[cfg_attr(
    not(any(
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
        feature = "pi-rpc"
    )),
    allow(dead_code)
)]
pub(crate) fn is_auth_failure_text(text: &str) -> bool {
    let bounded = text
        .char_indices()
        .nth(4096)
        .map_or(text, |(index, _)| &text[..index]);
    let lower = bounded.to_ascii_lowercase();
    [
        "unauthorized",
        "not logged in",
        "login required",
        "please login",
        "please log in",
        "invalid api key",
        "no api key",
        "missing api key",
        "authentication required",
        "authentication failed",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
        || lower.match_indices("/login").any(|(index, _)| {
            let before = lower[..index].chars().next_back();
            let after = lower[index + "/login".len()..].chars().next();
            before.is_none_or(|ch| !ch.is_ascii_alphanumeric() && !matches!(ch, '.' | '/' | ':'))
                && after.is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '/')
        })
}
