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
| `omp-structured-shot` | Experimental. Enables `omp --mode json` StructuredShot over `headless`. |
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

`permissionMode` is `"denyAll"` (default when omitted), `"allowAll"`, `"default"`, or `"interactive"`. `"denyAll"` and `"default"` are accepted by every driver at open time; `"allowAll"` and `"interactive"` are accepted at open only for `acp`, `claude`, and `codex` on an `agentic` session, and other drivers return `UNSUPPORTED` before spawn. Behavior differs by driver family.

- `"denyAll"` rejects every permission request the driver routes.
- `"allowAll"` on an `agentic` session requires `capabilities.permissionPolicy` (`acp`, `claude`, and `codex` support it) and otherwise throws `UNSUPPORTED` before spawn.
- `"interactive"` routes every permission request to the `onApproval` callback passed to `session.turn`/`hub.runOnce`, which returns an `ApprovalDecisionView` (`allow_once`, `allow_always`, `deny_once`, `deny_always`, `cancel`, or `user_input { text }`). It is fail-closed: a missing callback returns `CANCELLED` (`approval callback unavailable`), a timeout (session `timeoutMs` or a 300-second default) returns `TIMEOUT` (`approval callback timed out`), and a callback error or `cancel` decision denies or cancels the request.
- `"default"` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `AskForApproval::Never` under `"denyAll"` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` under `"default"`, `"allowAll"`, and `"interactive"`, with `ApprovalsReviewer::User` on thread start, resume and structured-shot turns; only `"allowAll"` accepts Codex approval requests, `"interactive"` asks the approval handler, and `"default"` declines or denies them. Claude routes tool permission requests and denies them under `"denyAll"` and `"default"` with the session permission policy reason; only `"allowAll"` allows them, while `"interactive"` asks the approval handler. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `"allowAll"`, `"interactive"`, `resume`, `mcpServers`, `instructions`, and `maxTurns` throw `INVALID_INPUT`, while `"denyAll"` and `"default"` are accepted. Static modes use no JavaScript permission callbacks; `"interactive"` uses the per-turn `onApproval` callback. Read the [permission mode rules](concepts-and-security.md#permission-modes) for details.

## Interactive approvals, multimodal input and steering

- **Interactive approvals:** open with `permissionMode: "interactive"` and pass `onApproval` as the third argument to `session.turn(request, onFrame?, onApproval?)` or the fifth argument to `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`. The callback receives an `ApprovalRequestView` (`id`, `kind` from `tool_call` | `command_execution` | `file_change` | `permissions` | `user_input` | `other`, `title`, optional `detail`, and `options: ApprovalOptionView[]` where each option has `id`, `label`, and `decision`) and resolves to an `ApprovalDecisionView` or a Promise of one. Pending requests are pumped on the engine thread while frames continue; without a callback the request fails closed with `CANCELLED`.
- **Multimodal attachments:** on `agentic` sessions, set `TurnRequestView.attachments` to an array of `ContentBlockView` blocks (`text`, `image_base64`, `image_path`, `file_ref`). An empty or omitted list keeps the prompt-only request shape; non-agentic profiles reject non-empty attachments with `INVALID_INPUT`.
- **Resume token:** `session.resumeToken()` returns the native resume token (or `null`) after open and after each turn; pass it back as `ContractView.resume` on the next `openSession` to continue the session.
- **Mid-turn steering:** `await session.steer(prompt)` delivers a steering prompt to the active turn (`codex`, `dsh`, and `pi-rpc` implement it; other drivers reject with `UNSUPPORTED`).
- **Sandbox, instructions and turn bound:** `ContractView.sandboxPolicy` (`host_default` | `read_only` | `workspace_write` | `full_access`), `instructions`, and `maxTurns` apply to `agentic` sessions; `sandboxPolicy` and `maxTurns` are omitted when unset. `env` (`EnvVarView { key, value }`) overlays `(key, value)` environment variables on the inherited caller environment for the session and is admitted on any profile (admission does not restrict `env` to `agentic`; only `allowAll`, `interactive`, `instructions`, `maxTurns`, `resume`, and `mcpServers` are agentic-only); values stay redacted from `Debug` output and never cross back through views or refusals.

## Set timeouts and models

`timeoutMs` in `ContractView` sets the only overall turn deadline. It must be positive and representable as `u64`. Zero or unrepresentable values throw `INVALID_INPUT`, and there is no fixed upper cap. Omit `timeoutMs` to run without an overall deadline. Drivers still enforce their own protocol-step budgets for handshake, cancel, and close.

`model` in `ContractView` has the shape `{ modelId: "model-id", provider?: "catalog-provider", reasoningEffort?: "high", serviceTier?: "priority" }`:

- It is admitted on `agentic` and `structured_shot` and throws `INVALID_INPUT` on `pure_reasoning`.
- It requires `supportsModelSelection` on the binding row, which is true for `acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`.
- An omitted `provider` uses the runtime default provider. Kernel admission of `provider` requires `supportsModelProvider` on the binding row (`acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`; drivers without it throw `UNSUPPORTED`) and a string accepted by `safe_catalog_name` validation (unsafe or malformed strings throw `INVALID_INPUT`). The kernel does not require that ID to appear in the host catalog, and the driver adjudicates the requested model/provider pair. Pass a real provider ID (`ProviderView.kind === "real"`) when you have one.
- Optional `reasoningEffort` and `serviceTier` require `supportsReasoningEffort` (`acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, `pi-rpc`) and `supportsServiceTier` (`codex` only) on the binding row, returning `UNSUPPORTED` when unsupported and `INVALID_INPUT` when the value fails `safe_catalog_name`.
- Never pass the `"host_managed"` sentinel as `provider`: `host_managed` is the host account's single fixed destination (`id: "host_managed"`, `ProviderView.kind === "host_managed"`, `canEdit: false`, `isDefault: false`), not a selectable provider ID. Omit `provider` when the catalog is `host_managed`-only or marks that provider `host_managed`.
- Provider overrides are independent of `customizable` and `catalogAvailable`: a loaded `catalog` or `default_only` catalog (`catalogTier` `"catalog"` or `"default_only"`) with `kind === "real"` providers can supply `provider`, including a read-only catalog (`customizable: false`, e.g. `codex`) or `dsh` `default_only`. With no catalog (no catalog binding, a `session_advertised`/`unavailable` `catalogTier`, or a catalog refusal), callers may still pass a typed provider ID — including an unknown ID — for kernel/driver adjudication; the reference Workbench forwards such typed non-`"host_managed"` IDs rather than filtering to catalog entries. Pass only `{ modelId }` (omit `provider`) when you want the runtime default provider or have no real provider ID (with `supportsModelSelection` true), or omit `model` for the runtime default model and provider. `api`/`baseUrl` overrides in the workbench remain gated by `customizable && customize()`.
- Codex catalogs list real host provider IDs through `modelProvider/list` and paginated `model/list`, with a `-32601` fallback to `config/read`.

