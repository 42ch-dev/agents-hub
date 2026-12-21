//! Non-published loopback and fixture development drivers for `agents-hub`.
//!
//! Every driver here reaches the kernel only through its public extension
//! points: [`Driver`], [`VerifiedRuntime::verify`] and a private registry.

mod codex;
mod dsh;
mod launcher;
mod omp_rpc;

pub use codex::CodexCatalogDriver;
pub use dsh::{DshApi, DshLoopbackDriver, DshModelConfig};
pub use omp_rpc::{OmpRpcCatalogDriver, OmpRpcLoopbackConfig, OmpRpcLoopbackDriver};
