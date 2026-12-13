#!/usr/bin/env bash
# The release-by-tag scripts (docs/release-by-tag.md). What they get wrong is
# published: a wrong tag is a wrong crate version on a registry that keeps it,
# and a merge that is passed over is a release nobody notices is missing. Each
# case runs on a scratch repository with a bare remote and a stub `gh`, so
# neither GitHub nor a network is needed.
#
#   bash tests/scripts/test-release-by-tag.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
S="$REPO/scripts"

fails=0
ok() { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }
is() { # NAME EXPECTED ACTUAL
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: expected '$2', got '$3'"; fi
}

for name in release-version release-tag release-set-version release-notes changelog-publish; do
    [ -f "$S/$name.sh" ] || { echo "FAIL  scripts/$name.sh is missing" >&2; exit 1; }
done

work="$(mktemp -d "${TMPDIR:-/tmp}/release-by-tag-test.XXXXXX")"
trap 'rm -rf "$work"' EXIT
R="$work/r"
O="$work/origin.git"
mkdir -p "$work/bin"
cat >"$work/bin/gh" <<'GH'
#!/usr/bin/env bash
[ -z "${GH_STUB_FAIL:-}" ] || exit 1
echo "$*" >>"$GH_STUB_LOG"
GH
chmod +x "$work/bin/gh"
export GH_STUB_LOG="$work/gh.log"
unset GITHUB_STEP_SUMMARY SEMVER_CHECK_PR_TITLE

g() { git -C "$R" -c user.name=t -c user.email=t@example.com -c commit.gpgsign=false -c tag.gpgsign=false "$@" >/dev/null 2>&1; }
run() { # SCRIPT ARG...
    local script="$1"
    shift
    (cd "$R" && PATH="$work/bin:$PATH" FS_CORE_CALLER="$R" bash "$S/$script.sh" "$@")
}
merge() { # SUBJECT [FRAGMENT-NAME ENTRY]
    if [ $# -gt 1 ]; then
        printf '### Fixed\n\n- %s\n' "$3" >"$R/changelog.d/$2.md"
    else
        echo "$1" >>"$R/file"
    fi
    g add -A && g commit -q -m "$1"
}
tag_of() { git -C "$R" tag --points-at "$1"; }

fresh() {
    rm -rf "$R" "$O" "$GH_STUB_LOG" && mkdir -p "$R/changelog.d" && : >"$GH_STUB_LOG"
    git init -q --bare "$O"
    printf '[package]\nname = "am-example"\nversion = "0.0.0"\n\n[dependencies]\nother = { version = "9.9.9" }\n' >"$R/Cargo.toml"
    printf 'version = 4\n\n[[package]]\nname = "am-example"\nversion = "0.0.0"\n\n[[package]]\nname = "other"\nversion = "9.9.9"\nsource = "registry+x"\n' >"$R/Cargo.lock"
    printf '# Changelog\n\nPointer.\n\n## [0.9.0] — 2026-01-01\n\n### Added\n\n- A frozen entry.\n' >"$R/CHANGELOG.md"
    printf '# changelog.d\n' >"$R/changelog.d/README.md"
    printf '### Added\n\n- An already gathered entry.\n' >"$R/changelog.d/old.md"
    g init -q -b main && g add -A && g commit -q -m 'chore(release): 0.9.0' && g tag v0.9.0
    g remote add origin "$O"
}

# --- the rule ---------------------------------------------------------------
fresh
is "feat bumps the minor" minor "$(run release-version bump 'feat: Y is supported (#1)')"
is "a scoped, breaking fix bumps the patch" patch "$(run release-version bump 'fix(ffi)!: X is checked')"
for title in 'ci: a' 'docs: a' 'test: a' 'chore(release): a' 'red: fix: a' 'feature: a' 'feat:a'; do
    is "'$title' releases nothing" none "$(run release-version bump "$title")"
done
g tag v0.10.2 && g tag v0.2.0 && g tag v1.0.0-rc1
is "the latest tag is compared by number" 0.10.2 "$(run release-version latest)"
is "next minor" 0.11.0 "$(run release-version next 'feat: a')"
is "next patch" 0.10.3 "$(run release-version next 'fix: a')"
is "next of a ci title" none "$(run release-version next 'ci: a')"
is "0.x feat may break" major "$(run release-version release-type 'feat: a')"
is "0.x fix may only add" minor "$(run release-version release-type 'fix: a')"
is "0.x ci is held to a fix" minor "$(run release-version release-type 'ci: a')"
g tag v2.0.0
is "1.x+ feat may add" minor "$(run release-version release-type 'feat: a')"
is "1.x+ fix may not add" patch "$(run release-version release-type 'fix: a')"
g tag -d v0.9.0 v0.10.2 v0.2.0 v1.0.0-rc1 v2.0.0
if run release-version next 'feat: a' >/dev/null 2>&1; then
    fail "a repository with no version tag is refused"
else
    ok "a repository with no version tag is refused"
fi

# --- tagging ----------------------------------------------------------------
fresh
merge 'feat: Y is supported (#1)' feat-y 'Y works.'; a="$(git -C "$R" rev-parse HEAD)"
merge 'ci: a job moves (#2)'; b="$(git -C "$R" rev-parse HEAD)"
merge 'fix: X is checked (#3)'; c="$(git -C "$R" rev-parse HEAD)"
export GITHUB_STEP_SUMMARY="$work/summary"
: >"$GITHUB_STEP_SUMMARY"
if out="$(run release-tag "$c" 2>&1)"; then ok "a merged group is tagged"; else fail "release-tag failed: $out"; fi
unset GITHUB_STEP_SUMMARY
is "the feat commit takes the minor" v0.10.0 "$(tag_of "$a")"
is "the ci commit takes no tag" "" "$(tag_of "$b")"
is "the fix commit takes the patch" v0.10.1 "$(tag_of "$c")"
is "both tags reach the remote" "v0.10.0 v0.10.1" "$(git -C "$O" tag | tr '\n' ' ' | sed 's/ $//')"
is "each tag starts its release" "workflow run release.yml --ref v0.10.0
workflow run release.yml --ref v0.10.1" "$(cat "$GH_STUB_LOG")"
if grep -q 'no release for .*ci: a job moves' "$work/summary"; then
    ok "the summary names what made no release"
else
    fail "the summary does not name the ci commit"
fi
is "no commit is added" "$c" "$(git -C "$R" rev-parse HEAD)"

: >"$GH_STUB_LOG"
run release-tag "$c" >/dev/null 2>&1
is "a second run starts the tag's release again" "workflow run release.yml --ref v0.10.1" "$(cat "$GH_STUB_LOG")"
: >"$GH_STUB_LOG"
run release-tag "$b" >/dev/null 2>&1
is "an older run tags and starts nothing" "" "$(cat "$GH_STUB_LOG")"

merge 'fix: Z (#4)'
if out="$(GH_STUB_FAIL=1 run release-tag 2>&1)"; then
    fail "a release that does not start fails the run"
else
    case "$out" in
        *"gh workflow run release.yml --ref v0.10.2"*) ok "a release that does not start fails, naming the command" ;;
        *) fail "the failure does not name the command: $out" ;;
    esac
