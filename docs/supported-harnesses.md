# Supported harnesses

The built-in harness manifest (`crates/agents-hub/harnesses.json`, schema version 1)
declares **26 harnesses**: 21 `acp`, 3 `native_sdk` (`claude`, `codex`, `dsh`) and
2 `rpc` (`omp-rpc`, `pi-rpc`). Manifest entries are declarations; an entry does not
assert that the executable is installed, adapted, or real-binary verified.

## Transport kinds

- `acp` — Agent Client Protocol over stdio, with manifest `args` appended to the
  executable.
- `native_sdk` — in-process native SDK adapters (`claude`, `codex`, `dsh`).
- `rpc` — versioned JSONL RPC protocols (`omp-rpc` for `omp --mode rpc`, `pi-rpc` for
  `pi --mode rpc --no-session`).

Discovery resolves each command and alias through login shells, verifies executable
trust, and issues an opaque runtime handle for each verified executable. A verified
handle is not a capability or conformance claim.

## Built-in harnesses

| ID | Transport | Command | Aliases | Args |
|---|---|---|---|---|
| `claude` | `native_sdk` (`claude`) | `claude` | `claude-code` | — |
| `codex` | `native_sdk` (`codex`) | `codex` | — | — |
| `dsh` | `native_sdk` (`dsh`) | `dsh` | — | — |
| `omp` | `rpc` (`omp-rpc`) | `omp` | `oh-my-pi` | — |
| `hermes` | `acp` | `hermes` | — | `acp` |
| `devin` | `acp` | `devin` | — | `acp` |
| `opencode` | `acp` | `opencode` | `opencode-v2` | `acp` |
| `grok` | `acp` | `grok` | — | `agent stdio` |
| `kimi` | `acp` | `kimi` | `kimi-code`, `kimicodecli` | `acp` |
| `cursor-agent` | `acp` | `cursor-agent` | — | `acp` |
| `qwen` | `acp` | `qwen` | `qwen-code` | `--acp --experimental-skills` |
| `qodercli` | `acp` | `qodercli` | — | `--acp` |
| `copilot` | `acp` | `copilot` | `github-copilot` | `--acp` |
| `amp` | `acp` | `amp` | `amp-acp` | `acp` |
| `kiro-cli` | `acp` | `kiro-cli` | `kiro` | `acp` |
| `kilo` | `acp` | `kilo` | — | `acp` |
| `vibe-acp` | `acp` | `vibe-acp` | `vibe`, `mistral-vibe` | `acp` |
| `agy` | `acp` | `agy` | `antigravity` | `acp --process-per-session` |
| `codebuddy` | `acp` | `codebuddy` | `codebuddy-code` | `--acp` |
| `pi` | `rpc` (`pi-rpc`) | `pi` | — | `--mode rpc --no-session` |
| `goose` | `acp` | `goose` | — | `acp` |
| `gemini` | `acp` | `gemini` | — | `--acp` |
| `mastracode` | `acp` | `mastracode` | — | `--acp` |
| `muse` | `acp` | `muse` | `muse-code` | `acp` |
| `command-code` | `acp` | `command-code` | `cmdc`, `commandcode` | `acp` |
| `prime-agent` | `acp` | `prime-agent` | `prime` | `--mode acp --no-session` |

## Runtime manifest and discovery queries

The manifest file is `crates/agents-hub/harnesses.json`.

- Rust: `AgentsHub::manifest()` returns
  `Manifest { version, entries: Vec<Entry> }`. Each `Entry` has `id`, optional
  `display_name`, optional `command`, `aliases`, `transport` and optional `probe`.
- Native Shell: `hub.discover()` returns `spellings` rows
  (`{ spelling, entry }`, mapping each command and alias spelling to a manifest
  entry) and `adaptations` rows (`{ entry, status, reason, support,
  supportedProfiles, pureReasoningSupport }`, where `status` is `ready`,
  `unadapted` or `probe_failed`; `support` carries the registered driver's
  five-capability support levels or all `unobserved` when no driver is
  registered, `supportedProfiles` carries the driver's `supported_profiles()` or
  `[]` without a driver, and `pureReasoningSupport` carries `zeroToolSeal` and
  `destinationAttestation` levels or all `unobserved` without a driver) for the
  manifest entries.

## Driver capability matrix

