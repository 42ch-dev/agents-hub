# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-22

Release notes prepared 2026-12-22 for the `0.1.0` release. Notes are organized by
published crate (`agents-hub`, `agents-hub-nshm`); Workbench, example and
development-only changes are kept separate from library consumer changes. The dated
verification log and known issues follow the crate notes.

Permanent priority: minimize third-party library adopter friction; never burden
integrators for internal ceremony or speculative defensive rules. This is why
production driver children inherit the caller environment unchanged, discovery scans
the caller `PATH` in pure Rust (login-shell probing is explicit opt-in), and
`agents-hub` defaults to `all-drivers`.

### Breaking since 0.1.0-alpha.0

- **Manifest schema v2 and required `transport`.** Manifest schema is version 2
  (`Manifest.version == 2`, serialized as `"version": 2`); version 1 is rejected. Each
  host `Entry` declares `bindings: Vec<ProfileBinding>`, and every
  `ProfileBinding { id, profiles, transport }` carries a required `transport` (`acp`,
  `native_sdk { sdk }`, `rpc { protocol }`, or `headless { protocol }`, each with
  optional `args`). Binding ids are unique per host; profile lists are non-empty with
  no duplicate profile within or across a host's bindings; an optional
  `catalog { binding, source }` must name a host binding. The former per-entry
  `transport` field is gone. Profile admission resolves the verified binding owning the
  requested profile, then the driver matching that binding's transport by identity
  (`same_transport`, ignoring launch `args`), not by driver identity.
- **`hub.ack` removal.** `AgentsHub.ack(seq)` and the write-only `acked` state are
  removed from the Native Shell boundary; frames require no acknowledgement and
  consumers must remove `ack()` calls. Frames are delivered in order with a monotonic
  per-turn `seq` under bounded per-turn frame and byte budgets.
- **`PermissionMode::Default`.** The closed `PermissionMode` enum adds `Default`
  (Native Shell `"default"`), accepted by every driver and never promising to widen
  permissions. ACP fails closed by selecting a reject option, or cancelling when no
  reject option is offered; native drivers preserve host/SDK default behavior.
  `DenyAll` remains the default. `AllowAll` on an `agentic` session requires the
  driver's `permission_policy` capability (`acp`, `codex`) and otherwise refuses
  `UNSUPPORTED` before spawn. On non-agentic profiles `AllowAll`, `resume` and MCP
  servers return `INVALID_INPUT`; `DenyAll` and `Default` are accepted.
- **`HostAuthStatus` and unified `inspectProfile`.** Host authentication has a
  dedicated `HostAuthStatus::{Unobserved, Ready, Unavailable}` (Native Shell
  `"unobserved" | "ready" | "unavailable"`) on `ProfileBindingView.hostAuth` and
  `ProbeView.hostAuth`; `CapabilitySupport::ProtocolUnsupported` never means a host
  is not logged in. Rust `ProbeReport.host_auth` and
  `ProfileBindingAdaptation.host_auth` use the same `HostAuthStatus`, and public
  `AgentsHub::host_auth_status_for(runtime, profile)` returns the recorded state.
  Native Shell consolidates fragmented capability, support, model-selection and
  host-auth queries into `hub.inspectProfile(runtime, profile) -> ProfileBindingView`;
  the removed methods are `hub.supportedProfiles`, `capabilitiesFor`,
  `capabilitySupportFor`, `pureReasoningSupportFor` and
  `structuredShotSupportFor`. Only a selected profile with no binding row throws
  `UNSUPPORTED`; a missing or non-admitting driver returns an unadapted
  `ProfileBindingView` with `driver: null` and all-unobserved support.
- **Pure-Rust `PATH` discovery with login-shell opt-in.** Default discovery no longer
  spawns isolated login shells. `Discovery::run`, `hub.discover(&env)` and
  `hub.discover_default()` scan the merged caller `PATH` (or explicit
  `ProbeEnv.env["PATH"]`) in pure Rust and apply cross-platform `PathEnrichment`
  (including Linux `/usr/local/bin` and `/usr/local/sbin`). The only login-shell path is
  the explicit opt-in `Discovery::run_with_login_shell(&manifest, &env, hub.registry())`,
  which probes `zsh`, `bash` and `fish` with `/bin/sh` fallback in an isolated
  temporary `HOME`, quotes paths, and uses the correct fish `set -gx PATH` syntax.
  `ProbeEnv::current()` and `hub.discover_default()` replace hand-built UID/environment
  boilerplate.
- **New default and `all-drivers` features.** `agents-hub` default features change from
  `[]` to `["all-drivers"]`; use `default-features = false` for the slim kernel-only
  build. `omp-structured-shot` is a new driver feature (also included in `all-drivers`).
  `agents-hub-nshm` adds the matching `all-drivers` and forwarded
  `omp-structured-shot` features while keeping `default = []`; its test-only `fixture`
  feature and `nshm-latency-fixture` binary are removed. A missing-driver `UNSUPPORTED`
  refusal names the Cargo feature that supplies the driver. `omp-structured-shot` is
  labeled **Experimental** everywhere tiers are discussed; its code-level
  `output_schema` support level remains `Supported`.
- **`StructuredShot`, single deadline and single failure channel.** `StructuredShot`
  replaces the `OneShot` naming: `SessionProfile::StructuredShot`,
  `TurnRequest::StructuredShot(StructuredShotTask)` and
  `StructuredShotTask { prompt, output_schema }` built with
  `StructuredShotTask::new(prompt, output_schema)`, `with_prompt` and
  `with_output_schema`. `StructuredShotTask.deadline` and Native Shell
  `TurnRequestView.deadlineMs` are removed. `SessionOptions.timeout` (Native Shell
  `timeoutMs`) is the sole overall turn deadline, enforced once by shared admission and
  the session timeout wrapper across hub, Native Shell and direct `Driver::open` calls;
  zero or unrepresentable timeouts return `INVALID_INPUT`, any positive `Duration` is
  accepted with no fixed upper cap, and drivers keep only protocol-step budgets.
  `StopReason::Refused` is removed: failed turns use one channel (`Err(Refused)` in
  Rust, rejected Promise with structured `code` and `message` in Native Shell) and
  `TurnOutcome` / `TurnOutcomeView` carry `stop` plus optional `usage`.
- **ACP `env_keys` removal and registration/`with_launch` signatures.** Custom ACP
  registration no longer accepts `env_keys` and cannot inject environment keys.
  `AcpAgentSpec { id, program, argv, client_info }` is built with
  `AcpAgentSpec::new(id, program)`, `with_argv` and `with_client_info`, and registered
  with `AgentsHub::register_acp_agent(spec, &ProbeEnv)` (Native Shell
  `hub.registerAcpAgent(AcpAgentSpecView)`). `VerifiedRuntime::verify(entry_id, bindings,
  catalog, path)` and `VerifiedRuntime::with_launch(client_info: Option<ClientInfo>)`
  are the final launch-construction signatures. Custom ACP and every other driver
  child inherit the caller process environment; no environment allowlist is applied.
  MCP stdio `McpTransport::Stdio.env_keys` / `McpServerView.envKeys` remains a separate
  caller-named contract: validated variable names only, supplied only to that MCP
  child at spawn, never values.
- **Mutable `FrameSink`.** `FrameSink::push` now takes `&mut self`
  (`fn push(&mut self, frame: TurnFrame) -> Result<(), Refused>`) and `Session::turn`
  takes `sink: &mut dyn FrameSink` (`Session::turn(&self, request, sink: &mut dyn
  FrameSink) -> Result<TurnOutcome, Refused>`). `FrameSink` remains `Send` but no
  longer requires `Sync`, and closures only need
  `FnMut(TurnFrame) -> Result<(), Refused> + Send`. Implementations are provided for
  `()`, `Vec<TurnFrame>`, `FnMut` closures, `Mutex<Vec<TurnFrame>>` and
  `Arc<Mutex<Vec<TurnFrame>>>`, so callers can pass a `Vec<TurnFrame>` or closure
  directly or keep optional mutex wrappers.
- **Zero kernel secret handling and caller-environment inheritance.** This replaces the
  `0.1.0-alpha.0` behavior of `env_clear()` plus a non-secret allowlist. The kernel
  never reads, parses, maps, selects, injects, forwards, accepts through DTOs or Native
  Shell views, or logs provider API keys or credential environment values; there is no
  hardcoded provider-to-environment key mapping, provider-key alias or fallback, and no
  credential-file reading. Production driver children inherit the caller process
  environment unchanged by default, so the spawned harness and its tools see every
  variable the caller holds; callers own environment hygiene. In Native Shell apps this
  native driver-child inheritance is **not** filtered by the `nsh.json` JavaScript
  `process.env` allowlist, which governs JavaScript module environment access only.
  Recognized authentication failures produce sanitized `HOST_AUTH_UNAVAILABLE` with a
  constant actionable host-login or caller-environment hint and zero child output
  copied into `Refused.message`.
