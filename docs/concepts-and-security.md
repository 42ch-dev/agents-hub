# Concepts and security

This page explains the security model, the closed permission model, the three session
profiles, the single turn deadline, fail-closed PureReasoning, payload fidelity, trust
and environment boundaries shared by the Rust kernel (`agents-hub`) and the Native Shell
boundary (`agents-hub-nshm`).

## Design priority: adopter friction comes first

The permanent priority is to minimize third-party library adopter friction — never
burden integrators for internal ceremony or speculative defensive rules. Every public
rule kept must be forced by a real failure or a genuine hard invariant. This priority
directly explains three public choices:

- **Default caller-environment inheritance.** Production driver children inherit the
  caller process environment like any ordinary OS child process, so a new host or
  variable needs no kernel change and a caller keeps one isolation lever: the environment
  it launches `agents-hub` with.
- **Pure-Rust `PATH` discovery.** Discovery scans the caller `PATH` in Rust instead of
  forcing every adopter through isolated login shells; login-shell probing remains an
  explicit opt-in.
- **Out-of-the-box default drivers.** `agents-hub` defaults to `all-drivers` so the first
  session can work immediately, while `default-features = false` remains the deliberate
  slim build and a missing driver refusal names the Cargo feature that supplies it.

Request and extension types remain constructible through `::new()` / complete `with_*()`
builders or as plain public-field data: `Destination`, `ModelSelection`,
`StructuredShotTask`, `AcpAgentSpec`, `ClientInfo`, `McpServer`, `ProbeEnv`,
`SessionOptions`, `Entry`, `ProfileBinding`, `CatalogBinding` and `ProbeReport` need no
private-module access, so external crates can build core requests and implement custom
`Driver` and manifest extensions.

## Credentials and process environment

- **Zero kernel secret handling.** The kernel never reads, parses, maps, selects,
  injects, forwards, accepts through DTOs or Native Shell views, or logs provider API
  keys or credential environment values. There is no hardcoded provider-to-environment
  key mapping, no provider-key alias or fallback, and no credential file reading or
  copying. External and third-party harnesses own their credentials.
- **Caller-process environment inheritance.** Every production driver child (open,
  probe, turn and model catalog) inherits the caller process environment unchanged by
  default. Spawns do not call `env_clear()` and do not apply an allowlist to scrub
  variables. The spawned harness and its tools therefore see every variable the caller
  holds, secrets included. Callers own process-environment hygiene and choose the
  environment they launch the process with.
- **Native Shell is not filtered by `nsh.json`.** In Native Shell apps, a native
  driver-child process inherits the caller process environment; that inheritance is
  **not** filtered by the `nsh.json` JavaScript `process.env` allowlist. The allowlist
  governs JavaScript module environment access, not native child inheritance.
- **Alpha behavior change.** This is a deliberate behavior change from `0.1.0-alpha.0`,
  which used `env_clear()` plus a non-secret allowlist to scrub driver children. The
  change is part of the zero kernel secret-handling contract.

### Host-owned authentication and sanitized refusal

Authentication is proven by the host alone, from its own stored login/configuration or
from the inherited caller environment. The kernel observes only host-owned probe,
handshake or turn outcomes and reports evidence per runtime binding:

- Rust `ProbeReport.host_auth` and `ProfileBindingAdaptation.host_auth` use
  `HostAuthStatus::{Unobserved, Ready, Unavailable}`. Native Shell projects the same
  evidence into its own `HostAuthStatus` on `ProfileBindingView.hostAuth` and
  `ProbeView.hostAuth`. Rust exposes `AgentsHub::host_auth_status_for(runtime, profile)`.
- Authentication unavailability is never `CapabilitySupport::ProtocolUnsupported`.
- Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant
  actionable per-host message and zero child output copied into `Refused.message`.