fi

# --- notes and the published changelog --------------------------------------
is "the notes are the tagged commit's fragment" "### Fixed

- Y works." "$(run release-notes v0.10.0)"
is "a commit with no fragment is described by its subject" "### Changed

- fix: X is checked (#3)" "$(run release-notes v0.10.1)"
day="$(git -C "$R" log -1 --format=%cs v0.10.0)"
is "the changelog is generated above the frozen one" "# Changelog

## [0.10.2] — $day

### Changed

- fix: Z (#4)

## [0.10.1] — $day

### Changed

- fix: X is checked (#3)

## [0.10.0] — $day

### Fixed

- Y works.

## [0.9.0] — 2026-01-01

### Added

- A frozen entry." "$(run changelog-publish)"
is "publishing changes nothing" "" "$(git -C "$R" status --porcelain)"

# --- the version in the CI checkout -----------------------------------------
run release-set-version v0.10.2 >/dev/null 2>&1 || fail "release-set-version failed"
is "the manifest carries the version" 'version = "0.10.2"' "$(grep '^version' "$R/Cargo.toml")"
is "the dependency keeps its version" 1 "$(grep -c '9\.9\.9' "$R/Cargo.toml")"
is "the lock carries the version" 'version = 4
version = "0.10.2"
version = "9.9.9"' "$(grep '^version' "$R/Cargo.lock")"
if run release-set-version 1.2 >/dev/null 2>&1; then fail "a short version is refused"; else ok "a short version is refused"; fi
# A Windows runner's Git Bash may have Python 3 only as `python`: a python3
# that is not Python 3 is passed over, not used.
mkdir -p "$work/py"
printf '#!/bin/sh\nexit 1\n' >"$work/py/python3"
printf '#!/bin/sh\nexec %s "$@"\n' "$(python3 -c 'import sys; print(sys.executable)')" >"$work/py/python"
chmod +x "$work/py/python3" "$work/py/python"
(cd "$R" && PATH="$work/py:$PATH" FS_CORE_CALLER="$R" bash "$S/release-set-version.sh" 0.10.3) >/dev/null 2>&1 ||
    fail "release-set-version does not fall back to python"
is "python serves where python3 is not Python 3" 'version = "0.10.3"' "$(grep '^version' "$R/Cargo.toml")"

# --- the semver check takes its bump from the title -------------------------
semver() { (cd "$R" && SEMVER_CHECK_DRY_RUN=1 FS_CORE_CALLER="$R" bash "$S/semver-check.sh"); }
case "$(SEMVER_CHECK_PR_TITLE='fix: a' semver)" in
    *"--release-type minor"*) ok "semver-check checks the title's bump" ;;
    *) fail "semver-check ignores the title" ;;
esac
case "$(semver)" in
    *--release-type*) fail "semver-check passes a release type with no title" ;;
    *) ok "without a title semver-check reads Cargo.toml" ;;
esac

[ "$fails" -eq 0 ] || { echo "test-release-by-tag: $fails check(s) failed" >&2; exit 1; }
echo "test-release-by-tag: all checks passed"
