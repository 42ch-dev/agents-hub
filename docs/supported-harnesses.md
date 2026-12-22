# Supported harnesses

The built-in harness manifest (`crates/agents-hub/harnesses.json`, schema version 2)
declares **26 hosts** with **28 execution-profile bindings** across `acp`,
`native_sdk`, `rpc` and `headless`: 22 bindings use `acp`, 3 use `native_sdk`
(`claude`, `codex`, `dsh`), 2 use `rpc` (`omp` and `pi`), and 1 uses `headless`
(`omp-structured-shot`, **Experimental**). `omp` is one host with an `acp` binding for
`agentic`, an `rpc` (`omp-rpc`) binding for `pure_reasoning`, and an isolated
`headless` binding for `structured_shot`. Manifest entries are declarations; an entry
does not assert
that the executable is installed, adapted, or real-binary verified.

## Credentials and environment

The kernel handles zero provider secrets: it never reads, parses, maps, selects,
injects, forwards, accepts through DTOs/views, or logs provider API keys or credential
environment values. Production driver children inherit the caller process environment
unchanged by default — there is no `env_clear()` or allowlist secret isolation.
Callers own environment hygiene. In Native Shell apps this native driver-child
inheritance is **not** filtered by the `nsh.json` JavaScript `process.env` allowlist.
This changes `0.1.0-alpha.0` behavior, which used `env_clear()` plus a non-secret
allowlist. Environment-key-only providers such as `pi` and `dsh deepseek-official` work
when the caller environment supplies auth. Recognized authentication failures return
sanitized `HOST_AUTH_UNAVAILABLE` with a constant per-host message and no child output
copied into `Refused.message`. `acp` and `codex` classify only structured codes
(`-32000 AuthRequired` and `codexErrorInfo: unauthorized`, respectively); `pi-rpc`,
`dsh` and `omp-rpc` classify explicit auth-rejection RPC error frames, while `dsh`,
`omp-rpc` and `omp-structured-shot` also classify bounded drained-stderr auth-failure
diagnostics. `claude` has no auth-specific classifier yet. Installed `omp` ACP can
remain `PROTOCOL_ERROR` and installed `codex` can remain `TIMEOUT`; these are host
limitations, not passes. No driver inspects credential or host config files to guess
auth, reclassifies `TIMEOUT`, or echoes child stderr, peer text, argv, environment
values or host paths into `Refused.message`. Rust and Native Shell use
`HostAuthStatus::{Unobserved, Ready, Unavailable}` per runtime binding, and Rust exposes
`AgentsHub::host_auth_status_for`. Authentication unavailability is never
`CapabilitySupport::ProtocolUnsupported`. See
[concepts and security](concepts-and-security.md#credentials-and-process-environment).

## Transport kinds

- `acp` — Agent Client Protocol over stdio, with binding `args` appended to the
  executable.
- `native_sdk` — in-process native SDK adapters (`claude`, `codex`, `dsh`).
- `rpc` — versioned JSONL RPC protocols (`omp-rpc` for `omp --mode rpc`, `pi-rpc` for
  `pi --mode rpc --no-session`). The driver owns those sealed flags; binding `args`
  are appended extras.
- `headless` — one-process structured-output protocols; `omp-headless` runs
  `omp --mode json` with strict schema output and per-turn isolated state. The headless
  flags are driver-owned sealed args; binding `args` are appended extras.

Each host is declared once with an ordered `bindings: Vec<ProfileBinding>` where
`ProfileBinding { id, profiles, transport }` binds one transport recipe to one or
more execution profiles; an optional `catalog: Option<CatalogBinding>`
(`{ binding, source }`) points at one binding on the same host for the host-level
read-only model catalog. Manifest validation requires `version == 2`, non-empty
bindings, unique non-empty binding ids per host, non-empty profile lists with no
duplicate profile within or across the bindings of one host, and a `catalog.binding`
that names a binding on the same host.

Sealed launch arguments are owned by each driver and composed once as
`sealed_args ++ binding_extra_args`. Binding extras cannot reorder or replace a sealed
option: admission rejects any extra that names a sealed option in `--flag value` or
`--flag=value` form with `INVALID_INPUT`, and a driver without passthrough refuses
extras with `UNSUPPORTED`.

Discovery scans the merged caller `PATH` in pure Rust (with cross-platform
`PathEnrichment`), verifies one executable trust chain per host, and issues one opaque
runtime handle per verified host; the verified handle carries the ordered profile
bindings and the resolved catalog binding. An isolated login-shell probe is an explicit
opt-in and not used by default. A verified handle is not a capability or conformance
claim.

## Built-in harnesses

| ID | Command | Aliases | Bindings | Catalog |
|---|---|---|---|---|
| `claude` | `claude` | `claude-code` | `agentic`: `agentic` → `native_sdk` (`claude`) | — |
| `codex` | `codex` | — | `agentic`: `agentic`, `structured_shot` → `native_sdk` (`codex`) | `agentic` → `codex_model_list` |
| `dsh` | `dsh` | — | `agentic`: `agentic` → `native_sdk` (`dsh`) | — |
| `omp` | `omp` | `oh-my-pi` | `acp`: `agentic` → `acp` args `--mode acp`; `pure_reasoning`: `pure_reasoning` → `rpc` (`omp-rpc`); `structured_shot`: `structured_shot` → `headless` (`omp-headless`) | `pure_reasoning` → `omp_rpc_available_models` |
| `hermes` | `hermes` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `devin` | `devin` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `opencode` | `opencode` | `opencode-v2` | `agentic`: `agentic` → `acp` args `acp` | `agentic` → `opencode_models` |
| `grok` | `grok` | — | `agentic`: `agentic` → `acp` args `agent stdio` | — |
| `kimi` | `kimi` | `kimi-code`, `kimicodecli` | `agentic`: `agentic` → `acp` args `acp` | `agentic` → `kimi_provider_list` |
| `cursor-agent` | `cursor-agent` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `qwen` | `qwen` | `qwen-code` | `agentic`: `agentic` → `acp` args `--acp --experimental-skills` | — |
| `qodercli` | `qodercli` | — | `agentic`: `agentic` → `acp` args `--acp` | — |
| `copilot` | `copilot` | `github-copilot` | `agentic`: `agentic` → `acp` args `--acp` | — |
| `amp` | `amp` | `amp-acp` | `agentic`: `agentic` → `acp` args `acp` | — |
| `kiro-cli` | `kiro-cli` | `kiro` | `agentic`: `agentic` → `acp` args `acp` | — |
| `kilo` | `kilo` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `vibe-acp` | `vibe-acp` | `vibe`, `mistral-vibe` | `agentic`: `agentic` → `acp` args `acp` | — |
| `agy` | `agy` | `antigravity` | `agentic`: `agentic` → `acp` args `acp --process-per-session` | — |
| `codebuddy` | `codebuddy` | `codebuddy-code` | `agentic`: `agentic` → `acp` args `--acp` | — |
| `pi` | `pi` | — | `agentic`: `agentic` → `rpc` (`pi-rpc`) | — |
| `goose` | `goose` | — | `agentic`: `agentic` → `acp` args `acp` | — |
| `gemini` | `gemini` | — | `agentic`: `agentic` → `acp` args `--acp` | — |
| `mastracode` | `mastracode` | — | `agentic`: `agentic` → `acp` args `--acp` | — |
| `muse` | `muse` | `muse-code` | `agentic`: `agentic` → `acp` args `acp` | — |
| `command-code` | `command-code` | `cmdc`, `commandcode` | `agentic`: `agentic` → `acp` args `acp` | — |
| `prime-agent` | `prime-agent` | `prime` | `agentic`: `agentic` → `acp` args `--mode acp --no-session` | — |

### `omp` caveats

- The `omp` host declares an `acp` binding for `agentic` with transport args
  `["--mode", "acp"]`, a `pure_reasoning` binding over `rpc` (`omp-rpc`), and a
  `structured_shot` binding over `headless` (`omp-headless`), with host catalog
  `omp_rpc_available_models` on the `pure_reasoning` binding. Discovery verifies the
  `omp` executable once and issues one runtime handle serving all three bindings.
- The `omp-structured-shot` driver is **Experimental**. It admits only
  `structured_shot`, supports model selection (`--model`, no-fallback overlay,
  multi-`agent_end` retry recovery, sanitized drained stderr), and reports
  `output_schema` as `Supported` at the code level (the Experimental label adds no
  support level). Each turn spawns one fresh `omp --mode json` process with strict
  schema output over the ambient host `HOME`, a private `0700` `TurnGuard` directory
  holding only the `0600` `schema.json`, `0600` `overlay.yml` and the probe temp `cwd`,
  a no-fallback config overlay, and optional `--model` selection. Only an outer
  `result.details.status` of `"success"` with terminal `details.data` completes a turn;
  that data is returned verbatim without reclassifying an inner status. Missing data,
  non-terminal yields, `aborted`, malformed status, `isError: true` and exit `4` without
  a valid yield are sanitized `PROTOCOL_ERROR` refusals; exit `2` maps to `INVALID_INPUT`
  and exits `1`/`3`/`4` map to `PROTOCOL_ERROR`. The prompt goes only to stdin, only the
  final valid yield payload becomes a frame, and stderr is sanitized.
- `omp --mode acp` completes a promptless ACP v1 `initialize` handshake with
  `loadSession` and HTTP/SSE MCP capabilities; ACP v1 has no stable model listing and
  exposes no model catalog. `available_commands_update` and `session_info_update`
  deserialize as ACP v1 `SessionUpdate` variants. `omp --mode acp` persists session
  artifacts under `<HOME>/.omp` even when `--no-session` is passed, ignores `-p`, `-c`,
  `-r` and `--model`, and `--session-dir` only relocates the JSONL file; logs and
  databases remain under `<HOME>/.omp`.
- The `omp` host catalog uses the `omp-rpc` binding's `get_available_models` recipe with
  ambient `HOME`, a catalog timeout, and bounded drained stderr; the catalog spawn
  passes an offline `--config` overlay and sends no prompt. `omp-rpc` is a sealed
  PureReasoning driver (`--no-session --no-tools`) with a prompt-free probe for
  `pure_reasoning`; its `zero_tool_seal`, `destination_attestation` and
  `get_available_models` catalog support are `Supported`. When `omp --mode rpc` exits
  before emitting `ready` with no default model, the bounded stderr tail contains `No
  default model selected`; `OmpRpcDriver::list_models` maps that pre-ready failure to a
  sanitized `PROBE_FAILED` with a bounded stderr byte count (never echoing paths or
  secrets). Generic protocol or framing failures remain `PROTOCOL_ERROR` with a safe
  stderr summary.

## Runtime manifest and discovery queries

The manifest file is `crates/agents-hub/harnesses.json`; manifest and input types are
constructible public data or builders (`Manifest`, `Entry`, `ProfileBinding`,
`CatalogBinding`, `Probe`; `Destination`, `ModelSelection`, `StructuredShotTask`,
`AcpAgentSpec`, `ClientInfo`, `McpServer`, `ProbeEnv`, `SessionOptions` expose
`::new()` and complete chained `with_*()` builders as applicable).

- Rust: `AgentsHub::manifest()` returns `Manifest { version: 2, entries: Vec<Entry> }`.
  Each `Entry` has `id`, optional `display_name`, optional `command`, `aliases`,
  ordered `bindings: Vec<ProfileBinding>`, optional `catalog: Option<CatalogBinding>`
  and optional `probe`. `Entry::over` layers `display_name`/`command` when set, replaces
  `aliases`/`bindings` when non-empty, and inherits `bindings`/`catalog`/`probe` when
  absent; ids must match. `VerifiedRuntime` carries the verified bindings and resolved
  catalog binding and exposes `binding_for_profile(profile)`, `catalog_binding()`,
  `verify(entry_id, bindings, catalog, path)` and `with_launch(client_info)` (the
  custom ACP client identity only).
- Rust hub methods: `AgentsHub::{new, with_drivers, with_cwd, register_driver, cwd,
  registry, driver, runtime_handle, manifest, discover, discover_default,
  register_acp_agent, capabilities_for, capability_support_for, supported_profiles,
  pure_reasoning_support_for, structured_shot_support_for, probe_for,
  host_auth_status_for, list_models, open_session}`. Profile-scoped queries and
  `open_session` resolve the verified binding
  that owns the requested profile (`UNSUPPORTED` when absent), resolve the driver for
  that binding's transport by `same_transport` (`UNSUPPORTED` when absent, naming the
  Cargo feature when the driver is not enabled), and require
  `driver.supported_profiles().contains(&profile)` (`UNSUPPORTED` otherwise). `probe_for`
  runs the driver handshake for that profile and returns `ProbeReport` including
  `host_auth`; the hub records observed host-auth evidence per runtime binding.
  `supported_profiles(runtime)` returns, in `SessionProfile::ALL` order, every profile
  on a verified binding whose driver is registered and admits it. `list_models(runtime)`
  resolves only the host catalog binding independently of the active execution
  profile; a missing catalog binding, missing driver for its binding transport, or
  `!driver.supports_catalog(source)` returns `UNSUPPORTED` without spawning.
  `open_session` defaults an empty cwd to `hub.cwd()`, canonicalizes it, and runs one
  shared admission validator for profile, permission mode, model, resume, MCP servers
  and timeout before `driver.open` / `open_bounded`.
