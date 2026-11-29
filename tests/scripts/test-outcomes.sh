#!/usr/bin/env bash
# test-outcomes.sh -- scripts/test-outcomes.py names every test a cargo log ran,
# with its outcome, and refuses a log that does not account for every test it
# says it ran. Checked against a synthetic log, so it needs no build.
#
#   bash tests/scripts/test-outcomes.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TOOL="$REPO/scripts/test-outcomes.py"
fails=0
ok()   { echo "ok $*"; }
fail() { echo "not ok $*" >&2; fails=$(( fails + 1 )); }

work="$(mktemp -d "${TMPDIR:-/tmp}/test-outcomes.XXXXXX")"
trap 'rm -rf "$work"' EXIT

esc=$'\x1b'
cat > "$work/a.log" <<LOG
${esc}[1m${esc}[92m     Running${esc}[0m unittests src/lib.rs (target/debug/deps/rust_fs-6f5551945c596528)

running 2 tests
test tree::tests::reads ... ok
test shared_name ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s

${esc}[1m${esc}[92m     Running${esc}[0m tests/readback.rs (target/debug/deps/readback-0123456789abcdef)

running 3 tests
test shared_name ... ok
test slow_one ... ignored, needs the VM
test broken ... FAILED

test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s

   Doc-tests rust_fs

running 1 test
test src/lib.rs - open (line 12) ... ok
LOG

want=$(printf '%s\n' \
    $'Doc-tests rust_fs::src/lib.rs - open (line 12)\tok' \
    $'tests/readback.rs::broken\tFAILED' \
    $'tests/readback.rs::shared_name\tok' \
    $'tests/readback.rs::slow_one\tignored' \
    $'unittests src/lib.rs::shared_name\tok' \
    $'unittests src/lib.rs::tree::tests::reads\tok')
if got=$(python3 -I "$TOOL" list "$work/a.log") && [ "$got" = "$want" ]; then
    ok "list names every test by its target, with its outcome"
else
    fail "list names every test by its target, with its outcome"
fi

python3 -I "$TOOL" list "$work/a.log" "$work/a.tsv"
if python3 -I "$TOOL" compare "$work/a.tsv" "$work/a.tsv" >/dev/null; then
    ok "a list matches itself"
else
    fail "a list matches itself"
fi

sed 's/^test slow_one .*/test slow_one ... ok/' "$work/a.log" > "$work/changed.log"
python3 -I "$TOOL" list "$work/changed.log" "$work/changed.tsv"
if out=$(python3 -I "$TOOL" compare "$work/a.tsv" "$work/changed.tsv"); then
    fail "an outcome that changed is a difference"
elif grep -qxF $'changed\ttests/readback.rs::slow_one\tignored -> ok' <<< "$out"; then
    ok "an outcome that changed is a difference, and names the test"
else
    fail "an outcome that changed names the test"
fi

sed 's/^test broken .*/test renamed ... FAILED/' "$work/a.log" > "$work/renamed.log"
python3 -I "$TOOL" list "$work/renamed.log" "$work/renamed.tsv"
out=$(python3 -I "$TOOL" compare "$work/a.tsv" "$work/renamed.tsv")
status=$?
if [ "$status" -ne 0 ] && grep -qxF $'added\ttests/readback.rs::renamed\tFAILED' <<< "$out" &&
   grep -qxF $'removed\ttests/readback.rs::broken\tFAILED' <<< "$out"; then
    ok "a renamed test is one removed and one added"
else
    fail "a renamed test is one removed and one added"
fi

grep -v '^test slow_one ' "$work/a.log" > "$work/short.log"
if python3 -I "$TOOL" list "$work/short.log" "$work/short.tsv" 2>/dev/null; then
    fail "a target with fewer outcomes than it ran is refused"
elif [ -e "$work/short.tsv" ]; then
    fail "a refused log writes no list"
else
    ok "a target with fewer outcomes than it ran is refused, and writes no list"
fi

# A --quiet run prints a dot per test and names only what failed. The debug
# and coverage tiers here run that way (#518), with CRLF line ends on Windows.
cat > "$work/quiet.log" <<LOG
${esc}[1m${esc}[92m     Running${esc}[0m unittests src/lib.rs (target/debug/deps/fs_core-5ade526302dfb4aa)

running 3 tests
...
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s

${esc}[1m${esc}[92m     Running${esc}[0m tests/cache.rs (target/debug/deps/cache-58d50d104d453a6a)

running 3 tests
.Fi
failures:

---- reads_back stdout ----
thread 'reads_back' panicked at tests/cache.rs:9:5

failures:
    reads_back

test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s
LOG
awk '{ printf "%s\r\n", $0 }' "$work/quiet.log" > "$work/quiet-crlf.log"

want=$(printf '%s\n' \
    $'tests/cache.rs\t1 passed; 1 failed; 1 ignored' \
    $'tests/cache.rs::reads_back\tFAILED' \
    $'unittests src/lib.rs\t3 passed; 0 failed; 0 ignored')
if got=$(python3 -I "$TOOL" list "$work/quiet.log") && [ "$got" = "$want" ]; then
    ok "a quiet target is listed by its counts, and each failed test by name"
else
    fail "a quiet target is listed by its counts, and each failed test by name"
fi
if got=$(python3 -I "$TOOL" list "$work/quiet-crlf.log") && [ "$got" = "$want" ]; then
    ok "a log with CRLF line ends lists the same"
else
    fail "a log with CRLF line ends lists the same"
fi

sed 's/^test result: ok\. 3 passed/test result: ok. 2 passed/' "$work/quiet.log" > "$work/quiet-short.log"
if python3 -I "$TOOL" list "$work/quiet-short.log" >/dev/null 2>&1; then
    fail "a quiet target whose counts disagree with what it ran is refused"
else
    ok "a quiet target whose counts disagree with what it ran is refused"
fi

grep -v '^---- reads_back stdout ----' "$work/quiet.log" > "$work/quiet-unnamed.log"
if python3 -I "$TOOL" list "$work/quiet-unnamed.log" >/dev/null 2>&1; then
    fail "a quiet target with a failure it does not name is refused"
else
    ok "a quiet target with a failure it does not name is refused"
fi

grep -v '^test result:' "$work/quiet.log" > "$work/quiet-noresult.log"
if python3 -I "$TOOL" list "$work/quiet-noresult.log" >/dev/null 2>&1; then
    fail "a quiet target with no result line is refused"
else
    ok "a quiet target with no result line is refused"
fi

python3 -I "$TOOL" list "$work/quiet.log" "$work/quiet.tsv"
sed 's/^test result: ok\. 3 passed; 0 failed; 0 ignored/test result: ok. 2 passed; 0 failed; 1 ignored/' \
    "$work/quiet.log" > "$work/quiet-ignored.log"
python3 -I "$TOOL" list "$work/quiet-ignored.log" "$work/quiet-ignored.tsv"
if out=$(python3 -I "$TOOL" compare "$work/quiet.tsv" "$work/quiet-ignored.tsv"); then
    fail "a quiet pass that became an ignore is a difference"
elif grep -qxF $'changed\tunittests src/lib.rs\t3 passed; 0 failed; 0 ignored -> 2 passed; 0 failed; 1 ignored' <<< "$out"; then
    ok "a quiet pass that became an ignore is a difference, and names the target"
else
    fail "a quiet pass that became an ignore names the target"
fi

# scripts/tier-outcomes.sh is what CI runs: a list per tier, under tmp/logs.
mkdir -p "$work/tree/tmp/logs"
cp "$work/quiet.log" "$work/tree/tmp/logs/debug.log"
if (cd "$work/tree" && bash "$REPO/scripts/tier-outcomes.sh" debug >/dev/null) &&
   [ "$(cat "$work/tree/tmp/logs/debug-outcomes.tsv")" = "$want" ]; then
    ok "tier-outcomes.sh writes tmp/logs/<tier>-outcomes.tsv"
else
    fail "tier-outcomes.sh writes tmp/logs/<tier>-outcomes.tsv"
fi
if (cd "$work/tree" && bash "$REPO/scripts/tier-outcomes.sh" debug missing >/dev/null 2>&1); then
    fail "tier-outcomes.sh fails when a tier has no log"
else
    ok "tier-outcomes.sh fails when a tier has no log"
fi

: > "$work/empty.log"
if python3 -I "$TOOL" list "$work/empty.log" >/dev/null 2>&1; then
    fail "a log with no tests is refused"
else
    ok "a log with no tests is refused"
fi

[ "$fails" -eq 0 ]
