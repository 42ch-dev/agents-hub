//! Feature-gated Codex app-server driver.

#![cfg_attr(not(feature = "codex"), allow(dead_code))]

#[cfg(feature = "codex")]
mod codex;

#[cfg(feature = "codex")]
pub use codex::{CodexDriver, CodexSession};