- Native Shell: `hub.discover()` returns opaque runtime rows plus `notInstalled`,
  `probeFailed`, `untrusted`, `spellings` (`{ spelling, entry }`) and `adaptations`
  (`{ entry, status, reason, supportedProfiles, profileBindings, catalogAvailable,
  catalogSource }`). Each `profileBindings` row is `ProfileBindingView { binding,
  profile, status, reason, driver, capabilities, supportsModelSelection, support,
  pureReasoningSupport, structuredShotSupport, hostAuth }`; `status` is `ready`,
  `unadapted` or `probe_failed`; `support` carries the binding driver's five capability
  levels or all `unobserved` when no driver is registered; `pureReasoningSupport`
  carries `zeroToolSeal` and `destinationAttestation`; `structuredShotSupport` carries
  `outputSchema`; `hostAuth` is the dedicated `HostAuthStatus` (`unobserved`, `ready`,
  `unavailable`). `supportedProfiles` is the deduplicated union of driver-admitted
  binding profiles in `SessionProfile::ALL` order; `catalogAvailable` is true only when
  discovery is verified, the catalog binding resolves to a registered driver, and
  `driver.supports_catalog(source)` holds; `catalogSource` is the recipe string when
  available.
- Native Shell hub methods (camelCase generated): `hub.inspectProfile(runtime, profile)`
  returns the single unified `ProfileBindingView` row for that verified runtime and
  profile; `hub.probeFor(runtime, profile)` returns `ProbeView` (`runtime`, `driver`,
  `profile`, `negotiated`, `support`, `supportedProfiles`, `pureReasoningSupport`,
  `structuredShotSupport`, `hostAuth`, `handshakeMs`); `hub.listModels(runtime)` is the
  host read-only catalog query; `hub.openSession(runtime, contract)` opens a session;
  `hub.registerAcpAgent(spec)` registers a custom ACP agent. There are no separate
  profile-query methods; `inspectProfile` is the single source for capabilities,
  support levels, model-selection capability and host-auth status.

