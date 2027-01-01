# Concepts and security

This page is the authoritative policy reference for credentials, caller-process
environment inheritance, host authentication classification, permission modes, and
PureReasoning seals. It also covers session profiles, deadlines, discovery trust,
and the opaque Native Shell boundary shared by `agents-hub` and `agents-hub-nshm`.

## Design priority: adopter friction comes first

The library's standing priority is to minimize adopter friction. A public security
or lifecycle rule must come from a real failure mode or a hard protocol invariant,
never from internal process ceremony or speculative defensive checks. That priority
shapes three defaults:

- **Caller environment inheritance.** Driver children inherit the caller environment like ordinary OS processes. Adding a new harness or environment variable requires no kernel allowlist change, and you control isolation through the environment you launch with.
- **Pure-Rust `PATH` discovery.** Discovery scans `PATH` in Rust without spawning a login shell. You can opt into a login-shell probe explicitly when you need it.
- **Default drivers out of the box.** `agents-hub` enables `all-drivers` by default so a first session can run immediately. Use `default-features = false` for a slim kernel-only build. When a feature is disabled, the refusal names the Cargo feature that provides the driver.

Public request and manifest types are constructible without private-module access.
Types such as `Destination`, `ModelSelection`, `StructuredShotTask`, `AcpAgentSpec`,
`ClientInfo`, `McpServer`, `ProbeEnv`, `SessionOptions`, `Entry`, `ProfileBinding`,
and `CatalogBinding` provide `::new()` and `with_*()` builders or public fields. You
can use them to build requests and to implement custom `Driver` and manifest
extensions.

## Credentials and process environment

The kernel handles zero provider secrets. It does not read, parse, map, select,
inject, forward, accept through DTOs or views, or log provider API keys or credential
environment values. External harnesses own their credentials and their own login
configuration.

Every production driver child inherits the caller process environment unchanged by
default. This applies to session open, probe, turn, and model catalog processes.
Spawns do not call `env_clear()` and do not apply an allowlist to scrub variables.
The spawned harness and its tools see every variable your process holds, including
secrets. You own process-environment hygiene and choose which variables to set
before launching `agents-hub`.

In Native Shell apps, the `nsh.json` JavaScript `process.env` allowlist does not
filter driver child processes. That allowlist governs JavaScript module environment
access only. A custom ACP agent child also inherits the caller environment like any
other driver child.

Environment-key-only providers such as `pi` and `dsh deepseek-official` work when
your process environment supplies their authentication variables.

### Host-owned authentication and sanitized refusal

Only the harness proves authentication, using its own stored login or configuration
and the inherited caller environment. The kernel observes probe, handshake, and
turn outcomes and reports evidence per runtime binding.

- **Status types.** Rust uses `HostAuthStatus::{Unobserved, Ready, Unavailable}` on `ProbeReport.host_auth` and `ProfileBindingAdaptation.host_auth`. Query it with `AgentsHub::host_auth_status_for(runtime, profile)` or per binding with `AgentsHub::host_auth_status_for_binding(runtime, binding_id, profile)`. Native Shell exposes `HostAuthStatus` values (`"unobserved"`, `"ready"`, `"unavailable"`) on `ProfileBindingView.hostAuth` and `ProbeView.hostAuth`.
- **Distinct from capabilities.** Authentication unavailability is never `CapabilitySupport::ProtocolUnsupported`.
- **Sanitized refusals.** Recognized authentication failures return `HOST_AUTH_UNAVAILABLE` with a constant per-host message. `Refused.message` contains no child output.
- **No guessing.** The kernel never reads credential files or host config files to guess authentication. It never reclassifies `TIMEOUT` as `HOST_AUTH_UNAVAILABLE`. It never copies child stderr, peer text, argv, environment values, or host paths into `Refused.message`.

Authentication classification uses two tiers:

1. **Structured codes only (`acp` and `codex`).** ACP classifies only JSON-RPC code `-32000` (`AuthRequired`). Codex classifies only structured `codexErrorInfo: unauthorized` from a terminal turn error, a non-retrying error notification, or JSON-RPC error `data`. Neither driver classifies arbitrary peer text or `TIMEOUT` as an auth failure.
2. **Error frames and bounded stderr (`pi-rpc`, `dsh`, `omp-rpc`, and `omp-structured-shot`).** `pi-rpc`, `dsh`, and `omp-rpc` classify explicit auth-rejection RPC error frames. `dsh`, `omp-rpc`, and `omp-structured-shot` also classify bounded drained-stderr auth-failure diagnostics. Every classified result maps to sanitized `HOST_AUTH_UNAVAILABLE`.

`claude` classifies structured authentication errors (`authentication_error`, `AuthenticationFailed`, and `AuthStatus.error`) to sanitized `HOST_AUTH_UNAVAILABLE` through the `claude-codes` SDK. Installed `omp` over ACP can return a generic
`PROTOCOL_ERROR`, and installed `codex` can remain in `TIMEOUT` when the host emits no
recognized auth signal. Treat those outcomes as host limitations rather than auth
passes.

The kernel records host-auth evidence by binding:

- Built-in `omp-rpc`, `dsh`, `acp`, `claude`, `pi-rpc`, and `omp-structured-shot` probes report `Unobserved`.
- Built-in `codex` probes read `account/read` (`refresh_token: false`): an account present reports `Ready`; no account with `requires_openai_auth` is `Unavailable` and returns a `HOST_AUTH_UNAVAILABLE` refusal (recorded as `Unavailable`); no account without `requires_openai_auth`, or an unsupported `account/read` (`-32601`), reports `Unobserved`. HTTP `401`/`403` (`HttpConnectionFailed` / `ResponseStreamConnectionFailed` with status `401` or `403`) and `unauthorized` error info also map to `HOST_AUTH_UNAVAILABLE`.
- A probe records the `host_auth` status in its report, and a probe or session-open refusal with code `HOST_AUTH_UNAVAILABLE` records `Unavailable`.
- A successful `EndTurn` or attestation on a session records `Ready`. A successful `open_session` alone records no auth state.
- `Unobserved` never overwrites a recorded `Ready` or `Unavailable` value.

