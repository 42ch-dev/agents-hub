# Supported harnesses

The built-in harness manifest (`crates/agents-hub/harnesses.json`, schema version 2)
declares **26 hosts** with **28 execution-profile bindings** across `acp`,
`native_sdk`, `rpc` and `headless`: 22 bindings use `acp`, 3 use `native_sdk`
(`claude`, `codex`, `dsh`), 2 use `rpc` (`omp` and `pi`), and 1 uses `headless`
(`omp-structured-shot`). `omp` is one host with an `acp` binding for `agentic`, an
`rpc` (`omp-rpc`) binding for `pure_reasoning`, and an isolated `headless` binding
for `structured_shot`. Manifest entries are declarations; an entry does not assert
that the executable is installed, adapted, or real-binary verified.

## Transport kinds

- `acp` — Agent Client Protocol over stdio, with binding `args` appended to the
  executable.
- `native_sdk` — in-process native SDK adapters (`claude`, `codex`, `dsh`).
- `rpc` — versioned JSONL RPC protocols (`omp-rpc` for `omp --mode rpc`, `pi-rpc` for
  `pi --mode rpc --no-session`).
- `headless` — one-process structured-output protocols; `omp-headless` runs
  `omp --mode json` with strict schema output and isolated per-turn state.

Each host is declared once with an ordered `bindings: Vec<ProfileBinding>` where
`ProfileBinding { id, profiles, transport }` binds one transport recipe to one or
more execution profiles; an optional `catalog: Option<CatalogBinding>`
(`{ binding, source }`) points at one binding on the same host for the host-level
read-only model catalog. Manifest validation requires `version == 2`, non-empty
bindings, unique non-empty binding ids per host, non-empty profile lists with no
duplicate profile within or across the bindings of one host, and a `catalog.binding`
that names a binding on the same host.

Discovery resolves each command and alias through login shells, verifies one
executable trust chain per host, and issues one opaque runtime handle per verified
host; the verified handle carries the ordered profile bindings and the resolved
catalog binding. A verified handle is not a capability or conformance claim.

## Built-in harnesses

| ID | Command | Aliases | Bindings | Catalog |
|---|---|---|---|---|
| `claude` | `claude` | `claude-code` | `agentic`: `agentic` → `native_sdk` (`claude`) | — |
| `codex` | `codex` | — | `agentic`: `agentic`, `structured_shot` → `native_sdk` (`codex`) | `agentic` → `codex_model_list` |
| `dsh` | `dsh` | — | `agentic`: `agentic` → `native_sdk` (`dsh`) | `agentic` → `dsh_driver_profile` |
| `omp` | `omp` | `oh-my-pi` | `acp`: `agentic` → `acp` args `--mode acp`; `pure_reasoning`: `pure_reasoning` → `rpc` (`omp-rpc`); `structured_shot`: `structured_shot` → `headless` (`omp-headless`) args `-p --mode json --output-schema-mode strict --no-session --no-tools --no-extensions --no-skills --no-rules --no-context-files --no-lsp --no-title` | `pure_reasoning` → `omp_rpc_available_models` |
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
| `pi` | `pi` | — | `agentic`: `agentic` → `rpc` (`pi-rpc`) args `--mode rpc --no-session` | — |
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
- The `omp-structured-shot` driver admits only `structured_shot` and supports
  `model_selection`. Each turn spawns one fresh `omp --mode json` process with
  strict schema output, a private `0700` `TurnGuard` directory (holding only the
  `0600` `schema.json`, `0600` `overlay.yml`, and the probe temp `cwd`), a
  no-fallback config overlay, optional `--model` selection, multi-`agent_end` retry
  recovery, and `result.details` envelope unwrapping. Ambient host config env
  (`HOME`, `XDG_*`, `OMP_AGENT_DIR`, `PI_CODING_AGENT_DIR`, `OMP_PROFILE`,
  `PI_CONFIG_DIR`) is preserved via `non_secret_env()`, and only the single
  matching `<PROVIDER>_API_KEY` from the host environment is forwarded when
  `options.model.provider` is known (never unrelated credentials, never in
  loopback or isolated test runs, and never exposed in NSHM, logs, argv or
  refusals). Only the last valid non-error `yield`
  before `agent_end` becomes a frame, and stderr is sanitized before any error
  reporting. Exit `0` succeeds only with that yield and `agent_end`; exit `2` maps
  to `INVALID_INPUT`, exits `1`/`3`/`4` map to `PROTOCOL_ERROR`, and missing or
  unexpected status is `PROTOCOL_ERROR`.
