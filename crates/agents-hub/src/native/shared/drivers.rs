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
