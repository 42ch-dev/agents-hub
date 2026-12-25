# Reproducible real-binary CLI matrix

<!-- version-pin-exempt: observed-environment -->

## Scope

Describes the tracked matrix manifest, runner and devshell used to locate, verify versions of and execute real-binary conformance rows for the `herdr`/ACP CLI catalog on a host or container/devshell. Raw host inventories, per-runtime logs, evidence and shortfall decisions stay in local untracked iteration evidence; this page defines the reproducible tracked interface.

## Current state

- **Tracked artifacts.** `scripts/real-binary-matrix.json`, `scripts/real-binary-matrix.sh`, and root `flake.nix` devShell. JSON top level is `{schema_version, runtimes:[...]}`; each runtime row carries `{entry, command, version, tier, required, platforms, nix_package, probe_args, env_allowlist}`. Versions are exact pins or recorded observed versions, never floating `latest`; the manifest is the source of truth for every pinned version (this page does not restate them). Absent catalog entries remain listed as optional missing rows.
- **Runner modes.** `host`, `container` (requires `nix develop`) and `dry-run`; the script validates schema and safe allowlist with `jq -e`, resolves one conformance binary, runs per-row or aggregate checks, writes one redacted aggregate JSON report and a Markdown summary, and supports `--entry` selection. `dry-run` emits `unverified/DRY_RUN` and never claims pass. A non-`.json` `--output` derives a distinct `.md` summary so the report is never truncated.
- **Discovery and isolation.** Rows run with private 0700 HOME/XDG/CODEX_HOME/DSH_HOME/TMPDIR and an `env -i` allowlist for conformance-row isolation (test-harness isolation, not production driver spawn; production drivers inherit the caller environment unchanged); host binaries found via the trusted host PATH are symlinked into the private `HOME/.local/bin` matching the driver/test discovery contract. Symlink creation failure is fatal. No host credential, proxy, SSH agent, host config copy or credential mount is used.
- **Version and timeout gates.** Version matching uses a bounded/anchored token match, not an unanchored substring; the version-probe watchdog derives from the validated `TIMEOUT_MS`. Missing optional rows are `skipped_missing_binary` (not passes); missing required rows fail with `NOT_INSTALLED`; version mismatch fails with `VERSION_MISMATCH`; installed-but-executor `skipped_missing_binary` is a discovery-mismatch failure and returns nonzero. Selected-row temp files are covered by an EXIT trap installed before row construction.
- **Coverage honesty.** Host evidence records the verified real harness count and Tier-2 count separately from host-absent `skipped_missing_binary` rows; shortfalls against target counts stay documented in local iteration evidence rather than claimed as the target. Rows that exceed the 20 ms per-call cancel bound fail honestly after clean reclaim; unknown or unsupported runtimes are reported without counting as passes; independent guardrail measurements (latency p95, 100-cycle reclaim, credential touches, glue LOC and shared ratio) live in local iteration evidence, not in this page.
- **Verification limits.** Container mode requires `nix develop` against the committed `flake.lock`; the devShell provides the pinned Rust/Node toolchain and basic POSIX/build tools, not the 26 harness CLIs. Container-mode rows therefore discover harness binaries already present on the host or trusted Nix profile and symlink them into the runner's private `HOME`; absent rows remain `skipped_missing_binary` (optional) or `NOT_INSTALLED` (required), never preinstalled passes. The dedicated off-PR `.github/workflows/nix.yml` workflow validates locked metadata, the flake check, and the dev shell on pushes to `main`, the daily schedule, and manual dispatch. Whether container provisioning is exercised on a particular host stays local evidence. Host coverage and shortfall are local evidence facts, not spec claims.
- **Manifest parity and drift guard.** `scripts/real-binary-matrix.json` maps 1:1 to the built-in manifest `crates/agents-hub/harnesses.json`: every row's `entry` and `command` match a manifest entry, and the two entry sets are equal with no duplicates. Detection-only candidates are not matrix rows, so `pig` is absent. `tooling/ci/docs-drift.mjs` (run in the CI `corpus` job) fails on missing, extra or duplicate matrix rows or command drift.
- **Pinned `claude` row.** `scripts/real-binary-matrix.json` pins the Claude CLI row to the version in that manifest (`npm:@anthropic-ai/claude-code@<version>`), independently of the `claude-codes` SDK range declared in `crates/agents-hub/Cargo.toml`; an SDK bump does not automatically move this matrix row. The manifest remains the single source for every pinned version, and this page does not restate them. The `agents-hub-conformance` real runner returns `UNSUPPORTED` for `Sdk::Claude` (`crates/agents-hub-conformance/src/real.rs`), so host runs report that row honestly as unsupported rather than verified.

## Invariants

- Credentials, host config files, proxy variables and cloud tokens are never copied or mounted; all runs use private temporary roots and loopback-only fixtures.
- Absent or unrun entries are never counted as verified; passing fixture/replay evidence never increments real-binary coverage.
- Every required row failure or discovery mismatch exits nonzero; skipped rows are limited to genuinely absent optional binaries.
- Reports and summaries redact host paths, commands, PIDs, endpoints, raw stderr and credentials.

## Where it lives

- `scripts/real-binary-matrix.json`, `scripts/real-binary-matrix.sh`, `flake.nix`, `flake.lock`
- `crates/agents-hub-conformance/src/bin/agents-hub-conformance/main.rs` (real/cancel CLI flags)
- Host/guardrail evidence stays in local iteration evidence; final user commands: `README.md` only when user-facing behavior changes

## Change obligations

 - Update manifest and this page together when adding/removing a runtime row, changing a pin, or changing mode/flag behavior.
- Keep the matrix entry set and commands in 1:1 parity with `crates/agents-hub/harnesses.json`; add or remove manifest entries and matrix rows in the same change. `tooling/ci/docs-drift.mjs` enforces the parity check in CI.
- Any change to isolation, symlink discovery, version matching, timeout handling or aggregate exit rules adds a script-level regression case.
- Coverage shortfalls stay transparent in iteration evidence; target numbers are never promoted as pass claims without recorded command output.
