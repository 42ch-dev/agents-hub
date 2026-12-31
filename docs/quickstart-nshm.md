# Quickstart: Native Shell (`agents-hub-nshm`)

This guide shows you how to run an agentic turn from a Native Shell app and then use discovery, inspection, permission modes, model selection, MCP servers, and custom ACP agents. The TypeScript boundary exposes only the `AgentsHub` and `Session` classes. The crate targets Native Shell 0.12 and `nsh-core` 0.12.0.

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

## Read static harness presentation

The static `AgentsHub` methods read the bundled harness presentation catalog and icons without calling `AgentsHub.open()` or running discovery. They are available before any hub handle exists and never touch the host:

```ts
import { AgentsHub } from "agents-hub";
import type { HarnessCatalogEntryView, HarnessIconKind } from "agents-hub";

const catalog: HarnessCatalogEntryView[] = AgentsHub.harnessCatalog();
const dsh = AgentsHub.harnessMeta("DSH");
const kind: HarnessIconKind = AgentsHub.harnessIcon("oh-my-pi")?.kind ?? "fallback";
const custom = AgentsHub.harnessIconOrFallback("my-agent", "My Agent");
```

- `AgentsHub.harnessCatalog()` returns the 26 built-in `HarnessCatalogEntryView` rows in manifest order (`id`, `displayName`, `shortName`, `vendor`, `aliases`, `homepage`, `loginHint`, `installHint`, `transports`, `profiles`, `accentColor { light, dark }`, `iconKind`, `hasOfficialIcon`).
- `AgentsHub.harnessMeta(idOrAlias)` resolves a canonical id, alias, or command name case-insensitively and returns `HarnessCatalogEntryView | null`.
- `AgentsHub.harnessIcon(idOrAlias)` returns `HarnessIconView | null` (`kind`, `viewBox`, `paths[{ d, fillRule, stroke, strokeWidth }]`, `svg`, `initials`). `prime-agent` uses the monogram fallback `PA` with empty `paths` and `svg`; official entries carry the exact bundled SVG text.
- `AgentsHub.harnessIconOrFallback(idOrAlias, displayName?)` returns the built-in icon when known and otherwise a deterministic monogram fallback, suitable for custom or unknown entries.

The unions are `HarnessIconKind` (`"official" | "fallback"`) and `IconFillRule` (`"nonzero" | "evenodd"`). Harness presentation data is bundled through `agents-hub`'s `brand-assets` feature and requires no `agents-hub-nshm` feature.

## Discover, inspect, and probe

Use these methods to inspect a host before you open a session:

- `await hub.findRuntime(entry, options?)` resolves a canonical id or alias to `RuntimeView | null` (with optional `DiscoveryOptionsView`). It returns `null` for unknown, not-installed, untrusted, or probe-failed entries, resolves verified extra runtimes, and never exposes host paths. A disposed hub rejects with `HANDLE_CLOSED`.
- `await hub.discover(options?)` accepts optional `DiscoveryOptionsView` (`{ loginShell?: boolean; extraDirs?: string[] }`; omitted keeps the pure-Rust scan) and returns `DiscoveryView`:
  - `runtimes` (opaque `{ handle, entry }` values), `notInstalled`, `probeFailed`, `untrusted`, `adaptations`, and `spellings`. Executable paths never cross the boundary.
  - `probeFailedReasons` and `untrustedReasons` (`DiscoveryFailureView { entry, reason, trustReason? }`, where `DiscoveryFailureReason` is `untrusted_executable`, `probe_batches_failed`, `probe_timeout`, `probe_exited`, `probe_output_limit`, `probe_spawn_failed`, or `probe_failed`). `trustReason` carries the sanitized `TrustFailureReason` for `untrustedReasons` and is `null` for `probeFailedReasons`.
  - Each `AdaptationView` row in `adaptations` includes manifest metadata (`displayName`, `homepage`, `loginHint`, `installHint`), `catalogAvailable`, `catalogSource`, `catalogTier`, and `catalogReason`.
