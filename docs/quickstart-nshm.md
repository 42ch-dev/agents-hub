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
      "features": ["acp", "claude", "codex", "dsh", "omp-rpc", "omp-structured-shot", "pi-rpc"]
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
  writes and the optional `AGENTS_HUB_LOOPBACK_BASE_URL`,
  `AGENTS_HUB_LOOPBACK_MODEL`, and dev-only `AGENTS_HUB_LOOPBACK_PROGRAM`
  environment variables.

## Discover, probe and run a session

This flow matches `crates/agents-hub-nshm/src/{lib.rs,views.rs}` and
`fixtures/agents-hub-consumer/agents-hub.test.tsx`:

```ts
import { AgentsHub } from "agents-hub";
import type {
  CapabilitySupportView,
  FrameView,
  PureReasoningSupportView,
  RuntimeView,
  SessionProfileView,
  StructuredShotSupportView,
} from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/working-dir" });
try {
  const discovery = await hub.discover();
  // discovery.runtimes: RuntimeView[]  ({ handle, entry })
  // discovery.notInstalled: string[]
  // discovery.untrusted: string[]
  // discovery.probeFailed: string[]
  // discovery.spellings: { spelling, entry }[]  (command/alias -> manifest entry)
  // discovery.adaptations: { entry, status, reason, supportedProfiles,
  //   profileBindings, catalogAvailable, catalogSource }[]
  //   status: "ready" | "unadapted" | "probe_failed"
  //   supportedProfiles: SessionProfileView[] (registered+admitted binding profiles only)
  //   profileBindings: ProfileBindingView[] ({ binding, profile, status, reason,
  //     driver, support, pureReasoningSupport, structuredShotSupport })
  //   catalogAvailable / catalogSource: host read-only catalog availability and recipe

  const runtime: RuntimeView | undefined = discovery.runtimes[0];
  if (runtime) {
    const supportedProfiles: SessionProfileView[] = hub.supportedProfiles(runtime);
    // supportedProfiles: "agentic" | "pure_reasoning" | "structured_shot"
    const profile: SessionProfileView = "agentic"; // must be in supportedProfiles
    const capabilities = hub.capabilitiesFor(runtime, profile);
    // capabilities: streaming, cancel, permissionPolicy, mcpInjection, resume (booleans)
    const support: CapabilitySupportView = hub.capabilitySupportFor(runtime, profile);
    // support: same five fields, each
    //   "supported" | "not_implemented" | "protocol_unsupported" | "unobserved"
    const pureReasoningSupport: PureReasoningSupportView =
      hub.pureReasoningSupportFor(runtime, profile);
    // pureReasoningSupport: { zeroToolSeal, destinationAttestation }, each a
    //   CapabilitySupportView level
    const structuredShotSupport: StructuredShotSupportView =
      hub.structuredShotSupportFor(runtime, profile);
    // structuredShotSupport: { outputSchema }, a CapabilitySupportView level

    try {
      const probe = await hub.probeFor(runtime, profile);
      console.log(
        runtime.entry,
        probe.profile,
        probe.driver,
        probe.handshakeMs,
        probe.negotiated,
        probe.support,
        probe.supportedProfiles,
        probe.pureReasoningSupport,
        probe.structuredShotSupport,
      );
    } catch (error) {
      const refusal = AgentsHub.parseRefusal(error);
      if (refusal) console.error(refusal.code, refusal.message);
    }

    // Host read-only model catalog, resolved from the host catalog binding:
    // const catalog = await hub.listModels(runtime);

    const session = await hub.openSession(runtime, {
      profile, // must be in hub.supportedProfiles(runtime)
      permissionMode: "allowAll", // requires capabilities.permissionPolicy; default is "denyAll"
      cwd: "/path/to/working-dir",
      timeoutMs: 30_000,
      // model: { provider: "openai", modelId: "..." }, // agentic or structured_shot + model-selection drivers only
      // resume: "runtime-session-or-thread-id", // agentic + resume-supported drivers only
      // mcpServers: [
      //   {
      //     name: "files",
      //     transport: "stdio",
      //     program: "mcp-server-files",
      //     args: ["--read-only"],
      //     envKeys: ["MCP_WORKSPACE"], // variable names only; values stay in the kernel
      //   },
      //   { name: "docs", transport: "http", url: "http://127.0.0.1:8080/mcp" },
      // ],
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
      console.log(outcome.stop.reason);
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
- `hub.capabilitiesFor(runtime, profile)` is synchronous and returns the driver
  bound to that profile's five declared core capability booleans (`streaming`,
  `cancel`, `permissionPolicy`, `mcpInjection`, `resume`), the conservative
  projection of the support levels (a bool is `true` only when its level is
  `"supported"`). Profile-scoped queries resolve the verified binding owning
  `profile`, then the driver matching that binding transport by `same_transport`;
  a missing binding, missing driver or driver profile refusal throws `UNSUPPORTED`
  (an unissued handle throws `UNKNOWN_RUNTIME`).
- `hub.capabilitySupportFor(runtime, profile)` is synchronous and returns the
  driver's `CapabilitySupportView` levels for the same five fields (`"supported"`,
  `"not_implemented"`, `"protocol_unsupported"` or `"unobserved"` per capability).
  `unobserved` means declared by the driver but not confirmed on this host; it is
  not a failure, and hard probe failures or untrusted files remain `probe_failed`
  adaptations or probe refusals. A `ready` `ProfileBindingView` row means a
  verified installed runtime, a registered driver for the binding transport and a
  driver admitting that profile, not that every capability is supported.
- `hub.supportedProfiles(runtime)` is synchronous and host-level: it returns the
  deduplicated `SessionProfileView[]` (`"agentic"`, `"pure_reasoning"`,
  `"structured_shot"` in `SessionProfile::ALL` order) of verified binding profiles
  whose registered driver admits them. `hub.pureReasoningSupportFor(runtime,
  profile)` returns `PureReasoningSupportView { zeroToolSeal,
  destinationAttestation }` and `hub.structuredShotSupportFor(runtime, profile)`
  returns `StructuredShotSupportView { outputSchema }`; both mirror profile-query
  refusals. Built-in drivers report `[agentic]` for `acp`, `claude`, `dsh` and
  `pi-rpc`, `[agentic, structured_shot]` for `codex`, `[pure_reasoning]` for
  `omp-rpc`, and `[structured_shot]` for `omp-structured-shot`. `omp-rpc` reports
  both PureReasoning levels `"supported"`; `codex` and `omp-structured-shot` report
  StructuredShot `outputSchema` `"supported"`. The `omp` StructuredShot binding uses
  `Transport::Headless`. Real-machine live verification passed for `omp`
  (`list_models`, host-auth `pure_reasoning`, bare unwrapped `structured_shot`,
  and `agentic` ACP within the `30s` session budget) and `dsh` (`agentic`
  `Official` via `--dump-config`), with clean `ReclaimProof`s. `codex`
  `list_models` passed (turns stalled past `60s` on this host after
  `thread/start` and `turn/start` succeeded); `opencode` `list_models` passed
  (`opencode acp` requires provider auth env vars not forwarded by `AcpDriver`
  for `0.1.0`); `kimi` `list_models` passed (upstream `kimi 2.7.2` ACP returned
  `end_turn` with zero message chunks); `claude` and `pi` are absent on this host
  (fixture-verified only).
- `hub.probeFor(runtime, profile)` runs a handshake for that profile without a
  model prompt and may reject with a structured refusal. Its `ProbeView` returns
  `runtime`, `driver`, `profile`, `negotiated`, `support` after probe narrowing,
  `supportedProfiles`, `pureReasoningSupport`, `structuredShotSupport` and `handshakeMs`:
  handshake-derived drivers map a `supported` level not confirmed to `unobserved`
  (negotiated false), while ACP narrows only `resume` from `loadSession` to
  `supported`/`protocol_unsupported` (never `unobserved`) and keeps
  `mcp_injection` `supported` from the ACP v1 mandatory stdio baseline;
  `mcpCapabilities` gates only HTTP/SSE transport at session mapping. `negotiated`
  equals the supported projection; profile-scoped levels are copied from the
  driver declaration without probe narrowing.
- `discovery.adaptations` rows carry host `supportedProfiles`, `profileBindings`,
  `catalogAvailable` and `catalogSource`. Each `ProfileBindingView` row has
  `binding`, `profile`, `status`, `reason`, `driver`, `support`,
  `pureReasoningSupport` and `structuredShotSupport`; rows carry the registered driver's
  values for that binding transport, or all `unobserved` levels when no driver is
  registered for it. For a multi-binding host with only one registered binding
  driver, the unregistered rows are `unadapted` / `driver_not_registered`,
  `supportedProfiles` contains only registered+admitted profiles, and host status
  is `ready` when at least one binding row is `ready`.
- `hub.listModels(runtime)` returns the host-level read-only model catalog resolved
  from the verified host catalog binding, independent of the active execution
  profile. A host without a catalog binding, without a registered driver for the
  catalog binding transport, or whose driver `supports_catalog(source)` refuses the
  declared recipe throws `UNSUPPORTED` without spawning.
- `hub.openSession(runtime, contract)` accepts `{ profile, permissionMode, cwd,
  timeoutMs, model, resume, mcpServers }`. `openSession` resolves the verified
  binding owning `profile`, the driver for that binding transport by
  `same_transport`, and requires that driver's `supported_profiles()` to contain
  the profile, otherwise `UNSUPPORTED` is thrown before any spawn;
  `PureReasoning::required_capabilities()` returns only the core requirement and
  profile admission never compares that literal alone. On `agentic`, `allowAll`
  requires the driver's `permissionPolicy` bool to be `true` (`acp`, `codex`).
  `model` (`{ provider?, modelId }`) is admitted on both `agentic` and
  `structured_shot` (rejected with `INVALID_INPUT` on `pure_reasoning` and on
  fixture `latency` sessions) and requires `supports_model_selection()` (`codex`,
  `omp-structured-shot`, `dsh`, and `claude`; `acp`, `omp-rpc`, and `pi-rpc` report
  `false` for `0.1.0`), otherwise `UNSUPPORTED` is thrown before spawn.
  `permissionMode` (`"denyAll"` or `"allowAll"`), `resume` and `mcpServers` are
  agentic-only overrides: on non-agentic profiles (`pure_reasoning`,
  `structured_shot`) an omitted or explicit `denyAll` is accepted, while `allowAll`,
  `resume` and `mcpServers` return `INVALID_INPUT`. `timeoutMs` is `1` to
  `3_600_000` milliseconds.
- `session.turn(request, onFrame)` streams sanitized `FrameView` events
  (`text`, `thought`, `tool_call`, `tool_call_update`, `status`) with a per-turn `seq`.
  Call `hub.ack(frame.seq)` for each frame. `TurnRequestView` accepts `{ profile,
  prompt, consent?, outputSchema?, deadlineMs? }`; `pure_reasoning` requires `consent`
  (`{ provider, modelId, api, baseUrl }`), and `structured_shot` requires
  `outputSchema`. `deadlineMs` is optional for `structured_shot`; when omitted, the
  session timeout applies if present, otherwise the turn has no deadline. When
  `hub.pureReasoningSupportFor(runtime, profile)` is not both
  `"supported"` (every built-in driver except `omp-rpc`), `Session::prepare_turn`
  runs `attest()` then `check_prelude()` and propagates the actual refusal instead
  of a fixed code; the seal and prelude refusal semantics stay unchanged.
- `session.cancel()` requests cancellation during an active turn; `session.close()`
  returns a `ReclaimProofView` with `reason`, `leaderExit`, `treeExit`, `survivors`,
  `abort`, `cleanup`, `escalatedToKill` and `class`.
- `AgentsHub.parseRefusal(error)` extracts `{ code, message }` from a thrown refusal,
  or `null` for non-refusal errors.

## Resume and MCP servers

`ContractView` has optional `resume` and `mcpServers` fields for an agentic session:

```ts
import type { McpServerView } from "agents-hub";

