# Quickstart: Rust (`agents-hub`)

Add the `agents-hub` kernel crate, enable the driver features you need, then discover
installed harnesses, inspect capability support levels, probe, open a session and reclaim it.

## Add the dependency

Use the current workspace version (MSRV `1.97`, Rust edition `2024`). Enable the
specific drivers you need, or `all-drivers` for all seven:

```toml
[dependencies]
agents-hub = { version = "0.1.0-alpha.0", features = ["all-drivers"] }
```

Path or git equivalent:

```toml
[dependencies]
agents-hub = { git = "https://github.com/42ch-dev/agents-hub", tag = "v0.1.0-alpha.0", features = ["all-drivers"] }
```

### Features

| Feature | Effect |
|---|---|
| `default = []` | Kernel only; no built-in drivers. Discovery and capability inspection still work. |
| `acp` | ACP over stdio driver. |
| `claude` | Native Claude Code SDK driver. |
| `codex` | Native Codex app-server driver. |
| `dsh` | Native DeepSeek Harness SDK driver. |
| `omp-rpc` | `omp --mode rpc` PureReasoning driver. |
| `omp-structured-shot` | Isolated `omp --mode json` StructuredShot driver over `headless`. |
| `pi-rpc` | Pi JSONL RPC driver. |
| `all-drivers` | Enables all seven drivers above. |

Opening a session for a runtime whose driver feature is not enabled returns
`UNSUPPORTED`.

## Minimal flow

This matches the flow in `crates/agents-hub/examples/discover_and_run.rs`: build a
hub and `ProbeEnv`, discover runtimes, pick a profile from `supported_profiles`,
inspect capabilities, probe, open a session, and close with a reclaim proof. The
repository example selects the first available profile in `Agentic`,
`StructuredShot`, `PureReasoning` order, prints both `pure_reasoning_support_for`
and `structured_shot_support_for`, and sends no prompt or credentials; the inline
snippet below narrows to `Agentic` and adds one streamed turn before closing.

```rust
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use agents_hub::discovery::{Discovered, ProbeEnv};
use agents_hub::{
    AgentsHub, FrameSink, Refused, SessionOptions, SessionProfile, TurnFrame, TurnRequest,
};

struct Frames;

impl FrameSink for Frames {
    fn push(&self, _frame: TurnFrame) -> Result<(), Refused> {
        Ok(())
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    unsafe extern "C" {
        fn getuid() -> u32;
    }
    // SAFETY: getuid takes no arguments and has no memory-safety preconditions.
    unsafe { getuid() }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new().with_cwd(cwd.clone());
    let env = ProbeEnv {
        shell: std::env::var("SHELL").map_or_else(|_| PathBuf::from("/bin/sh"), PathBuf::from),
        home: std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from),
        uid: current_uid(),
        deadline: Duration::from_secs(5),
        env: HashMap::new(),
    };

    let report = hub.discover(&env).await?;
    for (name, verdict) in &report.candidates {
        match verdict {
            Discovered::Verified(handle) => {
                let profiles = hub.supported_profiles(handle)?;
                let Some(profile) = profiles
                    .iter()
                    .copied()
                    .find(|candidate| *candidate == SessionProfile::Agentic)
                else {
                    continue;
                };
                let capabilities = hub.capabilities_for(handle, profile)?;
                println!("{name}: verified, streaming={}", capabilities.streaming);
                let support = hub.capability_support_for(handle, profile)?;
                println!("{name}: streaming={:?}", support.streaming);
                let pure_reasoning = hub.pure_reasoning_support_for(handle, profile)?;
                let structured_shot = hub.structured_shot_support_for(handle, profile)?;
                println!(
                    "{name}: profiles {profiles:?}, pure_reasoning \
                     zero_tool_seal={} destination_attestation={}, structured_shot \
                     output_schema={}",
                    pure_reasoning.zero_tool_seal.as_str(),
                    pure_reasoning.destination_attestation.as_str(),
                    structured_shot.output_schema.as_str()
                );
                match hub.probe_for(handle, profile).await {
                    Ok(probe) => println!(
                        "{name}: probe ok, profile={:?}, driver={:?}, support={:?}",
                        probe.profile, probe.driver, probe.support
                    ),
                    Err(error) => println!("{name}: probe refused: {}", error.code.as_str()),
                }
                let options =
                    SessionOptions::new(cwd.clone()).with_profile(SessionProfile::Agentic);
                match hub.open_session(handle, options).await {
                    Ok(session) => {
                        let outcome = session
                            .turn(
                                TurnRequest::Agentic {
                                    prompt: "Hello".to_owned(),
                                },
                                &Frames,
                            )
                            .await?;
                        println!("{name}: turn stopped at {:?}", outcome.stop);
                        let proof = session.close().await?;
                        println!("{name}: reclaim class {:?}", proof.class());
                    }
                    Err(error) => {
                        println!("{name}: open refused: {}", error.code.as_str());
                    }
                }
                break;
            }
            Discovered::NotInstalled
            | Discovered::ProbeFailed(_)
            | Discovered::UntrustedFile(_) => {}
        }
    }
    Ok(())
}
```

