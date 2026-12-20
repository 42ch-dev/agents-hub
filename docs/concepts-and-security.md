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
`permissionMode` and `model` are agentic-only overrides; on non-agentic profiles
(`pure_reasoning`, `one_shot`) an omitted or explicit `denyAll` is accepted, while
`allowAll` and `model` are rejected with `INVALID_INPUT`.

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
`mcp_injection` and `resume`; PureReasoning and OneShot support are separate
profile-scoped metadata (`PureReasoningSupport` with `zero_tool_seal` and
`destination_attestation`; `OneShotSupport` with `output_schema` and `deadline`).

`Driver::supported_profiles()` defaults to deriving each profile from the driver's
declaration in `SessionProfile::ALL` order: `agentic` when `declared()` covers
`AgenticSession::required_capabilities()`, `pure_reasoning` when it covers
`PureReasoning::required_capabilities()` and
`pure_reasoning_support().is_supported()` (both levels `supported`), and `one_shot`
when it covers `OneShotTask::required_capabilities()` and
`one_shot_support().is_supported()` (both levels `supported`). Built-in drivers
override it with their honest profile set:

| Profile | Built-in drivers | Purpose |
|---|---|---|
| `agentic` | `acp`, `claude`, `codex`, `dsh`, `pi-rpc` | Resident multi-turn agent session with optional permission mode, timeout and model override (model requires `codex`). |
| `pure_reasoning` | `omp-rpc` only | Sealed zero-tool, zero-context reasoning turn bound to caller consent. |
| `one_shot` | `codex` only | Bounded stateless structured-execution task with an output schema and deadline. |

`omp-rpc` declares `supported_profiles() == [pure_reasoning]`, so `agentic` is refused
for it without any `DriverId` special case. `PureReasoningSupport` reports
`zero_tool_seal` and `destination_attestation` as `supported` for `omp-rpc` and
`protocol_unsupported` for every other built-in driver; only `omp-rpc` includes
`pure_reasoning`. `OneShotSupport` reports `output_schema` and `deadline` as
`supported` for `codex` and `protocol_unsupported` for every other built-in driver;
only `codex` includes `one_shot`. `model_selection` is supported only by `codex`.
`AgentsHub::capabilities_for`, `capability_support_for`,
`pure_reasoning_support_for`, `one_shot_support_for`, `probe_for` and the host-level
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
- `permission_mode` and `model` are agentic-only overrides: on `pure_reasoning` and
  `one_shot`, an omitted or explicit `denyAll` is accepted, while `allowAll` or any
  `model` returns `INVALID_INPUT`.
- `model` (`{ provider?, modelId }`) requires a driver with `supports_model_selection`
  (`codex` only); otherwise `UNSUPPORTED`.
- `one_shot` turns carry an `outputSchema` and a deadline (the Native Shell boundary
  accepts `deadlineMs` in `1..=3_600_000`); `OneShotSupport` reports the separate
  `output_schema` and `deadline` levels (`supported` for `codex` only). For pure
  reasoning, `consent` is required and `deadlineMs` is rejected.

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
- **Credential zero-touch:** child processes receive only a safe environment
  allowlist. ACP base allowlist: `PATH`, `HOME`, `USER`, `LANG`, `LC_ALL`, `LC_CTYPE`,
  `TERM`, `TMPDIR`, `SHELL`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`; custom ACP `env_keys`
  must be validated variable names, and base names plus `FIXTURE_`, `LD_` and `DYLD_`
  prefixes are reserved. `agents-hub` does not copy credential files; harnesses own
  their credentials (Codex credential refresh requests are refused as owned by the
  harness).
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