- StructuredShot support is `Supported` for `output_schema` on both `codex` and
  `omp-structured-shot`. Real-machine live verification against installed binaries
  passed for `omp` (`pure_reasoning` host-auth, `structured_shot` bare unwrapped
  JSON, `agentic` ACP within the `30s` session budget, and `list_models`) and for
  `dsh` (`agentic` `Official` via `--profile sdk --dump-config`). `codex`
  `list_models` passed; `CodexDriver` treats the synthetic `"codex"` catalog
  bucket as the runtime's default `model_provider` (omitting `model_provider` on
  `thread/start` and `thread/resume` so `list_models` → `open_session` round-trips
  cleanly while explicit non-`"codex"` providers remain strictly forwarded and
  attested), and `codex` turn completion timed out past `60s` on this host
  after `thread/start` and `turn/start` succeeded (reclaimed cleanly). `opencode`
  `list_models` passed while `opencode acp` requires provider auth env vars not
  forwarded by `AcpDriver` (`supports_model_selection()` is `false` for `0.1.0`).
  `kimi` `list_models` passed while upstream `kimi 2.7.2` ACP returned `end_turn`
  with zero message chunks even outside `agents-hub`. `claude` and `pi` are
  absent on this host and remain fixture-verified only. No real-binary conformance
  tier is enabled for `Transport::Headless`.
- `omp --mode acp` completes a promptless ACP v1 `initialize` handshake with
  `loadSession` and HTTP/SSE MCP capabilities, but ACP v1 has no stable model
  listing and exposes no model catalog; ACP `session/new` returns only `mode` and
  `thinking` config options. `available_commands_update` and `session_info_update`
  deserialize as ACP v1 `SessionUpdate` variants.
- `omp --mode acp` persists session JSONL/log artifacts under `<HOME>/.omp` even
  when `--no-session` is passed, silently ignores `-p`, `-c`, `-r` and `--model`,
  and does not use `--no-session` to avoid session files. `--session-dir` only
  relocates the JSONL file; logs and databases remain under `<HOME>/.omp`.
- The `omp` host catalog uses the `omp-rpc` binding's `get_available_models`
  recipe with ambient `HOME` (a usable default model/configuration is required),
  a catalog timeout, and bounded drained stderr; the catalog spawn passes an
  offline `--config` overlay and does not write `models.yml` or send prompts.
  PureReasoning supports both host-auth and loopback modes on `omp-rpc`: the
  8-step prelude seal and zero prompt-write refusal path remain intact, host-auth
  uses real host model metadata and forwards only the single matching provider API
  key when the provider is known, and synthetic `models.yml` generation is
  restricted to loopback and isolated test paths.
- When `omp --mode rpc` exits before emitting `ready` with no default model, the
  bounded stderr tail contains `No default model selected`; `OmpRpcDriver::list_models`
  maps that pre-ready failure to a sanitized `PROBE_FAILED`
  (`omp RPC exited before ready: no default model selected` plus a bounded stderr
  byte count, never echoing paths or secrets). Generic protocol or framing failures
  remain `PROTOCOL_ERROR` with a safe stderr summary.

## Runtime manifest and discovery queries

The manifest file is `crates/agents-hub/harnesses.json`.

- Rust: `AgentsHub::manifest()` returns `Manifest { version: 2, entries: Vec<Entry> }`.
  Each `Entry` has `id`, optional `display_name`, optional `command`, `aliases`,
  ordered `bindings: Vec<ProfileBinding>` (`{ id, profiles, transport }`), optional
  `catalog: Option<CatalogBinding>` (`{ binding, source }`) and optional `probe`.
  `Entry::over` layers `display_name`/`command` when set, replaces `aliases`/`bindings`
  when non-empty, and inherits `bindings`/`catalog`/`probe` when absent; ids must
  match. `VerifiedRuntime` carries the verified `bindings` and resolved `catalog`
  binding and exposes `binding_for_profile(profile)`, `catalog_binding()`,
  `verify(entry_id, bindings, catalog, path)` and `with_launch(client_info, env_keys)`.
