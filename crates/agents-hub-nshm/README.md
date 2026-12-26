# agents-hub-nshm

`agents-hub-nshm` is the opaque Native Shell 0.11 boundary over the `agents-hub` harness kernel. It exposes two classes to TypeScript, `AgentsHub` and `Session`, so host commands, executable paths, process IDs, and environment values stay inside the kernel.

The crate uses `nsh-core` 0.11.0 and MSRV `1.97`. It defaults to no built-in drivers (`default = []`), so enable `all-drivers` or specific driver features in `nsh.json`. The dependency key in `nsh.json` is `"agents-hub-nshm"`, and the registered Native Shell module you import in TypeScript is `"agents-hub"`. Use `"<version>"` from the published crate version.

## Minimal example

Declare the module in `nsh.json`:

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

This TypeScript snippet discovers runtimes, opens an `agentic` session, runs one turn, and closes the session and hub:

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

Omitting `permissionMode` in `openSession` defaults to `"denyAll"`. Replace `/path/to/project` with your working directory.

## Features

| Feature | Effect |
|---|---|
| `default` | `[]`. Builds the boundary without built-in drivers. |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `pi-rpc` | Forwards the named driver feature to `agents-hub`. |
| `omp-structured-shot` | Forwards the Experimental StructuredShot driver feature. |
| `all-drivers` | Enables all seven built-in drivers. |

## Capabilities and views

- `await hub.discover(options?)` accepts optional `DiscoveryOptionsView` (`{ loginShell?: boolean; extraDirs?: string[] }`) and returns `DiscoveryView` with opaque `runtimes` plus `notInstalled`, `untrusted`, `probeFailed`, `probeFailedReasons` and `untrustedReasons` (`DiscoveryFailureView { entry, reason }` with `DiscoveryFailureReason` categories), `adaptations`, and `spellings`. Each `AdaptationView` row carries `catalogAvailable`, `catalogSource`, `catalogTier` (`"catalog"`, `"default_only"`, `"session_advertised"`, or `"unavailable"`), and `catalogReason` (`null` or `"no_recipe"`, `"driver_not_registered"`, `"source_unsupported"`, `"runtime_unverified"`, `"protocol_has_no_listing"`).
- `hub.inspectProfile(runtime, profile)` is synchronous and returns one `ProfileBindingView`; `hub.inspectProfileBinding(runtime, binding, profile)` selects a named binding. Both expose capability booleans, support levels, `supportsModelSelection`, `supportsModelProvider`, `supportsReasoningEffort`, `supportsServiceTier`, and `hostAuth`.
- `await hub.probeFor(runtime, profile)` and `await hub.probeForBinding(runtime, binding, profile)` run a driver handshake for that profile/binding without sending a model prompt.
- `await hub.runOnce(runtime, contract, request, onFrame?, onApproval?)` opens a session, runs one turn streaming validated frames (payload-faithful; no semantic redaction) with optional interactive approvals, and always closes it, returning `RunOnceResultView` (`{ outcome, proof }`).
- `await hub.listModels(runtime)` returns the host's `ModelCatalogView` independently of the active profile, with `providers` (`ProviderView` carrying `id`, `models`, `kind` (`"real"` or `"host_managed"`), `displayName`, `providerType`, `baseUrl`, `isDefault`, `canEdit`), `source`, `customizable`, `readonlyReason`, `harnessId`, `defaultProvider`, `defaultModel`, and `droppedCount` (the sanitized count of removed providers and models only). `catalogAvailable` is `true` iff discovery is verified and `catalogTier` is `"catalog"`; hub-executed CLI sources (`kimi_provider_list`, `opencode_models`, and `cli_recipe`) are driver-independent, while `dsh_dump_config` maps to `default_only` with `catalogAvailable: false`. Despite `catalogAvailable: false`, `default_only` catalogs still resolve through `listModels` with `defaultProvider`/`defaultModel`.
- `await session.advertisedModels()` returns `Promise<ModelView[]>`, `await session.currentModel()` returns `Promise<ModelView | null>`, and `await session.setModel({ modelId, provider?, reasoningEffort?, serviceTier? })` switches an open session in place (ACP, PiRPC and Codex; other drivers return `UNSUPPORTED`). All reject on a session refusal or with `HANDLE_CLOSED` after disposal. Use advertised/current models for `session_advertised` tiers (where headless `listModels` reports `UNSUPPORTED` with `model catalog is session_advertised (no_recipe)`), not as a headless catalog substitute. `ModelView` exposes `modelId`, `provider`, `api`, `baseUrl`, `displayName`, `description`, `isDefault`, `contextWindow`, `maxOutputTokens`, `capabilities`, `inputModalities`, `reasoningEfforts`, `defaultReasoningEffort`, `serviceTiers`, and `upgrade`.
- `session.id()` returns the opaque `ses_…` handle and `session.capabilities()` returns the measured narrowed `CapabilityView`; disposed hub or session calls fail with `HANDLE_CLOSED` (async methods reject; synchronous methods throw). `FrameView` includes `kind: "plan"` (`seq`, payload-faithful `text` bounded to the metadata limit) and structured `tool_call_update` fields (`status`, `isError`, `exitCode`, `diff`), `RefusalView` and refusal-shaped errors carry `promptDispatched`, and `ReclaimProofView.cleanup` can be `"not_needed"`. One explicit 64 MiB per-turn frame memory guard returns `PROTOCOL_ERROR` instead of silently truncating frames.
- Interactive HITL approvals (`ApprovalRequestView`, `ApprovalOptionView`, `ApprovalDecisionView`, `ApprovalKindView`) flow through `onApproval` on `session.turn(request, onFrame?, onApproval?)` and `hub.runOnce(runtime, contract, request, onFrame?, onApproval?)`; multimodal `ContentBlockView` blocks flow through `TurnRequestView.attachments`; `SandboxPolicyView` (`host_default`, `read_only`, `workspace_write`, `full_access`) and `env` (`EnvVarView`) extend `ContractView`; `UsageView` adds optional `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`, `contextWindowUsed`, `contextWindowSize`; `RefusalCode` adds `RATE_LIMITED`, `QUOTA_EXCEEDED`, `MODEL_NOT_FOUND`, `CONTEXT_OVERFLOW`.
- `await hub.registerAcpAgent(spec)` registers a custom ACP executable without editing `harnesses.json` and returns an opaque `RuntimeView`.
- Closed enums are generated as TypeScript string-literal unions (`PropEnum`), and `McpServerView` is a tagged discriminated union on `transport` (`stdio` / `http` / `sse`) so mismatched fields fail loudly. `AcpAgentSpecView.argv` is optional and defaults to an empty list.

