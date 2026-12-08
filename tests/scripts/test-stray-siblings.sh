#!/usr/bin/env bash
# A sibling is ONE checkout beside the main tree, and a private clone of it
# is the shape that replaced that rule once already: it is outside git
# worktree management, one per worktree, and nothing deletes it. This drives
# `scripts/stray-siblings.sh`, which finds them.
#
# A clone planted under a root is found and named with its path, remote and
# branch; the shared checkout and that checkout's own git worktrees are the
# answer, not a stray, and are never listed; a repository with another
# remote is not this sibling at all; and nothing is deleted unless
# `--remove` was asked for.
#
#   bash tests/scripts/test-stray-siblings.sh
# shellcheck disable=SC2015  # ok() always succeeds: `A && ok || bad` is if/else
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fails=0
ok() { :; }
bad() { echo "FAIL  $1" >&2; fails=$((fails + 1)); }

command -v git >/dev/null 2>&1 ||
    { echo "FAIL  git is required to run this test" >&2; exit 1; }

mkdir -p "$REPO/tmp"
SANDBOX="$(mktemp -d "$REPO/tmp/stray.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_TERMINAL_PROMPT=0

# The sibling's remote, and the main tree's parent: the roots searched.
REMOTE="$SANDBOX/remote"
git init -q -b main "$REMOTE"
printf 'one\n' > "$REMOTE/src.txt"
git -C "$REMOTE" add src.txt
git -C "$REMOTE" commit -q -m one
URL="file://$REMOTE"

PROJECTS="$SANDBOX/projects"
mkdir -p "$PROJECTS"
CALLER="$PROJECTS/rust-fs-example"
git init -q -b main "$CALLER"
git -C "$CALLER" commit -q --allow-empty -m one
SHARED="$PROJECTS/rust-fs-core"
git clone -q "$URL" "$SHARED"
SHARED_WT="$PROJECTS/core-worktree"
git -C "$SHARED" worktree add -q -b probe "$SHARED_WT"

# The strays: one clone of this sibling, one of another repository, and a
# worktree of a clone (which is still a copy nothing here manages).
ELSEWHERE="$SANDBOX/elsewhere"
STRAY="$ELSEWHERE/a/rust-fs-core-copy"
mkdir -p "$ELSEWHERE/a"
git clone -q "$URL" "$STRAY"
OTHER="$ELSEWHERE/b/rust-fs-other"
mkdir -p "$ELSEWHERE/b"
git init -q -b main "$OTHER"
git -C "$OTHER" remote add origin 'https://example.invalid/rust-fs-other.git'
git -C "$OTHER" commit -q --allow-empty -m other

# run [ARG...] -- the script as the caller runs it, over both roots. The
# status lands in $status and the output in $out.
run() {
    out="$(FS_CORE_CALLER="$CALLER" \
        FS_STRAY_ROOTS="${ROOTS:-$PROJECTS:$ELSEWHERE}" \
        bash "$REPO/scripts/stray-siblings.sh" "$@" 2>&1)"
    status=$?
}

# 1. A planted clone is found, with its path, remote and branch.
run rust-fs-core "$URL"
[ "$status" -eq 1 ] &&
    ok || bad "a stray was found and the run did not exit 1: $status $out"
grep -qF "$STRAY" <<<"$out" &&
    ok || bad "the planted clone is not listed: $out"
grep -qF "$URL" <<<"$out" &&
    ok || bad "the clone is not listed with its remote: $out"
awk -F'\t' -v dir="$STRAY" '$1 == dir && $3 == "main" { found = 1 } END { exit !found }' <<<"$out" &&
    ok || bad "the clone is not listed with its branch: $out"
grep -q 'refusing to delete' <<<"$out" &&
    ok || bad "the run does not refuse to delete without --remove: $out"
[ -e "$STRAY/.git" ] &&
    ok || bad "a stray was deleted without --remove"

# 2. The shared checkout and its worktrees are the answer, not a stray.
grep -qF "$SHARED" <<<"$out" &&
    bad "the shared checkout was listed as a stray: $out" ||
    ok
grep -qF "$SHARED_WT" <<<"$out" &&
    bad "a worktree of the shared checkout was listed as a stray: $out" ||
    ok
grep -qF "$OTHER" <<<"$out" &&
    bad "a repository with another remote was listed: $out" ||
    ok
grep -qF "$CALLER" <<<"$out" &&
    bad "the caller itself was listed: $out" ||
    ok

# 3. The roots are the whole list: a root with nothing in it finds nothing,
#    even though the strays above are still where they were.
ROOTS="$SANDBOX/nothing-here" run rust-fs-core "$URL"
[ "$status" -eq 0 ] &&
    ok || bad "a root with nothing in it was not the whole list: $status $out"
grep -q 'no stray copy' <<<"$out" &&
    ok || bad "the empty run does not say it found nothing: $out"
ROOTS="$SANDBOX/nothing-here" run --remove rust-fs-core "$URL"
[ "$status" -eq 0 ] && [ -e "$STRAY/.git" ] &&
    ok || bad "--remove reached a directory outside the roots"

# 4. --remove deletes the stray and says so, and leaves the shared one.
run --remove rust-fs-core "$URL"
[ "$status" -eq 0 ] &&
    ok || bad "--remove did not finish: $status $out"
grep -qF "removed $STRAY" <<<"$out" &&
    ok || bad "--remove does not name what it removed: $out"
[ ! -e "$STRAY" ] &&
    ok || bad "--remove left the stray in place"
[ -e "$SHARED/.git" ] && [ -e "$SHARED_WT/.git" ] &&
    ok || bad "--remove took the shared checkout or its worktree"
[ -e "$OTHER/.git" ] &&
    ok || bad "--remove took a repository with another remote"

# 5. A second run finds nothing, because the one copy left is shared.
run rust-fs-core "$URL"
[ "$status" -eq 0 ] &&
    ok || bad "a run after --remove still finds a stray: $status $out"
grep -q 'no stray copy' <<<"$out" &&
    ok || bad "the clean run does not say it found nothing: $out"

if [ "$fails" -eq 0 ]; then
    echo "PASS  a private clone of a sibling is found, and only --remove deletes it"
fi
exit $((fails > 0))
