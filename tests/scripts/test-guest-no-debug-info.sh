#!/usr/bin/env bash
# The ZFS guest builds without debug info: its disk is thrown away, and the host's SSDs wear.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
file="$repo/.github/actions/zfs-guest/run.sh"
for profile in DEV TEST; do
    grep -qE "^export .*CARGO_PROFILE_${profile}_DEBUG=0( |\$)" "$file" ||
        { echo "FAIL  the ZFS guest builds its ${profile} profile with debug info"; exit 1; }
done
echo "PASS  the ZFS guest builds without debug info"