- Classification has two tiers:
  - Strictly structured-code-only drivers (`acp`, `codex`): ACP maps only JSON-RPC
    `-32000 AuthRequired`; Codex maps only structured `codexErrorInfo: unauthorized`
    from a terminal turn error, non-retrying error notification or JSON-RPC error
    `data`. Neither reclassifies arbitrary peer text or `TIMEOUT`.
  - Sanitized error-frame / drained-stderr drivers (`pi-rpc`, `dsh`, `omp-rpc`,
    `omp-structured-shot`): explicit auth-rejection RPC error frames (`pi-rpc`, `dsh`,
    `omp-rpc`) and bounded drained-stderr auth-failure diagnostics (`dsh`, `omp-rpc`,
    `omp-structured-shot`) map to sanitized `HOST_AUTH_UNAVAILABLE` with a constant
    per-host message and zero child output copied into `Refused.message`.
- `claude` has no auth-specific classifier yet; authentication failure can surface as
  `PROTOCOL_ERROR` or `TIMEOUT`.
- Installed `omp` ACP can remain a generic `PROTOCOL_ERROR` (about 2 ms, no `-32000`)
  and installed `codex` can remain `TIMEOUT` (80–90 s, no `unauthorized` event). These
  are host limitations, not passes.
- Across all drivers, the kernel never inspects credential files or host config files
  to guess auth, never reclassifies `TIMEOUT` as `HOST_AUTH_UNAVAILABLE`, and never
  echoes child stderr, peer text, argv, environment values or host paths into
  `Refused.message`.

Environment-key-only providers such as `pi` and `dsh deepseek-official` work when the
caller environment supplies auth. A probe records the `host_auth` status carried by
its report: built-in `dsh` and `omp-rpc` probes report `Ready`; `acp`, `codex`,
`claude`, `pi-rpc` and `omp-structured-shot` probes report `Unobserved`. A successful
auth-dependent `EndTurn` or attestation records `Ready`; successful `open_session`
records no auth state. `Unobserved` never overwrites recorded `Ready` or
`Unavailable`.

### MCP `env_keys` is a separate contract

MCP stdio servers have their own caller-named `env_keys: Vec<String>` list on
`McpTransport::Stdio`, which is **not** provider-key handling and not a provider-to-key
mapping. `env_keys` carries caller-chosen environment variable names only; reserved
loader, fixture and base host names are rejected, while credential-shaped names such as
`TOKEN` or `API_KEY` are accepted as ordinary caller-owned names. Names are validated
(`[A-Z_][A-Z0-9_]*`, at most 128 bytes, at most 32 unique entries), and values are
supplied only to that caller's MCP stdio server child at spawn — missing names are
skipped, and no value is ever placed in specs, Native Shell views, refusals, argv or
logs. A custom ACP child inherits the caller environment like every other driver child.

## Permission modes

`PermissionMode` is a closed enum with three variants; Native Shell exposes the same
closed values (`"denyAll"`, `"allowAll"`, `"default"`). There are no JavaScript
permission callbacks.

- **`DenyAll`** (default) — reject every permission request the driver routes; never
  widens what the harness already allows.
- **`AllowAll`** — accept every permission request the driver routes. On an `agentic`
  session this requires the driver to declare `permission_policy` support (`acp` and
  `codex`); any other driver returns `UNSUPPORTED` before a session process is spawned.
- **`Default`** — accepted by every driver and never promises to widen permissions.
  ACP fails closed by selecting a reject option, or cancelling when no reject option
  is offered. Codex sets `approval_policy: OnRequest` and declines/denies under both
  `DenyAll` and `Default`; only `AllowAll` accepts. Drivers without permission routing
  preserve host/SDK default behavior.

`permissionMode` is an agentic-only override: on non-agentic profiles
(`pure_reasoning`, `structured_shot`) `AllowAll`, `resume` and MCP servers return
`INVALID_INPUT`, while `DenyAll` and `Default` are accepted. An omitted Native Shell
`permissionMode` means `DenyAll`.

Driver-specific permission behavior:

