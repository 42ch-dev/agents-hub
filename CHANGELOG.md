# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0-alpha.0] - 2026-12-17

### Added

- **core:** Add kernel handles and execution contracts

- **core:** Add declarative manifest overrides

- **core:** Add process supervision and reclaim proof

- **nshm:** Add opaque agents-hub native boundary

- **core:** Add layered discovery runtime

- **acp:** Add official ACP driver with fixture peer

- **native:** Add feature-gated Codex app-server driver

- **nshm:** Add opaque streaming and cancel boundary

- **native:** Add supervised omp rpc PureReasoning driver

- **native:** Add feature-gated claude-codes driver

- **native:** Add supervised dsh driver with carrier admission

- **nshm:** Register feature-gated native drivers

- **conformance:** Add black-box 8-check suite

- **nshm:** Expose safe structured turn events

- **core:** Admit audited ACP entries mastracode, command-code, prime-agent

- **conformance:** Add tiered real-binary report API

- **conformance:** Add reproducible real-binary matrix

- **native:** Add audited Pi/PiG RPC driver and admission

- **loopback:** Add protocol faults and injection tests

- **native:** Add typed DSH loopback configuration seam

- **conformance:** Add real Tier-2 loopback coverage and matrix discovery

- **nshm:** Expose opaque adaptation status metadata

- **core:** Add ModelCatalog contracts and Driver::list_models default

- **native:** Add codex and omp-rpc model catalog adapters

- **native:** Add dsh model catalog adapter

- **nshm:** Add hub.listModels opaque model catalog view

- **apps:** Promote workbench prototype to apps/workbench

- **workbench:** Surface adaptation tags and separate agentic pill

- **workbench:** Add runtime model catalog picker

- **release:** Add git-cliff and crates.io trusted publishing pipeline

### Changed

- **step0:** Add standalone file trust verifier

- **native:** Keep hundred-cycle fixture test fast

- **native:** Shorten reclaim polling budget

- **nshm:** Assert opaque views structurally

- **drivers:** Split shared/pure/agentic modules and add LOC report

- **examples:** Add consumer contract prototypes

- **core:** Restore probe failure after BEGIN coverage

- **nshm:** Exercise close-waiting cancel race

- **acp:** Add local ACP handshake probes for five harnesses

- **core:** Align headless manifest anchors and consistency checks

- **acp:** Prove capability declarations stay narrowed

- **acp:** Handle detection-only discovery verdicts

- **native:** Move provider logic into shared modules

- **nshm:** Complete structured event module and declarations

- **nshm:** Format structured event files

- **nshm:** Add real process latency harness

- **nshm:** Connect consumer prototypes to real drivers

- **nshm:** Finalize installed omp fail-closed test

- **core:** Use native fast-path process-group reclaim

- **acp:** Instrument handshake stages and isolate cold probes

- **core:** Record 100-cycle reclaim proof and close I-000010 disclosure

- **core:** Assert honest null-transport classification

- **conformance:** Remove trailing blank line

- **herdr:** Add bounded real-binary probes for admitted entries

- **loopback:** Add minimal SSE fixture and CLI probe

- **loopback:** Cover real codex and ACP turns

- **loopback:** Cover real omp loopback matrix and retire D16

- **loopback:** Add mind-viewer nsh launcher and harden omp matrix

- **loopback:** Fix plan QC isolation, sandbox and cleanup findings

- **loopback:** Fail ACP turn stops after clean close proof

- **loopback:** Type ACP open refusal classification

- **loopback:** Fix DSH real-binary test review threads

- **workspace:** Merge core/ACP/native into agents-hub and extract fixtures crate

- **nshm:** Cover manifest NativeSdk dispatch and relax launch args

- **acp:** Assert list_models stays honestly unsupported

### Documentation

- Add MIT license and bilingual README

- **step0:** Add four-source evidence matrix and CLI inventory

- **step0:** Add multi-shell discovery benchmark

- **step0:** Add cold-start and add-a-harness baseline

- **adr:** Propose Apache-2.0 license alignment for extracted code

- **step0:** Add fusion discovery baseline summary

- Add Killing Experiment report and README workspace pointer

- Refresh shared driver ratio after QC fixes

- Restore raw LOC output block in KE report

- Promote license alignment ADR

- Archive process docs and distill kernel corpus

- Enforce absolute-path-only output in discovery snippet

- Propagate discovery failure status when command is missing or non-absolute

- **specs:** Correct conformance test locations and matrix symlink path

