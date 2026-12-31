# Supported harnesses

The built-in manifest `crates/agents-hub/harnesses.json` (schema version 2) declares
26 hosts and 29 execution-profile bindings across `acp`, `native_sdk`, `rpc`, and
`headless` transports. Twenty-three bindings use `acp`, three use `native_sdk`
(`claude`, `codex`, and `dsh`), two use `rpc` (`omp-rpc` and `pi-rpc`), and one uses
`headless` (`omp-structured-shot`).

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

- **Pure-Rust `PATH` scan.** Discovery scans your merged `PATH` in pure Rust with cross-platform `PathEnrichment`. Heuristic directories are appended after the caller's `PATH`, while explicit `extra_dirs` are prepended before it; candidates include Nix profile directories (`~/.nix-profile/bin`, `~/.local/state/nix/profile/bin`, `/etc/profiles/per-user/$USER/bin`, `/nix/var/nix/profiles/default/bin`, `/run/current-system/sw/bin`) and, on macOS, `/etc/paths` plus sorted `/etc/paths.d/*` entries.
- **Explicit overrides.** `DiscoveryOptions` (`login_shell`, `extra_dirs`) provides `::new()`, `with_login_shell(bool)`, and `with_extra_dirs(Vec<PathBuf>)` for `AgentsHub::discover_with_options` (and `hub.discover_with_options(options)`). `Discovery::run_with_login_shell` is the explicit direct-manifest login-shell entry point, running the user shell under the real `HOME`.
- **Windows and trust verification.** On Windows, bare command names resolve through case-insensitive `PATHEXT` extensions (`.exe` first; default `.COM;.EXE;.BAT;.CMD`), and `.cmd`/`.bat` programs run through a validated batch path that rejects `cmd.exe` metacharacters and quoting hazards with `INVALID_INPUT` without echoing argv. Discovery verifies one executable trust chain per host and issues one opaque runtime handle carrying the host's ordered profile bindings and resolved catalog binding. A verified handle proves discovery and trust, not capability or conformance.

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
- `omp-structured-shot` admits only `structured_shot` and supports `--model` selection with a no-fallback overlay and multi-`agent_end` retry recovery. Its code-level `output_schema` support is `Supported`, backed by the dated `2026-12-30` single-local-host evidence across the installed mainstream CLIs (`omp 19.8.16` `structured_shot` Tier-1 pass plus the dedicated real-`omp` scripted loopback matrix pass) recorded under [Verification tiers](#verification-tiers).
- Each `omp-structured-shot` turn spawns a fresh `omp --mode json` process. It uses the ambient host `HOME`, strict schema output, a private `0700` `TurnGuard` directory holding only `0600` `schema.json` and `0600` `overlay.yml` plus the probe `cwd`, and a no-fallback config overlay. Only an outer `result.details.status` of `"success"` with terminal `details.data` completes a turn. That data is returned verbatim. It reports `supports_session_env() == true` and applies `SessionOptions.env` (`ContractView.env`) as an overlay on the inherited caller environment for each fresh process; values are redacted from `Debug` and never cross views or refusals.
- Missing or non-terminal data, `aborted`, malformed status, `isError: true`, and exit `4` without a valid yield map to sanitized `PROTOCOL_ERROR` refusals. Exit `2` maps to `INVALID_INPUT`, and exits `1`, `3`, and `4` map to `PROTOCOL_ERROR`. The prompt goes only to stdin, and stderr is sanitized.
- `omp --mode acp` completes a promptless ACP v1 `initialize` handshake with `loadSession` and HTTP and SSE MCP capabilities. ACP v1 has no stable model listing, so this binding exposes no model catalog.
- `omp --mode acp` persists session artifacts under `<HOME>/.omp` even with `--no-session`. It ignores `-p`, `-c`, `-r`, and `--model`. `--session-dir` moves only the JSONL file, while logs and databases stay under `<HOME>/.omp`.
- The host catalog runs `get_available_models` through the `omp-rpc` binding with ambient `HOME`, an offline `--config` overlay, a catalog timeout, bounded drained stderr, and no prompt. `omp-rpc` is sealed with `--no-session --no-tools` and supports `zero_tool_seal`, `destination_attestation`, and `get_available_models`.
- When `omp --mode rpc` exits before emitting `ready` with `No default model selected` in the stderr tail, `OmpRpcDriver::list_models` returns a sanitized `PROBE_FAILED` with a bounded stderr byte count and no echoed paths or secrets. Other protocol or framing failures remain `PROTOCOL_ERROR`.

## Logos and presentation

Every built-in entry has static presentation metadata and an icon in
`crates/agents-hub/assets/harnesses/`:

- 25 entries ship official SVG assets (`<id>.svg`, `viewBox="0 0 24 24"`,
  `currentColor`), sourced from `lobehub/lobe-icons` and `can1357/oh-my-pi` under
  the MIT license with pinned commits recorded in
  `assets/harnesses/provenance.json`; see `NOTICE` for attribution.
- `prime-agent` has no official asset and uses the deterministic monogram fallback
  with initials `PA`.
- `provenance.json` also records each entry's short name, vendor, and light/dark
  accent colors. The built-in manifest supplies display name, homepage,
  login/install hints, aliases, transports, and profiles.

Rust callers with the `brand-assets` feature (default for `agents-hub`, always
enabled for `agents-hub-nshm`) use `agents_hub::brand::{catalog, get, icon,
icon_or_fallback}`: `catalog()` returns 26 `HarnessPresentation` rows in manifest
order, `get` and `icon` resolve ids, commands, and aliases case-insensitively in
O(1), and `icon_or_fallback` derives a deterministic one- or two-character
monogram for custom entries. `HarnessIcon::data_uri()` returns a percent-encoded
SVG data URI. Native Shell apps use the static `AgentsHub.harnessCatalog()`,
`harnessMeta()`, `harnessIcon()`, and `harnessIconOrFallback()` methods; the CLI
exposes the same data through `agents-hub harnesses`. Brand data stays out of
discovery, doctor, and session payloads.

## Runtime manifest and discovery queries

Manifest and input types are public constructible data (`::new()` and `with_*()`
builders or public fields on `Manifest`, `Entry`, `ProfileBinding`, `CatalogBinding`,
`Destination`, `ModelSelection`, `StructuredShotTask`, `AcpAgentSpec`, `ClientInfo`,
`McpServer`, `ProbeEnv`, and `SessionOptions`). `AgentsHub::manifest()` returns
`Manifest { version: 2, entries: Vec<Entry> }`; each `Entry` carries `id`, optional
`display_name`/`command`, `aliases`, ordered `bindings`, and optional `catalog`
(`Entry::over` layers set fields and inherits absent ones). `VerifiedRuntime` exposes
`binding_for_profile(profile)`, `catalog_binding()`, `verify(...)`, and
`with_launch(client_info)`.

`AgentsHub` provides `discover`, `discover_default`, `discover_with_options`,
`register_acp_agent`, `inspect_profile`, `inspect_profile_binding`, `capabilities_for`,
`capability_support_for`, `supported_profiles`, `pure_reasoning_support_for`,
`structured_shot_support_for`, `probe_for`, `probe_for_binding`, `host_auth_status_for`,
`host_auth_status_for_binding`, `list_models`, `open_session`, and `run_once`, plus
`with_drivers`/`register_driver`. `Session` exposes `id()`, `capabilities()`,
`resume_token()`, `steer(prompt)`, `advertised_models()`, `current_model()`,
`set_model(selection)`, `cancel()`, `turn()`, and `close()`.

Profile resolution picks the verified binding owning the profile (manifest order when
omitted; explicit blank/unknown/non-owning `binding` returns `INVALID_INPUT`), resolves
a registered driver by `same_transport` (`UNSUPPORTED` with a feature hint), and
checks `driver.supported_profiles()`. `probe_for` / `probe_for_binding` record
`host_auth`; built-in probe facts and auth classification live in [host-owned
authentication](concepts-and-security.md#host-owned-authentication-and-sanitized-refusal).
`list_models(runtime)` reads only the verified host catalog binding (unissued handles
return `UNKNOWN_RUNTIME`); catalog resolution and tier classification are in
[Catalog recipes and availability](#catalog-recipes-and-availability), with
`ModelCatalog::sanitized()` as the single sanitize authority.

Native Shell `hub.discover(options?)` accepts optional `DiscoveryOptionsView`
(`{ loginShell?: boolean; extraDirs?: string[] }`) and returns opaque `runtimes`,
failure buckets, `spellings`, and `adaptations`. Each `AdaptationView` carries `entry`,
`status`, `reason`, `supportedProfiles`, `profileBindings`, `catalogAvailable`,
`catalogSource`, `catalogTier`, and `catalogReason`; each `ProfileBindingView` carries
`binding`, `profile`, `status` (`ready`, `unadapted`, `probe_failed`), `reason`,
`driver`, `capabilities`, model-selection flags, `support`, profile-scoped support,
and `hostAuth`. Unregistered transport rows report `unobserved` support. Closed enums
are `PropEnum` string-literal unions; `McpServerView`, `ApprovalDecisionView`, and
`ContentBlockView` are tagged unions. See the [Native Shell quickstart](quickstart-nshm.md)
for field-level shapes.

### Interactive approvals, multimodal turns and session controls

`PermissionMode::Interactive` routes to `SessionOptions.approval_handler` (Rust) or
`onApproval` (Native Shell) and is fail-closed on a missing handler, error, timeout
(`ContractView.approvalTimeoutMs`, default 300 seconds), or `Cancel`.
`TurnRequest::Multimodal` / `TurnRequestView.attachments` carry
`ContentBlock`/`ContentBlockView` blocks on `agentic` turns. `Session::resume_token()` /
`steer()`, `SessionOptions`/`ContractView` sandbox policy, instructions, max turns, env,
and MCP `header_env_keys`, lossless frames/usage/refusals (`MAX_BYTES_PER_TURN = 64 MiB`),
and sanitized `DiscoveryFailureReason` categories follow the [session options and single
deadline](concepts-and-security.md#session-options-and-the-single-deadline),
[interactive approvals](concepts-and-security.md#interactive-approvals), and [frames and
opaque boundary](concepts-and-security.md#frames-payload-fidelity-and-the-opaque-boundary)
contracts.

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

Open sessions expose `advertised_models()` and `current_model()` independently of
headless `list_models`; `set_model(selection)` switches in place on `acp`, `codex`,
and `pi-rpc` and returns `UNSUPPORTED` elsewhere. `session_advertised` tiers query
session models instead of treating the host as catalog-less. Per-driver rules and
native-shape details live in [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

## Driver capability matrix

| Feature | Transport | streaming | cancel | permission_policy | mcp_injection | resume | agentic | pure_reasoning | structured_shot | listModels | model_selection |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `acp` | `acp` | yes | yes | yes | yes | yes | yes | no | no | no | yes |
| `claude` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | no | yes |
| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | yes | yes |
| `dsh` | `native_sdk` | yes | yes | no | no | yes | yes | no | no | yes | yes |
| `omp-rpc` | `rpc` | yes | yes | no | no | no | no | yes | no | yes | no |
| `omp-structured-shot` | `headless` | yes | yes | no | no | no | no | no | yes | no | yes |
| `pi-rpc` | `rpc` | yes | yes | no | no | yes | yes | no | no | yes | yes |

The matrix above is the conservative `supported` projection of each driver's
declared capabilities and profile admission.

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
support level. `omp-structured-shot` reports `output_schema` as `supported`.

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
`pure_reasoning` and `structured_shot` turns and returns `INVALID_INPUT` on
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

- **`supported`:** the driver implements the behavior over its runtime protocol.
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
- **`Interactive`** on an `agentic` session requires `permission_policy` (`acp`, `claude`, `codex`), routes to `ApprovalHandler` / `onApproval`, and is fail-closed on a missing handler, error, timeout, or `Cancel`; other drivers refuse `UNSUPPORTED` before spawn. `Interactive` and `AllowAll` return `INVALID_INPUT` on non-agentic profiles.
- **`Default`** is accepted by every driver and never widens permissions. Per-driver behavior (ACP fail-closed, Codex sandbox pinning and `ApprovalsReviewer::User`, Claude routing, drivers without permission routing) is defined once in [permission mode rules](concepts-and-security.md#permission-modes).
- **Model override.** `model` is admitted on `agentic` and `structured_shot` and returns `INVALID_INPUT` on `pure_reasoning`. It requires `supports_model_selection()` (`acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`). A `Some(provider)` override also requires `supports_model_provider()` (`acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`); optional `reasoning_effort` and `service_tier` follow `supports_reasoning_effort()` and `supports_service_tier()` (`codex` only). Unsafe values return `INVALID_INPUT`; unsupported overrides return `UNSUPPORTED`. The kernel does not require catalog membership: pass a real provider ID when known, never `"host_managed"`, and omit `provider` for a `host_managed`-only catalog. See [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

### Resume and MCP injection by driver

`resume` means the driver accepts a runtime-native session or thread ID in
`SessionOptions.resume` (Native Shell `ContractView.resume`) after validating a 1 to
512-byte ASCII graphic token on an `agentic` session. `mcp_injection` means the driver
accepts validated `McpServer` (Native Shell `McpServerView`) entries for an `agentic`
session. Non-agentic profiles return `INVALID_INPUT` for `resume` or MCP servers, and
drivers whose level is not `Supported` return `UNSUPPORTED` before spawning.

- **`acp`:** `resume` and `mcp_injection` are `supported`. Probe narrows `resume` by `loadSession` or `sessionCapabilities.resume`. An unadvertised `session/resume` / `session/load` or MCP transport returns `UNSUPPORTED` before any session request. Peer rejection of `session/resume` or `session/load` maps to `CAPABILITY_UNPROVEN`, and peer rejection of `session/new` maps to `PROTOCOL_ERROR` or `CANCELLED` when the peer cancels.
- **`claude`:** `permission_policy`, `resume`, `mcp_injection`, and `structured_shot` are `supported` through the `claude-codes` SDK (including `--resume <token>` and `--mcp-config` on `stdio`, `http`, and `sse`) and exercised by deterministic fixture tests in CI. Claude routes tool permission requests: `AllowAll` allows them, `Interactive` asks the approval handler, while `DenyAll` and `Default` deny them with the session permission policy reason. The MCP config JSON is written to a `0600` file in a `0700` directory and removed on close or failure. Resolved `env_keys` values never appear in argv, specs, views, or errors.
- **`codex`:** `resume` and `mcp_injection` are `supported` through `thread/resume` and per-thread `config.mcp_servers`. The Codex SDK lacks typed HTTP MCP config, so Codex supports `stdio` MCP only and refuses `http` and `sse` with `UNSUPPORTED`. Codex routes approval requests through `ApprovalHandler` under `Interactive`, accepts them under `AllowAll`, and declines or denies them under `Default`; `DenyAll` pins a read-only sandbox when no explicit `SandboxPolicy` is given.
- **`dsh`:** `resume` is `supported`; `permission_policy` stays `not_implemented` because the DeepSeek Harness SDK lacks an approval API; `mcp_injection` stays `protocol_unsupported` in the SDK JSON-RPC protocol and is refused before spawn. DSH resolves its default model dynamically through `dsh --profile sdk --dump-config`, returns sanitized `PROBE_FAILED` when resolution fails, and supports `model_selection` and model provider overrides.
- **`omp-rpc` and `omp-structured-shot`:** `resume` and `mcp_injection` are not part of their sealed profile contracts. Direct opens refuse `resume` and MCP on `pure_reasoning` with `INVALID_INPUT` and on unsupported profiles with `UNSUPPORTED` before spawn.
- **`pi-rpc`:** `resume` is `supported`, while `permission_policy`, `mcp_injection`, and the `PureReasoning` 8-step seal remain `protocol_unsupported`. `PiRpcSession::available_models()` queries `get_available_models` on an open session. `pi-rpc` also accepts `CatalogSource::PiRpcAvailableModels` (`pi_rpc_available_models`) through `supports_catalog`, so `Driver::list_models` returns a customizable catalog (with `recipes` fallback).

### Known upstream gaps

- The DeepSeek Harness SDK (`dsh`) has no approval API (`permission_policy: not_implemented`).
- ACP stable v1 `UsageUpdate` lacks turn token counts without `unstable_token_usage`.
- `pi-rpc` lacks a `PureReasoning` 8-step seal (`protocol_unsupported`).
- The Codex SDK (`codex`) lacks typed HTTP MCP configuration (`stdio` MCP only).
- `omp-structured-shot` live evidence is dated `2026-12-30` on one local host (`omp 19.8.16` `structured_shot` Tier-1 pass plus the dedicated real-`omp` scripted loopback matrix pass); multi-host and multi-version confidence is not claimed (see [Verification tiers](#verification-tiers)).

## Verification tiers

A manifest entry is a declaration, not a verification result. Every built-in
harness is covered by deterministic fixture tests under
`crates/agents-hub-fixtures/tests/` (handshakes, frames, cancellation, resume/MCP
wire mapping, refusals, reclaim proofs, PureReasoning seals, `omp` `TurnGuard`,
final-yield framing, exit mapping, and timeout reclaim) without real harness
binaries, credentials, or network calls. Live evidence is grouped separately from
those fixture guarantees:

### Live-verified (single local host, 2026-12-30)

Nine installed non-`claude` hosts were exercised on one local macOS `26.6.2` arm64 host
on `2026-12-30`. Every installed host passed discovery/trust and Tier-1, returned a
`list_models` catalog with zero dropped entries and no leaked values, and reclaimed
cleanly (`survivors=0`). Seven hosts completed a live full turn (`Live-verified Full
Turn`) with streamed frames, cooperative cancel latency, and clean reclaim. Conformance
Tier-2 is implemented only for `omp`, `codex`, and `opencode`; `codex` and `opencode`
passed Tier-1 and Tier-2 loopback while their live real-model turns timed out with zero
frames, and the other hosts are Tier-2 N/A rather than failed. Across all 26 manifest
hosts the tiers add up as:

- **7 Live-verified Full Turn:** `agy`, `qodercli`, `kimi`, `pi`, `dsh` (both
  bindings), `cursor-agent`, `omp` (`acp`)
- **2 Tier-2 loopback baseline:** `codex`, `opencode`
- **1 SDK-supported (`claude-codes`):** `claude`
- **16 Unverified community ACP claims:** `hermes`, `devin`, `grok`, `qwen`,
  `copilot`, `amp`, `kiro-cli`, `kilo`, `vibe-acp`, `codebuddy`, `goose`, `gemini`,
  `mastracode`, `muse`, `command-code`, `prime-agent`

| Host | Version | Bindings | Live turn | Tier-1 / Tier-2 | Cancel latency | `list_models` | Reclaim |
|---|---|---|---|---|---|---|---|
| `agy` | `1.6.5` | `agentic` → `acp` | Live-verified Full Turn (`end_turn`) | Tier-1 pass; Tier-2 N/A | `5 ms` | ok: 1 provider / 23 models | clean |
| `qodercli` | `1.1.103` | `agentic` → `acp` | Live-verified Full Turn (`end_turn`) | Tier-1 pass; Tier-2 N/A | `3 ms` | ok: 1 provider / 20 models | clean |
| `kimi` | `2.7.2` | `agentic` → `acp` | Live-verified Full Turn (`end_turn`) | Tier-1 pass; Tier-2 N/A | `7 ms` | ok: 1 provider / 4 models | clean |
| `pi` | `1.10.0` | `agentic` → `pi-rpc` | Live-verified Full Turn (`end_turn`) | Tier-1 pass; Tier-2 N/A | `12 ms` | ok: 5 providers / 29 models | clean |
| `dsh` | `0.4.0-rc.1` | `agentic` → `dsh` (`native_sdk`) and `acp` (`--profile acp`) | Live-verified Full Turn (both bindings) | Tier-1 pass (both bindings); Tier-2 N/A | `206 ms` (`native_sdk`) / `23 ms` (`acp`) | host-level `default_only`: 1 provider / 1 model | clean |
| `cursor-agent` | `2026.11.22-e9042b2` | `agentic` → `acp` | Live-verified Full Turn (`end_turn`) | Tier-1 pass; Tier-2 N/A | `10 ms` | ok: 1 provider / 43 models | clean |
| `omp` | `omp/19.8.16` | `acp` (`--mode acp`), `pure_reasoning` → `omp-rpc`, `structured_shot` → `omp-headless` | Live-verified Full Turn on `acp` (`end_turn`) | Tier-1 pass (all three bindings); `acp` Tier-2 loopback pass; see notes | `5 ms` (`acp`); Tier-2 `acp` `2.603 ms` | host-level via `pure_reasoning`: 15 providers / 423 models | clean |
| `codex` | `codex-cli 0.180.0` | `agentic` → `codex` (`native_sdk`) | timed out: 0 frames in 45s/60s (`prompt_dispatched=true`) | Tier-1 pass; Tier-2 loopback pass (`host_auth=ready`) | `122 ms` (retry) / `179 ms` (first) | ok: 1 provider / 9 models | clean |
| `opencode` | `opencode v2.6.6` | `agentic` → `acp` | timed out: 0 frames in 45s/60s (`prompt_dispatched=true`) | Tier-1 pass; Tier-2 loopback pass | `11 ms` / `13 ms` | ok: 14 providers / 216–217 models | clean |

Notes:

- **`codex` / `opencode`:** both passed Tier-1 and Tier-2 loopback prompt turns with
  streaming frames and cancel settlement. Their live real-model turns timed out with
  zero frames in both 45s and 60s runs after `prompt_dispatched=true`, with clean
  cancel and reclaim; this is tracked as upstream model/provider response latency, not
  a driver or protocol failure. `codex` probe reported `host_auth=ready` with
  `handshake_ms=1586` after a concurrent first-open handshake timeout.
- **`agy`:** installed `1.6.5` is newer than the pinned `1.6.3`; live turn completed
  and cancel settled in `5 ms` with clean reclaim.
- **`omp`:** verified once; one runtime handle serves all three bindings. Installed
  `19.8.16` is newer than the pinned `19.8.14`.
  - `acp`: Live-verified Full Turn with streamed frames, cancel `5 ms`, clean reclaim,
    and Tier-2 loopback pass with cancel `2.603 ms`. The host-level catalog reports
    15 providers / 423 models (session advertised 443).
  - `pure_reasoning` (`omp-rpc`): Tier-1 pass; Tier-2 loopback functionally passes
    (`handshake`, `real_turn`, `reclaim` pass) with advisory `CANCEL_LATENCY` at
    `25.141 ms` vs the `20.000 ms` host threshold (`stop=cancelled`); this is the
    documented host-dependent `26–41 ms` baseline range and is non-blocking.
  - `structured_shot` (`omp-headless`): Tier-1 pass; the generic conformance loopback
    fixture returns `PROTOCOL_ERROR` because it emits plain text without the `yield`
    tool call strict schema mode requires — a known generic loopback fixture
    limitation, not a driver bug. The dedicated real-`omp` scripted loopback matrix
    passes (multi-turn, retry recovery, malformed/exception yield refusal,
    cancellation, timeout, and a `10-cycle` clean-reclaim soak); `output_schema` is
    `Supported`.

**Boundary:** single local host, dated `2026-12-30` evidence. It does not establish
behavior on other hosts, other CLI versions, or real provider accounts. Conformance
Tier-2 coverage is limited to `omp`, `codex`, and `opencode`. All 29 live-run output
JSON leak scans recorded zero hits.

### SDK-supported (claude-codes)

`claude` is supported through the `claude-codes` SDK (`native_sdk`) and exercised by
deterministic fixture tests in CI.

### Unverified community ACP claims (16 hosts)

16 community-maintained ACP hosts are manifest declarations with no dated live
verification on the verification host: `hermes`, `devin`, `grok`, `qwen`, `copilot`,
`amp`, `kiro-cli`, `kilo`, `vibe-acp`, `codebuddy`, `goose`, `gemini`, `mastracode`,
`muse`, `command-code`, and `prime-agent`. Risk notes: `qwen --experimental-skills`
relies on an upstream experimental flag; `grok` uses `agent stdio`; ACP peers differ
in `loadSession`/resume and HTTP/SSE MCP advertisement, and ACP v1 has no stable model
listing.

Support labels are distinct from verification tiers: **Supported** means implemented
over the runtime protocol and fixture-tested; **Experimental** marks a driver whose
stability is not committed; **Detection-only** means discovery and trust only (`pig`
is not a built-in manifest entry). Absent binaries, dry-run rows, and `unsupported`
results never count as passes. CI executes deterministic fixture tests only and does
not run real harness binaries; dated installed-host evidence is recorded in
[CHANGELOG.md](../CHANGELOG.md).

## Custom ACP agents

Register a custom ACP agent explicitly instead of editing the built-in manifest:

- **Rust.** Call `AgentsHub::register_acp_agent(AcpAgentSpec, &ProbeEnv)`. It validates `id`, `program` (a bare name resolved on `PATH` by pure-Rust discovery or a trust-verified absolute path), NUL-free argv, and optional `client_info`, verifies executable trust, and returns an opaque `RuntimeHandle`. The runtime wraps one `ProfileBinding { id: "acp", profiles: [Agentic], transport: Acp { args: spec.argv } }` with no catalog binding. Build the spec with `AcpAgentSpec::new(id, program).with_argv(...).with_client_info(...)`.
- **Native Shell.** Call `AgentsHub.registerAcpAgent(spec)` with `AcpAgentSpecView { id, program, argv?, clientInfo? }` to receive an opaque `RuntimeView`.

For deterministic tests, pair `register_acp_agent` / `registerAcpAgent` with a tiny stdio ACP JSON-RPC mock script (`initialize`, `session/new`, `session/prompt`, and a `session/update` `agent_message_chunk` update). Full examples live in the [Rust quickstart](quickstart-rust.md#minimal-acp-test-double-mock-acp) and [Native Shell quickstart](quickstart-nshm.md#register-a-custom-acp-agent).

Custom ACP children inherit your caller environment like every other driver child.
See the [Rust quickstart](quickstart-rust.md) and [Native Shell
quickstart](quickstart-nshm.md) for call shapes.
