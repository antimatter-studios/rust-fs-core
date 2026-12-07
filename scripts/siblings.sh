#!/usr/bin/env bash
# siblings.sh -- check the calling repository's path siblings out at their
# pinned refs, each worktree with a checkout of its own, and answer where
# each one is. Run it as `scripts/core.sh siblings`; this file is the only
# copy.
#
#   scripts/core.sh siblings NAME URL REF [NAME URL REF...]
#   scripts/core.sh siblings --path NAME
#
# ONE CHECKOUT PER WORKTREE, NOT ONE PER MACHINE.
#
# This used to be one copy at ../NAME, shared by every worktree on the
# machine. A worker on another branch moved it: on 2026-12-05 the shared
# rust-fs-core beside rust-fs-erofs sat on `keep/test-support-file-volume`
# instead of the pinned scripts ref, and one integration test failed while
# the branch was fine. A checkout is a property of the worktree that asks
# for it, not of the machine.
#
#   - the main checkout keeps ../NAME, the one copy a developer's
#     ../rust-fs-core path and a cargo path dependency already name;
#   - a linked worktree gets .siblings/NAME, inside the worktree. It moves,
#     or is deleted, with the worktree, it cannot be reached by a sibling
#     task run in another one, and `scripts/core.sh` reads that path before
#     ../rust-fs-core.
#
# The directory is inside the worktree and holds git checkouts, so it has to
# be ignored: this refuses to make one the caller would see as untracked,
# because `git add -A` would then take a whole sibling repository with it.
#
# THE PIN IS A FLOOR, NOT A TARGET. A checkout at or ahead of the pinned ref
# is left exactly as it is, on whatever branch that is: the oldest pin must
# not rewind a newer checkout. The main checkout's copies are shared by
# every crate here, so one below the pin is only moved by
# fast-forwarding a main that is already checked out, and anything else is
# reported for a human. A worktree's own copy is that worktree's: it is
# moved to the pin when it is behind, and left alone when it is ahead -- a
# branch a worker made there keeps its commits.
#
# A DIRTY CHECKOUT IS NEVER MOVED. A checkout is destructive to
# uncommitted work, and refusing is the only safe answer.
#
# `--path NAME` NAMES NOTHING AND TOUCHES NOTHING. It prints where NAME's
# checkout is whether or not it exists, so `scripts/core.sh stage-siblings`
# stages the worktree's own copy without guessing a path.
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
    echo "usage: scripts/core.sh siblings NAME URL REF [NAME URL REF...]" >&2
    echo "       scripts/core.sh siblings --path NAME" >&2
    [ $# -eq 0 ] || echo "siblings: $*" >&2
    exit 2
}
die() {
    echo "siblings: $*" >&2
    exit 1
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
MAIN="$(cd "$common/.." && pwd)"
ROOT="$(dirname "$MAIN")"
if [ "$CALLER" = "$MAIN" ]; then
    shared=1
else
    shared=0
fi

# Where NAME's checkout is, whether or not it exists.
path_of() {
    local name="$1"
    case "$name" in
        "" | . | .. | .git | .siblings | */*) usage "'$name' is not a sibling's directory name." ;;
    esac
    if [ "$shared" = 1 ]; then
        printf '%s/%s\n' "$ROOT" "$name"
        return 0
    fi
    printf '%s/.siblings/%s\n' "$CALLER" "$name"
}

if [ "${1:-}" = "--path" ]; then
    [ $# -eq 2 ] || usage "--path takes one name."
    path_of "$2"
    exit 0
fi

[ $# -gt 0 ] || usage
[ $(($# % 3)) -eq 0 ] || usage "name each sibling as NAME URL REF."

# Every name is checked before anything is fetched or moved, and a worktree's
# directory is proved to be ignored before a repository is put in it.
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
if [ "$shared" = 0 ]; then
    git -C "$CALLER" check-ignore -q .siblings/probe >/dev/null 2>&1 || {
        echo "siblings: $CALLER/.siblings is not ignored, and it holds a checkout" >&2
        echo "          per sibling -- a 'git add -A' there would commit one." >&2
        echo "          Add '.siblings/' to the repository's .gitignore." >&2
        exit 1
    }
    mkdir -p "$CALLER/.siblings"
fi

while [ $# -gt 0 ]; do
    name="$1"
    url="$2"
    ref="$3"
    shift 3

    dir="$(path_of "$name")"
    if [ -e "$dir/.git" ]; then
        [ -n "$(git -C "$dir" status --porcelain)" ] &&
            die "$dir has uncommitted changes -- refusing to move it."
        if [ "$shared" = 1 ]; then
            git -C "$dir" fetch --quiet origin main
        fi
        # A tag fetched by name lands in FETCH_HEAD, not in refs/tags, so a
        # second run on the same checkout cannot resolve `$ref` by name.
        git -C "$dir" fetch --quiet origin "$ref" ||
            die "$dir cannot fetch $ref from $url."
        pin="$(git -C "$dir" rev-parse 'FETCH_HEAD^{commit}')"
        if git -C "$dir" merge-base --is-ancestor "$pin" HEAD; then
            echo "siblings: $name at or ahead of $ref ($dir)"
            continue
        fi
        if [ "$shared" = 0 ]; then
            git -C "$dir" checkout --quiet --detach "$pin" ||
                die "$dir did not move to $ref."
            echo "siblings: $name moved to $ref ($dir)"
            continue
        fi
        current="$(git -C "$dir" rev-parse --abbrev-ref HEAD)"
        if [ "$current" = "main" ] &&
            git -C "$dir" merge --ff-only --quiet origin/main 2>/dev/null; then
            echo "siblings: $name fast-forwarded to $(git -C "$dir" rev-parse --short HEAD) ($dir)"
            continue
        fi
        echo "siblings: $name is on '$current' and below $ref; this task will not move it." >&2
        echo "          It is one checkout shared by every crate here -- move it yourself." >&2
        exit 1
    fi

    # Missing: init + fetch-by-ref rather than clone, because a ref here
    # may be a bare commit, which `git clone --branch` cannot name.
    echo "siblings: cloning $name at $ref ($dir)"
    git init --quiet "$dir" &&
        git -C "$dir" remote add origin "$url" &&
        git -C "$dir" fetch --quiet origin "$ref" &&
        git -C "$dir" checkout --quiet --detach 'FETCH_HEAD' ||
        die "$name did not check out at $ref from $url."
done
