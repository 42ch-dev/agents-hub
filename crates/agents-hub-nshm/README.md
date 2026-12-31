# agents-hub-nshm

<p>
  <a href="https://crates.io/crates/agents-hub-nshm"><img alt="crates.io" src="https://img.shields.io/crates/v/agents-hub-nshm?label=crates.io&amp;color=2563eb"></a>
  <a href="https://docs.rs/agents-hub-nshm"><img alt="docs.rs" src="https://img.shields.io/docsrs/agents-hub-nshm?label=docs.rs"></a>
  <a href="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md#version-and-feature-facts"><img alt="MSRV" src="https://img.shields.io/crates/msrv/agents-hub-nshm?label=MSRV&amp;color=475569"></a>
  <a href="https://github.com/42ch-dev/agents-hub/blob/main/LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-047857"></a>
</p>

`agents-hub-nshm` is the opaque Native Shell 0.12 boundary over the `agents-hub` kernel. It exposes only `AgentsHub` and `Session` to TypeScript so host commands, executable paths, process IDs, and environment values stay inside the kernel. Static `AgentsHub.harnessCatalog()`, `harnessMeta()`, `harnessIcon()`, and `harnessIconOrFallback()` methods read the bundled harness presentation catalog without opening a hub or running discovery.

Requires `nsh-core` `0.12.0`, Rust edition 2024, and MSRV `1.97`. Its default feature set is `[]`, so enable `all-drivers` or specific driver features in `nsh.json`. The dependency key in `nsh.json` is `"agents-hub-nshm"`, while TypeScript imports the registered module `"agents-hub"`. Replace `"<version>"` with the published version on crates.io.

## Minimal example

Declare the dependency in `nsh.json`:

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

Discover runtimes, open an `agentic` session, run one turn, and close both handles:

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

Harness presentation metadata and icons are always bundled through `agents-hub`'s `brand-assets` feature; there is no separate `agents-hub-nshm` feature for them.

## Contract highlights

- **Discovery & queries:** `hub.discover(options?)` returns `DiscoveryView` (`runtimes`, failure buckets with `DiscoveryFailureView` reason categories and `trustReason`, `adaptations`, `spellings`); `hub.findRuntime(entry, options?)` resolves an id or alias to `RuntimeView | null`; `AdaptationView` carries catalog tier/reason/availability/source, `supportedProfiles`, and `profileBindings`. `inspectProfile*` returns `ProfileBindingView`; `probeFor*` returns `ProbeView`; `runOnce` returns `RunOnceResultView`; `listModels` returns `ModelCatalogView`; `registerAcpAgent` returns an opaque `RuntimeView`. Closed enums are `PropEnum` unions, `McpServerView` is a tagged union on `transport`, `hostAuth` is separate from capability support levels, and `AgentsHub.parseRefusal` decodes rejections without throwing; `AgentsHub.refusalRetryable`, `AgentsHub.refusalRecoveryClass`, and `AgentsHub.refusalTrustReason` classify them. See the [Native Shell quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-nshm.md).
- **Session surface:** `session` exposes `id()`, `capabilities()`, `resumeToken()`, `steer(prompt)`, `advertisedModels()`, `currentModel()`, `setModel()` (`acp`, `pi-rpc`, `codex`), `turn(request, onFrame?, onApproval?)`, `cancel()`, and `close()`. `FrameView` includes `kind: "plan"` and structured `tool_call_update` fields; `RefusalView` carries `promptDispatched`; `ReclaimProofView.cleanup` includes `"not_needed"`; a 64 MiB per-turn frame guard returns `PROTOCOL_ERROR`. `ContractView.model`, `reasoningEffort` (model-free effort override, mutually exclusive with `model.reasoningEffort`), `env` (redacted overlay; `omp-structured-shot` supports it per fresh process), `instructions` (task-scoped on `pure_reasoning` / `structured_shot`; rejected on `agentic`), and `attachments` (`agentic`-only) follow [session profiles and support levels](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#session-profiles-and-support-levels).
- **Lifecycle & Tier-1 exact destination:** `AgentsHub.open({ cwd })` creates the boundary and `hub.close()` disposes it; disposed calls fail with `HANDLE_CLOSED`. For `pure_reasoning`, an exact Tier-1 destination requires `destinationAttestation === "supported"`, a `provider.kind === "real"` row, and non-empty `api` and `baseUrl` (no `exactDestination` boolean; `host_managed` or a blank field never qualifies).
- **Static harness presentation:** `AgentsHub.harnessCatalog()`, `AgentsHub.harnessMeta(idOrAlias)`, `AgentsHub.harnessIcon(idOrAlias)`, and `AgentsHub.harnessIconOrFallback(idOrAlias, displayName?)` are static and callable before `AgentsHub.open()` or discovery. They return `HarnessCatalogEntryView` (26 manifest-order rows with `id`, `displayName`, `shortName`, `vendor`, `aliases`, `homepage`, `loginHint`, `installHint`, `transports`, `profiles`, `accentColor { light, dark }`, `iconKind`, `hasOfficialIcon`), `HarnessIconView` (`kind`, `viewBox`, `paths[{ d, fillRule, stroke, strokeWidth }]`, `svg`, `initials`), and the `HarnessIconKind` (`official`/`fallback`) and `IconFillRule` (`nonzero`/`evenodd`) unions. Lookups match canonical ids, aliases, and command names case-insensitively; `harnessMeta` and `harnessIcon` return `null` for unknown keys, and `harnessIconOrFallback` derives a deterministic monogram (`initials`, e.g. `PA` for `prime-agent`). `svg` is the exact bundled asset text for official icons and empty for fallbacks.
- **Permission modes:** `permissionMode` is `"denyAll"` (default), `"allowAll"`, `"default"`, or `"interactive"`. `"allowAll"` and `"interactive"` require `permissionPolicy` on an `agentic` session (`acp`, `claude`, `codex`); `"interactive"` routes to per-turn `onApproval` and fails closed (`CANCELLED` on missing callback, `TIMEOUT` on `approvalTimeoutMs` / default 300 s, denial/cancel on error or `cancel`). Non-agentic profiles throw `INVALID_INPUT` for `"allowAll"`, `"interactive"`, `resume`, `mcpServers`, `instructions`, and `maxTurns`. See [permission mode rules](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#permission-modes).
- **Security:** Zero kernel credential handling. Native children inherit the caller environment unchanged, unfiltered by the `nsh.json` JavaScript `process.env` allowlist. Recognized auth failures reject with sanitized `HOST_AUTH_UNAVAILABLE` and a constant per-host message. See [credentials and process environment](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md#credentials-and-process-environment).

## Documentation

- [Native Shell quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-nshm.md)
- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Rust kernel crate](https://crates.io/crates/agents-hub)

## License

Apache-2.0 — see [LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and [NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
