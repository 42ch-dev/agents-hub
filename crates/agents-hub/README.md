# agents-hub

`agents-hub` is the capability-typed local harness kernel: declarative manifest
discovery over the caller `PATH` in pure Rust (with an explicit opt-in isolated
login-shell probe), executable trust verification, opaque runtime handles,
feature-gated headless drivers, sessions bounded by one caller-owned
`SessionOptions.timeout`, ordered streaming frames, cooperative cancellation,
and verified process-tree reclaim. It has no PTY or TUI layer.

The kernel never reads, parses, maps, selects, injects, accepts or logs provider
credentials, and never reads a credential file. Driver children inherit the
caller process environment unchanged; callers own process-environment hygiene.

Version `0.1.0-alpha.0` · Rust edition 2024 · measured MSRV 1.89 (independent of `agents-hub-nshm`'s `nsh-core` floor) · Apache-2.0.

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
| `omp-structured-shot` | **Experimental.** `omp --mode json` StructuredShot driver over the `headless` transport. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot` and `pi-rpc`. |

`agents-hub-nshm` exposes the same `all-drivers` feature, forwarding each driver
feature to `agents-hub`, while keeping `default = []` for a slim build.

The crate embeds `harnesses.json` (schema version 2), which declares 26 built-in
hosts with 28 ordered profile bindings and optional host-level read-only catalog
bindings: 22 bindings use `acp`, 3 use `native_sdk` (`claude`, `codex`, `dsh`), 2 use
`rpc` (`omp`, `pi`), and 1 uses `headless` (`omp-structured-shot`). Discovery verifies
one executable per host and issues one runtime handle; `omp` exposes `agentic` (ACP),
`pure_reasoning` (`omp-rpc`) and `structured_shot` (`omp-structured-shot`) from one
handle. Production driver launches use the ambient host `HOME` inherited from the
caller; there is no loopback URL inference, isolated `HOME`, synthetic `models.yml`
or `debug_assertions` behavior in published drivers. Opening a session for a profile
whose binding transport has no enabled driver, or that the driver does not admit,
returns `UNSUPPORTED`; a missing-driver refusal names the Cargo feature that supplies
the driver.

## Credentials, host authentication and process-environment disclosure

`agents-hub` inherits the caller process environment on every driver spawn and does
not isolate unrelated environment secrets from the spawned agentic harnesses and
tools: a child sees every variable the caller holds, secrets included. In Native
Shell apps this native child inheritance is not filtered by the `nsh.json` JavaScript
`process.env` allowlist. Callers own process-environment hygiene, and a caller who
wants isolation controls the environment it launches `agents-hub` with.

Authentication is proven by the host alone. A harness authenticates from its own
stored configuration or from the inherited caller environment, and the kernel
observes only host-owned probe, handshake or turn outcomes. Rust
`ProbeReport.host_auth` and `ProfileBindingAdaptation.host_auth`, and the Native Shell
projection, use `HostAuthStatus::{Unobserved, Ready, Unavailable}`. Rust exposes
`AgentsHub::host_auth_status_for(runtime, profile)` for the binding's recorded state.
Authentication unavailability is never `CapabilitySupport::ProtocolUnsupported`.

Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant
per-host message naming the host's own login step or the caller environment; no child
output is copied into `Refused.message`. Classification has two tiers:

- Strictly structured-code-only drivers: `acp` maps only JSON-RPC `-32000
  AuthRequired`; `codex` maps only structured `codexErrorInfo: unauthorized` from a
  terminal turn error, non-retrying error notification or JSON-RPC error `data`.
  Neither reclassifies arbitrary peer text or `TIMEOUT`.
- Sanitized error-frame / drained-stderr drivers: `pi-rpc`, `dsh` and `omp-rpc`
  classify explicit auth-rejection RPC error frames; `dsh`, `omp-rpc` and
  `omp-structured-shot` also classify bounded drained-stderr auth-failure diagnostics.
  The result is a sanitized `HOST_AUTH_UNAVAILABLE` with a constant per-host message
  and zero child output copied into `Refused.message`.

`claude` has no auth-specific classifier yet; authentication failure can surface as
`PROTOCOL_ERROR` or `TIMEOUT`. Installed `omp` ACP can remain a generic
`PROTOCOL_ERROR` (about 2 ms, no `-32000`) and installed `codex` can remain `TIMEOUT`
(80–90 s, no `unauthorized` event); these are host limitations, not passes. Installed
`pi` returns deterministic `HOST_AUTH_UNAVAILABLE`, while installed `dsh` probes report
`HostAuthStatus::Ready` and an agentic turn can still return `PROTOCOL_ERROR` with 0
frames and clean reclaim.

Across all drivers, the kernel never inspects credential files or host config files to
guess auth, never reclassifies `TIMEOUT` as `HOST_AUTH_UNAVAILABLE`, and never echoes
child stderr, peer text, argv, environment values or host paths into `Refused.message`.
Successful turns move auth-dependent drivers to ready; `Unobserved` evidence never
overwrites a recorded ready or unavailable state.

## Sessions, timeouts and model selection

`SessionOptions.timeout` is the sole overall turn deadline for hub, NSHM and direct
`Driver::open` calls. One shared admission validator checks profile, permission
mode, model, resume, MCP servers and timeout before any spawn: zero timeout is
rejected with `INVALID_INPUT`, any positive `Duration` is accepted with checked
deadline arithmetic and no upper cap, and the bound is enforced exactly once.
There is no per-task deadline field on `StructuredShotTask` or NSHM
`TurnRequestView`; drivers keep only protocol-step budgets (handshake,
acknowledgement, cancel, reclaim, close). Custom drivers use the public
`open_bounded` helper; no public `open_raw` exists.

`PermissionMode` is closed to `DenyAll` (default), `AllowAll` and `Default` (NSHM
`"default"`). ACP fails closed for `Default` by selecting a reject option, or cancelling
when no reject option is offered. Native drivers preserve host/SDK default behavior.
There are no JavaScript permission callbacks.

`SessionOptions.model` (and NSHM `ContractView.model`) is admitted on both `Agentic`
and `StructuredShot` sessions and rejected with `INVALID_INPUT` on `PureReasoning`.
It requires the driver's `supports_model_selection()`: `codex`,
`omp-structured-shot`, `dsh` and `claude` report `true`, while `acp`, `omp-rpc` and
`pi-rpc` report `false`. `ModelSelection.provider` is an optional exact catalog
provider identifier; `None` means the runtime default. One shared admission rule
rejects `provider: Some(_)` on a driver whose protocol cannot carry it instead of
ignoring it, and no synthetic provider alias exists. Codex's `codex_model_list`
catalog queries `modelProvider/list` after `initialize`, then paginated `model/list`
for the default and additional configured providers. A `-32601` response falls back
once to `config/read`, using `config.model_provider` or `openai`; catalog provider IDs
come from the host, never a synthetic `codex` provider. `ProfileBindingAdaptation`
carries the driver result as `supports_model_selection`, and NSHM projects it as
`ProfileBindingView.supportsModelSelection`. `dsh` resolves its default model
dynamically via `dsh --profile sdk --dump-config` with sanitized `PROBE_FAILED` on
failure; `omp-rpc` keeps the 8-step prelude seal and has a prompt-free auth probe.
ACP keeps `30s` session-new and `45s` handshake protocol-step budgets. External SDK
dependencies use SemVer caret ranges rather than exact `=` pins.

## omp StructuredShot (Experimental)

`omp-structured-shot` is **Experimental** in every kernel-owned surface. Its
`output_schema` support level remains `Supported` because the driver implements
schema-constrained output; Experimental is a documentation label and not a support
level. The driver supports model selection (`--model`, no-fallback overlay,
multi-`agent_end` retry recovery, sanitized drained stderr) over the ambient host
`HOME`; each turn's private `TurnGuard` holds only the schema file, config overlay
and a temporary working directory. Only an outer `result.details.status` of
`"success"` with terminal `details.data` completes a turn; that data is returned
verbatim without reclassifying an inner `status`. Missing data, non-terminal section
yields, `aborted`, malformed status, `isError: true` and exit `4` without a valid
yield are sanitized `PROTOCOL_ERROR` refusals; key count is never used. The yield
contract is proven by deterministic fixtures until the separately authorized live
run.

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
drivers. `ProbeEnv::current()` and `hub.discover_default()` supply the default
caller discovery environment; `open_session` defaults an empty working directory to
`hub.cwd()`. Public input and extension types that carry `#[non_exhaustive]`
provide `::new()` and `with_*()` builders or remain constructible plain-data structs.
The kernel never reads or logs an environment value from a secret; tool input
payloads, tool names and model text frames pass through faithfully, with only
opaque metadata validated at the NSHM boundary.

## Development-only Mock and fixtures

Mock, scripted-latency, loopback and fixture-process behavior lives in the
non-published `crates/agents-hub-dev` crate (`publish = false`), which reaches the
kernel only through the public `Driver` trait, `AgentsHub::with_drivers` /
`register_driver`, manifest `Entry` and `VerifiedRuntime::verify`, plus the
Rust-only NSHM extra-driver constructor. Published crates and packages contain no
`fixture` feature, latency binary, `ScriptedDriver`, magic latency profile or test
seams; the Workbench uses the development crate for its Mock backend in development
and test builds.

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
