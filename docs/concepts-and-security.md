# Concepts and security

This page explains the closed permission model, the three session profiles, the
loopback zero-cost mode, and the trust and isolation boundaries shared by the Rust
kernel and the Native Shell boundary.

## Permission modes

`PermissionMode` is a closed enum with two variants:

- `DenyAll` (default) — reject every permission request the driver routes; never
  widens what the harness already allows.
- `AllowAll` — accept every permission request the driver routes.

There are no JavaScript permission callbacks. The Native Shell `ContractView` carries
permission policy only as the static `permissionMode` field (`"denyAll"` or
`"allowAll"`, absent means `"denyAll"`). On an `agentic` session, `AllowAll` requires
the driver to declare `permission_policy: true` (`acp` and `codex`); requesting it on
any other driver returns `UNSUPPORTED` before a session process is spawned.
`permissionMode` is an agentic-only override; on non-agentic profiles
(`pure_reasoning`, `structured_shot`) an omitted or explicit `denyAll` is accepted,
while `allowAll` is rejected with `INVALID_INPUT`. `model` is admitted on both
`agentic` and `structured_shot` sessions (rejected with `INVALID_INPUT` on
`pure_reasoning`, and on fixture `latency` sessions in NSHM).

Driver-specific behavior:

- **ACP** selects an option by kind: `DenyAll` prefers `reject_once` then
  `reject_always`; `AllowAll` prefers `allow_once` then `allow_always`. If the harness
  offers no matching option kind, the response is `Cancelled`.
- **Codex** sets `approval_policy: on_request` at thread start and answers command
  execution, file change, apply-patch and exec-command approval requests: `DenyAll`
  declines/denies, `AllowAll` accepts. This is request-only: it does not override a
  user's existing `danger-full-access` configuration (for example a config that
  already bypasses approvals/sandboxing). Unsupported server requests receive fixed
  safe responses or errors.
- **Claude, DSH, omp-rpc and pi-rpc** declare `permission_policy: false`; `AllowAll` is
  refused and `DenyAll` is the only mode.

## Session profiles

Profile admission is driven by verified host bindings and each driver's declared
profiles, not by driver identity. A profile-scoped query, probe or
`AgentsHub::open_session` first resolves the verified binding that owns the requested
profile (`UNSUPPORTED` when absent), resolves the driver for that binding's transport
by `same_transport` (`UNSUPPORTED` when absent), and checks
`driver.supported_profiles().contains(&profile)` before any spawn (`UNSUPPORTED` when
absent). A host's `AgentsHub::supported_profiles(runtime)` returns every verified
binding profile admitted by a registered driver in `SessionProfile::ALL` order. The
five core capabilities are `streaming`, `cancel`, `permission_policy`,
`mcp_injection` and `resume`; PureReasoning and StructuredShot support are separate
profile-scoped metadata (`PureReasoningSupport` with `zero_tool_seal` and
`destination_attestation`; `StructuredShotSupport` with `output_schema`). StructuredShot
uses the session timeout; deadline enforcement is not a support level.

`Driver::supported_profiles()` defaults to deriving each profile from the driver's
declaration in `SessionProfile::ALL` order: `agentic` when `declared()` covers
`streaming && cancel`, `pure_reasoning` when it covers
`PureReasoning::required_capabilities()` and
`pure_reasoning_support().is_supported()` (both levels `supported`), and
`structured_shot` when it covers `StructuredShotTask::required_capabilities()` and
`structured_shot_support().is_supported()` (`output_schema` is `supported`). Built-in drivers
override it with their honest profile set:

| Profile | Built-in drivers | Purpose |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | Resident multi-turn agent session with optional permission mode, timeout and model override (model requires a driver declaring `supports_model_selection`). |
| `pure_reasoning` | `omp-rpc` only | Sealed zero-tool, zero-context reasoning turn bound to caller consent. |
| `structured_shot` | `codex`, `omp-structured-shot` | Stateless structured-execution task with an output schema, optional model override and the session timeout. |

`omp-rpc` declares `supported_profiles() == [pure_reasoning]`, so `agentic` is refused
for it without any `DriverId` special case. `PureReasoningSupport` reports
`zero_tool_seal` and `destination_attestation` as `supported` for `omp-rpc` and
`protocol_unsupported` for every other built-in driver; only `omp-rpc` includes
`pure_reasoning`. `StructuredShotSupport` reports `output_schema` as `supported` for
`codex` and `omp-structured-shot`; `claude` reports `not_implemented`, and the other
built-in drivers report `protocol_unsupported`. `model_selection` is supported by
`codex`, `omp-structured-shot`, `dsh`, and `claude` (`acp`, `omp-rpc`, and `pi-rpc`
report `false` for `0.1.0`; ACP `configOptions` selection for `opencode` and `kimi`
is future work). `AgentsHub::capabilities_for`, `capability_support_for`,
`pure_reasoning_support_for`, `structured_shot_support_for`, `probe_for` and the host-level
`supported_profiles` expose the same synchronous metadata (or profile-routed probe)
with the same refusals as the binding and driver lookup.

