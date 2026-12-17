#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

GLUE_LIMIT=500
SHARED_THRESHOLD=30
DRIVER_CRATES=(crates/agents-hub/src/acp crates/agents-hub/src/native)

# Physical lines without blank lines and `//` comment lines.
count_lines() {
  local total=0 file n
  for file in "$@"; do
    [[ -f "$file" ]] || continue
    n=$(grep -cvE '^\s*(//|$)' "$file" || true)
    total=$((total + n))
  done
  printf '%s\n' "$total"
}

fail=0

# App-owned glue: src/*.tsx per prototype (App.tsx, tests, README and kernel sources excluded).
for prototype in mind-viewer-pure-reasoning mstar-factory-desktop; do
  dir="examples/$prototype"
  count=0
  if [[ ! -d "$dir/src" ]]; then
    echo "NOTE $dir/src absent; reporting 0"
  else
    shopt -s nullglob
    files=("$dir"/src/*.tsx)
    shopt -u nullglob
    if (( ${#files[@]} == 0 )); then
      echo "NOTE $dir/src has no *.tsx files; reporting 0"
    else
      count=$(count_lines "${files[@]}")
    fi
  fi
  if (( count > GLUE_LIMIT )); then
    verdict=FAIL
    fail=1
  else
    verdict=PASS
  fi
  echo "APP_GLUE $prototype count=$count limit=$GLUE_LIMIT $verdict"
done

# Driver logic line counts per role directory across both crates.
shared_total=0
pure_total=0
agentic_total=0
for crate in "${DRIVER_CRATES[@]}"; do
  for role in shared pure agentic; do
    role_dir="$crate/$role"
    count=0
    if [[ -d "$role_dir" ]]; then
      files=()
      while IFS= read -r file; do
        files+=("$file")
      done < <(find "$role_dir" -type f -name '*.rs' | sort)
      if (( ${#files[@]} > 0 )); then
        count=$(count_lines "${files[@]}")
      fi
    fi
    case "$role" in
      shared) shared_total=$((shared_total + count)) ;;
      pure) pure_total=$((pure_total + count)) ;;
      agentic) agentic_total=$((agentic_total + count)) ;;
    esac
    echo "DRIVER_LINES crate=$crate role=$role count=$count"
  done
done

denominator=$((shared_total + pure_total + agentic_total))
if (( denominator == 0 )); then
  ratio="0.00"
  ratio_verdict=FAIL
else
  ratio=$(awk -v s="$shared_total" -v d="$denominator" 'BEGIN { printf "%.2f", (100 * s) / d }')
  if awk -v s="$shared_total" -v d="$denominator" -v t="$SHARED_THRESHOLD" 'BEGIN { exit !(((100 * s) / d) >= t) }'; then
    ratio_verdict=PASS
  else
    ratio_verdict=FAIL
  fi
fi
if [[ "$ratio_verdict" == FAIL ]]; then
  fail=1
fi
echo "DRIVER_TOTALS shared=$shared_total pure=$pure_total agentic=$agentic_total"
echo "SHARED_RATIO ${ratio}% (threshold ${SHARED_THRESHOLD}%) $ratio_verdict"

# No `fn` items outside src/{acp,native}/{shared,pure,agentic}/ in driver library sources.
# Fixture binaries live in crates/agents-hub-fixtures and are not driver logic.
fn_violations=()
for crate in "${DRIVER_CRATES[@]}"; do
  while IFS= read -r file; do
    if grep -qE '^[[:space:]]*(pub(\([^)]*\))?[[:space:]]+)?(const[[:space:]]+)?(async[[:space:]]+)?(unsafe[[:space:]]+)?fn[[:space:]]' "$file"; then
      fn_violations+=("$file")
      echo "FN_OUTSIDE_DIRS $file"
    fi
  done < <(find "$crate" -type f -name '*.rs' \
    -not -path "*/acp/shared/*" -not -path "*/acp/pure/*" -not -path "*/acp/agentic/*" \
    -not -path "*/native/shared/*" -not -path "*/native/pure/*" -not -path "*/native/agentic/*" \
    -not -path "*/src/bin/*" | sort)
done
if (( ${#fn_violations[@]} > 0 )); then
  fn_verdict=FAIL
  fail=1
else
  fn_verdict=PASS
fi
echo "FN_CHECK $fn_verdict"

if (( fail != 0 )); then
  echo "VERDICT FAIL"
  exit 1
fi
echo "VERDICT PASS"
