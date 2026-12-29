#!/usr/bin/env bash
# scripts/check-actions-node24.sh refuses each way an action can be on, or
# hide, a deprecated Node.js, refuses a tree with nothing to read, and passes
# this repository's own .github (#672).
#
#   bash tests/scripts/test-actions-node24.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CHECK="$REPO/scripts/check-actions-node24.sh"

fail() { echo "FAIL  $*" >&2; exit 1; }

mkdir -p "$REPO/tmp"
work="$(mktemp -d "$REPO/tmp/actions-node24.XXXXXX")"
trap 'rm -rf "$work"' EXIT HUP INT TERM

# --- 1. The check refuses what it exists to refuse. -----------------------
mkdir -p "$work"/{bad,good}/.github/{workflows,actions/local} \
    "$work/bad/.github/actions/js" "$work/none/.github/workflows" "$work/empty"
cat > "$work/bad/.github/workflows/w.yaml" <<'YML'
jobs:
  build:
    steps:
      - uses: actions/checkout@v4
      - uses: actions/checkout@v4
      - uses: actions/upload-artifact@v5
      - uses: actions/download-artifact@v6.0.0
      - uses: Swatinem/rust-cache@v2.8.2
      - uses: actions/checkout@main
      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830 # v4
      - uses: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09
      - uses: never/seen@v9
YML
cat > "$work/bad/.github/actions/local/action.yml" <<'YML'
runs:
  using: composite
  steps:
    - uses: actions/cache/restore@v4
YML
printf 'runs:\n  using: node20\n  main: index.js\n' > "$work/bad/.github/actions/js/action.yml"
cat > "$work/good/.github/workflows/w.yml" <<'YML'
jobs:
  call:
    uses: antimatter-studios/rust-fs-core/.github/workflows/branch-reap.yml@main
  build:
    steps:
      - uses: actions/checkout@v5
      - uses: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09 # v5.1.0
      - uses: actions/upload-artifact@v6.0.0
      - uses: actions/cache/save@v10
      - uses: ./.github/actions/local
      - uses: dtolnay/rust-toolchain@stable
      - run: |
          - uses: actions/checkout@v4
YML
printf 'jobs:\n  build:\n    steps:\n      - run: "true"\n' > "$work/none/.github/workflows/w.yml"

expect=(
    "w.yaml: actions/checkout@v4 (used 2x) targets a deprecated Node.js"
    "w.yaml: actions/upload-artifact@v5 (used 1x) targets a deprecated Node.js"
    "w.yaml: actions/download-artifact@v6.0.0 (used 1x) targets a deprecated Node.js"
    "w.yaml: Swatinem/rust-cache@v2.8.2 (used 1x) targets a deprecated Node.js"
    "w.yaml: actions/checkout@main (used 1x) names no version"
    "w.yaml: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830 (used 1x) targets a deprecated Node.js"
    "w.yaml: actions/checkout@fbc6f3992d24b796d5a048ff273f7fcc4a7b6c09 (used 1x) is pinned to a commit with no one version"
    "w.yaml: never/seen@v9 (used 1x) is not in this check's table"
    "local/action.yml: actions/cache/restore@v4 (used 1x) targets a deprecated Node.js"
    "js/action.yml: runs on node20"
)
found="$(bash "$CHECK" "$work/bad" 2>&1)" && fail "the check passed a tree on Node.js 20"
for e in "${expect[@]}"; do
    grep -qF "$e" <<<"$found" || fail "the check missed '$e':"$'\n'"$found"
done
count="$(grep -c '^\.github' <<<"$found")"
[[ "$count" -eq ${#expect[@]} ]] ||
    fail "the check found $count problems, expected ${#expect[@]}:"$'\n'"$found"

found="$(bash "$CHECK" "$work/good" 2>&1)" ||
    fail "the check refused actions on Node.js 24:"$'\n'"$found"

for tree in none empty; do
    found="$(bash "$CHECK" "$work/$tree" 2>&1)" && fail "the check passed a tree with no uses: ($tree)"
    [[ "$found" == *"nothing was checked"* ]] ||
        fail "the check refused the '$tree' tree for another reason:"$'\n'"$found"
done

# --- 2. This repository's workflows and composite actions. ----------------
bash "$CHECK" "$REPO" || fail "this repository's .github is not on Node.js 24"
echo "PASS  every action under .github runs on Node.js 24"