- Rust hub methods: `AgentsHub::{runtime_handle, capabilities_for,
  capability_support_for, supported_profiles, pure_reasoning_support_for,
  structured_shot_support_for, probe_for, list_models, open_session}`. Profile-scoped
  queries and `open_session` resolve the verified binding that owns the requested
  profile (`UNSUPPORTED` when absent), resolve the driver for that binding's
  transport by `same_transport` (`UNSUPPORTED` when absent), and require
  `driver.supported_profiles().contains(&profile)` (`UNSUPPORTED` otherwise);
  `probe_for` runs the driver handshake for that profile and records it in the
  report. `supported_profiles(runtime)` returns, in `SessionProfile::ALL` order,
  every profile on a verified binding whose driver is registered and admits it.
  `list_models(runtime)` resolves only the host catalog binding independently of
  the active execution profile; a missing catalog binding, missing driver for its
  binding transport, or `!driver.supports_catalog(source)` returns `UNSUPPORTED`
  without spawning. `open_session` keeps the `Agentic`-only `AllowAll` permission
  policy gate (`driver.declared()`), the `model` gate
  (`supports_model_selection()`), and `validate_session_options` before
  `driver.open`.
- Native Shell: `hub.discover()` returns `spellings` rows
  (`{ spelling, entry }`, mapping each command and alias spelling to a manifest
  entry) and `adaptations` rows (`{ entry, status, reason, supportedProfiles,
  profileBindings, catalogAvailable, catalogSource }`). Each `profileBindings` row
  is `ProfileBindingView { binding, profile, status, reason, driver, support,
  pureReasoningSupport, structuredShotSupport }`; `status` is `ready`, `unadapted` or
  `probe_failed`, `support` carries the binding driver's five capability levels or
  all `unobserved` when no driver is registered for the binding transport,
  `pureReasoningSupport` carries `zeroToolSeal` and `destinationAttestation`
  levels or all `unobserved` without a driver, and `structuredShotSupport` carries
  the `outputSchema` level or `unobserved` without a driver.
  `supportedProfiles` is the deduplicated union of driver-admitted binding
  profiles in `SessionProfile::ALL` order; `catalogAvailable` is true only when
  discovery is `verified`, the catalog binding resolves to a registered driver,
  and `driver.supports_catalog(source)` holds; `catalogSource` is `Some(source)`
  exactly when available.
- Native Shell hub methods (camelCase generated): `capabilitiesFor(runtime,
  profile)`, `capabilitySupportFor(runtime, profile)`, `pureReasoningSupportFor(runtime,
  profile)`, `structuredShotSupportFor(runtime, profile)`, `probeFor(runtime, profile)`,
  host-level `supportedProfiles(runtime)`, host read-only `listModels(runtime)`,
  and `openSession(runtime, contract)`. `ProbeView` carries `runtime`, `driver`,
  `profile`, `negotiated`, `support`, `supportedProfiles`, `pureReasoningSupport`,
  `structuredShotSupport` and `handshakeMs`; its `profile` records the profile handed to
  the driver probe. `AdaptationView` has no flat `support` or
  `pureReasoningSupport` field.

## Catalog recipes and availability

`CatalogSource` is the closed catalog recipe vocabulary; the host catalog binding
selects one binding on the same host and one source literal:

| Source | Recipe | Binding driver | Notes |
|---|---|---|---|
| `codex_model_list` | Codex app-server `model/list` after `initialize` | `codex` | Read-only, runtime-managed destination; no thread start or prompt. |
| `omp_rpc_available_models` | `omp --mode rpc` `get_available_models` | `omp-rpc` | Customizable; ambient `HOME`; offline `--config` overlay; no configured-file write or prompt. |
| `kimi_provider_list` | `kimi provider list --json` | `acp` | Read-only ACP host catalog recipe selected by `CatalogSource`. |
| `opencode_models` | `opencode models` | `acp` | Read-only ACP host catalog recipe selected by `CatalogSource`. |
| `dsh_driver_profile` | Driver-injected loopback profile | `dsh` | Only when loopback model config is active; official profile returns `UNSUPPORTED`; read-only. |
| `fixture` | Scripted fixture catalog | fixture | Test-only; supports `catalog customizable` and `catalog unsupported` plans. |

