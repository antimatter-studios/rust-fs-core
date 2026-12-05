#!/usr/bin/env bash
# crate-is-on-crates-io.sh passes only when the packaged .crate is the file
# crates.io records, against a stubbed curl: the same file passes, another
# file fails, an index that never answers fails, and a late index is waited for.
#
#   bash tests/scripts/test-crate-is-on-crates-io.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v jq >/dev/null || { echo "FAIL  jq is required" >&2; exit 1; }

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

mkdir -p "$REPO/tmp"
SANDBOX="$(mktemp -d "$REPO/tmp/crate-check.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

crate_dir="$SANDBOX/crate"
mkdir -p "$crate_dir/target/package" "$SANDBOX/bin"
printf '[package]\nname = "demo"\nversion = "1.2.3"\n' > "$crate_dir/Cargo.toml"
printf 'the packaged crate' > "$crate_dir/target/package/demo-1.2.3.crate"
if command -v sha256sum >/dev/null; then
    good_sum="$(sha256sum "$crate_dir/target/package/demo-1.2.3.crate" | cut -d' ' -f1)"
else
    good_sum="$(shasum -a 256 "$crate_dir/target/package/demo-1.2.3.crate" | cut -d' ' -f1)"
fi

# The stub answers from $STUB_SUMS, one line per call: a checksum, or `fail`.
cat > "$SANDBOX/bin/curl" <<'STUB'
#!/usr/bin/env bash
n="$(cat "$STUB_COUNT" 2>/dev/null || echo 0)"; n=$((n + 1)); echo "$n" > "$STUB_COUNT"
for a in "$@"; do case "$a" in */crates/demo/1.2.3) url_ok=1 ;; esac; done
[ -n "${url_ok:-}" ] || exit 22
line="$(sed -n "${n}p" "$STUB_SUMS")"; [ -n "$line" ] || line="$(tail -n 1 "$STUB_SUMS")"
[ "$line" = fail ] && exit 22
printf '{"version":{"checksum":"%s"}}' "$line"
STUB
chmod +x "$SANDBOX/bin/curl"

# check SUMS...: run the script with the stub answering SUMS in turn.
check() {
    printf '%s\n' "$@" > "$SANDBOX/sums"
    rm -f "$SANDBOX/count"
    said="$(cd "$crate_dir" && PATH="$SANDBOX/bin:$PATH" STUB_SUMS="$SANDBOX/sums" \
        STUB_COUNT="$SANDBOX/count" CRATES_IO_TRIES=3 CRATES_IO_WAIT=0 \
        bash "$REPO/scripts/crate-is-on-crates-io.sh" 2>&1)"
    status=$?
}

check "$good_sum"
[ "$status" -eq 0 ] && grep -qF "is the crates.io download: sha256 $good_sum" <<<"$said" &&
    ok "the published file passes" || fail "the published file was refused ($status): $said"

check "$(printf '%064d' 0)"
[ "$status" -eq 1 ] && grep -qF "it is not attested" <<<"$said" &&
    ok "a different file fails" || fail "a different file passed ($status): $said"

check fail
[ "$status" -eq 1 ] && grep -qF "crates.io records nothing" <<<"$said" &&
    ok "an index that never answers fails" || fail "no answer passed ($status): $said"

check fail fail "$good_sum"
[ "$status" -eq 0 ] && ok "an index that answers on the third try is waited for" ||
    fail "a late index was not waited for ($status): $said"

rm "$crate_dir/target/package/demo-1.2.3.crate"
check "$good_sum"
[ "$status" -eq 1 ] && grep -qF "run cargo package first" <<<"$said" &&
    ok "a missing .crate fails" || fail "a missing .crate passed ($status): $said"

[ "$fails" -eq 0 ] || { echo "crate-is-on-crates-io: $fails case(s) failed" >&2; exit 1; }
echo "crate-is-on-crates-io: every case passed"
