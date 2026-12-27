# Quickstart: Native Shell (`agents-hub-nshm`)

This guide shows you how to run an agentic turn from a Native Shell app and then use discovery, inspection, permission modes, model selection, MCP servers, and custom ACP agents. The TypeScript boundary exposes only the `AgentsHub` and `Session` classes. The crate targets Native Shell 0.11 and `nsh-core` 0.11.0.

## Run your first agentic turn

Add `agents-hub-nshm` to your app's `nsh.json`. Its default feature set is `[]`, so enable `all-drivers` or list individual driver features. Replace `"<version>"` with the published crate version. TypeScript imports the registered module name `"agents-hub"`, which differs from the `nsh.json` dependency key.

```json
{
  "dependencies": {
    "agents-hub-nshm": {
      "version": "<version>",
      "features": ["all-drivers"]
    }
  }
}
```

Replace `/path/to/project` with your project directory. The snippet discovers trusted runtimes, opens the first one that admits `agentic`, streams text deltas, and closes the session with a reclaim proof.

```ts
import { AgentsHub } from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/project" });
try {
  const discovery = await hub.discover();
  const runtime = discovery.runtimes.find((candidate) =>
    discovery.adaptations.some((row) =>
      row.entry === candidate.entry && row.supportedProfiles.includes("agentic")));
  if (!runtime) throw new Error("No trusted runtime with an agentic profile found");
  const session = await hub.openSession(runtime, { profile: "agentic", timeoutMs: 60_000 });
  try {
    const deltas: string[] = [];
    const outcome = await session.turn({ prompt: "Reply with OK" }, (frame) => {
      if (frame.kind === "text") deltas.push(frame.delta);
    });
    console.log(deltas.join(""), outcome.stop.reason);
  } finally {
    const proof = await session.close();
    console.log("reclaim:", proof.class);
  }
} finally {
  await hub.close();
}
```

You should see the model's reply text followed by a stop reason and a reclaim class. Omitting `permissionMode` in `openSession` defaults to `"denyAll"`. Omitting `request.profile` in `session.turn` uses the session's bound profile. Always `await hub.close()` in an outer `finally` block to dispose the boundary.

## Select driver features

`agents-hub-nshm` forwards each feature to `agents-hub` but keeps `default = []`.

| Feature | Effect |
|---|---|
| `default` | `[]`. Enables no built-in drivers. |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `pi-rpc` | Enables the named driver. |
| `omp-structured-shot` | Enables `omp --mode json` StructuredShot over `headless`. |
| `all-drivers` | Enables all seven drivers above. |

Opening a profile whose driver feature is disabled rejects with `UNSUPPORTED` and names the missing Cargo feature.

## Discover, inspect, and probe

Use these methods to inspect a host before you open a session:

- `await hub.discover(options?)` returns `DiscoveryView` with opaque `runtimes` (`{ handle, entry }`), `notInstalled`, `probeFailed`, `untrusted`, `probeFailedReasons` and `untrustedReasons` (`DiscoveryFailureView { entry, reason }` with `DiscoveryFailureReason` values `untrusted_executable`, `probe_batches_failed`, `probe_timeout`, `probe_exited`, `probe_output_limit`, `probe_spawn_failed`, `probe_failed`), `adaptations`, and `spellings`. `options` is optional `DiscoveryOptionsView` (`{ loginShell?: boolean; extraDirs?: string[] }`); omitted options keep the pure-Rust scan. Each `AdaptationView` row in `adaptations` includes `catalogAvailable`, `catalogSource`, `catalogTier`, and `catalogReason`. Executable paths never cross the boundary.
- `hub.inspectProfile(runtime, profile)` is synchronous and returns `ProfileBindingView`; `hub.inspectProfileBinding(runtime, binding, profile)` selects one named binding. Read `capabilities`, `support`, `pureReasoningSupport`, `structuredShotSupport`, `supportsModelSelection`, `supportsModelProvider`, `supportsReasoningEffort`, `supportsServiceTier`, and `hostAuth`.
- `await hub.probeFor(runtime, profile)` and `await hub.probeForBinding(runtime, binding, profile)` perform the driver handshake without sending a prompt and return `ProbeView` (`driver`, `profile`, `negotiated`, `support`, `hostAuth`, `handshakeMs`, and related capability fields).
- `await hub.runOnce(runtime, contract, request, onFrame?, onApproval?)` opens a session, runs one turn streaming validated frames (payload-faithful; no semantic redaction) with optional interactive approvals, and always closes the session, returning `RunOnceResultView` (`{ outcome, proof }`).
- `await hub.listModels(runtime)` returns the host-level `ModelCatalogView` (`providers`, `source`, `customizable`, `readonlyReason`, `harnessId`, `defaultProvider`, `defaultModel`, `droppedCount`) independently of the active profile.
- `session.id()` returns the opaque `ses_…` session handle and `session.capabilities()` returns the measured narrowed `CapabilityView`; both throw `HANDLE_CLOSED` after disposal.

