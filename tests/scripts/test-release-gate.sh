#!/usr/bin/env bash
# release-gate holds a CALLER's release.yml the way every repository runs it:
# `bash ../rust-fs-core/scripts/release-gate.sh` from its own root.
#
# Each case builds a caller tree beside a throwaway core repository that holds
# release-gate.sh and one tag, so the release-cli pin is compared with a real
# tag's commit. A gate that cannot fail is no gate, so every refusal is proved
# against a tree that earns it, and the passing tree is not this repository's.
#
# This is a shell test because the gate needs python3's yaml module, which the
# ubuntu job running these provides.
#
#   bash tests/scripts/test-release-gate.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null ||
    { echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2; exit 1; }

mkdir -p "$REPO/tmp"
SANDBOX="$(mktemp -d "$REPO/tmp/release-gate.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

# A core with the gate and one tag, v9.9.9.
CORE="$SANDBOX/rust-fs-core"
mkdir -p "$CORE/scripts"
cp "$REPO/scripts/release-gate.sh" "$CORE/scripts/"
git -C "$CORE" init -q
git -C "$CORE" add -A
git -C "$CORE" -c user.name=t -c user.email=t@example.invalid commit -qm core
git -C "$CORE" tag v9.9.9
TAG_SHA="$(git -C "$CORE" rev-parse HEAD)"
OTHER_SHA="0123456789abcdef0123456789abcdef01234567"
ATTEST_SHA="4d101475d8b20a2381f78447822ac1eab6504dd8"

CHORES='vars:
  FS_CORE_REF: v9.9.9
'

GOOD="name: release
on:
  push:
    tags: ['v*']