- **ACP** selects an option by kind: `DenyAll` and `Default` prefer `reject_once` then
  `reject_always`; `AllowAll` prefers `allow_once` then `allow_always`. If the harness
  offers no matching option kind, the response is `Cancelled`, so `Default` fails closed.
- **Codex** sets `approval_policy: OnRequest` at thread start/resume and answers
  command-execution, file-change, apply-patch and exec-command approval requests:
  `DenyAll` and `Default` decline/deny; only `AllowAll` accepts. This is request-only and
  does not override an existing `danger-full-access` configuration. Unsupported server
  requests receive fixed safe responses or errors.
- **Claude, DSH, `omp-rpc`, `omp-structured-shot` and `pi-rpc`** do not route permission
  policy (`permission_policy` is unsupported); `AllowAll` is refused and `DenyAll`/
  `Default` are accepted. Native drivers preserve host/SDK default behavior for
  `Default`.

## Session profiles and support levels

Profile admission is driven by verified host bindings and each driver's declared
profiles, not by driver identity. A profile-scoped query, probe or open first resolves
the verified binding that owns the requested profile (`UNSUPPORTED` when absent), then
resolves the driver for that binding's transport by `same_transport` (`UNSUPPORTED` when
absent, with a message naming the Cargo feature that supplies the driver), and requires
`driver.supported_profiles().contains(&profile)` before any spawn (`UNSUPPORTED`
otherwise). `AgentsHub::supported_profiles(runtime)` returns every verified binding
profile admitted by a registered driver in `SessionProfile::ALL` order.

The five core capabilities are `streaming`, `cancel`, `permission_policy`,
`mcp_injection` and `resume`. PureReasoning and StructuredShot support are separate
profile-scoped metadata: `PureReasoningSupport` (`zero_tool_seal`,
`destination_attestation`) and `StructuredShotSupport` (`output_schema`). Their levels
use `CapabilitySupport`: `Supported`, `NotImplemented`, `ProtocolUnsupported`, or
`Unobserved`. Code-level `CapabilitySupport::Supported` semantics are unchanged by any
documentation tier label.

`Driver::supported_profiles()` defaults to deriving each profile from the driver's
declaration in `SessionProfile::ALL` order: `agentic` when `declared()` covers
`streaming && cancel`, `pure_reasoning` when it covers
`PureReasoning::required_capabilities()` and
`pure_reasoning_support().is_supported()` (both levels `Supported`), and
`structured_shot` when it covers `StructuredShotTask::required_capabilities()` and
`structured_shot_support().is_supported()` (`output_schema` is `Supported`). Built-in
drivers override it with their honest profile set:

| Profile | Built-in drivers | Purpose |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | Resident multi-turn agent session with optional permission mode, timeout and model override (model requires a driver declaring `supports_model_selection`). |
| `pure_reasoning` | `omp-rpc` only | Sealed zero-tool, zero-context reasoning turn bound to caller consent. |
| `structured_shot` | `codex`, `omp-structured-shot` (**Experimental**) | Stateless structured-execution task with an output schema, optional model override and the session timeout. |

`omp-rpc` declares `supported_profiles() == [pure_reasoning]`, so `agentic` is refused
without any `DriverId` special case. `PureReasoningSupport` reports `zero_tool_seal` and
`destination_attestation` as `Supported` for `omp-rpc` and `ProtocolUnsupported` for
every other built-in driver. `StructuredShotSupport` reports `output_schema` as
`Supported` for `codex` and `omp-structured-shot` (**Experimental**; this tier label adds
no support level), `NotImplemented` for `claude`, and `ProtocolUnsupported` for every
other built-in driver.

`ModelSelection` is a separate capability: `codex`, `omp-structured-shot`, `dsh` and
`claude` report `supports_model_selection() == true`; `acp`, `omp-rpc` and `pi-rpc`
report `false` for `0.1.0`. A `Some` provider override additionally requires the
driver's `supports_model_provider()` (`codex`, `omp-structured-shot` and `dsh`).