### MCP `env_keys`

MCP stdio servers take caller-named `env_keys: Vec<String>` on `McpTransport::Stdio`.
This mechanism is separate from provider-key handling and performs no provider-key
mapping. You name the variables you want that MCP server to receive.

- Each entry must match `[A-Z_][A-Z0-9_]*` and be at most 128 bytes. A server accepts at most 32 unique, non-duplicate entries.
- Loader, fixture, and base host variable names are reserved and rejected with `INVALID_INPUT`. Credential-shaped names such as `TOKEN` or `API_KEY` are ordinary caller-owned names.
- Values are read from the hub process environment at spawn and passed only to that caller's MCP stdio server child. Missing names are skipped.
- Environment values never appear in specs, Native Shell views, refusals, argv, or logs.

Each MCP server also needs a unique name matching `[a-z0-9][a-z0-9-_]*` of at most 64
bytes, with at most 16 servers per session. An MCP stdio `program` must be a bare
name resolved on `PATH` or a trust-verified absolute executable path. `http` and
`sse` transports require an `http` or `https` URL.

## Permission modes

`PermissionMode` is a closed enum with `DenyAll`, `AllowAll`, `Default`, and `Interactive`.
`DenyAll` is the Rust default, and an omitted Native Shell `permissionMode` also means
`DenyAll`. Native Shell accepts the strings `"denyAll"`, `"allowAll"`, `"default"`, and
`"interactive"`. Static modes use no JavaScript permission callback; `Interactive`
routes each request to the session's `ApprovalHandler` (Rust) or `onApproval`
callback (Native Shell).

- **`DenyAll`.** Rejects permission requests the driver routes and never widens what the harness already allows.
- **`AllowAll`.** Accepts permission requests the driver routes. On an `agentic` session it requires declared `permission_policy` support (`acp`, `claude`, and `codex`). Any other driver refuses `UNSUPPORTED` before spawning a session process.
- **`Default`.** Accepted by every driver, with driver-family behavior described below. It never promises to widen permissions.
- **`Interactive`.** Routes every permission request the driver routes to the session's `ApprovalHandler` (Rust) or `onApproval` callback (Native Shell), which returns an `ApprovalDecision` / `ApprovalDecisionView`. It is fail-closed: a missing handler, a handler error, a timeout, or a `Cancel` decision denies or cancels the request and never allows it. On an `agentic` session it requires declared `permission_policy` support (`acp`, `claude`, and `codex`); any other driver refuses `UNSUPPORTED` before spawning a session process.

Driver-specific behavior:

- **ACP** selects an option by kind. `DenyAll` and `Default` prefer `reject_once` and then `reject_always`. `AllowAll` prefers `allow_once` and then `allow_always`. When no matching option kind is offered, ACP responds `Cancelled`, so `Default` fails closed.
- **Claude** routes tool permission requests: `AllowAll` allows requests, while `DenyAll` and `Default` deny them with the session permission policy reason.
- **Codex** sets `AskForApproval::Never` for `DenyAll` and `AskForApproval::OnRequest` for `Default`, `AllowAll`, and `Interactive` at thread start and resume, and sets `ApprovalsReviewer::User` on thread start, resume and structured-shot turn start so host `auto_review` configuration cannot widen the client policy. Under `DenyAll` with no explicit `SandboxPolicy`, it also pins a read-only sandbox so a host write sandbox is not inherited; an explicit `SandboxPolicy` maps to Codex's read-only, workspace-write, or danger-full-access sandbox. It answers command-execution, file-change, apply-patch, and exec-command approval requests: `AllowAll` accepts requests, `Interactive` asks the approval handler, and `Default` declines or denies them. Unsupported server requests receive fixed safe responses or errors.
- **Drivers without permission routing** are `dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`. Their `permission_policy` level is unsupported. `AllowAll` is refused on `agentic`, while `DenyAll` and `Default` are accepted. Under `Default`, these drivers preserve the host or SDK default behavior.

### Interactive approvals

Rust `ApprovalRequest { id, kind, title, detail, options }` carries `ApprovalKind`
values `ToolCall`, `CommandExecution`, `FileChange`, `Permissions`, `UserInput`,
and `Other`; each `ApprovalOption` carries `id`, `label`, and `decision`
(`AllowOnce`, `AllowAlways`, `DenyOnce`, `DenyAlways`, `Cancel`, or
`UserInput { text }`). Native Shell projects `ApprovalRequestView`,
`ApprovalOptionView`, `ApprovalDecisionView` (`allow_once`, `allow_always`,
`deny_once`, `deny_always`, `cancel`, `user_input { text }`), and
`ApprovalKindView`. `session.turn(request, onFrame?, onApproval?)` and
`hub.runOnce(runtime, contract, request, onFrame?, onApproval?)` accept the
optional `onApproval` callback, which may return a decision or a Promise of one.
The NSHM bridge pumps approval requests on the engine thread through
`Callback::call_async` while frames continue; a missing callback returns
`CANCELLED` (`approval callback unavailable`) and a callback timeout
(`ContractView.approvalTimeoutMs`, default 300 seconds) returns `TIMEOUT`
(`approval callback timed out`), both fail-closed.

`permissionMode` is an `agentic`-only override. On `pure_reasoning` and
`structured_shot` sessions, `AllowAll`, `Interactive`, `resume`, `instructions`,
`maxTurns`, and non-empty `mcpServers` return `INVALID_INPUT`, while `DenyAll`
and `Default` are accepted.

## Session profiles and support levels

Profile admission uses verified host bindings and each driver's declared profiles.
For a profile-scoped query, probe, or session open, the hub:

1. Resolves the verified binding that owns the requested profile (`UNSUPPORTED` if absent).
2. Resolves a registered driver for that binding's transport by `same_transport` (`UNSUPPORTED` if absent, naming the Cargo feature when the feature is disabled).
3. Requires `driver.supported_profiles()` to contain the profile before any spawn (`UNSUPPORTED` otherwise).

