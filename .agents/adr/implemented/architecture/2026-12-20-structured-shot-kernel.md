# ADR: StructuredShot kernel contract and isolated omp headless binding

Status: implemented — StructuredShot is the single structured-execution profile, `SessionOptions.timeout` is the sole overall turn bound, and omp uses a headless binding over the ambient host `HOME` with an Experimental explicit yield contract

Date: 2026-12-20

Supersedes: the OneShot naming and support-deadline portions of `2026-12-19-profile-scoped-capabilities.md` and `2026-12-20-multi-profile-host-bindings.md`; the OneShot naming and deadline-as-profile-gate portions of `2026-12-18-closed-permission-mode-and-symmetric-sessions.md`; and the OneShot parser/support vocabulary portions of `2026-12-18-public-docs-ssot-drift-guard.md`. Their historical bodies remain unchanged.


## Problem

The structured-execution profile was named `OneShot`, and its support metadata
claimed that both `output_schema` and `deadline` were driver capabilities. The
implemented contract needed a name that describes the structured result rather
than the number of turns, and a deadline is a caller-selected bound around one
turn, not something a protocol either supports or lacks. Keeping deadline in
`OneShotSupport` made optional deadlines look mandatory and forced every driver
to claim a second support level unrelated to schema-constrained output.

`omp` also exposed a usable headless JSON mode but had no kernel binding for it.
Reusing the ACP or RPC drivers would either import the wrong session semantics or
weaken the existing PureReasoning seal. A structured turn needs one fresh process,
a private schema and overlay guard, bounded NDJSON parsing, explicit final-yield
extraction and supervised reclaim without exposing host state or raw protocol
records. An isolated production `HOME` was initially used to keep host state
out; the root-cause ADR replaced that with ambient `HOME` inherited from the
caller and a narrower per-turn guard, because production hosts authenticate from
their own stored configuration under that `HOME`.

## Decision

**StructuredShot is the only structured-execution profile.** Rust and NSHM expose
`SessionProfile::StructuredShot`, the literal `structured_shot`,
`StructuredShotTask`, `StructuredShotSupport`, `structured_shot_support()` and
`structuredShotSupportFor`. The old OneShot identifiers are removed from live
contracts and documentation.

**StructuredShot support has one field.** `StructuredShotSupport {
output_schema }` carries a `CapabilitySupport`; `all(level)` sets that field and
`is_supported()` checks only it. Codex and omp StructuredShot report `Supported`,
Claude reports `NotImplemented`, and the other built-in drivers report
`ProtocolUnsupported`.

**The session timeout is the sole overall turn bound.** `StructuredShotTask`
carries only `prompt` and `output_schema`; `StructuredShotTask.deadline` and NSHM
`TurnRequestView.deadlineMs` do not exist. `SessionOptions.timeout` is validated
by the shared admission path (zero rejected, any positive duration accepted with
checked deadline arithmetic and no upper cap) and enforced once for hub, NSHM and
direct `Driver::open`. Drivers keep protocol-step budgets (probe, schema/cancel,
reclaim, stderr drain) only.

**omp has a third binding over `Transport::Headless`.** The built-in manifest
adds `DriverId::OmpStructuredShot`, feature `omp-structured-shot`, and binding
`structured_shot` with protocol `omp-headless`. Its sealed argv is
`-p --mode json --output-schema-mode strict --no-session --no-tools
--no-extensions --no-skills --no-rules --no-context-files --no-lsp --no-title`.
The existing ACP and PureReasoning bindings remain unchanged, and one verified
`omp` handle serves all three routes.

**Each omp StructuredShot turn has one narrow guard.** The driver creates a
private `0700` guard directory holding the `0600` schema file, the `0600` config
overlay and the temporary working directory. It launches over the ambient host
`HOME` inherited from the caller environment, writes the prompt only to stdin,
closes stdin, and never rewrites `HOME` or forwards a provider key. It bounds
NDJSON per line and in total bytes and emits exactly one final text frame from a
valid outer `details.status: "success"` yield with terminal `details.data`,
returned verbatim.

