//! Feature-gated Codex app-server driver.

#![cfg_attr(not(feature = "codex"), allow(dead_code))]

#[cfg(feature = "codex")]
mod agentic;
#[cfg(feature = "codex")]
mod pure;
#[cfg(feature = "codex")]
mod shared;

#[cfg(feature = "codex")]
pub use shared::{CodexDriver, CodexSession};
