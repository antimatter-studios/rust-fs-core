#!/usr/bin/env bash
# Each worktree checks its path siblings out for itself, and the main
# checkout keeps the one copy everybody already names.
#
# A shared ../rust-fs-core was moved by whoever was working on core: on
# 2026-12-05 the shared sibling beside rust-fs-erofs sat on
# `keep/test-support-file-volume` instead of the pinned scripts ref, and one
# integration test failed while the branch was fine. `scripts/core.sh
# siblings` therefore puts a worktree's siblings inside that worktree, at
# .siblings/NAME, and leaves ../NAME to the main checkout -- and core.sh
# reads the worktree's copy before it reads ../rust-fs-core.
#
# This drives the one copy from a caller with real git siblings beside it
# and a real worktree of its own: the main checkout's copy is beside it,
# each worktree's is inside it, a worktree's copy follows the pin, a dirty
# checkout is refused, a directory that is not ignored is refused before a
# repository goes in it, and --path names a place without making one.
#
#   bash tests/scripts/test-siblings.sh
# shellcheck disable=SC2015  # ok() always succeeds: `A && ok || bad` is if/else
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fails=0
ok() { :; }
bad() { echo "FAIL  $1" >&2; fails=$((fails + 1)); }

command -v git >/dev/null 2>&1 ||
    { echo "FAIL  git is required to run this test" >&2; exit 1; }

mkdir -p "$REPO/tmp"
SANDBOX="$(mktemp -d "$REPO/tmp/siblings.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_TERMINAL_PROMPT=0

WORK="$SANDBOX/work"
mkdir -p "$WORK"

# The sibling's remote: two commits, so a run can follow the pin forward.
REMOTE="$SANDBOX/remote"
git init -q -b main "$REMOTE"
printf 'one\n' > "$REMOTE/src.txt"
git -C "$REMOTE" add src.txt
git -C "$REMOTE" commit -q -m one
git -C "$REMOTE" tag -a v1 -m v1
printf 'two\n' > "$REMOTE/src.txt"
git -C "$REMOTE" commit -q -a -m two
git -C "$REMOTE" tag -a v2 -m v2
URL="file://$REMOTE"

# The caller, and a worktree of it: every driver's layout.
CALLER="$WORK/rust-fs-example"
mkdir -p "$CALLER"
printf '.siblings/\n' > "$CALLER/.gitignore"
git init -q -b main "$CALLER"
git -C "$CALLER" add .gitignore
git -C "$CALLER" commit -q -m one
WT="$SANDBOX/worktree"
git -C "$CALLER" worktree add -q -b slow "$WT"

# run <caller> [ARG...] -- the script as that caller runs it. The status
# lands in $status and the output in $out.
run() {
    local caller="$1"
    shift
    out="$(FS_CORE_CALLER="$caller" bash "$REPO/scripts/siblings.sh" "$@" 2>&1)"
    status=$?
}
sha() { git -C "$1" rev-parse HEAD; }

# 1. The main checkout keeps ../NAME.
run "$CALLER" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the main checkout's run failed: $out"
[ -e "$WORK/rust-fs-core/.git" ] && ok || bad "the main checkout has no ../rust-fs-core"
[ "$(sha "$WORK/rust-fs-core")" = "$(sha "$REMOTE")" ] &&
    ok || bad "the main checkout's sibling is not at the pinned ref"
[ ! -e "$CALLER/.siblings/rust-fs-core" ] &&
    ok || bad "the main checkout put a sibling inside itself"
# The machine's shared copy is the one people work in, and it is on main.
# Nothing in this task moves a copy off its branch, so a fresh one is at
# the pin and detached; from there on it is a checkout on main.
git -C "$WORK/rust-fs-core" checkout -q -B main

# 2. A worktree gets its own, inside itself, and the main checkout's stays.
run "$WT" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the worktree's run failed: $out"
[ -e "$WT/.siblings/rust-fs-core/.git" ] &&
    ok || bad "the worktree has no .siblings/rust-fs-core"
[ "$(sha "$WT/.siblings/rust-fs-core")" = "$(sha "$REMOTE")" ] &&
    ok || bad "the worktree's sibling is not at the pinned ref"
[ "$WT/.siblings/rust-fs-core" -ef "$WORK/rust-fs-core" ] &&
    bad "the worktree and the main checkout share one sibling" ||
    ok

# 3. Two worktrees never share one: a commit in one is not in the other.
WT2="$SANDBOX/worktree2"
git -C "$CALLER" worktree add -q -b fast "$WT2"
run "$WT2" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the second worktree's run failed: $out"
[ "$WT2/.siblings/rust-fs-core" -ef "$WT/.siblings/rust-fs-core" ] &&
    bad "two worktrees share one sibling" ||
    ok