Notes:

- Built-in `harnesses.json` is schema version 2: each manifest entry is a host with
  ordered `bindings: Vec<ProfileBinding>` (`{ id, profiles, transport }`) and an
  optional host-level `catalog: Option<CatalogBinding>` (`{ binding, source }`).
  Discovery verifies one executable per host and issues one `RuntimeHandle`.
- `ProbeEnv { shell, home, uid, deadline, env }` feeds discovery: `shell` selects the
  login shell probe, `home` is used for PATH enrichment, `uid` drives executable trust
  checks, `deadline` bounds the shell batch, and `env` supplies PATH-enrichment
  variables (for example `VOLTA_HOME`, `NVM_DIR`).
- `Discovered` has four buckets: `Verified(RuntimeHandle)`, `NotInstalled`,
  `ProbeFailed(String)` and `UntrustedFile(String)`.
- `Capabilities` carries the five core boolean fields `streaming`, `cancel`,
  `permission_policy`, `mcp_injection` and `resume` (`Capabilities::NAMES` order);
  a bool is `true` only when its `CapabilitySupport` level is `Supported`, so the
  bools are the conservative projection of `CapabilitySupportSet`.
  `AgentsHub::capability_support_for(&handle, profile)` returns the driver bound to
  that profile's five levels (`Supported`, `NotImplemented`, `ProtocolUnsupported`,
  `Unobserved`) in `Capabilities::NAMES` order. Profile-scoped queries resolve the
  verified binding that owns `profile`, then the driver matching that binding's
  transport by `same_transport`, and return `UNSUPPORTED` when either is absent;
  `AgentsHub::supported_profiles(&handle)` is host-level and lists only profiles
  on verified bindings whose registered driver admits them, in `SessionProfile::ALL`
  order.
- `PureReasoningSupport { zero_tool_seal, destination_attestation }` and
  `StructuredShotSupport { output_schema }` hold the profile-scoped support levels
  (serde snake_case), each with `all(level)` and `is_supported()`.
  `Driver::pure_reasoning_support()` and `Driver::structured_shot_support()` default
  to all `ProtocolUnsupported`; `omp-rpc` overrides PureReasoning levels to
  `Supported`, and `codex` plus `omp-structured-shot` override StructuredShot
  output-schema support to `Supported`. `Session` also exposes
  `pure_reasoning_support()` for the prelude gate.
- `Driver::supported_profiles() -> Vec<SessionProfile>` returns the admitted
  profiles in `SessionProfile::ALL` order (`Agentic`, `PureReasoning`,
  `StructuredShot`) and defaults to deriving them from `declared()`,
  `pure_reasoning_support()` and `structured_shot_support()`.
  `AgentsHub::capabilities_for`, `capability_support_for`,
  `pure_reasoning_support_for`, `structured_shot_support_for` and `probe_for` take
  the profile and return `UNKNOWN_RUNTIME` or `UNSUPPORTED` from the binding and
  driver lookup. Built-in overrides: `acp`, `claude`, `dsh` and `pi-rpc` return
  `[Agentic]`, `codex` returns `[Agentic, StructuredShot]`, `omp-rpc` returns
  `[PureReasoning]`, and `omp-structured-shot` returns `[StructuredShot]`.
