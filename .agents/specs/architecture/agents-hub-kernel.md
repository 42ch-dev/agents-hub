# Kernel: agents-hub runtime contracts, transports and NSHM boundary

## Scope

This page describes the current public contracts of the agents-hub kernel crates:
opaque handles, verified discovery, host profile bindings and read-only catalog
bindings, supervised driver and session lifecycle, capability negotiation,
StructuredShot turns, conformance checking, refusal semantics, the Native Shell
module (NSHM) surface, and the driver role split. Per-driver wire-field mappings,
fixture test plans and raw measurement logs live with the code or local evidence.

## Current state

- **Workspace.** Five crates form the workspace: `crates/agents-hub` (publishable
  kernel), `crates/agents-hub-nshm` (publishable NSHM native module over
  `nsh-core`), `crates/agents-hub-fixtures` (internal fixture binaries and
  fixture-driven driver tests), `crates/agents-hub-conformance` (internal black-box
  conformance suite), and `crates/agents-hub-loopback` (internal loopback test
  harness). Consumer fixtures and prototypes live under `fixtures/` and
  `examples/`.
- **Core contracts.** `PermissionMode` is closed to `DenyAll` (default),
  `AllowAll` and `Default`. `SessionProfile` is closed to `Agentic`, `PureReasoning` and
  `StructuredShot`, with `SessionProfile::ALL` in that order and stable snake_case
  literals `agentic`, `pure_reasoning` and `structured_shot`. `ModelSelection`
  carries an optional exact catalog `provider` id and `model_id`; `None` uses the
  runtime default. `SessionOptions` carries `profile`,
  `permission_mode`, `cwd`, `timeout`, `model`, `resume` and `mcp_servers`;
  `SessionOptions::new(cwd)` defaults to Agentic/DenyAll with no timeout, model,
  resume token or MCP servers. `SessionOptions.model` (and NSHM
  `ContractView.model`) is admitted on both `Agentic` and `StructuredShot`
  sessions and rejected with `INVALID_INPUT` on `PureReasoning` (plus fixture
  `latency` sessions in NSHM). `StructuredShotTask { prompt, output_schema }`
  is carried by `TurnRequest::StructuredShot`.
  `StructuredShotSupport { output_schema }` is the only StructuredShot-scoped
  support shape; `all(level)` sets that field and `is_supported()` checks only it.
- **Dependency ranges.** Publishable crates (`crates/agents-hub/Cargo.toml`) and
  internal fixtures (`crates/agents-hub-fixtures/Cargo.toml`) declare external SDK
  dependencies with SemVer caret ranges rather than exact `=` pins; CI enforces
  that policy via `tooling/semver/check.mjs` and `tooling/ci/sdk-updates.mjs`.
  Manifest files remain the sole source for range and toolchain values.
- **Manifest and discovery.** The embedded `harnesses.json` uses schema version 2:
  `Manifest { version: 2, entries: Vec<Entry> }`, ordered
  `bindings: Vec<ProfileBinding>`, optional host-level `catalog`, and
  `Transport::{Acp, NativeSdk, Rpc, Headless}`. `Headless { protocol, args }`
  compares identity by protocol while ignoring launch args. The built-in manifest
  declares 26 hosts and 28 execution-profile bindings: 22 ACP, 3 native SDK, 2 RPC
  and 1 headless. `omp` has three bindings on one verified handle: ACP `agentic`,
  `omp-rpc` `pure_reasoning`, and `omp-headless` `structured_shot`. Driver-owned
  sealed flags are not carried in manifest bindings; binding `args` are extra
  arguments appended after sealed args.
- **Routing and supervision.** `AgentsHub::profile_driver(runtime, profile)`
  resolves the verified binding owning the profile, the registered driver matching
  that binding transport through `same_transport`, and then requires
  `driver.supported_profiles().contains(&profile)`. Missing binding, driver or
  admission returns `UNSUPPORTED` without spawning. `supported_profiles(runtime)`
  reports only verified binding profiles admitted by registered drivers in
  `SessionProfile::ALL` order. `list_models(runtime)` resolves only the host
  catalog binding and never the active execution profile. Drivers spawn only
  through `Supervisor`; cancel and close run the bounded reclaim ladder and retain
  survivor or unverified evidence when reclaim is not proven.