`AgentsHub::supported_profiles(runtime)` returns every driver-admitted profile on a
verified binding in `SessionProfile::ALL` order.

The five core capabilities are `streaming`, `cancel`, `permission_policy`,
`mcp_injection`, and `resume`. PureReasoning and StructuredShot support levels are
separate profile-scoped metadata on `PureReasoningSupport` (`zero_tool_seal` and
`destination_attestation`) and `StructuredShotSupport` (`output_schema`). All support
levels use `CapabilitySupport` values: `Supported`, `NotImplemented`,
`ProtocolUnsupported`, or `Unobserved`. A documentation tier label never changes a
code-level `Supported` value.

`Driver::supported_profiles()` derives admission by default and built-in drivers
override it as follows:

| Profile | Built-in drivers | Purpose |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | Resident multi-turn harness session with optional permission mode, session timeout, and model override. |
| `pure_reasoning` | `omp-rpc` only | Sealed zero-tool, zero-context reasoning turn bound to caller consent. |
| `structured_shot` | `claude`, `codex`, `omp-structured-shot` | Stateless structured task with an output schema, optional model override, and session timeout. |

`omp-rpc` admits only `pure_reasoning`, so an `agentic` open on `omp-rpc` is refused
with `UNSUPPORTED`. `PureReasoningSupport` reports both levels `Supported` for
`omp-rpc` and `ProtocolUnsupported` for every other built-in driver.
`StructuredShotSupport` reports `output_schema` as `Supported` for `claude`, `codex`,
and `omp-structured-shot`, and `ProtocolUnsupported` for every other built-in driver.

**Model selection and overrides**

`ModelSelection` is separate from core capabilities and carries `model_id` plus optional `provider`, `reasoning_effort`, and `service_tier` overrides (`with_provider`, `with_reasoning_effort`, `with_service_tier`):

- `supports_model_selection()` is `true` for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`; `omp-rpc` reports `false`.
- `supports_model_provider()` is `true` for `acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`. A `Some(provider)` override requires it.
- `supports_reasoning_effort()` is `true` for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`. `supports_service_tier()` is `true` for `codex` only. Unsupported overrides return `UNSUPPORTED`; values failing `safe_catalog_name` return `INVALID_INPUT`.
- Both flags are exposed on `ProfileBindingAdaptation` and `ProfileBindingView` as `supports_reasoning_effort` / `supportsReasoningEffort` and `supports_service_tier` / `supportsServiceTier`.
- Provider admission requires the target binding's `supports_model_provider()` (`supportsModelProvider`) and a `safe_catalog_name`-valid string (non-empty bounded ASCII token; no surrounding whitespace, path separators, `..`, `://`, or credential-like segments). Unsafe names return `INVALID_INPUT` and are never rewritten into aliases.
- Catalog membership is not required: the driver adjudicates the requested model/provider pair. Pass a real provider ID (`ProviderInfo.kind == Real` / `ProviderView.kind == "real"`) when you have one.

**In-session model switching (`set_model`)**

`Session::set_model(selection)` switches an open session in place:

- **`acp`:** updates its advertised model config option, accepts `provider` as validated selection metadata without sending it on the wire, rejects `service_tier` with `UNSUPPORTED`, requires an advertised thought-level option for `reasoning_effort`, and refuses during an active turn with `INVALID_INPUT`.
- **`codex`:** stores a mid-session model selection and applies it on the next `turn/start` (refusing during an active turn with `INVALID_INPUT`).
- **`pi-rpc`:** forwards `set_model` with an explicit `provider` (`INVALID_INPUT` when missing), applies `reasoning_effort` via `set_thinking_level`, and rejects `service_tier` with `UNSUPPORTED`.
- **Other built-in drivers:** return `UNSUPPORTED`.

`Session::advertised_models()` and `Session::current_model()` read open-session model data independently of headless `list_models`. `Session::id()` and `Session::capabilities()` expose the opaque `ses_…` handle and measured narrowed capabilities.

**`host_managed` destinations**

- A `host_managed` provider (`ProviderKind::HostManaged` / `"host_managed"`) represents the host account's single managed destination. `ProviderInfo::host_managed` fixes its `id` to `"host_managed"`, sets `is_default: false` and `can_edit: false`, and the sanitizer never picks it as `defaultProvider`.
- Never pass `"host_managed"` as a `ModelSelection.provider` sentinel or fake a provider ID for a `host_managed` destination.
- Supply a real (`kind: "real"`) provider ID when available — for example from a loaded `catalog` or `default_only` catalog when `supports_model_provider()` is `true`. Eligibility is independent of `customizable` and `catalog_available`: read-only `catalog` catalogs (`customizable: false`, such as `codex`) and `default_only` catalogs (`catalog_available: false`, such as `dsh`) supply `provider` when a real provider is selected.
- Omit `provider` when the loaded catalog is `host_managed`-only or marks that provider `host_managed`.
- With no loaded catalog (`session_advertised`, `unavailable`, or a catalog refusal), callers may pass a known typed provider ID for kernel/driver adjudication (the reference Workbench forwards typed provider IDs, including unknown IDs), pass `modelId` alone with `provider` omitted (`None`) under `supportsModelSelection`, or omit `model` entirely to use the runtime default.
- `ModelCatalog.customizable` governs destination `api`/`base_url` customization and real-provider `can_edit`, not `supportsModelSelection` or `provider` admission.

**Profile and catalog queries**

