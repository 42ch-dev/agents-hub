#!/usr/bin/env bash
# Step 0 cold-start baseline harness. Recorded baseline is archived in local harness evidence.
# Usage: NEXUS_CHECKOUT=../nexus bash scripts/step0-cold-start.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NEXUS_CHECKOUT="${NEXUS_CHECKOUT:-$ROOT/../nexus}"
if [[ ! -d "$NEXUS_CHECKOUT/crates/nexus-agent-host" ]]; then
  echo "NEXUS_CHECKOUT does not contain crates/nexus-agent-host: $NEXUS_CHECKOUT" >&2
  exit 2
fi
NEXUS_CHECKOUT="$(cd "$NEXUS_CHECKOUT" && pwd)"

RUNS="${STEP0_RUNS:-20}"
WARMUP="${STEP0_WARMUP:-5}"
if (( WARMUP >= RUNS )); then
  echo "STEP0_WARMUP ($WARMUP) must be < STEP0_RUNS ($RUNS)" >&2
  exit 2
fi

# The temporary crate lives outside the repository; no Cargo.toml is added here.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/step0-cold-start.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/src"
cp "$ROOT/scripts/step0-cold-start.main.rs" "$WORK/src/main.rs"
cat > "$WORK/Cargo.toml" <<EOF
[package]
name = "step0-cold-start"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
# nexus-acp-host pins ~5.7.0, so the direct row must use the same 5.x version.
agent-client-protocol = "5.7"
codex-codes = { version = "0.169", default-features = false, features = ["async-client"] }
nexus-agent-host = { path = "$NEXUS_CHECKOUT/crates/nexus-agent-host" }
nexus-acp-host = { path = "$NEXUS_CHECKOUT/crates/nexus-acp-host" }
tokio = { version = "1", features = ["rt", "macros", "time", "process"] }
tokio-util = { version = "0.7", features = ["compat"] }
EOF

echo "# cold-start baseline: runs=$RUNS warmup=$WARMUP nexus=$NEXUS_CHECKOUT"
CARGO_TARGET_DIR="$WORK/target" cargo build --manifest-path "$WORK/Cargo.toml" --quiet
BIN="$WORK/target/debug/step0-cold-start"

FAILED=0

measure() {
  local row="$1" name="$2" bin="$3"; shift 3
  local raw="$WORK/${row}__${name}.tsv"
  local err="$WORK/${row}__${name}.err"
  if ! (cd "$WORK" && "$BIN" "$row" "$RUNS" "$WARMUP" "$bin" "$@") > "$raw" 2> "$err"; then
    printf 'FAILED\t%s\t%s\t%s\n' "$row" "$name" "$bin${*:+ $*}"
    sed 's/^/  /' "$raw" "$err" >&2
    return 1
  fi
  awk -F'\t' -v row="$row" -v name="$name" -v warm="$WARMUP" '
    $1 == "run" {
      i++; ms[i] = $3
      if (i > warm) printf "raw\t%s\t%s\t%d\t%s\n", row, name, i, $3
    }
    END {
      n = i - warm
      if (n <= 0) { print "FAILED\t" row "\t" name "\tno samples"; exit 1 }
      for (k = 1; k <= n; k++) a[k] = ms[warm + k]
      for (k = 1; k <= n; k++)
        for (j = k + 1; j <= n; j++)
          if (a[j] < a[k]) { t = a[k]; a[k] = a[j]; a[j] = t }
      if (n % 2 == 0) median = (a[n / 2] + a[n / 2 + 1]) / 2
      else median = a[int((n + 1) / 2)]
      p95_i = int((95 * n + 99) / 100)
      if (p95_i < 1) p95_i = 1
      if (p95_i > n) p95_i = n
      printf "summary\t%s\t%s\ttotal=%d\twarmup=%d\tmeasured=%d\tmedian_ms=%.3f\tp95_ms=%.3f\n",
        row, name, n + warm, warm, n, median, a[p95_i]
    }' "$raw"
}

# ACP binaries classified as `acp` by Task 1 and present on this host.
for name in kimi opencode agy; do
  bin="$(command -v "$name" || true)"
  if [[ -z "$bin" ]]; then
    printf 'SKIP\t%s\tnot found on PATH\n' "$name"
    continue
  fi
  measure direct-acp "$name" "$bin" acp || FAILED=1
  measure nexus-acp "$name" "$bin" acp || FAILED=1
done

codex_bin="$(command -v codex || true)"
if [[ -z "$codex_bin" ]]; then
  printf 'SKIP\tcodex\tnot found on PATH\n'
else
  measure direct-codex codex "$codex_bin" || FAILED=1
fi

exit "$FAILED"
