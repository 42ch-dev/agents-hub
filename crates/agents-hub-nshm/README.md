# agents-hub-nshm

`agents-hub-nshm` is the opaque Native Shell 0.10 module boundary over `agents-hub`
(`nsh-core` 0.10). It exposes only two classes to TypeScript, `AgentsHub` and
`Session`, for discovery, capabilities, probe, model catalogs, session streaming,
cancel, refusal parsing and reclaim proofs. Host details such as commands, paths,
environment, process ids and credentials stay in the kernel.

Version `0.1.0-alpha.0` · Rust edition 2024 · MSRV 1.97 · Apache-2.0.

## Features

| Feature | Description |
|---|---|
| `default = []` | No built-in drivers. |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `pi-rpc` | Forward the matching driver feature to `agents-hub`. |
| `fixture` | Test-only scripted fixture drivers for `nsh test`; not a production harness driver. |

There is **no `all-drivers` feature** in this crate; enable driver features explicitly.
`agents-hub` is the only crate with `all-drivers`.

## Minimal usage

Declare the module in `nsh.json`:

```json
{
  "dependencies": {
    "agents-hub-nshm": {
      "version": "0.1.0-alpha.0",
      "features": ["acp", "codex"]
    }
  }
}
```

Then use the opaque boundary from TypeScript:

```ts
import { AgentsHub } from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/working-dir" });
try {
  const discovery = await hub.discover();
  for (const runtime of discovery.runtimes) {
    const capabilities = hub.capabilitiesFor(runtime, "agentic");
    console.log(runtime.entry, capabilities.streaming);
  }
} finally {
  await hub.close();
}
```

Runtime handles are opaque; `DiscoveryView` exposes only `runtimes`, `notInstalled`,
`untrusted`, `probeFailed`, `spellings` and `adaptations`. Each adaptation row
carries `supportedProfiles`, `profileBindings` (per-binding, per-profile `binding`,
`profile`, `status`, `reason`, `driver`, `support`, `pureReasoningSupport`,
`structuredShotSupport`) and host `catalogAvailable`/`catalogSource`. Profile-routed
methods are `capabilitiesFor`, `capabilitySupportFor`, `pureReasoningSupportFor`,
`structuredShotSupportFor` and `probeFor`; host `supportedProfiles` and the host read-only
`listModels` are separate from the active execution profile. Sessions stream
sanitized `FrameView` events through `session.turn(request, onFrame)` with
`hub.ack(frame.seq)`, support `session.cancel()`, and return a `ReclaimProofView`
from `session.close()`. Permission policy is a closed static field (`denyAll` or
`allowAll`); there are no JavaScript permission callbacks.

See the Native Shell quickstart for the complete flow, custom ACP registration and
local `nsh check` / `nsh test --release` hints.

## Documentation

- [Repository README](https://github.com/42ch-dev/agents-hub/blob/main/README.md)
- [Native Shell quickstart](https://github.com/42ch-dev/agents-hub/blob/main/docs/quickstart-nshm.md)
- [Concepts and security](https://github.com/42ch-dev/agents-hub/blob/main/docs/concepts-and-security.md)
- [Supported harnesses and capability matrix](https://github.com/42ch-dev/agents-hub/blob/main/docs/supported-harnesses.md)
- [Hosts and platforms](https://github.com/42ch-dev/agents-hub/blob/main/docs/hosts-and-platforms.md)
- [Rust kernel crate](https://github.com/42ch-dev/agents-hub/tree/main/crates/agents-hub)

## License

Apache-2.0. See the repository
[LICENSE](https://github.com/42ch-dev/agents-hub/blob/main/LICENSE) and
[NOTICE](https://github.com/42ch-dev/agents-hub/blob/main/NOTICE).
