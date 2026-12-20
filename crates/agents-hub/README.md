# agents-hub

`agents-hub` is the capability-typed local harness kernel: declarative manifest
discovery over login shells, executable trust verification, opaque runtime handles,
feature-gated headless drivers, bounded sessions with ordered streaming frames,
cooperative cancellation, and verified process-tree reclaim. It has no PTY or TUI
layer and does not manage provider credentials.

Version `0.1.0-alpha.0` · Rust edition 2024 · MSRV 1.97 · Apache-2.0.

## Features

`default = []` enables no built-in drivers. Enable the drivers you need individually
or enable `all-drivers`:

| Feature | Description |
|---|---|
| `default = []` | Kernel only: contracts, discovery, handles, supervision and host traits. |
| `acp` | Agent Client Protocol over stdio driver. |
| `claude` | Native Claude Code SDK driver. |
| `codex` | Native Codex app-server driver. |
| `dsh` | Native DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | Isolated `omp --mode json` StructuredShot driver over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot` and `pi-rpc`. |

Only `agents-hub` has `all-drivers`. The `agents-hub-nshm` crate forwards each driver
feature explicitly and has no `all-drivers` feature.

The crate embeds `harnesses.json` (schema version 2), which declares 26 built-in
hosts with 28 ordered profile bindings and optional host-level read-only catalog
bindings: 22 bindings use `acp`, 3 use `native_sdk` (`claude`, `codex`, `dsh`), 2 use
`rpc` (`omp`, `pi`), and 1 uses `headless` (`omp-structured-shot`). Discovery verifies
one executable per host and issues one runtime handle; `omp` exposes `agentic` (ACP),
`pure_reasoning` (`omp-rpc`) and `structured_shot` (isolated headless) from one handle.
Opening a session for a profile whose binding transport has no enabled driver, or that
the driver does not admit, returns `UNSUPPORTED`.

`omp-structured-shot` declares StructuredShot `output_schema` support as `Supported`.
That classification is backed by deterministic fixtures, not a live authenticated turn;
live `omp` yield and authentication-environment behavior remain unverified.

## Minimal usage

```rust
use agents_hub::discovery::Discovery;
use agents_hub::{AgentsHub, PermissionMode, SessionOptions};

let manifest = Discovery::builtin_manifest().expect("built-in manifest parses");
assert_eq!(manifest.version, 2);
assert!(!manifest.entries.is_empty());

let hub = AgentsHub::new().with_cwd(std::env::temp_dir());
let options = SessionOptions::new(hub.cwd());
assert_eq!(options.permission_mode, PermissionMode::DenyAll);
```

Discovery and manifest inspection work with default features; capability, profile,
probe and catalog queries resolve through host bindings and registered drivers.
Enable the matching driver feature (or `all-drivers`) before querying or opening a
session for a binding transport. See the Rust quickstart for the full discover to
open/probe/turn/close flow.

## Documentation

- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Rust quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-rust.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Native Shell crate](https://github.com/42ch-dev/agents-hub/tree/main/crates/agents-hub-nshm)

## License

Apache-2.0. See the repository
[LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and
[NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