`Driver::supports_catalog(source)` is the driver-side declaration of accepted
recipes (`acp`: `kimi_provider_list` and `opencode_models`; `codex`:
`codex_model_list`; `dsh`: `dsh_driver_profile` only with loopback config;
`omp-rpc`: `omp_rpc_available_models`; `claude` and `pi-rpc`: none). ACP catalog
selection is by `CatalogSource`, not by manifest entry id or `DriverId`.
`Adaptation.catalog_available` / `catalog_source` and the NSHM
`catalogAvailable` / `catalogSource` fields report the same availability rule.
Catalog values carry no credentials, headers or host paths; unsafe provider,
model, API and URL strings are filtered before entering NSHM, and providers whose
sanitized model list is empty are omitted.

## Driver capability matrix

| Feature | Transport | streaming | cancel | permission_policy | mcp_injection | resume | agentic | pure_reasoning | structured_shot | listModels | model_selection |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `acp` | `acp` | yes | yes | yes | yes | yes | yes | no | no | yes | no |
| `claude` | `native_sdk` | yes | yes | no | yes | yes | yes | no | no | no | yes |
| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | yes | yes |
| `dsh` | `native_sdk` | yes | yes | no | no | no | yes | no | no | yes (loopback profile only) | yes |
| `omp-rpc` | `rpc` | yes | yes | no | no | no | no | yes | no | yes | no |
| `omp-structured-shot` | `headless` | yes | yes | no | no | no | no | no | yes | no | yes |
| `pi-rpc` | `rpc` | yes | yes | no | no | no | yes | no | no | no | no |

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
`PureReasoningSupportView { zeroToolSeal, destinationAttestation }` over NSHM.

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
`StructuredShotSupportView { outputSchema }` over NSHM and in
`ProfileBindingView.structuredShotSupport` and `ProbeView.structuredShotSupport`.
A per-turn deadline is optional and is not a support level.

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

- The five capability columns (`streaming` through `resume`) in the main matrix
  are each driver's `Driver::declared()` boolean, equal to
  `Driver::support().to_capabilities()`: a bool is `yes` only when the level is
  `supported`. The support-level table above carries the levels for the five
  core capabilities, the PureReasoning profile support table carries the two
  levels reported by `Driver::pure_reasoning_support()`, and the StructuredShot
  profile support table carries the one level reported by
  `Driver::structured_shot_support()`.
- Level meanings: `supported` — the driver implements the behavior over its
  runtime protocol today. `not_implemented` — the runtime protocol offers a
  surface, but this driver does not implement it yet (planned).
  `protocol_unsupported` — the runtime protocol cannot prove or carry the
  capability (a hard limit, not a bug). `unobserved` (reported at runtime, not
  used in these tables) — declared by the driver but not confirmed on
  this host (re-probe or version check); it is not a failure: hard probe
  failures and untrusted files stay `probe_failed` adaptation
  (`discovery_probe_failed` or `untrusted_file`) or a probe refusal.
- Probe narrowing applies to handshake-derived observations: for drivers whose
  probe observes handshake features (`claude`, `codex`, `dsh`), a `supported` level
  not observed becomes `unobserved` and its negotiated bool becomes `false`;
  non-`supported` levels are unchanged. ACP narrows only `resume` from
  `loadSession` (advertised → `supported`; unadvertised/false →
  `protocol_unsupported`, never `unobserved`) and keeps `mcp_injection` `supported`
  from the ACP v1 mandatory stdio baseline; `mcpCapabilities` only gates HTTP/SSE
  transport selection at session mapping (`session/new`/`session/load`), not probe
  narrowing. `ProbeView` and `ProbeReport` carry `profile`, the driver's
  `supported_profiles`, `pure_reasoning_support` and `structured_shot_support`
  values copied from its declaration without probe narrowing.
- `adaptation` status `ready` for a `profileBindings` row means a verified installed
  runtime, a registered driver for the binding transport, and a driver that admits
  that row's profile; it makes no claim about capability levels and never implies
  any capability is `supported`. A host `Adaptation` emits one row per
  `(binding, profile)` pair in manifest order. Each row carries `binding`,
  `profile`, `status`, `reason`, optional `driver`, and the registered driver's
  `support`, `pure_reasoning_support` and `structured_shot_support` levels, or all
  `unobserved` support and profile-scoped levels when no driver is registered for
  the binding transport. `supported_profiles` is the deduplicated union of
  driver-admitted binding profiles in `SessionProfile::ALL` order;
  `catalog_available` is true only when discovery is `verified`, the catalog
  binding resolves to a registered driver, and `driver.supports_catalog(source)`
  holds; `catalog_source` is `Some(source)` exactly when available. The NSHM
  `AdaptationView` exposes `profileBindings`, `supportedProfiles`,
  `catalogAvailable` and `catalogSource`; it has no flat `support` or
  `pureReasoningSupport` field.
