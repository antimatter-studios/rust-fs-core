#!/usr/bin/env bash
# Exercise the common and OS-specific floors against the combined harness and a quiet transcript.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/bin" "$TMP/repo/scripts" "$TMP/repo/.github" "$TMP/repo/tmp/logs"
cp "$ROOT/scripts/transfer-floors.sh" "$TMP/repo/scripts/"
cat > "$TMP/bin/uname" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$FAKE_UNAME"
STUB
chmod +x "$TMP/bin/uname"
export PATH="$TMP/bin:$PATH"

fail() { echo "$*" >&2; exit 1; }

run() {
    set +e
    output="$(FAKE_UNAME="$1" bash "$TMP/repo/scripts/transfer-floors.sh" "${@:2}" 2>&1)"
    status=$?
    set -e
}

floors="$TMP/repo/.github"
printf 'transfer_tree 1\r\n' > "$floors/transfer-test-floors.txt"
for os in linux macos windows; do
    [ -f "$ROOT/.github/transfer-$os-test-floors.txt" ] || fail "missing real $os floors"
    printf 'transfer_exclusive 2\r\n' > "$floors/transfer-$os-test-floors.txt"
done

mkdir -p "$TMP/repo/target/with spaces"
binary="$TMP/repo/target/with spaces/main-fixture"
cat > "$binary" <<'HARNESS'
#!/usr/bin/env bash
[ "$1" = --list ] || exit 2
cat tmp/logs/list-fixture
HARNESS
chmod +x "$binary"
log="$TMP/repo/tmp/logs/coverage.log"
list="$TMP/repo/tmp/logs/list-fixture"
printf 'transfer_tree::nested::case: test\r\ntransfer_exclusive::first: test\ntransfer_exclusive::second: test\n' > "$list"
transcript() {
    printf '    \033[32m Running\033[0m tests\\main.rs (target\\with spaces\\main-fixture)\r\n' > "$log"
    printf 'test result: ok. %s passed; 0 failed; %s ignored; 0 measured; %s filtered out; finished in 0.00s\r\n' "$@" >> "$log"
    printf '     Running tests/transfer_bounded.rs (target/other)\ntest result: ok. 100 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n' >> "$log"
}
transcript 3 0 0
for host in Linux:linux Darwin:macos MINGW64_NT-10.0:windows MSYS_NT-10.0:windows; do
    run "${host%:*}" coverage
    [ "$status" -eq 0 ] || fail "${host%:*}: exit $status: $output"
    [[ "$output" == *"transfer-${host#*:}-test-floors.txt"* ]] || fail "wrong host floors: $output"
done

for counts in '2 1 0' '2 0 1'; do
    read -r passed ignored filtered <<< "$counts"
    transcript "$passed" "$ignored" "$filtered"
    run Linux coverage
    [ "$status" -ne 0 ] || fail "an incomplete harness run passed"
    [[ "$output" == *"did not pass every test in tests/main.rs"* ]] || fail "$output"
done

transcript 2 0 1
split_result() {
    local summary
    summary="test result: ok. $1 passed; 0 failed; 0 ignored; 0 measured; $2 filtered out; finished in 0.00s"
    awk -v summary="$summary" '{ print } NR == 2 { print summary }' "$log" > "$log.split"
    mv "$log.split" "$log"
}
split_result 1 2
FS_CORE_SPLIT_MAIN=1 run Linux coverage
[ "$status" -eq 0 ] || fail "complementary host and guest runs failed: $output"

transcript 2 0 1
FS_CORE_SPLIT_MAIN=1 run Linux coverage
[ "$status" -ne 0 ] || fail "a missing guest run passed"
split_result 1 1
FS_CORE_SPLIT_MAIN=1 run Linux coverage
[ "$status" -ne 0 ] || fail "a guest run with a gap in its selection passed"

transcript 2 0 0
run Linux coverage
[ "$status" -ne 0 ] || fail "a count that disagrees with --list passed"
[[ "$output" == *"passed 2 tests in tests/main.rs, which lists 3 tests"* ]] || fail "$output"

transcript 3 0 0
printf 'transfer_tree::case: test\ntransfer_exclusive::first: test\ntransfer_exclusive_other::case: test\n' > "$list"
run Linux coverage
[ "$status" -ne 0 ] || fail "the wrong module counted toward the Linux floor"
[[ "$output" == *"transfer_exclusive executed 1 tests, floor is 2"* ]] || fail "$output"

transcript 2 0 0
printf 'transfer_exclusive::first: test\ntransfer_exclusive::second: test\n' > "$list"
run Linux coverage
[ "$status" -ne 0 ] || fail "a missing common module passed"
[[ "$output" == *"transfer_tree executed 0 tests, floor is 1"* ]] || fail "$output"

run Linux debug
[ "$status" -ne 0 ] || fail "a missing tier log passed"
[[ "$output" == *"debug.log is missing"* ]] || fail "$output"

run FreeBSD coverage
[ "$status" -ne 0 ] || fail "a host with no per-OS floors passed"
[[ "$output" == *"no per-OS transfer floors for FreeBSD"* ]] || fail "unnamed host: $output"

run Linux
[ "$status" -eq 2 ] || fail "a missing tier exited $status, expected 2"

echo "transfer-floors checks the completed suite against both common and host floors"