Use optional `ContractView.binding` when a host declares more than one binding for the same profile (for example, `dsh` declares `"agentic"` over `native_sdk` and `"acp"` as a fallback).

`inspectProfile` throws `UNSUPPORTED` only when the selected profile has no binding row. A missing or non-admitting driver returns an unadapted row with `driver: null` and unobserved support instead of throwing. An unissued runtime token throws `UNKNOWN_RUNTIME`.

`hostAuth` is `"unobserved"`, `"ready"`, or `"unavailable"`. It is separate from capability support levels (`"supported"`, `"not_implemented"`, `"protocol_unsupported"`, and `"unobserved"`). A probe records the driver's reported status, and a successful turn can record `"ready"`. An `"unobserved"` result never overwrites a recorded `"ready"` or `"unavailable"` state.

## Choose a profile and turn request

`ContractView.profile` is required and takes `"agentic"`, `"pure_reasoning"`, or `"structured_shot"`. `ContractView` also accepts optional `binding`, `permissionMode`, `cwd`, `timeoutMs`, `model`, `resume`, `mcpServers`, `sandboxPolicy` (`SandboxPolicyView`: `"host_default" | "read_only" | "workspace_write" | "full_access"`, omitted by default), `instructions` (agentic), `maxTurns` (positive integer, agentic), and `env` (`EnvVarView { key, value }`). A `TurnRequestView` carries `prompt` (required), optional `profile`, optional `consent` (`{ provider, modelId, api, baseUrl }`), optional `outputSchema`, optional `instructions` (`string | null` on `pure_reasoning` and `structured_shot`), and optional `attachments` (`ContentBlockView[]` on `agentic`).

- On `agentic` sessions, pass `{ prompt }` or `{ prompt, attachments }`. Attachments accept `{ type: "text", text }`, `{ type: "image_base64", mediaType, data }`, `{ type: "image_path", path }`, and `{ type: "file_ref", path, mimeType? }`; a non-empty list becomes `TurnRequest::Multimodal` with the prompt prepended as a text block. Supplying `consent`, `outputSchema`, or `instructions` throws `INVALID_INPUT`, and non-agentic profiles reject non-empty `attachments` with `INVALID_INPUT`.
- On `structured_shot` sessions, pass `{ prompt, outputSchema }`. `outputSchema` is required, `consent` throws `INVALID_INPUT`, optional `instructions` supplies task-scoped instructions, and there is no request-level deadline field.
- On `pure_reasoning` sessions, pass `{ prompt, consent }`. Plain-text prompts are accepted, while a blank prompt throws `INVALID_INPUT`. Missing or blank consent fields throw `CONSENT_MISSING`. Optional `instructions` supplies caller instructions for the pure-reasoning frame: omitted or `null` sends an empty wire string (`""`). In the prelude seal, `baseUrl` must match the session's model base URL exactly. Omitted `outputSchema` defaults to JSON `null`. The sealed 8-step prelude check runs before any prompt write and fails closed on mismatch.