- **Drivers.** `agents-hub` exposes seven feature-gated drivers: `acp`, `claude`,
  `codex`, `dsh`, `omp-rpc`, `omp-structured-shot` and `pi-rpc`; `all-drivers`
  enables all seven and the default feature set is core-only. Built-in profile
  overrides are `[Agentic]` for ACP, Claude, DSH and PiRPC; `[Agentic,
  StructuredShot]` for Codex; `[PureReasoning]` for omp RPC; and
  `[StructuredShot]` for omp StructuredShot. `supports_model_selection()` is
  `true` for `codex`, `omp-structured-shot`, `dsh` and `claude`, and `false` for
  `acp`, `omp-rpc` and `pi-rpc` (ACP `configOptions` selection for `opencode` and
  `kimi` is deferred beyond the initial release). Each
  `ProfileBindingAdaptation` carries that driver result as
  `supports_model_selection`; NSHM projects it as the stable
  `ProfileBindingView.supportsModelSelection` field. Unregistered-driver rows
  report `false`, and rows retain manifest binding/profile order.
  `omp-structured-shot` is
  **Experimental** and uses `Transport::Headless { protocol: "omp-headless", args }`,
  declares streaming and cancel, and reports
  `StructuredShotSupport.output_schema = Supported`. `acp`
  uses `SESSION_BUDGET` of `30s` and `HANDSHAKE_BUDGET` of `45s`. `dsh` resolves
  its default model dynamically via `dsh --profile sdk --dump-config` (no
  hardcoded model identifier) and maps resolution failure to sanitized
  `PROBE_FAILED`.
- **Provider-scoped environment forwarding.** The shared non-secret
  `ENV_ALLOWLIST` in `crates/agents-hub/src/supervise/env.rs` contains 32 entries
  (including `OMP_PROFILE` and `PI_CONFIG_DIR`). Separately from `ENV_ALLOWLIST`,
  `provider_api_key_env_name` validates ASCII `[a-zA-Z0-9_-]+` provider slugs
  (`deepseek-official` maps to `DEEPSEEK_API_KEY`; other slugs replace `-` with
  `_`, uppercase ASCII, and append `_API_KEY`), and `append_provider_api_key_env`
  appends only the single matching non-empty host key (with fallback from
  `minimax-code-cn` to `MINIMAX_API_KEY` when `MINIMAX_CODE_CN_API_KEY` is unset
  or empty and not already present). Provider-scoped API keys are forwarded only
  to real host-authenticated child processes in `dsh` (`ModelConfig::Official`),
  `omp-rpc` host-auth, and `omp-structured-shot` when the provider is known —
  never in loopback mode, never in isolated tests, and never exposed in NSHM,
  logs, argv or refusals.
- **omp RPC host-auth and loopback coexistence.** `omp-rpc` keeps the 8-step
  prelude seal intact across both modes. Host-auth uses real host model metadata
  and forwards only the single matching provider API key when the provider is
  known; synthetic `models.yml` generation is restricted to loopback and isolated
  test paths. `get_available_models` uses the catalog timeout and bounded drained
  stderr.
- **Discovery probe timeout reclaim.** When a login-shell probe batch exceeds
  `ProbeEnv.deadline`, `run_batch` captures the `ReclaimProof` from process
  reclaim and records its cleanup/proof class in `ProbeFailure.detail`.
- **StructuredShot deadline.** A task deadline is optional. Rust accepts any
  nonzero `Duration` up to one hour, including sub-millisecond values; NSHM
  `TurnRequestView.deadlineMs` accepts `1..=3_600_000` milliseconds. A supplied
  deadline is bounded by the session timeout when both exist. A missing task
  deadline uses the session timeout when present; with neither bound the turn
  runs without a deadline. Expiry cancels and reclaims the driver turn before
  returning `TIMEOUT`. Deadline enforcement is not a `StructuredShotSupport`
  level.
