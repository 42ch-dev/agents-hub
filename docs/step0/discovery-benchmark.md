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

The benchmark defaults to six rounds. `STEP0_ROUNDS` can override the count. It writes `target/step0/discovery-<UTC timestamp>.tsv`; the header defines every column in order: `record`, `round`, `requested` (requested shell), `shell` (resolved shell), `fallback`, `status`, `exit`, `elapsed_ms`, `clean_rc`, `candidate`, `candidate_status`, `path`, `raw_output`. `batch` rows carry round, requested shell, resolved shell, fallback flag, batch status, exit status, elapsed milliseconds, clean-rc flag, and escaped raw stdout. `result` rows carry `FOUND`, `NOT_INSTALLED`, or `PROBE_FAILED`. `gap` rows record unavailable/incompatible shells. Neither `target/` nor build artifacts are committed.

## Protocol

Each round launches one process per requested shell (`zsh`, `bash`, `fish`, `nu`, `tcsh`), not one process per candidate:

- POSIX shells (`zsh`, `bash`, `/bin/sh`) execute `unalias -- '<cmd>' 2>/dev/null`, save the `command -v` exit status, and report only a status-zero absolute path. The original `command -v` status is not overwritten by a later pipeline command. Missing names in a clean batch are `NOT_INSTALLED`; spawn failure, nonzero exit, timeout, or malformed framing is `PROBE_FAILED`.
- Fish has a separate loop using `command -v`, `string match -q '/*'`, and tab-separated output. Its aliases cannot satisfy the absolute-path rule.
- Each batch has BEGIN and END sentinels containing a fresh 16-byte `/dev/urandom` nonce encoded as 32 lowercase hex characters. Each sentinel must occur exactly once, in order.
- The batch runs with login+interactive startup (`-lic`), stdin `/dev/null`, `HOME` set to an isolated fixture directory, cwd set to that directory, and only `HOME`, fixture-first `PATH`, `TERM=dumb`, and `LANG=en_US.UTF-8` in its environment. On macOS, `/etc/profile` and `/etc/zprofile` run `path_helper`, which rewrites `PATH` to the system list plus the fixture `bin`; the fixture startup files then reset `PATH` to `$HOME/bin:/usr/bin:/bin` for `zsh`, `bash`, and `/bin/sh`.
- A Python watchdog uses `start_new_session=True` (Unix `setsid`) so the child has no controlling terminal, enforces a 5-second deadline, and kills the whole process group on timeout. Python is also used because this macOS host has no external `setsid` executable; relying on Bash's internal `setsid` command fails when reached through `env`.
- Elapsed time uses Bash `EPOCHREALTIME` around the watchdog and shell process, including Python supervisor startup. Reported median and p95 use only clean-rc batches. p95 is the nearest-rank 95th percentile. This is intentionally end-to-end benchmark-harness latency, not an isolated shell-only number.

The two fixture commands are added to every batch:

1. `step0-never-installed-alias-fixture`: `.zshrc`, `.bashrc`, `.bash_profile` (sources `.bashrc`), `.profile` (sources `.bashrc`), and `.config/fish/config.fish` define it as an alias printing `alias` and set a fixture-first `PATH`. Bash login shells read `.bash_profile`/`.profile`, not `.bashrc` directly; sourcing `.bashrc` from both makes the alias fixture live on the bash row and the `/bin/sh` fallback row. The alias false-positive count is the number of times the probe reports that name; a reported alias also marks the batch `PROBE_FAILED`, and the required count is zero.
2. `step0-never-installed-watchdog-fixture`: an executable that opens `</dev/tty` (which fails fast without a controlling terminal) and then runs `exec sleep 30`. Discovery must only resolve its path, never execute it. If a future regression executes this candidate, the fixture sleeps until the 5-second watchdog kills its process group, surfacing as exit `124` and counted as one hang; a missing discovery is `PROBE_FAILED`, not a hang. Required hang count is zero.

`scripts/step0-verify.rs` independently checks each unique found path with `symlink_metadata`, `metadata`, executable bits, group/other write bits, root-or-current-uid ownership, and `canonicalize`. It emits `dev`, `ino`, `size`, `mtime`, canonical path, and `trusted`. The benchmark compiles and runs it when `rustc` is available. The standalone program deliberately demonstrates file admission only; it is not the production shebang-interpreter-chain validator.

## Observed environment and gaps

- macOS arm64, date 2026-12-16.
- `/bin/zsh` available; `/opt/homebrew/bin/bash` (GNU bash 5.3.15) available but not exercised; `/bin/tcsh` installed but does not accept the pinned POSIX probe syntax; `fish` and `nu` unavailable. The benchmark resolves each shell with `PATH=/usr/bin:/bin command -v`, so the bash row runs system `/bin/bash` (GNU bash 3.2.57(1)-release), not Homebrew bash.
- `fish`, `nu`, and `tcsh` rows therefore use `/bin/sh -c` fallback and are recorded as environment gaps, not as successful native-shell coverage.
- After the fixture startup files run, all POSIX rows use `HOME/bin:/usr/bin:/bin`, so none of the 38 inventory commands resolves and the only discovered path is the watchdog fixture. This is expected for the isolated fixture and does not claim those commands are absent from the owner's normal enriched PATH. (In the earlier passing run below, the bash and `/bin/sh` rows leaked `path_helper`'s `/usr/local/bin`, which is why `ollama` was reported there; the corrected fixture now overrides `PATH` on those rows.)
- The clean batch discovers exactly one fixture path: the watchdog fixture. The alias fixture is never reported; the refreshed run below proves the alias is active and cleared by `unalias` on the bash row.

