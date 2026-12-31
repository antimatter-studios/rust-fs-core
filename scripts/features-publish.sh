#!/usr/bin/env bash
# features-publish.sh [COMMIT] -- print docs/features.md as of COMMIT from
# its features.d/ fragments and tags, leaving the committed page frozen.
#
# Where every merge is a release (docs/release-by-tag.md), features.d/
# fragments are never gathered or deleted. The published page applies every
# fragment in COMMIT's tree to COMMIT's frozen docs/features.md in file-name
# order, and maps each `Unreleased (#N)` in a Since cell to the vX.Y.Z tag on
# pull request N's commit. A pull request with no tag (a title neither feat:
# nor fix:) stays Unreleased; an Unreleased without (#N), or naming a pull
# request whose commit is not in COMMIT's history, is refused. It writes to
# standard output and changes nothing.
#
# The parser and rules are features-gather.sh's own, run with --publish.
#
#   FS_CORE_CALLER names the repository when it is not the current one.
set -euo pipefail

[ $# -le 1 ] || { echo "usage: features-publish.sh [COMMIT]" >&2; exit 2; }
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec bash "$HERE/features-gather.sh" --publish "$@"