const servers: McpServerView[] = [
  {
    name: "files",
    transport: "stdio",
    program: "mcp-server-files",
    args: ["--read-only"],
    envKeys: ["MCP_WORKSPACE"],
  },
  { name: "docs", transport: "http", url: "http://127.0.0.1:8080/mcp" },
];

const session = await hub.openSession(runtime, {
  profile: "agentic",
  resume: "runtime-session-or-thread-id",
  mcpServers: servers,
});
```

- `resume` is a runtime-native session or thread id supplied by the caller and
  validated as 1 to 512 ASCII graphic bytes (`0x21..=0x7e`).
- `McpServerView` is `{ name, transport, program?, args?, envKeys?, url? }`:
  `transport` is `"stdio" | "http" | "sse"`; stdio uses `program` (a bare program
  name), `args` and `envKeys`; http/sse use `url`. `envKeys` carries environment
  variable names only; values are read inside the kernel from the hub process
  environment at spawn, missing names are skipped, and no secret value or host path
  crosses the NSHM boundary or appears in refusals or DTOs. The views follow the same
  validation rules as the Rust `McpServer` spec (at most 16 servers, unique
  `[a-z0-9][a-z0-9-_]*` names, bare program, bounded args, credential-shaped,
  reserved or duplicate env keys rejected, http/https URL without userinfo,
  fragment, whitespace or control characters).
- The hub validates the views on `openSession` before any spawn: invalid input or a
  misplaced resume/MCP field on a non-agentic profile throws `INVALID_INPUT`; a
  driver whose support level for `resume` or `mcp_injection` is not `"supported"`
  throws `UNSUPPORTED`.
- Driver support is shown in
  [supported harnesses](supported-harnesses.md#driver-capability-support-levels).
  `capabilities` bools equal `support` as the conservative projection. ACP resume
  and MCP are `supported`: the probe narrows only `resume` from the peer's
  `loadSession` advertisement (unadvertised/false → `protocol_unsupported`, not
  `unobserved`) and keeps `mcp_injection` `supported` from the ACP v1 mandatory
  stdio baseline; `mcpCapabilities` gates only HTTP/SSE transport at session
  mapping (stdio always allowed; an unadvertised `loadSession` or transport
  throws `UNSUPPORTED` before any session request; a `session/load` (resume) peer
  rejection maps to `CAPABILITY_UNPROVEN`, while a `session/new` rejection
  (including when it carries MCP servers) maps to the classified protocol refusal
  (`PROTOCOL_ERROR` or `CANCELLED`)). Codex resume and stdio MCP config are
  `supported`.
  Claude resume/MCP is fixture-only here because the `claude` binary is absent on
  this host. DSH resume is `not_implemented` by the shipped driver
  (attempt-scoped storage cannot recall a prior session; throws `UNSUPPORTED`
  before spawn) and DSH MCP is `protocol_unsupported`. `omp-rpc` resume/MCP are
  `not_implemented` by its sealed PureReasoning driver profile, and `pi-rpc` is
  `protocol_unsupported` (the `pi` binary is absent on this host); both refuse
  before spawning. `PureReasoningSupport` (`pureReasoningSupport`) reports
  `zeroToolSeal` and `destinationAttestation` as `"supported"` for `omp-rpc` and
  `"protocol_unsupported"` for every other built-in driver. Probes for claude,
  codex and DSH confirm only the handshake
  stack: claude/codex report resume/MCP as `unobserved` while
  `capabilitySupport` stays `supported`, and DSH reports its honest
  `not_implemented`/`protocol_unsupported` levels; for those handshake-derived
  probes `unobserved` means implemented/declared but not exercised by the
  handshake.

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
