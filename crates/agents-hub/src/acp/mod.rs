//! Official Agent Client Protocol driver over a host-owned process tree.

mod agentic;
mod pure;
mod shared;

pub use shared::{AcpDriver, AcpSession, AcpTimeouts};
