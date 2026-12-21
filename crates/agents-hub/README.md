# agents-hub

`agents-hub` is the capability-typed local harness kernel: declarative manifest
discovery over login shells, executable trust verification, opaque runtime handles,
feature-gated headless drivers, bounded sessions with ordered streaming frames,
cooperative cancellation, and verified process-tree reclaim. It has no PTY or TUI
layer and does not manage provider credentials.

Version `0.1.0-alpha.0` · Rust edition 2024 · MSRV 1.89 · Apache-2.0.

## Features

`default = ["all-drivers"]` enables every built-in driver out of the box. Use
`default-features = false` for the slim kernel-only build, or enable the drivers you
need individually:

| Feature | Description |
|---|---|
| `default = ["all-drivers"]` | Every built-in driver: `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot` and `pi-rpc`. |
| `acp` | Agent Client Protocol over stdio driver. |
| `claude` | Native Claude Code SDK driver. |
| `codex` | Native Codex app-server driver. |
| `dsh` | Native DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | **Experimental.** Isolated `omp --mode json` StructuredShot driver over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot` and `pi-rpc`. |

`agents-hub-nshm` exposes the same `all-drivers` feature, forwarding each driver
feature to `agents-hub`.

The crate embeds `harnesses.json` (schema version 2), which declares 26 built-in
hosts with 28 ordered profile bindings and optional host-level read-only catalog
bindings: 22 bindings use `acp`, 3 use `native_sdk` (`claude`, `codex`, `dsh`), 2 use
`rpc` (`omp`, `pi`), and 1 uses `headless` (`omp-structured-shot`). Discovery verifies
one executable per host and issues one runtime handle; `omp` exposes `agentic` (ACP),
`pure_reasoning` (`omp-rpc`) and `structured_shot` (isolated headless) from one handle.
Opening a session for a profile whose binding transport has no enabled driver, or that
the driver does not admit, returns `UNSUPPORTED`.

`omp-structured-shot` is **Experimental**. It declares StructuredShot
`output_schema` support as `Supported` and supports `model_selection` (`--model`,
no-fallback overlay, multi-`agent_end` retry recovery, explicit outer
`result.details.status` handling, and sanitized stderr). Only an outer
`status: "success"` with terminal `data` completes a turn, and that data is
returned verbatim. The yield contract is fixture-proven; earlier live evidence
predates this explicit contract and does not verify it. Real-machine live
verification passed for `omp` (`list_models`, host-auth `pure_reasoning`, and
`agentic` ACP within the `30s` session budget) and `dsh` (`agentic` `Official` via
`--dump-config`), with clean `ReclaimProof`s. `codex` `list_models` passed (`CodexDriver` treats the
synthetic `"codex"` catalog bucket as the runtime's default `model_provider`,
omitting `model_provider` on `thread/start` and `thread/resume` so
`list_models` → `open_session` round-trips cleanly while explicit non-`"codex"`
providers remain strictly forwarded and attested), while `codex` turns stalled
past `60s` on this host after `thread/start` and `turn/start` succeeded. `opencode` `list_models` passed (`opencode acp`
requires provider auth env vars not forwarded by `AcpDriver` for `0.1.0`),
`kimi` `list_models` passed (upstream `kimi 2.7.2` ACP returned `end_turn` with
zero message chunks), and `claude`/`pi` are absent on this host (fixture-verified
only).

`SessionOptions.model` is admitted on both `Agentic` and `StructuredShot` sessions
(rejected with `INVALID_INPUT` on `PureReasoning`) and requires
`supports_model_selection()` (`codex`, `omp-structured-shot`, `dsh`, and `claude`;
`acp`, `omp-rpc`, and `pi-rpc` report `false` for `0.1.0`). Non-secret environment
forwarding includes `OMP_PROFILE` and `PI_CONFIG_DIR`; a single matching
`<PROVIDER>_API_KEY` is forwarded only to real host-authenticated child processes in
`dsh` (`Official`), `omp-rpc` host-auth, and `omp-structured-shot` when the provider
is known (never in loopback or isolated test runs). `dsh` resolves its default model
dynamically via `dsh --profile sdk --dump-config` with sanitized `PROBE_FAILED` on
failure; `omp-rpc` keeps the 8-step prelude seal across host-auth and loopback modes,
restricts synthetic `models.yml` to loopback/isolated paths, and applies a catalog
timeout with bounded drained stderr; `acp` uses `30s` session and `45s` handshake
budgets. SDK dependencies in `Cargo.toml` use SemVer caret ranges rather than exact
`=` pins.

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

Discovery and manifest inspection work in both full and slim builds; capability,
profile, probe and catalog queries resolve through host bindings and registered
drivers. Default features enable all drivers (`all-drivers`); a
`default-features = false` build must enable the matching driver feature before
querying or opening a session for a binding transport. A missing driver refuses
`UNSUPPORTED` and names the Cargo feature to enable. See the Rust quickstart for the
full discover to open/probe/turn/close flow.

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
