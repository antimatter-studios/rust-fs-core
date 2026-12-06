#!/usr/bin/env bash
# merge-queue-passed.sh -- did the merge queue already pass this commit?
#
# Prints `true` only when this repository has a merge_group run whose head_sha
# is this commit and whose conclusion is success, and `false` on every other
# answer: no such run, a run that failed or is still running, a run on another
# commit, no repository or commit to ask about, no authenticated gh, and an API
# error. A caller that answers `true` skips a whole pipeline, so only proof
# may answer it: a doubt answers `false` and costs a run, never a test that
# should have run.
#
# GitHub fast-forwards main to the merge_group commit it tested, so on a push
# to main this is the proof that the pipeline about to run is the one the
# queue already ran on the same bytes. It proves nothing about any other
# event, and a caller must not ask it for one.
#
# Usage: run from the checkout of the repository it is about.
#
# Inputs, each with the value GitHub Actions gives it:
#   MERGE_QUEUE_PASSED_SHA    the commit (default: $GITHUB_SHA)
#   MERGE_QUEUE_PASSED_REPO   the repository (default: $GITHUB_REPOSITORY)
#   MERGE_QUEUE_PASSED_GH     the gh command (default: gh; the test sets
#                             a stub, so a test never reaches the API)
#
#   bash scripts/merge-queue-passed.sh
set -uo pipefail

sha="${MERGE_QUEUE_PASSED_SHA:-${GITHUB_SHA:-}}"
repo="${MERGE_QUEUE_PASSED_REPO:-${GITHUB_REPOSITORY:-}}"
gh="${MERGE_QUEUE_PASSED_GH:-gh}"

# The only answer that skips is a proof, so every doubt leaves here.
doubt() {
    [ -n "${1:-}" ] && echo "merge-queue-passed: $1" >&2
    printf 'false\n'
    exit 0
}

[ -n "$sha" ] || doubt "no commit to look up (set GITHUB_SHA)"
[ -n "$repo" ] || doubt "no repository to look up (set GITHUB_REPOSITORY)"
command -v "$gh" >/dev/null 2>&1 || doubt "$gh is not installed"

# `head_sha` also narrows the answer at the API. The rows are filtered again
# here, because a filter the API ignored must never be taken for proof: a run
# on another commit, a failed run and a run still going all print `false`.
rows="$("$gh" api \
    "repos/$repo/actions/runs?event=merge_group&head_sha=$sha&per_page=100" \
    --jq '.workflow_runs[] | "\(.head_sha) \(.conclusion // "-")"' 2>/dev/null)" ||
    doubt "the API request failed (no token, no network, or no such repository)"

if printf '%s\n' "$rows" |
    awk -v sha="$sha" '$1 == sha && $2 == "success" { passed = 1 } END { exit !passed }'; then
    printf 'true\n'
else
    doubt "no successful merge_group run on $sha"
fi
