# Quickstart: Native Shell (`agents-hub-nshm`)

`agents-hub-nshm` is the opaque Native Shell 0.10 boundary over `agents-hub`. It
exposes only two classes to TypeScript (`AgentsHub` and `Session`) and never exposes
host details such as commands, paths, process ids, environment or credentials.

## Add the dependency

Declare `agents-hub-nshm` in the Native Shell app's `nsh.json`:

```json
{
  "dependencies": {
    "agents-hub-nshm": {
      "version": "0.1.0-alpha.0",
      "features": ["acp", "claude", "codex", "dsh", "omp-rpc", "pi-rpc"]
    }
  }
}
```

For an in-repo app, add `"path": "../../crates/agents-hub-nshm"` alongside `version`
(see `apps/workbench/nsh.json`).

- The `nsh.json` dependency key is `agents-hub-nshm` (the crate name), while the
  registered Native Shell module name is `agents-hub`
  (`#[native_module("agents-hub")]` in `crates/agents-hub-nshm/src/lib.rs`); TypeScript
  therefore imports from `"agents-hub"`.
- There is **no `all-drivers` feature** in `agents-hub-nshm`; list the driver features
  you need explicitly.
- `fixture` is a **test-only** feature that adds scripted fixture drivers for
  `nsh test`; it is not a production harness driver.
- Keep manifest grants minimal. The workbench grants only `${dataDir}` filesystem
  writes and the optional `AGENTS_HUB_LOOPBACK_BASE_URL` and
  `AGENTS_HUB_LOOPBACK_MODEL` environment variables.

## Discover, probe and run a session

This flow matches `crates/agents-hub-nshm/src/{lib.rs,views.rs}` and
`fixtures/agents-hub-consumer/agents-hub.test.tsx`:

```ts
import { AgentsHub } from "agents-hub";
import type { CapabilitySupportView, FrameView, RuntimeView } from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/working-dir" });
try {
  const discovery = await hub.discover();
  // discovery.runtimes: RuntimeView[]  ({ handle, entry })
  // discovery.notInstalled: string[]
  // discovery.untrusted: string[]
  // discovery.probeFailed: string[]
  // discovery.spellings: { spelling, entry }[]  (command/alias -> manifest entry)
  // discovery.adaptations: { entry, status, reason, support }[]
  //   status: "ready" | "unadapted" | "probe_failed"
  //   support: CapabilitySupportView (all "unobserved" when no driver is registered)

  const runtime: RuntimeView | undefined = discovery.runtimes[0];
  if (runtime) {
    const capabilities = hub.capabilities(runtime);
    // capabilities: streaming, cancel, zeroToolSeal, destinationAttestation,
    //   permissionPolicy, mcpInjection, resume (booleans)
    const support: CapabilitySupportView = hub.capabilitySupport(runtime);
    // support: same seven fields, each
    //   "supported" | "not_implemented" | "protocol_unsupported" | "unobserved"

    try {
      const probe = await hub.probe(runtime);
      console.log(runtime.entry, probe.driver, probe.handshakeMs, probe.negotiated, probe.support);
    } catch (error) {
      const refusal = AgentsHub.parseRefusal(error);
      if (refusal) console.error(refusal.code, refusal.message);
    }

    // Optional model catalog where the driver supports it:
    // const catalog = await hub.listModels(runtime);

    const session = await hub.openSession(runtime, {
      profile: "agentic",
      permissionMode: "allowAll", // requires capabilities.permissionPolicy; default is "denyAll"
      cwd: "/path/to/working-dir",
      timeoutMs: 30_000,
      // model: { provider: "openai", modelId: "..." }, // agentic + model-selection drivers only
    });

    const frames: FrameView[] = [];
    try {
      const outcome = await session.turn(
        { profile: "agentic", prompt: "Summarize the repository" },
        (frame) => {
          frames.push(frame);
          hub.ack(frame.seq);
        },
      );
      console.log(outcome.stop.reason, outcome.stop.code);
    } catch (error) {
      const refusal = AgentsHub.parseRefusal(error);
      if (refusal) console.error(refusal.code, refusal.message);
    } finally {
      // During an active turn: await session.cancel();
      const proof = await session.close();
      // proof: ReclaimProofView with reason, leaderExit, treeExit, survivors,
      //   abort, cleanup, escalatedToKill, class
      console.log(proof.class, proof.survivors);
    }
  }
} finally {
  await hub.close();
}
```

