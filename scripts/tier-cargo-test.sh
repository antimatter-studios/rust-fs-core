#!/usr/bin/env bash
# Internal to tier.sh with FS_CORE_TIER_PRECOUNT=1. Keep Cargo's cold build and real test output
# in the budgeted transcript, and write only the list's scalar total beside it.
# Nothing here may change the tests' own result: a failed build, which is the
# tier's failure, is the only thing that stops the command from running.
set -uo pipefail

meta="$1"
shift
command=("$@")
cargo=("$1")
shift
if [[ "${1:-}" == +* ]]; then cargo+=("$1"); shift; fi
if [ "${cargo[0]##*/}" != cargo ] || [ "${1:-}" != test ]; then
    exec "${command[@]}"
fi
cargo+=(test)
shift
selected=0
while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
    # These modes change what the build and the run print, or run no libtest.
    case "$1" in
        -q|--quiet|-v|-vv|--verbose|--message-format|--message-format=*|--no-run|--doc) exec "${command[@]}" ;;
        --all-targets|--lib|--bins|--bin|--bin=*|--tests|--test|--test=*) selected=1 ;;
    esac
    cargo+=("$1")
    shift
done
# With Cargo's implicit selection, rustdoc can compile during test discovery.
[ "$selected" -eq 1 ] || exec "${command[@]}"
[ "$#" -eq 0 ] || shift

# Cargo colours its own status words when CARGO_TERM_COLOR=always.
ansi=$'\033''\[[0-9;]*m'
status_line="^([[:blank:]]|$ansi)*(Compiling|Downloading|Downloaded|Updating|Locking|Adding|Blocking)(${ansi})*[[:blank:]]"

# The run below prints its own `Finished` line and repeats the warnings of this
# workspace's crates, so the build logs only the lines a run on finished
# artifacts does not print. A failed build has no such run: it logs everything.
build_log() {
    local line held=""
    while IFS= read -r line || [ -n "$line" ]; do
        if [[ "$line" =~ $status_line ]]; then
            printf '%s\n' "$line"
        else
            held+="$line"$'\n'
        fi
    done
    printf '%s' "$held" > "$held_file"
}

held_file="$(mktemp)" || exec "${command[@]}"
"${cargo[@]}" --no-run 2>&1 | build_log
status=${PIPESTATUS[0]}
[ "$status" -eq 0 ] || cat "$held_file"
rm -f "$held_file"
[ "$status" -eq 0 ] || exit "$status"

# Reuse the same Cargo artifacts and runtime environment, including target
# runners and dynamic library paths. Stream the libtest list into one number.
# A failed or unrecognized list leaves the ordinary growing total available.
if total=$("${cargo[@]}" -- --list "$@" 2>/dev/null </dev/null | awk '
    { sub(/\r$/, "") }
    /: (test|benchmark)$/ { total++; next }
    /^[0-9]+ tests?, [0-9]+ benchmarks?$/ || /^$/ { next }
    { unexpected = 1 }
    END { if (unexpected) exit 1; print total + 0 }
'); then
    { printf 'tests_total=%s\n' "$total" >> "$meta"; } 2>/dev/null || true
fi

# The run itself is the tier's own command, with no pipe and no shell around it.
exec "${command[@]}"