- `await hub.discoverSummary(options?)` returns `RuntimeSummaryView[]`, joining that metadata with `status` (`RuntimeStatus`: `"verified" | "not_installed" | "probe_failed" | "untrusted"`), optional `runtime`, `trustFailureReason`, `adaptation`, `profileBindings`, `hostAuth`, and `catalogTier`. `AgentsHub.validateOutputSchema(schema)` is a static validator for the portable strict-object schema subset and throws `INVALID_INPUT` naming the JSON pointer when rejected.
- `await hub.doctor(options?)` returns `DoctorReportView` (`entries` of `DoctorEntryView`) with sanitized `fixHint`, optional `probeProfile`, `probeLatencyMs`, `probeHostAuth`, `probeFailureStage`, and `probeRefusal` (`RefusalCode | null`). It never sends prompts or reads credentials.
- `hub.inspectProfile(runtime, profile)` is synchronous and returns `ProfileBindingView`; `hub.inspectProfileBinding(runtime, binding, profile)` selects one named binding. Read `capabilities`, `support`, `pureReasoningSupport`, `structuredShotSupport`, `supportsModelSelection`, `supportsModelProvider`, `supportsReasoningEffort`, `supportsServiceTier`, `supportsSessionEnv`, `supportsPersistSession`, and `hostAuth`.
- `await hub.probeFor(runtime, profile)` and `await hub.probeForBinding(runtime, binding, profile)` perform the driver handshake without sending a prompt and return `ProbeView` (`driver`, `profile`, `negotiated`, `support`, `hostAuth`, `handshakeMs`, and related capability fields).
- `await hub.runOnce(runtime, contract, request, onFrame?, onApproval?)` opens a session, runs one turn streaming validated frames (payload-faithful; no semantic redaction) with optional interactive approvals, and always closes the session, returning `RunOnceResultView` (`{ outcome, proof }`).
- `await hub.listModels(runtime)` returns the host-level `ModelCatalogView` (`providers`, `source`, `customizable`, `readonlyReason`, `harnessId`, `defaultProvider`, `defaultModel`, `droppedCount`) independently of the active profile.
- `session.id()` returns the opaque `ses_…` session handle and `session.capabilities()` returns the measured narrowed `CapabilityView`; both throw `HANDLE_CLOSED` after disposal.

Use optional `ContractView.binding` when a host declares more than one binding for the same profile (for example, `dsh` declares `"agentic"` over `native_sdk` and `"acp"` as a fallback).

`inspectProfile` throws `UNSUPPORTED` only when the selected profile has no binding row. A missing or non-admitting driver returns an unadapted row with `driver: null` and unobserved support instead of throwing. An unissued runtime token throws `UNKNOWN_RUNTIME`.

`hostAuth` is `"unobserved"`, `"ready"`, or `"unavailable"`. It is separate from capability support levels (`"supported"`, `"not_implemented"`, `"protocol_unsupported"`, and `"unobserved"`). A probe records the driver's reported status, and a successful turn can record `"ready"`. An `"unobserved"` result never overwrites a recorded `"ready"` or `"unavailable"` state.

## Choose a profile and turn request

- **`ContractView`** requires `profile` (`"agentic"`, `"pure_reasoning"`, or `"structured_shot"`) and accepts optional `binding`, `permissionMode`, `cwd`, `timeoutMs`, `model`, `reasoningEffort`, `resume`, `mcpServers`, `sandboxPolicy` (`SandboxPolicyView`: `"host_default" | "read_only" | "workspace_write" | "full_access"`, omitted by default), `instructions` (`agentic`), `maxTurns` (positive integer, `agentic`), and `env` (`EnvVarView { key, value }`).
- **`TurnRequestView`** requires `prompt` and accepts optional `profile`, `consent` (`{ provider, modelId, api, baseUrl }`), `outputSchema`, `instructions` (`string | null` on `pure_reasoning` and `structured_shot`), `attachments` (`ContentBlockView[]` on `agentic`), and `signal` (Web `AbortSignal | null`). Aborting the signal cooperatively cancels the active `session.turn()` or `hub.runOnce()` and settles with a `CANCELLED` refusal and truthful `promptDispatched`. The registered `abort` listener mirrors `nsh-core` 0.12.0 and stays attached until the signal aborts or is garbage-collected, so pass a fresh one-shot `AbortSignal` per turn. Already-aborted signals also cancel before prelude attestation.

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

- **`timeoutMs`** in `ContractView` sets the only overall turn deadline. It must be positive and representable as `u64`; zero or unrepresentable values throw `INVALID_INPUT`, and there is no fixed upper cap. Omit `timeoutMs` to run without an overall deadline. Drivers enforce separate protocol-step budgets for handshake, cancel, and close.
- **`model`** in `ContractView` has the shape `{ modelId, provider?, reasoningEffort?, serviceTier? }`. It is admitted on `agentic` and `structured_shot` and throws `INVALID_INPUT` on `pure_reasoning`.
- **`reasoningEffort`** on `ContractView` overrides reasoning effort without a model selection. It is admitted only on `agentic` and `structured_shot` (throws `INVALID_INPUT` on `pure_reasoning`), requires `supportsReasoningEffort` (`UNSUPPORTED` otherwise), must pass `safe_catalog_name` (`INVALID_INPUT` otherwise), and is mutually exclusive with `model.reasoningEffort` (`INVALID_INPUT` if both are set).
  - Admission requires `supportsModelSelection` on the binding row, `supportsModelProvider` for a provider override, and `safe_catalog_name`-valid values (`INVALID_INPUT` when unsafe, `UNSUPPORTED` when the driver lacks a flag).
  - Catalog membership is not required: pass a real provider ID (`kind === "real"`) when you have one, never `"host_managed"`, and omit `provider` for a `host_managed`-only or uncatalogued destination. Provider overrides are independent of `customizable` and `catalogAvailable`. Full rules live in [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).
