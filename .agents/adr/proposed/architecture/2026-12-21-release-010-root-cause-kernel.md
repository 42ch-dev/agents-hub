# ADR: Pre-0.1.0 root-cause kernel contract: zero kernel credential handling, one turn deadline, explicit wire handling and an honest public API

Status: proposed — the decisions are locked by Owner ruling and recorded before the kernel cutover they govern; decision 1 is amended to Owner Ruling 1 Model 2 (OS parent-environment inheritance) and decision 9 adds the adopter-friction amendment, under Goal Contract r3; the record becomes implemented only once every criterion below is evidenced on the integrated kernel branch

Date: 2026-12-21

## Problem

The Owner's standing principle comes first: minimize third-party library
adopter friction — never burden integrators for internal ceremony or
speculative defensive rules. Every rule this contract keeps is one a real
failure forced; each one it drops had a local justification and cost an
adopter. Preparing the first stable release showed that the published contract
disagrees with what the kernel enforces, that six root causes keep re-opening
while each one is patched at a caller, and that the patches themselves charged
adopters:

1. **Adopter friction is the first cost to remove.** A third-party crate could
   not build a non-exhaustive request type, could discover a harness only
   through three to four isolated login shells, could not open a driver without
   naming a Cargo feature it had never heard of, lost model and tool payloads
   to a pattern filter that treated a path, a JSON escape or the text `api_key`
   as a failure, and read a login failure as a missing protocol. Each rule had
   a local justification; together they were ceremony the adopter paid for.
   Only the Owner's genuine hard invariants are kept (decision 9); every
   other rule here either is one of them or removes friction.
2. **The kernel is a credential intermediary.** `supervise/env.rs` maps a
   provider slug to `<PROVIDER>_API_KEY`, reads it from the hub process and
   forwards it to `dsh`, `omp-rpc` and `omp-structured-shot` children, with a
   `deepseek-official` alias and a `minimax-code-cn` fallback. Nothing proves
   the key is the host's own: a stale key reaches the child silently, and when
   no key arrives the failure surfaces later as a misleading upstream error
   (`omp-rpc` reports "no default model selected" for a login failure).
   Capability views claim `Supported` for auth-dependent profiles before
   anything has proven the host can authenticate. Scrubbing each child down
   to a non-secret allowlist is the same mapping by another name: the kernel
   still decides which names matter, a host that authenticates only from a
   variable the caller already exports (`pi`, `dsh` `deepseek-official`)
   refuses although the caller supplied valid auth, and the refusal surfaces
   as a generic protocol error — a live `pi` probe showed exactly that.
3. **Production drivers infer their environment.** `omp-rpc` and `dsh` derive a
   loopback mode from a base URL, rewrite `HOME` and synthesize a `models.yml`;
   `codex` gates fixture hooks on `debug_assertions`; the published NSHM crate
   ships a `fixture` feature, a latency binary and a scripted driver. A debug
   build and a release build of the same driver are not the same program.
4. **Two deadlines compete for one turn.** `SessionOptions.timeout` is enforced
   only by the hub wrapper, `StructuredShotTask.deadline` and NSHM
   `TurnRequestView.deadlineMs` form a second per-turn bound, three drivers keep
   private whole-turn budgets, and a one-hour cap is copied into six places. A
   45-second turn fails under a 120-second session timeout because a 30-second
   driver budget fires first.
5. **The wire contract is guessed.** The omp headless yield is unwrapped by
   object key count, so a caller schema with a `status` field can be misread;
   the `dsh` driver reads the prompt `message_id` and never uses it, settling
   turns through a 50 ms quiet-window heuristic.
6. **Binding arguments mean different things per driver.** `omp-structured-shot`
   lets a manifest replace its sealed flags, while `omp-rpc`, `dsh` and `claude`
   silently discard binding arguments.
7. **The public surface publishes its test seams.** `SessionBounds` and
   `AgenticSession` are enforced nowhere, `Sdk::OmpRpc` matches no manifest, a
   custom ACP `env_keys` list exists only to forward a test variable, failed
   turns are reported on two channels (`StopReason::Refused` or `Err(Refused)`
   depending on the driver), `ModelSelection.provider` is ignored by one driver
   and special-cased by another, the Workbench hardcodes which drivers accept a
   model, and the catalog CLI discards `ReclaimProof` on four paths.

The last six have each been patched at the caller before. Without a contract
the next contributor reintroduces the same bypass for the same local reason,
or adds the next defensive rule that becomes the next adopter trap.

## Proposal

**1. Zero kernel credential handling; the caller's environment reaches the
child; authentication is proven by the host alone.**
The kernel deletes `provider_api_key_env_name`, `append_provider_api_key_env`,
`append_provider_api_key_env_with`, the `deepseek-official` alias and the
`minimax-code-cn` fallback. A production driver child — open, probe, turn and
model listing alike — inherits the caller process environment unchanged: no
spawn calls `env_clear()` and no `ENV_ALLOWLIST` filters a name. That is
standard OS and shell inheritance, and it is the Owner's ruling for three
reasons: a harness behaves under `agents-hub` as it does under bash, a
third-party adopter needs no kernel change to use a new host or variable, and
a caller who wants isolation keeps one lever — the environment it launches
`agents-hub` with. The kernel never reads, parses, maps, selects, injects,
accepts (in DTOs and NSHM) or logs a secret value: it never reads a credential
file, never selects a key and never accepts one from a caller. A host's
authentication availability is evidenced only by a host-owned probe, handshake
or turn outcome: the harness process authenticates from its own stored
configuration or from the environment it inherited, and the kernel observes
the outcome. Reported per runtime, a dedicated `HostAuthStatus` (decision 9) is
`Unobserved` until a successful probe, handshake or turn, `Ready` after it and
`Unavailable` once authentication is proven to fail; the driver's protocol-level
`CapabilitySupport` declaration carries no auth and is unchanged. An
authentication failure — neither a stored login nor the caller environment
provides valid auth — returns one new stable code,
`Refusal::HostAuthUnavailable` (wire `HOST_AUTH_UNAVAILABLE`), with a constant
per-host message that names the
host's own login step or the caller environment. The message embeds nothing
from child stderr, argv, environment or paths; a driver may read child output
to classify a failure but copies none of it. This reverses the provider-scoped
key forwarding recorded in
`2026-12-21-host-auth-model-selection-and-caret-ranges.md`.

