//! Feature-gated native SDK and RPC drivers.

#![cfg_attr(not(any(feature = "codex", feature = "omp-rpc")), allow(dead_code))]

#[cfg(feature = "codex")]
mod agentic;
#[cfg(feature = "omp-rpc")]
mod providers;
#[cfg(any(feature = "codex", feature = "omp-rpc"))]
mod pure;
#[cfg(feature = "codex")]
mod shared;

#[cfg(all(feature = "omp-rpc", feature = "fixture"))]
pub use providers::omp_rpc::OmpRpcTimeouts;
#[cfg(feature = "omp-rpc")]
pub use providers::omp_rpc::{OmpRpcDriver, OmpRpcSession};
#[cfg(feature = "codex")]
pub use shared::{CodexDriver, CodexSession};