- **Removed public contracts and published test seams.** Removed symbols are absent from
  production code: `open_raw`, `SessionBounds`, `AgenticSession`, `Sdk::OmpRpc`,
  `StopReason::Refused`, `STRUCTURED_SHOT_MODEL_DRIVERS`, `rpcWrites`, write-only
  `acked`, the `agents-hub-nshm` `fixture` feature and `nshm-latency-fixture` binary.
  `Driver::open` is the only public validated open entry; custom drivers use
  `open_bounded(driver, options, raw)`. Evolving public enums and growable public-field
  structs are `#[non_exhaustive]`, with `::new()`/`with_*()` builders or plain public
  fields keeping inputs constructible: `Destination`, `ModelSelection`,
  `StructuredShotTask`, `AcpAgentSpec`, `ClientInfo`, `McpServer`, `ProbeEnv`,
  `SessionOptions`, `Entry`, `ProfileBinding`, `CatalogBinding` and `ProbeReport`.

### agents-hub

#### Added

- **`omp-structured-shot` driver (Experimental).** Adds the `omp --mode json` headless
  `StructuredShot` driver with an explicit outer `details.status` yield contract,
  verbatim `details.data` passthrough for terminal success, refusal of malformed,
  aborted, error, missing-status, wrong-type, null-data and missing-data envelopes, and
  per-turn isolated state. `codex` also serves `structured_shot`; both report
  `output_schema` as `supported` at the code level while `omp-structured-shot` remains
  **Experimental** as a tier label.
- **Model selection and read-only catalogs.** `SessionOptions.model:
  Option<ModelSelection>` (`ModelSelection::new(model_id).with_provider(...)`) is
  admitted on `agentic` and `structured_shot` sessions and rejected with `INVALID_INPUT`
  on `pure_reasoning`. It requires `supports_model_selection()` (`claude`, `codex`,
  `dsh`, `omp-structured-shot`); an exact catalog provider override additionally
  requires `supports_model_provider()` (`codex`, `dsh`, `omp-structured-shot`). A
  `Some` provider must be an exact catalog provider id with no synthetic alias.
  Host-level `list_models` resolves the verified catalog binding and recipe
  independently of the active profile, with sanitized values and
  `ModelCatalog { providers, source, customizable, readonly_reason }`.
- **Host-owned authentication evidence.** Rust `ProbeReport.host_auth` and
  `ProfileBindingAdaptation.host_auth`, and the Native Shell projection, use
  `HostAuthStatus::{Unobserved, Ready, Unavailable}`; public
  `AgentsHub::host_auth_status_for(runtime, profile)` returns the recorded state.
  A probe records the `host_auth` status carried by its report: built-in `dsh` and
  `omp-rpc` probes report `Ready`; `acp`, `codex`, `claude`, `pi-rpc` and
  `omp-structured-shot` probes report `Unobserved`. A successful auth-dependent
  `EndTurn` or attestation records `Ready`; successful `open_session` records no auth
  state. `Unobserved` never overwrites recorded `Ready` or `Unavailable`.
  Classification has two tiers: strictly
  structured-code-only `acp`/`codex` map only ACP `-32000 AuthRequired` and Codex
  structured `codexErrorInfo: unauthorized` from a terminal turn error, non-retrying
  error notification or JSON-RPC error `data`; sanitized error-frame / drained-stderr
  `pi-rpc`/`dsh`/`omp-rpc`/`omp-structured-shot` map explicit auth-rejection RPC error
  frames (`pi-rpc`, `dsh`, `omp-rpc`) and bounded drained-stderr auth-failure
  diagnostics (`dsh`, `omp-rpc`, `omp-structured-shot`) to sanitized
  `HOST_AUTH_UNAVAILABLE`. `claude` has no auth-specific classifier yet. Installed
  `omp` ACP can remain `PROTOCOL_ERROR` and installed `codex` can remain `TIMEOUT`;
  these are host limitations, not passes. No driver inspects credential or host
  config files to guess auth, reclassifies `TIMEOUT`, or echoes child stderr, peer
  text, argv, environment values or host paths into `Refused.message`.
- **Pure-Rust discovery and executable trust.** `ProbeEnv::current()`,
  `hub.discover_default()`, `Discovery::run`, opt-in
  `Discovery::run_with_login_shell`, `Discovery::builtin_manifest()` and `Discovered`
  (`Verified(RuntimeHandle)`, `NotInstalled`, `ProbeFailed`, `UntrustedFile`) cover
  discovery without a default shell. Executable verification checks canonical identity,
  owner permissions and bounded shebang chains (four files, 4096-byte lines), trims
  `\r` from CRLF shebangs, rejects world-writable `0o002` files without mistaking a
  Linux user-private-group `0o020` file for world-writable, and accepts explicit
  trust-chain-verified absolute paths for `valid_program`, `AcpAgentSpec` and
  `McpTransport::Stdio`. Opaque runtime tokens are minted by the kernel registry;
  unissued tokens return `UNKNOWN_RUNTIME`.
- **Custom ACP agents and MCP servers.** `AcpAgentSpec`, `ClientInfo`,
  `register_acp_agent(spec, &ProbeEnv)` and Native Shell `registerAcpAgent` register a
  custom ACP agent without editing the built-in manifest; the child inherits the caller
  environment. `McpServer::new(name, transport)` / `with_name` / `with_transport`,
  `McpTransport::{Stdio { command, args, env_keys }, Http { url }, Sse { url }}` and
  `validate_mcp_server` expose stdio, HTTP and SSE MCP servers. Stdio `env_keys` accepts
  caller-chosen names including credential-shaped names while rejecting reserved
  loader, fixture and base host names; values are supplied only to that MCP child at
  spawn and never appear in specs, Native Shell views, refusals, argv or logs.
- **Reclaim safety net and reap-aware Drop.** `ProcessTree` and `TreeGuard` implement
  synchronous `Drop`, sending `killpg(pgid, SIGKILL)` (or the platform equivalent) for
  an unreclaimed tree on early `?` return, cancellation, panic or disposal. On Unix,
  `TreeGuard::drop` probes the leader with
  `waitid(P_PID, pid, NOHANG | NOWAIT | EXITED)`: a live or zombie leader keeps the
  group identity valid and is killed; `ECHILD` after SDK reaping suppresses signaling;
  `EINTR` is retried; other observation errors preserve the kill safety net. Non-Unix
  targets perform the available tree-kill cleanup even after leader reap. Async
  `close().await -> ReclaimProof` remains the primary contract; `Drop` reports nothing
  and never replaces the proof.
- **PureReasoning ergonomics and fail-closed seal.** `Destination::new(...)` and
  `Destination::from_model_info(provider, &ModelInfo)` construct consent destinations;
  `PureReasoning::new(destination, prompt, output_schema)` accepts a plain-text prompt
  (empty or whitespace-only returns `INVALID_INPUT`). `omp-rpc` provides a prompt-free
  auth/catalog probe so `probe_for(PureReasoning)` does not unconditionally fail with
  `CONSENT_MISSING`. The 8-step prelude seal and `@` escaping remain enforced with zero
  prompt writes and zero frames on mismatch.
- **Sealed launch arguments.** Each driver owns its sealed launch options and composes
  `sealed_args ++ binding_extra_args`. Binding extras that redefine a sealed option in
  `--flag value` or `--flag=value` form are rejected with `INVALID_INPUT`; drivers
  without passthrough refuse extras with `UNSUPPORTED`.
- **Independent crate metadata.** `agents-hub` declares measured MSRV `1.89` (1.88
  fails in `uuid` 1.29.3, whose declared minimum is 1.89) while `agents-hub-nshm` keeps
  `1.97` for `nsh-core` 0.10.1. Both published manifests declare docs.rs `all-features`
  and `rustdoc-args = ["--cfg", "docsrs"]`, with `doc(cfg)` enabled at crate roots. The
  `agents-hub` package contains 53 files with no fixture, latency, mock, test-seam or
  development-driver artifacts, and its `NOTICE` is byte-identical to the NSHM `NOTICE`.

#### Changed

- `SessionOptions` has public fields `profile`, `permission_mode`, `cwd`, `timeout`,
  `model`, `resume` and `mcp_servers`, with `SessionOptions::new(cwd)` and
  `with_profile`, `with_permission_mode`, `with_cwd`, `with_timeout`, `with_model`,
  `with_resume` and `with_mcp_servers`. Passing an empty `cwd` to
  `hub.open_session` uses `hub.cwd()`; missing or non-directory paths return
  `INVALID_INPUT`.
