#!/usr/bin/env bash
# The chore installer takes the newest release, and nothing here names a
# version to install.
#
# A version input was a number each consumer wrote down and then forgot: the
# default and the documented snippet both said 0.11.0 while the releases
# were at 0.24.0, so the installer fetched a year-old `chore` and no
# consumer's diff showed it. `.github/actions/install-chore` is this
# constellation's one copy of the asset naming, reached from a dozen
# repositories, so a default creeping back in changes what all of them run.
#
# The shape it must keep: no version input, the tag read from
# `releases/latest` (with the REST API as the second way when a proxy drops
# the redirect), the downloads taken from that tag so the tarball and its
# checksum describe one release, a retry on any error for each fetch, the
# ladder that tries both paths again after 60, 120 and 180 seconds (the
# storage host answered 504 for minutes on 2026-11-09,
# fs-linux-test-harness#212), the release's files fetched through the REST
# API's asset endpoint when the release download fails, checksum
# verification against that release's `checksums.txt`, and the Windows
# guard that fails rather than silently installing nothing.
#
# A gate that cannot fail is indistinguishable from no gate, so each check
# is driven again against a copy this test breaks itself.
#
#   bash tests/scripts/test-install-chore-latest.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ACTION="$REPO/.github/actions/install-chore/action.yml"

command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null || {
    echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2
    exit 1
}
[ -f "$ACTION" ] || { echo "FAIL  $ACTION is missing" >&2; exit 1; }

SCRIPT="$REPO/.github/actions/install-chore/install.sh"
[ -f "$SCRIPT" ] || { echo "FAIL  $SCRIPT is missing" >&2; exit 1; }

# The action's steps run install.sh, so its text stands in for the run block
# every check below reads and every mutation breaks.
python3 - "$ACTION" "$SCRIPT" <<'PY'
import sys, yaml

action, script = sys.argv[1:]


def checks(doc, quiet=False):
    """The installer's shape, one ok/FAIL line per property; the violations."""
    bad = []

    def want(condition, message):
        if condition:
            if not quiet:
                print("ok    " + message)
        else:
            bad.append(message)
            if not quiet:
                print("FAIL  " + message, file=sys.stderr)

    inputs = doc.get("inputs") or {}
    want("version" not in inputs,
         "install-chore takes no version input (its inputs: "
         f"{' '.join(sorted(inputs)) or 'none'})")

    steps = (doc.get("runs") or {}).get("steps") or [{}]
    run = steps[0].get("run") or ""

    want("releases/latest" in run and "url_effective" in run,
         "install-chore reads the newest tag from the releases/latest redirect")
    want("GITHUB_API_URL" in run and "tag_name" in run,
         "install-chore names the release through the REST API when the redirect fails")
    want("--retry-all-errors" in run,
         "install-chore retries a fetch on any error, not only a 5xx response")
    want('base="$repo/releases/download/$tag"' in run,
         "install-chore downloads the tarball and checksums from the tag it resolved")
    want('fetch -o "$work/checksums.txt" "$base/checksums.txt"' in run
         or ('try_asset checksums.txt "$work/checksums.txt"' in run
             and '(cd "$work" && printf \'%s\\n\' "$line" | check)' in run
             and "sha256sum -c" in run and "shasum -a 256 -c" in run),
         "install-chore verifies the tarball against that release's checksums.txt")
    want('for wait in 60 120 180 ""; do' in run and 'sleep "$wait"' in run,
         "install-chore waits 60, 120 and 180 seconds and tries a failed fetch again")
    want("releases\\/assets\\/" in run and "Accept: application/octet-stream" in run,
         "install-chore fetches the release's files through the REST API's asset"
         " endpoint when the release download fails")
    want("chore publishes linux and darwin builds only" in run,
         "install-chore fails on a runner it has no build for, rather than doing nothing")
    return bad


doc = yaml.safe_load(open(action)) or {}
for mode in ("fetch", "install"):
    called = f'bash "$GITHUB_ACTION_PATH/install.sh" {mode}'
    if not any(s.get("run") == called for s in doc["runs"]["steps"]):
        sys.exit(f"FAIL  no step of the action runs `{called}`")
doc["runs"]["steps"][0]["run"] = open(script).read()

# Each mutation breaks one property above, and the same checks must refuse
# it. A check that passes both the real file and a broken copy checks
# nothing, which is the failure mode this half exists for.
mutations = {
    "a version input is added back":
        lambda d: d["inputs"].__setitem__("version", {"default": "0.11.0"}),
    "--retry-all-errors is dropped":
        lambda d: d["runs"]["steps"][0].__setitem__(
            "run", d["runs"]["steps"][0]["run"].replace("--retry-all-errors", "")),
    "the downloads come from releases/latest again":
        lambda d: d["runs"]["steps"][0].__setitem__(
            "run", d["runs"]["steps"][0]["run"].replace(
                'base="$repo/releases/download/$tag"',
                'base="$repo/releases/latest/download"')),
    "the checksum line is replaced by true":
        lambda d: d["runs"]["steps"][0].__setitem__(
            "run", d["runs"]["steps"][0]["run"].replace(
                '(cd "$work" && printf \'%s\\n\' "$line" | check)', "true")),
    "the ladder never waits":
        lambda d: d["runs"]["steps"][0].__setitem__(
            "run", d["runs"]["steps"][0]["run"].replace(
                'for wait in 60 120 180 ""; do', 'for wait in ""; do')),
    "the REST API's asset endpoint is never used":
        lambda d: d["runs"]["steps"][0].__setitem__(
            "run", d["runs"]["steps"][0]["run"].replace(
                "Accept: application/octet-stream", "Accept: */*")),
}

failed = 0
if checks(doc):
    failed += 1

for name, mutate in mutations.items():
    copy = yaml.safe_load(yaml.safe_dump(doc))
    mutate(copy)
    if checks(copy, quiet=True):
        print("ok    the checks refuse a copy where " + name)
    else:
        print("FAIL  the checks pass a copy where " + name, file=sys.stderr)
        failed += 1

sys.exit(1 if failed else 0)
PY

rc=$?
if [ "$rc" -eq 0 ]; then
    echo "ok    install-chore installs the newest release, pins no version," \
         "and survives an outage of the release storage"
fi
exit "$rc"