**The yield contract is explicit and deterministic.** Only an outer `status` of
`success` with terminal `data` produces the payload; an inner `status` key is
caller data and `approved` is not an outer status. Outer success without `data`,
non-terminal section yields, `aborted`, malformed/missing status, `isError: true`
and exit `4` without a valid yield map to sanitized `PROTOCOL_ERROR` refusals;
key count is never used. Exit `0` succeeds only with a valid yield and
`agent_end`; exit `2` maps to `INVALID_INPUT`; exits `1`, `3` and `4` map to
`PROTOCOL_ERROR`. Stderr is piped, drained and sanitized before any error
reporting; `--max-time` is not used. The kernel cancellation/session-timeout path
and `Supervisor`/`ProcessTree` enforce reclaim.

**Sealed launch arguments move to the driver.** The headless argv is a
driver-owned sealed constant; manifest bindings carry no sealed flags, and
binding `args` are appended extras. A binding arg naming a sealed option is
refused with `INVALID_INPUT`.

**Experimental label and evidence boundary.** `omp-structured-shot` is
**Experimental** in every kernel-owned surface. Experimental is a documentation
label, not a `StructuredShotSupport` level: `output_schema` remains `Supported`
because the driver implements it, and the label states the yield contract is
proven by deterministic fixtures until the separately authorized live run.
Public docs, crate READMEs, the kernel spec and conformance naming use
StructuredShot vocabulary, the one-field support shape, the headless transport
and the third omp binding. Fixture evidence does not claim an authenticated live
turn.

## Alternatives considered

**Keep the OneShot name and two-field support shape.** This minimizes the rename
but preserves a misleading turn-count name and makes optional deadline enforcement
look like protocol support. Rejected because the public contract would continue
to describe a capability the kernel does not have.

**Keep `StructuredShotTask.deadline` as a per-turn bound under the session timeout.** Two bounds for one turn keep the "which one fired" ambiguity and duplicate the cap; a caller needing a shorter turn opens a session with a shorter timeout. Rejected in favor of one `SessionOptions.timeout` authority.

**Route omp StructuredShot through ACP or RPC.** ACP has no stable structured
output surface, and the RPC driver is sealed for PureReasoning with different
framing and attestation semantics. Rejected because either route would misstate
the protocol or weaken an existing profile.

**Use a persistent omp process or an isolated production `HOME`.** A persistent
process would complicate per-turn schema isolation, while an isolated `HOME`
hides the host's own stored configuration and forces the kernel to forward
credentials to authenticate. Rejected in favor of one fresh process per turn,
the ambient host `HOME` inherited from the caller, and a narrow guard that owns
only schema, overlay and temporary working directory.

**Enable a real-binary conformance tier now.** A live authenticated run could
exercise provider behavior, but it requires credentials and network access and
was not part of the authorized evidence. Rejected for this change; headless
real-binary conformance remains explicitly `Unsupported` until a separately
authorized live run exists.

## Consequences

- **Breaking pre-release vocabulary cutover.** Consumers must migrate OneShot
  profile literals, task/support types and NSHM methods to StructuredShot. The
  repository has no compatibility shim before its initial release.
- **One overall turn bound.** Removing `StructuredShotTask.deadline` and
  `TurnRequestView.deadlineMs` means callers bound a structured turn by opening
  the session with `SessionOptions.timeout`/`timeoutMs`; the Workbench passes
  `timeoutMs` explicitly.
- **Support metadata becomes narrower.** `StructuredShotSupportView` has one
  field, and docs-drift rejects the removed deadline support column. Deadline
  semantics live at the session boundary instead.
- **omp gains a useful headless route.** One runtime handle serves ACP agentic,
  RPC PureReasoning and headless StructuredShot without changing the first two
  bindings or the host catalog recipe. The per-turn guard keeps schema and
  overlay private while the ambient host `HOME` lets the host authenticate from
  its own stored configuration or inherited caller environment.
- **Host detail leakage stays closed.** Schema contents, prompts, raw NDJSON,
  stderr, environment, paths, argv, PIDs and session headers remain inside the
  driver; only the final yield payload reaches frames, and refusals carry no raw
  child output.
- **Evidence is tiered honestly.** Deterministic fixtures prove argv, private
  file modes, ambient-environment handling, explicit outer-status framing, exit
  mapping, cancellation, timeout reclaim and close behavior. `Supported` does not
  claim a live authenticated provider turn; the Experimental label records that
  the yield contract awaits the separately authorized live run.
- **Maintenance anchors expand.** Docs-drift derives seven driver rows, headless
  transport identity and one-field StructuredShot support from source. Fixture
  and regression suites remain the executable evidence for the omp boundary.