- Partial-driver multi-binding host consistency: when only one binding driver of a
  multi-binding host is registered, rows for the unregistered binding report
  `unadapted` / `driver_not_registered` with all-`unobserved` support and
  profile-scoped levels, rows for the registered binding remain `ready` when
  verified and carry the driver's support/profile metadata, host
  `supported_profiles` contains only the registered and driver-admitted profile(s),
  and host `status` is `ready` because at least one binding row is `ready`.
- Profile binding admission rule: a profile-scoped query, probe or session first
  resolves the verified binding owning the requested profile, then the registered
  driver matching that binding's transport by `same_transport` (variant plus
  `sdk`/`protocol`, ignoring launch `args`), then requires
  `driver.supported_profiles().contains(&profile)`. Missing binding, missing
  driver or driver profile refusal returns `UNSUPPORTED` before any spawn. Built-in
  overrides: `acp`, `claude`, `dsh` and `pi-rpc` return `[agentic]`, `codex`
  returns `[agentic, structured_shot]`, `omp-rpc` returns `[pure_reasoning]`, and
  `omp-structured-shot` returns `[structured_shot]`. The trait default derives
  `agentic` from `AgenticSession::required_capabilities()`, `pure_reasoning` from
  `PureReasoning::required_capabilities()` together with
  `pure_reasoning_support().is_supported()`, and `structured_shot` from
  `StructuredShotTask::required_capabilities()` together with
  `structured_shot_support().is_supported()`.
- `AllowAll` on an `agentic` session requires the driver's `declared()`
  `permission_policy` bool to be `true` (`acp` and `codex`); `model` is admitted
  on both `agentic` and `structured_shot` sessions (rejected with `INVALID_INPUT`
  on `pure_reasoning`) and requires `supports_model_selection()` (`codex`,
  `omp-structured-shot`, `dsh`, and `claude`). `acp`, `omp-rpc`, and `pi-rpc`
  report `supports_model_selection()` as `false` for `0.1.0` (ACP
  `configOptions`-based selection for `opencode` and `kimi` is future work).
  `structured_shot` includes `codex` and `omp-structured-shot`.
- `listModels` is `yes` when the driver overrides `list_models` and
  `supports_catalog` accepts at least one `CatalogSource`; a host catalog read
  resolves only the verified host catalog binding, and a driver returning false
  for the declared source returns `UNSUPPORTED` without spawning. `acp` accepts
  the `kimi_provider_list` and `opencode_models` recipes, `codex` accepts
  `codex_model_list`, `omp-rpc` accepts `omp_rpc_available_models`, and `dsh`
  accepts `dsh_driver_profile` only when its configured loopback profile is active
  (`DshDriver::with_model_config`); otherwise `dsh` refuses `UNSUPPORTED`.
- `permission_policy` means the driver routes harness permission requests and enforces
  `PermissionMode`; `AllowAll` is refused unless it is `supported` (`acp`, `codex`).
  Claude and DSH expose permission settings their drivers do not route
  (`not_implemented`); the observed PiRPC protocol is `get_state`/`prompt`/`abort`
  only (`protocol_unsupported`).
- `zero_tool_seal` and `destination_attestation` are reported by
  `Driver::pure_reasoning_support()` and are `protocol_unsupported` for every
  built-in driver except `omp-rpc`, which reports `supported` for both
  (PureReasoning seal and attestation). The Codex and ACP destination
  attestation audits kept `protocol_unsupported`: Codex thread responses echo
  `model`/`modelProvider` labels only (no provider wire API or base URL) and ACP
  initialize advertises no destination attestation.
- `output_schema` is reported by `Driver::structured_shot_support()` and is
  `supported` for `codex` and `omp-structured-shot`, `not_implemented` for
  `claude`, and `protocol_unsupported` for every other built-in driver. A
  StructuredShot task deadline is optional and is not a support level.
