#!/usr/bin/env bash
# The sibling is ONE shared checkout beside the main tree, and nothing may
# move it off its branch.
#
# A shared ../rust-fs-core was moved by whoever was working on core: on
# 2026-12-05 the shared sibling beside rust-fs-erofs sat on
# `keep/test-support-file-volume` instead of the pinned scripts ref, and one
# integration test failed while the branch was fine.
#
# `scripts/core.sh siblings` therefore keeps ../NAME beside the main tree,
# every worktree reading the same one, and REFUSES a checkout that a worker
# moved -- on another branch, or with uncommitted work -- naming the branch
# and its worktrees rather than repairing around it. A worktree that needs
# another ref makes a `git worktree add` of the sibling instead, so there is
# no per-worktree copy, `.siblings/NAME`, to make: that shape is outside
# git worktree management and uncleanable, and `scripts/stray-siblings.sh`
# exists to find it.
#
# This drives the one copy from a caller with a real sibling beside it and
# worktrees of its own: the shared checkout is the one every worktree
# reads, nothing is put inside a worktree, a worktree's run is not a second
# copy, the pin is a floor, a branch and a dirty tree are refused, and
# --path names a place without making one.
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

# The caller, and a worktree of it: every driver's layout. The sibling set
# lives beside the caller's main tree, which is $WORK.
CALLER="$WORK/rust-fs-example"
mkdir -p "$CALLER"
git init -q -b main "$CALLER"
git -C "$CALLER" commit -q --allow-empty -m one
WT="$WORK/worktree"
git -C "$CALLER" worktree add -q -b slow "$WT"
SHARED="$WORK/rust-fs-core"

# run <caller> [ARG...] -- the script as that caller runs it. The status
# lands in $status and the output in $out.
run() {
    local caller="$1"
    shift
    out="$(FS_CORE_CALLER="$caller" bash "$REPO/scripts/siblings.sh" "$@" 2>&1)"
    status=$?
}
sha() { git -C "$1" rev-parse HEAD; }

# 1. The sibling is made beside the main tree, and nothing is put inside a
#    worktree before or after.
run "$WT" --path rust-fs-core
[ "$status" -eq 0 ] && [ "$out" = "$SHARED" ] &&
    ok || bad "--path from a worktree does not name $SHARED: $out"
[ ! -e "$WT/.siblings" ] &&
    ok || bad "--path made a per-worktree copy"
run "$CALLER" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the main checkout's run failed: $out"
[ -e "$SHARED/.git" ] && ok || bad "the shared ../rust-fs-core was not made"

# A directory INSIDE a checkout is not the caller: git walks up and answers
# with the checkout above it, so the sibling set would be the parent of THIS
# tree -- another machine's path -- and a staging run read the real sibling
# instead of the sandbox's while the caller was the sandbox.
INSIDE="$CALLER/inside"
mkdir -p "$INSIDE"
run "$INSIDE" --path rust-fs-core
[ "$status" -ne 0 ] &&
    ok || bad "a directory inside a checkout answered --path: $out"
grep -q 'not the top of a git checkout' <<<"$out" &&
    ok || bad "the refusal does not say the caller is not a checkout's top: $out"
rmdir "$INSIDE"
[ "$(sha "$SHARED")" = "$(sha "$REMOTE")" ] &&
    ok || bad "the shared sibling is not at the pinned ref"

# 2. A worktree reads that one checkout, and makes none of its own. The
#    machine's shared copy is the one people work in, and it is on main.
git -C "$SHARED" checkout -q -B main
run "$WT" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the worktree's run failed: $out"
case "$out" in
    *"at or ahead of"*) ok ;;
    *) bad "the worktree did not read the shared checkout: $out" ;;
esac
[ ! -e "$WT/.siblings" ] &&
    ok || bad "a run from a worktree made a per-worktree copy"
[ "$(sha "$SHARED")" = "$(sha "$REMOTE")" ] &&
    ok || bad "the worktree's run moved the shared checkout off the pin"

# 3. Two worktrees read the same one: a commit in it is seen in both.
WT2="$SANDBOX/worktree2"
git -C "$CALLER" worktree add -q -b fast "$WT2"
run "$WT2" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the second worktree's run failed: $out"
[ ! -e "$WT2/.siblings" ] &&
    ok || bad "the second worktree made a per-worktree copy"

