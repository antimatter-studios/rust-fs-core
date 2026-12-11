#!/usr/bin/env bash
# A release moves `latest` by itself (.github/workflows/latest.yml): a
# consumer takes `install-chore@latest`, so the tag names the newest
# release's commit and never a branch push. The tag goes to the highest
# stable vX.Y.Z (sort -V), so an older hotfix leaves it where it is, and
# only a release moves it: no dispatch, no schedule. A workflow that lost
# its tag trigger, or whose job stopped picking the highest release, would leave every
# consumer on the release it already has with nothing failing -- the silent
# pin the tag exists to avoid.
#
# Parsed as YAML, not scanned by line: a `run: |` block can hold text that
# looks like a trigger or a step, and a guard that misreads its input
# reports protection it is not providing.
#
#   bash tests/scripts/test-latest-tag-workflow.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required"
python3 -c 'import yaml' 2>/dev/null ||
    fail "the python3 yaml module is required (pip install pyyaml)"

# Every violation in the workflows named, one per line; nothing when clean.
scan() {
    python3 - "$@" <<'PY'
import re, sys, yaml

SHA = re.compile(r"^[^@\s]+@[0-9a-f]{40}$")

for path in sys.argv[1:]:
    where = path.rsplit("/", 1)[-1]
    doc = yaml.safe_load(open(path)) or {}

    # `on` is a key, and YAML 1.1 reads a bare one as a boolean.
    on = doc.get("on", doc.get(True))
    if not isinstance(on, dict):
        print(f"{where}: nothing is parsed as a trigger: {on}")
    else:
        push = on.get("push") or {}
        if push.get("tags") != ["v*"]:
            print(f"{where}: a tag push is not what triggers it: {push.get('tags')}")
        if push.get("branches"):
            print(f"{where}: a branch push triggers it: {push['branches']}")
        for other in ("workflow_dispatch", "schedule"):
            if other in on:
                print(f"{where}: {other} moves it, not only a release")

    jobs = doc.get("jobs") or {}
    job = jobs.get("latest")
    if not job:
        print(f"{where}: no job names latest: {', '.join(jobs)}")
        continue
    if job.get("runs-on") != "ubuntu-latest":
        print(f"{where}: latest does not run on ubuntu-latest: {job.get('runs-on')}")
    if (job.get("permissions") or {}).get("contents") != "write":
        print(f"{where}: latest cannot push: {job.get('permissions')}")

    checkout = [s for s in job.get("steps") or [] if "actions/checkout" in str(s.get("uses", ""))]
    if not checkout:
        print(f"{where}: latest has no checkout")
    for step in checkout:
        if not SHA.match(step["uses"]):
            print(f"{where}: {step['uses']} is not pinned to a commit SHA")
        with_ = step.get("with") or {}
        if with_.get("fetch-depth") not in (0, "0"):
            print(f"{where}: checkout fetches a shallow ref: {with_.get('fetch-depth')}")
        if with_.get("persist-credentials") not in (False, "false"):
            print(f"{where}: checkout leaves its token on disk")

    run = "\n".join(str(s.get("run", "")) for s in job.get("steps") or [])
    if "latest" not in run or "sort -V" not in run:
        print(f"{where}: the job never moves latest to the highest stable release")
    if "refs/tags/latest" not in run:
        print(f"{where}: the push does not name the tag's ref")
PY
}

SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/latest-tag-workflow.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

# --- 1. The scan refuses what it exists to refuse. ------------------------
#
# Without this a scan that matched nothing -- a wrong key, a job read as
# read-only -- would pass the real workflow having checked nothing.
cat > "$SANDBOX/branch.yml" <<'EOF'
on:
  push:
    branches: [main]
jobs:
  latest:
    runs-on: ubuntu-latest
    steps: [{run: "true"}]
EOF
cat > "$SANDBOX/shallow.yml" <<'EOF'
on: {push: {tags: ['v*']}, workflow_dispatch:}
jobs:
  latest:
    runs-on: ubuntu-latest
    permissions: {contents: write}
    steps:
      - uses: actions/checkout@v5
        with: {fetch-depth: 1}
      - run: |
          echo 'published at HEAD'
EOF

found="$(scan "$SANDBOX/branch.yml" "$SANDBOX/shallow.yml")" || fail "the scan itself failed"
expect=(
    "branch.yml: a tag push is not what triggers it: None"
    "branch.yml: a branch push triggers it: ['main']"
    "branch.yml: latest cannot push: None"
    "branch.yml: latest has no checkout"
    "branch.yml: the job never moves latest to the highest stable release"
    "branch.yml: the push does not name the tag's ref"
    "shallow.yml: actions/checkout@v5 is not pinned to a commit SHA"
    "shallow.yml: checkout fetches a shallow ref: 1"
    "shallow.yml: checkout leaves its token on disk"
    "shallow.yml: workflow_dispatch moves it, not only a release"
    "shallow.yml: the job never moves latest to the highest stable release"
    "shallow.yml: the push does not name the tag's ref"
)
for e in "${expect[@]}"; do
    grep -qF "$e" <<<"$found" || fail "the scan missed '$e':"$'\n'"$found"
done
count="$(grep -c . <<<"$found")"
[[ "$count" -eq ${#expect[@]} ]] ||
    fail "the scan found $count problems, expected ${#expect[@]}:"$'\n'"$found"

# --- 2. The real workflow. ----------------------------------------------
workflow="$REPO/.github/workflows/latest.yml"
[[ -f "$workflow" ]] || fail ".github/workflows/latest.yml is missing"

found="$(scan "$workflow")" || fail "the scan itself failed"
if [[ -n "$found" ]]; then
    echo "FAIL  a release no longer moves latest by itself:" >&2
    printf '%s\n' "$found" >&2
    exit 1
fi

echo "PASS  a tag push moves latest to the highest stable release, and never a branch"
