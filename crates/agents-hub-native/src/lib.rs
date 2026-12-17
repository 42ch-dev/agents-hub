//! Feature-gated native SDK and RPC drivers.

#![cfg_attr(
    not(any(
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "pi-rpc"
    )),
    allow(dead_code)
)]

#[cfg(feature = "codex")]
mod agentic;
#[cfg(any(
    feature = "claude",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
))]
mod providers;
#[cfg(any(feature = "codex", feature = "dsh", feature = "omp-rpc"))]
mod pure;
#[cfg(feature = "claude")]
pub use providers::claude::{ClaudeDriver, ClaudeSession};
#[cfg(all(feature = "dsh", feature = "fixture"))]
pub use providers::dsh::DshTimeouts;
#[cfg(feature = "dsh")]
pub use providers::dsh::{DshApi, DshDriver, DshModelConfig, DshSession};
#[cfg(all(feature = "dsh", feature = "fixture"))]
#[doc(hidden)]
pub use crate::drivers::dsh::monotonic_ns as dsh_monotonic_ns;
#[cfg(feature = "codex")]
#[path = "shared/codex.rs"]
mod shared;
#[cfg(any(
    feature = "claude",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
))]
#[path = "shared/drivers.rs"]
mod drivers;
#[cfg(any(
    feature = "claude",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "pi-rpc"
))]
#[path = "shared/lifecycle.rs"]
mod lifecycle;

#[cfg(all(feature = "omp-rpc", feature = "fixture"))]
pub use providers::omp_rpc::OmpRpcTimeouts;
#[cfg(feature = "omp-rpc")]
pub use providers::omp_rpc::{OmpRpcDriver, OmpRpcSession};
#[cfg(all(feature = "pi-rpc", feature = "fixture"))]
pub use providers::pi_rpc::PiRpcTimeouts;
#[cfg(feature = "pi-rpc")]
pub use providers::pi_rpc::{PiRpcDriver, PiRpcSession};
#[cfg(feature = "codex")]
pub use shared::{CodexDriver, CodexSession};
