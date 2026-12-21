---
module: agents-hub-core discovery
date: 2026-12-16
problem_type: best_practice
category: best-practices
severity: medium
applies_when:
  - benchmarking multi-shell command discovery
  - comparing shell batch latency across hosts
tags:
  - discovery
  - benchmarking
  - shell
  - latency
  - fixtures
---

# Benchmarking multi-shell shell discovery

## Context

Production `agents-hub` discovery scans the caller `PATH` in pure Rust and spawns no login shell by default; this benchmark applies to the explicit opt-in login-shell probe and to shell-batch comparisons, not to default discovery. Measuring how long it takes to discover many candidate CLI commands across login shells is easy to get wrong: startup files leak the real `PATH`, aliases masquerade as installed commands, shell candidates can be executed accidentally, and one-time supervisor startup cost swamps the measurement. On macOS, `/etc/profile` and `/etc/zprofile` run `path_helper`, which can rewrite `PATH` even when the caller passes a restricted environment.

## Guidance

- Isolate the fixture: run each shell with `HOME` and cwd set to a fresh temporary directory, write shell startup files that reset `PATH` to the exact fixture list after any system profile runs, invoke login+interactive startup with stdin from `/dev/null`, and pass only the minimal allowlisted environment.
- Clear aliases before resolution (`unalias -- '<cmd>'` for POSIX shells) and accept only a status-zero absolute path; record a reported alias as a probe failure.
- Never execute a candidate during discovery. Add a watchdog fixture that opens `/dev/tty` and sleeps if executed, and run shells under a process-group watchdog that kills the whole group on timeout.
- Frame batch output with `BEGIN`/`END` sentinels containing a fresh random nonce, verify each appears exactly once and in order, and escape raw output so parsing cannot confuse command text with framing.
- Keep shell-specific syntax separate: fish uses its own loop and absolute-path match; unsupported or incompatible shells use a documented `/bin/sh` fallback and are reported as environment gaps, not as native coverage.
- Measure with warm-up samples plus enough clean runs to report median and nearest-rank p95; exclude build time and, where shell startup is part of the target, keep or exclude the supervisor startup cost deliberately. Caching the supervisor script in the temporary directory removes avoidable harness cost.
- Treat p95 as noisy: latency near a threshold can pass on one run and fail on the next under shared machine load. Record raw per-batch logs locally, report both passing and failing runs, and do not turn a single passing run into a guaranteed performance claim.

## Why This Matters

A discovery benchmark that leaks the developer's enriched `PATH` or counts an alias as an installed command reports a false capability surface. A benchmark that executes a candidate can hang, spawn a TUI, or touch credentials. And a threshold verdict that hides variance causes later plans to depend on an unstable number.

## When to Apply

- Changing shell batching, shell fallback selection, candidate manifests, or path enrichment.
- Re-measuring discovery latency on a new host or after a harness change.
- Reviewing a benchmark result that claims a latency threshold.

## Examples

### Before

```sh
# Leaks the real PATH and executes whatever command -v resolves.
for cmd in $(cat candidates.txt); do
  $cmd --version
done
```

### After

```sh
# Isolated HOME, fixture-first PATH reset in startup files, absolute-path-only
# resolution with alias clearing, no candidate execution, watchdog-killed group,
# and raw logs kept under local harness evidence.
HOME="$fixture" PATH="$fixture/bin:/usr/bin:/bin" \
  shell -lic 'p=$(unalias -- "$1" 2>/dev/null; command -v "$1") && case "$p" in /*) printf "%s\n" "$p" ;; *) exit 1 ;; esac' sh "$cmd"
```