- `Driver::support()` defaults to projecting `declared()`, so a third-party
  `Driver` implementation using existing trait methods keeps compiling without
  overriding it. Trait defaults now include `structured_shot_support()` (all
  `ProtocolUnsupported`) and `supports_catalog(source)` (false), while `probe`
  takes the requested profile and the StructuredShot gate is
  `structured_shot_support()`. The v2 `ProbeReport` literal requires `runtime`,
  `driver`, `profile`, `negotiated`, `support`, `supported_profiles`,
  `pure_reasoning_support`, `structured_shot_support` and `handshake`; copy
  profile-scoped metadata from the driver and set
  `profile` to the profile the probe was called for.
- `ProbeReport.support` and each `ProfileBindingAdaptation.support` row carry the
  same five core levels; `Adaptation` has `profile_bindings` rows plus host-level
  `catalog_available` and `catalog_source` instead of flat `support` or
  `pure_reasoning_support`. Probe narrowing applies to handshake-derived
  observations: a driver whose probe observes handshake features marks a
  `Supported` level not observed as `Unobserved` and its negotiated bool `false`,
  leaving non-`Supported` levels unchanged. ACP narrows only `resume` from
  `loadSession` to `Supported`/`ProtocolUnsupported` (unadvertised/false is
  `ProtocolUnsupported`, not `Unobserved`) and keeps `mcp_injection` `Supported`
  from the ACP v1 mandatory stdio baseline; `mcpCapabilities` only gates HTTP/SSE
  transport at session mapping. `Unobserved` means declared by the driver but not
  confirmed on this host and is not a failure (hard probe failures stay
  `ProbeFailed`/refused); a `Ready` binding row means a verified installed runtime,
  a registered driver for the binding transport and a driver admitting that
  profile, never that all capabilities are supported.
- A `FrameSink::push` call receives each ordered `TurnFrame` (`Text`, `Thought`,
  `ToolCall`, `ToolCallUpdate`, `Status`). Keep delivery ordered and return a refusal if
  you can no longer accept frames.
- `SessionOptions::new(cwd)` defaults to `SessionProfile::Agentic`,
  `PermissionMode::DenyAll`, no timeout, model, resume token or MCP servers. Builder
  methods are `with_profile`, `with_resume` and `with_mcp_servers`, and the public
  struct fields are `permission_mode`, `cwd`, `timeout`, `model`, `resume` and
  `mcp_servers`. `model` is admitted on both `Agentic` and `StructuredShot`
  sessions (rejected with `INVALID_INPUT` on `PureReasoning`) and requires a driver
  with `supports_model_selection()` (`codex`, `omp-structured-shot`, `dsh`, and
  `claude`; `acp`, `omp-rpc`, and `pi-rpc` report `false` for `0.1.0`). Non-agentic
  profiles reject a non-default permission mode, a resume token, or MCP servers
  with `INVALID_INPUT`.
- `session.cancel().await` requests cooperative cancellation while a turn is active.
  `session.close().await` returns a `ReclaimProof` for the supervised process tree;
  inspect it instead of assuming cleanup succeeded.
- The example builds with the crate's dev-dependencies; in your own binary add
  `tokio = { version = "1", features = ["macros", "rt-multi-thread"] }`.