*Security disclosure.* `agents-hub` inherits the caller's process environment
on every driver spawn and does not isolate unrelated environment secrets from
the spawned agentic harnesses and tools: a child sees every variable the
caller holds, secrets included. In Native Shell apps this native child
inheritance is not filtered by the `nsh.json` JavaScript `process.env`
allowlist. Callers own process-environment hygiene, and a caller who wants
isolation controls the environment it launches `agents-hub` with. The crate
READMEs, the kernel spec, `docs/concepts-and-security.md` and the release
notes state this; the root-document rewrite belongs to the documentation
track (Track B), not to this kernel change.

*Pi RPC.* The Pi RPC driver is bound by the same rule and must classify a
`prompt` rejected for a missing login — the RPC `error` frame — as
`HOST_AUTH_UNAVAILABLE`, never as `PROTOCOL_ERROR`; must report
`HostAuthStatus::Unobserved` until its own probe, handshake or turn proves
otherwise, and record `Ready` like every other auth-dependent driver; and must
drain the child `stderr` it pipes, keeping only what classification needs and
copying nothing into a message. An undrained pipe can stall the child, and
that output is where the host's login hint appears. The real-binary
conformance run reports the `HostAuthStatus` and that refusal, so a tier-one
handshake pass is never read as an authenticated host.

**2. No production inference, no debug-only behavior; one non-published
development crate.** Production drivers will contain no loopback base-URL
inference, no isolated or rewritten `HOME`, no synthetic `models.yml` and no
`cfg(debug_assertions)` path — zero isolated-`HOME` branches, no exception;
`with_catalog_home`, the codex fixture hooks and every `AGENTS_HUB_LOOPBACK_*`
read are deleted from published code. Every production driver,
`omp-structured-shot` included, launches with the ambient host `HOME`, which
reaches it through the inherited caller environment, so the host authenticates
from its own stored configuration or from the caller's variables; the per-turn
`TurnGuard` of `omp-structured-shot` overrides no `HOME` and holds only the
config overlay, the schema file and a temporary working directory. The
isolation that remains is outside the production drivers: the explicit
isolation each test and loopback fixture applies to its own child, and the
isolated environment of a login-shell probe that is offered only on explicit
opt-in (decision 9) — discovery itself no longer isolates `HOME` by default.
No production driver selects between an isolated and an ambient environment.
Mock, scripted-latency, loopback and fixture-process behavior moves to one dedicated
`publish = false` crate under `crates/`. That crate reaches the kernel only
through extension points a consumer may also use — the `Driver` trait,
`AgentsHub::with_drivers`/`register_driver`, manifest `Entry` and
`VerifiedRuntime::verify` — plus one NSHM constructor argument that accepts
additional `Driver` implementations; the published NSHM crate gains no other
seam. Workbench development and test builds depend on that crate through their
manifests; a published package never does.

**3. `SessionOptions.timeout` is the sole overall turn deadline.**
`StructuredShotTask.deadline` and NSHM `TurnRequestView.deadlineMs` are deleted
together with their one-hour validation range. One kernel admission validator —
profile, permission mode, model, resume, MCP servers and timeout — will serve
the hub, NSHM and direct `Driver::open`; timeout validation and enforcement live
there, so a direct open rejects zero, accepts any positive value with no upper
cap (checked deadline arithmetic instead) and enforces the bound exactly once
without the hub re-wrapping. `Driver::open` is that validated entry and the
only public one (decision 9). Drivers delete their whole-turn budgets (the
`dsh` request budget, the Pi RPC and omp RPC result budgets) and keep
protocol-step budgets only: handshake, acknowledgement, cancel, reclaim and
close. No `3_600_000` literal remains. This reverses the per-turn deadline
portion of `2026-12-20-structured-shot-kernel.md`.

**4. Explicit wire handling; `omp-structured-shot` is Experimental.** The omp
headless yield is discriminated on the explicit outer `details.status` field of
the `yield` tool result. Only a terminal `success` that carries `details.data`
produces the payload: that `data` is returned verbatim and is never
re-classified — a `details.data` of `{"status":"approved"}` and a
`details.data` of `{"status":"success","data":1}` both remain whole data values,
unchanged — an inner `status` key is caller data, and `approved` is not an
outer yield status. An outer `success` without `data`, a non-terminal section
yield included, is a sanitized protocol refusal and cannot complete the turn,
as are `aborted`, a missing or malformed outer `status`, `isError: true`, and
exit `4` without a valid yield. Key count is never used. `dsh` captures
`SessionPromptResult.message_id`, ignores notifications until the matching
`agent/inbox/spliced` receipt arrives with that id, and only then accepts that
turn's events and root idle as completion; the 50 ms drain and the
`current_turn_evidence` heuristic are deleted. `omp-structured-shot` is labelled
Experimental in every kernel-owned surface (crate READMEs, kernel spec, binding
documentation). Experimental is a documentation label, not a support level:
`StructuredShotSupport` keeps reporting `Supported` for `output_schema`,
because the driver does implement it, and the label states that the yield
contract is fixture-proven until the separately authorized live run.

