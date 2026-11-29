#!/usr/bin/env bash
# Write tmp/logs/<tier>-outcomes.tsv for each tier named, then print what the
# build holds on this machine's disk.
#
#   bash scripts/tier-outcomes.sh TIER...
#
# Each list names every test the tier's log ran, with its outcome
# (scripts/test-outcomes.py), so two runs can be compared test by test. It
# reads the logs and runs nothing. Every tier is listed even when one fails,
# and a missing or incomplete log fails the script. The sizes come last, and
# never fail it.
set -u
[ "$#" -gt 0 ] || { echo "usage: tier-outcomes.sh TIER..." >&2; exit 2; }
# On Windows, `python3` may be the Store's placeholder, which runs nothing.
py=python3
python3 -c '' >/dev/null 2>&1 || py=python
status=0
for tier in "$@"; do
    "$py" -I "$(dirname "$0")/test-outcomes.py" list "tmp/logs/$tier.log" "tmp/logs/$tier-outcomes.tsv" || status=1
done
du -sh target target/*/deps tmp 2>/dev/null || true
exit "$status"
