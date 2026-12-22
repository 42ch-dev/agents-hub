# Quickstart: Native Shell (`agents-hub-nshm`)

`agents-hub-nshm` is the opaque Native Shell 0.10 boundary over `agents-hub`. It
exposes only two classes to TypeScript (`AgentsHub` and `Session`) and never exposes
host details such as commands, paths, process ids, environment values or credentials.

## Add the dependency

Declare `agents-hub-nshm` in the Native Shell app's `nsh.json`. `agents-hub-nshm`
defaults to `[]` (slim build); `all-drivers` enables every built-in driver, or list the
driver features explicitly:

```json
{
  "dependencies": {
    "agents-hub-nshm": {
      "version": "0.1.0-alpha.0",
      "features": ["all-drivers"]
    }
  }
}
```

For an in-repo app, add `"path": "../../crates/agents-hub-nshm"` alongside `"version"`
(see `apps/workbench/nsh.json`).

- The `nsh.json` dependency key is `agents-hub-nshm` (the crate name), while the
  registered Native Shell module name is `agents-hub`
  (`#[native_module("agents-hub")]` in `crates/agents-hub-nshm/src/lib.rs`); TypeScript
  imports from `"agents-hub"`.
- Driver features are `acp`, `claude`, `codex`, `dsh`, `omp-rpc`,
  `omp-structured-shot` (**Experimental**) and `pi-rpc`; `all-drivers` enables all
  seven. Published crates ship no test-seam or test-only Cargo features; Mock/fixture
  development behavior lives in the non-published `crates/agents-hub-dev` crate.
- **Credentials and environment:** the kernel handles zero provider secrets and never
  reads, parses, maps, selects, injects, forwards or logs provider API keys or
  credential environment values. Native driver children inherit the caller process
  environment unchanged by default, with no `env_clear()` or allowlist secret isolation;
  this native inheritance is **not** filtered by the `nsh.json` JavaScript `process.env`
  allowlist. Callers own environment hygiene. Environment-key-only providers such as
  `pi` and `dsh deepseek-official` work when the caller environment supplies auth.
  Recognized authentication failures reject with sanitized `HOST_AUTH_UNAVAILABLE` and
  a constant per-host hint, with no child output copied into `Refused.message`. `acp`
  and `codex` classify only structured codes; `pi-rpc`, `dsh` and `omp-rpc` classify
  explicit auth-rejection RPC error frames, and `dsh`, `omp-rpc` and
  `omp-structured-shot` also classify bounded drained-stderr auth-failure diagnostics.
  `claude` has no auth-specific classifier yet. Installed `omp` ACP can remain
  `PROTOCOL_ERROR` and installed `codex` can remain `TIMEOUT`; these are host
  limitations, not passes. No driver inspects credential or host config files to guess
  auth, reclassifies `TIMEOUT`, or echoes child stderr, peer text, argv, environment
  values or host paths into `Refused.message`. This changes `0.1.0-alpha.0` behavior
  (`env_clear()` plus a non-secret allowlist). Keep manifest grants minimal.
- Keep host-specific grants minimal. The workbench grants only `${dataDir}` filesystem
  writes plus the optional development environment variables
  `AGENTS_HUB_LOOPBACK_BASE_URL`, `AGENTS_HUB_LOOPBACK_MODEL`, and dev-only
  `AGENTS_HUB_LOOPBACK_PROGRAM`.

## Discover, inspect and run a session

This flow matches the opaque views in `crates/agents-hub-nshm/src/{lib.rs,views.rs}`:

