#!/usr/bin/env bash
set -euo pipefail

case "${1##*/}" in
    fs_core-*)
        # The library tests check that mode 0444 prevents opening a file for
        # writing. The combined integration binary drops DAC override only
        # for the permission test so it can still write to the host share.
        exec setpriv --bounding-set=-dac_override -- "$@"
        ;;
esac
exec "$@"
