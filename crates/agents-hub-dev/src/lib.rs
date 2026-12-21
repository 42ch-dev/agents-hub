//! Non-published loopback and fixture development drivers for `agents-hub`.
//!
//! Every driver here reaches the kernel only through its public extension
//! points: [`agents_hub::Driver`], [`agents_hub::VerifiedRuntime::verify`] and a private registry.

use std::path::PathBuf;
use std::sync::Arc;

use agents_hub_nshm::OpenOptions;
use nsh_core::element::{Registry, class, native_module};

mod codex;
mod dsh;
mod fixture;
mod fixture_process;
mod latency;
mod launcher;
mod omp_rpc;

pub use codex::CodexCatalogDriver;
pub use dsh::{DshApi, DshLoopbackDriver, DshModelConfig};
pub use fixture::{HubFake, ScriptedDriver};
pub use fixture_process::{LatencyDriver, PROTOCOL as LATENCY_PROTOCOL};
pub use latency::{FrameMeasurement, LatencyFrameView, LatencyState, LatencyTurnView};
pub use omp_rpc::{OmpRpcCatalogDriver, OmpRpcLoopbackConfig, OmpRpcLoopbackDriver};

/// Creates a Native Shell hub with the development-only scripted drivers.
#[must_use]
pub fn scripted_nshm_hub(cwd: impl Into<PathBuf>) -> agents_hub_nshm::AgentsHub {
    agents_hub_nshm::AgentsHub::with_drivers(
        cwd,
        vec![Arc::new(ScriptedDriver), Arc::new(LatencyDriver)],
    )
}

/// Native Shell factory for the non-published scripted backend.
#[class]
pub struct DevAgentsHub;

#[class]
impl DevAgentsHub {
    /// Opens a Native Shell hub with the development-only drivers.
    pub async fn open(options: Option<OpenOptions>) -> agents_hub_nshm::AgentsHub {
        let cwd = options
            .and_then(|options| options.cwd)
            .map_or_else(std::env::temp_dir, PathBuf::from);
        scripted_nshm_hub(cwd)
    }
}

#[native_module("agents-hub-dev")]
fn native(registry: &mut Registry) {
    registry.class::<DevAgentsHub>();
    registry.fake("agents-hub", Arc::new(HubFake));
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::description::{ExportKind, SetDescription};

    #[test]
    fn native_module_exposes_the_dev_factory_and_fake() {
        let registry = registry();
        assert!(
            registry
                .fakes()
                .iter()
                .any(|(name, _)| *name == "agents-hub")
        );
        let set = SetDescription::of(&registry).expect("agents-hub-dev registry");
        let classes: Vec<_> = set.exports_of(ExportKind::Class).collect();
        assert!(classes.contains(&"DevAgentsHub"));
        assert!(classes.contains(&"AgentsHub"));
    }
}