Call shapes:

- `AgentsHub.open({ cwd })` opens the hub boundary; `cwd` defaults to the temp
  directory and supplies the default session working directory (a session contract
  may override `cwd`).
- `hub.discover()` returns opaque runtime handles plus `notInstalled`, `untrusted`,
  `probeFailed`, `spellings` and `adaptations`; it never returns executables or paths.
- `hub.capabilities(runtime)` is synchronous and returns the driver's declared
  capability booleans, the conservative projection of the support levels (a bool
  is `true` only when its level is `"supported"`).
- `hub.capabilitySupport(runtime)` is synchronous and returns the driver's
  `CapabilitySupportView` levels (`"supported"`, `"not_implemented"`,
  `"protocol_unsupported"` or `"unobserved"` per capability). `unobserved` means
  declared by the driver but not confirmed on this host; it is not a failure,
  and hard probe failures or untrusted files remain `probe_failed` adaptations
  or probe refusals. A `ready` adaptation means a trusted installed runtime plus
  a registered driver for its transport, not that every capability is supported.
- `hub.probe(runtime)` runs a handshake without a model prompt and may reject with a
  structured refusal. Its `ProbeView` returns `support` after narrowing with
  handshake evidence (`unobserved` where a `supported` level was not confirmed)
  and `negotiated` equal to the supported projection.
- `discovery.adaptations` rows carry `support` from the registered driver, or
  all `unobserved` when no driver is registered for the transport.
- `hub.openSession(runtime, contract)` accepts `{ profile, permissionMode, cwd,
  timeoutMs, model }`. `permissionMode` (`"denyAll"` or `"allowAll"`) and `model`
  (`{ provider?, modelId }`) are agentic-only overrides: on non-agentic profiles
  (`pure_reasoning`, `one_shot`) an omitted or explicit `denyAll` is accepted, while
  `allowAll` and `model` return `INVALID_INPUT`. `timeoutMs` is `1` to `3_600_000`
  milliseconds.
- `session.turn(request, onFrame)` streams sanitized `FrameView` events
  (`text`, `thought`, `tool_call`, `tool_call_update`, `status`) with a per-turn `seq`.
  Call `hub.ack(frame.seq)` for each frame. `TurnRequestView` accepts `{ profile,
  prompt, consent?, outputSchema?, deadlineMs? }`; `pure_reasoning` requires `consent`
  (`{ provider, modelId, api, baseUrl }`), and `one_shot` requires `outputSchema` and
  `deadlineMs`.
- `session.cancel()` requests cancellation during an active turn; `session.close()`
  returns a `ReclaimProofView` with `reason`, `leaderExit`, `treeExit`, `survivors`,
  `abort`, `cleanup`, `escalatedToKill` and `class`.
- `AgentsHub.parseRefusal(error)` extracts `{ code, message }` from a thrown refusal,
  or `null` for non-refusal errors.

## Custom ACP agent

```ts
const custom = await hub.registerAcpAgent({
  id: "my-agent",
  program: "my-agent",
  argv: ["acp"],
  clientInfo: { name: "my-app", version: "0.1.0" }, // optional
  envKeys: [], // validated host environment names; base allowlist and FIXTURE_/LD_/DYLD_ rejected
});
```

`registerAcpAgent` resolves the bare `program` on the login PATH, verifies executable
trust in the kernel, and returns an opaque `RuntimeView`. The id must not collide with
a built-in manifest entry or spelling.

## Local verification

From an app or fixture directory:

```sh
nsh check
nsh test --release
```

`nsh test --release` installs fixture script plans with
`await app.fake("agents-hub", "script", ["permission"])` (and similar plans) for the
`fixture-scripted` runtime. `nsh dev` launches the native macOS host with hot reload and
does not install headless fakes; use the loopback helper for interactive zero-cost
turns. See [hosts and platforms](hosts-and-platforms.md) and
[concepts and security](concepts-and-security.md).
