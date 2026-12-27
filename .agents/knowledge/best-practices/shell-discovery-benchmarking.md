---
module: agents-hub discovery
date: 2026-12-16
last_updated: 2026-12-27
problem_type: best_practice
category: best-practices
severity: medium
applies_when:
  - benchmarking multi-shell command discovery
  - comparing shell batch latency across hosts
  - measuring the opt-in login-shell probe versus pure-Rust PATH discovery
tags:
  - discovery
  - benchmarking
  - shell
  - latency
  - fixtures
---

# Benchmarking multi-shell shell discovery

## Context

Production `agents-hub` discovery scans the caller `PATH` in pure Rust and spawns no shell by default (`DiscoveryOptions::new()`, `hub.discover_default()`, `hub.discover(&env)`), applying cross-platform `PathEnrichment` with heuristic directories appended and explicit `extra_dirs` prepended. There is no shell startup cost on that default path. The login-shell probe is an explicit opt-in (`DiscoveryOptions::with_login_shell(true)` or `Discovery::run_with_login_shell`): it runs the user shell under the real `HOME`, covers `zsh`, `bash`, and `fish` with `/bin/sh` fallback, quotes paths correctly (including fish `set -gx PATH`), and has no PowerShell or `cmd` probe.

Measuring shell discovery is easy to get wrong: startup files leak the real `PATH`, aliases masquerade as installed commands, shell candidates can be executed accidentally, and one-time supervisor startup cost swamps the measurement. On macOS, `/etc/profile` and `/etc/zprofile` run `path_helper`, which can rewrite `PATH` even when the caller passes a restricted environment. Benchmark the default pure-Rust scan and the opt-in login-shell probe as separate numbers; never attribute shell startup to default discovery or present an isolated fixture as production login-shell evidence.

## Guidance

- Measure the default pure-Rust scan directly with a deterministic `ProbeEnv` `PATH` (or fixture `extra_dirs`)/`PathEnrichment` setup and no shell spawn. Report that separately from any login-shell timing.
- Treat the login-shell probe as explicit opt-in with real-`HOME` semantics. If a benchmark isolates `HOME`, cwd, startup files, and environment to reproduce `PATH` control, label it a controlled shell-batch fixture, not production login-shell behavior.
- Isolate a shell-batch fixture: run each shell with `HOME` and cwd set to a fresh temporary directory, write shell startup files that reset `PATH` to the exact fixture list after any system profile runs, invoke login+interactive startup with stdin from `/dev/null`, and pass only the minimal allowlisted environment.
- Clear aliases before resolution (`unalias -- '<cmd>'` for POSIX shells) and accept only a status-zero absolute path; record a reported alias as a probe failure. Keep shell-specific syntax separate: fish uses its own loop and absolute-path match; unsupported shells use `/bin/sh` fallback and are reported as environment gaps, not native coverage.
- Never execute a candidate during discovery. Add a watchdog fixture that opens `/dev/tty` and sleeps if executed, and run shells under a process-group watchdog that kills the whole group on timeout.
- Frame batch output with `BEGIN`/`END` sentinels containing a fresh random nonce, verify each appears exactly once and in order, and escape raw output so parsing cannot confuse command text with framing.
- Measure with warm-up samples plus enough clean runs to report median and nearest-rank p95; exclude build time and, where shell startup is part of the target, keep or exclude supervisor startup cost deliberately. Caching the supervisor script in the temporary directory removes avoidable harness cost.
- Treat p95 as noisy: latency near a threshold can pass on one run and fail on the next under shared machine load. Record raw per-batch logs locally, report passing and failing runs, and never turn one passing run into a guaranteed performance claim.

## Why This Matters

A default pure-Rust `PATH` scan has no login-shell startup cost; a benchmark that mixes the two numbers reports a false regression or a false guarantee. A login-shell benchmark that leaks the developer's enriched `PATH`, counts an alias, or executes a candidate reports a false capability surface and can hang, spawn a TUI, or touch credentials. A threshold verdict that hides variance causes later plans to depend on an unstable number.

## When to Apply

- Changing shell batching, shell fallback selection, candidate manifests, `PathEnrichment`, or opt-in login-shell probing.
- Re-measuring discovery latency on a new host or after a harness change.
- Reviewing a benchmark result that claims a latency threshold for shell or pure-Rust discovery.

## Examples

### Before

```sh
# Leaks the real PATH and executes whatever command -v resolves.
# Also conflates opt-in login-shell probing with default pure-Rust discovery.
for cmd in $(cat candidates.txt); do
  $cmd --version
done
```

### After

```sh
# Controlled shell-batch fixture (opt-in login-shell probe experiments only;
# default discovery is the pure-Rust PATH scan and spawns no shell).
# Isolated HOME, fixture-first PATH reset in startup files, absolute-path-only
# resolution with alias clearing, no candidate execution, watchdog-killed group,
# and raw logs kept under local harness evidence.
HOME="$fixture" PATH="$fixture/bin:/usr/bin:/bin" \
  "$shell" -lic 'p=$(unalias -- "$1" 2>/dev/null; command -v "$1") && case "$p" in /*) printf "%s\n" "$p" ;; *) exit 1 ;; esac' sh "$cmd"
```

For production login-shell semantics, invoke the explicit opt-in on the user shell
under the real `HOME` and keep the controlled fixture result clearly labeled.