## Catalog recipes and availability

`CatalogSource` is the closed production catalog recipe vocabulary; the host catalog
binding selects one binding on the same host and one source literal:

| Source | Recipe | Binding driver | Notes |
|---|---|---|---|
| `codex_model_list` | Codex app-server `modelProvider/list` plus paginated `model/list` after `initialize` | `codex` | Read-only, runtime-managed destination; no thread start or prompt. |
| `omp_rpc_available_models` | `omp --mode rpc` `get_available_models` | `omp-rpc` | Read-only; ambient `HOME`; offline `--config` overlay; no configured-file write or prompt. |
| `kimi_provider_list` | `kimi provider list --json` | `acp` | Read-only ACP host catalog recipe selected by `CatalogSource`. |
| `opencode_models` | `opencode models` | `acp` | Read-only ACP host catalog recipe selected by `CatalogSource`. |

Codex catalogs use provider IDs reported by the host. `modelProvider/list` supplies the
default and additional configured providers; paginated `model/list` reads the default
provider without an override and additional providers with `model_provider`. A
`-32601` response falls back once to `config/read`, using `config.model_provider` or
`openai`. No synthetic `codex` provider is emitted.

`Driver::supports_catalog(source)` is the driver-side declaration of accepted recipes
(`acp`: `kimi_provider_list` and `opencode_models`; `codex`: `codex_model_list`;
`omp-rpc`: `omp_rpc_available_models`; `claude`, `dsh` and `pi-rpc`: none). `dsh` has no
production catalog source and refuses with `UNSUPPORTED`; there are no test-only or
loopback catalog sources. ACP catalog selection is by `CatalogSource`, not by manifest
entry id or `DriverId`. `AdaptationView.catalogAvailable` / `catalogSource` and the Rust
`Adaptation` fields report the same availability rule. `ModelCatalog::sanitized`
removes values that cross the credential/host-detail boundary: catalog values carry no
credentials, headers or host paths; valid gateway paths and queries are preserved;
unsafe provider, model, API and URL strings are filtered before entering views, and
providers whose sanitized model list is empty are omitted. `ModelCatalog.readonly_reason`
uses `RUNTIME_MANAGED_DESTINATION` for read-only catalogs.

