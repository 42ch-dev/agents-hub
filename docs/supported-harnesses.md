# Supported harnesses

The built-in manifest `crates/agents-hub/harnesses.json` (schema version 2) declares
26 hosts and 29 execution-profile bindings across `acp`, `native_sdk`, `rpc`, and
`headless` transports. Twenty-three bindings use `acp`, three use `native_sdk`
(`claude`, `codex`, and `dsh`), two use `rpc` (`omp-rpc` and `pi-rpc`), and one uses
`headless` (`omp-structured-shot`, **Experimental**).

A manifest entry is a declaration. It does not mean the harness executable is
installed, adapted, or verified against a real binary on your machine.

## Credentials and environment

Driver children inherit your caller environment unchanged, and the kernel handles no
provider secrets. Read the [credentials and process environment
policy](concepts-and-security.md#credentials-and-process-environment) for the
authoritative rules on `nsh.json`, host authentication status, two-tier auth
classification, and `HOST_AUTH_UNAVAILABLE` refusals.

Permission modes also follow one policy across all harnesses. See
[permission modes](concepts-and-security.md#permission-modes) for `DenyAll`,
`AllowAll`, `Default`, and `Interactive`, and for which drivers route permission requests.

## Transport kinds

- **`acp`:** Agent Client Protocol over stdio. The driver appends binding `args` to the executable invocation.
- **`native_sdk`:** in-process SDK adapters for `claude`, `codex`, and `dsh`.
- **`rpc`:** versioned JSONL RPC protocols. `omp-rpc` runs `omp --mode rpc`, and `pi-rpc` runs `pi --mode rpc --no-session`. Those flags are sealed, and binding `args` are appended extras.
- **`headless`:** one-process structured-output protocols. `omp-headless` runs `omp --mode json` with strict schema output and per-turn isolated state. Its flags are driver-owned and sealed, and binding `args` are appended extras.

### Manifest bindings and sealed arguments

Each host entry declares an ordered `bindings: Vec<ProfileBinding>` list. A
`ProfileBinding { id, profiles, transport }` maps one transport recipe to one or more
profiles. An optional `catalog: Option<CatalogBinding>`
(`{ binding, source, recipes? }`) names one binding on the same host for model
catalog queries and may declare ordered `recipes: Vec<CliRecipe>` entries where the
source permits them (`args`, `parser`, `provider_kind` (`real` default or
`host_managed`), and optional lowercased `auth_error_markers`).

Manifest validation requires:

- `version == 2` and at least one binding per host.
- Non-empty, unique binding IDs per host.
- Non-empty profile lists with no duplicate profile within a single binding. Duplicate profiles across different bindings on the same host are allowed and resolved in manifest order.
- A `catalog.binding` value that names a binding on the same host.
- Catalog recipe rules: `cli_recipe` requires a non-empty `recipes` list (`cli_recipe requires at least one recipe`), and `kimi_provider_list` and `opencode_models` reject non-empty `recipes` (`<source> does not accept declarative recipes`). Declarative fallback `recipes` belong on `cli_recipe` or on driver sources that declare them (such as `pi` `pi_rpc_available_models`).

Drivers compose launch arguments once as `sealed_args ++ binding_extra_args`.
Admission rejects an extra argument that redefines a sealed option in `--flag value`
or `--flag=value` form with `INVALID_INPUT`. A driver without passthrough support
refuses extras with `UNSUPPORTED`.

### Discovery handles

Discovery scans your merged `PATH` in pure Rust with cross-platform `PathEnrichment`.
Heuristic directories are appended after the caller's `PATH` while explicit
`extra_dirs` are prepended before it; heuristic candidates include Nix profile
directories (`~/.nix-profile/bin`, `~/.local/state/nix/profile/bin`,
`/etc/profiles/per-user/$USER/bin`, `/nix/var/nix/profiles/default/bin`,
`/run/current-system/sw/bin`) and, on macOS, `/etc/paths` plus sorted
`/etc/paths.d/*` entries. `DiscoveryOptions` (`login_shell`, `extra_dirs`) carries
`::new()`, `with_login_shell(bool)` and `with_extra_dirs(Vec<PathBuf>)` for
`AgentsHub::discover_with_options` (and `hub.discover_with_options(options)`);
`Discovery::run_with_login_shell` is the explicit direct-manifest login-shell
entry point. The default remains a pure-Rust scan with no extra directories, and
a login-shell probe that runs the user shell under the real `HOME` is available
only as an explicit opt-in. On Windows, bare command names resolve through
case-insensitive `PATHEXT` extensions (`.exe` first; default `.COM;.EXE;.BAT;.CMD`),
and `.cmd`/`.bat` programs are invoked through a validated batch path that rejects
`cmd.exe` metacharacters and quoting hazards with `INVALID_INPUT` without echoing
argv. Discovery verifies one executable
trust chain per host and issues one opaque runtime handle per verified host. The
handle carries the host's ordered profile bindings and resolved catalog binding.
A verified handle proves discovery and trust, not capability or conformance.

## Built-in harnesses

| ID | Command | Aliases | Bindings | Catalog |
|---|---|---|---|---|
| `claude` | `claude` | `claude-code` | `agentic`: `agentic`, `structured_shot` → `native_sdk` (`claude`) | — |
| `codex` | `codex` | — | `agentic`: `agentic`, `structured_shot` → `native_sdk` (`codex`) | `agentic` → `codex_model_list` |
| `dsh` | `dsh` | — | `agentic`: `agentic` → `native_sdk` (`dsh`); `acp`: `agentic` → `acp` args `--profile acp` | `agentic` → `dsh_dump_config` |
| `omp` | `omp` | `oh-my-pi` | `acp`: `agentic` → `acp` args `--mode acp`; `pure_reasoning`: `pure_reasoning` → `rpc` (`omp-rpc`); `structured_shot`: `structured_shot` → `headless` (`omp-headless`) | `pure_reasoning` → `omp_rpc_available_models` |
| `hermes` | `hermes` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `devin` | `devin` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `opencode` | `opencode` | `opencode-v2` | `agentic`: `agentic` → `acp` args `acp` | `agentic` → `opencode_models` |
| `grok` | `grok` | — | `agentic`: `agentic` → `acp` args `agent stdio` | — |
| `kimi` | `kimi` | `kimi-code`, `kimicodecli` | `agentic`: `agentic` → `acp` args `acp` | `agentic` → `kimi_provider_list` |
| `cursor-agent` | `cursor-agent` | — | `agentic`: `agentic` → `acp` args `acp` | `agentic` → `cli_recipe` |
| `qwen` | `qwen` | `qwen-code` | `agentic`: `agentic` → `acp` args `--acp --experimental-skills` | — |
| `qodercli` | `qodercli` | — | `agentic`: `agentic` → `acp` args `--acp` | `agentic` → `cli_recipe` |
| `copilot` | `copilot` | `github-copilot` | `agentic`: `agentic` → `acp` args `--acp` | — |
| `amp` | `amp` | `amp-acp` | `agentic`: `agentic` → `acp` args `acp` | — |
| `kiro-cli` | `kiro-cli` | `kiro` | `agentic`: `agentic` → `acp` args `acp` | — |
| `kilo` | `kilo` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `vibe-acp` | `vibe-acp` | `vibe`, `mistral-vibe` | `agentic`: `agentic` → `acp` args `acp` | — |
| `agy` | `agy` | `antigravity` | `agentic`: `agentic` → `acp` args `acp --process-per-session` | `agentic` → `cli_recipe` |
| `codebuddy` | `codebuddy` | `codebuddy-code` | `agentic`: `agentic` → `acp` args `--acp` | — |
| `pi` | `pi` | — | `agentic`: `agentic` → `rpc` (`pi-rpc`) | `agentic` → `pi_rpc_available_models` |
| `goose` | `goose` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `gemini` | `gemini` | — | `agentic`: `agentic` → `acp` args `--acp` | — |
| `mastracode` | `mastracode` | — | `agentic`: `agentic` → `acp` args `--acp` | — |
| `muse` | `muse` | `muse-code` | `agentic`: `agentic` → `acp` args `acp` | — |
| `command-code` | `command-code` | `cmdc`, `commandcode` | `agentic`: `agentic` → `acp` args `acp` | — |
| `prime-agent` | `prime-agent` | `prime` | `agentic`: `agentic` → `acp` args `--mode acp --no-session` | — |

### `omp` bindings and limits

- The `omp` host declares three bindings: `acp` for `agentic`, `omp-rpc` over `rpc` for `pure_reasoning`, and `omp-headless` over `headless` for `structured_shot`. Its host catalog is `omp_rpc_available_models` on the `pure_reasoning` binding. Discovery verifies `omp` once and returns one runtime handle serving all three bindings.
- `omp-structured-shot` is **Experimental**. It admits only `structured_shot` and supports `--model` selection with a no-fallback overlay and multi-`agent_end` retry recovery. Its code-level `output_schema` support is `Supported`, and the Experimental label adds no support level.
- Each `omp-structured-shot` turn spawns a fresh `omp --mode json` process. It uses the ambient host `HOME`, strict schema output, a private `0700` `TurnGuard` directory holding only `0600` `schema.json` and `0600` `overlay.yml` plus the probe `cwd`, and a no-fallback config overlay. Only an outer `result.details.status` of `"success"` with terminal `details.data` completes a turn. That data is returned verbatim.
- Missing or non-terminal data, `aborted`, malformed status, `isError: true`, and exit `4` without a valid yield map to sanitized `PROTOCOL_ERROR` refusals. Exit `2` maps to `INVALID_INPUT`, and exits `1`, `3`, and `4` map to `PROTOCOL_ERROR`. The prompt goes only to stdin, and stderr is sanitized.
- `omp --mode acp` completes a promptless ACP v1 `initialize` handshake with `loadSession` and HTTP and SSE MCP capabilities. ACP v1 has no stable model listing, so this binding exposes no model catalog.
- `omp --mode acp` persists session artifacts under `<HOME>/.omp` even with `--no-session`. It ignores `-p`, `-c`, `-r`, and `--model`. `--session-dir` moves only the JSONL file, while logs and databases stay under `<HOME>/.omp`.
- The host catalog runs `get_available_models` through the `omp-rpc` binding with ambient `HOME`, an offline `--config` overlay, a catalog timeout, bounded drained stderr, and no prompt. `omp-rpc` is sealed with `--no-session --no-tools` and supports `zero_tool_seal`, `destination_attestation`, and `get_available_models`.
- When `omp --mode rpc` exits before emitting `ready` with `No default model selected` in the stderr tail, `OmpRpcDriver::list_models` returns a sanitized `PROBE_FAILED` with a bounded stderr byte count and no echoed paths or secrets. Other protocol or framing failures remain `PROTOCOL_ERROR`.

## Runtime manifest and discovery queries

Manifest and input types are public constructible data. `Manifest`, `Entry`,
`ProfileBinding`, and `CatalogBinding` expose constructors or public fields, and
`Destination`, `ModelSelection`, `StructuredShotTask`, `AcpAgentSpec`,
`ClientInfo`, `McpServer`, `ProbeEnv`, and `SessionOptions` provide `::new()` and
`with_*()` builders.

- **Manifest model.** `AgentsHub::manifest()` returns `Manifest { version: 2, entries: Vec<Entry> }`. Each `Entry` has `id`, optional `display_name`, optional `command`, `aliases`, ordered `bindings`, and optional `catalog`; the former dead `probe` field is removed. `Entry::over` layers `display_name` and `command` when set, replaces non-empty `aliases` and `bindings`, and inherits absent `bindings` and `catalog` fields when IDs match.
- **Verified runtime.** `VerifiedRuntime` exposes `binding_for_profile(profile)` and `catalog_binding()`, and provides `verify(entry_id, bindings, catalog, path)` and `with_launch(client_info)` for a custom ACP client identity.
- **Rust hub methods.** `AgentsHub` provides `discover`, `discover_default`, `discover_with_options`, `register_acp_agent`, `inspect_profile`, `inspect_profile_binding`, `capabilities_for`, `capability_support_for`, `supported_profiles`, `pure_reasoning_support_for`, `structured_shot_support_for`, `probe_for`, `probe_for_binding`, `host_auth_status_for`, `host_auth_status_for_binding`, `list_models`, `open_session`, and `run_once`. Custom drivers can be supplied with `with_drivers` or `register_driver`. `Session` exposes `id()`, `capabilities()`, `resume_token()`, `steer(prompt)`, `advertised_models()`, `current_model()`, `set_model(selection)`, `cancel()`, `turn()`, and `close()`.
- **Profile resolution.** A profile-scoped query or `open_session` resolves the verified binding owning that profile (in manifest order when omitted; `UNSUPPORTED` when absent). An explicit `binding` that is blank, unknown, or does not own the profile returns `INVALID_INPUT`. It then resolves a registered driver for the binding transport by `same_transport` (`UNSUPPORTED` with a feature hint when unregistered) and checks `driver.supported_profiles()` (`UNSUPPORTED` when not admitted).
- **Probe and support queries.** `probe_for` returns `ProbeReport` with `host_auth` and records observed host-auth evidence per binding; `probe_for_binding(runtime, binding_id, profile)` selects the named binding and records `host_auth` for that binding (blank, unknown or wrong-profile binding ids return `INVALID_INPUT`). `supported_profiles(runtime)` returns driver-admitted profiles in `SessionProfile::ALL` order. `open_session` defaults an empty `cwd` to `hub.cwd()` and runs shared admission before `driver.open`.
  - Built-in probe `host_auth` facts: `omp-rpc` probes report `Unobserved`. `codex` probes read `account/read` and report `Ready` (account present), `Unavailable` (auth required, surfaced as a `HOST_AUTH_UNAVAILABLE` refusal and recorded as `Unavailable`), or `Unobserved` (no auth required or `account/read` unsupported); HTTP `401`/`403` or `unauthorized` errors map to `HOST_AUTH_UNAVAILABLE`. `dsh` probes report `Unobserved`, as do `acp`, `claude`, `pi-rpc`, and `omp-structured-shot` probes.
- **Catalog resolution.** `list_models(runtime)` resolves only the verified host catalog binding, never the active execution profile (an unissued handle returns `UNKNOWN_RUNTIME`). `ModelCatalog::sanitized()` is the single sanitize authority: drivers sanitize their own catalogs through it, so a direct `Driver::list_models` call returns a truthful `dropped_count`, and `AgentsHub::list_models` sets `harness_id` and sanitizes again idempotently.
  - **No catalog binding (unbound):** `list_models` returns `UNSUPPORTED` without spawning a catalog process, using the tier/reason refusal `model catalog is <tier> (<reason>)` with `source: None`. The unbound tier/reason is derived from registered drivers on the runtime's bindings: `session_advertised` / `no_recipe` when a driver advertises session models, otherwise `unavailable` / `protocol_has_no_listing` when a driver reports `protocol_has_no_listing`, otherwise `unavailable` / `no_recipe`.
  - **Hub CLI sources (`CatalogSource::is_cli()` — `kimi_provider_list`, `opencode_models`, and `cli_recipe`):** the hub executes the catalog directly without consulting a driver. `kimi_provider_list` and `opencode_models` run their built-in commands (`kimi provider list --json` and `opencode models`) because `Manifest::validate` rejects non-empty `recipes` on them (`kimi_provider_list does not accept declarative recipes` / `opencode_models does not accept declarative recipes`). `cli_recipe` runs its declared `recipes` in order until one returns non-empty providers and reports `source: cli_recipe`; `Manifest::validate` rejects an empty `cli_recipe` (`cli_recipe requires at least one recipe`) before execution.
  - **Driver sources (`codex_model_list`, `omp_rpc_available_models`, `pi_rpc_available_models`, `dsh_dump_config`):** the hub resolves the registered driver for the catalog binding's transport. If a driver is registered and `driver.supports_catalog(source)` is true, it calls `driver.list_models`; a success returns that catalog (with `source` set to the bound source), a non-`UNSUPPORTED` refusal is returned as-is, and an `UNSUPPORTED` result falls through. A missing driver, a driver whose `supports_catalog` rejects the source, or an `UNSUPPORTED` driver result falls back to declared `recipes` when non-empty and permitted by the manifest (returning `source: cli_recipe`; built-in `pi` declares `--list-models` `pi_list_models` recipes on `pi_rpc_available_models`), and otherwise returns `UNSUPPORTED` with `model catalog is unavailable (source_unsupported)` when a driver is registered or `model catalog is unavailable (driver_not_registered)` when none is registered.
  - Every tier-based catalog refusal uses code `UNSUPPORTED`, message `model catalog is <tier> (<reason>)`, and `source: None`. Successful catalogs have `harness_id` set to the manifest entry ID and pass through `ModelCatalog::sanitized()` before returning.

Native Shell `hub.discover(options?)` accepts optional `DiscoveryOptionsView`
(`{ loginShell?: boolean; extraDirs?: string[] }`) and returns opaque runtime rows
plus `notInstalled`, `probeFailed`, `untrusted`, `spellings`, and `adaptations`.
Each `adaptations` row (`AdaptationView`) carries `entry`, `status`, `reason`,
`supportedProfiles`, `profileBindings`, `catalogAvailable`, `catalogSource`,
`catalogTier`, and `catalogReason`. Use these fields to decide what to offer in a
UI.

Each `profileBindings` entry is a `ProfileBindingView` with `binding`, `profile`,
`status` (`ready`, `unadapted`, or `probe_failed`), `reason`, `driver`,
`capabilities`, `supportsModelSelection`, `supportsModelProvider`,
`supportsReasoningEffort`, `supportsServiceTier`, `support`,
`pureReasoningSupport`, `structuredShotSupport`, and `hostAuth`.

- When no driver is registered for a binding transport, `support` reports `unobserved` for all five core levels and profile-scoped levels stay unobserved.
- `supportedProfiles` is the deduplicated union of driver-admitted binding profiles in `SessionProfile::ALL` order.
- `hub.inspectProfileBinding(runtime, binding, profile)` and `hub.probeForBinding(runtime, binding, profile)` select one named binding; `hub.inspectProfile` and `hub.probeFor` keep the first-runnable-binding behavior.
- Closed enums are generated as TypeScript string-literal unions (`PropEnum`): `SessionProfileView`, `AdaptationStatus`, `AdaptationReason`, `DriverId`, `CatalogSource`, `CatalogTier`, `CatalogReason`, `ProviderKind`, `HostAuthStatus`, `CapabilitySupport`, `PermissionMode` (including `"interactive"`), `SandboxPolicyView` (`"host_default" | "read_only" | "workspace_write" | "full_access"`), `DiscoveryFailureReason`, `ToolCallStatusView`, `ApprovalKindView`, `StopReason`, `ReclaimReason`, `LeaderExit`, `TreeExit`, `AbortObservation`, `Cleanup` (including `"not_needed"`), `ReclaimClass` and `RefusalCode` (including `"HANDLE_CLOSED"`, `"RATE_LIMITED"`, `"QUOTA_EXCEEDED"`, `"MODEL_NOT_FOUND"`, and `"CONTEXT_OVERFLOW"`). `ApprovalDecisionView` and `ContentBlockView` are tagged discriminated unions on `kind` and `type`.
- `McpServerView` is a tagged discriminated union on `transport` (`stdio` with `name`/`program`/`args`/`envKeys`, `http` and `sse` with `name`/`url`), not a permissive interface; mismatched fields fail loudly.
- `FrameView` has `"text"`, `"thought"`, `"tool_call"`, `"tool_call_update"`, `"status"`, and `"plan"` variants; `"tool_call_update"` carries `seq`, `id`, `output`, and optional `status`, `isError`, `exitCode`, and `diff`; `"plan"` carries `seq` and payload-faithful `text` bounded only to the metadata byte limit (no semantic redaction).
- `Session` exposes `id()` (opaque `ses_…`), `capabilities()` (measured narrowed `CapabilityView`), `resumeToken()`, `steer(prompt)`, `setModel(selection)`, `advertisedModels()`, `currentModel()`, `cancel()`, `turn(request, onFrame?, onApproval?)`, and `close()`. After disposal, hub and session calls fail with the `HANDLE_CLOSED` refusal (async methods reject; synchronous methods throw).
- `RefusalView` and refusal-shaped JavaScript errors carry `promptDispatched: boolean`; `AgentsHub.parseRefusal` preserves it and defaults it to `false` for plain `{ code, message }` objects. `AcpAgentSpecView.argv` is optional and defaults to an empty list.
- `catalogTier` is one of `"catalog"`, `"default_only"`, `"session_advertised"`, or `"unavailable"`. `catalogReason` is `null` for readable catalog sources or one of `"no_recipe"`, `"driver_not_registered"`, `"source_unsupported"`, `"runtime_unverified"`, or `"protocol_has_no_listing"`.
- `catalogAvailable` (`catalog_available` in Rust) is `true` exactly when discovery is verified and `catalogTier` is `"catalog"` (that is, `catalog_tier == CatalogTier::Catalog`).
- `catalogSource` is the bound `CatalogSource` string when a catalog source applies to the `"catalog"` or `"default_only"` tier, and `null` otherwise.
- Consumers should prefer `catalog_tier` (`"catalog"` or `"default_only"`) or `catalog_source != null` (`catalogSource != null` in Native Shell) over `catalog_available`/`catalogAvailable` alone: `default_only` catalogs such as `dsh` report `catalog_available: false` yet still resolve through `list_models`/`listModels`, and `catalog_source` is non-null for both `catalog` and `default_only` sources.

Catalog tier classification in `adaptation::classify` (surfaced as `Adaptation` in
Rust and `AdaptationView` in Native Shell):

1. **Unverified discovery** (`ProbeFailed`, `UntrustedFile`, or `NotInstalled`): `catalogTier: "unavailable"`, `catalogReason: "runtime_unverified"`, `catalogAvailable: false`, `catalogSource: null`.
2. **Verified runtime with a CLI catalog binding** (`catalog.source.is_cli()`, covering `kimi_provider_list`, `opencode_models`, and `cli_recipe`): driver-independent — `catalogTier: "catalog"`, `catalogReason: null`, `catalogAvailable: true`, `catalogSource: Some(source)` even if the binding driver is unregistered or rejects the source in `supports_catalog`.
3. **Verified runtime with a driver-source catalog binding:** when a registered driver for the catalog binding accepts `catalog.source` via `supports_catalog` **or** `catalog.recipes` is non-empty, the hub reports `catalogTier: catalog.source.tier()`, `catalogReason: null`, and `catalogSource: Some(source)`. For `dsh_dump_config` (`DshDumpConfig`), `tier()` is `DefaultOnly`, so this reports `catalogTier: "default_only"` and `catalogAvailable: false`. Otherwise it reports `catalogTier: "unavailable"` with `catalogReason: "source_unsupported"` (a driver is registered but rejects the source) or `"driver_not_registered"` (no driver registered), `catalogAvailable: false`, and `catalogSource: null`.
4. **Verified runtime with no catalog binding:** `catalogTier: "session_advertised"` with `catalogReason: "no_recipe"` when any registered binding driver advertises session models; otherwise `catalogTier: "unavailable"` with `catalogReason: "protocol_has_no_listing"` when a registered binding driver reports `protocol_has_no_listing`; otherwise `catalogTier: "unavailable"` with `catalogReason: "no_recipe"`. In all three cases `catalogAvailable` is `false` and `catalogSource` is `null`. Among built-in drivers, `acp` overrides `advertises_session_models()` to `true` (so a verified host with an `acp` binding driver and no catalog binding classifies as `"session_advertised"` / `"no_recipe"`), and `omp-structured-shot` overrides `protocol_has_no_listing()` to `true` (classifying as `"unavailable"` / `"protocol_has_no_listing"` when no binding driver advertises session models). Remaining unbound built-in hosts classify as `"unavailable"` / `"no_recipe"`.

Use `hub.inspectProfile(runtime, profile)` to get one `ProfileBindingView` for a
verified runtime and profile; `hub.inspectProfileBinding(runtime, binding, profile)`
selects a named binding. `hub.probeFor(runtime, profile)` and
`hub.probeForBinding(runtime, binding, profile)` return `ProbeView` (`runtime`,
`driver`, `profile`, `negotiated`, `support`, `supportedProfiles`,
`pureReasoningSupport`, `structuredShotSupport`, `hostAuth`, and `handshakeMs`).
`hub.listModels(runtime)` reads the host catalog, and `hub.registerAcpAgent(spec)`
registers a custom ACP agent.

Provider override in the workbench requires `supportsModelProvider` plus a typed
provider string other than `"host_managed"`, independent of `customizable` and
`canEdit`. A loaded `catalog` or `default_only` catalog with surviving
`kind: "real"` providers — including read-only `codex` (`openai`) and `dsh`
`default_only` — supplies `provider`, while a `host_managed`-only catalog omits
`provider`. With no catalog loaded (for example an absent,
`session_advertised`/`unavailable`, or refused catalog), the workbench still
forwards a typed provider ID (including an unknown ID) for the kernel and driver
to adjudicate, and never forwards `"host_managed"`. `api`/`baseUrl` overrides
remain gated by `customizable && customize()`.

### Interactive approvals, multimodal turns and session controls

- **Interactive approvals:** `PermissionMode::Interactive` (NSHM `"interactive"`) routes every permission request to `SessionOptions.approval_handler: Option<Arc<dyn ApprovalHandler>>` (NSHM `onApproval` on `session.turn(request, onFrame?, onApproval?)` and `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`). `ApprovalRequest { id, kind, title, detail, options }` carries `ApprovalKind::{ToolCall, CommandExecution, FileChange, Permissions, UserInput, Other}` and `ApprovalOption { id, label, decision }`; `ApprovalDecision` is `AllowOnce`, `AllowAlways`, `DenyOnce`, `DenyAlways`, `Cancel`, or `UserInput { text }`. NSHM projects `ApprovalRequestView`, `ApprovalOptionView`, `ApprovalDecisionView` (`allow_once`, `allow_always`, `deny_once`, `deny_always`, `cancel`, `user_input { text }`), and `ApprovalKindView`. Decisions are fail-closed: a missing handler, handler error, timeout, or `Cancel` denies or cancels; NSHM returns `CANCELLED` (`approval callback unavailable`) when no callback is active and `TIMEOUT` (`approval callback timed out`) on timeout (session `timeoutMs` or a 300-second default). `Interactive` requires `permission_policy` (`acp`, `claude`, `codex`) and is rejected on non-agentic profiles with `INVALID_INPUT`.
- **Multimodal agentic input:** `TurnRequest::Multimodal { content: Vec<ContentBlock> }` (NSHM `TurnRequestView.attachments: ContentBlockView[]`) carries ordered `ContentBlock` blocks: `Text { text }`, `ImageBase64 { media_type, data }`, `ImagePath { path }`, and `FileRef { path, mime_type }` (`text`, `image_base64`, `image_path`, `file_ref`). NSHM `agentic` requests with a non-empty `attachments` list map to `Multimodal` with the prompt prepended as a text block; non-agentic profiles reject attachments with `INVALID_INPUT`.
- **Resume, steering and contract controls:** `Session::resume_token()` (NSHM `resumeToken()`) returns the native resume token for `SessionOptions.resume` / `ContractView.resume` after open and after each turn. `Session::steer(prompt)` (NSHM `steer(prompt)`) delivers a mid-turn steering prompt; `codex`, `dsh`, and `pi-rpc` implement it and the trait default returns `UNSUPPORTED`. `SessionOptions` / `ContractView` add `sandbox_policy`/`sandboxPolicy` (`SandboxPolicy::{HostDefault, ReadOnly, WorkspaceWrite, FullAccess}`; `SandboxPolicyView`: `host_default`, `read_only`, `workspace_write`, `full_access`), `instructions`, `max_turns`/`maxTurns`, `env` (`EnvVarView { key, value }`), and MCP `header_env_keys`/`headerEnvKeys` on `http`/`sse`. `instructions`, `maxTurns`, `Interactive`, `AllowAll`, `resume`, and non-empty `mcpServers` are rejected with `INVALID_INPUT` on non-agentic profiles.
- **Lossless frames, rich usage and actionable refusals:** `TurnFrame::ToolCallUpdate` carries optional `status` (`ToolCallStatus`: `pending`, `running`, `completed`, `failed`), `is_error`, `exit_code`, and `diff` alongside `output`; `TurnFrame::Plan { text }` maps to `FrameView` `kind: "plan"`. `Usage` / `UsageView` add optional `cache_read_tokens`/`cacheReadTokens`, `cache_write_tokens`/`cacheWriteTokens`, `reasoning_tokens`/`reasoningTokens`, `cost_usd`/`costUsd`, `context_window_used`/`contextWindowUsed`, and `context_window_size`/`contextWindowSize`. One explicit per-turn frame memory guard (`MAX_BYTES_PER_TURN = 64 MiB`) returns `PROTOCOL_ERROR` instead of silently truncating frames. `Refusal` / `RefusalCode` adds `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, and `CONTEXT_OVERFLOW`, classified from a bounded sanitized upstream error summary.
- **Sanitized discovery failure reasons:** `DiscoveryView` adds `probeFailedReasons` and `untrustedReasons` parallel to `probeFailed` and `untrusted`; each `DiscoveryFailureView { entry, reason }` carries a `DiscoveryFailureReason` category (`untrusted_executable`, `probe_batches_failed`, `probe_timeout`, `probe_exited`, `probe_output_limit`, `probe_spawn_failed`, `probe_failed`) with no raw probe detail.

## Catalog recipes and availability

`CatalogSource` is the closed production recipe vocabulary. A host catalog binding
selects one binding on the same host and one `CatalogSource` value.

`CatalogSource` also exposes `is_cli()` (true for `kimi_provider_list`,
`opencode_models`, and `cli_recipe`) and `tier()` (`default_only` for
`dsh_dump_config`, `catalog` for every other source).

| Source | Recipe | Execution path | `tier()` | Status in built-in manifest and drivers |
|---|---|---|---|---|
| `codex_model_list` | Codex app-server `modelProvider/list` plus paginated `model/list` after `initialize` | `codex` driver | `catalog` | Bound on `codex` (`agentic`); `codex` accepts it; returns a read-only catalog. |
| `omp_rpc_available_models` | `omp --mode rpc` `get_available_models` | `omp-rpc` driver | `catalog` | Bound on `omp` (`pure_reasoning`); `omp-rpc` accepts it; returns a customizable catalog. |
| `kimi_provider_list` | `kimi provider list --json` | hub CLI (`is_cli() == true`), driver-independent in hub | `catalog` | Bound on `kimi` (`agentic`); returns a read-only catalog (`runtime_managed_destination`). Manifest `recipes` are not accepted: `Manifest::validate` rejects non-empty `recipes` with `kimi_provider_list does not accept declarative recipes`. |
| `opencode_models` | `opencode models` | hub CLI (`is_cli() == true`), driver-independent in hub | `catalog` | Bound on `opencode` (`agentic`); returns a read-only catalog (`runtime_managed_destination`). Manifest `recipes` are not accepted: `Manifest::validate` rejects non-empty `recipes` with `opencode_models does not accept declarative recipes`. |
| `cli_recipe` | Manifest `recipes` argv run by the hub against the verified executable | hub CLI (`is_cli() == true`), driver-independent | `catalog` | Bound on `cursor-agent`, `qodercli`, and `agy` (`agentic`) with `host_managed` recipes; read-only (`host_managed_destination`). `Manifest::validate` rejects an empty `recipes` list (`cli_recipe requires at least one recipe`). |
| `pi_rpc_available_models` | pi RPC available models | driver source (`pi-rpc`) | `catalog` | Bound on `pi` (`agentic`) with `--list-models` `recipes` (`pi_list_models` parser) fallback; `pi-rpc` accepts it and returns a customizable catalog. |
| `dsh_dump_config` | dsh dumped configuration default destination | driver source (`dsh`) | `default_only` | Bound on `dsh` (`agentic`); `dsh` accepts it and returns a customizable catalog with the default destination. `tier()` is `default_only`, so adaptation reports `catalogTier: "default_only"`, `catalogReason: null`, `catalogAvailable: false`, and `catalogSource: Some("dsh_dump_config")`. Despite `catalogAvailable: false`, `hub.listModels(runtime)` resolves this default-destination catalog (`defaultProvider`/`defaultModel`), so the workbench loads `listModels` for `catalog` or `default_only` tiers (skipping only `session_advertised`/`unavailable`) and renders the default destination without an `UNSUPPORTED` banner. |

`cli_recipe` (and hub CLI sources in general when `is_cli()` is true) is hub-executed
and does not depend on the binding driver for execution or `catalogAvailable`.
`pi_rpc_available_models` and `dsh_dump_config` are accepted by their bound drivers
(`pi-rpc` and `dsh`, respectively).

Codex catalogs use provider IDs reported by the host. `modelProvider/list` supplies
default and additional configured providers. Paginated `model/list` reads the
default provider without an override and additional providers with
`model_provider`. A `-32601` response falls back once to `config/read`, using
`config.model_provider` or `openai`. No synthetic `codex` provider is emitted.

`Driver::supports_catalog(source)` declares accepted recipes:

- `acp` accepts none and refuses catalog reads with `UNSUPPORTED`.
- `codex` accepts `codex_model_list`.
- `omp-rpc` accepts `omp_rpc_available_models`.
- `pi-rpc` accepts `pi_rpc_available_models`.
- `dsh` accepts `dsh_dump_config`.
- `claude` accepts none and refuses catalog reads with `UNSUPPORTED`.

ACP catalog selection uses `CatalogSource` rather than a manifest entry ID or
`DriverId`. There are no test-only or loopback catalog sources in production.

`ModelCatalog` (Native Shell `ModelCatalogView`) carries `providers`, `source`,
`customizable`, `readonly_reason` (`readonlyReason`), `harness_id` (`harnessId`),
`default_provider` (`defaultProvider`), `default_model` (`defaultModel`), and
`dropped_count` (`droppedCount`).

`ProviderInfo` (Native Shell `ProviderView`) carries `id`, `models`, `kind`
(`ProviderKind::Real` = `"real"` or `ProviderKind::HostManaged` = `"host_managed"`),
`display_name` (`displayName`), `provider_type` (`providerType`), `base_url`
(`baseUrl`), `is_default` (`isDefault`), and `can_edit` (`canEdit`). Distinguish real
multi-provider catalogs from host-managed flat model lists:

- **`real` providers** report provider IDs from the runtime (`ProviderInfo::new`). `can_edit` is set to `customizable` for real providers, and `is_default` reflects the runtime's default provider marker. Never invent a `provider.id` from `harness_id`.
- **`host_managed` providers** represent the host account's single managed destination (`ProviderInfo::host_managed`), with fixed `id` `"host_managed"` (`ProviderInfo::HOST_MANAGED_ID`), `kind: "host_managed"`, `is_default: false`, and `can_edit: false`. Flat CLI recipe parsers (`flat_model_lines`, `tsv_model_display`, and `dash_model_display`) and `cli_recipe` entries declaring `provider_kind: "host_managed"` produce a `host_managed` provider. A `cli_recipe` with `provider_kind: "host_managed"` returns `ModelCatalog::readonly` with `readonly_reason: "host_managed_destination"` (`HOST_MANAGED_DESTINATION`) and `customizable: false`; a `cli_recipe` with `provider_kind: "real"` returns `ModelCatalog::customizable` (`customizable: true`). Because `host_managed` belongs to the host account rather than a caller-selectable provider ID, consumers must not pass it (or `harness_id`) as a `ModelSelection.provider` override.

`ModelInfo` (Native Shell `ModelView`) carries `model_id` (`modelId`), optional
`provider` (`provider?: string | null`), `api`,
`base_url` (`baseUrl`), `display_name` (`displayName`), `description`, `is_default`
(`isDefault`), `context_window` (`contextWindow`), `max_output_tokens`
(`maxOutputTokens`), `capabilities`, `input_modalities` (`inputModalities`),
`reasoning_efforts` (`reasoningEfforts`), `default_reasoning_effort`
(`defaultReasoningEffort`), `service_tiers` (`serviceTiers`), and `upgrade`.

`ModelCatalog::sanitized` filters unsafe provider, model, API, and URL strings before
they reach views. Catalog values carry no credentials, headers, or host paths, while
valid gateway paths and queries are preserved. Providers with an unsafe `id`, a
`kind`/`id` mismatch (`real` cannot use `"host_managed"`; `host_managed` must use
`"host_managed"`), or an empty sanitized model list are omitted. Unsafe optional
display strings are cleared to `None` rather than echoed. After filtering,
`defaultProvider` is kept only when it names a surviving `real` provider (otherwise
it falls back to a surviving `real` provider with `is_default: true`, else `None`),
and `defaultModel` is kept only when it names a surviving model (otherwise it falls
back to a surviving model with `is_default: true`, else `None`).
`droppedCount` (`dropped_count`) is the count of providers (and their models) and
individual models removed by sanitization — a sanitized count only, never the
dropped names or values. Read-only runtime-managed catalogs (`codex_model_list`,
`kimi_provider_list`, `opencode_models`) report
`readonly_reason: "runtime_managed_destination"` (`RUNTIME_MANAGED_DESTINATION`);
`omp_rpc_available_models` returns `ModelCatalog::customizable`.

### Session-advertised and current model

Open sessions expose optional model discovery independently of headless
`list_models`:

- **Rust:** `Session::advertised_models() -> Result<Vec<ModelInfo>, Refused>` and `Session::current_model() -> Result<Option<ModelInfo>, Refused>`. Trait defaults return `Ok(Vec::new())` and `Ok(None)`; drivers that support in-session model listing override them, and protocol read failures return a `Refused` error.
- **In-place model switch:** `Session::set_model(selection)` defaults to `Err(UNSUPPORTED)` and validates `model_id` through `safe_catalog_model_id` (accepting `/`-containing advertised model IDs as exact identifiers) while optional `provider`/`reasoning_effort`/`service_tier` stay on `safe_catalog_name`. `acp` switches through its advertised model config option (accepting `provider` as validated selection metadata without sending it on the wire, rejecting `service_tier` with `UNSUPPORTED`, rejecting a switch during an active turn with `INVALID_INPUT`, and requiring an advertised thought-level option for `reasoning_effort`); `codex` stores a mid-session model selection and applies it on the next `turn/start` (rejecting a switch during an active turn with `INVALID_INPUT`); `pi-rpc` forwards `set_model` and requires an explicit `provider` (`INVALID_INPUT` when missing; applies `reasoning_effort` via `set_thinking_level` and rejects `service_tier` with `UNSUPPORTED`). Other built-in drivers return `UNSUPPORTED`.
- **Native Shell:** `await session.advertisedModels()` returns `Promise<ModelView[]>`, `await session.currentModel()` returns `Promise<ModelView | null>`, and `await session.setModel({ modelId, provider?, reasoningEffort?, serviceTier? })` switches the open session in place. `session.resumeToken()` returns the native resume token or `null`; `await session.steer(prompt)` delivers a mid-turn steering prompt (`UNSUPPORTED` when the driver cannot steer). All reject on a driver/session refusal and reject with `HANDLE_CLOSED` after the session is disposed.
- **Refusal dispatch and lazy reclaim:** `Refused` carries `prompt_dispatched: bool` (Native Shell `RefusalView.promptDispatched`), `true` only after prompt bytes were written or sent to the runtime and `false` for preflight, admission, seal, or spawn refusals. `ReclaimProof.cleanup` is `Cleanup::{Done, Failed, NotNeeded}` (`not_needed` when nothing was spawned, so an idle close of a lazy driver still classifies as `Reclaimed`).

When `catalogTier` is `"session_advertised"` (or a `list_models` refusal names
`session_advertised (no_recipe)`), open an admitted `agentic` session and query
`advertised_models()` / `advertisedModels()` instead of treating the host as having
no models at all. Both `advertised_models` and `current_model` are session-scoped:
they do not make `Driver::list_models` headless-supported.

## Driver capability matrix

| Feature | Transport | streaming | cancel | permission_policy | mcp_injection | resume | agentic | pure_reasoning | structured_shot | listModels | model_selection |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `acp` | `acp` | yes | yes | yes | yes | yes | yes | no | no | no | yes |
| `claude` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | no | yes |
| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | yes | yes |
| `dsh` | `native_sdk` | yes | yes | no | no | yes | yes | no | no | yes | yes |
| `omp-rpc` | `rpc` | yes | yes | no | no | no | no | yes | no | yes | no |
| `omp-structured-shot` | `headless` | yes | yes | no | no | no | no | no | yes (Experimental) | no | yes |
| `pi-rpc` | `rpc` | yes | yes | no | no | yes | yes | no | no | yes | yes |

The matrix above is the conservative `supported` projection of each driver's
declared capabilities and profile admission. For `omp-structured-shot`, the
parenthetical **Experimental** label is a tier marker and does not change its
code-level `Supported` support level.

### Driver capability support levels

This table shows the five core `CapabilitySupport` levels from `Driver::support()`
(`CapabilitySupportSet`) that produce the matrix above.

| Feature | streaming | cancel | permission_policy | mcp_injection | resume |
|---|---|---|---|---|---|
| `acp` | supported | supported | supported | supported | supported |
| `claude` | supported | supported | supported | supported | supported |
| `codex` | supported | supported | supported | supported | supported |
| `dsh` | supported | supported | not_implemented | protocol_unsupported | supported |
| `omp-rpc` | supported | supported | not_implemented | not_implemented | not_implemented |
| `omp-structured-shot` | supported | supported | protocol_unsupported | protocol_unsupported | protocol_unsupported |
| `pi-rpc` | supported | supported | protocol_unsupported | protocol_unsupported | supported |

### PureReasoning profile support

`Driver::pure_reasoning_support()` reports these two PureReasoning-scoped levels
separately from `Capabilities` and `CapabilitySupportSet`. Native Shell exposes them
as `PureReasoningSupportView { zeroToolSeal, destinationAttestation }`.

| Feature | zero_tool_seal | destination_attestation |
|---|---|---|
| `acp` | protocol_unsupported | protocol_unsupported |
| `claude` | protocol_unsupported | protocol_unsupported |
| `codex` | protocol_unsupported | protocol_unsupported |
| `dsh` | protocol_unsupported | protocol_unsupported |
| `omp-rpc` | supported | supported |
| `omp-structured-shot` | protocol_unsupported | protocol_unsupported |
| `pi-rpc` | protocol_unsupported | protocol_unsupported |

### StructuredShot profile support

`Driver::structured_shot_support()` reports the `output_schema` level separately from
`Capabilities` and `CapabilitySupportSet`. Native Shell exposes it as
`StructuredShotSupportView { outputSchema }` on `ProfileBindingView` and `ProbeView`.
StructuredShot turns use the session timeout, and deadline enforcement is not a
support level. `omp-structured-shot` is **Experimental** as a tier label while its
code-level `output_schema` level remains `supported`.

| Feature | output_schema |
|---|---|
| `acp` | protocol_unsupported |
| `claude` | supported |
| `codex` | supported |
| `dsh` | protocol_unsupported |
| `omp-rpc` | protocol_unsupported |
| `omp-structured-shot` | supported |
| `pi-rpc` | protocol_unsupported |

### StructuredShot instructions and portable output schema

`StructuredShotTask { prompt, output_schema, instructions }` carries optional
`instructions: Option<String>` (built with `with_instructions(Option<String>)`);
`TurnRequestView.instructions` in Native Shell accepts `string | null` on both
`pure_reasoning` and `structured_shot` turns and still returns `INVALID_INPUT` on
`agentic` turns. Instructions are task-scoped and per-turn:

- `omp-structured-shot` passes them as the sealed `--system-prompt` argument for
  each fresh `omp --mode json` process.
- `claude` passes them as the sealed `--system-prompt` argument for each ephemeral
  structured-shot CLI process.
- `codex` starts an ephemeral per-turn thread (`ephemeral: true`) with
  `developer_instructions` so instructions never leak between turns or sessions.

A structured schema rejected by Codex as JSON-RPC `-32602` (`InvalidParams`) maps
to `INVALID_INPUT` rather than a generic protocol error.

Portable `outputSchema` values should stay inside a strict-object JSON Schema
subset that all StructuredShot drivers accept: `type: "object"`,
`additionalProperties: false`, every declared property listed in `required`,
nullable fields expressed as `["<type>", "null"]`, and no `oneOf` + `const`
discriminator idioms. The kernel does not expose per-keyword schema dialect
capability flags such as `supportsOneOf`; keep schemas in this subset when a
request must work across `omp-structured-shot`, `claude` and `codex`.

## Capability levels and admission rules

### Support levels and probe narrowing

- **`supported`:** the driver implements the behavior over its runtime protocol today.
- **`not_implemented`:** the runtime protocol offers a surface the driver does not implement yet.
- **`protocol_unsupported`:** the runtime protocol cannot carry or prove the capability. This is a protocol limit rather than a bug.
- **`unobserved`:** reported at runtime when a driver-declared `supported` capability was not confirmed by the handshake. It is not a failure. Hard probe failures stay `probe_failed` adaptations, and untrusted files stay `untrusted` adaptations.

In the main matrix, a capability is `yes` only when its declared level is `supported`.
`listModels` is `yes` when the driver implements `list_models` and accepts at least
one `CatalogSource` through `supports_catalog`.

Probe narrowing applies only to handshake-derived observations:

- For `claude`, `codex`, and `dsh`, a handshake proves the streaming and cancel stack plus `permission_policy` on Codex. A declared `supported` level that the handshake does not confirm becomes `unobserved` and its negotiated boolean becomes `false`. Non-`supported` levels are unchanged.
- `acp` narrows only `resume` from the peer's `loadSession` or `sessionCapabilities.resume` advertisement. An advertised value maps to `supported`, and an unadvertised or false value maps to `protocol_unsupported` rather than `unobserved`. `mcp_injection` stays `supported` from the ACP v1 stdio baseline, and `mcpCapabilities` gates only HTTP and SSE transport selection when mapping a session.
- `ProbeReport` and `ProbeView` copy `profile`, `supported_profiles`, `pure_reasoning_support`, and `structured_shot_support` from the driver's declaration without probe narrowing. `host_auth` is reported separately through `HostAuthStatus`.

### Binding rows and profile admission

A `profileBindings` row has `ready` status when the runtime is verified, a driver is
registered for the binding transport, and that driver admits the row's profile. It
makes no claim about individual capability levels. Each row corresponds to one
`(binding, profile)` pair in manifest order.

When only some binding drivers of a multi-binding host are registered, unregistered
bindings report `unadapted` with reason `driver_not_registered` and `unobserved`
support levels. Registered bindings remain `ready` when verified. Host-level
`status` is `ready` when at least one binding row is `ready`, and host-level
`supported_profiles` includes only profiles from registered drivers that admit them.

Profile admission checks the verified bindings owning the requested profile in
manifest order (filtered to `binding` when explicitly selected), matches a driver
transport by `same_transport` (variant plus `sdk` or `protocol`, ignoring launch
`args`), and requires `driver.supported_profiles()` to contain the profile.
A blank, unknown, or non-owning explicit `binding` returns `INVALID_INPUT`; a
missing owning binding, unregistered driver, or non-admitting
`supported_profiles()` returns `UNSUPPORTED` before spawning.

Built-in `supported_profiles()` overrides are:

- `acp`, `dsh`, and `pi-rpc`: `[agentic]`.
- `claude` and `codex`: `[agentic, structured_shot]`.
- `omp-rpc`: `[pure_reasoning]`.
- `omp-structured-shot`: `[structured_shot]`.

For a custom `Driver` using the trait default, `agentic` requires `streaming` and
`cancel`, `pure_reasoning` also requires `pure_reasoning_support().is_supported()`,
and `structured_shot` also requires `structured_shot_support().is_supported()`.

### Permission modes and model selection

- **`AllowAll`** on an `agentic` session requires `permission_policy` declared as `true` (`acp`, `claude`, and `codex`). Other drivers refuse `UNSUPPORTED` before spawning.
- **`Interactive`** on an `agentic` session also requires `permission_policy` declared as `true` (`acp`, `claude`, and `codex`) and routes every routed permission request to the session's `ApprovalHandler` / `onApproval` callback; other drivers refuse `UNSUPPORTED` before spawning. A missing handler, handler error, timeout, or `Cancel` decision is fail-closed. Both `AllowAll` and `Interactive` are rejected with `INVALID_INPUT` on non-agentic profiles.
- **`Default`** is accepted by every driver. ACP fails closed by rejecting or cancelling. Codex sets `AskForApproval::Never` for `DenyAll` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` for `Default`, `AllowAll`, and `Interactive`, and sets `ApprovalsReviewer::User` on thread start, resume, and structured-shot turn start so host auto-review cannot widen the client policy; only `AllowAll` accepts Codex approval requests, `Interactive` asks the approval handler, and `Default` declines or denies them. Claude routes tool permission requests and denies them under `DenyAll` and `Default` with the session permission policy reason; only `AllowAll` allows them, while `Interactive` asks the approval handler. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve their host or SDK default behavior under `Default`.
- **Protocol notes.** `dsh` has permission settings its driver does not route (`not_implemented`; the DeepSeek Harness SDK lacks an approval API). `pi-rpc` exposes no permission-policy routing (`protocol_unsupported`). `omp-rpc` and `omp-structured-shot` report `not_implemented` and `protocol_unsupported` respectively in the support-level table.
- **Model override.** `model` is admitted on `agentic` and `structured_shot` and returns `INVALID_INPUT` on `pure_reasoning`. It requires `supports_model_selection()` (`acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`). A `Some(provider)` override also requires `supports_model_provider()` (`acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`), returning `UNSUPPORTED` otherwise, and a safe catalog provider name under `safe_catalog_name` rules (`INVALID_INPUT` when unsafe or malformed). `reasoning_effort` and `service_tier` are optional exact overrides validated by `safe_catalog_name`; `supports_reasoning_effort()` is `true` for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc` (`UNSUPPORTED` on drivers without it), and `supports_service_tier()` is `true` for `codex` only. `ProfileBindingView` exposes both flags as `supportsReasoningEffort` and `supportsServiceTier`. The kernel does not require the provider ID to appear in the host catalog: callers should pass a real provider ID when they have one (a read-only `catalog` or `default_only` catalog with real providers can supply it, independent of `customizable` and `catalogAvailable`), never pass the `"host_managed"` sentinel, and omit `provider` when the catalog is `host_managed`-only or marks that provider `host_managed`. With no catalog, callers may still pass a known typed provider ID — as the reference Workbench does, including unknown IDs — for the kernel and driver to adjudicate, or pass `modelId` alone (omit `provider`) to use the runtime default.

### Resume and MCP injection by driver

`resume` means the driver accepts a runtime-native session or thread ID in
`SessionOptions.resume` (Native Shell `ContractView.resume`) after validating a 1 to
512-byte ASCII graphic token on an `agentic` session. `mcp_injection` means the driver
accepts validated `McpServer` (Native Shell `McpServerView`) entries for an `agentic`
session. Non-agentic profiles return `INVALID_INPUT` for `resume` or MCP servers, and
drivers whose level is not `Supported` return `UNSUPPORTED` before spawning.

- **`acp`:** `resume` and `mcp_injection` are `supported`. Probe narrows `resume` by `loadSession` or `sessionCapabilities.resume`. An unadvertised `session/resume` / `session/load` or MCP transport returns `UNSUPPORTED` before any session request. Peer rejection of `session/resume` or `session/load` maps to `CAPABILITY_UNPROVEN`, and peer rejection of `session/new` maps to `PROTOCOL_ERROR` or `CANCELLED` when the peer cancels.
- **`claude`:** `permission_policy`, `resume`, `mcp_injection`, and `structured_shot` are `supported` and fixture-verified (including `--resume <token>` and `--mcp-config` on `stdio`, `http`, and `sse`). The `claude` CLI was absent on the local verification host, so live installed-host behavior is unverified. Claude routes tool permission requests: `AllowAll` allows them, `Interactive` asks the approval handler, while `DenyAll` and `Default` deny them with the session permission policy reason. The MCP config JSON is written to a `0600` file in a `0700` directory and removed on close or failure. Resolved `env_keys` values never appear in argv, specs, views, or errors.
- **`codex`:** `resume` and `mcp_injection` are `supported` through `thread/resume` and per-thread `config.mcp_servers`. The Codex SDK lacks typed HTTP MCP config, so Codex supports `stdio` MCP only and refuses `http` and `sse` with `UNSUPPORTED`. Codex routes approval requests through `ApprovalHandler` under `Interactive`, accepts them under `AllowAll`, and declines or denies them under `Default`; `DenyAll` pins a read-only sandbox when no explicit `SandboxPolicy` is given.
- **`dsh`:** `resume` is `supported`; `permission_policy` stays `not_implemented` because the DeepSeek Harness SDK lacks an approval API; `mcp_injection` stays `protocol_unsupported` in the SDK JSON-RPC protocol and is refused before spawn. DSH resolves its default model dynamically through `dsh --profile sdk --dump-config`, returns sanitized `PROBE_FAILED` when resolution fails, and supports `model_selection` and model provider overrides.
- **`omp-rpc` and `omp-structured-shot`:** `resume` and `mcp_injection` are not part of their sealed profile contracts. Direct opens refuse `resume` and MCP on `pure_reasoning` with `INVALID_INPUT` and on unsupported profiles with `UNSUPPORTED` before spawn.
- **`pi-rpc`:** `resume` is `supported`, while `permission_policy`, `mcp_injection`, and the `PureReasoning` 8-step seal remain `protocol_unsupported`. `PiRpcSession::available_models()` queries `get_available_models` on an open session. `pi-rpc` also accepts `CatalogSource::PiRpcAvailableModels` (`pi_rpc_available_models`) through `supports_catalog`, so `Driver::list_models` returns a customizable catalog (with `recipes` fallback).

### Known upstream gaps

- The DeepSeek Harness SDK (`dsh`) has no approval API (`permission_policy: not_implemented`).
- ACP stable v1 `UsageUpdate` lacks turn token counts without `unstable_token_usage`.
- `pi-rpc` lacks a `PureReasoning` 8-step seal (`protocol_unsupported`).
- The Codex SDK (`codex`) lacks typed HTTP MCP configuration (`stdio` MCP only).
- `claude` CLI was absent locally; this parity is fixture-verified only.
- `omp-structured-shot` keeps the **Experimental** label: a single live `omp` turn returned valid schema output (`usage=None`, `Reclaimed` on post-turn close), idle session close returns `Cleanup::NotNeeded` (`Reclaimed`), and no multi-turn/retry/error-path live soak has been run.

## Verification tiers

Documentation uses three verification tier labels:

- **Supported.** The driver implements the profile over its runtime protocol and its behavior is covered by deterministic fixture tests under `crates/agents-hub-fixtures/tests/`. These tests cover handshakes, streaming frames, cancellation, resume and MCP wire mapping, refusals, reclaim proofs, PureReasoning seals, `omp` `TurnGuard` handling, final-yield framing, exit mapping, and timeout reclaim without real harness binaries, credentials, or network calls.
- **Experimental.** The driver is implemented and usable, but its stability is not committed. `omp-structured-shot` is Experimental in every tier context, and its code-level `output_schema` support remains `Supported`.
- **Detection-only.** Discovery and trust verification can identify the executable, but no headless session wire behavior is asserted. `pig` is Detection-only and is not a built-in manifest entry.

Absent binaries, dry-run rows, and `unsupported` results never count as passes. CI
does not execute real harness binaries. Dated installed-host evidence is recorded in
[CHANGELOG.md](../CHANGELOG.md).

## Custom ACP agents

Register a custom ACP agent explicitly instead of editing the built-in manifest:

- **Rust.** Call `AgentsHub::register_acp_agent(AcpAgentSpec, &ProbeEnv)`. It validates `id`, `program` (a bare name resolved on `PATH` by pure-Rust discovery or a trust-verified absolute path), NUL-free argv, and optional `client_info`, verifies executable trust, and returns an opaque `RuntimeHandle`. The runtime wraps one `ProfileBinding { id: "acp", profiles: [Agentic], transport: Acp { args: spec.argv } }` with no catalog binding. Build the spec with `AcpAgentSpec::new(id, program).with_argv(...).with_client_info(...)`.
- **Native Shell.** Call `AgentsHub.registerAcpAgent(spec)` with `AcpAgentSpecView { id, program, argv?, clientInfo? }` to receive an opaque `RuntimeView`.

Custom ACP children inherit your caller environment like every other driver child.
See the [Rust quickstart](quickstart-rust.md) and [Native Shell
quickstart](quickstart-nshm.md) for call shapes.
