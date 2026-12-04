#!/usr/bin/env bash
# Every test that makes loop devices through tests/support/mounted_loop.rs needs
# root, /dev/loop-control and a kernel that can mount what it makes. CI gives it
# those in the harness guest alone, through the list in ci-runner.sh. A test left
# off the list runs on the host runner instead, where it passes or fails by what
# that runner's /dev holds (#568). So each one must be listed.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
runner="$root/.github/actions/zfs-guest/ci-runner.sh"
listed="$(awk '/^guest_tests=\(/ { on = 1; next } on && /^\)/ { exit } on { print $1 }' "$runner")"
if [[ -z "$listed" ]]; then
    echo "no guest_tests list in $runner" >&2
    exit 1
fi

missing=()
found=0
for file in "$root"/tests/*.rs; do
    module="$(basename "$file" .rs)"
    # The last fn opened before each call to mounted_loop::enter is its test.
    while IFS= read -r name; do
        found=$((found + 1))
        if ! grep -Fxq "$module::$name" <<< "$listed"; then
            missing+=("$module::$name")
        fi
    done < <(awk '
        match($0, /^[[:space:]]*(pub[[:space:]]+)?fn[[:space:]]+[A-Za-z0-9_]+/) {
            name = substr($0, RSTART, RLENGTH)
            sub(/.*fn[[:space:]]+/, "", name)
        }
        /mounted_loop::enter\(/ && name != "" && !(name in seen) { seen[name] = 1; print name }
    ' "$file")
done

if (( found == 0 )); then
    echo "found no test that calls mounted_loop::enter; this check no longer looks in the right place" >&2
    exit 1
fi
if (( ${#missing[@]} )); then
    printf 'not in guest_tests of %s, so CI would run it on the host runner:\n' "${runner#"$root"/}" >&2
    printf '  %s\n' "${missing[@]}" >&2
    exit 1
fi
echo "all $found tests that make loop devices run in the harness guest"
