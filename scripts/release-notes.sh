#!/usr/bin/env bash
# release-notes.sh TAG -- a release's notes: the changelog fragment of the pull
# request TAG tags.
#
# Where every merge is a release (docs/release-by-tag.md), fragments are never
# gathered. The notes are the changelog.d/ files the tagged commit added or
# changed, as that commit holds them, so a later edit or a reused file name
# does not rewrite an earlier release. A commit with no fragment is described
# by its subject: the tag exists by now, so there is no refusing it.
#   FS_CORE_CALLER names the repository when it is not the current one.
set -euo pipefail

die() { echo "release-notes: $*" >&2; exit 1; }
[ $# -eq 1 ] || { echo "usage: release-notes.sh TAG" >&2; exit 2; }
ROOT="${FS_CORE_CALLER:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}"

commit="$(git -C "$ROOT" rev-parse --verify --quiet "$1^{commit}")" || die "'$1' is not a commit or tag"
git -C "$ROOT" rev-parse --verify --quiet "$commit^" >/dev/null ||
    die "$1 has no parent to compare with: fetch the full history"
changed="$(git -C "$ROOT" diff --name-only --no-renames --diff-filter=AM "$commit^" "$commit" -- changelog.d)"

written=0
while IFS= read -r file; do
    case "$file" in
        changelog.d/README.md) continue ;;
        changelog.d/*.md) ;;
        *) continue ;;
    esac
    [ "$written" -eq 0 ] || echo
    git -C "$ROOT" show "$commit:$file"
    written=$((written + 1))
done <<<"$changed"

if [ "$written" -eq 0 ]; then
    printf '### Changed\n\n- %s\n' "$(git -C "$ROOT" log -1 --format=%s "$commit")"
fi