- **Rust:** use profile-scoped `inspect_profile`, `inspect_profile_binding`, `capabilities_for`, `capability_support_for`, `supported_profiles`, `pure_reasoning_support_for`, `structured_shot_support_for`, `probe_for`, `host_auth_status_for`, `host_auth_status_for_binding`, `list_models`, and `run_once`.
- **Native Shell:** use `hub.inspectProfile(runtime, profile)` for one `ProfileBindingView` (including `supportsModelSelection`, `supportsModelProvider`, and `hostAuth`), `hub.probeFor` for `ProbeView`, `hub.runOnce` for one-shot turn + guaranteed close (`RunOnceResultView`), and `hub.listModels(runtime)` for the host catalog.
- **Host catalog binding:** `AgentsHub::list_models` and `hub.listModels` resolve only the verified host catalog binding, never the active execution profile. When discovery has not bound an available catalog, `list_models` rejects with `UNSUPPORTED` and message `model catalog is <tier> (<reason>)` (no `source` detail). Branch on `Adaptation.catalog_tier` / `AdaptationView.catalogTier` and `catalog_reason` / `catalogReason` (or that refusal) rather than retrying blindly: fall back to `session.advertised_models()` / `session.advertisedModels()` on `session_advertised`, or to a `modelId`-only override when `supportsModelSelection` is `true`.
- **`ModelCatalogView`** also exposes `harnessId`, `defaultProvider`, `defaultModel`, and `droppedCount` (the sanitized count of providers and models removed at the kernel boundary, never dropped values). See [supported harnesses](supported-harnesses.md#catalog-recipes-and-availability) for tier classification and catalog schemas.

## Fail-closed PureReasoning

A PureReasoning probe does not fail unconditionally with `CONSENT_MISSING`.
`omp-rpc` runs a prompt-free authentication and catalog probe for
`probe_for(PureReasoning)`.

Every `pure_reasoning` turn requires a consent destination and a non-blank prompt:

- Build consent with `Destination::new(provider, model_id, api, base_url)` and its `with_*` builders, or derive `Some(destination)` from a catalog entry with `Destination::from_model_info(provider, &ModelInfo)`. All four fields must be non-blank and `base_url` must have a `scheme://host` shape. Blank or missing fields refuse with `CONSENT_MISSING`.
- Construct the turn with `PureReasoning::new(destination, prompt, output_schema)`. The prompt can be plain text as long as it is not empty or whitespace-only. A blank prompt returns `INVALID_INPUT`.
- `model` selection overrides are not admitted on `pure_reasoning` sessions and return `INVALID_INPUT`.

Before any prompt byte is written, the 8-step prelude seal checks these conditions in
order and returns the first failing code:

1. Session state is reported (`PRELUDE_STATE_MISSING`).
2. System prompt length is zero (`SEAL_SYSTEM_PROMPT_NOT_EMPTY`).
3. Tool count is zero (`SEAL_TOOLS_NOT_EMPTY`).
4. History message count is zero (`SEAL_HISTORY_NOT_EMPTY`).
5. The session model is reported and readable (`PRELUDE_MODEL_UNREADABLE`).
6. The reported model list contains exactly that one model (`PRELUDE_MODEL_LIST_NOT_PINNED`).
7. Session model provider and ID match consent (`DESTINATION_CHANGED`).
8. Session API and base URL match consent (`UPSTREAM_CHANGED`).

Any mismatch fails closed with zero prompt writes and zero frames. Closing the
session after a refusal still returns a `ReclaimProof`.

## Session options and the single deadline

Rust `SessionOptions` exposes `profile`, `binding`, `permission_mode`,
`approval_handler`, `sandbox_policy`, `instructions`, `max_turns`, `env`, `cwd`,
`timeout`, `model`, `resume`, and `mcp_servers`, with builders
`SessionOptions::new(cwd)`, `with_profile`, `with_binding`, `with_permission_mode`,
`with_approval_handler`, `with_sandbox_policy`, `with_instructions`,
`with_max_turns`, `with_env`, `with_cwd`, `with_timeout`, `with_model`,
`with_resume`, and `with_mcp_servers`.
Native Shell `ContractView` has `profile`, `binding`, `permissionMode`, `cwd`,
`timeoutMs`, `model`, `resume`, `mcpServers`, `sandboxPolicy`, `instructions`,
`maxTurns`, and `env` (`mcp_servers: Option<Vec<McpServerView>>` and
`env: Option<Vec<EnvVarView>>` in the Rust view struct; `EnvVarView` carries
`key` and `value`).

- **Working directory.** `open_session` replaces an empty `options.cwd` with `hub.cwd()` and then canonicalizes it. A missing path or non-directory returns `INVALID_INPUT`.
- **Single turn deadline.** `SessionOptions.timeout` (Native Shell `timeoutMs`) is the only whole-turn deadline. Shared admission and the session timeout wrapper enforce it once for hub calls and direct `Driver::open` calls. Zero or unrepresentable timeouts return `INVALID_INPUT`. Any positive `Duration` is accepted with no fixed upper cap, and Native Shell `timeoutMs` must be positive and representable.
- **StructuredShot timeout.** `StructuredShotTask` and `TurnRequestView` have no per-task deadline field. A `structured_shot` turn uses the session timeout when set and runs without a deadline when unset. Drivers keep only protocol-step budgets for handshake, cancellation, reclaim, and close.
- **Validated open.** `Driver::open` is the public validated open entry. Custom `Driver` implementations call `open_bounded(driver, options, raw)` from inside their `open` implementation to run shared admission and apply the session timeout wrapper.
- **Model override.** `ModelSelection` (built with `ModelSelection::new(model_id)` plus `with_provider`, `with_reasoning_effort`, and `with_service_tier`) is admitted on `agentic` and `structured_shot` and returns `INVALID_INPUT` on `pure_reasoning`. It requires `supports_model_selection()`, and a `Some(provider)` requires `supports_model_provider()`; optional `reasoning_effort`/`service_tier` require `supports_reasoning_effort()`/`supports_service_tier()`. An unsafe value fails `safe_catalog_name` and returns `INVALID_INPUT`, and an unsupported model, provider, effort or tier override returns `UNSUPPORTED` before spawn. Provider overrides do not require a catalog or a customizable catalog: pass a real provider ID when known, never pass `"host_managed"`, and…
- **Model-free reasoning effort.** `SessionOptions.reasoning_effort` (`SessionOptions::with_reasoning_effort(Some(effort))`; Native Shell `ContractView.reasoningEffort`) overrides reasoning effort without selecting a model. It is admitted only on `agentic` and `structured_shot` (`INVALID_INPUT` on `pure_reasoning`), requires `supports_reasoning_effort()` (`UNSUPPORTED` otherwise), and must satisfy `safe_catalog_name` (`INVALID_INPUT` otherwise). Setting both `SessionOptions.reasoning_effort` and `model.reasoning_effort` is rejected with `INVALID_INPUT`.
- **Sandbox policy.** `SessionOptions.sandbox_policy` (Native Shell `ContractView.sandboxPolicy`, `SandboxPolicyView` values `host_default`, `read_only`, `workspace_write`, `full_access`) defaults to `HostDefault`, which leaves the host configuration untouched. Drivers map an explicit policy honestly onto native sandbox controls or refuse when they cannot enforce it; Codex maps `ReadOnly`, `WorkspaceWrite`, and `FullAccess` to its read-only, workspace-write, and danger-full-access sandboxes.
- **Agentic instructions and turn bound.** `SessionOptions.instructions` (Native Shell `ContractView.instructions`) and `SessionOptions.max_turns` (Native Shell `ContractView.maxTurns`, a positive integer) are admitted only on `agentic` sessions and return `INVALID_INPUT` on non-agentic profiles. Turn-level `TurnRequestView.instructions` stays reserved for `pure_reasoning` and `structured_shot`.
- **Environment overlay.** `SessionOptions.env` (Native Shell `ContractView.env`, `EnvVarView { key, value }`) overlays additional `(key, value)` environment variables on the inherited caller environment for the session and is admitted on any profile (admission does not restrict `env` to `agentic`; only `AllowAll`, `Interactive`, `instructions`, `max_turns`, `resume`, and `mcp_servers` are agentic-only); values are redacted from `Debug` output and never cross back through views or refusals. A driver accepts an overlay only when `supports_session_env()` is `true` (`acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc`); `omp-structured-shot` applies `SessionOptions.env` to every fresh `omp --mode json` process it spawns. Native Shell exposes this as `ProfileBindingView.supportsSessionEnv`. `McpServerView` and `McpTransport::Http`/`Sse` also accept `headerEnvKeys`/`header_env_keys` naming hub-process environment variables sent as HTTP headers at spawn (`_` becomes `-`), carrying names only.
- **Failure channel and outcomes.** A turn that exceeds its bound is cancelled and reclaimed, then returns `TIMEOUT`. Failures arrive as `Result::Err(Refused)` in Rust and as a rejected Promise carrying `error.code` and `error.message` in Native Shell. Successful turns return `TurnOutcome { stop, usage }` with `StopReason` values `EndTurn`, `MaxTurns`, or `Cancelled` and optional `Usage { input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, cost_usd, context_window_used, context_window_size }`. Native Shell `TurnOutcomeView` exposes `stop.reason` and optional `usage` (`UsageView` with `inputTokens`, `outputTokens`, `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`, `contextWindowUsed`, `contextWindowSize`).

For the Codex catalog recipe, `codex_model_list` calls `modelProvider/list` after
`initialize` and then paginated `model/list` for default and additional configured
providers. A `-32601` response falls back once to `config/read`, using
`config.model_provider` or `openai`. Provider IDs always come from the host.

## Discovery and executable trust

- **Pure-Rust `PATH` scan.** `Discovery::run`, `hub.discover(&env)`, and `hub.discover_default()` scan the merged caller `PATH` (or `ProbeEnv.env["PATH"]` when you supply one) without spawning a shell. Heuristic `PathEnrichment` directories are appended after the caller's `PATH`, while explicit `extra_dirs` are prepended before it. Candidates include `/usr/local/bin` and `/usr/local/sbin` on Linux and macOS, home-managed tool directories, `VOLTA_HOME` or `NVM_DIR` paths, Nix profile directories (`~/.nix-profile/bin`, `~/.local/state/nix/profile/bin`, `/etc/profiles/per-user/$USER/bin`, `/nix/var/nix/profiles/default/bin`, `/run/current-system/sw/bin`), and on macOS `/etc/paths` plus sorted `/etc/paths.d/*` entries. On Windows, bare command names are resolved through case-insensitive `PATHEXT` extensions (`.exe` first; default `.COM;.EXE;.BAT;.CMD`), and `.cmd`/`.bat` candidates are invoked through a validated batch path that rejects `cmd.exe` metacharacters and quoting hazards with `INVALID_INPUT` without echoing argv. `DiscoveryOptions` (`login_shell`, `extra_dirs`) and `AgentsHub::discover_with_options` (NSHM `hub.discover({ loginShell?, extraDirs? })`) carry explicit overrides; `ProbeEnv::current()` captures process identity, `HOME`, `SHELL`, and discovery variables.
- **Login-shell opt-in.** `Discovery::run_with_login_shell(&manifest, &env, hub.registry())` probes `zsh`, `bash`, and `fish` with `/bin/sh` fallback under the real `HOME` of the invoking user. It quotes paths and uses fish `set -gx PATH` syntax. It does not probe PowerShell or `cmd`.
- **Executable trust.** Before issuing a runtime handle, discovery verifies each candidate's canonical identity, owner and permission trust, and bounded shebang chain. Chains allow at most four files and 4096-byte shebang lines, trim `\r` from CRLF lines, and require an absolute interpreter path. World-writable mode `0o002` files are rejected, while a user-private-group `0o020` file is not treated as world-writable. On Windows, trust validates the candidate's NTFS owner and DACL instead: the owner must be the current user, `SYSTEM`, `Administrators`, or `TrustedInstaller`, and write-capable ACEs may name only those trusted SIDs; one canonical file is verified without following shebang lines. Trust is revalidated before launch. Failures return `UNTRUSTED_FILE` and appear in the `untrusted` bucket; `Discovered::trust_failure_reason()` returns `Option<TrustFailureReason>`. Native Shell `DiscoveryFailureView.trustReason` is filled for `untrustedReasons` (all 16 literals) and `null` for `probeFailedReasons`. See the [16-reason troubleshooting table](quickstart-rust.md#troubleshooting) for user-facing diagnosis and fix copy.
- **Sealed launch arguments.** Each driver owns its sealed arguments and composes launch arguments once as `sealed_args ++ binding_extra_args`. Admission rejects a binding extra that names a sealed option in `--flag value` or `--flag=value` form with `INVALID_INPUT`. A driver without passthrough support refuses extras with `UNSUPPORTED`. This protects seals such as `pi-rpc` `--mode rpc --no-session`, DSH `--profile sdk`, and the headless `omp` flags.

### Production and development boundaries

Production drivers contain no loopback base-URL inference, isolated-`HOME` rewriting,
synthetic `models.yml` generation, test-only catalog sources, or
`debug_assertions`-gated behavior. Local inference servers are ordinary
host-configured destinations reached through your environment and host
configuration. Driver processes inherit your host `HOME`. The
`omp-structured-shot` per-turn `TurnGuard` directory is private (`0700`) and holds
only its `schema.json` and `overlay.yml` (`0600`) plus the probe working directory.

Development Mock, loopback, and fixture behavior lives in the non-published
`crates/agents-hub-dev` crate (`publish = false`) and uses only public kernel
extension points. Its `supervise` module re-includes the kernel's
`supervise/{reclaim,request,spawn,tree}.rs` (and `win32_job.rs` on Windows)
sources through `#[path]` attributes so development fixtures compile the same
reclaim implementation rather than a copy. The workbench's
`apps/workbench/scripts/loopback-server.ts` helper
binds `127.0.0.1` only and is not linked into any published crate. Debug and release
builds of a production driver therefore behave the same.

## Refusal code cheat sheet

`Refusal::ALL` exposes 29 codes in wire order. `Refusal::recovery_class()` returns one of four `RecoveryClass` values (`retry`, `caller_action`, `external_action`, `permanent`) and `Refusal::is_retryable()` is `true` only for `retry`. Native Shell exposes the same classification through `AgentsHub.refusalRecoveryClass(error)`, `AgentsHub.refusalRetryable(error)`, and `AgentsHub.refusalTrustReason(error)`; non-refusal inputs are non-retryable and `permanent`.

**`promptDispatched` has two phases.** Preflight refusals happen before any prompt bytes are written or sent (`promptDispatched == false`): discovery, admission, seal, spawn, and pre-send validation. Turn refusals happen after dispatch (`promptDispatched == true`); side effects may already have happened, so do not blindly retry a turn refusal until you know which side effects occurred. The phase is not derivable from the refusal code alone: read `promptDispatched` from the actual refusal value at the call site. A code can surface with either value depending on when it occurs (some driver-created inner refusals are stamped at the turn boundary, while other call sites vary).

| # | Code | `RecoveryClass` | `is_retryable` | Phase / `promptDispatched` semantics |
|---|---|---|---|---|
| 1 | `NOT_INSTALLED` | `ExternalAction` | false | Preflight (`false`): runtime executable is not installed. |
| 2 | `PROBE_FAILED` | `Retry` | true | Preflight (`false`): probe handshake failed; retry after cold start. |
| 3 | `HOST_AUTH_UNAVAILABLE` | `ExternalAction` | false | Preflight (`false`) on probe/open, or Turn (`true`) when a driver classifies an auth failure after prompt dispatch. Host must authenticate. |
| 4 | `UNTRUSTED_FILE` | `ExternalAction` | false | Preflight (`false`): executable failed trust checks. |
| 5 | `UNKNOWN_RUNTIME` | `Permanent` | false | Preflight (`false`): unissued/unknown runtime handle. |
| 6 | `UNSUPPORTED` | `Permanent` | false | Preflight (`false`): profile/capability/feature not supported. |
| 7 | `CAPABILITY_UNPROVEN` | `Permanent` | false | Preflight (`false`): required capability not proven. |
| 8 | `CONSENT_MISSING` | `CallerAction` | false | Preflight (`false`): consent destination incomplete. |
| 9 | `PRELUDE_STATE_MISSING` | `CallerAction` | false | Preflight (`false`): seal step 1, session state missing. |
| 10 | `SEAL_SYSTEM_PROMPT_NOT_EMPTY` | `CallerAction` | false | Preflight (`false`): seal step 2, system prompt non-empty. |
| 11 | `SEAL_TOOLS_NOT_EMPTY` | `CallerAction` | false | Preflight (`false`): seal step 3, tool surface non-empty. |
| 12 | `SEAL_HISTORY_NOT_EMPTY` | `CallerAction` | false | Preflight (`false`): seal step 4, history non-empty. |
| 13 | `PRELUDE_MODEL_UNREADABLE` | `Retry` | true | Preflight (`false`): seal step 5, model unreadable. |
| 14 | `PRELUDE_MODEL_LIST_NOT_PINNED` | `CallerAction` | false | Preflight (`false`): seal step 6, model list not pinned. |
| 15 | `DESTINATION_CHANGED` | `CallerAction` | false | Preflight (`false`): seal step 7, provider/model mismatch. |
| 16 | `UPSTREAM_CHANGED` | `CallerAction` | false | Preflight (`false`): seal step 8, API/base URL mismatch. |
| 17 | `SPAWN_FAILED` | `Retry` | true | Preflight (`false`): runtime process failed to start. |
| 18 | `PROTOCOL_ERROR` | `Retry` | true | Preflight (`false`) or Turn (`true` after prompt write/send): harness protocol failure or turn frame guard exceeded. |
| 19 | `TIMEOUT` | `Retry` | true | Preflight (`false`) or Turn (`true`): deadline elapsed; retry may repeat side effects when `promptDispatched`. |
| 20 | `CANCELLED` | `Retry` | true | Preflight (`false`) or Turn (`true`): cooperative or timeout cancel settled the operation. |
| 21 | `DESCENDANTS_ALIVE` | `Retry` | true | Close/reclaim (`false` unless turn dispatched): descendants survived reclaim. |
| 22 | `RECLAIM_UNVERIFIED` | `Retry` | true | Close/reclaim (`false` unless turn dispatched): reclaim could not be proven. |
| 23 | `INVALID_INPUT` | `CallerAction` | false | Preflight (`false`) for invalid options/request/contract, or Turn (`true`) when returned after dispatch (e.g. cancel cleanup). |
| 24 | `HANDLE_CLOSED` | `Permanent` | false | Preflight (`false`) for an already-closed handle, or Turn (`true`) when closed during an active turn or cancel. |
| 25 | `INTERNAL` | `Retry` | true | Preflight (`false`) or Turn (`true`): internal kernel error; may be transient. |
| 26 | `RATE_LIMITED` | `Retry` | true | Usually Turn (`true`); can be preflight (`false`) from a pre-send upstream error. Wait/backoff when retried. |
| 27 | `QUOTA_EXCEEDED` | `ExternalAction` | false | Usually Turn (`true`); quota must reset or be raised. |
| 28 | `MODEL_NOT_FOUND` | `CallerAction` | false | Usually Turn (`true`); select a model available at the destination. |
| 29 | `CONTEXT_OVERFLOW` | `CallerAction` | false | Usually Turn (`true`); shrink history/prompt before retrying. |

## Portable `structured_shot` schema and `FrameView` privacy

`StructuredShotTask::new(prompt, output_schema)` accepts a JSON Schema value. Keep schemas inside the portable strict-object subset accepted by `claude`, `codex`, and `omp-structured-shot`:

- top-level `type: "object"` and `additionalProperties: false`;
- every declared property listed in `required`;
- nullable fields as `["<type>", "null"]`, not union or keyword tricks;
- no `oneOf` + `const` discriminator idioms.

Example portable schema:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "type": "object",
  "additionalProperties": false,
  "required": ["answer", "note"],
  "properties": {
    "answer": { "type": "integer" },
    "note": { "type": ["string", "null"] }
  }
}
```

Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. There are no per-keyword schema dialect capability flags, so other keywords or discriminator patterns may be rejected by a host.

Native Shell `FrameView` variants are `text { seq, delta }`, `thought { seq, delta }`, `tool_call { seq, id, name, input }`, `tool_call_update { seq, id, output, status?, isError?, exitCode?, diff? }`, `status { seq, message }`, and `plan { seq, text }`. `seq` is monotonic per turn. Rust `TurnFrame` carries the same payloads without `seq`.

Frames are payload-faithful and not semantically redacted by the boundary. Before display, telemetry, or persistence, filter or redact as your threat model requires:

- `thought` frames contain model reasoning deltas; omit or redact them when reasoning must not be retained or exported.
- `plan` frames contain bounded plan/status text that can include internal step descriptions and file/tool names.
- `tool_call` / `tool_call_update` metadata (tool names, structured input, output, exit codes, diffs) can include filesystem paths, command lines, and credentials captured from output; redact before storing or sending off-box.
- `status` messages are the fixed vocabulary `starting`, `running`, `cancelling`, `completed`, `failed` and are safe to log as state transitions.

## Frames, payload fidelity and the opaque boundary

- **Frame stream.** `Session::turn(&self, request, sink)` streams ordered `TurnFrame` values: `Text { delta }`, `Thought { delta }`, `ToolCall { id, name, input }`, `ToolCallUpdate { id, output, status, is_error, exit_code, diff }`, `Status { message }`, and `Plan { text }`. `status` is an optional `ToolCallStatus` (`Pending`, `Running`, `Completed`, `Failed`); `is_error`, `exit_code`, and `diff` are optional structured details. `FrameSink` requires `Send` and is implemented for `()`, `Vec<TurnFrame>`, `FnMut(TurnFrame) -> Result<(), Refused> + Send`, `Mutex<Vec<TurnFrame>>`, and `Arc<Mutex<Vec<TurnFrame>>>`. Native Shell `session.turn(request, onFrame?, onApproval?)` takes optional frame and approval callbacks and delivers frames in order with a per-turn monotonic `seq`.
- **Payload fidelity.** Model text, thought text, structured-shot data, tool names, and tool inputs and outputs pass through faithfully. The Native Shell mapper validates opaque metadata and tool-name character sets, but it does not rewrite model text or tool paths. A valid JSON escape, `api_key` text, or a large text payload is not converted into a failed status. Frames are never silently truncated or rewritten: one explicit per-turn memory guard (`MAX_BYTES_PER_TURN = 64 MiB`) returns a clear `PROTOCOL_ERROR` refusal when exceeded, and `Plan` text is bounded only to the 64 KiB metadata byte limit.
- **CLI/serve redaction boundary.** The standalone `agents-hub` binary (`run --json`, human tool output, and every `serve` stdout payload including frames and approvals) applies a separate redaction pass before writing stdio: host paths become `<path>`, the process home becomes `<home>`, and secret patterns or sensitive environment values become `<redacted>`. Interactive approvals fail closed on timeout, error, EOF, and shutdown. See [CLI security notes](cli.md#security-and-sanitization).
- **Turn requests.**
  - Rust `TurnRequest` is `#[non_exhaustive]` with `Agentic { prompt }`, `Multimodal { content: Vec<ContentBlock> }`, `PureReasoning(PureReasoning)`, and `StructuredShot(StructuredShotTask)` variants. Build plain or multimodal agentic requests with `TurnRequest::agentic(prompt)` or `TurnRequest::multimodal(blocks)`. `ContentBlock` is `Text { text }`, `ImageBase64 { media_type, data }`, `ImagePath { path }`, or `FileRef { path, mime_type }`.
  - Build a StructuredShot request with `StructuredShotTask::new(prompt, output_schema)` and `with_prompt`, `with_output_schema`, or `with_instructions`.
  - Native Shell `TurnRequestView` carries required `prompt` and optional `profile`, `consent`, `outputSchema`, `instructions`, and `attachments` (`ContentBlockView[]`: `{ type: "text", text }`, `{ type: "image_base64", mediaType, data }`, `{ type: "image_path", path }`, `{ type: "file_ref", path, mimeType? }`).
  - Omitted `profile` means the session's bound profile; a conflicting profile returns `INVALID_INPUT`. `profile: "pure_reasoning"` requires `consent`, and `structured_shot` requires `outputSchema`. Non-empty `attachments` are accepted on `agentic` turns only (mapped to `TurnRequest::Multimodal`) and return `INVALID_INPUT` on non-agentic profiles.
  - Optional `instructions` applies to `pure_reasoning` and `structured_shot` turns and returns `INVALID_INPUT` on `agentic`. On `structured_shot`, `omp-structured-shot` and `claude` pass it as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions`. On `pure_reasoning`, omitted `instructions` sends an empty wire string; the eight-step prelude seal is unchanged.
  - Codex maps JSON-RPC `-32602` structured-schema rejections to `INVALID_INPUT`. Portable schemas use the strict-object subset: `type: "object"`, `additionalProperties: false`, all declared properties in `required`, nullable `["<type>", "null"]`, and no `oneOf` + `const`.
- **Opaque boundary.** Native Shell exposes only the `AgentsHub` and `Session` classes plus opaque `RuntimeView { handle, entry }` values. Manifests and views reject fields such as `command`, `shell`, `path`, `exec`, `spawn`, `environ`, `credential`, and `pid`. Runtime tokens are lowercase 32-hex strings with an `rt_` prefix, minted by the kernel registry. An unissued handle returns `UNKNOWN_RUNTIME`.
- **Refusals.** `Refusal` is a `SCREAMING_SNAKE_CASE` enum exposed as Native Shell `RefusalCode` (including `HANDLE_CLOSED`). `Refused { code, message, source, prompt_dispatched }` pairs a stable code with sanitized caller-facing detail and records whether prompt bytes had already been written or sent (`promptDispatched` on Native Shell `RefusalView`); preflight, admission, seal and spawn refusals are `false`. `Refusal` also carries actionable upstream codes `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, and `CONTEXT_OVERFLOW`, classified from a bounded (`MAX_UPSTREAM_RAW_CHARS = 1024`) sanitized upstream error summary without echoing raw text. `Refusal::ALL`, `Refusal::as_str`, `Refusal::parse`, and `AgentsHub.refusalCodes()` expose the full vocabulary.
- **Tolerant refusal parsing.** `AgentsHub.parseRefusal(error)` (and the module-level `parseRefusal`) reads `{ code, message, promptDispatched }` from a thrown value without throwing. It returns `null` for plain JavaScript `Error` objects, non-objects, missing or non-string `code` or `message` fields, and unknown refusal codes, and defaults `promptDispatched` to `false` when absent.

## Supervision, cancellation and reclaim

Driver child processes run in supervised process groups on Unix and in a Win32
Job Object on Windows. `cancel()` is cooperative, and a turn timeout or session
close runs a bounded termination ladder with `SIGKILL` escalation when needed.
Cancelling an idle session or cancelling the same turn twice returns
`INVALID_INPUT` consistently across all drivers, including ACP. On Windows the
job is terminated (`TerminateJobObject`) and the reclaim proof
reports real observations from the job's PID list. On Unix, reclaim is
process-group scoped: a descendant that calls `setsid()` leaves the supervised
process group and is not observed or signalled by the group-scoped ladder.

- `session.close().await` returns `ReclaimProof` (Native Shell `ReclaimProofView`). Inspect `reason`, `leader_exit`, `tree_exit`, `abort`, `cleanup`, and `class()` instead of assuming cleanup succeeded. `Cleanup` is `Done`, `Failed`, or `NotNeeded` (`not_needed` when a lazy driver never spawned a process, which still classifies as `Reclaimed`). `class()` returns `Reclaimed`, `Cancelled`, `Timeout`, `DescendantsAlive`, or `Unverified`.
- `Session.id()` and `Session.capabilities()` expose the opaque session handle and measured narrowed capabilities; disposed hub or session calls reject with `HANDLE_CLOSED`. Native Shell `FrameView` includes `"plan"` (`seq`, payload-faithful `text` bounded only to the metadata byte limit) and structured `tool_call_update` fields (`status`, `isError`, `exitCode`, `diff`).
- A synchronous `Drop` safety net on `ProcessTree` and `TreeGuard` sends `killpg(pgid, SIGKILL)` (or the platform equivalent) when a tree was not reclaimed. It covers early returns, panics, and JavaScript disposal paths, and it never replaces the explicit proof.
- Every close, cancel, and timeout path evaluates the reclaim proof. If a turn fails and reclaim also fails, both are reported.

Always await close and check the returned proof. A failed or unverified proof is a
signal to handle remaining descendants rather than a successful cleanup.

## Verification tiers and limitations

Verification evidence is tiered in [supported harnesses](supported-harnesses.md#verification-tiers)
for all 26 manifest hosts: **7 Live-verified Full Turn** (`agy`, `qodercli`, `kimi`,
`pi`, `dsh` both bindings, `cursor-agent`, `omp` `acp`), **2 Tier-2 loopback
baseline** (`codex`, `opencode`), **1 SDK-supported (`claude-codes`)** (`claude`), and
**16 Unverified community ACP claims** (`hermes`, `devin`, `grok`, `qwen`, `copilot`,
`amp`, `kiro-cli`, `kilo`, `vibe-acp`, `codebuddy`, `goose`, `gemini`, `mastracode`,
`muse`, `command-code`, `prime-agent`). The dated `2026-12-30` live evidence is single local
host; it covers discovery/trust, Tier-1, `list_models`, and clean reclaim for the nine
installed non-`claude` hosts and their 12 tested host/binding runs. `codex` and
`opencode` passed Tier-1 and Tier-2 loopback while their live real-model turns timed out
with zero frames; `omp`'s `pure_reasoning` loopback carries an advisory cancel latency
and `omp`'s `structured_shot` generic-loopback fixture lacks the `yield` tool call.
`claude` remains SDK-supported via `claude-codes` and the 16 community ACP claims remain
unverified; conformance Tier-2 is implemented only for `omp`, `codex`, and `opencode`.
Absent binaries, dry-run rows, and `unsupported` results never count
as passes; CI does not execute real harness binaries. Dated installed-host records
live in [CHANGELOG.md](../CHANGELOG.md). Platform, packaging, and known limitations are
maintained in [hosts and platforms](hosts-and-platforms.md#known-limitations-and-roadmap).