- **omp StructuredShot isolation.** Each turn creates a private `0700`
  `TurnGuard` directory holding only the `0600` `schema.json`, `0600`
  `overlay.yml`, and the probe temp `cwd`, spawns one fresh `omp --mode json`
  process with a no-fallback config overlay and optional `--model` selection,
  writes the prompt only to stdin, and closes stdin. Ambient host config env
  (`HOME`, `XDG_*`, `OMP_AGENT_DIR`, `PI_CODING_AGENT_DIR`, `OMP_PROFILE`,
  `PI_CONFIG_DIR`) is preserved via `non_secret_env()`, and only the single
  matching `<PROVIDER>_API_KEY` is forwarded when `options.model.provider` is
  known (never unrelated credentials and never in isolated tests). Bounded
  NDJSON parsing supports multi-`agent_end` retry recovery and considers only
  `tool_execution_end` records whose `toolName` is `yield` and `isError` is
  `false`. `result.details` must be an object with outer
  `status: "success"` and terminal `data`; the driver returns that data verbatim
  without reclassifying an inner `status`. Extra outer siblings do not change
  the result. Missing data, non-terminal section yields, `aborted`, malformed or
  missing status, `isError: true`, and exit `4` without a valid yield are
  sanitized `PROTOCOL_ERROR` refusals. The successful payload is emitted as
  exactly one final `TurnFrame::Text`. Stderr is sanitized before any error
  reporting. Exit `0` succeeds only with a valid yield and `agent_end`; exit `2`
  maps to `INVALID_INPUT`; exits `1`, `3` and `4` map to `PROTOCOL_ERROR`.
  `--max-time` is not used. Raw host records, stderr, paths, argv, environment,
  PIDs and session headers never enter frames, DTOs or refusals.
- **DSH turn correlation.** The driver captures the `messageId` returned by
  `session/prompt` and ignores notifications until a `session.event` of type
  `agent/inbox/spliced` carries that id in `data.inserted[].id`. Only after the
  matching durable receipt does it accept the turn's events or root `idle` as
  completion. There is no quiet-window drain or session-wide evidence heuristic.
- **Support honesty.** `Capabilities` and `CapabilitySupportSet` carry exactly
  `streaming`, `cancel`, `permission_policy`, `mcp_injection` and `resume` in
  `Capabilities::NAMES` order. `CapabilitySupport` is closed to `Supported`,
  `NotImplemented`, `ProtocolUnsupported` and `Unobserved`. Driver declarations
  equal `support().to_capabilities()`, and handshake-derived probes narrow only
  unconfirmed `Supported` levels. `PureReasoningSupport { zero_tool_seal,
  destination_attestation }` remains separate. `StructuredShotSupport {
  output_schema }` is `Supported` for Codex and omp StructuredShot,
  `NotImplemented` for Claude, and `ProtocolUnsupported` for the other built-in
  drivers.
- **NSHM surface.** `agents-hub-nshm` exposes only `AgentsHub` and `Session` plus
  opaque DTOs. `SessionProfileView` is `agentic | pure_reasoning |
  structured_shot`; `StructuredShotSupportView` has only `outputSchema`.
  `ProfileBindingView` and `ProbeView` expose `structuredShotSupport`;
  `AdaptationView` carries it through `profileBindings`, not as a flat field.
  `hub.structuredShotSupportFor(runtime, profile)` mirrors the Rust query.
  `TurnRequestView` accepts `outputSchema` and optional
  `deadlineMs`; `structured_shot` rejects `consent`. Async hub operations offload
  only engine-thread-free `Send` values through `nsh_core::element::background`.
  Frames remain FIFO with per-turn sequence numbers and bounded delivery.
- **Conformance and consumers.** `agents-hub-conformance` runs eight black-box
  checks in fixed order (`Discovery`, `Probe`, `Streaming`, `Cancel`, `Timeout`,
  `ForceKillZeroOrphan`, `ZeroToolSeal`, `McpInjection`) and emits a redacted
  structured report. Its probe check asserts `ProbeReport.profile` and
  `ProbeReport.structured_shot_support` consistency. Real-binary conformance for
  `Transport::Headless` is explicitly `Unsupported`; deterministic fixture tests
  cover the omp binding, private `TurnGuard` schema/overlay handling, final-yield
  framing, exit mapping, cancellation, deadline reclaim and auth-environment
  isolation.
