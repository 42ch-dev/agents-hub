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
#[cfg(all(feature = "omp-rpc", any(test, feature = "fixture")))]
pub use providers::omp_rpc::OmpRpcCatalogDriver;
#[cfg(all(feature = "pi-rpc", feature = "fixture"))]
pub use providers::pi_rpc::PiRpcTimeouts;
#[cfg(feature = "pi-rpc")]
pub use providers::pi_rpc::{PiRpcDriver, PiRpcSession};
#[cfg(feature = "codex")]
pub use shared::{CodexDriver, CodexSession};
#[cfg(all(feature = "codex", any(test, feature = "fixture")))]
pub use shared::CodexCatalogDriver;

#[cfg(any(feature = "codex", feature = "omp-rpc"))]
pub(crate) mod catalog_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use agents_hub_core::{Refusal, Refused};

    /// A fresh private working directory for one headless catalog call.
    pub(crate) struct CatalogCwd(PathBuf);

    impl CatalogCwd {
        pub(crate) fn new() -> Result<Self, Refused> {
            use std::os::unix::fs::DirBuilderExt;
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir();
            for _ in 0..100 {
                let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!(
                    "agents-hub-catalog-{}-{nonce}",
                    std::process::id()
                ));
                match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(_) => break,
                }
            }
            Err(Refused {
                code: Refusal::SpawnFailed,
                message: "catalog working directory cannot be created".to_owned(),
                source: None,
            })
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for CatalogCwd {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