- Driver capability declarations use per-capability `CapabilitySupport` levels
  (`supported`, `not_implemented`, `protocol_unsupported`, `unobserved`) and separate
  `PureReasoningSupport { zero_tool_seal, destination_attestation }` and
  `StructuredShotSupport { output_schema }`. `Driver::supported_profiles()` admits
  profiles from the driver's declaration in `SessionProfile::ALL` order. Handshake
  observations narrow unconfirmed levels to `unobserved`; ACP narrows only `resume`
  from `loadSession`.
- `CapabilitySupport::ProtocolUnsupported` never means host authentication is
  unavailable. Rust `ProbeReport.host_auth` and `ProfileBindingAdaptation.host_auth`,
  and the Native Shell projection, use `HostAuthStatus::{Unobserved, Ready,
  Unavailable}`; Rust exposes `AgentsHub::host_auth_status_for`.
- Production drivers contain no loopback base-URL inference, isolated-`HOME` rewriting,
  synthetic `models.yml` generation, test-only catalog sources or `debug_assertions`
  behavior. Mock, loopback and fixture behavior live only in the non-published
  `agents-hub-dev` crate (`publish = false`) through public extension points; published
  packages ship no test-only Cargo feature, fixture binary, development driver, mock
  artifact or test seam.
- `safe_catalog_base_url` preserves valid gateway paths and queries rather than
  silently dropping them; `Destination::from_model_info` is available for catalog
  entries. `PureReasoning` prelude checks, `@` escaping, opaque `RuntimeHandle`, zero
  PTY, closed `PermissionMode` and single failure channel remain preserved invariants.
- Sealed driver args, Session timeout admission and `Driver::open` validation are shared
  across built-in drivers and custom drivers via `open_bounded`; `open_raw` is absent.

#### Fixed

- Codex model catalogs discover real host provider IDs through `modelProvider/list`
  plus paginated `model/list`, with a `-32601` fallback to `config/read` using
  `config.model_provider` or `openai`; no synthetic `codex` provider is emitted.
- Honest host-auth classification: strictly structured-code-only `acp`/`codex` map
  only ACP `-32000 AuthRequired` and Codex structured `codexErrorInfo: unauthorized`
  from a terminal turn error, non-retrying error notification or JSON-RPC error `data`.
  Sanitized error-frame / drained-stderr `pi-rpc`/`dsh`/`omp-rpc`/
  `omp-structured-shot` map explicit auth-rejection RPC error frames (`pi-rpc`, `dsh`,
  `omp-rpc`) and bounded drained-stderr auth-failure diagnostics (`dsh`, `omp-rpc`,
  `omp-structured-shot`) to sanitized `HOST_AUTH_UNAVAILABLE`. `claude` has no
  auth-specific classifier yet. Installed `omp` ACP can remain `PROTOCOL_ERROR` and
  installed `codex` can remain `TIMEOUT`; these are host limitations, not passes. No
  driver guesses auth from credential or host config files, reclassifies `TIMEOUT`, or
  echoes child stderr, peer text, argv, environment values or host paths into
  `Refused.message`.
- DSH turn completion is correlated by the `message_id` inbox receipt rather than a
  50 ms quiet-window heuristic; delayed, mismatched and pre-receipt events cannot
  complete a turn. `omp-structured-shot` uses the explicit outer yield status and
  verbatim successful data; malformed or aborted envelopes refuse.
- ACP and other drivers no longer receive provider-key environment mappings or aliases;
  production spawns do not call `env_clear()` or apply an environment allowlist.
  Caller-environment inheritance tests pass across ACP, DSH, `omp-rpc`,
  `omp-structured-shot`, `pi-rpc`, Claude, Codex and catalog children.
- Shared admission rejects zero or unrepresentable timeouts and misplaced options with
  `INVALID_INPUT`, rejects unsupported modes or profiles before spawn, and accepts
  positive timeouts above the former one-hour cap. Direct-open tests cover these cases
  and timeout enforcement.
- Payloads and tool names pass through faithfully in Rust frames: model text,
  structured-shot data, tool names and tool input/output remain intact; Rust
  `TurnFrame` is `#[non_exhaustive]`.
- `TreeGuard::drop` no longer leaves unreclaimed Unix process groups alive; reap-aware
  Unix regressions cover unreclaimed group kill, reaped-leader suppression and
  zombie-leader group kill, alongside early-return, cancel, panic and 100-cycle reclaim
  checks. Non-Unix Drop retains cleanup after leader reap (see coverage limits for the
  unrun Windows live-descendant regression).

- **agents-hub:** Make manifest transport required and drop detection-only discovery

- **agents-hub:** Promote AgentsHub facade and adaptation classification

- **agents-hub:** Harden parity gate and registry-authoritative runtimes

- **agents-hub:** Anchor parity field labels to typed accesses

- **agents-hub:** Replace permission callbacks with closed PermissionMode

- **agents-hub:** Add symmetric session modes and honest resume

- **hub:** Own turn timeout cancellation and validate cwd first

- **hub:** Settle overlapping startup cancel and reject expired waiters

- **agents-hub:** Add custom ACP agent registration

- **agents-hub:** Expose custom ACP registration in NSHM

- **agents-hub:** Close custom ACP registration QC findings