| Feature | Transport | streaming | cancel | permission_policy | mcp_injection | resume | agentic | pure_reasoning | one_shot | listModels | model_selection |
|---|---|---|---|---|---|---|---|---|---|---|---|
| `acp` | `acp` | yes | yes | yes | yes | yes | yes | no | no | yes | no |
| `claude` | `native_sdk` | yes | yes | no | yes | yes | yes | no | no | no | no |
| `codex` | `native_sdk` | yes | yes | yes | yes | yes | yes | no | yes | yes | yes |
| `dsh` | `native_sdk` | yes | yes | no | no | no | yes | no | no | yes (loopback profile only) | no |
| `omp-rpc` | `rpc` | yes | yes | no | no | no | no | yes | no | yes | no |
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
| `pi-rpc` | protocol_unsupported | protocol_unsupported |

Column meaning and derivation:

- The five capability columns (`streaming` through `resume`) in the main matrix
  are each driver's `Driver::declared()` boolean, equal to
  `Driver::support().to_capabilities()`: a bool is `yes` only when the level is
  `supported`. The support-level table above carries the levels for the five
  core capabilities, and the PureReasoning profile support table carries the
  two profile-scoped levels reported by `Driver::pure_reasoning_support()`.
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
  narrowing. `ProbeView` and `ProbeReport` carry the driver's
  `supported_profiles` and `pure_reasoning_support` values copied from its
  declaration without probe narrowing.
- `adaptation` status `ready` means a trusted installed runtime plus a
  registered driver for its transport; it makes no claim about capability
  levels and never implies any capability is `supported`. `Adaptation` carries
  the driver's `support`, `supported_profiles` and `pure_reasoning_support`
  values (or all-`unobserved` support, `[]`, and all-`unobserved` PureReasoning
  levels when no driver is registered).
- `agentic`, `pure_reasoning` and `one_shot` are admitted when the driver's
  `Driver::supported_profiles()` contains the requested profile. Built-in
  overrides: `acp`, `claude`, `dsh` and `pi-rpc` return `[agentic]`, `codex`
  returns `[agentic, one_shot]`, and `omp-rpc` returns `[pure_reasoning]`. The
  trait default derives `agentic` from `AgenticSession::required_capabilities()`,
  `pure_reasoning` from `PureReasoning::required_capabilities()` together with
  `pure_reasoning_support().is_supported()`, and `one_shot` from
  `OneShotTask::required_capabilities()` together with `supports_one_shot()`.
- `AllowAll` on an `agentic` session requires the driver's `declared()`
  `permission_policy` bool to be `true` (`acp` and `codex`); `model` requires
  `supports_model_selection()` (`codex` only). `one_shot` and `model_selection`
  follow `Driver::supported_profiles()` and `supports_model_selection()`; only
  `codex` returns `true` for `supports_model_selection()` and includes `one_shot`.
- `listModels` is `yes` when the driver overrides `list_models`: `acp` supports
  read-only catalog adapters for `kimi` and `opencode` while other ACP entries return
  `UNSUPPORTED`; `codex` reads `model/list`, `omp-rpc` reads available models, and
  `dsh` only serves its explicitly configured loopback profile
  (`DshDriver::with_model_config`); `dsh` otherwise refuses `UNSUPPORTED`.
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
- `acp` `resume`/`mcp_injection` are `supported`. The probe narrows only `resume`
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
  non-empty MCP servers with `UNSUPPORTED`.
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
  or `capabilitySupport`.

## Verification tiers

- **Manifest-declared (all 26):** every entry is part of the built-in manifest and
  manifest validation. This says nothing about whether a binary is installed on a host.
- **Fixture-verified:** deterministic fixture tests under
  `crates/agents-hub-fixtures/tests/` exercise wire behavior for ACP, Claude, Codex, DSH,
  `omp-rpc` and `pi-rpc`, including handshakes, streaming frames, cancellation,
  resume/MCP wire mapping and refusals, reclaim proofs and PureReasoning prelude seals.
  Fixture tests use no real harness binaries, credentials or network and never count as
  real-binary verification; claude resume/MCP is fixture-only because the real binary is
  absent on this host.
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
  program on the login PATH, verifies executable trust, and returns an opaque
  `RuntimeHandle`.
- Native Shell: `AgentsHub.registerAcpAgent(spec)` accepts the same fields as
  `AcpAgentSpecView` and returns an opaque `RuntimeView`.

See the [Rust quickstart](quickstart-rust.md) and [Native Shell
quickstart](quickstart-nshm.md) for call shapes.
