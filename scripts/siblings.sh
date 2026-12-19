#!/usr/bin/env bash
# siblings.sh -- check the calling repository's path siblings out at their
# pinned refs, and answer where each one is. Run it as `scripts/core.sh
# siblings`; this file is the only copy.
#
#   scripts/core.sh siblings [--expect NAME=SHA]... NAME URL REF [NAME URL REF...]
#   scripts/core.sh siblings --path NAME
#
# `--expect NAME=SHA` NAMES THE COMMIT A MOVING REF WAS RESOLVED TO. A driver
# that keys its fixtures on a harness commit (LINUX_HARNESS_SHA) passes it
# here, and the sibling is still fetched through its ref -- a mirror that
# refuses bare commits serves a tag but not a SHA -- and then the ref must
# carry that commit, or this fails naming both. The checkout is the named
# commit, not whatever the ref points at a moment later.
#
# ONE SHARED CHECKOUT, BESIDE THE MAIN TREE.
#
# A sibling lives at ../NAME, beside the main tree, and every worktree of
# every crate on the machine reaches the same one -- which is what a
# developer's ../rust-fs-core path and a cargo path dependency already
# name, and the whole point of siblings over submodules. A path built from
# this file's own location would be a different sibling from each
# worktree, and one machine would end up with hundreds of copies of core.
#
# THE CHECKOUT IS ONE, SO NOTHING HERE MAY MOVE IT OFF ITS BRANCH.
#
# Every worktree on the machine reads this checkout, so the ref it is on is
# everyone's, whatever the worktree that moved it was doing. On 2026-12-05
# the shared rust-fs-core beside rust-fs-erofs sat on
# `keep/test-support-file-volume` instead of the pinned scripts ref, and one
# integration test failed while the branch was fine. A process that changes
# this checkout's branch -- or leaves work in it -- is the bug, so this
# REFUSES rather than repairing around it: a checkout on a named branch
# other than main, or with uncommitted changes, is reported with the
# branch and every worktree that could own it, and nothing is fetched or
# moved. A worktree that needs another ref of a sibling makes one for
# itself with `git -C ../NAME worktree add <scratch>/<ref> <ref>`, and
# `git worktree remove` deletes it afterwards; it must not move this
# checkout. A per-worktree copy, `.siblings/NAME` inside a worktree, is not
# an answer either: it is outside git worktree management, uncleanable,
# and hundreds of them is the predictable end state. `scripts/stray-siblings.sh`
# finds the ones that were made anyway.
#
# A DETACHED CHECKOUT IS NOT A BRANCH. A driver's CI has no ../NAME at all
# and this script's own fetch-by-ref makes one, detached at its pinned tag,
# so detached is this script's doing and is left to the pin below.
#
# THE PIN IS A FLOOR, NOT A TARGET. A checkout at or ahead of the pinned ref
# is left exactly as it is, on whatever branch that is: the oldest pin must
# not rewind a newer checkout. Only a checkout genuinely below the floor is
# moved, and only by fast-forwarding a main that is already checked out.
# Anything else is reported for a human, because this is one checkout shared
# by every crate here.
#
# A DIRTY CHECKOUT IS NEVER MOVED. A checkout is destructive to
# uncommitted work, and refusing is the only safe answer.
#
# `--path NAME` NAMES NOTHING AND TOUCHES NOTHING. It prints where NAME's
# checkout is whether or not it exists, so `scripts/core.sh stage-siblings`
# stages it without guessing a path.
#
# THE CALLER'S OWN BOOTSTRAP. This file lives in the checkout it is about,
# so a repository with no sibling at all cannot run it to make the first
# one: a caller's `chore siblings` task checks the shared ../rust-fs-core
# out when it is missing, and calls this for everything after that.
set -euo pipefail

SIBLINGS_API_VERSION=1
if [ "${1:-}" = "--version" ]; then
    printf 'rust-fs-core-siblings %s\n' "$SIBLINGS_API_VERSION"
    exit 0
fi

