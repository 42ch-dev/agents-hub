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
| `default = []` | No built-in drivers; slim build. |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | Forward the matching driver feature to `agents-hub`; `omp-structured-shot` is Experimental. |
| `all-drivers` | Enable every driver feature above. |
| `fixture` | Test-only scripted fixture drivers for `nsh test`; not a production harness driver. |

Feature names match `agents-hub` (`all-drivers` and each driver), but the defaults
intentionally differ: `agents-hub` defaults to `all-drivers` while this crate keeps
`default = []` for the slim build. Enable `all-drivers` or explicit driver features
in `nsh.json`.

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

The `structured_shot` profile uses `StructuredShotSupportView { outputSchema }` and
`hub.structuredShotSupportFor(runtime, profile)`. A turn supplies `outputSchema` and an
optional `deadlineMs`; an omitted deadline uses the session timeout when present and
otherwise runs without a deadline. `ContractView.model` is admitted on both `agentic`
and `structured_shot` sessions (rejected with `INVALID_INPUT` on `pure_reasoning` and
on fixture `latency` sessions) and requires `supports_model_selection()` (`codex`,
`omp-structured-shot`, `dsh`, and `claude`; `acp`, `omp-rpc`, and `pi-rpc` report
`false` for `0.1.0`). Provider-scoped `<PROVIDER>_API_KEY` forwarding happens solely
inside the kernel for real host-authenticated child processes (`dsh` `Official`,
`omp-rpc` host-auth, and `omp-structured-shot`) when the provider is known — never in
loopback or isolated tests, and never exposed across the NSHM boundary, logs, argv,
or refusals. The `omp` `structured_shot` binding selects the **Experimental**
`omp-structured-shot` driver over `Transport::Headless`. Its `outputSchema` level
is `supported`; the label does not add a support level. Only outer
`result.details.status: "success"` with terminal `data` completes a turn, and
that data crosses the boundary verbatim. The yield contract is fixture-proven;
earlier live evidence predates this explicit contract and does not verify it.
Real-machine live verification passed for `omp` (`list_models`, host-auth
`pure_reasoning`, and `agentic` ACP within the `30s` session budget) and `dsh`
(`agentic` `Official` via `--dump-config`).
`codex` `list_models` passed (`CodexDriver` treats the synthetic `"codex"`
catalog bucket as the runtime's default `model_provider`, omitting
`model_provider` on `thread/start` and `thread/resume` so
`list_models` → `open_session` round-trips cleanly while explicit non-`"codex"`
providers remain strictly forwarded and attested; turns stalled past `60s` on
this host), `opencode`
and `kimi` `list_models` passed (see `docs/supported-harnesses.md` for ACP auth
and upstream peer limits), and `claude`/`pi` are absent on this host
(fixture-verified only).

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