**5. Sealed launch arguments are composed once and treated as data.** Every
driver's launch command is `sealed_args ++ binding_extra_args`. Sealed flags
move out of manifest binding `args` into driver constants (the
`omp-structured-shot` headless flags, Pi RPC `--mode rpc --no-session`, `dsh`
`--profile sdk`, the omp RPC argv). Binding `args` become extra arguments:
opaque data passed through unparsed, never inspected for a URL or a mode, and
never able to reorder or replace a sealed flag. Admission rejects with
`INVALID_INPUT` any binding argument that names a sealed option, in both
`--flag value` and `--flag=value` form. Native-SDK drivers (`claude`, `codex`,
`dsh`) pass extras through the SDK's own argument passthrough where it exists
and reject a non-empty extra list where it does not — never silently ignore it.
ACP agents have no sealed flags, so their whole binding `args` list stays data.
One shared helper composes and validates for all drivers, and the kernel spec
matches it.

**6. No custom ACP `env_keys`; no published test seams.** A custom ACP agent
child is a production driver child and inherits the caller environment whole
(decision 1); the list that existed to add one named variable to it is
deleted: `AcpAgentSpec.env_keys`, `VerifiedRuntime.env_keys`, the launch-time
env parameter, the production allowlist entry `AGENTS_HUB_TEST_FORWARD`, the
`debug_assertions`-gated fixture allowlist and its `FIXTURE_*` entries. The
MCP stdio `env_keys` contract stays: it is caller-named, never
provider-inferred, name-only and never logged, and rejects reserved names;
since decision 9 it no longer refuses a credential-shaped one. Also removed
from published packages: the NSHM `fixture` feature, `nshm-latency-fixture`
binary, `ScriptedDriver`, the magic `"latency"` profile and `rpc_writes`;
`CatalogSource::{Fixture, DshDriverProfile}`;
`readonly_reason::FIXTURE_MANAGED_DESTINATION`; `RpcWriteObservation` and
`RpcWriteView`; the `dsh_monotonic_ns` re-export; and `DshTimeouts.admission`.
Fixture scenarios reach test peers through files, the working directory or the
development crate. This reverses the `env_keys` portion of
`2026-12-18-custom-acp-agent-registration.md`.

**7. The public API is tightened and honest.**

- *Evolving types are non-exhaustive.* Every public enum and every public struct
  whose fields may grow, in `agents-hub` and `agents-hub-nshm`, will carry
  `#[non_exhaustive]`; every non-exhaustive input or extension struct provides
  `::new()` and complete `with_*()` builders, or stays a constructible
  plain-data struct (decision 9). Items that exist only for tests become
  `pub(crate)` instead of being annotated.
- *Internals are crate-private.* `supervise`, `discovery` and `catalog`
  internals become `pub(crate)`. The public subset of `supervise` is
  `ReclaimProof` and the proof enums a session close returns; discovery keeps
  one minimal documented contract; the four `safe_catalog_*` helpers NSHM calls
  are replaced by one documented catalog validation boundary rather than left
  public or duplicated. Tests that needed those internals move into the
  kernel's own `#[cfg(test)]` modules or are rewritten against the public
  contract.
- *Unenforced contracts are deleted.* `SessionBounds`, `AgenticSession` and
  `Sdk::OmpRpc` are removed; `DriverId::OmpRpc` and `Transport::Rpc` stay.
- *One failed-turn channel.* A failed turn is `Result::Err(Refused)`.
  `StopReason::Refused` is deleted; `TurnOutcome` carries only `EndTurn`,
  `MaxTurns` and `Cancelled`. NSHM projects it as a rejected promise, never as
  `stop: "refused"`.
- *Unified provider semantics.* `ModelSelection.provider` is an optional exact
  provider identifier as listed by the runtime's own catalog; `None` means the
  runtime default. The synthetic `"codex"` provider is removed. One shared
  admission rule rejects `provider: Some(_)` on any driver whose protocol cannot
  carry it, instead of ignoring it, and keeps rejecting `model` where
  `supports_model_selection()` is false.
- *Model selection is a binding capability.* `ProfileBindingAdaptation` and the
  NSHM `ProfileBindingView` carry `supports_model_selection`, projected from
  the driver; the Workbench reads that flag and its hardcoded driver set is
  deleted.
- *`ReclaimProof` is preserved.* Every close, cancel, timeout and reclaim path
  evaluates the proof through the shared lifecycle helper, including the four
  catalog CLI paths that today discard it; a primary error and a failed proof
  are both reported. A `Drop` safety net kills a tree no path reclaimed
  (decision 9); it reports nothing and replaces no proof.

**8. Packaging follows the API.** The kernel work owns
`crates/agents-hub/NOTICE` and `crates/agents-hub-nshm/NOTICE`; both will stay
byte-identical to the root `NOTICE`. Both published manifests will declare
docs.rs metadata — all features, with `docsrs` set as a rustdoc cfg — and each
crate root will enable `doc(cfg)` under that cfg only, so every feature-gated
public item is labelled on docs.rs while stable local rustdoc still builds.

**9. Adopter friction leaves the public surface.** The Owner's amendment for
this release is normative here. Each item keeps the hard invariants — opaque
`RuntimeHandle`, zero PTY, a closed `PermissionMode` with no JS permission
callback, the `PureReasoning` 8-step prelude seal and `@` escaping, explicit
`close().await -> ReclaimProof` as the primary reclaim contract, world-writable
binary rejection and the shebang recursion limit, zero kernel secret handling,
one `SessionOptions.timeout` authority and one failure channel — and removes a
rule that charged an adopter without protecting one.

- *Payloads pass through faithfully.* The NSHM event bridge separates opaque
  kernel metadata from model and tool payload content. It no longer replaces
  a `Text`, `Thought` or `StructuredShot` frame with `status: "failed"`
  because the content holds a home- or temp-directory path, a valid JSON
  escape such as `\\`, the text `api_key`, a `pid:` key or more than 64 KB;
  the `StructuredShot` single-frame cap is raised or lifted. An MCP tool name
  is validated by character set and passed verbatim, never collapsed to
  `"tool"`, and `path`, `cwd` and `command` stay in tool input payloads.
