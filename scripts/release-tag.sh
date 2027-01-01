#!/usr/bin/env bash
# release-tag.sh [COMMIT] -- tag the releases that landed up to COMMIT, and
# start the release workflow for each.
#
# Run by the workflow that follows a merge into main (docs/release-by-tag.md),
# with the full history and the tags fetched. It walks every first-parent
# commit after the highest vX.Y.Z tag, oldest first, and reads each subject --
# a squash merge's subject is its pull request's title. `feat:` and `fix:` are
# tagged with the next version; the rest are reported as making no release, in
# the log and in the job summary. Walking the range, not only COMMIT, is what
# keeps a merge-queue group, and a run that was cancelled or failed, from
# losing a release.
#
# A TAG PUSHED WITH A WORKFLOW'S OWN GITHUB_TOKEN STARTS NO WORKFLOW, but a
# workflow_dispatch made with that token does, so the release workflow is
# started explicitly (`gh workflow run`, which needs `actions: write` and
# GH_TOKEN). No other credential is involved.
#
# Run again on a commit that already carries its tag, it starts that tag's
# release again; release.yml already treats a published version as done.
#
#   RELEASE_REMOTE    where the tags are pushed (default origin)
#   RELEASE_WORKFLOW  the workflow started for each tag (default release.yml)
#   FS_CORE_CALLER    names the repository when it is not the current one.
set -euo pipefail

die() { echo "release-tag: $*" >&2; exit 1; }
[ $# -le 1 ] || { echo "usage: release-tag.sh [COMMIT]" >&2; exit 2; }

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
REMOTE="${RELEASE_REMOTE:-origin}"
WORKFLOW="${RELEASE_WORKFLOW:-release.yml}"

version() { FS_CORE_CALLER="$ROOT" bash "$HERE/release-version.sh" "$@"; }
say() {
    echo "release-tag: $*"
    [ -z "${GITHUB_STEP_SUMMARY:-}" ] || printf -- '- %s\n' "$*" >>"$GITHUB_STEP_SUMMARY"
}
dispatch() {
    (cd "$ROOT" && gh workflow run "$WORKFLOW" --ref "$1") ||
        die "$1 is pushed but its release did not start; run: gh workflow run $WORKFLOW --ref $1"
    say "$1: $WORKFLOW started"
}

commit="$(git -C "$ROOT" rev-parse --verify --quiet "${1:-HEAD}^{commit}")" ||
    die "'${1:-HEAD}' is not a commit"
current="$(version latest)"

if ! git -C "$ROOT" merge-base --is-ancestor "refs/tags/v$current" "$commit"; then
    git -C "$ROOT" merge-base --is-ancestor "$commit" "refs/tags/v$current" ||
        die "v$current and $commit are on different histories, so there is no telling what is unreleased"
fi

# Empty when COMMIT is the newest tag or behind it.
pending="$(git -C "$ROOT" rev-list --reverse --first-parent "refs/tags/v$current..$commit")"

if [ -z "$pending" ]; then
    existing="$(git -C "$ROOT" tag --points-at "$commit" -l 'v*.*.*')"
    if [ -z "$existing" ]; then
        say "nothing to tag: ${commit:0:12} is already behind v$current"
    else
        for tag in $existing; do dispatch "$tag"; done
    fi
    exit 0
fi

for sha in $pending; do
    title="$(git -C "$ROOT" log -1 --format=%s "$sha")"
    kind="$(version bump "$title")"
    if [ "$kind" = none ]; then
        say "no release for ${sha:0:12}: \"$title\" is neither feat: nor fix:"
        continue
    fi
    current="$(version after "$current" "$kind")"
    git -C "$ROOT" tag --no-sign "v$current" "$sha"
    if ! push_error="$(git -C "$ROOT" push --quiet "$REMOTE" "refs/tags/v$current" 2>&1)"; then
        printf '%s\n' "$push_error" >&2
        git -C "$ROOT" tag -d "v$current" >/dev/null
        case "$push_error" in
            *'without `workflows` permission'*)
                die "$REMOTE refused v$current for ${sha:0:12}: the tag-pushing token needs the \`workflows\` permission because the tagged history changes .github/workflows/ (GITHUB_TOKEN has none; use a GitHub App installation token with Workflows: Read and write, or a classic PAT with the workflow scope), then run again"
                ;;
            *)
                die "$REMOTE refused v$current for ${sha:0:12}; fetch the tags and run again"
                ;;
        esac
    fi
    say "v$current tags ${sha:0:12}: \"$title\""
    dispatch "v$current"
done
