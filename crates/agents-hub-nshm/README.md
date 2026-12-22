# agents-hub-nshm

`agents-hub-nshm` is the opaque Native Shell 0.10 module boundary over `agents-hub`
(`nsh-core` 0.10). It exposes only two classes to TypeScript, `AgentsHub` and
`Session`, for discovery, unified profile inspection, probes, model catalogs,
session streaming without acknowledgements, cancel, refusal parsing and reclaim
proofs. Host details such as commands, paths, environment values, process ids and
credentials stay in the kernel; driver children inherit the caller process
environment unchanged and the kernel never reads, maps or logs provider secrets.

Version `0.1.0-alpha.0` · Rust edition 2024 · MSRV 1.97 (`nsh-core` floor, independent of the kernel's measured MSRV) · Apache-2.0.

## Features

| Feature | Description |
|---|---|
| `default = []` | No built-in drivers; slim build. |
| `acp`, `claude`, `codex`, `dsh`, `omp-rpc`, `omp-structured-shot`, `pi-rpc` | Forward the matching driver feature to `agents-hub`; `omp-structured-shot` is Experimental. |
| `all-drivers` | Enable every driver feature above. |

Feature names match `agents-hub` (`all-drivers` and each driver), but the defaults
intentionally differ: `agents-hub` defaults to `all-drivers` while this crate keeps
`default = []` for the slim build. Enable `all-drivers` or explicit driver features
in `nsh.json`. There is no `fixture` feature, latency binary, `ScriptedDriver` or
magic `"latency"` profile in this published crate; development Mock and latency
behavior lives in the non-published `crates/agents-hub-dev` crate.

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
    const inspection = hub.inspectProfile(runtime, "agentic");
    console.log(runtime.entry, inspection.capabilities.streaming, inspection.hostAuth);
  }
} finally {
  await hub.close();
}
```

Runtime handles are opaque; `DiscoveryView` exposes only `runtimes`, `notInstalled`,
`untrusted`, `probeFailed`, `spellings` and `adaptations`. Each adaptation row
carries `supportedProfiles`, `profileBindings` (per-binding, per-profile `binding`,
`profile`, `status`, `reason`, `driver`, `capabilities`, `supportsModelSelection`,
`support`, `pureReasoningSupport`, `structuredShotSupport` and `hostAuth`) and host
`catalogAvailable`/`catalogSource`. `hub.inspectProfile(runtime, profile)` returns
one unified binding row; `probeFor` remains the handshake operation and `listModels`
is the host read-only catalog query. `hostAuth` is `HostAuthStatus`: `"unobserved"`,
`"ready"` or `"unavailable"`. `AgentsHub.parseRefusal` returns `null` for anything
that is not a refusal-shaped object and never throws on a plain `Error`, `TypeError`
or `null`. `AgentsHub.ack` and the write-only `acked` map do not exist.

Sessions stream sanitized `FrameView` events through an optional
`session.turn(request, onFrame?)`; frames remain FIFO, payload content (model text,
thoughts, structured shots, tool names and tool input) passes through faithfully,
and only opaque metadata is validated at the boundary. An omitted `request.profile`
means the session's bound profile. Sessions support `session.cancel()`, return
`TurnOutcomeView` with optional `usage`, reject a failed turn instead of projecting
`stop: "refused"`, and return a `ReclaimProofView` from `session.close()`.
Permission policy is the closed `PermissionMode` (`denyAll`, `allowAll`, `default`).
For `default`, ACP fails closed by selecting a reject option, or cancelling when no
reject option is offered; native drivers preserve host/SDK default behavior. Every
driver accepts the mode. There are no JavaScript permission callbacks.

The `structured_shot` profile uses `StructuredShotSupportView { outputSchema }` and
`hub.inspectProfile(runtime, profile).structuredShotSupport`. A turn supplies
`outputSchema` only; there is no request-level deadline field. Opening the session
with `ContractView.timeoutMs` sets the sole overall turn bound. `ContractView.model`
is admitted on both `agentic` and `structured_shot` sessions (rejected with
`INVALID_INPUT` on `pure_reasoning`) and requires the binding's
`supportsModelSelection` (`codex`, `omp-structured-shot`, `dsh` and `claude` report
true; `acp`, `omp-rpc` and `pi-rpc` report false). `ModelSelectionView.provider` is
an optional exact catalog provider id and is refused when the driver cannot carry a
provider override. Codex catalogs discover real host provider IDs through
`modelProvider/list` plus paginated `model/list`, with a `-32601` fallback to
`config/read`; they never expose a synthetic `codex` provider. The `omp`
`structured_shot` binding selects the **Experimental**
`omp-structured-shot` driver over `Transport::Headless`; its `outputSchema` level is
`supported` and the label adds no support level. Only outer
`result.details.status: "success"` with terminal `data` completes a turn, and that
data crosses the boundary verbatim. The yield contract is fixture-proven until the
separately authorized live run.

## Credentials, host authentication and process-environment disclosure

`agents-hub-nshm` exposes no credential values and no environment values. Driver
children inherit the caller process environment unchanged, so unrelated secrets are
not isolated from spawned harnesses; in Native Shell apps this native child
inheritance is not filtered by the `nsh.json` JavaScript `process.env` allowlist.
Callers own process-environment hygiene. Authentication is proven by the host
through its own stored configuration or the inherited caller environment: the
kernel reports `HostAuthStatus::{Unobserved, Ready, Unavailable}` per runtime binding,
and Rust exposes `AgentsHub::host_auth_status_for`. Authentication unavailability is
never `CapabilitySupport::ProtocolUnsupported`. Recognized authentication failures
reject with `HOST_AUTH_UNAVAILABLE` and a constant sanitized per-host message; no child
output is copied into `Refused.message`. `acp` and `codex` classify only structured
codes (`-32000 AuthRequired` and `codexErrorInfo: unauthorized`, respectively).
`pi-rpc`, `dsh` and `omp-rpc` classify explicit auth-rejection RPC error frames, and
`dsh`, `omp-rpc` and `omp-structured-shot` also classify bounded drained-stderr
auth-failure diagnostics. `claude` has no auth-specific classifier yet. Installed
`omp` ACP can remain `PROTOCOL_ERROR` and installed `codex` can remain `TIMEOUT`; these
are host limitations, not passes. No driver inspects credential or host config files
to guess auth, reclassifies `TIMEOUT`, or echoes child stderr, peer text, argv,
environment values or host paths into `Refused.message`. Custom ACP registration
(`registerAcpAgent`) takes `id`,
`program`, `argv` and optional `clientInfo` without an `env_keys` field; a custom
agent child inherits the caller environment like every other driver child.

## Development-only Mock

Workbench development and test builds use the non-published `crates/agents-hub-dev`
crate, which supplies `DevAgentsHub`/`DevSession` and development drivers through
the Rust-only extra-driver constructor and public kernel extension points. No
published crate depends on it, and this crate's published package contains no
fixture, latency or mock artifact.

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
