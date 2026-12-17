#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
MODE=host
MATRIX="$ROOT/scripts/real-binary-matrix.json"
OUTPUT=""
SUMMARY=""
CONFORMANCE="${AGENTS_HUB_CONFORMANCE:-}"
ENTRIES=()
TIMEOUT_MS=30000
TMP=""

die() { printf 'ERROR: %s\n' "$*" >&2; exit 2; }
usage() {
  cat <<'EOF'
Usage: real-binary-matrix.sh [--mode host|container|dry-run]
       [--matrix FILE] [--output FILE] [--summary FILE]
       [--conformance FILE] [--entry ID]... [--timeout-ms N]
EOF
}

while (($#)); do
  case $1 in
    --mode) MODE=${2:-}; shift 2 ;;
    --matrix) MATRIX=${2:-}; shift 2 ;;
    --output) OUTPUT=${2:-}; shift 2 ;;
    --summary) SUMMARY=${2:-}; shift 2 ;;
    --conformance) CONFORMANCE=${2:-}; shift 2 ;;
    --entry) ENTRIES+=("${2:-}"); shift 2 ;;
    --timeout-ms) TIMEOUT_MS=${2:-}; shift 2 ;;
    --help|-h) usage; exit 0 ;;
    *) usage >&2; die "unknown argument: $1" ;;
  esac
done

[[ $MODE == host || $MODE == container || $MODE == dry-run ]] || die "invalid mode: $MODE"
[[ $TIMEOUT_MS =~ ^[1-9][0-9]*$ ]] || die "--timeout-ms must be positive"
PROBE_WATCHDOG_SECONDS=$(( (TIMEOUT_MS + 999) / 1000 ))
command -v jq >/dev/null 2>&1 || die "jq is required"
[[ -f $MATRIX ]] || die "matrix not found: $MATRIX"
MATRIX=$(cd -- "$(dirname -- "$MATRIX")" && pwd)/$(basename -- "$MATRIX")

jq -e '
  .schema_version == 1 and
  (.runtimes | type == "array" and length > 0) and
  all(.runtimes[];
    (.entry | type == "string" and test("^[A-Za-z0-9][A-Za-z0-9_-]*$")) and
    (.command | type == "string" and test("^[A-Za-z0-9][A-Za-z0-9._-]*$")) and
    (.version | type == "string" and length > 0 and . != "latest") and
    (.tier == "tier1" or .tier == "tier2") and
    (.required | type == "boolean") and
    (.platforms | type == "array" and length > 0 and all(.[]; type == "string")) and
    ((.nix_package == null) or (.nix_package | type == "string" and length > 0)) and
    (.probe_args | type == "array" and all(.[]; type == "string")) and
    (.env_allowlist | type == "array" and
      all(.[]; . as $key | ["PATH","HOME","USER","LANG","LC_ALL","LC_CTYPE","TERM","TMPDIR","SHELL","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_CACHE_HOME","CODEX_HOME","DSH_HOME"] | index($key)))
  ) and
  ([.runtimes[].entry] | length == (unique | length))
' "$MATRIX" >/dev/null || die "invalid matrix schema or unsafe environment allowlist"

ARCH=$(uname -m)
[[ $ARCH == arm64 ]] && ARCH=aarch64
[[ $ARCH == amd64 ]] && ARCH=x86_64
case $(uname -s) in
  Darwin) PLATFORM="$ARCH-darwin" ;;
  Linux) PLATFORM="$ARCH-linux" ;;
  *) die "unsupported host platform" ;;
esac