If `request.profile` is present and differs from the session's bound profile, `session.turn` throws `INVALID_INPUT`. See [concepts and security](concepts-and-security.md) for profile support levels and the PureReasoning seal contract.

## Set permission modes

`permissionMode` is `"denyAll"` (default), `"allowAll"`, `"default"`, or `"interactive"`. `"denyAll"` and `"default"` are accepted by every driver at open time; `"allowAll"` and `"interactive"` require `permissionPolicy` on an `agentic` session (`acp`, `claude`, `codex`) and otherwise throw `UNSUPPORTED` before spawn. On non-agentic profiles, `"allowAll"`, `"interactive"`, `resume`, `mcpServers`, `instructions`, and `maxTurns` throw `INVALID_INPUT`.

- `"denyAll"` rejects routed permission requests; `"default"` fails closed (ACP rejects or cancels).
- `"allowAll"` accepts routed permission requests.
- `"interactive"` routes each request to the per-turn `onApproval` callback and is fail-closed: a missing callback returns `CANCELLED`, a timeout (`ContractView.approvalTimeoutMs`, default 300 seconds) returns `TIMEOUT`, and a callback error or `cancel` denies or cancels. See [interactive approvals](concepts-and-security.md#interactive-approvals).

Per-driver mapping (Codex sandbox pinning, Claude routing, drivers without permission routing) is defined once in the [permission mode rules](concepts-and-security.md#permission-modes).

## Interactive approvals, multimodal input and steering

- **Interactive approvals:** open with `permissionMode: "interactive"` and pass `onApproval` as the third argument to `session.turn(request, onFrame?, onApproval?)` or the fifth argument to `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`. The callback receives `ApprovalRequestView` and resolves to `ApprovalDecisionView` or a Promise of one; pending requests are pumped on the engine thread while frames continue. See [interactive approvals](concepts-and-security.md#interactive-approvals).
- **Multimodal attachments:** `TurnRequestView.attachments` (`ContentBlockView[]`: `text`, `image_base64`, `image_path`, `file_ref`) on `agentic` sessions only.
- **Resume token and steering:** `session.resumeToken()` returns the native token (or `null`) after open and each turn; `await session.steer(prompt)` delivers a mid-turn steering prompt (`codex`, `dsh`, `pi-rpc`; others reject `UNSUPPORTED`).
- **Sandbox, instructions, turn bound and env:** `ContractView` carries optional `sandboxPolicy`, `instructions`, `maxTurns` (agentic), and `env` (`EnvVarView { key, value }`, admitted on any profile). Values stay redacted from `Debug` and never cross back through views or refusals. See [session options and the single deadline](concepts-and-security.md#session-options-and-the-single-deadline).

## Set timeouts and models

`timeoutMs` in `ContractView` sets the only overall turn deadline. It must be positive and representable as `u64`. Zero or unrepresentable values throw `INVALID_INPUT`, and there is no fixed upper cap. Omit `timeoutMs` to run without an overall deadline. Drivers still enforce their own protocol-step budgets for handshake, cancel, and close.

`model` in `ContractView` has the shape `{ modelId, provider?, reasoningEffort?, serviceTier? }`. It is admitted on `agentic` and `structured_shot` and throws `INVALID_INPUT` on `pure_reasoning`. Admission requires `supportsModelSelection` on the binding row, `supportsModelProvider` for a provider override, and `safe_catalog_name`-valid values (`INVALID_INPUT` when unsafe, `UNSUPPORTED` when the driver lacks a flag). The kernel does not require catalog membership: pass a real provider ID (`kind === "real"`) when you have one, never `"host_managed"`, and omit `provider` for a `host_managed`-only or uncatalogued destination. Provider overrides are independent of `customizable` and `catalogAvailable`. Full model-selection and `setModel` rules are in [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

For `structured_shot` turns, `TurnRequestView.instructions` is optional and task-scoped: `omp-structured-shot` and `claude` pass it as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions`. Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. Keep `outputSchema` values inside the portable strict-object JSON Schema subset accepted by all three drivers: `type: "object"`, `additionalProperties: false`, every declared property listed in `required`, nullable fields expressed as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms. There are no per-keyword schema dialect capability flags.

## Read model catalogs and session models

Read `catalogTier` and `catalogReason` on the runtime's `AdaptationView` row from
`hub.discover()` alongside `hub.listModels(runtime)`. `catalogTier` is `"catalog"`,
`"default_only"`, `"session_advertised"`, or `"unavailable"`; `catalogAvailable` is
`true` only when discovery is verified and the tier is `"catalog"`, while `default_only`
catalogs (`dsh`) still resolve through `listModels` with `defaultProvider`/`defaultModel`.
`provider.kind` is `"real"` or `"host_managed"` (`defaultProvider` is never
`host_managed`), and `droppedCount` is a sanitized count only. When `listModels`
rejects, the error message is `model catalog is <tier> (<reason>)`: call
`advertisedModels()` / `currentModel()` for `session_advertised`, or offer a manual
`{ modelId }` override (with a typed real `provider` when `supportsModelProvider`) for
`unavailable`. Full fields and recipes are in [supported harnesses](supported-harnesses.md#catalog-recipes-and-availability)
and [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

```ts
import { AgentsHub } from "agents-hub";

const models = await hub.listModels(runtime).catch((error) => {
  const refusal = AgentsHub.parseRefusal(error);
  if (refusal?.code === "UNSUPPORTED") return null; // model catalog is <tier> (<reason>)
  throw error;
});
const session = await hub.openSession(runtime, { profile: "agentic", timeoutMs: 60_000 });
try {
  const advertised = await session.advertisedModels().catch(() => []);
  const current = await session.currentModel().catch(() => null);
  await session.setModel({ modelId: "my-model", provider: "openai" });
  console.log(models?.defaultModel ?? null, advertised.length, current?.modelId, await session.currentModel());
} finally {
  await session.close();
}
```

## NSHM lifecycle

`await AgentsHub.open({ cwd })` creates the boundary and `hub.close()` disposes it;
disposed hub or session calls reject with `HANDLE_CLOSED`. The flow is `discover` →
`inspectProfile*` / `probeFor*` → `listModels` → `openSession` →
`turn(request, onFrame?, onApproval?)` → `advertisedModels` / `currentModel` /
`setModel` (`acp`, `pi-rpc`, `codex`) → `cancel()` → `close()` (`ReclaimProofView`).
Closed enums are `PropEnum` unions. Per-driver `setModel` and catalog rules live in
[session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

**Tier-1 exact-destination check.** For `pure_reasoning`, an exact Tier-1 destination
requires `binding.pureReasoningSupport.destinationAttestation === "supported"`, a
`provider.kind === "real"` row, and non-empty `api` and `baseUrl` (a complete
`provider`/`modelId`/`api`/`baseUrl` quadruple). A `host_managed` provider or blank
field never qualifies; there is no separate `exactDestination` boolean.

## Stream frames and handle refusals

`session.turn(request, onFrame?, onApproval?)` streams `FrameView` values FIFO with
monotonic `seq` and resolves with `TurnOutcomeView` (`{ stop: { reason }, usage? }`).
Frames include `text`, `thought`, `tool_call`, `tool_call_update` (optional `status`,
`isError`, `exitCode`, `diff`), `status`, and `plan` (payload-faithful text bounded
only to the metadata limit). One explicit per-turn 64 MiB memory guard returns
`PROTOCOL_ERROR` instead of truncating frames; model and tool payloads pass through
faithfully. A failed turn rejects with `{ code, message }` and never resolves
`"refused"`. `AgentsHub.parseRefusal(error)` returns
`{ code, message, promptDispatched } | null` without throwing; `promptDispatched` is
true only after prompt bytes were sent. Closed enums (`RefusalCode`, `Cleanup`,
`PermissionMode`, `SandboxPolicyView`, ...) are `PropEnum` unions. See [frames,
payload fidelity and the opaque boundary](concepts-and-security.md#frames-payload-fidelity-and-the-opaque-boundary).

## Cancel and close sessions

Call `await session.cancel()` for cooperative cancellation and always
`await session.close()`, inspecting `ReclaimProofView` (`cleanup` is `"done"`,
`"failed"`, or `"not_needed"`; see [supervision, cancellation and reclaim](concepts-and-security.md#supervision-cancellation-and-reclaim)).
Closing a session does not close the hub; call `await hub.close()` when finished,
and disposed calls reject with `HANDLE_CLOSED`. The `Drop` safety net terminates an
unreclaimed tree, but `close()` is the only way to obtain a `ReclaimProofView`.

## Resume sessions and attach MCP servers

`resume` and `mcpServers` in `ContractView` are available on `agentic` sessions.

```ts
import type { McpServerView } from "agents-hub";

const servers: McpServerView[] = [
  { transport: "stdio", name: "files", program: "mcp-server-files", args: ["--read-only"], envKeys: ["MCP_WORKSPACE"] },
  { transport: "http", name: "docs", url: "http://127.0.0.1:8080/mcp" },
];
const session = await hub.openSession(runtime, { profile: "agentic", resume: "runtime-session-id", mcpServers: servers });
```

- `resume` is 1–512 ASCII graphic bytes and requires `resume` support (`acp`, `claude`, `codex`, `dsh`, `pi-rpc`).
- `McpServerView` is a tagged union on `transport` (`stdio` with `program`/`args`/`envKeys`, `http`/`sse` with `url`/`headerEnvKeys?`); mismatched fields fail loudly.
- `envKeys` and `headerEnvKeys` carry names only (values stay in the kernel); limits match the Rust kernel (`INVALID_INPUT`/`UNTRUSTED_FILE` as above). A driver without `mcp_injection` throws `UNSUPPORTED` for non-empty `mcpServers`. See [MCP `env_keys`](concepts-and-security.md#mcp-env_keys) and [driver capability support levels](supported-harnesses.md#driver-capability-support-levels).

## Register a custom ACP agent

Call `hub.registerAcpAgent` to register a custom ACP executable without editing `harnesses.json`.

```ts
import type { RuntimeView } from "agents-hub";

const custom: RuntimeView = await hub.registerAcpAgent({
  id: "my-agent",
  program: "my-agent",
  argv: ["acp"],
  clientInfo: { name: "my-app", version: "1.0.0" },
});
```

`AcpAgentSpecView` requires `id` and `program`, accepts optional `argv` (defaults to an empty list) and optional `clientInfo`. `program` is a bare name resolved on the caller `PATH` by pure-Rust discovery or a trust-verified absolute path. The `id` must not collide with a built-in manifest entry or spelling. The method resolves and verifies the executable and returns an opaque `RuntimeView`.

## Security and environment

Native driver children inherit the caller process environment unchanged, unfiltered by the `nsh.json` JavaScript `process.env` allowlist. The kernel never exposes credential values or reads credential files; recognized authentication failures reject with sanitized `HOST_AUTH_UNAVAILABLE` and a constant per-host message. Read [credentials and process environment](concepts-and-security.md#credentials-and-process-environment) for the authoritative policy and auth classification tiers.

## Verify locally and test

Run these commands from your app or example directory:

```sh
nsh check
nsh test
```

CI runs `nsh test` in debug mode with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for faster turnaround; run `nsh test --release` when you want release-build verification locally. The published `agents-hub-nshm` crate provides the `AgentsHub` and `Session` APIs described above, including `runOnce` and `registerAcpAgent`. Development-only Mock fixtures and test helpers for multi-binding scenarios, token `usage`, `hostAuth`, `default` permission mode, and `runOnce` coverage live in the non-published `crates/agents-hub-dev` workspace crate (`publish = false`) used by the repository workbench; no standalone testing crate is published to crates.io. See [hosts and platforms](hosts-and-platforms.md) for platform and toolchain details.