## Driver capability matrix

| Feature | Transport | streaming | cancel | permission_policy | mcp_injection | resume | agentic | pure_reasoning | structured_shot | listModels | model_selection |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `acp` | `acp` | yes | yes | yes | yes | yes | yes | no | no | yes | no |
| `claude` | `native_sdk` | yes | yes | no | yes | yes | yes | no | no | no | yes |
| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | yes | yes |
| `dsh` | `native_sdk` | yes | yes | no | no | no | yes | no | no | no | yes |
| `omp-rpc` | `rpc` | yes | yes | no | no | no | no | yes | no | yes | no |
| `omp-structured-shot` | `headless` | yes | yes | no | no | no | no | no | yes (Experimental) | no | yes |
| `pi-rpc` | `rpc` | yes | yes | no | no | no | yes | no | no | no | no |

The main matrix is the conservative `supported` projection of each driver's declared
capabilities and profile admission. `omp-structured-shot` is **Experimental**; the
parenthetical label is a tier marker and does not change the code-level
`output_schema` support level or `CapabilitySupport::Supported` semantics.

### Driver capability support levels

These are the same five capabilities expressed as `Driver::support()` levels
(`CapabilitySupportSet`); the matrix above is their conservative `supported` projection.

| Feature | streaming | cancel | permission_policy | mcp_injection | resume |
|---|---|---|---|---|---|
| `acp` | supported | supported | supported | supported | supported |
| `claude` | supported | supported | not_implemented | supported | supported |
| `codex` | supported | supported | supported | supported | supported |
| `dsh` | supported | supported | not_implemented | protocol_unsupported | not_implemented |
| `omp-rpc` | supported | supported | not_implemented | not_implemented | not_implemented |
| `omp-structured-shot` | supported | supported | protocol_unsupported | protocol_unsupported | protocol_unsupported |
| `pi-rpc` | supported | supported | protocol_unsupported | protocol_unsupported | protocol_unsupported |

