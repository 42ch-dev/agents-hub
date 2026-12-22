# mstar-factory desktop prototype

This Native Shell example shows a minimal consumer of the probe, agentic session,
MCP metadata, and reclaim contracts. `App.tsx` mounts the app, and
`src/foreman-turn.tsx` implements the consumer flow.

## Run

```sh
cd examples/mstar-factory-desktop
nsh check
nsh test --release
```

The `nsh.json` manifest declares `agents-hub-nshm` by local path with `all-drivers`
and uses the non-published `agents-hub-dev` module for scripted test runtimes.

## Foreman flow

`openForemanHub()` opens `DevAgentsHub`, runs discovery, and returns `{ hub, discovery }`.
You can pass the returned `hub` to `AgentsHub` methods as the flow does in
`src/foreman-turn.tsx`.

`runForemanTurn(hub, runtime, mode?, prompt?, onFrame?)` probes the runtime for
`agentic`, opens an `agentic` session, runs one turn, and closes the session. It
returns `{ probe, outcome, proof }`, where `proof` is the kernel's `ReclaimProofView`.
The default prompt is `'{"frames":2}'`. If you omit `mode`, the contract omits
`permissionMode` and the kernel applies its default `DenyAll` policy. Passing
`allowAll` to a driver whose `permissionPolicy` capability is `false` refuses with
`UNSUPPORTED` before spawning.

If the turn fails, `runForemanTurn` still calls `session.close()`. A close failure is
attached to the original error as `closeError`, and the turn error is rethrown.

## MCP support and the legacy `injectMcp()` stub

`ContractView` supports MCP requests through `mcpServers` in Native Shell
(`mcp_servers: Option<Vec<McpServerView>>` in the Rust struct). For an `agentic`
session, pass `mcpServers` when you open the session and use a driver that reports
`mcpInjection` support. Non-agentic profiles reject MCP servers with `INVALID_INPUT`.

MCP support comes from each driver's `mcp_injection` level. Built-in `acp`, `claude`,
and `codex` drivers report `capabilities.mcpInjection` as `true`. The `dsh`,
`omp-rpc`, `omp-structured-shot`, and `pi-rpc` drivers report `false`. The tests check
this parity with `support.mcpInjection === "supported"`. Codex accepts `stdio` MCP
servers only and refuses `http` or `sse` entries with `UNSUPPORTED`.

`injectMcp(hub, runtime)` in this example is a legacy stub and is not the way to
inject MCP servers. It always throws `McpInjectionRefusal` with code `"UNSUPPORTED"`.
It refuses when `capabilities.mcpInjection` is `false`, and it still refuses even
when that capability check passes. That stub has not been wired to
`ContractView.mcpServers`.

## Tests

`foreman-turn.test.tsx` runs with `nsh test --release` and covers:

- scripted `allowAll` and `denyAll` decisions, turn errors, close-failure propagation, and reclaim proof fields.
- discovered real runtimes reporting `mcpInjection` in parity with their declared support, refusing `allowAll` where `permissionPolicy` is `false`, and refusing unadmitted `pure_reasoning` profiles.
- an installed Codex runtime completing probe, opening and closing an `allowAll` agentic session without sending a model prompt, and returning a `ReclaimProofView` with zero survivors.
- logging `SKIPPED_NO_RUNTIME` when no installed Codex runtime is discovered.

No live provider, credential, or model call is made. The scripted fixture supplies
the completed turn path.