- *Discovery scans `PATH` in Rust.* Discovery spawns no login shell by
  default. It scans the caller process `PATH` — or `ProbeEnv.env["PATH"]`
  when one is supplied — in pure Rust, applies a cross-platform
  `PathEnrichment` whose `/usr/local/bin` and `/usr/local/sbin` entries now
  serve Linux as well as macOS, and keeps file-level trust-chain
  verification of every candidate. A login-shell probe may remain only as an
  explicit opt-in, isolated and with the `fish` `set -gx PATH` syntax fixed.
  This supersedes the earlier permission for a default `HOME` isolation in
  `discovery/probe.rs`.
- *Non-exhaustive inputs stay constructible.* Every public input or extension
  struct that carries `#[non_exhaustive]` — `StructuredShotTask`,
  `ModelSelection`, `Destination`, `AcpAgentSpec`, `ClientInfo`, `McpServer`,
  `ProbeEnv`, `SessionOptions`, `ProbeReport`, `Entry`, `ProfileBinding`,
  `CatalogBinding` — provides `::new()` and a complete chain of `with_*()`
  builders, or stays a plain-data struct an external crate builds with a
  struct literal. An external crate can construct every core request type
  and implement a custom `Driver` and `Manifest`.
- *MSRVs are decoupled.* `agents-hub` declares the lowest MSRV its own
  dependency tree needs, measured with a real toolchain, in
  `crates/agents-hub/Cargo.toml#rust-version`; `agents-hub-nshm` and every
  member that needs `nsh-core` keep the MSRV `nsh-core` requires in their own
  `rust-version`. The pure-Rust kernel is no longer dragged to the Native
  Shell floor.
- *Drivers work out of the box.* `agents-hub-nshm` gains `all-drivers`,
  matching `agents-hub`. The `agents-hub` `default` feature becomes a working
  driver set, `["all-drivers"]`; `default-features = false` stays the slim
  build. A missing-driver `UNSUPPORTED` refusal names the Cargo feature that
  supplies the driver. The Workbench manifest, the examples and the crate
  READMEs match.
- *`Drop` backs the explicit close.* `close().await -> ReclaimProof` stays
  the primary reclaim contract. `ProcessTree` and `TreeGuard` also implement
  `Drop`: a tree not yet reclaimed gets `killpg(pgid, SIGKILL)` or the
  platform equivalent, so an early `?` return, a cancellation, a panic or a
  JS `using` / `dispose()` path leaves no orphaned `setsid()` tree.
- *`parseRefusal` never throws on an unknown.* `AgentsHub.parseRefusal`
  decodes its `unknown` input at run time: a plain JS `Error`, a `TypeError`,
  `null` or an object without string `code` and `message` returns
  `Ok(None)` — `null` — not a `TypeError`.
- *The write-only acknowledgement goes.* `AgentsHub.ack(seq)` and the
  never-read, never-bounded `acked` map are test artifacts on a public
  surface; both are deleted with every `ack()` call in the Workbench, the
  examples and the tests.
- *Host auth has its own status.* `CapabilitySupport::ProtocolUnsupported`
  never means "not logged in". A dedicated public
  `HostAuthStatus::{Unobserved, Ready, Unavailable}` — NSHM `"unobserved" |
  "ready" | "unavailable"` — carries what decision 1 proves, with a public
  query method. The NSHM capability queries converge into one
  `inspectProfile(runtime, profile)`, or an equivalent single-source
  `ProfileBindingView` carrying `supportsModelSelection` and `hostAuth`, and
  the Workbench drops its multi-call `try/catch` fallback glue.
- *Hello world is short.* `ProbeEnv::current()` and `hub.discover_default()`
  replace the hand-written uid lookup; `FrameSink` is implemented for
  closures, `()` and `Vec`; `open_session` defaults to `hub.cwd()` instead of
  ignoring `with_cwd()`. In NSHM `onFrame` is optional on
  `session.turn(request, onFrame?)`, an omitted `request.profile` means the
  session's bound profile, the TypeScript bindings keep their union types (a
  `SessionProfileView`, not a raw `string`) and `TurnOutcomeView.usage` is
  exposed; a `runOnce` helper is permitted, not required.
- *`PermissionMode::Default`.* A new variant, NSHM `"default"`, defers to the
  host's own permission behavior and every driver accepts it. The trap it
  removes: a driver without permission routing silently ignored `DenyAll` yet
  rejected `AllowAll`.
- *Model 2 follows through.* `McpTransport::Stdio.env_keys` no longer refuses
  a credential-shaped name such as `TOKEN` or `API_KEY`: the contract stays
  name-only — the kernel checks the names and never inspects or logs a value
  — and reserved names stay refused. An explicit absolute path that passes
  trust-chain verification is accepted by `valid_program`, `AcpAgentSpec` and
  `McpTransport::Stdio`. Shebang parsing trims `\r` on CRLF lines, and a
  group-writable `0o020` binary on a Linux user-private-group setup is no
  longer mistaken for a world-writable `0o002` one, which stays a hard
  rejection.
- *`PureReasoning` loses its hidden traps.* `PureReasoning::new` accepts a
  plain-text prompt when the 8-step prelude seal has no hard JSON dependency;
  `@` escaping and the seal are unchanged. `Destination::from_model_info`
  exists. `safe_catalog_base_url` keeps a valid gateway path and query
  instead of dropping them silently. `omp-rpc` has a prompt-free auth probe,
  so `probe_for(PureReasoning)` no longer fails unconditionally with
  `CONSENT_MISSING`.