- **Verification boundary.** `omp-structured-shot` is **Experimental**;
  `StructuredShotSupport.output_schema` remains `Supported` because the driver
  implements schema-constrained output. The explicit outer-status yield contract
  is proven by deterministic fixtures and still requires the separately
  authorized live run. Real-machine live verification passed for `omp`
  (`list_models`, host-auth `pure_reasoning`, and `agentic` ACP within the `30s`
  session budget) and `dsh` (`agentic` `Official` via `--dump-config`), with clean
  `ReclaimProof`s. `codex` `list_models` passed (turns stalled past `60s` on this
  host after `thread/start` and `turn/start` succeeded); `opencode` `list_models`
  passed (`opencode acp` requires provider auth env vars not forwarded by
  `AcpDriver` for `0.1.0`); `kimi` `list_models` passed (upstream `kimi 2.7.2`
  ACP returned `end_turn` with zero message chunks); `claude` and `pi` are
  absent on this host (fixture-verified only). Fixture evidence makes no live
  provider, network or credential claim.

## Invariants

- **Opaque boundary.** Values crossing NSHM never carry host paths, command lines,
  process identifiers, environment values, credentials or raw protocol frames.
  Consumer-supplied paths, resume tokens, MCP specifications and custom ACP
  registration fields cross only through validated views; secret values stay in
  Rust.
- **Capability honesty.** `Driver::support()` is the source of truth for the five
  core capabilities, `Driver::supported_profiles()` is the source of truth for
  profile admission, and `Driver::supports_model_selection()` is the source of
  truth for binding-view model selection. `Driver::structured_shot_support()` has exactly one field.
  No `DriverId` branch or per-profile `required_capabilities()` comparison may
  replace binding and driver admission.
- **Profile binding routing and read-only catalog.** Every profile-scoped
  operation resolves the verified binding first, then the registered transport
  driver, then profile admission. `list_models` resolves only the verified host
  catalog binding and `Driver::supports_catalog(source)`.
- **Resume and MCP injection.** `SessionOptions.resume` is validated as 1 to 512
  ASCII graphic bytes (`0x21..=0x7e`) and never echoed. Hub/driver admission
  validates `SessionOptions.mcp_servers` as a list of at most 16 unique
  `[a-z0-9][a-z0-9-_]*` server names up to 64 bytes, and the public
  `validate_mcp_server(server)` enforces the per-server rules: stdio bare program
  names up to 256 bytes (no `/`, not `.`/`..`), at most 64 args of at most 4096
  bytes without NUL, and at most 32 `[A-Z_][A-Z0-9_]*` env key names up to 128
  bytes with no duplicates and no credential-shaped or reserved names;
  `http`/`https` URLs of 1 to 2048 bytes with a host and no whitespace, control
  characters, userinfo or fragment; every failure is `INVALID_INPUT` before any
  spawn and names the server, never the value. Hub admission and direct driver
  opens share one guard before any spawn: resume/MCP on non-agentic profiles
  return `INVALID_INPUT`, and resume/MCP return `UNSUPPORTED` unless the driver's
  `support().resume` / `support().mcp_injection` is `Supported`;
  requested servers live only in `SessionOptions.mcp_servers`; there is no second
  session contract. Refusal messages and source chains never retain raw peer or SDK
  error values that could echo tokens or MCP config. MCP specs and NSHM views
  carry key names only: values are read from the hub process environment at spawn
  for those keys, missing keys are skipped, and values never enter NSHM, errors
  or logs. Final five-capability support levels are: `acp` resume/MCP
  `Supported` (probe narrows only resume from `loadSession` to
  `Supported`/`ProtocolUnsupported` and keeps `mcp_injection` `Supported` from
  the stdio baseline; `mcpCapabilities` gates only HTTP/SSE transport at session
  mapping); `claude` resume/MCP `Supported` from fixture argv/JSON evidence only
  (real binary absent on this host, disclosed); `codex` resume and stdio MCP
  config `Supported` (http/sse refused `UNSUPPORTED`); `dsh` resume
  `NotImplemented` (the shipped driver allocates attempt-scoped private
  HOME/DSH_HOME removed on close, so a raw shared-store `session/resume` runtime
  falsifier does not constitute driver support) and MCP `ProtocolUnsupported`
  (no SDK JSON-RPC MCP field); `omp-rpc` resume/MCP `NotImplemented` by its
  sealed PureReasoning driver profile; `omp-structured-shot` resume/MCP
  `ProtocolUnsupported`; `pi-rpc` `ProtocolUnsupported`. PureReasoning
  seal/attestation support is not part of that set:
  `Driver::pure_reasoning_support()` reports `zero_tool_seal` and
  `destination_attestation` as `Supported` for `omp-rpc` and
  `ProtocolUnsupported` for every other built-in driver;
  `Driver::structured_shot_support()` reports `output_schema` as `Supported` for
  `codex` and `omp-structured-shot`, `NotImplemented` for `claude`, and
  `ProtocolUnsupported` for every other built-in driver.