`hostAuth` is one of `"unobserved"`, `"ready"`, or `"unavailable"`. Capability support levels (`"supported"`, `"not_implemented"`, `"protocol_unsupported"`, and `"unobserved"`) are separate from `hostAuth`. Use `AgentsHub.parseRefusal(error)` to decode a rejected Promise into `{ code, message, promptDispatched }` or `null` without throwing on non-refusal values; `promptDispatched` is `true` only when prompt bytes had already been sent and defaults to `false` for plain `{ code, message }` objects.

`model` in `ContractView` has the shape `{ modelId, provider?, reasoningEffort?, serviceTier? }` and is admitted on `agentic` and `structured_shot` sessions when `supportsModelSelection` is true. A supplied `provider` requires `supportsModelProvider` on the binding row (`acp`, `codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`), and must pass kernel `safe_catalog_name` validation (`INVALID_INPUT` when unsafe or malformed). Optional `reasoningEffort` and `serviceTier` require `supportsReasoningEffort` (`acp`, `claude`, `codex`, `dsh`, `omp-structured-shot`, `pi-rpc`) and `supportsServiceTier` (`codex` only), returning `UNSUPPORTED` when unsupported and `INVALID_INPUT` when unsafe. The kernel does not require that provider ID to appear in the host catalog: callers should pass a real provider ID (`ProviderView.kind === "real"`) when they have one — independent of `customizable` and `catalogAvailable`, so a read-only catalog (`customizable: false`) such as `codex` or a `default_only` catalog such as `dsh` supplies `provider` when a real provider is selected. Never pass `"host_managed"` as `provider`: `host_managed` (`ProviderView.kind === "host_managed"`, fixed `id: "host_managed"`, `canEdit: false`) is the host account's managed destination, and `defaultProvider` never points to it. Omit `provider` when the catalog is `host_managed`-only or marks that provider `host_managed`, or to use the runtime default provider. With no catalog (including a `session_advertised`/`unavailable` tier or a catalog refusal), callers may still pass a known typed provider ID — the reference Workbench forwards typed provider IDs, including unknown IDs — for the kernel and driver to adjudicate, or pass `{ modelId }` alone when `supportsModelSelection` is true because model selection does not depend on `customizable`. `model` is rejected with `INVALID_INPUT` on `pure_reasoning`. `timeoutMs` sets the only overall turn deadline and must be positive. A `structured_shot` turn requires `outputSchema` in `session.turn`.