- *No public "do not call".* The public `Driver` trait exposes no `open_raw`;
  admission wraps an internal entry point or an explicit `open_bounded`
  helper. The Workbench passes `timeoutMs` explicitly on
  `openSession({ timeoutMs })`, so its `structured_shot` turns stay bounded
  now that `deadlineMs` is gone.

Deferred, not in this contract: a standalone published NSHM testing crate
(`agents-hub-nshm-testing`) is deferred past this release and is not added;
the documentation track notes it as planned work.

**Pre-0.1.0 breaking changes this contract carries.** The release notes'
breaking-change section names:

- Driver children inherit the whole caller process environment. Versus the
  previous alpha pre-release, which scrubbed every driver child to a
  non-secret allowlist (`env_clear()` plus `ENV_ALLOWLIST`), a variable the
  caller exports now reaches the child — secrets of unrelated tools included.
  Callers own process-environment hygiene; the crate READMEs, the kernel spec
  and `docs/concepts-and-security.md` disclose it.
- `StructuredShotTask.deadline`, NSHM `TurnRequestView.deadlineMs` and the
  `1..=3_600_000` range; a direct `Driver::open` now validates and enforces
  `timeout` instead of ignoring it.
- Whole-turn driver budgets (`dsh`, Pi RPC, omp RPC): turns longer than the old
  budget complete under the caller's `timeout`.
- `StopReason::Refused` and the NSHM `stop: "refused"` branch, replaced by the
  rejection channel; the additive code `HOST_AUTH_UNAVAILABLE`.
- Host auth is reported per runtime through the dedicated `HostAuthStatus` —
  `Unobserved` before any probe, handshake or turn, `Ready` after one — instead
  of a static `Supported` on an auth-dependent capability, in the kernel and in
  the NSHM views with parity.
- Provider aliases, the `minimax-code-cn` fallback and all kernel key
  forwarding. A `dsh` provider that authenticates from an environment key,
  `deepseek-official` included, and `pi` work whenever the caller's
  environment or the host's stored login provides auth.
- Pi RPC: a missing host login is `HOST_AUTH_UNAVAILABLE`, not
  `PROTOCOL_ERROR`; its `HostAuthStatus` is reported per runtime and moves to
  `Ready` after a successful turn; the child `stderr` is drained.
- Status-less omp yield details no longer pass through; a `dsh` turn without a
  matching receipt no longer completes.
- Binding `args` that carry sealed flags, and manifests relying on extras
  being ignored; a binding argument naming a sealed option is refused.
- `SessionBounds`, `AgenticSession`, `Sdk::OmpRpc`.
- `CatalogSource::{Fixture, DshDriverProfile}` and with them the `dsh` catalog
  source (`list_models` returns `UNSUPPORTED` until a real source exists).
- `AcpAgentSpec.env_keys`, `VerifiedRuntime.env_keys`, the launch-time env
  parameter and the NSHM `env_keys` view fields.
- The NSHM `fixture` feature, `nshm-latency-fixture`, `ScriptedDriver`, the
  `"latency"` profile and `rpc_writes`; `RpcWriteObservation` and
  `RpcWriteView`;
  `dsh_monotonic_ns`; `with_catalog_home`; `DshTimeouts.admission`;
  `readonly_reason::FIXTURE_MANAGED_DESTINATION`; the `AGENTS_HUB_LOOPBACK_*`
  inputs.
- The synthetic `"codex"` provider, and silent provider ignore on `claude`.
- `#[non_exhaustive]` on the evolving public types (external struct literals
  and exhaustive matches), each non-exhaustive input gaining `::new()` and
  `with_*()` builders, and every item moved to `pub(crate)`.
- Discovery no longer spawns login shells by default: `PATH` is scanned in
  Rust with cross-platform enrichment, and a login-shell probe is opt-in.
- `agents-hub` declares its own lowest MSRV, below `agents-hub-nshm`'s;
  `default` now enables `all-drivers`, and `agents-hub-nshm` gains
  `all-drivers`.
- `PermissionMode::Default` (NSHM `"default"`), additive and accepted by every
  driver.
- `HostAuthStatus` replaces auth carried on `CapabilitySupport`; the NSHM
  capability queries converge into `inspectProfile`; `AgentsHub.ack` is
  removed; `parseRefusal` returns `null` for anything that is not a refusal.
- No public `open_raw` remains on `Driver`.
- MCP `env_keys` accepts credential-shaped names.
- Documentation: the crate READMEs, the kernel spec and
  `docs/concepts-and-security.md` now state the caller-environment inheritance
  and its security disclosure, including that a Native Shell native child is
  not filtered by the `nsh.json` JavaScript `process.env` allowlist, and the
  kernel-owned pages correct the notes that call `pi` absent on this host.
  The kernel change writes the READMEs and the spec; the root document is
  rewritten by the documentation track (Track B).

## Alternatives considered

**1. Credential handling.**
*Scrub every driver child to a non-secret allowlist (`env_clear()` plus
`ENV_ALLOWLIST`), the first form of this decision.* It removes the forwarded
key but keeps the kernel deciding which environment names matter, it breaks
every host that authenticates from a variable the caller already exports — a
live `pi` run failed exactly this way — and each such host then needs its own
allowlist entry, a provider mapping again. The Owner replaced it with OS
parent-environment inheritance: it is what a shell already gives a caller, it
charges a third-party adopter no kernel change for a new host or variable,
and a caller who wants isolation controls the environment it launches the
library with. The disclosure cost is accepted in exchange. *Keep forwarding
one matched key but validate it first.* Validating means reading it, which is
the credential handling the ruling removes; a validated wrong key still
reaches the child. *Read the host's stored credential file to predict
availability.* Credential inspection by another name, and it couples the kernel
to every host's storage format. *Reuse `CAPABILITY_UNPROVEN` or `PROBE_FAILED`
for the auth refusal.* Both avoid a new code, but neither tells the caller to
configure the host, and `PROBE_FAILED` is the code that today hides a login
failure behind a default-model message. A dedicated code costs one wire literal
and one NSHM parity entry on an already non-exhaustive enum.

