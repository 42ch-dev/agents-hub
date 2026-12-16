//! Feature-gated native SDK and RPC drivers.

#![cfg_attr(
    not(any(feature = "claude", feature = "codex", feature = "omp-rpc")),
    allow(dead_code)
)]

#[cfg(feature = "codex")]
mod agentic;
#[cfg(any(feature = "claude", feature = "omp-rpc"))]
mod providers;
#[cfg(any(feature = "codex", feature = "omp-rpc"))]
mod pure;
#[cfg(feature = "claude")]
pub use providers::claude::{ClaudeDriver, ClaudeSession};
#[cfg(feature = "codex")]
mod shared;

#[cfg(all(feature = "omp-rpc", feature = "fixture"))]
pub use providers::omp_rpc::OmpRpcTimeouts;
#[cfg(feature = "omp-rpc")]
pub use providers::omp_rpc::{OmpRpcDriver, OmpRpcSession};
#[cfg(feature = "codex")]
pub use shared::{CodexDriver, CodexSession};
