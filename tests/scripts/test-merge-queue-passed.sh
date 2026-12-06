#!/usr/bin/env bash
# merge-queue-passed.sh answers `true` only for a merge_group run on this
# commit that succeeded. Every other answer is `false`: a failed run, one still
# going, a run on another commit, no run at all, no token, an API error, and
# nothing to look up. A caller skips a whole pipeline on `true`, so a test that
# settles for less than proof would claim a run that never happened -- which is
# why every doubt is graded here, not only the pass.
#
# The API is a stub: it records the request and answers with the rows a real
# `gh api --jq` would print, filtered the same way, so a test never reaches
# the network and never needs a token.
#
#   bash tests/scripts/test-merge-queue-passed.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO/scripts/merge-queue-passed.sh"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

[ -f "$SCRIPT" ] || { echo "FAIL  scripts/merge-queue-passed.sh is missing" >&2; exit 1; }

# tmp/ is gitignored, so a fresh checkout does not have one.
mkdir -p "$REPO/tmp"
work="$(mktemp -d "$REPO/tmp/merge-queue-passed-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT

# The rows a real `gh api ... --jq '.workflow_runs[] | "\(.head_sha)
# \(.conclusion // "-")"'` prints, in the same shape.
stub="$work/gh"
cat >"$stub" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$FAKE_GH_ARGS"
case "${FAKE_GH_FAILURE:-}" in
    token)
        echo "gh: To use GitHub CLI in a GitHub Actions workflow, set the GH_TOKEN environment variable." >&2
        exit 4 ;;
    error)
        echo "gh: HTTP 502: Bad Gateway" >&2
        exit 1 ;;
esac
printf '%s' "${FAKE_GH_ANSWER:-}"
STUB
chmod +x "$stub"

# ask WANT DESCRIPTION [ROWS] [FAILURE]: run against the stub, with the
# repository and commit set. FAILURE is `token` or `error`.
ask() {
    local want="$1" what="$2" rows="${3-}" failure="${4-}" got
    : >"$work/args"
    got="$(env -u GITHUB_SHA -u GITHUB_REPOSITORY \
        FAKE_GH_ARGS="$work/args" FAKE_GH_ANSWER="$rows" FAKE_GH_FAILURE="$failure" \
        MERGE_QUEUE_PASSED_GH="$stub" MERGE_QUEUE_PASSED_REPO=owner/repo \
        MERGE_QUEUE_PASSED_SHA="$SHA" \
        bash "$SCRIPT" 2>/dev/null)"
    if [ "$got" = "$want" ]; then
        ok "$what: $want"
    else
        fail "$what: wanted $want, got '$got' for rows '$rows' failure '$failure'"
    fi
}

SHA=abc123
ask true "a successful run on this commit" "abc123 success
"
ask true "a failed attempt that a retry passed" "abc123 failure
abc123 success
"
ask false "a run that failed" "abc123 failure
"
ask false "a run that is still going" "abc123 -
"
ask false "a run on another commit" "def456 success
"
ask false "a run on this commit among others" "def456 success
abc123 failure
"
ask false "no merge_group run at all" ""
ask false "no token" "" token
ask false "an API error" "" error

# The request: the merge group event, narrowed to this commit, in this
# repository. A query that used another event would accept the queue's run
# for a pull request that was never queued.
asked="$(cat "$work/args")"
for want in 'repos/owner/repo/actions/runs' 'event=merge_group' "head_sha=$SHA"; do
    case "$asked" in
        *"$want"*) ok "the request names $want" ;;
        *) fail "the request does not name $want: $asked" ;;
    esac
done

# Nothing to look up: no commit, no repository, and no gh. Each answers
# `false` without asking the API.
for missing in sha repo gh; do
    : >"$work/args"
    case "$missing" in
        sha)
            got="$(env -u GITHUB_SHA -u GITHUB_REPOSITORY \
                FAKE_GH_ARGS="$work/args" MERGE_QUEUE_PASSED_GH="$stub" \
                MERGE_QUEUE_PASSED_REPO=owner/repo \
                bash "$SCRIPT" 2>/dev/null)" ;;
        repo)
            got="$(env -u GITHUB_SHA -u GITHUB_REPOSITORY \
                FAKE_GH_ARGS="$work/args" MERGE_QUEUE_PASSED_GH="$stub" \
                MERGE_QUEUE_PASSED_SHA="$SHA" \
                bash "$SCRIPT" 2>/dev/null)" ;;
        gh)
            got="$(env -u GITHUB_SHA -u GITHUB_REPOSITORY \
                FAKE_GH_ARGS="$work/args" MERGE_QUEUE_PASSED_GH="$work/no-such-gh" \
                MERGE_QUEUE_PASSED_REPO=owner/repo MERGE_QUEUE_PASSED_SHA="$SHA" \
                bash "$SCRIPT" 2>/dev/null)" ;;
    esac
    if [ "$got" = false ] && [ ! -s "$work/args" ]; then
        ok "no $missing: false, and the API was not asked"
    else
        fail "no $missing: wanted false with no request, got '$got' with '$(cat "$work/args")'"
    fi
done

if [ "$fails" -gt 0 ]; then
    echo "test-merge-queue-passed: $fails check(s) failed" >&2
    exit 1
fi
echo "PASS  merge-queue-passed says true only for a successful run on this commit"
