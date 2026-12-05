#!/usr/bin/env bash
# tier.sh [--refuse-skips] [--refuse-ignored] LABEL LOG-NAME MAX-LINES MAX-BYTES -- COMMAND [ARG...]
# tier.sh [--refuse-skips] [--refuse-ignored] TIER -- COMMAND [ARG...]
# tier.sh progress [LOG-NAME | --guest]
#
# The family's tier runner: one quiet, budgeted test tier around
# output-budget.sh, writing tmp/logs/LOG-NAME.log in the repository it is run
# from. Every repository runs it in place, as
# `bash ../rust-fs-core/scripts/tier.sh ...`; none keeps a copy (#212).
set -euo pipefail

# Run in place from the caller's checkout of this crate (#212): the log is the
# caller's, and the budget wrapper is the one beside this file.
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CALLER="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"

# `progress` asks about the tiers instead of running one. With `--` after it, it
# is a tier's name like any other.
if [ "${1:-}" = progress ] && [ $# -le 2 ] && [ "${2:-}" != "--" ]; then
    shift
    FS_CORE_CALLER="$CALLER" exec bash "$HERE/tier-progress.sh" "$@"
fi

# A skipped test reads exactly like a passing one, and three repositories had
# grown these checks in their own copies of this file. Each fails (exit 66) a
# tier whose command PASSED; a command that failed keeps its own status, which
# has the better story to tell.
#
#   --refuse-skips    the run printed `SKIP:` lines
#   --refuse-ignored  libtest's own summaries report ignored tests: `cargo
#                     test` prints `N ignored` and exits 0, so a tier that
#                     stopped running half of itself is otherwise a green line
REFUSE_SKIPS=0
REFUSE_IGNORED=0
while :; do
    case "${1:-}" in
        --refuse-skips) REFUSE_SKIPS=1; shift ;;
        --refuse-ignored) REFUSE_IGNORED=1; shift ;;
        *) break ;;
    esac
done

USAGE="usage: tier.sh [--refuse-skips] [--refuse-ignored] LABEL LOG MAX-LINES MAX-BYTES -- CMD...
       tier.sh [--refuse-skips] [--refuse-ignored] TIER -- CMD..."

if [ "${2:-}" = "--" ]; then
    # THE TABLE FORM. The budget is the caller's own measured row in
    # scripts/tier-budgets.txt -- `TIER LINES BYTES`, `#` starting a comment
    # -- so a repository keeps one table as data and none of this logic. A
    # tier with no row is refused rather than run unbudgeted.
    TABLE="$CALLER/scripts/tier-budgets.txt"
    [ -f "$TABLE" ] || { echo "tier.sh: '$1' names a tier, and there is no $TABLE to find its budget in." >&2; exit 2; }
    row="$(sed 's/#.*//' "$TABLE" | awk -v t="$1" '$1 == t { print $2, $3; exit }')"
    [ -n "$row" ] || { echo "tier.sh: '$1' has no budget. Add a measured row to scripts/tier-budgets.txt." >&2; exit 2; }
    LABEL="$1"
    LOG_NAME="$1"
    MAX_LINES="${row% *}"
    MAX_BYTES="${row#* }"
    shift 1
else
    [ $# -ge 5 ] || { echo "tier.sh: $USAGE" >&2; exit 2; }
    LABEL="$1"
    LOG_NAME="$2"
    MAX_LINES="$3"
    MAX_BYTES="$4"
    shift 4
fi
[ "${1:-}" = "--" ] && shift
[ $# -gt 0 ] || { echo "tier.sh: no command" >&2; exit 2; }

case " ${CLI_ARGS:-} " in
    *" --verbose "*|*" -v "*) export OUTPUT_BUDGET_VERBOSE=1 ;;
esac
[ "${AM_FS_CORE_VERBOSE:-0}" = 1 ] && export OUTPUT_BUDGET_VERBOSE=1

LOG="$CALLER/tmp/logs/$LOG_NAME.log"
mkdir -p "$(dirname "$LOG")"

# WHAT tier-progress.sh READS, beside the log and never in it: a tier prints and
# logs what it did before. Neither write may fail a tier that is otherwise fine.
META="$CALLER/tmp/logs/$LOG_NAME.meta"
{ printf 'started=%s\nmax_lines=%s\npid=%s\n' "$(date +%s)" "$MAX_LINES" "$$" > "$META"; } 2>/dev/null || true
# shellcheck disable=SC2329  # called by the trap below
tier_ended() {
    { printf 'ended=%s\nstatus=%s\n' "$(date +%s)" "$1" >> "$META"; } 2>/dev/null || true
    # A passing run's durations are the next run's ETA (tmp/logs/LOG-NAME.history).
    [ "$1" = 0 ] || return 0
    FS_CORE_CALLER="$CALLER" bash "$HERE/tier-progress.sh" --record "$LOG_NAME" >/dev/null 2>&1 || true
}
trap 'tier_ended "$?"' EXIT

# Only tiers that invoke libtest directly can opt into a Cargo preflight.
if [ "${FS_CORE_TIER_PRECOUNT:-0}" = 1 ]; then
    set -- bash "$HERE/tier-cargo-test.sh" "$META" "$@"
fi
# A tier started by this tier's own tests decides for itself.
unset FS_CORE_TIER_PRECOUNT

set +e
bash "$HERE/output-budget.sh" \
    --log "$LOG" \
    --max-lines "$MAX_LINES" \
    --max-bytes "$MAX_BYTES" \
    --label "$LABEL" \
    -- "$@"
status=$?
set -e

if [ "$status" -eq 0 ] && [ "$REFUSE_SKIPS" = 1 ] && [ -f "$LOG" ]; then
    skips=$(grep -ac '^SKIP:' "$LOG" || true)
    if [ "${skips:-0}" -gt 0 ]; then
        echo "::error::$LABEL: $skips test(s) printed SKIP and were counted as passing. A skipped test is not a passing test; see $LOG" >&2
        grep -a '^SKIP:' "$LOG" | sed 's/^/    /' >&2
        exit 66
    fi
fi
if [ "$status" -eq 0 ] && [ "$REFUSE_IGNORED" = 1 ] && [ -f "$LOG" ]; then
    # `test result: ok. 37 passed; 0 failed; 2 ignored; ...`, one line per test
    # binary. Anchored at the start of a line, so output quoting the phrase is
    # not read as a verdict, and the count is the field BEFORE the word, so a
    # libtest that reorders the summary does not silently read zero.
    ignored="$(awk '
        /^test result:/ {
            for (i = 1; i <= NF; i++) if ($i == "ignored;" || $i == "ignored") sum += $(i - 1)
        }
        END { print sum + 0 }' "$LOG")"
    if [ "$ignored" -gt 0 ]; then
        echo "::error::$LABEL: $ignored test(s) ignored. A skipped test is not a passing test; see $LOG" >&2
        exit 66
    fi
fi
exit "$status"