Rust exposes profile-scoped `capabilities_for`, `capability_support_for`,
`supported_profiles`, `pure_reasoning_support_for`, `structured_shot_support_for`,
`probe_for`, `host_auth_status_for` and `list_models`. Native Shell exposes a single unified
`hub.inspectProfile(runtime, profile)` returning one `ProfileBindingView`
(`binding`, `profile`, `status`, `reason`, optional `driver`, `capabilities`,
`supportsModelSelection`, `support`, `pureReasoningSupport`, `structuredShotSupport`,
`hostAuth`), plus `hub.probeFor(runtime, profile)` for the handshake `ProbeView`,
`hub.listModels(runtime)` for the host read-only catalog, and `DiscoveryView.adaptations`
for host-level rows. `AgentsHub::list_models` / `hub.listModels` resolve only the
verified host catalog binding and recipe, never the active execution profile.

## Fail-closed PureReasoning

- A PureReasoning probe is not forced to fail with `CONSENT_MISSING`; `omp-rpc` performs
  a prompt-free auth/catalog probe for `probe_for(PureReasoning)`.
- A `pure_reasoning` turn requires a `consent` destination (`Destination { provider,
  model_id, api, base_url }`, with non-blank fields and a `scheme://host`-shaped
  `base_url`). Construct one with `Destination::new(...)` plus `with_provider`,
  `with_model_id`, `with_api`, `with_base_url`, or derive it from a catalog entry with
  `Destination::from_model_info(provider, &ModelInfo)`. Missing or blank fields refuse
  `CONSENT_MISSING`; the prompt passed to `PureReasoning::new(destination, prompt,
  output_schema)` must be non-empty (plain-text prompts are accepted;
  `INVALID_INPUT` when empty/whitespace-only).
- Before writing a prompt, the 8-step prelude seal checks, in order: session state
  present (`PRELUDE_STATE_MISSING`), empty system prompt
  (`SEAL_SYSTEM_PROMPT_NOT_EMPTY`), empty tool surface (`SEAL_TOOLS_NOT_EMPTY`), empty
  history (`SEAL_HISTORY_NOT_EMPTY`), readable session model (`PRELUDE_MODEL_UNREADABLE`),
  model list pinned to that exact single model (`PRELUDE_MODEL_LIST_NOT_PINNED`), model
  provider/id equal to consent (`DESTINATION_CHANGED`), and API/base URL equal to
  consent (`UPSTREAM_CHANGED`). `@` escaping and the seal remain enforced.
- Any mismatch fails closed with zero prompt writes and zero frames; closing the session
  still returns a `ReclaimProof`.

## Session options and the single deadline

Rust `SessionOptions` has fields `profile`, `permission_mode`, `cwd`, `timeout`,
`model`, `resume`, `mcp_servers` and builders `SessionOptions::new(cwd)`,
`with_profile`, `with_permission_mode`, `with_cwd`, `with_timeout`, `with_model`,
`with_resume`, `with_mcp_servers`. Native Shell `ContractView` has `profile`,
`permissionMode`, `cwd`, `timeoutMs`, `model`, `resume`, `mcpServers`.

- **Working directory:** `open_session` replaces an empty `options.cwd` with `hub.cwd()`
  before canonicalizing; a missing or non-directory path returns `INVALID_INPUT`.
- **Single turn deadline:** `SessionOptions.timeout` (Native Shell `timeoutMs`) is the
  sole overall turn deadline, enforced exactly once by shared admission and the session
  timeout wrapper across hub, Native Shell and direct `Driver::open` calls. A zero
  timeout or unrepresentable checked deadline returns `INVALID_INPUT`; any positive
  `Duration` is accepted with no fixed upper cap (Native Shell `timeoutMs` must be
  positive and representable). There is no per-task deadline on `StructuredShotTask` or
  Native Shell `TurnRequestView`; `structured_shot` uses the session timeout when
  present and otherwise runs without a deadline. Drivers keep only protocol-step budgets
  (such as handshake, acknowledgement, cancel, reclaim and close), never a whole-turn
  budget that competes with the caller's bound.