# 4. The pin is a floor: a checkout behind it on main is fast-forwarded.
printf 'three\n' > "$REMOTE/src.txt"
git -C "$REMOTE" commit -q -a -m three
git -C "$REMOTE" tag -a v3 -m v3
run "$WT" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the move to the pin failed: $out"
[ "$(sha "$SHARED")" = "$(sha "$REMOTE")" ] &&
    ok || bad "the shared sibling did not follow the pin"
run "$CALLER" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the main checkout's second run failed: $out"
grep -q 'fast-forwarded\|at or ahead' <<<"$out" &&
    ok || bad "the shared sibling did not follow the pin: $out"

# 5. A checkout at or ahead is left alone, on whatever branch it is.
run "$CALLER" rust-fs-core "$URL" main
[ "$status" -eq 0 ] || bad "the third run failed: $out"
case "$out" in
    *"at or ahead of"*) ok ;;
    *) bad "a checkout already at the pin was moved: $out" ;;
esac

# The shared checkout has a worktree of its own, which is the shape a
# worker uses for another ref of it: the refusals below name it.
CORE_WT="$SANDBOX/core-worktree"
git -C "$SHARED" worktree add -q -b probe "$CORE_WT"

# 6. A dirty checkout is refused, and nothing moves.
printf 'uncommitted\n' > "$SHARED/scratch.txt"
before="$(sha "$SHARED")"
run "$WT" rust-fs-core "$URL" main
[ "$status" -ne 0 ] && ok || bad "a dirty checkout was moved"
grep -q 'uncommitted changes' <<<"$out" &&
    ok || bad "a dirty checkout's refusal does not name the changes: $out"
grep -q 'git worktree list' <<<"$out" &&
    bad "the refusal prints the worktree list's header: $out" ||
    ok
grep -qF "$SHARED" <<<"$out" &&
    ok || bad "the refusal does not name the checkout: $out"
grep -qF "$CORE_WT" <<<"$out" &&
    ok || bad "the refusal does not name the checkout's worktrees: $out"
grep -q 'git worktree add' <<<"$out" &&
    ok || bad "the refusal does not say a different ref is a git worktree add: $out"
[ -e "$SHARED/scratch.txt" ] &&
    ok || bad "the refusal lost the uncommitted file"
[ "$(sha "$SHARED")" = "$before" ] &&
    ok || bad "the refusal moved the checkout anyway"
rm -f "$SHARED/scratch.txt"

# 7. A checkout on another branch is refused, naming the branch and the
#    worktree that owns it, and nothing is fetched or moved.
git -C "$SHARED" checkout -q -b keep/other
before="$(sha "$SHARED")"
run "$WT" rust-fs-core "$URL" main
[ "$status" -ne 0 ] && ok || bad "a checkout on another branch was accepted"
grep -qF "keep/other" <<<"$out" &&
    ok || bad "the refusal does not name the branch: $out"
grep -qF "[keep/other]" <<<"$out" &&
    ok || bad "the refusal does not name the worktree that owns it: $out"
grep -qF "$CORE_WT" <<<"$out" &&
    ok || bad "the refusal does not list the checkout's worktrees: $out"
grep -q 'git worktree add' <<<"$out" &&
    ok || bad "the refusal does not say a different ref is a git worktree add: $out"
[ "$(sha "$SHARED")" = "$before" ] &&
    ok || bad "the refusal moved the checkout anyway"
[ "$(git -C "$SHARED" rev-parse --abbrev-ref HEAD)" = "keep/other" ] &&
    ok || bad "the refusal changed the branch"
git -C "$SHARED" checkout -q main

# 8. --path names the place and makes nothing.
run "$CALLER" --path rust-fs-core
[ "$status" -eq 0 ] && [ "$out" = "$SHARED" ] &&
    ok || bad "--path does not name the shared checkout: $out"
FRESH="$SANDBOX/fresh"
git -C "$CALLER" worktree add -q -b fresh "$FRESH"
run "$FRESH" --path rust-fs-core
[ "$status" -eq 0 ] && [ "$out" = "$SHARED" ] &&
    ok || bad "--path from a worktree names something else: $out"