usage() {
    echo "usage: scripts/core.sh siblings [--expect NAME=SHA]... NAME URL REF [NAME URL REF...]" >&2
    echo "       scripts/core.sh siblings --path NAME" >&2
    [ $# -eq 0 ] || echo "siblings: $*" >&2
    exit 2
}
die() {
    echo "siblings: $*" >&2
    exit 1
}

# --expect NAME=SHA, any number, before the siblings.
expect_names=()
expect_shas=()
while [ "${1:-}" = "--expect" ]; do
    [ $# -ge 2 ] || usage "--expect takes NAME=SHA."
    case "$2" in
        ?*=?*) ;;
        *) usage "--expect takes NAME=SHA, not '$2'." ;;
    esac
    expect_names+=("${2%%=*}")
    expect_shas+=("${2#*=}")
    shift 2
done
expected_of() {
    local i=0
    while [ "$i" -lt "${#expect_names[@]}" ]; do
        if [ "${expect_names[$i]}" = "$1" ]; then
            printf '%s\n' "${expect_shas[$i]}"
            return 0
        fi
        i=$((i + 1))
    done
    return 0
}
# The ref must carry the commit that was asked for: names both when it does
# not, and answers with the commit the checkout is to be at.
verify_expected() {
    local dir="$1" name="$2" ref="$3" tagged="$4" want full
    want="$(expected_of "$name")"
    if [ -z "$want" ]; then
        printf '%s\n' "$tagged"
        return 0
    fi
    full="$(git -C "$dir" rev-parse --verify --quiet "$want^{commit}" 2>/dev/null || true)"
    if [ -z "$full" ] || ! git -C "$dir" merge-base --is-ancestor "$full" "$tagged" 2>/dev/null; then
        echo "siblings: expected $name at $want, but $ref is $tagged, which does not carry it." >&2
        return 1
    fi
    printf '%s\n' "$full"
}

# The same rule every family script reads: FS_CORE_CALLER is the repository
# a run belongs to, set by scripts/core.sh, so a test can drive two.
CALLER="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
CALLER="$(cd "$CALLER" && pwd)"

# --git-common-dir names the main tree from a worktree AND from the main
# checkout; --path-format=absolute is required, not tidiness: without it a
# main checkout reports a bare `.git`. The sibling set lives beside the
# main tree, so every checkout of every crate agrees where that is.
common="$(git -C "$CALLER" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" ||
    die "$CALLER is not a git checkout."
# A DIRECTORY INSIDE A CHECKOUT IS NOT THE CALLER. git walks up, so a caller
# that is not a checkout at all answers with the one above it -- a caller under
# this repository's tmp/, say -- and the sibling set would then be the parent
# of THIS tree, which is another machine path entirely. The toplevel has to
# be the caller itself.
toplevel="$(git -C "$CALLER" rev-parse --show-toplevel 2>/dev/null || true)"
[ "$toplevel" = "$CALLER" ] ||
    die "$CALLER is not the top of a git checkout."
MAIN="$(cd "$common/.." && pwd)"
ROOT="$(dirname "$MAIN")"