- **`structured_shot` instructions and schema:** `TurnRequestView.instructions` is optional and task-scoped: `omp-structured-shot` and `claude` pass it as the sealed `--system-prompt` argument for each ephemeral process, and `codex` starts an ephemeral per-turn thread with `developer_instructions`. Codex maps a JSON-RPC `-32602` (`InvalidParams`) structured-schema rejection to `INVALID_INPUT`. Keep `outputSchema` inside the portable strict-object JSON Schema subset accepted by all three drivers: `type: "object"`, `additionalProperties: false`, every declared property listed in `required`, nullable fields expressed as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms. There are no per-keyword schema dialect capability flags.

## Read model catalogs and session models

Read `catalogTier` and `catalogReason` on the runtime's `AdaptationView` row from `hub.discover()` alongside `hub.listModels(runtime)`:

- `catalogTier` is `"catalog"`, `"default_only"`, `"session_advertised"`, or `"unavailable"`. `catalogAvailable` is `true` only when discovery is verified and the tier is `"catalog"`; `default_only` catalogs (`dsh`) resolve through `listModels` with `defaultProvider`/`defaultModel`.
- `provider.kind` is `"real"` or `"host_managed"` (`defaultProvider` is never `host_managed`), and `droppedCount` is a sanitized count only.
- When `listModels` rejects, the message is `model catalog is <tier> (<reason>)`: call `advertisedModels()` / `currentModel()` for `session_advertised`, or offer a manual `{ modelId }` override (with a typed real `provider` when `supportsModelProvider`) for `unavailable`.

