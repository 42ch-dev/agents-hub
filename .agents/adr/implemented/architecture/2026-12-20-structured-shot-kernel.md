# ADR: StructuredShot kernel contract and isolated omp headless binding

Status: implemented — StructuredShot is the single structured-execution profile, deadline is optional per turn, and omp uses an isolated headless binding with fixture-backed support

Date: 2026-12-20

Supersedes: the OneShot naming and support-deadline portions of `2026-12-19-profile-scoped-capabilities.md` and `2026-12-20-multi-profile-host-bindings.md`; the OneShot naming and deadline-as-profile-gate portions of `2026-12-18-closed-permission-mode-and-symmetric-sessions.md`; and the OneShot parser/support vocabulary portions of `2026-12-18-public-docs-ssot-drift-guard.md`. Their historical bodies remain unchanged.

`omp-structured-shot` is **Experimental**. The proposed
`2026-12-21-release-010-root-cause-kernel.md` ADR supersedes the earlier
envelope handling: only outer `result.details.status: "success"` with terminal
`data` completes a turn, and that data is returned verbatim. The Experimental
label is documentation, not a new `StructuredShotSupport` level.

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
a private schema file, an isolated home directory, bounded NDJSON parsing,
final-yield extraction and supervised reclaim without exposing host state or raw
protocol records.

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

**Deadline is optional per turn.** `StructuredShotTask.deadline` and NSHM
`TurnRequestView.deadlineMs` are optional. Rust accepts any nonzero `Duration` up
to one hour, including sub-millisecond values; NSHM constrains `deadlineMs` to
`1..=3_600_000` milliseconds. A supplied deadline is bounded by the session
timeout when both exist. A missing task deadline uses the session timeout when
present; with neither bound the turn runs without a deadline. `BoundedSession`
cancels and reclaims on expiry. Deadline is not a support level.

**omp has a third binding over `Transport::Headless`.** The built-in manifest
adds `DriverId::OmpStructuredShot`, feature `omp-structured-shot`, and binding
`structured_shot` with protocol `omp-headless`. Its argv is `-p --mode json
--output-schema-mode strict --no-session --no-tools --no-extensions --no-skills
--no-rules --no-context-files --no-lsp --no-title`. The existing ACP and
PureReasoning bindings remain unchanged, and one verified `omp` handle serves all
three routes.

**Each omp StructuredShot turn is isolated.** The driver creates a `0700` guard
directory with a `0600` schema file and a `0700` isolated `HOME`, removes host
`HOME`/XDG/`OMP_AGENT_DIR` state and `PI_CODING_AGENT_DIR`, writes the prompt only
to stdin, and closes stdin. It bounds NDJSON per line and in total bytes, ignores
raw records before the final result, and emits exactly one final text frame from
the last non-error `yield` tool result before `agent_end`.

**Exit and reclaim mapping is deterministic.** Exit `0` succeeds only with a
valid yield and `agent_end`; exit `2` maps to `INVALID_INPUT`; exits `1`, `3` and
`4` map to `PROTOCOL_ERROR`; missing or unexpected status is `PROTOCOL_ERROR`.
The kernel deadline/cancel path and `Supervisor`/`ProcessTree` enforce reclaim.
The driver does not use `--max-time`, and stderr is discarded at spawn.

**Sealed launch arguments move to the driver.** The headless argv is a
driver-owned sealed constant; `omp-headless` and `pi-rpc` manifest bindings
carry no sealed flags, and binding `args` are appended extras. A binding arg
naming a sealed option is refused with `INVALID_INPUT`. The proposed
`2026-12-21-release-010-root-cause-kernel.md` ADR owns this policy.

**Docs and drift guards follow the implemented contract.** Public docs, crate
READMEs, the kernel spec, conformance naming and docs-drift parsers/tests use
StructuredShot vocabulary, the one-field support shape, the headless transport and
the third omp binding. The support tables disclose that live authenticated omp
yield and authentication-environment behavior are unverified.

## Alternatives considered

**Keep the OneShot name and two-field support shape.** This minimizes the rename
but preserves a misleading turn-count name and makes optional deadline enforcement
look like protocol support. Rejected because the public contract would continue
to describe a capability the kernel does not have.

**Make deadline mandatory again.** A required deadline simplifies one branch in
consumers, but rejects valid long-running structured work and hides the existing
session-timeout fallback. Rejected because optional per-turn bounds are already
implemented and preserve caller choice.

**Route omp StructuredShot through ACP or RPC.** ACP has no stable structured
output surface, and the RPC driver is sealed for PureReasoning with different
framing and attestation semantics. Rejected because either route would misstate
the protocol or weaken an existing profile.

**Use a persistent omp process or ambient HOME.** A persistent process would
complicate per-turn schema isolation, while ambient HOME would expose user
configuration and session state. Rejected because one fresh process and a
private HOME are the smallest boundary that matches headless mode and the
zero-touch credential policy.

**Enable a real-binary conformance tier now.** A live authenticated run could
exercise provider behavior, but it requires credentials and network access and
was not part of the authorized evidence. Rejected for this change; headless
real-binary conformance remains explicitly `Unsupported` until a separately
authorized live run exists.

## Consequences

- **Breaking pre-release vocabulary cutover.** Consumers must migrate OneShot
  profile literals, task/support types and NSHM methods to StructuredShot. The
  repository has no compatibility shim before its initial release.
- **Support metadata becomes narrower.** `StructuredShotSupportView` has one
  field, and docs-drift rejects the removed deadline support column. Optional
  deadline semantics are documented at the task and session boundary instead.
- **omp gains a useful isolated route.** One runtime handle serves ACP agentic,
  RPC PureReasoning and headless StructuredShot without changing the first two
  bindings or the host catalog recipe.
- **Host detail leakage stays closed.** Schema contents, prompts, raw NDJSON,
  stderr, environment, paths, argv, PIDs and session headers remain inside the
  driver; only the final yield payload reaches frames.
- **Evidence is tiered honestly.** Deterministic fixtures prove argv, private
  file modes, environment isolation, framing, exit mapping, cancellation,
  deadline reclaim and close behavior. `Supported` does not claim a live
  authenticated provider turn; live omp yield and auth-environment behavior
  remain unverified.
- **Maintenance anchors expand.** Docs-drift now derives seven driver rows,
  headless transport identity and one-field StructuredShot support from source.
  Fixture and regression suites remain the executable evidence for the omp
  boundary.
