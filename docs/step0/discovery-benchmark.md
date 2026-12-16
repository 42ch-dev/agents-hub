# Multi-Shell Single-Batch Discovery Benchmark

Plan: `001-step0-fusion-baseline` Task 2
Date: 2026-12-16
Criterion: AC-2 (G2, evidence type: trace)
Base commit: `da29c3be7e1ae4d7daf0896633088e281e94c3f3`
Input: the 38 canonical commands and aliases from `docs/step0/candidate-inventory.md`, frozen in `scripts/step0-candidates.txt`.

## Reproduce

From the repository root:

```sh
bash scripts/step0-batch-discovery-bench.sh
rustc --edition 2024 scripts/step0-verify.rs -o target/step0-verify
printf '/bin/sh\n' | target/step0-verify
```

The benchmark defaults to six rounds. `STEP0_ROUNDS` can override the count. It writes `target/step0/discovery-<UTC timestamp>.tsv`; the header defines every column. `batch` rows carry round, requested shell, resolved shell, fallback flag, batch status, exit status, elapsed milliseconds, clean-rc flag, and escaped raw stdout. `result` rows carry `FOUND`, `NOT_INSTALLED`, or `PROBE_FAILED`. `gap` rows record unavailable/incompatible shells. Neither `target/` nor build artifacts are committed.

## Protocol

Each round launches one process per requested shell (`zsh`, `bash`, `fish`, `nu`, `tcsh`), not one process per candidate:

- POSIX shells (`zsh`, `bash`, `/bin/sh`) execute `unalias -- '<cmd>' 2>/dev/null`, save the `command -v` exit status, and report only a status-zero absolute path. The original `command -v` status is not overwritten by a later pipeline command. Missing names in a clean batch are `NOT_INSTALLED`; spawn failure, nonzero exit, timeout, or malformed framing is `PROBE_FAILED`.
- Fish has a separate loop using `command -v`, `string match -q '/*'`, and tab-separated output. Its aliases cannot satisfy the absolute-path rule.
- Each batch has BEGIN and END sentinels containing a fresh 16-byte `/dev/urandom` nonce encoded as 32 lowercase hex characters. Each sentinel must occur exactly once, in order.
- The batch runs with login+interactive startup (`-lic`), stdin `/dev/null`, `HOME` set to an isolated fixture directory, cwd set to that directory, and only `HOME`, fixture-first `PATH`, `TERM=dumb`, and `LANG=en_US.UTF-8` in its environment.
- A Python watchdog uses `start_new_session=True` (Unix `setsid`) so the child has no controlling terminal, enforces a 5-second deadline, and kills the whole process group on timeout. Python is also used because this macOS host has no external `setsid` executable; relying on Bash's internal `setsid` command fails when reached through `env`.
- Elapsed time uses Bash `EPOCHREALTIME` around the watchdog and shell process, including Python supervisor startup. Reported median and p95 use only clean-rc batches. p95 is the nearest-rank 95th percentile. This is intentionally end-to-end benchmark-harness latency, not an isolated shell-only number.

The two fixture commands are added to every batch:

1. `step0-never-installed-alias-fixture`: `.zshrc`, `.bashrc`, and `.config/fish/config.fish` define it as an alias printing `alias` and prepend a fixture `bin` directory to PATH. The alias false-positive count is the number of times the probe reports that name; required value is zero.
2. `step0-never-installed-watchdog-fixture`: an executable that blocks on `</dev/tty`. Discovery must only resolve its path, never execute it. The batch must finish with the watchdog satisfied; required hang count is zero. A future regression that executes this candidate cannot attach to a terminal and is killed at the 5-second deadline.

`scripts/step0-verify.rs` independently checks each unique found path with `symlink_metadata`, `metadata`, executable bits, group/other write bits, root-or-current-uid ownership, and `canonicalize`. It emits `dev`, `ino`, `size`, `mtime`, canonical path, and `trusted`. The benchmark compiles and runs it when `rustc` is available. The standalone program deliberately demonstrates file admission only; it is not the production shebang-interpreter-chain validator.

## Observed environment and gaps