## Passing measured run

Command: `bash scripts/step0-batch-discovery-bench.sh`

Raw record: `target/step0/discovery-20261216T030320Z.tsv` (local evidence, not committed).

| Requested shell | Effective shell | Clean rounds | Clean-rc elapsed milliseconds |
|---|---|---:|---|
| zsh | `/bin/zsh` | 6/6 | 106.111, 70.391, 74.988, 85.442, 86.360, 91.360 |
| bash | `/bin/bash` (3.2.57) | 6/6 | 100.901, 115.817, 73.883, 75.746, 76.786, 92.145 |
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

This run's verdicts were: `<150 ms` **PASS**; `0 alias false positives` **PASS**; `0 /dev/tty hangs` **PASS**. The 38-candidate requirement is met. All 30 batches were clean. Note: the `SUMMARY` lines above reproduce the old script's output verbatim; its `fallback=/bin/sh` text was hard-coded for every row, so the zsh and bash rows actually ran natively (`/bin/zsh` and `/bin/bash`) and only fish/nu/tcsh fell back to `/bin/sh`. The bash row also did not load the alias fixture under that old version; see the refreshed run below. An earlier run using inline Python startup measured median `170.601 ms` / p95 `275.315 ms` and failed latency; caching the supervisor script in the temporary directory removed that harness startup cost. Raw failed evidence remains at `target/step0/discovery-20261216T030228Z.tsv` locally. The subsequent post-commit run below failed p95, so latency is not stable across repeated runs.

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

## Refreshed runs after QC fix round 1

On 2026-12-16, after fixing the fixture startup files (`.bash_profile` and `.profile` source `.bashrc`; PATH reset to `$HOME/bin:/usr/bin:/bin`), failure-cause attribution, the watchdog fixture comment, the `SUMMARY` fallback flag, and dead code, the documented command was rerun unchanged:

Command: `bash scripts/step0-batch-discovery-bench.sh`

First refreshed run (before removing the now-unused clean total counter; behavior otherwise identical), raw record `target/step0/discovery-20261216T033035Z.tsv` (local evidence, not committed), exit status `1`:

```text
SUMMARY	zsh	fallback=none	clean_rounds=6/6
SUMMARY	bash	fallback=none	clean_rounds=6/6
SUMMARY	fish	fallback=/bin/sh	clean_rounds=6/6
VERDICT	rust_file_verification	paths=1	PASS
VERDICT	latency	median_ms=69.82	p95_ms=153.636	threshold=<150ms	FAIL
VERDICT	alias_false_positives	count=0	threshold=0	PASS
VERDICT	dev_tty_hangs	count=0	threshold=0	PASS
```

Final refreshed run on the committed script, raw record `target/step0/discovery-20261216T033250Z.tsv` (local evidence, not committed), exit status `0`:

| Requested shell | Effective shell | Clean rounds | Clean-rc elapsed milliseconds |
|---|---|---:|---|
| zsh | `/bin/zsh` | 6/6 | 94.427, 67.634, 67.426, 83.849, 82.740, 82.188 |
| bash | `/bin/bash` (3.2.57) | 6/6 | 69.547, 68.370, 77.568, 65.301, 95.627, 95.776 |
| fish | `/bin/sh` fallback | 6/6 | 71.325, 70.856, 69.517, 71.498, 66.818, 64.792 |
| nu | `/bin/sh` fallback | 6/6 | 71.668, 70.151, 65.509, 58.665, 64.901, 77.183 |
| tcsh | `/bin/sh` fallback | 6/6 | 84.372, 71.663, 68.000, 73.858, 61.548, 71.820 |

```text
SUMMARY	zsh	fallback=none	clean_rounds=6/6
SUMMARY	bash	fallback=none	clean_rounds=6/6
SUMMARY	fish	fallback=/bin/sh	clean_rounds=6/6
VERDICT	rust_file_verification	paths=1	PASS
VERDICT	latency	median_ms=71.0905	p95_ms=95.627	threshold=<150ms	PASS
VERDICT	alias_false_positives	count=0	threshold=0	PASS
VERDICT	dev_tty_hangs	count=0	threshold=0	PASS
RAW_OUTPUT	/Users/bibi/workspace/organizations/42ch/agents-hub.worktrees/001-step0-fusion-baseline-step0/target/step0/discovery-20261216T033250Z.tsv
```

The final run's verdicts were: `<150 ms` **PASS** (median `71.0905 ms`, p95 `95.627 ms`); `0 alias false positives` **PASS**; `0 /dev/tty hangs` **PASS**. Both refreshed runs had 30/30 clean batches and `paths=1` because the fixture PATH exposes only the watchdog fixture. The alias fixture was confirmed active on `/bin/bash` (and `/bin/zsh`, `/bin/sh`) by direct `-lic` probe: the alias is defined at startup and `unalias` removes it before `command -v`, so the zero count is a real measurement rather than a missing fixture. The earlier passing and failing runs above are preserved as historical evidence; the two refreshed runs still differ in p95 (`153.636` FAIL vs `95.627` PASS), confirming latency is unstable across runs.

## Limits

- Native fish behavior is not measured on this host because fish is not installed; only the implemented fish generator and `/bin/sh` fallback were exercised.
- Nu syntax is not probed natively; the pinned `/bin/sh` fallback is measured.
- Tcsh fallback is measured, but this does not establish native tcsh compatibility.
- No live provider call, model turn, credential access, production crate, or whole-repository test suite was used.