[ ! -e "$FRESH/.siblings" ] &&
    ok || bad "--path made a per-worktree copy"

# 8b. A mirror that refuses bare commits still serves the pin, because the
#     pin is fetched by the ref it names. rust-fs-bcachefs's fixtures job
#     (150418846514, 2026-12-12) fetched LINUX_HARNESS_SHA by bare SHA into
#     an existing sibling and a mirror answered "upload-pack: not our ref"
#     (rust-fs-core#628). The mirror here has uploadpack.allowReachableSHA1InWant
#     off and is spoken to in protocol v0, where upload-pack enforces it (v2
#     serves any reachable commit locally, which would hide the refusal).
#     Both branches are driven: a fresh clone, and an existing directory.
HARNESS_UP="$SANDBOX/harness-up"
git init -q -b main "$HARNESS_UP"
git -C "$HARNESS_UP" commit -q --allow-empty -m one
OLD_HARNESS="$(sha "$HARNESS_UP")"
git -C "$HARNESS_UP" commit -q --allow-empty -m two
git -C "$HARNESS_UP" tag latest
MIRROR="$SANDBOX/harness-mirror.git"
git clone -q --mirror "$HARNESS_UP" "$MIRROR"
git -C "$MIRROR" config uploadpack.allowReachableSHA1InWant false
git -C "$MIRROR" config uploadpack.allowAnySHA1InWant false
MIRROR_URL="file://$MIRROR"
HARNESS="$WORK/fs-linux-test-harness"
v0() { GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=protocol.version GIT_CONFIG_VALUE_0=0 "$@"; }

# The mirror really is the refusing kind: a bare, unadvertised commit fails.
PROBE="$SANDBOX/probe"
git init -q "$PROBE"
if v0 git -C "$PROBE" fetch --quiet "$MIRROR_URL" "$OLD_HARNESS" 2>/dev/null; then
    bad "the mirror served a bare unadvertised commit; the test proves nothing"
fi

# Fresh clone through the mirror lands on the commit the tag names.
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    fs-linux-test-harness "$MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -eq 0 ] ||
    bad "a fresh clone of latest from a SHA-refusing mirror failed: $out"
[ "$(sha "$HARNESS" 2>/dev/null)" = "$(sha "$HARNESS_UP")" ] &&
    ok || bad "the fresh clone is not at the commit latest names"

# Existing directory, tag unmoved: fetched by name again, left in place.
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    fs-linux-test-harness "$MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -eq 0 ] && grep -q 'at or ahead of latest' <<<"$out" &&
    ok || bad "an existing sibling could not refetch latest from the mirror: $out"

# Existing directory, tag moved (a harness release): the mirror serves the
# new tag, and a checkout on main follows it.
git -C "$HARNESS" checkout -q -B main
git -C "$HARNESS_UP" commit -q --allow-empty -m three
git -C "$HARNESS_UP" tag -f latest >/dev/null
git -C "$MIRROR" fetch -q --force origin '+refs/*:refs/*'
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    fs-linux-test-harness "$MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -eq 0 ] ||
    bad "an existing sibling could not follow a moved latest from the mirror: $out"
[ "$(sha "$HARNESS")" = "$(sha "$HARNESS_UP")" ] &&
    ok || bad "the existing sibling did not reach the moved latest: $out"

# 8c. A driver that keys on a harness commit (LINUX_HARNESS_SHA) passes it as
#     --expect: the sibling is still fetched through the ref, the checkout is
#     the named commit, and a ref that does not carry it fails naming both.
EXPECT_DIR="$WORK/harness-expect"
EXPECT_NAME="$(basename "$EXPECT_DIR")"
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    --expect "$EXPECT_NAME=$OLD_HARNESS" "$EXPECT_NAME" "$MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -eq 0 ] ||
    bad "--expect on a fresh clone through a SHA-refusing mirror failed: $out"
[ "$(sha "$EXPECT_DIR" 2>/dev/null)" = "$OLD_HARNESS" ] &&
    ok || bad "--expect did not leave the fresh clone at the named commit"
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    --expect "$EXPECT_NAME=$OLD_HARNESS" "$EXPECT_NAME" "$MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -eq 0 ] && [ "$(sha "$EXPECT_DIR")" = "$OLD_HARNESS" ] &&
    ok || bad "--expect on an existing sibling moved it or failed: $out"