- `resume` means the driver accepts a caller-supplied runtime-native session or
  thread id (`SessionOptions.resume` / `ContractView.resume`) and resumes it over
  the runtime protocol after validating the token (1 to 512 ASCII graphic bytes,
  agentic sessions only). `mcp_injection` means the driver accepts validated
  `McpServer` / `McpServerView` entries for an agentic session: `stdio` with a
  bare `program`, bounded `args` and `env_keys` names only, or `http`/`sse` URLs;
  environment values are read inside the kernel from the hub process environment
  at spawn for the listed keys only and never cross NSHM, caller input or error
  messages. A driver admits `resume` or MCP only when its level is `supported`;
  non-agentic profiles return `INVALID_INPUT`, unsupported drivers return
  `UNSUPPORTED` before any spawn.
- `acp` `resume`/`mcp_injection` are `supported`, and ACP uses a `30s`
  `SESSION_BUDGET` and `45s` `HANDSHAKE_BUDGET`. The probe narrows only `resume`
  from the peer's `loadSession` advertisement: advertised → `supported`,
  unadvertised/false → `protocol_unsupported` (not `unobserved`). `mcp_injection`
  stays `supported` from the ACP v1 mandatory stdio baseline; `mcpCapabilities`
  only gates HTTP/SSE transport selection at session mapping (`mcpServers` in
  `session/new` and `session/load`; stdio always, http/sse only when advertised).
  An unadvertised `loadSession` or MCP transport returns `UNSUPPORTED` before any
  session request. A peer rejection of `session/load` (resume) maps to
  `CAPABILITY_UNPROVEN`; a rejection of `session/new` (including when it carries
  MCP servers) maps to the classified protocol refusal (`PROTOCOL_ERROR`, or
  `CANCELLED` when the peer reports cancellation). Installed
  opencode (http only) and kimi (http and sse) advertise `loadSession` and report
  `supported` in real loopback probe rows.
- `claude` `resume`/`mcp_injection` are `supported` from fixture config-file
  evidence (`--resume <token>`, MCP config JSON with stdio/http/sse written to a
  0600 private file in a 0700 directory and passed as the `--mcp-config` path,
  removed on close, turn error and early/spawn failure; resolved `env_keys`
  values never appear in argv, specs, views or errors). The real `claude` binary
  is absent on this host, so claude has no real-binary row and its real
  conformance stays `unsupported` (disclosed).
- `codex` `resume`/`mcp_injection` are `supported` through `thread/resume` and
  per-thread `config.mcp_servers` (stdio only; http/sse are refused with
  `UNSUPPORTED`). Real loopback rows on installed codex-cli 0.177.4 prove
  thread resume and MCP config injection in a private HOME with zero credentials.
- `dsh` `resume` is `not_implemented` by the shipped driver: `session/resume`
  works over the raw SDK with a shared persisted store (runtime falsifier only),
  but the driver allocates an attempt-scoped private HOME/DSH_HOME removed on
  close, so it cannot recall a prior driver-created session. Direct open and hub
  refuse resume with `UNSUPPORTED` before spawn. DSH `mcp_injection` is
  `protocol_unsupported`: the SDK JSON-RPC protocol has no MCP injection field.
  The installed SDK profile mounts an MCP manager configurable through a
  profile/home patch, but the driver authors no profile patches and refuses
  non-empty MCP servers with `UNSUPPORTED`. DSH resolves its default model
  dynamically via `dsh --profile sdk --dump-config` (no hardcoded model id),
  returns sanitized `PROBE_FAILED` on resolution failure, supports
  `model_selection`, and forwards the single matching `<PROVIDER>_API_KEY` only
  under `ModelConfig::Official` (never in loopback mode).
- For `omp-rpc`, `mcp_injection` and `resume` are `not_implemented` by the sealed
  PureReasoning driver profile (`--no-session --no-tools`, hub rejects agentic),
  not an omp CLI limit; the omp CLI exposes resume/session flags for its own
  profiles. Direct opens refuse PureReasoning resume/MCP as `INVALID_INPUT` and
  agentic resume/MCP as `UNSUPPORTED` before spawn, and the real omp boundary row
  observes zero spawns. PiRPC is `protocol_unsupported` across the board
  (`get_state`/`prompt`/`abort` only, `--no-session` pinned); its binary is
  absent on this host.