Optional `ContractView.binding` selects a named binding when more than one binding owns `profile`; a blank, unknown, or wrong-profile id throws `INVALID_INPUT`, and omitting it uses the first runnable binding in manifest order. `ContractView` also accepts optional `sandboxPolicy` (`SandboxPolicyView`), `instructions` and `maxTurns` (agentic), and `env` (`EnvVarView { key, value }`). `session.turn` resolves with `TurnOutcomeView` (`{ stop: { reason }, usage? }`), where the optional `UsageView` reports `inputTokens`, `outputTokens`, and optional `cacheReadTokens`, `cacheWriteTokens`, `reasoningTokens`, `costUsd`, `contextWindowUsed`, and `contextWindowSize`.

Optional `instructions` on `pure_reasoning` and `structured_shot` turn requests (Rust `PureReasoning::with_instructions(Option<String>)` / `StructuredShotTask::with_instructions(Option<String>)`, Native Shell `TurnRequestView.instructions`) is task-scoped: on `pure_reasoning` omitted or `null` sends an empty wire string, and on `structured_shot` `omp-structured-shot` and `claude` pass it as the sealed `--system-prompt` argument for each ephemeral process while `codex` starts an ephemeral per-turn thread with `developer_instructions`. Supplying it on `agentic` throws `INVALID_INPUT`. Non-empty `TurnRequestView.attachments` (`ContentBlockView[]`: `text`, `image_base64`, `image_path`, `file_ref`) are accepted on `agentic` turns only and map to `TurnRequest::Multimodal`; non-agentic profiles reject attachments with `INVALID_INPUT`. Codex maps JSON-RPC `-32602` (`InvalidParams`) structured-schema rejections to `INVALID_INPUT`. Keep `outputSchema` values inside the portable strict-object JSON Schema subset: `type: "object"`, `additionalProperties: false`, every declared property listed in `required`, nullable fields as `["<type>", "null"]`, and no `oneOf` + `const` discriminator idioms. The eight-step prelude seal is unchanged.

## NSHM lifecycle and Tier-1 exact destination