Per-profile routing is separate from the host-level read-only model catalog:
`AgentsHub::list_models` resolves only the verified host catalog binding and its
`CatalogSource` recipe, never the active execution profile, and returns `UNSUPPORTED`
without spawning when the host declares no catalog binding, the binding transport
has no registered driver, or the driver's `supports_catalog(source)` refuses the
recipe.

### Fail-closed PureReasoning

- `omp-rpc` probe requires a consent destination; probing without consent refuses
  `CONSENT_MISSING` before launch.
- A `pure_reasoning` turn requires a `consent` destination with non-blank `provider`,
  `modelId`, `api` and `baseUrl` (shaped `scheme://host`). Missing or blank fields
  refuse `CONSENT_MISSING`; the prompt must be exactly one JSON object (`INVALID_INPUT`).
- Before writing a prompt, the driver collects prelude attestation and checks, in
  order: session state present (`PRELUDE_STATE_MISSING`), empty system prompt
  (`SEAL_SYSTEM_PROMPT_NOT_EMPTY`), empty tool surface (`SEAL_TOOLS_NOT_EMPTY`), empty
  history (`SEAL_HISTORY_NOT_EMPTY`), readable session model
  (`PRELUDE_MODEL_UNREADABLE`), model list pinned to that exact single model
  (`PRELUDE_MODEL_LIST_NOT_PINNED`), model provider/id equal to consent
  (`DESTINATION_CHANGED`), and API/base URL equal to consent (`UPSTREAM_CHANGED`).
- Any mismatch fails closed with zero prompt writes and zero frames; closing the
  session still proves reclaim.

## Session options

Rust `SessionOptions` fields: `profile`, `permission_mode`, `cwd`, `timeout`, `model`.
Native Shell `ContractView` fields: `profile`, `permissionMode`, `cwd`, `timeoutMs`,
`model`.

- `cwd` is canonicalized; a missing or non-directory path returns `INVALID_INPUT`.
- `timeout` / `timeoutMs` must be non-zero and at most `3_600_000` milliseconds
  (one hour). A turn that exceeds its bound refuses `TIMEOUT` after cancel/reclaim.
- `permission_mode` is an agentic-only override: on `pure_reasoning` and
  `structured_shot`, an omitted or explicit `denyAll` is accepted, while `allowAll`
  returns `INVALID_INPUT`.
- `model` (`{ provider?, modelId }`) is admitted on both `agentic` and
  `structured_shot` sessions; `pure_reasoning` (and fixture `latency` in NSHM)
  rejects `model` with `INVALID_INPUT`. It requires a driver with
  `supports_model_selection` (`codex`, `omp-structured-shot`, `dsh`, `claude`);
  otherwise `UNSUPPORTED`.
- `structured_shot` turns carry an `outputSchema` and an optional deadline (the Native
  Shell boundary accepts `deadlineMs` in `1..=3_600_000`). A missing task deadline uses
  the session timeout when present; with neither bound, the turn runs without a
  deadline. `StructuredShotSupport` reports only `output_schema`. For pure reasoning,
  `consent` is required and `deadlineMs` is rejected.

## Loopback zero-cost mode

- The desktop workbench offers **Real (default)** and **Loopback / Mock (zero-cost)**
  execution modes. Zero-cost mode allows only the built-in `fixture-scripted` runtime
  and local `omp` with `pure_reasoning` and a `127.0.0.1`/`localhost` destination; other
  real runtimes cannot open a session or send a turn in zero-cost mode.
- `fixture-scripted` plans are installed by `nsh test` through
  `app.fake("agents-hub", "script", [...])`. `nsh dev` does not install headless fakes,
  so interactive zero-cost turns should use local `omp` with the loopback helper.
- `apps/workbench/scripts/loopback-server.ts` binds `127.0.0.1` only and speaks the
  deterministic OpenAI/Anthropic frames used by the loopback fixture. It is standalone
  and not linked into any crate. `AGENTS_HUB_LOOPBACK_BASE_URL` and
  `AGENTS_HUB_LOOPBACK_MODEL` pre-fill the loopback destination and model.
  `AGENTS_HUB_LOOPBACK_PROGRAM` is dev-only and names the loopback wrapper
  executable used by `DevAgentsHub` for its `omp-loopback` extra runtime.
- `crates/agents-hub-loopback` is an internal `publish = false` test crate. It must
  never become a dependency of production `agents-hub`, native/ACP drivers or
  `agents-hub-nshm`. No credentials, external network calls or provider keys are used
  by loopback mode.

## Trust, credentials and the opaque boundary

