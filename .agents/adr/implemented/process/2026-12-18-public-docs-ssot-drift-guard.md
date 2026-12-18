# ADR: Public docs drift guard from single-source tables

<!-- version-pin-exempt: observed-environment -->

Status: implemented — machine-readable public tables and links are checked against manifests, Cargo manifests, Rust driver declarations and the real-binary matrix in the always-on CI corpus lane

Date: 2026-12-18

## Problem

Public documentation for an external crate and Native Shell consumer asks the same
facts twice: the harness list, driver capability matrix, version/feature facts and
real-binary matrix are stated in prose pages while their sources of truth live in
`harnesses.json`, `Cargo.toml` files, driver `declared()`/`supports_*`/`list_models`
implementations and `scripts/real-binary-matrix.json`. Hand-maintained tables drift
silently on refactors and driver feature changes, and relative or internal links in
crate READMEs break on crates.io and docs.rs.

The docs-only CI classifier previously treated `docs/` as non-documentation, so
documentation-only pull requests ran all code lanes; the new `docs/` allowlist lets
them skip those lanes while `corpus` still runs and checks the docs tree.
The `claude` matrix row was missing while detection-only `pig` was tracked even
though it is not a built-in manifest entry.

## Decision

`tooling/ci/docs-drift.mjs` is a Node 24 stdlib CLI (`--root <dir>` for fixture
tests) that checks six axes and fails closed with `FAIL <check>: <detail>` lines:
A1 compares the `docs/supported-harnesses.md` built-in harness table field-by-field
with `crates/agents-hub/harnesses.json` in manifest order; A2 compares the driver
capability matrix with each driver's parsed `declared_capabilities()`/`declared()`
literals, `supports_one_shot`/`supports_model_selection` and `list_models` overrides,
deriving `agentic` and `pure_reasoning` from the admission rules; A3 compares
`docs/hosts-and-platforms.md` version/feature rows with workspace and member
`Cargo.toml` files and `nsh-core`; A4 requires the real-binary matrix entry set to
equal manifest IDs with matching commands and no duplicates; A5 resolves local
public-doc links inside the repository, forbids `.agents/` and `.mstar/` link targets
and forbids all relative Markdown links in `crates/*/README.md`; A6 rejects
`.agents/`, `.mstar/` and `I-000000`-shaped references in the public doc set.
`tooling/ci/docs-drift.test.mjs` proves a clean pass plus failure for each axis.

The CI `corpus` job runs `node tooling/ci/docs-drift.mjs` and includes the drift
tests in its `node --test` invocation. `corpus` has no docs-only skip condition, so
the guard runs on documentation-only pull requests. `tooling/ci/docs-only.mjs` and
the workflow's embedded fallback now treat Markdown under `docs/` and `docs/**/.gitkeep`
as documentation while keeping non-Markdown assets such as SVGs as code.

`scripts/real-binary-matrix.json` removes `pig` and adds `claude` pinned to
`2.1.348` with the standard 14-key environment allowlist. The matrix spec records
the 1:1 manifest-entry rule, this guard, the pin origin, and the honest
`UNSUPPORTED` result of the conformance real runner for `Sdk::Claude`.

## Alternatives considered

**Generate the public tables directly from source at build time.** A generator
would avoid duplicate text but would break the documentation-only Markdown pages,
make docs.rs/crates.io content depend on a build step, and hide editorial wording
inside code. Keeping exact tables and parsing them lets the pages remain readable
while still failing on drift.

**Check prose with regular-expression substring searches.** Searching for `codex`
or `1.97` in page text passes when a row is reordered, duplicated or paired with
the wrong column. Parsing Markdown tables and comparing every cell against the
source catches column-level drift.

**Rely on a manual review checklist.** The drift happened despite a documented
matrix contract and was found by audit. An automated always-on lane makes the
contract enforceable on every pull request, including docs-only changes.

**Allow parenthetical capability notes arbitrarily in A2.** The matrix needs one
honest caveat (`dsh` `listModels` is loopback-profile-only), so A2 accepts a base
`yes`/`no` plus an optional parenthetical while still rejecting a flipped value.
Free-form capability cells would defeat the check.

## Consequences

- Any change to a harness entry, driver declared capability, `supports_*` override,
  `list_models` override, workspace/member version or feature list, or matrix row
  must update its public table in the same change or the `corpus` lane fails.
- The capability parser reads Rust source structure (`fn declared_capabilities`,
  `impl Driver for <Driver>`, literal booleans); moving or renaming those
  declarations requires updating the parser with the driver change.
- `claude` matrix dry-run rows are accepted, but real host conformance remains
  honestly `UNSUPPORTED` until the conformance runner implements `Sdk::Claude`;
  the spec records this rather than claiming verification.
- Public docs gain no process evidence or `.agents/` links: the shared contract is
  enforced by A5/A6 and by the CI docs-only allowlist covering `docs/**/*.md`.
- `crates/agents-hub/examples/discover_and_run.rs` is packaged as part of the
  example surface and compiles under default and `--all-features` builds.