- Probe observation: an ACP probe narrows only `resume` from the peer's
  `loadSession` advertisement (advertised → `supported`; unadvertised/false →
  `protocol_unsupported`, never `unobserved`) and keeps `mcp_injection` `supported`
  from the ACP v1 mandatory stdio baseline; `mcpCapabilities` only gates HTTP/SSE
  transport at session mapping, not probe narrowing. `claude`, `codex` and `dsh`
  handshakes prove only the streaming/cancel stack (plus codex
  `permission_policy`), so `claude`/`codex` probe reports keep resume/MCP
  `unobserved` while `Driver::support()` and `capabilitySupport` keep them
  `supported`; `dsh` probe reports its honest `not_implemented` resume and
  `protocol_unsupported` MCP. For those handshake-derived probes, a `supported`
  level not observed becomes `unobserved` and its negotiated bool becomes `false`;
  `unobserved` means implemented/declared but not exercised by the handshake, not
  a failure, and re-probe or session evidence confirms it. `omp-rpc` probe refuses
  `CONSENT_MISSING` before any report, so its levels are read through `support()`
  or `capabilitySupportFor`; its `ProbeReport.profile` records the requested
  profile when a report is produced.
- `ProbeView.profile` and `ProbeReport.profile` name the execution profile the
  driver probe was invoked for, and `ProbeView.structuredShotSupport` /
  `ProbeReport.structured_shot_support` copy the driver's
  `structured_shot_support()` values without probe narrowing.

## Verification tiers

- **Manifest-declared (all 26 hosts):** every host is part of the built-in manifest and
  manifest validation. This says nothing about whether a binary is installed on a host.
- **Fixture-verified:** deterministic fixture tests under
  `crates/agents-hub-fixtures/tests/` exercise wire behavior for ACP, Claude, Codex,
  DSH, `omp-rpc`, `omp-structured-shot` and `pi-rpc`, including handshakes,
  streaming frames, cancellation, resume/MCP wire mapping and refusals, reclaim
  proofs, PureReasoning prelude seals, private omp `TurnGuard` schema/overlay handling,
  final-yield framing, exit mapping and deadline reclaim, and a two-profile host
  wrapper proving one runtime handle serving ACP `agentic`, `omp-rpc`
  `pure_reasoning` and a host read-only catalog. The omp `structured_shot` route
  is exercised separately by `omp_structured_shot_driver.rs`. Fixture tests use
  no real harness binaries, credentials or network and never count as
  real-binary verification; claude resume/MCP is fixture-only because the real
  binary is absent on this host. Real-machine live verification passed for `omp`
  (`list_models`, host-auth `pure_reasoning`, bare unwrapped `structured_shot`,
  and `agentic` ACP within the `30s` session budget) and `dsh` (`agentic`
  `Official` via `--dump-config`), with clean `ReclaimProof`s. `codex`
  `list_models` passed (turns stalled past `60s` on this host after
  `thread/start` and `turn/start` succeeded); `opencode` `list_models` passed
  (`opencode acp` requires provider auth env vars not forwarded by `AcpDriver`
  for `0.1.0`); `kimi` `list_models` passed (upstream `kimi 2.7.2` ACP returned
  `end_turn` with zero message chunks); `claude` and `pi` are absent on this host
  (fixture-verified only).
- **Real-binary-verified:** per-host runs use `scripts/real-binary-matrix.sh` in `host`,
  `container` (requires `nix develop`) or `dry-run` mode, driven by pinned rows in
  `scripts/real-binary-matrix.json` and the `agents-hub-conformance` runner with a
  private HOME and minimal environment allowlist. Results are reported per host and per
  entry. Absent binaries, dry-run rows and `unsupported` results are never passes. CI
  does not execute real harness binaries. The `claude` entry's real conformance
  currently reports `unsupported`. `pig` is detection-only and is not a built-in
  harness in `harnesses.json`.

## Custom ACP agents

Custom ACP agents are registered explicitly instead of editing the built-in manifest:

- Rust: `AgentsHub::register_acp_agent(AcpAgentSpec, &ProbeEnv)` validates the id,
  bare program name, argv, client identity and forwarded environment keys, resolves the
  program on the login PATH, verifies executable trust, wraps the specification as one
  `ProfileBinding { id: "acp", profiles: [Agentic], transport: Acp { args: spec.argv } }`
  with no catalog binding, and returns one opaque `RuntimeHandle`.
- Native Shell: `AgentsHub.registerAcpAgent(spec)` accepts the same fields as
  `AcpAgentSpecView` and returns an opaque `RuntimeView`.

See the [Rust quickstart](quickstart-rust.md) and [Native Shell
quickstart](quickstart-nshm.md) for call shapes.
