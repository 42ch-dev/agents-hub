# mstar-factory desktop prototype

This Native Shell example shows a minimal consumer of the probe, agentic session,
MCP metadata, and reclaim contracts. `App.tsx` mounts a small interactive screen
that runs probe/turn/MCP-gate/reclaim flows on the local `fixture-scripted`
runtime, and `src/foreman-turn.tsx` implements the consumer flow helpers.

## Run

```sh
cd examples/mstar-factory-desktop
nsh check
nsh test
```

CI (`.github/workflows/ci.yml`) runs `nsh check` and `nsh test` for this example.
Run `nsh test` locally to execute the test suite (or `nsh test --release` for a
release-mode run). Use `nsh run` to open the interactive screen and run
`allowAll`, `denyAll`, `structured_shot`, and `injectMcp` capability-gate steps.

The `nsh.json` manifest declares `agents-hub-nshm` by local path with `all-drivers`
and uses the non-published `agents-hub-dev` module for scripted test runtimes.

## Foreman flow

`openForemanHub()` opens `DevAgentsHub`, runs discovery, and returns `{ hub, discovery }`.
You can pass the returned `hub` to `AgentsHub` methods as the flow does in
`src/foreman-turn.tsx`.

`runForemanTurn(hub, runtime, mode?, prompt?, onFrame?, mcpServers?)` probes the runtime for
`agentic`, opens an `agentic` session, runs one turn, and closes the session. It
returns `{ probe, outcome, proof }`, where `proof` is the kernel's `ReclaimProofView`.
The default prompt is `'{"frames":2}'`. If you omit `mode`, the contract omits
`permissionMode` and the kernel applies its default `DenyAll` policy. Passing
`allowAll` to a driver whose `permissionPolicy` capability is `false` refuses with
`UNSUPPORTED` before spawning. When `mcpServers` is provided and non-empty, it is
passed through on `ContractView.mcpServers`.

`runForemanTurn` delegates the session lifecycle to `hub.runOnce`, which opens the
session, runs one turn, and always closes it. `runOnce` rejects with the turn error
when the turn fails (after still closing the session), or with the close error when
the turn succeeds and closing fails.

## MCP support and `injectMcp()`

`ContractView` supports MCP requests through `mcpServers` in Native Shell
(`mcp_servers: Option<Vec<McpServerView>>` in the Rust struct). For an `agentic`
session, pass `mcpServers` when you open the session and use a driver that reports
`mcpInjection` support. Non-agentic profiles reject MCP servers with `INVALID_INPUT`.

MCP support comes from each driver's `mcp_injection` level. Built-in `acp`, `claude`,
and `codex` drivers report `capabilities.mcpInjection` as `true`. The `dsh`,
`omp-rpc`, `omp-structured-shot`, and `pi-rpc` drivers report `false`. The tests check
this parity with `support.mcpInjection === "supported"`. Codex accepts `stdio` MCP
servers only and refuses `http` or `sse` entries with `UNSUPPORTED`.

`EXAMPLE_MCP_SERVERS` provides a validated stdio `McpServerView` entry (bare `program`,
`args`, and empty `envKeys`, with zero secrets). `injectMcp(hub, runtime, servers?)`
checks `capabilities.mcpInjection`, throws `McpInjectionRefusal` with code
`"UNSUPPORTED"` when unsupported, and returns a `{ profile: "agentic", mcpServers }`
`ContractView` when supported.

## Tests

`foreman-turn.test.tsx` runs with `nsh test` (or `nsh test --release`) and covers:

- scripted `allowAll` and `denyAll` decisions, turn errors, and reclaim proof fields.
- discovered real runtimes reporting `mcpInjection` in parity with their declared support, refusing `allowAll` where `permissionPolicy` is `false`, and refusing unadmitted `pure_reasoning` profiles.
- an installed Codex runtime completing probe, opening and closing an `allowAll` agentic session without sending a model prompt, and returning a `ReclaimProofView` with zero survivors.
- logging `SKIPPED_NO_RUNTIME` when no installed Codex runtime is discovered.

No live provider, credential, or model call is made. The scripted fixture supplies
the completed turn path.