printf 'mine\n' > "$WT/.siblings/rust-fs-core/src.txt"
if [ "$(cat "$WT2/.siblings/rust-fs-core/src.txt")" = mine ]; then
    bad "a change in one worktree's sibling reached another's"
else
    ok
fi
git -C "$WT/.siblings/rust-fs-core" checkout -q -- src.txt

# 4. A worktree's copy follows the pin when it is behind.
printf 'three\n' > "$REMOTE/src.txt"
git -C "$REMOTE" commit -q -a -m three
git -C "$REMOTE" tag -a v3 -m v3
run "$WT" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the worktree's move to the pin failed: $out"
[ "$(sha "$WT/.siblings/rust-fs-core")" = "$(sha "$REMOTE")" ] &&
    ok || bad "the worktree's sibling did not move to the pin"

# 5. A checkout at or ahead is left alone; the main checkout fast-forwards.
run "$WT" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the worktree's second run failed: $out"
case "$out" in
    *"at or ahead of"*) ok ;;
    *) bad "a worktree's sibling already at the pin was moved: $out" ;;
esac
run "$CALLER" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the main checkout's second run failed: $out"
grep -q 'fast-forwarded\|at or ahead' <<<"$out" &&
    ok || bad "the main checkout's sibling did not follow the pin: $out"

# 6. A dirty checkout is refused, and nothing moves.
printf 'uncommitted\n' > "$WT/.siblings/rust-fs-core/scratch.txt"
run "$WT" rust-fs-core "$URL" main
[ "$status" -ne 0 ] && ok || bad "a dirty checkout was moved"
grep -q 'uncommitted changes' <<<"$out" &&
    ok || bad "a dirty checkout's refusal does not name the changes: $out"
[ -e "$WT/.siblings/rust-fs-core/scratch.txt" ] &&
    ok || bad "the refusal lost the uncommitted file"
rm -f "$WT/.siblings/rust-fs-core/scratch.txt"

# 7. A directory that is not ignored is refused before a repository goes in.
PLAIN="$SANDBOX/plain"
git init -q -b main "$PLAIN"
printf 'target/\n' > "$PLAIN/.gitignore"
git -C "$PLAIN" add .gitignore
git -C "$PLAIN" commit -q -m one
UNIGNORED="$SANDBOX/unignored"
git -C "$PLAIN" worktree add -q -b unignored "$UNIGNORED"
run "$UNIGNORED" rust-fs-core "$URL" main
[ "$status" -ne 0 ] && ok || bad "a worktree that does not ignore .siblings was accepted"
grep -q "not ignored" <<<"$out" &&
    ok || bad "the refusal does not say the directory is not ignored: $out"
[ -e "$UNIGNORED/.siblings/rust-fs-core" ] &&
    bad "a repository was put in a directory that is not ignored" ||
    ok

# 8. --path names the place and makes nothing.
run "$CALLER" --path rust-fs-core
[ "$status" -eq 0 ] && [ "$out" = "$WORK/rust-fs-core" ] &&
    ok || bad "--path does not name the main checkout's sibling: $out"
run "$WT" --path rust-fs-core
[ "$status" -eq 0 ] && [ "$out" = "$WT/.siblings/rust-fs-core" ] &&
    ok || bad "--path does not name the worktree's sibling: $out"
FRESH="$SANDBOX/fresh"
git -C "$CALLER" worktree add -q -b fresh "$FRESH"
run "$FRESH" --path rust-fs-core
[ "$status" -eq 0 ] && [ "$out" = "$FRESH/.siblings/rust-fs-core" ] &&
    ok || bad "--path does not name a checkout that is not there: $out"
[ -e "$FRESH/.siblings" ] &&
    bad "--path made the directory" ||
    ok

# 9. core.sh reads the worktree's copy before ../rust-fs-core.
mkdir -p "$WT/.siblings/rust-fs-core/scripts"
cat > "$WT/.siblings/rust-fs-core/scripts/siblings.sh" <<'FAKE'
#!/usr/bin/env bash
echo "rust-fs-core-siblings 1"
FAKE
mkdir -p "$WT/scripts"
cp "$REPO/scripts/core.sh" "$WT/scripts/core.sh"
out="$(FS_CORE_CALLER="$WT" bash "$WT/scripts/core.sh" siblings --path rust-fs-core 2>&1)"
status=$?
[ "$status" -eq 0 ] && [ "$out" = "rust-fs-core-siblings 1" ] &&
    ok || bad "core.sh did not run the worktree's own rust-fs-core: $out"

if [ "$fails" -eq 0 ]; then
    echo "PASS  each worktree checks its path siblings out for itself"
fi
exit $((fails > 0))
