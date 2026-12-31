#!/usr/bin/env bash
# features-publish.sh renders docs/features.md for a commit from the tags and
# features.d/ fragments. A tag-versioned repository never gathers fragments:
# its committed page stays frozen, and the published page maps each
# `Unreleased (#N)` to the vX.Y.Z tag on pull request N's commit. A refusal
# must leave the checkout untouched and print nothing on standard output.
#
#   bash tests/scripts/test-features-publish.sh
# shellcheck disable=SC2016  # backticks are table text, not expansions
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO/scripts/features-publish.sh"
NAME="$(basename "${BASH_SOURCE[0]}" .sh)"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

if [ ! -f "$SCRIPT" ]; then
    fail "scripts/features-publish.sh is missing"
    echo "$NAME: 1 check(s) failed" >&2
    exit 1
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/features-publish-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT
R="$work/r"

page='# Features

Prose says **Unreleased (#99)** and stays that way.

## Reading

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| Superblock | Supported | 0.1.0 | | `a.rs` |
| Inodes | Supported | 0.1.0 | | `b.rs` |

## Writing

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| Overwrite in place | Supported | 0.3.0 | | `w.rs` |'

g() { git -C "$R" -c user.name=t -c user.email=t@example.com -c commit.gpgsign=false -c tag.gpgsign=false "$@" >/dev/null 2>&1; }
commit() { g add -A && g commit -q -m "$1"; }
run() { (cd "$R" && FS_CORE_CALLER="$R" bash "$SCRIPT" "$@"); }
frag() { mkdir -p "$R/features.d"; printf '%b' "$2" >"$R/features.d/$1"; }

# fresh: a frozen features page and an empty features.d/, tagged v0.9.0.
fresh() {
    rm -rf "$R" && mkdir -p "$R/docs" "$R/features.d"
    printf '%s\n' "$page" >"$R/docs/features.md"
    printf '# features.d\n' >"$R/features.d/README.md"
    g init -q -b main
    commit 'chore(release): 0.9.0'
    g tag v0.9.0
}

fresh
frag pr1-feat.md '## Reading\n\n| Inodes | Supported | 0.1.0; v3 cores Unreleased (#1) | | `b.rs`, `v3.rs` |\n| Extents | Supported | Unreleased (#1) | #11 | `e.rs` |\n\n## Writing\n\nrename: Overwrite in place\n| Overwrite now | Supported | Unreleased (#1) | | `w2.rs` |\n'
commit 'feat: Y is supported (#1)'
g tag v0.10.0
frag pr2-fix.md '## Reading\n\n| Bounds | Fixed | Unreleased (#2) | | `x.rs` |\n'
commit 'fix: X is checked (#2)'
g tag v0.10.1
frag pr3-ci.md '## Reading\n\n| Lint | Supported | Unreleased (#3) | | `l.rs` |\n'
commit 'ci: a job moves (#3)'
head_before="$(git -C "$R" rev-parse HEAD)"

want='# Features

Prose says **Unreleased (#99)** and stays that way.

## Reading

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| Superblock | Supported | 0.1.0 | | `a.rs` |
| Inodes | Supported | 0.1.0; v3 cores 0.10.0 (#1) | | `b.rs`, `v3.rs` |
| Extents | Supported | 0.10.0 (#1) | #11 | `e.rs` |
| Bounds | Fixed | 0.10.1 (#2) | | `x.rs` |
| Lint | Supported | Unreleased (#3) | | `l.rs` |

## Writing

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| Overwrite now | Supported | 0.10.0 (#1) | | `w2.rs` |'

err="$work/err"
out="$(run 2>"$err")"
status=$?
if [ "$status" -eq 0 ] && [ "$out" = "$want" ]; then
    ok "fragments render the page with each Unreleased (#N) mapped to PR N's tag"
else
    fail "render: status $status, stderr: $(cat "$err"); stdout:
$out"
fi

if [ "$(git -C "$R" status --porcelain)" = "" ] && [ "$(git -C "$R" rev-parse HEAD)" = "$head_before" ]; then
    ok "the committed page and fragments stay frozen and untouched"
else
    fail "publishing changed the checkout: $(git -C "$R" status --porcelain)"
fi

old_want='# Features

Prose says **Unreleased (#99)** and stays that way.

## Reading

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| Superblock | Supported | 0.1.0 | | `a.rs` |
| Inodes | Supported | 0.1.0; v3 cores 0.10.0 (#1) | | `b.rs`, `v3.rs` |
| Extents | Supported | 0.10.0 (#1) | #11 | `e.rs` |

## Writing

| Feature | State | Since | Tracking | Checked by |
|---|---|---|---|---|
| Overwrite now | Supported | 0.10.0 (#1) | | `w2.rs` |'

out="$(run v0.10.0 2>"$err")"
status=$?
if [ "$status" -eq 0 ] && [ "$out" = "$old_want" ]; then
    ok "a commit argument renders the page as of that tag, not the working tree"
else
    fail "older commit: status $status, stderr: $(cat "$err"); stdout:
$out"
fi

# --- Refusals print nothing on stdout and change nothing. -----------------
fresh
frag bad.md '## Mounting\n\n| Remount | Experimental | Unreleased (#1) | | `m.rs` |\n'
commit 'feat: a feature in a missing section (#1)'
out="$(run 2>"$err")"
status=$?
if [ "$status" -ne 0 ] && [ -z "$out" ] && grep -q -F 'has no section `## Mounting`' "$err" && [ "$(git -C "$R" status --porcelain)" = "" ]; then
    ok "a fragment that does not apply is refused, naming the section, changing nothing"
else
    fail "invalid fragment: status $status, changed: $(git -C "$R" status --porcelain), stderr: $(cat "$err"), stdout: $out"
fi

fresh
frag bad.md '## Reading\n\n| Inodes | Supported | Unreleased | | `b.rs` |\n'
commit 'feat: a row with no pull request number (#1)'
out="$(run 2>"$err")"
status=$?
if [ "$status" -ne 0 ] && [ -z "$out" ] && grep -q -F 'without a pull request number' "$err"; then
    ok "an Unreleased cell without (#N) is refused"
else
    fail "Unreleased without a PR number: status $status, stderr: $(cat "$err"), stdout: $out"
fi

fresh
frag bad.md '## Reading\n\n| Inodes | Supported | Unreleased (#42) | | `b.rs` |\n'
commit 'feat: a row naming an absent pull request'
out="$(run 2>"$err")"
status=$?
if [ "$status" -ne 0 ] && [ -z "$out" ] && grep -q -F '#42' "$err"; then
    ok "an Unreleased (#N) whose pull request is not in the history is refused"
else
    fail "absent PR: status $status, stderr: $(cat "$err"), stdout: $out"
fi

# --- A repository with no features page and no fragments. -----------------
rm -rf "$R" && mkdir -p "$R"
g init -q -b main && echo x >"$R/file" && commit 'chore(release): 0.9.0'
out="$(run 2>"$err")"
status=$?
if [ "$status" -eq 0 ] && [ -z "$out" ]; then
    ok "no docs/features.md and no fragments: prints nothing and succeeds"
else
    fail "no page: status $status, stderr: $(cat "$err"), stdout: $out"
fi

# --- It is a family script, so a committed copy is refused. ---------------
caller="$work/caller"
mkdir -p "$caller/scripts"
printf 'echo mine\n' >"$caller/scripts/features-publish.sh"
out="$(FS_CORE_CALLER="$caller" bash "$REPO/scripts/family-check.sh" 2>&1)"
status=$?
if [ "$status" -ne 0 ] && grep -q -F "scripts/features-publish.sh is a copy of rust-fs-core's" <<<"$out"; then
    ok "family-check refuses a committed copy of features-publish.sh"
else
    fail "family-check let a copy of features-publish.sh through: status $status: $out"
fi

if [ "$fails" -eq 0 ]; then
    echo "$NAME: all checks passed"
else
    echo "$NAME: $fails check(s) failed" >&2
fi
exit $(( fails > 0 ))
