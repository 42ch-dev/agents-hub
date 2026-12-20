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
- **Core contracts.** `PermissionMode` is closed to `DenyAll` (default) and
  `AllowAll`. `SessionProfile` is closed to `Agentic`, `PureReasoning` and
  `StructuredShot`, with `SessionProfile::ALL` in that order and stable snake_case
  literals `agentic`, `pure_reasoning` and `structured_shot`. `ModelSelection`
  carries `provider` and `model_id`. `SessionOptions` carries `profile`,
  `permission_mode`, `cwd`, `timeout`, `model`, `resume` and `mcp_servers`;
  `SessionOptions::new(cwd)` defaults to Agentic/DenyAll with no timeout, model,
  resume token or MCP servers. `StructuredShotTask { prompt, output_schema,
  deadline: Option<Duration> }` is carried by `TurnRequest::StructuredShot`.
  `StructuredShotSupport { output_schema }` is the only StructuredShot-scoped
  support shape; `all(level)` sets that field and `is_supported()` checks only it.
- **Manifest and discovery.** The embedded `harnesses.json` uses schema version 2:
  `Manifest { version: 2, entries: Vec<Entry> }`, ordered
  `bindings: Vec<ProfileBinding>`, optional host-level `catalog`, and
  `Transport::{Acp, NativeSdk, Rpc, Headless}`. `Headless { protocol, args }`
  compares identity by protocol while ignoring launch args. The built-in manifest
  declares 26 hosts and 28 execution-profile bindings: 22 ACP, 3 native SDK, 2 RPC
  and 1 headless. `omp` has three bindings on one verified handle: ACP `agentic`,
  `omp-rpc` `pure_reasoning`, and `omp-headless` `structured_shot`.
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
  `[StructuredShot]` for omp StructuredShot. `omp-structured-shot` uses
  `Transport::Headless { protocol: "omp-headless", args }`, declares streaming and
  cancel, and reports `StructuredShotSupport.output_schema = Supported`.
- **StructuredShot deadline.** A task deadline is optional. Rust accepts any
  nonzero `Duration` up to one hour, including sub-millisecond values; NSHM
  `TurnRequestView.deadlineMs` accepts `1..=3_600_000` milliseconds. A supplied
  deadline is bounded by the session timeout when both exist. A missing task
  deadline uses the session timeout when present; with neither bound the turn
  runs without a deadline. Expiry cancels and reclaims the driver turn before
  returning `TIMEOUT`. Deadline enforcement is not a `StructuredShotSupport`
  level.
- **omp StructuredShot isolation.** Each turn creates a private `0700` guard
  directory containing a `0600` schema file and an isolated `0700` `HOME`, spawns
  one fresh `omp --mode json` process, writes the prompt only to stdin, and closes
  stdin. Host `HOME`, XDG and `OMP_AGENT_DIR` state is removed, and
  `PI_CODING_AGENT_DIR` is not forwarded. Bounded NDJSON parsing accepts only the
  last non-error `tool_execution_end` record whose `toolName` is `yield` before
  `agent_end`, and emits it as exactly one final `TurnFrame::Text`. Exit `0`
  succeeds only with a valid yield and `agent_end`; exit `2` maps to
  `INVALID_INPUT`; exits `1`, `3` and `4` map to `PROTOCOL_ERROR`; missing or
  unexpected status is `PROTOCOL_ERROR`. `--max-time` is not used. Raw host
  records, stderr, paths, argv, environment, PIDs and session headers never enter
  frames, DTOs or refusals.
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
  cover the omp binding, private schema/HOME handling, final-yield framing, exit
  mapping, cancellation, deadline reclaim and auth-environment isolation.
- **Verification boundary.** `omp-structured-shot` is documented as `Supported`
  for schema-constrained output from deterministic fixture evidence and prior
  Stage 0 evidence. Live authenticated `omp` yield and authentication-environment
  behavior remain unverified; no live provider, network or credential call is part
  of this contract's evidence.

## Invariants

- **Opaque boundary.** Values crossing NSHM never carry host paths, command lines,
  process identifiers, environment values, credentials or raw protocol frames.
  Consumer-supplied paths, resume tokens, MCP specifications and custom ACP
  registration fields cross only through validated views; secret values stay in
  Rust.
- **Capability honesty.** `Driver::support()` is the source of truth for the five
  core capabilities, and `Driver::supported_profiles()` is the source of truth for
  profile admission. `Driver::structured_shot_support()` has exactly one field.
  No `DriverId` branch or per-profile `required_capabilities()` comparison may
  replace binding and driver admission.
- **Profile binding routing and read-only catalog.** Every profile-scoped
  operation resolves the verified binding first, then the registered transport
  driver, then profile admission. `list_models` resolves only the verified host
  catalog binding and `Driver::supports_catalog(source)`.
- **StructuredShot isolation.** The omp headless driver owns one process and one
  private schema/HOME guard per turn, emits only the final valid yield, maps exit
  status deterministically, and proves reclaim on success, refusal, cancellation,
  timeout and close.
- **Optional deadline.** A StructuredShot deadline is per turn, never a
  support-level capability. Absence is valid and does not introduce an implicit
  timeout.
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

## Where it lives

- `crates/agents-hub/src/lib.rs`, `src/hub.rs`, `src/adaptation.rs`,
  `src/acp_agent.rs`, `src/contracts.rs`, `src/capability.rs`, `src/refusal.rs`,
  `src/handles.rs`, `src/manifest.rs`, `src/discovery/`, and `src/supervise/`
- `crates/agents-hub/src/acp/` and `src/native/{shared,pure,agentic,providers}/`
- `crates/agents-hub/src/native/shared/omp_structured_shot.rs` and
  `crates/agents-hub/harnesses.json`
- `crates/agents-hub-fixtures/src/bin/` and `tests/`
- `crates/agents-hub-nshm/src/lib.rs`, `src/views.rs`, `src/session.rs`,
  `src/events.rs`, `src/latency.rs`, `src/fixture_process.rs`, and `tests/`
- `crates/agents-hub-conformance/src/` and `tests/conformance.rs`
- `crates/agents-hub-loopback/src/` and `tests/`
- Decision record: `.agents/adr/implemented/architecture/2026-12-20-structured-shot-kernel.md`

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
- Changing `Transport::Headless`, omp argv, schema/HOME isolation, NDJSON bounds,
  final-yield selection, exit mapping or reclaim behavior updates the driver,
  fixture and regression tests, conformance handling, public docs, the ADR and
  this page together.
- Changing catalog recipes or `Driver::list_models` updates the host catalog
  table, docs-drift guard and this page. Dependency and toolchain pins remain in
  declaring manifests; this page names the manifest source rather than copying
  exact versions.