permissions:
  contents: read
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - run: |
          cargo test
          echo \"this job gates cargo publish\"
  publish:
    needs: test
    runs-on: ubuntu-latest
    permissions:
      id-token: write
      attestations: write
      contents: write
    steps:
      - run: cargo package --no-verify
      - run: cargo publish
      - run: bash ../rust-fs-core/scripts/crate-is-on-crates-io.sh
      - uses: actions/attest-build-provenance@$ATTEST_SHA # v4.2.2
        with:
          subject-path: target/package/*.crate
  cli:
    needs: [test, publish]
    permissions:
      contents: write
      id-token: write
      attestations: write
    uses: antimatter-studios/rust-fs-core/.github/workflows/release-cli.yml@$TAG_SHA # v9.9.9
    with:
      core-ref: v9.9.9
      toolchain: 1.95.0
"

# caller NAME [CHORES]: a repository with its own release.yml (stdin) beside core.
caller() {
    local dir="$SANDBOX/$1"
    mkdir -p "$dir/.github/workflows"
    cat > "$dir/.github/workflows/release.yml"
    printf '%s' "${2-$CHORES}" > "$dir/chores.yml"
    echo "$dir"
}

# gate DIR: stdout+stderr in $said, status in $status.
gate() {
    said="$(cd "$1" && FS_CORE_CALLER="$1" bash "$CORE/scripts/release-gate.sh" 2>&1)"
    status=$?
}

# refused NAME WANT DESCRIPTION: the caller (stdin) is refused, naming WANT.
refused() {
    local name="$1" want="$2" what="$3" dir
    dir="$(caller "$name")"
    gate "$dir"
    if [ "$status" -eq 1 ] && grep -qF -- "$want" <<<"$said"; then
        ok "$what"
    else
        fail "$what: expected status 1 naming '$want', got $status:"$'\n'"$said"
    fi
}

# --- A caller that releases the family's way passes. ------------------------
dir="$(caller good <<<"$GOOD")"
gate "$dir"
if [ "$status" -eq 0 ] && grep -qF 'attests its crate, and calls release-cli' <<<"$said"; then
    ok "a caller that attests its crate and pins release-cli at its core tag passes"
else
    fail "a good caller was refused (status $status):"$'\n'"$said"
fi

# --- The attestation. --------------------------------------------------------
refused no-attest "0 actions/attest-build-provenance@<sha> steps" \
    "a publish job that attests nothing fails" <<<"$(
    python3 -c 'import sys; s=sys.stdin.read(); i=s.index("      - uses: actions/attest"); j=s.index("  cli:"); print(s[:i]+s[j:])' <<<"$GOOD")"
refused no-check "never runs ../rust-fs-core/scripts/crate-is-on-crates-io.sh" \
    "attesting a crate nobody compared with crates.io fails" \
    <<<"${GOOD/      - run: bash ..\/rust-fs-core\/scripts\/crate-is-on-crates-io.sh$'\n'/}"
refused local-check "runs a local scripts/crate-is-on-crates-io.sh" \
    "a caller's own copy of the crates.io check fails" \
    <<<"${GOOD/bash ..\/rust-fs-core\/scripts\/crate-is-on-crates-io.sh/bash scripts/crate-is-on-crates-io.sh}"
refused check-late "attests the crate before" \
    "attesting before the crates.io comparison fails" <<<"$(
    python3 -c '
import sys
s = sys.stdin.read()
check = "      - run: bash ../rust-fs-core/scripts/crate-is-on-crates-io.sh\n"
s = s.replace(check, "")
s = s.replace("          subject-path: target/package/*.crate\n",
              "          subject-path: target/package/*.crate\n" + check)
print(s)' <<<"$GOOD")"
refused attest-tag "which a moved tag can redirect" \
    "an attest action pinned by tag fails" \
    <<<"${GOOD/attest-build-provenance@$ATTEST_SHA/attest-build-provenance@v4}"
refused attest-subject "not 'target/package/*.crate'" \
    "attesting some other file fails" \
    <<<"${GOOD/subject-path: target\/package\/\*.crate/subject-path: dist/*}"
refused no-attestations-grant "without attestations: write" \
    "a publish job without attestations: write fails" \
    <<<"${GOOD/      attestations: write$'\n'      contents: write$'\n'    steps:/      contents: write$'\n'    steps:}"

# --- cargo publish, once. ----------------------------------------------------
refused two-publish "2 jobs run \`cargo publish\`" \
    "two jobs that publish fail" \
    <<<"$(sed 's/^          cargo test$/          cargo test \&\& cargo publish/' <<<"$GOOD")"
dir="$(caller dry-run <<<"${GOOD/          cargo test/          cargo publish --dry-run}")"
gate "$dir"
[ "$status" -eq 0 ] && ok "a dry run is not a publish" ||
    fail "a dry run counted as a publish (status $status):"$'\n'"$said"
refused no-publish "0 jobs run \`cargo publish\`" \
    "a release that publishes no crate, and does not say so, fails" \
    <<<"${GOOD/      - run: cargo publish$'\n'/}"
dir="$(caller declared-no-crate <<<"$(
    python3 -c '
import sys
s = sys.stdin.read()
i = s.index("  publish:"); j = s.index("  cli:")
s = s[:i] + s[j:]
s = s.replace("permissions:\n  contents: read\n",
              "permissions:\n  contents: read\nenv:\n  RELEASE_GATE_NO_CRATE: not on crates.io yet\n", 1)
s = s.replace("needs: [test, publish]", "needs: [test]")
print(s)' <<<"$GOOD")")"
gate "$dir"
[ "$status" -eq 0 ] && ok "a release that declares it publishes no crate passes" ||
    fail "a declared no-crate release was refused (status $status):"$'\n'"$said"
refused no-crate-but-publishes "RELEASE_GATE_NO_CRATE says no crate is published" \
    "declaring no crate while publishing one fails" \
    <<<"${GOOD/permissions:$'\n'  contents: read$'\n'jobs:/permissions:$'\n'  contents: read$'\n'env:$'\n'  RELEASE_GATE_NO_CRATE: x$'\n'jobs:}"

# --- Write grants. -----------------------------------------------------------
refused workflow-write "workflow-level permissions grant contents: write" \
    "a workflow-wide write grant fails" \
    <<<"${GOOD/permissions:$'\n'  contents: read$'\n'jobs:/permissions:$'\n'  contents: write$'\n'jobs:}"
refused test-write "job test publishes nothing and calls no release-cli, but holds contents: write" \
    "a write grant in a job that needs none fails" \
    <<<"${GOOD/  test:$'\n'    runs-on: ubuntu-latest/  test:$'\n'    permissions:$'\n'      contents: write$'\n'    runs-on: ubuntu-latest}"

# --- release-cli at the core tag. ---------------------------------------------
refused cli-other-sha "pin the workflow at the tag core-ref names" \
    "release-cli at a commit other than the core-ref tag's fails" \
    <<<"${GOOD/release-cli.yml@$TAG_SHA/release-cli.yml@$OTHER_SHA}"
refused cli-tag-pin "which a moved tag can redirect" \
    "release-cli pinned by tag fails" \
    <<<"${GOOD/release-cli.yml@$TAG_SHA/release-cli.yml@v9.9.9}"
refused cli-unknown-tag "tag v9.9.8 is not in" \
    "a core-ref this core does not have fails" <<<"$(
    sed 's/core-ref: v9.9.9/core-ref: v9.9.8/' <<<"$GOOD")"
dir="$(caller cli-off-pin "$(printf 'vars:\n  FS_CORE_REF: v9.9.8\n')" <<<"$GOOD")"
gate "$dir"
if [ "$status" -eq 1 ] && grep -qF 'pins FS_CORE_REF v9.9.8' <<<"$said"; then
    ok "a core-ref other than chores.yml's FS_CORE_REF fails"
else
    fail "core-ref and FS_CORE_REF disagreed and passed (status $status):"$'\n'"$said"
fi
refused no-cli "0 jobs call" \
    "a driver release that does not call release-cli fails" <<<"${GOOD%%  cli:*}"

# --- rust-fs-core itself passes on its own release.yml. -----------------------
said="$(cd "$REPO" && FS_CORE_CALLER="$REPO" bash "$REPO/scripts/release-gate.sh" 2>&1)"
status=$?
[ "$status" -eq 0 ] && ok "rust-fs-core's own release.yml passes" ||
    fail "rust-fs-core's own release.yml was refused (status $status):"$'\n'"$said"

[ "$fails" -eq 0 ] || { echo "release-gate: $fails case(s) failed" >&2; exit 1; }
echo "release-gate: every case passed"