- **Seal and prelude refusal.** PureReasoning requires an empty system prompt,
  empty tool surface, empty history, one readable pinned model, and a sealed
  destination matching the consumer's consent. Any mismatch refuses before the
  prompt is written with a stable refusal code and zero prompt writes.
- **StructuredShot isolation.** The omp headless driver owns one process and one
  private `TurnGuard` directory per turn (`0600` `schema.json`, `0600`
  `overlay.yml`, and temp `cwd`), emits only the final valid yield, maps exit
  status deterministically, and proves reclaim on success, refusal, cancellation,
  timeout and close.
- **Cross-mode model selection.** `SessionOptions.model` and NSHM
  `ContractView.model` are admitted on both `Agentic` and `StructuredShot`
  sessions, rejected with `INVALID_INPUT` on `PureReasoning` (and fixture
  `latency` sessions in NSHM), and gated by `Driver::supports_model_selection()`
  before any spawn (`UNSUPPORTED` when `false`). `provider: Some(_)` additionally
  requires `Driver::supports_model_provider()` and an exact safe catalog provider
  id; incapable drivers refuse instead of ignoring it, and no synthetic provider
  alias is stripped. Consumers read the binding view's `supportsModelSelection`
  flag rather than guessing from driver names.
- **Provider-scoped secret boundary.** `ENV_ALLOWLIST` never carries credential-
  shaped keys. Single-provider `<PROVIDER>_API_KEY` forwarding passes through
  `provider_api_key_env_name` and `append_provider_api_key_env` only for real
  host-authenticated child processes (`dsh` `ModelConfig::Official`, `omp-rpc`
  host-auth, and `omp-structured-shot` with a known provider). Loopback and
  isolated test paths never receive provider API keys, and key values never enter
  NSHM DTOs, logs, argv or refusal messages.
- **No hardcoded runtime model ids.** `dsh` derives its default model from
  `dsh --profile sdk --dump-config` at runtime rather than a hardcoded model
  literal; resolution failures return sanitized `PROBE_FAILED`.
- **SemVer caret dependency policy.** External SDK dependencies in publishable
  and fixture Cargo manifests use SemVer caret ranges (no exact `=` pins),
  verified by CI tooling.
- **Supervision and reclaim.** Closing stdin is not reclaim proof. Cancel and
  close always run the reclaim ladder, and failed or unverified proof is retained
  rather than discarded.
- **Discovery safety.** Manifest parsing rejects duplicate ids, commands and
  aliases, empty or duplicate bindings, empty or duplicate profiles, and unknown
  catalog bindings. Executable trust checks canonicalize paths, reject unsafe
  ownership or permissions, and walk bounded shebang chains consistently for
  discovery and custom registration.
- **NSHM frame and callback separation.** Frames are delivered FIFO in emission
  order with monotonically increasing per-turn `seq`; success or error resolves
  only after pending frames drain. `ack(seq)` is a separate consumer clock hook.
  Callback and answer values remain engine-thread-only and non-`Send`.