```ts
import { AgentsHub } from "agents-hub";
import type {
  FrameView,
  ProfileBindingView,
  RuntimeView,
  SessionProfileView,
  TurnOutcomeView,
} from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/working-dir" });
try {
  const discovery = await hub.discover();
  // discovery: {
  //   runtimes: RuntimeView[]            ({ handle, entry })
  //   notInstalled: string[]
  //   probeFailed: string[]
  //   untrusted: string[]
  //   adaptations: AdaptationView[]      ({ entry, status, reason,
  //     supportedProfiles, profileBindings, catalogAvailable, catalogSource? })
  //   spellings: SpellingView[]          ({ spelling, entry })
  // }
  // Adaptation status: "ready" | "unadapted" | "probe_failed"

  const runtime: RuntimeView | undefined = discovery.runtimes[0];
  if (runtime) {
    const adaptation = discovery.adaptations.find((row) => row.entry === runtime.entry);
    const profile: SessionProfileView = adaptation?.supportedProfiles[0] ?? "agentic";
    try {
      // Unified single source for capabilities, support levels, model selection
      // capability and host authentication readiness.
      const inspection: ProfileBindingView = hub.inspectProfile(runtime, profile);
      console.log(
        runtime.entry,
        inspection.status,
        inspection.capabilities.streaming,
        inspection.support.streaming,
        inspection.pureReasoningSupport.zeroToolSeal,
        inspection.structuredShotSupport.outputSchema,
        inspection.supportsModelSelection,
        inspection.hostAuth, // "unobserved" | "ready" | "unavailable"
      );

      // Probe performs the driver handshake for this profile without a model prompt.
      const probe = await hub.probeFor(runtime, profile);
      console.log(
        probe.driver,
        probe.profile,
        probe.negotiated,
        probe.support,
        probe.hostAuth,
        probe.handshakeMs,
      );

      // Host read-only model catalog, resolved independently of the active profile:
      // const catalog = await hub.listModels(runtime);

      const session = await hub.openSession(runtime, {
        profile,
        permissionMode: "default", // "denyAll" (default when omitted) | "allowAll" | "default"
        cwd: "/path/to/working-dir", // omitted -> hub cwd
        timeoutMs: 30_000, // sole overall turn deadline; omit for no deadline
        // model: { modelId: "model-id", provider: "exact-catalog-provider" }, // agentic/structured_shot only
        // resume: "runtime-session-or-thread-id", // agentic only
        // mcpServers: [
        //   {
        //     name: "files",
        //     transport: "stdio",
        //     program: "mcp-server-files", // bare name or trusted absolute path
        //     args: ["--read-only"],
        //     envKeys: ["MCP_WORKSPACE"], // variable names only
        //   },
        //   { name: "docs", transport: "http", url: "http://127.0.0.1:8080/mcp" },
        // ],
      });

      const frames: FrameView[] = [];
      try {
        // Omit request.profile to inherit the session's bound profile.
        // onFrame is optional; frames need no acknowledgement.
        const outcome: TurnOutcomeView = await session.turn(
          { prompt: "Summarize the repository" },
          (frame) => {
            frames.push(frame);
          },
        );
        console.log(outcome.stop.reason, outcome.usage?.inputTokens, frames.length);
      } catch (error) {
        const refusal = AgentsHub.parseRefusal(error);
        if (refusal) console.error(refusal.code, refusal.message);
      } finally {
        // During an active turn: await session.cancel();
        const proof = await session.close();
        // proof: ReclaimProofView { reason, leaderExit, treeExit, survivors,
        //   abort, cleanup, escalatedToKill, class }
        console.log(proof.class, proof.survivors);
      }
    } catch (error) {
      const refusal = AgentsHub.parseRefusal(error);
      if (refusal) console.error(refusal.code, refusal.message);
    }
  }
} finally {
  await hub.close();
}
```

## API call shapes

- `await AgentsHub.open(options?)` opens the hub boundary; `OpenOptions` has optional
  `cwd`, which defaults to the temporary directory. `await hub.close()` disposes the
  hub.
- `await hub.discover()` returns opaque `RuntimeView` values plus `notInstalled`,
  `probeFailed`, `untrusted`, `adaptations` and `spellings`; it never returns
  executables or paths.
- `hub.inspectProfile(runtime, profile)` is synchronous and returns one
  `ProfileBindingView`: `binding`, `profile`, `status`, `reason`, optional `driver`,
  `capabilities` (`streaming`, `cancel`, `permissionPolicy`, `mcpInjection`, `resume`
  booleans), `supportsModelSelection`, `support` (`CapabilitySupportView`),
  `pureReasoningSupport` (`{ zeroToolSeal, destinationAttestation }`),
  `structuredShotSupport` (`{ outputSchema }`) and `hostAuth`.
- Only a selected profile with no binding row throws `UNSUPPORTED`. A missing or
  non-admitting driver returns an unadapted `ProfileBindingView` with `driver: null`
  and all-unobserved support instead of throwing.
- `CapabilitySupport` wire levels are `"supported"`, `"not_implemented"`,
  `"protocol_unsupported"` and `"unobserved"`; capability support levels are separate
  from `HostAuthStatus` (`"unobserved"`, `"ready"`, `"unavailable"`). `hostAuth` is
  `unobserved` before any probe, handshake or turn evidence. A probe records the
  `host_auth` status carried by its report: built-in `dsh` and `omp-rpc` probes report
  `ready`; `acp`, `codex`, `claude`, `pi-rpc` and `omp-structured-shot` probes report
  `unobserved`. Successful auth-dependent `EndTurn` or attestation records `ready`;
  successful `open_session` records no auth state. `unavailable` means host
  authentication is proven to fail, and `unobserved` never overwrites recorded
  `ready` or `unavailable`. Authentication
  unavailability is never `CapabilitySupport::ProtocolUnsupported`; the Rust kernel
  exposes the same status through `AgentsHub::host_auth_status_for`. Recognized
  authentication failures reject with `HOST_AUTH_UNAVAILABLE` and a constant per-host
  hint; no child output, secret, environment value or path is copied into a view or
  error.
