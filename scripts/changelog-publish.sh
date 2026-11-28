#!/usr/bin/env bash
# changelog-publish.sh [COMMIT] -- print the full changelog as of COMMIT.
#
# Where every merge is a release (docs/release-by-tag.md), CHANGELOG.md is
# frozen at its last gathered release and nothing is committed after it. The
# published changelog is generated: one section per vX.Y.Z tag in COMMIT's
# history that is newer than the frozen file's newest release, newest first,
# each holding release-notes.sh's answer for the tag, followed by the frozen
# releases as they stand. It writes to standard output and changes nothing.
#   FS_CORE_CALLER names the repository when it is not the current one.
set -euo pipefail

die() { echo "changelog-publish: $*" >&2; exit 1; }
[ $# -le 1 ] || { echo "usage: changelog-publish.sh [COMMIT]" >&2; exit 2; }
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"
commit="$(git -C "$ROOT" rev-parse --verify --quiet "${1:-HEAD}^{commit}")" ||
    die "'${1:-HEAD}' is not a commit"

# From the first released heading to the end of the frozen file.
frozen=""
if git -C "$ROOT" cat-file -e "$commit:CHANGELOG.md" 2>/dev/null; then
    frozen="$(git -C "$ROOT" show "$commit:CHANGELOG.md" |
        awk '!on && /^##[[:space:]]+(\[?v?[0-9])/ { on = 1 } on')"
fi
last="$(printf '%s\n' "$frozen" | sed -nE '1s/^##[[:space:]]+\[?v?([0-9]+\.[0-9]+\.[0-9]+).*/\1/p')"
[ -z "$frozen" ] || [ -n "$last" ] || die "the newest release heading in CHANGELOG.md names no X.Y.Z"

tags="$(git -C "$ROOT" tag --merged "$commit" -l 'v*' | sed -n 's/^v//p' |
    { grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' || true; } | LC_ALL=C sort -t. -k1,1nr -k2,2nr -k3,3nr)"

printf '# Changelog\n'
for version in $tags; do
    if [ -n "$last" ]; then
        # Newest first, so the first tag not newer than the frozen release
        # ends the generated part.
        newest="$(printf '%s\n%s\n' "$version" "$last" | LC_ALL=C sort -t. -k1,1nr -k2,2nr -k3,3nr | head -n 1)"
        if [ "$version" = "$last" ] || [ "$newest" = "$last" ]; then break; fi
    fi
    date="$(git -C "$ROOT" log -1 --format=%cs "refs/tags/v$version")"
    printf '\n## [%s] — %s\n\n' "$version" "$date"
    FS_CORE_CALLER="$ROOT" bash "$HERE/release-notes.sh" "refs/tags/v$version"
done
[ -z "$frozen" ] || printf '\n%s\n' "$frozen"
