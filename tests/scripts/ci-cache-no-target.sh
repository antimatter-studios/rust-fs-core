#!/usr/bin/env bash
# ci-cache-no-target.sh -- no workflow caches target/ (#534). A cache that
# holds build output restores it into the job's disk and keeps a copy per key
# in the repository's cache storage. Swatinem/rust-cache caches target/ unless
# told not to, so every use must say `cache-targets: false` and use the
# `v0-rust-deps` prefix, and no actions/cache path may name target.
#
#   bash tests/scripts/ci-cache-no-target.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fails=0
ok()   { echo "ok $*"; }
fail() { echo "not ok $*" >&2; fails=$(( fails + 1 )); }

work="$(mktemp -d "${TMPDIR:-/tmp}/ci-cache-no-target.XXXXXX")"
trap 'rm -rf "$work"' EXIT

cat > "$work/check.py" <<'PY'
import sys
try:
    import yaml
except ImportError:
    sys.exit("python3 cannot import yaml: install PyYAML (apt-get install python3-yaml, or pip install pyyaml)")

bad = []
uses = 0
for path in sys.argv[1:]:
    with open(path, encoding="utf-8") as handle:
        jobs = (yaml.safe_load(handle) or {}).get("jobs", {})
    for job_id, job in jobs.items():
        for step in job.get("steps", []):
            action = str(step.get("uses", ""))
            given = step.get("with") or {}
            where = f"{path}: job {job_id}: {action}"
            if action.startswith("Swatinem/rust-cache@"):
                uses += 1
                if str(given.get("cache-targets", "true")).lower() != "false":
                    bad.append(f"{where} caches target/ (no `cache-targets: false`)")
                if given.get("prefix-key") != "v0-rust-deps":
                    bad.append(f"{where} does not use the `v0-rust-deps` prefix")
            elif action.startswith("actions/cache@") or action.startswith("actions/cache/"):
                uses += 1
                for line in str(given.get("path", "")).splitlines():
                    entry = line.strip().rstrip("/")
                    if entry == "target" or entry.startswith("target/") or entry.endswith("/target") or "/target/" in entry:
                        bad.append(f"{where} caches {line.strip()}")
if not uses:
    bad.append("no cache step was found, so nothing was checked")
if bad:
    print("\n".join(bad))
    sys.exit(1)
print(f"none of the {uses} cache steps holds target/")
PY

check() { python3 -I "$work/check.py" "$@"; }
workflows=("$REPO"/.github/workflows/*.yml)

if out="$(check "${workflows[@]}" 2>&1)"; then
    ok "$out"
else
    fail "a workflow caches target/: $out"
fi

# The guard can fail: each mutation below is a way target/ comes back.
mutate() {
    python3 -I - "$@" <<'PY'
import sys
source, target, old, new = sys.argv[1:]
text = open(source, encoding="utf-8").read()
if old not in text:
    sys.exit(f"the mutation found no {old!r} in {source}")
open(target, "w", encoding="utf-8").write(text.replace(old, new, 1))
PY
}
refused() {
    local what="$1" expected="$2" file="$3" out
    if out="$(check "$file" 2>&1)"; then
        fail "the guard accepted $what"
    elif grep -qF "$expected" <<< "$out"; then
        ok "the guard refuses $what"
    else
        fail "the guard refused $what for another reason: $out"
    fi
}
CI="$REPO/.github/workflows/ci.yml"

mutate "$CI" "$work/targets.yml" "cache-targets: false" "cache-targets: true" &&
    refused "cache-targets: true" "caches target/ (no \`cache-targets: false\`)" "$work/targets.yml"
mutate "$CI" "$work/default.yml" "          cache-targets: false
" "" &&
    refused "the default, which caches target/" "caches target/ (no \`cache-targets: false\`)" "$work/default.yml"
mutate "$CI" "$work/prefix.yml" "prefix-key: v0-rust-deps" "prefix-key: v0-rust" &&
    refused "the old prefix" "does not use the \`v0-rust-deps\` prefix" "$work/prefix.yml"
{
    cat "$CI"
    printf '\n  extra:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/cache@v4\n        with:\n          path: |\n            ~/.cargo/registry\n            target\n          key: extra\n'
} > "$work/actions-cache.yml"
refused "actions/cache of target" "caches target" "$work/actions-cache.yml"
printf 'jobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: true\n' > "$work/none.yml"
refused "a check of nothing" "no cache step was found" "$work/none.yml"

[ "$fails" -eq 0 ]