- Profile admission resolves the verified binding owning `profile`, then the driver
  matching that binding's transport by the same identity (ignoring launch `args`), and
  requires that driver's supported profiles to contain `profile`; a missing binding,
  missing driver (including a disabled Cargo feature, named in the refusal) or driver
  refusal throws `UNSUPPORTED` before any spawn. An unissued runtime token throws
  `UNKNOWN_RUNTIME`.
- `await hub.probeFor(runtime, profile)` runs a handshake for that profile and returns
  `ProbeView`: `runtime`, `driver`, `profile`, `negotiated`, `support`,
  `supportedProfiles`, `pureReasoningSupport`, `structuredShotSupport`, `hostAuth` and
  `handshakeMs`. Handshake-derived drivers report an unconfirmed `supported` level as
  `unobserved` (with the negotiated bool `false`); ACP narrows only `resume` from
  `loadSession` (`"supported"` or `"protocol_unsupported"`, never `"unobserved"`) and
  keeps `mcp_injection` `"supported"` from the ACP v1 mandatory stdio baseline.
  `mcpCapabilities` only gates HTTP/SSE transport selection at session mapping.
- `await hub.listModels(runtime)` returns the host-level read-only `ModelCatalogView`
  (`providers`, `source`, `customizable`, optional `readonlyReason`) resolved only
  from the verified host catalog binding, independent of the active execution profile.
  A missing binding/driver/unsupported source rejects with `UNSUPPORTED` without
  spawning.
- `await hub.openSession(runtime, contract)` accepts `ContractView`: `profile`
  (required), optional `permissionMode` (`"denyAll"` when omitted, `"allowAll"`,
  `"default"`), `cwd` (omitted means hub cwd), `timeoutMs`, `model`, `resume` and
  `mcpServers`.
  - `permissionMode: "default"` is accepted by every driver. ACP fails closed by
    selecting a reject option, or cancelling when no reject option is offered; native
    drivers preserve host/SDK default behavior. `allowAll` on an `agentic` session
    requires the driver's `permissionPolicy` capability (`acp`, `codex`), otherwise it
    throws `UNSUPPORTED`. On non-agentic profiles `allowAll`, `resume` and `mcpServers`
    throw `INVALID_INPUT`; `denyAll` and `default` are accepted.
  - `timeoutMs` is the sole overall turn deadline. It must be positive and
    representable; zero or unrepresentable values throw `INVALID_INPUT`. There is no
    fixed upper cap and no per-request deadline field.
  - `model` is `{ modelId, provider? }` where an omitted provider means the runtime
    default and a supplied provider must be an exact catalog provider id. It is
    admitted on `agentic` and `structured_shot` sessions, rejected with `INVALID_INPUT`
    on `pure_reasoning`, and requires the binding's `supportsModelSelection`
    (`codex`, `omp-structured-shot`, `dsh` and `claude`; `acp`, `omp-rpc` and `pi-rpc`
    report `false` for `0.1.0`). A provider override additionally requires the driver's
    `supports_model_provider()` (`codex`, `omp-structured-shot`, `dsh`). Codex catalogs
    read real host provider IDs through `modelProvider/list` plus paginated
    `model/list`, with a `-32601` fallback to `config/read`; no synthetic `codex`
    provider is emitted.
  - `resume` is a runtime-native session/thread id (1 to 512 ASCII graphic bytes),
    agentic only, and requires driver resume support. `mcpServers` is agentic only;
    `McpServerView` is `{ name, transport: "stdio" | "http" | "sse", program?, args?,
    envKeys?, url? }`. `envKeys` carries caller-chosen environment variable names only
    (values stay in the host process and are supplied only to that MCP child at spawn);
    reserved loader, fixture and base host names are rejected while credential-shaped
    names are allowed under the name-only contract. Limits match the Rust contract:
    at most 16 servers, unique names matching `[a-z0-9][a-z0-9-_]*`, bounded args,
    bare or trust-verified absolute stdio `program`, http/https URLs without userinfo,
    whitespace, control characters or fragments.
- `AgentsHub.parseRefusal(error)` decodes a thrown value as `{ code, message } |
  null` and is tolerant: a plain JS `Error`, `TypeError`, `null`, non-object, missing
  string `code`/`message` or an unrecognized code returns `null` and never throws a
  `TypeError`. `AgentsHub.refusalCodes()`, `AgentsHub.capabilityNames()` and
  `AgentsHub.parseRuntime(token)` expose the stable vocabularies and opaque runtime
  token shape check.

## Turn requests, frames and outcomes