For `structured_shot` turns, `TurnRequestView.instructions` is optional and task-scoped: `omp-structured-shot` and `claude` pass it as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions`. Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. Keep `outputSchema` values inside the portable strict-object JSON Schema subset accepted by all three drivers: `type: "object"`, `additionalProperties: false`, every declared property listed in `required`, nullable fields expressed as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms. There are no per-keyword schema dialect capability flags.

## Read model catalogs and session models

Read `catalogTier` and `catalogReason` on the runtime's `AdaptationView` row (from
`hub.discover()`) before or alongside `hub.listModels(runtime)`:

- `catalogTier` is `"catalog"`, `"default_only"`, `"session_advertised"`, or `"unavailable"`. `catalogReason` is `null` when a catalog source applies, or `"no_recipe"`, `"driver_not_registered"`, `"source_unsupported"`, `"runtime_unverified"`, or `"protocol_has_no_listing"`.
- `catalogAvailable` is `true` exactly when discovery is verified and `catalogTier === "catalog"`. CLI sources (`kimi_provider_list`, `opencode_models`, `cli_recipe`) run through hub CLI execution and are driver-independent for `catalogTier`/`catalogAvailable`; `cli_recipe` never depends on the binding driver.
- `pi` binds `pi_rpc_available_models` on `agentic` (accepted by `pi-rpc`, returning a customizable catalog with `recipes` fallback), and `dsh` binds `dsh_dump_config` on `agentic` (accepted by `dsh`, returning a customizable default-destination catalog). `dsh_dump_config` has tier `default_only` and reports `catalogTier: "default_only"`, `catalogReason: null`, and `catalogAvailable: false`, but `hub.listModels(runtime)` still resolves for it with `defaultProvider`/`defaultModel` (and the workbench loads and renders that default destination without an `UNSUPPORTED` banner; only `catalogAvailable === false` outside `default_only` skips `listModels`).

When `hub.listModels(runtime)` cannot read a headless catalog, it rejects with an
`UNSUPPORTED` error whose `message` is `model catalog is <tier> (<reason>)` (for
example `"model catalog is unavailable (no_recipe)"`,
`"model catalog is unavailable (driver_not_registered)"`,
`"model catalog is unavailable (source_unsupported)"`, or
`"model catalog is session_advertised (no_recipe)"`). Use `AgentsHub.parseRefusal`
to branch on `refusal.code === "UNSUPPORTED"`, then fall back by tier:

- `session_advertised`: open an admitted session and call `await session.advertisedModels()` (resolves to `ModelView[]`) and `await session.currentModel()` (resolves to `ModelView | null`). Both methods reject on a session/protocol refusal or after session disposal, so treat refusals as best-effort misses.
- `default_only`: for `dsh` `hub.listModels` resolves directly with `defaultProvider`/`defaultModel` and its real provider row; only if `listModels` itself refuses, fall back to default config information or a manual `{ modelId }` override when `supportsModelSelection` is true.
- `unavailable`: when `supportsModelSelection` is true, offer a manual `{ modelId }` override, optionally with a typed real provider ID (never `"host_managed"`, and not restricted to catalog entries) when `supportsModelProvider` is true; omit `provider` for the runtime default provider.

`ModelCatalogView.providers` rows (`ProviderView`) expose `id`, `models`
(`ModelView[]`), `kind` (`"real"` or `"host_managed"`), `displayName`, `providerType`,
`baseUrl`, `isDefault`, and `canEdit`. `ModelView` entries carry `modelId`,
`provider?: string | null`, `api`,
`baseUrl`, `displayName`, `description`, `isDefault`, `contextWindow`,
`maxOutputTokens`, `capabilities`, `inputModalities`, `reasoningEfforts`,
`defaultReasoningEffort`, `serviceTiers`, and `upgrade`. `defaultProvider` never
contains a `host_managed` ID, and `droppedCount` is only the sanitized count of
providers and models removed by kernel sanitization — dropped values never cross
the boundary.

```ts
import { AgentsHub } from "agents-hub";

