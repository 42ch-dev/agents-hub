//! Feature-gated native SDK and RPC drivers.

#![cfg_attr(
    not(any(
        feature = "claude",
        feature = "codex",
        feature = "dsh",
        feature = "omp-rpc",
        feature = "omp-structured-shot",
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
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
mod providers;
#[cfg(any(feature = "codex", feature = "dsh", feature = "omp-rpc"))]
mod pure;
#[cfg(feature = "dsh")]
#[doc(hidden)]
pub use crate::native::drivers::dsh::monotonic_ns as dsh_monotonic_ns;
#[cfg(feature = "claude")]
pub use providers::claude::{ClaudeDriver, ClaudeSession};
#[cfg(feature = "dsh")]
pub use providers::dsh::DshTimeouts;
#[cfg(feature = "dsh")]
pub use providers::dsh::{DshApi, DshDriver, DshModelConfig, DshSession};
#[cfg(any(
    feature = "claude",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
#[path = "shared/drivers.rs"]
pub(crate) mod drivers;
#[cfg(any(feature = "dsh", feature = "pi-rpc"))]
#[path = "shared/lifecycle.rs"]
mod lifecycle;
#[cfg(feature = "codex")]
#[path = "shared/codex.rs"]
mod shared;

#[cfg(feature = "omp-rpc")]
pub use providers::omp_rpc::OmpRpcTimeouts;
#[cfg(feature = "omp-rpc")]
pub use providers::omp_rpc::{OmpRpcCatalogDriver, OmpRpcDriver, OmpRpcSession};
#[cfg(feature = "omp-structured-shot")]
pub use providers::omp_structured_shot::{OmpStructuredShotDriver, OmpStructuredShotSession};
#[cfg(feature = "pi-rpc")]
pub use providers::pi_rpc::PiRpcTimeouts;
#[cfg(feature = "pi-rpc")]
pub use providers::pi_rpc::{PiRpcDriver, PiRpcSession};
#[cfg(feature = "codex")]
pub use shared::{CodexCatalogDriver, CodexDriver, CodexSession};