`session.turn(request, onFrame?)` accepts `TurnRequestView`:

- `prompt: string` (required); `profile?: SessionProfileView` (omitted inherits the
  session's bound profile; a value different from the bound profile throws
  `INVALID_INPUT`); `consent?: DestinationView` (`{ provider, modelId, api, baseUrl }`);
  `outputSchema?: unknown`.
- On an `agentic` session, `consent` and `outputSchema` are rejected with
  `INVALID_INPUT`. On `structured_shot`, `outputSchema` is required and no
  request-level deadline field exists; the session's `timeoutMs` is the only deadline.
  On `pure_reasoning`, `consent` is required (blank or missing consent returns
  `CONSENT_MISSING`; a `scheme://host` base URL is required), and the sealed 8-step
  prelude check plus `@` escaping stay enforced with zero prompt writes on mismatch.
- `onFrame` is optional: `onFrame?: ((onFrame: FrameView) => void) | null`. Frames are
  delivered in order with a monotonic per-turn `seq`, under bounded per-turn frame and
  byte budgets. No acknowledgement method is required or exposed.
- `FrameView` is a tagged union with `kind` = `"text"` (`seq`, `delta`), `"thought"`
  (`seq`, `delta`), `"tool_call"` (`seq`, `id`, `name`, `input`), `"tool_call_update"`
  (`seq`, `id`, `output`) or `"status"` (`seq`, `message` in the fixed vocabulary
  `"starting" | "running" | "cancelling" | "completed" | "failed"`). Model text,
  reasoning, structured-shot data, tool names and tool input/output payloads pass
  through faithfully; only opaque metadata is validated and tool names are never
  collapsed to a placeholder.
- `TurnOutcomeView` is `{ stop: { reason: "end_turn" | "max_turns" | "cancelled" },
  usage?: { inputTokens, outputTokens } }`. A failed turn rejects the Promise with a
  structured error carrying `code` and `message` (`AgentsHub.parseRefusal(error)`); it
  never resolves with a `"refused"` stop reason.
- `await session.cancel()` requests cooperative cancellation during an active turn.
  `await session.close()` returns `ReclaimProofView` (`reason`, `leaderExit`,
  `treeExit`, `survivors`, `abort`, `cleanup`, `escalatedToKill`, `class`). Inspect the
  proof rather than assuming cleanup succeeded. The primary contract is awaiting
  `close()`; the kernel also has a synchronous `Drop` safety net on the process tree so
  early returns, cancellation, panics or disposal paths do not leave orphaned
  process trees.

## Resume and MCP servers

`ContractView` accepts optional `resume` and `mcpServers` for an agentic session:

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

`resume` is a runtime-native session or thread id validated as 1 to 512 ASCII graphic
bytes (`0x21..=0x7e`). `McpServerView` carries stdin/server program, args and
environment variable names (`envKeys`) or an http/sse URL; values for `envKeys` are
supplied only to that MCP stdio child at spawn from the hub process environment and
never cross the Native Shell boundary or appear in refusals. The hub validates the
views before any spawn: invalid input or misplaced resume/MCP fields on a non-agentic
profile throw `INVALID_INPUT`; a driver whose support level for `resume` or
`mcp_injection` is not `"supported"` throws `UNSUPPORTED`. Driver support is shown in
[supported harnesses](supported-harnesses.md#driver-capability-support-levels).

## Custom ACP agent

```ts
import type { RuntimeView } from "agents-hub";

const custom: RuntimeView = await hub.registerAcpAgent({
  id: "my-agent",
  program: "my-agent", // bare name or trust-chain-verified absolute path
  argv: ["acp"],
  clientInfo: { name: "my-app", version: "0.1.0" }, // optional
});
```

`AcpAgentSpecView` has `id`, `program`, `argv` and optional `clientInfo`.
`registerAcpAgent` resolves a bare `program` on the caller `PATH` (or
accepts a trust-chain-verified absolute path), verifies executable trust, and returns an
opaque `RuntimeView`. The id must not collide with a built-in manifest entry or
spelling. The custom ACP child inherits the caller process environment like every
other driver child; no environment allowlist is applied.

## Local verification and testing

From an app or example directory:

```sh
nsh check
nsh test --release
```

Development Mock, loopback and fixture behavior is supplied by the non-published
`crates/agents-hub-dev` crate (`DevAgentsHub`/`DevSession`) through public extension
points; it is not part of the published `agents-hub-nshm` boundary and published
packages contain no test-seam feature or artifact. A standalone published
`agents-hub-nshm-testing` crate for Native Shell apps is planned for `0.2.0` and is not
part of `0.1.0`. See [hosts and platforms](hosts-and-platforms.md) and
[concepts and security](concepts-and-security.md).