- **Single validated open:** `Driver::open` is the only public validated open entry.
  Custom drivers use the public `open_bounded(driver, options, raw)` helper; no public
  `open_raw` exists. Advisory/unsupported inputs are rejected before spawn through the
  shared admission validator.
- **Model selection:** `model` (`ModelSelection { provider: Option<String>, model_id }`,
  built with `ModelSelection::new(model_id).with_provider(...)`) is admitted on both
  `agentic` and `structured_shot` sessions and rejected with `INVALID_INPUT` on
  `pure_reasoning`. It requires `supports_model_selection()`; a `Some(provider)` must be
  an exact catalog provider id and requires `supports_model_provider()`, otherwise the
  request returns `UNSUPPORTED` (malformed provider id returns `INVALID_INPUT`). There is
  no synthetic provider alias. Codex's `codex_model_list` catalog queries
  `modelProvider/list` after `initialize`, then paginated `model/list` for the default
  and additional configured providers. A `-32601` response falls back once to
  `config/read`, using `config.model_provider` or `openai`; provider IDs come from the
  host, never a synthetic `codex` provider.
- **Timeout and failure channel:** a turn that exceeds its bound is cancelled/reclaimed
  and returns `TIMEOUT`. Failed turns use one channel — `Result::Err(Refused)` in Rust
  and a rejected Promise carrying `error.code`/`error.message` in Native Shell.
  `TurnOutcome { stop, usage }` carries `StopReason::{EndTurn, MaxTurns, Cancelled}` and
  optional token `Usage { input_tokens, output_tokens }`; there is no "refused" stop
  reason and no dual success/error encoding. Native Shell `TurnOutcomeView` exposes
  `stop.reason` and optional `usage`.

## Discovery and executable trust

- **Pure-Rust caller-`PATH` discovery.** `Discovery::run` and
  `hub.discover(&env)`/`hub.discover_default()` scan the merged caller `PATH` (or
  `ProbeEnv.env["PATH"]` when supplied) in pure Rust without spawning a shell, applying
  cross-platform `PathEnrichment` (including `/usr/local/bin` and `/usr/local/sbin` on
  Linux as well as macOS, plus home-managed tool directories and `VOLTA_HOME`/
  `NVM_DIR`). `ProbeEnv::current()` captures the current process identity, `HOME`,
  `SHELL` and the discovery environment variables; `hub.discover_default()` uses it.
- **Explicit login-shell opt-in.** `Discovery::run_with_login_shell(&manifest, &env,
  hub.registry())` is the only login-shell path. It probes `zsh`, `bash` and `fish`
  with `/bin/sh` fallback in an isolated temporary `HOME`, quoting paths and using the
  correct fish `set -gx PATH` syntax. There is no PowerShell or `cmd` probe.
- **File-level trust verification.** Discovery verifies each candidate's canonical
  identity, trusted owner/permissions and bounded shebang interpreter chain before
  issuing an opaque runtime handle: shebang chains are limited to four files, shebang
  lines to 4096 bytes, `\r` is trimmed from CRLF shebangs, and the interpreter must be
  absolute. World-writable `0o002` files are rejected; a Linux user-private-group
  `0o020` file is not mistaken for world-writable. Trust is revalidated before launch;
  failures become `UNTRUSTED_FILE` and the `untrusted` bucket. Custom ACP registration
  (`AcpAgentSpec.program`) and MCP stdio `program` accept a bare name or an explicit
  absolute path that passes the same trust-chain verification.
