#!/usr/bin/env bash
# stray-siblings.sh -- find the copies of a path sibling that nobody shares.
# Run it as `scripts/core.sh stray-siblings`; this file is the only copy.
#
#   scripts/core.sh stray-siblings NAME URL [NAME URL...]
#   scripts/core.sh stray-siblings --root DIR [--root DIR]... [--remove] NAME URL...
#
# A sibling is ONE checkout beside the main tree, ../NAME, and every
# worktree of every crate on the machine reads that one. Work that needs
# another ref of it makes a git worktree of the sibling
# (`git -C ../NAME worktree add <scratch>/<ref> <ref>`), which
# `git worktree list` shows and `git worktree remove` deletes. A private
# clone is the shape that replaced that rule once already: it is outside
# git worktree management, one per worktree, uncleanable, and hundreds of
# them is the predictable end state.
#
# This finds them. Every directory under the roots below whose .git points
# at one of these siblings' remotes is listed with its path, remote, branch
# and size -- except the shared checkout itself and that checkout's own
# git worktrees, which are the answer rather than the problem.
#
# IT DELETES NOTHING WITHOUT `--remove`. It exits 1 when it found a stray
# and was not asked to remove it, so a run can be a check; with --remove
# each one is deleted and named as it goes.
#
# THE ROOTS. The default is where copies accumulate on a working machine:
# the directory holding the main tree, $HOME/worktrees, $HOME/tmp and
# /tmp. FS_STRAY_ROOTS (colon-separated) replaces the list, and --root
# adds to it. Each is searched to a depth of four directories, which is
# deep enough for <root>/<worktree>/<name> and cheap enough to run.
set -euo pipefail

STRAY_SIBLINGS_API_VERSION=1
if [ "${1:-}" = "--version" ]; then
    printf 'rust-fs-core-stray-siblings %s\n' "$STRAY_SIBLINGS_API_VERSION"
    exit 0
fi

usage() {
    echo "usage: scripts/core.sh stray-siblings [--root DIR]... [--remove] NAME URL [NAME URL...]" >&2
    [ $# -eq 0 ] || echo "stray-siblings: $*" >&2
    exit 2
}
die() {
    echo "stray-siblings: $*" >&2
    exit 1
}

CALLER="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
CALLER="$(cd "$CALLER" && pwd)"
common="$(git -C "$CALLER" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" ||
    die "$CALLER is not a git checkout."
MAIN="$(cd "$common/.." && pwd)"
ROOT="$(dirname "$MAIN")"

roots=()
if [ -n "${FS_STRAY_ROOTS:-}" ]; then
    IFS=':' read -r -a roots <<<"$FS_STRAY_ROOTS"
else
    roots=("$ROOT" "$HOME/worktrees" "$HOME/tmp" "/tmp")
fi
remove=0
names=()
urls=()

while [ $# -gt 0 ]; do
    case "$1" in
        --root)
            [ $# -ge 2 ] || usage "--root takes a directory."
            roots+=("$2")
            shift 2
            ;;
        --remove)
            remove=1
            shift
            ;;
        -*) usage "unknown option $1" ;;
        *)
            [ $# -ge 2 ] || usage "name each sibling as NAME URL."
            names+=("$1")
            urls+=("$2")
            shift 2
            ;;
    esac
done
[ "${#names[@]}" -gt 0 ] || usage

# The realpath of a directory, without requiring it to exist.
real() { (cd "$1" 2>/dev/null && pwd -P) || printf '%s\n' "$1"; }

# What is never a stray: each sibling's shared checkout, and every worktree
# of it, by realpath. A worktree of the shared checkout is exactly the
# managed shape a worker should be using.
shared=()
for name in "${names[@]}"; do
    dir="$ROOT/$name"
    shared+=("$(real "$dir")")
    while IFS= read -r line; do
        if [ -n "$line" ]; then shared+=("$(real "$line")"); fi
    done < <(git -C "$dir" worktree list --porcelain 2>/dev/null |
        sed -n 's/^worktree //p' || true)
done
is_shared() {
    local candidate="$1" one
    for one in "${shared[@]}"; do
        if [ "$one" = "$candidate" ]; then return 0; fi
    done
    return 1
}

# The sibling a directory's remote names, or nothing. The URL is compared
# as given, and by the repository's own name, because a clone made by hand
# may name it with or without `.git`.
sibling_of() {
    local dir="$1" remote base i
    remote="$(git -C "$dir" remote get-url origin 2>/dev/null || true)"
    [ -n "$remote" ] || return 1
    base="${remote%/}"
    base="${base##*/}"
    base="${base%.git}"
    for i in "${!names[@]}"; do
        if [ "$remote" = "${urls[$i]}" ] || [ "$base" = "${names[$i]}" ]; then
            printf '%s\n' "${names[$i]}"
            return 0
        fi
    done
    return 1
}

state_of() {
    local dir="$1" branch
    branch="$(git -C "$dir" rev-parse --abbrev-ref HEAD 2>/dev/null || true)"
    if [ -z "$branch" ] || [ "$branch" = "HEAD" ]; then
        printf 'detached %s\n' "$(git -C "$dir" rev-parse --short HEAD 2>/dev/null || echo '?')"
    else
        printf '%s\n' "$branch"
    fi
}

found=()
for root in "${roots[@]}"; do
    [ -d "$root" ] || continue
    while IFS= read -r dir; do
        [ -n "$dir" ] || continue
        here="$(real "$dir")"
        if is_shared "$here"; then continue; fi
        sibling_of "$here" >/dev/null || continue
        found+=("$here")
    done < <(find "$root" -maxdepth 4 -name .git \( -type d -o -type f \) -print 2>/dev/null |
        while IFS= read -r git; do dirname "$git"; done)
done

if [ "${#found[@]}" -eq 0 ]; then
    echo "stray-siblings: no stray copy of ${names[*]} under the roots"
    exit 0
fi

printf '%s\t%s\t%s\t%s\n' path remote branch size
for dir in "${found[@]}"; do
    printf '%s\t%s\t%s\t%s\n' \
        "$dir" \
        "$(git -C "$dir" remote get-url origin 2>/dev/null || echo '?')" \
        "$(state_of "$dir")" \
        "$(du -sh "$dir" 2>/dev/null | cut -f1)"
done

if [ "$remove" = 0 ]; then
    echo "stray-siblings: ${#found[@]} stray copy(ies) of ${names[*]}; refusing to delete them without --remove." >&2
    exit 1
fi

for dir in "${found[@]}"; do
    case "$dir" in
        "" | / | "$HOME" | "$ROOT")
            die "$dir is not a stray copy to delete."
            ;;
    esac
    rm -rf "$dir"
    echo "stray-siblings: removed $dir"
done