**2. Development mechanism.**
*An off-by-default Cargo feature on the published crate.* Ruled out: a feature
is part of the published contract, and all-features builds, docs and clippy
would keep carrying it. *`cfg(debug_assertions)`.* Ruled out: a debug build
would stop being the release program. *`#[cfg(test)]` only.* Covers unit tests
inside the kernel but cannot reach integration tests in other crates or the
Workbench. *Absorb the behavior into `agents-hub-loopback` or
`agents-hub-fixtures`.* Both already exist unpublished, but the former tests
real binaries against a loopback endpoint and the latter builds fixture peer
processes; giving either one the NSHM dev backend couples unrelated consumers
and the `real-binaries` feature to Workbench builds. *A separate NSHM module
that reimplements the JS surface for the Workbench.* Rejected because the
surface would drift from the published one.

**3. Deadline authority.**
*Keep `StructuredShotTask.deadline` as a per-turn bound under the session
timeout.* Two bounds for one turn keep the "which one fired" ambiguity and the
duplicated cap; a caller who needs a shorter turn opens a session with a
shorter timeout. *Keep driver whole-turn budgets as a safety net.* A net
stricter than the caller's bound is the bug, not a safety net; protocol-step
budgets already bound each wait. *Keep a large upper cap.* Any cap is a policy
the caller did not ask for; checked arithmetic prevents the panic the cap
guarded against.

**4. Wire contract.**
*Infer the envelope from key count with more cases.* Every new case is another
schema shape the heuristic misreads; `details.status` is the documented
discriminant. *Pass every `details` through verbatim.* Passes aborted and error
yields to the caller as if they were results. *Treat status-less details as
success for compatibility.* Only the current fixture exercises it, with a
non-real `status: "error"`; changing the fixture is cheaper than keeping a
branch no real host uses. *Keep the quiet-window correlation for `dsh`.* A quiet
window is a race: a slow host loses events, a chatty one delays completion; the
SDK documents the receipt. *Add an `Experimental` support level.* A support
level gates admission; the binding should stay admissible and be labelled, not
be refused.

