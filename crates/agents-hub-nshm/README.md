# agents-hub-nshm

`agents-hub-nshm` is the opaque Native Shell 0.10 boundary over the `agents-hub` harness kernel. It exposes two classes to TypeScript, `AgentsHub` and `Session`, so host commands, executable paths, process IDs, and environment values stay inside the kernel.

The crate uses `nsh-core` 0.10.1 and MSRV `1.97`. It defaults to no built-in drivers (`default = []`), so enable `all-drivers` or specific driver features in `nsh.json`. The dependency key in `nsh.json` is `"agents-hub-nshm"`, and the registered Native Shell module you import in TypeScript is `"agents-hub"`. Use `"<version>"` from the published crate version.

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

- `await hub.discover()` returns `DiscoveryView` with opaque `runtimes` plus `notInstalled`, `untrusted`, `probeFailed`, `adaptations`, and `spellings`. Each `AdaptationView` row carries `catalogAvailable`, `catalogSource`, `catalogTier` (`"catalog"`, `"default_only"`, `"session_advertised"`, or `"unavailable"`), and `catalogReason` (`null` or `"no_recipe"`, `"driver_not_registered"`, `"source_unsupported"`, `"runtime_unverified"`, `"protocol_has_no_listing"`).
- `hub.inspectProfile(runtime, profile)` is synchronous and returns one `ProfileBindingView` with capability booleans, support levels, `supportsModelSelection`, `supportsModelProvider`, and `hostAuth`.
- `await hub.probeFor(runtime, profile)` runs a driver handshake for that profile without sending a model prompt.
- `await hub.runOnce(runtime, contract, request, onFrame?)` opens a session, runs one turn streaming sanitized frames, and always closes it, returning `RunOnceResultView` (`{ outcome, proof }`).
- `await hub.listModels(runtime)` returns the host's `ModelCatalogView` independently of the active profile, with `providers` (`ProviderView` carrying `id`, `models`, `kind` (`"real"` or `"host_managed"`), `displayName`, `providerType`, `baseUrl`, `isDefault`, `canEdit`), `source`, `customizable`, `readonlyReason`, `harnessId`, `defaultProvider`, `defaultModel`, and `droppedCount` (the sanitized count of removed providers and models only). `catalogAvailable` is `true` iff discovery is verified and `catalogTier` is `"catalog"`; hub-executed CLI sources (`kimi_provider_list`, `opencode_models`, and `cli_recipe`) are driver-independent, while `dsh_dump_config` maps to `default_only` with `catalogAvailable: false`. Despite `catalogAvailable: false`, `default_only` bindings with a serving driver still resolve through `hub.listModels` (`dsh` returns its customizable default-destination catalog with `defaultProvider`/`defaultModel`), so consumers should prefer `catalogTier === "catalog" || catalogTier === "default_only"` or `catalogSource != null` over `catalogAvailable` alone (loading `listModels` for those tiers and skipping `session_advertised`/`unavailable`). Manifest `recipes` are only for `cli_recipe` (which requires non-empty `recipes` at `Manifest::validate`) or permitted driver-source fallbacks such as `pi`; `Manifest::validate` rejects `recipes` on `kimi_provider_list` and `opencode_models`. When no readable catalog is available, `hub.listModels` rejects with `UNSUPPORTED` and message `model catalog is <tier> (<reason>)`. `pi` binds `pi_rpc_available_models` on `agentic` (`pi-rpc` accepts it and returns a customizable catalog, with `recipes` fallback), and `dsh` binds `dsh_dump_config` on `agentic` (`dsh` accepts it and returns a customizable default-destination catalog).
- `await session.advertisedModels()` returns `Promise<ModelView[]>` and `await session.currentModel()` returns `Promise<ModelView | null>` for an open session. Both reject on a session read refusal or after the session is disposed. Use them for `session_advertised` tiers (where headless `listModels` reports `UNSUPPORTED` with `model catalog is session_advertised (no_recipe)`), not as a headless catalog substitute. `ModelView` exposes `modelId`, `api`, `baseUrl`, `displayName`, `description`, `isDefault`, `contextWindow`, `maxOutputTokens`, `capabilities`, `inputModalities`, `reasoningEfforts`, `defaultReasoningEffort`, `serviceTiers`, and `upgrade`.
- `await hub.registerAcpAgent(spec)` registers a custom ACP executable without editing `harnesses.json` and returns an opaque `RuntimeView`.

