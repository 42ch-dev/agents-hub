# Kernel: agents-hub runtime contracts, transports and NSHM boundary

## Design principles

- **Minimize third-party library adopter friction — never burden integrators for internal ceremony or speculative defensive rules.** Every rule kept here is one a real failure forced; a rule that charges adopters without protecting a genuine hard invariant is removed. Constructible public inputs, working default drivers, decoupled measured MSRVs, pure-Rust discovery, faithful payload pass-through and a non-published development crate exist to keep adopter cost at the call site rather than on internal ceremony.

## Scope

This page describes the current public contracts of the agents-hub kernel crates:
opaque handles, verified discovery, host profile bindings and read-only catalog
bindings, supervised driver and session lifecycle, capability negotiation,
StructuredShot turns, conformance checking, refusal semantics, the Native Shell
module (NSHM) surface, and the driver role split. Per-driver wire-field mappings,
fixture test plans and raw measurement logs live with the code or local evidence.

## Current state

- **Workspace.** Six crates form the workspace: `crates/agents-hub` (publishable
  kernel), `crates/agents-hub-nshm` (publishable NSHM native module over
  `nsh-core`), `crates/agents-hub-dev` (non-published `publish = false` development
  crate owning Workbench Mock, scripted-latency, loopback and fixture-process
  behavior; its `supervise` module re-includes `crates/agents-hub/src/supervise/
  {reclaim,request,spawn,tree}.rs` and `win32_job.rs` on Windows through `#[path]`
  attributes), `crates/agents-hub-fixtures` (internal fixture binaries and
  fixture-driven driver tests), `crates/agents-hub-conformance` (internal black-box
  conformance suite), and `crates/agents-hub-loopback` (internal loopback test
  harness). Consumer fixtures and prototypes live under `fixtures/` and
  `examples/`. Published packages contain no `fixture` feature, latency binary,
  `ScriptedDriver`, magic `"latency"` profile or test seams. Both published
  manifests declare docs.rs metadata with all features and the `docsrs` rustdoc
  cfg, each crate root enables `doc(cfg)` under that cfg only, and each crate
  ships a `NOTICE` carrying the cleaned release notice text.