- **Driver identity and launch composition.** The core `AgentsHub` facade matches a manifest transport
  to a registered driver (`same_transport`) by variant plus `sdk` for
  `NativeSdk` or `protocol` for `Rpc` and `Headless`; launch `args` are
  configuration and never identity. First registered match wins, a miss returns
  `Refusal::Unsupported`, and transport identity does not come from launch
  arguments. Direct-launch drivers compose `sealed_args ++ binding_extra_args`
  through one shared helper; SDK-owned drivers (`claude`, `codex`) delegate final
  argv construction to their SDK and use the helper for sealed-option collision
  validation, with `codex` passing only extras through the SDK's `extra_args`
  passthrough. Sealed flags are driver-owned and binding extras are opaque data,
  never parsed as URL or mode policy; `INVALID_INPUT` rejects any binding arg
  naming a sealed option in `--flag value` or `--flag=value` form. Native SDK
  drivers without passthrough (`claude`, `dsh`) refuse non-empty extras with
  `UNSUPPORTED`; ACP has no sealed flags and passes all binding args as data.
  Sealed args keep their order and never come from a flattened manifest field.
- **Catalog honesty.** A model catalog is read only through a headless protocol
  or driver-owned configuration selected by the verified host catalog binding
  and `CatalogSource`, with zero prompts and no configured-file writes;
  production codex/omp reads use the ambient user `HOME` with a temporary working
  directory, omp-rpc catalog spawns pass only the offline `--config` overlay,
  tests isolate `HOME` per child, and a driver without a matching catalog
  binding/recipe returns `UNSUPPORTED` without spawning. Production `dsh` has no
  catalog source and returns `UNSUPPORTED`. `omp --mode acp` has no
  ACP model listing; `omp` catalogs use the `omp-rpc`
  `omp_rpc_available_models` recipe. Catalog values carry no credentials, headers
  or host paths and are filtered for unsafe provider, model, API and URL strings
  before entering NSHM through the single documented `ModelCatalog::sanitized`
  boundary; a provider whose sanitized model list is empty is omitted from the
  catalog view. The four `safe_catalog_*` helpers are crate-private.
- **Adaptation status honesty.** `AdaptationView` rows are one per manifest entry
  in manifest order, followed by fixture rows when the `fixture` feature is
  enabled, each with `profileBindings` rows in `(binding, profile)` manifest
  order, `supportedProfiles`, `catalogAvailable` and `catalogSource`; fixed
  status/reason literals are `ready`, `unadapted`, `probe_failed` and `none`,
  `not_installed`, `untrusted_file`, `discovery_probe_failed`,
  `driver_not_registered` (no `partial`, no probe payloads or host details).
  Discovery exposes four buckets (`runtimes`, `notInstalled`, `untrusted`,
  `probeFailed`); non-verified buckets carry at most one canonical manifest
  `entry.id` per entry in manifest order, never raw alias spellings, and omit
  entries already present in `runtimes`; `collapse_verdicts` resolves per entry
  with precedence `Verified > UntrustedFile > ProbeFailed > NotInstalled` while
  ties keep the first verdict; untrusted entries stay in `untrusted` with a
  `probe_failed` / `untrusted_file` row. Row classification follows fixed
  first-match precedence: (1) `ProbeFailed` → `probe_failed` /
  `discovery_probe_failed`; (2) `UntrustedFile` → `probe_failed` /
  `untrusted_file`; (3) missing driver or driver profile refusal → `unadapted` /
  `driver_not_registered`; (4) `NotInstalled` → `unadapted` / `not_installed`;
  (5) otherwise → `ready` / `none`. Host aggregation reports discovery failure
  first, then `Ready` when any row is `Ready`, else `Unadapted` with
  `DriverNotRegistered` when any row has that reason, else `NotInstalled`, else
  `DriverNotRegistered`. Partial-driver multi-binding consistency is mandatory:
  unregistered binding rows stay `Unadapted`/`DriverNotRegistered` with
  all-`Unobserved` metadata, registered rows stay `Ready` when verified, host
  `supported_profiles` contains only registered+admitted profiles, and host
  `status` is `Ready` when any row is `Ready`; `AdaptationStatus::Ready` never
  implies all capabilities or profiles are supported. `catalog_available` is true
  only for a verified host whose catalog binding resolves to a registered driver
  accepting its source, and `catalog_source` is `Some(source)` exactly then.
  `Unobserved` is declared but not confirmed on this host, never a failure: hard
  probe failures remain `ProbeFailed` / `discovery_probe_failed`, untrusted files
  remain `ProbeFailed` / `untrusted_file`, and probe refusals remain `Refused`.