- **Sealed launch policy.** Each driver owns its sealed launch arguments and options.
  Binding `args` are extra arguments appended after the sealed prefix; admission rejects
  with `INVALID_INPUT` any binding argument that redefines a sealed option (in
  `--flag value` or `--flag=value` form). Drivers without passthrough refuse any extras
  with `UNSUPPORTED`. Sealed flags such as the `omp` headless flags, Pi RPC
  `--mode rpc --no-session` and DSH `--profile sdk` therefore cannot be overridden by a
  manifest.

### No production URL inference; development-only Mock

Production drivers contain **no** loopback base-URL inference, isolated-`HOME`
rewriting, synthetic `models.yml` generation, test-only catalog sources, or
`debug_assertions`-gated behavior. Local inference servers are ordinary host-configured
destinations reached through the caller environment and host configuration. Production
drivers launch with the ambient host `HOME` inherited from the caller; the
`omp-structured-shot` per-turn `TurnGuard` holds only its schema, config overlay and
probe working directory.

Development Mock, loopback and fixture behavior lives in the non-published
`crates/agents-hub-dev` crate (`publish = false`), using only public
kernel extension points (`Driver`, `AgentsHub::with_drivers` / `register_driver`,
manifest types, `VerifiedRuntime::verify`, and the Rust-only Native Shell extra-runtime
constructor). The workbench's standalone helper
`apps/workbench/scripts/loopback-server.ts` binds `127.0.0.1` only and is not linked
into any published crate. No published crate ships a test-only Cargo feature, fixture
binary, development driver or mock artifact. This dev-only boundary preserves the
production contract: a debug build and a release build of the same driver behave the
same.

## Frames, payload fidelity and the opaque boundary

- **Frame stream:** `Session::turn(&self, request, sink: &mut dyn FrameSink)` streams
  ordered `TurnFrame` values: `Text { delta }`, `Thought { delta }`, `ToolCall { id,
  name, input }`, `ToolCallUpdate { id, output }`, `Status { message }`. `FrameSink`
  requires `Send`, not `Sync`; `push(&mut self, frame)` is implemented for `()`,
  `Vec<TurnFrame>`, `FnMut(TurnFrame) -> Result<(), Refused> + Send`,
  `Mutex<Vec<TurnFrame>>` and `Arc<Mutex<Vec<TurnFrame>>>`. Native Shell
  `session.turn(request, onFrame?)` makes the callback optional and delivers frames
  in order with a per-turn monotonic `seq`; no acknowledgement method is required.
- **Payload fidelity:** model text, reasoning/thought text, structured-shot data, tool
  names and tool input/output payload content pass through faithfully. The Native Shell
  event mapper validates only opaque kernel metadata (call ids, the fixed status
  vocabulary, bounded per-turn frame/byte budgets) and tool names by character set,
  passing validated tool names verbatim instead of collapsing them to a placeholder.
  Paths, `cwd`, `command` and other tool-input fields remain in tool input payloads;
  model text is not replaced with a failed status because it contains a path, a valid
  JSON escape such as `\\`, the text `api_key`, a `pid:` key or more than 64 KB. The
  former single-frame structured-shot cap is removed.
- **Turn requests:** `TurnRequest` is `#[non_exhaustive]` and has `Agentic { prompt }`,
  `PureReasoning(PureReasoning)` and `StructuredShot(StructuredShotTask)`.
  `StructuredShotTask::new(prompt, output_schema)` has `with_prompt` and
  `with_output_schema` builders and no deadline field. Native Shell `TurnRequestView`
  has optional `profile` (omitted means the session's bound profile; a conflicting value
  is `INVALID_INPUT`), optional `consent`, required `prompt`, and optional
  `outputSchema`; `profile: "pure_reasoning"` requires `consent`; `structured_shot`
  requires `outputSchema` and accepts no deadline field.