const models = await hub.listModels(runtime).catch((error) => {
  const refusal = AgentsHub.parseRefusal(error);
  if (refusal?.code === "UNSUPPORTED") {
    console.warn("catalog refusal:", refusal.message); // model catalog is <tier> (<reason>)
    return null;
  }
  throw error;
});

const session = await hub.openSession(runtime, { profile: "agentic", timeoutMs: 60_000 });
try {
  const advertised = await session.advertisedModels().catch(() => []);
  const current = await session.currentModel().catch(() => null);
  console.log("catalog:", models?.defaultModel ?? null, "session models:", advertised.length, current?.modelId);
  await session.setModel({ modelId: "my-model", provider: "openai" });
  console.log("switched:", await session.currentModel());
} finally {
  await session.close();
}
```

## NSHM lifecycle and Tier-1 exact destination

A typical NSHM lifecycle is:

1. `await AgentsHub.open({ cwd })` opens the boundary; `hub.close()` disposes it. Any call on a disposed hub or session fails with `HANDLE_CLOSED` (async methods reject; synchronous methods throw).
2. `await hub.discover(options?)` returns `DiscoveryView`. Each `AdaptationView` row carries `catalogTier` (`"catalog" | "default_only" | "session_advertised" | "unavailable"`), `catalogReason`, `catalogAvailable`, `catalogSource`, `supportedProfiles`, and `profileBindings`; closed enums are generated as `PropEnum` string-literal unions.
3. `hub.inspectProfileBinding(runtime, binding, profile)` / `hub.inspectProfile(runtime, profile)` return `ProfileBindingView`; `await hub.probeForBinding(runtime, binding, profile)` / `await hub.probeFor(runtime, profile)` run a prompt-free handshake and return `ProbeView`.
4. `await hub.listModels(runtime)` reads `ModelCatalogView`. `providers[].kind` is `ProviderKind` (`"real" | "host_managed"`), and `defaultProvider` / `defaultModel` name the runtime's default destination (a `host_managed` provider never supplies `defaultProvider`).
5. `await hub.openSession(runtime, contract)` returns a `Session`. `session.id()` is the opaque `ses_…` handle, `session.capabilities()` is the measured narrowed `CapabilityView`, and `session.turn(request, onFrame?, onApproval?)` streams `FrameView` values (including `kind: "plan"` with `text`).
6. Open sessions expose `session.resumeToken()`, `await session.steer(prompt)`, `await session.advertisedModels()`, `await session.currentModel()`, and `await session.setModel({ modelId, provider?, reasoningEffort?, serviceTier? })`. `setModel` switches in place on `acp`, `pi-rpc` and `codex` sessions (ACP accepts `provider` as validated selection metadata without sending it on the wire, rejects `serviceTier` with `UNSUPPORTED`, requires an advertised thought-level config option for `reasoningEffort` (`UNSUPPORTED` otherwise), and returns `UNSUPPORTED` when the session advertises no model config option; PiRPC requires an explicit `provider`; Codex accepts `modelId`, `provider`, `reasoningEffort`, and `serviceTier`); other drivers return `UNSUPPORTED`. Refusals carry `promptDispatched`, and `session.close()` returns a `ReclaimProofView` whose `cleanup` can be `"not_needed"` for a lazy driver that never spawned a process.

**Tier-1 exact-destination check.** For a `pure_reasoning` destination, treat it as an exact Tier-1 destination only when `binding.pureReasoningSupport.destinationAttestation === "supported"`, the selected catalog provider has `provider.kind === "real"`, and both `api` and `baseUrl` are non-empty (a complete `provider`/`modelId`/`api`/`baseUrl` quadruple). There is deliberately no separate `exactDestination` boolean: `pureReasoningSupport.destinationAttestation` plus the four-field `Destination` validation already express it. A `host_managed` provider or a blank destination field never qualifies.

## Stream frames and handle refusals

`session.turn(request, onFrame?, onApproval?)` resolves with `TurnOutcomeView` after the turn finishes. `onFrame` is an optional callback that receives `FrameView` values in FIFO order with a monotonic per-turn `seq`; `onApproval` is the optional interactive-approval callback. One explicit per-turn memory guard (`MAX_BYTES_PER_TURN = 64 MiB`) returns a clear `PROTOCOL_ERROR` refusal when exceeded, and frames are never silently truncated or rewritten.

`FrameView` is a tagged union on `kind`:

- `"text"` and `"thought"` carry `seq` and `delta`.
- `"tool_call"` carries `seq`, `id`, `name`, and `input`.
- `"tool_call_update"` carries `seq`, `id`, `output`, and optional structured `status` (`"pending"`, `"running"`, `"completed"`, or `"failed"`), `isError`, `exitCode`, and `diff`.
- `"status"` carries `seq` and `message` from `"starting"`, `"running"`, `"cancelling"`, `"completed"`, or `"failed"`.
- `"plan"` carries `seq` and bounded `text` (payload-faithful, truncated only to the metadata byte limit, never semantically redacted) for ACP plan or non-error descriptive updates (never downgraded to a failed status).

Model text, structured output, and tool payloads pass through faithfully, and only opaque metadata is validated at the boundary. `TurnOutcomeView` is `{ stop: { reason }, usage? }` with `reason` equal to `"end_turn"`, `"max_turns"`, or `"cancelled"` and optional `usage` (`UsageView` with `inputTokens`, `outputTokens`, and optional `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`, `contextWindowUsed`, and `contextWindowSize`).

A failed turn rejects the Promise with `{ code, message }` and never resolves with a `"refused"` stop reason. Use `AgentsHub.parseRefusal(error)` to decode the error safely.

```ts
try {
  const outcome = await session.turn({ prompt: "Summarize the repository" });
  console.log(outcome.stop.reason);
} catch (error) {
  const refusal = AgentsHub.parseRefusal(error);
  if (refusal) {
    console.error(refusal.code, refusal.message);
  }
}
```

`AgentsHub.parseRefusal` returns `{ code, message, promptDispatched } | null` and never throws on a plain `Error`, `TypeError`, `null`, or unrecognized shape; `promptDispatched` is `true` only when prompt bytes had already been sent before the refusal, and defaults to `false` for plain `{ code, message }` objects. You can also call `AgentsHub.refusalCodes()` and `AgentsHub.capabilityNames()` for the stable string vocabularies. Closed enum values are typed as `PropEnum` string-literal unions (for example `Cleanup` includes `"not_needed"`, `RefusalCode` includes `"HANDLE_CLOSED"`, `"RATE_LIMITED"`, `"QUOTA_EXCEEDED"`, `"MODEL_NOT_FOUND"`, and `"CONTEXT_OVERFLOW"`, `PermissionMode` includes `"interactive"`, and `SandboxPolicyView` is `"host_default" | "read_only" | "workspace_write" | "full_access"`). Upstream rate limits, quota exhaustion, missing models, and context overflow reject with those actionable refusal codes from a bounded sanitized error summary.

## Cancel and close sessions

Call `await session.cancel()` during an active turn to request cooperative cancellation. Always `await session.close()` and inspect the returned `ReclaimProofView` (`reason`, `leaderExit`, `treeExit`, `survivors`, `abort`, `cleanup`, `escalatedToKill`, and `class`). `cleanup` is `"done"`, `"failed"`, `"skipped"`, or `"not_needed"` (a lazy driver that never spawned a process); `survivors` stays `0` for a reclaimed proof.

Closing a session does not close the hub. Call `await hub.close()` when your app is finished with the boundary. After a hub or session is disposed, its methods reject with the `HANDLE_CLOSED` refusal instead of throwing a bare error. If a process tree was never reclaimed, the kernel's `Drop` safety net terminates the process group on disposal, but `close()` is the only way to obtain a `ReclaimProofView`.

## Resume sessions and attach MCP servers

`resume` and `mcpServers` in `ContractView` are available on `agentic` sessions.

```ts
import type { McpServerView } from "agents-hub";