Full fields and recipes are in [supported harnesses](supported-harnesses.md#catalog-recipes-and-availability) and [session profiles and support levels](concepts-and-security.md#session-profiles-and-support-levels).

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
  const switched = await session
    .setModel({ modelId: "my-model", provider: "openai" })
    .then(() => true, (error) => {
      const refusal = AgentsHub.parseRefusal(error);
      if (refusal?.code === "UNSUPPORTED") return false; // only acp, pi-rpc, and codex support setModel
      throw error;
    });
  console.log(models?.defaultModel ?? null, advertised.length, current?.modelId, switched, await session.currentModel());
} finally {
  await session.close();
}
```

`session.setModel(...)` switches an open session in place on `acp`, `pi-rpc`, and `codex`; other drivers and sessions without an advertised model option reject with `UNSUPPORTED`, which the example handles instead of throwing so it also works when the earlier snippet selected `omp`.

## NSHM lifecycle

`await AgentsHub.open({ cwd })` creates the boundary and `hub.close()` reclaims every
tracked live session before disposing it; `hub.closeAll()` returns a `ReclaimProofView`
for those sessions without disposing the hub. Disposed hub or session calls reject with
`HANDLE_CLOSED`. The flow is `discover` → `discoverSummary` / `doctor` →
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

- **`session.turn(request, onFrame?, onApproval?)`** streams `FrameView` values FIFO with monotonic `seq` and resolves with `TurnOutcomeView` (`{ stop: { reason }, usage? }`).
- **Frames** include `text`, `thought`, `tool_call`, `tool_call_update` (optional `status`, `isError`, `exitCode`, `diff`), `status`, `plan` (payload-faithful text bounded only to the metadata limit), and live `usage` (`{ kind: "usage", seq, usage: UsageView }`). One explicit per-turn 64 MiB memory guard returns `PROTOCOL_ERROR` instead of truncating frames; model and tool payloads pass through faithfully.
- **Refusals:** a failed turn rejects with `{ code, message }` plus optional sanitized `stage`, `exitCode`, and `protocolCode` fields, and never resolves `"refused"`. `AgentsHub.parseRefusal(error)` returns `{ code, message, promptDispatched } | null` without throwing; `promptDispatched` is `true` only after prompt bytes were sent. `AgentsHub.refusalRetryable(error)` returns whether the code's class is `retry` (non-refusals are `false`), `AgentsHub.refusalRecoveryClass(error)` returns `RecoveryClass` (`"retry" | "caller_action" | "external_action" | "permanent"`, non-refusals are `"permanent"`), `AgentsHub.refusalTrustReason(error)` returns a `TrustFailureReason | null` only for an `UNTRUSTED_FILE` refusal, and `AgentsHub.refusalStage(error)` / `refusalExitCode(error)` / `refusalProtocolCode(error)` parse the failure stage (`FailureStage | null`), process exit code, and protocol error code. Closed enums (`RefusalCode`, `FailureStage`, `Cleanup`, `PermissionMode`, `SandboxPolicyView`, ...) are `PropEnum` unions. See [frames, payload fidelity and the opaque boundary](concepts-and-security.md#frames-payload-fidelity-and-the-opaque-boundary) and the [refusal code cheat sheet](concepts-and-security.md#refusal-code-cheat-sheet).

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

For a deterministic test double, put an executable `mock-acp` script on `PATH` that answers newline-delimited ACP JSON-RPC (`initialize`, `session/new`, `session/prompt`) and emits a `session/update` with `update.sessionUpdate: "agent_message_chunk"` and `content: { type: "text", text }`. The script used in the [Rust quickstart](quickstart-rust.md#minimal-acp-test-double-mock-acp) works unchanged; `session/new` returns `{ sessionId }`, and `session/prompt` returns `{ stopReason: "end_turn" }` after streaming the update. Then register and open it:

```ts
const runtime = await hub.registerAcpAgent({ id: "mock-agent", program: "mock-acp" });
const session = await hub.openSession(runtime, { profile: "agentic", timeoutMs: 60_000 });
try {
  let text = "";
  const outcome = await session.turn({ prompt: "Hello" }, (frame) => {
    if (frame.kind === "text") text += frame.delta;
  });
  console.log(text, outcome.stop.reason);
} finally {
  await session.close();
}
```

## Multiple NSHM modules in one Native Shell app

An app that uses `agents-hub-nshm` alongside another business NSHM module on the same `nsh-core 0.12.x` line declares both in one `nsh.json`; Native Shell builds them into one Mach-O binary. Keep the `agents-hub-nshm` dependency key and pin both to the same `nsh-core 0.12.0` line through their published versions.

```json
{
  "dependencies": {
    "business-module-nshm": {
      "version": "<version>",
      "features": []
    },
    "agents-hub-nshm": {
      "version": "<version>",
      "features": ["all-drivers"]
    }
  }
}
```

Each module registers its own native module name (`agents-hub-nshm` registers `"agents-hub"`), so import each from TypeScript under its own specifier. `agents-hub-nshm` requires `nsh-core 0.12.0`; keep `business-module-nshm` on the same `0.12.x` line so Native Shell links one compatible `nsh-core` into the single Mach-O binary. Replace every `"<version>"` with the published crate version.

## Security and environment

Native driver children inherit the caller process environment unchanged, unfiltered by the `nsh.json` JavaScript `process.env` allowlist. The kernel never exposes credential values or reads credential files; recognized authentication failures reject with sanitized `HOST_AUTH_UNAVAILABLE` and a constant per-host message. Read [credentials and process environment](concepts-and-security.md#credentials-and-process-environment) for the authoritative policy and auth classification tiers.

## Troubleshooting

- **`UNTRUSTED_FILE`:** read `DiscoveryFailureView.trustReason` on the `untrustedReasons` row, or `AgentsHub.refusalTrustReason(error)` on a thrown `UNTRUSTED_FILE` refusal. It is one of the 16 `TrustFailureReason` literals; the diagnosis and fix table lives in the [Rust quickstart troubleshooting section](quickstart-rust.md#troubleshooting).
- **`PROBE_FAILED`:** the handshake failed and the code is retryable (`AgentsHub.refusalRetryable(error) === true`, `RecoveryClass: "retry"`). Retry once after cold start; the current ACP handshake budget derives from all stage budgets plus cleanup margin, so a slow first `initialize` no longer starves `session/new`. If persistent, check host login/auth, standalone binary startup, and compare `probeFor` with `openSession` refusal details.
- **`HANDLE_CLOSED`:** the hub or session was disposed; re-open with `AgentsHub.open` and do not reuse a closed `Session`.
- **`supportsSessionEnv`:** read it on `ProfileBindingView` to know whether a driver accepts `ContractView.env`; `omp-structured-shot` enables it for each fresh `omp --mode json` process.

## Verify locally and test

Run these commands from your app or example directory:

```sh
nsh check
nsh test
```

CI runs `nsh test` in debug mode with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` for faster turnaround; run `nsh test --release` when you want release-build verification locally. The published `agents-hub-nshm` crate provides the `AgentsHub` and `Session` APIs described above, including `runOnce` and `registerAcpAgent`. Development-only Mock fixtures and test helpers for multi-binding scenarios, token `usage`, `hostAuth`, `default` permission mode, and `runOnce` coverage live in the non-published `crates/agents-hub-dev` workspace crate (`publish = false`) used by the repository workbench; no standalone testing crate is published to crates.io. See [hosts and platforms](hosts-and-platforms.md) for platform and toolchain details.