- **Opaque boundary:** Native Shell exposes only `AgentsHub` and `Session` classes and
  opaque `RuntimeView { handle, entry }` values. Manifests and views omit host details;
  declarations reject fields such as `command`, `shell`, `path`, `exec`, `spawn`,
  `environ`, `credential` and `pid`. Runtime tokens are opaque lowercase 32-hex handles
  with an `rt_` prefix, shape-checked by `parseRuntime` and minted by the kernel
  registry; unissued handles return `UNKNOWN_RUNTIME`.
- **Refusals:** `Refusal` is a stable `SCREAMING_SNAKE_CASE` enum exposed one-to-one as
  Native Shell `RefusalCode`. `Refused { code, message, source }` carries a stable code
  plus caller-facing sanitized detail; peer error text is never echoed. `Refusal::ALL`,
  `Refusal::as_str`, `Refusal::parse` and `AgentsHub.refusalCodes()` expose the complete
  vocabulary, including `NOT_INSTALLED`, `PROBE_FAILED`, `HOST_AUTH_UNAVAILABLE`,
  `UNTRUSTED_FILE`, `UNKNOWN_RUNTIME`, `UNSUPPORTED`, `CAPABILITY_UNPROVEN`,
  `CONSENT_MISSING` and the seal codes, `SPAWN_FAILED`, `PROTOCOL_ERROR`, `TIMEOUT`,
  `CANCELLED`, `DESCENDANTS_ALIVE`, `RECLAIM_UNVERIFIED`, `INVALID_INPUT`,
  `HANDLE_CLOSED` and `INTERNAL`.
- **Tolerant refusal parsing:** `AgentsHub.parseRefusal(error)` / `parseRefusal` reads
  `{ code, message }` from any thrown value without throwing. A plain JavaScript `Error`,
  `TypeError`, `null`, a non-object, or an object missing a string `code`/`message` or
  carrying an unknown code returns `null` (`Ok(None)` internally) rather than raising a
  `TypeError`.

## Supervision, cancellation and reclaim

Driver child processes run in supervised process groups. `cancel()` is cooperative; a
turn timeout or session close runs a bounded termination ladder (including `SIGKILL`
escalation when needed).

- `session.close().await` returns a `ReclaimProof` (Native Shell `ReclaimProofView`) as
  the primary reclaim contract. Inspect `reason`, `leader_exit`, `tree_exit` (including
  any `survivors`), `abort`, `cleanup` and `class()` (`Reclaimed`, `Cancelled`,
  `Timeout`, `DescendantsAlive`, `Unverified`) instead of assuming cleanup succeeded.
- A synchronous `Drop` safety net on `ProcessTree`/`TreeGuard` sends `killpg(pgid,
  SIGKILL)` (or the platform equivalent) if a tree was not reclaimed, preventing orphaned
  `setsid()` process trees on early `?` return, cancellation, panic, or JavaScript
  `using` / `dispose()` paths. The safety net reports nothing and never replaces the
  explicit proof; callers must still await close and check a failed or unverified proof.
- Every close, cancel and timeout path evaluates the reclaim proof; a primary refusal
  and a failed proof are both reported (a failed proof is not silently dropped).

## Verification tiers and limitations

Documentation uses three verification tier labels only: **Supported** (implemented
driver for the profile with deterministic fixture coverage), **Experimental** (usable
but not stability-committed; `omp-structured-shot` is Experimental while its code-level
`output_schema` support level remains `Supported`), and **Detection-only** (discoverable
and trust-verifiable, with no session wire behavior asserted). Partial or `unsupported`
results are never treated as passes. See
[supported harnesses](supported-harnesses.md) for the matrix and evidence boundaries.

Known limitations and roadmap:

- A standalone published `agents-hub-nshm-testing` crate is planned for `0.2.0` and is
  not part of `0.1.0`.
- Optional Nix container-mode tooling (`flake.nix` pins Rust 1.97.0) has no committed
  `flake.lock` and unvalidated `nix develop`; this is a post-0.1.0 deferred residual and
  not a crate-publish dependency.
- Windows is not supported, and there is no PTY/TUI transport or JavaScript permission
  callback surface.