`hostAuth` is one of `"unobserved"`, `"ready"`, or `"unavailable"`. Capability support levels (`"supported"`, `"not_implemented"`, `"protocol_unsupported"`, and `"unobserved"`) are separate from `hostAuth`. Use `AgentsHub.parseRefusal(error)` to decode a rejected Promise into `{ code, message }` or `null` without throwing on non-refusal values.

`model` in `ContractView` is admitted on `agentic` and `structured_shot` sessions when `supportsModelSelection` is true. A supplied `provider` requires `supportsModelProvider` on the binding row (`codex`, `dsh`, `omp-structured-shot`, and `pi-rpc`), and must pass kernel `safe_catalog_name` validation (`INVALID_INPUT` when unsafe or malformed). The kernel does not require that provider ID to appear in the host catalog: callers should pass a real provider ID (`ProviderView.kind === "real"`) when they have one — independent of `customizable` and `catalogAvailable`, so a read-only catalog (`customizable: false`) such as `codex` or a `default_only` catalog such as `dsh` supplies `provider` when a real provider is selected. Never pass `"host_managed"` as `provider`: `host_managed` (`ProviderView.kind === "host_managed"`, fixed `id: "host_managed"`, `canEdit: false`) is the host account's managed destination, and `defaultProvider` never points to it. Omit `provider` when the catalog is `host_managed`-only or marks that provider `host_managed`, or to use the runtime default provider. With no catalog (including a `session_advertised`/`unavailable` tier or a catalog refusal), callers may still pass a known typed provider ID — the reference Workbench forwards typed provider IDs, including unknown IDs — for the kernel and driver to adjudicate, or pass `{ modelId }` alone when `supportsModelSelection` is true because model selection does not depend on `customizable`. `model` is rejected with `INVALID_INPUT` on `pure_reasoning`. `timeoutMs` sets the only overall turn deadline and must be positive. A `structured_shot` turn requires `outputSchema` in `session.turn`.

Optional `ContractView.binding` selects a named binding when more than one binding owns `profile`; a blank, unknown, or wrong-profile id throws `INVALID_INPUT`, and omitting it uses the first runnable binding in manifest order. `session.turn` resolves with `TurnOutcomeView` (`{ stop: { reason }, usage? }`), where the optional `UsageView` reports `inputTokens` and `outputTokens`.

Optional `instructions` on a `pure_reasoning` turn request (Rust `PureReasoning::with_instructions(Option<String>)`, Native Shell `TurnRequestView.instructions`) sends an empty wire string when omitted or `null`. Supplying it on `agentic` or `structured_shot` throws `INVALID_INPUT`. The eight-step prelude seal is unchanged.

## Permission modes

`permissionMode` in `ContractView` is `"denyAll"` (default when omitted), `"allowAll"`, or `"default"`:

- `"denyAll"` rejects every permission request the driver routes.
- `"allowAll"` on an `agentic` session requires the driver's `permissionPolicy` capability (`acp`, `claude`, or `codex`) and otherwise throws `UNSUPPORTED` before spawn.
- `"default"` fails closed on ACP by selecting a reject option, or cancelling when no reject option is offered. Codex sets `approval_policy: OnRequest` and declines or denies requests under both `"denyAll"` and `"default"`. Claude declines permission requests under both `"denyAll"` and `"default"`. Only `"allowAll"` accepts Codex or Claude permission requests. Drivers without permission routing (`dsh`, `omp-rpc`, `omp-structured-shot`, and `pi-rpc`) preserve host or SDK defaults.

On non-agentic profiles, `"allowAll"`, `resume`, and `mcpServers` throw `INVALID_INPUT`. There are no JavaScript permission callbacks. Read the [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes) for the full policy.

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