# Where NAME's checkout is, whether or not it exists.
path_of() {
    local name="$1"
    case "$name" in
        "" | . | .. | .git | */*) usage "'$name' is not a sibling's directory name." ;;
    esac
    printf '%s/%s\n' "$ROOT" "$name"
}

if [ "${1:-}" = "--path" ]; then
    [ $# -eq 2 ] || usage "--path takes one name."
    path_of "$2"
    exit 0
fi

[ $# -gt 0 ] || usage
[ $(($# % 3)) -eq 0 ] || usage "name each sibling as NAME URL REF."

args=("$@")
names=()
i=0
while [ "$i" -lt "${#args[@]}" ]; do
    names+=("${args[$i]}")
    i=$((i + 3))
done
for name in "${names[@]}"; do
    path_of "$name" >/dev/null
done

# What the checkout is: the branch, or a detached HEAD this script's own
# fetch-by-ref made. Anything else is a worktree that moved it.
state_of() {
    local dir="$1" branch
    branch="$(git -C "$dir" rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
    if [ "$branch" = "HEAD" ]; then
        printf 'detached at %s\n' "$(git -C "$dir" rev-parse --short HEAD)"
    else
        printf "on '%s'\n" "$branch"
    fi
}

# The worktrees that could have moved it, as `git worktree list` reports
# them: the one whose HEAD holds the branch is the one that moved it.
worktrees_of() {
    git -C "$1" worktree list 2>/dev/null | sed 's/^/          /' || true
}

# The guard, before anything is fetched or moved: this checkout is read by
# every worktree on the machine, and a run that repaired around a branch
# someone changed would hide the change instead of reporting it.
refuse_if_moved() {
    local dir="$1" state branch
    state="$(state_of "$dir")"
    case "$state" in
        "on 'main'" | detached*) ;;
        *)
            {
                echo "siblings: $dir is $state, not on main."
                echo "          These are its worktrees, and one of them moved it:"
                worktrees_of "$dir"
                echo "          A different ref of a sibling is a 'git worktree add' of it:"
                echo "          make one, and never move this checkout."
            } >&2
            exit 1
            ;;
    esac
    if [ -n "$(git -C "$dir" status --porcelain 2>/dev/null)" ]; then
        branch="$(git -C "$dir" rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
        {
            echo "siblings: $dir has uncommitted changes -- refusing to move it."
            echo "          These are its worktrees, and one of them left them:"
            worktrees_of "$dir"
            echo "          A different ref of a sibling is a 'git worktree add' of it:"
            echo "          commit there, or remove the checkout yourself."
        } >&2
        exit 1
    fi
}

while [ $# -gt 0 ]; do
    name="$1"
    url="$2"
    ref="$3"
    shift 3

    dir="$(path_of "$name")"
    if [ -e "$dir/.git" ]; then
        refuse_if_moved "$dir"
        git -C "$dir" fetch --quiet origin main
        # A tag fetched by name lands in FETCH_HEAD, not in refs/tags, so a
        # second run on the same checkout cannot resolve `$ref` by name.
        git -C "$dir" fetch --quiet origin "$ref" ||
            die "$dir cannot fetch $ref from $url."
        pin="$(git -C "$dir" rev-parse 'FETCH_HEAD^{commit}')"
        pin="$(verify_expected "$dir" "$name" "$ref" "$pin")" || exit 1
        want="$(expected_of "$name")"
        if [ -n "$want" ]; then
            # --expect names the exact commit: neither origin/main nor the
            # tag's newer tip may stand in for it.
            if [ "$(git -C "$dir" rev-parse HEAD)" = "$pin" ]; then
                echo "siblings: $name at $ref ($dir)"
                continue
            fi
            current="$(git -C "$dir" rev-parse --abbrev-ref HEAD)"
            if [ "$current" = "main" ] &&
                git -C "$dir" merge --ff-only --quiet "$pin" 2>/dev/null; then
                echo "siblings: $name fast-forwarded to $(git -C "$dir" rev-parse --short HEAD) ($dir)"
                continue
            fi
            if [ "$current" = "HEAD" ] &&
                git -C "$dir" checkout --quiet --detach "$pin"; then
                echo "siblings: $name moved to $(git -C "$dir" rev-parse --short HEAD) ($dir)"
                continue
            fi
            {
                echo "siblings: $name is on '$current' and is not at $ref; this task will not move it."
                echo "          It is one checkout shared by every crate here -- move it yourself."
                worktrees_of "$dir"
            } >&2
            exit 1
        fi
        if git -C "$dir" merge-base --is-ancestor "$pin" HEAD; then
            echo "siblings: $name at or ahead of $ref ($dir)"
            continue
        fi
        current="$(git -C "$dir" rev-parse --abbrev-ref HEAD)"
        if [ "$current" = "main" ] &&
            git -C "$dir" merge --ff-only --quiet origin/main 2>/dev/null; then
            echo "siblings: $name fast-forwarded to $(git -C "$dir" rev-parse --short HEAD) ($dir)"
            continue
        fi
        {
            echo "siblings: $name is on '$current' and below $ref; this task will not move it."
            echo "          It is one checkout shared by every crate here -- move it yourself."
            worktrees_of "$dir"
        } >&2
        exit 1
    fi

    # Missing: init + fetch-by-ref rather than clone, because a ref here
    # may be a bare commit, which `git clone --branch` cannot name.
    echo "siblings: cloning $name at $ref ($dir)"
    git init --quiet "$dir" &&
        git -C "$dir" remote add origin "$url" &&
        git -C "$dir" fetch --quiet origin "$ref" ||
        die "$name did not check out at $ref from $url."
    tagged="$(git -C "$dir" rev-parse 'FETCH_HEAD^{commit}')"
    pin="$(verify_expected "$dir" "$name" "$ref" "$tagged")" || exit 1
    git -C "$dir" checkout --quiet --detach "$pin" ||
        die "$name did not check out at $ref from $url."
done