NOT_CARRIED="$(sha "$REMOTE")"
rm -rf "$EXPECT_DIR"
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    --expect "$EXPECT_NAME=$NOT_CARRIED" "$EXPECT_NAME" "$MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -ne 0 ] && grep -q "expected $EXPECT_NAME at $NOT_CARRIED" <<<"$out" &&
    grep -q "latest is $(sha "$HARNESS_UP")" <<<"$out" &&
    ok || bad "a ref that does not carry the expected commit did not fail naming both: $out"
[ ! -e "$EXPECT_DIR/.git" ] || [ "$(git -C "$EXPECT_DIR" rev-parse --verify -q HEAD || true)" = "" ] ||
    bad "a refused --expect left a checkout at a commit"

# 8d. An existing sibling on main that is behind the named commit moves to the
#     named commit itself, not to the newer tip origin/main carries. The named
#     commit is still in latest's history, behind the tag and main.
EXPECT_UP="$SANDBOX/harness-expect-up"
git init -q -b main "$EXPECT_UP"
git -C "$EXPECT_UP" commit -q --allow-empty -m one
EXPECT_BASE="$(sha "$EXPECT_UP")"
git -C "$EXPECT_UP" commit -q --allow-empty -m two
EXPECT_NAMED="$(sha "$EXPECT_UP")"
git -C "$EXPECT_UP" commit -q --allow-empty -m three
git -C "$EXPECT_UP" tag latest
git -C "$EXPECT_UP" commit -q --allow-empty -m four
EXPECT_MIRROR="$SANDBOX/harness-expect-mirror.git"
git clone -q --mirror "$EXPECT_UP" "$EXPECT_MIRROR"
git -C "$EXPECT_MIRROR" config uploadpack.allowReachableSHA1InWant false
git -C "$EXPECT_MIRROR" config uploadpack.allowAnySHA1InWant false
EXPECT_MIRROR_URL="file://$EXPECT_MIRROR"
EXPECT_EXISTING="$WORK/harness-expect-existing"
EXPECT_EXISTING_NAME="$(basename "$EXPECT_EXISTING")"
git init -q -b main "$EXPECT_EXISTING"
git -C "$EXPECT_EXISTING" remote add origin "$EXPECT_MIRROR_URL"
git -C "$EXPECT_EXISTING" fetch -q origin main
git -C "$EXPECT_EXISTING" reset -q --hard "$EXPECT_BASE"
out="$(v0 env FS_CORE_CALLER="$CALLER" bash "$REPO/scripts/siblings.sh" \
    --expect "$EXPECT_EXISTING_NAME=$EXPECT_NAMED" "$EXPECT_EXISTING_NAME" "$EXPECT_MIRROR_URL" latest 2>&1)"
status=$?
[ "$status" -eq 0 ] ||
    bad "--expect on an existing main sibling behind the named commit failed: $out"
[ "$(sha "$EXPECT_EXISTING" 2>/dev/null)" = "$EXPECT_NAMED" ] &&
    ok || bad "an existing main sibling did not reach the named commit: $out"

# 9. core.sh reads ../rust-fs-core, from a worktree as well as the main
#    checkout: the one checkout, not a copy inside the worktree.
mkdir -p "$SHARED/scripts"
cat > "$SHARED/scripts/siblings.sh" <<'FAKE'
#!/usr/bin/env bash
echo "rust-fs-core-siblings 1"
FAKE
mkdir -p "$WT/scripts"
cp "$REPO/scripts/core.sh" "$WT/scripts/core.sh"
out="$(FS_CORE_CALLER="$WT" bash "$WT/scripts/core.sh" siblings --path rust-fs-core 2>&1)"
status=$?
[ "$status" -eq 0 ] && [ "$out" = "rust-fs-core-siblings 1" ] &&
    ok || bad "core.sh did not run ../rust-fs-core from a worktree: $out"
rm -f "$SHARED/scripts/siblings.sh"
rmdir "$SHARED/scripts" 2>/dev/null || true

if [ "$fails" -eq 0 ]; then
    echo "PASS  the sibling is one shared checkout, and a moved one is refused"
fi
exit $((fails > 0))