- **Finite bounds and stable refusals.** Handshakes and session operations carry
  finite deadlines, and protocol or transport failures map to stable `Refusal`
  codes; raw SDK messages and stderr stay local and never enter NSHM DTOs. A failed
  turn is always `Err(Refused)`; `StopReason` has only `EndTurn`, `MaxTurns` and
  `Cancelled`, and NSHM never projects `stop: "refused"`. Refusal code spellings are
  stable programmatic contracts.

## Public surface

- Evolving public enums and opaque driver/session/registry structs are
  `#[non_exhaustive]`; closed wire vocabularies and plain-data request/manifest
  structs stay externally constructible.
- `supervise` and `catalog` implementation modules are crate-private. The root
  exports only reclaim proof facts from supervision; discovery exposes a documented
  facade over its crate-private implementation.
- `SessionBounds`, `AgenticSession`, `Sdk::OmpRpc`, `RpcWriteObservation`,
  `dsh_monotonic_ns`, `DshTimeouts.admission`, custom ACP `env_keys`, and the
  `CatalogSource::{Fixture, DshDriverProfile}` variants do not exist.
- Every catalog CLI exit path evaluates its `ReclaimProof`; a failed proof takes
  precedence while retaining the primary refusal as its cause.

## Where it lives

- `crates/agents-hub/src/lib.rs`, `src/hub.rs`, `src/adaptation.rs`,
  `src/acp_agent.rs`, `src/contracts.rs`, `src/capability.rs`, `src/refusal.rs`,
  `src/handles.rs`, `src/manifest.rs`, `src/discovery/`, and `src/supervise/`
- `crates/agents-hub/src/acp/` and `src/native/{shared,pure,agentic,providers}/`
- `crates/agents-hub/src/native/shared/omp_structured_shot.rs` and
  `crates/agents-hub/harnesses.json`
- `crates/agents-hub-fixtures/src/bin/` and `tests/`
- `crates/agents-hub-nshm/src/lib.rs`, `src/views.rs`, `src/session.rs`,
  `src/events.rs`, and `tests/`; development-only fixture and latency drivers live
  in the non-published `crates/agents-hub-dev/` crate.
- `crates/agents-hub-conformance/src/` and `tests/conformance.rs`
- `crates/agents-hub-loopback/src/` and `tests/`
- **Optional deadline.** A StructuredShot deadline is per turn, never a
  support-level capability. Absence is valid and does not introduce an implicit
  timeout.
- **Decision records.**
  - `.agents/adr/implemented/architecture/2026-12-20-structured-shot-kernel.md`
  - `.agents/adr/implemented/architecture/2026-12-21-host-auth-model-selection-and-caret-ranges.md`

## Change obligations

- Any change to `SessionProfile`, `StructuredShotTask`, `StructuredShotSupport`,
  `TurnRequest`, `ProbeReport`, `ProfileBindingAdaptation`, NSHM DTOs or generated
  hub methods updates this page, declarations, parity/boundary tests, public docs
  and docs-drift guards in the same change.
- Adding or changing a driver updates feature wiring, capability and support
  declarations, `supported_profiles()`, manifest bindings, fixture evidence,
  conformance handling, public docs and this page. A `Supported` level requires
  named evidence and an explicit disclosure when live authenticated behavior is
  unverified.
- Changing `Transport::Headless`, omp argv, `TurnGuard` schema/overlay isolation, NDJSON bounds,
  final-yield selection, exit mapping or reclaim behavior updates the driver,
  fixture and regression tests, conformance handling, public docs, the ADR and
  this page together.
- Changing catalog recipes or `Driver::list_models` updates the host catalog
  table, docs-drift guard and this page. Dependency and toolchain pins remain in
  declaring manifests; this page names the manifest source rather than copying
  exact versions.