**5. Sealed arguments.**
*Let binding `args` replace sealed flags (today's `omp-structured-shot`).* A
manifest can turn a sealed headless run into an interactive one; the seal is
not a seal. *Ignore binding `args` everywhere (today's `omp-rpc`, `dsh`,
`claude`).* Silent ignore makes a manifest lie. *Put extras before sealed args
so sealed flags win on conflict.* Position does not remove the conflict; some
CLIs take the last occurrence, some the first. Rejecting the collision is the
only behavior that is identical across drivers and SDKs.

**6. Test seams.**
*Keep ACP `env_keys` with the test name removed.* The only name it ever
forwarded was a test variable, and once the child inherits the caller
environment whole there is nothing left for a name-and-forward list to add; a
contract with no consumer is surface to maintain. *Also remove MCP
`env_keys`.* Not ruled on: MCP stdio servers are the caller's own tools whose
variables the caller names explicitly, and the contract stays; decision 9
lifts only its credential-name refusal.
*Keep `CatalogSource::DshDriverProfile` with a real implementation.* No
production source exists for it, so the variant promises a capability that
nothing provides.

**7. Public API.**
*Report failed turns as `Ok(TurnOutcome { stop: Refused })` and convert the
four `Err` drivers.* Touches more production paths and still leaves callers
inspecting both `Result` and `stop`. *Keep both channels and document which
failure goes where.* Ruled out: the ruling asks for one. *Enforce
`SessionBounds` instead of deleting it.* `max_turns`, `idle` and `working_set`
describe a resident-session model no open path implements; enforcing it would
invent behavior nobody requested. *Keep the Workbench driver set in sync by
hand.* It already omits two drivers that accept a model. *Let `claude` keep
ignoring `provider`.* A silently ignored selection is a wrong model with no
error. *Leave `supervise` and `discovery` public as a documented test API.* That
turns process-tree internals into a permanent public contract; relocating the
tests is the smaller long-term cost.

**8. Adopter friction.**
*Keep the default login-shell probe and only fix its `fish` syntax.* Three to
four isolated shells per discovery remain a cost every adopter pays for a
`PATH` a Rust scan reads directly; the probe becomes opt-in for the shells
that need it. *Keep refusing credential-shaped MCP `env_keys` names.* Under
decision 1 the same variable reaches a driver child untouched, so the refusal
only broke an MCP server that needs it; name-only handling and the never-log
rule are the real invariant. *Keep `open_raw` public behind a "do not call"
note.* A documented hazard on a public trait is still a public contract to
keep. *Report host auth through `CapabilitySupport`.* One enum would answer
two questions — does the protocol carry it, and is the host logged in — which
is how `ProtocolUnsupported` came to hide a login failure. *Keep the payload
pattern filter and add exceptions.* Every exception is another silent
failure waiting for a payload nobody predicted; the caller's data is the
caller's. *Let the Workbench inherit a default now that `deadlineMs` is
gone.* A silently unbounded structured shot is the deadline bug again; the
caller states its bound. *Publish the NSHM testing crate now.* Deferred by
the Owner past this release: a third published crate to support before its
consumers exist.

## Acceptance criteria

- **Kernel credential handling.** A source scan of `crates/agents-hub/src` and
  `crates/agents-hub-nshm/src` finds no provider key env name, alias or
  fallback, and no path that reads, parses, maps, injects, accepts or logs a
  secret value. A variable set only in the caller environment is never
  inspected: no refusal message, log line or NSHM view carries an environment
  value.
- **Caller-environment inheritance.** No production driver spawn — `dsh`,
  `pi-rpc`, `omp-rpc`, `omp-structured-shot`, `codex`, `claude`, ACP and model
  listing — calls `env_clear()` or filters names through `ENV_ALLOWLIST`; a
  variable set only in the parent environment, a decoy provider key included,
  reaches every child unchanged. The test and loopback fixtures keep their
  explicit isolation, and so does an opt-in login-shell probe.
- **Host-auth proof and refusal.** With neither a stored host credential nor
  a caller environment that provides auth, the probe, handshake or turn
  returns `HOST_AUTH_UNAVAILABLE` with the same message on every run, naming
  host login or caller environment, and with no secret value, environment
  value or path; the runtime's `HostAuthStatus` is `unobserved` before any
  evidence, `ready` after a successful probe, handshake or turn and
  `unavailable` after a proven authentication failure. A Pi RPC `prompt`
  rejected for a missing login returns that code, never `PROTOCOL_ERROR`; a
  successful Pi RPC turn moves its `HostAuthStatus` to `ready`; a Pi child
  that writes more than a pipe buffer to `stderr` never stalls; and the
  real-binary conformance run reports the `HostAuthStatus` and that refusal
  for a `pi` entry without credentials, instead of a bare tier-one handshake
  pass.
- **Disclosure.** The crate READMEs, the kernel spec,
  `docs/concepts-and-security.md` and the release notes state that driver
  children inherit the caller environment, that unrelated environment secrets
  are not isolated from spawned harnesses, that a Native Shell native child
  is not filtered by the `nsh.json` JavaScript `process.env` allowlist, and
  that callers own process-environment hygiene. The kernel change is held to
  the READMEs and the spec; the root document and the release notes are
  rewritten by the documentation track (Track B).
- **No inference.** Production drivers contain no loopback URL, isolated or
  rewritten `HOME`, synthetic `models.yml` or `debug_assertions` branch;
  `omp-structured-shot` launches with the ambient host `HOME` reaching it
  through the inherited caller environment, and its `TurnGuard` holds no
  `HOME`; no published crate isolates `HOME` by default — an opt-in
  login-shell probe is the only isolated `HOME`, and only when the caller
  asks for it. Per-feature builds of both published crates are
  warning-free; `cargo package --list` for both contains no fixture, latency
  or mock artifact; the Workbench Mock mode runs on the development crate
  alone.
- **Payloads.** A `Text`, `Thought` or `StructuredShot` frame carrying a
  home- or temp-directory path, `\\`, the text `api_key`, a `pid:` key or
  more than 64 KB of JSON reaches the JS caller unchanged; a custom MCP tool
  name arrives verbatim; `path`, `cwd` and `command` stay in tool input.
  Each former silent failure has a fixture case.
- **Discovery.** With no opt-in, discovery spawns no shell: it finds a
  harness on the caller `PATH`, on `ProbeEnv.env["PATH"]`, and in
  `/usr/local/bin` and `/usr/local/sbin` on Linux and macOS, and still
  verifies the trust chain of each file. The opt-in login-shell probe runs
  with an isolated environment and a working `fish` invocation.
- **Constructibility.** Every struct named in decision 9 is built from an
  external test crate through `::new()` and `with_*()`, or as a plain-data
  literal; a custom `Driver` and `Manifest` compile outside the workspace.
- **MSRV and features.** `agents-hub` builds on the MSRV it declares and
  `agents-hub-nshm` on its own; `all-drivers` exists on both; a default
  build opens a driver; a missing-driver refusal names the feature.
- **Reclaim.** Dropping an unreclaimed `ProcessTree` / `TreeGuard` leaves no
  survivor in the process group for each of early return, cancellation, panic
  and JS `using` / `dispose()`; explicit `close().await` still returns the
  `ReclaimProof`.
- **NSHM API.** `parseRefusal` returns `null` for a plain `Error`, a
  `TypeError`, `null` and an object without string `code` and `message`;
  `ack` and `acked` are absent; `HostAuthStatus` is reported per runtime with
  NSHM parity; one `inspectProfile` call supplies what the Workbench
  previously assembled from six.
- **Conveniences and traps.** `ProbeEnv::current()`, `discover_default()`,
  the `FrameSink` impls for closures, `()` and `Vec`, and the `hub.cwd()`
  default exist; `onFrame` is optional and an omitted profile means the
  bound one; `PermissionMode::Default` is admitted on every driver; a
  credential-shaped MCP `env_keys` name forwards by name and is never
  logged; a verified absolute path, a CRLF shebang and a `0o020` binary are
  accepted while `0o002` is rejected; `PureReasoning::new` accepts plain
  text; `Destination::from_model_info` exists; a gateway URL with a path and
  a query survives `safe_catalog_base_url`; `probe_for(PureReasoning)` on
  `omp-rpc` reaches an auth verdict; no public `open_raw` remains; the
  Workbench passes `timeoutMs`. No NSHM testing crate is published.
- **Sole deadline.** Neither deadline field compiles. Each of `dsh`, Pi RPC,
  omp RPC and ACP completes a 45-second turn under a 120-second `timeout`; a
  shorter timeout returns `TIMEOUT` with a clean `ReclaimProof`. A direct
  `Driver::open` rejects zero, accepts a value above the former one-hour cap and
  enforces it. No hardcoded one-hour literal remains.
- **Wire.** Only a terminal success yield carrying `details.data` produces the
  payload: a `details.data` of `{"status":"approved"}` and a `details.data` of
  `{"status":"success","data":1}` are each returned verbatim and never
  re-classified, as is a success with extra siblings; `approved` is never read
  as an outer yield status. An outer success without `data`, a non-terminal
  section yield included, returns a sanitized protocol refusal and completes
  no turn; so do aborted, `isError: true`, malformed and exit-4 cases. `dsh`
  completes no turn without a matching receipt and ignores prior-turn and
  delayed events; no quiet-window constant remains. `omp-structured-shot` is
  Experimental in every kernel-owned surface.
- **Sealed arguments.** For every driver, a binding argument that redefines a
  sealed option is refused with `INVALID_INPUT`, sealed args keep their order,
  a binding extra reaches the child unchanged on every driver that accepts
  extras, and no driver ignores one. The kernel spec matches.
- **Public API.** `SessionBounds`, `AgenticSession`, `Sdk::OmpRpc`,
  `StopReason::Refused`, custom ACP `env_keys`,
  `CatalogSource::{Fixture, DshDriverProfile}`, `RpcWriteObservation`,
  `dsh_monotonic_ns`, `with_catalog_home`, `DshTimeouts.admission` and the NSHM
  fixture surface no longer exist. Every evolving public type is
  non-exhaustive; `supervise`, `discovery` and `catalog` expose only the
  documented subset. A failed turn is `Err` on every driver. `provider:
  Some(_)` is refused on a driver that cannot carry it. The Workbench offers
  model selection exactly when the binding view says so. Every catalog CLI path
  returns a `ReclaimProof` or reports its loss, and `ReclaimProof` is preserved
  on every close, cancel and timeout path.
- **Packaging.** The two crate `NOTICE` files are byte-identical to the root
  `NOTICE`; both published manifests declare docs.rs metadata with all features
  and the `docsrs` cfg; feature-gated public items carry `doc(cfg)` under that
  cfg; rustdoc with warnings denied passes for the workspace and for both
  crates under the `docsrs` cfg.

Installed-host behavior is not a criterion here: the separately authorized
live run owns that evidence, including honest refusals and absent hosts, and
states for each host whether the caller environment or a stored login
provided the authentication — without a secret value or the name of an
unrelated key.

## Risks

- **Driver children inherit every caller environment variable.** A spawned
  harness, and every tool it runs, sees unrelated secrets the caller holds;
  in Native Shell apps the `nsh.json` JavaScript `process.env` allowlist does
  not filter what a native child inherits. Callers own process-environment
  hygiene; the READMEs, the kernel spec, `docs/concepts-and-security.md` and
  the release notes say so. This is the accepted cost of keeping the kernel
  out of credential handling.
- **Two auth sources can be present and disagree.** When the caller exports a
  key and the host also stores a login, the host decides which one it uses;
  the kernel observes only the outcome, so the refusal names both sources
  instead of guessing the one that failed.
- **Auth classification depends on host behavior.** A host that changes its
  login-failure exit or output could be misclassified as a generic protocol
  error — the Pi RPC driver did exactly that before this amendment.
  Classification lives in one place per driver, is covered by fixture cases
  per host, and never widens into handling a key. A piped child `stderr`
  that nobody drains can stall the child, so every driver that pipes it
  drains it.
- **`HostAuthStatus::Unobserved` pre-evidence can be read as unsupported.**
  It is a per-runtime state before any probe, handshake or turn; the
  protocol-level `CapabilitySupport` declaration and `supported_profiles()`
  are unchanged, and a dedicated status instead of an overloaded capability
  level is what makes the difference readable.
- **DSH receipt correlation depends on the installed SDK.** If the installed
  `dsh` does not emit `agent/inbox/spliced`, every turn would time out; that is
  a blocker to escalate, not a reason to restore the heuristic.
- **Removing whole-turn budgets exposes a hung host.** A driver that never
  answers now relies on the caller's `timeout`; a session opened without one
  runs unbounded by the caller's own choice. Protocol-step budgets still bound
  each individual wait.
- **The development crate is a new moving part.** Workbench builds, the latency
  tests and the loopback suites must all migrate to it before the published
  seams are deleted, so there is no window where the Workbench has no Mock
  backend.
- **The breaking surface is wide.** External struct literals, exhaustive
  matches, manifests with sealed flags in binding `args` and callers of the
  synthetic `"codex"` provider all break. Every item is listed above for the
  release notes; pre-release, no shim is added.
- **Moving internals to `pub(crate)` relocates tests.** Conformance, fixture and
  loopback suites that reached into `supervise` and `discovery` are rewritten
  against the public contract or moved into the kernel; this is the cost of not
  publishing test API.
- **Root documentation drifts until the documentation track rewrites it.** Only
  directly coupled specs and crate READMEs change here, enough to keep the
  drift guard green; the caller-environment disclosure owed to
  `docs/concepts-and-security.md` and the release notes lands with that
  rewrite (Track B), after the kernel change.
- **Rust `PATH` scanning sees a different `PATH` than a login shell.** A
  harness installed only by a shell profile's own lines, not on the caller's
  inherited `PATH`, is no longer found by default; the opt-in login-shell
  probe is the recovery, and the trust chain is still verified per file.
- **Two MSRVs are two toolchains to test.** A dependency bump that raises the
  kernel floor must be caught by the kernel's own MSRV job, not the NSHM one;
  the CI matrix is the documentation track's.
- **Default features grow the default build.** `all-drivers` as the default
  pulls every driver's SDK into a default build; `default-features = false`
  stays the slim path and the refusal names the feature to add back.
- **`Drop` can only kill, not prove.** A `Drop` reclaim reports nothing; the
  `ReclaimProof` still comes only from the explicit close, which stays the
  primary contract.
- **Payload pass-through forwards what the model says.** The NSHM bridge no
  longer filters content by pattern, so a secret a model echoes reaches the
  caller; it is the caller's data and the caller's hygiene, as in decision 1.
- **Fixture evidence is not live evidence.** Nothing above claims an
  authenticated live turn; `Supported` keeps meaning "the driver implements the
  protocol", and the Experimental label says so.