### PureReasoning profile support

These two PureReasoning-scoped support levels are reported by
`Driver::pure_reasoning_support()` and are not part of `Capabilities` or
`CapabilitySupportSet`. `PureReasoningSupport` is also exposed as
`PureReasoningSupportView { zeroToolSeal, destinationAttestation }` over Native Shell.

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

The StructuredShot-scoped `output_schema` level is reported by
`Driver::structured_shot_support()` and is not part of `Capabilities` or
`CapabilitySupportSet`. `StructuredShotSupport` is also exposed as
`StructuredShotSupportView { outputSchema }` over Native Shell and in
`ProfileBindingView.structuredShotSupport` and `ProbeView.structuredShotSupport`.
StructuredShot turns use the session timeout; there is no request-level deadline field
and deadline enforcement is not a support level. `omp-structured-shot` is
**Experimental** as a driver/tier label while its code-level `output_schema` level stays
`supported`.

| Feature | output_schema |
|---|---|
| `acp` | protocol_unsupported |
| `claude` | not_implemented |
| `codex` | supported |
| `dsh` | protocol_unsupported |
| `omp-rpc` | protocol_unsupported |
| `omp-structured-shot` | supported |
| `pi-rpc` | protocol_unsupported |

Column meaning and derivation:

- The five capability columns (`streaming` through `resume`) in the main matrix are
  each driver's `Driver::declared()` boolean, equal to
  `Driver::support().to_capabilities()`: a bool is `yes` only when the level is
  `supported`. The primary support table carries the levels for the five core
  capabilities; the PureReasoning table carries the two levels reported by
  `Driver::pure_reasoning_support()`; the StructuredShot table carries the one level
  reported by `Driver::structured_shot_support()`.