ROWS="$MATRIX"
trap '[[ $ROWS == "$MATRIX" ]] || rm -f -- "$ROWS"; [[ -z ${TMP:-} ]] || rm -rf -- "$TMP"' EXIT
if ((${#ENTRIES[@]})); then
  ROWS=$(mktemp)
  : > "$ROWS"
  for entry in "${ENTRIES[@]}"; do
    jq -e --arg entry "$entry" '.runtimes[] | select(.entry == $entry)' "$MATRIX" >/dev/null ||
      die "unknown matrix entry: $entry"
    jq -c --arg entry "$entry" '.runtimes[] | select(.entry == $entry)' "$MATRIX" >> "$ROWS"
  done
  jq -s '{schema_version:1,runtimes:.}' "$ROWS" > "$ROWS.selected"
  mv -- "$ROWS.selected" "$ROWS"
fi

if [[ $MODE == container ]]; then
  [[ ${IN_NIX_SHELL:-} == pure || ${IN_NIX_SHELL:-} == impure ]] || die "container mode requires nix develop"
fi

if [[ -z $OUTPUT ]]; then
  OUTPUT="$ROOT/.mstar/iterations/003-real-tests-herdr-coverage/evidence/003-real-conformance-$MODE.json"
fi
if [[ -z $SUMMARY ]]; then
  if [[ $OUTPUT == *.json ]]; then SUMMARY="${OUTPUT%.json}.md"; else SUMMARY="${OUTPUT}.md"; fi
fi
mkdir -p -- "$(dirname -- "$OUTPUT")" "$(dirname -- "$SUMMARY")"

if [[ $MODE != dry-run ]]; then
  if [[ -z $CONFORMANCE ]]; then
    CONFORMANCE=$(command -v agents-hub-conformance || true)
    if [[ -z $CONFORMANCE && -x $ROOT/target/debug/agents-hub-conformance ]]; then
      CONFORMANCE="$ROOT/target/debug/agents-hub-conformance"
    fi
    if [[ -z $CONFORMANCE ]]; then
      # Cargo.lock is untracked, so a clean checkout cannot satisfy --locked.
      cargo build -p agents-hub-conformance --features tier2
      CONFORMANCE="$ROOT/target/debug/agents-hub-conformance"
    fi
  fi
  [[ -x $CONFORMANCE ]] || die "conformance binary is not executable: $CONFORMANCE"
fi

TMP=$(mktemp -d "${TMPDIR:-/tmp}/agents-hub-real-matrix.XXXXXX")
chmod 700 "$TMP"
HOME_DIR="$TMP/home"
mkdir -p "$HOME_DIR"/{.config,.local/bin,.local/share,.cache,.codex,.dsh} "$TMP/bin"
chmod 700 "$HOME_DIR" "$HOME_DIR"/{.config,.local,.local/bin,.local/share,.cache,.codex,.dsh}

# Discover host binaries through symlinks inside the private HOME, matching
# the ACP handshake probes. No host config or credential directory is copied.
for command in $(jq -r '.runtimes[].command' "$ROWS" | sort -u) node; do
  host_bin=$(command -v "$command" 2>/dev/null || true)
  if [[ -n $host_bin && -f $host_bin ]]; then
    ln -s "$host_bin" "$HOME_DIR/.local/bin/$command" ||
      die "failed to create private symlink for $command"
  fi
done

# Build the environment from scratch: provider keys, proxies, SSH agents and
# vendor cloud tokens cannot cross this boundary. Host mode uses fixed private
# and system dirs only. Container mode additionally appends only validated Nix
# store/profile bin dirs; arbitrary caller PATH entries never cross the boundary.
CLEAN_PATH="$HOME_DIR/.local/bin:$HOME_DIR/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
PATH_POLICY="fixed private/system dirs only; caller PATH is not inherited"
if [[ $MODE == container ]]; then
  PATH_POLICY="fixed private/system dirs plus canonicalized trusted Nix store/profile bin dirs; arbitrary caller PATH is not inherited"
  path_has_dir() {
    case ":$CLEAN_PATH:" in
      *":$1:"*) return 0 ;;
    esac
    return 1
  }
  append_path_dir() {
    if ! path_has_dir "$1"; then
      CLEAN_PATH="$CLEAN_PATH:$1"
    fi
  }
  is_nix_bin_candidate() {
    local dir=$1
    [[ $dir != *//* && /$dir/ != *"/../"* && /$dir/ != *"/./"* ]] || return 1
    [[ $dir =~ ^/nix/store/[0-9a-z]{32}-[A-Za-z0-9._+-]+/bin$ ]] && return 0
    [[ $dir =~ ^/nix/var/nix/profiles/[A-Za-z0-9._+-]+(/[A-Za-z0-9._+-]+)*/bin$ ]] && return 0
    [[ $dir == /run/current-system/sw/bin ]]
  }
  nix_root_owned_immutable() {
    local path=$1 owner perms
    if owner=$(stat -c '%u' -- "$path" 2>/dev/null); then
      perms=$(stat -c '%A' -- "$path" 2>/dev/null) || return 1
    else
      owner=$(stat -f '%u' "$path" 2>/dev/null) || return 1
      perms=$(stat -f '%Sp' "$path" 2>/dev/null) || return 1
    fi
    [[ $owner == 0 ]] || return 1
    [[ ${perms:5:1} != w && ${perms:8:1} != w ]]
  }
  is_trusted_canonical_nix_bin() {
    local dir=$1
    [[ $dir != *//* && /$dir/ != *"/../"* && /$dir/ != *"/./"* ]] || return 1
    if [[ $dir =~ ^/nix/store/[0-9a-z]{32}-[A-Za-z0-9._+-]+(/[A-Za-z0-9._+-]+)*/bin$ ]]; then
      return 0
    fi
    if [[ $dir =~ ^/nix/var/nix/profiles/[A-Za-z0-9._+-]+(/[A-Za-z0-9._+-]+)*/bin$ ]] ||
      [[ $dir == /run/current-system/sw/bin ]]; then
      nix_root_owned_immutable "$dir"
      return $?
    fi
    return 1
  }
  canonical_trusted_nix_bin() {
    local candidate=$1 resolved
    is_nix_bin_candidate "$candidate" || return 1
    resolved=$(realpath -- "$candidate" 2>/dev/null) || return 1
    [[ -d $resolved ]] || return 1
    is_trusted_canonical_nix_bin "$resolved" || return 1
    printf '%s\n' "$resolved"
  }
  add_nix_candidate() {
    local candidate=$1 resolved
    resolved=$(canonical_trusted_nix_bin "$candidate") || return 0
    append_path_dir "$resolved"
  }
  if [[ -n ${NIX_PROFILES:-} ]]; then
    read -r -a nix_profile_roots <<< "$NIX_PROFILES"
    for root in "${nix_profile_roots[@]}"; do
      add_nix_candidate "$root/bin"
    done
  fi
  if [[ -n ${PATH:-} ]]; then
    IFS=: read -r -a inherited_dirs <<< "$PATH"
    for dir in "${inherited_dirs[@]}"; do
      add_nix_candidate "$dir"
    done
  fi
fi
CLEAN_ENV=(
  "HOME=$HOME_DIR" "USER=${USER:-$(id -un)}" "LOGNAME=${USER:-$(id -un)}"
  "PATH=$CLEAN_PATH" "LANG=${LANG:-C}" "LC_ALL=${LC_ALL:-C}"
  "LC_CTYPE=${LC_CTYPE:-C}" "TERM=${TERM:-dumb}" "SHELL=/bin/sh" "TMPDIR=$TMP"
  "XDG_CONFIG_HOME=$HOME_DIR/.config" "XDG_DATA_HOME=$HOME_DIR/.local/share"
  "XDG_CACHE_HOME=$HOME_DIR/.cache" "CODEX_HOME=$HOME_DIR/.codex" "DSH_HOME=$HOME_DIR/.dsh"
)

probe() {
  local command=$1; shift
  local output="$TMP/probe.out" rc=0 watchdog
  env -i "${ROW_ENV[@]}" "$command" "$@" >"$output" 2>&1 &
  local pid=$!
  ( sleep "$PROBE_WATCHDOG_SECONDS"; kill -TERM "$pid" 2>/dev/null || true; sleep 1; kill -KILL "$pid" 2>/dev/null || true ) &
  watchdog=$!
  if wait "$pid"; then rc=0; else rc=$?; fi
  kill "$watchdog" 2>/dev/null || true
  wait "$watchdog" 2>/dev/null || true
  return "$rc"
}

if [[ $MODE == dry-run ]]; then
  CONFORMANCE=/bin/false
fi

: > "$TMP/rows.jsonl"
exit_code=0
while IFS= read -r row; do
  entry=$(jq -r '.entry' <<< "$row")
  command=$(jq -r '.command' <<< "$row")
  version=$(jq -r '.version' <<< "$row")
  mapfile -t PROBE_ARGS < <(jq -r '.probe_args[]' <<< "$row")
  mapfile -t ENV_ALLOWLIST < <(jq -r '.env_allowlist[]' <<< "$row")
  tier=$(jq -r '.tier' <<< "$row")
  required=$(jq -r '.required' <<< "$row")
  package=$(jq -r '.nix_package // ""' <<< "$row")
  installed=false
  runner_exit=0
  if jq -e --arg platform "$PLATFORM" '.platforms | index($platform)' <<< "$row" >/dev/null; then
    # Resolve through the caller's PATH, but execute the binary under env -i.
    command -v "$command" >/dev/null 2>&1 && installed=true
  fi

  probe_exit=null
  version_matches=null
  if [[ $installed == true && $MODE != dry-run ]]; then
    ROW_ENV=()
    for item in "${CLEAN_ENV[@]}"; do
      key=${item%%=*}
      for allowed in "${ENV_ALLOWLIST[@]}"; do
        [[ $key == "$allowed" ]] && ROW_ENV+=("$item")
      done
    done
    probe_exit=0
    probe "$(command -v "$command")" "${PROBE_ARGS[@]}" 2>/dev/null || probe_exit=$?
    if [[ $probe_exit -eq 0 ]] && tr -cs '0-9A-Za-z._+-' '\n' < "$TMP/probe.out" |
      grep -Fxq -e "$version" -e "v$version"; then
      version_matches=true
    else
      version_matches=false
    fi
  fi

  report=null
  status=skipped_missing_binary
  code=NOT_INSTALLED
  if [[ $installed == true ]]; then
    if [[ $MODE == dry-run ]]; then
      status=unverified
      code=DRY_RUN
    else
      rm -f -- "$TMP/report.json"
      runner_exit=0
      env -i "${ROW_ENV[@]}" "$CONFORMANCE" --real --entry "$entry" --tier "$tier" \
        --timeout-ms "$TIMEOUT_MS" --output "$TMP/report.json" 2>"$TMP/runner.err" || runner_exit=$?
      if jq -e --arg entry "$entry" --arg tier "$tier" '
        .schema_version == 1 and .entry == $entry and .tier == $tier and
        (.status | IN("pass","fail","skipped_missing_binary","vendor_auth_locked","unsupported","unverified")) and
        (.checks | type == "array") and (has("reclaim")) and (.duration_ms | type == "number")
      ' "$TMP/report.json" >/dev/null 2>&1; then
        report=$(jq -c '.' "$TMP/report.json")
        status=$(jq -r '.status' "$TMP/report.json")
        code=$(jq -r '[.checks[]?.code // empty] | first // ""' "$TMP/report.json")
      else
        status=fail
        code=INVALID_RUNNER_REPORT
        runner_exit=1
      fi
      if [[ $version_matches != true ]]; then
        status=fail
        code=VERSION_MISMATCH
        runner_exit=1
      elif [[ $installed == true && $status == skipped_missing_binary ]]; then
        status=fail
        code=DISCOVERY_MISSING
        runner_exit=1
      fi
    fi
  elif [[ $MODE == dry-run ]]; then
    status=unverified
    code=DRY_RUN
  elif [[ $required == true ]]; then
    status=fail
    code=NOT_INSTALLED
    runner_exit=1
  fi
  if [[ $MODE == dry-run ]]; then
    if [[ $required == true && $installed == false ]]; then
      exit_code=1
    fi
  elif [[ $status == fail || $status == unsupported || $status == unverified ]] || [[ ${runner_exit:-0} != 0 ]]; then
    if [[ $required == true || ${runner_exit:-0} != 0 || $status != skipped_missing_binary ]]; then
      exit_code=1
    fi
  fi

  result=$(jq -cn --arg entry "$entry" --arg command "$command" --arg version "$version" \
    --arg tier "$tier" --arg status "$status" --arg code "$code" --arg platform "$PLATFORM" \
    --arg package "$package" --argjson required "$required" --argjson installed "$installed" \
    --argjson probe_exit "$probe_exit" --argjson version_matches "$version_matches" \
    --argjson runner_exit "$runner_exit" --argjson report "$report" \
    '{entry:$entry,command:$command,version:$version,tier:$tier,required:$required,platform:$platform,
      nix_package:(if $package == "" then null else $package end),installed:$installed,
      version_probe_exit:$probe_exit,version_matches:$version_matches,status:$status,code:$code,
      exit_code:($runner_exit // 0),report:$report}')
  printf '%s\n' "$result" >> "$TMP/rows.jsonl"
  printf 'ROW %-14s tier=%s status=%s exit=%s installed=%s\n' \
    "$entry" "$tier" "$status" "${runner_exit:-0}" "$installed"
done < <(jq -c '.runtimes[]' "$ROWS")

jq -s --arg mode "$MODE" --arg platform "$PLATFORM" --arg path_policy "$PATH_POLICY" \
  --argjson exit_code "$exit_code" --argjson timeout_ms "$TIMEOUT_MS" \
  '{schema_version:1,mode:$mode,platform:$platform,timeout_ms:$timeout_ms,exit_code:$exit_code,
    environment:"private-home-env-i",path_policy:$path_policy,credential_mounts:0,
    summary:{total:length,pass:map(select(.status=="pass"))|length,
      skipped_missing_binary:map(select(.status=="skipped_missing_binary"))|length,
      unverified:map(select(.status=="unverified"))|length,
      vendor_auth_locked:map(select(.status=="vendor_auth_locked"))|length,
      failed:map(select(.status=="fail" or .status=="unsupported" or ($mode != "dry-run" and .status=="unverified")))|length},
    results:.}' "$TMP/rows.jsonl" > "$OUTPUT"

{
  printf '# Real-binary matrix — %s\n\n' "$MODE"
  # shellcheck disable=SC2016 # Backticks delimit Markdown inline code.
  printf -- '- Platform: `%s`\n- Exit code: `%s`\n- Rows: `%s`\n\n' "$PLATFORM" "$exit_code" "$(jq '.results | length' "$OUTPUT")"
  printf '| entry | tier | pinned version | status | installed | version match | exit |\n'
  printf '|---|---|---|---|---|---|---|\n'
  jq -r '.results[] | "| \(.entry) | \(.tier) | \(.version) | \(.status) | \(.installed) | \(.version_matches) | \(.exit_code) |"' "$OUTPUT"
  # shellcheck disable=SC2016 # Backticks delimit Markdown inline code.
  printf '\nEnvironment: private HOME + `env -i` row allowlist. Child PATH: %s. Credential mounts: 0. Missing optional binaries are skips, not passes.\n' "$PATH_POLICY"
} > "$SUMMARY"

printf 'REPORT %s\nSUMMARY %s\nEXIT %s\n' "$OUTPUT" "$SUMMARY" "$exit_code"
exit "$exit_code"
