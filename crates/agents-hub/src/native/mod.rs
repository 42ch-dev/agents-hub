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
#[cfg(any(feature = "codex", feature = "dsh", feature = "omp-rpc"))]
mod pure;
#[cfg(feature = "claude")]
pub use drivers::claude::{ClaudeDriver, ClaudeSession};
#[cfg(feature = "dsh")]
pub use drivers::dsh::DshTimeouts;
#[cfg(feature = "dsh")]
pub use drivers::dsh::{DshDriver, DshSession};
#[cfg(any(
    feature = "claude",
    feature = "dsh",
    feature = "omp-rpc",
    feature = "omp-structured-shot",
    feature = "pi-rpc"
))]
#[path = "shared/drivers.rs"]
pub(crate) mod drivers;
#[cfg(feature = "codex")]
#[path = "shared/codex.rs"]
mod shared;

#[cfg(feature = "omp-rpc")]
pub use drivers::omp_rpc::OmpRpcTimeouts;
#[cfg(feature = "omp-rpc")]
pub use drivers::omp_rpc::{OmpRpcDriver, OmpRpcSession};
#[cfg(feature = "omp-structured-shot")]
pub use drivers::omp_structured_shot::{OmpStructuredShotDriver, OmpStructuredShotSession};
#[cfg(feature = "pi-rpc")]
pub use drivers::pi_rpc::PiRpcTimeouts;
#[cfg(feature = "pi-rpc")]
pub use drivers::pi_rpc::{PiRpcDriver, PiRpcSession};
#[cfg(feature = "codex")]
pub use shared::{CodexDriver, CodexSession};
