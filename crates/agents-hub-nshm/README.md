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
| `omp-structured-shot` | Forwards the StructuredShot driver feature to `agents-hub`. |
| `all-drivers` | Enables all seven built-in drivers. |

## Capabilities and views

`hub.discover(options?)` returns `DiscoveryView` (`runtimes`, failure buckets with `DiscoveryFailureView` reason categories, `adaptations`, `spellings`); `AdaptationView` rows carry catalog tier/reason/availability/source, `supportedProfiles`, and `profileBindings`. `inspectProfile*` return `ProfileBindingView`; `probeFor*` return `ProbeView`; `runOnce` returns `RunOnceResultView`; `listModels` returns `ModelCatalogView`; `registerAcpAgent` returns an opaque `RuntimeView`. Closed enums are `PropEnum` unions; `McpServerView` is a tagged union on `transport`; `hostAuth` is separate from capability support levels; `AgentsHub.parseRefusal` decodes rejections without throwing. See the [Native Shell quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-nshm.md) for field-level reference.

`session` exposes `id()`, `capabilities()`, `resumeToken()`, `steer(prompt)`, `advertisedModels()`, `currentModel()`, `setModel()` (`acp`, `pi-rpc`, `codex`), `turn(request, onFrame?, onApproval?)`, `cancel()`, and `close()`. `FrameView` includes `kind: "plan"` and structured `tool_call_update` fields; `RefusalView` carries `promptDispatched`; `ReclaimProofView.cleanup` includes `"not_needed"`; one explicit 64 MiB per-turn frame guard returns `PROTOCOL_ERROR`. `ContractView.model`, `instructions` (task-scoped on `pure_reasoning`/`structured_shot`; rejected on `agentic`), and `attachments` (`agentic`-only) follow [session profiles and support levels](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#session-profiles-and-support-levels).

## NSHM lifecycle and Tier-1 exact destination

`AgentsHub.open({ cwd })` creates the boundary and `hub.close()` disposes it; disposed calls fail with `HANDLE_CLOSED`. For `pure_reasoning`, an exact Tier-1 destination requires `destinationAttestation === "supported"`, a `provider.kind === "real"` row, and non-empty `api` and `baseUrl` (no `exactDestination` boolean; `host_managed` or a blank field never qualifies).

## Permission modes

`permissionMode` in `ContractView` is `"denyAll"` (default), `"allowAll"`, `"default"`, or `"interactive"`. `"allowAll"` and `"interactive"` require `permissionPolicy` on an `agentic` session (`acp`, `claude`, `codex`); `"interactive"` routes to the per-turn `onApproval` callback and fails closed (`CANCELLED` on missing callback, `TIMEOUT` on `approvalTimeoutMs`/default 300 seconds, denial/cancel on error or `cancel`). Non-agentic profiles throw `INVALID_INPUT` for `"allowAll"`, `"interactive"`, `resume`, `mcpServers`, `instructions`, and `maxTurns`. Per-driver mapping is in the [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes).

## Security and credentials

The kernel handles no credential values or credential files. Native children inherit the caller environment unchanged, unfiltered by the `nsh.json` JavaScript `process.env` allowlist (you own launch-environment hygiene); hosts authenticate themselves, and recognized failures reject with sanitized `HOST_AUTH_UNAVAILABLE` and a constant per-host message. See [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment).

## Documentation

- [Native Shell quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-nshm.md)
- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Rust kernel crate](https://crates.io/crates/agents-hub)

## License

Apache-2.0. See the repository [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