- Level meanings: `supported` — the driver implements the behavior over its runtime
  protocol today. `not_implemented` — the runtime protocol offers a surface this driver
  does not implement yet. `protocol_unsupported` — the runtime protocol cannot prove or
  carry the capability (a hard limit, not a bug). `unobserved` (reported at runtime, not
  used in these declaration tables) — declared by the driver but not confirmed on the
  current runtime; it is not a failure: hard probe failures and untrusted files stay
  `probe_failed` adaptations (`discovery_probe_failed` or `untrusted_file`) or a probe
  refusal.
- Probe narrowing applies to handshake-derived observations: for drivers whose probe
  observes handshake features (`claude`, `codex`, `dsh`), a `supported` level not
  observed becomes `unobserved` and its negotiated bool becomes `false`; non-`supported`
  levels are unchanged. ACP narrows only `resume` from `loadSession` (advertised →
  `supported`; unadvertised/false → `protocol_unsupported`, never `unobserved`) and
  keeps `mcp_injection` `supported` from the ACP v1 mandatory stdio baseline;
  `mcpCapabilities` only gates HTTP/SSE transport selection at session mapping
  (`session/new`/`session/load`), not probe narrowing. `ProbeView`/`ProbeReport` carry
  `profile`, the driver's `supported_profiles`, `pure_reasoning_support` and
  `structured_shot_support` copied from its declaration without probe narrowing.
- Adaptation status `ready` for a `profileBindings` row means a verified installed
  runtime, a registered driver for the binding transport, and a driver that admits that
  row's profile; it makes no claim about capability levels. A host `Adaptation` emits
  one row per `(binding, profile)` pair in manifest order. Each row carries `binding`,
  `profile`, `status`, `reason`, optional `driver`, the registered driver's `support`,
  `supports_model_selection`, `pure_reasoning_support`, `structured_shot_support` and
  `host_auth` status, or all-`unobserved` support/profile-scoped levels when no driver is
  registered for the binding transport. `supported_profiles` is the deduplicated union
  of driver-admitted binding profiles in `SessionProfile::ALL` order;
  `catalog_available` is true only when discovery is `verified`, the catalog binding
  resolves to a registered driver, and `driver.supports_catalog(source)` holds;
  `catalog_source` is `Some(source)` exactly when available. The Native Shell
  `AdaptationView` exposes `profileBindings`, `supportedProfiles`, `catalogAvailable`
  and `catalogSource`; it has no flat `support` or `pureReasoningSupport` field.
- Partial-driver multi-binding host consistency: when only one binding driver of a
  multi-binding host is registered, rows for the unregistered binding report
  `unadapted` / `driver_not_registered` with all-`unobserved` support and profile-scoped
  levels, rows for the registered binding remain `ready` when verified and carry the
  driver's support/profile metadata, host `supported_profiles` contains only the
  registered and driver-admitted profile(s), and host `status` is `ready` because at
  least one binding row is `ready`.
- Profile binding admission rule: a profile-scoped query, probe or session first
  resolves the verified binding owning the requested profile, then the registered driver
  matching that binding's transport by `same_transport` (variant plus `sdk`/`protocol`,
  ignoring launch `args`), then requires
  `driver.supported_profiles().contains(&profile)`. Missing binding, missing driver or
  driver profile refusal returns `UNSUPPORTED` before any spawn. Built-in overrides:
  `acp`, `claude`, `dsh` and `pi-rpc` return `[agentic]`, `codex` returns
  `[agentic, structured_shot]`, `omp-rpc` returns `[pure_reasoning]`, and
  `omp-structured-shot` returns `[structured_shot]`. The trait default derives `agentic`
  from `streaming && cancel`, `pure_reasoning` from
  `PureReasoning::required_capabilities()` together with
  `pure_reasoning_support().is_supported()`, and `structured_shot` from
  `StructuredShotTask::required_capabilities()` together with
  `structured_shot_support().is_supported()`.
- `AllowAll` on an `agentic` session requires the driver's declared `permission_policy`
  bool to be `true` (`acp` and `codex`); `Default` is accepted by every driver. ACP
  fails closed by rejecting or cancelling, while native drivers preserve host/SDK
  default behavior. `model` is admitted on both `agentic` and `structured_shot`
  sessions (rejected with `INVALID_INPUT` on `pure_reasoning`) and requires
  `supports_model_selection()` (`codex`, `omp-structured-shot`, `dsh`, and `claude`);
  `acp`, `omp-rpc`, and `pi-rpc` report `false` for `0.1.0`. A `Some(provider)` model
  override additionally requires `supports_model_provider()` (`codex`,
  `omp-structured-shot`, `dsh`).