- **Executable trust:** discovery runs nonce-framed batches in login shells and
  verifies each candidate file's canonical identity, trusted ownership/permissions and
  shebang interpreter chain before issuing a runtime handle. The verified file identity
  is revalidated before launch; failures become `UNTRUSTED_FILE` / the `untrusted`
  discovery bucket.
- **No host detail leakage:** Native Shell exposes only `AgentsHub` and `Session` and
  opaque `RuntimeView { handle, entry }` values. Declarations reject fields such as
  `command`, `shell`, `path`, `exec`, `spawn`, `environ`, `credential` and `pid`;
  runtime tokens are shape-checked 32-hex handles minted by the kernel registry.
- **Credential zero-touch and caller-environment inheritance:** production driver
  children inherit the caller process environment unchanged. The kernel never
  inspects, maps, selects, injects, accepts or logs provider secrets, never reads
  a credential file and never copies credential files; harnesses own their
  credentials and authenticate from their own stored configuration or from the
  inherited caller environment. Callers own process-environment hygiene: a child
  sees every variable the caller holds, secrets included, and in Native Shell apps
  this native child inheritance is not filtered by the `nsh.json` JavaScript
  `process.env` allowlist. Security disclosure is stated in the crate READMEs and
  kernel spec. Discovery and test/loopback isolation remains explicit: test and
  loopback fixtures isolate their own children, and an opt-in login-shell probe
  uses an isolated temporary `HOME`; production drivers launch with the ambient
  host `HOME` inherited from the caller. Custom ACP registration has no `env_keys`
  list; MCP stdio `env_keys` are caller-named, names-only, reject reserved base,
  loader and fixture names, accept credential-shaped names by name, read values
  from the hub process at spawn, and never log values.
- **Host-auth evidence and refusal:** authentication availability is proven only by
  a host-owned probe, handshake or turn outcome. The kernel records `host_auth`
  per runtime binding (`Unobserved`, `Supported`, or `ProtocolUnsupported` for an
  observed unavailable state), and NSHM projects it as `HostAuthStatus`
  (`unobserved` / `ready` / `unavailable`). An unavailable authentication path
  returns `HOST_AUTH_UNAVAILABLE` with a constant per-host message naming the
  host's own login step or the caller environment; no child stderr, argv,
  environment value or path enters the message. Pi RPC classifies a missing-login
  `prompt` rejection as `HOST_AUTH_UNAVAILABLE` and drains piped child stderr.
- **omp-rpc host-auth and catalog:** `omp-rpc` preserves the 8-step prelude seal,
  launches over the ambient host `HOME` and inherited caller environment, and has
  a prompt-free auth probe so `PureReasoning` probes reach an auth verdict. Its
  read-only catalog uses a private temporary working directory with an offline
  `--config` overlay, bounded time and drained stderr; production code writes no
  synthetic `models.yml` and has no loopback base-URL branch.
- **omp StructuredShot isolation:** the `omp` `headless` binding launches one fresh
  process per turn with a private `0700` `TurnGuard` directory holding only the
  `0600` `schema.json`, `0600` `overlay.yml`, and the probe temp `cwd`, plus a
  no-fallback overlay, optional `--model` selection, multi-`agent_end` retry
  recovery, and explicit outer `result.details.status: "success"` with terminal
  `details.data` yield handling. It launches over the ambient host `HOME`
  inherited from the caller environment, never rewrites `HOME` and never maps or
  forwards a provider key. The prompt goes only
  to stdin, only the final valid `yield` payload becomes a frame, and stderr is
  sanitized. Real-machine live verification passed for `omp` (`list_models`,
  host-auth `pure_reasoning`, bare unwrapped `structured_shot`, and `agentic` ACP
  within the `30s` session budget) and `dsh` (`agentic` `Official` via
  `--dump-config`), with clean `ReclaimProof`s. `codex` `list_models` passed
  (turns stalled past `60s` on this host after `thread/start` and `turn/start`
  succeeded); `opencode` `list_models` passed (`opencode acp` requires provider
  auth env vars not forwarded by `AcpDriver` for `0.1.0`); `kimi` `list_models`
  passed (upstream `kimi 2.7.2` ACP returned `end_turn` with zero message
  chunks); `claude` and `pi` are absent on this host (fixture-verified only).
- **Process supervision and reclaim:** driver child processes run in supervised process
  groups. `cancel` is cooperative; session close runs a bounded termination ladder
  (including escalation to `SIGKILL` when needed) and returns a `ReclaimProof` /
  `ReclaimProofView` (`reason`, `leaderExit`, `treeExit`, `survivors`, `abort`,
  `cleanup`, `escalatedToKill`, `class`). Never ignore a failed or unverified reclaim
  proof.
- **Sanitized errors and statuses:** refusals carry a stable code plus caller-facing
  message; ACP peer error text is not echoed, and Native Shell events expose fixed
  status vocabulary and allowlisted fields with per-turn sequence numbers and frame
  budgets. Use `AgentsHub.parseRefusal(error)` to read `{ code, message }`.