- **Core contracts.** `PermissionMode` is closed to `DenyAll` (default),
  `AllowAll`, `Default` and `Interactive`; NSHM literals are `denyAll`, `allowAll`,
  `default` and `interactive`. Static modes use no JavaScript permission callback;
  `Interactive` routes each request to `SessionOptions.approval_handler:
  Option<Arc<dyn ApprovalHandler>>` (NSHM `onApproval`) and is fail-closed: a
  missing handler, handler error, timeout or `Cancel` denies or cancels.
  `ApprovalRequest { id, kind, title, detail, options }` carries `ApprovalKind`
  (`ToolCall`, `CommandExecution`, `FileChange`, `Permissions`, `UserInput`,
  `Other`), `ApprovalOption { id, label, decision }` and `ApprovalDecision`
  (`AllowOnce`, `AllowAlways`, `DenyOnce`, `DenyAlways`, `Cancel`,
  `UserInput { text }`). `Default` is accepted by every driver: ACP fails closed by
  selecting a reject option, or cancelling when no reject option is offered; Codex
  sets `AskForApproval::Never` for `DenyAll` (pinning a read-only sandbox when no
  explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` for `Default`,
  `AllowAll` and `Interactive`, and sets `ApprovalsReviewer::User` on thread start,
  resume and structured-shot turn start, with only `AllowAll` accepting approval
  requests, `Interactive` asking the approval handler, and `Default` declining or
  denying them; Claude routes tool permission requests, denies them under `DenyAll`
  and `Default` with the session permission policy reason (only `AllowAll` allows),
  and asks the approval handler under `Interactive`; drivers without permission
  routing preserve host/SDK default behavior.
  `SessionProfile` is closed to `Agentic`, `PureReasoning` and `StructuredShot`, with
  `SessionProfile::ALL` in that order and stable snake_case literals `agentic`,
  `pure_reasoning` and `structured_shot`. `ModelSelection` carries `model_id` and
  optional `provider`, `reasoning_effort` and `service_tier` overrides (builders
  `with_provider`, `with_reasoning_effort`, `with_service_tier`; omitted values use
  runtime defaults; provider selection is not gated by catalog `customizable`).
  `SessionOptions` carries `profile`, `binding`, `permission_mode`,
  `approval_handler`, `sandbox_policy`, `instructions`, `max_turns`, `env`, `cwd`,
  `timeout`, `model`, `resume` and `mcp_servers`; `SessionOptions::new(cwd)` defaults
  to Agentic/DenyAll with `SandboxPolicy::HostDefault`, no explicit binding,
  approval handler, instructions, max turns, env overlay, timeout, model, resume
  token or MCP servers, and complete `with_*()` builders (including `with_binding`,
  `with_approval_handler`, `with_sandbox_policy`, `with_instructions`,
  `with_max_turns`, `with_env`).
  `SessionOptions.timeout` is the sole overall turn deadline.
  `StructuredShotTask { prompt, output_schema, instructions }` is carried by
  `TurnRequest::StructuredShot`; `instructions: Option<String>` is built with
  `with_instructions(Option<String>)`, and no per-task deadline field exists.
  `TurnRequest::Multimodal { content: Vec<ContentBlock> }` (builder
  `TurnRequest::multimodal`) carries `ContentBlock::{Text, ImageBase64, ImagePath,
  FileRef}` blocks; `TurnRequest::agentic(prompt)` builds a plain agentic request.
  The `Session` trait exposes `id()` (`ses_…`), `capabilities()` (measured narrowed
  capabilities), `resume_token()` (default `None`), `steer(prompt)` (default
  `Err(UNSUPPORTED)`), `advertised_models()` / `current_model()` (default
  `Ok(Vec::new())` / `Ok(None)`), `set_model(selection)` (default
  `Err(UNSUPPORTED)`), and `Refused.prompt_dispatched` (`bool`,
  `with_prompt_dispatched`). `Cleanup` has
  `Done`, `Failed`, and `NotNeeded`; a lazy driver that never spawned a
  process reports `NotNeeded` and still classifies as `Reclaimed`.
  `StructuredShotSupport { output_schema }` is the only StructuredShot-scoped
  support shape; `all(level)` sets that field and `is_supported()` checks only it.
  Public input and extension structs carrying `#[non_exhaustive]` provide `::new()`
  and complete `with_*()` builders, or remain constructible plain-data structs.
- **Dependency ranges and toolchain facts.** Publishable crates
  (`crates/agents-hub/Cargo.toml`) and internal fixtures
  (`crates/agents-hub-fixtures/Cargo.toml`) declare external SDK dependencies with
  SemVer caret ranges rather than exact `=` pins; CI enforces that policy via
  `tooling/semver/check.mjs` and `tooling/ci/sdk-updates.mjs`. `agents-hub`
  declares its own measured lowest MSRV in `crates/agents-hub/Cargo.toml`
  independently of the `nsh-core` floor `agents-hub-nshm` requires; manifest files
  remain the sole source for range, feature, MSRV and version values.
- **Manifest and discovery.** The embedded `harnesses.json` uses schema version 2:
  `Manifest { version: 2, entries: Vec<Entry> }`, ordered
  `bindings: Vec<ProfileBinding>`, optional host-level `catalog`, and
  `Transport::{Acp, NativeSdk, Rpc, Headless}`. `Entry` carries `id`, optional
  `display_name`, optional `command`, `aliases`, ordered `bindings` and optional
  `catalog`; the former dead `probe` field and `manifest::Probe`/`ProbeShell` types
  are removed. `Headless { protocol, args }` compares identity by protocol while
  ignoring launch args. The built-in manifest declares 26 hosts and 29
  execution-profile bindings: 23 ACP, 3 native SDK, 2 RPC and 1 headless. `dsh`
  declares ordered multi-binding routing with a primary `native_sdk` (`dsh`) binding
  and an `acp` fallback (`--profile acp`). `omp` has three bindings on one verified
  handle: ACP `agentic`, `omp-rpc` `pure_reasoning`, and `omp-headless`
  `structured_shot`. Driver-owned sealed flags are not carried in manifest bindings;
  binding `args` are extra arguments appended after sealed args. Discovery spawns no
  login shell by default: it scans the caller process `PATH` — or
  `ProbeEnv.env["PATH"]` when supplied — in pure Rust with cross-platform
  `PathEnrichment` and verifies the file trust chain of every candidate. Heuristic
  `PathEnrichment` directories are appended after the caller `PATH` while explicit
  `extra_dirs` are prepended before it; candidates include `/usr/local/bin` and
  `/usr/local/sbin` on Linux and macOS, home-managed tool directories, `VOLTA_HOME`
  or `NVM_DIR` paths, Nix profile directories (`~/.nix-profile/bin`,
  `~/.local/state/nix/profile/bin`, `/etc/profiles/per-user/$USER/bin`,
  `/nix/var/nix/profiles/default/bin`, `/run/current-system/sw/bin`), and on macOS
  `/etc/paths` plus sorted `/etc/paths.d/*` entries. On Windows, bare command names
  resolve through case-insensitive `PATHEXT` extensions (`.exe` first; default
  `.COM;.EXE;.BAT;.CMD`), and `.cmd`/`.bat` candidates are invoked through a
  validated batch path that rejects `cmd.exe` metacharacters and quoting hazards
  with `INVALID_INPUT` without echoing argv. `DiscoveryOptions` (`login_shell`,
  `extra_dirs`; `::new()`, `with_login_shell`, `with_extra_dirs`) drives
  `AgentsHub::discover_with_options`; `Discovery::run_with_login_shell` is the
  explicit direct-manifest login-shell entry point. A
  login-shell probe exists only as an explicit opt-in, runs the user shell under
  the real `HOME`, and quotes the `fish` `set -gx PATH` list correctly.
  `ProbeEnv::current()` and `AgentsHub::discover_default()` supply the caller
  environment. When an opt-in probe batch exceeds `ProbeEnv.deadline`, `run_batch`
  captures the `ReclaimProof` from process reclaim and records its cleanup/proof
  class in `ProbeFailure.detail`.
- **Brand metadata and icons.** `agents_hub::brand` is compiled only with the
  `brand-assets` feature (default for `agents-hub`; `agents-hub-nshm` always
  enables it through its `agents-hub` dependency). One `LazyLock` table parses
  the embedded `harnesses.json`, `assets/harnesses/provenance.json`, and 25
  bundled SVG assets once and indexes every canonical id, command, and alias
  case-insensitively in O(1). `HarnessPresentation` carries `id`, display and
  short names, vendor, aliases, homepage, login/install hints, transports,
  profiles, light/dark `AccentColor`, `HarnessIconKind`, and
  `has_official_icon`; `HarnessIcon` carries `kind`, `view_box`, parsed
  `IconPath` elements (inherited `IconFillRule`, optional stroke and stroke
  width), exact `svg` text, and fallback `initials`, with `data_uri()`
  percent-encoding the SVG. `catalog()`, `get()`, `icon()`, and
  `icon_or_fallback()` never touch discovery; `prime-agent` is the built-in
  monogram fallback (`PA`), and unknown keys derive a deterministic one- or
  two-character monogram. Discovery, doctor, and session payloads stay free of
  brand data. NSHM exposes the same catalog through static
  `AgentsHub.harnessCatalog`/`harnessMeta`/`harnessIcon`/`harnessIconOrFallback`
  methods and `HarnessCatalogEntryView`/`HarnessIconView`/`AccentColorView`/
  `IconPathView`/`HarnessIconKind`/`IconFillRule` views, callable before
  `open()` or discovery and mirrored on `DevAgentsHub`; the `agents-hub
  harnesses` CLI prints the same data.
- **Routing, supervision and launch composition.** `AgentsHub::resolve_profile_binding(runtime,
  profile, binding_id)` resolves the verified binding owning the profile (filtered
  to `binding_id` when explicitly selected on `SessionOptions.binding` /
  `ContractView.binding`), matches the registered driver for that binding transport
  through `same_transport`, and then requires
  `driver.supported_profiles().contains(&profile)`. Missing binding, driver or
  admission returns `UNSUPPORTED` without spawning; a missing-driver refusal names
  the Cargo feature that supplies one. `inspect_profile(runtime, profile)` and
  `inspect_profile_binding(runtime, binding_id, profile)` return one unified
  `ProfileBindingAdaptation` row (NSHM `inspectProfile` / `inspectProfileBinding`
  delegate directly to Rust). `probe_for_binding(runtime, binding_id, profile)`
  selects the named binding for the handshake and records `host_auth` for that
  binding (`probe_for` keeps first-runnable-binding behavior). `Session::set_model`
  switches an open session in place: ACP updates its advertised model config option
  (accepting `provider` as validated selection metadata without sending it on the
  wire, rejecting `service_tier` with `UNSUPPORTED`, rejecting a switch during an
  active turn with `INVALID_INPUT`, and requiring an advertised thought-level option
  for `reasoning_effort`); Codex stores a mid-session model selection and applies it
  on the next `turn/start` (rejecting a switch during an active turn with
  `INVALID_INPUT`); PiRPC requires an explicit `provider` (`INVALID_INPUT` when
  missing), applies `reasoning_effort` via `set_thinking_level`, and rejects
  `service_tier` with `UNSUPPORTED`; other built-in drivers return `UNSUPPORTED`.
  `run_once` (NSHM `runOnce`, returning `RunOnceResultView { outcome, proof }`)
  opens a session, runs one turn, and always closes it. `supported_profiles(runtime)` reports only
  verified binding profiles admitted by registered drivers in `SessionProfile::ALL`
  order. `list_models(runtime)` resolves only the host catalog binding and never
  the active execution profile; tier refusals are `UNSUPPORTED` with message
  `model catalog is <tier> (<reason>)`. `open_session` defaults an empty working directory
  to `hub.cwd()`. Drivers spawn only through `Supervisor`; cancel and close run the
  bounded reclaim ladder and retain survivor or unverified evidence when reclaim is
  not proven. `close().await -> ReclaimProof` remains the primary reclaim contract;
  `ProcessTree` and `TreeGuard` also implement `Drop` and kill an unreclaimed
  process group as a safety net, reporting nothing and replacing no proof. On Unix,
  `TreeGuard` observes the SDK-owned leader with `waitid` (`WNOWAIT`) and
  suppresses the group signal only when the leader is confirmed reaped (`ECHILD`),
  preserving pgid-reuse safety; other observation errors keep the safety net, and
  Windows terminates the Win32 Job Object (`TerminateJobObject`) and polls the job's
  PID list for real reclaim observations. Unix reclaim is process-group scoped: a
  descendant that calls `setsid()` leaves the supervised process group and is not
  observed or signalled by the group-scoped ladder. Every driver composes `sealed_args ++ binding_extra_args` through one
  shared helper; sealed flags are driver-owned, binding extras are opaque data
  never parsed as URL or mode policy, and `INVALID_INPUT` rejects any binding arg
  naming a sealed option in `--flag value` or `--flag=value` form. Native SDK
  drivers pass extras through an SDK passthrough where one exists (`codex`) and
  refuse non-empty extras where it does not (`claude`, `dsh`); ACP has no sealed
  flags and passes its whole binding `args` list as data.
- **Drivers.** `agents-hub` exposes seven feature-gated drivers: `acp`, `claude`,
  `codex`, `dsh`, `omp-rpc`, `omp-structured-shot` and `pi-rpc`; `all-drivers`
  enables all seven and `default = ["all-drivers"]` enables every built-in driver
  out of the box, while `default-features = false` stays the slim core build.
  Built-in profile overrides are `[Agentic]` for ACP, DSH and PiRPC;
  `[Agentic, StructuredShot]` for Claude and Codex; `[PureReasoning]` for omp RPC;
  and `[StructuredShot]` for omp StructuredShot. `supports_model_selection()` is
  `true` for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot` and `pi-rpc`,
  and `false` for `omp-rpc`. `supports_model_provider()` is `true` for `acp`,
  `codex`, `dsh`, `omp-structured-shot` and `pi-rpc`; a driver that cannot carry a provider
  override refuses `provider: Some(_)` with `UNSUPPORTED` instead of ignoring it.
  `supports_reasoning_effort()` is `true` for `acp`, `claude`, `codex`, `dsh`,
  `omp-structured-shot` and `pi-rpc`, and `supports_service_tier()` is `true` for `codex` only;
  both flags project onto `ProfileBindingAdaptation` and `ProfileBindingView` as
  `supports_reasoning_effort`/`supportsReasoningEffort` and
  `supports_service_tier`/`supportsServiceTier`, and unsupported overrides return
  `UNSUPPORTED` before spawn while values failing `safe_catalog_name` return
  `INVALID_INPUT`. Codex maps JSON-RPC `-32602` (`InvalidParams`) structured-schema
  rejections to `INVALID_INPUT`. StructuredShot `instructions` are supported by
  `omp-structured-shot` and `claude` through the sealed `--system-prompt` argument
  per ephemeral process and by `codex` through an ephemeral per-turn thread with
  `developer_instructions`. `Session::resume_token()` is implemented by `acp`,
  `claude`, `codex`, `dsh` and `pi-rpc`; `Session::steer(prompt)` is implemented by
  `codex`, `dsh` and `pi-rpc` (trait default `UNSUPPORTED`). `AcpDriver` accepts no catalog source and exposes no
  `list_models` (`listModels: no`); ACP open-session model listing is the
  session-advertised path.
  Each `ProfileBindingAdaptation` carries `supports_model_selection`,
  `supports_model_provider` and `host_auth`; NSHM projects them as
  `ProfileBindingView.supportsModelSelection`, `supportsModelProvider` and
  `hostAuth` (dedicated `HostAuthStatus`). Unregistered-driver rows report `false`
  for model selection and `Unobserved` for support/auth metadata, and rows retain
  manifest binding/profile order. `omp-structured-shot` carries no Experimental
  label after single-host `omp 19.8.14` live verification and uses
  `Transport::Headless { protocol: "omp-headless", args }`, declares streaming
  and cancel, and reports `StructuredShotSupport.output_schema = Supported`.
  `acp` uses protocol-step budgets of `30s` for session-new and `45s` for the
  handshake, not whole-turn budgets. `dsh` resolves its default model dynamically
  via `dsh --profile sdk --dump-config` (no hardcoded model identifier) and maps
  resolution failure to sanitized `PROBE_FAILED`.
- **Zero kernel credential handling and caller-environment inheritance.** The
  kernel has no provider key env-name mapping, alias, fallback or injector. No
  production driver spawn calls `env_clear()` or filters environment names through
  an allowlist: open, probe, turn and model-listing children inherit the caller
  process environment unchanged. That is standard OS inheritance: a harness
  behaves under `agents-hub` as it does under a shell, a new host needs no kernel
  change, and a caller who wants isolation controls the environment it launches
  `agents-hub` with. The kernel never reads, parses, maps, selects, injects,
  accepts (in DTOs or NSHM) or logs a secret value; it never reads a credential
  file. Host authentication availability is evidenced only by a host-owned probe,
  handshake or turn outcome. Rust `ProbeReport.host_auth` and
  `ProfileBindingAdaptation.host_auth`, and the Native Shell projection, use
  `HostAuthStatus::{Unobserved, Ready, Unavailable}`. Rust exposes
  `AgentsHub::host_auth_status_for(runtime, profile)` and
  `AgentsHub::host_auth_status_for_binding(runtime, binding_id, profile)`. Authentication unavailability
  is never `CapabilitySupport::ProtocolUnsupported`. A classified authentication
  failure returns `Refusal::HostAuthUnavailable` (wire `HOST_AUTH_UNAVAILABLE`) with
  a constant per-host message naming host login or the caller environment and zero
  child output copied into `Refused.message`. Classification has two tiers:
  strictly structured-code-only drivers (`acp`, `codex`) map only ACP JSON-RPC
  `-32000 AuthRequired` and Codex structured `codexErrorInfo: unauthorized` from a
  terminal turn error, non-retrying error notification or JSON-RPC error `data`;
  sanitized error-frame / drained-stderr drivers (`pi-rpc`, `dsh`, `omp-rpc`,
  `omp-structured-shot`) map explicit auth-rejection RPC error frames (`pi-rpc`,
  `dsh`, `omp-rpc`) and bounded drained-stderr auth-failure diagnostics (`dsh`,
  `omp-rpc`, `omp-structured-shot`) to sanitized `HOST_AUTH_UNAVAILABLE`. `claude`
  classifies structured authentication errors (`authentication_error`,
  `AuthenticationFailed`, and `AuthStatus.error`) to sanitized
  `HOST_AUTH_UNAVAILABLE` and supports `permission_policy`, `structured_shot`, and
  `StreamEvent` partial streaming (supported through the `claude-codes` SDK and
  exercised by deterministic fixture tests in CI).
  Installed `omp` ACP can remain generic `PROTOCOL_ERROR` in about 2 ms with no
  `-32000`, and installed `codex` can remain `TIMEOUT` after 80–90 s with no
  `unauthorized` event; these are host limitations, not passes. Installed `pi`
  returns deterministic `HOST_AUTH_UNAVAILABLE`, while built-in `omp-rpc`, `dsh`,
  `acp`, `claude`, `pi-rpc`, and `omp-structured-shot` probes report `Unobserved`
  (`codex` probes read `account/read`
  and classify `Ready`, `Unavailable` on `HOST_AUTH_UNAVAILABLE`, or `Unobserved`,
  mapping HTTP `401`/`403` to `HOST_AUTH_UNAVAILABLE`). Across all drivers, the
  kernel never inspects
  credential files or host config files to guess auth, never reclassifies `TIMEOUT`
  as `HOST_AUTH_UNAVAILABLE`, and never echoes child stderr, peer text, argv,
  environment values or host paths into `Refused.message`. Successful turns update
  readiness for every auth-dependent driver; `Unobserved` evidence never overwrites
  recorded state. Security disclosure: `agents-hub`
  inherits the caller process environment on every driver spawn and does not
  isolate unrelated environment secrets from spawned harnesses and tools; a child
  sees every variable the caller holds, secrets included. In Native Shell apps this
  native child inheritance is not filtered by the `nsh.json` JavaScript
  `process.env` allowlist. Callers own process-environment hygiene, and the crate
  READMEs state this.
- **No production inference.** Production drivers contain no loopback base-URL
  inference, no isolated or rewritten `HOME`, no synthetic `models.yml` and no
  `cfg(debug_assertions)` path; `with_catalog_home`, the codex fixture hooks and
  every `AGENTS_HUB_LOOPBACK_*` read are absent from published code. Every
  production driver launches over the ambient host `HOME` inherited from the caller,
  so the host authenticates from its own stored configuration or caller variables.
  Isolation that remains belongs to explicit test/loopback fixtures only. Mock,
  scripted-latency, loopback and fixture-process behavior lives in
  `crates/agents-hub-dev`, whose `supervise` module re-includes the kernel's
  `supervise/{reclaim,request,spawn,tree}.rs` (and `win32_job.rs` on Windows)
  sources through `#[path]` attributes; that crate reaches the kernel through
  the public `Driver` trait, `AgentsHub::with_drivers`/`register_driver`, manifest
  `Entry`, `VerifiedRuntime::verify` and NSHM's Rust-only extra-driver/extra-runtime
  constructor.
- **omp RPC host-auth and catalog.** `omp-rpc` keeps the 8-step prelude seal intact
  for `PureReasoning`, launches over the ambient host `HOME` and inherited caller
  environment, and has a prompt-free auth probe so `probe_for(PureReasoning)`
  reaches an auth verdict instead of an unconditional `CONSENT_MISSING`. The
  read-only catalog uses a private temporary working directory and an offline
  `--config` overlay, bounded time and bounded drained stderr; production code
  writes no synthetic `models.yml` and has no loopback base-URL mode.
- **Sole turn timeout.** `SessionOptions.timeout` is the only overall turn bound.
  One admission validator checks profile, permission mode, model, resume, MCP
  servers and timeout for hub, NSHM and direct `Driver::open`; zero timeout is
  `INVALID_INPUT`, any positive duration is accepted with checked arithmetic and no
  upper cap, and the bound is enforced once. Direct `Driver::open` is the validated
  public entry; custom drivers use the public `open_bounded` helper and no public
  `open_raw` exists. Drivers keep protocol-step budgets only (handshake,
  acknowledgement, cancel, reclaim, close) and have no whole-turn driver budget; no
  hardcoded one-hour literal remains. `TurnRequestView` in NSHM carries no deadline
  field.
- **omp StructuredShot isolation and wire contract.** `omp-structured-shot`
  carries no Experimental tier label after the single-host `omp 19.8.14` live run
  (crate READMEs, kernel spec, binding documentation). Each turn creates a private `0700` `TurnGuard` directory
  holding only a `0600` `schema.json`, a `0600` `overlay.yml` and a temporary
  working directory; it launches one fresh `omp --mode json` process over the
  ambient host `HOME`, writes the prompt only to stdin and closes stdin. It never
  rewrites `HOME`, never forwards a provider key and never uses `--max-time`.
  Structured output is supported (`StructuredShotSupport.output_schema = Supported`)
  on Claude, Codex and omp StructuredShot, and `ProtocolUnsupported` for the other
  built-in drivers. Bounded NDJSON parsing
  supports multi-`agent_end` retry recovery and considers only `tool_execution_end`
  records whose `toolName` is `yield` and `isError` is `false`. Discrimination is
  only on the explicit outer `details.status` of the `yield` result: only terminal
  `success` carrying `details.data` produces the payload, and that data is returned
  verbatim without reclassifying an inner `status` (an inner `status` key is caller
  data and `approved` is not an outer yield status). Outer `success` without
  `data`, non-terminal section yields, `aborted`, missing or malformed status,
  `isError: true` and exit `4` without a valid yield are sanitized `PROTOCOL_ERROR`
  refusals; key count is never used. The payload is emitted as exactly one final
  `TurnFrame::Text`. Stderr is piped, drained and sanitized before error reporting.
  Exit `0` succeeds only with a valid yield and `agent_end`; exit `2` maps to
  `INVALID_INPUT`; exits `1`, `3` and `4` map to `PROTOCOL_ERROR`. Raw host records,
  stderr, paths, argv, environment, PIDs and session headers never enter frames,
  DTOs or refusals. The yield contract is proven by deterministic fixtures and the
  single-host, single-version `omp 19.8.14` live run; this is not a multi-host or
  multi-version guarantee.
- **DSH turn correlation.** The driver captures the `messageId` returned by
  `session/prompt` and ignores notifications until a `session.event` of type
  `agent/inbox/spliced` carries that id in `data.inserted[].id`. Only after the
  matching durable receipt does it accept the turn's events or root `idle` as
  completion. There is no quiet-window drain or session-wide evidence heuristic.
- **Support honesty.** `Capabilities` and `CapabilitySupportSet` carry exactly
  `streaming`, `cancel`, `permission_policy`, `mcp_injection` and `resume` in
  `Capabilities::NAMES` order. `CapabilitySupport` is closed to `Supported`,
  `NotImplemented`, `ProtocolUnsupported` and `Unobserved`; host-authentication
  readiness is carried separately as `host_auth` in Rust and `HostAuthStatus` in
  NSHM, never overloaded onto an auth-dependent capability. Driver declarations
  equal `support().to_capabilities()`, and handshake-derived probes narrow only
  unconfirmed `Supported` levels. `PureReasoningSupport { zero_tool_seal,
  destination_attestation }` remains separate.
- **NSHM surface.** `agents-hub-nshm` targets Native Shell 0.12 over `nsh-core`
  0.12.0 and exposes only `AgentsHub` and `Session` plus opaque DTOs.
  `SessionProfileView` is `agentic | pure_reasoning | structured_shot`;
  `StructuredShotSupportView` has only `outputSchema`. Closed enums are generated
  as TypeScript string-literal unions (`PropEnum`): `SessionProfileView`,
  `AdaptationStatus`, `AdaptationReason`, `DriverId`, `CatalogSource`, `CatalogTier`,
  `CatalogReason`, `ProviderKind`, `HostAuthStatus`, `CapabilitySupport`,
  `PermissionMode` (including `"interactive"`), `SandboxPolicyView`,
  `DiscoveryFailureReason`, `ToolCallStatusView`, `ApprovalKindView`, `StopReason`,
  `ReclaimReason`, `LeaderExit`, `TreeExit`, `AbortObservation`, `Cleanup`
  (including `"not_needed"`), `ReclaimClass`, `RefusalCode` (including
  `"HANDLE_CLOSED"`, `"RATE_LIMITED"`, `"QUOTA_EXCEEDED"`, `"MODEL_NOT_FOUND"` and
  `"CONTEXT_OVERFLOW"`), `HarnessIconKind` (`official`/`fallback`) and
  `IconFillRule` (`nonzero`/`evenodd`). Static `harnessCatalog`, `harnessMeta`,
  `harnessIcon` and `harnessIconOrFallback` expose the brand catalog without a
  hub handle or discovery. `ApprovalDecisionView` and `ContentBlockView` are tagged
  discriminated unions on `kind` and `type`. `McpServerView` is a tagged
  discriminated union on `transport` (`stdio` with `name`/`program`/`args`/`envKeys`,
  `http` and `sse` with `name`/`url` plus optional `headerEnvKeys`), not an interface.
  `ProfileBindingView` exposes `binding`, `profile`, `status`, `reason`, `driver`,
  `capabilities`, `supportsModelSelection`, `supportsModelProvider`,
  `supportsReasoningEffort`, `supportsServiceTier`, `support`,
  `pureReasoningSupport`, `structuredShotSupport` and `hostAuth`; `ProbeView`
  exposes `hostAuth` as well. `ContractView` adds optional `binding` for explicit
  multi-binding selection, optional `sandboxPolicy` (`SandboxPolicyView`:
  `host_default` | `read_only` | `workspace_write` | `full_access`), optional
  `instructions` and `maxTurns` (agentic), and optional `env` (`EnvVarView { key,
  value }`), and `ModelSelectionView` carries `modelId`, `provider?`,
  `reasoningEffort?` and `serviceTier?`. `hub.discover(options?)` accepts optional
  `DiscoveryOptionsView { loginShell?, extraDirs? }`; `hub.inspectProfileBinding`
  and `hub.probeForBinding` select a named binding; `hub.inspectProfile(runtime,
  profile)` and `hub.probeFor` delegate directly to Rust and keep first-runnable
  binding behavior; `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`
  returns `RunOnceResultView { outcome, proof }` and always closes the session.
  `hub.supportedProfiles` is not a method: `DiscoveryView.adaptations` carries
  `supportedProfiles`, `profileBindings`, `catalogAvailable`, `catalogSource`,
  `catalogTier` (one of `catalog`, `default_only`, `session_advertised`, `unavailable`)
  and `catalogReason` (`null` or one of `no_recipe`, `driver_not_registered`,
  `source_unsupported`, `runtime_unverified`, `protocol_has_no_listing`).
  `ModelCatalogView` exposes `providers`, `source`, `customizable`, `readonlyReason`,
  `harnessId`, `defaultProvider`, `defaultModel` and `droppedCount`; `ProviderView`
  exposes `kind` (`"real" | "host_managed"`) and `ModelView` exposes rich metadata
  fields alongside `modelId`. `Session.advertisedModels()` returns `ModelView[]`,
  `Session.currentModel()` returns `ModelView | null`, and `Session.setModel(selection)`
  switches the open session in place (ACP/PiRPC/Codex; other drivers return
  `UNSUPPORTED`); all fail with `HANDLE_CLOSED` after disposal (async methods reject;
  synchronous methods throw). `Session.id()` returns the opaque
  `ses_…` handle, `Session.capabilities()` returns the measured narrowed
  `CapabilityView`, `Session.resumeToken()` returns the native resume token or
  `null`, and `Session.steer(prompt)` delivers a mid-turn steering prompt. `FrameView`
  is a tagged union with `"text"`, `"thought"`, `"tool_call"`, `"tool_call_update"`
  (carrying `seq`, `id`, `output`, and optional `status`, `isError`, `exitCode`,
  `diff`), `"status"` and `"plan"` (the last carries `seq` and payload-faithful
  `text` bounded only to the metadata byte limit).
  `RefusalView` and refusal-shaped errors carry `promptDispatched: boolean`;
  `AgentsHub.parseRefusal` preserves it and defaults plain `{ code, message }`
  objects to `false`. `AcpAgentSpecView.argv` is optional
  and defaults to an empty list.
  `PermissionMode` is `denyAll | allowAll | default | interactive`.
  `TurnRequestView` accepts `profile?`, `consent?`, `prompt`, `outputSchema?`,
  `instructions?` and `attachments?` (`ContentBlockView[]` on `agentic`) with no
  deadline field; `structured_shot` rejects `consent` only; an omitted `profile`
  means the session's bound profile. `instructions` applies to `pure_reasoning`
  and `structured_shot`: on `pure_reasoning` omitted or `null` sends an empty wire
  string (`""`), and passing it on `agentic` returns `INVALID_INPUT`. On
  `structured_shot`, `omp-structured-shot` and `claude` pass `instructions` as the
  sealed `--system-prompt` argument for each ephemeral process and `codex` starts
  an ephemeral per-turn thread with `developer_instructions`. Codex maps JSON-RPC
  `-32602` (`InvalidParams`) structured-schema rejections to `INVALID_INPUT`.
  Portable `outputSchema` values stay in the strict-object JSON Schema subset:
  `type: "object"`, `additionalProperties: false`, all properties in `required`,
  nullable fields as `["<type>", "null"]`, and no `oneOf` + `const` discriminator
  idioms; there are no per-keyword schema dialect capability flags.
  `session.turn(request, onFrame?, onApproval?)` has optional frame and approval
  callbacks; `TurnOutcomeView.usage` (`UsageView` with `inputTokens`, `outputTokens`,
  and optional `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`,
  `contextWindowUsed`, `contextWindowSize`) is exposed; failed turns reject rather
  than projecting `stop: "refused"`. `AgentsHub.parseRefusal` returns `null` for a plain `Error`, a
  `TypeError`, `null` or an object without string `code` and `message`.
  `AgentsHub.ack` and `acked` do not exist. `registerAcpAgent` takes `id`,
  `program`, optional `argv` (defaults to an empty list) and optional `clientInfo`
  with no `env_keys` field. There is deliberately no duplicate `exactDestination`
  boolean: a Tier-1 exact destination requires
  `pureReasoningSupport.destinationAttestation === "supported"`,
  `provider.kind === "real"`, and non-empty `api`/`baseUrl`.
  `ApprovalRequestView`, `ApprovalOptionView`, `ApprovalDecisionView` and
  `ApprovalKindView` project interactive approvals; `onApproval` may return a
  decision or a Promise of one, is pumped on the engine thread through
  `Callback::call_async` concurrently with frame delivery, and is fail-closed (a
  missing active callback returns `CANCELLED` `approval callback unavailable`; a
  timeout uses `ContractView.approvalTimeoutMs` (default 300 seconds) and returns `TIMEOUT`
  `approval callback timed out`). `DiscoveryView` adds `probeFailedReasons` and
  `untrustedReasons` (`DiscoveryFailureView { entry, reason }` with
  `DiscoveryFailureReason` categories). Frames stay FIFO with per-turn sequence
  numbers; one explicit per-turn memory guard (`MAX_BYTES_PER_TURN = 64 MiB`)
  returns `PROTOCOL_ERROR` instead of silently truncating frames (the old
  8192-frame and 256 KiB truncation traps are removed). Opaque metadata (tool-call ids, status) is validated and
  sanitized; model `Text`/`Thought`/`StructuredShot` payloads, tool names and tool
  input (`path`, `cwd`, `command` included) pass through faithfully. Async hub
  operations offload only engine-thread-free `Send` values through
  `nsh_core::element::background`.
- **Conformance and consumers.** `agents-hub-conformance` runs eight black-box
  checks in fixed order (`Discovery`, `Probe`, `Streaming`, `Cancel`, `Timeout`,
  `ForceKillZeroOrphan`, `ZeroToolSeal`, `McpInjection`) and emits a redacted
  structured report; probe evidence includes a redacted `host_auth` fact. Its
  probe check asserts `ProbeReport.profile` and
  `ProbeReport.structured_shot_support` consistency. Real-binary conformance for
  `Transport::Headless` is explicitly `Unsupported`; deterministic fixture tests
  cover the omp binding, private `TurnGuard` schema/overlay handling, explicit
  outer-status yield handling, exit mapping, cancellation, timeout reclaim and
  caller-environment handling. A real probe or open reporting
  `HOST_AUTH_UNAVAILABLE` records `host_auth` evidence and classifies as
  `vendor_auth_locked`, so a tier-one handshake pass without auth evidence is not
  read as an authenticated host.
- **Verification boundary.** `omp-structured-shot` reports
  `StructuredShotSupport.output_schema = Supported` and carries no Experimental
  tier label after the single-host, single-version `omp 19.8.14` live run
  (multi-turn, retry, malformed/exception yield, cancel, timeout, and 10-cycle clean
  reclaim). The outer-status yield contract is proven by deterministic fixtures
  plus that live run; the evidence makes no multi-host, multi-version, or
  real-provider-account claim. `omp` `acp` still returns `-32603` on an empty
  private `HOME` (upstream limitation), and `omp-rpc` cancellation measured
  `26–41 ms` against a `20 ms` host threshold.

## Invariants

- **Opaque boundary.** Values crossing NSHM never carry host paths, command lines,
  process identifiers, environment values, credentials or raw protocol frames.
  Consumer-supplied paths, resume tokens, MCP specifications, custom ACP
  registration fields and model selections cross only through validated views;
  the kernel never reads, accepts or logs a secret value. Caller environment
  hygiene remains the caller's responsibility because child processes inherit the
  caller environment unchanged.
- **Capability honesty.** `Driver::support()` is the source of truth for the five
  core capabilities, `Driver::supported_profiles()` is the source of truth for
  profile admission, `Driver::supports_model_selection()` and
  `Driver::supports_model_provider()` are the sources of truth for binding-view
  model selection, and host authentication is reported separately through
  `host_auth`/`HostAuthStatus` after probe, handshake or turn evidence.
  `HOST_AUTH_UNAVAILABLE` classification has two tiers: strictly structured-code-only
  `acp`/`codex`, and sanitized error-frame / drained-stderr `pi-rpc`/`dsh`/`omp-rpc`/
  `omp-structured-shot`. `claude` classifies structured auth errors to sanitized
  `HOST_AUTH_UNAVAILABLE` through the `claude-codes` SDK. Observed hosts
  that return generic `PROTOCOL_ERROR` (`omp` ACP, about 2 ms), `TIMEOUT` (`codex`,
  80–90 s), or deterministic `HOST_AUTH_UNAVAILABLE` (`pi`), plus `dsh` probes
  reporting `Unobserved` (with `omp-rpc` probes reporting `Unobserved`, `codex` account-read
  probes reporting `Ready`, `Unavailable` on `HOST_AUTH_UNAVAILABLE`, or `Unobserved`
  and mapping HTTP `401`/`403` to `HOST_AUTH_UNAVAILABLE`, and `acp`, `claude`,
  `pi-rpc` and `omp-structured-shot` probes reporting `Unobserved`), remain honestly
  classified without auth-text guessing, timeout reclassification or
  credential-file inspection.
  `Driver::structured_shot_support()` has exactly one field. No `DriverId` branch
  or per-profile `required_capabilities()` comparison may replace binding and
  driver admission.
- **Profile binding routing and read-only catalog.** Every profile-scoped
  operation resolves the verified binding first, then the registered transport
  driver, then profile admission. `list_models` resolves only the verified host
  catalog binding: hub CLI sources (`kimi_provider_list`, `opencode_models`,
  `cli_recipe`) execute driver-independently in the hub; driver sources resolve
  the registered transport driver's `Driver::supports_catalog(source)` with
  fallback to non-empty declared `recipes` where the manifest permits; unbound
  catalogs follow the unbound tier/reason refusal path. `Manifest::validate`
  rejects non-empty `recipes` on `kimi_provider_list`/`opencode_models` and an
  empty `cli_recipe`.
- **Resume and MCP injection.** `SessionOptions.resume` is validated as 1 to 512
  ASCII graphic bytes (`0x21..=0x7e`) and never echoed. Hub/driver admission
  validates `SessionOptions.mcp_servers` as a list of at most 16 unique
  `[a-z0-9][a-z0-9-_]*` server names up to 64 bytes, and the public
  `validate_mcp_server(server)` enforces the per-server rules: stdio program bare
  name or trust-verified absolute path up to 256 bytes (no `.`/`..` or trailing
  slash; an absolute path failing trust is `UNTRUSTED_FILE`), at most 64 args of
  at most 4096 bytes without NUL, and at most 32 `[A-Z_][A-Z0-9_]*` env key names
  up to 128 bytes with no duplicates and no reserved base/loader/fixture names;
  credential-shaped names such as `TOKEN` or `API_KEY` are accepted by name and
  never logged; `http`/`https` URLs of 1 to 2048 bytes with a host and no
  whitespace, control characters, userinfo or fragment. Every failure is
  `INVALID_INPUT` before any spawn and names the server, never the value. Hub
  admission and direct driver opens share one validator before any spawn:
  resume/MCP/`instructions`/`max_turns`/`AllowAll`/`Interactive` on non-agentic
  profiles return `INVALID_INPUT`, resume/MCP return
  `UNSUPPORTED` unless the driver's `support().resume` / `support().mcp_injection`
  is `Supported`; `PermissionMode::AllowAll` and `PermissionMode::Interactive` on
  an agentic session require `permission_policy`, and `PermissionMode::Default` is
  accepted for every profile; `Interactive` routes each request to
  `ApprovalHandler` and is fail-closed on a missing handler, error, timeout or
  `Cancel`; ACP fails closed by rejecting or cancelling; Codex sets
  `AskForApproval::Never` under `DenyAll` (pinning a read-only sandbox when no
  explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` under
  `Default`/`AllowAll`/`Interactive` with `ApprovalsReviewer::User`, accepting only
  `AllowAll`, asking the handler under `Interactive`, and declining or denying
  under `Default`; Claude routes tool permission requests, denies them under
  `DenyAll`/`Default`, and asks the approval handler under `Interactive`; drivers
  without permission routing preserve host/SDK default behavior; requested servers
  live only in `SessionOptions.mcp_servers`; there is no second session contract.
  Refusal messages and source chains never retain raw peer or SDK error values
  that could echo tokens or MCP config. MCP specs and NSHM views carry key names
  only: values are read from the hub process environment at spawn for those keys,
  missing keys are skipped, and values never enter NSHM, errors or logs. Final
  five-capability support levels are: `acp` resume/MCP/permission_policy
  `Supported` (probe narrows only resume from `loadSession` or
  `sessionCapabilities.resume` to `Supported`/`ProtocolUnsupported` and keeps
  `mcp_injection` `Supported` from the stdio baseline; `mcpCapabilities` gates only
  HTTP/SSE transport at session mapping; `configOptions` supports model selection);
  `claude` permission_policy/resume/MCP/structured_shot `Supported` through the
  `claude-codes` SDK (`StreamEvent` partial streaming + structured auth refusal);
  `codex` resume and stdio MCP config `Supported` (http/sse refused
  `UNSUPPORTED`); `dsh` resume `Supported` (`permission_policy` `NotImplemented`,
  no SDK approval API; `mcp_injection` `ProtocolUnsupported`, no SDK JSON-RPC MCP
  field; ordered `acp` fallback binding `--profile acp`); `omp-rpc` resume/MCP
  `NotImplemented` by its sealed PureReasoning driver profile; `omp-structured-shot`
  resume/MCP `ProtocolUnsupported`; `pi-rpc` resume `Supported`, model/provider
  selection `Supported`, permission_policy/MCP `ProtocolUnsupported`.
- **Seal and prelude refusal.** PureReasoning requires an empty system prompt,
  empty tool surface, empty history, one readable pinned model, and a sealed
  destination matching the consumer's consent; `PureReasoning::new` accepts plain
  prompts when the 8-step prelude seal has no hard JSON dependency, while `@`
  escaping and the seal are unchanged. Any mismatch refuses before the prompt is
  written with a stable refusal code and zero prompt writes. `omp-rpc` has a
  prompt-free auth probe that reaches an auth verdict.
- **StructuredShot isolation and wire contract.** The omp headless driver owns one
  process and one private `TurnGuard` directory per turn (`0600` `schema.json`,
  `0600` `overlay.yml`, temp `cwd`), launches over the ambient host `HOME`, emits
  only the final valid yield from outer `details.status: "success"` with terminal
  `details.data`, returns data verbatim without reclassifying inner `status`,
  maps exit status deterministically, drains/sanitizes stderr, and proves reclaim
  on success, refusal, cancellation, timeout and close. Optional `instructions`
  are passed as the sealed `--system-prompt` argument by `omp-structured-shot` and
  `claude`, and as an ephemeral per-turn thread's `developer_instructions` by
  `codex`; Codex maps JSON-RPC `-32602` structured-schema rejections to
  `INVALID_INPUT`, and portable `outputSchema` values stay in the strict-object
  JSON Schema subset (`type: "object"`, `additionalProperties: false`, all
  properties in `required`, nullable `["<type>", "null"]`, no `oneOf` + `const`).
  `omp-structured-shot` carries no Experimental tier label; deterministic fixtures
  and single-host `omp 19.8.14` live evidence cover this contract without a
  cross-host or cross-version guarantee.
- **Cross-mode model selection.** `SessionOptions.model` and NSHM
  `ContractView.model` are admitted on both `Agentic` and `StructuredShot`
  sessions, rejected with `INVALID_INPUT` on `PureReasoning`, and gated by
  `Driver::supports_model_selection()` before any spawn (`UNSUPPORTED` when
  `false`). `provider: Some(_)` additionally requires
  `Driver::supports_model_provider()` and a provider id accepted by the kernel
  `safe_catalog_name` validator (else `INVALID_INPUT`; message
  `model provider must be an exact catalog provider id`); incapable drivers refuse
  with `UNSUPPORTED` (`driver does not accept a model provider override`) instead
  of ignoring it, and no synthetic provider alias is stripped or rewritten.
  Kernel admission for `provider` requires `Driver::supports_model_provider()` and
  a `safe_catalog_name`-valid provider id; the kernel does not require that id to
  appear in the host catalog, and the driver adjudicates the requested
  model/provider pair. A `host_managed` provider (`ProviderKind::HostManaged`,
  fixed `id = "host_managed"`) belongs to the host account: callers must never pass
  the `"host_managed"` sentinel as a provider override, and omit `provider` when
  the catalog is `host_managed`-only or marks that provider `host_managed`. Hosts
  and clients should pass a real provider id when they have one: a read-only
  `catalog` (`customizable: false`, e.g. `codex`) or `default_only` catalog (e.g.
  `dsh`) containing `real` providers can supply `provider`, independent of
  `customizable` and `catalog_available`. With no catalog (including
  `session_advertised`/`unavailable` `catalogTier` or a catalog refusal), callers
  may still pass a known typed provider id for kernel/driver adjudication — the
  reference Workbench forwards typed provider ids, including unknown ids, rather
  than restricting them to catalog entries — or omit `provider` (pass `model_id`
  only) / omit `model` for the runtime default. Model and provider override
  admission is decoupled from `ModelCatalog.customizable`, while workbench
  `api`/`baseUrl` overrides stay gated
  by `customizable && customize()`.
  `ModelSelection.reasoning_effort`/`service_tier` overrides require
  `Driver::supports_reasoning_effort()` (`acp`, `claude`, `codex`, `dsh`,
  `omp-structured-shot`, `pi-rpc`) or `Driver::supports_service_tier()` (`codex` only), and
  `ProfileBindingAdaptation`/`ProfileBindingView` carry
  `supports_model_selection`/`supportsModelSelection`,
  `supports_model_provider`/`supportsModelProvider`,
  `supports_reasoning_effort`/`supportsReasoningEffort` and
  `supports_service_tier`/`supportsServiceTier`; consumers read those flags rather
  than guessing from driver names. `Session::set_model` validates the selection
  (`INVALID_INPUT` when `model_id` fails `safe_catalog_model_id`, which accepts
  `/`-containing advertised model IDs as exact identifiers, or when optional
  `provider`/`reasoning_effort`/`service_tier` fails `safe_catalog_name`) and
  switches only `acp`, `codex`, and `pi-rpc`; other drivers return `UNSUPPORTED`.
- **Zero kernel credential handling and caller-environment inheritance.** No
  production spawn calls `env_clear()` or filters names through an allowlist; a
  variable set only in the parent environment reaches every production driver
  child unchanged, and the test/loopback fixtures keep explicit isolation. No provider key env-name mapping, alias, fallback or
  secret logging exists. Authentication is proven only by host-owned probe,
  handshake or turn outcomes; a classified authentication failure returns
  `HOST_AUTH_UNAVAILABLE` with a constant message naming host login or the caller
  environment and zero child output, secret, environment or path values. Callers own
  process-environment hygiene and the
  READMEs state that Native Shell `nsh.json` JavaScript `process.env` allowlists
  do not filter native child inheritance.
- **No hardcoded runtime model ids.** `dsh` derives its default model from
  `dsh --profile sdk --dump-config` at runtime rather than a hardcoded model
  literal; resolution failures return sanitized `PROBE_FAILED`.
- **SemVer caret dependency policy.** External SDK dependencies in publishable
  and fixture Cargo manifests use SemVer caret ranges (no exact `=` pins),
  verified by CI tooling.
- **Supervision and reclaim.** Closing stdin is not reclaim proof. Cancel and
  close always run the reclaim ladder, and failed or unverified proof is retained
  rather than discarded. Every catalog CLI exit path evaluates its `ReclaimProof`;
  a failed proof takes precedence while retaining the primary refusal as its
  cause. `Drop` on `ProcessTree`/`TreeGuard` kills an unreclaimed tree as a safety
  net and never replaces or reports a proof; on Unix `TreeGuard` checks leader
  reap state with `waitid` (`WNOWAIT`), suppressing the group signal only on
  confirmed `ECHILD` and preserving the safety net on other observation errors;
  Windows supervision uses a Win32 Job Object with kill-on-close, and reclaim
  terminates the job (`TerminateJobObject`) and polls its PID list for real
  observations. On Unix, reclaim is process-group scoped: a descendant that calls
  `setsid()` leaves the supervised process group and is not observed or signalled
  by the group-scoped ladder.
- **Discovery safety.** Manifest parsing rejects duplicate ids, commands and
  aliases, empty or duplicate bindings, empty or duplicate profiles, and unknown
  catalog bindings. Executable trust checks canonicalize paths, reject unsafe
  ownership or world-writable `0o002` permissions (a group-writable `0o020` Linux
  user-private-group file is accepted), trim `\r` in CRLF shebang lines, and walk
  bounded four-file shebang chains consistently for discovery and custom
  registration; a trust-verified absolute program path is accepted. On Windows,
  trust validates the file's NTFS owner and DACL (owner must be the current user,
  `SYSTEM`, `Administrators` or `TrustedInstaller`; write-capable ACEs may name
  only those trusted SIDs) and verifies one canonical file without following
  shebangs; discovery resolves bare commands through case-insensitive `PATHEXT`
  extensions (`.exe` first) and invokes `.cmd`/`.bat` programs through a validated
  batch path that rejects `cmd.exe` metacharacters and quoting hazards with
  `INVALID_INPUT` without echoing argv. Discovery
  scans `PATH` in pure Rust by default and spawns no login shell unless the caller
  explicitly opts in.
- **NSHM frame and callback separation.** Frames are delivered FIFO in emission
  order with monotonically increasing per-turn `seq`; success or error resolves
  only after pending frames drain. There is no acknowledgement API (`ack`/`acked`
  removed). `onFrame` and `onApproval` are optional engine-thread callbacks on
  `session.turn`/`hub.runOnce`; callback and answer values remain engine-thread-only
  and non-`Send`, approval requests are pumped concurrently with frames through
  `Callback::call_async`, and async hub operations offload only `Send` values
  through `nsh_core::element::background`. Payload content passes through
  faithfully while opaque metadata is validated and sanitized; one explicit
  per-turn frame memory guard (`MAX_BYTES_PER_TURN = 64 MiB`) returns
  `PROTOCOL_ERROR` instead of silently truncating frames.
- **Driver identity and launch composition.** The core `AgentsHub` facade matches
  a manifest transport to a registered driver (`same_transport`) by variant plus
  `sdk` for `NativeSdk` or `protocol` for `Rpc` and `Headless`; launch `args` are
  configuration and never identity. First registered match wins, a miss returns
  `Refusal::Unsupported`, and transport identity does not come from launch
  arguments. Direct-launch drivers compose `sealed_args ++ binding_extra_args`
  through one shared helper; `codex` passes extras via the SDK's `extra_args`
  passthrough, and native SDK drivers without passthrough (`claude`, `dsh`) refuse
  non-empty extras with `UNSUPPORTED`. Sealed flags are driver-owned and binding
  extras are opaque data, never parsed as URL or mode policy; `INVALID_INPUT`
  rejects any binding arg naming a sealed option in `--flag value` or
  `--flag=value` form. ACP has no sealed flags and passes all binding args as
  data. Sealed args keep their order and never come from a flattened manifest
  field.
- **Catalog honesty.** A model catalog is read only through the verified host
  catalog binding (`catalog_binding()`) and `CatalogSource`, with zero prompts and
  no configured-file writes; production codex/omp reads use the ambient user `HOME`
  with a temporary working directory, omp-rpc catalog spawns pass only the offline
  `--config` overlay, and tests isolate `HOME` per child.
  `CatalogSource` variants are `CodexModelList` (`codex_model_list`),
  `OmpRpcAvailableModels` (`omp_rpc_available_models`), `KimiProviderList`
  (`kimi_provider_list`), `OpencodeModels` (`opencode_models`),
  `PiRpcAvailableModels` (`pi_rpc_available_models`), `DshDumpConfig`
  (`dsh_dump_config`) and `CliRecipe` (`cli_recipe`).
  `CatalogSource::is_cli()` is true for `kimi_provider_list`, `opencode_models` and
  `cli_recipe`: hub `list_models` executes these hub-side without a driver.
  `Manifest::validate` (invoked by `Manifest::parse`) rejects non-empty `recipes`
  on `kimi_provider_list`/`opencode_models` (`<source> does not accept declarative
  recipes`) and an empty `cli_recipe` (`cli_recipe requires at least one recipe`),
  so `kimi_provider_list`/`opencode_models` run their built-in `kimi`/`opencode`
  commands, and `cli_recipe` runs its non-empty declared `recipes` in order until
  one yields non-empty providers, reporting `source = cli_recipe`. For non-CLI
  driver sources, `list_models` calls
  `driver.list_models` on the catalog binding's transport driver when
  `driver.supports_catalog(source)` is true (returning non-`Unsupported` refusals
  as-is and falling through on `Unsupported`); otherwise it falls back to declared
  non-empty `recipes` (`source = cli_recipe`). Only an unbound catalog (no catalog
  binding on the verified entry) takes the unbound path: it computes the unbound
  tier/reason from registered binding drivers (`session_advertised`/`no_recipe`,
  `unavailable`/`protocol_has_no_listing` or `unavailable`/`no_recipe`). All
  tier-based catalog refusals (unbound, missing driver, unsupported source or empty
  `cli_recipe`) are `Refused { code: Unsupported, message: format!("model catalog is
  {} ({})", tier.as_str(), reason.as_str()), source: None }` — i.e.
  `model catalog is <tier> (<reason>)` — and never echo paths or driver stderr.
  An unissued runtime handle still returns `UNKNOWN_RUNTIME`.
  `catalogAvailable: false` is not a `list_models` refusal rule: `default_only`
  bindings such as `dsh_dump_config` still resolve via `AgentsHub::list_models`, so
  consumers load `list_models` when `catalogAvailable` is `true` or `catalogTier`
  is `"default_only"` (skipping only the other `catalogAvailable: false` tiers) and
  render `defaultProvider`/`defaultModel` without an `UNSUPPORTED` banner.
  `CatalogSource::tier()` is `DefaultOnly` for `dsh_dump_config` and `Catalog` for
  all other sources. `pi` binds `pi_rpc_available_models` on `agentic` (with
  `--list-models` / `pi_list_models` `recipes` fallback), and `PiRpcDriver` accepts
  `PiRpcAvailableModels` (`pi_rpc_available_models`) via `supports_catalog`; its
  `list_models` returns `ModelCatalog::customizable` from the runtime catalog
  query (with hub `recipes` fallback on `Unsupported`), separate from the
  open-session `available_models()` query. `dsh` binds `dsh_dump_config` on
  `agentic`, and `DshDriver` accepts `DshDumpConfig` (`dsh_dump_config`) via
  `supports_catalog`; its `list_models` returns `ModelCatalog::customizable` with
  the default destination from the dumped config. Because `dsh_dump_config` has
  tier `DefaultOnly`, adaptation reports `catalogTier: "default_only"`,
  `catalogReason: null`, `catalogAvailable: false`, and
  `catalogSource: Some("dsh_dump_config")`. `omp --mode acp` has no ACP model
  listing and `omp` headless catalogs use
  the `omp-rpc` `omp_rpc_available_models` recipe (which returns
  `ModelCatalog::customizable`); `codex_model_list` and the built-in CLI paths of
  `kimi_provider_list` and `opencode_models` return `ModelCatalog::readonly` with
  `readonly_reason::RUNTIME_MANAGED_DESTINATION` (`runtime_managed_destination`).
  Declared non-empty `cli_recipe` `recipes` (and permitted driver-source fallback
  `recipes`, such as `pi`) report `source = cli_recipe` with recipe customizability
  (`host_managed` -> readonly `host_managed_destination`; `real` -> customizable).
  `ProviderKind` is `Real` (`"real"`) or `HostManaged` (`"host_managed"`):
  `ProviderInfo::host_managed` fixes `id = "host_managed"`
  (`ProviderInfo::HOST_MANAGED_ID`), `is_default = false` and `can_edit = false`,
  never substituting `harness_id` as a provider id. A `cli_recipe` entry with
  `provider_kind` = `host_managed` returns `ModelCatalog::readonly` with
  `readonly_reason::HOST_MANAGED_DESTINATION` (`host_managed_destination`), while
  `real` recipes return `ModelCatalog::customizable`. `ModelCatalog` carries
  `harness_id` (set by hub `list_models` to the manifest entry id), `default_provider`,
  `default_model` and `dropped_count`. `ModelCatalog::sanitized()` is the single sanitize authority: drivers sanitize
  their own catalogs through it, so a direct `Driver::list_models` call returns a
  truthful `dropped_count`, and `AgentsHub::list_models` sets `harness_id` and
  sanitizes again idempotently. It filters unsafe provider, model, API and URL
  strings before NSHM (keeping a valid gateway path and query in a safe base URL);
  `safe_catalog_*` helpers are crate-private. Sanitization
  drops unsafe or kind-mismatched providers (`Real` cannot use id `host_managed`;
  `HostManaged` must use id `host_managed`) and providers with empty model lists,
  clears unsafe optional display strings to `None`, forces `HostManaged`
  `is_default`/`can_edit` to `false` (`can_edit = customizable && kind == Real` on
  construction), keeps `default_provider` only for a surviving `Real` provider
  (falling back to a surviving `Real` `is_default` provider, else `None`) and
  `default_model` only for a surviving model (falling back to a surviving
  `is_default` model, else `None`), and reports only the `dropped_count` count (no
  dropped names or values). `Session::advertised_models` (default `Ok(Vec::new())`), `Session::current_model`
  (default `Ok(None)`) and `Session::set_model` (default `Err(UNSUPPORTED)`) read
  and switch open-session models independently of headless `list_models`; NSHM
  projects them as `session.advertisedModels()`, `session.currentModel()` and
  `session.setModel()`. `Refused.prompt_dispatched` (NSHM `promptDispatched`) is
  `true` only after prompt bytes are written or sent, and `Cleanup::NotNeeded`
  (NSHM `"not_needed"`) covers lazy drivers that never spawned a process. Codex
  `codex_model_list` reads `modelProvider/list` plus paginated `model/list`, with a
  `-32601` fallback to `config/read`; provider IDs come from the host and no synthetic
  `codex` provider is emitted.
- **Adaptation status honesty.** `AdaptationView` rows are one per manifest entry
  in manifest order, each with `profileBindings` rows in `(binding, profile)`
  manifest order, `supportedProfiles`, `catalogAvailable`, `catalogSource`,
  `catalogTier` and `catalogReason`;
  fixed status/reason literals are `ready`, `unadapted`, `probe_failed` and
  `none`, `not_installed`, `untrusted_file`, `discovery_probe_failed`,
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
  implies all capabilities or profiles are supported. `catalog_tier` (`CatalogTier`),
  `catalog_reason` (`Option<CatalogReason>`), `catalog_source` and `catalog_available`
  are computed in `classify` as follows: unverified discovery gives
  `(Unavailable, Some(RuntimeUnverified), None)`; verified discovery with a catalog
  binding whose `source.is_cli()` (`kimi_provider_list`, `opencode_models`,
  `cli_recipe`) is driver-independent and gives `(Catalog, None, Some(source))`
  regardless of driver registration or `supports_catalog`; a driver-source catalog
  binding with a registered driver accepting the source via `supports_catalog` OR
  non-empty `catalog.recipes` gives `(source.tier(), None, Some(source))` — so
  `dsh_dump_config` reports `DefaultOnly` (`default_only`) — while otherwise giving
  `(Unavailable, Some(SourceUnsupported), None)` if the driver is registered or
  `(Unavailable, Some(DriverNotRegistered), None)` if it is not. Verified entries
  without a catalog binding give `(SessionAdvertised, Some(NoRecipe), None)` when a
  registered binding driver has `advertises_session_models()`, else
  `(Unavailable, Some(ProtocolHasNoListing), None)` when one has
  `protocol_has_no_listing()`, else `(Unavailable, Some(NoRecipe), None)`.
  `catalog_available` (`AdaptationView.catalogAvailable`) is derived strictly as
  `catalog_tier == CatalogTier::Catalog`, and `catalog_source` is `None` for
  `unavailable` and `session_advertised` tiers. Consumers should prefer
  `catalog_tier` (`catalog` or `default_only`) or `catalog_source != null`
  (`catalogSource != null`) over `catalog_available`/`catalogAvailable` alone,
  because `default_only` catalogs resolve via `list_models` even though
  `catalog_available` is `false`.
  `Unobserved` is declared but unconfirmed, never a failure: hard probe failures
  remain `ProbeFailed` / `discovery_probe_failed`, untrusted files remain
  `ProbeFailed` / `untrusted_file`, and probe refusals remain `Refused`. A
  verified binding's `host_auth` is `Unobserved` until auth evidence and updates
  from probe, open, handshake or turn outcomes.
- **Finite bounds and stable refusals.** Handshakes and protocol steps carry finite
  deadlines while `SessionOptions.timeout` is the sole overall turn bound; protocol
  or transport failures map to stable `Refusal` codes; raw SDK messages and stderr
  stay local and never enter NSHM DTOs. A failed turn is always `Err(Refused)`;
  `StopReason` has only `EndTurn`, `MaxTurns` and `Cancelled`, and NSHM never
  projects `stop: "refused"`.   `HOST_AUTH_UNAVAILABLE` is a stable refusal code
  with a sanitized constant per-host message; `RATE_LIMITED`, `QUOTA_EXCEEDED`,
  `MODEL_NOT_FOUND` and `CONTEXT_OVERFLOW` are classified from a bounded
  sanitized upstream error summary. Refusal code spellings are stable
  programmatic contracts.

## Public surface

- Evolving public enums and opaque driver/session/registry structs are
  `#[non_exhaustive]`; non-exhaustive input/extension structs provide `::new()` and
  complete `with_*()` builders or stay constructible plain-data structs. An
  external crate can construct every core request type and implement a custom
  `Driver` and `Manifest`.
- `supervise` and `catalog` implementation modules are crate-private. The root
  exports only reclaim proof facts from supervision; discovery exposes a documented
  facade over its crate-private implementation; catalog validation flows through
  `ModelCatalog::sanitized`.
- `SessionBounds`, `AgenticSession`, `Sdk::OmpRpc`, `StopReason::Refused`, custom
  ACP `env_keys`, `VerifiedRuntime.env_keys`, `RpcWriteObservation`,
  `RpcWriteView`, `dsh_monotonic_ns`, `with_catalog_home`, `DshTimeouts.admission`,
  `CatalogSource::{Fixture, DshDriverProfile}`, `readonly_reason::FIXTURE_MANAGED_DESTINATION`,
  `AgentsHub.ack`/`acked`, `manifest::Entry.probe`, `manifest::Probe`,
  `manifest::ProbeShell`, `AcpDriver::supports_catalog`/`AcpDriver::list_models`,
  and the NSHM fixture/latency surface do not exist. No public `open_raw` remains on
  `Driver`; custom drivers use `open_bounded`. `crates/agents-hub/Cargo.toml` uses an
  explicit package `include` allowlist, so `examples/readonly_catalog.rs` is excluded
  from the published package while `examples/discover_and_run.rs` is included.
- Every catalog CLI exit path evaluates its `ReclaimProof`; a failed proof takes
  precedence while retaining the primary refusal as its cause.
- Shared convenience APIs include `ProbeEnv::current()`, `discover_default()`,
  `discover_with_options()` / `DiscoveryOptions`, `PathEnrichment` (append heuristic
  dirs, prepend explicit `extra_dirs`), `probe_for_binding`,
  `Destination::from_model_info`, `FrameSink` implementations for closures, `()`,
  `Vec`, `Mutex<Vec<_>>` and `Arc<Mutex<Vec<_>>>`, optional `onFrame`, `binding`,
  and `profile` on NSHM turn/open requests, `TurnOutcomeView.usage`,
  `AgentsHub::inspect_profile`, `AgentsHub::inspect_profile_binding`,
  `AgentsHub::run_once` / NSHM `runOnce`, `AgentsHub::host_auth_status_for`,
  `AgentsHub::host_auth_status_for_binding`, `Session::set_model`, `Session::id`,
  `Session::capabilities`, `Refused.prompt_dispatched`, `Cleanup::NotNeeded`,
  NSHM `discover(options?)`, `probeForBinding`, `inspectProfileBinding`,
  `Session.setModel` / `id()` / `capabilities()`, `promptDispatched`, `FrameView`
  `"plan"`, `McpServerView` tagged union, `PropEnum` unions, `HANDLE_CLOSED`, and
  `PermissionMode::Default` enforced by every driver. The v0.5.0 surface adds
  `PermissionMode::Interactive` with `ApprovalHandler`/`onApproval`,
  `ApprovalRequestView`/`ApprovalOptionView`/`ApprovalDecisionView`/
  `ApprovalKindView`, `ContentBlock`/`TurnRequestView.attachments`,
  `Session::resume_token`/`Session.resumeToken()`, `Session::steer`/`Session.steer()`,
  `SandboxPolicy`/`SandboxPolicyView`, `ContractView.instructions`/`maxTurns`/`env`,
  rich `Usage`/`UsageView` fields, structured `FrameView` `tool_call_update`,
  `RATE_LIMITED`/`QUOTA_EXCEEDED`/`MODEL_NOT_FOUND`/`CONTEXT_OVERFLOW`, and
  `DiscoveryView.probeFailedReasons`/`untrustedReasons`.
- **Static brand API.** With the default `brand-assets` feature, `agents_hub::brand`
  exports `HarnessPresentation`, `HarnessIcon`, `IconPath`, `AccentColor`,
  `HarnessIconKind`, `IconFillRule`, `catalog`, `get`, `icon`, and
  `icon_or_fallback`; building without the feature excludes the module and its
  embedded assets. The NSHM static methods and views stay out of
  `open()`/discovery and add no brand bytes to discovery, doctor, or session
  payloads; their `nsh-api/types/agents-hub.d.ts` and `since.txt` declarations
  are recorded in the follow-up release PR when the workspace version leaves
  the frozen release version. All brand types are `#[non_exhaustive]`.
- **Release changelog and CI hygiene.** `cliff.toml` and
  `tooling/release/render-changelog.mjs` emit PR-linked (`/pull/`) changelogs with
  normalized spacing, filtered internal/test-exception noise, and preserved SDK
  dependency bumps. `.github/workflows/ci.yml` keeps Native Shell
  build caches warm across runs and runs `apps/workbench` `nsh test` in debug mode
  (`CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0`) to keep CI jobs
  fast.

## Where it lives

- `crates/agents-hub/src/lib.rs`, `src/hub.rs`, `src/adaptation.rs`,
  `src/acp_agent.rs`, `src/contracts.rs`, `src/capability.rs`, `src/refusal.rs`,
  `src/handles.rs`, `src/manifest.rs`, `src/discovery/`, and `src/supervise/`
- `crates/agents-hub/src/acp/` and `src/native/{shared,pure,agentic,providers}/`
- `crates/agents-hub/src/native/shared/omp_structured_shot.rs` and
  `crates/agents-hub/harnesses.json`
- `crates/agents-hub/src/brand/`, `crates/agents-hub/assets/harnesses/` (25 SVG
  assets and `provenance.json`), and
  `crates/agents-hub/src/bin/agents-hub/harnesses.rs`
- `crates/agents-hub-fixtures/src/bin/` and `tests/`
- `crates/agents-hub-nshm/src/lib.rs`, `src/views.rs`, `src/session.rs`,
  `src/events.rs`, and `tests/`; development-only Mock, latency and fixture drivers
  live in the non-published `crates/agents-hub-dev/` crate.
- `crates/agents-hub-conformance/src/` and `tests/conformance.rs`
- `crates/agents-hub-loopback/src/` and `tests/`
- **Decision records.**
  - `.agents/adr/implemented/architecture/2026-12-18-custom-acp-agent-registration.md`
  - `.agents/adr/implemented/architecture/2026-12-20-structured-shot-kernel.md`
  - `.agents/adr/implemented/architecture/2026-12-21-host-auth-model-selection-and-caret-ranges.md`
  - `.agents/adr/implemented/architecture/2026-12-21-release-010-root-cause-kernel.md`
  - `.agents/adr/implemented/architecture/2026-12-24-layered-model-discovery-and-host-managed-providers.md`
  - `.agents/adr/implemented/architecture/2026-12-27-v050-orchestration-kernel.md`

## Change obligations

- Any change to `SessionProfile`, `StructuredShotTask`, `StructuredShotSupport`,
  `TurnRequest`, `ContentBlock`, `ApprovalHandler`/`ApprovalRequest`/`ApprovalDecision`,
  `PermissionMode`, `SandboxPolicy`, `ProbeReport`, `ProfileBindingAdaptation`,
  `HostAuthStatus`, `ModelSelection`, `Session::set_model`, `Session::resume_token`,
  `Session::steer`, `Refused.prompt_dispatched`, `Cleanup::NotNeeded`,
  `DiscoveryOptions` or NSHM DTOs/generated hub methods
  updates this page, declarations, parity/boundary tests, public docs and
  docs-drift guards in the same change.
- Changing `agents_hub::brand` types or functions, bundled assets or provenance,
  the static NSHM brand methods/views, or the `harnesses` CLI updates this page,
  parity/boundary/brand tests, public docs, crate READMEs, and docs-drift guards
  in the same change; `nsh-api` declarations follow the release version bump,
  and brand payloads stay out of discovery, doctor, and session responses.
- Adding or changing a driver updates feature wiring, capability and support
  declarations, `supported_profiles()`, manifest bindings, fixture evidence,
  conformance handling, public docs and this page. A `Supported` level requires
  named evidence and an explicit disclosure when live authenticated behavior is
  unverified.
- Changing `Transport::Headless`, omp argv, `TurnGuard` schema/overlay isolation,
  NDJSON bounds, outer-status yield selection, exit mapping or reclaim behavior
  updates the driver, fixture and regression tests, conformance handling, public
  docs, the ADRs and this page together.
- Changing catalog recipes (`CatalogSource`, `CliRecipe` or `CatalogBinding.recipes`),
  `CatalogTier`/`CatalogReason`, `ProviderKind`, `ModelCatalog`/`ProviderInfo`/
  `ModelInfo` fields or sanitization, `Driver::supports_catalog`/`list_models` or
  `Session::advertised_models`/`current_model`/`set_model` (and their NSHM projections) updates
  the host catalog table, catalog refusal message contract, public docs, crate
  READMEs, Workbench spec if the UI consumes the change, docs-drift guard and this
  page. Dependency and toolchain pins remain in
  declaring manifests; this page names the manifest source rather than copying
  exact versions.
