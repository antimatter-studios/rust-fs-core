#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

if git grep -ni -e vagrant -- .github chores.yml scripts fs-linux-test-harness.toml; then
    echo 'CI and harness setup must have no Vagrant references.' >&2
    exit 1
else
    status=$?
    [[ "$status" == 1 ]] || exit "$status"
fi