- **discovery:** Canonical NSHM buckets, alias pruning and off-engine parity ([#31](https://github.com/42ch-dev/agents-hub/issues/31))

- **agents-hub:** Add profile-scoped capability contracts

- **profile-capabilities:** Close QC round 1 findings

- Profile-scoped capabilities and first-class SessionProfile exposure (Rust + NSHM) ([#41](https://github.com/42ch-dev/agents-hub/issues/41))

- **agents-hub:** Add multi-profile host bindings v2 kernel

- **agents-hub:** Let manifest override layers inherit bindings

- **agents-hub:** Format ACP probe chain and allow codex spawn args

- Cut over core and NSHM to StructuredShot

- **omp:** Add isolated structured shot driver

- **omp:** Close structured shot review findings

- **omp:** Close structured shot QC findings

- **omp:** Keep stale cancellation permits inside the turn deadline

- **omp:** Emit structured shot frame after reclaim

- **agents-hub:** Add provider env helpers, probe timeout reclaim proof, and longer ACP budgets

- **omp-rpc:** Add host-auth/loopback coexistence, catalog prelude budget, and bounded stderr drain

- **omp-shot:** Preserve host auth, support model selection, and fix transcript/stderr handling

- **dsh,claude:** Enable model selection, dynamic dsh defaults, and scoped key forwarding

- **omp-rpc:** Isolate malformed destination URLs and gate apply_non_secret_env

- **drivers:** Apply QC round 1 hardening fixes across kernel drivers

- **omp-shot,acp:** Narrow yield envelope detection and align session/new timeout test

- **kernel:** Remove provider secret ingress and provider aliases

- **kernel:** Report host authentication honestly

- **kernel:** Tighten host auth evidence

- **kernel:** Enforce sole session timeout and shared admission

- **kernel:** Remove published open bypasses and tighten timeout regressions

- **wire:** Enforce omp yield status and DSH receipts

- **kernel:** Inherit caller environment and classify Pi auth failures

- **kernel:** Finish explicit fixture isolation

- Preserve payloads and simplify discovery

- Preserve payloads and simplify discovery

- Close release-010 convenience and trust-boundary fixes

- Make FrameSink mutable and bound NSHM fixture opens

- Close feature-gated FrameSink migration gaps

- Use concrete recorder types in structured-shot tests

- **kernel:** Remove production loopback inference and fixture hooks

- **kernel:** Harden dev loopback probe and remove dead isolate primitive

- **kernel:** Seal driver launch args and compose binding extras

- **kernel:** Harden sealed launch regression coverage

- **dsh:** Isolate dump-config argv observation

- **kernel:** Tighten public API and remove test seams

- **kernel:** Close Task 9 review findings

- Expose binding model selection capability

- **supervise:** Retain non-Unix drop cleanup

- **api:** Enforce non-exhaustive public evolution

- **api:** Guard public tuple struct evolution

- **auth:** Classify host auth and record turn readiness

- **api:** Allow record constructor arity

- **acp:** Preserve session load capability refusals

- **auth:** Remove redundant recorder branch

- **supervise:** Avoid Unix TreeGuard drop signals

- **supervise:** Probe Unix leader before guard drop

- **codex:** Discover real catalog providers

- **agents-hub:** Separate host auth status from capabilities

- Preserve StructuredShot refusal invariants ([#56](https://github.com/42ch-dev/agents-hub/issues/56))

- Remove structured-shot timeout and ACP exit classification flakes

### agents-hub-nshm

#### Added

- **Unified profile inspection and dedicated host-auth status.**
  `hub.inspectProfile(runtime, profile)` returns one `ProfileBindingView` with
  `binding`, `profile`, `status`, `reason`, optional `driver`, `capabilities`,
  `supportsModelSelection`, `support`, `pureReasoningSupport`,
  `structuredShotSupport` and `hostAuth`. `ProbeView` carries `runtime`, `driver`,
  `profile`, `negotiated`, `support`, `supportedProfiles`,
  `pureReasoningSupport`, `structuredShotSupport`, `hostAuth` and `handshakeMs`;
  `DiscoveryView.adaptations` provides host-level rows. `HostAuthStatus` exposes
  `"unobserved"`, `"ready"` and `"unavailable"` separately from
  `CapabilitySupport` levels.
- **Tolerant refusal parsing and stable vocabularies.** `AgentsHub.parseRefusal(error)`
  decodes a thrown value as `{ code, message } | null` at runtime without throwing:
  plain JavaScript `Error`, `TypeError`, `null`, non-objects, objects missing string
  `code`/`message`, and unknown codes return `null`. `AgentsHub.refusalCodes()`,
  `AgentsHub.capabilityNames()` and `AgentsHub.parseRuntime(token)` expose stable
  vocabularies and the opaque runtime token shape check.
- **Convenience call shapes.** `session.turn(request, onFrame?)` makes `onFrame`
  optional; omitted `request.profile` inherits the session's bound profile; a
  conflicting profile throws `INVALID_INPUT`. `ContractView` accepts optional
  `permissionMode` (`"denyAll"`, `"allowAll"`, `"default"`), `cwd` (omitted uses hub
  cwd), `timeoutMs` (sole turn deadline), `model` (`{ modelId, provider? }`), `resume`
  and `mcpServers`; `OpenOptions.cwd` is optional. `TurnOutcomeView` exposes
  `{ stop: { reason }, usage? }`. TypeScript profile unions such as
  `SessionProfileView` are restored.
- **Payload-faithful event views.** `FrameView` remains a tagged union over `text`,
  `thought`, `tool_call`, `tool_call_update` and `status` with a monotonic per-turn
  `seq` and bounded per-turn frame/byte budgets. Only opaque kernel metadata is
  validated; model text, reasoning, structured-shot data, tool names and tool
  input/output pass through faithfully. The former single-frame structured-shot cap is
  removed, and status text uses the fixed vocabulary `starting`, `running`,
  `cancelling`, `completed`, `failed`.
- **Feature and packaging additions.** `agents-hub-nshm` adds `all-drivers` and
  forwarded `omp-structured-shot` while keeping `default = []`; `omp-structured-shot`
  is **Experimental**. The crate exposes only `AgentsHub` and `Session` classes,
  declares docs.rs `all-features` and `doc(cfg)`, and its 11-file package contains only
  metadata, license, notice, README and `src/{events,lib,session,views}.rs`. The crate
  requires `nsh-core` 0.10.1 and MSRV `1.97`.
- **Rust-host dev seam constructors.** `AgentsHub.with_extra_drivers` and
  `with_extra_runtimes` remain public Rust-only constructors for host-supplied drivers
  and verified runtimes; development Mock/fixture behavior lives in the non-published
  `agents-hub-dev` crate, not in published artifacts.

#### Changed

- `AgentsHub` / `Session` surface now uses the single-inspection, callback-optional and
  no-acknowledgement contract: `hub.ack`, `hub.supportedProfiles`, `capabilitiesFor`,
  `capabilitySupportFor`, `pureReasoningSupportFor`, `structuredShotSupportFor`,
  `rpcWrites`, the write-only `acked` map, the `fixture` feature and
  `nshm-latency-fixture` are removed. `session.turn` streams frames to the optional
  `onFrame` callback without requiring acknowledgement; `session.close()` returns the
  driver's `ReclaimProofView` and remains the primary proof.
- `ContractView.timeoutMs` is the sole deadline; `TurnRequestView.deadlineMs` is
  removed. `structured_shot` requires `outputSchema` and uses the session timeout;
  `pure_reasoning` requires `consent`; `agentic` rejects `consent` and `outputSchema`
  with `INVALID_INPUT`. `mcpServers` and `resume` are agentic-only; stdio
  `McpServerView.envKeys` carries caller-chosen variable names only, with reserved
  names rejected and values supplied only to that MCP child at spawn.
- `AcpAgentSpecView { id, program, argv, clientInfo? }` and
  `hub.registerAcpAgent(spec)` carry no environment keys; a bare `program` resolves on
  the caller `PATH` or an explicit trusted absolute path passes trust-chain
  verification. Custom ACP children inherit the caller environment like every other
  driver child.
- Native Shell views omit host details such as commands, paths, process ids,
  environment values and credentials; runtime tokens are opaque `rt_`-prefixed
  32-hex handles. `CapabilitySupport` wire values remain `"supported"`,
  `"not_implemented"`, `"protocol_unsupported"` and `"unobserved"`.

#### Fixed

- The event mapper no longer silently replaces `Text`, `Thought` or `StructuredShot`
  frames with `status: "failed"` for paths, valid JSON escapes such as `\\`, the text
  `api_key`, `pid:` keys or payloads over 64 KB; it validates tool names by character
  set and passes them through verbatim instead of collapsing to `"tool"`, and it no
  longer strips `path`, `cwd` or `command` fields from tool input payloads.
- `parseRefusal` returns `null` for non-refusal unknowns instead of throwing
  `TypeError`; refusal errors keep stable `code` and sanitized `message` with no peer
  error text echo.
- Host authentication uses the dedicated `HostAuthStatus::{Unobserved, Ready,
  Unavailable}`; `CapabilitySupport::ProtocolUnsupported` never stands in for an
  unavailable login. The boundary preserves the kernel's two-tier classifier:
  structured-code-only `acp`/`codex`, and sanitized error-frame / drained-stderr
  `pi-rpc`/`dsh`/`omp-rpc`/`omp-structured-shot`; `claude` has no auth-specific
  classifier yet. `inspectProfile` returns an unadapted row for a missing or
  non-admitting driver while throwing `UNSUPPORTED` only when the selected profile has
  no binding row.
- Session disposal and early-return paths retain the kernel's synchronous `Drop`
  safety net for unreclaimed process trees while still requiring callers to await
  `close()` and inspect the `ReclaimProofView`.

- **agents-hub-nshm:** Delegate hub to core facade and add parity test

- **nshm:** Format workspace and make default-feature absence tests feature-unification safe

- **nshm:** Add profile-scoped capability views

- **agents-hub-nshm:** Expose v2 multi-profile views and methods

- **hub,nshm:** Allow model selection on structured_shot sessions

- **nshm:** Harden reclaim and unify profile inspection

- **nshm:** Address Task 16 review follow-ups

- **nshm:** Move fixture backend to dev crate

- **nshm:** Complete dev runtime injection seam

### Workbench and examples

These workspace apps, examples and development-only crates are not separate published
library crates; they are listed apart from the published crate notes.

- The desktop Workbench (`apps/workbench`, Native Shell 0.10 app
  `dev.42ch.agents-hub.workbench`) uses unified `hub.inspectProfile(runtime, profile)`,
  `HostAuthStatus`, capability-driven model selection and the removed
  `ack`/`deadlineMs` contracts; it opens `StructuredShot` sessions with explicit
  `timeoutMs: 30_000` so structured tasks do not become unbounded when `deadlineMs` is
  removed.
- Workbench **Real (default)** mode uses the host catalog destination and forwards the
  selected model to `StructuredShot` sessions only when
  `ProfileBindingView.supportsModelSelection` is `true`. Its **Loopback / Mock** mode
  is development-only and uses the non-published `crates/agents-hub-dev` crate plus the
  standalone `127.0.0.1`-only helper `apps/workbench/scripts/loopback-server.ts`;
  production drivers contain no loopback URL inference, isolated-`HOME` rewriting,
  synthetic `models.yml` or debug-only behavior.
- Examples and consumers (`crates/agents-hub/examples/discover_and_run.rs`,
  `examples/mind-viewer-pure-reasoning`, `examples/mstar-factory-desktop`,
  `fixtures/agents-hub-consumer`) migrate to v2 profile-scoped bindings, unified
  inspection, `PermissionMode`, `StructuredShot`, and the non-published development
  seam. `discover_and_run` discovers with a constructed `ProbeEnv`, selects a supported
  profile, probes, opens one session and closes it with a reclaim proof; it does not
  send a turn or touch credentials. The Rust quickstart extends that flow with
  `ProbeEnv::current()`, `hub.discover_default()`, a `Vec<TurnFrame>` sink and one turn.
- Workbench and consumer verification for commit
  `11962fa4b2f05a938174fabf7988bfd82f06783d`: `nsh check` produced no type errors and
  `nsh test --release` passed 72/72 tests; fixture, conformance,
  loopback and latency harnesses stay in non-published crates and are not published in
  `agents-hub` or `agents-hub-nshm`.

- **workbench:** Migrate adaptation statuses and document facade ADR

- **workbench:** Migrate to PermissionMode and document closed sessions

- **reclaim,workbench:** Skip dying Linux proc entries and gate loopback fixture one_shot

- **workbench:** Harden UX reactivity, races, sidebar aggregation and i18n

- **workbench:** Expand UX/i18n coverage and update docs

- **workbench:** Validate destination ports and add deterministic harness tests

- **workbench:** Remove redundant host-dependent model switch test

- **fixtures:** Align driver tests to profile-scoped capabilities

- **conformance:** Align consumers with profile metadata

- **workbench:** Derive the design fixture from approved prototype r3

- **workbench:** Modularize UI with design theme tokens

- **workbench:** Profile selector and grouped host sidebar

- **workbench:** Master-detail provider and model picker

- **workbench:** Scope runtime inspector by profile

- **workbench:** Sync design theme and layout docs

- **workbench:** Remove trailing blank line at EOF

- **workbench:** Address PR #42 design review

- **agents-hub-fixtures:** Align fixtures to v2 and prove multi-profile host

- **conformance:** Ignore exiting processes in force-kill orphan check

- **workbench:** Migrate to v2 multi-profile host bindings and host catalog

- **examples:** Migrate mstar-factory-desktop to v2 profile-scoped NSHM

- **workbench:** Avoid binding fallback on non-UNSUPPORTED capability refusal

- **workbench:** Lock StructuredShot acceptance contract

- **workbench:** Address StructuredShot review findings

- **workbench:** Migrate production code to StructuredShot contract

- **workbench:** Align structured_shot profile locale copy

- **workbench:** Sync structured shot design, copy, and docs

- **workbench:** Include omp structured shot in r3 prototype

- **examples:** Migrate mocks and enable omp structured shot

- **workbench:** Wrap profile selector buttons in narrow sidebar

- **workbench:** Cover quoted locale keys and omp structured shot fixtures

- **workbench:** Clarify simplified omp prototype fixture

- **workbench:** Clarify zero-cost guard for structured_shot

- **conformance:** Handle --dump-config in dsh fixture server

- **conformance:** Forward --dump-config flag to dsh fixture server

- **loopback:** Align omp_real isolated env allowlist with XDG stripping

- **workbench:** Align hostAuth and removed turn deadline

- **conformance:** Emit DSH inbox receipts

- **fixtures:** Restore deterministic ACP cancel responses

- **dev:** Harden scripted and latency seam semantics

- **workbench:** Use non-published dev backend

- **workbench:** Cover dev latency discovery fallback

- **workbench:** Clarify dev dependency bundling and latency test coupling

- **conformance:** Align OMP fixture destination and probe contract

- **workbench:** Drive model selection from binding capability

- **consumers:** Migrate Native Shell fixtures to dev seam

- **loopback:** Migrate real launchers to ProcessTree

- **dev:** Restore Model 2 loopback consumers

- **dev:** Remove public driver override seam

- **dev:** Wire loopback program and probe registry

- **loopback:** Accept ACP auth-unavailable peers

- **workbench:** Describe session timeout contract

### Documentation

- Public documentation aligns with the final contract: zero kernel secret handling,
  caller-process environment inheritance with caller-owned hygiene, Native Shell
  `nsh.json` allowlist non-filtering, host-owned authentication and sanitized
  `HOST_AUTH_UNAVAILABLE`, the truthful two-tier classification contract, dev-only loopback,
  unified Supported/Experimental/Detection-only tiers with `omp-structured-shot`
  Experimental, pure-Rust `PATH` discovery with login-shell opt-in, the single deadline,
  payload fidelity, the public adopter-friction API contracts, optional Nix limits and
  the `0.2.0` `agents-hub-nshm-testing` plan.
- Removed obsolete published fixture/test-seam documentation and custom-ACP `env_keys`
  residue from READMEs and quickstarts; added the permanent adopter-friction priority
  and simplified Rust/Native Shell quickstarts (`ProbeEnv::current()`,
  `discover_default()`, closure/`Vec` frame sinks, tolerant `parseRefusal`, unified
  `inspectProfile`).

- Rewrite public entrypoints and add SSOT docs

- **docs:** Close QC drift guard findings and blind-read gaps

- **docs:** Close PR #27 CI and drift-guard findings

- **profile-capabilities:** Align docs, drift guard, kernel spec and ADR

- **kernel:** Correct pure-reasoning prelude gate wording

- **agents-hub:** Document multi-profile host bindings v2

- Align StructuredShot kernel contract

- Correct StructuredShot review findings

- Close StructuredShot QC documentation findings

- Clarify Workbench StructuredShot availability

- Update kernel example, docs, spec, and ADR for host-auth and model selection

- Record empirical live verification outcomes and host limits

- Align omp-structured-shot env contract, codex bucket wording, and live results

- **drift:** Derive capability checks and clarify permission defaults

- Align public docs with A-CP3 root-cause contract

- Clarify inspectProfile fallback contract

- Remove internal session identifiers from public content

- Apply final changelog QC cleanup

- Align auth classification and catalog contracts

- Correct host auth readiness evidence

- Rewrite core READMEs with runnable snippets and accurate permissions

- Rewrite crate READMEs and quickstarts for adopters

- Correct nsh-core floor in crate README

- Polish reference and example docs

- Fix quickstart permission admission and MCP/resume precision

- Align macOS CI workflow description

- Correct MCP and provider refusal contracts

### Verification log and known issues — 2026-12-22

Recorded 2026-12-22 from the final installed-host evidence and targeted host-auth
retest. Host-specific results and limits appear only in this dated log and are not
generalized into the contract pages above or in `docs/`.

#### Provenance and method

- Installed-host verification build/ref: `2678d97f33f493e014661a9aeb56a380194ff664`.
- Targeted host-auth retest build/ref: `5a5526ae2dfa9e3ffe53cad2a448cd3ade018809`.
- Final verification commit: `11962fa4b2f05a938174fabf7988bfd82f06783d` (merged at
  `decd1d4c708f70f249896bdac0b488d5bed1ca8e`). It adds the reap-aware
  `TreeGuard::drop` fix, exact-line documentation synchronization and test-only clippy
  cleanup after the retest; installed-host protocol, auth-classification and public API
  code did not change.
- Platform: local macOS workstation, `Darwin 25.6.0 arm64`. One host scenario ran at a
  time. Scratch Rust binaries outside the repository linked to the target `agents-hub`
  crate and called public discovery, probe and session APIs; no repository product file
  was modified.
- Original live turn: agentic session with a 180-second session timeout and a fixed
  prompt requesting a turn of at least 35 seconds, followed by `session.close()` for a
  `ReclaimProof`. Auth-source disclosure used short agentic turns in scrubbed
  environments to distinguish stored-login/config authentication from caller-environment
  authentication. Missing-auth probes used a scrubbed environment and a fresh empty
  `0700` temporary home directory removed after each run.
- Targeted retest: `omp`, `codex` and `pi` missing-auth probes with 80–90 second bounds
  using the same public-API pattern.
- Secret/privacy checks: the original 26 JSONL records were scanned against 15
  caller-environment secret values and the private home path; the retest's 6 JSONL
  records plus report were scanned against 17 caller-environment secret values and the
  private home path. Both scans reported zero secret-value matches and zero
  private-home-path occurrences.

#### Installed-host scenarios

| Scenario | Outcome | Observed result |
|---|---|---|
| `omp` agentic turn over 30s | passed | `EndTurn`, 45,558 ms, 43 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done` without escalation. Auth source: stored login/config; scrubbed-environment short turn also succeeded. |
| `codex` agentic turn over 30s | passed | `EndTurn`, 163,880 ms, 31 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `NotObserved`, tree `ZombiesOnly`, cleanup `Done` without escalation. Auth source: stored login; `codex login status` reported logged in under caller and scrubbed environments. |
| `dsh` agentic turn over 30s | blocked | Probe succeeded with `HostAuthStatus::Ready`; open succeeded; turn refused `PROTOCOL_ERROR: DSH protocol request failed` in 2,349 ms with zero frames. Minimal-prompt retry produced the same refusal. Clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source indeterminate. A separate run against commit `485e23daa24e27d982ef8a9027d6ff5e5c0b99e8` reproduced the same DSH refusal, establishing a pre-existing host/driver limitation. |
| `opencode` agentic turn over 30s | passed | `EndTurn`, 48,072 ms, 49 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source: caller environment for the configured ambient-home model; an isolated empty home with scrubbed environment completed a short turn through a host-owned/default path. |
| `kimi` agentic turn over 30s | passed | `EndTurn`, 69,729 ms, 207 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source: stored login/config; scrubbed-environment short turn succeeded, while isolated empty home open refused. |
| `pi` agentic turn over 30s | passed | `EndTurn`, 35,634 ms, 31 frames; clean reclaim: `Reclaimed`, `Shutdown`, leader `Exited`, tree `Gone`, cleanup `Done`. Auth source: caller-environment provider credential; scrubbed ambient environment and isolated empty home both returned `HOST_AUTH_UNAVAILABLE` in 13–14 ms. |
| Auth-source and missing-auth disclosure | passed | Per-host auth source was recorded. Missing-auth `pi` returned deterministic `HOST_AUTH_UNAVAILABLE` with an actionable message mentioning `pi /login`, host configuration or caller environment, zero frames, clean reclaim and zero secret values. ACP hosts under missing-auth isolation returned sanitized `PROTOCOL_ERROR: ACP peer returned an error`; `codex` returned `TIMEOUT`. |
| Absent `claude` and accurate `pi` evidence | passed | `claude` absence was explicit: `command -v claude` empty and discovery verdict `not_installed`. `pi 1.10.0` was installed, discovered, probed, completed an agentic turn over 30 seconds with caller-environment auth, and returned deterministic `HOST_AUTH_UNAVAILABLE` under missing auth. |

Installed-host aggregate: 8 scenarios, 8 determinate outcomes — 7 passed, 1 honestly
blocked (`dsh`), 0 failed, 0 not-run. `omp`, `codex`, `opencode`, `kimi` and `pi`
completed turns over 30 seconds with clean reclaim; `claude` was absent and explicitly
recorded.

#### Targeted host-auth retest

| Scenario | Outcome | Observed result |
|---|---|---|
| `omp` missing-auth retest | passed with disclosed evidence gap | Scrubbed ambient home succeeded; isolated empty home refused in 2 ms with sanitized `PROTOCOL_ERROR: ACP peer returned an error`, zero frames, clean reclaim. No structured ACP auth code was emitted, so `HOST_AUTH_UNAVAILABLE` was not guessed. |
| `codex` missing-auth retest | passed with disclosed evidence gap | Scrubbed ambient home timed out at 90,030 ms; isolated empty home timed out at 80,005 ms. Both returned `TIMEOUT: deadline elapsed`, zero frames, clean reclaim with `NotObserved` / `ZombiesOnly`. No structured `unauthorized` event was emitted, so the timeout was not reclassified as authentication failure. |
| `pi` missing-auth retest | passed | Scrubbed ambient home and isolated empty home both returned deterministic `HOST_AUTH_UNAVAILABLE` in 13–14 ms with the same actionable sanitized message, zero frames and clean reclaim. |
| Retest sanitization | passed | Exact retest head recorded; 6 evidence JSONL files plus the report scanned against 17 caller secret values and the private home path with zero matches. |

Retest aggregate: 4 scenarios, 4 passed, 0 failed, 0 not-run, 0 blocked.
The `omp` and `codex` rows pass the retest criterion by recording exact evidence gaps;
they do not claim deterministic `HOST_AUTH_UNAVAILABLE`.

#### Two-tier `HOST_AUTH_UNAVAILABLE` classification

- Strictly structured-code-only drivers: ACP maps only JSON-RPC `-32000 AuthRequired`;
  Codex maps only structured `codexErrorInfo: unauthorized` from a terminal turn error,
  non-retrying error notification or JSON-RPC error `data`. Neither reclassifies
  arbitrary peer text or `TIMEOUT`.
- Sanitized error-frame / drained-stderr drivers: explicit auth-rejection RPC error
  frames (`pi-rpc`, `dsh`, `omp-rpc`) and bounded drained-stderr auth-failure
  diagnostics (`dsh`, `omp-rpc`, `omp-structured-shot`) map to sanitized
  `HOST_AUTH_UNAVAILABLE` with a constant per-host message and zero child output copied
  into `Refused.message`.
- `claude` has no auth-specific classifier yet; authentication failure can surface as
  `PROTOCOL_ERROR` or `TIMEOUT`.
- Never infer authentication failure from credential files, host-config inspection,
  generic peer text, process-exit text or `TIMEOUT`; never echo child stderr, peer text,
  argv, environment values or host paths into `Refused.message`.
- A probe records the `host_auth` status carried by its report: built-in `dsh` and
  `omp-rpc` probes report `HostAuthStatus::Ready`; `acp`, `codex`, `claude`,
  `pi-rpc` and `omp-structured-shot` probes report `HostAuthStatus::Unobserved`. A
  successful auth-dependent `EndTurn` or attestation records
  `HostAuthStatus::Ready`; successful `open_session` records no auth state.
  `HostAuthStatus::Unobserved` never overwrites recorded `HostAuthStatus::Ready` or
  `HostAuthStatus::Unavailable`.

#### Observed live limits and known issues from this log

- Installed `pi` returns deterministic `HOST_AUTH_UNAVAILABLE` in 13–14 ms under
  missing auth with an actionable sanitized message, zero frames and clean reclaim.
  Its successful original turn used caller-environment provider credentials, not a
  stored login; scrubbed ambient environment and isolated empty home both refused.
- Installed `omp` ACP under missing-auth isolation returns generic
  `PROTOCOL_ERROR: ACP peer returned an error` in about 2 ms with no structured auth
  code, zero frames and clean reclaim; it must not be reported as
  `HOST_AUTH_UNAVAILABLE`.
- Installed `codex` under missing-auth isolation stalls until `TIMEOUT: deadline
  elapsed` at 80–90 seconds (90,030 ms scrubbed ambient home, 80,005 ms isolated empty
  home) with no structured `unauthorized` event, zero frames and clean reclaim
  (`NotObserved` / `ZombiesOnly`); the original `codex` turn completed in 163,880 ms.
  Timeouts must not be reclassified as authentication failure.
- `dsh` remained blocked at the agentic-turn step in the initial installed-host run
  despite a successful probe (`HostAuthStatus::Ready`) and open, with
  `PROTOCOL_ERROR: DSH protocol request failed` after 2,349 ms and clean reclaim; the
  same refusal reproduced on commit `485e23daa24e27d982ef8a9027d6ff5e5c0b99e8`. Its
  auth source was indeterminate in that run. Environment-key-only providers such as
  `pi` and `dsh deepseek-official` work when the caller environment supplies auth;
  recognized authentication failures return sanitized `HOST_AUTH_UNAVAILABLE` with an
  actionable hint.
- `claude` was absent on the verification workstation (`command -v claude` empty;
  discovery verdict `not_installed`) and is explicitly recorded as absent rather than
  passed or failed.
- Native Shell inheritance is not filtered by the `nsh.json` JavaScript `process.env`
  allowlist; native driver children inherit the caller process environment unchanged,
  and callers own environment hygiene. The kernel handles zero provider secrets.
- Dated installed-host evidence covers macOS `arm64` only; it does not establish Linux
  or Windows behavior.
- No live `omp` `pure_reasoning` / `structured_shot`, `codex` `structured_shot`,
  loopback, fixture or conformance suite was run in these installed-host runs. `dsh`
  stayed blocked; no live structured ACP or Codex authentication error was observed,
  and the exact gaps are recorded rather than guessed.
- Hosts may have written their own session/cache artifacts during serialized runs; no
  host configuration was edited and no product files were modified. Scratch evidence
  files lived outside the repository and were newly produced for the stated builds.

#### Workspace verification

- Workspace verification for commit `11962fa4b2f05a938174fabf7988bfd82f06783d`
  reports 733 workspace tests passed, 0 failed and 4 expected ignored (live local
  handshake probes); 11/11 per-feature clippy configurations for each published crate
  (`agents-hub` and `agents-hub-nshm`); warning-free rustdoc; and measured MSRVs `1.89`
  for `agents-hub` and `1.97` for `agents-hub-nshm`.
- The Windows live-descendant `Drop` test was not run on macOS (and could not be
  compiled or executed there); cross-platform decision logic and the Unix reap-aware
  `TreeGuard::drop` regressions passed. This remains an explicit accepted residual.

#### Deferred optional Nix container-mode tooling

`flake.nix` pins a fenix Rust 1.97.0 toolchain source, but there is no committed
`flake.lock` and `nix develop` is unvalidated. This is a post-0.1.0 deferred residual for
optional container-mode tooling only; it is not a crate-publish dependency and must not
be described as a locked or validated Nix shell. The `container` mode of the real-binary
matrix relies on that optional tooling and remains deferred.

#### Standalone testing crate planned for 0.2.0

A published `agents-hub-nshm-testing` crate for pure-TypeScript Native Shell apps
without a Rust entry point is planned for `0.2.0`. It is not part of `0.1.0` and is not
published in this release.

### Internal

- **nshm:** Drop tautological parity and absent legend assertions

- **ci:** Resolve PR #24 clippy warnings and relocate feature-absence tests

- **agents-hub:** Add custom ACP fixture round-trip coverage

- **specs:** Fix loopback destination wording for fixture-scripted

- **tests:** Use async mutexes for env guards

- **nshm:** Scope declaration field assertions per interface

- Guard public docs drift and reconcile real-binary matrix

- **docs:** Cover Agentic and OneShot admission mutation cases

- Driver isolation, timeouts and discovery hardening ([#29](https://github.com/42ch-dev/agents-hub/issues/29))

- Shared catalog engine, budgets, sanitizers and catalog adapters ([#30](https://github.com/42ch-dev/agents-hub/issues/30))

- Per-capability support levels (Rust + NSHM) ([#33](https://github.com/42ch-dev/agents-hub/issues/33))

- Workbench usability r2 — Providers/Models picker, sidebar Needs attention, support-driven Runtime Inspector

- Resume and MCP injection across main drivers (Rust + NSHM) ([#35](https://github.com/42ch-dev/agents-hub/issues/35))

- **ci:** Add daily Rust SDK update workflow ([#36](https://github.com/42ch-dev/agents-hub/issues/36))

- **ci:** Remove hardcoded SDK/nsh-core versions, add version-literals lint, and fix ETXTBSY test ([#40](https://github.com/42ch-dev/agents-hub/issues/40))

- Apply cargo fmt across workspace

- **clippy:** Resolve type_complexity and collapsible_if

- **clippy:** Allow test helper arity

- **design:** Author DESIGN.md and DESIGN.dark.md from the tracked fixture

- **agents-hub:** Align integration tests with v2 host bindings

- **agents-hub:** Align conformance and loopback with v2 contracts

- **acp:** Route metadata session updates through map_notification and drop duplicate

- Lock structured shot core and NSHM contracts

- Close structured shot review findings

- Add omp structured shot acceptance fixtures

- Close omp structured shot fixture review findings

- **knowledge:** Cover headless identity and structured-shot verification

- Integrate Wave 1 core, NSHM, probe, and ACP changes

- Integrate Wave 1 SemVer caret ranges and CI enforcement

- Integrate Wave 2 omp-rpc host-auth and stderr drain

- Integrate Wave 2 omp-structured-shot fixes

- Integrate Wave 2 dsh dynamic defaults and claude model selection

- Integrate Wave 2 docs, example, spec, and ADR

- Align docs-drift and dsh_driver assertions with Track A contract

- Fix clippy warnings in dsh and omp_structured_shot

- Keep conformance fixture destination loopback and raise probe test deadline

- **omp-shot:** Update regression test for preserved host-auth env

- Integrate QC round 1 Rust hardening fixes

- Integrate QC round 1 docs/spec/ADR alignment

- **release:** Sync version bump docs, live status, and workbench model selection

- **release,docs:** Isolate docs-sync test fixture and narrow structured_shot drivers

- **release:** Derive docs-sync bump targets from workspace version

- **adr:** Propose the pre-0.1.0 root-cause kernel contract

- **adr:** Apply review deltas to the root-cause kernel contract

- **adr:** Correct the HOME scope in the kernel contract

- **adr:** Refuse omp success yields that carry no data

- **omp:** Migrate StructuredShot timeout regressions

- **omp:** Strengthen yield refusal regressions

- **native:** Align stale Codex and DSH fixture contracts

- **omp-rpc:** Assert unified admission refusal contract

- **native:** Make silent peer cancel fixture deterministic

- **adr:** Amend the kernel contract to Ruling 1 Model 2

- **adr:** Apply L2 deltas to the Model 2 kernel contract

- **adr:** Add the adopter-friction amendment (Goal Contract r3)

- **release:** Decouple kernel MSRV and enable all-drivers defaults

- **release:** Address L2 review deltas for MSRV and driver features

- **nshm:** Align profile binding fixture expectations with hostAuth

- **nshm:** Drop feature-unified acp cfg test

- **claude:** Assert caller MCP env inheritance

- **release:** Wrap flagged supervise feature cfgs

- **release:** Promote root-cause ADR and align crate docs

- **ci:** Accept inspect_err driver.open shape in docs-drift

- **release:** Fix Task 11B review findings

- **native:** Synchronize cancel drain regressions

- Close loopback review minors

- **omp:** Align fixture env assertions with Model 2

- **reclaim:** Harden readiness under parallel load

- **omp:** Separate fixture readiness from turn deadline

- **release:** Align Model 2 security and harness notes

- **supervise:** Cover Windows drop after leader reap

- **release:** Disclose structured-evidence-only host auth outcomes

- **release:** Disclose installed dsh host-auth limitation

- **release:** Align dsh forwarding note with Model 2

- **release:** Align PR #50 inspector and timeout docs

- Format Track A workspace

- **release:** Correct inspectProfile refusal semantics

- **release:** Align Drop contract with reap-aware guard

- Format reap-aware drop tests

- Satisfy workspace clippy gates

- **release:** Gate all crate uploads behind one workspace preflight

- **release:** Harden atomic preflight and finalize assertions

- Expand release validation lanes

- **flake:** Pin Rust 1.97.0 toolchain via fenix

- **ci:** Include macOS reclaim integration test

- **release:** Require non-persisted checkout credentials in preflight and publish jobs

- **release:** Preflight workspace packages with external patch config

- **release:** Make preflight paths real and loop Bash 3.2 portable

- **release:** Mention post-upload nshm verification in publish-crate comment

- Derive per-crate MSRV and docs drift facts

- **ci:** Align docs drift fixtures with merged nshm manifest

- **release:** Finalize 0.1.0 changelog and verification notes

- **ci,release:** Align macOS lane and allow historical version prose

- **ci:** Include CHANGELOG.md in docs-drift fixtures

- **ci:** Mutate current workspace version in drift fixture

- **release:** Harden marker assertions and cliff grouping coverage

- **release:** Match dependency version marker per line

- **release:** Verify workspace dependencies before upload

- **release:** Align preflight verification and test lane

- **agents-hub:** Cover host auth observation paths

- Add PR cancellation and fail-closed macOS scheduling

- Shrink caches and reduce cold runner fan-out

- Remove unused SDK update token plumbing

- **ci:** Pin SDK workflow token and CI-trigger invariant

- Apply rustfmt to ACP shared and driver tests

- **ci:** Close QC2 F-001 and related CI invariants

- Treat harnesses.json as macOS-relevant and serialize EOF regression

- Move macOS coverage out of PR CI into scheduled workflow

- Parallelize nsh consumers with shared cargo cache

- Drop orphan nsh-consumers rustc identity step

- **release:** Decouple public docs from version bumps

## [0.1.0-alpha.0] - 2026-12-17

### Added

- **core:** Add kernel handles and execution contracts

- **core:** Add declarative manifest overrides

- **core:** Add process supervision and reclaim proof

- **nshm:** Add opaque agents-hub native boundary

- **core:** Add layered discovery runtime

- **acp:** Add official ACP driver with fixture peer

- **native:** Add feature-gated Codex app-server driver

- **nshm:** Add opaque streaming and cancel boundary

- **native:** Add supervised omp rpc PureReasoning driver

- **native:** Add feature-gated claude-codes driver

- **native:** Add supervised dsh driver with carrier admission

- **nshm:** Register feature-gated native drivers

- **conformance:** Add black-box 8-check suite

- **nshm:** Expose safe structured turn events

- **core:** Admit audited ACP entries mastracode, command-code, prime-agent

- **conformance:** Add tiered real-binary report API

- **conformance:** Add reproducible real-binary matrix

- **native:** Add audited Pi/PiG RPC driver and admission

- **loopback:** Add protocol faults and injection tests

- **native:** Add typed DSH loopback configuration seam

- **conformance:** Add real Tier-2 loopback coverage and matrix discovery

- **nshm:** Expose opaque adaptation status metadata

- **core:** Add ModelCatalog contracts and Driver::list_models default

- **native:** Add codex and omp-rpc model catalog adapters

- **native:** Add dsh model catalog adapter

- **nshm:** Add hub.listModels opaque model catalog view

- **apps:** Promote workbench prototype to apps/workbench

- **workbench:** Surface adaptation tags and separate agentic pill

- **workbench:** Add runtime model catalog picker

- **release:** Add git-cliff and crates.io trusted publishing pipeline

### Changed

- **step0:** Add standalone file trust verifier

- **native:** Keep hundred-cycle fixture test fast

- **native:** Shorten reclaim polling budget

- **nshm:** Assert opaque views structurally

- **drivers:** Split shared/pure/agentic modules and add LOC report

- **examples:** Add consumer contract prototypes

- **core:** Restore probe failure after BEGIN coverage

- **nshm:** Exercise close-waiting cancel race

- **acp:** Add local ACP handshake probes for five harnesses

- **core:** Align headless manifest anchors and consistency checks

- **acp:** Prove capability declarations stay narrowed

- **acp:** Handle detection-only discovery verdicts

- **native:** Move provider logic into shared modules

- **nshm:** Complete structured event module and declarations

- **nshm:** Format structured event files

- **nshm:** Add real process latency harness

- **nshm:** Connect consumer prototypes to real drivers

- **nshm:** Finalize installed omp fail-closed test

- **core:** Use native fast-path process-group reclaim

- **acp:** Instrument handshake stages and isolate cold probes

- **core:** Record 100-cycle reclaim proof and close disclosure finding

- **core:** Assert honest null-transport classification

- **conformance:** Remove trailing blank line

- **herdr:** Add bounded real-binary probes for admitted entries

- **loopback:** Add minimal SSE fixture and CLI probe

- **loopback:** Cover real codex and ACP turns

- **loopback:** Cover real omp loopback matrix and retire D16

- **loopback:** Add mind-viewer nsh launcher and harden omp matrix

- **loopback:** Fix plan QC isolation, sandbox and cleanup findings

- **loopback:** Fail ACP turn stops after clean close proof

- **loopback:** Type ACP open refusal classification

- **loopback:** Fix DSH real-binary test review threads

- **workspace:** Merge core/ACP/native into agents-hub and extract fixtures crate

- **nshm:** Cover manifest NativeSdk dispatch and relax launch args

- **acp:** Assert list_models stays honestly unsupported

### Documentation

- Add MIT license and bilingual README

- **step0:** Add four-source evidence matrix and CLI inventory

- **step0:** Add multi-shell discovery benchmark

- **step0:** Add cold-start and add-a-harness baseline

- **adr:** Propose Apache-2.0 license alignment for extracted code

- **step0:** Add fusion discovery baseline summary

- Add Killing Experiment report and README workspace pointer

- Refresh shared driver ratio after QC fixes

- Restore raw LOC output block in KE report

- Promote license alignment ADR

- Archive process docs and distill kernel corpus

- Enforce absolute-path-only output in discovery snippet

- Propagate discovery failure status when command is missing or non-absolute

- **specs:** Correct conformance test locations and matrix symlink path

- **harness:** Update harness agent guidance for mstar 6.0.0-rc.2 ([#17](https://github.com/42ch-dev/agents-hub/issues/17))

- **knowledge:** Capture transport identity and adaptation status pattern

- **knowledge:** Capture runtime catalog sanitization and HOME isolation pattern

- **knowledge:** Align URL sanitization rule with adapter credential heuristics

- **workbench:** Add runtime catalog ADR and workbench specs

### Fixed

- **step0:** Record unstable latency verdict

- **step0:** Close Track A QC findings F-001..F-007

- **kernel:** Close Track B QC findings

- **step0:** Close PR #1 bot findings BUG-01..03 and DOCS-01..03

- **core:** Keep leader unreaped during reclaim

- **core:** Seal session and verified runtime construction

- **core:** Restore verified runtime ingress and session bounds

- **core:** Revalidate runtime trust predicate and gate unix test

- **native:** Settle fixture cancellation and reclaim

- **native:** Include responsive fixture turn scheduling

- **core:** Construct VerifiedRuntime via verify in discovery

- **nshm:** Handle detection-only discovery and install fixture driver

- **nshm:** Resolve aliases and measure scripted cancellation

- Close kernel experiment QC findings

- **native:** Widen post-close turn join budget

- Address PR #3 round-1 bot review findings

- Address PR #3 round-2 bot review findings

- Keep PR #3 consumer refusal tests host-independent

- **core:** Bound NSHM cancel and reclaim before native drop

- **core:** Widen opaque handles to 128-bit tokens

- **core:** Harden discovery verdicts and trust boundaries

- **step0:** Close discovery variance diagnosis and select_shell cleanup

- **core:** Preserve cancellation and reclaim settlement

- **nshm:** Reconcile cancellation results exactly once

- **nshm:** Retain unread cancel results on close

- **scripts:** Require SIGINT exit 130 in watchdog self-test

- **acp:** Pin protocol SDK to 5.9.0

- **acp:** Bound and classify opencode handshake timeouts

- **acp:** Close probe trust and lifecycle gaps

- **acp:** Include complete QC fix round

- **acp:** Close remaining probe lifecycle gaps

- **acp:** Keep probe deadlines out of session close

- **acp:** Scope probe handshake latency and fixture env

- **acp:** Harden timeout cleanup and restore omp ACP manifest

- **native:** Bound codex handshake requests

- **native:** Close native driver QC round 1 findings

- **native:** Close QC round 2 findings and activate omp-rpc manifest

- **dsh:** Require current-turn evidence before idle completion

- **native:** Validate reclaim proofs on attestation failures

- **native:** Revalidate cached close proofs correctly

- **nshm:** Fail closed on real-driver JS policy callbacks

- **nshm:** Sanitize tool call identifiers

- **nshm:** Settle real process latency cancellation

- **omp:** Write consent-bound model catalog

- **nshm:** Close event discovery and latency QC findings

- **conformance:** Exercise real driver protocols in checks

- **nshm:** Close QC round two event and cancel findings

- **conformance:** Require returned driver refusal in DSH receipts

- **nshm:** Inspect adjacent URL occurrences independently

- **nshm:** Scan URL query credentials without token truncation

- **nshm:** Address inspector review round 1

- **nshm:** Bound per-turn event budget and accept zombie reclaim

- **omp:** Preserve early-exit refusal and clean reclaim proof

- **core:** Close reclaim QC findings and record last-frame ordering

- **tests:** Address PR 10 inspector round-1 findings

- **herdr:** Close plan QC lifecycle, validation and evidence findings

- **native:** Preserve late abort correlation across cancels

- **conformance:** Close PR #11 round-1 findings

- **acp:** Surface unclean reclaim as reclaim refusal

- **acp:** Preserve descendants alive in cleanup errors

- **native:** Secure DSH profile creation and narrow unsupported test classification

- **acp:** Type cleanup failures as ReclaimUnverified

- Adapt to NSH v0.10.0 ([#13](https://github.com/42ch-dev/agents-hub/issues/13))

- **conformance:** Allow matrix build without tracked lockfile

- **conformance:** Enforce Tier-2 cancel bound and private-root isolation

- **conformance:** Retain private config handles across Tier-2 phases

- **conformance:** Mark open timeout reclaim evidence unverified

- **conformance:** Preserve reclaim order, tighten auth evidence, keep toolchain PATH

- **conformance:** Isolate PATH, preserve reclaim on observation errors, ground abort

- **core:** Reclaim probe tree on observation failure and wait bounded in fixture

- **core:** Normalize sleep comm basename in supervise fixture

- **core:** Canonicalize Nix PATH trust and require ps observation

- **loopback:** Enable acp feature for real ACP tests

- **loopback:** Collapse nested if into let-chain in acp_real

- **ci:** Close QC wave-1 findings for crate CI

- **nshm:** Match driver transports by identity and wire pi-rpc

- **nshm:** Prefer verified alias verdict and document classification lists

- **ci:** Add consumer fixture tsconfig and install zsh in tests lane

- **fixtures:** Enable ES2024 lib and align optional latency report types

- **ci:** Unblock PR 19 conformance, nshm fixture and supervisor diagnostics

- Address PR 19 CI round 4 feedback

- Treat Linux proc stat ESRCH as exited and align cache path test

- **ci:** Initialize nsh target before installing nshm test helper

- **native:** Harden catalog values and Codex pagination

- **native:** Reject credential-shaped catalog values

- **ci:** Place nshm helper beside every runner and stabilize discovery test

- **ci:** Cache nshm target at fixtures/agents-hub-consumer/target and exclude latency fixture from real runtimes

- **ci:** Mask unterminated quoted credentials before later keys

- **workbench:** Close Track C QC findings

- **workbench:** Compact adaptation legend and tooltip declutter

- **workbench:** Bind probe results to initiating selection

- **workbench:** Keep session open on close refusal and harden logs

- **fixtures:** Align discovery keys and clean-exit probe classification

- **ci:** Mask full Authorization values and fetch missing docs-only head

- **release:** Verify published crate source provenance

- **release:** Avoid changelog existsSync race

- **release:** Partition concurrency group and guard version probes

- **release:** Gate shared concurrency group on merged release PRs

### Internal

- Initialize Morning Star harness files

- **fixture:** Pin agents-hub consumer nshm dependency

- License agents-hub under Apache-2.0

- **iteration:** Close 002-full-extraction — specs/ADR promotion

- **knowledge:** Capture fast-path reclaim and latency measurement lessons

- **iteration:** Close 003-real-tests-herdr-coverage — specs promotion and knowledge synthesis

- Add cached GitHub Actions workflow and adapted CI tooling

- **workspace:** Format sources and fix clippy warnings