For `pure_reasoning`, use `SessionProfile::PureReasoning` with a runtime whose
verified binding owns `pure_reasoning` and whose driver is `omp-rpc`, and a
`TurnRequest::PureReasoning(PureReasoning::new(destination, prompt, schema)?)`.
For `structured_shot`, use `SessionProfile::StructuredShot` with a `codex` or
`omp-structured-shot` runtime binding owning `structured_shot` and
`TurnRequest::StructuredShot(StructuredShotTask { prompt, output_schema, deadline })`.
The task deadline is optional: `None` uses the session timeout when present and
otherwise runs without a deadline. Admission resolves the verified binding owning
the requested profile, the driver for that binding transport by `same_transport`,
and then checks that the driver's `supported_profiles()` contains the profile before
any spawn. `PureReasoning::required_capabilities()` returns only the core
`streaming` requirement; profile selection queries `supported_profiles()` (whose
PureReasoning derivation also requires `pure_reasoning_support().is_supported()`
and whose StructuredShot derivation requires
`structured_shot_support().is_supported()`). `AgentsHub::list_models(&handle)`
resolves only the verified host catalog binding, independently of the active
profile. The seal steps and refusal semantics of `Attestation::check_prelude` stay
intact. `omp-structured-shot` is `Supported` for schema-constrained output from
deterministic fixture evidence (with `--model` selection, a no-fallback overlay,
multi-`agent_end` retry recovery, `result.details` envelope unwrapping, and
sanitized stderr). Real-machine live verification passed for `omp`
(`list_models`, host-auth `pure_reasoning`, bare unwrapped `structured_shot`, and
`agentic` ACP within the `30s` session budget) and `dsh` (`agentic` `Official`
via `--dump-config`), with clean `ReclaimProof`s. `codex` `list_models` passed
(turns stalled past `60s` on this host after `thread/start` and `turn/start`
succeeded); `opencode` `list_models` passed (`opencode acp` requires provider
auth env vars not forwarded by `AcpDriver` for `0.1.0`); `kimi` `list_models`
passed (upstream `kimi 2.7.2` ACP returned `end_turn` with zero message chunks);
`claude` and `pi` are absent on this host (fixture-verified only). SDK
dependencies in
`crates/agents-hub/Cargo.toml` use SemVer caret ranges rather than exact `=` pins.
See [concepts and security](concepts-and-security.md) for the admission rules,
provider-scoped environment forwarding, and seal checks.

## Resume and MCP servers

An agentic session can ask its driver to resume a prior runtime-native session or
thread and attach validated MCP tool servers:

```rust
use agents_hub::{McpServer, McpTransport, SessionOptions, SessionProfile, validate_mcp_server};

let files = McpServer {
    name: "files".to_owned(),
    transport: McpTransport::Stdio {
        command: "mcp-server-files".to_owned(),
        args: vec!["--read-only".to_owned()],
        env_keys: vec!["MCP_WORKSPACE".to_owned()],
    },
};
validate_mcp_server(&files)?;

let options = SessionOptions::new(cwd)
    .with_profile(SessionProfile::Agentic)
    .with_resume(Some("runtime-session-or-thread-id".to_owned()))
    .with_mcp_servers(vec![
        files,
        McpServer {
            name: "docs".to_owned(),
            transport: McpTransport::Http {
                url: "http://127.0.0.1:8080/mcp".to_owned(),
            },
        },
    ]);
```

- `SessionOptions.resume` is a caller-supplied runtime-native session or thread id
  (for example an ACP session id, a codex thread id or a DSH session id). It is
  validated as 1 to 512 ASCII graphic bytes (`0x21..=0x7e`).
- `McpTransport` has three shapes: `Stdio { command, args, env_keys }`,
  `Http { url }` and `Sse { url }`. `env_keys` carries environment variable names
  only; the kernel reads values for those names from the hub process environment at
  spawn, skips missing names, and never puts values in specs, NSHM views, refusals,
  logs, caller inputs or child argv. `Http` and `Sse` are refused with `UNSUPPORTED` by drivers
  without that transport surface (codex supports stdio only; DSH supports no MCP).
- `validate_mcp_server(&server)` enforces the per-server rules below with
  `INVALID_INPUT`, and hub/driver admission validates the server list before any
  spawn: at most 16 servers with unique names matching
  `[a-z0-9][a-z0-9-_]*` up to 64 bytes; stdio `command` is a bare program name of at
  most 256 bytes with no `/`, not `.` or `..`, `args` is at most 64 entries of at
  most 4096 bytes without NUL bytes, and `env_keys` is at most 32
  `[A-Z_][A-Z0-9_]*` names of at most 128 bytes with no duplicates, no
  credential-shaped names and no reserved loader/host/fixture names; `http`/`sse`
  URLs are 1 to 2048 bytes, `http` or `https`, have a host and contain no
  whitespace, control characters, userinfo or fragment. Refusal messages name the
  server and never echo a rejected token, program, argument, env key or URL.