- `listModels` is `yes` when the driver overrides `list_models` and `supports_catalog`
  accepts at least one `CatalogSource`; a host catalog read resolves only the verified
  host catalog binding, and a driver returning false for the declared source returns
  `UNSUPPORTED` without spawning. `acp` accepts the `kimi_provider_list` and
  `opencode_models` recipes, `codex` accepts `codex_model_list`, and `omp-rpc` accepts
  `omp_rpc_available_models`. `dsh` has no production catalog source and refuses
  `UNSUPPORTED`.
- `permission_policy` means the driver routes harness permission requests and enforces
  the static mode; `AllowAll` is refused unless it is supported (`acp`, `codex`).
  Claude and DSH expose permission settings their drivers do not route
  (`not_implemented`); the Pi RPC protocol exposes only `get_state`/`prompt`/`abort`
  (`protocol_unsupported`). `omp-rpc` and `omp-structured-shot` are sealed profiles
  (`not_implemented` / `protocol_unsupported` according to their table rows).
- `zero_tool_seal` and `destination_attestation` are reported by
  `Driver::pure_reasoning_support()` and are `protocol_unsupported` for every built-in
  driver except `omp-rpc`, which reports `supported` for both. `output_schema` is
  reported by `Driver::structured_shot_support()` and is `supported` for `codex` and
  `omp-structured-shot` (**Experimental** tier label only), `not_implemented` for
  `claude`, and `protocol_unsupported` for every other built-in driver.
- `resume` means the driver accepts a caller-supplied runtime-native session or thread
  id (`SessionOptions.resume` / `ContractView.resume`) and resumes it over the runtime
  protocol after validating the token (1 to 512 ASCII graphic bytes, agentic sessions
  only). `mcp_injection` means the driver accepts validated `McpServer` /
  `McpServerView` entries for an agentic session: `stdio` with a bare name or
  trust-verified absolute `program`, bounded `args` and caller-named `env_keys`, or
  `http`/`sse` URLs; environment values for listed names are supplied from the hub
  process environment at spawn for that MCP server only and never cross Native Shell
  views, caller input or error messages. A driver admits `resume` or MCP only when its
  level is `supported`; non-agentic profiles return `INVALID_INPUT`, unsupported
  drivers return `UNSUPPORTED` before any spawn.
- `acp` `resume`/`mcp_injection` are `supported`. The probe narrows only `resume` from
  the peer's `loadSession` advertisement: advertised → `supported`, unadvertised/false
  → `protocol_unsupported` (not `unobserved`); `mcp_injection` stays `supported` from
  the ACP v1 mandatory stdio baseline, and `mcpCapabilities` only gates HTTP/SSE
  transport selection at session mapping. An unadvertised `loadSession` or MCP transport
  returns `UNSUPPORTED` before any session request. A peer rejection of `session/load`
  (resume) maps to `CAPABILITY_UNPROVEN`; a rejection of `session/new` (including when
  it carries MCP servers) maps to the classified protocol refusal (`PROTOCOL_ERROR`, or
  `CANCELLED` when the peer reports cancellation).
- `claude` `resume`/`mcp_injection` are `supported` from deterministic fixture
  evidence (`--resume <token>`, MCP config JSON with stdio/http/sse written to a `0600`
  private file in a `0700` directory and passed as the `--mcp-config` path, removed on
  close, turn error and early/spawn failure; resolved `env_keys` values never appear in
  argv, specs, views or errors). A real-binary run against an absent binary reports
  `unsupported` and never counts as a pass.
- `codex` `resume`/`mcp_injection` are `supported` through `thread/resume` and
  per-thread `config.mcp_servers` (stdio only; http/sse are refused with `UNSUPPORTED`).
- `dsh` `resume` is `not_implemented` by the shipped driver: `session/resume` works
  over the raw SDK with a shared persisted store, but the driver uses attempt-scoped
  storage removed on close and cannot recall a prior driver-created session; direct open
  and hub refuse resume with `UNSUPPORTED` before spawn. `dsh` `mcp_injection` is
  `protocol_unsupported`: the SDK JSON-RPC protocol has no MCP injection field. DSH
  resolves its default model dynamically via `dsh --profile sdk --dump-config` (no
  hardcoded model id), returns sanitized `PROBE_FAILED` on resolution failure, supports
  `model_selection` and `model_provider`.
