//! Shared supervised driver lifecycle and per-SDK implementations.

#[cfg(feature = "claude")]
pub(crate) mod claude;
#[cfg(feature = "codex")]
pub(crate) mod codex;
#[cfg(feature = "dsh")]
pub(crate) mod dsh;
#[cfg(feature = "omp-rpc")]
pub(crate) mod omp_rpc;

#[cfg(feature = "codex")]
pub(crate) use codex::CodexDriver;