- Hub admission and direct driver opens run the same guard before any spawn:
  resume or MCP servers on a non-agentic profile, an invalid token or an invalid
  server list return `INVALID_INPUT`; a driver whose `support().resume` or
  `support().mcp_injection` is not `Supported` returns `UNSUPPORTED`.
  `SessionOptions.mcp_servers` carries the requested servers and leaves refusal to
  hub admission. Refusal chains never retain raw peer/SDK error values that could
  echo tokens or MCP config.
- Support levels and wire limits are listed in
  [supported harnesses](supported-harnesses.md#driver-capability-support-levels).
  `declared()` bools equal `support().to_capabilities()`. ACP resume and MCP are
  `supported`: the probe narrows only `resume` from the peer's `loadSession`
  advertisement (unadvertised/false → `protocol_unsupported`, not `unobserved`)
  and keeps `mcp_injection` `supported` from the ACP v1 mandatory stdio baseline;
  `mcpCapabilities` gates only HTTP/SSE transport at session mapping (stdio always
  allowed; an unadvertised `loadSession` or transport returns `UNSUPPORTED` before
  any session request; a `session/load` (resume) peer rejection maps to
  `CAPABILITY_UNPROVEN`, while a `session/new` rejection (including when it
  carries MCP servers) maps to the classified protocol refusal (`PROTOCOL_ERROR`
  or `CANCELLED`)). Codex
  resume and stdio MCP config are `supported`. Claude resume/MCP is fixture-only
  here because the `claude` binary is absent on this host; Claude writes its MCP
  config (including resolved `env_keys` values) to a 0600 private file in a 0700
  directory and passes only the `--mcp-config` file path, removing the file and
  directory on close, turn error or early/spawn failure, so values never appear in
  argv, specs, views or errors. DSH resume is
  `not_implemented` by the shipped driver (attempt-scoped storage cannot recall a
  prior session; refused `UNSUPPORTED` before spawn); DSH MCP is
  `protocol_unsupported`. `omp-rpc` resume/MCP are `not_implemented` by its sealed
  PureReasoning driver profile, and `pi-rpc` is `protocol_unsupported`; both refuse
  before spawning (the `pi` binary is absent on this host). `PureReasoningSupport`
  reports `zero_tool_seal` and `destination_attestation` as `supported` for
  `omp-rpc` and `protocol_unsupported` for every other built-in driver. Probes for
  claude, codex and DSH confirm only the handshake stack: claude/codex report
  resume/MCP as `unobserved` while declared support stays `supported`, and DSH
  reports its honest `not_implemented`/`protocol_unsupported` levels; for those
  handshake-derived
  probes `unobserved` means implemented/declared but not exercised by the
  handshake.

## Custom ACP agent

Register a custom ACP agent instead of editing the built-in manifest:

```rust
use agents_hub::{AcpAgentSpec, ClientInfo};

let handle = hub
    .register_acp_agent(
        AcpAgentSpec {
            id: "my-agent".to_owned(),
            program: "my-agent".to_owned(),
            argv: vec!["acp".to_owned()],
            client_info: Some(ClientInfo {
                name: "my-app".to_owned(),
                version: "0.1.0".to_owned(),
            }),
            env_keys: Vec::new(),
        },
        &env,
    )
    .await?;
```

`register_acp_agent` validates the specification, resolves `program` (a bare name) on
the login PATH, verifies executable trust, wraps the specification as one
`ProfileBinding { id: "acp", profiles: [SessionProfile::Agentic], transport: Acp {
args: spec.argv } }` with no catalog binding, and returns an opaque `RuntimeHandle`.
The id must not collide with a built-in entry or spelling. `env_keys` may forward
only validated host environment variable names; base allowlist names and
`FIXTURE_`/`LD_`/`DYLD_` prefixes are reserved.

## Run the repository example

From the repository root:

```sh
cargo run -p agents-hub --example discover_and_run --features all-drivers
```

When no supported harness is installed, the example prints the empty-install state
cleanly. See [supported harnesses](supported-harnesses.md) for the 26 built-in hosts,
capability support levels and verification tiers.