- For `omp-rpc`, `mcp_injection` and `resume` are `not_implemented` by the sealed
  PureReasoning driver profile (`--no-session --no-tools`, hub rejects agentic), not an
  omp CLI limit. Direct opens refuse PureReasoning resume/MCP as `INVALID_INPUT` and
  agentic resume/MCP as `UNSUPPORTED` before spawn. Pi RPC is `protocol_unsupported`
  across the board (`get_state`/`prompt`/`abort` only, `--no-session` pinned).
- Probe observation: ACP narrows only `resume` from `loadSession` and keeps
  `mcp_injection` `supported` from the ACP v1 mandatory stdio baseline; `claude`,
  `codex` and `dsh` handshakes prove only the streaming/cancel stack (plus codex
  `permission_policy`), so their probe reports keep resume/MCP `unobserved` while
  `Driver::support()` and capability support keep them `supported`; `dsh` probe reports
  its honest `not_implemented` resume and `protocol_unsupported` MCP. For those
  handshake-derived probes, an unconfirmed `supported` level becomes `unobserved` and
  its negotiated bool becomes `false`; `unobserved` means declared/implemented but not
  exercised by the handshake, not a failure. `omp-rpc` has a prompt-free probe and no
  unconditional `CONSENT_MISSING`.
- `ProbeView.profile` and `ProbeReport.profile` name the execution profile the driver
  probe was invoked for, and `ProbeView.structuredShotSupport` /
  `ProbeReport.structured_shot_support` copy the driver's
  `structured_shot_support()` values without probe narrowing. `host_auth` is recorded
  separately from `support`; Rust and Native Shell both use
  `HostAuthStatus::{Unobserved, Ready, Unavailable}`, and Rust exposes
  `AgentsHub::host_auth_status_for`.

## Verification tiers

Verification tiers use exactly three labels:

- **Supported** — the driver implements the profile over its runtime protocol today and
  the behavior is exercised by deterministic fixture tests under
  `crates/agents-hub-fixtures/tests/` (ACP, Claude, Codex, DSH, `omp-rpc`,
  `omp-structured-shot` and `pi-rpc`, including handshakes, streaming frames,
  cancellation, resume/MCP wire mapping and refusals, reclaim proofs, PureReasoning
  prelude seals, omp `TurnGuard` schema/overlay handling, final-yield framing, exit
  mapping and deadline reclaim). Fixture tests use no real harness binaries,
  credentials or network. Dated live-binary results are recorded in the release
  verification log, never asserted by these contract pages.
- **Experimental** — implemented and usable, but not committed to stability.
  `omp-structured-shot` is **Experimental** in every tier context; its code-level
  `output_schema` support level remains `supported` and `CapabilitySupport::Supported`
  semantics are unchanged.
- **Detection-only** — discovery and trust verification can identify the executable,
  but no headless session wire behavior is asserted here. `pig` is Detection-only and is
  not a built-in manifest entry. Absent binaries, dry-run rows and `unsupported` results
  are never passes. CI does not execute real harness binaries.

## Custom ACP agents

Custom ACP agents are registered explicitly instead of editing the built-in manifest:

- Rust: `AgentsHub::register_acp_agent(AcpAgentSpec, &ProbeEnv)` validates the id,
  program (bare executable name or trust-chain-verified absolute path), NUL-free argv
  and optional `client_info`; resolves a bare program on the caller `PATH`; verifies
  executable trust; wraps the specification as one
  `ProfileBinding { id: "acp", profiles: [Agentic], transport: Acp { args: spec.argv } }`
  with no catalog binding; and returns one opaque `RuntimeHandle`. Build the
  specification with `AcpAgentSpec::new(id, program).with_argv(...).with_client_info(...)`;
  the custom ACP child inherits the caller environment like every other driver child.
- Native Shell: `AgentsHub.registerAcpAgent(spec)` accepts `AcpAgentSpecView { id,
  program, argv, clientInfo? }` and returns an opaque `RuntimeView`. Custom ACP child
  inheritance is the same caller-environment inheritance; no environment allowlist is
  applied.

See the [Rust quickstart](quickstart-rust.md) and [Native Shell
quickstart](quickstart-nshm.md) for call shapes.