const servers: McpServerView[] = [
  {
    transport: "stdio",
    name: "files",
    program: "mcp-server-files",
    args: ["--read-only"],
    envKeys: ["MCP_WORKSPACE"],
  },
  { transport: "http", name: "docs", url: "http://127.0.0.1:8080/mcp" },
];

const session = await hub.openSession(runtime, {
  profile: "agentic",
  resume: "runtime-session-id",
  mcpServers: servers,
});
```

- `resume` must be 1 to 512 ASCII graphic bytes (`0x21..=0x7e`) and requires the driver's `resume` support level to be `"supported"`. `acp`, `claude`, `codex`, `dsh`, and `pi-rpc` support resume.
- `McpServerView` is a tagged discriminated union on `transport`: `{ transport: "stdio", name, program, args, envKeys }`, `{ transport: "http", name, url, headerEnvKeys? }`, or `{ transport: "sse", name, url, headerEnvKeys? }`. Mismatched fields fail loudly at compile time and runtime.
- `envKeys` carries variable names only, and values are read from the hub process for that MCP child at spawn. `headerEnvKeys` names hub-process environment variables whose values are sent as HTTP headers at spawn (`_` becomes `-`), carrying names only. Values never cross the Native Shell boundary.
- Limits match the Rust kernel: at most 16 unique lowercase names matching `[a-z0-9][a-z0-9-_]*`, bounded args and URLs, bare program names or trust-verified absolute paths, and URLs without userinfo or fragments. Format and limit violations throw `INVALID_INPUT`; an absolute program that is not trust-verified throws `UNTRUSTED_FILE`.
- A driver whose `mcp_injection` support is not `"supported"` throws `UNSUPPORTED` when `mcpServers` is non-empty. Codex accepts stdio MCP only, and `dsh` does not support MCP injection. Check [driver capability support levels](supported-harnesses.md#driver-capability-support-levels) before enabling these options.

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

Native driver children inherit the caller process environment unchanged, with no `env_clear()` scrubbing. This native inheritance is not filtered by the `nsh.json` JavaScript `process.env` allowlist, so control your app's launch environment directly. The kernel never exposes credential values or reads credential files. Recognized authentication failures reject with sanitized `HOST_AUTH_UNAVAILABLE` and a constant per-host message.

Read [credentials and process environment](concepts-and-security.md#credentials-and-process-environment) for the authoritative policy and auth classification tiers.

## Verify locally and test

Run these commands from your app or example directory:

```sh
nsh check
nsh test
```

CI runs `nsh test` in debug mode with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for faster turnaround; run `nsh test --release` when you want release-build verification locally. The published `agents-hub-nshm` crate provides the `AgentsHub` and `Session` APIs described above, including `runOnce` and `registerAcpAgent`. Development-only Mock fixtures and test helpers for multi-binding scenarios, token `usage`, `hostAuth`, `default` permission mode, and `runOnce` coverage live in the non-published `crates/agents-hub-dev` workspace crate (`publish = false`) used by the repository workbench; no standalone testing crate is published to crates.io. See [hosts and platforms](hosts-and-platforms.md) for platform and toolchain details.
