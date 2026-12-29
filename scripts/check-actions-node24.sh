#!/usr/bin/env bash
# No workflow or composite action runs an action that targets Node.js 20.
#
#   bash ../rust-fs-core/scripts/check-actions-node24.sh [ROOT]
#
# ROOT is the repository to read, by default the current directory. GitHub has
# deprecated Node.js 20: an action whose action.yml says `using: node20` works
# only while the runner forces it onto Node.js 24, and annotates every job
# that runs it (#672).
#
# The runtime is in the action's own repository and this reads no network, so
# the answer is the table below. An action it does not name FAILS: read its
# action.yml, then add its row. A commit pin is judged by the version comment
# beside it, and fails without one. A tag such as v5 is that major's newest.
#
# It refuses, rather than passes, a tree in which it finds no `uses:`.
#
# WHAT THIS CANNOT SEE: a version comment that is wrong, and the steps inside
# another repository's composite action or reusable workflow.
#
# Parsed as YAML, not scanned by line: a `run: |` block can hold text that
# looks like a `uses:` key.
set -uo pipefail

python3 -c 'import yaml' 2>/dev/null || {
    echo "check-actions-node24: python3 with PyYAML is required (apt-get install python3-yaml)" >&2
    exit 1
}
exec python3 -I - "${1:-.}" <<'PY'
import re, sys
from pathlib import Path

import yaml

COMPOSITE = None
# The first release whose action.yml says node24, read on 2026-12-23.
# COMPOSITE: no Node.js runtime of its own.
NODE24_SINCE = {
    "actions/attest-build-provenance": COMPOSITE,
    "actions/cache": (5, 0, 0),
    "actions/checkout": (5, 0, 0),
    "actions/download-artifact": (7, 0, 0),
    "actions/upload-artifact": (6, 0, 0),
    "antimatter-studios/agent-skills": COMPOSITE,
    "antimatter-studios/fs-linux-test-harness": COMPOSITE,
    "antimatter-studios/rust-fs-core": COMPOSITE,
    "dtolnay/rust-toolchain": COMPOSITE,
    "rust-lang/crates-io-auth-action": (1, 0, 4),
    "Swatinem/rust-cache": (2, 9, 0),
    "taiki-e/install-action": COMPOSITE,
}
VERSION = re.compile(r"v(\d+)(?:\.(\d+))?(?:\.(\d+))?$")


def problem(uses, text):
    """Why this reference is refused, or None."""
    if uses.startswith(("./", "docker://")):
        return None                     # scanned as a file; no Node.js at all
    path, _, ref = uses.partition("@")
    action = "/".join(path.split("/")[:2])
    if action not in NODE24_SINCE:
        return "is not in this check's table: read its action.yml and add it"
    since = NODE24_SINCE[action]
    if since is COMPOSITE:
        return None
    version = ref
    if re.fullmatch(r"[0-9a-f]{40}", ref):
        # The YAML parser drops comments, so the raw text answers this one.
        spelled = re.escape(uses) + r"[\"']?"
        comments = re.findall(spelled + r"[ \t]+#[ \t]*(v[\d.]*\d)", text)
        pins = re.findall(r"uses:[ \t]*[\"']?" + spelled, text)
        if len(set(comments)) != 1 or len(comments) != len(pins):
            return "is pinned to a commit with no one version named beside it"
        version = comments[0]
    match = VERSION.match(version)
    if not match:
        return f"names no version, so its Node.js is unknown ({version or 'no ref'})"
    # A part the tag leaves out is the newest there is.
    have = tuple(float("inf") if part is None else int(part) for part in match.groups())
    if have < since:
        first = ".".join(map(str, since))
        return f"targets a deprecated Node.js: v{first} is the first on Node.js 24"
    return None


root = Path(sys.argv[1])
seen, bad = 0, []
for path in sorted((root / ".github").rglob("*")):
    if path.suffix not in (".yml", ".yaml"):
        continue
    text = path.read_text(encoding="utf-8")
    doc = yaml.safe_load(text)
    if not isinstance(doc, dict):
        continue
    where = path.relative_to(root)
    runs = doc.get("runs") or {}
    using = str(runs.get("using", ""))
    if using.startswith("node") and using != "node24":
        bad.append(f"{where}: runs on {using}")
    jobs = list((doc.get("jobs") or {}).values())
    refs = [job["uses"] for job in jobs if job.get("uses")]
    for holder in jobs + [runs]:
        refs += [step["uses"] for step in holder.get("steps") or [] if step.get("uses")]
    seen += len(refs)
    for uses in sorted(set(refs)):
        why = problem(uses, text)
        if why:
            bad.append(f"{where}: {uses} (used {refs.count(uses)}x) {why}")
if not seen:
    bad.append("no `uses:` found under .github: nothing was checked")
if bad:
    print("check-actions-node24: .github runs an action not known to be on Node.js 24:", file=sys.stderr)
    print("\n".join(bad), file=sys.stderr)
    sys.exit(1)
print(f"check-actions-node24: none of the {seen} `uses:` under .github targets Node.js 20")
PY
