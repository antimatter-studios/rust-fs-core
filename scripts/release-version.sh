#!/usr/bin/env bash
# release-version.sh -- what release a pull request title makes, from the tags.
#
# Where a repository releases every merge (docs/release-by-tag.md), the highest
# vX.Y.Z tag is the version and Cargo.toml holds a placeholder. A pull request
# titled `feat:` moves the minor, one titled `fix:` moves the patch, and no
# other type releases anything. This is the one place that rule is written:
# release-tag.sh and semver-check.sh both ask it.
#
# Usage, from the calling repository (tags fetched):
#   release-version.sh bump TITLE           minor | patch | none
#   release-version.sh latest               the highest vX.Y.Z tag, without the v
#   release-version.sh after VERSION BUMP   VERSION moved by minor | patch
#   release-version.sh next TITLE           the version TITLE releases, or none
#   release-version.sh release-type TITLE   cargo-semver-checks' --release-type
#   FS_CORE_CALLER names the repository when it is not the current one.
set -euo pipefail

die() { echo "release-version: $*" >&2; exit 1; }
usage() {
    echo "usage: release-version.sh bump TITLE | latest | after VERSION BUMP | next TITLE | release-type TITLE" >&2
    exit 2
}

ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
NUMBER='(0|[1-9][0-9]*)'
SEMVER="^$NUMBER\\.$NUMBER\\.$NUMBER\$"

# `type(scope)!: subject`. Anything else, `red:` included, releases nothing.
bump() {
    local pattern='^(feat|fix)(\([^()]*\))?!?: '
    if [[ $1 =~ $pattern ]]; then
        case "${BASH_REMATCH[1]}" in
            feat) echo minor ;;
            fix) echo patch ;;
        esac
    else
        echo none
    fi
}

# A repository with no version tag is refused rather than started at 0.0.0:
# a checkout that fetched no tags looks exactly the same.
latest() {
    local tags
    tags="$(git -C "$ROOT" tag -l 'v*')" || die "git could not list the tags of $ROOT"
    tags="$(printf '%s\n' "$tags" | sed -n 's/^v//p' | { grep -E "$SEMVER" || true; } |
        LC_ALL=C sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)"
    [ -n "$tags" ] || die "$ROOT has no vX.Y.Z tag: fetch the tags, or tag the last release first"
    printf '%s\n' "$tags"
}

after() {
    [[ $1 =~ $SEMVER ]] || die "'$1' is not a version X.Y.Z"
    local major="${BASH_REMATCH[1]}" minor="${BASH_REMATCH[2]}" patch="${BASH_REMATCH[3]}"
    case "$2" in
        minor) echo "$major.$((minor + 1)).0" ;;
        patch) echo "$major.$minor.$((patch + 1))" ;;
        *) die "'$2' is not a bump: minor or patch" ;;
    esac
}

case "${1:-}" in
    bump)
        [ $# -eq 2 ] || usage
        bump "$2"
        ;;
    latest)
        [ $# -eq 1 ] || usage
        latest
        ;;
    after)
        [ $# -eq 3 ] || usage
        after "$2" "$3"
        ;;
    next)
        [ $# -eq 2 ] || usage
        kind="$(bump "$2")"
        if [ "$kind" = none ]; then
            echo none
        else
            version="$(latest)"
            after "$version" "$kind"
        fi
        ;;
    release-type)
        # cargo's rule: below 1.0.0 the minor is the breaking position, so a
        # 0.x minor bump may break and a 0.x patch may only add. A title that
        # releases nothing ships with a later release, so it is held to what a
        # patch may do.
        [ $# -eq 2 ] || usage
        version="$(latest)"
        case "${version%%.*}:$(bump "$2")" in
            0:minor) echo major ;;
            0:*) echo minor ;;
            *:minor) echo minor ;;
            *) echo patch ;;
        esac
        ;;
    *) usage ;;
esac