- macOS arm64, date 2026-12-16.
- `/bin/zsh` available; `/opt/homebrew/bin/bash` available; `/bin/tcsh` installed but does not accept the pinned POSIX probe syntax; `fish` and `nu` unavailable.
- `fish`, `nu`, and `tcsh` rows therefore use `/bin/sh -c` fallback and are recorded as environment gaps, not as successful native-shell coverage.
- Fixture PATH is intentionally clean. Of the 38 inventory commands, only `ollama` resolves (`/usr/local/bin/ollama`). This is expected and does not claim that other commands are absent from the owner's normal enriched PATH.
- The shell clean batch discovers exactly two fixture paths: `ollama` and the watchdog fixture. The alias fixture is never reported.

## Passing measured run

Command: `bash scripts/step0-batch-discovery-bench.sh`

Raw record: `target/step0/discovery-20261216T030320Z.tsv` (local evidence, not committed).

| Requested shell | Effective shell | Clean rounds | Clean-rc elapsed milliseconds |
|---|---|---:|---|
| zsh | `/bin/zsh` | 6/6 | 106.111, 70.391, 74.988, 85.442, 86.360, 91.360 |
| bash | `/opt/homebrew/bin/bash` | 6/6 | 100.901, 115.817, 73.883, 75.746, 76.786, 92.145 |
| fish | `/bin/sh` fallback | 6/6 | 108.208, 76.095, 78.128, 81.557, 84.505, 86.310 |
| nu | `/bin/sh` fallback | 6/6 | 116.437, 65.905, 76.182, 81.183, 85.949, 94.657 |
| tcsh | `/bin/sh` fallback | 6/6 | 108.453, 72.189, 73.315, 89.113, 91.599, 92.237 |

Aggregate over 30 clean batches (6 rounds × 5 shell/fallback paths):

```text
SUMMARY	zsh	fallback=/bin/sh	clean_rounds=6/6
SUMMARY	bash	fallback=/bin/sh	clean_rounds=6/6
SUMMARY	fish	fallback=/bin/sh	clean_rounds=6/6
VERDICT	rust_file_verification	paths=2	PASS
VERDICT	latency	median_ms=85.6955	p95_ms=115.817	threshold=<150ms	PASS
VERDICT	alias_false_positives	count=0	threshold=0	PASS
VERDICT	dev_tty_hangs	count=0	threshold=0	PASS
```

This run's verdicts were: `<150 ms` **PASS**; `0 alias false positives` **PASS**; `0 /dev/tty hangs` **PASS**. The 38-candidate requirement is met. All 30 batches were clean. An earlier run using inline Python startup measured median `170.601 ms` / p95 `275.315 ms` and failed latency; caching the supervisor script in the temporary directory removed that harness startup cost. Raw failed evidence remains at `target/step0/discovery-20261216T030228Z.tsv` locally. The subsequent post-commit run below failed p95, so latency is not stable across repeated runs.

Rust validation:

```text
$ rustc --edition 2024 scripts/step0-verify.rs -o target/step0-verify
$ printf '/bin/sh\n' | target/step0-verify
/bin/sh	VERIFIED	canonical=/bin/sh	dev=16777230	ino=1152921500312571409	size=101040	mtime=1786589515	trusted=true

$ rustc --edition 2024 --test scripts/step0-verify.rs -o target/step0-verify-tests
$ target/step0-verify-tests
running 1 test
test tests::trust_rules_and_identity ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

## Final post-commit run

Re-running after the final fallback-flag correction used the same commands and produced `target/step0/discovery-20261216T030451Z.tsv`:

```text
VERDICT	rust_file_verification	paths=2	PASS
VERDICT	latency	median_ms=70.7345	p95_ms=219.109	threshold=<150ms	FAIL
VERDICT	alias_false_positives	count=0	threshold=0	PASS
VERDICT	dev_tty_hangs	count=0	threshold=0	PASS
```

All 30 batches again exited cleanly, but one or more slow batches pushed p95 above the threshold. The `<150 ms` p95 verdict is therefore **not stable across runs**; the passing aggregate above must not be treated as a guaranteed performance claim. The failing raw output is retained locally and the benchmark exits nonzero on such a run.

## Limits

- Native fish behavior is not measured on this host because fish is not installed; only the implemented fish generator and `/bin/sh` fallback were exercised.
- Nu syntax is not probed natively; the pinned `/bin/sh` fallback is measured.
- Tcsh fallback is measured, but this does not establish native tcsh compatibility.
- No live provider call, model turn, credential access, production crate, or whole-repository test suite was used.