- `AgentsHub.open({ cwd })` creates the boundary; `hub.close()` disposes it, and disposed hub or session calls fail with `HANDLE_CLOSED` (async methods reject; synchronous methods throw).
- `discover(options?)` returns `DiscoveryView` (`runtimes`, `notInstalled`, `probeFailed`, `untrusted`, `spellings`, `adaptations`). Each `AdaptationView` row carries `CatalogTier` (`"catalog" | "default_only" | "session_advertised" | "unavailable"`), `catalogReason`, `catalogAvailable`, `catalogSource`, `supportedProfiles`, and `profileBindings`; closed enums are typed as `PropEnum` string-literal unions.
- `inspectProfileBinding(runtime, binding, profile)` / `inspectProfile(runtime, profile)` return `ProfileBindingView`; `probeForBinding(runtime, binding, profile)` / `probeFor(runtime, profile)` return `ProbeView`. Use these to read `ProviderKind`, `CatalogTier`, `supportsModelSelection`, `supportsModelProvider`, `supportsReasoningEffort`, `supportsServiceTier`, and `hostAuth`.
- `listModels(runtime)` returns `ModelCatalogView`; `providers[].kind` is `ProviderKind` (`"real" | "host_managed"`), `defaultProvider` / `defaultModel` name the runtime default destination (never a `host_managed` provider for `defaultProvider`), and `advertisedModels()` / `currentModel()` / `setModel()` cover open-session model listing and in-place switching (`acp`, `pi-rpc` and `codex`; other drivers return `UNSUPPORTED`).
- `openSession(runtime, contract)` returns a `Session` with `id()`, `capabilities()`, `resumeToken()`, `steer(prompt)`, `turn(request, onFrame?, onApproval?)` (`FrameView` includes `"plan"` and structured `tool_call_update` fields), `cancel()`, `close()` (`ReclaimProofView.cleanup` can be `"not_needed"`), and refusal views carrying `promptDispatched`. `McpServerView` is a tagged union on `transport` (`stdio` / `http` / `sse`), with `headerEnvKeys` naming hub-process variables sent as HTTP headers on `http`/`sse`.

**Tier-1 exact-destination check.** For `pure_reasoning`, treat a destination as an exact Tier-1 destination only when `binding.pureReasoningSupport.destinationAttestation === "supported"`, the selected provider has `provider.kind === "real"`, and both `api` and `baseUrl` are non-empty (the complete `provider`/`modelId`/`api`/`baseUrl` quadruple). There is deliberately no duplicate `exactDestination` boolean: `pureReasoningSupport.destinationAttestation` plus the four-field `Destination` validation already express it. A `host_managed` provider or a blank field never qualifies.

## Permission modes

`permissionMode` in `ContractView` is `"denyAll"` (default when omitted), `"allowAll"`, `"default"`, or `"interactive"`:

- `"denyAll"` rejects every permission request the driver routes.
- `"allowAll"` on an `agentic` session requires the driver's `permissionPolicy` capability (`acp`, `claude`, or `codex`) and otherwise throws `UNSUPPORTED` before spawn.
- `"interactive"` routes every permission request to the `onApproval` callback passed to `session.turn`/`hub.runOnce` (`ApprovalRequestView` in, `ApprovalDecisionView` or Promise out). Fail-closed: a missing callback returns `CANCELLED` (`approval callback unavailable`), a timeout (session `timeoutMs` or a 300-second default) returns `TIMEOUT` (`approval callback timed out`), and a callback error or `cancel` denies or cancels the request.
- `"default"` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `AskForApproval::Never` under `"denyAll"` (pinning a read-only sandbox when no explicit `SandboxPolicy` is given) and `AskForApproval::OnRequest` under `"default"`, `"allowAll"`, and `"interactive"`, with `ApprovalsReviewer::User` on thread start, resume and structured-shot turns; only `"allowAll"` accepts Codex approval requests, `"interactive"` asks the approval handler, and `"default"` declines or denies them. Claude routes tool permission requests and denies them under `"denyAll"` and `"default"` with the session permission policy reason; only `"allowAll"` allows them, while `"interactive"` asks the approval handler. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `"allowAll"`, `"interactive"`, `resume`, `mcpServers`, `instructions`, and `maxTurns` throw `INVALID_INPUT`. Static modes use no JavaScript permission callbacks; `"interactive"` uses the per-turn `onApproval` callback. Read the [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes) for the full policy.

## Security and credentials

- The kernel never exposes credential values and never reads or logs provider API keys or credential files.
- Native driver children inherit the caller process environment unchanged. In Native Shell apps, this inheritance is not filtered by the `nsh.json` JavaScript `process.env` allowlist. You own environment hygiene before launch.
- Hosts own authentication. Recognized authentication failures reject with `HOST_AUTH_UNAVAILABLE` and a constant per-host message, with no child output copied into error messages.

Read [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment) for the authoritative security policy.

## Documentation

- [Native Shell quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-nshm.md)
- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Rust kernel crate](https://crates.io/crates/agents-hub)

## License

Apache-2.0. See the repository [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
