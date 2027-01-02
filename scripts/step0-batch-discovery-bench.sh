#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
PYTHON=$(command -v python3 || true)
if [[ -z "$PYTHON" ]]; then
    printf 'ERROR: python3 is required for the no-controlling-terminal watchdog\n' >&2
    exit 2
fi
CANDIDATES="$ROOT/scripts/step0-candidates.txt"
ROUNDS=${STEP0_ROUNDS:-6}
THRESHOLD_MS=150
WATCHDOG_SECONDS=5
RUN_ID=$(date -u +%Y%m%dT%H%M%SZ)
RAW_DIR="$ROOT/target/step0"
RAW_FILE="$RAW_DIR/discovery-$RUN_ID.tsv"
TMP=$(mktemp -d "${TMPDIR:-/tmp}/agents-hub-step0.XXXXXX")
trap 'rm -rf -- "$TMP"' EXIT
mkdir -p "$RAW_DIR" "$TMP/home/bin" "$TMP/home/.config/fish"

mapfile -t COMMANDS < <(awk -F '\t' '!/^#/ && NF >= 5 {print $2}' "$CANDIDATES")
ALIAS_CANDIDATE=step0-never-installed-alias-fixture
WATCHDOG_CANDIDATE=step0-never-installed-watchdog-fixture
if ((${#COMMANDS[@]} < 30)); then
    printf 'ERROR: expected at least 30 candidates, got %s\n' "${#COMMANDS[@]}" >&2
    exit 2
fi
for name in "${COMMANDS[@]}" "$ALIAS_CANDIDATE" "$WATCHDOG_CANDIDATE"; do
    case "$name" in
        *[!a-zA-Z0-9_.+-]*) printf 'ERROR: unsafe candidate name: %q\n' "$name" >&2; exit 2 ;;
    esac
done

# Fixture startup files are loaded only by the isolated probe HOME.
cat > "$TMP/home/.zshrc" <<'EOF'
export PATH="$HOME/bin:/usr/bin:/bin"
alias step0-never-installed-alias-fixture='printf alias'
EOF
# Interactive non-login bash reads .bashrc; bash login reads .bash_profile,
# and /bin/sh login reads .profile, so both source the shared .bashrc fixture.
cat > "$TMP/home/.bashrc" <<'EOF'
export PATH="$HOME/bin:/usr/bin:/bin"
alias step0-never-installed-alias-fixture='printf alias'
EOF
cat > "$TMP/home/.bash_profile" <<'EOF'
. "$HOME/.bashrc"
EOF
cat > "$TMP/home/.profile" <<'EOF'
. "$HOME/.bashrc"
EOF
cat > "$TMP/home/.config/fish/config.fish" <<'EOF'
set -gx PATH "$HOME/bin" /usr/bin /bin $PATH
alias step0-never-installed-alias-fixture 'printf alias'
EOF
cat > "$TMP/home/bin/$WATCHDOG_CANDIDATE" <<'EOF'
#!/bin/sh
# Discovery only resolves the path; this fixture must never be executed.
# If a future probe executes candidates, opening /dev/tty fails fast without
# a controlling terminal and the fixture then sleeps until the 5 s watchdog
# kills its process group, so execution surfaces as rc=124 (a hang).
: </dev/tty 2>/dev/null || true
exec sleep 30
EOF
chmod 755 "$TMP/home/bin/$WATCHDOG_CANDIDATE"

printf 'record\tround\trequested\tshell\tfallback\tstatus\texit\telapsed_ms\tclean_rc\tcandidate\tcandidate_status\tpath\traw_output\n' > "$RAW_FILE"

# The parent owns a timeout; the child calls setsid before exec, so /dev/tty
# cannot accidentally attach to the invoking terminal. Kill the whole group.
run_watchdog() {
    "$PYTHON" -S "$TMP/watchdog.py" "$WATCHDOG_SECONDS" "$@"
}
cat > "$TMP/watchdog.py" <<'PY'
import os
import signal
import sys

seconds = float(sys.argv[1])
argv = sys.argv[2:]
pid = os.fork()
if pid == 0:
    os.setsid()
    try:
        os.execvp(argv[0], argv)
    except BaseException:
        os._exit(127)

def terminate_group():
    try:
        os.killpg(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    try:
        return os.waitpid(pid, 0)[1]
    except ChildProcessError:
        return None

def on_term(signum, frame):
    terminate_group()
    sys.exit(128 + signum)

def on_alarm(signum, frame):
    terminate_group()
    sys.exit(124)

signal.signal(signal.SIGALRM, on_alarm)
signal.signal(signal.SIGINT, on_term)
signal.signal(signal.SIGTERM, on_term)
signal.setitimer(signal.ITIMER_REAL, seconds)
try:
    wait_status = None
    while wait_status is None:
        try:
            _, wait_status = os.waitpid(pid, 0)
        except InterruptedError:
            continue
finally:
    signal.setitimer(signal.ITIMER_REAL, 0)
    if wait_status is None:
        wait_status = terminate_group()
if wait_status is None:
    sys.exit(1)
if os.WIFEXITED(wait_status):
    status = os.WEXITSTATUS(wait_status)
else:
    status = 128 + os.WTERMSIG(wait_status)
sys.exit(status)
PY

# Interrupting the watchdog parent must reclaim its detached probe group.
interrupted_watchdog_probe() {
    local probe_pid_file="$TMP/interrupted-probe.pid"
    local output="$TMP/interrupted-watchdog.out"
    local probe_pid
    "$PYTHON" "$TMP/watchdog.py" "$WATCHDOG_SECONDS" "$TMP/interrupted-probe.sh" > "$output" 2>&1 &
    local watchdog_pid=$!
    for ((attempt = 0; attempt < 500; attempt++)); do
        if [[ -s "$probe_pid_file" ]]; then
            break
        fi
        sleep 0.01
    done
    probe_pid=$(<"$probe_pid_file")
    kill -INT "$watchdog_pid"
    local watchdog_rc=0
    wait "$watchdog_pid" || watchdog_rc=$?
    if ((watchdog_rc != 130)); then
        printf 'watchdog interruption returned %s instead of 130\n' "$watchdog_rc" >&2
        return 1
    fi
    if kill -0 "$probe_pid" 2>/dev/null; then
        printf 'watchdog interruption left probe %s alive\n' "$probe_pid" >&2
        return 1
    fi
}

cat > "$TMP/interrupted-probe.sh" <<EOF
#!/bin/sh
printf '%s\\n' "\$\$" > '$TMP/interrupted-probe.pid'
exec /bin/sleep 30
EOF
chmod 755 "$TMP/interrupted-probe.sh"
interrupted_watchdog_probe

# The ordinary deadline still reports the watchdog's stable timeout status.
set +e
"$PYTHON" "$TMP/watchdog.py" 0.1 /bin/sleep 30
watchdog_rc=$?
set -e
if ((watchdog_rc != 124)); then
    printf 'watchdog timeout returned %s instead of 124\n' "$watchdog_rc" >&2
    exit 1
fi

quote_posix() {
    local value=$1
    printf "'%s'" "${value//\'/\'\\\'\'}"
}

make_posix_script() {
    local file=$1 nonce=$2 candidate quoted_path
    shift 2
    quoted_path=$(quote_posix "$TMP/cmdpath")
    {
        printf 'printf "%%s\\n" %s\n' "$(quote_posix "__AGENTS_HUB_${nonce}_BEGIN__")"
        for candidate in "$@"; do
            printf 'unalias -- %s 2>/dev/null; if command -v %s > %s 2>/dev/null; then p=; IFS= read -r p < %s || p=; case "$p" in /*) printf "%%s\\t%%s\\n" %s "$p";; esac; fi\n' \
                "$(quote_posix "$candidate")" "$(quote_posix "$candidate")" "$quoted_path" "$quoted_path" "$(quote_posix "$candidate")"
        done
        printf 'printf "%%s\\n" %s\n' "$(quote_posix "__AGENTS_HUB_${nonce}_END__")"
    } > "$file"
}

make_fish_script() {
    local file=$1 nonce=$2 candidate quoted=""
    shift 2
    for candidate in "$@"; do
        quoted+=" $(quote_posix "$candidate")"
    done
    {
        printf 'printf "%%s\\n" %s\n' "$(quote_posix "__AGENTS_HUB_${nonce}_BEGIN__")"
        printf 'for c in%s\n' "$quoted"
        printf 'set -l p (command -v $c 2>/dev/null)\nstring match -q "/*" -- $p; and printf "%%s\\t%%s\\n" $c $p\nend\n'
        printf 'printf "%%s\\n" %s\n' "$(quote_posix "__AGENTS_HUB_${nonce}_END__")"
    } > "$file"
}

# Shell startup can write noise to stdout. Only nonce-framed lines belong to
# this batch; startup aliases must be removed before command -v.
parse_output() {
    local raw=$1 begin=$2 end=$3
    awk -F '\t' -v begin="$begin" -v end="$end" '
        $0 == begin { begins++; next }
        $0 == end { ends++; next }
        begins == 1 && ends == 0 { print }
        END {
            if (begins != 1 || ends != 1) {
                print "invalid sentinel framing: begin=" begins ", end=" ends > "/dev/stderr"
                exit 1
            }
        }
    ' "$raw"
}

raw_field() {
    awk '{gsub(/\\/, "\\\\"); gsub(/\t/, "\\t"); printf "%s%s", sep, $0; sep="\\n"} END {print ""}' "$1"
}

median_ms() {
    printf '%s\n' "$@" | sort -n | awk '{v[NR]=$1} END {if (NR%2) print v[(NR+1)/2]; else print (v[NR/2]+v[NR/2+1])/2}'
}

p95_ms() {
    printf '%s\n' "$@" | sort -n | awk '{v[NR]=$1} END {i=int((95*NR+99)/100); if (i<1) i=1; if (i>NR) i=NR; print v[i]}'
}

select_shell() {
    local requested=$1 resolved path
    path=$(PATH=/usr/bin:/bin command -v "$requested" 2>/dev/null || true)
    if [[ -z "$path" ]]; then
        printf 'GAP\t%s\t%s\t/bin/sh\t0\tunavailable\n' "$requested" "/bin/sh" >> "$RAW_FILE"
        printf 'ENV_GAP\t%s\tunavailable; using /bin/sh fallback\n' "$requested" >&2
        resolved=/bin/sh
    elif [[ "$requested" == nu || "$requested" == tcsh ]]; then
        printf 'GAP\t%s\t%s\t/bin/sh\t1\tincompatible-syntax\n' "$requested" "$path" >> "$RAW_FILE"
        printf 'ENV_GAP\t%s\tinstalled at %s but POSIX probe syntax is incompatible; using /bin/sh fallback\n' "$requested" "$path" >&2
        resolved=/bin/sh
    else
        resolved=$path
    fi
    printf '%s' "$resolved"
}

clean_found=0
clean_by_shell=()
clean_native_ms=()
clean_fallback_ms=()
alias_false_positives=0
watchdog_hits=0
for ((round = 1; round <= ROUNDS; round++)); do
    for requested in zsh bash fish nu tcsh; do
        shell=$(select_shell "$requested")
        [[ "$shell" == /bin/sh ]] && fallback=1 || fallback=0
        nonce=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
        [[ "$nonce" =~ ^[0-9a-f]{32}$ ]] || { printf 'ERROR: nonce generation failed\n' >&2; exit 2; }
        script="$TMP/probe.$requested.$round.sh"
        raw="$TMP/output.$requested.$round.tsv"
        if [[ "$requested" == fish && "$shell" != /bin/sh ]]; then
            make_fish_script "$script" "$nonce" "${COMMANDS[@]}" "$ALIAS_CANDIDATE" "$WATCHDOG_CANDIDATE"
            argv=("$shell" -lic "$(cat "$script")")
        else
            make_posix_script "$script" "$nonce" "${COMMANDS[@]}" "$ALIAS_CANDIDATE" "$WATCHDOG_CANDIDATE"
            argv=("$shell" -lic "$(cat "$script")")
        fi
        start=$EPOCHREALTIME
        set +e
        (cd "$TMP/home" && run_watchdog env -i HOME="$TMP/home" PATH="$TMP/home/bin:/usr/bin:/bin" TERM=dumb LANG=en_US.UTF-8 "${argv[@]}") \
            < /dev/null > "$raw" 2> "$TMP/stderr"
        rc=$?
        set -e
        finish=$EPOCHREALTIME
        elapsed_ms=$(awk -v s="$start" -v f="$finish" 'BEGIN {printf "%.3f", (f-s)*1000}')
        clean_rc=0
        status=clean
        parsed="$TMP/parsed.$requested.$round.tsv"
        : > "$parsed"
        if ((rc == 124)); then
            status=PROBE_FAILED
            clean_rc=$rc
            watchdog_hits=$((watchdog_hits + 1))
            printf 'WATCHDOG_HIT\t%s round %s\twatchdog timeout at %ss\telapsed_ms=%s\n' "$requested" "$round" "$WATCHDOG_SECONDS" "$elapsed_ms"
        elif ((rc != 0)); then
            status=PROBE_FAILED
            clean_rc=$rc
            printf 'PROBE_FAILED\t%s round %s\texit=%s\telapsed_ms=%s\n' "$requested" "$round" "$rc" "$elapsed_ms"
        elif ! parse_output "$raw" "__AGENTS_HUB_${nonce}_BEGIN__" "__AGENTS_HUB_${nonce}_END__" > "$parsed"; then
            status=PROBE_FAILED
            clean_rc=$rc
            printf 'PROBE_FAILED\t%s round %s\tinvalid nonce frame\texit=%s\telapsed_ms=%s\n' "$requested" "$round" "$rc" "$elapsed_ms"
        else
            alias_hits=$(awk -F '\t' -v c="$ALIAS_CANDIDATE" '$1==c {n++} END {print n+0}' "$parsed")
            alias_false_positives=$((alias_false_positives + alias_hits))
            # Any result outside the candidate roster is malformed. A missing
            # name in a clean batch is NOT_INSTALLED.
            if ((alias_hits > 0)); then
                status=PROBE_FAILED
                printf 'PROBE_FAILED\t%s round %s\talias candidate was reported\texit=%s\telapsed_ms=%s\n' "$requested" "$round" "$rc" "$elapsed_ms"
            elif awk -F '\t' -v allowed="${COMMANDS[*]} $WATCHDOG_CANDIDATE" '
                BEGIN {n=split(allowed,a," "); for(i=1;i<=n;i++) ok[a[i]]=1}
                !($1 in ok) || $2 !~ /^\// || NF != 2 {bad=1}
                END {exit bad}
            ' "$parsed"; then
                tty_path=$(awk -F '\t' -v c="$WATCHDOG_CANDIDATE" '$1==c {print $2}' "$parsed")
                if [[ "$tty_path" != "$TMP/home/bin/$WATCHDOG_CANDIDATE" ]]; then
                    status=PROBE_FAILED
                    printf 'PROBE_FAILED\t%s round %s\twatchdog candidate was not discovered\n' "$requested" "$round"
                fi
            else
                status=PROBE_FAILED
                printf 'PROBE_FAILED\t%s round %s\tmalformed candidate result\n' "$requested" "$round"
            fi
        fi
        if ((rc != 0)) || [[ "$status" != clean ]]; then
            printf '%s\n' "--- $requested round $round stdout ---" >&2
            sed -n 'l' "$raw" >&2
            printf '%s\n' "--- $requested round $round stderr ---" >&2
            sed -n 'l' "$TMP/stderr" >&2
        fi
        if ((rc == 0)) && [[ "$status" == clean ]]; then
            clean_found=$((clean_found + 1))
            clean_by_shell+=("$elapsed_ms")
            if ((fallback == 0)); then
                clean_native_ms+=("$elapsed_ms")
            else
                clean_fallback_ms+=("$elapsed_ms")
            fi
        fi
        while IFS=$'\t' read -r candidate path; do
            [[ -n "$candidate" ]] || continue
            if ((rc == 0)) && [[ "$status" == clean ]]; then
                candidate_status=FOUND
            elif [[ -n "$path" ]]; then
                candidate_status=PROBE_FAILED
            else
                candidate_status=NOT_INSTALLED
            fi
            printf 'result\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
                "$round" "$requested" "$shell" "$fallback" "$status" "$rc" "$elapsed_ms" "$clean_rc" \
                "$candidate" "$candidate_status" "$path" "$(raw_field "$raw")" >> "$RAW_FILE"
        done < "$parsed"
        if ((rc != 0)) || [[ "$status" != clean ]]; then
            for candidate in "${COMMANDS[@]}" "$ALIAS_CANDIDATE" "$WATCHDOG_CANDIDATE"; do
                printf 'result\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
                    "$round" "$requested" "$shell" "$fallback" "$status" "$rc" "$elapsed_ms" "$clean_rc" \
                    "$candidate" PROBE_FAILED '' "$(raw_field "$raw")" >> "$RAW_FILE"
            done
        fi
        if ((rc == 0)) && [[ "$status" == clean ]]; then
            for candidate in "${COMMANDS[@]}" "$ALIAS_CANDIDATE" "$WATCHDOG_CANDIDATE"; do
                if ! awk -F '\t' -v c="$candidate" '$1==c {found=1} END {exit !found}' "$parsed"; then
                    printf 'result\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
                        "$round" "$requested" "$shell" "$fallback" "$status" "$rc" "$elapsed_ms" "$clean_rc" \
                        "$candidate" NOT_INSTALLED '' "$(raw_field "$raw")" >> "$RAW_FILE"
                fi
            done
        fi
        # Record one batch row even when a bad frame yielded no candidate rows.
        printf 'batch\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t\t\t\t%s\n' \
            "$round" "$requested" "$shell" "$fallback" "$status" "$rc" "$elapsed_ms" "$clean_rc" "$(raw_field "$raw")" >> "$RAW_FILE"
    done
done

# Watchdog proof: a nonce-framed batch must not open /dev/tty. With stdin
# closed and setsid removing the controlling terminal, the fixture cannot
# block. Only a run that met the 5 s watchdog (exit 124) counts as a hang;
# other PROBE_FAILED causes are not attributed to /dev/tty.
for record in zsh bash fish; do
    fallback_flag=$(awk -F '\t' -v s="$record" '$1=="batch" && $3==s {print $5; exit}' "$RAW_FILE")
    if [[ "$fallback_flag" == 1 ]]; then fallback_text=/bin/sh; else fallback_text=none; fi
    printf 'SUMMARY\t%s\tfallback=%s\tclean_rounds=%s/%s\n' "$record" "$fallback_text" \
        "$(awk -F '\t' -v s="$record" '$1=="batch" && $3==s && $6=="clean" {n++} END {print n+0}' "$RAW_FILE")" "$ROUNDS"
done

verifier_verdict=SKIPPED
verifier_path="$ROOT/target/step0-verify"
found_paths_count=0
if command -v rustc >/dev/null 2>&1; then
    if rustc --edition 2024 "$ROOT/scripts/step0-verify.rs" -o "$verifier_path" > "$TMP/rustc.log" 2>&1; then
        awk -F '\t' '$1=="result" && $11=="FOUND" {print $12}' "$RAW_FILE" | sort -u > "$TMP/found-paths.txt"
        found_paths_count=$(wc -l < "$TMP/found-paths.txt" | tr -d ' ')
        if [[ -s "$TMP/found-paths.txt" ]]; then
            "$verifier_path" < "$TMP/found-paths.txt" > "$TMP/verified.tsv"
            if awk -F '\t' '$2 != "VERIFIED" {bad=1} END {exit bad}' "$TMP/verified.tsv"; then
                verifier_verdict=PASS
            else
                verifier_verdict=FAIL
            fi
        else
            verifier_verdict=NO_FOUND_PATHS
        fi
    else
        verifier_verdict=FAIL
        cat "$TMP/rustc.log" >&2
    fi
fi
printf 'VERDICT\trust_file_verification\tpaths=%s\t%s\n' "$found_paths_count" "$verifier_verdict"

if ((${#clean_native_ms[@]} > 0)); then
    native_median=$(median_ms "${clean_native_ms[@]}")
    native_p95=$(p95_ms "${clean_native_ms[@]}")
    if awk -v m="$native_median" -v p="$native_p95" 'BEGIN {exit !(m < 150 && p < 150)}'; then
        native_latency_verdict=PASS
    else
        native_latency_verdict=FAIL
    fi
else
    native_median=
    native_p95=
    native_latency_verdict=NO_SAMPLES
fi
if ((${#clean_fallback_ms[@]} > 0)); then
    fallback_median=$(median_ms "${clean_fallback_ms[@]}")
    fallback_p95=$(p95_ms "${clean_fallback_ms[@]}")
    if awk -v m="$fallback_median" -v p="$fallback_p95" 'BEGIN {exit !(m < 150 && p < 150)}'; then
        fallback_latency_verdict=PASS
    else
        fallback_latency_verdict=FAIL
    fi
else
    fallback_median=
    fallback_p95=
    fallback_latency_verdict=NO_SAMPLES
fi
if ((${#clean_by_shell[@]} > 0)); then
    median=$(median_ms "${clean_by_shell[@]}")
    p95=$(p95_ms "${clean_by_shell[@]}")
else
    median=
    p95=
fi
if [[ -n "$median" && -n "$p95" ]] && awk -v m="$median" -v p="$p95" 'BEGIN {exit !(m < 150 && p < 150)}'; then
    latency_verdict=PASS
else
    latency_verdict=FAIL
fi
if ((alias_false_positives == 0)); then alias_verdict=PASS; else alias_verdict=FAIL; fi
if ((watchdog_hits == 0)); then tty_verdict=PASS; else tty_verdict=FAIL; fi
printf 'VERDICT\tlatency_native\tsamples=%s\tmedian_ms=%s\tp95_ms=%s\tthreshold=<150ms\t%s\n' "${#clean_native_ms[@]}" "$native_median" "$native_p95" "$native_latency_verdict"
printf 'VERDICT\tlatency_fallback\tsamples=%s\tmedian_ms=%s\tp95_ms=%s\tthreshold=<150ms\t%s\n' "${#clean_fallback_ms[@]}" "$fallback_median" "$fallback_p95" "$fallback_latency_verdict"
printf 'VERDICT\tlatency\tmedian_ms=%s\tp95_ms=%s\tthreshold=<150ms\t%s\n' "$median" "$p95" "$latency_verdict"
printf 'VERDICT\talias_false_positives\tcount=%s\tthreshold=0\t%s\n' "$alias_false_positives" "$alias_verdict"
printf 'VERDICT\tdev_tty_hangs\tcount=%s\tthreshold=0\t%s\n' "$watchdog_hits" "$tty_verdict"
printf 'RAW_OUTPUT\t%s\n' "$RAW_FILE"
if [[ "$latency_verdict" == PASS && "$alias_verdict" == PASS && "$tty_verdict" == PASS && "$verifier_verdict" != FAIL ]]; then
    exit 0
fi
exit 1