- **harness:** Update .agents/AGENTS.md for mstar 6.0.0-rc.2 ([#17](https://github.com/42ch-dev/agents-hub/issues/17))

- **knowledge:** Capture transport identity and adaptation status pattern

- **knowledge:** Capture runtime catalog sanitization and HOME isolation pattern

- **knowledge:** Align URL sanitization rule with adapter credential heuristics

- **workbench:** Add runtime catalog ADR and workbench specs

### Fixed

- **step0:** Record unstable latency verdict

- **step0:** Close Track A QC findings F-001..F-007

- **kernel:** Close Track B QC findings

- **step0:** Close PR #1 bot findings BUG-01..03 and DOCS-01..03

- **core:** Keep leader unreaped during reclaim

- **core:** Seal session and verified runtime construction

- **core:** Restore verified runtime ingress and session bounds

- **core:** Revalidate runtime trust predicate and gate unix test

- **native:** Settle fixture cancellation and reclaim

- **native:** Include responsive fixture turn scheduling

- **core:** Construct VerifiedRuntime via verify in discovery

- **nshm:** Handle detection-only discovery and install fixture driver

- **nshm:** Resolve aliases and measure scripted cancellation

- Close kernel experiment QC findings

- **native:** Widen post-close turn join budget

- Address PR #3 round-1 bot review findings

- Address PR #3 round-2 bot review findings

- Keep PR #3 consumer refusal tests host-independent

- **core:** Bound NSHM cancel and reclaim before native drop

- **core:** Widen opaque handles to 128-bit tokens

- **core:** Harden discovery verdicts and trust boundaries

- **step0:** Close discovery variance diagnosis and select_shell cleanup

- **core:** Preserve cancellation and reclaim settlement

- **nshm:** Reconcile cancellation results exactly once

- **nshm:** Retain unread cancel results on close

- **scripts:** Require SIGINT exit 130 in watchdog self-test

- **acp:** Pin protocol SDK to 5.9.0

- **acp:** Bound and classify opencode handshake timeouts

- **acp:** Close probe trust and lifecycle gaps

- **acp:** Include complete QC fix round

- **acp:** Close remaining probe lifecycle gaps

- **acp:** Keep probe deadlines out of session close

- **acp:** Scope probe handshake latency and fixture env

- **acp:** Harden timeout cleanup and restore omp ACP manifest

- **native:** Bound codex handshake requests

- **native:** Close native driver QC round 1 findings

- **native:** Close QC round 2 findings and activate omp-rpc manifest

- **dsh:** Require current-turn evidence before idle completion

- **native:** Validate reclaim proofs on attestation failures

- **native:** Revalidate cached close proofs correctly

- **nshm:** Fail closed on real-driver JS policy callbacks

- **nshm:** Sanitize tool call identifiers

- **nshm:** Settle real process latency cancellation

- **omp:** Write consent-bound model catalog

- **nshm:** Close event discovery and latency QC findings

- **conformance:** Exercise real driver protocols in checks

- **nshm:** Close QC round two event and cancel findings

- **conformance:** Require returned driver refusal in DSH receipts

- **nshm:** Inspect adjacent URL occurrences independently

- **nshm:** Scan URL query credentials without token truncation

- **nshm:** Address inspector review round 1

- **nshm:** Bound per-turn event budget and accept zombie reclaim

- **omp:** Preserve early-exit refusal and clean reclaim proof

- **core:** Close reclaim QC findings and record last-frame ordering

- **tests:** Address PR 10 inspector round-1 findings

- **herdr:** Close plan QC lifecycle, validation and evidence findings

- **native:** Preserve late abort correlation across cancels

- **conformance:** Close PR #11 round-1 findings

- **acp:** Surface unclean reclaim as reclaim refusal

- **acp:** Preserve descendants alive in cleanup errors

- **native:** Secure DSH profile creation and narrow unsupported test classification

- **acp:** Type cleanup failures as ReclaimUnverified

- Adapt to NSH v0.10.0 ([#13](https://github.com/42ch-dev/agents-hub/issues/13))

- **conformance:** Allow matrix build without tracked lockfile

- **conformance:** Enforce Tier-2 cancel bound and private-root isolation

- **conformance:** Retain private config handles across Tier-2 phases

- **conformance:** Mark open timeout reclaim evidence unverified

- **conformance:** Preserve reclaim order, tighten auth evidence, keep toolchain PATH

- **conformance:** Isolate PATH, preserve reclaim on observation errors, ground abort

- **core:** Reclaim probe tree on observation failure and wait bounded in fixture

- **core:** Normalize sleep comm basename in supervise fixture

- **core:** Canonicalize Nix PATH trust and require ps observation

- **loopback:** Enable acp feature for real ACP tests

- **loopback:** Collapse nested if into let-chain in acp_real

- **ci:** Close QC wave-1 findings for crate CI

- **nshm:** Match driver transports by identity and wire pi-rpc

- **nshm:** Prefer verified alias verdict and document classification lists

- **ci:** Add consumer fixture tsconfig and install zsh in tests lane

- **fixtures:** Enable ES2024 lib and align optional latency report types

- **ci:** Unblock PR 19 conformance, nshm fixture and supervisor diagnostics

- Address PR 19 CI round 4 feedback

- Treat Linux proc stat ESRCH as exited and align cache path test

- **ci:** Initialize nsh target before installing nshm test helper

- **native:** Harden catalog values and Codex pagination

- **native:** Reject credential-shaped catalog values

- **ci:** Place nshm helper beside every runner and stabilize discovery test

- **ci:** Cache nshm target at fixtures/agents-hub-consumer/target and exclude latency fixture from real runtimes

- **ci:** Mask unterminated quoted credentials before later keys

- **workbench:** Close Track C QC findings

- **workbench:** Compact adaptation legend and tooltip declutter

- **workbench:** Bind probe results to initiating selection

- **workbench:** Keep session open on close refusal and harden logs

- **fixtures:** Align discovery keys and clean-exit probe classification

- **ci:** Mask full Authorization values and fetch missing docs-only head

- **release:** Verify published crate source provenance

- **release:** Avoid changelog existsSync race

- **release:** Partition concurrency group and guard version probes

- **release:** Gate shared concurrency group on merged release PRs

### Internal

- Initialize Morning Star harness files

- **fixture:** Pin agents-hub consumer nshm dependency

- License agents-hub under Apache-2.0

- **iteration:** Close 002-full-extraction — specs/ADR promotion

- **knowledge:** Capture fast-path reclaim and latency measurement lessons

- **iteration:** Close 003-real-tests-herdr-coverage — specs promotion and knowledge synthesis

- Add cached GitHub Actions workflow and adapted CI tooling

- **workspace:** Format sources and fix clippy warnings
